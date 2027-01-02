//! 1 Jan 2027 (Tsa: "Do the mapper fully in the app now, I want this whole setup to work standalone
//! without relying on our server"): the corp's mapper, the whole of it, running on this PC.
//!
//! It's the same mapper as on the server, as a package (the mapper's own code, PHP for Windows and a
//! database with EVE's systems), downloaded once from our GitHub, checked against the checksum built
//! into this app, and started and stopped with the app. It answers this PC only. Who flies here and
//! where they are comes from EVE's chat logs, as always; nobody has to log in anywhere.
//!
//! While the corp's mapper is the one in use, this one sits ready with one small process and keeps a
//! copy of the corp's map (the mapper's page brings it, useLocalCopy.ts). In use, it runs in full.

use std::collections::{BTreeSet, HashMap};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tauri::Url;

/// Where its pages are: the same address every time, so the browser part remembers things.
const PORT: u16 = 47617;
/// Requests at the same time, in use.
const WORKERS: usize = 3;
const HOST: &str = "127.0.0.1";

/// The package this app was made for.
#[derive(Debug, Clone, Default, Deserialize)]
struct Package {
    version: String,
    url: String,
    size: u64,
    sha256: String,
}

fn package() -> Package {
    serde_json::from_str(include_str!("../local-mapper.json")).unwrap_or_default()
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct State {
    /// This build of the app can run one (Windows, and a package to fetch).
    pub possible: bool,
    /// Switched on in Settings.
    pub on: bool,
    /// The Mapper tab opens this PC's.
    pub in_use: bool,
    /// "off", "downloading", "unpacking", "starting", "ready" or "error".
    pub phase: &'static str,
    pub got: u64,
    pub size: u64,
    pub error: Option<String>,
    pub version: String,
    /// What the mapper here says: its maps, and when they were copied.
    pub maps: serde_json::Value,
    /// The corp's mapper doesn't answer.
    pub server_away: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static WEB_PORT: AtomicU16 = AtomicU16::new(0);
static KEY: Mutex<String> = Mutex::new(String::new());
static READY: AtomicBool = AtomicBool::new(false);
/// Try again now (Settings' button), instead of after the pause.
static AGAIN: AtomicBool = AtomicBool::new(false);

fn set(change: impl FnOnce(&mut State)) {
    let mut guard = STATE.lock().unwrap();
    change(guard.get_or_insert_with(State::default));
}

pub fn state() -> State {
    STATE.lock().unwrap().clone().unwrap_or_default()
}

/// Whether an address is this PC's mapper.
pub fn is_ours(url: &Url) -> bool {
    let port = WEB_PORT.load(Ordering::Relaxed);
    port != 0 && url.scheme() == "http" && url.host_str() == Some(HOST) && url.port() == Some(port)
}

pub fn ready() -> bool {
    READY.load(Ordering::Relaxed)
}

/// The address the Mapper tab opens: signs in by itself.
pub fn enter_url(map: Option<u64>) -> Option<Url> {
    let port = WEB_PORT.load(Ordering::Relaxed);
    if port == 0 || !ready() {
        return None;
    }
    let key = KEY.lock().unwrap().clone();
    Url::parse(&format!("http://{HOST}:{port}/local/enter?key={key}{}", map.map(|m| format!("&map={m}")).unwrap_or_default())).ok()
}

/// Ask it something (the app is the only one with the key).
fn ask(method: &str, path: &str, body: Option<Vec<u8>>, wait: Duration) -> Result<(u16, Vec<u8>), String> {
    let port = WEB_PORT.load(Ordering::Relaxed);
    if port == 0 {
        return Err("it isn't running".into());
    }
    let key = KEY.lock().unwrap().clone();
    let (method, url) = (method.to_string(), format!("http://{HOST}:{port}{path}"));
    tauri::async_runtime::block_on(async move {
        let client = crate::http_client();
        let mut request = if method == "POST" { client.post(url) } else { client.get(url) };
        request = request.header("X-Local-Key", key).header("Accept", "application/json").timeout(wait);
        if let Some(body) = body {
            request = request.header("Content-Type", "application/json").body(body);
        }
        let response = request.send().await.map_err(|e| e.to_string())?;
        let status = response.status().as_u16();
        Ok((status, response.bytes().await.map_err(|e| e.to_string())?.to_vec()))
    })
}

fn tell(path: &str, body: &serde_json::Value) -> bool {
    matches!(ask("POST", path, Some(body.to_string().into_bytes()), Duration::from_secs(20)), Ok((200..=299, _)))
}

// ------------------------------------------------------------------ what the corp's page asks

/// The corp's mapper page in this app: how it is here, a copy of its map, and what was done here.
/// `what` is the part after /mapper- in the address.
pub fn from_page(what: &str, query: &str, method: &str, body: &[u8]) -> (u16, Vec<u8>) {
    let answer = |r: Result<(u16, Vec<u8>), String>| r.unwrap_or_else(|e| (503, serde_json::json!({ "error": e }).to_string().into_bytes()));
    let number = |name: &str| query.split('&').find_map(|p| p.strip_prefix(name)?.strip_prefix('=')).and_then(|v| v.parse::<u64>().ok());
    match (method, what) {
        ("GET", "state") => {
            let s = state();
            let maps = if ready() { ask("GET", "/local/state", None, Duration::from_secs(20)).ok().and_then(|(_, b)| serde_json::from_slice::<serde_json::Value>(&b).ok()).map(|v| v["maps"].clone()).unwrap_or_default() } else { serde_json::Value::Null };
            if !maps.is_null() {
                set(|s| s.maps = maps.clone());
            }
            (200, serde_json::json!({ "on": s.on && ready(), "maps": maps }).to_string().into_bytes())
        }
        // While this PC's is in use its map is the newer one: nothing may go over it unasked.
        ("POST", "copy") if state().in_use && number("over") != Some(1) => (409, b"{\"taken\":false}".to_vec()),
        ("POST", "copy") => answer(ask("POST", if number("over") == Some(1) { "/local/copy?over=1" } else { "/local/copy" }, Some(body.to_vec()), Duration::from_secs(120))),
        ("GET", "changes") => answer(ask("GET", &format!("/local/changes?map={}", number("map").unwrap_or(0)), None, Duration::from_secs(60))),
        _ => (404, b"{}".to_vec()),
    }
}

// ------------------------------------------------------------------ files

fn base() -> Option<PathBuf> {
    crate::shared::app_local("mapper")
}

fn data() -> Option<PathBuf> {
    base().map(|b| b.join("data"))
}

fn installed(version: &str) -> Option<PathBuf> {
    let folder = base()?.join(version);
    folder.join("complete.txt").is_file().then_some(folder)
}

fn sha256(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        context.update(&buf[..n]);
    }
    Ok(context.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect())
}

fn download(p: &Package, to: &Path) -> Result<(), String> {
    let url = p.url.clone();
    let to = to.to_path_buf();
    tauri::async_runtime::block_on(async move {
        // A line that went dead must not leave it "downloading" for ever.
        let client = reqwest::Client::builder().user_agent(concat!("DevilsRage-App/", env!("CARGO_PKG_VERSION"))).connect_timeout(Duration::from_secs(20)).read_timeout(Duration::from_secs(60)).build().map_err(|e| e.to_string())?;
        let mut response = client.get(url).send().await.map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("GitHub answered {}", response.status()));
        }
        let mut file = std::fs::File::create(&to).map_err(|e| e.to_string())?;
        let mut got = 0u64;
        while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
            file.write_all(&chunk).map_err(|e| e.to_string())?;
            got += chunk.len() as u64;
            set(|s| s.got = got);
        }
        file.sync_all().map_err(|e| e.to_string())
    })
}

