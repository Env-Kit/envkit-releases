//! Is a PostgreSQL server ready, judged by the protocol rather than "something is listening"
//! (the Electron app's postgres-probe.ts). A server that accepts TCP can still answer 57P03 "the
//! database system is starting up" for a while (recovery after a restart), and a listening socket
//! alone can be a dead postmaster's orphan on Windows. Only a backend answers a StartupMessage.

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    /// An authentication request, or an error from a running server (bad user, pg_hba).
    Ready,
    /// 57P03: alive, not accepting connections yet.
    Starting,
    /// Nothing listening, nothing PostgreSQL answered, or no answer in time.
    NotReady,
}

/// StartupMessage, protocol 3.0, user=postgres database=postgres.
pub fn startup_message() -> Vec<u8> {
    let mut body = vec![0x00, 0x03, 0x00, 0x00];
    body.extend_from_slice(b"user\0postgres\0database\0postgres\0application_name\0envkit-probe\0\0");
    let mut out = ((body.len() + 4) as u32).to_be_bytes().to_vec();
    out.extend(body);
    out
}

/// The verdict on the server's first reply; None while too short to decide.
pub fn classify(buf: &[u8]) -> Option<Readiness> {
    let &kind = buf.first()?;
    if kind != b'R' && kind != b'E' {
        return Some(Readiness::NotReady);
    }
    let len = u32::from_be_bytes(buf.get(1..5)?.try_into().ok()?) as usize;
    if !(4..=64 * 1024).contains(&len) {
        return Some(Readiness::NotReady);
    }
    if kind == b'R' {
        return Some(Readiness::Ready);
    }
    let fields = buf.get(5..1 + len)?;
    let mut i = 0;
    while i < fields.len() && fields[i] != 0 {
        let end = i + 1 + fields[i + 1..].iter().position(|b| *b == 0)?;
        if fields[i] == b'C' {
            return Some(if &fields[i + 1..end] == b"57P03" { Readiness::Starting } else { Readiness::Ready });
        }
        i = end + 1;
    }
    Some(Readiness::Ready)
}

/// One probe of 127.0.0.1:`port`.
pub async fn probe(port: u16, wait: Duration) -> Readiness {
    let attempt = async {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.ok()?;
        s.write_all(&startup_message()).await.ok()?;
        let mut buf = vec![];
        let mut chunk = [0u8; 512];
        loop {
            let n = s.read(&mut chunk).await.ok()?;
            if n == 0 {
                return Some(Readiness::NotReady);
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(v) = classify(&buf) {
                if v == Readiness::Ready {
                    // A polite Terminate, so the server doesn't log "unexpected EOF".
                    let _ = s.write_all(&[b'X', 0, 0, 0, 4]).await;
                }
                return Some(v);
            }
        }
    };
    tokio::time::timeout(wait, attempt).await.ok().flatten().unwrap_or(Readiness::NotReady)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(code: &str) -> Vec<u8> {
        let mut fields = b"SFATAL\0".to_vec();
        fields.extend(format!("C{code}\0Mthe database system is starting up\0\0").bytes());
        let mut out = vec![b'E'];
        out.extend(((fields.len() + 4) as u32).to_be_bytes());
        out.extend(fields);
        out
    }

    #[test]
    fn classifies_like_the_electron_probe() {
        assert_eq!(classify(&[b'R', 0, 0, 0, 8, 0, 0, 0, 0]), Some(Readiness::Ready));
        assert_eq!(classify(&error("57P03")), Some(Readiness::Starting));
        assert_eq!(classify(&error("28000")), Some(Readiness::Ready), "a running server's refusal");
        assert_eq!(classify(b"HTTP/1.1"), Some(Readiness::NotReady));
        assert_eq!(classify(&error("57P03")[..7]), None, "wait for the rest");
        assert_eq!(classify(&[]), None);
        let m = startup_message();
        assert_eq!(u32::from_be_bytes(m[..4].try_into().unwrap()) as usize, m.len());
    }
}
