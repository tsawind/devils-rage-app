use tauri::{
    webview::{Color, NewWindowResponse, PageLoadEvent, WebviewBuilder},
    window::WindowBuilder,
    AppHandle, LogicalPosition, LogicalSize, Manager, Url, Webview, WebviewUrl, Window,
    WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_opener::OpenerExt;

mod appconfig;
mod blue;
// 20 Nov: lossless .dat reading and writing; 7 Dec: adding, changing, removing and copying
// values with shared objects kept right (the settings-file writer; not used by pages yet).
#[allow(dead_code)]
mod blueraw;
mod arrange;
mod audiodetect;
mod bar;
mod camrec;
mod clientkeys;
mod clientpower;
mod fpsmeter;
mod soundcheck;
mod capture;
mod chatlog;
mod clientbar;
mod clientboxes;
// 7 Dec: the client bars drawn natively (no web page per client).
mod nativebar;
mod nativepreview;
mod tidy;
// 7 Dec: recordings as H.265 / H.264 MP4 from the graphics card (Media Foundation).
mod mfrec;
mod mp4cut;
mod nativewatch;
// 7 Dec: Your accounts kept on this PC (Peepshow's folder), the master both programs change.
mod youraccounts;
// 7 Dec: one save file of everything, to carry to another PC.
mod safefile;
mod savefile;
// 7 Dec: the Devils app's own key for SeAT and what it does with it.
mod seatapi;
mod windowfix;
mod startline;
mod clientwindows;
mod clipboard;
mod cycle;
mod groupsetup;
mod highlights;
mod incognito;
// `deduce` is kept for the profile-folder cleanup (which account each folder belongs to).
#[allow(dead_code)]
mod pcaccounts;
mod eveptemplates;
mod launcherintel;
mod launch;
mod link;
mod parts;
mod samesetup;
mod lastlogin;
mod launchergroup;
mod pctune;
mod clientaudio;
mod commands;
mod clienttools;
mod devrec;
mod replay;
mod sessions;
mod mailbox;
mod mainthread;
mod shared;
mod eveapps;
mod localmapper;
mod location;
mod mainwindow;
mod parsec;
mod pedalhold;
mod piscan;
mod planetscan;
mod previews;
mod previewgpu;
mod previewtools;
mod placeclients;
mod profiles;
mod snapshots;
mod scanner;
mod seatsync;
mod settings;
mod simulator;
mod setups;
mod tray;
mod tuning;
#[cfg(desktop)]
mod updates;

/// Our sites. Phase 0 step 3 makes these settings (live / test servers).
pub const MAPPER_URL: &str = "https://devilsrage.duckdns.org";
pub const SEAT_URL: &str = "https://seatdevilsrage.duckdns.org";

/// Patch 126: every request names the app. SeAT records a User-Agent when it logs someone back
/// in from the remembered cookie, and failed with a 500 when there was none.
pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder().user_agent(concat!("DevilsRage-App/", env!("CARGO_PKG_VERSION"))).build().unwrap_or_default()
}

/// Sites that may open new windows inside the app (logins included).
/// Anything else a page opens in a new window goes to the normal browser.
const IN_APP_HOSTS: &[&str] = &[
    "devilsrage.duckdns.org",
    "seatdevilsrage.duckdns.org",
    "login.eveonline.com",
    "discord.com",
];

/// Our sites and the logins they use stay in the app; EVE's login can hop between
/// eveonline.com addresses, and Discord's between discord.com / discordapp.com.
fn in_app_host(host: &str) -> bool {
    IN_APP_HOSTS.contains(&host)
        || host.ends_with(".eveonline.com")
        || host == "discordapp.com"
        || host.ends_with(".discord.com")
}

/// Whether `url` belongs in the mapper's own page ("main"): any mapper page except the
/// app's admin page, which opens with the app's other pages.
fn is_mapper_page(url: &Url) -> bool {
    is_mapper(url) && !url.path().starts_with("/desktop-app/")
}

/// The corp's mapper, or the one on this PC (localmapper.rs).
pub(crate) fn is_mapper(url: &Url) -> bool {
    url.host_str() == Some(host_of(MAPPER_URL)) || localmapper::is_ours(url)
}

/// Where a page in the main window may go (`me` = "main" or "pages"). The mapper stays in
/// "main" and everything else of ours in "pages": a link from one to the other goes to the
/// other page (shown), so the mapper is never unloaded by a trip to SeAT or Settings. Logins
/// stay where they started. A plain link to anywhere else opens in the normal browser
/// instead of replacing the page in the app, where there's no Back button.
fn main_view_may_go(app: &AppHandle, me: &str, url: &Url) -> bool {
    match url.scheme() {
        "http" | "https" => {}
        // tauri://, about:blank, data:, blob: ... the app's own and the page's own.
        _ => return true,
    }
    let host = url.host_str().unwrap_or_default();
    let ours = host == "tauri.localhost" || host == "localhost" || in_app_host(host) || localmapper::is_ours(url);
    if !ours {
        open_in_browser(app, me, url.as_str());
        return false;
    }
    let belongs = if is_mapper_page(url) {
        MAPPER_VIEW
    } else if let Some(kept) = kept_view_for(url) {
        kept
    } else if is_kept_view(me) && host == host_of(SEAT_URL) {
        // SeAT's sign-in (and anything else on SeAT) carries on where it started, so signing in
        // from the PI page comes back to it.
        return true;
    } else if host == host_of(SEAT_URL) || host == "tauri.localhost" || host == "localhost" || host == host_of(MAPPER_URL) {
        PAGES_VIEW
    } else {
        // EVE / Discord logins: wherever they were started.
        return true;
    };
    if belongs == me {
        return true;
    }
    let url = url.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(app) = mainthread::app() {
            go(app, url)
        }
    });
    false
}

/// Name of the log file in the app's log folder
/// (Windows: %LOCALAPPDATA%\com.tsawind.devilsrage\logs\devils-rage.log).
pub const LOG_NAME: &str = "devils-rage";

/// A page bundled with the app (ui/...).
fn app_url(page: &str) -> Url {
    #[cfg(windows)]
    let base = "http://tauri.localhost/";
    #[cfg(not(windows))]
    let base = "tauri://localhost/";
    format!("{base}{page}").parse().expect("valid app url")
}

/// The start screen (ui/index.html).
fn home_url() -> Url {
    app_url("index.html")
}

fn host_of(url: &str) -> &str {
    url.trim_start_matches("https://")
        .split('/')
        .next()
        .unwrap_or(url)
}

/// Where "Mapper" / "SeAT" go: the page you were last on there (your map),
/// or the site's front page the first time.
fn site_url(app: &AppHandle, site: &str) -> Option<Url> {
    let s = settings::load(app);
    let (root, last) = match site {
        "mapper" => (MAPPER_URL, s.last_mapper_page),
        "seat" => (SEAT_URL, s.last_seat_page),
        "accounts" => return format!("{SEAT_URL}/devilsrage/your-accounts").parse().ok(),
        "pi" => return format!("{SEAT_URL}/devilsrage/pi").parse().ok(),
        _ => return None,
    };
    last.filter(|page| mainwindow::reopenable(page))
        .and_then(|page| page.parse::<Url>().ok())
        .filter(|url| url.host_str() == Some(host_of(root)))
        .or_else(|| root.parse().ok())
}

/// The main window (label "app"): the slim bar on top, the page below.
pub const MAIN_WINDOW: &str = "app";
/// Height of the slim bar, in logical pixels.
const BAR_HEIGHT: f64 = 30.0;

/// The main window holds two pages under the bar, one shown at a time like browser tabs:
/// the mapper ("main", only ever a mapper page, so it stays loaded while you're elsewhere and
/// its pop-outs keep working) and the app's other pages ("pages": start screen, settings,
/// SeAT, Your accounts, PI, admin).
pub const MAPPER_VIEW: &str = "main";
pub const PAGES_VIEW: &str = "pages";
/// 18 Dec (Tsa: the PI tab is sluggish; Your accounts should open straight away and sync in the
/// background): PI and Your accounts each keep their own page loaded under the bar, hidden
/// while you're elsewhere, so opening them is instant; a hidden one is reloaded quietly when it's
/// older than KEPT_FRESH (never while you're looking at it). (label, SeAT path, bar site)
pub const KEPT_VIEWS: [(&str, &str, &str); 2] = [("pi", "/devilsrage/pi", "pi"), ("accounts", "/devilsrage/your-accounts", "accounts")];
/// Every page under the bar.
const ALL_VIEWS: [&str; 4] = [MAPPER_VIEW, PAGES_VIEW, KEPT_VIEWS[0].0, KEPT_VIEWS[1].0];
/// How old a hidden kept page may get before it's reloaded in the background.
const KEPT_FRESH: std::time::Duration = std::time::Duration::from_secs(15 * 60);
/// When each kept page last finished loading.
static KEPT_LOADED: std::sync::Mutex<[Option<std::time::Instant>; 2]> = std::sync::Mutex::new([None, None]);

/// 24 Dec: measures a page once it has settled (navigation timing, what it fetched, long tasks
/// that froze it, a map's systems drawn) and tells the app (signal /page-timing), which logs it.
const PAGE_TIMING_JS: &str = r#"(() => {
  if (window.__drTiming) return; window.__drTiming = true;
  let longMs = 0, longN = 0;
  try { new PerformanceObserver((l) => { for (const e of l.getEntries()) { longMs += e.duration; longN++; } }).observe({ type: 'longtask', buffered: true }); } catch (e) {}
  setTimeout(() => {
    try {
      const n = performance.getEntriesByType('navigation')[0] || {};
      const res = performance.getEntriesByType('resource');
      const kb = Math.round(res.reduce((a, r) => a + (r.transferSize || 0), 0) / 1024);
      const cached = res.filter((r) => r.transferSize === 0 && r.decodedBodySize > 0).length;
      const q = new URLSearchParams({
        page: location.pathname.slice(0, 80),
        ttfb: Math.round(n.responseStart || 0), dom: Math.round(n.domContentLoadedEventEnd || 0), load: Math.round(n.loadEventEnd || 0),
        html_kb: Math.round((n.transferSize || 0) / 1024), fetched: res.length, cached, kb,
        long_ms: Math.round(longMs), long_n: longN, nodes: document.getElementsByTagName('*').length,
        mem_mb: performance.memory ? Math.round(performance.memory.usedJSHeapSize / 1048576) : -1,
      });
      window.open('https://dr-app.invalid/page-timing?' + q.toString(), '_blank');
    } catch (e) {}
  }, 8000);
})();"#;

/// The kept page (PI, Your accounts) a SeAT address is, if any.
fn kept_view_for(url: &Url) -> Option<&'static str> {
    if url.host_str() != Some(host_of(SEAT_URL)) {
        return None;
    }
    let path = url.path().trim_end_matches('/');
    KEPT_VIEWS.iter().find(|(_, kept, _)| path == *kept).map(|(label, _, _)| *label)
}

fn is_kept_view(label: &str) -> bool {
    KEPT_VIEWS.iter().any(|(l, _, _)| *l == label)
}

/// Which page under the bar an address of ours opens in.
fn view_for(url: &Url) -> &'static str {
    if is_mapper_page(url) {
        MAPPER_VIEW
    } else {
        kept_view_for(url).unwrap_or(PAGES_VIEW)
    }
}

/// Which of the two is showing.
static SHOWN: std::sync::Mutex<&'static str> = std::sync::Mutex::new(PAGES_VIEW);

/// The mapper's page in the main window (live location, scans and pop-outs go here).
pub fn main_view(app: &AppHandle) -> Option<Webview> {
    app.get_webview(MAPPER_VIEW)
}

/// The page you're looking at in the main window.
pub fn shown_view(app: &AppHandle) -> Option<Webview> {
    app.get_webview(*SHOWN.lock().unwrap())
}

