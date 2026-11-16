//! One view per screen. Black box, simple shapes; the prototype's full look is plan 4.
use std::f32::consts::{PI, TAU};

use rune::tok::type_;
use rune::{Color, Cx, El, Shape, canvas, col, el, row, text, text_input};
use trayui::ui::{Action, LoginStep, Request, Screen, Tab, chat_label, empty_hint};

use crate::State;

pub fn c(h: &str) -> Color { rune::color::hex(h).unwrap_or(Color::WHITE) }
fn blue() -> Color { c("#0A84FF") }
fn green() -> Color { c("#30D158") }
fn grey() -> Color { c("#EBEBF5").alpha(0.55) }
fn red() -> Color { c("#FF6961") }

/// The black box every screen sits in.
pub fn boxed(child: El) -> El {
    el().w_full().h_full().padding(6.0).child(
        col().key("box").w_full().h_full().radius(36.0).fill(Color::BLACK).border(1.0, Color::WHITE.alpha(0.08)).padding(20.0).gap(10.0).child(child))
}

fn title(t: impl Into<String>) -> El { text(t.into()).font(type_::TITLE).color(Color::WHITE) }
fn small(t: impl Into<String>) -> El { text(t.into()).font(type_::LABEL).color(grey()) }

fn button(key: &str, label: &str, primary: bool) -> El {
    el().key(key).h(36.0).px(16.0).radius(18.0).fill(if primary { blue() } else { Color::WHITE.alpha(0.1) }).center()
        .child(text(label.to_string()).font(type_::BODY).color(Color::WHITE))
}

/// Share of the 30 s still left: 1.0 just shown, 0.0 run out.
pub fn clock_fraction(t: f64, deadline: f64) -> f32 { ((deadline - t) / 30.0).clamp(0.0, 1.0) as f32 }

/// The countdown: a white wedge that shrinks clockwise from the top.
fn clock(f: f32) -> El {
    let (cx, cy, r) = (8.0f32, 8.0f32, 7.0f32);
    let steps = (48.0 * f).ceil().max(1.0) as usize;
    let mut pts = vec![[cx, cy]];
    for i in 0..=steps {
        let a = -PI / 2.0 + TAU * f * i as f32 / steps as f32;
        pts.push([cx + r * a.cos(), cy + r * a.sin()]);
    }
    let shape = if f <= 0.0 { Shape::new().view_box(16.0, 16.0) } else { Shape::new().view_box(16.0, 16.0).fill(pts, Color::WHITE) };
    canvas(shape).key("clock").size(14.0, 14.0)
}

pub fn view(s: &State, _cx: &mut Cx<State>) -> El {
    match &s.ui.screen {
        Screen::Hidden => el(),
        Screen::Disconnected => boxed(col().gap(6.0).center().h_full()
            .child(text("Handoff desconectado").key("disconnected").font(type_::TITLE).color(Color::WHITE))
            .child(small("Tentando de novo a cada 2 s…"))),
        Screen::Pill { text: t, .. } => el().w_full().h_full().padding(6.0).child(
            row().key("pill").w_full().h(44.0).radius(22.0).fill(Color::BLACK).center().gap(8.0)
                .child(text("✓").color(green())).child(text(t.clone()).font(type_::BODY).color(Color::WHITE))),
        Screen::Incoming { req, deadline, .. } => incoming(s, req, *deadline),
        Screen::PickChat { deadline, chats, .. } => pick(s, chats, *deadline),
        Screen::Panel { tab } => panel(s, *tab),
        Screen::Calling { peer, state, .. } => calling(s, peer, state),
        Screen::Login { step, error, .. } => login(s, *step, error.as_deref()),
        Screen::Compose { files, error, .. } => compose(s, files, error.as_deref()),
        Screen::Settings => settings(s),
    }
}

fn local_part(email: &str) -> &str { email.split('@').next().unwrap_or(email) }

