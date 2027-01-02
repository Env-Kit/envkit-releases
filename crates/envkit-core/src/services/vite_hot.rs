//! `public/hot` after a Stop. While Vite runs it keeps its address in that file, and a Laravel
//! page then loads its styles and scripts from there. Vite deletes the file when it is asked to
//! end. Windows has nothing to ask it with (a Stop ends the process tree at once), and elsewhere
//! it can be killed when it takes too long. The file then stays, and every page of the site asks
//! a server that is gone for its styles and scripts.
//!
//! The file lies in the user's project, so only one that is proven to come from the stopped run is
//! removed: before the stop a process of that run listened on the port in it, and after the stop
//! it says the same and nothing listens there. A Vite started in a terminal keeps its file.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use envkit_platform::{Platform, PortState};

/// How long a port may stay listed after its process ended (Windows).
const RELEASE: Duration = Duration::from_secs(2);

/// A hot file of a run that is about to be stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotFile {
    file: PathBuf,
    text: String,
    port: u16,
}

/// The port in `http://host:port`. None without one: that is a share's address, or one the user
/// made public, and never a Vite on this computer.
fn port_of(text: &str) -> Option<u16> {
    let (_, rest) = text.trim().split_once("://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    let (name, port) = host.rsplit_once(':')?;
    // `[::1]` without a port has colons of its own.
    (!name.starts_with('[') || name.ends_with(']')).then(|| port.parse().ok()).flatten()
}

/// The hot files in `publics` that the run with the process group `group` wrote. To be asked before
/// the stop: afterwards nobody can tell whose address it was.
pub fn written_by(platform: &dyn Platform, group: u32, publics: &[PathBuf]) -> Vec<HotFile> {
    let of_the_run = |port: u16| match platform.port_state(port) {
        PortState::InUse { pids } => pids.iter().any(|pid| *pid == group || platform.process_group(*pid) == Some(group)),
        PortState::Free | PortState::Unknown(_) => false,
    };
    publics
        .iter()
        .filter_map(|public| {
            let file = public.join("hot");
            let text = std::fs::read_to_string(&file).ok()?;
            let port = port_of(&text)?;
            of_the_run(port).then_some(HotFile { file, text, port })
        })
        .collect()
}

/// Removes what the run left, once it has ended.
pub fn remove_left(platform: &dyn Platform, files: &[HotFile]) {
    let until = Instant::now() + RELEASE;
    for hot in files {
        // Vite deleted it itself, or another one wrote its own address.
        let same = |file: &Path| std::fs::read_to_string(file).is_ok_and(|now| now == hot.text);
        if !same(&hot.file) {
            continue;
        }
        let free = loop {
            match platform.port_state(hot.port) {
                PortState::Free => break true,
                PortState::InUse { .. } if Instant::now() < until => std::thread::sleep(Duration::from_millis(50)),
                // Something answers there, or nobody knows: the file stays.
                _ => break false,
            }
        };
        if !free || !same(&hot.file) {
            continue;
        }
        match std::fs::remove_file(&hot.file) {
            Ok(()) => tracing::info!("removed {}: the Vite that wrote it was stopped", hot.file.display()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!("{} still has the address of a Vite that was stopped: {e}", hot.file.display()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_address_with_a_port_is_a_vite_here() {
        for (text, port) in [
            ("http://127.0.0.1:5173", Some(5173)),
            ("http://[::1]:5173\n", Some(5173)),
            ("https://shop.test:5174/", Some(5174)),
            ("http://[::1]", None),
            ("https://shop.example.com", None),
            ("", None),
            ("5173", None),
        ] {
            assert_eq!(port_of(text), port, "{text:?}");
        }
    }

    /// A Vite the user runs in a terminal: this test's own process listens, which no run started.
    #[test]
    fn a_vite_of_someone_else_keeps_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let vite = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = vite.local_addr().unwrap().port();
        let text = format!("http://127.0.0.1:{port}");
        std::fs::write(dir.path().join("hot"), &text).unwrap();
        let platform = envkit_platform::shared();
        let publics = [dir.path().to_path_buf()];
        assert_eq!(written_by(&*platform, u32::MAX - 1, &publics), vec![]);

        // One that took over the address after the stop.
        let file = dir.path().join("hot");
        remove_left(&*platform, &[HotFile { file: file.clone(), text: text.clone(), port }]);
        assert!(file.is_file(), "something listens on its port");

        // Another address by now: not the stopped run's.
        drop(vite);
        remove_left(&*platform, &[HotFile { file: file.clone(), text: "http://127.0.0.1:1".into(), port }]);
        assert!(file.is_file());
    }
}
