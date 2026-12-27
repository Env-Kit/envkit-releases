//! Following a log (Electron's LogService.follow, #143): new text since an offset, and the
//! continuity events that explain a seam: `switched` (a logical source moved to a newer file),
//! `rotated` (the file was replaced: read from the top), `truncated` (it shrank in place),
//! `missing` (it is gone; the follow resumes when it comes back) and `gap` (more was written
//! than one catch-up read takes). The daemon polls each followed file; every delivery goes out
//! as a `logs.append` event `{ id, chunk, offset? , event? }`.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// How often a followed file is looked at.
pub const POLL: Duration = Duration::from_millis(500);
/// How often a followed logical source re-checks which file is newest.
pub const RESOLVE_EVERY: Duration = Duration::from_secs(10);
/// One catch-up read never sends more than this; the rest is reported as a gap.
pub const MAX_CATCHUP_BYTES: u64 = 1024 * 1024;

/// The daemon's follows by id: each one's state and its poll task.
pub type Follows = std::sync::Mutex<std::collections::HashMap<String, (std::sync::Arc<std::sync::Mutex<State>>, tokio::task::AbortHandle)>>;

#[derive(Debug, Clone)]
pub struct State {
    pub id: String,
    pub path: PathBuf,
    pub offset: u64,
    /// The followed file's identity (dev:ino; its creation time on Windows), '' before one is seen.
    pub identity: String,
    pub logical: bool,
    pub last_resolve: Instant,
    /// A `missing` event was sent for the current disappearance.
    pub missing: bool,
}

/// statOrNull: a plain file (a symlink leaf, or a hard-linked file on unix, is not the log).
fn stat(p: &Path) -> Option<std::fs::Metadata> {
    let m = std::fs::symlink_metadata(p).ok().filter(|m| m.file_type().is_file())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.nlink() > 1 {
            return None;
        }
    }
    Some(m)
}

/// fileIdentity. Node's stat gives dev:ino on every OS; std has no stable file index on
/// Windows, so the creation time stands in (a replaced file is a new file).
fn identity(m: &std::fs::Metadata) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.ino() != 0 {
            return format!("{}:{}", m.dev(), m.ino());
        }
        String::new()
    }
    #[cfg(not(unix))]
    {
        m.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| format!("c{}", d.as_nanos())).unwrap_or_default()
    }
}