fn incoming(s: &State, req: &Request, deadline: Option<f64>) -> El {
    let f = deadline.map_or(1.0, |d| clock_fraction(s.t, d));
    boxed(col().gap(10.0).h_full()
        .child(title(format!("{} quer se conectar", local_part(&req.from))))
        .child(text(req.summary.clone()).font(type_::BODY).color(Color::WHITE.alpha(0.85)))
        .child(small(format!("{} · {} arquivo(s){}", req.from_chat, req.files, if req.from_mailbox { " · da caixa postal" } else { "" })))
        .child(el().grow(1.0))
        .child(row().gap(8.0)
            .child(button("ignore", "Ignorar", false).on_press(|s: &mut State| s.act(Action::Ignore)))
            .child(row().key("accept").h(36.0).px(16.0).radius(18.0).fill(blue()).center().gap(8.0).grow(1.0)
                .child(clock(f)).child(text("Aceitar").font(type_::BODY).color(Color::WHITE))
                .on_press(|s: &mut State| s.act(Action::Accept)))))
}

fn pick(s: &State, chats: &[local::LocalChat], deadline: Option<f64>) -> El {
    let q = s.query.text.to_lowercase();
    let mut list = col().gap(4.0);
    if chats.is_empty() {
        list = list.child(small(empty_hint()).key("empty"));
    }
    for (i, chat) in chats.iter().enumerate().filter(|(_, c)| c.name.to_lowercase().contains(&q)) {
        list = list.child(row().key(&format!("chat-{i}")).h(36.0).px(10.0).radius(10.0).fill(Color::WHITE.alpha(0.06)).center_y()
            .child(text(chat_label(chat)).font(type_::BODY).color(if chat.busy { grey() } else { Color::WHITE }))
            .on_press(move |s: &mut State| s.act(Action::Pick(i))));
    }
    let f = deadline.map_or(1.0, |d| clock_fraction(s.t, d));
    boxed(col().gap(10.0)
        .child(row().gap(8.0).center_y().child(clock(f)).child(title("Entregar em qual chat?")))
        .child(text_input(&s.query, type_::BODY).key("query").single_line().color(Color::WHITE).placeholder("Buscar chat", grey())
            .on_edit(|s: &mut State| &mut s.query)
            .on_input_change(|s: &mut State, _| { let q = s.query.text.clone(); s.act(Action::Query(q)) }))
        .child(list))
}

fn panel(s: &State, tab: Tab) -> El {
    let tab_btn = |key: &str, label: String, on: bool, t: Tab| el().key(key).h(28.0).px(10.0).radius(8.0).grow(1.0).center()
        .fill(if on { c("#636366") } else { Color::TRANSPARENT }).child(text(label).font(type_::LABEL).color(Color::WHITE))
        .on_press(move |s: &mut State| s.act(Action::Tab(t)));
    let mut body = col().gap(4.0);
    match tab {
        Tab::Conns => {
            if s.ui.conns.is_empty() { body = body.child(small("Nenhuma conexão. Peça à sua IA para parear com alguém.")); }
            for cv in &s.ui.conns {
                let id = cv.id.clone();
                body = body.child(row().key(&format!("conn-{}", cv.id)).gap(8.0).center_y()
                    .child(col().grow(1.0).child(text(cv.peer.clone()).font(type_::BODY).color(Color::WHITE)).child(small(format!("{} ↔ {}", cv.my_chat, cv.peer_chat))))
                    .child(button(&format!("end-{}", cv.id), "Encerrar", false).on_press(move |s: &mut State| s.act(Action::EndConn(id.clone())))));
            }
        }
        Tab::Mail => {
            if s.ui.mailbox.is_empty() { body = body.child(small("Caixa postal vazia.")); }
            for m in &s.ui.mailbox {
                let (open, discard) = (m.pkg.clone(), m.pkg.clone());
                body = body.child(row().key(&format!("mail-{}", m.pkg)).gap(8.0).center_y()
                    .child(col().grow(1.0).child(text(m.from.clone()).font(type_::BODY).color(Color::WHITE)).child(small(m.summary.clone())))
                    .child(button(&format!("open-{}", m.pkg), "Abrir", true).on_press(move |s: &mut State| s.act(Action::OpenMail(open.clone()))))
                    .child(button(&format!("discard-{}", m.pkg), "Descartar", false).on_press(move |s: &mut State| s.act(Action::DiscardMail(discard.clone())))));
            }
        }
    }
    boxed(col().gap(10.0)
        .child(row().gap(4.0).padding(2.0).radius(9.0).fill(Color::WHITE.alpha(0.12))
            .child(tab_btn("tab-conns", format!("Conexões {}/3", s.ui.conns.len()), tab == Tab::Conns, Tab::Conns))
            .child(tab_btn("tab-mail", format!("Caixa postal {}", s.ui.mailbox_count), tab == Tab::Mail, Tab::Mail)))
        .child(body))
}

