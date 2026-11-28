//! 28 Nov: previews drawn by the graphics card. Before, each preview asked for its client's
//! picture a few times a second: the app grabbed it, made a JPEG and the preview page drew it
//! (about 20% of the CPU with 33 clients). Now Windows' own live thumbnail (DWM, as EVE-O
//! Preview uses) is drawn into a plain window right under each preview window; the preview window
//! stays on top, see-through, for the name, the frame, the squares and the clicks.
//!
//! Nothing is read from EVE: Windows composes the thumbnail itself, on the graphics card.
//! When a thumbnail can't be made, the preview falls back to the old pictures.

use std::collections::HashMap;
use std::sync::Mutex;

/// One preview's thumbnail: the window under the preview, and what it shows.
#[derive(Debug, Clone, Copy)]
struct Host {
    host: isize,
    thumb: isize,
    source: isize,
    /// Last placement and look (to skip unchanged updates).
    rect: (i32, i32, i32, i32),
    shown: bool,
    opacity: u8,
    src_size: (i32, i32),
}

/// Preview window label → its thumbnail.
static HOSTS: Mutex<Option<HashMap<String, Host>>> = Mutex::new(None);
/// Labels whose thumbnail couldn't be made (they use the old pictures).
static FAILED: Mutex<Option<std::collections::HashSet<String>>> = Mutex::new(None);

/// Whether this preview has a thumbnail: Some(true) yes, Some(false) no (use pictures), None not
/// decided yet.
pub fn state(label: &str) -> Option<bool> {
    if HOSTS.lock().unwrap().as_ref().is_some_and(|h| h.contains_key(label)) {
        return Some(true);
    }
    if FAILED.lock().unwrap().as_ref().is_some_and(|f| f.contains(label)) {
        return Some(false);
    }
    None
}

/// This preview uses pictures (no client window to show yet, or thumbnails are off).
pub fn no_thumb(label: &str) {
    failed(label);
}

fn failed(label: &str) {
    FAILED.lock().unwrap().get_or_insert_with(Default::default).insert(label.to_string());
}

/// Make the thumbnail for a preview window (`overlay`) showing EVE window `source`. Call on the
/// main thread (the window under it must belong to it).
pub fn attach(label: &str, overlay: isize, source: isize) {
    match imp::create(overlay, source) {
        Some((host, thumb)) => {
            HOSTS.lock().unwrap().get_or_insert_with(HashMap::new).insert(
                label.to_string(),
                Host { host, thumb, source, rect: (0, 0, 0, 0), shown: false, opacity: 0, src_size: (0, 0) },
            );
            if let Some(f) = FAILED.lock().unwrap().as_mut() {
                f.remove(label);
            }
        }
        None => {
            log::info!("previews: no graphics-card thumbnail for {label}: using pictures");
            failed(label);
        }
    }
}

/// Remove a preview's thumbnail (its window closed). Any thread.
pub fn detach(label: &str) {
    let gone = HOSTS.lock().unwrap().as_mut().and_then(|h| h.remove(label));
    if let Some(h) = gone {
        imp::destroy(h.host, h.thumb);
    }
    if let Some(f) = FAILED.lock().unwrap().as_mut() {
        f.remove(label);
    }
}

/// Keep every thumbnail under its preview: same place and size, shown when it's shown, its
/// opacity, and the client's window (a new one when the client's window changed). `previews`:
/// (label, preview window handle, client window handle now, opacity 0–1). Labels not listed
/// lose their thumbnail.
pub fn sync(previews: &[(String, isize, Option<isize>, f64)]) {
    let mut guard = HOSTS.lock().unwrap();
    let hosts = guard.get_or_insert_with(HashMap::new);
    let stale: Vec<String> = hosts.keys().filter(|l| !previews.iter().any(|p| &p.0 == *l)).cloned().collect();
    for label in stale {
        if let Some(h) = hosts.remove(&label) {
            imp::destroy(h.host, h.thumb);
        }
    }
    for (label, overlay, source, opacity) in previews {
        let Some(h) = hosts.get_mut(label) else { continue };
        if let Some(src) = source.filter(|s| *s != h.source) {
            if let Some(thumb) = imp::retarget(h.host, h.thumb, src) {
                h.thumb = thumb;
                h.source = src;
                h.src_size = (0, 0);
                h.rect = (0, 0, 0, 0);
            }
        }
        let (rect, shown) = imp::placement(*overlay);
        let src_size = imp::client_size(h.source);
        // dev.311: no picture to show (its client closed or is minimized): no host either, or
        // it's a black box on screen (28 Nov: dead previews left black boxes over a client).
        let shown = shown && src_size.0 > 0 && src_size.1 > 0;
        let alpha = (opacity.clamp(0.05, 1.0) * 255.0).round() as u8;
        if rect != h.rect || shown != h.shown {
            imp::place(h.host, *overlay, rect, shown);
        }
        if rect != h.rect || src_size != h.src_size || alpha != h.opacity || shown != h.shown {
            imp::show_thumb(h.thumb, (rect.2, rect.3), src_size, alpha, shown);
        }
        h.rect = rect;
        h.shown = shown;
        h.opacity = alpha;
        h.src_size = src_size;
    }
}