/// Shows one of the main window's pages and hides the others.
fn show_view(app: &AppHandle, label: &'static str) {
    *SHOWN.lock().unwrap() = label;
    if let Some(view) = app.get_webview(label) {
        let _ = view.show();
        let _ = view.set_focus();
    }
    for other in ALL_VIEWS.into_iter().filter(|l| *l != label) {
        if let Some(view) = app.get_webview(other) {
            let _ = view.hide();
        }
    }
}

/// PI / Your accounts: shows the kept page straight away. It's loaded (again) only if it isn't
/// on its page any more (signed out, or you went elsewhere on SeAT in it).
fn show_kept(app: &AppHandle, site: &str) {
    let Some(&(label, path, _)) = KEPT_VIEWS.iter().find(|(_, _, s)| *s == site) else { return };
    let Some(view) = app.get_webview(label) else {
        if let Some(url) = site_url(app, site) {
            go(app, url);
        }
        return;
    };
    let on_page = view.url().ok().is_some_and(|u| u.host_str() == Some(host_of(SEAT_URL)) && u.path().trim_end_matches('/') == path);
    if !on_page {
        if let Some(url) = site_url(app, site) {
            let _ = view.navigate(url);
        }
    }
    show_view(app, label);
}

/// Reloads hidden kept pages that are older than KEPT_FRESH (every minute; not while the
/// main window is minimized, and never the one you're looking at).
fn refresh_kept() {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            let _ = tauri::async_runtime::spawn_blocking(|| mainthread::run(reload_stale_kept)).await;
        }
    });
}

fn reload_stale_kept(app: &AppHandle) {
    if app.get_window(MAIN_WINDOW).and_then(|w| w.is_minimized().ok()).unwrap_or(true) {
        return;
    }
    let shown = *SHOWN.lock().unwrap();
    let loaded = *KEPT_LOADED.lock().unwrap();
    for (i, (label, path, _)) in KEPT_VIEWS.iter().enumerate() {
        let stale = match loaded[i] {
            Some(at) => at.elapsed() >= KEPT_FRESH,
            None => false,
        };
        if *label == shown || !stale {
            continue;
        }
        let Some(view) = app.get_webview(label) else { continue };
        let on_page = view.url().ok().is_some_and(|u| u.host_str() == Some(host_of(SEAT_URL)) && u.path().trim_end_matches('/') == *path);
        if on_page {
            log::info!("{label}: reloading in the background (older than {} min)", KEPT_FRESH.as_secs() / 60);
            let _ = view.eval("location.reload()");
            KEPT_LOADED.lock().unwrap()[i] = Some(std::time::Instant::now());
        }
    }
}

/// The window a page (webview) is in: the main window for "main" and "bar",
/// its own window for pop-outs.
pub fn window_of(app: &AppHandle, label: &str) -> Option<Window> {
    app.get_webview(label).map(|view| view.window())
}

/// Opens `url` in the main window: mapper pages in the mapper's page, the rest in the other.
pub(crate) fn go(app: &AppHandle, url: Url) {
    let label = view_for(&url);
    if let Some(view) = app.get_webview(label) {
        let _ = view.navigate(url);
    }
    show_view(app, label);
}

/// The Mapper tab: the mapper as you left it (no reload); loads it if it isn't there yet.
pub(crate) fn show_mapper(app: &AppHandle) {
    // 1 Jan: the corp's, or this PC's own, whichever the tab is set to.
    let here = settings::load(app).mapper_on_pc;
    let loaded = main_view(app).and_then(|view| view.url().ok()).is_some_and(|url| is_mapper(&url) && localmapper::is_ours(&url) == here);
    if loaded {
        show_view(app, MAPPER_VIEW);
    } else if here {
        match localmapper::enter_url(None) {
            Some(url) => go(app, url),
            // Still starting: Settings says how far it is.
            None => go(app, app_url("settings.html#mapper")),
        }
    } else if let Some(url) = site_url(app, "mapper") {
        go(app, url);
    }
}

/// Lays the bar and the page out in the main window (after every resize).
fn layout(window: &Window) {
    let scale = window.scale_factor().unwrap_or(1.0);
    let Ok(size) = window.inner_size() else { return };
    let size = size.to_logical::<f64>(scale);
    if size.width <= 0.0 || size.height <= 0.0 {
        return;
    }
    let app = window.app_handle();
    if let Some(bar) = app.get_webview("bar") {
        let _ = bar.set_position(LogicalPosition::new(0.0, 0.0));
        let _ = bar.set_size(LogicalSize::new(size.width, BAR_HEIGHT));
    }
    for label in ALL_VIEWS {
        if let Some(page) = app.get_webview(label) {
            let _ = page.set_position(LogicalPosition::new(0.0, BAR_HEIGHT));
            let _ = page.set_size(LogicalSize::new(size.width, (size.height - BAR_HEIGHT).max(0.0)));
        }
    }
}

/// The app's own page finished loading at least once (its Home).
static PAGES_LOADED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 22 Nov (Tsa): the window came up black once after reopening: WebView2 failed to start
/// ("Class not registered" in the log). If Home hasn't loaded after 25 s, say so and offer a
/// restart instead of leaving a black window.
fn watch_first_load() {
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(25));
        if PAGES_LOADED.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        log::warn!("the app's page hasn't loaded after 25 s (WebView2 didn't start?): offering a restart");
        mainthread::run(|app| {
            use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
            app.dialog()
                .message("The app's window didn't load (Windows' web view didn't start).\n\nRestart the app? Devil's Peepshow keeps running.")
                .title("Devil's Rage")
                .kind(MessageDialogKind::Warning)
                .buttons(MessageDialogButtons::OkCancelCustom("Restart the app".into(), "Wait".into()))
                .show(|restart| {
                    if restart {
                        if let Some(app) = mainthread::app() {
                            app.restart();
                        }
                    }
                });
        });
    });
}

/// What the slim bar's buttons do (bar.html calls the bar_action command).
pub fn bar_action(app: &AppHandle, action: &str) {
    let window = app.get_window(MAIN_WINDOW);
    match action {
        "home" => go(app, home_url()),
        "mapper" => show_mapper(app),
        // 1 Jan: this PC's own mapper, or back to the corp's.
        "mapper-here" => localmapper::switch(app, true),
        "mapper-corp" => localmapper::switch(app, false),
        "accounts" | "pi" => show_kept(app, action),
        "seat" => {
            if let Some(url) = site_url(app, action) {
                go(app, url);
            }
        }
        "settings" => go(app, app_url("settings.html")),
        "assets" => go(app, app_url("assets.html")),
        "admin" => {
            if let Ok(url) = format!("{MAPPER_URL}/desktop-app/admin").parse() {
                go(app, url);
            }
        }
        "reload" => {
            if let Some(view) = shown_view(app) {
                let _ = view.eval("location.reload()");
            }
        }
        #[cfg(desktop)]
        "updates" => updates::check_now(app.clone()),
        // Dev mode: record everything (the app window, EVE's pictures when scanning, all the
        // details) or take one snapshot of it, into the app's recordings folder.
        "record" => {
            let on = devrec::recording_secs().is_none();
            if let Err(e) = devrec::set_recording(app, on) {
                log::warn!("dev recording: {e}");
            }
        }
        // Off the window's own thread: building a window from inside a plain command can hang on Windows.
        "video" | "snapshot-pick" => {
            std::thread::spawn(|| {
                if let Some(app) = mainthread::app() {
                    devrec::open_video(app);
                }
            });
        }
        "snapshot" => {
            std::thread::spawn(|| {
                if let Some(app) = mainthread::app() {
                    if let Err(e) = devrec::snapshot(app) {
                        log::warn!("snapshot: {e}");
                    }
                }
            });
        }
        "minimize" => {
            if let Some(w) = window {
                let _ = w.minimize();
            }
        }
        "maximize" => {
            if let Some(w) = window {
                if w.is_maximized().unwrap_or(false) {
                    let _ = w.unmaximize();
                } else {
                    let _ = w.maximize();
                }
            }
        }
        "close" => {
            let _ = window;
            clienttools::quit_app(app);
        }
        "drag" => {
            if let Some(w) = window {
                let _ = w.start_dragging();
            }
        }
        _ => {}
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
/// Devil's Rage Client Tools: previews, client bars, spots and hotkeys only (clienttools.rs).
/// Devil's Peepshow (peepshow/src/main.rs, with its own config: its own identifier and folders).
pub fn run_peepshow(context: tauri::Context<tauri::Wry>) {
    clienttools::set_on();
    own_taskbar_identity("Tsawind.DevilsPeepshow");
    run(context)
}

/// 7 Dec (Tsa: "faster to make changes and test new setup, features, bugs"): on dev builds
/// only, a page in %LOCALAPPDATA%\com.tsawind.devilsrage\dev-ui is used instead of the one
/// built in (both programs), so a page change is tried with Reload instead of a new build.
/// Delete the folder (or update) to go back to the built-in pages. Beta and stable never look.
struct DevPages {
    dir: std::path::PathBuf,
    built_in: Box<dyn tauri::Assets<tauri::Wry>>,
}

impl tauri::Assets<tauri::Wry> for DevPages {
    fn get(&self, key: &tauri::utils::assets::AssetKey) -> Option<std::borrow::Cow<'_, [u8]>> {
        let rel = key.as_ref().trim_start_matches('/');
        let safe = !rel.is_empty() && !rel.split('/').any(|part| part.is_empty() || part == ".." || part.contains(':') || part.contains('\\'));
        if safe {
            if let Ok(bytes) = std::fs::read(self.dir.join(rel)) {
                return Some(std::borrow::Cow::Owned(bytes));
            }
        }
        self.built_in.get(key)
    }

    fn iter(&self) -> Box<tauri::utils::assets::AssetsIter<'_>> {
        self.built_in.iter()
    }

    fn csp_hashes(&self, html_path: &tauri::utils::assets::AssetKey) -> Box<dyn Iterator<Item = tauri::utils::assets::CspHash<'_>> + '_> {
        self.built_in.csp_hashes(html_path)
    }

    fn setup(&self, app: &tauri::App<tauri::Wry>) {
        self.built_in.setup(app)
    }
}

/// Stands in for a moment while the built-in pages are taken out to be wrapped.
struct NoPages;

impl tauri::Assets<tauri::Wry> for NoPages {
    fn get(&self, _key: &tauri::utils::assets::AssetKey) -> Option<std::borrow::Cow<'_, [u8]>> {
        None
    }

    fn iter(&self) -> Box<tauri::utils::assets::AssetsIter<'_>> {
        Box::new(std::iter::empty())
    }

    fn csp_hashes(&self, _html_path: &tauri::utils::assets::AssetKey) -> Box<dyn Iterator<Item = tauri::utils::assets::CspHash<'_>> + '_> {
        Box::new(std::iter::empty())
    }
}

fn with_dev_pages(mut context: tauri::Context<tauri::Wry>) -> tauri::Context<tauri::Wry> {
    if !context.package_info().version.pre.as_str().starts_with("dev") {
        return context;
    }
    let Some(dir) = shared::app_local("dev-ui").filter(|d| d.is_dir()) else { return context };
    let built_in = context.set_assets(Box::new(NoPages));
    context.set_assets(Box::new(DevPages { dir, built_in }));
    context
}

/// 23 Nov: Peepshow's own identity on the taskbar, so Windows shows its own (DP) icon and never
/// files its windows under the Devils app's button or an old cached icon.
fn own_taskbar_identity(id: &str) {
    #[cfg(windows)]
    {
        #[link(name = "shell32")]
        extern "system" {
            fn SetCurrentProcessExplicitAppUserModelID(app_id: *const u16) -> i32;
        }
        let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: a NUL-terminated UTF-16 string that outlives the call.
        let hr = unsafe { SetCurrentProcessExplicitAppUserModelID(wide.as_ptr()) };
        if hr < 0 {
            log::warn!("couldn't set the taskbar identity ({hr:#x})");
        }
    }
    #[cfg(not(windows))]
    {
        let _ = id;
    }
}

/// 17 Dec: what Windows passes a program it starts at log-in (the autostart entry).
pub const STARTED_WITH_WINDOWS: &str = "--autostart";

