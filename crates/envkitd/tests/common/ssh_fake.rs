//! The in-test SSH + SFTP server (russh's server, a fake shell and an SFTP server over a temp
//! folder; nothing outside the machine is reached), shared by ssh_e2e and the Files tests
//! (`#[path = "common/ssh_fake.rs"] mod ssh_fake;`). Extras for the transfer tests: a delay per
//! SFTP read and write, the offsets the reads start at, and `drop_connections` to cut every connection.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::type_complexity)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::keys::{Algorithm, PrivateKey};
use russh::server::{Auth, Msg, Server as _, Session};
use russh::{Channel, ChannelId};
use russh_sftp::protocol::{Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, Packet, SftpHandle, SftpString, Status, StatusCode, Version};
/// The AI tools' session signs in with this (it must never show up in an answer or a file).
pub const AI_PASSWORD: &str = "S3cret-for-the-ai-test";

/// What the fake server saw.
#[derive(Default)]
pub struct Seen {
    pub env: Vec<(String, String)>,
    pub sizes: Vec<(u32, u32)>,
    pub typed: Vec<u8>,
    pub execs: Vec<String>,
    /// Plain shells asked for (no command).
    pub shells: usize,
    /// SFTP setstat calls: (path, permissions, uid, gid).
    pub setstat: Vec<(String, Option<u32>, Option<u32>, Option<u32>)>,
    /// Each opened file's first read: (path, offset).
    pub first_reads: Vec<(String, u64)>,
    /// Every SFTP read and write waits this long first (a slow server for the transfer tests).
    pub io_delay: Duration,
    /// direct-tcpip channels opened through this server (a jump host): "host:port".
    pub forwards: Vec<String>,
    /// Remote forwards (tcpip-forward) asked for: "address:port"; and the ports cancelled.
    pub remote_forwards: Vec<String>,
    pub cancelled_forwards: Vec<u32>,
    /// The server status row's samples answered (each one moves the counters on).
    pub stats_samples: u64,
    /// Password logins accepted (a tab moving to another window must not log in again).
    pub logins: u64,
    /// OpenSSH's posix-rename and hardlink extensions (sessions opened from then on).
    pub openssh_ext: bool,
    /// Files have owners and modes (None: the local file system's, chmod and chown only recorded).
    pub posix: Option<Posix>,
    /// Symbolic links: the link's path and the file it points at (kept here, not on the disk).
    pub links: HashMap<String, String>,
    /// Folders the login can't make, rename or delete anything in.
    pub locked: Vec<String>,
    /// stat and lstat of these paths are refused.
    pub no_stat: Vec<String>,
    /// Runs once, at the next SFTP write (what another program does during an upload).
    pub on_write: Option<Box<dyn FnOnce() + Send>>,
    /// Runs once, after the next SFTP write to this path.
    pub after_write: Option<(String, Box<dyn FnOnce() + Send>)>,
    /// Runs once, after the next rename of a file.
    pub after_rename: Option<Box<dyn FnOnce() + Send>>,
    /// How many of the next SFTP writes to a path are refused (a full disk).
    pub refuse_writes: HashMap<String, u32>,
    /// Every connection is cut when this request comes in: "write" or "stat" and the path, or,
    /// done but not answered, "rename" (posix-rename) and the new path or "move" (the plain
    /// rename) and the old one.
    pub cut_at: Option<(&'static str, String)>,
    /// There is a shell with GNU find for the search by name.
    pub find: Option<Find>,
    /// Folders SFTP can't list.
    pub no_list: Vec<String>,
    /// Folders listed over SFTP.
    pub listed: Vec<String>,
    /// Channels the client closed.
    pub closed: usize,
    /// Session channels asked for are never answered: they wait here.
    pub mute: Option<Vec<russh::server::ChannelOpenHandle>>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Find {
    /// Names what is in the server's folder, and one folder it can't read.
    Works,
    /// Never comes to an end.
    Endless,
}

/// What `find -mindepth 2 -printf '%y%Y%P\0'` prints for `dir`.
fn find_output(dir: &std::path::Path) -> Vec<u8> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    while let Some((d, rel)) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let name = format!("{rel}{}", e.file_name().to_string_lossy());
            let is_dir = e.file_type().unwrap().is_dir();
            if !rel.is_empty() {
                out.extend_from_slice(format!("{}{name}\0", if is_dir { "dd" } else { "ff" }).as_bytes());
            }
            if is_dir {
                stack.push((e.path(), format!("{name}/")));
            }
        }
    }
    out
}

/// What a setstat of a mode does.
#[derive(Clone, Copy, PartialEq)]
pub enum Chmod {
    Works,
    Denied,
    /// Says yes and changes nothing.
    Ignored,
}