fn base(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A new follow from `from_offset` (kept when within the file, else the end).
pub fn start(id: &str, path: PathBuf, logical: bool, from_offset: Option<f64>) -> State {
    let m = stat(&path);
    let size = m.as_ref().map(|m| m.len()).unwrap_or(0);
    let offset = match from_offset {
        Some(f) if f.is_finite() && f >= 0.0 && f <= size as f64 => f.floor() as u64,
        _ => size,
    };
    State { id: id.to_string(), identity: m.as_ref().map(identity).unwrap_or_default(), path, offset, logical, last_resolve: Instant::now(), missing: false }
}

fn read_range(p: &Path, from: u64, to: u64) -> Option<Vec<u8>> {
    let mut f = std::fs::File::open(p).ok()?;
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut buf = Vec::with_capacity((to - from) as usize);
    f.take(to - from).read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// One look at the followed file (readNew): the deliveries to send, in order. `resolve` names
/// the source's current file (a logical source's newest one), asked at most every
/// RESOLVE_EVERY, or right away when the file is gone.
pub fn step(st: &mut State, resolve: &dyn Fn() -> Option<PathBuf>, max_catchup: u64) -> Vec<Value> {
    let mut out = vec![];
    let id = st.id.clone();
    let event = |e: Value| json!({ "id": id, "chunk": "", "event": e });
    let mut m = stat(&st.path);
    if st.logical && (m.is_none() || st.last_resolve.elapsed() >= RESOLVE_EVERY) {
        st.last_resolve = Instant::now();
        if let Some(next) = resolve().filter(|n| *n != st.path) {
            st.path = next;
            st.offset = 0;
            st.identity.clear();
            st.missing = false;
            out.push(event(json!({ "kind": "switched", "file": base(&st.path) })));
            m = stat(&st.path);
        }
    }
    let file = base(&st.path);
    let Some(m) = m else {
        if !st.missing && (!st.identity.is_empty() || st.offset > 0) {
            st.missing = true;
            out.push(event(json!({ "kind": "missing", "file": file })));
        }
        st.offset = 0;
        st.identity.clear();
        return out;
    };
    st.missing = false;
    let mut pos = st.offset;
    let ident = identity(&m);
    if !ident.is_empty() {
        if !st.identity.is_empty() && st.identity != ident {
            pos = 0;
            out.push(event(json!({ "kind": "rotated", "file": file })));
        }
        st.identity = ident;
    }
    let size = m.len();
    if size < pos {
        pos = 0;
        out.push(event(json!({ "kind": "truncated", "file": file })));
    }
    if size <= pos {
        st.offset = pos;
        return out;
    }
    let mut skipped = 0;
    if size - pos > max_catchup {
        skipped = size - max_catchup - pos;
        pos = size - max_catchup;
    }
    let Some(mut bytes) = read_range(&st.path, pos, size) else { return out };
    st.offset = size;
    let mut chunk_offset = pos;
    if skipped > 0 {
        // Start on a line boundary so the first shown line isn't a fragment.
        if let Some(nl) = bytes.iter().position(|b| *b == b'\n') {
            skipped += nl as u64 + 1;
            chunk_offset += nl as u64 + 1;
            bytes.drain(..=nl);
        }
        out.push(event(json!({ "kind": "gap", "file": file, "skippedBytes": skipped })));
    }
    if !bytes.is_empty() {
        out.push(json!({ "id": st.id, "chunk": String::from_utf8_lossy(&bytes), "offset": chunk_offset }));
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn append(p: &Path, s: &str) {
        use std::io::Write;
        std::fs::OpenOptions::new().create(true).append(true).open(p).unwrap().write_all(s.as_bytes()).unwrap();
    }

    #[test]
    fn appends_truncation_rotation_missing_and_gap() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("app.log");
        std::fs::write(&p, "old\n").unwrap();
        let none = || None;
        let mut st = start("app.log", p.clone(), false, None);
        assert_eq!(st.offset, 4, "from the end");
        assert!(step(&mut st, &none, MAX_CATCHUP_BYTES).is_empty());
        append(&p, "one\ntwo\n");
        assert_eq!(step(&mut st, &none, MAX_CATCHUP_BYTES), vec![json!({ "id": "app.log", "chunk": "one\ntwo\n", "offset": 4 })]);
        assert_eq!(start("app.log", p.clone(), false, Some(4.0)).offset, 4, "a fromOffset inside the file is kept");
        assert_eq!(start("app.log", p.clone(), false, Some(99.0)).offset, 12, "past the end: the end");
        // Emptied in place, then written again.
        std::fs::write(&p, "").unwrap();
        append(&p, "x\n");
        let out = step(&mut st, &none, MAX_CATCHUP_BYTES);
        assert_eq!(out[0]["event"], json!({ "kind": "truncated", "file": "app.log" }));
        assert_eq!(out[1], json!({ "id": "app.log", "chunk": "x\n", "offset": 0 }));
        // Gone, then back.
        std::fs::remove_file(&p).unwrap();
        assert_eq!(step(&mut st, &none, MAX_CATCHUP_BYTES)[0]["event"], json!({ "kind": "missing", "file": "app.log" }));
        assert!(step(&mut st, &none, MAX_CATCHUP_BYTES).is_empty(), "missing is said once");
        append(&p, "back\n");
        assert_eq!(step(&mut st, &none, MAX_CATCHUP_BYTES), vec![json!({ "id": "app.log", "chunk": "back\n", "offset": 0 })]);
        // Replaced by a bigger file (rename-over): read from the top.
        #[cfg(unix)]
        {
            let other = t.path().join("next.log");
            std::fs::write(&other, "rotated 1\nrotated 2\n").unwrap();
            std::fs::rename(&other, &p).unwrap();
            let out = step(&mut st, &none, MAX_CATCHUP_BYTES);
            assert_eq!(out[0]["event"]["kind"], "rotated");
            assert_eq!(out[1]["chunk"], "rotated 1\nrotated 2\n");
        }
        // More than one catch-up: a gap, and the text starts on a line boundary.
        let before = st.offset;
        append(&p, "aaaa\nbbbb\ncccc\n");
        let out = step(&mut st, &none, 8);
        assert_eq!(out[0]["event"]["kind"], "gap");
        assert_eq!(out[1]["chunk"], "cccc\n");
        assert_eq!(out[0]["event"]["skippedBytes"], 10);
        assert_eq!(out[1]["offset"], before + 10);
    }

    #[test]
    fn a_logical_source_switches_to_the_newer_file() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("laravel-2026-11-07.log"), t.path().join("laravel-2026-11-08.log"));
        std::fs::write(&a, "a\n").unwrap();
        let mut st = start("laravel:shop:latest:laravel", a.clone(), true, None);
        std::fs::write(&b, "b\n").unwrap();
        let next = b.clone();
        let resolve = move || Some(next.clone());
        assert!(step(&mut st, &resolve, MAX_CATCHUP_BYTES).is_empty(), "re-resolved only every 10 s");
        st.last_resolve = Instant::now() - RESOLVE_EVERY;
        let out = step(&mut st, &resolve, MAX_CATCHUP_BYTES);
        assert_eq!(out[0]["event"], json!({ "kind": "switched", "file": "laravel-2026-11-08.log" }));
        assert_eq!(out[1], json!({ "id": "laravel:shop:latest:laravel", "chunk": "b\n", "offset": 0 }));
    }
}
