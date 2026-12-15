//! Asking for a pairing, loose sends, and telling the asking chat how it ended.
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use local::{FileBlob, LocalEvent, PackageBody};
use proto::msg::{ClientMsg, FailReason, Kind, PairState, Status};
use proto::seal::seal;
use proto::timing::{MAX_FILE_BYTES, MAX_SEALED_BYTES};

use super::{Action, Gate, Outgoing};

fn reason_pt(r: FailReason) -> &'static str {
    match r {
        FailReason::Offline => "está offline",
        FailReason::Busy => "está ocupado",
        FailReason::Dnd => "está em não perturbe — ficou na caixa postal",
        FailReason::NotShown => "o pedido não chegou à tela dele",
        FailReason::NoAnswer => "não respondeu em 2 min",
        FailReason::Limit => "limite de 5 conexões atingido",
        FailReason::Cancelled => "o admin cancelou o pedido",
    }
}

impl Gate {
    pub(crate) fn set_dnd(&mut self, on: bool) -> Vec<Action> {
        self.dnd = on;
        vec![Action::Relay(ClientMsg::SetStatus { status: if on { Status::Dnd } else { Status::Available } }), Action::Ui(self.state_event())]
    }

    /// Reads `files` as blobs, judging the size from metadata before reading anything. Refuses a missing file
    /// (`file_not_found:<path>`), more than `MAX_FILE_BYTES` of files, or a package over the sealed size limit
    /// once base64'd twice with `extra` bytes of text (`too_large`).
    pub(crate) fn read_files(files: &[String], extra: usize) -> Result<Vec<FileBlob>, Vec<Action>> {
        let fail = |code: String| vec![Action::Ui(LocalEvent::Error { code })];
        let mut raw = 0usize;
        for f in files {
            match std::fs::metadata(f) { Ok(m) => raw += m.len() as usize, Err(_) => return Err(fail(format!("file_not_found:{f}"))) }
        }
        if raw > MAX_FILE_BYTES || (raw + raw / 3 + extra + 4096) * 4 / 3 > MAX_SEALED_BYTES { return Err(fail("too_large".into())); }
        let mut blobs = vec![];
        for f in files {
            let Ok(data) = std::fs::read(f) else { return Err(fail(format!("file_not_found:{f}"))) };
            let name = std::path::Path::new(f).file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
            blobs.push(FileBlob { name, data_b64: B64.encode(data) });
        }
        Ok(blobs)
    }

    /// Reads the files now (so a bad path fails at once), then sends when the recipient's key is known.
    pub(crate) fn request(&mut self, to: String, kind: Kind, from_chat: String, summary: String, message: String, files: Vec<String>) -> Vec<Action> {
        let blobs = match Self::read_files(&files, message.len() + summary.len()) { Ok(b) => b, Err(e) => return e };
        let o = Outgoing { pkg: uuid::Uuid::new_v4().to_string(), to: to.clone(), kind, from_chat, summary, body: PackageBody { message, files: blobs } };
        if kind == Kind::Pairing { self.origin.insert(o.pkg.clone(), (o.from_chat.clone(), to.clone())); }
        let mut out = vec![Action::Ui(LocalEvent::Ok)];
        match self.pubkeys.get(&to).cloned() {
            Some(k) => out.extend(self.seal_and_send(o, &k)),
            None => {
                let first = !self.waiting_key.contains_key(&to);
                self.waiting_key.entry(to.clone()).or_default().push(o);
                if first { out.push(Action::Relay(ClientMsg::PubkeyOf { email: to })); }
            }
        }
        out
    }

    fn seal_and_send(&mut self, o: Outgoing, key: &str) -> Vec<Action> {
        let body = serde_json::to_vec(&o.body).expect("package body json");
        let at = self.stamp();
        let sealed = (seal(&self.keys, key, &super::pkg_ctx(&o.pkg, "summary"), at, o.summary.as_bytes()), seal(&self.keys, key, &super::pkg_ctx(&o.pkg, "body"), at, &body));
        let (Ok(summary), Ok(body)) = sealed else {
            self.origin.remove(&o.pkg);
            return vec![Action::Ui(LocalEvent::Error { code: "bad_recipient_key".into() })];
        };
        if summary.0.len() + body.0.len() > MAX_SEALED_BYTES {
            let mut out = vec![Action::Ui(LocalEvent::Error { code: "too_large".into() })];
            out.extend(self.tell_origin(&o.pkg, format!("o pacote ficou grande demais (limite de {} MiB em arquivos)", MAX_FILE_BYTES >> 20)));
            return out;
        }
        vec![Action::Relay(ClientMsg::Send { pkg: o.pkg, to: o.to, kind: o.kind, from_chat: o.from_chat, summary, body })]
    }

