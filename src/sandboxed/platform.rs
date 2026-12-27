//! Frame-paced Slint on Matte. The GPU and software paths share a
//! window so a driver failure preserves focus and all the live models.
use super::gpu::Gpu;
use matte_sdk::{App, Event, Rect};
use slint::platform::software_renderer::{PremultipliedRgbaColor, RepaintBufferType, SoftwareRenderer};
use slint::platform::{femtovg_renderer::FemtoVGRenderer, Renderer};
use slint::platform::{EventLoopProxy, Platform, WindowAdapter, WindowEvent};
use slint::{EventLoopError, PhysicalSize, PlatformError};
use std::cell::OnceCell;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The stage apps are designed for: frames are this times the scale.
pub const STAGE: (u32, u32) = (1920, 1080);

type Job = Box<dyn FnOnce() + Send>;

static QUIT: AtomicBool = AtomicBool::new(false);

type Handler = Box<dyn FnMut(Event)>;
thread_local! {
    static HANDLER: RefCell<Option<Handler>> = const { RefCell::new(None) };
}

/// What the app hears: `Open`, `Action`, `Text`, `Visible`, `Stop`, ...
/// (not the frame bookkeeping). The last handler set wins.
pub fn on_event(f: impl FnMut(Event) + 'static) {
    HANDLER.with(|h| *h.borrow_mut() = Some(Box::new(f)));
}

fn deliver(e: Event) {
    // Out of its cell while it runs: it may set another.
    let h = HANDLER.with(|h| h.borrow_mut().take());
    if let Some(mut h) = h {
        h(e);
        HANDLER.with(|slot| {
            let mut s = slot.borrow_mut();
            if s.is_none() {
                *s = Some(h);
            }
        });
    }
}

struct Proxy {
    jobs: Arc<Mutex<Vec<Job>>>,
    waker: matte_sdk::Waker,
}

impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), EventLoopError> {
        QUIT.store(true, Ordering::Release);
        self.waker.wake();
        Ok(())
    }

    fn invoke_from_event_loop(&self, job: Job) -> Result<(), EventLoopError> {
        self.jobs.lock().map_err(|_| EventLoopError::EventLoopTerminated)?.push(job);
        if self.waker.wake() {
            Ok(())
        } else {
            Err(EventLoopError::EventLoopTerminated)
        }
    }
}

struct Stage {
    window: slint::Window,
    size: Cell<PhysicalSize>,
    dirty: Cell<bool>,
    software: SoftwareRenderer,
    gpu: OnceCell<FemtoVGRenderer>,
    accelerated: Cell<bool>,
}

impl WindowAdapter for Stage {
    fn window(&self) -> &slint::Window {
        &self.window
    }
    fn size(&self) -> PhysicalSize {
        self.size.get()
    }
    fn set_size(&self, size: slint::WindowSize) {
        let scale = self.window.scale_factor();
        self.size.set(size.to_physical(scale));
        self.window.dispatch_event(WindowEvent::Resized { size: size.to_logical(scale) });
    }
    fn request_redraw(&self) {
        self.dirty.set(true);
    }
    fn renderer(&self) -> &dyn Renderer {
        if self.accelerated.get() {
            self.gpu.get().unwrap()
        } else {
            &self.software
        }
    }
}

impl Stage {
    fn select(self: &Rc<Self>, accelerated: bool) {
        use slint::Global;
        self.accelerated.set(accelerated);
        crate::with(|e| crate::Ui::get(&e.ui).set_gpu(accelerated));
        self.renderer().set_window_adapter(&(self.clone() as Rc<dyn WindowAdapter>));
        self.request_redraw();
    }

    fn draw_cpu(&self, surface: &mut matte_sdk::Surface<'_>) -> Result<bool, PlatformError> {
        let width = surface.width as usize;
        let bytes = surface.buffer_mut(0);
        // The SDK maps exactly width * height premultiplied RGBA pixels.
        let pixels = unsafe { std::slice::from_raw_parts_mut(bytes.as_mut_ptr().cast::<PremultipliedRgbaColor>(), bytes.len() / 4) };
        let damage: Vec<_> = self
            .software
            .render(pixels, width)
            .iter()
            .map(|(p, s)| Rect { x: p.x.max(0).into(), y: p.y.max(0).into(), w: s.width.into(), h: s.height.into() })
            .filter(|r| r.w > 0 && r.h > 0)
            .collect();
        if damage.is_empty() {
            return Ok(false);
        }
        surface.commit(0, &damage).map_err(|e| PlatformError::Other(e.to_string()))?;
        Ok(true)
    }
}

struct TvPlatform {
    window: Rc<Stage>,
    app: &'static App,
    jobs: Arc<Mutex<Vec<Job>>>,
    start: Instant,
}

