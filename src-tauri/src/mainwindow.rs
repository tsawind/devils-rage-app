//! The main window remembers where it was (size, position, maximised) and which
//! mapper / SeAT page you were on, so the next start goes straight back there.

use std::sync::Mutex;
use std::time::Duration;

use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, Url, Window, WindowEvent};

use crate::settings;

/// Puts the window back where it was, if that spot is still on a screen.
///
/// 19 Dec (Maggie: the app came back on the mirrored main screen after a restart, Peepshow on
/// its side screen): a maximised window goes back to the screen it was maximised on, and when
/// Windows hasn't listed every screen yet (started with Windows), it tries again for 20 s.
pub fn restore(app: &AppHandle, window: &Window) {
    if place(app, window, true) {
        RESTORED.store(true, std::sync::atomic::Ordering::SeqCst);
        return;
    }
    std::thread::spawn(|| {
        for _ in 0..20 {
            std::thread::sleep(Duration::from_secs(1));
            let placed = crate::mainthread::run(|app| app.get_window(crate::MAIN_WINDOW).map(|w| place(app, &w, false)).unwrap_or(true)).unwrap_or(false);
            if placed {
                log::info!("main window: back on its screen once Windows listed it");
                break;
            }
        }
        RESTORED.store(true, std::sync::atomic::Ordering::SeqCst);
    });
}

/// The window is back where it was (or stopped trying): only then are new spots saved, so a
/// start-up spot never overwrites the remembered one.
static RESTORED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// What to do with the window now.
#[derive(Debug, PartialEq)]
struct Spot {
    /// Put it back at its size and place from before it was maximised.
    bounds: bool,
    maximize: bool,
    /// Onto the screen it was maximised on first.
    onto_screen: bool,
    /// It's where it was (or nothing better will come).
    done: bool,
}

/// `bounds` and `max_at`: whether that spot is on a screen now, None when nothing is remembered.
///
/// 31 Dec (Dagwar: the window un-maximised and maximised once a second for 20 seconds): the spot
/// from before it was maximised was on a screen he no longer has. For a maximised window only the
/// screen it was maximised on counts, and a try that can't do better leaves the window alone.
fn spot(bounds: Option<bool>, maximized: bool, max_at: Option<bool>, first: bool) -> Spot {
    let here = if maximized { max_at.unwrap_or(true) } else { bounds.unwrap_or(true) };
    let act = here || first;
    Spot { bounds: act && bounds == Some(true), maximize: act && maximized, onto_screen: act && maximized && max_at == Some(true), done: here }
}

/// True when the window is where it was (or there's nothing remembered).
fn place(app: &AppHandle, window: &Window, first: bool) -> bool {
    let s = settings::load(app);
    let to = spot(s.main_bounds.map(|[x, y, ..]| on_a_screen(window, x, y)), s.main_maximized, s.main_max_at.map(|[x, y]| on_a_screen(window, x, y)), first);
    if let (true, Some([x, y, w, h])) = (to.bounds, s.main_bounds) {
        let _ = window.set_size(PhysicalSize::new(w.max(800) as u32, h.max(500) as u32));
        let _ = window.set_position(PhysicalPosition::new(x, y));
    }
    if let (true, Some([x, y])) = (to.onto_screen, s.main_max_at) {
        // Onto that screen first: Windows maximises on the screen the window is on.
        let _ = window.unmaximize();
        let _ = window.set_position(PhysicalPosition::new(x + 40, y + 40));
    }
    if to.maximize {
        let _ = window.maximize();
    }
    to.done
}

fn on_a_screen(window: &Window, x: i32, y: i32) -> bool {
    window
        .available_monitors()
        .map(|monitors| {
            monitors.iter().any(|m| {
                let p = m.position();
                let s = m.size();
                let (cx, cy) = (x + 60, y + 10);
                cx >= p.x && cy >= p.y && cx < p.x + s.width as i32 && cy < p.y + s.height as i32
            })
        })
        .unwrap_or(false)
}

/// What was last seen: bounds when not maximised, maximised, where it sat maximised.
type Seen = (Option<[i32; 4]>, bool, Option<[i32; 2]>);

