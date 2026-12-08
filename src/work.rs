//! Work off the UI thread, on a few long-lived threads instead of one new
//! thread per request: the Web API on one pool, covers on another, so a
//! screenful of covers never holds up a page or a press of Play.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

type Job = Box<dyn FnOnce() + Send>;

pub struct Pool {
    jobs: Sender<Job>,
}

impl Pool {
    pub fn new(name: &str, threads: usize) -> Pool {
        let (jobs, queue) = channel::<Job>();
        let queue = Arc::new(Mutex::new(queue));
        for n in 0..threads {
            let queue = queue.clone();
            let spawned = std::thread::Builder::new().name(format!("{name}-{n}")).spawn(move || run(&queue));
            if let Err(err) = spawned {
                log::error!("encore: a {name} thread: {err}");
            }
        }
        Pool { jobs }
    }

    /// Run `job` on one of the pool's threads, in turn.
    pub fn run(&self, job: impl FnOnce() + Send + 'static) {
        let _ = self.jobs.send(Box::new(job));
    }
}

fn run(queue: &Mutex<Receiver<Job>>) {
    loop {
        // Hold the queue only to take a job, not to run it.
        let job = queue.lock().unwrap_or_else(|e| e.into_inner()).recv();
        match job {
            Ok(job) => job(),
            Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_run_side_by_side_on_the_pool() {
        let pool = Pool::new("test", 3);
        let (done, seen) = channel();
        for n in 0..9 {
            let done = done.clone();
            pool.run(move || {
                std::thread::sleep(std::time::Duration::from_millis(20));
                done.send((n, std::thread::current().name().unwrap_or_default().to_string())).unwrap();
            });
        }
        let got: Vec<(i32, String)> = (0..9).map(|_| seen.recv().unwrap()).collect();
        let threads: std::collections::HashSet<_> = got.iter().map(|(_, t)| t.clone()).collect();
        assert_eq!(got.len(), 9);
        assert!(threads.len() > 1 && threads.len() <= 3, "{threads:?}");
    }
}