/// Unpacks into `to`. Nothing may land outside it.
fn unpack(zip: &Path, to: &Path) -> Result<(), String> {
    let file = std::fs::File::open(zip).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(file)).map_err(|e| e.to_string())?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let Some(name) = entry.enclosed_name() else { return Err("the package has a file with a bad name".into()) };
        let target = to.join(name);
        if entry.is_dir() {
            std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut out = std::fs::File::create(&target).map_err(|e| format!("{}: {e}", target.display()))?;
        std::io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The package on this PC, fetched and checked if it isn't.
fn install(p: &Package) -> Result<PathBuf, String> {
    if let Some(folder) = installed(&p.version) {
        return Ok(folder);
    }
    let base = base().ok_or("no folder for it")?;
    std::fs::create_dir_all(&base).map_err(|e| e.to_string())?;
    let zip = base.join("download.zip");
    set(|s| {
        s.phase = "downloading";
        s.got = 0;
        s.size = p.size;
    });
    log::info!("local mapper: downloading {} ({} MB)", p.version, p.size / 1_048_576);
    // One that's already here (the app was closed right after the download) will do.
    if sha256(&zip).ok().as_deref() != Some(p.sha256.as_str()) {
        download(p, &zip)?;
        let got = sha256(&zip).map_err(|e| e.to_string())?;
        if got != p.sha256 {
            let _ = std::fs::remove_file(&zip);
            log::warn!("local mapper: the download's checksum is {got}, not {}", p.sha256);
            return Err("the download wasn't complete (wrong checksum)".into());
        }
    }
    set(|s| s.phase = "unpacking");
    let folder = base.join(&p.version);
    let _ = std::fs::remove_dir_all(&folder);
    unpack(&zip, &folder)?;
    std::fs::write(folder.join("complete.txt"), &p.sha256).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&zip);
    Ok(folder)
}