/// Follows moves and resizes. 19 Dec: saved a couple of seconds after each change too, not
/// only on close (Windows restarting or shutting down never closes the app politely, so the
/// spot was lost). While maximised it keeps the size from before, so un-maximising next time
/// goes back to it.
pub fn remember(app: &AppHandle, window: &Window) {
    let me = window.clone();
    let seen: std::sync::Arc<Mutex<(Seen, bool)>> = std::sync::Arc::new(Mutex::new(((None, false, None), false)));
    {
        let seen = seen.clone();
        let app = app.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(2));
            if !RESTORED.load(std::sync::atomic::Ordering::SeqCst) {
                continue;
            }
            let now = {
                let mut g = seen.lock().unwrap();
                if !g.1 {
                    continue;
                }
                g.1 = false;
                g.0
            };
            save(&app, now);
        });
    }
    let app = app.clone();
    window.on_window_event(move |event| match event {
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
            let maximized = me.is_maximized().unwrap_or(false);
            let minimized = me.is_minimized().unwrap_or(false);
            if minimized {
                return;
            }
            let mut g = seen.lock().unwrap();
            let mut next = g.0;
            next.1 = maximized;
            if let Ok(p) = me.outer_position() {
                if maximized {
                    next.2 = Some([p.x, p.y]);
                } else if let Ok(s) = me.inner_size() {
                    if s.width > 0 && s.height > 0 {
                        next.0 = Some([p.x, p.y, s.width as i32, s.height as i32]);
                    }
                }
            }
            if next != g.0 {
                g.0 = next;
                g.1 = true;
            }
        }
        WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed => {
            if RESTORED.load(std::sync::atomic::Ordering::SeqCst) {
                let now = seen.lock().unwrap().0;
                save(&app, now);
            }
        }
        _ => {}
    });
}

fn save(app: &AppHandle, (bounds, maximized, max_at): Seen) {
    let mut s = settings::load(app);
    if bounds.is_some() {
        s.main_bounds = bounds;
    }
    s.main_maximized = maximized;
    if max_at.is_some() {
        s.main_max_at = max_at;
    }
    let _ = settings::save(app, &s);
}

/// A remembered page that's still fine to reopen (older builds could remember
/// a bad one).
pub fn reopenable(page: &str) -> bool {
    page.parse::<Url>().is_ok_and(|url| worth_remembering(&url))
}

/// Pages that shouldn't be reopened next time: logins, logouts, callbacks, the
/// desktop app's own pages (admin), and /app/ (the server's websocket path).
fn worth_remembering(url: &Url) -> bool {
    let path = url.path().to_ascii_lowercase();
    if path.starts_with("/app/") || path.starts_with("/desktop-app/") {
        return false;
    }
    // The mapper: only real pages are worth reopening (your map, the map list, settings…),
    // never an address the mapper only answers with data, like /map-solarsystems: a page
    // left there by a failed request showed "405 Method Not Allowed" on every start.
    if url.host_str() == Some(crate::host_of(crate::MAPPER_URL)) {
        let segments: Vec<&str> = path.trim_matches('/').split('/').filter(|s| !s.is_empty()).collect();
        let page = match segments.as_slice() {
            [] => true,
            ["maps"] | ["maps", _] => true,
            [one] => ["settings", "documentation"].contains(one),
            _ => false,
        };
        if !page {
            return false;
        }
    }
    // Your accounts and PI have their own tabs: SeAT reopens your last real SeAT page, not these
    // (nor the login steps it runs).
    if path.starts_with("/devilsrage/your-accounts")
        || path.starts_with("/devilsrage/accounts/login")
        || path.starts_with("/devilsrage/pi")
    {
        return false;
    }
    // SeAT addresses that only take a form (ticking a launch group, saving an order…): the page
    // moves on at once, but reopening one later is a GET and shows "405 Method Not Allowed".
    if url.host_str() == Some(crate::host_of(crate::SEAT_URL)) {
        let posts_only = path.starts_with("/devilsrage/account-characters/")
            || path.starts_with("/devilsrage/launch-groups")
            || path.starts_with("/devilsrage/accounts/")
            || path.ends_with(".json")
            // 8 Dec: one of the app's own pages put on SeAT's address (the 7 Dec Client tuning
            // bug left "/devilsrage/tuning.html" remembered: SeAT answered 404 every time).
            || path.ends_with(".html")
            || path.starts_with("/devilsrage/app/")
            || ["/delete", "/order", "/groups", "/corp-group", "/share", "/view-mode", "/import", "/move", "/remove", "/name", "/fits"]
                .iter()
                .any(|end| path.ends_with(end));
        if posts_only {
            return false;
        }
    }
    ![
        "login", "logout", "callback", "auth", "sso", "register", "password",
    ]
    .iter()
    .any(|word| path.contains(word))
}