/// Started by Windows at log-in (Start with Windows), not by hand.
pub fn started_with_windows() -> bool {
    std::env::args().any(|a| a == STARTED_WITH_WINDOWS)
}

/// 17 Dec: an autostart entry made by an older build had no "--autostart" (or Peepshow's
/// "--hidden"): writing it again gives it the current one. Only when it's on.
pub fn refresh_autostart(app: &tauri::AppHandle) {
    #[cfg(desktop)]
    {
        use tauri_plugin_autostart::ManagerExt;
        let launcher = app.autolaunch();
        if launcher.is_enabled().unwrap_or(false) {
            if let Err(e) = launcher.enable() {
                log::warn!("couldn't refresh the Start with Windows entry: {e}");
            }
        }
    }
    #[cfg(not(desktop))]
    let _ = app;
}

/// The Devils app (src/main.rs), or Peepshow when `run_peepshow` set it.
pub fn run(context: tauri::Context<tauri::Wry>) {
    mainthread::log_panics();
    let context = with_dev_pages(context);
    let tools = clienttools::on();
    // 21 Nov: one copy of the app at a time (two copies drew two sets of client bars that
    // fought over the same spot). A second start brings the running app forward instead.
    // A restart (the app's Reset, an update) starts the new copy just before the old one ends:
    // wait up to 6 s for it to go.
    if !tools && !(0..24).any(|try_no| {
        if try_no > 0 {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        clienttools::claim(clienttools::APP_LOCK)
    }) {
        clienttools::show_running_app();
        return;
    }
    // 30 Nov (Tsa: "we need to fix the streaming local, it still shows relay"; "I don't want that
    // popup"): every WebView2 window of the Devils app gets the same extra switches, set before
    // the first one starts:
    // - WebRtcHideLocalIpsWithMdns off: your own camera window to window on this PC used
    //   "x.local" addresses that never resolved, so it always fell back to the relay;
    // - no occlusion / background throttling: Share a camera keeps running (timers, frames,
    //   recordings) when it's off-screen or behind other windows.
    // Tauri's own switches (msWebOOUI, msPdfOOUI, msSmartScreenProtection) are kept in the list.
    #[cfg(windows)]
    if !tools && std::env::var_os("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_none() {
        std::env::set_var(
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,WebRtcHideLocalIpsWithMdns,CalculateNativeWinOcclusion,IntensiveWakeUpThrottling \
             --disable-background-timer-throttling --disable-renderer-backgrounding --disable-backgrounding-occluded-windows",
        );
    }
    #[allow(unused_mut)]
    let mut builder = tauri::Builder::default()
        .manage(planetscan::Engine::default())
        .plugin(
            tauri_plugin_log::Builder::new()
                .level(log::LevelFilter::Info)
                .max_file_size(2_000_000)
                .rotation_strategy(tauri_plugin_log::RotationStrategy::KeepOne)
                .targets([
                    tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Stdout),
                    tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::LogDir {
                        file_name: Some(if tools { "peepshow".into() } else { LOG_NAME.into() }),
                    }),
                ])
                .build(),
        )
        .plugin(tauri_plugin_opener::init());

    #[cfg(desktop)]
    {
        builder = builder
            .plugin(tauri_plugin_updater::Builder::new().build())
            .plugin(tauri_plugin_dialog::init())
            .plugin(tauri_plugin_process::init())
            .plugin(
                tauri_plugin_global_shortcut::Builder::new()
                    .with_handler(|app, shortcut, event| {
                        if event.state == tauri_plugin_global_shortcut::ShortcutState::Pressed {
                            pedalhold::pressed(shortcut);
                            launch::cycle_shortcut_fired(app, shortcut);
                        } else {
                            pedalhold::released(shortcut);
                        }
                    })
                    .build(),
            )
            .plugin(tauri_plugin_autostart::init(
                tauri_plugin_autostart::MacosLauncher::LaunchAgent,
                // 17 Dec: both programs started with Windows say so; Settings → "Start minimized"
                // (on unless switched off) then decides: the Devils app's window minimized,
                // Peepshow in the tray (no window). Older entries are rewritten at start.
                Some(vec![STARTED_WITH_WINDOWS]),
            ));
    }

    // Cameras: each EVE client's picture for the mapper's share page (capture.rs).
    builder = builder.register_asynchronous_uri_scheme_protocol(capture::SCHEME, |ctx, request, responder| {
        let _ = ctx;
        // Patch 66: /launch-… is SeAT handing over launch groups; the rest is camera capture.
        // 22 Nov: no handle cloned per request (cameras ask many times a second; mainthread.rs).
        std::thread::spawn(move || {
            let answer = if seatsync::wants(&request) {
                match mainthread::app() {
                    Some(app) => seatsync::handle(app, request),
                    None => capture::handle(request),
                }
            } else {
                capture::handle(request)
            };
            responder.respond(answer)
        });
    });

    builder
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            localmapper::local_mapper_state,
            samesetup::same_look,
            samesetup::same_parts,
            samesetup::same_write,
            samesetup::same_undo_look,
            samesetup::same_undo,
            samesetup::setup_make,
            samesetup::setups_kept,
            samesetup::setup_remove,
            samesetup::setup_import,
            samesetup::setup_export,
            samesetup::setups_corp,
            samesetup::setup_share,
            samesetup::setup_unshare,
            samesetup::setup_fetch,
            link::link_state,
            link::link_set,
            link::link_pair,
            link::link_same,
            link::link_pairing_close,
            link::link_forget,
            link::link_ask,
            link::link_watch,
            link::link_view_start,
            link::link_view_next,
            link::link_view_info,
            link::link_hands,
            localmapper::local_mapper_set,
            commands::open_site,
            commands::check_updates,
            commands::get_settings,
            commands::set_setting,
            commands::reset_pop_out_position,
            commands::open_parsec,
            commands::read_log,
            commands::open_log,
            commands::open_repair,
            clienttools::peepshow_status,
            clienttools::open_peepshow,
            clienttools::open_devils_app,
            clienttools::peepshow_app_installed,
            commands::open_devtools,
            commands::open_admin,
            commands::reset_app,
            bar::bar_action,
            bar::bar_state,
            devrec::dev_snapshot_targets,
            devrec::dev_snapshot_take,
            devrec::dev_snapshot_boxes,
            devrec::dev_open_recordings,
            devrec::dev_recordings_folder,
            devrec::dev_recordings_choose,
            devrec::dev_open_kind,
            devrec::recordings_space,
            devrec::dev_video_still,
            devrec::dev_video_start,
            devrec::dev_video_stop,
            devrec::dev_video_status,
            camrec::camrec_start,
            clientpower::client_power_get,
            clientpower::client_power_set,
            clientpower::client_power_try,
            clientpower::client_power_readings,
            clientpower::client_power_results,
            clientpower::client_power_note,
            soundcheck::soundcheck_start,
            soundcheck::soundcheck_reset,
            soundcheck::soundcheck_status,
            soundcheck::soundcheck_stop,
            camrec::camrec_stop,
            camrec::camrec_status,
            replay::replay_toggle,
            replay::replay_save,
            replay::replay_settings_set,
            replay::replay_status,
            replay::replay_open,
            sessions::sessions_list,
            sessions::sessions_act,
            highlights::session_moments,
            highlights::session_highlights,
            previews::preview_clients,
            previews::preview_frame,
            previews::preview_gpu,
            previews::preview_alive,
            previews::preview_hover,
            previews::set_previews_native,
            tidy::tidy_scan,
            tidy::tidy_recycle,
            tidy::tidy_zip,
            tidy::tidy_keep_snapshots,
            previews::set_previews_gpu,
            previews::preview_focus,
            previews::open_previews,
            previews::close_preview,
            previews::close_previews,
            previews::preview_mode,
            previews::preview_layout,
            previews::set_preview_edit,
            previews::set_preview_client,
            previews::preview_resize,
            previews::set_preview_group,
            previews::set_previews_group_marks,
            previews::set_previews_size,
            previews::scale_previews,
            previews::preview_start_drag,
            previews::preview_start_resize,
            previewtools::preview_resize_begin,
            previewtools::preview_resize_step,
            previewtools::preview_resize_end,
            previewtools::preview_menu_open,
            previewtools::preview_menu_fit,
            previewtools::preview_menu_close,
            previewtools::preview_menu_state,
            previewtools::set_previews_snap_mode,
            previewtools::preview_action,
            placeclients::place_clients_open,
            placeclients::place_state,
            placeclients::place_go,
            placeclients::place_others,
            placeclients::place_kind,
            placeclients::place_action,
            placeclients::place_done,
            placeclients::place_size,
            placeclients::spot_standin_show,
            placeclients::spot_standin_get,
            placeclients::spot_standin_hide,
            placeclients::place_mode,
            placeclients::place_zones,
            placeclients::place_zone,
            placeclients::place_align,
            previews::set_preview_spot,
            previews::preview_settings,
            launch::stack_order,
            launch::stacks_get,
            launch::stacks_save,
            pedalhold::pedal_hold_get,
            pedalhold::pedal_hold_set,
            launch::save_group_order,
            launch::group_order,
            clientbar::clientbar_title,
            clientbar::clientbar_cam_prefs,
            clientbar::clientbar_cam_prefs_set,
            clientbar::clientbar_menu_pending,
            clientbar::clientbar_native,
            youraccounts::your_accounts,
            youraccounts::your_accounts_restore,
            youraccounts::your_accounts_scan,
            youraccounts::your_accounts_accept,
            groupsetup::character_profiles,
            savefile::save_file_make,
            savefile::save_file_list,
            savefile::save_file_load,
            savefile::save_file_folder,
            seatapi::seat_key_state,
            seatapi::seat_key_make,
            seatapi::seat_key_forget,
            seatapi::save_file_upload,
            seatapi::save_file_remote,
            seatapi::save_file_fetch,
            launch::home_launch,
            launch::set_home_launch,
            launch::group_same_account,
            launch::login_keys_get,
            launch::login_keys_save,
            launch::square_order_get,
            launch::square_order_save,
            launch::square_hide_get,
            launch::preview_squares,
            launch::set_square_shown,
            launch::square_hide_save,
            groupsetup::seat_group_set_members,
            groupsetup::seat_group_edit,
            launch::save_stack_order,
            launch::seat_assets,
            launch::seat_asset_mode,
            launch::seat_asset_watch,
            launch::seat_asset_waypoint,
            launch::group_accounts_from_launcher,
            previews::import_eveo,
            launch::launch_groups,
            launch::save_launch_groups,
            launch::launch_known_characters,
            launch::launch_status,
            launch::seat_launch_groups,
            launch::seat_refresh,
            launch::seat_import_local,
            launch::save_seat_group_prefs,
            launch::all_launch_groups,
            profiles::profiles_scan,
            profiles::profiles_names,
            profiles::profiles_label,
            profiles::profiles_backup,
            profiles::profiles_restore,
            profiles::profiles_copy,
            profiles::profiles_recycle_files,
            simulator::sim_read,
            simulator::sim_profiles,
            simulator::sim_write,
            simulator::sim_new_profile,
            profiles::profiles_clone,
            snapshots::profile_snapshot,
            snapshots::profile_snapshots,
            snapshots::profile_snapshot_restore,
            snapshots::profile_snapshot_delete,
            snapshots::profile_folder_archive,
            snapshots::profile_archived,
            snapshots::profile_folder_unarchive,
            snapshots::profile_archived_delete,
            snapshots::profile_folder_delete,
            profiles::profiles_apply_group,
            profiles::tuning_read,
            profiles::tuning_apply,
            setups::setups_look,
            setups::setups_compare,
            setups::profile_windows,
            clientbar::clientbar_state,
            clientbar::clientbar_login_account,
            incognito::incognito_state,
            incognito::character_mark,
            incognito::incognito_hide,
            clientbar::clientbar_set,
            clientbar::clientbar_corner,
            clientbar::clientbar_watch,
            clientbar::clientbar_share_show,
            clientbar::clientbar_boxes,
            clientboxes::clientboxes_state,
            clientboxes::clientboxes_save,
            clientboxes::clientboxes_close,
            clientbar::clientbar_camera_on,
            clientbar::clientbar_info,
            clientbar::clientbar_lock,
            clientbar::clientbar_menu,
            clientbar::clientbar_drag,
            clientbar::clientbar_minimize,
            clientbar::clientbar_close,
            clientbar::close_all_clients,
            clientbar::open_profiles,
            clientbar::close_profile_clients,
            launchergroup::launch_group,
            launchergroup::launch_account,
            launchergroup::launch_character,
            launchergroup::launcher_record,
            launchergroup::launcher_survey,
            launchergroup::launcher_learn_dropdown,
            launchergroup::launch_with_profile,
            lastlogin::enter_character,
            launch::characters_in_space,
            launch::launch_group_in_space,
            launch::launch_group_check,
            launcherintel::launcher_summary,
            launcherintel::spy_check,
            launch::launcher_group_names,
            launch::launcher_logins,
            launch::launch_character_named,
            launch::launcher_board,
            launch::launcher_group_check,
            launch::launcher_groups_check,
            launch::launcher_group_update,
            launch::launcher_group_delete,
            launch::launcher_group_rename,
            pctune::pc_tune_status,
            clientkeys::client_keys_get,
            clientkeys::client_keys_open,
            clientkeys::client_keys_set,
            clientkeys::switch_speed_test,
            pctune::pc_tune_fix,
            clientbar::clientbar_focus_client,
            clientbar::clientbar_open_page,
            clientbar::clientbar_every,
            clientbar::clientbar_title_bar,
            clientbar::clientbar_keep_windows,
            clientbar::clientbar_mini,
            clientbar::clientbar_camera,
            clientbar::clientbar_buttons,
            clientbar::clientbar_floating,
            clientbar::clientbar_window_mode,
            clientbar::clientbar_profile_sharers,
            clientbar::clientbar_js_error,
            seatsync::pc_accounts_view,
            pcaccounts::pc_account_profile,
            pcaccounts::pc_eve_apps,
            pcaccounts::pc_set_spy,
            pcaccounts::pc_set_level,
            clientbar::clientbar_style,
            clientbar::clientbar_eve_fixed_size,
            clientbar::clientbar_move_bar,
            clientbar::clientbar_popout,
            clientbar::clientbar_resize_live,
            clientbar::clientbar_login_profile,
            clientbar::clientbar_place_like,
            groupsetup::group_setup_create,
            groupsetup::account_login_names,
            groupsetup::group_setup_update,
            piscan::piscan_planets,
            planetscan::planetscan_start,
            planetscan::planetscan_stop,
            planetscan::planetscan_poll,
            planetscan::planetscan_planet,
            planetscan::planetscan_load_bares,
            planetscan::planetscan_edge,
            planetscan::planetscan_go,
            planetscan::planetscan_record,
            planetscan::planetscan_forget_rings,
            planetscan::planetscan_say,
            planetscan::planetscan_page_timing,
            planetscan::planetscan_options,
            planetscan::planetscan_pose,
            planetscan::planetscan_hold,
            planetscan::planetscan_base,
            planetscan::planetscan_forget_base,
            planetscan::planetscan_new_sky,
            planetscan::planetscan_save_maps,
            planetscan::planetscan_mapview,
            planetscan::planetscan_find,
            planetscan::planetscan_scan,
            planetscan::planetscan_save,
            planetscan::planetscan_keep,
            planetscan::planetscan_list,
            planetscan::planetscan_skymap,
            planetscan::planetscan_map,
            planetscan::planetscan_import_sky,
            planetscan::planetscan_forget_sky,
            groupsetup::group_setups,
            groupsetup::group_setup_delete,
            launch::pause_cycle_hotkeys,
            launch::resume_cycle_hotkeys,
            previews::active_client,
            previews::set_previews_opacity,
            previews::set_previews_auto,
            previews::set_previews_hide_active,
            previews::set_previews_snap,
            previews::set_previews_logins,
            previews::preview_interval,
            previews::last_eve_client,
            clientwindows::client_windows_remember,
            clientwindows::client_windows_place,
            clientwindows::client_windows_auto,
            clientwindows::client_windows_state,
            clientwindows::client_windows_lock,
            arrange::arrange_windows,
            arrange::arrange_size,
            launch::open_launcher,
            launch::launcher_ready,
        ])
        .setup(move |app| {
            // 27 Nov: a daily backup of every settings profile (Devils app and Peepshow alike).
            snapshots::start_daily();
            // 28 Nov: parked clients use less of the PC (off until picked).
            clientpower::start(app.handle());
            let handle = app.handle().clone();
            mainthread::init(&handle);
            if tools {
                clienttools::setup(&handle)?;
                return Ok(());
            }
            clienttools::close_old_client_tools();
            shared::note_own_exe(false);
            mailbox::start(mailbox::To::App, clienttools::app_message);
            let s = settings::load(&handle);
            let version = app.package_info().version.to_string();
            log::info!("Devil's Rage {version} starting");
            // 7 Dec: this PC's Your accounts made (first start: from SeAT's copy, after a backup),
            // and the Devils app sends what changed here to SeAT.
            let _ = youraccounts::load();
            if !clienttools::on() {
                youraccounts::start_sending(handle.clone());
                launch::start_assets_refresh(handle.clone());
            }
            if app.package_info().version.pre.as_str().starts_with("dev") && shared::app_local("dev-ui").is_some_and(|d| d.is_dir()) {
                log::info!("dev pages: pages in the dev-ui folder are used instead of the built-in ones");
            }
            let channel = s.channel(&handle);

            // Stable builds show just the name; test builds show which build it
            // is, so it's obvious when an update has landed.
            let title = match channel {
                settings::Channel::Stable => "Devil's Rage".to_string(),
                _ => format!("Devil's Rage — {version} ({})", channel.as_str()),
            };

            // Lets the mapper know it runs inside the app (read-only marker, no
            // powers), and gives it a stand-in for Chrome's picture-in-picture so
            // its scanner pop-out opens as a pinned app window (see pip.js).
            let marker = format!(
                "window.__DEVILS_RAGE_APP__ = Object.freeze({{ version: {version:?}, channel: {:?}, parsec: true, cameras: 6, nativeWatch: {}, clientAudio: true, capture: true, localMapper: true }});\n{}\n{}\n{}",
                channel.as_str(),
                cfg!(windows),
                SHORTCUTS,
                RECONNECT,
                include_str!("pip.js")
            );

            let _ = APP_MARKER.set(marker.clone());

            // The main window: no Windows title bar; our slim dark bar on top (bar.html,
            // the app's own page) and the page below it (start screen, mapper, SeAT).
            let window = WindowBuilder::new(app, MAIN_WINDOW)
                .title(title)
                .inner_size(1400.0, 900.0)
                .min_inner_size(800.0, 500.0)
                .center()
                .decorations(false)
                .shadow(true)
                // Hidden until it's back in its saved place (no jump on screen).
                .visible(false)
                .build()?;
            let scale = window.scale_factor().unwrap_or(1.0);
            let inner = window.inner_size()?.to_logical::<f64>(scale);
            window.add_child(
                WebviewBuilder::new("bar", WebviewUrl::App("bar.html".into()))
                    .background_color(Color(10, 10, 12, 255)),
                LogicalPosition::new(0.0, 0.0),
                LogicalSize::new(inner.width, BAR_HEIGHT),
            )?;
            // The mapper's page starts loading straight away (hidden until you open it), so
            // it's ready, and live location and scans have somewhere to go.
            let mapper_start = site_url(&handle, "mapper").map(WebviewUrl::External).unwrap_or(WebviewUrl::App("index.html".into()));
            // 18 Dec: PI and Your accounts start loading too, hidden, so they open at once.
            let kept_start = |site: &str| site_url(&handle, site).map(WebviewUrl::External).unwrap_or(WebviewUrl::App("index.html".into()));
            let views: [(&'static str, WebviewUrl); 4] = [
                (MAPPER_VIEW, mapper_start),
                (PAGES_VIEW, WebviewUrl::App("index.html".into())),
                (KEPT_VIEWS[0].0, kept_start(KEPT_VIEWS[0].2)),
                (KEPT_VIEWS[1].0, kept_start(KEPT_VIEWS[1].2)),
            ];
            for (label, start) in views {
                let view = window.add_child(
                    WebviewBuilder::new(label, start)
                        .background_color(Color(13, 13, 16, 255))
                        .initialization_script(marker.clone())
                        // Windows' file drag-and-drop handler swallows the page's own drag and drop
                        // (dragging tabs, accounts); we never take dropped files.
                        .disable_drag_drop_handler()
                        .on_navigation({
                            let app = handle.clone();
                            move |url| main_view_may_go(&app, label, url)
                        })
                        .on_page_load({
                            let app = handle.clone();
                            move |view, payload| {
                                if matches!(payload.event(), PageLoadEvent::Started) {
                                    scanner::close_for_parent(&app, label);
                                }
                                // 24 Dec (local-gpu-plan, step 1: measure first): how long the
                                // mapper and the kept pages take to load, and how much they
                                // fetch, into the app's log ("page timing").
                                if label != PAGES_VIEW && matches!(payload.event(), PageLoadEvent::Finished) && payload.url().host_str().is_some_and(|h| h != "tauri.localhost") {
                                    let _ = view.eval(PAGE_TIMING_JS);
                                }
                                if label == PAGES_VIEW && matches!(payload.event(), PageLoadEvent::Finished) {
                                    PAGES_LOADED.store(true, std::sync::atomic::Ordering::SeqCst);
                                }
                                if let Some(i) = KEPT_VIEWS.iter().position(|(l, _, _)| *l == label) {
                                    if matches!(payload.event(), PageLoadEvent::Finished) {
                                        KEPT_LOADED.lock().unwrap()[i] = Some(std::time::Instant::now());
                                    }
                                }
                            }
                        })
                        .on_new_window(new_window_handler(handle.clone(), marker.clone(), label.into())),
                    LogicalPosition::new(0.0, BAR_HEIGHT),
                    LogicalSize::new(inner.width, (inner.height - BAR_HEIGHT).max(0.0)),
                )?;
                if label != PAGES_VIEW {
                    let _ = view.hide();
                }
            }
            {
                let me = window.clone();
                let app = handle.clone();
                window.on_window_event(move |event| match event {
                    WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => layout(&me),
                    // Alt+F4 / the taskbar's Close window: ask about Peepshow first (clienttools.rs).
                    WindowEvent::CloseRequested { api, .. } => {
                        api.prevent_close();
                        clienttools::quit_app(&app);
                    }
                    // Closing the main window closes the app: pop-outs and character windows
                    // are drawn by its page, so they'd stay open but dead.
                    WindowEvent::Destroyed => {
                        log::info!("main window closed: closing the app");
                        app.exit(0);
                    }
                    _ => {}
                });
            }

            devrec::note_main_window(&window);
            mainwindow::restore(&handle, &window);
            mainwindow::remember(&handle, &window);
            layout(&window);
            let _ = window.show();
            if started_with_windows() && settings::load(&handle).start_minimized() {
                log::info!("started with Windows: the window starts minimized (Settings → Start minimized)");
                let _ = window.minimize();
            }
            refresh_autostart(&handle);
            watch_first_load();
            mainwindow::follow_pages(handle.clone());
            refresh_kept();
            location::start(handle.clone());
            localmapper::start(handle.clone());
            eveptemplates::start(handle.clone());
            incognito::load(&handle);
            devrec::move_old_recordings(&handle);
            launch::load_account_logins(&handle);
            clipboard::start(handle.clone());
            // 19 Dec: 👁 watch sessions (recording + log of copies and jumps).
            sessions::start(handle.clone());
            // 22 Nov: Devil's Peepshow shows the previews, bars, spots and hotkeys when it's
            // installed; without it (Linux, a dev run) the app does them itself as before.
            // 30 Nov: Peepshow's launcher survey → Omega dates and PLEX in Your accounts.
            launch::follow_launcher_survey(handle.clone());
            if !clienttools::start_peepshow() {
                #[cfg(desktop)]
                launch::register_cycle_hotkeys(&handle);
                previews::start_watch(handle.clone());
                lastlogin::start();
                clientbar::start(handle.clone());
            }
            if let Err(err) = tray::build(&handle) {
                log::warn!("tray icon: {err}");
            }
            appconfig::start(handle.clone());

            // "Skip this screen" ticked: go straight to the chosen site (your last map).
            match s.start_page.as_deref() {
                Some("mapper") => show_view(&handle, MAPPER_VIEW),
                Some(site) => {
                    if let Some(url) = site_url(&handle, site) {
                        go(&handle, url);
                    }
                }
                None => {}
            }

            #[cfg(desktop)]
            updates::start(handle);

            Ok(())
        })
        .build(context)
        .expect("error while starting the Devil's Rage app")
        .run(move |_app, event| {
            // Client Tools has no main window: closing the last preview mustn't end it (Quit in
            // its tray icon does).
            match event {
                tauri::RunEvent::ExitRequested { code: None, api, .. } => {
                    if tools {
                        api.prevent_exit();
                    }
                }
                // 27 Nov: camera recordings get their files finished (index written).
                tauri::RunEvent::Exit => {
                    leave_clients_as_found();
                }
                _ => {}
            }
        });
}

