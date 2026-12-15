//! One view per screen, in the prototype's look: one black box anchored at the window's bottom
//! right, sized and rounded per screen, moving on the prototype's spring.
use std::f32::consts::{PI, TAU};

use rune::tok::type_;
use rune::{Align, Color, Cx, El, Shape, canvas, col, el, row, text, text_input};
use trayui::motion::{box_radius, box_size};
use trayui::ui::{Action, HUES, LoginStep, Request, Screen, Tab, chat_label, empty_hint};

use crate::{SPRING, State};

pub fn c(h: &str) -> Color { rune::color::hex(h).unwrap_or(Color::WHITE) }
fn blue() -> Color { c("#0A84FF") }
fn green() -> Color { c("#30D158") }
fn grey() -> Color { c("#EBEBF5").alpha(0.55) }
fn red() -> Color { c("#FF6961") }

/// The black box every screen sits in: pure black, no border, the screen's size and corners.
pub fn boxed(s: &State, child: El) -> El {
    let screen = &s.ui.screen;
    // a request first "thinks": the small island with three dots, as in the prototype
    let thinking = s.ui.thinking(s.t);
    let (w, h) = if thinking { (64.0, Some(30.0)) } else { box_size(screen, matches!(screen, Screen::Incoming { hover: true, .. })) };
    let pad = match screen { _ if thinking => 0.0, Screen::Pill { .. } | Screen::Working { .. } => 0.0, Screen::Menu => 6.0, Screen::Contacts { .. } => 10.0, _ => 20.0 };
    // the menu is the prototype's dark grey sheet; every other box is pure black
    let fill = if matches!(screen, Screen::Menu) { c("#242426").alpha(0.94) } else { Color::BLACK };
    let mut b = col().key("box").w(w).radius(if thinking { 15.0 } else { box_radius(screen) }).fill(fill).padding(pad).gap(10.0).child(child);
    if let Some(h) = h { b = b.h(h) }
    if matches!(screen, Screen::Incoming { .. }) { b = b.on_hover_change(|s: &mut State, inside, _| s.act(Action::Hover(inside))) }
    col().w_full().h_full().padding(6.0).justify_end().items_center().motion(SPRING).child(b)
}

// Layout rule: running text wraps; names, emails and paths take one line cut with "…" (`line`).
fn title(t: impl Into<String>) -> El { text(t.into()).font(type_::TITLE).color(Color::WHITE).wrap() }
fn small(t: impl Into<String>) -> El { text(t.into()).font(type_::LABEL).color(grey()).wrap() }
fn line(t: impl Into<String>, font: rune::TextStyle, color: Color) -> El { text(t.into()).font(font).color(color).truncate().shrink() }

/// A text field's well, as the prototype's: a faint rounded fill around the input.
fn field(input: El) -> El { el().w_full().radius(14.0).fill(Color::WHITE.alpha(0.06)).px(12.0).py(10.0).child(input) }

fn button(key: &str, label: &str, primary: bool) -> El {
    el().key(key).h(36.0).px(16.0).radius(18.0).fill(if primary { blue() } else { Color::WHITE.alpha(0.1) }).center()
        .child(text(label.to_string()).font(type_::BODY).color(Color::WHITE))
}

/// Share of the 2 min still left: 1.0 just shown, 0.0 run out.
pub fn clock_fraction(t: f64, deadline: f64) -> f32 { ((deadline - t) / 120.0).clamp(0.0, 1.0) as f32 }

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
        Screen::Disconnected => boxed(s, col().gap(6.0).center().h_full()
            .child(text("Handoff desconectado").key("disconnected").font(type_::TITLE).color(Color::WHITE))
            .child(small("Tentando de novo a cada 2 s…"))),
        Screen::Pill { text: t, .. } => boxed(s, row().key("pill").w_full().h_full().center().gap(8.0).px(14.0)
            .child(text("✓").color(green())).child(line(t.clone(), type_::LABEL, Color::WHITE))),
        Screen::Incoming { req, deadline, .. } => incoming(s, req, *deadline),
        Screen::PickChat { deadline, chats, .. } => pick(s, chats, *deadline),
        Screen::Panel { tab } => panel(s, *tab),
        Screen::Calling { peer, state, .. } => calling(s, peer, state),
        Screen::Login { step, email, error, .. } => login(s, *step, email, error.as_deref()),
        Screen::Compose { files, note, to, error } => compose(s, files, note, to, error.as_deref()),
        Screen::Settings => settings(s),
        Screen::Working { text: t, .. } => {
            let dots = trayui::motion::thinking_dots(s.t);
            boxed(s, row().key("working").w_full().h_full().center().gap(8.0).px(14.0)
                .child(row().gap(3.0).center_y().children(dots.map(|o| el().size(4.0, 4.0).radius(2.0).fill(Color::WHITE.alpha(o)))))
                .child(line(t.clone(), type_::LABEL, Color::WHITE)))
        }
        Screen::Menu => menu(s),
        Screen::Contacts { query, sel, draft } => contacts(s, query, *sel, draft.is_some()),
        Screen::FoundRelays { urls } => found_relays(s, urls),
        Screen::PinHint => boxed(s, col().gap(10.0)
            .child(title("Deixe a bolinha à vista"))
            .child(small("O Windows esconde ícones novos na setinha ^ da barra. Arraste a bolinha de lá para a barra: assim você vê quando alguém quer se conectar."))
            .child(button("pin-ok", "Entendi", true).on_press(|s: &mut State| s.act(Action::Close)))),
    }
}

