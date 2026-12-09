//! Rendering: every screen of the wizard.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Margin, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Clear, HighlightSpacing, List, ListItem, ListState, Padding, Paragraph, Row, Table,
    TableState, Wrap,
};

use crate::anim::{self, Scene};
use crate::app::{App, Mode, Screen};
use crate::inspect::{Detail, Item};
use crate::docker;
use crate::services::{CUSTOM_TAG, Field, FieldKind};

const ACCENT: Color = Color::Rgb(36, 150, 237); // Docker blue
const ACCENT2: Color = Color::Rgb(180, 140, 255);
const OK: Color = Color::Rgb(80, 200, 120);
const WARN: Color = Color::Rgb(240, 180, 60);
const ERR: Color = Color::Rgb(240, 85, 85);
const FG: Color = Color::Rgb(222, 225, 232);
const DIM: Color = Color::Rgb(115, 122, 140);
const BORDER: Color = Color::Rgb(62, 68, 85);
const SEL_BG: Color = Color::Rgb(38, 46, 64);

pub fn draw(f: &mut Frame, app: &App) {
    let [header, body, footer] =
        Layout::vertical([Constraint::Length(2), Constraint::Min(5), Constraint::Length(1)]).areas(f.area());
    draw_header(f, header, app);
    let body = body.inner(Margin { horizontal: 1, vertical: 0 });
    match app.screen {
        Screen::Services => draw_services(f, body, app),
        Screen::Question => draw_question(f, body, app),
        Screen::Review => draw_review(f, body, app),
        Screen::Inspect => draw_inspect(f, body, app),
    }
    draw_footer(f, footer, app);
    if app.quit_prompt {
        draw_quit(f);
    }
    if let Some(name) = &app.remove_prompt {
        draw_remove(f, name);
    }
    if app.help {
        draw_help(f, app);
    }
}

/// The `?` keymap overlay: sections flow into as many columns as fit, and
/// scroll together when they still don't.
fn draw_help(f: &mut Frame, app: &App) {
    use crate::keys::{SECTIONS, key_width};
    let full = f.area();
    let area = Rect::new(full.x + 2, full.y + 1, full.width.saturating_sub(4), full.height.saturating_sub(2));
    f.render_widget(Clear, area);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .title(Span::styled(" Keymap ", Style::new().fg(ACCENT).bold()))
        .title_bottom(
            Line::from(vec![
                Span::styled(" j/k ", Style::new().fg(FG).bold()),
                Span::styled("scroll   ", Style::new().fg(DIM)),
                Span::styled("any other key ", Style::new().fg(FG).bold()),
                Span::styled("close   ", Style::new().fg(DIM)),
                Span::styled("super-docker keys ", Style::new().fg(FG).bold()),
                Span::styled("prints this ", Style::new().fg(DIM)),
            ])
            .right_aligned(),
        )
        .padding(Padding::new(2, 2, 1, 0));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let kw = key_width();
    let sections: Vec<Vec<Line>> = SECTIONS
        .iter()
        .map(|s| {
            let mut lines = vec![Line::from(Span::styled(s.title, Style::new().fg(ACCENT).bold()))];
            for (k, what) in s.keys {
                lines.push(Line::from(vec![
                    Span::styled(format!("  {k:<kw$}  "), Style::new().fg(FG).bold()),
                    Span::styled(*what, Style::new().fg(DIM)),
                ]));
            }
            lines.push(Line::default());
            lines
        })
        .collect();
    let widest = sections.iter().flatten().map(Line::width).max().unwrap_or(40) as u16 + 3;
    let ncols = (inner.width / widest).clamp(1, SECTIONS.len() as u16) as usize;
    let total: usize = sections.iter().map(Vec::len).sum();
    let target = total.div_ceil(ncols).max(inner.height as usize);
    let mut cols: Vec<Vec<Line>> = vec![vec![]];
    for sec in sections {
        let n = cols.len();
        let cur = &mut cols[n - 1];
        if !cur.is_empty() && cur.len() + sec.len() > target && n < ncols {
            cols.push(sec);
        } else {
            cur.extend(sec);
        }
    }
    let tallest = cols.iter().map(Vec::len).max().unwrap_or(0) as u16;
    let max = tallest.saturating_sub(inner.height);
    app.help_max.set(max);
    let scroll = app.help_scroll.min(max);
    let areas = Layout::horizontal(vec![Constraint::Length(widest); cols.len()]).split(inner);
    for (col, a) in cols.into_iter().zip(areas.iter()) {
        f.render_widget(Paragraph::new(col).scroll((scroll, 0)), *a);
    }
}

fn panel<'a>(title: impl Into<String>, color: Color) -> Block<'a> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(BORDER))
        .title(Span::styled(title.into(), Style::new().fg(color).bold()))
}

fn mask(s: &str) -> String {
    "•".repeat(s.chars().count().clamp(6, 12))
}

