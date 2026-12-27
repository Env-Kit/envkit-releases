//! Mailpit's event socket, ws://127.0.0.1:<ui>/api/events, as Electron's mailpit-notify.ts reads
//! it: one event per message (`new`), and `stats` (unread, total) whenever they change. Mailpit
//! pushes them, so a mail that comes and goes between two looks is still reported (a poll of
//! the API missed it).
//!
//! A minimal WebSocket client (RFC 6455) for this one local socket: the upgrade, unmasked server
//! frames (text, continuation, ping, close) and masked client frames (pong, close). No TLS and
//! no extensions: Mailpit's UI port on loopback offers neither here.

use std::io;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

/// The RFC 6455 GUID the server appends to the key for Sec-WebSocket-Accept.
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
/// A text message larger than this is not one of Mailpit's events: the connection is dropped.
const MAX_MESSAGE: usize = 4 << 20;

/// Electron's onmessage: a Mailpit event as (`new` | `stats`, payload), or None for any other
/// event (`truncate`, `delete`, `update`, …) and anything that is not one.
/// `new` = { id, from, subject, notify } (from: the sender's name, else address, else "Mailpit";
/// subject: "(no subject)" when empty); `stats` = { unread, total }.
pub fn event_of(text: &str, notify: impl FnOnce() -> bool) -> Option<(&'static str, Value)> {
    let ev: Value = serde_json::from_str(text).ok()?;
    let data = &ev["Data"];
    match ev["Type"].as_str()? {
        "stats" => {
            let unread = data["Unread"].as_u64()?;
            Some(("stats", json!({ "unread": unread, "total": data["Total"].as_u64().unwrap_or(0) })))
        }
        "new" => {
            let id = data["ID"].as_str().filter(|s| !s.is_empty())?;
            let from = [&data["From"]["Name"], &data["From"]["Address"]].into_iter().filter_map(Value::as_str).find(|s| !s.is_empty()).unwrap_or("Mailpit");
            let subject = data["Subject"].as_str().filter(|s| !s.is_empty()).unwrap_or("(no subject)");
            Some(("new", json!({ "id": id, "from": from, "subject": subject, "notify": notify() })))
        }
        _ => None,
    }
}

/// Some bytes that differ per call (the handshake key and the frame masks only need to be
/// unpredictable enough for a proxy cache; there is none on loopback).
fn noise(n: usize) -> Vec<u8> {
    let mut out = vec![0u8; n];
    if ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut out).is_err() {
        let t = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0) ^ u128::from(std::process::id());
        for (i, b) in out.iter_mut().enumerate() {
            *b = (t >> ((i % 16) * 8)) as u8;
        }
    }
    out
}

/// The Sec-WebSocket-Accept a server must answer `key` with.
fn accept_for(key: &str) -> String {
    let d = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, format!("{key}{WS_GUID}").as_bytes());
    crate::databases::db_users::b64(d.as_ref())
}

/// One client frame (always masked, as RFC 6455 requires of a client).
fn client_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut f = vec![0x80 | opcode];
    match payload.len() {
        n if n < 126 => f.push(0x80 | n as u8),
        n if n <= 0xffff => {
            f.push(0x80 | 126);
            f.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            f.push(0x80 | 127);
            f.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    let mask = noise(4);
    f.extend_from_slice(&mask);
    f.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    f
}

/// One server frame: (fin, opcode, payload, bytes it took in the buffer).
type Frame = (bool, u8, Vec<u8>, usize);

/// A whole server frame at the start of `buf`; None while it is still partial.
fn parse_frame(buf: &[u8]) -> io::Result<Option<Frame>> {
    if buf.len() < 2 {
        return Ok(None);
    }
    let (fin, opcode, masked) = (buf[0] & 0x80 != 0, buf[0] & 0x0f, buf[1] & 0x80 != 0);
    let (len, mut at) = match buf[1] & 0x7f {
        126 if buf.len() >= 4 => (u64::from(u16::from_be_bytes([buf[2], buf[3]])), 4),
        127 if buf.len() >= 10 => (u64::from_be_bytes([buf[2], buf[3], buf[4], buf[5], buf[6], buf[7], buf[8], buf[9]]), 10),
        126 | 127 => return Ok(None),
        n => (u64::from(n), 2),
    };
    if len > MAX_MESSAGE as u64 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "websocket frame too large"));
    }
    let mask = if masked {
        if buf.len() < at + 4 {
            return Ok(None);
        }
        at += 4;
        Some([buf[at - 4], buf[at - 3], buf[at - 2], buf[at - 1]])
    } else {
        None
    };
    let end = at + len as usize;
    if buf.len() < end {
        return Ok(None);
    }
    let mut payload = buf[at..end].to_vec();
    if let Some(m) = mask {
        payload.iter_mut().enumerate().for_each(|(i, b)| *b ^= m[i % 4]);
    }
    Ok(Some((fin, opcode, payload, end)))
}

