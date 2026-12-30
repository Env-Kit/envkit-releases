//! The names below a folder of a server in one go, for a search by name: GNU `find` on its own
//! exec channel. Listing each folder over SFTP takes several round trips, which for a web root
//! with `vendor` and `node_modules` is minutes instead of seconds.
//!
//! What is searched for never goes to the server: `find` names everything and the names are
//! compared here. The folder is the only argument, quoted as one word. A server without a POSIX
//! shell or without GNU find (BusyBox, Windows, SFTP only) never says `READY`, and the search
//! lists the folders over SFTP.

use std::sync::Arc;
use std::time::Duration;

use russh::client::Handle;
use russh::ChannelMsg;
use tokio::sync::{mpsc, oneshot};

use super::{rpath, transport::Client};
use crate::remote::vfs::{Below, Kind};

/// Printed before the first name: everything ahead of it is a login script's output.
const READY: &str = "ENVKIT-FIND";
const START_LIMIT: Duration = Duration::from_secs(10);
/// Output without `READY` or an end of a name beyond this isn't ours.
const MAX_PENDING: usize = 256 * 1024;

/// `-H`: the folder itself may be a link, the ones in it aren't followed. Per name: its type,
/// the type of what it leads to, its path.
const SCRIPT: &str = r#"LC_ALL=C; export LC_ALL; [ -d "$1" ] && find -H / -maxdepth 0 -printf "" 2>/dev/null && printf "ENVKIT-FIND\0" && exec find -H "$1" -mindepth 2 -printf "%y%Y%P\0""#;

/// The command for `path`; None for one that isn't absolute (it could read as an option).
pub fn command(path: &str) -> Option<String> {
    let path = rpath::normalize(path);
    path.starts_with('/').then(|| format!("sh -c {} sh {}", rpath::shell_quote(SCRIPT), rpath::shell_quote(&path)))
}

/// Splits the output into names as it arrives.
#[derive(Default)]
struct Parser {
    pending: Vec<u8>,
    ready: bool,
}

impl Parser {
    /// The whole names in `data`; None when this isn't the output of `SCRIPT`.
    fn push(&mut self, data: &[u8]) -> Option<Vec<(String, Kind, bool)>> {
        self.pending.extend_from_slice(data);
        if !self.ready {
            let mark: Vec<u8> = [READY.as_bytes(), b"\0"].concat();
            if let Some(at) = self.pending.windows(mark.len()).position(|w| w == mark) {
                self.pending.drain(..at + mark.len());
                self.ready = true;
            }
        }
        let mut out = Vec::new();
        if self.ready {
            if let Some(end) = self.pending.iter().rposition(|b| *b == 0) {
                let whole: Vec<u8> = self.pending.drain(..=end).collect();
                out = whole.split(|b| *b == 0).filter_map(name).collect();
            }
        }
        (self.pending.len() <= MAX_PENDING).then_some(out)
    }
}

fn name(item: &[u8]) -> Option<(String, Kind, bool)> {
    let (types, path) = item.split_at_checked(2)?;
    if path.is_empty() {
        return None;
    }
    let kind = match types[0] {
        b'd' => Kind::Dir,
        b'l' => Kind::Link,
        _ => Kind::File,
    };
    Some((String::from_utf8_lossy(path).to_string(), kind, types[1] == b'd'))
}

/// Counts `find: ...` lines: each names a folder it could not read.
#[derive(Default)]
struct Complaints {
    line: Vec<u8>,
}

impl Complaints {
    fn push(&mut self, data: &[u8]) -> usize {
        let mut n = 0;
        for b in data {
            if *b == b'\n' {
                n += usize::from(self.line.starts_with(b"find: "));
                self.line.clear();
            } else if self.line.len() < 6 {
                self.line.push(*b);
            }
        }
        n
    }
}

/// Everything two or more levels below `path`. None when the server can't do it this way.
pub async fn below(handle: Arc<Handle<Client>>, path: &str) -> Option<mpsc::Receiver<Below>> {
    let cmd = command(path)?;
    let (tx, rx) = mpsc::channel(16);
    let (ready_tx, ready) = oneshot::channel();
    tokio::spawn(async move {
        // A server that never answers this must not keep the task.
        let open = tokio::time::timeout(START_LIMIT, handle.channel_open_session());
        let mut ch = tokio::select! {
            () = tx.closed() => return,
            r = open => match r {
                Ok(Ok(ch)) => ch,
                _ => return,
            },
        };
        tokio::select! {
            // Nobody listens any more. Closing the channel ends find at its next write.
            () = tx.closed() => {}
            _ = read(&mut ch, &cmd, &tx, ready_tx) => {}
        }
        let _ = ch.close().await;
    });
    tokio::time::timeout(START_LIMIT, ready).await.ok()?.ok()?;
    Some(rx)
}