/// As this program ends (quit, or an update about to install): recordings get their files finished,
/// clients aren't slowed down any more and have Windows' own title bar again.
pub(crate) fn leave_clients_as_found() {
    camrec::stop_all();
    clientpower::release_all();
    clientbar::give_frames_back();
}

/// Fake address pages use to ask the app for things (see pip.js).
const SIGNAL_HOST: &str = "dr-app.invalid";

/// Keyboard shortcuts in every app page: Ctrl+Shift+H = back to the start screen.
const SHORTCUTS: &str = r#"
window.addEventListener('keydown', (e) => {
    if (e.ctrlKey && e.shiftKey && !e.altKey && (e.key === 'H' || e.key === 'h')) {
        e.preventDefault();
        try { window.open('https://dr-app.invalid/home', '_blank'); } catch (err) {}
    }
}, true);

// Links to other websites (zKillboard, Dotlan, ...) go to the normal browser. Some of them
// sit in menus that close on the press, so the browser's own "new window" never comes;
// the app is asked directly instead (once per press). __DR_LINKS__ lets pip.js do the
// same in the scanner pop-out's document. 8 Dec: the app's own pages (tauri.localhost on
// Windows) are ours too: the Client setups tabs were opening in Chrome.
(() => {
    const OURS = /(^|\.)(localhost|devilsrage\.duckdns\.org|seatdevilsrage\.duckdns\.org|eveonline\.com|discord\.com|discordapp\.com)$/i;
    let last = { href: '', at: 0 };
    const external = (target) => {
        const a = target && typeof target.closest === 'function' ? target.closest('a[href]') : null;
        if (!a) return null;
        let url;
        try { url = new URL(a.getAttribute('href'), a.ownerDocument.baseURI); } catch (e) { return null; }
        if (url.protocol !== 'https:' && url.protocol !== 'http:') return null;
        if (OURS.test(url.hostname)) return null;
        return url.href;
    };
    const open = (href, win) => {
        const now = Date.now();
        if (last.href === href && now - last.at < 1500) return;
        last = { href, at: now };
        try { (win || window).open('https://dr-app.invalid/open?url=' + encodeURIComponent(href), '_blank'); } catch (e) {}
    };
    const watch = (doc, win) => {
        let pressed = null;
        doc.addEventListener('pointerdown', (e) => { pressed = external(e.target); }, true);
        const handle = (e) => {
            if (e.button !== 0 && e.button !== 1) return;
            const href = external(e.target);
            if (!href) return;
            if (e.type === 'pointerup' && pressed !== href) return;
            if (e.type !== 'pointerup') e.preventDefault();
            open(href, win);
        };
        doc.addEventListener('pointerup', handle, true);
        doc.addEventListener('click', handle, true);
        doc.addEventListener('auxclick', handle, true);
    };
    watch(document, window);
    window.__DR_LINKS__ = watch;
})();
"#;

