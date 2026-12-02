//! The "who's there?" on the local network: a relay answers, the tray finds it.
use std::time::{Duration, Instant};

async fn responder() -> std::net::SocketAddr {
    let sock = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = sock.local_addr().unwrap();
    tokio::spawn(relay::net::answer_discovery(sock));
    addr
}

fn find(target: std::net::SocketAddr) -> Vec<String> { local::discover::discover(target, Duration::from_millis(800)) }

#[tokio::test(flavor = "multi_thread")]
async fn a_relay_answers_who_is_there() {
    let a = responder().await;
    let found = tokio::task::spawn_blocking(move || find(a)).await.unwrap();
    assert_eq!(found, vec!["http://127.0.0.1:8787".to_string()]);
}

#[tokio::test(flavor = "multi_thread")]
async fn silence_is_an_empty_list_in_time() {
    // a port nobody answers on
    let quiet = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let target = quiet.local_addr().unwrap();
    let t0 = Instant::now();
    let found = tokio::task::spawn_blocking(move || find(target)).await.unwrap();
    assert!(found.is_empty() && t0.elapsed() < Duration::from_secs(1), "{found:?} in {:?}", t0.elapsed());
}

#[tokio::test(flavor = "multi_thread")]
async fn noise_gets_no_answer() {
    let a = responder().await;
    let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    s.set_read_timeout(Some(Duration::from_millis(400))).unwrap();
    s.send_to(b"oi", a).unwrap();
    let mut buf = [0u8; 32];
    assert!(s.recv_from(&mut buf).is_err(), "no answer to noise");
}

#[test]
fn two_answers_from_two_relays_are_both_kept() {
    let from = |ip: &str| -> std::net::SocketAddr { format!("{ip}:8787").parse().unwrap() };
    let got = local::discover::collect([(b"HANDOFF 1".as_slice(), from("192.168.0.2")), (b"HANDOFF 1", from("192.168.0.9")), (b"HANDOFF 1", from("192.168.0.2")), (b"lixo", from("192.168.0.5"))]);
    assert_eq!(got, ["http://192.168.0.2:8787", "http://192.168.0.9:8787"]);
}
