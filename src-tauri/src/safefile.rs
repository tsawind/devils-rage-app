//! Saving a file so that it's never half there: written beside it, pushed to the disk, then put in
//! its place in one go. Until 1 Jan 2027 the app wrote straight over its files: a crash or power
//! cut in that moment left a cut-off file, which read back as "nothing set" and was then saved
//! again as that. The app and Peepshow could also read each other's files half-written.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// How old the kept copy must be before the file as it was is kept in its place.
const KEEP_EVERY: Duration = Duration::from_secs(10 * 60);

fn beside(path: &Path, ending: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(ending);
    path.with_file_name(name)
}

/// The whole file or the one that was there: never something in between. Also for EVE's own files
/// and for private ones, so it leaves no copy behind.
pub fn swap(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let path = path.as_ref();
    let new = beside(path, &format!(".new{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let written = std::fs::File::create(&new).and_then(|mut f| f.write_all(bytes.as_ref()).and_then(|()| f.sync_all()));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&new);
        return Err(e);
    }
    // Something may have the file open for a moment (a virus scanner, a backup program).
    let mut tries = 0;
    loop {
        match std::fs::rename(&new, path) {
            Ok(()) => return Ok(()),
            Err(_) if tries < 5 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                let _ = std::fs::remove_file(&new);
                return Err(e);
            }
        }
    }
}

/// `swap` for our own settings (JSON): makes the folder, and keeps the file as it was a while ago
/// beside it (`.last`) for `read_json` to fall back on.
pub fn save(path: impl AsRef<Path>, text: impl AsRef<[u8]>) -> std::io::Result<()> {
    let path = path.as_ref();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let last = beside(path, ".last");
    let fresh = std::fs::metadata(&last).and_then(|m| m.modified()).ok().and_then(|at| at.elapsed().ok()).is_some_and(|age| age < KEEP_EVERY);
    if !fresh {
        if let Ok(was) = std::fs::read(path) {
            if serde_json::from_slice::<serde::de::IgnoredAny>(&was).is_ok() {
                let _ = swap(&last, was);
            }
        }
    }
    swap(path, text)
}

/// A settings file of ours. Damaged: set aside as `.broken`, and the kept copy is used. Not there:
/// `None`, whatever copies there are (you may have reset it).
pub fn read_json<T: serde::de::DeserializeOwned>(path: impl AsRef<Path>) -> Option<T> {
    let path = path.as_ref();
    let bytes = std::fs::read(path).ok()?;
    let why = match serde_json::from_slice(&bytes) {
        Ok(v) => return Some(v),
        Err(e) => e,
    };
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
    let last = std::fs::read(beside(path, ".last")).ok().and_then(|b| serde_json::from_slice(&b).ok());
    // Some files are read every second: said and kept once.
    let broken = beside(path, ".broken");
    if std::fs::read(&broken).is_ok_and(|b| b == bytes) {
        return last;
    }
    let _ = swap(broken, &bytes);
    log::warn!("{name} couldn't be read ({}): {}", why.classify_plainly(), if last.is_some() { "using the copy kept before it" } else { "starting it afresh; the old one is kept as .broken" });
    last
}

/// What's wrong with a file, without quoting anything that is in it.
trait Plainly {
    fn classify_plainly(&self) -> String;
}

impl Plainly for serde_json::Error {
    fn classify_plainly(&self) -> String {
        let what = match self.classify() {
            serde_json::error::Category::Io => "reading failed",
            serde_json::error::Category::Syntax => "not JSON",
            serde_json::error::Category::Data => "not what we expect",
            serde_json::error::Category::Eof => "cut off",
        };
        format!("{what}, line {}", self.line())
    }
}

/// Removes a settings file and its copies.
pub fn forget(path: impl AsRef<Path>) {
    let path = path.as_ref();
    for p in [path.to_path_buf(), beside(path, ".last"), beside(path, ".broken")] {
        let _ = std::fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("devils-safefile-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_damaged_file_comes_back_from_its_copy() {
        let dir = folder("damaged");
        let file = dir.join("deeper").join("settings.json");
        save(&file, "[1]").unwrap();
        assert_eq!(read_json::<Vec<i32>>(&file), Some(vec![1]));
        save(&file, "[1, 2]").unwrap();
        // The copy is the file before this one, and isn't replaced again right away.
        save(&file, "[1, 2, 3]").unwrap();
        std::fs::write(&file, "[1, 2,").unwrap();
        assert_eq!(read_json::<Vec<i32>>(&file), Some(vec![1]));
        assert_eq!(std::fs::read_to_string(beside(&file, ".broken")).unwrap(), "[1, 2,");
        // Only whole files are kept as the copy.
        std::fs::remove_file(beside(&file, ".last")).unwrap();
        save(&file, "[4]").unwrap();
        assert!(!beside(&file, ".last").exists());
        // Gone is gone.
        save(&file, "[5]").unwrap();
        std::fs::remove_file(&file).unwrap();
        assert_eq!(read_json::<Vec<i32>>(&file), None);
        forget(&file);
        assert_eq!(std::fs::read_dir(file.parent().unwrap()).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_reader_never_sees_half_a_file() {
        let dir = folder("reader");
        let file = dir.join("a.json");
        let long = |n: u32| serde_json::to_string(&vec![n; 20_000]).unwrap();
        swap(&file, long(0)).unwrap();
        let writer = {
            let file = file.clone();
            std::thread::spawn(move || (1..60).for_each(|n| swap(&file, long(n)).unwrap()))
        };
        let mut looks = 0;
        while !writer.is_finished() {
            // Windows may refuse to open it in the very moment it's swapped: that's not half a file.
            if let Ok(text) = std::fs::read_to_string(&file) {
                let all: Vec<u32> = serde_json::from_str(&text).expect("half a file");
                assert!(all.len() == 20_000 && all.iter().all(|n| *n == all[0]));
                looks += 1;
            }
        }
        writer.join().unwrap();
        assert!(looks > 0);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