/// Patch 48: a mapper or SeAT page that loaded as the proxy's error ("404 page not found",
/// 502/503/504) while the server restarts (deploys, EVE downtime, reboots) says it's reconnecting
/// and reloads by itself once the page answers again. Pages that loaded fine run nothing.
const RECONNECT: &str = r#"
(() => {
    if (!['devilsrage.duckdns.org', 'seatdevilsrage.duckdns.org'].includes(location.host)) return;
    const check = () => {
        const body = document.body;
        if (!body || document.querySelector('#app, script[data-page]')) return;
        const text = (body.innerText || '').trim().toLowerCase();
        const down = text === '404 page not found' || /^(50[234] )?(bad gateway|service unavailable|gateway time-?out)/.test(text);
        if (!down) return;
        const started = Date.now();
        document.title = 'Reconnecting…';
        body.innerHTML = '<div style="position:fixed;inset:0;display:flex;align-items:center;justify-content:center;background:#0a0a0a;color:#bbb;font:15px system-ui,sans-serif">The server is restarting. This page reloads by itself when it is back…</div>';
        const again = () => setTimeout(retry, Date.now() - started < 120000 ? 5000 : 15000);
        const retry = () => fetch(location.href, { cache: 'no-store', credentials: 'same-origin' })
            .then((r) => (r.ok ? location.reload() : again()), again);
        again();
    };
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', check);
    else check();
})();
"#;

