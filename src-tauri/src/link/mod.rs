//! 1 Jan 2027 (Tsa: "Do a build on the two or more PCs"): Peepshow Link, your own PCs together.
//!
//! The Peepshows on your PCs find each other on the network in your house, are paired once (the same
//! six digits show on both), and then each shows the other's clients: start a launch group there,
//! close clients, watch one in a window here, and, if that PC allows it, fly it from here.
//!
//! Straight from PC to PC, never through our server or the internet; readable by nobody else
//! (wire.rs). Off until switched on. What another PC may do here is set here: see and start clients,
//! fly them, or nothing while somebody else is using this PC.

pub mod fly;
pub mod video;
pub mod wire;

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::AppHandle;

use fly::{Hand, Held};
use wire::{Secret, Wish, Writer};

/// Where PCs call out to each other, and where they connect.
const CALL: u16 = 47620;
const TALK: u16 = 47621;

fn talk_port() -> u16 {
    // Two of them on one PC (the test below).
    #[cfg(test)]
    if let Some(port) = std::env::var("DR_LINK_PORT").ok().and_then(|p| p.parse().ok()) {
        return port;
    }
    TALK
}
/// Silence this long ends a connection (each side says something every 2 s).
const QUIET: Duration = Duration::from_secs(12);
const MAX_VIEWS: usize = 4;

// ------------------------------------------------------------------ what's kept (link.json)

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Peer {
    id: String,
    name: String,
    /// Shared with that PC only, made when they were paired.
    secret: String,
    #[serde(default)]
    addr: Option<IpAddr>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    id: String,
    on: bool,
    /// Your other PCs may fly the clients here.
    fly: bool,
    /// Somebody else is using this PC: nothing is started, shown or flown.
    busy: bool,
    peers: Vec<Peer>,
}

fn file() -> Option<std::path::PathBuf> {
    crate::shared::peepshow_local("link.json")
}

static KEPT: Mutex<Option<Kept>> = Mutex::new(None);

fn kept() -> Kept {
    KEPT.lock()
        .unwrap()
        .get_or_insert_with(|| {
            let mut k: Kept = file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            if unhex::<16>(&k.id).is_none() {
                k.id = hex(&wire::random::<16>());
            }
            k
        })
        .clone()
}

fn keep(change: impl FnOnce(&mut Kept)) -> Result<(), String> {
    let mut now = kept();
    change(&mut now);
    let file = file().ok_or("no settings folder")?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(&now).unwrap_or_default()).and_then(|()| std::fs::rename(&tmp, &file)).map_err(|e| format!("couldn't save it: {e}"))?;
    *KEPT.lock().unwrap() = Some(now);
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 || !text.is_ascii() {
        return None;
    }
    let mut out = [0u8; N];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn my_name() -> String {
    std::env::var("COMPUTERNAME").ok().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "this PC".into()).chars().take(40).collect()
}

/// Only PCs in the house: private addresses.
fn in_the_house(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_link_local() || v4.is_loopback(),
        IpAddr::V6(v6) => v6.is_loopback() || (v6.segments()[0] & 0xfe00) == 0xfc00 || (v6.segments()[0] & 0xffc0) == 0xfe80 || v6.to_ipv4_mapped().is_some_and(|v4| in_the_house(IpAddr::V4(v4))),
    }
}

// ------------------------------------------------------------------ what's going on now

struct Conn {
    name: String,
    addr: IpAddr,
    writer: Arc<Mutex<Writer>>,
    /// What that PC last said about itself.
    status: Value,
    /// Its last answer to something asked ("Started Main").
    said: Option<(Instant, String)>,
    alive: Arc<AtomicBool>,
}

struct Pairing {
    id: String,
    name: String,
    digits: String,
    /// Said "the same" here / there.
    me: Option<bool>,
    them: bool,
    done: Option<String>,
    started: Instant,
}

/// A client of another PC, shown here.
struct View {
    peer: String,
    client: String,
    pieces: VecDeque<Vec<u8>>,
    /// Waits for a key picture (just opened, or the page fell behind).
    wants_key: bool,
    got: u64,
}

#[derive(Default)]
struct Live {
    found: HashMap<String, (String, IpAddr, Instant)>,
    conns: HashMap<String, Conn>,
    pairing: Option<Pairing>,
    views: BTreeMap<u32, View>,
    /// It couldn't listen: another program has the address.
    trouble: Option<String>,
}

static LIVE: Mutex<Option<Live>> = Mutex::new(None);
static PIECE: Condvar = Condvar::new();
static NEXT_VIEW: AtomicU32 = AtomicU32::new(1);
static STARTED: AtomicBool = AtomicBool::new(false);

fn live<T>(f: impl FnOnce(&mut Live) -> T) -> T {
    f(LIVE.lock().unwrap().get_or_insert_with(Live::default))
}

fn send(peer: &str, message: &Value) -> Result<(), String> {
    let writer = live(|l| l.conns.get(peer).map(|c| c.writer.clone())).ok_or("that PC isn't connected right now")?;
    let sent = writer.lock().unwrap().send(1, message.to_string().as_bytes());
    sent.map_err(|e| format!("it didn't get there: {e}"))
}

// ------------------------------------------------------------------ finding each other

/// At start, and when it's switched on.
pub fn start(app: &AppHandle) {
    if !kept().on || STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    log::info!("link: on ({})", my_name());
    let _ = app;
    let run = |name: &str, f: fn()| {
        let _ = std::thread::Builder::new().name(format!("link-{name}")).spawn(f);
    };
    run("call", call);
    run("hear", hear);
    run("listen", listen);
    run("dial", dial);
}