fn shown_value(field: &Field, v: &str, reveal: bool) -> String {
    if v.is_empty() {
        "—".into()
    } else if field.is_secret() && !reveal {
        mask(v)
    } else {
        v.to_string()
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

// ------------------------------------------------------------------ chrome

fn draw_header(f: &mut Frame, area: Rect, app: &App) {
    let block = Block::new().borders(Borders::BOTTOM).border_style(Style::new().fg(BORDER));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let title = Line::from(vec![
        Span::styled(" ◆ ", Style::new().fg(ACCENT).bold()),
        Span::styled("super", Style::new().fg(FG).bold()),
        Span::styled("-docker", Style::new().fg(ACCENT).bold()),
        Span::styled("   spin up dev services in seconds", Style::new().fg(DIM)),
    ]);
    f.render_widget(Paragraph::new(title), inner);

    let mut status = vec![];
    if app.dry_run {
        status.push(Span::styled(" DRY RUN ", Style::new().fg(Color::Black).bg(WARN).bold()));
        status.push(Span::raw("  "));
    }
    match &app.docker.version {
        Some(v) => {
            status.push(Span::styled("● ", OK));
            status.push(Span::styled(format!("docker {v} "), DIM));
        }
        None => {
            status.push(Span::styled("● ", ERR));
            status.push(Span::styled("docker unreachable ", DIM));
        }
    }
    f.render_widget(Paragraph::new(Line::from(status)).alignment(Alignment::Right), inner);
}

fn draw_footer(f: &mut Frame, area: Rect, app: &App) {
    let (badge, color, hints): (&str, Color, Vec<(&str, &str)>) = match app.screen {
        Screen::Services => match app.selected_container() {
            Some(c) => (
                "CONTAINER",
                OK,
                vec![
                    ("↵", if c.running { "open" } else { "start + open" }),
                    ("i", "inspect"),
                    ("y", "copy URL"),
                    ("s", "shell"),
                    ("L", "logs"),
                    ("S", if c.running { "stop" } else { "start" }),
                    ("R", "restart"),
                    ("dd", "remove"),
                    ("a", if app.show_stopped { "hide stopped" } else { "show stopped" }),
                    ("tab", "services"),
                    ("?", "keys"),
                    ("q", "quit"),
                ],
            ),
            None => (
                "SERVICES",
                ACCENT,
                vec![
                    ("j/k", "move"),
                    ("1-9", "jump"),
                    ("↵/l", "set up"),
                    ("tab", "containers"),
                    ("a", if app.show_stopped { "hide stopped" } else { "show stopped" }),
                    ("?", "keys"),
                    ("q", "quit"),
                ],
            ),
        },
        Screen::Inspect => (
            "INSPECT",
            OK,
            vec![
                ("y", "copy URL"),
                ("1-9", "copy row"),
                ("tab/p", if app.reveal { "hide secrets" } else { "show secrets" }),
                ("j/k", "scroll"),
                ("^d/^u", "page"),
                ("gg/G", "top/bottom"),
                ("r", "reload"),
                ("esc/h", "back"),
                ("?", "keys"),
                ("q", "quit"),
            ],
        ),
        Screen::Review => (
            "REVIEW",
            OK,
            vec![
                ("↵", if app.dry_run { "print command" } else { "launch" }),
                ("c", "save compose file"),
                ("j/k", "move"),
                ("e", "edit"),
                ("tab", "reveal secrets"),
                ("esc", "back"),
                ("?", "keys"),
                ("q", "quit"),
            ],
        ),
        Screen::Question => match &app.current_field().kind {
            FieldKind::Select(_) => (
                "SELECT",
                ACCENT,
                vec![("j/k", "move"), ("1-9", "pick"), ("↵/l", "choose"), ("h/esc", "back"), ("?", "keys"), ("q", "quit")],
            ),
            FieldKind::Confirm => (
                "CONFIRM",
                ACCENT,
                vec![("y/n", "answer"), ("h/l", "toggle"), ("↵", "confirm"), ("k/esc", "back"), ("?", "keys"), ("q", "quit")],
            ),
            _ if app.mode == Mode::Insert => {
                let mut h = vec![("↵", "next"), ("esc", "normal mode"), ("tab", "use default"), ("↑", "back"), ("^w/^u", "delete")];
                if app.current_field().is_secret() {
                    h.push(("^r", "reveal"));
                }
                ("INSERT", ACCENT, h)
            }
            _ => {
                let mut h = vec![
                    ("i/a/A", "insert"),
                    ("h/l/w/b", "move"),
                    ("x/dd/cc", "edit"),
                    ("j/↵", "next"),
                    ("k", "back"),
                    ("?", "keys"),
                    ("q", "quit"),
                ];
                if app.current_field().is_secret() {
                    h.push(("^r", "reveal"));
                }
                ("NORMAL", ACCENT2, h)
            }
        },
    };
    let mut spans = vec![
        Span::styled(format!(" {badge} "), Style::new().fg(Color::Black).bg(color).bold()),
        Span::raw("  "),
    ];
    for (key, desc) in hints {
        spans.push(Span::styled(key, Style::new().fg(FG).bold()));
        spans.push(Span::styled(format!(" {desc}   "), Style::new().fg(DIM)));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn draw_quit(f: &mut Frame) {
    let area = centered(f.area(), 46, 6);
    f.render_widget(Clear, area);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ERR))
        .title(Span::styled(" Quit ", Style::new().fg(ERR).bold()))
        .padding(Padding::vertical(1));
    let text = vec![
        Line::from(Span::styled("Quit super-docker? Nothing will be started.", Style::new().fg(FG))),
        Line::from(vec![
            Span::styled("y", Style::new().fg(ERR).bold()),
            Span::styled(" quit    ", Style::new().fg(DIM)),
            Span::styled("any key", Style::new().fg(FG).bold()),
            Span::styled(" stay", Style::new().fg(DIM)),
        ]),
    ];
    f.render_widget(Paragraph::new(text).alignment(Alignment::Center).block(block), area);
}

fn draw_remove(f: &mut Frame, name: &str) {
    let width = (name.chars().count() as u16 + 36).max(48);
    let area = centered(f.area(), width, 7);
    f.render_widget(Clear, area);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ERR))
        .title(Span::styled(" Remove container ", Style::new().fg(ERR).bold()))
        .padding(Padding::vertical(1));
    let text = vec![
        Line::from(vec![
            Span::styled("Remove ", Style::new().fg(FG)),
            Span::styled(name.to_string(), Style::new().fg(FG).bold()),
            Span::styled("? Named volumes are kept.", Style::new().fg(FG)),
        ]),
        Line::default(),
        Line::from(vec![
            Span::styled("y", Style::new().fg(ERR).bold()),
            Span::styled(" remove    ", Style::new().fg(DIM)),
            Span::styled("any key", Style::new().fg(FG).bold()),
            Span::styled(" keep", Style::new().fg(DIM)),
        ]),
    ];
    f.render_widget(Paragraph::new(text).alignment(Alignment::Center).block(block), area);
}

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h)
}