/// Connect Slint to the system. First thing in `main`, before any Slint
/// component is made; `app` lives as long as the process
/// (`Box::leak(Box::new(App::connect()?))`).
pub fn install(app: &'static App) {
    slint::platform::set_platform(Box::new(TvPlatform {
        window: Rc::new_cyclic(|weak: &std::rc::Weak<Stage>| Stage {
            window: slint::Window::new(weak.clone() as std::rc::Weak<dyn WindowAdapter>),
            size: Cell::default(),
            dirty: Cell::new(true),
            software: SoftwareRenderer::new_with_repaint_buffer_type(RepaintBufferType::ReusedBuffer),
            gpu: OnceCell::new(),
            accelerated: Cell::new(false),
        }),
        app,
        jobs: Arc::default(),
        start: Instant::now(),
    }))
    .expect("the only Slint platform");
}

impl Platform for TvPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.window.clone())
    }

    fn duration_since_start(&self) -> Duration {
        self.start.elapsed()
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxy { jobs: self.jobs.clone(), waker: self.app.waker() }))
    }

    fn run_event_loop(&self) -> Result<(), PlatformError> {
        let app = self.app;
        let mut visible = true;
        // The stage's size comes first; what comes before it (the link to
        // open) is the app's.
        let (w, h) = loop {
            match app.next_event() {
                Some(Event::Resize(w, h)) => break (w, h),
                Some(Event::Closed | Event::Stop) | None => return Ok(()),
                Some(Event::Visible(v)) => {
                    visible = v;
                    deliver(Event::Visible(v));
                }
                Some(e) => deliver(e),
            }
        };
        let mut gpu = match app.render_node() {
            Ok(Some(node)) => match Gpu::new(&node, w, h) {
                Ok((renderer, gpu)) => {
                    let _ = self.window.gpu.set(renderer);
                    self.window.select(true);
                    Some(gpu)
                }
                Err(e) => {
                    log::warn!("GPU unavailable: {e}");
                    None
                }
            },
            Ok(None) => None,
            Err(e) => {
                log::warn!("no render node: {e}");
                None
            }
        };
        let mut surface = None;
        self.window.window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: w as f32 / STAGE.0 as f32 });
        self.window.set_size(PhysicalSize::new(w, h).into());
        self.window.request_redraw();

        let (mut free, mut frame_due, mut ready) = (true, true, false);
        loop {
            slint::platform::update_timers_and_animations();
            #[cfg(feature = "profile-sandbox")]
            let work = Instant::now();
            let jobs = std::mem::take(&mut *self.jobs.lock().unwrap());
            for job in jobs {
                job();
            }
            if QUIT.load(Ordering::Acquire) {
                return Ok(());
            }
            if visible && frame_due && gpu.as_ref().map_or(free, Gpu::available) && self.window.dirty.take() {
                #[cfg(feature = "profile-sandbox")]
                let begin = Instant::now();
                #[cfg(feature = "profile-sandbox")]
                let jobs_us = work.elapsed().as_micros();
                if let Some(output) = &mut gpu {
                    let result = self.window.gpu.get().unwrap().render().map_err(|e| e.to_string()).and_then(|_| output.submit().map_err(|e| e.to_string()));
                    if let Err(e) = result {
                        log::warn!("GPU frame failed, switching to software: {e}");
                        gpu = None;
                        self.window.select(false);
                        continue;
                    }
                } else {
                    if surface.is_none() {
                        log::info!("encore: drawing with software");
                        surface = Some(app.create_surface(w, h).map_err(|e| PlatformError::Other(format!("no surface: {e}")))?);
                    }
                    if !self.window.draw_cpu(surface.as_mut().unwrap())? {
                        continue;
                    }
                    free = false;
                }
                frame_due = false;
                #[cfg(feature = "profile-sandbox")]
                eprintln!("frame_us {} jobs_us {jobs_us} at_ms {}", begin.elapsed().as_micros(), self.start.elapsed().as_millis());
                if !ready {
                    // An update that never says so is rolled back.
                    let _ = app.ready();
                    ready = true;
                }
            }
            let wait = if visible && frame_due && self.window.window().has_active_animations() {
                Duration::from_millis(16)
            } else {
                slint::platform::duration_until_next_timer_update().unwrap_or(Duration::from_secs(1)).min(Duration::from_secs(1))
            };
            let mut next = match app.next_event_timeout(wait) {
                Ok(e) => Some(e),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            };
            while let Some(e) = next {
                match e {
                    Event::Released(i) => {
                        if let Some(output) = &mut gpu {
                            output.release(i);
                        } else if i == 0 {
                            free = true;
                        }
                    }
                    Event::Frame => frame_due = true,
                    Event::Wake => {}
                    Event::Visible(v) => {
                        visible = v;
                        deliver(Event::Visible(v));
                        if v {
                            self.window.request_redraw();
                        }
                    }
                    // The surface keeps its size: the shell scales it.
                    Event::Resize(..) => {}
                    Event::Closed => return Ok(()),
                    Event::Stop => {
                        deliver(Event::Stop);
                        return Ok(());
                    }
                    e => {
                        // Animation start times must reflect this key, not
                        // the last wake-up before an idle stretch.
                        slint::platform::update_timers_and_animations();
                        #[cfg(feature = "profile-sandbox")]
                        let action = Instant::now();
                        deliver(e);
                        #[cfg(feature = "profile-sandbox")]
                        eprintln!("event_us {}", action.elapsed().as_micros());
                    }
                }
                next = app.try_next_event();
            }
        }
    }
}