fn local_part(email: &str) -> &str { email.split('@').next().unwrap_or(email) }

fn incoming(s: &State, req: &Request, deadline: Option<f64>) -> El {
    if s.ui.thinking(s.t) {
        let dots = trayui::motion::thinking_dots(s.t);
        return boxed(s, row().key("thinking").w_full().h_full().center().gap(4.0)
            .children(dots.map(|o| el().size(5.0, 5.0).radius(2.5).fill(Color::WHITE.alpha(o)))));
    }
    let f = deadline.map_or(1.0, |d| clock_fraction(s.t, d));
    let hover = matches!(s.ui.screen, Screen::Incoming { hover: true, .. });
    let files = match req.files { 0 => String::new(), 1 => " · 1 arquivo".into(), n => format!(" · {n} arquivos") };
    let mut b = col().items_center().h_full()
        .child(el().key("orb").size(120.0, 120.0).pixels(&s.fx.orb_px))
        .child(title(format!("{} quer se conectar", local_part(&req.from))).align(Align::Center).max_lines(2).mt(14.0))
        .child(text(req.summary.clone()).font(type_::BODY).color(grey()).wrap().align(Align::Center).max_lines(2).mt(6.0))
        .child(line(format!("{}{}{}", req.from_chat, files, if req.from_mailbox { " · da caixa postal" } else { "" }), type_::LABEL, c("#EBEBF5").alpha(0.34)).mt(12.0));
    // as in the prototype, the buttons show while the pointer is over the box
    if !hover { return boxed(s, b) }
    b = b.child(el().grow(1.0));
    boxed(s, b.child(row().gap(8.0).w_full()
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
            .child(line(chat_label(chat), type_::BODY, if chat.busy { grey() } else { Color::WHITE }))
            .on_press(move |s: &mut State| s.act(Action::Pick(i))));
    }
    let f = deadline.map_or(1.0, |d| clock_fraction(s.t, d));
    boxed(s, col().gap(10.0)
        .child(row().gap(8.0).center_y().child(clock(f)).child(title("Entregar em qual chat?")))
        .child(text_input(&s.query, type_::BODY).key("query").single_line().color(Color::WHITE).placeholder("Buscar chat", grey())
            .on_edit(|s: &mut State| &mut s.query)
            .on_input_change(|s: &mut State, _| { let q = s.query.text.clone(); s.act(Action::Query(q)) }))
        .child(list))
}

/// A person's little orb, the prototype's `.mo`: their colour glowing on black.
fn orb(s: &State, email: &str) -> El { el().size(28.0, 28.0).radius(14.0).pixels(&s.orb_px(email)) }

/// A colleague's orb carries a dot: green online, amber in "não perturbe".
fn orb_with_status(s: &State, email: &str, status: Option<proto::msg::Status>) -> El {
    let Some(st) = status else { return orb(s, email) };
    let dot = if st == proto::msg::Status::Dnd { c("#FF9F0A") } else { green() };
    col().size(28.0, 28.0).radius(14.0).pixels(&s.orb_px(email)).justify_end().items_end()
        .child(el().size(10.0, 10.0).radius(5.0).fill(dot).border(1.5, Color::BLACK))
}