/// window.open / target=_blank from a page (`me` = the window asking):
/// - `about:blank` from the mapper's pop-out (pip.js) becomes the scanner
///   window: pinned on top, no title bar, where you left it last time;
/// - https://dr-app.invalid/... = the scanner asking to drag, close or resize;
/// - the mapper's own fallback popup (?solo=1) becomes a pinned window too;
/// - other pages on our sites and logins open as normal app windows;
/// - everything else (zKillboard, Dotlan, ...) opens in the normal browser.
fn new_window_handler(
    app: AppHandle,
    marker: String,
    me: String,
) -> impl Fn(Url, tauri::webview::NewWindowFeatures) -> NewWindowResponse<tauri::Wry> + Send + 'static
{
    move |url, features| {
        if url.host_str() == Some(SIGNAL_HOST) {
            match url.path() {
                "/home" => go(&app, home_url()),
                // A page's link to another website (see SHORTCUTS).
                "/open" => {
                    if let Some(target) = url.query_pairs().find(|(k, _)| k == "url").map(|(_, v)| v.into_owned()) {
                        open_in_browser(&app, &me, &target);
                    }
                }
                "/clipboard" | "/attention" if from_mapper(&app, &me) => page_signal(&app, &me, &url),
                // 31 Dec: a Local list pasted into the mapper: back without the hidden characters.
                "/local-list" if from_mapper(&app, &me) => {
                    let text = url.query_pairs().find(|(k, _)| k == "text").map(|(_, v)| v.into_owned()).unwrap_or_default();
                    if text.len() <= 30_000 && clipboard::local_names(&text).is_some() {
                        let (app, me) = (app.clone(), me.clone());
                        tauri::async_runtime::spawn_blocking(move || clipboard::clean_local_list(&app, &me, &text));
                    }
                }
                // Patch 74: the mapper says which characters are linked to your login (incognito.rs).
                // 1 Jan: this PC's own mapper, or the corp's (the mapper's pages offer it).
                "/mapper-here" | "/mapper-corp" if from_mapper(&app, &me) => localmapper::switch(&app, url.path() == "/mapper-here"),
                // Only the corp's mapper says who the corp knows.
                "/known-characters" if from_mapper(&app, &me) && !from_local(&app, &me) => {
                    let characters: Vec<(u64, String)> = url
                        .query_pairs()
                        .filter(|(k, _)| k == "c")
                        .filter_map(|(_, v)| v.split_once(':').and_then(|(id, name)| Some((id.parse::<u64>().ok()?, name.chars().take(40).collect::<String>()))))
                        .collect();
                    incognito::from_mapper(&app, characters);
                }
                // Cameras: one EVE client's own sound for the hole watch (clientaudio.rs).
                "/audio-clients" | "/audio-listen" | "/audio-learn" if from_mapper(&app, &me) => clientaudio::signal(&app, &me, &url),
                "/audio-clients" | "/audio-listen" | "/audio-learn" => log::warn!("ignored {} from a non-mapper window ({me})", url.path()),
                // Cameras: the page asks for its window directly (a link's own new window can
                // vanish with the menu it sits in).
                "/cameras" if from_mapper(&app, &me) => {
                    match url.query_pairs().find(|(k, _)| k == "url").and_then(|(_, v)| Url::parse(&v).ok()) {
                        // 28 Dec: background=1: Share a camera runs without its window (the map's
                        // 📹 picks the client and what it watches itself).
                        Some(target) if camera_window(&target).is_some() => {
                            let background = url.query_pairs().any(|(k, v)| k == "background" && v == "1");
                            open_camera_window_at(&app, &marker, target, background);
                        }
                        _ => log::warn!("ignored /cameras without a camera page ({me})"),
                    }
                }
                // Cameras: the share page / wall's own Close button (its window goes, even if the
                // page is too busy to close itself).
                "/close-window" if me == "cameras" || me == "camwall" || me == "watchpick" => {
                    if let Some(window) = app.get_webview_window(&me) {
                        log::info!("closing the {me} window (its Close button)");
                        let _ = window.destroy();
                    }
                }
                // Patch 51b: the character tabs close / bring up a character's pop-out.
                "/popout-focus" if from_mapper(&app, &me) && url.query_pairs().any(|(k, v)| k == "own" && v == "1") => {
                    scanner::focus_for(&app, &me);
                }
                "/popout-close" | "/popout-focus" if from_mapper(&app, &me) => {
                    let character: String = url
                        .query_pairs()
                        .find(|(k, _)| k == "character")
                        .map(|(_, v)| v.chars().filter(char::is_ascii_digit).collect())
                        .unwrap_or_default();
                    if !character.is_empty() {
                        if url.path() == "/popout-close" {
                            scanner::close_for_character(&app, &character);
                        } else {
                            scanner::focus_for_character(&app, &character);
                        }
                    }
                }
                // 30 Nov: Share a camera says which clients' cameras are on (the bars' 👁).
                // 24 Dec: a page's load timing (PAGE_TIMING_JS): into the log only.
                "/page-timing" if from_seat(&app, &me) || from_mapper(&app, &me) => {
                    let q: Vec<String> = url.query_pairs().take(14).map(|(k, v)| format!("{}={}", k.chars().take(12).collect::<String>(), v.chars().take(80).collect::<String>())).collect();
                    log::info!("page timing [{me}]: {}", q.join(" "));
                }
                // 19 Dec: a new hole-watch incident on a client (Share a camera): into its watch
                // session's log, and its instant replay is kept (replay.rs), where it runs.
                "/camera-hit" if from_mapper(&app, &me) => {
                    let get = |k: &str| url.query_pairs().find(|(q, _)| q == k).map(|(_, v)| v.chars().take(60).collect::<String>()).unwrap_or_default();
                    let (name, kind) = (get("name"), get("kind"));
                    if !name.is_empty() {
                        sessions::note_event(&name, &kind);
                        // 29 Dec: your own jump: in the log, but no replay to keep.
                        let keep = kind != "own jump";
                        if keep && clienttools::peepshow_owns() {
                            mailbox::send(mailbox::To::Peepshow, serde_json::json!({ "do": "replay-save", "name": name }));
                        } else if keep {
                            replay::save_after_event(name);
                        }
                    }
                }
                // 28 Dec: the triggers and hide areas that are on, for this PC to watch itself
                // (nativewatch.rs); never an incognito client.
                "/native-watch" if me == "cameras" && from_mapper(&app, &me) => {
                    let list = url.query_pairs().find(|(k, _)| k == "list").and_then(|(_, v)| serde_json::from_str::<serde_json::Value>(&v).ok()).unwrap_or_default();
                    let public: serde_json::Map<String, serde_json::Value> = list.as_object().cloned().unwrap_or_default().into_iter().filter(|(name, _)| incognito::is_public_name(name)).collect();
                    nativewatch::asked(serde_json::Value::Object(public));
                    tell_camera_window(&app);
                }
                // 28 Dec: the hidden camera page is up: what was asked while it loaded goes to it now.
                "/camera-ready" if me == "cameras" && from_mapper(&app, &me) => {
                    tell_camera_window(&app);
                    let waiting = std::mem::replace(&mut *CAMERA_ASKS.lock().unwrap(), CameraAsks { ready: true, waiting: Vec::new() }).waiting;
                    for (_, detail) in waiting.into_iter().filter(|(at, _)| at.elapsed() < std::time::Duration::from_secs(60)) {
                        send_camera_ask(&app, &detail);
                    }
                }
                // 28 Dec: a client's boxes, for the layer over that client (clientboxes.rs).
                "/camera-boxes" if me == "cameras" && from_mapper(&app, &me) => {
                    let get = |k: &str| url.query_pairs().find(|(q, _)| q == k).map(|(_, v)| v.into_owned()).unwrap_or_default();
                    if let Ok(list) = serde_json::from_str(&get("list")) {
                        clientboxes::from_page(&get("client"), list);
                    }
                }
                "/camera-boxes-edit" if from_mapper(&app, &me) => {
                    let client: String = url.query_pairs().find(|(k, _)| k == "client").map(|(_, v)| v.chars().take(60).collect()).unwrap_or_default();
                    mainthread::run(move |app| {
                        if let Err(err) = clientboxes::open(app, &client) {
                            log::warn!("boxes on a client: {err}");
                        }
                    });
                }
                "/camera-state" if from_mapper(&app, &me) => {
                    let names: Vec<String> = url.query_pairs().filter(|(k, _)| k == "c").map(|(_, v)| v.chars().take(60).collect()).collect();
                    clientbar::set_camera_on(names);
                }
                // 30 Nov: the map's camera asks (on / off, what it watches) go to Share a camera
                // through the app too, not only over the mapper's messages.
                "/camera-control" if from_mapper(&app, &me) => {
                    let get = |k: &str| url.query_pairs().find(|(key, _)| key == k).map(|(_, v)| v.into_owned());
                    let client: String = get("client").unwrap_or_default().chars().take(60).collect();
                    let on = get("on").map(|v| v == "1");
                    let pin = get("pin").filter(|p| p.is_empty() || (p.len() < 20 && p.chars().all(|c| c.is_ascii_alphanumeric() || c == ':')));
                    let watch = get("watch").filter(|w| ["hole", "structure", "system", "fleet"].contains(&w.as_str()));
                    if !client.is_empty() {
                        camera_ask(&app, serde_json::json!({ "client": client, "on": on, "pin": pin, "watch": watch }));
                    }
                }
                "/clipboard" | "/attention" => log::warn!("ignored {} from a non-mapper window ({me})", url.path()),
                // 7 Dec (Tsa: "move that PI planet scan into the PI menu"): the PI page's Planet scan
                // tab opens the app's scanner.
                "/planet-scan" if from_seat(&app, &me) => go(&app, app_url("piscan.html")),
                // Patch 50: "Connect to my EVE PC" on the PI screen (a SeAT page).
                "/parsec" if from_seat(&app, &me) => parsec::connect(&app),
                // Patch 74: Your accounts (a SeAT page) asks what's on this PC, or hides / shares a
                // character on this PC. Answered into that page only.
                "/pc-accounts" if from_seat(&app, &me) => seatsync::send_pc_accounts(&app, &me),
                // 30 Nov: the PI page's Log in tab: one character through the launcher's Quick
                // launch (the page asked first when SeAT last saw it in space).
                "/play-character" if from_seat(&app, &me) => {
                    let number = url.query_pairs().find(|(k, _)| k == "account").and_then(|(_, v)| v.parse::<u64>().ok());
                    let character: String = url.query_pairs().find(|(k, _)| k == "character").map(|(_, v)| v.chars().take(40).collect()).unwrap_or_default();
                    let (app, me) = (app.clone(), me.clone());
                    std::thread::spawn(move || {
                        let said = match number.and_then(|n| launch::login_of_account(&app, n)).or_else(|| launch::login_of_character(&app, &character)) {
                            Some(login) if !character.is_empty() => match launchergroup::play_character_now(&login, &character) {
                                Ok(said) => said,
                                Err(e) => e,
                            },
                            _ => "The app doesn't know that account's launcher name yet: log any of its characters in once.".to_string(),
                        };
                        log::info!("PI page log in: {character}: {said}");
                        if let Some(view) = app.get_webview(&me) {
                            let detail = serde_json::json!({ "said": said });
                            let _ = view.eval(format!("window.dispatchEvent(new CustomEvent('devils-rage-app:played', {{ detail: {detail} }}));"));
                        }
                    });
                }
                // 18 Dec: a template from the PI page into EVE's templates folder (taken out again
                // after one cycle, or with "Take them out"): eveptemplates.rs.
                "/pi-template-to-eve" if from_seat(&app, &me) => {
                    let get = |k: &str| url.query_pairs().find(|(q, _)| q == k).map(|(_, v)| v.into_owned()).unwrap_or_default();
                    let (who, planet, what, day) = (get("who"), get("planet"), get("what"), get("day"));
                    let body = get("body");
                    let said = match eveptemplates::put(&app, &[&who, &planet, &what], &day, &body) {
                        Ok(name) => format!("In EVE's templates as “{}”: open the colony's Templates in game. The app takes it out again after one cycle.", name.trim_end_matches(".json")),
                        Err(e) => e,
                    };
                    if let Some(view) = app.get_webview(&me) {
                        let detail = serde_json::json!({ "said": said });
                        let _ = view.eval(format!("window.dispatchEvent(new CustomEvent('devils-rage-app:pi-template', {{ detail: {detail} }}));"));
                    }
                }
                "/pi-template-clear" if from_seat(&app, &me) => {
                    let gone = eveptemplates::clear(&app, true);
                    if let Some(view) = app.get_webview(&me) {
                        let detail = serde_json::json!({ "said": format!("Took {gone} template(s) the app had put in out of EVE's templates folder.") });
                        let _ = view.eval(format!("window.dispatchEvent(new CustomEvent('devils-rage-app:pi-template', {{ detail: {detail} }}));"));
                    }
                }
                // 18 Dec (Tsa: one Your accounts page; the launcher scan and the spy signs on it):
                // SeAT's Your accounts asks for this PC's launcher summary and spy check, answered
                // into that page only (it shows them and sends them nowhere). Mark / unmark a spy,
                // read the launcher again, check for app updates.
                "/pc-intel" | "/pc-spy" | "/pc-level" | "/pc-spies-all" | "/launcher-read" | "/check-updates" if me == "accounts" && from_seat(&app, &me) => {
                    let get = |k: &str| url.query_pairs().find(|(q, _)| q == k).map(|(_, v)| v.into_owned()).unwrap_or_default();
                    let path = url.path().to_string();
                    let (name, on, level) = (get("name"), get("on") == "1", get("level"));
                    let (app, me) = (app.clone(), me.clone());
                    tauri::async_runtime::spawn(async move {
                        let mut said = String::new();
                        match path.as_str() {
                            "/pc-spy" => {
                                if let Err(e) = pcaccounts::pc_set_spy(app.clone(), name.clone(), on) {
                                    said = e;
                                } else {
                                    said = format!("{name}: {}", if on { "marked as a spy on this PC" } else { "not a spy any more" });
                                }
                            }
                            "/pc-level" => {
                                said = match pcaccounts::pc_set_level(app.clone(), name.clone(), level.clone()) {
                                    Ok(()) => format!("{name}: {}", match level.as_str() { "spy" => "a spy (this PC only)", "full" => "full access", "ally" => "ally", "public" => "public", _ => "not decided" }),
                                    Err(e) => e,
                                };
                            }
                            // 26 Dec: everyone on these launcher accounts SeAT and the mapper don't know
                            // (the page asked first, with the count).
                            "/pc-spies-all" => {
                                launcherintel::split_runs(&app).await;
                                let for_mark = app.clone();
                                let marked = tauri::async_runtime::spawn_blocking(move || launcherintel::mark_all(&for_mark)).await.unwrap_or(0);
                                said = format!("{marked} characters marked as spies on this PC");
                            }
                            "/launcher-read" => {
                                said = match launchergroup::launcher_survey().await {
                                    Ok(text) | Err(text) => text,
                                };
                            }
                            "/check-updates" => {
                                commands::check_updates(app.clone());
                                said = "Checking for app updates…".into();
                            }
                            _ => {}
                        }
                        launcherintel::split_runs(&app).await;
                        let for_read = app.clone();
                        let (launcher, spies) = tauri::async_runtime::spawn_blocking(move || (launcherintel::launcher_summary(for_read.clone()), launcherintel::spy_check(for_read)))
                            .await
                            .unwrap_or_default();
                        let detail = serde_json::json!({ "launcher": launcher, "spies": spies, "said": said });
                        if let Some(view) = app.get_webview(&me) {
                            let _ = view.eval(format!("window.dispatchEvent(new CustomEvent('devils-rage-app:pc-intel', {{ detail: {detail} }}));"));
                        }
                    });
                }
                // 17 Dec: the PI page's Log in: which PI launch groups bring in who's due, and who
                // goes in on their own (launch.rs pi_login_plan). Answered into that page only.
                "/pi-login-plan" if from_seat(&app, &me) => {
                    let due: Vec<String> = url.query_pairs().filter(|(k, _)| k == "due").map(|(_, v)| v.chars().take(40).collect()).take(200).collect();
                    let (app, me) = (app.clone(), me.clone());
                    tauri::async_runtime::spawn(async move {
                        let plan = launch::pi_login_plan(&app, &due).await;
                        if let Some(view) = app.get_webview(&me) {
                            let _ = view.eval(format!("window.dispatchEvent(new CustomEvent('devils-rage-app:pi-plan', {{ detail: {plan} }}));"));
                        }
                    });
                }
                // 17 Dec: start one of the launcher's launch groups (the page asked first about anyone
                // in space).
                "/pi-launch-group" if from_seat(&app, &me) => {
                    let group: String = url.query_pairs().find(|(k, _)| k == "name").map(|(_, v)| v.chars().take(60).collect()).unwrap_or_default();
                    let (app, me) = (app.clone(), me.clone());
                    tauri::async_runtime::spawn(async move {
                        let said = match launchergroup::launch_group(group.clone()).await {
                            Ok(s) => s,
                            Err(e) => e,
                        };
                        log::info!("PI page launch group {group}: {said}");
                        if let Some(view) = app.get_webview(&me) {
                            let detail = serde_json::json!({ "said": said, "group": group });
                            let _ = view.eval(format!("window.dispatchEvent(new CustomEvent('devils-rage-app:played', {{ detail: {detail} }}));"));
                        }
                    });
                }
                // Patch 74: move one character's settings files aside (the archive folder), asked on Your accounts.
                "/pc-other-archive" if from_seat(&app, &me) => {
                    let id = url.query_pairs().find(|(k, _)| k == "id").and_then(|(_, v)| v.parse::<u64>().ok());
                    let name = url.query_pairs().find(|(k, _)| k == "name").map(|(_, v)| v.chars().take(40).collect::<String>());
                    if let Some(id) = id {
                        let folder = url.query_pairs().find(|(k, _)| k == "profile").map(|(_, v)| v.into_owned()).filter(|p| !p.is_empty());
                        let said = match pcaccounts::archive_character(id, name.as_deref(), folder.as_deref()) {
                            Ok(n) => format!("Moved {n} settings file(s) to the {} folder.", pcaccounts::ARCHIVE),
                            Err(e) => e,
                        };
                        if let Some(view) = app.get_webview(&me) {
                            let detail = serde_json::json!({ "id": id, "said": said });
                            let _ = view.eval(format!("window.dispatchEvent(new CustomEvent('devils-rage-app:pc-archived', {{ detail: {detail} }}));"));
                        }
                    }
                }
                "/pc-other-delete" if from_seat(&app, &me) => {
                    let id = url.query_pairs().find(|(k, _)| k == "id").and_then(|(_, v)| v.parse::<u64>().ok());
                    let name = url.query_pairs().find(|(k, _)| k == "name").map(|(_, v)| v.chars().take(40).collect::<String>());
                    if let Some(id) = id {
                        let folder = url.query_pairs().find(|(k, _)| k == "profile").map(|(_, v)| v.into_owned()).filter(|p| !p.is_empty());
                        let said = match pcaccounts::delete_character(id, name.as_deref(), folder.as_deref()) {
                            Ok(n) => format!("Deleted {n} settings file(s)."),
                            Err(e) => e,
                        };
                        if let Some(view) = app.get_webview(&me) {
                            let detail = serde_json::json!({ "id": id, "said": said });
                            let _ = view.eval(format!("window.dispatchEvent(new CustomEvent('devils-rage-app:pc-archived', {{ detail: {detail} }}));"));
                        }
                    }
                }
                "/pc-open-folder" if from_seat(&app, &me) => {
                    if let Some(id) = url.query_pairs().find(|(k, _)| k == "id").and_then(|(_, v)| v.parse::<u64>().ok()) {
                        let folder = url.query_pairs().find(|(k, _)| k == "profile").map(|(_, v)| v.into_owned()).filter(|p| !p.is_empty());
                        pcaccounts::open_folder(id, folder.as_deref());
                    }
                }
                // Patch 74: an account's own profile folder named after its EVE login.
                "/pc-account-profile" if from_seat(&app, &me) => {
                    if let Some(user) = url.query_pairs().find(|(k, _)| k == "user").and_then(|(_, v)| v.parse::<u64>().ok()) {
                        let arg = |k: &str| url.query_pairs().find(|(q, _)| q == k).map(|(_, v)| v.chars().take(40).collect::<String>());
                        let (name, from) = (arg("name"), arg("from"));
                        let folder_do = arg("folder");
                        let said = if let (Some(what), Some(profile)) = (folder_do.as_deref(), arg("profile")) {
                            // 23 Nov: archive / delete a whole profile folder from Your accounts
                            // (every EVE client and the launcher closed; delete keeps a snapshot).
                            match what {
                                "archive" => snapshots::profile_folder_archive(profile),
                                "delete" => snapshots::profile_folder_delete(profile),
                                _ => Err("Unknown folder action.".into()),
                            }
                        } else if url.query_pairs().any(|(k, v)| k == "forget" && v == "1") {
                            pcaccounts::set_own(&app, user, "")
                        } else if let Some(existing) = arg("use") {
                            pcaccounts::set_own(&app, user, &existing)
                        } else {
                            pcaccounts::make_account_profile(&app, user, name.as_deref(), from.as_deref())
                        }
                        .unwrap_or_else(|e| e);
                        if let Some(view) = app.get_webview(&me) {
                            let detail = serde_json::json!({ "user": user, "said": said });
                            let _ = view.eval(format!("window.dispatchEvent(new CustomEvent('devils-rage-app:pc-profile', {{ detail: {detail} }}));"));
                        }
                    }
                }
                "/eve-apps" if from_seat(&app, &me) => {
                    let character = url.query_pairs().find(|(k, _)| k == "character").and_then(|(_, v)| v.parse::<u64>().ok());
                    let login = url.query_pairs().find(|(k, _)| k == "login").map(|(_, v)| v.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-' || *c == '.').take(40).collect::<String>());
                    if let Some(character) = character {
                        eveapps::open(&app, character, login.as_deref());
                    }
                }
                "/pc-spy" if from_seat(&app, &me) => {
                    let name = url.query_pairs().find(|(k, _)| k == "name").map(|(_, v)| v.chars().take(40).collect::<String>()).unwrap_or_default();
                    let on = url.query_pairs().any(|(k, v)| k == "on" && v == "1");
                    if !name.trim().is_empty() {
                        incognito::set_spy(&app, &name, on);
                    }
                }
                "/pc-other-hide" if from_seat(&app, &me) => {
                    let id = url.query_pairs().find(|(k, _)| k == "id").and_then(|(_, v)| v.parse::<u64>().ok());
                    let hidden = url.query_pairs().any(|(k, v)| k == "hidden" && v == "1");
                    if let Some(id) = id {
                        pcaccounts::hide_other(&app, id, hidden);
                    }
                    seatsync::send_pc_accounts(&app, &me);
                }
                "/incognito-hide" if from_seat(&app, &me) => {
                    let name = url.query_pairs().find(|(k, _)| k == "name").map(|(_, v)| v.chars().take(40).collect::<String>()).unwrap_or_default();
                    let hidden = url.query_pairs().any(|(k, v)| k == "hidden" && v == "1");
                    if !name.trim().is_empty() {
                        incognito::incognito_hide(app.clone(), name, hidden);
                    }
                    seatsync::send_pc_accounts(&app, &me);
                }
                "/parsec" => log::warn!("ignored /parsec from a non-SeAT window ({me})"),
                _ => scanner::signal(&app, &me, &url),
            }
            return NewWindowResponse::Deny;
        }

        // Directors switched the app-window pop-out off: a plain window instead.
        if url.as_str() == "about:blank" && !appconfig::feature_on("scanner_pop_out") {
            return NewWindowResponse::Allow;
        }

        if url.as_str() == "about:blank" {
            return match scanner::open(&app, &marker, url, features, &me) {
                Some(window) => NewWindowResponse::Create { window },
                None => NewWindowResponse::Deny,
            };
        }

        let ours = url.host_str().is_some_and(in_app_host);
        if !ours {
            open_in_browser(&app, &me, url.as_str());
            return NewWindowResponse::Deny;
        }

        // Cameras: "Share a camera" and the camera wall get a window of their own, so the map
        // stays where it is (the share page keeps streaming while it's open).
        if camera_window(&url).is_some() {
            open_camera_window(&app, &marker, url);
            return NewWindowResponse::Deny;
        }

        let solo = url.query_pairs().any(|(k, v)| k == "solo" && v == "1");
        // A link of ours that asks for a new tab (SeAT's Discord connector "register" button,
        // target="_blank"): the app has no tabs, and an allowed new window never showed, so
        // the button did nothing. It opens in the app's page instead.
        let our_site = url.host_str() == Some(host_of(SEAT_URL)) || is_mapper(&url);
        if !solo && our_site {
            log::info!("new window for {} opened in the app's page instead", url.path());
            tauri::async_runtime::spawn(async move {
                if let Some(app) = mainthread::app() {
                    go(app, url)
                }
            });
            return NewWindowResponse::Deny;
        }
        if !solo {
            return NewWindowResponse::Allow;
        }

        let character: String = url
            .query_pairs()
            .find(|(k, _)| k == "as")
            .map(|(_, v)| v.chars().filter(char::is_ascii_digit).collect())
            .unwrap_or_default();
        // ?popout=1: the mapper opened this character's window only to host its own
        // pop-out (a second, third... pop-out). The window stays hidden; the pop-out
        // is what you see, and closing the pop-out closes it.
        let host = url.query_pairs().any(|(k, v)| k == "popout" && v == "1");
        let label = if host {
            format!("pophost-{character}")
        } else {
            format!("solo-{character}")
        };

        if let Some(existing) = app.get_webview_window(&label) {
            if host {
                scanner::focus_for(&app, &label);
            } else {
                let _ = existing.navigate(url);
                let _ = existing.set_focus();
            }
            return NewWindowResponse::Deny;
        }

        match WebviewWindowBuilder::new(&app, &label, WebviewUrl::External(url))
            .disable_drag_drop_handler()
            .window_features(features)
            .title("Devil's Rage")
            .always_on_top(!host)
            .visible(!host)
            .skip_taskbar(host)
            .initialization_script(marker.clone())
            .on_page_load({
                let app = app.clone();
                let label = label.clone();
                move |_, payload| {
                    if matches!(payload.event(), PageLoadEvent::Started) {
                        scanner::close_for_parent(&app, &label);
                    }
                }
            })
            .on_new_window(new_window_handler(
                app.clone(),
                marker.clone(),
                label.clone(),
            ))
            .build()
        {
            Ok(window) => NewWindowResponse::Create { window },
            Err(_) => NewWindowResponse::Allow,
        }
    }
}

/// The mapper's marker script, kept for windows the app opens itself (patch 74: the client bar's 📹).
static APP_MARKER: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Patch 74: the client bar's 📹 — is Share a camera open? If not, open it for the map the
/// mapper shows. Ok(true) = it was already open (the bar can talk to it now).
pub(crate) fn camera_share(app: &AppHandle) -> Result<bool, String> {
    if app.get_webview("cameras").is_some() {
        return Ok(true);
    }
    let mapper = app.get_webview(MAPPER_VIEW).and_then(|v| v.url().ok()).ok_or("the mapper isn't open")?;
    let parts: Vec<&str> = mapper.path().trim_matches('/').split('/').collect();
    let slug = match parts.as_slice() {
        ["maps", slug, ..] if from_mapper(app, MAPPER_VIEW) => *slug,
        _ => return Err("Open your map in the app first, then try again.".into()),
    };
    let url = mapper.join(&format!("/maps/{slug}/cameras/share")).map_err(|e| e.to_string())?;
    let marker = APP_MARKER.get().cloned().unwrap_or_default();
    open_camera_window_at(app, &marker, url, true);
    Ok(false)
}

/// 30 Nov: Share a camera on screen (opened if it isn't running).
pub(crate) fn show_camera_share(app: &AppHandle) -> Result<String, String> {
    if let Some(window) = app.get_webview_window("cameras") {
        if window.outer_position().is_ok_and(|p| p.x <= OFF_SCREEN as i32 + 100) {
            let _ = window.center();
        }
        let _ = window.set_skip_taskbar(false);
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        tell_camera_window(app);
        return Ok("Share a camera is up.".into());
    }
    let base = mapper_map(app)?;
    let url = base.join("cameras/share").map_err(|e| e.to_string())?;
    let marker = APP_MARKER.get().cloned().unwrap_or_default();
    open_camera_window_at(app, &marker, url, false);
    Ok("Opening Share a camera.".into())
}

/// The map's slug when the app's mapper view is on a map.
fn mapper_map(app: &AppHandle) -> Result<Url, String> {
    let mapper = app.get_webview(MAPPER_VIEW).and_then(|v| v.url().ok()).ok_or("the mapper isn't open")?;
    let parts: Vec<&str> = mapper.path().trim_matches('/').split('/').collect();
    match parts.as_slice() {
        ["maps", slug, ..] if from_mapper(app, MAPPER_VIEW) => mapper.join(&format!("/maps/{slug}/")).map_err(|e| e.to_string()),
        _ => Err("Open your map in the app first, then try again.".into()),
    }
}

/// 28 Dec: asks for the camera page (a client on / off, what it watches) while it's still loading
/// wait here, the newest per client, instead of getting lost.
struct CameraAsks {
    ready: bool,
    waiting: Vec<(std::time::Instant, serde_json::Value)>,
}
static CAMERA_ASKS: std::sync::Mutex<CameraAsks> = std::sync::Mutex::new(CameraAsks { ready: false, waiting: Vec::new() });

fn send_camera_ask(app: &AppHandle, detail: &serde_json::Value) {
    if let Some(view) = app.get_webview("cameras") {
        let _ = view.eval(format!("window.dispatchEvent(new CustomEvent('devils-rage-app:camera', {{ detail: {detail} }}));"));
    }
}

pub(crate) fn camera_ask(app: &AppHandle, detail: serde_json::Value) {
    {
        let mut asks = CAMERA_ASKS.lock().unwrap();
        if !asks.ready || app.get_webview("cameras").is_none() {
            asks.waiting.retain(|(_, old)| old["client"] != detail["client"]);
            asks.waiting.push((std::time::Instant::now(), detail));
            return;
        }
    }
    send_camera_ask(app, &detail);
}

/// 30 Nov: a window opened across a screen's edge is pulled back onto the screen most of it is on.
fn keep_on_screen(window: &tauri::WebviewWindow) {
    let (Ok(Some(monitor)), Ok(at), Ok(size)) = (window.current_monitor(), window.outer_position(), window.outer_size()) else { return };
    let (left, top) = (monitor.position().x, monitor.position().y);
    let (right, bottom) = (left + monitor.size().width as i32, top + monitor.size().height as i32);
    let x = at.x.min(right - size.width as i32).max(left);
    let y = at.y.min(bottom - size.height as i32).max(top);
    if (x, y) != (at.x, at.y) {
        let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
    }
}

/// The 👁 list's size.
const WATCH_LIST: (f64, f64) = (360.0, 520.0);

/// 28 Dec: the 👁 list by its button, on the screen the button is on (clientboxes.rs).
fn put_watch_list(window: &tauri::WebviewWindow, x: Option<i32>, y: Option<i32>) {
    let (Some(x), Some(y)) = (x, y) else { return };
    let screens = previewtools::monitors(window.app_handle());
    let scale = window.app_handle().monitor_from_point(x as f64, y as f64).ok().flatten().map_or(1.0, |m| m.scale_factor());
    let (w, h) = ((WATCH_LIST.0 * scale).round() as i32, (WATCH_LIST.1 * scale).round() as i32);
    let (x, y) = clientboxes::keep_on_screen_of(&screens, x, y, w, h);
    // Twice: on the way to a screen with another scale, Windows resizes it.
    for _ in 0..2 {
        let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
        let _ = window.set_size(tauri::PhysicalSize::new(w as u32, h as u32));
    }
}

/// 30 Nov: the client bar's 👁 Watch: Share a camera starts in the background (if it isn't
/// running), and the map's small "what to watch" list opens by the bar.
pub(crate) fn watch_picker(app: &AppHandle, client: &str, x: Option<i32>, y: Option<i32>) -> Result<String, String> {
    let base = mapper_map(app)?;
    let _ = camera_share(app)?;
    let mut url = base.join("cameras/watch").map_err(|e| e.to_string())?;
    url.query_pairs_mut().append_pair("client", client);
    let marker = APP_MARKER.get().cloned().unwrap_or_default();
    if let Some(existing) = app.get_webview_window("watchpick") {
        let _ = existing.navigate(url);
        put_watch_list(&existing, x, y);
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok("Pick what to watch.".into());
    }
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        let built = WebviewWindowBuilder::new(&app2, "watchpick", WebviewUrl::External(url))
            .disable_drag_drop_handler()
            .title("Devil's Rage · watch")
            .inner_size(WATCH_LIST.0, WATCH_LIST.1)
            .decorations(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .visible(false)
            .initialization_script(marker.clone())
            .on_new_window(new_window_handler(app2.clone(), marker, "watchpick".to_string()))
            .build();
        match built {
            Ok(window) => {
                put_watch_list(&window, x, y);
                let _ = window.show();
                let _ = window.set_focus();
            }
            Err(err) => log::warn!("couldn't open the watch list: {err}"),
        }
    });
    Ok("Pick what to watch.".into())
}