/// An open event socket.
pub struct Socket {
    stream: TcpStream,
    buf: Vec<u8>,
    message: Vec<u8>,
}

impl Socket {
    /// Connect and upgrade (Electron: `new WebSocket(ws://127.0.0.1:<port>/api/events)`).
    pub async fn connect(port: u16) -> io::Result<Self> {
        let stream = TcpStream::connect(("127.0.0.1", port)).await?;
        let key = crate::databases::db_users::b64(&noise(16));
        let req = format!(
            "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        let mut reader = BufReader::new(stream);
        reader.get_mut().write_all(req.as_bytes()).await?;
        let mut status = String::new();
        reader.read_line(&mut status).await?;
        if !status.split_whitespace().nth(1).is_some_and(|c| c == "101") {
            return Err(io::Error::new(io::ErrorKind::ConnectionRefused, format!("no websocket upgrade: {}", status.trim())));
        }
        let mut accepted = false;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).await? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                accepted |= name.trim().eq_ignore_ascii_case("sec-websocket-accept") && value.trim() == accept_for(&key);
            }
        }
        if !accepted {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "wrong Sec-WebSocket-Accept"));
        }
        // Frames the server sent right behind the handshake are already in the reader's buffer.
        let buf = reader.buffer().to_vec();
        Ok(Self { stream: reader.into_inner(), buf, message: vec![] })
    }

    /// The next text message; None once the server closed the socket. Pings are answered.
    /// Cancel-safe between reads (a timeout around it loses nothing): a partial frame stays
    /// in the buffer for the next call.
    pub async fn next_text(&mut self) -> io::Result<Option<String>> {
        loop {
            while let Some((fin, opcode, payload, used)) = parse_frame(&self.buf)? {
                self.buf.drain(..used);
                match opcode {
                    0x0..=0x2 => {
                        if opcode != 0x0 {
                            self.message.clear();
                        }
                        self.message.extend_from_slice(&payload);
                        if self.message.len() > MAX_MESSAGE {
                            return Err(io::Error::new(io::ErrorKind::InvalidData, "websocket message too large"));
                        }
                        if fin {
                            let text = String::from_utf8_lossy(&std::mem::take(&mut self.message)).into_owned();
                            return Ok(Some(text));
                        }
                    }
                    0x8 => {
                        let _ = self.stream.write_all(&client_frame(0x8, &payload[..payload.len().min(2)])).await;
                        return Ok(None);
                    }
                    0x9 => self.stream.write_all(&client_frame(0xA, &payload)).await?,
                    _ => {}
                }
            }
            let mut chunk = [0u8; 8192];
            let n = self.stream.read(&mut chunk).await?;
            if n == 0 {
                return Ok(None);
            }
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mailpit_events_as_electron_reads_them() {
        let new = r#"{"Type":"new","Data":{"ID":"Buw4","From":{"Name":"Shop","Address":"shop@x.test"},"Subject":"Blink","Snippet":"hi"}}"#;
        assert_eq!(event_of(new, || false), Some(("new", json!({ "id": "Buw4", "from": "Shop", "subject": "Blink", "notify": false }))));
        let bare = r#"{"Type":"new","Data":{"ID":"x","From":{"Name":"","Address":""},"Subject":""}}"#;
        assert_eq!(event_of(bare, || true), Some(("new", json!({ "id": "x", "from": "Mailpit", "subject": "(no subject)", "notify": true }))));
        let addr = r#"{"Type":"new","Data":{"ID":"y","From":null,"Subject":"s"}}"#;
        assert_eq!(event_of(addr, || true).map(|(_, v)| v["from"].clone()), Some(json!("Mailpit")));
        assert_eq!(event_of(r#"{"Type":"stats","Data":{"Total":3,"Unread":1,"Version":"v1.21.8"}}"#, || true), Some(("stats", json!({ "unread": 1, "total": 3 }))));
        for other in [r#"{"Type":"truncate","Data":null}"#, r#"{"Type":"new","Data":{}}"#, r#"{"Type":"stats","Data":{}}"#, "not json"] {
            assert_eq!(event_of(other, || true), None, "{other}");
        }
    }

    #[test]
    fn frames_and_the_handshake_key() {
        // RFC 6455's own example.
        assert_eq!(accept_for("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
        // Server frames: short, 16-bit length, partial.
        assert_eq!(parse_frame(&[0x81, 2, b'h', b'i']).unwrap(), Some((true, 1, b"hi".to_vec(), 4)));
        let mut long = vec![0x01, 126, 0x01, 0x00];
        long.extend(vec![b'a'; 256]);
        assert_eq!(parse_frame(&long).unwrap().map(|f| (f.0, f.1, f.2.len(), f.3)), Some((false, 1, 256, 260)));
        assert_eq!(parse_frame(&long[..100]).unwrap(), None);
        assert_eq!(parse_frame(&[0x81]).unwrap(), None);
        // A client frame is masked and unmasks back to the payload.
        let f = client_frame(0xA, b"ping-data");
        assert_eq!((f[0], f[1]), (0x8A, 0x80 | 9));
        assert_eq!(parse_frame(&f).unwrap().map(|x| x.2), Some(b"ping-data".to_vec()));
    }

    #[tokio::test]
    async fn a_socket_reads_split_frames_answers_pings_and_ends_on_close() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (s, _) = listener.accept().await.unwrap();
            let mut r = BufReader::new(s);
            let mut key = String::new();
            loop {
                let mut line = String::new();
                r.read_line(&mut line).await.unwrap();
                if let Some(k) = line.strip_prefix("Sec-WebSocket-Key: ") {
                    key = k.trim().to_string();
                }
                if line == "\r\n" {
                    break;
                }
            }
            let mut s = r.into_inner();
            let hello = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n", accept_for(&key));
            // The handshake and the first frame in one write; the second message split in two
            // frames and two writes; a ping; then close.
            let mut first = hello.into_bytes();
            first.extend_from_slice(&[0x81, 3, b'o', b'n', b'e']);
            s.write_all(&first).await.unwrap();
            s.write_all(&[0x01, 2, b't', b'w']).await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            s.write_all(&[0x80, 1, b'o', 0x89, 1, b'p']).await.unwrap();
            let mut pong = [0u8; 7];
            s.read_exact(&mut pong).await.unwrap();
            s.write_all(&[0x88, 0]).await.unwrap();
            pong
        });
        let mut sock = Socket::connect(port).await.unwrap();
        assert_eq!(sock.next_text().await.unwrap().as_deref(), Some("one"));
        assert_eq!(sock.next_text().await.unwrap().as_deref(), Some("two"));
        assert_eq!(sock.next_text().await.unwrap(), None);
        let pong = server.await.unwrap();
        assert_eq!(parse_frame(&pong).unwrap().map(|f| (f.1, f.2)), Some((0xA, b"p".to_vec())));
    }
}