/// Older packages go once the new one runs (never the data folder).
fn tidy(current: &str) {
    let Some(base) = base() else { return };
    for entry in std::fs::read_dir(base).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if entry.path().join("complete.txt").is_file() && name != current && name != "data" {
            log::info!("local mapper: removing the old package {name}");
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn random_hex(bytes: usize) -> String {
    use ring::rand::SecureRandom;
    let mut buf = vec![0u8; bytes];
    ring::rand::SystemRandom::new().fill(&mut buf).expect("Windows gives random numbers");
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// The mapper's own secret, kept with its data: it keeps you signed in over restarts.
fn app_key(data: &Path) -> std::io::Result<String> {
    let file = data.join("app.key");
    if let Ok(key) = std::fs::read_to_string(&file) {
        if key.trim().len() == 32 {
            return Ok(key.trim().to_string());
        }
    }
    let key = random_hex(16);
    crate::safefile::swap(&file, &key)?;
    Ok(key)
}

// ------------------------------------------------------------------ running it

/// Everything one run needs.
struct Run {
    folder: PathBuf,
    data: PathBuf,
    web: u16,
    ws: u16,
    app_key: String,
}

impl Run {
    fn settings(&self) -> Vec<(&'static str, String)> {
        let text = |p: PathBuf| p.display().to_string();
        // Once: a lock taken inside the list is held to its end, and a second one there waits for ever.
        let key = KEY.lock().unwrap().clone();
        vec![
            ("APP_NAME", "Devils Mapper".into()),
            ("APP_ENV", "production".into()),
            ("APP_DEBUG", "false".into()),
            ("APP_KEY", self.app_key.clone()),
            ("APP_URL", format!("http://{HOST}:{}", self.web)),
            ("LOCAL_MAPPER", "true".into()),
            ("LOCAL_MAPPER_KEY", key.clone()),
            ("LOCAL_MAPPER_REVERB_PORT", self.ws.to_string()),
            ("APP_USER_AGENT", concat!("DevilsRage-App/", env!("CARGO_PKG_VERSION"), " local mapper (github.com/tsawind/devils-rage-app)").into()),
            ("CONTACT_EMAIL", "devils-rage-app@users.noreply.github.com".into()),
            ("DB_CONNECTION", "sqlite".into()),
            ("DB_DATABASE", text(self.data.join("mapper.sqlite"))),
            ("DB_BUSY_TIMEOUT", "10000".into()),
            ("DB_JOURNAL_MODE", "wal".into()),
            ("DB_SYNCHRONOUS", "normal".into()),
            ("DB_TRANSACTION_MODE", "IMMEDIATE".into()),
            ("CACHE_STORE", "file".into()),
            ("QUEUE_CONNECTION", "sync".into()),
            ("SESSION_DRIVER", "file".into()),
            ("SESSION_LIFETIME", "525600".into()),
            ("SESSION_COOKIE", "dr_local_mapper".into()),
            ("BROADCAST_CONNECTION", "reverb".into()),
            ("LOG_CHANNEL", "single".into()),
            ("LOG_LEVEL", "warning".into()),
            ("LARAVEL_STORAGE_PATH", text(self.data.join("storage"))),
            ("REVERB_APP_ID", "local".into()),
            ("REVERB_APP_KEY", self.app_key.chars().take(16).collect()),
            ("REVERB_APP_SECRET", key),
            ("REVERB_HOST", HOST.into()),
            ("REVERB_PORT", self.ws.to_string()),
            ("REVERB_SCHEME", "http".into()),
            ("REVERB_SERVER_HOST", HOST.into()),
            ("REVERB_SERVER_PORT", self.ws.to_string()),
            // Another PHP on this PC has no say in this one.
            ("PHP_INI_SCAN_DIR", String::new()),
        ]
    }

    fn php(&self, arguments: &[&str], inside: &str) -> Command {
        let php = self.folder.join("php");
        let exe = php.join(if cfg!(windows) { "php.exe" } else { "php" });
        let mut command = Command::new(if exe.is_file() { exe } else { PathBuf::from("php") });
        command
            .arg("-c")
            .arg(php.join("php.ini"))
            .arg("-d")
            .arg(format!("extension_dir={}", php.join("ext").display()))
            .arg("-d")
            .arg(format!("curl.cainfo={}", php.join("cacert.pem").display()))
            .arg("-d")
            .arg(format!("openssl.cafile={}", php.join("cacert.pem").display()))
            .args(arguments)
            .current_dir(self.folder.join("app").join(inside))
            .envs(self.settings())
            .env_remove("PHPRC")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            // EVE comes first.
            const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
            command.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
        }
        command
    }

    fn worker(&self, port: u16) -> std::io::Result<Child> {
        let router = self.folder.join("app/vendor/laravel/framework/src/Illuminate/Foundation/resources/server.php");
        self.php(&["-S", &format!("{HOST}:{port}"), "-t", ".", &router.display().to_string()], "public").spawn()
    }
}

fn free_port() -> Option<u16> {
    TcpListener::bind((HOST, 0)).ok()?.local_addr().ok().map(|a| a.port())
}

/// Spreads connections over the workers: PHP's own web server does one request at a time, and one
/// connection is one request (it closes after each).
struct Front {
    workers: Mutex<Vec<(u16, Arc<AtomicUsize>)>>,
}

impl Front {
    fn listen() -> Option<(Arc<Front>, u16)> {
        let listener = (PORT..PORT + 8).find_map(|port| TcpListener::bind((HOST, port)).ok())?;
        let port = listener.local_addr().ok()?.port();
        let front = Arc::new(Front { workers: Mutex::new(Vec::new()) });
        let mine = front.clone();
        std::thread::Builder::new()
            .name("local-mapper".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let front = mine.clone();
                    let _ = std::thread::Builder::new().name("local-mapper-request".into()).stack_size(128 * 1024).spawn(move || front.pass(stream));
                }
            })
            .ok()?;
        Some((front, port))
    }

    fn pass(&self, mut client: TcpStream) {
        let Some((port, busy)) = self.workers.lock().unwrap().iter().min_by_key(|(_, busy)| busy.load(Ordering::SeqCst)).cloned() else {
            let _ = client.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        };
        busy.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut worker) = TcpStream::connect((HOST, port)) {
            let _ = client.set_nodelay(true);
            let _ = worker.set_nodelay(true);
            if let (Ok(mut from), Ok(mut to)) = (client.try_clone(), worker.try_clone()) {
                let up = std::thread::spawn(move || {
                    let _ = std::io::copy(&mut from, &mut to);
                    let _ = to.shutdown(Shutdown::Write);
                });
                let _ = std::io::copy(&mut worker, &mut client);
                let _ = client.shutdown(Shutdown::Both);
                let _ = worker.shutdown(Shutdown::Both);
                let _ = up.join();
            }
        } else {
            let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
        busy.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Programs this app started end with it, however it ends.
#[cfg(windows)]
mod job {
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;
    use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE};

    static JOB: OnceLock<usize> = OnceLock::new();

    pub fn add(child: &std::process::Child) {
        let job = *JOB.get_or_init(|| {
            // SAFETY: an unnamed job of our own; the struct is plain data and its size is given.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if !job.is_null() {
                    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                    SetInformationJobObject(job, JobObjectExtendedLimitInformation, std::ptr::addr_of!(info).cast(), std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32);
                }
                job as usize
            }
        });
        if job != 0 {
            // SAFETY: both handles are open: the job for as long as the app runs, the child's by `child`.
            unsafe { AssignProcessToJobObject(job as _, child.as_raw_handle() as _) };
        }
    }
}

