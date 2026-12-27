//! FemtoVG on the render node offered by Matte. A UI connection owns
//! exactly one surface. Keep the SDK connection free for a CPU surface
//! even if the driver or an AttachDmabuf fails after CreateSurface.
use matte_api::{rpc, ui, Connection, Empty};
use matte_gl::Gles;
use slint::platform::femtovg_renderer::{FemtoVGRenderer, OpenGLInterface};
use std::ffi::CStr;
use std::num::NonZeroU32;
use std::os::fd::AsFd;
use std::rc::Rc;

type Error = Box<dyn std::error::Error + Send + Sync>;

struct Context(Rc<Gles>);

// The UI thread owns both the context and the renderer. The stage size
// stays fixed after the initial Resize (the shell handles later scaling).
unsafe impl OpenGLInterface for Context {
    fn ensure_current(&self) -> Result<(), Error> {
        Ok(self.0.make_current()?)
    }
    fn swap_buffers(&self) -> Result<(), Error> {
        Ok(self.0.swap_buffers()?)
    }
    fn resize(&self, _: NonZeroU32, _: NonZeroU32) -> Result<(), Error> {
        Ok(())
    }
    fn get_proc_address(&self, name: &CStr) -> *const std::ffi::c_void {
        self.0.get_proc_address(name)
    }
}

#[derive(Default)]
struct Slot {
    key: Option<u64>,
    held: bool,
}

pub struct Gpu {
    gl: Rc<Gles>,
    connection: Connection,
    surface: i64,
    slots: [Slot; ui::MAX_BUFFERS as usize],
}

impl Gpu {
    pub fn new(node: &str, width: u32, height: u32) -> Result<(FemtoVGRenderer, Self), Error> {
        let file = std::fs::OpenOptions::new().read(true).write(true).open(node)?;
        let mut gl = Gles::new(file.as_fd(), matte_gl::ARGB8888, false)?;
        gl.create_surface((width, height), &[], false)?;
        let gl = Rc::new(gl);
        let renderer = FemtoVGRenderer::new(Context(gl.clone())).map_err(|e| e.to_string())?;
        let dir = std::env::var_os("MATTE_API_DIR").unwrap_or_else(|| matte_api::APP_SOCKET_DIR.into());
        let mut connection = Connection::connect(&std::path::Path::new(&dir).join("ui.sock"))?;
        let request = ui::CreateSurface { width: width.into(), height: height.into(), format: ui::FORMAT_RGBA8888.into(), scale_hint: 1.0 };
        let surface = rpc::call::<_, ui::SurfaceReply>(&mut connection, ui::CREATE_SURFACE, &request, &[])?.parameters.surface;
        log::info!("encore: drawing with {}", gl.renderer);
        Ok((renderer, Self { gl, connection, surface, slots: Default::default() }))
    }

    pub fn release(&mut self, i: usize) {
        if let Some(slot) = self.slots.get_mut(i) {
            if std::mem::take(&mut slot.held) {
                self.gl.release(slot.key.unwrap());
            }
        }
    }

    pub fn available(&self) -> bool {
        self.slots.iter().any(|slot| !slot.held)
    }

    pub fn submit(&mut self) -> Result<(), Error> {
        #[cfg(feature = "profile-sandbox")]
        if std::env::var_os("ENCORE_FINISH").is_some() {
            self.gl.finish();
        }
        let b = self.gl.lock_front()?;
        let result = self.commit(&b);
        if result.is_err() {
            self.gl.release(b.key);
        }
        result
    }

    fn commit(&mut self, b: &matte_gl::Buffer) -> Result<(), Error> {
        let i = self
            .slots
            .iter()
            .position(|s| s.key == Some(b.key))
            .or_else(|| self.slots.iter().position(|s| s.key.is_none()))
            .or_else(|| self.slots.iter().position(|s| !s.held))
            .ok_or("no free GPU slot")?;
        let slot = &mut self.slots[i];
        if slot.held {
            return Err("GBM returned a held buffer".into());
        }
        if slot.key != Some(b.key) {
            let fds = self.gl.export(b.key)?;
            let n = fds.len();
            let request = ui::AttachDmabuf {
                surface: self.surface,
                buffer_index: i as i64,
                plane_fds: (0..n as i64).collect(),
                width: b.width.into(),
                height: b.height.into(),
                fourcc: b.fourcc.into(),
                modifier: b.modifier as i64,
                offsets: b.offsets[..n].iter().copied().map(i64::from).collect(),
                pitches: b.pitches[..n].iter().copied().map(i64::from).collect(),
            };
            let planes: Vec<_> = fds.iter().map(AsFd::as_fd).collect();
            rpc::call::<_, Empty>(&mut self.connection, ui::ATTACH_DMABUF, &request, &planes)?;
            slot.key = Some(b.key);
        }
        let request = ui::Commit { surface: self.surface, buffer_index: i as i64, damage: vec![] };
        rpc::call::<_, Empty>(&mut self.connection, ui::COMMIT, &request, &[])?;
        slot.held = true;
        Ok(())
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        for i in 0..self.slots.len() {
            self.release(i);
        }
    }
}