/// The pairing threads from the Rune spike, blue while calling, green once paired.
fn threads(t: f64, joined: f32, paired: bool) -> Shape {
    let (w, h) = (232.0f32, 90.0f32);
    let (x0, x1, cy) = (16.0, w - 16.0, h / 2.0);
    let col = if paired { green() } else { blue() };
    let ph = t as f32 * if paired { 4.0 } else { 1.0 };
    let mut shape = Shape::new().view_box(w, h);
    for k in 0..7 {
        let kf = k as f32;
        let reach = joined * (1.0 - (1.0 - joined) * 0.3 * (0.5 + 0.5 * (ph * (0.8 + kf * 0.21) + kf * 2.3).sin()));
        let xe = x0 + (x1 - x0) * reach.max(0.15);
        let pts: Vec<[f32; 2]> = (0..=40).map(|j| {
            let u = j as f32 / 40.0;
            let env = if joined >= 1.0 { (PI * u).sin() } else { (PI * u / 2.0).sin() };
            [x0 + (xe - x0) * u, cy + 14.0 * env * (u * PI * 3.0 - ph * 2.2 + kf * TAU / 7.0).sin()]
        }).collect();
        shape = shape.stroke(pts, 1.4, col.alpha(0.6));
    }
    shape
}

fn calling(s: &State, peer: &str, state: &proto::msg::PairState) -> El {
    use proto::msg::PairState::*;
    let (head, line, joined) = match state {
        Calling => (format!("Chamando {}…", local_part(peer)), "Entregue · na tela".to_string(), 0.5),
        Delivered => (format!("Chamando {}…", local_part(peer)), "✓ entregue · na tela".to_string(), 0.6),
        OnScreen { remaining_ms } => (format!("{} está vendo", local_part(peer)), format!("{} s para aceitar", remaining_ms / 1000), 1.0),
        _ => (local_part(peer).to_string(), String::new(), 1.0),
    };
    boxed(col().gap(10.0).center()
        .child(canvas(threads(s.t, joined, false)).key("threads").size(232.0, 90.0))
        .child(title(head)).child(small(peer.to_string())).child(small(line)))
}