#[cfg(not(windows))]
mod job {
    pub fn add(_child: &std::process::Child) {}
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
    Web(u16),
    Socket,
    Work,
}

struct Running {
    run: Run,
    children: Vec<(Part, Child)>,
    full: bool,
    stopped: Vec<Instant>,
}

impl Running {
    fn start_part(&mut self, part: Part) -> Result<(), String> {
        let child = match part {
            Part::Web(port) => self.run.worker(port),
            Part::Socket => self.run.php(&["artisan", "reverb:start"], "").spawn(),
            Part::Work => self.run.php(&["artisan", "local:work"], "").spawn(),
        }
        .map_err(|e| format!("couldn't start it: {e}"))?;
        job::add(&child);
        self.children.push((part, child));
        Ok(())
    }

    /// In use: all of it. Standing by: one worker, for the copies.
    fn adjust(&mut self, full: bool, front: &Front) -> Result<(), String> {
        let have = self.children.iter().filter(|(p, _)| matches!(p, Part::Web(_))).count();
        for _ in have..if full { WORKERS } else { 1 } {
            let port = free_port().ok_or("no free port")?;
            self.start_part(Part::Web(port))?;
        }
        if full && !self.full {
            self.start_part(Part::Socket)?;
            self.start_part(Part::Work)?;
        }
        if !full && self.full {
            let mut webs = 0;
            self.children.retain_mut(|(part, child)| {
                let keep = matches!(part, Part::Web(_)) && {
                    webs += 1;
                    webs == 1
                };
                if !keep {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                keep
            });
        }
        self.full = full;
        self.show(front);
        Ok(())
    }

    fn show(&self, front: &Front) {
        let mut workers = front.workers.lock().unwrap();
        let ports: Vec<u16> = self.children.iter().filter_map(|(p, _)| if let Part::Web(port) = p { Some(*port) } else { None }).collect();
        workers.retain(|(port, _)| ports.contains(port));
        for port in ports {
            if !workers.iter().any(|(p, _)| *p == port) {
                workers.push((port, Arc::new(AtomicUsize::new(0))));
            }
        }
    }

    /// Any part that ended is started again; too often in a short time is an error.
    fn mend(&mut self, front: &Front) -> Result<(), String> {
        let mut ended = Vec::new();
        self.children.retain_mut(|(part, child)| match child.try_wait() {
            Ok(Some(status)) => {
                log::warn!("local mapper: {part:?} ended ({status})");
                ended.push(*part);
                false
            }
            _ => true,
        });
        if ended.is_empty() {
            return Ok(());
        }
        self.stopped.retain(|at| at.elapsed() < Duration::from_secs(60));
        self.stopped.extend(ended.iter().map(|_| Instant::now()));
        if self.stopped.len() > 8 {
            return Err("it keeps stopping".into());
        }
        for part in ended {
            self.start_part(part)?;
        }
        self.show(front);
        Ok(())
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        for (_, child) in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn begin(p: &Package, web: u16) -> Result<Run, String> {
    let folder = install(p)?;
    set(|s| {
        s.phase = "starting";
        s.version = p.version.clone();
    });
    let data = data().ok_or("no folder for its data")?;
    for inside in ["storage/framework/cache/data", "storage/framework/sessions", "storage/framework/views", "storage/logs", "storage/app"] {
        std::fs::create_dir_all(data.join(inside)).map_err(|e| e.to_string())?;
    }
    keep_log_small(&data.join("storage/logs/laravel.log"));
    *KEY.lock().unwrap() = random_hex(24);
    let run = Run { app_key: app_key(&data).map_err(|e| e.to_string())?, ws: free_port().ok_or("no free port")?, folder, data, web };
    let template = run.folder.join("start.sqlite").display().to_string();
    let mut child = run.php(&["artisan", "local:prepare", &template], "").spawn().map_err(|e| format!("couldn't start it: {e}"))?;
    job::add(&child);
    let until = Instant::now() + Duration::from_secs(240);
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if Instant::now() > until {
            let _ = child.kill();
            return Err(format!("making its database ready took too long: see {}", run.data.join("storage/logs").display()));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if !status.success() {
        return Err(format!("its database couldn't be made ready ({status}): see {}", run.data.join("storage/logs").display()));
    }
    tidy(&p.version);
    Ok(run)
}

fn keep_log_small(log: &Path) {
    if std::fs::metadata(log).is_ok_and(|m| m.len() > 5_000_000) {
        let _ = std::fs::rename(log, log.with_extension("old.log"));
    }
}

/// Waits until it answers.
fn answers() -> bool {
    let until = Instant::now() + Duration::from_secs(40);
    while Instant::now() < until {
        if matches!(ask("GET", "/local/state", None, Duration::from_secs(20)), Ok((200, _))) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    false
}

// ------------------------------------------------------------------ who flies, and where

/// Pilots this PC's mapper may know: the ones the corp's sites know too, as their jumps can go back
/// to the corp's map. With no corp behind this app (nobody known at all): everyone but the ones
/// marked as spies or hidden here.
fn may_know(id: i64, name: &str) -> bool {
    if crate::incognito::knows_anyone() {
        crate::incognito::is_public_id(id as u64)
    } else {
        !crate::incognito::held_back(name)
    }
}

fn pilots() -> Vec<(i64, String)> {
    let mut all: Vec<(i64, String)> = crate::youraccounts::load().accounts.iter().flat_map(|a| a.characters.iter()).map(|c| (c.id as i64, c.name.clone())).collect();
    for (name, id) in crate::location::characters_by_name() {
        if !all.iter().any(|(known, _)| *known == id) {
            all.push((id, name));
        }
    }
    all.retain(|(id, name)| *id > 0 && !name.trim().is_empty() && may_know(*id, name));
    all
}

#[derive(Default)]
struct Told {
    pilots: Vec<(i64, String)>,
    places: HashMap<i64, String>,
    open: BTreeSet<String>,
    open_at: Option<Instant>,
}

/// Keeps it up to date with what the app knows (once a second while it's in use).
fn report(told: &mut Told) {
    let now = pilots();
    if now.is_empty() {
        return;
    }
    if now != told.pilots {
        let list: Vec<_> = now.iter().map(|(id, name)| serde_json::json!({ "id": id, "name": name })).collect();
        if !tell("/local/pilots", &serde_json::json!({ "pilots": list })) {
            return;
        }
        told.pilots = now.clone();
        told.places.clear();
    }
    let here: HashMap<i64, String> = crate::location::places().into_iter().filter(|(id, _)| now.iter().any(|(p, _)| p == id)).collect();
    let moved: Vec<_> = here.iter().filter(|(id, system)| told.places.get(*id) != Some(system)).map(|(id, system)| serde_json::json!({ "id": id, "system": system })).collect();
    // Window titles aren't worth a look every second.
    let look = told.open_at.is_none_or(|at| at.elapsed() > Duration::from_secs(15));
    let open: BTreeSet<String> = if look {
        let names: BTreeSet<String> = now.iter().map(|(_, n)| n.to_lowercase()).collect();
        crate::clipboard::open_eve_characters().into_iter().filter(|n| names.contains(&n.to_lowercase())).collect()
    } else {
        told.open.clone()
    };
    let say_open = look && (open != told.open || told.open_at.is_none_or(|at| at.elapsed() > Duration::from_secs(90)));
    if moved.is_empty() && !say_open {
        return;
    }
    let mut body = serde_json::json!({ "locations": moved });
    if say_open {
        body["open"] = serde_json::json!(open);
    }
    if tell("/local/report", &body) {
        told.places = here;
        if say_open {
            told.open = open;
            told.open_at = Some(Instant::now());
        }
    }
}

// ------------------------------------------------------------------ the whole of it

/// Whether the corp's mapper answers at all.
fn server_answers() -> bool {
    tauri::async_runtime::block_on(async {
        let answer = crate::http_client().get(format!("{}/up", crate::MAPPER_URL)).timeout(Duration::from_secs(10)).send().await;
        // Its proxy answers 404 / 502 while the mapper itself is away.
        answer.is_ok_and(|a| a.status().is_success())
    })
}

/// Follows the switch in Settings, for as long as the app runs.
pub fn start(app: AppHandle) {
    let p = package();
    let possible = cfg!(windows) && !p.version.is_empty() && p.sha256.len() == 64 && p.url.starts_with("https://github.com/tsawind/");
    set(|s| {
        s.possible = possible;
        s.phase = "off";
        s.size = p.size;
    });
    if !possible {
        return;
    }
    let for_server = app.clone();
    let _ = std::thread::Builder::new().name("mapper-away".into()).spawn(move || {
        let mut misses = 0;
        loop {
            if crate::settings::load(&for_server).local_mapper {
                misses = if server_answers() { 0 } else { misses + 1 };
                let away = misses >= 3;
                if state().server_away != away {
                    log::info!("the corp's mapper {}", if away { "doesn't answer: this PC's is ready" } else { "answers again" });
                    set(|s| s.server_away = away);
                }
            }
            std::thread::sleep(Duration::from_secs(20));
        }
    });
    let _ = std::thread::Builder::new().name("local-mapper-run".into()).spawn(move || {
        let mut front: Option<(Arc<Front>, u16)> = None;
        let mut running: Option<Running> = None;
        let mut told = Told::default();
        let mut pause = Instant::now();
        let mut maps_at = Instant::now();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let settings = crate::settings::load(&app);
            let (on, in_use) = (settings.local_mapper, settings.mapper_on_pc);
            set(|s| {
                s.on = on;
                s.in_use = on && in_use;
            });
            if !on {
                if running.take().is_some() {
                    READY.store(false, Ordering::Relaxed);
                    log::info!("local mapper: stopped");
                }
                set(|s| {
                    s.phase = "off";
                    s.error = None;
                });
                continue;
            }
            if AGAIN.swap(false, Ordering::Relaxed) {
                pause = Instant::now();
            }
            if running.is_none() {
                if pause > Instant::now() {
                    continue;
                }
                set(|s| s.error = None);
                told = Told::default();
                let result = (|| {
                    if front.is_none() {
                        front = Front::listen();
                    }
                    let (front, port) = front.as_ref().ok_or("its address on this PC is taken")?;
                    WEB_PORT.store(*port, Ordering::Relaxed);
                    let run = begin(&p, *port)?;
                    let mut it = Running { run, children: Vec::new(), full: false, stopped: Vec::new() };
                    it.adjust(in_use, front)?;
                    if !answers() {
                        return Err("it doesn't answer".to_string());
                    }
                    Ok(it)
                })();
                match result {
                    Ok(it) => {
                        running = Some(it);
                        report(&mut told);
                        READY.store(true, Ordering::Relaxed);
                        set(|s| s.phase = "ready");
                        log::info!("local mapper: ready ({}, {})", p.version, if in_use { "in use" } else { "standing by" });
                    }
                    Err(why) => {
                        log::warn!("local mapper: {why}");
                        set(|s| {
                            s.phase = "error";
                            s.error = Some(why);
                        });
                        pause = Instant::now() + Duration::from_secs(300);
                    }
                }
                continue;
            }
            let (Some(it), Some((front, _))) = (running.as_mut(), front.as_ref()) else { continue };
            let mended = if it.full == in_use { it.mend(front) } else { it.adjust(in_use, front) };
            if let Err(why) = mended {
                log::warn!("local mapper: {why}");
                READY.store(false, Ordering::Relaxed);
                running = None;
                set(|s| {
                    s.phase = "error";
                    s.error = Some(why);
                });
                pause = Instant::now() + Duration::from_secs(300);
                continue;
            }
            if in_use {
                report(&mut told);
            }
            if maps_at.elapsed() > Duration::from_secs(if in_use { 30 } else { 600 }) || state().maps.is_null() {
                maps_at = Instant::now();
                if let Ok((200, body)) = ask("GET", "/local/state", None, Duration::from_secs(20)) {
                    let maps = serde_json::from_slice::<serde_json::Value>(&body).map(|v| v["maps"].clone()).unwrap_or_default();
                    set(|s| s.maps = maps);
                }
            }
        }
    });
}

#[tauri::command]
pub fn local_mapper_state() -> State {
    state()
}

/// Settings' switches: have it on this PC at all, and which one the Mapper tab opens.
#[tauri::command]
pub fn local_mapper_set(app: AppHandle, on: bool, in_use: bool) -> Result<(), String> {
    let mut s = crate::settings::load(&app);
    s.local_mapper = on;
    s.mapper_on_pc = on && in_use;
    crate::settings::save(&app, &s)?;
    AGAIN.store(true, Ordering::Relaxed);
    set(|st| {
        st.on = on;
        st.in_use = on && in_use;
    });
    Ok(())
}

/// Opens this PC's mapper, or goes back to the corp's (the bar, and the mapper's own pages ask).
pub fn switch(app: &AppHandle, here: bool) {
    let mut s = crate::settings::load(app);
    if !s.local_mapper || s.mapper_on_pc == here {
        if s.local_mapper {
            crate::show_mapper(app);
        }
        return;
    }
    s.mapper_on_pc = here;
    let _ = crate::settings::save(app, &s);
    set(|st| st.in_use = here);
    log::info!("the Mapper tab opens {}", if here { "this PC's mapper" } else { "the corp's mapper" });
    crate::show_mapper(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_package_file_is_readable_and_from_us() {
        let p = package();
        assert!(p.version.is_empty() || (p.url.starts_with("https://github.com/tsawind/Devils-Rage/releases/download/") && p.sha256.len() == 64 && p.size > 1_000_000), "{p:?}");
    }

    /// The real one: downloaded, checked, unpacked, started, used and stopped (the Check workflow, Windows).
    #[test]
    #[ignore]
    fn runs_the_real_package() {
        let p = package();
        assert!(!p.version.is_empty(), "no package yet");
        std::thread::spawn(|| loop {
            let s = state();
            println!("… {} {} MB", s.phase, s.got / 1_048_576);
            std::thread::sleep(Duration::from_secs(5));
        });
        let (front, port) = Front::listen().unwrap();
        WEB_PORT.store(port, Ordering::Relaxed);
        let at = Instant::now();
        let run = begin(&p, port).unwrap();
        println!("fetched and prepared in {:?}", at.elapsed());
        let at = Instant::now();
        let mut it = Running { run, children: Vec::new(), full: false, stopped: Vec::new() };
        it.adjust(false, &front).unwrap();
        assert!(answers(), "it doesn't answer");
        println!("standing by after {:?}", at.elapsed());
        it.adjust(true, &front).unwrap();
        assert_eq!(it.children.len(), WORKERS + 2);
        assert!(tell("/local/pilots", &serde_json::json!({ "pilots": [{ "id": 2112000001, "name": "Some Pilot" }] })));
        for system in ["J145735", "Jita"] {
            assert!(tell("/local/report", &serde_json::json!({ "locations": [{ "id": 2112000001, "system": system }], "open": ["Some Pilot"] })), "{system}");
        }
        let at = Instant::now();
        let key = KEY.lock().unwrap().clone();
        // As the window does: it gets a cookie, and goes on with it.
        let (status, page) = tauri::async_runtime::block_on(async {
            let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
            let mut url = format!("http://{HOST}:{port}/local/enter?key={key}");
            let mut cookies: HashMap<String, String> = HashMap::new();
            loop {
                let cookie = cookies.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
                let r = client.get(&url).header("Cookie", cookie).send().await.unwrap();
                for c in r.headers().get_all("set-cookie") {
                    if let Some((k, v)) = c.to_str().unwrap().split(';').next().and_then(|c| c.split_once('=')) {
                        cookies.insert(k.into(), v.into());
                    }
                }
                match r.headers().get("location").map(|l| l.to_str().unwrap().to_string()) {
                    Some(to) => url = to,
                    None => break (r.status().as_u16(), r.text().await.unwrap()),
                }
            }
        });
        println!("its map after {:?} ({} bytes)", at.elapsed(), page.len());
        assert!(status == 200 && page.contains("ShowMap") && page.contains("Some Pilot"), "{status} {}", &page[..page.len().min(300)]);
        // The live updates and the worker come up and stay up.
        std::thread::sleep(Duration::from_secs(8));
        assert!(TcpStream::connect((HOST, it.run.ws)).is_ok(), "no live updates");
        it.mend(&front).unwrap();
        assert!(it.stopped.is_empty(), "something ended by itself");
        it.adjust(false, &front).unwrap();
        assert_eq!(it.children.len(), 1);
        let log = it.run.data.join("storage/logs/laravel.log");
        drop(it);
        assert!(TcpStream::connect((HOST, port)).is_ok());
        assert!(!ask("GET", "/local/state", None, Duration::from_secs(5)).is_ok_and(|(s, _)| s == 200), "it still answers");
        let log = std::fs::read_to_string(log).unwrap_or_default();
        assert!(!log.contains(".ERROR:"), "{}", &log[..log.len().min(2000)]);
    }

    #[test]
    fn requests_go_to_the_worker_with_the_least_to_do() {
        let answer = |word: &'static str, hold: u64| {
            let l = TcpListener::bind((HOST, 0)).unwrap();
            let port = l.local_addr().unwrap().port();
            std::thread::spawn(move || {
                for s in l.incoming() {
                    let mut s = s.unwrap();
                    std::thread::sleep(Duration::from_millis(hold));
                    let mut head = [0u8; 256];
                    let _ = s.read(&mut head);
                    let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{word}").as_bytes());
                }
            });
            port
        };
        let (front, port) = Front::listen().unwrap();
        let ask = move || {
            let mut s = TcpStream::connect((HOST, port)).unwrap();
            s.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
            let mut text = String::new();
            let _ = s.read_to_string(&mut text);
            text
        };
        assert!(ask().starts_with("HTTP/1.1 503"));
        *front.workers.lock().unwrap() = vec![(answer("one", 400), Arc::new(AtomicUsize::new(0))), (answer("two", 0), Arc::new(AtomicUsize::new(0)))];
        let slow = std::thread::spawn(ask);
        std::thread::sleep(Duration::from_millis(100));
        assert!(ask().ends_with("two"));
        assert!(slow.join().unwrap().ends_with("one"));
    }

    #[test]
    fn a_package_is_checked_and_never_writes_outside_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("a.zip");
        let mut w = zip::ZipWriter::new(std::fs::File::create(&zip).unwrap());
        let plain = zip::write::SimpleFileOptions::default();
        w.start_file("php/php.ini", plain).unwrap();
        w.write_all(b"x").unwrap();
        w.finish().unwrap();
        unpack(&zip, &dir.path().join("out")).unwrap();
        assert_eq!(std::fs::read(dir.path().join("out/php/php.ini")).unwrap(), b"x");
        assert_eq!(sha256(&dir.path().join("out/php/php.ini")).unwrap(), "2d711642b726b04401627ca9fbac32f5c8530fb1903cc4db02258717921a4881");

        let bad = dir.path().join("b.zip");
        let mut w = zip::ZipWriter::new(std::fs::File::create(&bad).unwrap());
        w.start_file("../outside.txt", plain).unwrap();
        w.write_all(b"x").unwrap();
        w.finish().unwrap();
        assert!(unpack(&bad, &dir.path().join("out2")).is_err());
        assert!(!dir.path().join("outside.txt").exists());
    }

    #[test]
    fn only_its_own_address_is_ours() {
        WEB_PORT.store(47617, Ordering::Relaxed);
        let ours = |u: &str| is_ours(&Url::parse(u).unwrap());
        assert!(ours("http://127.0.0.1:47617/maps/my-map-1"));
        assert!(!ours("http://127.0.0.1:47618/maps/my-map-1"));
        assert!(!ours("http://127.0.0.1.evil.example:47617/"));
        assert!(!ours("https://127.0.0.1:47617/"));
    }
}
