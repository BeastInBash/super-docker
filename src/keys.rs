//! The keymap cheatsheet: one list behind the `?` overlay, `super-docker keys`
//! and the README (a test keeps the README copy in sync).

pub struct Section {
    pub title: &'static str,
    pub keys: &'static [(&'static str, &'static str)],
}

pub const SECTIONS: &[Section] = &[
    Section {
        title: "Dashboard",
        keys: &[
            ("j k  ↓ ↑", "move through services and containers"),
            ("gg  G", "top / bottom"),
            ("Tab", "switch between services and containers"),
            ("1-9", "set up that service"),
            ("Enter  l", "set up the service / open the container"),
            ("a", "show / hide stopped containers"),
            ("r", "refresh the container list"),
            ("?", "this cheatsheet"),
            ("q  Esc", "quit"),
        ],
    },
    Section {
        title: "On a container",
        keys: &[
            ("Enter", "open its client, logged in (starts it first)"),
            ("i", "inspect: login, ports, networks, mounts, env"),
            ("y", "copy its connection URL"),
            ("s", "open a shell (bash or sh)"),
            ("L", "follow its logs"),
            ("S", "stop / start"),
            ("R", "restart"),
            ("dd", "remove (asks first; volumes are kept)"),
        ],
    },
    Section {
        title: "Inspect",
        keys: &[
            ("y", "copy the connection URL"),
            ("1-9", "copy that row of Access (passwords too)"),
            ("Tab  p", "show / hide passwords and secrets"),
            ("j k  ↓ ↑", "scroll"),
            ("Ctrl-d  Ctrl-u", "page down / up"),
            ("gg  G", "top / bottom"),
            ("r", "reload"),
            ("Esc  h", "back to the dashboard"),
        ],
    },
    Section {
        title: "Choosing from a list",
        keys: &[
            ("j k  ↓ ↑", "move"),
            ("gg  G", "top / bottom"),
            ("1-9", "pick an option directly"),
            ("Enter  l  →", "choose"),
            ("h  Esc  ←", "previous question"),
        ],
    },
    Section {
        title: "Yes / No",
        keys: &[
            ("y  n", "answer straight away"),
            ("h l  Tab", "toggle"),
            ("Enter", "confirm"),
            ("k  Esc", "previous question"),
        ],
    },
    Section {
        title: "Text input: INSERT",
        keys: &[
            ("Enter  ↓", "next question (empty = default)"),
            ("↑  Shift-Tab", "previous question"),
            ("Tab", "load the default to edit it"),
            ("Ctrl-w", "delete word"),
            ("Ctrl-u", "delete to start"),
            ("Ctrl-a  Ctrl-e", "start / end of line"),
            ("Ctrl-r", "reveal the password"),
            ("Esc", "NORMAL mode"),
        ],
    },
    Section {
        title: "Text input: NORMAL",
        keys: &[
            ("j  Enter", "next question"),
            ("k", "previous question"),
            ("h l w b e 0 ^ $", "move"),
            ("i a I A", "insert"),
            ("x X D", "delete character / to end"),
            ("dd dw d$ d0", "delete line / word / to end / to start"),
            ("cc cw c$  s S C", "change"),
            ("gg", "start of line"),
            ("Ctrl-r", "reveal the password"),
        ],
    },
    Section {
        title: "Review",
        keys: &[
            ("Enter", "launch (or print the command with --dry-run)"),
            ("c", "save as a compose file"),
            ("j k", "move"),
            ("e", "edit the highlighted answer"),
            ("Tab", "show / hide secrets"),
            ("Esc", "back"),
        ],
    },
    Section {
        title: "Everywhere",
        keys: &[("?", "this cheatsheet (not while typing)"), ("q", "quit (asks first, except on the dashboard)"), ("Ctrl-c", "quit now")],
    },
];

/// Width of the widest key column, for aligned output.
pub fn key_width() -> usize {
    SECTIONS.iter().flat_map(|s| s.keys).map(|(k, _)| k.chars().count()).max().unwrap_or(0)
}

/// The cheatsheet for a terminal, coloured when `color` is set.
pub fn plain(color: bool) -> String {
    let (bold, dim, blue, reset) =
        if color { ("\x1b[1m", "\x1b[2m", "\x1b[38;2;36;150;237m", "\x1b[0m") } else { ("", "", "", "") };
    let w = key_width();
    let mut out = format!("{bold}super-docker keymap{reset}  {dim}(press ? inside the app){reset}\n");
    for s in SECTIONS {
        out.push_str(&format!("\n{blue}{bold}{}{reset}\n", s.title));
        for (k, what) in s.keys {
            out.push_str(&format!("  {bold}{k:<w$}{reset}  {what}\n"));
        }
    }
    out
}

/// The cheatsheet as Markdown tables, as it appears in the README.
pub fn markdown() -> String {
    let mut out = String::new();
    for (i, s) in SECTIONS.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&format!("**{}**\n\n| Key | Action |\n|-----|--------|\n", s.title));
        for (k, what) in s.keys {
            let keys: Vec<String> = k.split("  ").map(|k| format!("`{}`", k.replace('|', "\\|"))).collect();
            out.push_str(&format!("| {} | {what} |\n", keys.join(" ")));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: &str = "<!-- keys:start -->\n";
    const END: &str = "<!-- keys:end -->";

    #[test]
    fn readme_cheatsheet_matches_the_app() {
        let readme = include_str!("../README.md");
        let start = readme.find(START).expect("README is missing <!-- keys:start -->") + START.len();
        let end = readme.find(END).expect("README is missing <!-- keys:end -->");
        assert_eq!(
            readme[start..end].trim(),
            markdown().trim(),
            "README keymap is out of date: replace it with the output of `super-docker keys --markdown`"
        );
    }
}