// ------------------------------------------------------------------ service picker

fn draw_services(f: &mut Frame, area: Rect, app: &App) {
    let [left, right] = Layout::horizontal([Constraint::Length(38), Constraint::Min(20)]).spacing(1).areas(area);
    let services_h = app.services.len() as u16 + 4;
    let [top, bottom] = Layout::vertical([Constraint::Length(services_h), Constraint::Min(5)]).areas(left);

    let items: Vec<ListItem> = app
        .services
        .iter()
        .enumerate()
        .map(|(i, s)| {
            ListItem::new(Line::from(vec![
                Span::styled(format!("{:>2} ", i + 1), Style::new().fg(DIM)),
                Span::styled("● ", Style::new().fg(s.color)),
                Span::styled(s.name, Style::new().fg(FG).bold()),
            ]))
        })
        .collect();
    let list = List::new(items)
        .block(panel(" New service ", if app.in_containers { DIM } else { ACCENT }).padding(Padding::vertical(1)))
        .highlight_style(Style::new().bg(SEL_BG))
        .highlight_symbol(" ▌ ")
        .highlight_spacing(HighlightSpacing::Always)
        .repeat_highlight_symbol(false);
    let sel = (!app.in_containers).then_some(app.service_cursor);
    let mut state = ListState::default().with_selected(sel);
    f.render_stateful_widget(list, top, &mut state);

    draw_container_list(f, bottom, app);

    if let Some(c) = app.selected_container() {
        draw_container_details(f, right, app, c);
        return;
    }

    let s = &app.services[app.service_cursor];
    let kv = |k: &str, v: String| {
        Line::from(vec![Span::styled(format!("{k:<10}"), Style::new().fg(DIM)), Span::styled(v, Style::new().fg(FG))])
    };
    let mut lines = vec![
        Line::from(Span::styled(s.name, Style::new().fg(s.color).bold().add_modifier(Modifier::UNDERLINED))),
        Line::from(Span::styled(s.tagline, Style::new().fg(DIM).italic())),
        Line::default(),
        kv("Image", s.image.to_string()),
        kv("Tags", s.versions.join("  ")),
        kv(
            "Ports",
            s.ports.iter().map(|p| p.container.to_string()).collect::<Vec<_>>().join(", "),
        ),
        kv("Storage", if s.data_dir.is_some() { "named volume (optional)".into() } else { "in-memory".into() }),
        Line::default(),
        Line::from(Span::styled("You'll be asked about", Style::new().fg(FG).bold())),
    ];
    for q in s.questions().iter().filter(|q| q.when.is_none()) {
        lines.push(Line::from(vec![
            Span::styled("  › ", Style::new().fg(s.color)),
            Span::styled(q.label.clone(), Style::new().fg(FG)),
        ]));
    }
    let block = panel(" Details ", ACCENT).padding(Padding::new(2, 2, 1, 0));
    let anim_area = below(block.inner(right), &lines);
    f.render_widget(Paragraph::new(lines).block(block).wrap(Wrap { trim: false }), right);
    anim::draw(f.buffer_mut(), anim_area, Scene::of(Some(s.id)), s.color, app.tick, true);
}

