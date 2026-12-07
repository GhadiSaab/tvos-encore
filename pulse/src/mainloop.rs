//! pa_threaded_mainloop: a thread running the library's work (state
//! changes, operation answers, started/underflow) with the loop's lock
//! held, as libpulse does, so the client sees callbacks in the same order
//! and on the same terms.

use crate::types::MainloopApi;
use std::collections::VecDeque;
use std::os::raw::{c_int, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// Work for the loop's thread, run with the lock held.
pub type Task = Box<dyn FnOnce() + 'static>;

pub type Ticker = std::rc::Rc<std::cell::RefCell<dyn FnMut()>>;

struct SendTask(Task);
// SAFETY: tasks only touch objects of this library, and only with the
// loop's lock held (the client's rule with a threaded mainloop).
unsafe impl Send for SendTask {}

/// How often the loop looks at its streams (started, underflow, timing).
pub const TICK: Duration = Duration::from_millis(10);

pub struct Shared {
    queue: Mutex<VecDeque<SendTask>>,
    wake: Condvar,
    quit: AtomicBool,
}

pub struct Mainloop {
    lock: Box<libc::pthread_mutex_t>,
    cond: Box<libc::pthread_cond_t>,
    pub api: MainloopApi,
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Called every tick, with the lock held: the streams' bookkeeping.
    pub tickers: Vec<(usize, Ticker)>,
    next_ticker: usize,
}

thread_local! {
    static ON_LOOP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The calling thread is a mainloop's own.
pub fn on_loop_thread() -> bool {
    ON_LOOP.with(|c| c.get())
}

impl Mainloop {
    pub fn new() -> Box<Mainloop> {
        unsafe {
            let mut attr: libc::pthread_mutexattr_t = std::mem::zeroed();
            libc::pthread_mutexattr_init(&mut attr);
            // libpulse's lock is recursive: a callback may call the API,
            // which locks again.
            libc::pthread_mutexattr_settype(&mut attr, libc::PTHREAD_MUTEX_RECURSIVE);
            let mut lock: Box<libc::pthread_mutex_t> = Box::new(std::mem::zeroed());
            libc::pthread_mutex_init(&mut *lock, &attr);
            libc::pthread_mutexattr_destroy(&mut attr);
            let mut cond: Box<libc::pthread_cond_t> = Box::new(std::mem::zeroed());
            libc::pthread_cond_init(&mut *cond, std::ptr::null());
            let mut m = Box::new(Mainloop {
                lock,
                cond,
                api: MainloopApi { userdata: std::ptr::null_mut(), fns: [None; 13] },
                shared: Arc::new(Shared { queue: Mutex::new(VecDeque::new()), wake: Condvar::new(), quit: AtomicBool::new(false) }),
                thread: None,
                tickers: Vec::new(),
                next_ticker: 0,
            });
            let p: *mut Mainloop = &mut *m;
            m.api.userdata = p as *mut c_void;
            m
        }
    }

    pub fn lock(&self) {
        unsafe { libc::pthread_mutex_lock(&*self.lock as *const _ as *mut _) };
    }

    pub fn unlock(&self) {
        unsafe { libc::pthread_mutex_unlock(&*self.lock as *const _ as *mut _) };
    }

    /// Release the lock until signalled (with the lock held once).
    pub fn wait(&self) {
        unsafe { libc::pthread_cond_wait(&*self.cond as *const _ as *mut _, &*self.lock as *const _ as *mut _) };
    }

    pub fn signal(&self) {
        unsafe { libc::pthread_cond_broadcast(&*self.cond as *const _ as *mut _) };
    }

    /// Run `task` on the loop's thread soon, with the lock held.
    pub fn defer(&self, task: Task) {
        self.shared.queue.lock().unwrap().push_back(SendTask(task));
        self.shared.wake.notify_one();
    }

    pub fn add_ticker(&mut self, f: impl FnMut() + 'static) -> usize {
        self.next_ticker += 1;
        self.tickers.push((self.next_ticker, std::rc::Rc::new(std::cell::RefCell::new(f))));
        self.next_ticker
    }

    pub fn remove_ticker(&mut self, id: usize) {
        self.tickers.retain(|(i, _)| *i != id);
    }

    pub fn start(&mut self) -> c_int {
        if self.thread.is_some() {
            return -1;
        }
        self.shared.quit.store(false, Ordering::SeqCst);
        let shared = self.shared.clone();
        let me = SendPtr(self as *mut Mainloop);
        let t = std::thread::Builder::new().name("encore-pulse".into()).spawn(move || {
            let me = me;
            ON_LOOP.with(|c| c.set(true));
            run(me.0, &shared);
        });
        match t {
            Ok(t) => {
                self.thread = Some(t);
                0
            }
            Err(_) => -1,
        }
    }

    /// Stop the thread (not from the thread itself, nor with the lock held).
    pub fn stop(&mut self) {
        self.shared.quit.store(true, Ordering::SeqCst);
        self.shared.wake.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Mainloop {
    fn drop(&mut self) {
        self.stop();
        unsafe {
            libc::pthread_cond_destroy(&mut *self.cond);
            libc::pthread_mutex_destroy(&mut *self.lock);
        }
    }
}

struct SendPtr(*mut Mainloop);
unsafe impl Send for SendPtr {}

fn run(m: *mut Mainloop, shared: &Shared) {
    loop {
        {
            let q = shared.queue.lock().unwrap();
            if q.is_empty() && !shared.quit.load(Ordering::SeqCst) {
                let _ = shared.wake.wait_timeout(q, TICK).unwrap();
            }
        }
        if shared.quit.load(Ordering::SeqCst) {
            return;
        }
        // SAFETY: the mainloop outlives its thread (stop() joins it first).
        let ml = unsafe { &mut *m };
        ml.lock();
        loop {
            let task = shared.queue.lock().unwrap().pop_front();
            match task {
                Some(t) => (t.0)(),
                None => break,
            }
        }
        // A ticker may remove tickers: those removed aren't run.
        let snapshot: Vec<(usize, Ticker)> = ml.tickers.clone();
        for (id, f) in snapshot {
            if ml.tickers.iter().any(|(i, _)| *i == id) {
                if let Ok(mut f) = f.try_borrow_mut() {
                    f();
                }
            }
        }
        ml.unlock();
    }
}
