//! The prototype's icons (24×24 line drawings), tinted by each element's `.color()`.
use rune::Icon;

macro_rules! line_icon {
    ($id:ident, $name:literal, $width:literal, $body:literal) => {
        pub static $id: Icon = Icon { name: $name, view: 24.0, body: concat!(r#"<g fill="none" stroke="currentColor" stroke-width=""#, $width, r#"" stroke-linecap="round" stroke-linejoin="round">"#, $body, "</g>") };
    };
}

line_icon!(SEND, "handoff-send", "1.6", r#"<path d="M12 19V5M5 12l7-7 7 7"/>"#);
line_icon!(PEOPLE, "handoff-people", "1.6", r#"<circle cx="9" cy="8" r="3.2"/><path d="M3.5 19c.8-3 3-4.5 5.5-4.5s4.7 1.5 5.5 4.5M16 5.5a3 3 0 0 1 0 5.6M18 14.6c1.4.6 2.3 2 2.6 4"/>"#);
line_icon!(GEAR, "handoff-gear", "1.6", r#"<circle cx="12" cy="12" r="3"/><path d="M19 12a7 7 0 0 0-.1-1.2l2-1.5-2-3.4-2.3.9a7 7 0 0 0-2-1.2L14.2 3h-4l-.4 2.6a7 7 0 0 0-2 1.2l-2.3-.9-2 3.4 2 1.5a7 7 0 0 0 0 2.4l-2 1.5 2 3.4 2.3-.9a7 7 0 0 0 2 1.2l.4 2.6h4l.4-2.6a7 7 0 0 0 2-1.2l2.3.9 2-3.4-2-1.5c.1-.4.1-.8.1-1.2z"/>"#);
line_icon!(DOWNLOAD, "handoff-download", "1.6", r#"<path d="M12 4v11M7 10l5 5 5-5M5 20h14"/>"#);
line_icon!(OUT, "handoff-out", "1.6", r#"<path d="M15 5h3a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1h-3M10 16l-4-4 4-4M6 12h10"/>"#);
line_icon!(POWER, "handoff-power", "1.7", r#"<path d="M12 3v8"/><path d="M6.4 6.6a8 8 0 1 0 11.2 0"/>"#);
line_icon!(COPY, "handoff-copy", "1.6", r#"<rect x="8" y="8" width="12" height="12" rx="2"/><path d="M16 8V5a1 1 0 0 0-1-1H5a1 1 0 0 0-1 1v10a1 1 0 0 0 1 1h3"/>"#);
line_icon!(LINK, "handoff-link", "1.9", r#"<path d="M9 15l6-6"/><path d="M11 6l.46-.54a5 5 0 0 1 7.07 7.08l-.53.46"/><path d="M13 18l-.4.53a5.07 5.07 0 0 1-7.13 0 4.97 4.97 0 0 1 0-7.07l.53-.46"/>"#);
// the link split in two, its middle gone: ending a connection
line_icon!(LINK_BROKEN, "handoff-link-broken", "1.9", r#"<g transform="translate(2.5 -2.5)"><path d="M11 6l.46-.54a5 5 0 0 1 7.07 7.08l-.53.46"/></g><g transform="translate(-2.5 2.5)"><path d="M13 18l-.4.53a5.07 5.07 0 0 1-7.13 0 4.97 4.97 0 0 1 0-7.07l.53-.46"/></g>"#);
line_icon!(TRASH, "handoff-trash", "1.7", r#"<path d="M4 7h16M10 11v6M14 11v6M5 7l1 12a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2l1-12M9 7V4h6v3"/>"#);
line_icon!(STAR, "handoff-star", "1.6", r#"<path d="m12 3.5 2.6 5.4 5.9.8-4.3 4.1 1 5.8L12 16.8l-5.2 2.8 1-5.8-4.3-4.1 5.9-.8z"/>"#);
pub static STAR_ON: Icon = Icon { name: "handoff-star-on", view: 24.0, body: r#"<path d="m12 3.5 2.6 5.4 5.9.8-4.3 4.1 1 5.8L12 16.8l-5.2 2.8 1-5.8-4.3-4.1 5.9-.8z" fill="currentColor" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/>"# };
line_icon!(SEARCH, "handoff-search", "2", r#"<circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/>"#);