async fn read(ch: &mut russh::Channel<russh::client::Msg>, cmd: &str, tx: &mpsc::Sender<Below>, ready: oneshot::Sender<()>) -> Option<()> {
    ch.exec(true, cmd).await.ok()?;
    // A server that runs its file service whatever is asked waits for input otherwise.
    ch.eof().await.ok()?;
    let (mut names, mut complaints) = (Parser::default(), Complaints::default());
    let mut ready = Some(ready);
    let mut status = None;
    let mut early = 0;
    while let Some(msg) = ch.wait().await {
        match msg {
            ChannelMsg::Data { data } => {
                let found = names.push(&data)?;
                if names.ready {
                    if let Some(r) = ready.take() {
                        r.send(()).ok()?;
                    }
                    if early > 0 {
                        tx.send(Below::Unreadable(std::mem::take(&mut early))).await.ok()?;
                    }
                }
                if !found.is_empty() {
                    tx.send(Below::Names(found)).await.ok()?;
                }
            }
            ChannelMsg::ExtendedData { data, ext: 1 } => {
                // The two streams are apart: a complaint may come ahead of READY.
                early += complaints.push(&data);
                if early > 0 && names.ready {
                    tx.send(Below::Unreadable(std::mem::take(&mut early))).await.ok()?;
                }
            }
            ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
            ChannelMsg::Close => break,
            _ => {}
        }
    }
    // 1: something could not be read. Anything else, or no status: it was cut off.
    if matches!(status, Some(0 | 1)) && names.ready {
        tx.send(Below::End).await.ok()?;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_one_quoted_word() {
        let c = command("/srv/it's; rm -rf $HOME `id`/\"x\"").unwrap();
        assert!(c.ends_with(r#" sh '/srv/it'\''s; rm -rf $HOME `id`/"x"'"#), "{c}");
        assert!(c.starts_with("sh -c 'LC_ALL=C;"), "{c}");
        assert!(!SCRIPT.contains('\''), "the script is itself one quoted word");
        // Never an option, never another folder than the one meant.
        assert_eq!(command("-delete"), None);
        assert!(command("/a/../b/").unwrap().ends_with(" sh '/b'"));
    }

    #[test]
    fn output_is_read_across_chunks_and_after_a_greeting() {
        let mut p = Parser::default();
        assert_eq!(p.push(b"Welcome!\nENVKIT-").unwrap(), vec![]);
        assert!(!p.ready);
        assert_eq!(p.push(b"FIND\0dda/b\0ffa/b/er").unwrap(), vec![("a/b".to_string(), Kind::Dir, true)]);
        assert_eq!(p.push(b"p.php\0lda/link\0lNa/gone\0").unwrap(), vec![("a/b/erp.php".to_string(), Kind::File, false), ("a/link".into(), Kind::Link, true), ("a/gone".into(), Kind::Link, false)]);
        // A line break is part of a name.
        assert_eq!(p.push(b"ffa/x\ny\0").unwrap()[0].0, "a/x\ny");
        assert_eq!(Parser::default().push(&vec![b'x'; MAX_PENDING + 1]), None);
    }

    #[test]
    fn unreadable_folders_are_counted() {
        let mut c = Complaints::default();
        assert_eq!(c.push(b"motd\nfind: '/root': Perm") + c.push(b"ission denied\nfind: '/x': Permission denied\n"), 2);
    }

    /// The command as a server's shell runs it, on a folder whose name tries to break out.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_real_shell_and_find_name_what_is_below() {
        let d = tempfile::tempdir().unwrap();
        let start = d.path().join("a'b $(touch pwned) \"c\"; *");
        std::fs::create_dir_all(start.join("one/two")).unwrap();
        std::fs::write(start.join("one/two/erp.php"), "").unwrap();
        std::os::unix::fs::symlink(&start, start.join("one/loop")).unwrap();
        let out = std::process::Command::new("sh").arg("-c").arg(command(&start.to_string_lossy()).unwrap()).current_dir(d.path()).output().unwrap();
        let mut got = Parser::default().push(&out.stdout).unwrap();
        got.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(got, vec![("one/loop".to_string(), Kind::Link, true), ("one/two".into(), Kind::Dir, true), ("one/two/erp.php".into(), Kind::File, false)]);
        assert!(!d.path().join("pwned").exists());
        // No such folder: no READY, so the search lists over SFTP and reports it there.
        let out = std::process::Command::new("sh").arg("-c").arg(command("/no/such/folder").unwrap()).output().unwrap();
        assert!(out.stdout.is_empty());
    }
}