/// Relays that answered on this network: one row each; a press points this PC at it.
fn found_relays(s: &State, urls: &[String]) -> El {
    let mut b = col().gap(10.0).child(title("Achei o Handoff na rede")).child(small("Escolha por qual entrar"));
    for (i, url) in urls.iter().enumerate() {
        let u = url.clone();
        b = b.child(row().key(&format!("relay-{i}")).h(40.0).px(12.0).radius(12.0).center_y().fill(Color::WHITE.alpha(0.06))
            .child(line(url.trim_start_matches("http://").to_string(), type_::BODY, Color::WHITE).grow(1.0))
            .on_press(move |s: &mut State| s.act(Action::UseRelay(u.clone()))));
    }
    boxed(s, b.child(button("relays-back", "Voltar", false).on_press(|s: &mut State| s.act(Action::Back))))
}

/// The prototype's panel: a segmented control (Conexões n/3 | Caixa postal with a red count),
/// then the connections with their link button, or the mailbox with its bin.
fn panel(s: &State, tab: Tab) -> El {
    use trayui::contacts::display_name;
    let seg = |key: &str, label: El, on: bool, t: Tab| row().key(key).h(28.0).px(10.0).radius(8.0).grow(1.0).center().gap(6.0)
        .fill(if on { c("#636366") } else { Color::TRANSPARENT }).child(label).on_press(move |s: &mut State| s.act(Action::Tab(t)));
    let conns_label = row().gap(4.0).center_y().child(text("Conexões").font(type_::LABEL).color(Color::WHITE))
        .child(text(format!("{}/3", s.ui.conns.len())).font(type_::LABEL).color(c("#EBEBF5").alpha(0.55)));
    let mut mail_label = row().gap(6.0).center_y().child(text("Caixa postal").font(type_::LABEL).color(Color::WHITE));
    if s.ui.mailbox_count > 0 {
        mail_label = mail_label.child(el().h(16.0).px(5.0).radius(8.0).fill(c("#FF453A")).center()
            .child(text(s.ui.mailbox_count.to_string()).font(type_::LABEL).color(Color::WHITE)));
    }
    let mut body = col().gap(2.0);
    match tab {
        Tab::Conns => {
            if s.ui.conns.is_empty() { body = body.child(small("Nenhuma conexão. Peça à sua IA para parear com alguém.")); }
            for cv in &s.ui.conns {
                let (id, hid) = (cv.id.clone(), cv.id.clone());
                let breaking = s.hover_link.as_deref() == Some(cv.id.as_str());
                let link = el().key(&format!("link-{}", cv.id)).size(30.0, 30.0).radius(15.0).center()
                    .fill(if breaking { c("#FF453A").alpha(0.15) } else { c("#30D158").alpha(0.13) })
                    .child(rune::icon(if breaking { &crate::icons::LINK_BROKEN } else { &crate::icons::LINK }, 16.0).color(if breaking { c("#FF453A") } else { c("#30D158") }))
                    .on_hover_change(move |s: &mut State, inside, _| s.hover_link = inside.then(|| hid.clone()))
                    .on_press(move |s: &mut State| s.act(Action::EndConn(id.clone())));
                body = body.child(row().key(&format!("conn-{}", cv.id)).h(48.0).px(6.0).gap(10.0).center_y()
                    .child(orb(s, &cv.peer))
                    .child(col().grow(1.0).shrink().child(line(display_name(&cv.peer).to_string(), type_::BODY, Color::WHITE))
                        .child(line(if cv.code.is_empty() { format!("{} ↔ {}", cv.my_chat, cv.peer_chat) } else { format!("{} ↔ {} · código {}", cv.my_chat, cv.peer_chat, cv.code) }, type_::LABEL, c("#EBEBF5").alpha(0.36))))
                    .child(link));
            }
            // three slots: lit for each connection in use
            body = body.child(row().gap(5.0).center().pt(6.0).children((0..3).map(|i| el().size(5.0, 5.0).radius(2.5)
                .fill(if i < s.ui.conns.len() { Color::WHITE.alpha(0.8) } else { Color::WHITE.alpha(0.2) }))));
        }
        Tab::Mail => {
            if s.ui.mailbox.is_empty() { body = body.child(small("Caixa postal vazia. O que chegar enquanto você estiver ausente ou em não perturbe fica aqui.")); }
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
            for m in &s.ui.mailbox {
                let (open, discard) = (m.pkg.clone(), m.pkg.clone());
                let what = if m.kind == proto::msg::Kind::Pairing { format!("Pedido de pareamento · {}", m.summary) } else { m.summary.clone() };
                body = body.child(row().key(&format!("mail-{}", m.pkg)).h(48.0).px(6.0).gap(10.0).center_y()
                    .on_press(move |s: &mut State| s.act(Action::OpenMail(open.clone())))
                    .child(orb(s, &m.from))
                    .child(col().grow(1.0).shrink().child(line(display_name(&m.from).to_string(), type_::BODY, Color::WHITE))
                        .child(line(what, type_::LABEL, c("#EBEBF5").alpha(0.36))))
                    .child(text(trayui::ui::ago(m.at_ms, now)).font(type_::LABEL).color(c("#EBEBF5").alpha(0.36)))
                    .child(el().key(&format!("discard-{}", m.pkg)).size(28.0, 28.0).radius(14.0).center()
                        .child(rune::icon(&crate::icons::TRASH, 15.0).color(c("#EBEBF5").alpha(0.45)))
                        .on_press(move |s: &mut State| s.act(Action::DiscardMail(discard.clone())))));
            }
        }
    }
    boxed(s, col().gap(10.0)
        .child(row().gap(4.0).padding(2.0).radius(9.0).fill(Color::WHITE.alpha(0.12))
            .child(seg("tab-conns", conns_label, tab == Tab::Conns, Tab::Conns))
            .child(seg("tab-mail", mail_label, tab == Tab::Mail, Tab::Mail)))
        .child(body))
}