/// The free part of a details panel under its text (counting wrapped lines).
fn below(inner: Rect, lines: &[Line]) -> Rect {
    let w = inner.width.max(1) as usize;
    let used: usize = lines.iter().map(|l| l.width().div_ceil(w).max(1)).sum();
    let top = used as u16 + 2;
    Rect { y: inner.y + top, height: inner.height.saturating_sub(top + 1), ..inner }
}

fn draw_container_list(f: &mut Frame, area: Rect, app: &App) {
    let shown = app.shown_containers();
    let running = app.containers.iter().filter(|c| c.running).count();
    let title = if app.show_stopped {
        format!(" Containers · {running} running, {} stopped ", app.containers.len() - running)
    } else {
        format!(" Containers · {running} running ")
    };
    let mut block = panel(title, if app.in_containers { OK } else { DIM }).padding(Padding::vertical(1));
    if let Some((msg, err)) = &app.status {
        let (icon, color) = if *err { ("✖ ", ERR) } else { ("● ", OK) };
        let room = area.width.saturating_sub(6) as usize;
        block = block.title_bottom(Line::from(vec![
            Span::styled(format!(" {icon}"), Style::new().fg(color)),
            Span::styled(format!("{} ", truncate(msg, room)), Style::new().fg(color)),
        ]));
    }

    if shown.is_empty() {
        let msg = if app.docker.version.is_none() {
            vec![Line::from(Span::styled("  Docker is not reachable", Style::new().fg(DIM)))]
        } else {
            let mut m = vec![Line::from(Span::styled("  Nothing running yet", Style::new().fg(DIM)))];
            if !app.show_stopped && !app.containers.is_empty() {
                m.push(Line::from(vec![
                    Span::styled("  a ", Style::new().fg(FG).bold()),
                    Span::styled("show stopped containers", Style::new().fg(DIM)),
                ]));
            }
            m
        };
        f.render_widget(Paragraph::new(msg).block(block), area);
        return;
    }

    // Borders, highlight symbol and the dot take 8 columns.
    let width = area.width.saturating_sub(8) as usize;
    let items: Vec<ListItem> = shown
        .iter()
        .map(|c| {
            let svc = crate::docker::service_of(c, &app.services);
            let (dot, name_style) = if c.running {
                (Span::styled("● ", Style::new().fg(OK)), Style::new().fg(FG).bold())
            } else {
                (Span::styled("○ ", Style::new().fg(DIM)), Style::new().fg(DIM))
            };
            let kind = svc.map(|s| s.id).unwrap_or("");
            let name = truncate(&c.name, width.saturating_sub(kind.len() + 1).max(8));
            let gap = width.saturating_sub(name.chars().count() + kind.len());
            ListItem::new(Line::from(vec![
                dot,
                Span::styled(name, name_style),
                Span::raw(" ".repeat(gap)),
                Span::styled(kind, Style::new().fg(svc.map(|s| s.color).unwrap_or(DIM))),
            ]))
        })
        .collect();
    let list = List::new(items)
        .block(block)
        .highlight_style(Style::new().bg(SEL_BG))
        .highlight_symbol(" ▌ ")
        .highlight_spacing(HighlightSpacing::Always)
        .repeat_highlight_symbol(false);
    let sel = app.in_containers.then_some(app.container_cursor);
    let mut state = ListState::default().with_selected(sel);
    f.render_stateful_widget(list, area, &mut state);
}

fn draw_container_details(f: &mut Frame, area: Rect, app: &App, c: &crate::docker::Container) {
    let svc = crate::docker::service_of(c, &app.services);
    let client = svc.and_then(|s| s.client).map(|f| f(&Default::default()).name);
    let kv = |k: &str, v: Span<'static>| Line::from(vec![Span::styled(format!("{k:<10}"), Style::new().fg(DIM)), v]);
    let plain = |v: String| Span::styled(v, Style::new().fg(FG));

    let state = if c.running {
        Span::styled(format!("● {}", c.status), Style::new().fg(OK))
    } else {
        Span::styled(format!("○ {}", c.status), Style::new().fg(DIM))
    };
    let ports = if c.ports.is_empty() { "none published".to_string() } else { c.ports.join("  ") };
    let mut lines = vec![
        Line::from(Span::styled(
            c.name.clone(),
            Style::new().fg(svc.map(|s| s.color).unwrap_or(FG)).bold().add_modifier(Modifier::UNDERLINED),
        )),
        Line::from(Span::styled(
            svc.map(|s| s.name).unwrap_or("Container"),
            Style::new().fg(DIM).italic(),
        )),
        Line::default(),
        kv("Status", state),
        kv("Image", plain(c.image.clone())),
        kv("Ports", plain(ports)),
    ];
    if !c.service.is_empty() {
        lines.push(kv("Managed", plain("started by super-docker".into())));
    }
    lines.push(Line::default());
    lines.push(Line::from(Span::styled("Actions", Style::new().fg(FG).bold())));

    let open = match client {
        Some(name) => format!("open {name}, logged in"),
        None => "open a shell (bash or sh)".to_string(),
    };
    let open = if c.running { open } else { format!("start it, then {open}") };
    let mut actions = vec![("↵", open), ("i", "inspect: login, ports, env, mounts".to_string())];
    if client.is_some() {
        actions.push(("s", "open a shell (bash or sh)".into()));
    }
    actions.extend([
        ("L", "follow its logs".to_string()),
        ("S", if c.running { "stop" } else { "start" }.to_string()),
        ("R", "restart".to_string()),
        ("dd", "remove (volumes are kept)".to_string()),
    ]);
    let accent = svc.map(|s| s.color).unwrap_or(ACCENT);
    for (key, what) in actions {
        lines.push(Line::from(vec![
            Span::styled(format!("  {key:<4}"), Style::new().fg(accent).bold()),
            Span::styled(what, Style::new().fg(FG)),
        ]));
    }
    let block = panel(" Details ", OK).padding(Padding::new(2, 2, 1, 0));
    let anim_area = below(block.inner(area), &lines);
    f.render_widget(Paragraph::new(lines).block(block).wrap(Wrap { trim: false }), area);
    let scene = Scene::of(svc.map(|s| s.id));
    anim::draw(f.buffer_mut(), anim_area, scene, svc.map(|s| s.color).unwrap_or(ACCENT), app.tick, c.running);
}

