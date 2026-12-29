//! Offline benchmark of the sandbox event loop. No Spotify or system data.
//! Run with --features profile-sandbox and --headless --profile-sandbox
//! in an empty working directory. The simulated shell discards the pixels.
use matte_api::{rpc, Connection};
use serde_json::{json, Value};
use std::io::Write;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc::{channel, Sender};
use std::thread;
use std::time::{Duration, Instant};

pub fn enabled() -> bool {
    matte_app::headless() && std::env::args().any(|a| a == "--profile-sandbox")
}

fn send(s: &mut UnixStream, message: Value) {
    write!(s, "{message}\0").unwrap();
}

fn serve(s: UnixStream, tx: Sender<(usize, bool)>) {
    let mut c = Connection::new(s);
    let mut gpu = false;
    let mut attached = [false; matte_api::ui::MAX_BUFFERS as usize];
    let mut commits = 0;
    while let Ok(req) = rpc::recv_request(&mut c) {
        let mut reply = json!({});
        let slot = || req.parameters["buffer_index"].as_u64().unwrap() as usize;
        let method = req.method.rsplit('.').next().unwrap();
        if (method == "AttachDmabuf" || (gpu && method == "Commit" && commits == 5)) && std::env::var("ENCORE_REJECT").as_deref() == Ok(method) {
            rpc::reply_error(&mut c, &matte_api::Fault::new(matte_api::ui::ERROR_BUSY, json!({}))).unwrap();
            continue;
        }
        match method {
            "CreateSurface" => reply = json!({"surface":1}),
            "GetRenderNode" => reply = json!({"path":std::env::var("ENCORE_NODE").ok()}),
            "AttachDmabuf" | "AttachBuffer" => {
                gpu = method == "AttachDmabuf";
                assert!(!req.fds.is_empty());
                if gpu {
                    assert_eq!(req.fds.len(), req.parameters["pitches"].as_array().unwrap().len());
                }
                attached[slot()] = true;
            }
            "Commit" => {
                assert!(attached[slot()]);
                commits += 1;
                tx.send((slot(), gpu)).unwrap();
            }
            _ => {}
        }
        rpc::reply(&mut c, &reply, false, &[]).unwrap();
    }
}

fn cpu() -> f64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut t) };
    t.tv_sec as f64 + t.tv_nsec as f64 * 1e-9
}

pub fn start() {
    std::env::set_var("MATTE_API_DIR", ".");
    let (tx, rx) = channel();
    let mut receiver = Some(rx);
    for api in ["lifecycle", "ui"] {
        let rx = if api == "ui" { receiver.take() } else { None };
        let listener = UnixListener::bind(format!("{api}.sock")).unwrap();
        let tx = tx.clone();
        thread::spawn(move || {
            let mut events = listener.accept().unwrap().0;
            thread::spawn(move || {
                for socket in listener.incoming() {
                    let tx = tx.clone();
                    thread::spawn(move || serve(socket.unwrap(), tx));
                }
            });
            let mut event = |e: Value| send(&mut events, json!({"parameters":{"event":e},"continues":true}));
            if api == "lifecycle" {
                thread::sleep(Duration::from_secs(12));
                event(json!({"kind":"stop"}));
            } else {
                event(json!({"kind":"resize","width":1920,"height":1080}));
                run_clock(rx.unwrap(), event);
            }
        });
    }
}

fn run_clock(rx: std::sync::mpsc::Receiver<(usize, bool)>, mut event: impl FnMut(Value)) {
    let start = Instant::now();
    let mut held = None;
    let mut key = None;
    let mut usage = cpu();
    let mut frames = 0;
    for tick in 1..660 {
        thread::sleep((start + Duration::from_secs_f64(tick as f64 / 60.)).saturating_duration_since(Instant::now()));
        while let Ok((slot, gpu)) = rx.try_recv() {
            frames += 1;
            if let Some(sent) = key.take() {
                eprintln!("key_us {}", Instant::now().duration_since(sent).as_micros());
            }
            if gpu {
                assert_ne!(held, Some(slot));
            }
            if let Some(i) = if gpu { held.replace(slot) } else { Some(slot) } {
                event(json!({"kind":"released","buffer_index":i}));
            }
            event(json!({"kind":"frame"}));
        }
        if [60, 480, 540].contains(&tick) {
            usage = cpu();
            frames = 0;
        }
        if tick == 479 || tick == 659 {
            eprintln!("tick {tick} cpu_s {:.4} frames {frames}", cpu() - usage);
            for line in std::fs::read_to_string("/proc/self/status").unwrap().lines().filter(|l| l.starts_with("VmHWM") || l.starts_with("VmRSS")) {
                eprintln!("{line}");
            }
        }
        if (60..480).contains(&tick) && tick % 15 == 0 {
            let action = ["right", "right", "ok", "back", "right", "left", "left", "left"][(tick / 15 - 4) % 8];
            key = Some(Instant::now());
            event(json!({"kind":"action","action":action}));
        }
    }
    if let Some(path) = std::env::var_os("ENCORE_SNAPSHOT") {
        slint::invoke_from_event_loop(move || {
            crate::with(|e| {
                use slint::ComponentHandle;
                let pixels = e.ui.window().take_snapshot().unwrap();
                image::save_buffer(path, pixels.as_bytes(), pixels.width(), pixels.height(), image::ColorType::Rgba8).unwrap();
            })
        })
        .unwrap();
    }
    thread::sleep(Duration::from_secs(2));
}