fn calling(s: &State, peer: &str, state: &proto::msg::PairState) -> El {
    use proto::msg::PairState::*;
    use trayui::ui::{FailChoice, fail_choices, fail_text};
    let threads = el().key("threads").size(232.0, 120.0).pixels(&s.fx.threads_px);
    // a failed call: what happened, and the choice the prototype offers for it
    if let Some((head, why)) = fail_text(&s.ui.screen) {
        let mut acts = row().gap(8.0).w_full();
        for ch in fail_choices(&s.ui.screen) {
            let (key, label, primary, a) = match ch {
                FailChoice::Discard => ("fail-discard", "Descartar", false, Action::Discard),
                FailChoice::Mailbox => ("fail-mailbox", "Caixa postal", true, Action::KeepInMailbox),
                FailChoice::Cancel => ("fail-cancel", "Cancelar", false, Action::Close),
                FailChoice::SeeConns => ("fail-conns", "Ver conexões", true, Action::Tab(Tab::Conns)),
                FailChoice::Close => ("fail-close", "Fechar", true, Action::Close),
            };
            acts = acts.child(button(key, label, primary).grow(1.0).on_press(move |s: &mut State| s.act(a.clone())));
        }
        return boxed(s, col().items_center().h_full()
            .child(threads)
            .child(title(head).align(Align::Center).max_lines(2).mt(14.0))
            .child(small(why).align(Align::Center).mt(6.0))
            .child(el().grow(1.0))
            .child(acts));
    }
    let (head, status) = match state {
        Calling => (format!("Chamando {}…", local_part(peer)), "Entregue · na tela".to_string()),
        Delivered => (format!("Chamando {}…", local_part(peer)), "✓ entregue · na tela".to_string()),
        OnScreen { remaining_ms } => (format!("{} está vendo", local_part(peer)), format!("{} s para aceitar", remaining_ms / 1000)),
        _ => (local_part(peer).to_string(), String::new()),
    };
    boxed(s, col().items_center()
        .child(threads)
        .child(title(head).align(Align::Center).max_lines(1).mt(14.0)).child(line(peer.to_string(), type_::LABEL, grey()).mt(6.0)).child(small(status).mt(6.0)))
}

/// The code entry: six rounded cells showing the typed digits, the next empty cell outlined in blue, under a
/// transparent input of the same size that takes clicks, typing, pasting and deleting; `input` is that input.
fn code_cells(s: &State, input: El) -> El {
    let digits: Vec<String> = s.code.text.chars().filter(char::is_ascii_digit).take(6).map(String::from).collect();
    let mut cells = row().gap(8.0).w_full().center();
    for i in 0..6 {
        let next = i == digits.len();
        cells = cells.child(el().size(38.0, 48.0).radius(10.0).fill(Color::WHITE.alpha(0.06))
            .border(1.5, if next { blue() } else { Color::WHITE.alpha(0.12) }).center()
            .child(text(digits.get(i).cloned().unwrap_or_default()).font(type_::TITLE).color(Color::WHITE)));
    }
    el().w_full().h(48.0).child(cells).child(input.absolute(0.0, 0.0).w_full().h(48.0))
}