/// Where the picture goes inside a box of `boxed` for a source of `src`: as big as fits, centred
/// (like the old pictures' "contain").
pub fn contain(boxed: (i32, i32), src: (i32, i32)) -> (i32, i32, i32, i32) {
    let (bw, bh) = (boxed.0.max(1), boxed.1.max(1));
    if src.0 <= 0 || src.1 <= 0 {
        return (0, 0, bw, bh);
    }
    let scale = (bw as f64 / src.0 as f64).min(bh as f64 / src.1 as f64);
    let (w, h) = ((src.0 as f64 * scale).round() as i32, (src.1 as f64 * scale).round() as i32);
    ((bw - w) / 2, (bh - h) / 2, (bw - w) / 2 + w, (bh - h) / 2 + h)
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Dwm::{DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties, DWM_THUMBNAIL_PROPERTIES};
    use windows_sys::Win32::Graphics::Gdi::{GetStockObject, BLACK_BRUSH};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowRect, IsWindowVisible, PostMessageW, RegisterClassW, SetWindowPos, ShowWindow, SWP_ASYNCWINDOWPOS, SWP_HIDEWINDOW,
        SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WM_CLOSE, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    const TNP_RECTDESTINATION: u32 = 0x1;
    const TNP_OPACITY: u32 = 0x4;
    const TNP_VISIBLE: u32 = 0x8;
    const TNP_SOURCECLIENTAREAONLY: u32 = 0x10;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> isize;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn class() -> Vec<u16> {
        static REGISTERED: std::sync::Once = std::sync::Once::new();
        let name = wide("DevilsRagePreviewThumb");
        REGISTERED.call_once(|| {
            // SAFETY: registers a plain window class (default handler, black background).
            unsafe {
                let wc = WNDCLASSW {
                    style: 0,
                    lpfnWndProc: Some(DefWindowProcW),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: GetModuleHandleW(std::ptr::null()) as _,
                    hIcon: std::ptr::null_mut(),
                    hCursor: std::ptr::null_mut(),
                    hbrBackground: GetStockObject(BLACK_BRUSH) as _,
                    lpszMenuName: std::ptr::null(),
                    lpszClassName: name.as_ptr(),
                };
                RegisterClassW(&wc);
            }
        });
        name
    }

    fn hwnd(h: isize) -> HWND {
        HWND(h as *mut core::ffi::c_void)
    }

    pub fn create(overlay: isize, source: isize) -> Option<(isize, isize)> {
        let class = class();
        let (rect, _) = placement(overlay);
        // SAFETY: a plain tool window of ours; destroyed in `destroy`.
        let host = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TRANSPARENT,
                class.as_ptr(),
                std::ptr::null(),
                WS_POPUP,
                rect.0,
                rect.1,
                rect.2.max(1),
                rect.3.max(1),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                GetModuleHandleW(std::ptr::null()) as _,
                std::ptr::null(),
            )
        } as isize;
        if host == 0 {
            return None;
        }
        // SAFETY: both windows exist; DWM draws the source's live picture into `host`.
        match unsafe { DwmRegisterThumbnail(hwnd(host), hwnd(source)) } {
            Ok(thumb) => Some((host, thumb as isize)),
            Err(err) => {
                log::info!("previews: DwmRegisterThumbnail failed: {err}");
                // SAFETY: our own window.
                unsafe { DestroyWindow(host as _) };
                None
            }
        }
    }

    /// Point an existing thumbnail at another EVE window.
    pub fn retarget(host: isize, thumb: isize, source: isize) -> Option<isize> {
        // SAFETY: our own thumbnail and window; the new source is an EVE window.
        unsafe {
            let _ = DwmUnregisterThumbnail(thumb as _);
            DwmRegisterThumbnail(hwnd(host), hwnd(source)).ok().map(|t| t as isize)
        }
    }

    pub fn destroy(host: isize, thumb: isize) {
        // SAFETY: our own thumbnail; the window is closed on its own thread.
        unsafe {
            let _ = DwmUnregisterThumbnail(thumb as _);
            ShowWindow(host as _, SW_HIDE);
            PostMessageW(host as _, WM_CLOSE, 0, 0);
        }
    }

    /// The preview window's (x, y, width, height) on screen and whether it's showing.
    pub fn placement(overlay: isize) -> ((i32, i32, i32, i32), bool) {
        let mut r = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: plain queries on our own preview window.
        let (ok, shown) = unsafe { (GetWindowRect(overlay as _, &mut r) != 0, IsWindowVisible(overlay as _) != 0) };
        if !ok {
            return ((0, 0, 0, 0), false);
        }
        ((r.left, r.top, r.right - r.left, r.bottom - r.top), shown)
    }

    pub fn client_size(source: isize) -> (i32, i32) {
        let mut r = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: a plain query on the EVE window.
        if unsafe { GetClientRect(source as _, &mut r) } == 0 {
            return (0, 0);
        }
        (r.right - r.left, r.bottom - r.top)
    }

    /// The thumbnail's window: right under the preview, same place and size.
    pub fn place(host: isize, overlay: isize, rect: (i32, i32, i32, i32), shown: bool) {
        let flags = SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS | if shown { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
        // SAFETY: our own windows; placed under the preview window in the stacking order.
        unsafe { SetWindowPos(host as _, overlay as _, rect.0, rect.1, rect.2.max(1), rect.3.max(1), flags) };
    }

    pub fn show_thumb(thumb: isize, boxed: (i32, i32), src: (i32, i32), opacity: u8, shown: bool) {
        let (l, t, r, b) = super::contain(boxed, src);
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: TNP_RECTDESTINATION | TNP_OPACITY | TNP_VISIBLE | TNP_SOURCECLIENTAREAONLY,
            rcDestination: RECT { left: l, top: t, right: r, bottom: b },
            rcSource: RECT::default(),
            opacity,
            fVisible: shown.into(),
            fSourceClientAreaOnly: true.into(),
        };
        // SAFETY: our own thumbnail and a correctly filled struct.
        let _ = unsafe { DwmUpdateThumbnailProperties(thumb as _, &props) };
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn create(_overlay: isize, _source: isize) -> Option<(isize, isize)> {
        None
    }
    pub fn retarget(_host: isize, _thumb: isize, _source: isize) -> Option<isize> {
        None
    }
    pub fn destroy(_host: isize, _thumb: isize) {}
    pub fn placement(_overlay: isize) -> ((i32, i32, i32, i32), bool) {
        ((0, 0, 0, 0), false)
    }
    pub fn client_size(_source: isize) -> (i32, i32) {
        (0, 0)
    }
    pub fn place(_host: isize, _overlay: isize, _rect: (i32, i32, i32, i32), _shown: bool) {}
    pub fn show_thumb(_thumb: isize, _boxed: (i32, i32), _src: (i32, i32), _opacity: u8, _shown: bool) {}
}

#[cfg(test)]
mod tests {
    use super::contain;

    #[test]
    fn pictures_fit_and_centre() {
        // 4:3 client in a 16:9 box: full height, bars left and right.
        assert_eq!(contain((160, 90), (1024, 768)), (20, 0, 140, 90));
        // Same shape: fills it.
        assert_eq!(contain((320, 240), (1024, 768)), (0, 0, 320, 240));
        // Unknown source size: the whole box.
        assert_eq!(contain((100, 50), (0, 0)), (0, 0, 100, 50));
    }
}