fn login(s: &State, step: LoginStep, error: Option<&str>) -> El {
    let mut b = col().gap(10.0).child(title("Entrar"));
    b = match step {
        LoginStep::Email => b.child(small("Use o e-mail do trabalho"))
            .child(text_input(&s.email, type_::BODY).key("email").single_line().color(Color::WHITE).placeholder("voce@empresa.com", grey())
                .on_edit(|s: &mut State| &mut s.email).on_submit(|s: &mut State, _| { let e = s.email.text.clone(); s.act(Action::LoginEmail(e)) }))
            .child(button("login-next", "Enviar código", true).on_press(|s: &mut State| { let e = s.email.text.clone(); s.act(Action::LoginEmail(e)) })),
        LoginStep::Code => b.child(small("Digite o código de 6 dígitos — chega por e-mail ou, na rede local, na janela do relay"))
            .child(text_input(&s.code, type_::TITLE).key("code").single_line().color(Color::WHITE).placeholder("000000", grey())
                .on_edit(|s: &mut State| &mut s.code).on_submit(|s: &mut State, _| { let c = s.code.text.clone(); s.act(Action::LoginCode(c)) }))
            .child(button("login-next", "Entrar", true).on_press(|s: &mut State| { let c = s.code.text.clone(); s.act(Action::LoginCode(c)) })),
    };
    if let Some(e) = error { b = b.child(text(e.to_string()).key("login-error").font(type_::LABEL).color(red())); }
    boxed(b)
}

fn compose(s: &State, files: &[String], error: Option<&str>) -> El {
    let mut drop = col().key("drop").h(70.0).radius(16.0).fill(Color::WHITE.alpha(0.06)).center()
        .on_drop_files(|s: &mut State, f: &[std::path::PathBuf], _| { let p = f.iter().map(|x| x.display().to_string()).collect(); s.act(Action::AddFiles(p)) });
    drop = if files.is_empty() { drop.child(small("Arraste arquivos aqui")) } else {
        drop.child(small(files.iter().map(|f| f.rsplit(['\\', '/']).next().unwrap_or(f)).collect::<Vec<_>>().join(", ")))
    };
    let mut sugs = col().gap(2.0);
    for (i, (email, fav)) in s.ui.contacts.suggestions(&s.to.text).into_iter().take(4).enumerate() {
        let (pick, star) = (email.clone(), email.clone());
        sugs = sugs.child(row().key(&format!("sug-{i}")).h(28.0).px(8.0).center_y().gap(8.0)
            .child(text(email.clone()).font(type_::LABEL).color(Color::WHITE).grow(1.0))
            .on_press(move |s: &mut State| { s.to = rune::TextEdit::new(&pick); s.act(Action::To(pick.clone())) })
            .child(text(if fav { "★" } else { "☆" }).key(&format!("fav-{i}")).color(if fav { c("#FFD60A") } else { grey() })
                .on_press(move |s: &mut State| s.act(Action::ToggleFav(star.clone())))));
    }
    let mut b = col().gap(8.0).child(title("Novo envio")).child(drop)
        .child(text_input(&s.note, type_::BODY).key("note").color(Color::WHITE).placeholder("O que você quer passar adiante?", grey())
            .on_edit(|s: &mut State| &mut s.note).on_input_change(|s: &mut State, _| { let n = s.note.text.clone(); s.act(Action::Note(n)) }))
        .child(text_input(&s.to, type_::BODY).key("to").single_line().color(Color::WHITE).placeholder("Para: e-mail", grey())
            .on_edit(|s: &mut State| &mut s.to).on_input_change(|s: &mut State, _| { let t = s.to.text.clone(); s.act(Action::To(t)) }))
        .child(sugs)
        .child(button("send", "Enviar", true).on_press(|s: &mut State| s.act(Action::Send)));
    if let Some(e) = error { b = b.child(text(e.to_string()).key("compose-error").font(type_::LABEL).color(red())); }
    boxed(b)
}

fn settings(s: &State) -> El {
    let on = s.ui.dnd;
    boxed(col().gap(10.0)
        .child(title("Configurações"))
        .child(small(s.ui.email.clone().unwrap_or_default()))
        .child(button("dnd", if on { "Não perturbe: ligado" } else { "Não perturbe: desligado" }, on).on_press(move |s: &mut State| s.act(Action::SetDnd(!on))))
        .child(button("signout", "Sair", false).on_press(|s: &mut State| s.act(Action::MenuSignOut)))
        .child(button("close", "Fechar", false).on_press(|s: &mut State| s.act(Action::Close))))
}