/// The sign-in box: the e-mail step, or the code step, which names the address the code went to, takes the
/// 6 digits in `code_cells`, sends them by itself once all 6 are typed, and offers to change the e-mail.
fn login(s: &State, step: LoginStep, email: &str, error: Option<&str>) -> El {
    let code = |s: &mut State| { let c = s.code.text.clone(); s.act(Action::LoginCode(c)) };
    let mut b = match step {
        LoginStep::Email => col().gap(10.0).child(title("Entrar")).child(small("Use o e-mail do trabalho"))
            .child(text_input(&s.email, type_::BODY).key("email").single_line().color(Color::WHITE).placeholder("voce@empresa.com", grey())
                .on_edit(|s: &mut State| &mut s.email).on_submit(|s: &mut State, _| { let e = s.email.text.clone(); s.act(Action::LoginEmail(e)) }))
            .child(button("login-next", "Enviar código", true).on_press(|s: &mut State| { let e = s.email.text.clone(); s.act(Action::LoginEmail(e)) }))
            .child(text("Procurar o Handoff na rede").key("find-relays").font(type_::LABEL).color(blue()).on_press(|s: &mut State| s.act(Action::FindRelays))),
        LoginStep::Code => col().gap(10.0).child(title("Confira seu e-mail"))
            .child(small("Mandamos um código de 6 dígitos para"))
            .child(line(email.to_string(), type_::BODY, Color::WHITE))
            .child(code_cells(s, text_input(&s.code, type_::TITLE).key("code").single_line().autofocus()
                .color(Color::WHITE.alpha(0.0)).caret(Color::WHITE.alpha(0.0), Color::WHITE.alpha(0.0))
                .on_edit(|s: &mut State| &mut s.code)
                .on_input_change(|s: &mut State, _| { let c = s.code.text.trim().to_string(); if c.len() == 6 && c.chars().all(|x| x.is_ascii_digit()) { s.act(Action::LoginCode(c)) } })
                .on_submit(move |s: &mut State, _| code(s))))
            .child(button("login-next", "Entrar", true).on_press(code))
            .child(text("Usar outro e-mail").key("login-back").font(type_::LABEL).color(blue()).on_press(|s: &mut State| s.act(Action::LoginBack))),
    };
    if let Some(e) = error { b = b.child(text(e.to_string()).key("login-error").font(type_::LABEL).color(red())); }
    boxed(s, b)
}

fn compose(s: &State, files: &[String], note: &str, to: &str, error: Option<&str>) -> El {
    // the black hole is the drop target: what lands there spins in and is gone
    let drop = el().key("drop").size(176.0, 176.0).pixels(&s.fx.hole_px)
        .on_drop_files(|s: &mut State, f: &[std::path::PathBuf], _| { let p = f.iter().map(|x| x.display().to_string()).collect(); s.act(Action::AddFiles(p)) });
    let hint = match files.len() {
        0 => small("Arraste arquivos ou escreva"),
        1 => small("1 arquivo").color(c("#64D2FF")),
        n => small(format!("{n} arquivos")).color(c("#64D2FF")),
    };
    // the files as chips, two at most and "+n" for the rest
    let mut chips = row().gap(6.0).center();
    for f in files.iter().take(2) {
        chips = chips.child(row().h(26.0).px(10.0).radius(13.0).fill(Color::WHITE.alpha(0.08)).center_y()
            .child(line(f.rsplit(['\\', '/']).next().unwrap_or(f).to_string(), type_::LABEL, c("#EBEBF5").alpha(0.8)).max_w(110.0)));
    }
    if files.len() > 2 { chips = chips.child(small(format!("+{}", files.len() - 2))) }
    let ready = !files.is_empty() || !note.trim().is_empty();
    // step one of the prototype: what to send; the recipient comes next ("Escolher contato")
    let label = if to.is_empty() { "Escolher contato".to_string() } else { format!("Enviar para {}", trayui::contacts::display_name(to)) };
    let go = el().key("send").h(38.0).w_full().radius(19.0).fill(if ready { blue() } else { blue().alpha(0.35) }).center()
        .child(text(label).font(type_::BODY).color(if ready { Color::WHITE } else { Color::WHITE.alpha(0.5) }))
        .on_press(|s: &mut State| s.act(Action::ChooseContact));
    let mut b = col().gap(8.0)
        .child(col().w_full().items_center().gap(4.0).child(drop).child(hint))
        .child(chips.w_full())
        .child(field(text_input(&s.note, type_::BODY).key("note").w_full().h(40.0).color(Color::WHITE).placeholder("O que você quer passar adiante?", grey())
            .on_edit(|s: &mut State| &mut s.note).on_input_change(|s: &mut State, _| { let n = s.note.text.clone(); s.act(Action::Note(n)) })))
        .child(go);
    if let Some(e) = error { b = b.child(text(e.to_string()).key("compose-error").font(type_::LABEL).color(red())); }
    boxed(s, b)
}