/// Says "here I am" on the network every few seconds.
fn call() {
    let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else { return };
    let _ = socket.set_broadcast(true);
    loop {
        let k = kept();
        if k.on {
            let hello = json!({ "link": 1, "id": k.id, "name": my_name(), "port": talk_port() }).to_string();
            let _ = socket.send_to(hello.as_bytes(), (Ipv4Addr::BROADCAST, CALL));
        }
        std::thread::sleep(Duration::from_secs(4));
    }
}

fn hear() {
    let socket = loop {
        match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, CALL)) {
            Ok(s) => break s,
            Err(e) => {
                live(|l| l.trouble = Some(format!("can't hear other PCs: {e}")));
                std::thread::sleep(Duration::from_secs(20));
            }
        }
    };
    let mut buf = [0u8; 1024];
    loop {
        let Ok((n, from)) = socket.recv_from(&mut buf) else {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        };
        if let Some((id, name)) = heard(&buf[..n], &kept().id).filter(|_| in_the_house(from.ip())) {
            live(|l| {
                l.found.retain(|_, (_, _, at)| at.elapsed() < Duration::from_secs(20));
                if l.found.len() < 50 {
                    l.found.insert(id, (name, from.ip(), Instant::now()));
                }
            });
        }
    }
}

/// Another Peepshow's "here I am": its id and name.
fn heard(bytes: &[u8], me: &str) -> Option<(String, String)> {
    let v: Value = serde_json::from_slice(bytes).ok()?;
    let id = v["id"].as_str().filter(|id| unhex::<16>(id).is_some() && *id != me)?;
    let name: String = v["name"].as_str()?.chars().filter(|c| !c.is_control()).take(40).collect();
    (v["link"] == 1 && !name.trim().is_empty()).then(|| (id.to_string(), name))
}

fn ready(stream: &TcpStream) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(QUIET));
    let _ = stream.set_write_timeout(Some(QUIET));
}

