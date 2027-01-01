//! Windows' own window capture (Windows Graphics Capture) for the planet scan: one EVE window's
//! picture at its full size, as fast as EVE draws it, straight from the graphics card. Only the
//! inside of the window (no title bar), no mouse pointer, no yellow border where Windows allows.
//! It reads the picture Windows already composes; nothing touches the game.

use windows::core::Interface;
use windows::Graphics::Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{HMODULE, HWND, POINT, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Resource, ID3D11ShaderResourceView, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_RESOURCE_MISC_GENERATE_MIPS, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

fn why(e: windows::core::Error) -> String {
    e.message().to_string()
}

/// 29 Dec: when the last thread using Windows' capture ends, Windows takes its shared part down and
/// may unload the capture code while a piece of it is still finishing: the program goes with it.
/// Said once, this keeps it there for as long as the program runs.
fn stay_loaded() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // SAFETY: a plain call; what it hands back is kept on purpose (it's for the whole run).
        if let Err(e) = unsafe { windows::Win32::System::Com::CoIncrementMTAUsage() } {
            log::warn!("capture: couldn't keep Windows' capture code loaded: {e}");
        }
    });
}

pub struct Capture {
    hwnd: HWND,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    d3d: IDirect3DDevice,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    _item: GraphicsCaptureItem,
    size: (i32, i32),
    staging: Option<(ID3D11Texture2D, u32, u32)>,
    /// `look`: one small read-back texture per box (and one for the shrunk picture), and the
    /// texture the card shrinks the picture in.
    looks: Vec<Option<(ID3D11Texture2D, u32, u32)>>,
    shrink: Option<(ID3D11Texture2D, ID3D11ShaderResourceView, u32, u32, u32)>,
    /// Where the window's inside sits in the captured picture (x, y, width, height), looked up
    /// again every so often (the window can move between screens or change size).
    area: Option<(u32, u32, u32, u32)>,
    area_age: u32,
    /// The newest picture `freshen` found, for the next `look`.
    waiting: Option<Direct3D11CaptureFrame>,
    /// Windows draws its yellow border around the window while it's captured (Windows 10).
    pub border: bool,
}

