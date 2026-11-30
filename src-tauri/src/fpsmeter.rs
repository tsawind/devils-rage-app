//! 28 Nov: how many frames each EVE client draws per second, for the client power test page and
//! the frame-rate limiter (clientpower.rs).
//!
//! Counted with Windows Graphics Capture, like the planet scan: Windows hands over one frame each
//! time the client presents a new picture. The pictures aren't read or kept (each is closed at
//! once, into a tiny frame pool), so this is a counter, not a recording. Nothing in EVE is read
//! or changed. One Direct3D device is shared by every counter, on one thread of its own.

use std::collections::HashMap;
use std::sync::Mutex;

/// The windows to count (client window handles), set by clientpower.rs.
static WANT: Mutex<Vec<isize>> = Mutex::new(Vec::new());
/// The last full second's frame rate per window handle.
static RATES: Mutex<Option<HashMap<isize, f32>>> = Mutex::new(None);
/// 30 Nov: windows the switch-speed test counts too (clientpower's `watch` replaces WANT each look).
static ALSO: Mutex<Vec<isize>> = Mutex::new(Vec::new());
/// When each counted window last drew a new frame (to within 5 ms).
static LAST: Mutex<Option<HashMap<isize, std::time::Instant>>> = Mutex::new(None);
static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Count these windows (and stop counting any other).
pub fn watch(handles: &[isize]) {
    {
        let mut want = WANT.lock().unwrap();
        if want.as_slice() != handles {
            *want = handles.to_vec();
        }
    }
    if !handles.is_empty() && !STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        let _ = std::thread::Builder::new().name("fps-meter".into()).spawn(imp::run);
    }
}

/// Count these windows as well as clientpower's (the switch-speed test); empty to stop.
pub fn also(handles: &[isize]) {
    *ALSO.lock().unwrap() = handles.to_vec();
    if !handles.is_empty() && !STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        let _ = std::thread::Builder::new().name("fps-meter".into()).spawn(imp::run);
    }
}

/// When this window last drew a new frame (None: not counted).
pub fn last_frame(handle: isize) -> Option<std::time::Instant> {
    LAST.lock().unwrap().as_ref().and_then(|l| l.get(&handle).copied())
}

#[cfg_attr(not(windows), allow(dead_code))]
fn drew(handle: isize, at: std::time::Instant) {
    LAST.lock().unwrap().get_or_insert_with(HashMap::new).insert(handle, at);
}

/// Frames per second this window drew over the last second (None: not counted yet).
pub fn fps(handle: isize) -> Option<f32> {
    RATES.lock().unwrap().as_ref().and_then(|r| r.get(&handle).copied())
}

fn publish(rates: HashMap<isize, f32>) {
    *RATES.lock().unwrap() = Some(rates);
}

fn wanted() -> Vec<isize> {
    let mut want = WANT.lock().unwrap().clone();
    for h in ALSO.lock().unwrap().iter() {
        if !want.contains(h) {
            want.push(*h);
        }
    }
    want
}

#[cfg(windows)]
mod imp {
    use std::collections::HashMap;
    use std::time::{Duration, Instant};
    use windows::core::Interface;
    use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
    use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
    use windows::Graphics::DirectX::DirectXPixelFormat;
    use windows::Graphics::SizeInt32;
    use windows::Win32::Foundation::{HMODULE, HWND};
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::{D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION};
    use windows::Win32::Graphics::Dxgi::IDXGIDevice;
    use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
    use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

    struct Counter {
        pool: Direct3D11CaptureFramePool,
        session: GraphicsCaptureSession,
        _item: GraphicsCaptureItem,
        frames: u32,
    }

    impl Drop for Counter {
        fn drop(&mut self) {
            let _ = self.session.Close();
            let _ = self.pool.Close();
        }
    }

    fn device() -> windows::core::Result<IDirect3DDevice> {
        // SAFETY: plain Direct3D set-up; the device lives as long as the counting thread.
        unsafe {
            let mut device: Option<ID3D11Device> = None;
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, None)?;
            let device = device.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
            let dxgi: IDXGIDevice = device.cast()?;
            CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()
        }
    }

    fn counter(d3d: &IDirect3DDevice, handle: isize) -> windows::core::Result<Counter> {
        // SAFETY: Windows Graphics Capture for one window; the objects are owned by the Counter.
        unsafe {
            let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
            let item: GraphicsCaptureItem = interop.CreateForWindow(HWND(handle as *mut core::ffi::c_void))?;
            // A tiny pool: only the arrival of each frame matters, not its picture.
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(d3d, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, SizeInt32 { Width: 16, Height: 16 })?;
            let session = pool.CreateCaptureSession(&item)?;
            let _ = session.SetIsCursorCaptureEnabled(false);
            let _ = session.SetIsBorderRequired(false);
            session.StartCapture()?;
            Ok(Counter { pool, session, _item: item, frames: 0 })
        }
    }

    pub fn run() {
        // SAFETY: this thread's own WinRT start.
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        let d3d = match device() {
            Ok(d) => d,
            Err(err) => {
                log::warn!("frame counter: no Direct3D device ({err})");
                super::STARTED.store(false, std::sync::atomic::Ordering::SeqCst);
                return;
            }
        };
        let mut counters: HashMap<isize, Counter> = HashMap::new();
        let mut failed: HashMap<isize, Instant> = HashMap::new();
        let mut second = Instant::now();
        let mut idle_since: Option<Instant> = None;
        loop {
            std::thread::sleep(Duration::from_millis(5));
            if second.elapsed() >= Duration::from_secs(1) {
                let elapsed = second.elapsed().as_secs_f32();
                second = Instant::now();
                let want = super::wanted();
                counters.retain(|h, _| want.contains(h));
                failed.retain(|h, at| want.contains(h) && at.elapsed() < Duration::from_secs(10));
                for h in &want {
                    if !counters.contains_key(h) && !failed.contains_key(h) {
                        match counter(&d3d, *h) {
                            Ok(c) => {
                                counters.insert(*h, c);
                            }
                            Err(err) => {
                                log::info!("frame counter: can't count window {h}: {err}");
                                failed.insert(*h, Instant::now());
                            }
                        }
                    }
                }
                let rates: HashMap<isize, f32> = counters.iter_mut().map(|(h, c)| (*h, std::mem::take(&mut c.frames) as f32 / elapsed)).collect();
                super::publish(rates);
                // Nothing wanted for a minute: stop the thread (watch() starts it again).
                if want.is_empty() {
                    let since = *idle_since.get_or_insert_with(Instant::now);
                    if since.elapsed() > Duration::from_secs(60) {
                        super::STARTED.store(false, std::sync::atomic::Ordering::SeqCst);
                        return;
                    }
                } else {
                    idle_since = None;
                }
            }
            for (h, c) in counters.iter_mut() {
                let mut got = false;
                while let Ok(frame) = c.pool.TryGetNextFrame() {
                    c.frames += 1;
                    got = true;
                    let _ = frame.Close();
                }
                if got {
                    super::drew(*h, Instant::now());
                }
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn run() {
        super::STARTED.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}