// ------------------------------------------------------------------ inspect

fn draw_inspect(f: &mut Frame, area: Rect, app: &App) {
    let Some(d) = &app.inspect else { return };
    let container = app.inspected();
    let svc = container.and_then(|c| docker::service_of(c, &app.services));
    let color = svc.map(|s| s.color).unwrap_or(ACCENT);

    let cols = |r: Rect| Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)]).spacing(1).areas::<2>(r);

    // Access: the details you came for, highlighted.
    let label_w = d.access.iter().map(|i| i.label.chars().count()).max().unwrap_or(0).max(8) + 2;
    let mut lines: Vec<Line> = d
        .access
        .iter()
        .map(|i| {
            let value = if i.is_secret() && !app.reveal && i.shown(false) == crate::inspect::MASK {
                Span::styled(crate::inspect::MASK, Style::new().fg(DIM).bold())
            } else if i.is_secret() && app.reveal {
                Span::styled(i.shown(true), Style::new().fg(WARN).bold())
            } else {
                Span::styled(i.shown(app.reveal), Style::new().fg(FG).bold())
            };
            Line::from(vec![Span::styled(format!("{:<label_w$}", i.label), Style::new().fg(color)), value])
        })
        .enumerate()
        .map(|(n, mut line)| {
            let num = if n < 9 { format!("{} ", n + 1) } else { "  ".into() };
            line.spans.insert(0, Span::styled(num, Style::new().fg(DIM)));
            line
        })
        .collect();
    if lines.is_empty() {
        lines.push(Line::from(Span::styled("No credentials or published ports found", Style::new().fg(DIM))));
    }
    let access = lines;
    let name = match container {
        Some(c) if c.running => Span::styled(format!(" ● {} ", d.name), Style::new().fg(OK).bold()),
        _ => Span::styled(format!(" ○ {} ", d.name), Style::new().fg(DIM).bold()),
    };
    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(color))
        .title(Line::from(vec![Span::styled(" Access ", Style::new().fg(color).bold()), Span::styled("·", DIM), name]))
        .padding(Padding::new(2, 2, 1, 0));
    let bottom_line = match &app.inspect_note {
        Some((msg, err)) => {
            let (icon, c) = if *err { ("✖ ", ERR) } else { ("✔ ", OK) };
            Line::from(Span::styled(format!(" {icon}{msg} "), Style::new().fg(c).bold()))
        }
        None => {
            let mut hint = String::from(" ");
            if d.primary.is_some() {
                hint.push_str("y copy URL · ");
            }
            if !d.access.is_empty() {
                hint.push_str("1-9 copy a row ");
            }
            if d.access.iter().any(Item::is_secret) {
                hint.push_str(if app.reveal { "· tab hide " } else { "· tab show passwords " });
            }
            Line::from(Span::styled(hint, Style::new().fg(DIM)))
        }
    };
    block = block.title_bottom(bottom_line.right_aligned());
    let ov: Vec<Line> = d
        .overview
        .iter()
        .map(|i| {
            let style = if i.label == "Status" {
                Style::new().fg(if container.is_some_and(|c| c.running) { OK } else { DIM })
            } else {
                Style::new().fg(FG)
            };
            Line::from(vec![Span::styled(format!("{:<10}", i.label), Style::new().fg(DIM)), Span::styled(i.shown(app.reveal), style)])
        })
        .collect();
    // Tall enough for the wrapped text of the taller panel (borders + top padding + 1).
    let [l, r] = cols(area);
    let wrapped = |lines: &[Line], w: u16| -> u16 {
        let w = w.saturating_sub(6).max(1) as usize;
        lines.iter().map(|l| l.width().div_ceil(w).max(1) as u16).sum()
    };
    let top_h = (wrapped(&access, l.width).max(wrapped(&ov, r.width)) + 4).min(area.height / 2 + 2);
    let [top, bottom] = Layout::vertical([Constraint::Length(top_h), Constraint::Min(5)]).areas(area);
    let [left, right] = cols(top);
    f.render_widget(Paragraph::new(access).block(block).wrap(Wrap { trim: false }), left);

    let title = svc.map_or(" Overview ".to_string(), |s| format!(" Overview · {} ", s.name));
    f.render_widget(
        Paragraph::new(ov).block(panel(title, ACCENT).padding(Padding::new(2, 2, 1, 0))).wrap(Wrap { trim: false }),
        right,
    );

    // Everything else, as tables, scrollable.
    let block = panel(" Ports · Networks · Mounts · Environment ", ACCENT).padding(Padding::new(2, 2, 1, 0));
    let inner = block.inner(bottom);
    let lines = inspect_tables(d, app.reveal, color, inner.width as usize);
    let max = (lines.len() as u16).saturating_sub(inner.height);
    app.inspect_max.set(max);
    let scroll = app.inspect_scroll.min(max);
    let block = if max > 0 {
        block.title_bottom(
            Line::from(Span::styled(format!(" {}/{} ", scroll + inner.height.min(lines.len() as u16), lines.len()), DIM))
                .right_aligned(),
        )
    } else {
        block
    };
    f.render_widget(Paragraph::new(lines).block(block).scroll((scroll, 0)), bottom);
}

