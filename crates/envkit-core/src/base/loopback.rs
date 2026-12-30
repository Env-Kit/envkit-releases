//! Asks whether something listens on a port of this computer, by connecting to it.
//!
//! A connection needs a port of its own to come from, and the system can pick the very port that is
//! asked when nothing listens there: the connection then reaches itself (TCP's simultaneous open)
//! and looks like an answer. Linux does that for the even ports of 32768-60999, about once in
//! 14,000 tries, and a start asks ten times a second for minutes. Here it counts as refused.

use std::io;
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

/// A connection to what listens on `addr`, a loopback address, within `limit`.
pub fn connect(addr: SocketAddr, limit: Duration) -> io::Result<TcpStream> {
    let stream = TcpStream::connect_timeout(&addr, limit)?;
    if reached_itself(stream.local_addr(), stream.peer_addr()) {
        // Without the wait after a close, which would keep the port from the server to come.
        let _ = socket2::SockRef::from(&stream).set_linger(Some(Duration::ZERO));
        return Err(nothing_listens(addr));
    }
    Ok(stream)
}

/// [`connect`] for async code.
pub async fn connect_async(addr: SocketAddr, limit: Duration) -> io::Result<tokio::net::TcpStream> {
    let stream = tokio::time::timeout(limit, tokio::net::TcpStream::connect(addr)).await.map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
    not_itself(stream)
}

/// `stream`, or a refusal when it reached itself: for a caller that connects by name.
pub fn not_itself(stream: tokio::net::TcpStream) -> io::Result<tokio::net::TcpStream> {
    match (stream.local_addr(), stream.peer_addr()) {
        (Ok(local), Ok(peer)) if local == peer => {
            let _ = stream.set_zero_linger();
            Err(nothing_listens(peer))
        }
        // Also when the other side is gone already and has no address left: something answered.
        _ => Ok(stream),
    }
}

fn reached_itself(local: io::Result<SocketAddr>, peer: io::Result<SocketAddr>) -> bool {
    matches!((local, peer), (Ok(l), Ok(p)) if l == p)
}

fn nothing_listens(addr: SocketAddr) -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionRefused, format!("nothing listens on {addr}"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_secs(2);

    /// (macOS refuses to connect a socket to its own address.)
    #[cfg(not(target_os = "macos"))]
    #[tokio::test]
    async fn a_connection_that_reached_itself_is_told_from_an_answer() {
        // Bound to the port it connects to, which the system otherwise only does by chance.
        let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
        socket.bind(&SocketAddr::from(([127, 0, 0, 1], 0)).into()).unwrap();
        let own = socket.local_addr().unwrap();
        socket.connect_timeout(&own, LIMIT).unwrap();
        let stream = TcpStream::from(socket);
        assert!(reached_itself(stream.local_addr(), stream.peer_addr()));
        stream.set_nonblocking(true).unwrap();
        let refused = not_itself(tokio::net::TcpStream::from_std(stream).unwrap()).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::ConnectionRefused);

        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = connect(server.local_addr().unwrap(), LIMIT).unwrap();
        assert!(!reached_itself(stream.local_addr(), stream.peer_addr()));
    }

    #[tokio::test]
    async fn a_listener_answers_and_a_closed_port_does_not() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap();
        assert!(connect(addr, LIMIT).is_ok() && connect_async(addr, LIMIT).await.is_ok());
        drop(server);
        assert!(connect(addr, LIMIT).is_err() && connect_async(addr, LIMIT).await.is_err());
    }

    /// Asks a port nothing listens on until the system would have picked it for the connection.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_closed_port_never_answers_however_often_it_is_asked() {
        let free = |p: &u16| std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok();
        let addr = SocketAddr::from(([127, 0, 0, 1], (50000..55000).step_by(2).find(free).unwrap()));
        for n in 0..60_000 {
            assert!(connect(addr, LIMIT).is_err(), "answered at try {n}");
        }
    }
}