/// Cameras: opens (or brings up) the cameras / camera wall window. Built off the page's own
/// event (like `go`), so a page waiting on the answer never holds it up.
fn open_camera_window(app: &AppHandle, marker: &str, url: Url) {
    open_camera_window_at(app, marker, url, false);
}

/// 28 Dec: tell the Share a camera page whether anyone can see it: hidden, it stops pulling the
/// clients' pictures (the triggers and clips run without them, nativewatch.rs).
fn tell_camera_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window("cameras") else { return };
    let away = window.outer_position().is_ok_and(|p| p.x <= OFF_SCREEN as i32 + 100);
    let shown = !away && window.is_visible().unwrap_or(true) && !window.is_minimized().unwrap_or(false);
    let _ = window.eval(format!("window.dispatchEvent(new CustomEvent('devils-rage-app:watch-window', {{ detail: {{ shown: {shown} }} }}));"));
}

/// Off every screen and out of the taskbar, still working.
fn put_camera_window_away(window: &tauri::WebviewWindow) {
    let _ = window.unminimize();
    let _ = window.set_skip_taskbar(true);
    let _ = window.set_position(tauri::PhysicalPosition::new(OFF_SCREEN as i32, OFF_SCREEN as i32));
    tell_camera_window(window.app_handle());
}