/// An iOS-style switch: green with the knob right when on.
fn switch(key: &str, on: bool) -> El {
    let track = row().key(key).w(38.0).h(22.0).radius(11.0).padding(2.0).center_y()
        .fill(if on { green() } else { Color::WHITE.alpha(0.16) });
    let track = if on { track.justify_end() } else { track };
    track.child(el().size(18.0, 18.0).radius(9.0).fill(Color::WHITE))
}

/// The prototype's settings: who you are, colour, do not disturb, and this network's relay.
fn settings(s: &State) -> El {
    use trayui::ui::HostState;
    let dnd = s.ui.dnd;
    let visible = s.ui.visible;
    let paused = s.ui.paused;
    let label = |t: &str| text(t.to_string()).font(type_::BODY).color(Color::WHITE).grow(1.0);
    let mut b = col().gap(12.0)
        .child(row().gap(8.0).center_y()
            .child(line(s.ui.email.clone().unwrap_or_default(), type_::BODY, Color::WHITE).grow(1.0))
            .child(text("Sair").key("signout").font(type_::BODY).color(red()).on_press(|s: &mut State| s.act(Action::MenuSignOut))))
        .child(row().gap(10.0).center_y().child(label("Cor")).children(HUES.iter().map(|&(h, name)| {
            let on = (s.ui.hue - h).abs() < 0.5;
            // the chosen colour gets a white ring
            el().key(&format!("hue-{name}")).size(22.0, 22.0).radius(11.0).fill({ let [r, g, b] = trayui::fx::hsl(h, 1.0, 0.56); c(&format!("#{r:02x}{g:02x}{b:02x}")) })
                .border(if on { 2.0 } else { 0.0 }, Color::WHITE)
                .on_press(move |s: &mut State| s.act(Action::SetHue(h)))
        })))
        .child(row().center_y().child(label("Não perturbe")).child(switch("dnd", dnd).on_press(move |s: &mut State| s.act(Action::SetDnd(!dnd)))))
        .child(row().center_y().gap(8.0).child(label("Aparecer nas sugestões da empresa").wrap().shrink())
            .child(switch("visible", visible).on_press(move |s: &mut State| s.act(Action::SetVisible(!visible)))))
        .child(row().center_y().gap(8.0).child(label("Pausar mensagens para os chats").wrap().shrink())
            .child(switch("paused", paused).on_press(move |s: &mut State| s.act(Action::SetPaused(!paused)))))
        .child(small(if paused { "Pausado: o que chegar fica na caixa postal." } else { "Compare o código de cada conexão com o da outra pessoa: iguais, ninguém no meio." }));
    // this network's relay: friends install from it and log in with the codes shown here
    let hosting = matches!(s.ui.host, HostState::Starting | HostState::On { .. });
    b = b.child(el().w_full().h(0.5).fill(Color::WHITE.alpha(0.1)))
        .child(row().center_y().child(label("Hospedar o relay desta rede")).child(switch("host", hosting).on_press(move |s: &mut State| s.act(Action::SetHost(!hosting)))));
    match &s.ui.host {
        HostState::Off => b = b.child(small("Ligue num PC da rede para os amigos instalarem e entrarem por ele.")),
        HostState::Starting => b = b.child(small("Iniciando…")),
        HostState::Failed(why) => b = b.child(text(why.clone()).key("host-error").font(type_::LABEL).color(red()).wrap()),
        HostState::On { url } => {
            let inv = trayui::host::invite(url);
            b = b.child(line(url.clone(), type_::LABEL, grey()))
                .child(button("invite", "Copiar convite", true).w_full().on_press_tx(move |s: &mut State, tx| { tx.copy(inv.clone()); s.act(Action::Copied("Convite copiado".into())) }));
            let mut codes = col().gap(2.0).child(text("Códigos de entrada").font(type_::LABEL).color(c("#EBEBF5").alpha(0.36)));
            if s.codes.is_empty() { codes = codes.child(small("Nenhum nos últimos 10 min.")) }
            for (i, (email, code)) in s.codes.iter().enumerate() {
                codes = codes.child(row().key(&format!("code-{i}")).gap(8.0).center_y()
                    .child(line(email.clone(), type_::LABEL, grey()).grow(1.0))
                    .child(text(code.clone()).font(type_::BODY).color(Color::WHITE)));
            }
            b = b.child(codes);
        }
    }
    boxed(s, b.child(el().w_full().h(0.5).fill(Color::WHITE.alpha(0.1))).child(version(s)))
}