impl Capture {
    pub fn start(handle: isize) -> Result<Capture, String> {
        // SAFETY: plain Windows calls; every object made here is owned by the Capture and released with it.
        unsafe {
            stay_loaded();
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
            let hwnd = HWND(handle as *mut core::ffi::c_void);
            let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(why)?;
            let item: GraphicsCaptureItem = interop.CreateForWindow(hwnd).map_err(why)?;
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context)).map_err(why)?;
            let device: ID3D11Device = device.ok_or("no Direct3D device")?;
            let context: ID3D11DeviceContext = context.ok_or("no Direct3D context")?;
            let dxgi: IDXGIDevice = device.cast().map_err(why)?;
            let d3d: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi).map_err(why)?.cast().map_err(why)?;
            let size = item.Size().map_err(why)?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&d3d, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size).map_err(why)?;
            let session = pool.CreateCaptureSession(&item).map_err(why)?;
            let _ = session.SetIsCursorCaptureEnabled(false);
            let border = session.SetIsBorderRequired(false).is_err();
            session.StartCapture().map_err(why)?;
            Ok(Capture { hwnd, device, context, d3d, pool, session, _item: item, size: (size.Width, size.Height), staging: None, looks: Vec::new(), shrink: None, area: None, area_age: 0, waiting: None, border })
        }
    }

    /// The window's inside within a captured picture of tw × th.
    fn inside(&mut self, tw: u32, th: u32) -> (u32, u32, u32, u32) {
        self.area_age += 1;
        if let Some(a) = self.area {
            if self.area_age < 60 && a.0 + a.2 <= tw && a.1 + a.3 <= th {
                return a;
            }
        }
        self.area_age = 0;
        let whole = (0, 0, tw, th);
        // SAFETY: plain queries on the window handle; a closed window just fails.
        let found = unsafe {
            let mut frame = RECT::default();
            let mut client = RECT::default();
            let mut origin = POINT { x: 0, y: 0 };
            if DwmGetWindowAttribute(self.hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut frame as *mut RECT as *mut core::ffi::c_void, std::mem::size_of::<RECT>() as u32).is_err() || GetClientRect(self.hwnd, &mut client).is_err() {
                None
            } else {
                let _ = ClientToScreen(self.hwnd, &mut origin);
                let x0 = (origin.x - frame.left).clamp(0, tw as i32) as u32;
                let y0 = (origin.y - frame.top).clamp(0, th as i32) as u32;
                let cw = ((client.right - client.left).max(0) as u32).min(tw - x0);
                let ch = ((client.bottom - client.top).max(0) as u32).min(th - y0);
                (cw >= 16 && ch >= 16).then_some((x0, y0, cw, ch))
            }
        };
        self.area = Some(found.unwrap_or(whole));
        self.area.unwrap()
    }

    /// The next picture (BGRA, the window's inside), or None when no new one has come yet.
    pub fn next(&mut self) -> Result<Option<(usize, usize, Vec<u8>)>, String> {
        let Ok(frame) = self.pool.TryGetNextFrame() else { return Ok(None) };
        let content = frame.ContentSize().map_err(why)?;
        if (content.Width, content.Height) != self.size {
            let _ = frame.Close();
            self.pool.Recreate(&self.d3d, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, content).map_err(why)?;
            self.size = (content.Width, content.Height);
            self.area = None;
            return Ok(None);
        }
        // SAFETY: Direct3D calls on objects owned here; the staging texture is mapped and unmapped
        // within this block and the rows are copied out before unmapping.
        let out = unsafe {
            let surface = frame.Surface().map_err(why)?;
            let access: IDirect3DDxgiInterfaceAccess = surface.cast().map_err(why)?;
            let texture: ID3D11Texture2D = access.GetInterface().map_err(why)?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            let (x0, y0, cw, ch) = self.inside(desc.Width, desc.Height);
            if self.staging.as_ref().is_none_or(|s| s.1 != cw || s.2 != ch) {
                let sd = D3D11_TEXTURE2D_DESC {
                    Width: cw,
                    Height: ch,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: desc.Format,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    MiscFlags: 0,
                };
                let mut tex = None;
                self.device.CreateTexture2D(&sd, None, Some(&mut tex)).map_err(why)?;
                self.staging = Some((tex.ok_or("no staging texture")?, cw, ch));
            }
            let staging = &self.staging.as_ref().unwrap().0;
            let area = D3D11_BOX { left: x0, top: y0, front: 0, right: x0 + cw, bottom: y0 + ch, back: 1 };
            self.context.CopySubresourceRegion(staging, 0, 0, 0, 0, &texture, 0, Some(&area));
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).map_err(why)?;
            let (w, h, pitch) = (cw as usize, ch as usize, mapped.RowPitch as usize);
            let mut out = vec![0u8; w * h * 4];
            let src = std::slice::from_raw_parts(mapped.pData as *const u8, pitch * h);
            for y in 0..h {
                out[y * w * 4..(y + 1) * w * 4].copy_from_slice(&src[y * pitch..y * pitch + w * 4]);
            }
            self.context.Unmap(staging, 0);
            (w, h, out)
        };
        let _ = frame.Close();
        Ok(Some(out))
    }
}

/// 28 Dec: what `look` read back: each box's pixels (width, height, BGRA), and the whole inside
/// shrunk on the card when asked for.
pub struct Look {
    pub boxes: Vec<(usize, usize, Vec<u8>)>,
    pub small: Option<(usize, usize, Vec<u8>)>,
}