fn inspect_tables(d: &Detail, reveal: bool, color: Color, width: usize) -> Vec<Line<'static>> {
    let mut out = vec![];
    let section = |out: &mut Vec<Line<'static>>, title: &str, n: usize| {
        if !out.is_empty() {
            out.push(Line::default());
        }
        out.push(Line::from(vec![
            Span::styled(title.to_string(), Style::new().fg(color).bold()),
            Span::styled(format!("  {n}"), Style::new().fg(DIM)),
        ]));
    };

    section(&mut out, "Ports", d.ports.len());
    let rows = d
        .ports
        .iter()
        .map(|(inner, host)| {
            let hs = if host == "not published" { Style::new().fg(DIM).italic() } else { Style::new().fg(FG).bold() };
            vec![(inner.clone(), Style::new().fg(FG)), (host.clone(), hs)]
        })
        .collect();
    table(&mut out, &["CONTAINER", "HOST"], rows, width);

    section(&mut out, "Networks", d.networks.len());
    let rows = d.networks.iter().map(|n| n.iter().map(|v| (v.clone(), Style::new().fg(FG))).collect()).collect();
    table(&mut out, &["NETWORK", "IP ADDRESS", "GATEWAY"], rows, width);

    section(&mut out, "Mounts", d.mounts.len());
    let rows = d
        .mounts
        .iter()
        .map(|m| {
            vec![
                (m[0].clone(), Style::new().fg(DIM)),
                (m[1].clone(), Style::new().fg(FG)),
                (m[2].clone(), Style::new().fg(FG)),
                (m[3].clone(), Style::new().fg(if m[3] == "rw" { OK } else { WARN })),
            ]
        })
        .collect();
    table(&mut out, &["TYPE", "SOURCE", "MOUNTED AT", "MODE"], rows, width);

    section(&mut out, "Environment", d.env.len());
    let rows = d
        .env
        .iter()
        .map(|i| {
            let vs = match (i.is_secret(), reveal) {
                (true, false) => Style::new().fg(DIM),
                (true, true) => Style::new().fg(WARN).bold(),
                _ => Style::new().fg(FG),
            };
            vec![(i.label.clone(), Style::new().fg(ACCENT2)), (i.shown(reveal), vs)]
        })
        .collect();
    table(&mut out, &["NAME", "VALUE"], rows, width);

    section(&mut out, "Labels", d.labels.len());
    let rows = d
        .labels
        .iter()
        .map(|(k, v)| vec![(k.clone(), Style::new().fg(DIM)), (v.clone(), Style::new().fg(FG))])
        .collect();
    table(&mut out, &["KEY", "VALUE"], rows, width);
    out
}

/// Aligned columns; the last one takes the remaining width and is cut with `…`.
fn table(out: &mut Vec<Line<'static>>, head: &[&str], rows: Vec<Vec<(String, Style)>>, width: usize) {
    if rows.is_empty() {
        out.push(Line::from(Span::styled("  none", Style::new().fg(DIM).italic())));
        return;
    }
    let n = head.len();
    let mut widths: Vec<usize> = head.iter().map(|h| h.chars().count()).collect();
    for r in &rows {
        for (i, (v, _)) in r.iter().enumerate() {
            widths[i] = widths[i].max(v.chars().count());
        }
    }
    // Keep leading columns from crowding out the last one.
    let cap = (width / n.max(2)).max(12);
    for w in widths.iter_mut().take(n - 1) {
        *w = (*w).min(cap.max(width * 2 / 5));
    }
    let lead: usize = widths.iter().take(n - 1).map(|w| w + 3).sum::<usize>() + 2;
    let last = width.saturating_sub(lead).max(8);
    let cell = |v: &str, i: usize| {
        if i == n - 1 { truncate(v, last) } else { format!("{:<w$}   ", truncate(v, widths[i]), w = widths[i]) }
    };
    out.push(Line::from(
        std::iter::once(Span::raw("  "))
            .chain(head.iter().enumerate().map(|(i, h)| Span::styled(cell(h, i), Style::new().fg(DIM))))
            .collect::<Vec<_>>(),
    ));
    for r in rows {
        out.push(Line::from(
            std::iter::once(Span::raw("  "))
                .chain(r.into_iter().enumerate().map(|(i, (v, st))| Span::styled(cell(&v, i), st)))
                .collect::<Vec<_>>(),
        ));
    }
}

