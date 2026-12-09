//! Copying to the clipboard: the system's clipboard tool when there is one,
//! else the terminal itself through the OSC 52 escape code (works over SSH).

use std::io::Write;
use std::process::{Command, Stdio};

/// Copy `text`; on success, says how ("wl-copy", "terminal"…).
pub fn copy(text: &str) -> Result<&'static str, String> {
    for (tool, args) in tools() {
        if pipe_to(tool, args, text) {
            return Ok(tool);
        }
    }
    osc52(text).map(|()| "terminal").map_err(|e| format!("could not copy: {e}"))
}

fn tools() -> Vec<(&'static str, &'static [&'static str])> {
    let var = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    let mut t: Vec<(&'static str, &'static [&'static str])> = vec![];
    if cfg!(target_os = "macos") {
        t.push(("pbcopy", &[]));
    } else if cfg!(windows) {
        t.push(("clip", &[]));
    } else {
        if var("WAYLAND_DISPLAY") {
            t.push(("wl-copy", &[]));
        }
        if var("DISPLAY") {
            t.push(("xclip", &["-selection", "clipboard"]));
            t.push(("xsel", &["--clipboard", "--input"]));
        }
        // WSL: the Windows clipboard.
        t.push(("clip.exe", &[]));
    }
    t
}

fn pipe_to(tool: &str, args: &[&str], text: &str) -> bool {
    let Ok(mut child) = Command::new(tool)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let wrote = child.stdin.take().is_some_and(|mut stdin| stdin.write_all(text.as_bytes()).is_ok());
    // The stdin handle is dropped above, so the tool sees end of input.
    child.wait().is_ok_and(|s| s.success()) && wrote
}

/// Ask the terminal to set its clipboard. Inside tmux it is sent twice: plain,
/// for tmux's `set-clipboard on`, and wrapped for `allow-passthrough on`.
fn osc52(text: &str) -> std::io::Result<()> {
    let plain = format!("\x1b]52;c;{}\x07", base64(text.as_bytes()));
    let seq = if std::env::var_os("TMUX").is_some() {
        format!("{plain}\x1bPtmux;{}\x1b\\", plain.replace('\x1b', "\x1b\x1b"))
    } else {
        plain
    };
    let mut out = std::io::stdout();
    out.write_all(seq.as_bytes())?;
    out.flush()
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::base64;

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"postgresql://u:p@localhost:5432/db"), "cG9zdGdyZXNxbDovL3U6cEBsb2NhbGhvc3Q6NTQzMi9kYg==");
    }
}
