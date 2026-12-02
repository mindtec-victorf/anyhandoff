//! The tray's side of finding a relay: ask the whole local network, keep who answered.
use std::net::{SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use proto::discovery::{ANSWER, ASK, PORT};

/// Everyone on this network segment.
pub const BROADCAST: &str = "255.255.255.255:8787";

/// The relays among `answers` (datagram, sender), as addresses, first answer first, each once.
pub fn collect<'a>(answers: impl IntoIterator<Item = (&'a [u8], SocketAddr)>) -> Vec<String> {
    let mut found: Vec<String> = vec![];
    for (data, from) in answers {
        let url = format!("http://{}:{PORT}", from.ip());
        if data == ANSWER && !found.contains(&url) { found.push(url) }
    }
    found
}

/// Asks `target` (usually `BROADCAST`) and listens for `wait`; silence is an empty list, in time.
pub fn discover(target: SocketAddr, wait: Duration) -> Vec<String> {
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else { return vec![] };
    let _ = sock.set_broadcast(true);
    if sock.send_to(ASK, target).is_err() { return vec![] }
    let end = Instant::now() + wait;
    let mut answers: Vec<(Vec<u8>, SocketAddr)> = vec![];
    let mut buf = [0u8; 64];
    while let Some(left) = end.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) {
        let _ = sock.set_read_timeout(Some(left));
        match sock.recv_from(&mut buf) {
            Ok((n, from)) => answers.push((buf[..n].to_vec(), from)),
            Err(_) => break,
        }
    }
    collect(answers.iter().map(|(d, f)| (d.as_slice(), *f)))
}