/// Where Share a camera waits when it runs in the background (off every screen; it keeps
/// working there, see the WebView2 switches in `run`).
const OFF_SCREEN: f64 = -32000.0;

/// 30 Nov: `background`: Share a camera opens off-screen (the client bar's camera / watch buttons
/// run it; Tsa: "I don't want to have that popup"). Opened from the map, it comes on screen.
pub(crate) fn open_camera_window_at(app: &AppHandle, marker: &str, url: Url, background: bool) {
    let Some(label) = camera_window(&url) else { return };
    if let Some(existing) = app.get_webview_window(label) {
        if existing.url().ok().map(|u| u.path().to_string()) != Some(url.path().to_string()) || label == "watchpick" {
            let _ = existing.navigate(url);
        }
        if !background {
            if existing.outer_position().is_ok_and(|p| p.x <= OFF_SCREEN as i32 + 100) {
                let _ = existing.center();
            }
            let _ = existing.set_skip_taskbar(false);
            let _ = existing.unminimize();
            let _ = existing.show();
            let _ = existing.set_focus();
            tell_camera_window(app);
        }
        return;
    }
    log::info!("opening the {label} window ({}{})", url.path(), if background { ", not shown" } else { "" });
    if label == "cameras" {
        CAMERA_ASKS.lock().unwrap().ready = false;
    }
    let app = app.clone();
    let marker = marker.to_string();
    tauri::async_runtime::spawn(async move {
        let mut builder = WebviewWindowBuilder::new(&app, label, WebviewUrl::External(url))
            .disable_drag_drop_handler()
            .title(match label {
                "cameras" => "Devil's Rage · share a camera",
                "watchpick" => "Devil's Rage · watch",
                _ => "Devil's Rage · camera wall",
            })
            .inner_size(1360.0, 860.0)
            .initialization_script(marker.clone())
            .on_new_window(new_window_handler(app.clone(), marker, label.to_string()));
        if background {
            builder = builder.position(OFF_SCREEN, OFF_SCREEN).focused(false).skip_taskbar(true);
        }
        match builder.build() {
            Ok(window) => {
                if label == "cameras" {
                    // 28 Dec: its ✕ only puts it away: the clients go on watching without it
                    // (its own Close button stops them).
                    let this = window.clone();
                    window.on_window_event(move |event| {
                        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                            api.prevent_close();
                            put_camera_window_away(&this);
                        }
                    });
                }
                if background {
                    put_camera_window_away(&window);
                } else {
                    // 28 Dec (Tsa: it overflowed onto the next screen): Windows picks the spot.
                    keep_on_screen(&window);
                    let _ = window.set_focus();
                }
            }
            Err(err) => log::warn!("couldn't open the {label} window: {err}"),
        }
    });
}

/// Cameras: the window a camera page of the mapper opens in ("cameras" for Share a camera,
/// "camwall" for the wall), or None for any other page.
fn camera_window(url: &Url) -> Option<&'static str> {
    if !is_mapper(url) {
        return None;
    }
    let parts: Vec<&str> = url.path().trim_matches('/').split('/').collect();
    match parts.as_slice() {
        ["maps", _, "cameras", "share"] => Some("cameras"),
        ["maps", _, "cameras", "watch"] => Some("watchpick"),
        ["maps", _, "cameras"] => Some("camwall"),
        _ => None,
    }
}

/// A link to another site (zKillboard, Dotlan, ...): the normal browser opens it. Off the
/// window's own thread, and logged, so a link that doesn't open shows up in the app log.
fn open_in_browser(app: &AppHandle, from: &str, url: &str) {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        log::warn!("not opening {url} from {from}: not a web address");
        return;
    }
    log::info!("opening in the browser (from {from}): {url}");
    let _ = app;
    let url = url.to_string();
    std::thread::spawn(move || {
        let Some(app) = mainthread::app() else { return };
        if let Err(err) = app.opener().open_url(&url, None::<&str>) {
            log::warn!("couldn't open {url} in the browser: {err}");
        }
    });
}

/// Whether window `me` shows a mapper page (only those may write the clipboard or ask for attention).
fn from_mapper(app: &AppHandle, me: &str) -> bool {
    app.get_webview(me)
        .and_then(|w| w.url().ok())
        .is_some_and(|u| is_mapper(&u))
}

/// Whether window `me` shows this PC's own mapper.
fn from_local(app: &AppHandle, me: &str) -> bool {
    app.get_webview(me).and_then(|w| w.url().ok()).is_some_and(|u| localmapper::is_ours(&u))
}

/// Whether window `me` shows a SeAT page (the PI screen's Parsec button).
fn from_seat(app: &AppHandle, me: &str) -> bool {
    app.get_webview(me)
        .and_then(|w| w.url().ok())
        .is_some_and(|u| u.host_str() == Some(host_of(SEAT_URL)))
}

/// Windows the mapper put on top of EVE while a jump prompt waits (Patch 47), to put back after.
static RAISED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// A mapper page asking for something only the app can do (Patch 47):
/// - /clipboard?text=... : put the text on the clipboard (works while EVE has focus);
/// - /attention?on=1|0   : keep this window on top of EVE, without taking focus, while the
///   jump prompt waits for you (no scanner pop-out open to answer it in), then put it back.
fn page_signal(app: &AppHandle, me: &str, url: &Url) {
    let param = |key: &str| {
        url.query_pairs()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    };
    match url.path() {
        "/clipboard" => {
            let text = param("text").unwrap_or_default();
            if text.is_empty() || text.len() > 4000 {
                return;
            }
            match clipboard::write(&text) {
                Ok(()) => log::info!("copied for the mapper: {}", text.trim()),
                Err(err) => log::warn!("couldn't write the clipboard: {err}"),
            }
        }
        "/attention" => {
            let Some(window) = window_of(app, me) else { return };
            let on = param("on").as_deref() == Some("1") && appconfig::feature_on("jump_attention");
            let mut raised = RAISED.lock().unwrap();
            if on {
                if raised.iter().any(|l| l == me) {
                    return;
                }
                // Already pinned (a character's own window): nothing to do or undo.
                if window.is_always_on_top().unwrap_or(false) {
                    return;
                }
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_always_on_top(true);
                raised.push(me.to_string());
                log::info!("{me} kept on top of EVE while the jump prompt waits");
            } else if let Some(i) = raised.iter().position(|l| l == me) {
                raised.remove(i);
                let _ = window.set_always_on_top(false);
            }
        }
        _ => {}
    }
}


#[cfg(test)]
mod camera_window_tests {
    use super::*;

    #[test]
    fn camera_pages_get_their_own_window() {
        let at = |path: &str| camera_window(&Url::parse(&format!("{MAPPER_URL}{path}")).unwrap());
        assert_eq!(at("/maps/daisy-1/cameras/share"), Some("cameras"));
        assert_eq!(at("/maps/daisy-1/cameras"), Some("camwall"));
        assert_eq!(at("/maps/daisy-1"), None);
        assert_eq!(at("/maps/daisy-1/camera-feed"), None);
        assert_eq!(camera_window(&Url::parse("https://example.com/maps/x/cameras").unwrap()), None);
    }
}

#[cfg(test)]
mod link_script_tests {
    use super::*;

    /// 8 Dec: links between the app's own pages (http://tauri.localhost/... on Windows) stay
    /// in the app; only other websites go to the normal browser.
    #[test]
    fn the_apps_own_pages_count_as_ours_in_the_link_script() {
        let ours = SHORTCUTS.lines().find(|l| l.contains("const OURS")).expect("the OURS pattern");
        assert!(ours.contains("(^|\\.)(localhost|"), "{ours}");
        assert!(!ours.contains("zkillboard"));
    }
}
