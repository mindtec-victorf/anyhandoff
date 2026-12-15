use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Event {
    pub tipo: &'static str,
    pub email: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub par: Option<String>,
    pub bytes: u64,
    pub em: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ip: Option<String>,
}

pub const MAX_WAITING: usize = 10_000;

/// An event of kind `tipo` (`entrada`, `saida`, `pedido`, `aceite`, `encerrada`, `mensagem` or `pacote`) about `email`
/// and, for the kinds between two people, `par`, with `bytes` of sealed content, at `now_ms` written as RFC 3339 UTC.
/// Events carry who, with whom, when and how much, never content.
pub fn event(tipo: &'static str, email: &str, par: Option<&str>, bytes: usize, now_ms: u64) -> Event {
    let em = chrono::DateTime::from_timestamp_millis(now_ms as i64)
        .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_default();
    Event { tipo, email: email.into(), par: par.map(str::to_string), bytes: bytes as u64, em, ip: None }
}

/// Sends `events` to the Cloud as one `POST` of `{"eventos": [...]}` to `url`, an `http://host[:port]/path` address on
/// the relay's own network, with `token` as `Authorization: Bearer`. Succeeds only on a 2xx answer within 10 seconds.
pub async fn post(url: &str, token: Option<&str>, events: &[Event]) -> anyhow::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let rest = url.strip_prefix("http://").ok_or_else(|| anyhow::anyhow!("HANDOFF_CLOUD_EVENTS precisa começar com http://"))?;
    let (host, path) = rest.split_once('/').map_or((rest, "/".to_string()), |(h, p)| (h, format!("/{p}")));
    let addr = if host.contains(':') { host.to_string() } else { format!("{host}:80") };
    let body = serde_json::to_vec(&serde_json::json!({ "eventos": events }))?;
    let auth = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nAccept: application/json\r\n{auth}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let answer = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let mut sock = tokio::net::TcpStream::connect(&addr).await?;
        sock.write_all(head.as_bytes()).await?;
        sock.write_all(&body).await?;
        let mut first = vec![0u8; 16];
        let n = sock.read(&mut first).await?;
        anyhow::Ok(String::from_utf8_lossy(&first[..n]).into_owned())
    })
    .await??;
    let status = answer.split_whitespace().nth(1).unwrap_or_default();
    anyhow::ensure!(status.starts_with('2'), "o Cloud respondeu {status}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use proto::msg::{ClientMsg, Kind};
    use proto::seal::Sealed;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::{Event, MAX_WAITING, event, post};
    use crate::hub::{Out, SessionId};
    use crate::hub::testkit::{hub, join};

    fn kinds(events: &[Event]) -> Vec<(&str, &str, Option<&str>, u64)> {
        events.iter().map(|e| (e.tipo, e.email.as_str(), e.par.as_deref(), e.bytes)).collect()
    }

    #[test]
    fn an_event_has_rfc3339_time_and_no_par_when_alone() {
        let e = event("entrada", "v@m.com", None, 0, 1_765_000_000_123);
        assert_eq!(e.em, "2025-12-06T05:46:40.123Z");
        assert_eq!(serde_json::to_value(&e).unwrap(), serde_json::json!({ "tipo": "entrada", "email": "v@m.com", "bytes": 0, "em": "2025-12-06T05:46:40.123Z" }));
    }

    #[test]
    fn a_whole_pairing_leaves_its_trail() {
        let mut h = hub();
        join(&mut h, 1, "v@m.com", 0);
        join(&mut h, 2, "c@m.com", 0);
        let send = |pkg: &str, kind| ClientMsg::Send { pkg: pkg.into(), to: "c@m.com".into(), kind, from_chat: "Docs".into(), summary: Sealed("s".into()), body: Sealed("corpo".into()) };
        h.handle(1, SessionId(1), send("p1", Kind::Pairing));
        h.handle(2, SessionId(2), ClientMsg::Accept { pkg: "p1".into(), chat: "Telas".into() });
        let conn = h.store.conns_of("v@m.com")[0].id.clone();
        h.handle(3, SessionId(1), ClientMsg::Peer { conn: conn.clone(), text: Sealed("olá".into()), files: None });
        h.handle(4, SessionId(1), send("p2", Kind::Loose));
        h.handle(5, SessionId(2), ClientMsg::End { conn });
        h.disconnect(6, SessionId(1));
        let events = h.drain_events();
        assert_eq!(kinds(&events), vec![
            ("entrada", "v@m.com", None, 0),
            ("entrada", "c@m.com", None, 0),
            ("pedido", "v@m.com", Some("c@m.com"), 0),
            ("aceite", "c@m.com", Some("v@m.com"), 0),
            ("mensagem", "v@m.com", Some("c@m.com"), 4),
            ("pacote", "v@m.com", Some("c@m.com"), 6),
            ("encerrada", "c@m.com", Some("v@m.com"), 0),
            ("saida", "v@m.com", None, 0),
        ]);
        assert!(h.drain_events().is_empty());
    }

    #[test]
    fn a_refused_pairing_closes_what_it_opened() {
        let mut h = hub();
        join(&mut h, 1, "v@m.com", 0);
        join(&mut h, 2, "c@m.com", 0);
        h.drain_events();
        h.handle(1, SessionId(1), ClientMsg::Send { pkg: "p1".into(), to: "c@m.com".into(), kind: Kind::Pairing, from_chat: "Docs".into(), summary: Sealed("s".into()), body: Sealed("b".into()) });
        h.handle(2, SessionId(2), ClientMsg::Busy { pkg: "p1".into() });
        assert_eq!(kinds(&h.drain_events()), vec![("pedido", "v@m.com", Some("c@m.com"), 0), ("encerrada", "v@m.com", Some("c@m.com"), 0)]);
    }

    #[test]
    fn a_returned_batch_goes_first_and_the_queue_stays_capped() {
        let mut h = hub();
        join(&mut h, 1, "v@m.com", 0);
        let batch = h.drain_events();
        join(&mut h, 2, "c@m.com", 0);
        h.requeue_events(batch);
        assert_eq!(kinds(&h.drain_events()).iter().map(|k| k.1).collect::<Vec<_>>(), vec!["v@m.com", "c@m.com"]);
        for i in 0..MAX_WAITING + 5 { h.emit("entrada", &format!("{i}@m.com"), None, 0); }
        let all = h.drain_events();
        assert_eq!((all.len(), all[0].email.as_str()), (MAX_WAITING, "5@m.com"));
    }

    #[test]
    fn the_entrada_carries_the_address_once() {
        let mut h = hub();
        h.connect(0, SessionId(1), "v@m.com");
        h.set_ip(SessionId(1), "200.1.2.3".into());
        h.handle(0, SessionId(1), ClientMsg::Hello { pubkey: proto::seal::KeyPair::generate().public_b64(), status: proto::msg::Status::Available });
        h.disconnect(1, SessionId(1));
        let ips: Vec<Option<String>> = h.drain_events().into_iter().map(|e| e.ip).collect();
        assert_eq!(ips, vec![Some("200.1.2.3".to_string()), None]);
    }

    #[test]
    fn the_admin_ends_a_pair_and_cancels_a_request() {
        use proto::msg::{FailReason, PairState, ServerMsg};
        let mut h = hub();
        join(&mut h, 1, "v@m.com", 0);
        join(&mut h, 2, "c@m.com", 0);
        join(&mut h, 3, "x@m.com", 0);
        let ask = |to: &str, pkg: &str| ClientMsg::Send { pkg: pkg.into(), to: to.into(), kind: Kind::Pairing, from_chat: "Docs".into(), summary: Sealed("s".into()), body: Sealed("b".into()) };
        h.handle(1, SessionId(1), ask("c@m.com", "p1"));
        h.handle(2, SessionId(2), ClientMsg::Accept { pkg: "p1".into(), chat: "Telas".into() });
        h.handle(3, SessionId(3), ask("v@m.com", "p2"));
        h.drain_events();
        let conn = h.store.conns_of("v@m.com")[0].id.clone();
        let out = h.end_pair(4, "c@m.com", "v@m.com").unwrap();
        assert_eq!(out, vec![Out::To(SessionId(1), ServerMsg::Ended { conn: conn.clone() }), Out::To(SessionId(2), ServerMsg::Ended { conn })]);
        assert!(h.store.conns_of("v@m.com").is_empty());
        let cancelled = ServerMsg::Pairing { pkg: "p2".into(), state: PairState::Failed { reason: FailReason::Cancelled, in_mailbox: false } };
        assert_eq!(h.end_pair(5, "v@m.com", "x@m.com").unwrap(), vec![Out::To(SessionId(3), cancelled.clone()), Out::To(SessionId(1), cancelled)]);
        assert!(h.store.mailbox("v@m.com").is_empty());
        assert_eq!(h.end_pair(6, "v@m.com", "x@m.com"), None);
        assert_eq!(kinds(&h.drain_events()), vec![("encerrada", "v@m.com", Some("c@m.com"), 0), ("encerrada", "x@m.com", Some("v@m.com"), 0)]);
    }

    #[test]
    fn a_kicked_member_leaves() {
        use proto::msg::ServerMsg;
        let mut h = hub();
        join(&mut h, 1, "v@m.com", 0);
        assert_eq!(h.kick(1, "v@m.com"), vec![Out::To(SessionId(1), ServerMsg::Kicked), Out::Close(SessionId(1))]);
        assert!(h.online().is_empty() && h.kick(2, "v@m.com").is_empty());
        assert_eq!(kinds(&h.drain_events()).last(), Some(&("saida", "v@m.com", None, 0)));
    }

    async fn cloud(status: &'static str) -> (String, tokio::task::JoinHandle<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/eventos", listener.local_addr().unwrap());
        let got = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let mut seen = String::new();
            while !seen.contains("\"eventos\"") || !seen.ends_with('}') {
                let n = sock.read(&mut buf).await.unwrap();
                if n == 0 { break }
                seen.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            sock.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n").as_bytes()).await.unwrap();
            seen
        });
        (url, got)
    }

    #[tokio::test]
    async fn post_sends_the_batch_with_the_token() {
        let (url, got) = cloud("202 Accepted").await;
        post(&url, Some("t0k"), &[event("entrada", "v@m.com", None, 0, 0)]).await.unwrap();
        let req = got.await.unwrap();
        assert!(req.starts_with("POST /api/eventos HTTP/1.1\r\n"), "{req}");
        assert!(req.contains("Authorization: Bearer t0k\r\n"), "{req}");
        let body: serde_json::Value = serde_json::from_str(req.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body, serde_json::json!({ "eventos": [{ "tipo": "entrada", "email": "v@m.com", "bytes": 0, "em": "1970-01-01T00:00:00.000Z" }] }));
    }

    #[tokio::test]
    async fn post_fails_when_the_cloud_refuses() {
        let (url, got) = cloud("401 Unauthorized").await;
        assert!(post(&url, Some("errado"), &[event("entrada", "v@m.com", None, 0, 0)]).await.is_err());
        got.await.unwrap();
        assert!(post("https://cloud.example/api/eventos", None, &[]).await.is_err());
    }
}