/// The files' owners and modes as a unix server has them, for the login `uid` in `groups` (the
/// first is its own). A file not in `files` is the login's, 0644.
pub struct Posix {
    pub uid: u32,
    pub groups: Vec<u32>,
    pub umask: u32,
    pub chmod: Chmod,
    /// A create ignores the mode asked for (0666 less the umask).
    pub open_ignores_mode: bool,
    /// The mode every new file gets whatever was asked (a mount with fixed modes).
    pub new_mode: Option<u32>,
    /// Tells no modes at all.
    pub hidden: bool,
    /// (mode, uid, gid) by path.
    pub files: HashMap<String, (u32, u32, u32)>,
    /// The mode a file had at each write to it.
    pub written: Vec<(String, u32)>,
}

impl Posix {
    pub fn user(uid: u32, groups: &[u32]) -> Self {
        Self { uid, groups: groups.to_vec(), umask: 0o022, chmod: Chmod::Works, open_ignores_mode: false, new_mode: None, hidden: false, files: HashMap::new(), written: Vec::new() }
    }
    fn get(&self, path: &str) -> (u32, u32, u32) {
        self.files.get(path).copied().unwrap_or((0o644, self.uid, self.groups[0]))
    }
    /// Whether the login may read (4) or write (2) the file.
    fn may(&self, path: &str, bit: u32) -> bool {
        let (mode, uid, gid) = self.get(path);
        let class = if uid == self.uid { 6 } else if self.groups.contains(&gid) { 3 } else { 0 };
        self.uid == 0 || (mode >> class) & bit != 0
    }
    fn set(&mut self, path: &str, attrs: &FileAttributes) -> Result<(), StatusCode> {
        let (mut mode, mut uid, mut gid) = self.get(path);
        let root = self.uid == 0;
        if let (Some(u), Some(g)) = (attrs.uid, attrs.gid) {
            if !root && (uid != self.uid || u != uid || (g != gid && !self.groups.contains(&g))) {
                return Err(StatusCode::PermissionDenied);
            }
            (uid, gid) = (u, g);
        }
        if let Some(m) = attrs.permissions {
            if self.chmod == Chmod::Denied || (!root && uid != self.uid) {
                return Err(StatusCode::PermissionDenied);
            }
            if self.chmod == Chmod::Works {
                mode = m & 0o7777;
            }
        }
        self.files.insert(path.to_string(), (mode, uid, gid));
        Ok(())
    }
}

/// How the fake server behaves beyond the defaults (`Opts::default()`: a Linux box that opens
/// every channel and forwards).
#[derive(Clone)]
pub struct Opts {
    /// Opens direct-tcpip channels (AllowTcpForwarding yes).
    pub forward: bool,
    /// What `uname -s` says.
    pub os: &'static str,
    /// Session channels a connection may open (sshd's MaxSessions); None: any.
    pub max_sessions: Option<usize>,
    /// `df` never answers (a dead network mount).
    pub hang_df: bool,
    /// The version the server opens with (None: russh's own).
    pub id: Option<&'static str>,
}

impl Default for Opts {
    fn default() -> Self {
        Self { forward: true, os: "Linux", max_sessions: None, hang_df: false, id: None }
    }
}

/// The server status row's sample after `n` earlier ones: each step adds 100 jiffies of which 70
/// idle (30 % CPU), 3000 bytes in and 1500 out on eth0 (lo and docker0 move too, uncounted).
pub fn stats_sample(n: u64) -> String {
    let (user, idle) = (1000 + 25 * n, 50_000 + 60 * n);
    let (sys, iowait) = (500 + 5 * n, 200 + 10 * n);
    let (rx, tx) = (10_000 + 3000 * n, 5000 + 1500 * n);
    format!(
        "cpu  {user} 0 {sys} {idle} {iowait} 0 0 0 0 0
__EK__
{up}.50 999.00
0.25 0.20 0.10 1/99 1234
MemTotal:        4000000 kB
MemFree:          500000 kB
MemAvailable:    1000000 kB
SwapTotal:             0 kB
SwapFree:              0 kB
__EK__
Inter-|   Receive |  Transmit
 face |bytes packets|bytes
    lo: {big} 1 0 0 0 0 0 0 {big} 1 0 0 0 0 0 0
  eth0: {rx} 1 0 0 0 0 0 0 {tx} 1 0 0 0 0 0 0
docker0: {big} 1 0 0 0 0 0 0 {big} 1 0 0 0 0 0 0
",
        up = 86_400 + 3 * n,
        big = 7_000_000 * (n + 1),
    )
}

const STATS_DF: &str = "Filesystem     1024-blocks      Used Available Capacity Mounted on
/dev/vda1         20000000  11200000   8800000      56% /
tmpfs              1000000         0   1000000       0% /run
/dev/vda15          106858      6186    100672       6% /boot/efi
";

#[derive(Clone)]
struct Srv {
    root: PathBuf,
    seen: Arc<Mutex<Seen>>,
    conns: Arc<Mutex<Vec<russh::server::Handle>>>,
    opts: Opts,
}

impl russh::server::Server for Srv {
    type Handler = Conn;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Conn {
        Conn { srv: self.clone(), channels: HashMap::new(), pty: Vec::new(), line: Vec::new(), cwd: "/srv".into(), sessions: 0, listeners: HashMap::new() }
    }
}