    /// A request that failed after "Request sent": the chat that asked hears it from Handoff.
    pub(crate) fn tell_origin(&mut self, pkg: &str, why: String) -> Vec<Action> {
        match self.origin.remove(pkg) {
            Some((chat, peer)) => vec![Action::Deliver { pkg: None, sender: "Handoff".into(), chat, text: format!("O pedido para {peer} não foi enviado: {why}.{}", super::AUTO_FOOTER) }],
            None => vec![],
        }
    }

    pub(crate) fn got_pubkey(&mut self, email: String, pubkey: Option<String>) -> Vec<Action> {
        let waiting = self.waiting_key.remove(&email).unwrap_or_default();
        let Some(k) = pubkey else {
            let mut out = vec![];
            for o in &waiting {
                out.push(Action::Ui(LocalEvent::Error { code: "unknown_recipient".into() }));
                out.extend(self.tell_origin(&o.pkg, format!("{email} ainda não tem cadastro no Handoff (sem cadastro)")));
            }
            return out;
        };
        self.pubkeys.insert(email.clone(), k.clone());
        let mut out: Vec<Action> = waiting.into_iter().flat_map(|o| self.seal_and_send(o, &k)).collect();
        for (conn, text, files) in self.waiting_say.remove(&email).unwrap_or_default() { out.extend(self.say_files(conn, text, files)); }
        out
    }