/// A small rounded tag: `label` in `color` over a faint fill of the same colour.
fn pill(label: &str, color: Color) -> El {
    el().px(8.0).py(2.0).radius(9.0).fill(color.alpha(0.16)).child(text(label.to_string()).font(type_::LABEL).color(color))
}

/// The settings' version section, as the approved proposal: up to date with "Buscar atualização",
/// a newer version with "Atualizar agora", the update running with a moving bar, or why the
/// relay could not be asked with "Tentar de novo".
fn version(s: &State) -> El {
    use trayui::ui::UpdateState::*;
    let head = |label: &str, tag: Option<El>| { let r = row().center_y().child(text(label.to_string()).font(type_::BODY).color(Color::WHITE).grow(1.0)); match tag { Some(t) => r.child(t), None => r } };
    let link = |key: &str, label: &str| text(label.to_string()).key(key).font(type_::LABEL).color(blue()).on_press(|s: &mut State| s.act(Action::CheckUpdate));
    let col_ = col().gap(6.0);
    match &s.ui.update {
        Unknown | Checking => col_.child(head("Versão", None)).child(small("Verificando no relay…")),
        Current { checked_at } => {
            let min = ((s.now() - checked_at) / 60.0).floor() as i64;
            let when = if min < 1 { "agora".to_string() } else if min < 60 { format!("há {min} min") } else { format!("há {} h", min / 60) };
            col_.child(head("Versão", Some(pill("Em dia", green()))))
                .child(row().gap(8.0).center_y().child(small(format!("Igual à do relay · verificado {when}")).grow(1.0).shrink()).child(link("update-check", "Buscar atualização")))
        }
        Available => col_.child(head("Versão", Some(pill("Nova versão", c("#64A8FF")))))
            .child(small("O relay tem uma versão mais nova. O Handoff fecha, baixa o que mudou e abre de novo em uns 10 s. Suas conexões continuam."))
            .child(button("update-go", "Atualizar agora", true).w_full().on_press(|s: &mut State| s.act(Action::StartUpdate))),
        Updating => {
            let k = ((s.now() * 1.6).sin() * 0.5 + 0.5) as f32;
            col_.child(head("Atualizando…", None))
                .child(row().w_full().h(4.0).radius(2.0).fill(Color::WHITE.alpha(0.12))
                    .child(el().w(70.0 + 150.0 * k).h(4.0).radius(2.0).fill(blue())))
                .child(small("Baixando do relay. A bolinha some por alguns segundos e volta sozinha."))
        }
        Failed(why) => col_.child(head("Versão", None))
            .child(text(why.clone()).key("update-error").font(type_::LABEL).color(red()).wrap())
            .child(link("update-retry", "Tentar de novo")),
    }
}

/// The right-click menu: one row per item, as the prototype's.
fn menu(s: &State) -> El {
    let item = |key: &str, ic: &'static rune::Icon, label: &str, color: Color, a: Action| row().key(key).h(32.0).px(10.0).gap(10.0).radius(8.0).center_y()
        .child(rune::icon(ic, 16.0).color(if color == Color::WHITE { c("#EBEBF5").alpha(0.7) } else { color }))
        .child(text(label.to_string()).font(type_::BODY).color(color))
        .on_press(move |s: &mut State| s.act(a.clone()));
    let items = match &s.ui.email {
        Some(email) => col().gap(2.0)
            .child(line(email.clone(), type_::LABEL, c("#EBEBF5").alpha(0.45)).px(10.0).py(6.0))
            .child(item("menu-send", &crate::icons::SEND, "Novo envio", Color::WHITE, Action::MenuNewSend))
            .child(item("menu-contacts", &crate::icons::PEOPLE, "Contatos", Color::WHITE, Action::MenuContacts))
            .children((s.ui.update == trayui::ui::UpdateState::Available).then(|| item("menu-update", &crate::icons::DOWNLOAD, "Atualizar o Handoff", Color::WHITE, Action::StartUpdate)
                .child(el().grow(1.0)).child(el().size(7.0, 7.0).radius(3.5).fill(blue()))))
            .child(item("menu-settings", &crate::icons::GEAR, "Configurações", Color::WHITE, Action::MenuSettings))
            .child(row().key("menu-prompt").h(32.0).px(10.0).gap(10.0).radius(8.0).center_y()
                .child(rune::icon(&crate::icons::COPY, 16.0).color(c("#EBEBF5").alpha(0.7)))
                .child(text("Instruções para a IA").font(type_::BODY).color(Color::WHITE))
                .on_press_tx({ let p = local::prompt::ai_prompt(email, &crate::cli_path()); move |s: &mut State, tx| { tx.copy(p.clone()); s.act(Action::Copied("Instruções copiadas".into())) } }))
            .child(el().w_full().px(10.0).child(el().w_full().h(0.5).fill(Color::WHITE.alpha(0.12))))
            .child(item("menu-out", &crate::icons::OUT, "Sair da conta", Color::WHITE, Action::MenuSignOut)),
        None => col().gap(2.0).child(item("menu-in", &crate::icons::OUT, "Entrar", Color::WHITE, Action::MenuSignIn))
            .child(el().w_full().px(10.0).child(el().w_full().h(0.5).fill(Color::WHITE.alpha(0.12)))),
    };
    let items = items.child(row().key("menu-quit").h(32.0).px(10.0).gap(10.0).radius(8.0).center_y()
        .child(rune::icon(&crate::icons::POWER, 16.0).color(red()))
        .child(text("Fechar o Handoff").font(type_::BODY).color(red()))
        .on_press(|s: &mut State| s.quit()));
    boxed(s, items)
}