impl Capture {
    /// Lets go of all waiting pictures but the newest.
    fn newest(&mut self) {
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            if let Some(old) = self.waiting.replace(frame) {
                let _ = old.Close();
            }
        }
    }

    /// 31 Dec: for whoever looks only once or twice a second: Windows stops at two waiting
    /// pictures, so the newest of those is as old as the last look. This makes room and waits a
    /// moment for what's on the window now.
    pub fn freshen(&mut self, wait: std::time::Duration) {
        let until = std::time::Instant::now() + wait;
        self.newest();
        while std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(10));
            self.newest();
        }
    }

    /// The newest picture, but only `boxes` of it (0–1 of the window's inside) read back from the
    /// card, and with `small` the whole inside halved there until it's at most that wide. None
    /// when the window drew nothing new.
    pub fn look(&mut self, boxes: &[crate::nativewatch::Rect], small: Option<u32>) -> Result<Option<Look>, String> {
        // The newest one: two can be waiting.
        self.newest();
        let Some(frame) = self.waiting.take() else { return Ok(None) };
        let content = frame.ContentSize().map_err(why)?;
        if (content.Width, content.Height) != self.size {
            let _ = frame.Close();
            self.pool.Recreate(&self.d3d, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, content).map_err(why)?;
            self.size = (content.Width, content.Height);
            self.area = None;
            return Ok(None);
        }
        // SAFETY: Direct3D calls on objects owned here.
        let look = unsafe {
            let access: IDirect3DDxgiInterfaceAccess = frame.Surface().map_err(why)?.cast().map_err(why)?;
            let texture: ID3D11Texture2D = access.GetInterface().map_err(why)?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            let (x0, y0, cw, ch) = self.inside(desc.Width, desc.Height);
            let mut out = Vec::with_capacity(boxes.len());
            for (i, rect) in boxes.iter().enumerate() {
                let (x, y, w, h) = rect.pixels(cw, ch);
                out.push(self.read_box(i + 1, &texture, 0, desc.Format, (x0 + x, y0 + y, w, h))?);
            }
            let small = match small {
                Some(widest) => Some(self.shrunk(&texture, desc.Format, (x0, y0, cw, ch), widest)?),
                None => None,
            };
            Look { boxes: out, small }
        };
        let _ = frame.Close();
        Ok(Some(look))
    }

    /// Copy one part of a texture (its `level`) off the card.
    unsafe fn read_box(&mut self, slot: usize, texture: &ID3D11Texture2D, level: u32, format: DXGI_FORMAT, (x, y, w, h): (u32, u32, u32, u32)) -> Result<(usize, usize, Vec<u8>), String> {
        if self.looks.len() <= slot {
            self.looks.resize_with(slot + 1, || None);
        }
        if self.looks[slot].as_ref().is_none_or(|s| s.1 != w || s.2 != h) {
            let sd = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut tex = None;
            // SAFETY: a plain creation call with a filled description.
            unsafe { self.device.CreateTexture2D(&sd, None, Some(&mut tex)) }.map_err(why)?;
            self.looks[slot] = Some((tex.ok_or("no staging texture")?, w, h));
        }
        let Some((staging, _, _)) = &self.looks[slot] else { return Err("no staging texture".into()) };
        let area = D3D11_BOX { left: x, top: y, front: 0, right: x + w, bottom: y + h, back: 1 };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: both textures are ours; the staging one is mapped, copied out row by row within
        // its pitch and height, and unmapped.
        unsafe {
            self.context.CopySubresourceRegion(staging, 0, 0, 0, 0, texture, level, Some(&area));
            self.context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).map_err(why)?;
            let (w, h, pitch) = (w as usize, h as usize, mapped.RowPitch as usize);
            let src = std::slice::from_raw_parts(mapped.pData as *const u8, pitch * (h - 1) + w * 4);
            let mut out = Vec::with_capacity(w * h * 4);
            for row in 0..h {
                out.extend_from_slice(&src[row * pitch..row * pitch + w * 4]);
            }
            self.context.Unmap(staging, 0);
            Ok((w, h, out))
        }
    }

    /// The window's inside, halved on the card until it's at most `widest` wide.
    unsafe fn shrunk(&mut self, texture: &ID3D11Texture2D, format: DXGI_FORMAT, (x, y, w, h): (u32, u32, u32, u32), widest: u32) -> Result<(usize, usize, Vec<u8>), String> {
        let mut level = 0;
        while w >> level > widest && h >> (level + 1) >= 64 {
            level += 1;
        }
        if level == 0 {
            // SAFETY: as in `read_box`.
            return unsafe { self.read_box(0, texture, 0, format, (x, y, w, h)) };
        }
        if self.shrink.as_ref().is_none_or(|s| (s.2, s.3, s.4) != (w, h, level)) {
            let td = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: level + 1,
                ArraySize: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
            };
            let (mut tex, mut view) = (None, None);
            // SAFETY: plain creation calls with a filled description.
            unsafe {
                self.device.CreateTexture2D(&td, None, Some(&mut tex)).map_err(why)?;
                let tex: &ID3D11Texture2D = tex.as_ref().ok_or("no texture to shrink in")?;
                let resource: ID3D11Resource = tex.cast().map_err(why)?;
                self.device.CreateShaderResourceView(&resource, None, Some(&mut view)).map_err(why)?;
            }
            self.shrink = Some((tex.ok_or("no texture to shrink in")?, view.ok_or("no view to shrink with")?, w, h, level));
        }
        let Some((halves, view, ..)) = self.shrink.clone() else { return Err("no texture to shrink in".into()) };
        let area = D3D11_BOX { left: x, top: y, front: 0, right: x + w, bottom: y + h, back: 1 };
        // SAFETY: our own textures on our own device; then as in `read_box`.
        unsafe {
            self.context.CopySubresourceRegion(&halves, 0, 0, 0, 0, texture, 0, Some(&area));
            self.context.GenerateMips(&view);
            self.read_box(0, &halves, level, format, (0, 0, w >> level, h >> level))
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Some(frame) = self.waiting.take() {
            let _ = frame.Close();
        }
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nativewatch::Rect;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation as f;
    use windows_sys::Win32::Graphics::Gdi as gdi;
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;

    // Inside a small screen (GitHub's is 1024×768): what's off it isn't drawn.
    const W: i32 = 800;
    const H: i32 = 600;

    /// Left half red, right half blue, a green square in the middle.
    unsafe extern "system" fn paint(hwnd: f::HWND, msg: u32, w: f::WPARAM, l: f::LPARAM) -> f::LRESULT {
        // SAFETY: a test window's own message handler: GDI objects made and freed here.
        unsafe {
            if msg == wm::WM_PAINT {
                let mut ps: gdi::PAINTSTRUCT = std::mem::zeroed();
                let dc = gdi::BeginPaint(hwnd, &mut ps);
                for (colour, rect) in [(0x0000FF, (0, 0, W / 2, H)), (0xFF0000, (W / 2, 0, W, H)), (0x00FF00, (W / 2 - 100, H / 2 - 100, W / 2 + 100, H / 2 + 100))] {
                    let brush = gdi::CreateSolidBrush(colour);
                    gdi::FillRect(dc, &f::RECT { left: rect.0, top: rect.1, right: rect.2, bottom: rect.3 }, brush);
                    gdi::DeleteObject(brush as _);
                }
                gdi::EndPaint(hwnd, &ps);
                return 0;
            }
            wm::DefWindowProcW(hwnd, msg, w, l)
        }
    }

    /// A real window captured on the card: the boxes hold what's there, and the shrunk picture
    /// is the same picture, smaller. Says so and passes where Windows can't capture (no desktop).
    #[test]
    #[ignore = "needs a Windows desktop: check.yml runs it by itself"]
    fn looks_at_a_real_window() {
        // SAFETY: a plain window of this test's own, closed at the end.
        let hwnd = unsafe {
            let class: Vec<u16> = "devils-look-test\0".encode_utf16().collect();
            let mut wc: wm::WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(paint);
            wc.lpszClassName = class.as_ptr();
            wm::RegisterClassW(&wc);
            wm::CreateWindowExW(wm::WS_EX_TOPMOST, class.as_ptr(), class.as_ptr(), wm::WS_POPUP | wm::WS_VISIBLE, 0, 0, W, H, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null())
        };
        assert!(!hwnd.is_null(), "no test window");
        let pump = || unsafe {
            let mut msg: wm::MSG = std::mem::zeroed();
            // SAFETY: this thread's own messages.
            while wm::PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, wm::PM_REMOVE) != 0 {
                wm::DispatchMessageW(&msg);
            }
        };
        pump();
        let mut capture = match Capture::start(hwnd as isize) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("LOOK TEST: skipped, Windows can't capture here: {e}");
                return;
            }
        };
        let boxes = [Rect { x: 0.05, y: 0.1, w: 0.2, h: 0.2 }, Rect { x: 0.48, y: 0.48, w: 0.04, h: 0.04 }, Rect { x: 0.75, y: 0.7, w: 0.2, h: 0.2 }];
        let since = Instant::now();
        let mut seen = None;
        while since.elapsed() < Duration::from_secs(8) {
            pump();
            // SAFETY: asks our own window to draw again.
            unsafe { gdi::InvalidateRect(hwnd, std::ptr::null(), 0) };
            if let Some(look) = capture.look(&boxes, Some(640)).expect("look") {
                seen = Some(look);
                if since.elapsed() > Duration::from_secs(1) {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // SAFETY: our own window.
        unsafe { wm::DestroyWindow(hwnd) };
        let Some(look) = seen else {
            eprintln!("LOOK TEST: skipped, no picture came (no desktop to draw on)");
            return;
        };
        let middle = |(w, h, bgra): &(usize, usize, Vec<u8>)| {
            assert_eq!(bgra.len(), w * h * 4);
            let p = (h / 2 * w + w / 2) * 4;
            [bgra[p], bgra[p + 1], bgra[p + 2]]
        };
        eprintln!("LOOK TEST: {}x{} boxes {:?}", look.small.as_ref().map_or(0, |s| s.0), look.small.as_ref().map_or(0, |s| s.1), look.boxes.iter().map(|b| (b.0, b.1, middle(b))).collect::<Vec<_>>());
        assert_eq!(look.boxes.iter().map(middle).collect::<Vec<_>>(), vec![[0, 0, 255], [0, 255, 0], [255, 0, 0]]);
        assert_eq!((look.boxes[0].0, look.boxes[0].1), (160, 120));
        let small = look.small.expect("the shrunk picture");
        assert_eq!((small.0, small.1), (400, 300));
        let at = |x: usize, y: usize| { let p = (y * small.0 + x) * 4; [small.2[p], small.2[p + 1], small.2[p + 2]] };
        assert_eq!((at(50, 50), at(200, 150), at(350, 250)), ([0, 0, 255], [0, 255, 0], [255, 0, 0]));
    }

    /// Watches that start and end one after another, each on a thread of its own with nothing else
    /// going on (the last watch ending, a client that closes under it): that crashed now and then.
    #[test]
    #[ignore = "needs a Windows desktop: check.yml runs it by itself"]
    fn comes_and_goes() {
        let mut pictures = 0u32;
        for round in 0..60 {
            pictures += std::thread::spawn(move || {
                // SAFETY: a plain window of this thread's own, closed at the end.
                let hwnd = unsafe {
                    let class: Vec<u16> = "devils-goes-test\0".encode_utf16().collect();
                    let mut wc: wm::WNDCLASSW = std::mem::zeroed();
                    wc.lpfnWndProc = Some(paint);
                    wc.lpszClassName = class.as_ptr();
                    wm::RegisterClassW(&wc);
                    wm::CreateWindowExW(wm::WS_EX_TOPMOST, class.as_ptr(), class.as_ptr(), wm::WS_POPUP | wm::WS_VISIBLE, 0, 0, W, H, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null())
                };
                let mut got = 0u32;
                let Ok(mut capture) = Capture::start(hwnd as isize) else { return 0 };
                for _ in 0..8 {
                    // SAFETY: this thread's own window and messages.
                    unsafe {
                        gdi::InvalidateRect(hwnd, std::ptr::null(), 0);
                        let mut msg: wm::MSG = std::mem::zeroed();
                        while wm::PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, wm::PM_REMOVE) != 0 {
                            wm::DispatchMessageW(&msg);
                        }
                    }
                    got += u32::from(matches!(capture.look(&[], Some(400)), Ok(Some(_))));
                    std::thread::sleep(Duration::from_millis(15));
                }
                // Every other time the client closes before its watch ends.
                if round % 2 == 0 {
                    drop(capture);
                    // SAFETY: our own window.
                    unsafe { wm::DestroyWindow(hwnd) };
                } else {
                    // SAFETY: our own window.
                    unsafe { wm::DestroyWindow(hwnd) };
                    drop(capture);
                }
                got
            })
            .join()
            .expect("a watch crashed");
        }
        eprintln!("COMES AND GOES: {pictures} pictures over 60 watches");
    }

    static SHADE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    /// The whole window in the grey of SHADE.
    unsafe extern "system" fn paint_shade(hwnd: f::HWND, msg: u32, w: f::WPARAM, l: f::LPARAM) -> f::LRESULT {
        // SAFETY: as `paint`.
        unsafe {
            if msg == wm::WM_PAINT {
                let mut ps: gdi::PAINTSTRUCT = std::mem::zeroed();
                let dc = gdi::BeginPaint(hwnd, &mut ps);
                let brush = gdi::CreateSolidBrush(SHADE.load(std::sync::atomic::Ordering::SeqCst) * 0x010101);
                gdi::FillRect(dc, &f::RECT { left: 0, top: 0, right: W, bottom: H }, brush);
                gdi::DeleteObject(brush as _);
                gdi::EndPaint(hwnd, &ps);
                return 0;
            }
            wm::DefWindowProcW(hwnd, msg, w, l)
        }
    }

    /// Recording twice a second: each picture is what's on the window then, not half a second ago;
    /// and a recording's pictures come from the card, at the window's own size.
    #[test]
    #[ignore = "needs a Windows desktop: check.yml runs it by itself"]
    fn records_what_is_there_now() {
        use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
        static WINDOW: AtomicIsize = AtomicIsize::new(0);
        static DONE: AtomicBool = AtomicBool::new(false);
        // The window draws all the time on a thread of its own, as EVE does.
        let window = std::thread::spawn(|| unsafe {
            let class: Vec<u16> = "devils-now-test\0".encode_utf16().collect();
            let mut wc: wm::WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(paint_shade);
            wc.lpszClassName = class.as_ptr();
            wm::RegisterClassW(&wc);
            // SAFETY: a plain window of this thread's own, closed at the end.
            let hwnd = wm::CreateWindowExW(wm::WS_EX_TOPMOST, class.as_ptr(), class.as_ptr(), wm::WS_POPUP | wm::WS_VISIBLE, 0, 0, W, H, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
            WINDOW.store(hwnd as isize, Ordering::SeqCst);
            while !DONE.load(Ordering::SeqCst) {
                gdi::InvalidateRect(hwnd, std::ptr::null(), 0);
                let mut msg: wm::MSG = std::mem::zeroed();
                while wm::PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, wm::PM_REMOVE) != 0 {
                    wm::DispatchMessageW(&msg);
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            wm::DestroyWindow(hwnd);
        });
        while WINDOW.load(Ordering::SeqCst) == 0 {
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut source = crate::camrec::Source::new("nobody", WINDOW.load(Ordering::SeqCst), 1920, 2);
        let (mut seen, mut late) = (0, 0);
        for n in 1..=10u32 {
            SHADE.store(n * 20, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(400));
            if let crate::camrec::Got::New(pic) = source.look() {
                assert_eq!((pic.width, pic.height), (W as u32, H as u32));
                seen += 1;
                late += u32::from(pic.bgra[0].abs_diff((n * 20) as u8) > 3);
            }
        }
        DONE.store(true, Ordering::SeqCst);
        window.join().unwrap();
        eprintln!("NOW TEST: {seen} pictures, {late} late, from the card: {}", source.on_card());
        assert!(seen >= 8, "only {seen} pictures");
        assert_eq!(late, 0);
    }

    /// Several clients watched at once: each thread captures and writes its own clips, starting and
    /// stopping them, while a window comes and goes.
    #[test]
    #[ignore = "needs a Windows desktop: check.yml runs it by itself"]
    fn several_at_once() {
        // SAFETY: a plain window of this test's own, closed at the end.
        let hwnd = unsafe {
            let class: Vec<u16> = "devils-many-test\0".encode_utf16().collect();
            let mut wc: wm::WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(paint);
            wc.lpszClassName = class.as_ptr();
            wm::RegisterClassW(&wc);
            wm::CreateWindowExW(wm::WS_EX_TOPMOST, class.as_ptr(), class.as_ptr(), wm::WS_POPUP | wm::WS_VISIBLE, 0, 0, W, H, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null())
        };
        let handle = hwnd as isize;
        let watchers: Vec<_> = (0..4)
            .map(|n| {
                std::thread::spawn(move || {
                    let (mut pictures, mut clips) = (0u32, 0u32);
                    for round in 0..3 {
                        let Ok(mut capture) = Capture::start(handle) else { return (pictures, clips) };
                        let file = std::env::temp_dir().join(format!("devils-many-{}-{n}-{round}.mp4", std::process::id()));
                        let mut mp4 = crate::mfrec::Mp4::create(&file, 400, 300, 5, crate::mfrec::Codec::H264, false).ok();
                        for _ in 0..20 {
                            if let Ok(Some(look)) = capture.look(&[Rect { x: 0.1, y: 0.1, w: 0.2, h: 0.2 }], Some(400)) {
                                pictures += 1;
                                if let (Some(m), Some((w, _, bgra))) = (mp4.as_mut(), look.small) {
                                    m.picture(&bgra, w as u32).expect("a picture");
                                }
                            }
                            std::thread::sleep(Duration::from_millis(40));
                        }
                        if let Some(m) = mp4.take() {
                            clips += u32::from(m.finish().is_ok());
                        }
                        let _ = std::fs::remove_file(&file);
                    }
                    (pictures, clips)
                })
            })
            .collect();
        while watchers.iter().any(|w| !w.is_finished()) {
            // SAFETY: this thread's own window and messages.
            unsafe {
                gdi::InvalidateRect(hwnd, std::ptr::null(), 0);
                let mut msg: wm::MSG = std::mem::zeroed();
                while wm::PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, wm::PM_REMOVE) != 0 {
                    wm::DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        // SAFETY: our own window.
        unsafe { wm::DestroyWindow(hwnd) };
        let done: Vec<(u32, u32)> = watchers.into_iter().map(|w| w.join().expect("a watcher crashed")).collect();
        eprintln!("MANY TEST: (pictures, clips) per watcher {done:?}");
        assert!(done.iter().all(|(pictures, _)| *pictures > 0));
    }

    /// A clip as the watching writes it: H.264, 5 a second, and the file is a finished MP4.
    #[test]
    #[ignore = "needs Windows' encoder: check.yml runs it by itself"]
    fn writes_a_clip() {
        let file = std::env::temp_dir().join(format!("devils-clip-test-{}.mp4", std::process::id()));
        let mut mp4 = match crate::mfrec::Mp4::create(&file, 959, 512, 5, crate::mfrec::Codec::H264, false) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("CLIP TEST: skipped, no encoder here: {e}");
                return;
            }
        };
        for n in 0..25u8 {
            mp4.picture(&vec![n * 10; 959 * 512 * 4], 959).expect("a picture");
        }
        mp4.finish().expect("finished");
        // And the highlights can cut it (mp4cut.rs): 2 of its 5 seconds or more, from a whole picture.
        let piece = crate::mp4cut::Piece::read(&file).expect("its index");
        assert!((piece.seconds - 5.0).abs() < 0.3, "{}", piece.seconds);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        assert!(piece.started.abs_diff(now) < 120, "started {} now {now}", piece.started);
        let part = file.with_extension("part.mp4");
        let (_, seconds) = crate::mp4cut::join(&[crate::mp4cut::Cut { piece: &piece, from: 2.0, to: 4.0 }], &part, now).expect("a cut");
        eprintln!("CUT TEST: {seconds} s");
        assert!((2.0..=4.1).contains(&seconds));
        let _ = std::fs::remove_file(&part);
        let bytes = std::fs::read(&file).expect("the file");
        let _ = std::fs::remove_file(&file);
        eprintln!("CLIP TEST: {} bytes", bytes.len());
        assert_eq!(&bytes[4..8], b"ftyp");
        assert!(bytes.windows(4).any(|w| w == b"moov"), "not finished");
    }
}