    /// A pairing's progress, shown in the app; once paired, both sides keep the link, the asker trusting the key it
    /// sealed the request to and the accepter the key that sealed the request, and the asking chat hears the outcome.
    /// A connection this side already keeps stays as it is, with its trusted key and last time.
    pub(crate) fn pairing_update(&mut self, pkg: String, state: PairState) -> Vec<Action> {
        let peer = self.origin.get(&pkg).map(|(_, p)| p.clone());
        let mut out = vec![Action::Ui(LocalEvent::Pairing { pkg: pkg.clone(), peer, state: state.clone() })];
        let final_text = match &state {
            PairState::Paired { conn } => { let (email, chat) = self.peer_of(conn); Some(format!("Pareado com {email} ({chat}). Para falar com o chat dele, rode no terminal: {} say {} 'sua mensagem'.", super::cli(), super::conn_arg(&conn.id))) }
            PairState::Failed { reason, in_mailbox } => self.origin.get(&pkg).map(|(_, peer)| {
                let parked = if *in_mailbox && *reason != FailReason::Dnd { " — ficou na caixa postal; a pessoa abre quando voltar" } else { "" };
                format!("O pareamento com {peer} não aconteceu: {}{parked}.", reason_pt(*reason))
            }),
            _ => None,
        };
        if let PairState::Paired { conn } = &state {
            // either side of the pairing keeps the link: the asker under its asking chat, the accepter under its chosen chat
            let mine = self.origin.get(&pkg).map(|(c, _)| c.clone()).or_else(|| self.accepted.get(&pkg).cloned());
            let key = self.received.get(&pkg).map(|r| r.key.clone())
                .or_else(|| self.origin.get(&pkg).and_then(|(_, peer)| self.pubkeys.get(peer).cloned())).unwrap_or_default();
            let known = self.state.conns.iter().any(|l| l.conn.id == conn.id);
            if let Some(my_chat) = mine.filter(|_| !known) { self.link(conn.clone(), my_chat, key); out.push(Action::Ui(self.state_event())); }
            if let Some(chat) = self.accepted.remove(&pkg) { out.extend(self.deliver_received(&pkg, &chat, Some(conn))); }
        }
        if let (Some(text), Some((chat, _))) = (final_text, self.origin.get(&pkg).cloned()) {
            self.origin.remove(&pkg);
            out.push(Action::Deliver { pkg: None, sender: "Handoff".into(), chat, text: format!("{text}{}", super::AUTO_FOOTER) });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use local::{LocalEvent, LocalReq};
    use proto::msg::{ClientMsg, Conn, FailReason, Kind, PairState, ServerMsg, Status};
    use proto::seal::{KeyPair, open};

    use crate::gate::testkit::gate;
    use crate::gate::{Action, Gate};

    fn pair(files: Vec<String>) -> LocalReq {
        LocalReq::Pair { to: "c@m.com".into(), summary: "Vamos colaborar".into(), message: "oi".into(), files, my_chat: "Docs FA".into(), new: false, my_chat_id: String::new() }
    }
    fn sent(out: &[Action]) -> Option<&ClientMsg> {
        out.iter().find_map(|a| match a { Action::Relay(m @ ClientMsg::Send { .. }) => Some(m), _ => None })
    }
    fn with_key(g: &mut Gate, dest: &KeyPair) -> Vec<Action> {
        g.on_relay(ServerMsg::Pubkey { email: "c@m.com".into(), pubkey: Some(dest.public_b64()) })
    }

    #[test]
    fn pair_waits_for_the_pubkey_then_sends_sealed() {
        let (_d, mut g) = gate();
        let dest = KeyPair::generate();
        let out = g.on_local(pair(vec![]));
        assert!(out.contains(&Action::Relay(ClientMsg::PubkeyOf { email: "c@m.com".into() })));
        assert!(sent(&out).is_none());
        let out = with_key(&mut g, &dest);
        let Some(ClientMsg::Send { pkg, kind, from_chat, summary, .. }) = sent(&out) else { panic!("{out:?}") };
        assert_eq!((*kind, from_chat.as_str()), (Kind::Pairing, "Docs FA"));
        let opened = open(&dest, summary, &format!("pkg:{pkg}:summary")).unwrap();
        assert_eq!((opened.data.as_slice(), opened.from), (b"Vamos colaborar".as_slice(), g.keys.public_b64()));
    }

    #[test]
    fn missing_file_is_refused_before_anything_is_sent() {
        let (_d, mut g) = gate();
        let out = g.on_local(pair(vec!["/nao/existe".into()]));
        assert_eq!(out, vec![Action::Ui(LocalEvent::Error { code: "file_not_found:/nao/existe".into() })]);
    }

    #[test]
    fn oversized_files_are_refused() {
        let (dir, mut g) = gate();
        let big = dir.path().join("big.bin");
        std::fs::File::create(&big).unwrap().set_len(proto::timing::MAX_FILE_BYTES as u64 + 1).unwrap();
        // refused before "Ok" and before asking for any key
        let out = g.on_local(pair(vec![big.display().to_string()]));
        assert_eq!(out, vec![Action::Ui(LocalEvent::Error { code: "too_large".into() })]);
    }

    #[test]
    fn final_pairing_state_is_told_to_the_chat_that_asked() {
        let (_d, mut g) = gate();
        g.on_local(pair(vec![]));
        let out = with_key(&mut g, &KeyPair::generate());
        let Some(ClientMsg::Send { pkg, .. }) = sent(&out) else { panic!() };
        let out = g.on_relay(ServerMsg::Pairing { pkg: pkg.clone(), state: PairState::Failed { reason: FailReason::NoAnswer, in_mailbox: true } });
        let told = out.iter().any(|a| matches!(a, Action::Deliver { sender, chat, text, .. } if sender == "Handoff" && chat == "Docs FA" && text.contains("não respondeu em 2 min") && text.contains("ficou na caixa postal")));
        assert!(told, "{out:?}");
        let conn = Conn { id: "k1".into(), a: "v@m.com".into(), a_chat: "Docs FA".into(), b: "c@m.com".into(), b_chat: "Telas do FA".into() };
        // the key is cached now: the second request goes out at once
        let out = g.on_local(pair(vec![]));
        let Some(ClientMsg::Send { pkg, .. }) = sent(&out) else { panic!("{out:?}") };
        let out = g.on_relay(ServerMsg::Pairing { pkg: pkg.clone(), state: PairState::Paired { conn } });
        assert!(out.iter().any(|a| matches!(a, Action::Deliver { text, .. } if text.contains("handoff say k1 '"))), "{out:?}");
    }

    #[test]
    fn recall_goes_to_the_relay_and_its_answer_to_the_ui() {
        let (_d, mut g) = gate();
        assert_eq!(g.on_local(LocalReq::Recall { pkg: "p1".into(), to: "c@m.com".into() }), vec![Action::Relay(ClientMsg::Recall { pkg: "p1".into(), to: "c@m.com".into() })]);
        assert_eq!(g.on_relay(ServerMsg::Recalled { pkg: "p1".into(), ok: true }), vec![Action::Ui(LocalEvent::Recalled { pkg: "p1".into(), ok: true })]);
    }

    #[test]
    fn dnd_toggle_reaches_the_relay() {
        let (_d, mut g) = gate();
        let out = g.on_local(LocalReq::SetDnd { on: true });
        assert!(out.contains(&Action::Relay(ClientMsg::SetStatus { status: Status::Dnd })));
        assert!(out.iter().any(|a| matches!(a, Action::Ui(LocalEvent::State { dnd: true, .. }))));
    }

    #[test]
    fn loose_send_has_a_summary_from_the_message() {
        let (_d, mut g) = gate();
        let dest = KeyPair::generate();
        g.on_local(LocalReq::SendLoose { to: "c@m.com".into(), message: "x".repeat(200), files: vec![] });
        let out = with_key(&mut g, &dest);
        let Some(ClientMsg::Send { pkg, kind, summary, .. }) = sent(&out) else { panic!() };
        assert_eq!(*kind, Kind::Loose);
        assert_eq!(open(&dest, summary, &format!("pkg:{pkg}:summary")).unwrap().data.len(), 80);
    }

    #[test]
    fn unknown_recipient_is_told_to_the_chat_that_asked() {
        let (_d, mut g) = gate();
        g.on_local(pair(vec![]));
        let out = g.on_relay(ServerMsg::Pubkey { email: "c@m.com".into(), pubkey: None });
        assert!(out.iter().any(|a| matches!(a, Action::Deliver { sender, chat, text, .. } if sender == "Handoff" && chat == "Docs FA" && text.contains("sem cadastro"))), "{out:?}");
    }

    #[test]
    fn welcome_asks_again_for_pending_keys_and_restores_dnd() {
        let (_d, mut g) = gate();
        g.on_local(pair(vec![]));
        g.on_local(LocalReq::SetDnd { on: true });
        let out = g.on_relay(ServerMsg::Welcome { email: "v@m.com".into(), conns: vec![] });
        assert!(out.contains(&Action::Relay(ClientMsg::PubkeyOf { email: "c@m.com".into() })), "{out:?}");
        assert!(out.contains(&Action::Relay(ClientMsg::SetStatus { status: Status::Dnd })));
    }

    #[test]
    fn directory_goes_to_the_relay_and_back() {
        let (_d, mut g) = gate();
        assert_eq!(g.on_local(LocalReq::Directory), vec![Action::Relay(ClientMsg::Directory)]);
        let people = vec![proto::msg::Person { email: "c@m.com".into(), status: Status::Available }];
        assert_eq!(g.on_relay(ServerMsg::Directory { people: people.clone() }), vec![Action::Ui(LocalEvent::Directory { people })]);
    }

    #[test]
    fn visibility_is_kept_and_resent_on_welcome() {
        let (_d, mut g) = gate();
        let out = g.on_local(LocalReq::SetVisible { visible: false });
        assert!(out.contains(&Action::Relay(ClientMsg::SetVisible { visible: false })), "{out:?}");
        assert!(out.iter().any(|a| matches!(a, Action::Ui(LocalEvent::State { visible: false, .. }))), "{out:?}");
        assert!(g.store.state().hidden, "kept on disk");
        let out = g.on_relay(ServerMsg::Welcome { email: "v@m.com".into(), conns: vec![] });
        assert!(out.contains(&Action::Relay(ClientMsg::SetVisible { visible: false })), "{out:?}");
    }

    #[test]
    fn handoff_notices_say_they_need_no_answer() {
        let (_d, mut g) = gate();
        g.on_local(pair(vec![]));
        let out = with_key(&mut g, &KeyPair::generate());
        let Some(ClientMsg::Send { pkg, .. }) = sent(&out) else { panic!() };
        let out = g.on_relay(ServerMsg::Pairing { pkg: pkg.clone(), state: PairState::Failed { reason: FailReason::Offline, in_mailbox: false } });
        assert!(out.iter().any(|a| matches!(a, Action::Deliver { text, .. } if text.contains("não responda"))), "{out:?}");
    }

    #[test]
    fn pairing_events_name_the_peer_on_the_asking_side() {
        let (_d, mut g) = gate();
        g.on_local(pair(vec![]));
        let out = with_key(&mut g, &KeyPair::generate());
        let Some(ClientMsg::Send { pkg, .. }) = sent(&out) else { panic!() };
        let out = g.on_relay(ServerMsg::Pairing { pkg: pkg.clone(), state: PairState::Calling });
        assert!(out.contains(&Action::Ui(LocalEvent::Pairing { pkg: pkg.clone(), peer: Some("c@m.com".into()), state: PairState::Calling })), "{out:?}");
    }
}
