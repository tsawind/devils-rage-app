
/// The replay rig (not in the app): a recording's pictures, read from stdin as
/// [u32 ms][u32 w][u32 h][w*h*4 BGRA], fed to the planet scan at the pace they were recorded,
/// with the pilot's clicks (Start, list, Scan) done where the recording's notes say they were.
pub mod replay {
    use super::*;
    pub static COASTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    use std::io::Read;

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
        fn noop(_: *const ()) {}
        fn clone(_: *const ()) -> RawWaker { RawWaker::new(std::ptr::null(), &VT) }
        static VT: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
        let waker = unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VT)) };
        let mut cx = Context::from_waker(&waker);
        let mut f = std::pin::pin!(f);
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) { return v; }
        }
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().collect();
        let dir = std::path::PathBuf::from(&args[1]);
        let clicks: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&args[2]).unwrap()).unwrap();
        let engine = Engine::default();
        let inner = engine.0.clone();
        let state = tauri::State::from(&engine);
        {
            let mut s = inner.state.lock().unwrap();
            s.dir = Some(dir);
            s.client = clicks["client"].as_str().map(str::to_string);
            s.autosave = false;
        }
        let planet: PlanetInfo = serde_json::from_value(clicks["planet"].clone()).unwrap();
        block_on(planetscan_planet(tauri::AppHandle, tauri::State::from(&engine), planet.clone(), vec![planet])).unwrap();
        let mut buf = ViewBuffers::default();
        let recording = std::env::var("RECORD_TEST").is_ok();
        if recording {
            eprintln!("recording to {:?}", engine.set_recording(&tauri::AppHandle, true, 4242));
        }
        let mut stdin = std::io::stdin().lock();
        let started = Instant::now();
        let mut n = 0u64;
        let (mut went, mut listed, mut scanned) = (false, false, false);
        let mut head = [0u8; 12];
        let mut out = std::io::BufWriter::new(std::io::stdout().lock());
        while stdin.read_exact(&mut head).is_ok() {
            let ms = u32::from_le_bytes(head[0..4].try_into().unwrap()) as u64;
            let w = u32::from_le_bytes(head[4..8].try_into().unwrap()) as usize;
            let h = u32::from_le_bytes(head[8..12].try_into().unwrap()) as usize;
            let mut bgra = vec![0u8; w * h * 4];
            stdin.read_exact(&mut bgra).unwrap();
            let pace = clicks["pace"].as_f64().unwrap_or(1.0);
            let due = Duration::from_millis((ms as f64 / pace) as u64);
            if let Some(wait) = due.checked_sub(started.elapsed()) { std::thread::sleep(wait); }
            n += 1;
            let f = Arc::new(Frame { w, h, bgra, n });
            *inner.frame.lock().unwrap() = Some(f.clone());
            if !went && clicks["go_ms"].as_u64().is_some_and(|t| ms >= t) {
                went = true;
                let r = planetscan_go(tauri::State::from(&engine));
                eprintln!("{ms}: Start {r:?}");
            }
            if !listed && clicks["list"].is_object() {
                listed = true;
                let l = &clicks["list"];
                let _ = planetscan_list(tauri::State::from(&engine), l["x"].as_f64().unwrap(), l["y0"].as_f64().unwrap(), l["y5"].as_f64().unwrap());
            }
            if !scanned && clicks["scan_ms"].as_u64().is_some_and(|t| ms >= t) {
                scanned = true;
                let r = planetscan_scan(tauri::State::from(&engine), clicks["resource"].as_str().map(str::to_string), clicks["row"].as_u64().map(|r| r as usize), Some(true));
                eprintln!("{ms}: Scan {r:?}");
            }
            let t = Instant::now();
            let mut jobs = Vec::new();
            let status = {
                let mut s = inner.state.lock().unwrap();
                s.step(&f, &mut buf, &mut jobs);
                if recording {
                    s.record(&f, &inner);
                }
                s.status(&inner)
            };
            let took = t.elapsed().as_secs_f64() * 1000.0;
            if std::env::var("FIND_TEST").is_ok() && (std::env::var("COAST_ONLY").is_err() || COASTED.load(Ordering::Relaxed)) {
                find_test(&mut inner.state.lock().unwrap(), &f, ms);
            }
            let p = &status["pose"];
            let r = &status["run"];
            let line = json!({
                "ms": ms, "took": took, "coasted": COASTED.swap(false, Ordering::Relaxed), "placed": p["placed"], "by_planet": p["by_planet"], "level": p["level"],
                "coarse": p["coarse"], "stars": p["stars"], "yaw": p["yaw"], "pitch": p["pitch"],
                "paused": r["paused"], "cov": r["coverage"], "lost_ms": status["lost_ms"], "timing": status["proc"]["parts"],
                "rings_share": status["rings"]["sky_share"], "find": status["find"],
            });
            let _ = writeln!(out, "{line}");
        }
        let _ = state;
        if recording {
            let _ = engine.set_recording(&tauri::AppHandle, false, 0);
            std::thread::sleep(Duration::from_secs(3));
            for e in &inner.state.lock().unwrap().events {
                eprintln!("event {e}");
            }
        }
    }
    use std::io::Write;


    fn find_test(s: &mut Session, f: &Frame, ms: u64) {
        let Some(p) = s.pose.as_ref().filter(|p| p.placed && !p.by_planet && !s.by_live).map(|p| (p.yaw, p.pitch, p.sky_of, p.coarse, p.stars)) else { return };
        let (Some(id), Some(disc)) = (p.2, s.disc()) else { return };
        let lens = s.lens();
        let pic = Pic { w: f.w, h: f.h, bgra: &f.bgra };
        let rings = s.ring_cut_now();
        let free = SkyMask::new(f.w, f.h, Some(&disc), lens, s.ui.as_ref().filter(|u| u.ready()), None);
        let mut fb = ViewBuffers::default();
        let v = sky::view(&mut fb, &pic, &free, lens);
        let Some(sky) = s.skies.get_mut(&id) else { return };
        let t = Instant::now();
        let new = sky::find(&v, sky, rings.map(|rg| (rg.with_spread(1.5 * DEG), disc.d)));
        let Some(fd) = new else { return };
        eprintln!("FT {ms} err {:.2} c {:.3} s {:.3} m {:.3} pitch {:.0} took {:.0} follow_c {:.2}", geom::apart((fd.yaw, fd.pitch), (p.0, p.1)) / DEG, fd.coarse, fd.stars, fd.margin, fd.pitch / DEG, t.elapsed().as_secs_f64() * 1000.0, p.3);
    }



}