struct Conn {
    srv: Srv,
    /// Session channels this connection opened.
    sessions: usize,
    channels: HashMap<ChannelId, Channel<Msg>>,
    pty: Vec<ChannelId>,
    line: Vec<u8>,
    cwd: String,
    /// Remote forwards' listeners (on 127.0.0.1 whatever address was asked), by port.
    listeners: HashMap<u32, tokio::task::JoinHandle<()>>,
}

impl Drop for Conn {
    fn drop(&mut self) {
        for (_, t) in self.listeners.drain() {
            t.abort();
        }
    }
}

fn osc7(path: &str) -> Vec<u8> {
    format!("\x1b]7;file://testbox{}\x07", path.replace(' ', "%20")).into_bytes()
}

impl russh::server::Handler for Conn {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        let ok = user == "root" && (password == "pw" || password == AI_PASSWORD);
        if ok {
            self.srv.seen.lock().unwrap().logins += 1;
        }
        Ok(if ok { Auth::Accept } else { Auth::reject() })
    }

    async fn channel_open_session(&mut self, channel: Channel<Msg>, reply: russh::server::ChannelOpenHandle, session: &mut Session) -> Result<(), Self::Error> {
        if self.srv.opts.max_sessions.is_some_and(|m| self.sessions >= m) {
            reply.reject(russh::ChannelOpenFailure::AdministrativelyProhibited).await;
            return Ok(());
        }
        if let Some(waiting) = &mut self.srv.seen.lock().unwrap().mute {
            waiting.push(reply);
            return Ok(());
        }
        self.sessions += 1;
        self.srv.conns.lock().unwrap().push(session.handle());
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(&mut self, channel: ChannelId, _term: &str, cols: u32, rows: u32, _: u32, _: u32, _: &[(russh::Pty, u32)], session: &mut Session) -> Result<(), Self::Error> {
        self.pty.push(channel);
        self.srv.seen.lock().unwrap().sizes.push((cols, rows));
        session.channel_success(channel)
    }

    async fn env_request(&mut self, _: ChannelId, name: &str, value: &str, _: &mut Session) -> Result<(), Self::Error> {
        self.srv.seen.lock().unwrap().env.push((name.into(), value.into()));
        Ok(())
    }

    async fn window_change_request(&mut self, _: ChannelId, cols: u32, rows: u32, _: u32, _: u32, _: &mut Session) -> Result<(), Self::Error> {
        self.srv.seen.lock().unwrap().sizes.push((cols, rows));
        Ok(())
    }

    async fn shell_request(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
        self.srv.seen.lock().unwrap().shells += 1;
        session.channel_success(channel)
    }

    async fn exec_request(&mut self, channel: ChannelId, data: &[u8], session: &mut Session) -> Result<(), Self::Error> {
        let cmd = String::from_utf8_lossy(data).to_string();
        self.srv.seen.lock().unwrap().execs.push(cmd.clone());
        session.channel_success(channel)?;
        if self.pty.contains(&channel) {
            // The shell-integration wrapper: a shell that greets and reports its folder.
            let mut hello = b"welcome to testbox\r\n".to_vec();
            hello.extend(osc7(&self.cwd));
            hello.extend_from_slice(b"$ ");
            return session.data(channel, hello);
        }
        // The AI tools' commands (ssh_run): one that never ends, one with too much output, and
        // one that answers on both streams.
        if cmd.contains("sleep-forever") {
            return Ok(());
        }
        // The server status row (envkit-core ssh/stats.rs): its three fixed commands.
        let stats_out = if cmd.starts_with("uname -s;") {
            Some(format!("{}
testbox
root
", self.srv.opts.os))
        } else if cmd.starts_with("head -n 1 /proc/stat;") {
            let mut s = self.srv.seen.lock().unwrap();
            s.stats_samples += 1;
            Some(stats_sample(s.stats_samples - 1))
        } else if cmd.starts_with("df -P -k") {
            if self.srv.opts.hang_df {
                return Ok(());
            }
            Some(STATS_DF.to_string())
        } else {
            None
        };
        if let Some(out) = stats_out {
            session.data(channel, out.into_bytes())?;
            session.exit_status_request(channel, 0)?;
            session.eof(channel)?;
            return session.close(channel);
        }
        if cmd.contains("big-output") {
            let h = session.handle();
            tokio::spawn(async move {
                let _ = h.data(channel, vec![b'o'; 100 * 1024]).await;
                let _ = h.extended_data(channel, 1, vec![b'e'; 70 * 1024]).await;
                let _ = h.exit_status_request(channel, 3).await;
                let _ = h.eof(channel).await;
                let _ = h.close(channel).await;
            });
            return Ok(());
        }
        if cmd.contains("echo-test") {
            session.data(channel, format!("ran: {cmd}\n").into_bytes())?;
            session.extended_data(channel, 1, b"note\n".to_vec())?;
            session.exit_status_request(channel, 0)?;
            session.eof(channel)?;
            return session.close(channel);
        }
        // The archive viewer: unzip lists and extracts; there is no tar.
        if cmd.starts_with("LC_ALL=C unzip -l ") {
            session.data(channel, b"Archive:  site.zip
  Length      Date    Time    Name
---------  ---------- -----   ----
        0  2024-01-02 10:00   site/
       42  2024-01-02 10:00   site/index.php
---------                     -------
       42                     2 files
".to_vec())?;
            session.exit_status_request(channel, 0)?;
            session.eof(channel)?;
            return session.close(channel);
        }
        if cmd.starts_with("LC_ALL=C tar ") {
            session.data(channel, b"sh: tar: not found
".to_vec())?;
            session.exit_status_request(channel, 127)?;
            session.eof(channel)?;
            return session.close(channel);
        }
        // The search by name: the folder is the command's last word.
        if let Some(find) = self.srv.seen.lock().unwrap().find.filter(|_| cmd.contains("ENVKIT-FIND")) {
            let h = session.handle();
            let start = cmd.rsplit(" sh '").next().unwrap_or("").trim_end_matches('\'').to_string();
            let dir = self.srv.root.join(start.trim_start_matches('/'));
            tokio::spawn(async move {
                let _ = h.data(channel, b"motd\nENVKIT-FIND\0".to_vec()).await;
                if find == Find::Endless {
                    while h.data(channel, b"ffa/b\0".to_vec()).await.is_ok() {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    return;
                }
                let _ = h.extended_data(channel, 1, b"find: '/locked': Permission denied\n".to_vec()).await;
                let _ = h.data(channel, tokio::task::spawn_blocking(move || find_output(&dir)).await.unwrap()).await;
                let _ = h.exit_status_request(channel, 1).await;
                let _ = h.eof(channel).await;
                let _ = h.close(channel).await;
            });
            return Ok(());
        }
        // No cp here (a server without a POSIX shell): the panel's copy goes over SFTP.
        if cmd.starts_with("cp -a -- ") {
            session.extended_data(channel, 1, b"sh: cp: not found\n".to_vec())?;
            session.exit_status_request(channel, 127)?;
            session.eof(channel)?;
            return session.close(channel);
        }
        // The Permissions dialog's users and groups.
        let owners = "0\n__ENVKIT_OWNERS__\nroot:x:0:0:root:/root:/bin/sh\nwww-data:x:33:33::/var/www:/usr/sbin/nologin\n__ENVKIT_OWNERS__\nroot:x:0:\nwww-data:x:33:\n";
        let out = if cmd == "hostname" { "testbox\n" } else if cmd.starts_with("id -u;") { owners } else { "" };
        session.data(channel, out.as_bytes().to_vec())?;
        session.exit_status_request(channel, 0)?;
        session.eof(channel)?;
        session.close(channel)
    }

    async fn channel_close(&mut self, _: ChannelId, _: &mut Session) -> Result<(), Self::Error> {
        self.srv.seen.lock().unwrap().closed += 1;
        Ok(())
    }

    async fn data(&mut self, channel: ChannelId, data: &[u8], session: &mut Session) -> Result<(), Self::Error> {
        // Only the terminal echoes (the SFTP channel's bytes are its subsystem's).
        if !self.pty.contains(&channel) {
            return Ok(());
        }
        self.srv.seen.lock().unwrap().typed.extend_from_slice(data);
        let mut out = Vec::new();
        for &b in data {
            if b == b'\r' {
                let line = String::from_utf8_lossy(&self.line).to_string();
                self.line.clear();
                out.extend_from_slice(b"\r\n");
                if line == "flood" {
                    // 2 MiB as fast as the channel takes it (the flow-control check).
                    let h = session.handle();
                    tokio::spawn(async move {
                        for i in 0..64u8 {
                            let _ = h.data(channel, vec![b'a' + i % 26; 32 * 1024]).await;
                        }
                        let _ = h.data(channel, b"FLOOD-END
".to_vec()).await;
                    });
                }
                if let Some(dir) = line.strip_prefix("cd ") {
                    let dir = dir.trim().trim_start_matches("-- ").trim_matches('\'');
                    self.cwd = if dir.starts_with('/') { dir.to_string() } else { format!("{}/{dir}", self.cwd.trim_end_matches('/')) };
                }
                out.extend(osc7(&self.cwd));
                out.extend_from_slice(b"$ ");
            } else {
                self.line.push(b);
                out.push(b);
            }
        }
        session.data(channel, out)
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: russh::server::ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        if !self.srv.opts.forward {
            reply.reject(russh::ChannelOpenFailure::AdministrativelyProhibited).await;
            return Ok(());
        }
        self.srv.seen.lock().unwrap().forwards.push(format!("{host}:{port}"));
        match tokio::net::TcpStream::connect((host.to_string(), port as u16)).await {
            Ok(mut tcp) => {
                reply.accept().await;
                tokio::spawn(async move {
                    let mut s = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut s, &mut tcp).await;
                });
            }
            Err(_) => reply.reject(russh::ChannelOpenFailure::ConnectFailed).await,
        }
        Ok(())
    }

    async fn tcpip_forward(&mut self, address: &str, port: &mut u32, session: &mut Session) -> Result<bool, Self::Error> {
        if !self.srv.opts.forward {
            return Ok(false);
        }
        let Ok(listener) = tokio::net::TcpListener::bind(("127.0.0.1", *port as u16)).await else { return Ok(false) };
        if *port == 0 {
            *port = u32::from(listener.local_addr().unwrap().port());
        }
        let (addr, p, handle) = (address.to_string(), *port, session.handle());
        self.srv.seen.lock().unwrap().remote_forwards.push(format!("{addr}:{p}"));
        let task = tokio::spawn(async move {
            while let Ok((mut tcp, peer)) = listener.accept().await {
                let (h, a) = (handle.clone(), addr.clone());
                tokio::spawn(async move {
                    if let Ok(ch) = h.channel_open_forwarded_tcpip(a, p, peer.ip().to_string(), u32::from(peer.port())).await {
                        let mut s = ch.into_stream();
                        let _ = tokio::io::copy_bidirectional(&mut s, &mut tcp).await;
                    }
                });
            }
        });
        self.listeners.insert(p, task);
        Ok(true)
    }

    async fn cancel_tcpip_forward(&mut self, _: &str, port: u32, _: &mut Session) -> Result<bool, Self::Error> {
        if let Some(t) = self.listeners.remove(&port) {
            t.abort();
        }
        self.srv.seen.lock().unwrap().cancelled_forwards.push(port);
        Ok(true)
    }

    async fn subsystem_request(&mut self, channel: ChannelId, name: &str, session: &mut Session) -> Result<(), Self::Error> {
        match (name, self.channels.remove(&channel)) {
            ("sftp", Some(ch)) => {
                session.channel_success(channel)?;
                russh_sftp::server::run(ch.into_stream(), Fs { root: self.srv.root.clone(), seen: self.srv.seen.clone(), conns: self.srv.conns.clone(), files: HashMap::new(), paths: HashMap::new(), names: HashMap::new(), dirs: HashMap::new(), next: 0 }).await;
                Ok(())
            }
            _ => session.channel_failure(channel),
        }
    }
}

/// An SFTP server over a local folder (its `/` is the folder).
struct Fs {
    root: PathBuf,
    seen: Arc<Mutex<Seen>>,
    conns: Arc<Mutex<Vec<russh::server::Handle>>>,
    files: HashMap<String, std::fs::File>,
    /// An open file's path, until its first read.
    paths: HashMap<String, String>,
    /// An open file's path.
    names: HashMap<String, String>,
    dirs: HashMap<String, Option<Vec<File>>>,
    next: u32,
}

fn ok(id: u32) -> Status {
    Status { id, status_code: StatusCode::Ok, error_message: "Ok".into(), language_tag: "en-US".into() }
}

fn norm(p: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for s in p.split('/') {
        match s {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            x => parts.push(x),
        }
    }
    format!("/{}", parts.join("/"))
}

impl Fs {
    fn local(&self, p: &SftpString) -> PathBuf {
        let n = self.real(p);
        self.root.join(n.trim_start_matches('/'))
    }
    /// The path with a link followed.
    fn real(&self, p: &SftpString) -> String {
        let n = norm(&p.to_string());
        self.seen.lock().unwrap().links.get(&n).cloned().unwrap_or(n)
    }
    /// Refuses a change of the folder `path` is in when that is locked.
    fn may_change_folder_of(&self, path: &str) -> Result<(), StatusCode> {
        let dir = path.rsplit_once('/').map_or("/", |(d, _)| if d.is_empty() { "/" } else { d });
        if self.seen.lock().unwrap().locked.iter().any(|l| l == dir) {
            return Err(StatusCode::PermissionDenied);
        }
        Ok(())
    }
    /// A name is about to be deleted or replaced: true when it was a link (which is gone now).
    fn drop_link(&self, path: &str) -> bool {
        self.seen.lock().unwrap().links.remove(path).is_some()
    }
    fn handle(&mut self, kind: char) -> String {
        self.next += 1;
        format!("{kind}{}", self.next)
    }
    fn attrs(&self, path: &SftpString, md: &std::fs::Metadata) -> Result<FileAttributes, StatusCode> {
        let mut a = FileAttributes::from(md);
        let p = self.real(path);
        let s = self.seen.lock().unwrap();
        if s.no_stat.contains(&p) {
            return Err(StatusCode::PermissionDenied);
        }
        if let Some(x) = s.posix.as_ref().filter(|_| md.is_file()) {
            let (mode, uid, gid) = x.get(&p);
            (a.uid, a.gid, a.permissions) = (Some(uid), Some(gid), (!x.hidden).then_some(0o100_000 | mode));
        }
        Ok(a)
    }
    /// A file got another name (`keep`: under both).
    fn renamed(&self, from: &str, to: &str, keep: bool) {
        if let Some(x) = self.seen.lock().unwrap().posix.as_mut() {
            let v = x.get(from);
            if !keep {
                x.files.remove(from);
            }
            x.files.insert(to.to_string(), v);
        }
        let hook = self.seen.lock().unwrap().after_rename.take_if(|_| !keep);
        if let Some(h) = hook {
            h();
        }
    }
    /// `Seen::cut_at`: the request gets no answer any more.
    async fn cut(&self, op: &str, path: &str) {
        if self.seen.lock().unwrap().cut_at.take_if(|(o, p)| *o == op && p == path).is_none() {
            return;
        }
        cut_all(&self.conns).await;
        std::future::pending::<()>().await;
    }
}

async fn cut_all(conns: &Mutex<Vec<russh::server::Handle>>) {
    let conns: Vec<_> = conns.lock().unwrap().drain(..).collect();
    for h in conns {
        let _ = h.disconnect(russh::Disconnect::ByApplication, "bye".into(), "en".into()).await;
    }
}

fn io_status(e: std::io::Error) -> StatusCode {
    match e.kind() {
        std::io::ErrorKind::NotFound => StatusCode::NoSuchFile,
        std::io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
        _ => StatusCode::Failure,
    }
}

impl russh_sftp::server::Handler for Fs {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn init(&mut self, _: u32, _: HashMap<String, String>) -> Result<Version, Self::Error> {
        let mut v = Version::new();
        if self.seen.lock().unwrap().openssh_ext {
            for e in ["posix-rename@openssh.com", "hardlink@openssh.com"] {
                v.extensions.insert(e.into(), "1".into());
            }
        }
        Ok(v)
    }

    async fn extended(&mut self, id: u32, request: String, data: Vec<u8>) -> Result<Packet, Self::Error> {
        // Two strings, each after its length.
        let cut = |b: &[u8]| -> (String, Vec<u8>) {
            let n = u32::from_be_bytes(b[..4].try_into().unwrap()) as usize;
            (norm(&String::from_utf8_lossy(&b[4..4 + n])), b[4 + n..].to_vec())
        };
        let (from, rest) = cut(&data);
        let (to, _) = cut(&rest);
        let (a, b) = (self.root.join(from.trim_start_matches('/')), self.root.join(to.trim_start_matches('/')));
        let link = match request.as_str() {
            "posix-rename@openssh.com" => false,
            "hardlink@openssh.com" => true,
            _ => return Err(StatusCode::OpUnsupported),
        };
        self.may_change_folder_of(&from)?;
        self.may_change_folder_of(&to)?;
        if link { std::fs::hard_link(a, b) } else { std::fs::rename(a, b) }.map_err(io_status)?;
        self.drop_link(&to);
        self.renamed(&from, &to, link);
        self.cut("rename", &to).await;
        Ok(Packet::Status(ok(id)))
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, Self::Error> {
        Ok(Name { id, files: vec![File::dummy(self.real(&path))] })
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, Self::Error> {
        self.cut("stat", &norm(&path.to_string())).await;
        let md = std::fs::metadata(self.local(&path)).map_err(io_status)?;
        Ok(Attrs { id, attrs: self.attrs(&path, &md)? })
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, Self::Error> {
        if self.seen.lock().unwrap().links.contains_key(&norm(&path.to_string())) {
            return Ok(Attrs { id, attrs: FileAttributes { size: Some(9), permissions: Some(0o120_777), ..Default::default() } });
        }
        let md = std::fs::symlink_metadata(self.local(&path)).map_err(io_status)?;
        Ok(Attrs { id, attrs: self.attrs(&path, &md)? })
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Result<Attrs, Self::Error> {
        let f = self.files.get(&String::from_utf8_lossy(handle.as_bytes()).to_string()).ok_or(StatusCode::Failure)?;
        Ok(Attrs { id, attrs: FileAttributes::from(&f.metadata().map_err(io_status)?) })
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, Self::Error> {
        let mut list = Vec::new();
        let hidden = {
            let mut s = self.seen.lock().unwrap();
            let p = norm(&path.to_string());
            if s.no_list.contains(&p) {
                return Err(StatusCode::PermissionDenied);
            }
            s.listed.push(p);
            s.posix.as_ref().is_some_and(|x| x.hidden)
        };
        for e in std::fs::read_dir(self.local(&path)).map_err(io_status)?.flatten() {
            let md = e.metadata().map_err(io_status)?;
            let mut a = FileAttributes::from(&md);
            if hidden && md.is_file() {
                a.permissions = None;
            }
            list.push(File::new(e.file_name().to_string_lossy().to_string(), a));
        }
        let h = self.handle('d');
        self.dirs.insert(h.clone(), Some(list));
        Ok(Handle { id, handle: h.into() })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, Self::Error> {
        let key = String::from_utf8_lossy(handle.as_bytes()).to_string();
        match self.dirs.get_mut(&key).and_then(Option::take) {
            Some(files) => Ok(Name { id, files }),
            None => Err(StatusCode::Eof),
        }
    }

    async fn open(&mut self, id: u32, filename: SftpString, flags: OpenFlags, attrs: FileAttributes) -> Result<Handle, Self::Error> {
        let p = self.local(&filename);
        let new = !p.exists();
        let name = self.real(&filename);
        if new && flags.contains(OpenFlags::CREATE) {
            self.may_change_folder_of(&name)?;
        }
        if let Some(x) = self.seen.lock().unwrap().posix.as_ref().filter(|_| !new) {
            if (flags.contains(OpenFlags::READ) && !x.may(&name, 4)) || (flags.contains(OpenFlags::WRITE) && !x.may(&name, 2)) {
                return Err(StatusCode::PermissionDenied);
            }
        }
        let f = std::fs::OpenOptions::new()
            .read(flags.contains(OpenFlags::READ))
            .write(flags.contains(OpenFlags::WRITE))
            .create(flags.contains(OpenFlags::CREATE))
            .truncate(flags.contains(OpenFlags::TRUNCATE))
            .create_new(flags.contains(OpenFlags::EXCLUDE))
            .open(p)
            .map_err(io_status)?;
        let h = self.handle('f');
        if let Some(x) = self.seen.lock().unwrap().posix.as_mut().filter(|_| new) {
            let asked = attrs.permissions.filter(|_| !x.open_ignores_mode).unwrap_or(0o666) & 0o7777 & !x.umask;
            let mode = x.new_mode.unwrap_or(asked);
            x.files.insert(name.clone(), (mode, x.uid, x.groups[0]));
        }
        self.names.insert(h.clone(), name.clone());
        self.paths.insert(h.clone(), name);
        self.files.insert(h.clone(), f);
        Ok(Handle { id, handle: h.into() })
    }

    async fn read(&mut self, id: u32, handle: SftpHandle, offset: u64, len: u32) -> Result<Data, Self::Error> {
        use std::io::{Read, Seek};
        let delay = self.seen.lock().unwrap().io_delay;
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let key = String::from_utf8_lossy(handle.as_bytes()).to_string();
        if let Some(p) = self.paths.remove(&key) {
            self.seen.lock().unwrap().first_reads.push((p, offset));
        }
        let f = self.files.get_mut(&String::from_utf8_lossy(handle.as_bytes()).to_string()).ok_or(StatusCode::Failure)?;
        f.seek(std::io::SeekFrom::Start(offset)).map_err(io_status)?;
        let mut buf = vec![0u8; len as usize];
        let n = f.read(&mut buf).map_err(io_status)?;
        if n == 0 {
            return Err(StatusCode::Eof);
        }
        buf.truncate(n);
        Ok(Data { id, data: buf })
    }

    async fn write(&mut self, id: u32, handle: SftpHandle, offset: u64, data: Vec<u8>) -> Result<Status, Self::Error> {
        use std::io::{Seek, Write};
        let delay = self.seen.lock().unwrap().io_delay;
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let key = String::from_utf8_lossy(handle.as_bytes()).to_string();
        let name = self.names.get(&key).cloned().unwrap_or_default();
        self.cut("write", &name).await;
        let hook = {
            let mut s = self.seen.lock().unwrap();
            if let (Some(x), Some(p)) = (s.posix.as_mut(), self.names.get(&key)) {
                let mode = x.get(p).0;
                x.written.push((p.clone(), mode));
            }
            s.on_write.take()
        };
        if let Some(h) = hook {
            h();
        }
        if let Some(n) = self.seen.lock().unwrap().refuse_writes.get_mut(&name).filter(|n| **n > 0) {
            *n -= 1;
            return Err(StatusCode::Failure);
        }
        let f = self.files.get_mut(&key).ok_or(StatusCode::Failure)?;
        f.seek(std::io::SeekFrom::Start(offset)).map_err(io_status)?;
        f.write_all(&data).map_err(io_status)?;
        let hook = self.seen.lock().unwrap().after_write.take_if(|(p, _)| *p == name);
        if let Some((_, h)) = hook {
            h();
        }
        Ok(ok(id))
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, Self::Error> {
        let key = String::from_utf8_lossy(handle.as_bytes()).to_string();
        self.files.remove(&key);
        self.paths.remove(&key);
        self.names.remove(&key);
        self.dirs.remove(&key);
        Ok(ok(id))
    }

    async fn mkdir(&mut self, id: u32, path: SftpString, _: FileAttributes) -> Result<Status, Self::Error> {
        std::fs::create_dir(self.local(&path)).map_err(io_status)?;
        Ok(ok(id))
    }

    async fn remove(&mut self, id: u32, path: SftpString) -> Result<Status, Self::Error> {
        if self.drop_link(&norm(&path.to_string())) {
            return Ok(ok(id));
        }
        if self.local(&path).exists() {
            self.may_change_folder_of(&norm(&path.to_string()))?;
        }
        std::fs::remove_file(self.local(&path)).map_err(io_status)?;
        if let Some(x) = self.seen.lock().unwrap().posix.as_mut() {
            x.files.remove(&norm(&path.to_string()));
        }
        Ok(ok(id))
    }

    async fn rmdir(&mut self, id: u32, path: SftpString) -> Result<Status, Self::Error> {
        std::fs::remove_dir(self.local(&path)).map_err(io_status)?;
        Ok(ok(id))
    }

    async fn setstat(&mut self, id: u32, path: SftpString, attrs: FileAttributes) -> Result<Status, Self::Error> {
        let (local, real) = (self.local(&path), self.real(&path));
        std::fs::symlink_metadata(&local).map_err(io_status)?;
        self.seen.lock().unwrap().setstat.push((norm(&path.to_string()), attrs.permissions, attrs.uid, attrs.gid));
        if let Some(x) = self.seen.lock().unwrap().posix.as_mut() {
            x.set(&real, &attrs)?;
        }
        // A size cuts the file; times are set (modes and owners are only recorded without `posix`).
        if let Some(size) = attrs.size {
            std::fs::OpenOptions::new().write(true).open(&local).and_then(|f| f.set_len(size)).map_err(io_status)?;
        }
        if let Some(m) = attrs.mtime {
            if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&local) {
                let _ = f.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(u64::from(m)));
            }
        }
        Ok(ok(id))
    }

    async fn rename(&mut self, id: u32, from: SftpString, to: SftpString) -> Result<Status, Self::Error> {
        self.may_change_folder_of(&norm(&from.to_string()))?;
        let at = |p: &SftpString| self.root.join(norm(&p.to_string()).trim_start_matches('/'));
        std::fs::rename(at(&from), at(&to)).map_err(io_status)?;
        self.renamed(&norm(&from.to_string()), &norm(&to.to_string()), false);
        self.cut("move", &norm(&from.to_string())).await;
        Ok(ok(id))
    }
}

/// A running fake server.
pub struct Fake {
    pub port: u16,
    pub seen: Arc<Mutex<Seen>>,
    conns: Arc<Mutex<Vec<russh::server::Handle>>>,
}

impl Fake {
    /// Cuts every connection the server has (a network failure as the client sees it).
    pub async fn drop_connections(&self) {
        cut_all(&self.conns).await;
    }
}

pub async fn start(root: &Path) -> Fake {
    start_opts(root, true).await
}

/// `forward`: whether the server opens direct-tcpip channels (a usable jump host).
pub async fn start_opts(root: &Path, forward: bool) -> Fake {
    start_with(root, Opts { forward, ..Opts::default() }).await
}

pub async fn start_with(root: &Path, opts: Opts) -> Fake {
    let config = Arc::new(russh::server::Config {
        server_id: opts.id.map_or_else(|| russh::server::Config::default().server_id, |id| russh::SshId::Standard(id.into())),
        keys: vec![PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()],
        auth_rejection_time: Duration::from_millis(10),
        auth_rejection_time_initial: Some(Duration::ZERO),
        ..Default::default()
    });
    let seen = Arc::new(Mutex::new(Seen::default()));
    let conns = Arc::new(Mutex::new(Vec::new()));
    let mut srv = Srv { root: root.to_path_buf(), seen: seen.clone(), conns: conns.clone(), opts };
    let socket = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = socket.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _ = srv.run_on_socket(config, &socket).await;
    });
    Fake { port, seen, conns }
}

pub async fn start_server(root: &Path) -> (u16, Arc<Mutex<Seen>>) {
    let f = start(root).await;
    (f.port, f.seen)
}

pub async fn start_server_opts(root: &Path, forward: bool) -> (u16, Arc<Mutex<Seen>>) {
    let f = start_opts(root, forward).await;
    (f.port, f.seen)
}

/// A client that trusts any host key (the tests' own server).
pub struct AnyKey;

impl russh::client::Handler for AnyKey {
    type Error = russh::Error;
    async fn check_server_key(&mut self, _: &russh::keys::PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

/// An SFTP session to the fake server as root (password `pw`), straight over russh.
pub async fn connect_sftp(port: u16) -> (russh::client::Handle<AnyKey>, Arc<russh_sftp::client::SftpSession>) {
    let cfg = Arc::new(russh::client::Config::default());
    let mut h = russh::client::connect(cfg, ("127.0.0.1", port), AnyKey).await.unwrap();
    assert!(h.authenticate_password("root", "pw").await.unwrap().success());
    let ch = h.channel_open_session().await.unwrap();
    ch.request_subsystem(true, "sftp").await.unwrap();
    let cfg = russh_sftp::client::Config { request_timeout_secs: 5, ..Default::default() };
    let s = russh_sftp::client::SftpSession::new_with_config(ch.into_stream(), cfg).await.unwrap();
    (h, Arc::new(s))
}