// ------------------------------------------------------------------ questions

fn draw_question(f: &mut Frame, area: Rect, app: &App) {
    let svc = app.service();
    let [left, right] = Layout::horizontal([Constraint::Length(36), Constraint::Min(30)]).spacing(1).areas(area);
    let vis = app.visible();

    // Step list
    let width = left.width.saturating_sub(4) as usize;
    let steps: Vec<Line> = vis
        .iter()
        .map(|&i| {
            let fld = &app.fields[i];
            if i == app.q_idx {
                Line::from(vec![
                    Span::styled("❯ ", Style::new().fg(ACCENT).bold()),
                    Span::styled(fld.label.clone(), Style::new().fg(FG).bold()),
                ])
            } else if let Some(v) = app.answers.get(fld.key) {
                let room = width.saturating_sub(fld.label.chars().count() + 3);
                Line::from(vec![
                    Span::styled("✔ ", Style::new().fg(OK)),
                    Span::styled(fld.label.clone(), Style::new().fg(DIM)),
                    Span::raw(" "),
                    Span::styled(truncate(&shown_value(fld, v, false), room), Style::new().fg(svc.color)),
                ])
            } else {
                Line::from(vec![
                    Span::styled("○ ", Style::new().fg(BORDER)),
                    Span::styled(fld.label.clone(), Style::new().fg(DIM)),
                ])
            }
        })
        .collect();
    let steps_title = if app.exporting() {
        format!(" ● {} → compose file ", svc.name)
    } else {
        format!(" ● {} ", svc.name)
    };
    let steps_block = panel(steps_title, svc.color).padding(Padding::new(1, 1, 1, 0));
    f.render_widget(Paragraph::new(steps).block(steps_block), left);

    // Question card
    let pos = vis.iter().position(|&i| i == app.q_idx).unwrap_or(0);
    let block = panel(format!(" Step {} of {} ", pos + 1, vis.len()), ACCENT);
    let inner = block.inner(right).inner(Margin { horizontal: 2, vertical: 1 });
    f.render_widget(block, right);

    let field = app.current_field();
    let input_h = match &field.kind {
        FieldKind::Select(o) => (o.len() as u16 + 2).min(inner.height.saturating_sub(8).max(3)),
        _ => 3,
    };
    let [prog, _, label, help, _, input, msg] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(2),
        Constraint::Length(1),
        Constraint::Length(input_h),
        Constraint::Length(2),
    ])
    .areas(inner);

    // Progress bar
    let w = prog.width as usize;
    let filled = if vis.is_empty() { 0 } else { w * pos / vis.len() };
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("━".repeat(filled), Style::new().fg(ACCENT)),
            Span::styled("━".repeat(w - filled), Style::new().fg(BORDER)),
        ])),
        prog,
    );

    let mut title = vec![Span::styled(field.label.clone(), Style::new().fg(FG).bold())];
    if field.optional {
        title.push(Span::styled("  optional", Style::new().fg(DIM).italic()));
    }
    f.render_widget(Paragraph::new(Line::from(title)), label);
    f.render_widget(Paragraph::new(field.help.clone()).style(Style::new().fg(DIM)).wrap(Wrap { trim: true }), help);

    match &field.kind {
        FieldKind::Select(opts) => draw_select(f, input, app, field, opts),
        FieldKind::Confirm => draw_confirm(f, input, app),
        _ => draw_text_input(f, input, app, field),
    }

    let message = if let Some(err) = &app.error {
        Line::from(vec![Span::styled("✖ ", Style::new().fg(ERR).bold()), Span::styled(err.clone(), Style::new().fg(ERR))])
    } else if field.is_text_like() && app.input.is_empty() {
        let d = field.default_value(&app.answers);
        if d.is_empty() {
            Line::from(Span::styled("↵ leave empty to skip", Style::new().fg(DIM)))
        } else {
            Line::from(vec![
                Span::styled("↵ ", Style::new().fg(ACCENT)),
                Span::styled("accept default  ", Style::new().fg(DIM)),
                Span::styled("tab ", Style::new().fg(ACCENT)),
                Span::styled("edit default", Style::new().fg(DIM)),
            ])
        }
    } else {
        Line::default()
    };
    f.render_widget(Paragraph::new(message).wrap(Wrap { trim: true }), msg);
}