fn listen() {
    let listener = loop {
        match TcpListener::bind((Ipv4Addr::UNSPECIFIED, talk_port())) {
            Ok(l) => break l,
            Err(e) => {
                live(|l| l.trouble = Some(format!("other PCs can't connect: {e}")));
                std::thread::sleep(Duration::from_secs(20));
            }
        }
    };
    live(|l| l.trouble = None);
    let busy = Arc::new(AtomicU32::new(0));
    for stream in listener.incoming().flatten() {
        let Ok(from) = stream.peer_addr() else { continue };
        if !kept().on || !in_the_house(from.ip()) || busy.load(Ordering::SeqCst) >= 8 {
            continue;
        }
        let busy = busy.clone();
        busy.fetch_add(1, Ordering::SeqCst);
        let _ = std::thread::Builder::new().name("link-in".into()).spawn(move || {
            if let Err(e) = came_in(stream, from) {
                log::info!("link: {} let go: {e}", from.ip());
            }
            busy.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

fn came_in(mut stream: TcpStream, from: SocketAddr) -> Result<(), String> {
    ready(&stream);
    match wire::greeted(&mut stream).map_err(|e| e.to_string())? {
        Wish::Pair => pair_with(stream, false, from.ip()),
        Wish::Link => talk(stream, false, from.ip()),
    }
}

/// Keeps connecting to the paired PCs that are there.
fn dial() {
    loop {
        // Not both at the very same moment.
        let jitter = wire::random::<1>()[0] as u64 * 8;
        std::thread::sleep(Duration::from_millis(3000 + jitter));
        let k = kept();
        if !k.on {
            continue;
        }
        for peer in &k.peers {
            let addr = live(|l| if l.conns.contains_key(&peer.id) { None } else { l.found.get(&peer.id).map(|(_, a, _)| *a).or(peer.addr) });
            let Some(addr) = addr else { continue };
            let Ok(mut stream) = TcpStream::connect_timeout(&SocketAddr::new(addr, talk_port()), Duration::from_millis(1500)) else { continue };
            ready(&stream);
            if wire::greet(&mut stream, Wish::Link).is_err() {
                continue;
            }
            let _ = std::thread::Builder::new().name("link-out".into()).spawn(move || {
                if let Err(e) = talk(stream, true, addr) {
                    log::info!("link: {addr}: {e}");
                }
            });
        }
    }
}

// ------------------------------------------------------------------ pairing

fn pair_with(stream: TcpStream, started: bool, addr: IpAddr) -> Result<(), String> {
    if live(|l| l.pairing.as_ref().is_some_and(|p| p.done.is_none() && p.started.elapsed() < Duration::from_secs(120))) {
        return Err("already pairing with a PC".into());
    }
    let (secret, digits, mut sealed) = wire::pair(stream, started).map_err(|e| e.to_string())?;
    sealed.send_json(&json!({ "id": kept().id, "name": my_name() })).map_err(|e| e.to_string())?;
    let other = sealed.next_json().map_err(|e| e.to_string())?;
    let id = other["id"].as_str().filter(|id| unhex::<16>(id).is_some() && *id != kept().id).ok_or("it didn't say who it is")?.to_string();
    let name: String = other["name"].as_str().unwrap_or("a PC").chars().filter(|c| !c.is_control()).take(40).collect();
    log::info!("link: pairing with {name} at {addr}: waiting for both to say the digits are the same");
    live(|l| l.pairing = Some(Pairing { id: id.clone(), name: name.clone(), digits, me: None, them: false, done: None, started: Instant::now() }));
    crate::clienttools::open_link_page();
    let (mut writer, mut reader) = sealed.split().map_err(|e| e.to_string())?;
    let end = |why: &str| live(|l| if let Some(p) = l.pairing.as_mut().filter(|p| p.id == id) { p.done = Some(why.to_string()) });
    // Their answer, on its own thread: reading waits.
    let theirs = std::thread::spawn(move || {
        // Nothing for a while is fine: somebody is walking to the other PC. They send a sign of life.
        loop {
            match reader.next() {
                Ok((1, body)) => match serde_json::from_slice::<Value>(&body).ok().and_then(|v| v["same"].as_bool()) {
                    Some(same) => return same,
                    None => continue,
                },
                _ => return false,
            }
        }
    });
    let (mut told, mut they) = (false, None);
    let mut theirs = Some(theirs);
    loop {
        std::thread::sleep(Duration::from_millis(250));
        let Some((me, age)) = live(|l| l.pairing.as_ref().filter(|p| p.id == id).map(|p| (p.me, p.started.elapsed()))) else { return Err("stopped".into()) };
        if age > Duration::from_secs(120) {
            end("It took too long. Try again.");
            return Err("took too long".into());
        }
        let _ = writer.send(1, b"{}");
        if let (Some(same), false) = (me, told) {
            let _ = writer.send(1, json!({ "same": same }).to_string().as_bytes());
            told = true;
            if !same {
                end("Not paired.");
                return Ok(());
            }
        }
        if they.is_none() && theirs.as_ref().is_some_and(|t| t.is_finished()) {
            they = theirs.take().and_then(|t| t.join().ok());
            if they != Some(true) {
                end("The other PC said no, or went away.");
                return Ok(());
            }
            live(|l| if let Some(p) = l.pairing.as_mut() { p.them = true });
        }
        if told && they == Some(true) {
            keep(|k| {
                k.peers.retain(|p| p.id != id);
                k.peers.push(Peer { id: id.clone(), name: name.clone(), secret: hex(&secret), addr: Some(addr) });
            })?;
            log::info!("link: paired with {name}");
            end("Paired.");
            // The last word gets there before the door closes.
            std::thread::sleep(Duration::from_millis(500));
            return Ok(());
        }
    }
}

// ------------------------------------------------------------------ talking

/// The clients of this PC another one may know about: hidden characters are only counted.
fn clients_here() -> (Vec<Value>, usize) {
    let front = crate::previews::active_client();
    let (mut shown, mut hidden) = (Vec::new(), 0);
    for (name, handle) in crate::clipboard::open_clients() {
        if crate::incognito::held_back(&name) {
            hidden += 1;
            continue;
        }
        let size = crate::clientbar::picture_on_screen(handle);
        shown.push(json!({ "name": name, "w": size.as_ref().map(|s| s.w), "h": size.as_ref().map(|s| s.h), "front": front.as_deref() == Some(name.as_str()) }));
    }
    (shown, hidden)
}

fn status() -> Value {
    let k = kept();
    let (clients, hidden) = if k.busy { (Vec::new(), 0) } else { clients_here() };
    let groups: Vec<String> = if k.busy { Vec::new() } else { crate::mainthread::app().map(|app| crate::launch::all_launch_groups(app.clone()).into_iter().map(|g| g.name).collect()).unwrap_or_default() };
    let memory = crate::pctune::memory_mb();
    json!({ "do": "status", "name": my_name(), "version": env!("CARGO_PKG_VERSION"), "busy": k.busy, "fly": k.fly && !k.busy, "clients": clients, "hidden": hidden, "groups": groups, "memory": memory })
}

fn talk(stream: TcpStream, started: bool, addr: IpAddr) -> Result<(), String> {
    let me = unhex::<16>(&kept().id).ok_or("no id")?;
    let secret_of = |id: &[u8; 16]| -> Option<Secret> { kept().peers.iter().find(|p| p.id == hex(id)).and_then(|p| unhex::<32>(&p.secret)) };
    let (id, sealed) = wire::link(stream, started, &me, secret_of).map_err(|e| e.to_string())?;
    let id = hex(&id);
    let name = kept().peers.iter().find(|p| p.id == id).map(|p| p.name.clone()).ok_or("not paired")?;
    let (writer, mut reader) = sealed.split().map_err(|e| e.to_string())?;
    let writer = Arc::new(Mutex::new(writer));
    let alive = Arc::new(AtomicBool::new(true));
    let taken = live(|l| {
        if l.conns.contains_key(&id) {
            return false;
        }
        l.conns.insert(id.clone(), Conn { name: name.clone(), addr, writer: writer.clone(), status: Value::Null, said: None, alive: alive.clone() });
        true
    });
    if !taken {
        return Err("connected already".into());
    }
    let _ = keep(|k| if let Some(p) = k.peers.iter_mut().find(|p| p.id == id) { p.addr = Some(addr) });
    log::info!("link: connected to {name} ({addr})");

    // What goes out by itself: how it is here, every 2 s.
    let teller = {
        let (writer, alive) = (writer.clone(), alive.clone());
        std::thread::spawn(move || {
            while alive.load(Ordering::SeqCst) {
                // Worked out first: nothing else may wait for it.
                let now = status().to_string();
                if writer.lock().unwrap().send(1, now.as_bytes()).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        })
    };
    let mut guest = Guest { id: id.clone(), writer: writer.clone(), watches: HashMap::new(), held: Held::default(), flying: None };
    let ended = loop {
        match reader.next() {
            Ok((2, piece)) => picture_came(&id, piece),
            Ok((1, body)) => match serde_json::from_slice::<Value>(&body) {
                Ok(message) => guest.asked(&message),
                Err(_) => break "it sent nonsense".to_string(),
            },
            Ok(_) => {}
            Err(e) => break e.to_string(),
        }
        if !alive.load(Ordering::SeqCst) || !kept().on {
            break "closed here".into();
        }
    };
    guest.gone();
    alive.store(false, Ordering::SeqCst);
    live(|l| {
        l.conns.remove(&id);
    });
    PIECE.notify_all();
    let _ = teller.join();
    log::info!("link: {name} is gone ({ended})");
    Ok(())
}

/// The other PC, as a guest on this one: what it asks, and what it's allowed.
struct Guest {
    id: String,
    writer: Arc<Mutex<Writer>>,
    /// Pictures being sent to it, by the number it gave them.
    watches: HashMap<u32, Arc<AtomicBool>>,
    held: Held,
    /// The client its hands are on.
    flying: Option<(String, isize)>,
}

impl Guest {
    fn say(&self, text: &str) {
        let _ = self.writer.lock().unwrap().send(1, json!({ "do": "said", "text": text }).to_string().as_bytes());
    }

    fn asked(&mut self, m: &Value) {
        let text = |key: &str| m[key].as_str().unwrap_or_default().to_string();
        let what = m["do"].as_str().unwrap_or_default();
        // About that PC itself.
        match what {
            "status" => {
                let (id, name) = (self.id.clone(), text("name"));
                live(|l| if let Some(c) = l.conns.get_mut(&id) { c.status = m.clone(); if !name.is_empty() { c.name = name.chars().take(40).collect(); } });
                return;
            }
            "said" => {
                let (id, said) = (self.id.clone(), text("text").chars().take(300).collect::<String>());
                live(|l| if let Some(c) = l.conns.get_mut(&id) { c.said = Some((Instant::now(), said)) });
                return;
            }
            _ => {}
        }
        let k = kept();
        if k.busy {
            self.gone();
            if !matches!(what, "hand" | "watch-stop") {
                self.say(&format!("Somebody is using {}: nothing is started or shown there.", my_name()));
            }
            return;
        }
        match what {
            "launch" => {
                let group = text("group");
                let known = crate::mainthread::app().is_some_and(|app| crate::launch::all_launch_groups(app.clone()).iter().any(|g| g.name == group));
                if !known {
                    self.say("There's no such launch group there.");
                    return;
                }
                log::info!("link: starting {group}, asked from the other PC");
                let writer = self.writer.clone();
                tauri::async_runtime::spawn(async move {
                    let answer = match crate::launchergroup::launch_group(group).await {
                        Ok(said) => said,
                        Err(why) => why,
                    };
                    let _ = writer.lock().unwrap().send(1, json!({ "do": "said", "text": answer }).to_string().as_bytes());
                });
            }
            "close" => match self.client(&text("client")) {
                Some((name, _)) => {
                    log::info!("link: closing {name}, asked from the other PC");
                    let _ = crate::clientbar::clientbar_close(name.clone());
                    self.say(&format!("Asked {name} to close."));
                }
                None => self.say("That client isn't open there."),
            },
            "close-all" => {
                let n = crate::clientbar::close_all_clients();
                self.say(&format!("Asked {n} clients to close."));
            }
            "front" => match self.client(&text("client")) {
                Some((name, handle)) if fly::bring_forward(handle) => self.say(&format!("{name} is in front.")),
                Some((name, _)) => self.say(&format!("Windows didn't let {name} come to the front.")),
                None => self.say("That client isn't open there."),
            },
            "watch" => self.watch(m["view"].as_u64().unwrap_or(0) as u32, &text("client"), m["width"].as_u64().unwrap_or(1920) as u32, m["fps"].as_u64().unwrap_or(30) as u32),
            "watch-stop" => {
                if let Some(stop) = self.watches.remove(&(m["view"].as_u64().unwrap_or(0) as u32)) {
                    stop.store(true, Ordering::SeqCst);
                }
            }
            "fly" => {
                self.let_go();
                if !k.fly {
                    self.say(&format!("{} doesn't let other PCs fly its clients (Peepshow → Other PCs, there).", my_name()));
                    return;
                }
                self.flying = self.client(&text("client"));
                match &self.flying {
                    Some((name, handle)) if !fly::bring_forward(*handle) => self.say(&format!("Windows didn't let {name} come to the front: click in the picture.")),
                    Some(_) => {}
                    None => self.say("That client isn't open there."),
                }
            }
            "fly-stop" => {
                self.let_go();
                self.flying = None;
            }
            "hand" => {
                let Ok(hand) = serde_json::from_value::<Hand>(m["hand"].clone()) else { return };
                if let (true, Some((_, handle))) = (k.fly, &self.flying) {
                    // The first click may have to bring it forward.
                    if matches!(hand, Hand::Button { down: true, .. }) {
                        fly::bring_forward(*handle);
                    }
                    if self.held.note(&hand) {
                        fly::act(*handle, &hand);
                    }
                }
            }
            other => log::info!("link: unknown wish {other}"),
        }
    }

    fn client(&self, name: &str) -> Option<(String, isize)> {
        crate::clipboard::open_clients().into_iter().find(|(n, _)| n == name && !crate::incognito::held_back(n))
    }

    fn let_go(&mut self) {
        let held = self.held.let_go();
        if let Some((_, handle)) = &self.flying {
            for hand in held {
                fly::act(*handle, &hand);
            }
        }
    }

    fn gone(&mut self) {
        self.let_go();
        self.flying = None;
        for (_, stop) in self.watches.drain() {
            stop.store(true, Ordering::SeqCst);
        }
    }

    fn watch(&mut self, view: u32, client: &str, width: u32, fps: u32) {
        if let Some(old) = self.watches.remove(&view) {
            old.store(true, Ordering::SeqCst);
        }
        self.watches.retain(|_, stop| !stop.load(Ordering::SeqCst));
        if self.watches.len() >= MAX_VIEWS {
            self.say("Four clients at once is the most.");
            return;
        }
        let Some((name, handle)) = self.client(client) else {
            self.say("That client isn't open there.");
            return;
        };
        let stop = Arc::new(AtomicBool::new(false));
        self.watches.insert(view, stop.clone());
        let writer = self.writer.clone();
        let (width, fps) = (width.clamp(320, 3840), fps.clamp(1, 60));
        log::info!("link: showing {name} to the other PC (up to {width} wide, {fps} a second)");
        let _ = std::thread::Builder::new().name("link-show".into()).spawn(move || {
            if let Err(why) = show(&name, handle, view, width, fps, &writer, &stop) {
                log::info!("link: showing {name} stopped: {why}");
                let _ = writer.lock().unwrap().send(1, json!({ "do": "said", "text": format!("{name}: {why}") }).to_string().as_bytes());
            }
            stop.store(true, Ordering::SeqCst);
        });
    }
}

/// A piece of a picture on the way: which view, its size, key or not, when, then the H.264.
fn wrap(view: u32, w: u32, h: u32, p: &video::Packet) -> Vec<u8> {
    let mut out = Vec::with_capacity(p.data.len() + 21);
    for n in [view, w, h] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    out.push(p.key as u8);
    out.extend_from_slice(&p.at.to_le_bytes());
    out.extend_from_slice(&p.data);
    out
}

#[cfg(windows)]
fn show(name: &str, handle: isize, view: u32, width: u32, fps: u32, writer: &Arc<Mutex<Writer>>, stop: &Arc<AtomicBool>) -> Result<(), String> {
    use crate::camrec::{Got, Source};
    let mut source = Source::new(name, handle, width, fps);
    let mut encoder: Option<video::Encoder> = None;
    let mut last: Option<crate::capture::Picture> = None;
    let mut quiet = Instant::now();
    let mut next = Instant::now();
    let every = Duration::from_micros(1_000_000 / fps as u64);
    while !stop.load(Ordering::SeqCst) {
        let now = Instant::now();
        if now < next {
            std::thread::sleep(next - now);
        }
        next = (next + every).max(Instant::now());
        let fresh = match source.look() {
            Got::New(p) => {
                last = Some(p);
                quiet = Instant::now();
                true
            }
            // A still client: a picture now and then, so a new viewer isn't left with nothing.
            Got::Same => encoder.as_ref().is_some() && quiet.elapsed() > Duration::from_millis(500) && { quiet = Instant::now(); true },
            Got::Nothing => {
                if crate::clipboard::open_clients().iter().all(|(n, _)| n != name) {
                    return Err("closed".into());
                }
                std::thread::sleep(Duration::from_millis(200));
                false
            }
        };
        let Some(picture) = last.as_ref().filter(|_| fresh) else { continue };
        let size = crate::mfrec::even(picture.width, picture.height);
        if encoder.as_ref().is_none_or(|e| (e.w, e.h) != size) {
            drop(encoder.take());
            // Room for about a third of a second; a cable that can't keep up loses pictures, never time.
            let (to, from) = std::sync::mpsc::sync_channel::<video::Packet>((fps as usize / 3).max(4));
            encoder = Some(video::Encoder::new(size.0, size.1, fps, to)?);
            let (writer, stop) = (writer.clone(), stop.clone());
            let _ = std::thread::Builder::new().name("link-send".into()).spawn(move || {
                for packet in from {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    if writer.lock().unwrap().send(2, &wrap(view, size.0, size.1, &packet)).is_err() {
                        stop.store(true, Ordering::SeqCst);
                        break;
                    }
                }
            });
        }
        if let Some(e) = encoder.as_mut() {
            if e.picture(&picture.bgra, picture.width).is_err() {
                encoder = None;
            }
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn show(_: &str, _: isize, _: u32, _: u32, _: u32, _: &Arc<Mutex<Writer>>, _: &Arc<AtomicBool>) -> Result<(), String> {
    Err("Windows only".into())
}

/// A picture of a client over there came in: kept for the window that shows it.
fn picture_came(peer: &str, piece: Vec<u8>) {
    if piece.len() < 22 {
        return;
    }
    let view = u32::from_le_bytes(piece[..4].try_into().expect("4"));
    let key = piece[12] == 1;
    live(|l| {
        let Some(v) = l.views.get_mut(&view).filter(|v| v.peer == peer) else { return };
        // The window fell behind (minimised, busy): on from the next key picture.
        if v.pieces.len() > 90 {
            v.pieces.clear();
            v.wants_key = true;
        }
        if v.wants_key && !key {
            return;
        }
        v.wants_key = false;
        v.got += 1;
        v.pieces.push_back(piece);
    });
    PIECE.notify_all();
}

// ------------------------------------------------------------------ Peepshow's pages
// (async): off the window's own thread, which a slow network must never hold up.

#[tauri::command(async)]
pub fn link_state() -> Value {
    let k = kept();
    live(|l| {
        l.found.retain(|_, (_, _, at)| at.elapsed() < Duration::from_secs(20));
        if l.pairing.as_ref().is_some_and(|p| p.done.is_some() && p.started.elapsed() > Duration::from_secs(180)) {
            l.pairing = None;
        }
        let peers: Vec<Value> = k
            .peers
            .iter()
            .map(|p| {
                let c = l.conns.get(&p.id);
                json!({ "id": p.id, "name": c.map_or(&p.name, |c| &c.name), "connected": c.is_some(), "addr": c.map(|c| c.addr.to_string()), "status": c.map(|c| c.status.clone()),
                    "said": c.and_then(|c| c.said.as_ref()).filter(|(at, _)| at.elapsed() < Duration::from_secs(20)).map(|(_, s)| s) })
            })
            .collect();
        let found: Vec<Value> = l.found.iter().filter(|(id, _)| !k.peers.iter().any(|p| p.id == **id)).map(|(id, (name, addr, _))| json!({ "id": id, "name": name, "addr": addr.to_string() })).collect();
        let pairing = l.pairing.as_ref().map(|p| json!({ "name": p.name, "digits": p.digits, "me": p.me, "them": p.them, "done": p.done }));
        json!({ "on": k.on, "fly": k.fly, "busy": k.busy, "name": my_name(), "peers": peers, "found": found, "pairing": pairing, "trouble": l.trouble })
    })
}

#[tauri::command(async)]
pub fn link_set(app: AppHandle, key: String, on: bool) -> Result<(), String> {
    keep(|k| match key.as_str() {
        "on" => k.on = on,
        "fly" => k.fly = on,
        "busy" => k.busy = on,
        _ => {}
    })?;
    if key == "on" {
        if on {
            start(&app);
        } else {
            live(|l| l.conns.values().for_each(|c| c.alive.store(false, Ordering::SeqCst)));
        }
    }
    log::info!("link: {key} {}", if on { "on" } else { "off" });
    Ok(())
}

/// Pair with a PC that was found, or at an address typed in.
#[tauri::command]
pub async fn link_pair(id: Option<String>, addr: Option<String>) -> Result<(), String> {
    let addr: IpAddr = match (id, addr) {
        (Some(id), _) => live(|l| l.found.get(&id).map(|(_, a, _)| *a)).ok_or("that PC isn't there any more")?,
        (None, Some(text)) => text.trim().parse().map_err(|_| "type its address like 192.168.1.20")?,
        _ => return Err("which PC?".into()),
    };
    if !in_the_house(addr) {
        return Err("only PCs on your own network".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let mut stream = TcpStream::connect_timeout(&SocketAddr::new(addr, talk_port()), Duration::from_secs(4))
            .map_err(|e| format!("It doesn't answer. On that PC: Peepshow → Other PCs switched on, and Windows' firewall question answered with Allow. ({e})"))?;
        ready(&stream);
        wire::greet(&mut stream, Wish::Pair).map_err(|e| e.to_string())?;
        let _ = std::thread::Builder::new().name("link-pair".into()).spawn(move || {
            if let Err(e) = pair_with(stream, true, addr) {
                log::info!("link: pairing: {e}");
            }
        });
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// "The same digits show on both", or not.
#[tauri::command(async)]
pub fn link_same(same: bool) {
    live(|l| if let Some(p) = l.pairing.as_mut().filter(|p| p.done.is_none()) { p.me = Some(same) });
}

#[tauri::command(async)]
pub fn link_pairing_close() {
    live(|l| l.pairing = None);
}

#[tauri::command(async)]
pub fn link_forget(id: String) -> Result<(), String> {
    live(|l| if let Some(c) = l.conns.get(&id) { c.alive.store(false, Ordering::SeqCst) });
    keep(|k| k.peers.retain(|p| p.id != id))
}

/// Something for the other PC to do: launch, close, close-all, front.
#[tauri::command(async)]
pub fn link_ask(peer: String, what: String, client: Option<String>, group: Option<String>) -> Result<(), String> {
    if !["launch", "close", "close-all", "front"].contains(&what.as_str()) {
        return Err("it can't do that".into());
    }
    live(|l| if let Some(c) = l.conns.get_mut(&peer) { c.said = None });
    send(&peer, &json!({ "do": what, "client": client, "group": group }))
}

/// A window here that shows a client over there.
#[tauri::command]
pub async fn link_watch(app: AppHandle, peer: String, client: String) -> Result<(), String> {
    if live(|l| l.views.len()) >= MAX_VIEWS {
        return Err("Four at once is the most: close one first.".into());
    }
    let name = live(|l| l.conns.get(&peer).map(|c| c.name.clone())).ok_or("that PC isn't connected right now")?;
    let view = NEXT_VIEW.fetch_add(1, Ordering::SeqCst);
    live(|l| l.views.insert(view, View { peer: peer.clone(), client: client.clone(), pieces: VecDeque::new(), wants_key: true, got: 0 }));
    // Off the window's own thread: building a window from inside a command can hang on Windows.
    std::thread::spawn(move || {
        let label = format!("linkview-{view}");
        let built = tauri::WebviewWindowBuilder::new(&app, &label, tauri::WebviewUrl::App(format!("linkview.html?view={view}").into()))
            .title(format!("{client} on {name}"))
            .inner_size(1280.0, 720.0)
            .min_inner_size(320.0, 200.0)
            .background_color(tauri::window::Color(0, 0, 0, 255))
            .build();
        match built {
            Ok(window) => {
                spot::put(&window, &client);
                let handle = window.clone();
                window.on_window_event(move |event| match event {
                    tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_) => spot::remember(&handle, &client),
                    tauri::WindowEvent::Destroyed => close_view(view),
                    _ => {}
                });
            }
            Err(e) => {
                log::warn!("link: couldn't open a window for {client}: {e}");
                close_view(view);
            }
        }
    });
    Ok(())
}

fn close_view(view: u32) {
    if let Some(v) = live(|l| l.views.remove(&view)) {
        let _ = send(&v.peer, &json!({ "do": "fly-stop" }));
        let _ = send(&v.peer, &json!({ "do": "watch-stop", "view": view }));
    }
    PIECE.notify_all();
}

/// The view window is there (or its size changed): pictures this wide, this often.
#[tauri::command(async)]
pub fn link_view_start(view: u32, width: u32, fps: u32) -> Result<Value, String> {
    let (peer, client) = live(|l| {
        l.views.get_mut(&view).map(|v| {
            v.pieces.clear();
            v.wants_key = true;
            (v.peer.clone(), v.client.clone())
        })
    })
    .ok_or("closed")?;
    send(&peer, &json!({ "do": "watch", "view": view, "client": client, "width": width, "fps": fps }))?;
    Ok(json!({ "client": client }))
}

/// The pieces that came since the last time: [length, piece]… (waits a little for the next one).
#[tauri::command]
pub async fn link_view_next(view: u32) -> Result<tauri::ipc::Response, String> {
    let out = tauri::async_runtime::spawn_blocking(move || {
        let until = Instant::now() + Duration::from_millis(400);
        let mut guard = LIVE.lock().unwrap();
        loop {
            let Some(v) = guard.get_or_insert_with(Live::default).views.get_mut(&view) else { return Err("closed".to_string()) };
            if !v.pieces.is_empty() {
                let mut out = Vec::with_capacity(v.pieces.iter().map(|p| p.len() + 4).sum());
                for piece in v.pieces.drain(..) {
                    out.extend_from_slice(&(piece.len() as u32).to_le_bytes());
                    out.extend_from_slice(&piece);
                }
                return Ok(out);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(Vec::new());
            }
            guard = PIECE.wait_timeout(guard, left).unwrap().0;
        }
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(tauri::ipc::Response::new(out))
}

#[tauri::command(async)]
pub fn link_view_info(view: u32) -> Option<Value> {
    live(|l| {
        let v = l.views.get(&view)?;
        let c = l.conns.get(&v.peer);
        Some(json!({ "client": v.client, "peer": c.map(|c| c.name.clone()), "connected": c.is_some(), "may_fly": c.is_some_and(|c| c.status["fly"] == true), "got": v.got,
            "said": c.and_then(|c| c.said.as_ref()).filter(|(at, _)| at.elapsed() < Duration::from_secs(6)).map(|(_, s)| s) }))
    })
}

/// Hands on, hands off, and what they do (in order, as they happened).
#[tauri::command(async)]
pub fn link_hands(view: u32, on: Option<bool>, hands: Option<Vec<Hand>>) -> Result<(), String> {
    let (peer, client) = live(|l| l.views.get(&view).map(|v| (v.peer.clone(), v.client.clone()))).ok_or("closed")?;
    match on {
        Some(true) => send(&peer, &json!({ "do": "fly", "client": client }))?,
        Some(false) => send(&peer, &json!({ "do": "fly-stop" }))?,
        None => {}
    }
    for hand in hands.unwrap_or_default().into_iter().take(64) {
        send(&peer, &json!({ "do": "hand", "hand": hand }))?;
    }
    Ok(())
}

/// Each remote client's window opens where it was last.
mod spot {
    use std::collections::BTreeMap;
    use tauri::{PhysicalPosition, PhysicalSize, WebviewWindow};

    type Spots = BTreeMap<String, [i32; 4]>;

    fn file() -> Option<std::path::PathBuf> {
        crate::shared::peepshow_local("link-windows.json")
    }

    fn load() -> Spots {
        file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn put(window: &WebviewWindow, client: &str) {
        let Some([x, y, w, h]) = load().get(client).copied() else { return };
        let on_screen = window.available_monitors().unwrap_or_default().iter().any(|m| {
            let (p, s) = (m.position(), m.size());
            x + w / 2 > p.x && x + w / 2 < p.x + s.width as i32 && y >= p.y - 8 && y < p.y + s.height as i32 - 40
        });
        if on_screen && w > 100 && h > 100 {
            let _ = window.set_position(PhysicalPosition::new(x, y));
            let _ = window.set_size(PhysicalSize::new(w as u32, h as u32));
        }
    }

    pub fn remember(window: &WebviewWindow, client: &str) {
        if window.is_minimized().unwrap_or(true) || window.is_maximized().unwrap_or(false) || window.is_fullscreen().unwrap_or(false) {
            return;
        }
        let (Ok(at), Ok(size), Some(file)) = (window.outer_position(), window.inner_size(), file()) else { return };
        let mut all = load();
        all.insert(client.to_string(), [at.x, at.y, size.width as i32, size.height as i32]);
        let _ = std::fs::write(file, serde_json::to_string(&all).unwrap_or_default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_house_gets_in() {
        for ok in ["192.168.1.20", "10.0.0.4", "172.20.1.1", "169.254.3.3", "127.0.0.1", "fe80::1", "fd12::3", "::ffff:192.168.1.9"] {
            assert!(in_the_house(ok.parse().unwrap()), "{ok}");
        }
        for not in ["8.8.8.8", "172.32.0.1", "2001:db8::1", "::ffff:8.8.8.8", "100.64.0.1"] {
            assert!(!in_the_house(not.parse().unwrap()), "{not}");
        }
    }

    #[test]
    fn calls_are_read_with_care() {
        let id = "00112233445566778899aabbccddeeff";
        let call = |v: Value| heard(v.to_string().as_bytes(), "ffffffffffffffffffffffffffffffff");
        assert_eq!(call(json!({ "link": 1, "id": id, "name": "Mag\u{7}gie" })), Some((id.into(), "Maggie".into())));
        assert_eq!(call(json!({ "link": 1, "id": "short", "name": "x" })), None);
        assert_eq!(call(json!({ "link": 1, "id": id, "name": "  " })), None);
        assert_eq!(call(json!({ "link": 2, "id": id, "name": "x" })), None);
        assert_eq!(heard(json!({ "link": 1, "id": id, "name": "me" }).to_string().as_bytes(), id), None);
        assert_eq!(heard(b"junk", id), None);
    }

    #[test]
    fn ids_and_secrets_survive_the_file() {
        let secret = wire::random::<32>();
        assert_eq!(unhex::<32>(&hex(&secret)), Some(secret));
        assert_eq!(unhex::<32>("zz"), None);
    }

    #[test]
    fn pieces_wait_for_their_window() {
        let p = |key, at| wrap(7, 640, 360, &video::Packet { key, at, data: vec![1, 2, 3] });
        live(|l| l.views.insert(7, View { peer: "a".into(), client: "x".into(), pieces: VecDeque::new(), wants_key: true, got: 0 }));
        picture_came("a", p(false, 1));
        picture_came("b", p(true, 2));
        assert_eq!(live(|l| l.views[&7].pieces.len()), 0);
        picture_came("a", p(true, 3));
        picture_came("a", p(false, 4));
        assert_eq!(live(|l| l.views[&7].pieces.len()), 2);
        for n in 0..100 {
            picture_came("a", p(false, 5 + n));
        }
        // Fell behind: nothing until the next key picture.
        assert_eq!(live(|l| l.views[&7].pieces.len()), 0);
        picture_came("a", p(true, 200));
        assert_eq!(live(|l| (l.views[&7].pieces.len(), l.views[&7].wants_key)), (1, false));
        live(|l| l.views.remove(&7));
    }

    fn until(what: &str, mut ok: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(30);
        while !ok() {
            assert!(Instant::now() < end, "waited too long: {what}; {}", link_state());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The other PC of the test below (started by it, in a program of its own).
    #[test]
    #[ignore]
    fn the_other_pc() {
        *KEPT.lock().unwrap() = Some(Kept { id: "bb".repeat(16), on: true, ..Default::default() });
        std::thread::spawn(listen);
        until("somebody pairs", || live(|l| l.pairing.is_some()));
        println!("digits {}", live(|l| l.pairing.as_ref().unwrap().digits.clone()));
        link_same(true);
        until("paired", || live(|l| l.pairing.as_ref().is_some_and(|p| p.done.as_deref() == Some("Paired."))));
        until("connected", || live(|l| !l.conns.is_empty()));
        // Until the test is done with it.
        std::thread::sleep(Duration::from_secs(60));
    }

    /// Two programs pair, connect, ask each other things and let go, over real connections.
    #[test]
    fn two_pcs_find_their_way_together() {
        std::env::set_var("DR_LINK_PORT", "47691");
        *KEPT.lock().unwrap() = Some(Kept { id: "aa".repeat(16), on: true, ..Default::default() });
        let mut other = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["link::tests::the_other_pc", "--exact", "--ignored", "--nocapture"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let addr: IpAddr = "127.0.0.1".parse().unwrap();
        until("it listens", || TcpStream::connect((addr, talk_port())).is_ok());
        tauri::async_runtime::block_on(link_pair(None, Some("127.0.0.1".into()))).unwrap();
        until("digits", || live(|l| l.pairing.is_some()));
        let digits = live(|l| l.pairing.as_ref().unwrap().digits.clone());
        assert!(digits.chars().filter(|c| c.is_ascii_digit()).count() == 6, "{digits}");
        link_same(true);
        until("paired", || live(|l| l.pairing.as_ref().is_some_and(|p| p.done.as_deref() == Some("Paired."))));
        std::thread::spawn(dial);
        let peer = "bb".repeat(16);
        until("its status", || link_state()["peers"][0]["status"]["do"] == "status");
        assert_eq!(link_state()["peers"][0]["id"], peer.as_str());
        link_ask(peer.clone(), "launch".into(), None, Some("Nobody's".into())).unwrap();
        until("its answer", || link_state()["peers"][0]["said"] == "There's no such launch group there.");
        // It doesn't let itself be flown, and says so.
        send(&peer, &json!({ "do": "fly", "client": "x" })).unwrap();
        until("no flying", || link_state()["peers"][0]["said"].as_str().is_some_and(|s| s.contains("doesn't let other PCs fly")));
        assert!(link_ask(peer.clone(), "format-the-disk".into(), None, None).is_err());
        let _ = other.kill();
        let out = other.wait_with_output().unwrap();
        assert!(String::from_utf8_lossy(&out.stdout).contains(&digits), "the digits differ");
        until("it's gone", || live(|l| l.conns.is_empty()));
        link_forget(peer).unwrap();
        assert!(kept().peers.is_empty());
    }
}