/// Strips this-window-only bits the mapper adds (?as=, ?solo=).
fn clean(url: &Url) -> String {
    let mut url = url.clone();
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| k != "as" && k != "solo")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    url.set_query(None);
    if !kept.is_empty() {
        url.query_pairs_mut().extend_pairs(kept);
    }
    url.set_fragment(None);
    url.to_string()
}

/// The mapper and SeAT change pages without reloading (Inertia), so the app
/// looks at the main window's address every few seconds and keeps the latest
/// mapper / SeAT page in settings.
pub fn follow_pages(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        // What each of the main window's two pages (mapper, other pages) showed last time.
        let mut seen = [String::new(), String::new()];
        loop {
            tokio::time::sleep(Duration::from_secs(4)).await;
            // The pages' addresses are read on the main thread (mainthread.rs).
            let urls = tauri::async_runtime::spawn_blocking(|| {
                crate::mainthread::run(|app| [crate::MAPPER_VIEW, crate::PAGES_VIEW].map(|label| app.get_webview(label).and_then(|w| w.url().ok())))
            })
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
            for (i, url) in urls.into_iter().enumerate() {
                let Some(url) = url else { continue };
                if url.as_str() == seen[i] {
                    continue;
                }
                seen[i] = url.to_string();
                note_page(&app, &url);
            }
        }
    });
}

/// A page in the main window changed: a mapper page gets everyone's location; real
/// mapper / SeAT pages are remembered for next time.
fn note_page(app: &AppHandle, url: &Url) {
    let host = url.host_str().unwrap_or_default();
    if host == crate::host_of(crate::MAPPER_URL) {
        // A mapper page (re)opened: once it's listening, tell it where everyone is.
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(3)).await;
            if let Some(app) = crate::mainthread::app() {
                crate::location::resend_all(app);
                crate::scanner::announce(app);
            }
        });
    }
    // Patch 66b: Your accounts opened (or changed something): read the launch groups again.
    if host == crate::host_of(crate::SEAT_URL) && url.path().starts_with("/devilsrage/your-accounts") {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            match crate::launch::seat_refresh(app).await {
                Ok(said) => log::info!("launch groups: {said}"),
                Err(why) => log::warn!("launch groups from SeAT: {why}"),
            }
        });
    }
    if !worth_remembering(url) {
        return;
    }
    let mut s = settings::load(app);
    let page = Some(clean(url));
    if host == crate::host_of(crate::MAPPER_URL) && s.last_mapper_page != page {
        s.last_mapper_page = page;
    } else if host == crate::host_of(crate::SEAT_URL) && s.last_seat_page != page {
        s.last_seat_page = page;
    } else {
        return;
    }
    let _ = settings::save(app, &s);
}

#[cfg(test)]
mod remember_tests {
    use super::*;

    #[test]
    fn a_maximised_window_is_put_back_once() {
        // Its spot from before is on a screen that's gone: only the maximised one counts.
        assert_eq!(spot(Some(false), true, Some(true), true), Spot { bounds: false, maximize: true, onto_screen: true, done: true });
        // Its screen isn't listed yet: maximised where it is, then left alone until it is.
        assert_eq!(spot(Some(true), true, Some(false), true), Spot { bounds: true, maximize: true, onto_screen: false, done: false });
        assert_eq!(spot(Some(true), true, Some(false), false), Spot { bounds: false, maximize: false, onto_screen: false, done: false });
        assert_eq!(spot(Some(true), true, Some(true), false), Spot { bounds: true, maximize: true, onto_screen: true, done: true });
        // Not maximised, or nothing remembered.
        assert_eq!(spot(Some(false), false, None, true), Spot { bounds: false, maximize: false, onto_screen: false, done: false });
        assert!(spot(None, false, None, true).done);
        assert!(spot(None, true, None, true).done);
    }

    fn seat(path: &str) -> bool {
        worth_remembering(&Url::parse(&format!("{}{path}", crate::SEAT_URL)).unwrap())
    }

    #[test]
    fn seat_pages_are_remembered_but_form_addresses_are_not() {
        assert!(seat("/devilsrage/accounts"));
        assert!(seat("/devilsrage/spfarm"));
        assert!(!seat("/devilsrage/account-characters/12/groups"));
        assert!(!seat("/devilsrage/launch-groups/corp"));
        assert!(!seat("/devilsrage/launch-groups.json"));
        assert!(!seat("/devilsrage/accounts/order"));
        assert!(!seat("/devilsrage/your-accounts"));
        // The app's own page on SeAT's address (8 Dec: 404 on every SeAT press).
        assert!(!seat("/devilsrage/tuning.html"));
        assert!(!seat("/devilsrage/app/launch-groups.json"));
    }
}