fn draw_text_input(f: &mut Frame, area: Rect, app: &App, field: &Field) {
    let border = if app.mode == Mode::Insert { ACCENT } else { ACCENT2 };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(border))
        .padding(Padding::horizontal(1));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let secret = field.is_secret() && !app.reveal;
    if app.input.is_empty() {
        let d = field.default_value(&app.answers);
        let shown = if d.is_empty() {
            String::new()
        } else if secret {
            format!("{}  (generated)", mask(&d))
        } else {
            d
        };
        f.render_widget(Paragraph::new(Span::styled(shown, Style::new().fg(DIM).italic())), inner);
        f.set_cursor_position((inner.x, inner.y));
        return;
    }

    let display: Vec<char> = if secret { vec!['•'; app.input.len()] } else { app.input.chars().to_vec() };
    let room = inner.width.saturating_sub(1) as usize;
    let offset = app.input.cursor.saturating_sub(room);
    let text: String = display[offset..].iter().take(room + 1).collect();
    f.render_widget(Paragraph::new(Span::styled(text, Style::new().fg(FG))), inner);
    f.set_cursor_position((inner.x + (app.input.cursor - offset) as u16, inner.y));
}

fn draw_select(f: &mut Frame, area: Rect, app: &App, field: &Field, opts: &[String]) {
    let default = field.default_value(&app.answers);
    let items: Vec<ListItem> = opts
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let mut spans = vec![
                Span::styled(format!("{} ", i + 1), Style::new().fg(DIM)),
                Span::styled(o.clone(), Style::new().fg(FG)),
            ];
            if *o == default {
                spans.push(Span::styled("  default", Style::new().fg(DIM).italic()));
            }
            if o == CUSTOM_TAG {
                spans.push(Span::styled("  type any tag", Style::new().fg(DIM).italic()));
            }
            ListItem::new(Line::from(spans))
        })
        .collect();
    let list = List::new(items)
        .block(Block::bordered().border_type(BorderType::Rounded).border_style(Style::new().fg(ACCENT)))
        .highlight_style(Style::new().bg(SEL_BG).fg(ACCENT).bold())
        .highlight_symbol(" ❯ ");
    let mut state = ListState::default().with_selected(Some(app.option_cursor));
    f.render_stateful_widget(list, area, &mut state);
}

fn draw_confirm(f: &mut Frame, area: Rect, app: &App) {
    let on = |c: Color| Style::new().fg(Color::Black).bg(c).bold();
    let off = Style::new().fg(DIM);
    let line = Line::from(vec![
        Span::styled("   Yes   ", if app.confirm { on(OK) } else { off }),
        Span::raw("   "),
        Span::styled("   No   ", if app.confirm { off } else { on(ERR) }),
    ]);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .padding(Padding::horizontal(1));
    f.render_widget(Paragraph::new(line).block(block), area);
}

// ------------------------------------------------------------------ review

fn draw_review(f: &mut Frame, area: Rect, app: &App) {
    let svc = app.service();
    let vis = app.visible();
    let shown = app.display_answers();
    let cmd = docker::build(svc, &shown).pretty();

    let warn = app.docker.version.is_none();
    let cmd_h = (cmd.len() as u16 + 2 + warn as u16).min(area.height / 2 + 2);
    let [top, bottom] = Layout::vertical([Constraint::Min(5), Constraint::Length(cmd_h)]).spacing(0).areas(area);

    let rows: Vec<Row> = vis
        .iter()
        .map(|&i| {
            let fld = &app.fields[i];
            let v = app.answers.get(fld.key).map(String::as_str).unwrap_or("");
            Row::new(vec![
                Line::from(Span::styled(fld.label.clone(), Style::new().fg(DIM))),
                Line::from(Span::styled(shown_value(fld, v, app.reveal), Style::new().fg(FG))),
            ])
        })
        .collect();
    let table = Table::new(rows, [Constraint::Length(30), Constraint::Min(10)])
        .block(panel(format!(" Review · {} ", svc.name), svc.color).padding(Padding::new(1, 1, 1, 0)))
        .row_highlight_style(Style::new().bg(SEL_BG))
        .highlight_symbol("❯ ");
    let mut state = TableState::default().with_selected(Some(app.review_cursor));
    f.render_stateful_widget(table, top, &mut state);

    let mut lines: Vec<Line> = vec![];
    if warn {
        lines.push(Line::from(Span::styled(
            "⚠ Docker daemon is not reachable. Start Docker before launching.",
            Style::new().fg(WARN).bold(),
        )));
    }
    for l in cmd {
        lines.push(highlight_cmd(&l));
    }
    let block = panel(" docker command  ·  c saves it as a compose file ", ACCENT).padding(Padding::horizontal(1));
    f.render_widget(Paragraph::new(lines).block(block).wrap(Wrap { trim: false }), bottom);
}

fn highlight_cmd(line: &str) -> Line<'static> {
    let indent = line.len() - line.trim_start().len();
    let mut spans = vec![Span::raw(" ".repeat(indent))];
    for (i, tok) in line.split_whitespace().enumerate() {
        if i > 0 {
            spans.push(Span::raw(" "));
        }
        let style = match tok {
            "docker" | "run" => Style::new().fg(ACCENT).bold(),
            "\\" => Style::new().fg(BORDER),
            t if t.starts_with('-') => Style::new().fg(ACCENT2),
            _ => Style::new().fg(FG),
        };
        spans.push(Span::styled(tok.to_string(), style));
    }
    Line::from(spans)
}