/// The prototype's contact list: a search line, sections, and rows with an orb, the name, the
/// address and a star. Picking a row sends the draft (from "Escolher contato") or starts a send.
fn contacts(s: &State, query: &str, sel: usize, sending: bool) -> El {
    let search = row().gap(8.0).center_y().px(10.0).pb(12.0)
        .child(rune::icon(&crate::icons::SEARCH, 15.0).color(c("#EBEBF5").alpha(0.45)))
        .child(text_input(&s.who, type_::BODY).key("who").single_line().grow(1.0).color(Color::WHITE)
            .placeholder(if sending { "Para: nome ou e-mail" } else { "Buscar contato" }, grey())
            .on_edit(|s: &mut State| &mut s.who)
            .on_input_change(|s: &mut State, _| { let q = s.who.text.clone(); s.act(Action::ContactQuery(q)) })
            .on_submit(|s: &mut State, _| { if let Screen::Contacts { sel, .. } = s.ui.screen { s.act(Action::ContactPick(sel)) } }));
    let mut list = col().gap(0.0);
    let mut i = 0usize;
    for (label, rows) in s.ui.contacts.sections(query, &s.ui.people) {
        if rows.is_empty() { continue }
        list = list.child(text(label).font(type_::LABEL).color(c("#EBEBF5").alpha(0.36)).px(10.0).pt(10.0).pb(4.0));
        for r in rows {
            let idx = i;
            let star = r.email.clone();
            let name = if r.invite { format!("Convidar {}", r.email) } else { trayui::contacts::display_name(&r.email).to_string() };
            let sub = if r.invite { "recebe um convite por e-mail".to_string() } else { r.email.clone() };
            let mut li = row().key(&format!("contact-{idx}")).h(44.0).px(10.0).gap(10.0).radius(12.0).center_y()
                .fill(if idx == sel { Color::WHITE.alpha(0.08) } else { Color::TRANSPARENT })
                .child(orb_with_status(s, &r.email, r.online))
                .child(col().grow(1.0).shrink().child(line(name, type_::BODY, Color::WHITE)).child(line(sub, type_::LABEL, c("#EBEBF5").alpha(0.36))))
                .on_press(move |s: &mut State| s.act(Action::ContactPick(idx)));
            if !r.invite {
                li = li.child(el().key(&format!("star-{idx}")).size(28.0, 28.0).radius(14.0).center()
                    .child(rune::icon(if r.fav { &crate::icons::STAR_ON } else { &crate::icons::STAR }, 15.0).color(if r.fav { c("#FFD60A") } else { c("#EBEBF5").alpha(0.28) }))
                    .on_press(move |s: &mut State| s.act(Action::ToggleFav(star.clone()))));
            }
            list = list.child(li);
            i += 1;
        }
    }
    if i == 0 { list = list.child(text("Ninguém encontrado. Digite o e-mail completo.").font(type_::LABEL).color(c("#EBEBF5").alpha(0.36)).wrap().px(10.0).py(12.0)) }
    boxed(s, col().child(search).child(el().w_full().h(0.5).fill(Color::WHITE.alpha(0.1))).child(list))
}
