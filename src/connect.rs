//! Interactive sessions inside containers: the "connect now?" offer after a
//! database starts, and the dashboard's connect / shell / logs actions.

use std::io::{self, IsTerminal, Read, Write};
use std::process::{Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::crossterm::terminal;

use crate::docker::{self, Container};
use crate::services::{Answers, Client, Service, get};

const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const BLUE: &str = "\x1b[38;2;36;150;237m";
const GREEN: &str = "\x1b[38;2;80;200;120m";
const RED: &str = "\x1b[38;2;230;80;70m";
const RESET: &str = "\x1b[0m";

/// First-start setup (creating users, the database…) can take a while on a slow disk.
const READY_TIMEOUT: Duration = Duration::from_secs(180);

/// Ask whether to open the database's client now, and open it if so.
/// Does nothing for services without a client or outside a terminal.
pub fn offer(svc: &Service, a: &Answers) -> Result<()> {
    let Some(client) = svc.client.map(|f| f(a)) else { return Ok(()) };
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Ok(());
    }
    let name = get(a, "name");
    if !confirm(&format!("Connect to {name} with {} now?", client.name))? {
        return Ok(());
    }
    if wait_ready(svc.name, name, &client)? {
        session(name, &client)?;
    }
    Ok(())
}

/// What the dashboard can open for a container.
#[derive(Clone, Debug)]
pub enum Attach {
    /// The database's own client when super-docker knows the service, else a shell.
    Connect(Container),
    Shell(Container),
    Logs(Container),
}

/// Run a dashboard action. The TUI is suspended while this runs.
pub fn attach(action: &Attach, services: &[Service]) -> Result<()> {
    let result = match action {
        Attach::Connect(c) => connect(c, services),
        Attach::Shell(c) => ensure_running(c).and_then(|()| session(&c.name, &shell())),
        Attach::Logs(c) => logs(&c.name),
    };
    if let Err(e) = result {
        println!("\n{RED}{BOLD}✘{RESET} {e:#}");
        pause()?;
    }
    Ok(())
}

fn connect(c: &Container, services: &[Service]) -> Result<()> {
    ensure_running(c)?;
    let known = docker::service_of(c, services).and_then(|svc| {
        let client = svc.client?;
        Some((svc, client(&docker::answers_from(&c.name, svc.id))))
    });
    match known {
        Some((svc, client)) => {
            println!("{BLUE}{BOLD}◆{RESET} Connecting to {BOLD}{}{RESET} with {}\n", c.name, client.name);
            if wait_ready(svc.name, &c.name, &client)? {
                session(&c.name, &client)?;
            }
            Ok(())
        }
        None => session(&c.name, &shell()),
    }
}

/// bash when the image has it, sh otherwise.
fn shell() -> Client {
    Client {
        name: "shell",
        env: vec![],
        cmd: vec![
            "sh".into(),
            "-c".into(),
            "if command -v bash >/dev/null 2>&1; then exec bash; else exec sh; fi".into(),
        ],
        ready: vec!["true".into()],
    }
}

fn ensure_running(c: &Container) -> Result<()> {
    if c.running {
        return Ok(());
    }
    println!("{BLUE}{BOLD}◆{RESET} Starting {BOLD}{}{RESET}", c.name);
    let out = Command::new("docker").args(["start", &c.name]).output().context("failed to run docker")?;
    if !out.status.success() {
        bail!("could not start {}: {}", c.name, String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// Open `client` interactively in the container and report how it ended.
fn session(container: &str, client: &Client) -> Result<()> {
    println!("{DIM}  Opening {} in {container}. Leave it with {}.{RESET}\n", client.name, quit_hint(client.name));
    let status = exec(container, client, &client.cmd, true).status().context("failed to run docker exec")?;
    println!();
    after_session(container, client, status)
}

fn after_session(container: &str, client: &Client, status: ExitStatus) -> Result<()> {
    if status.success() {
        println!("{DIM}  Closed {}. {container} keeps running.{RESET}\n", client.name);
        Ok(())
    } else {
        // 126/127 come from docker exec itself: the program isn't in the image.
        let why = match status.code() {
            Some(126 | 127) => format!(" ({} is not available in this image)", client.cmd[0]),
            _ => String::new(),
        };
        println!("{DIM}  {} exited with {status}{why}. {container} keeps running.{RESET}\n", client.name);
        Ok(())
    }
}

fn quit_hint(client: &str) -> &'static str {
    match client {
        "psql" => "\\q or Ctrl-D",
        "redis-cli" => "quit or Ctrl-D",
        _ => "exit or Ctrl-D",
    }
}

/// `docker exec` for `argv` in the container, with the client's environment
/// passed by name so values stay out of the host's process list.
fn exec(container: &str, client: &Client, argv: &[String], interactive: bool) -> Command {
    let mut cmd = Command::new("docker");
    cmd.arg("exec");
    if interactive {
        cmd.arg("-it");
    }
    for (k, v) in &client.env {
        cmd.args(["-e", k]).env(k, v);
    }
    cmd.arg(container).args(argv);
    cmd
}

/// Raw mode for the duration of `f`, restored even when `f` fails.
fn raw<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    terminal::enable_raw_mode()?;
    let out = f();
    terminal::disable_raw_mode()?;
    out
}

fn is_cancel(code: KeyCode, mods: KeyModifiers) -> bool {
    matches!(code, KeyCode::Esc | KeyCode::Char('q'))
        || (mods.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c'))
}

/// Wait until the server accepts connections. False when the user cancelled
/// or it gave up.
fn wait_ready(service: &str, container: &str, client: &Client) -> Result<bool> {
    const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    let check = || {
        exec(container, client, &client.ready, false)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    };
    if check() {
        return Ok(true);
    }

    let start = Instant::now();
    enum End {
        Ready,
        Cancelled,
        Stopped,
        TimedOut,
    }
    let end = raw(|| {
        let mut out = io::stdout();
        for frame in 0.. {
            let waited = start.elapsed();
            write!(
                out,
                "\r\x1b[2K  {BLUE}{}{RESET} Waiting for {service} to accept connections {DIM}{}s · esc to cancel{RESET}",
                FRAMES[frame % FRAMES.len()],
                waited.as_secs()
            )?;
            out.flush()?;
            // Doubles as the pause between checks, and lets Esc through.
            if event::poll(Duration::from_millis(400))?
                && let Event::Key(k) = event::read()?
                && k.kind == KeyEventKind::Press
                && is_cancel(k.code, k.modifiers)
            {
                return Ok(End::Cancelled);
            }
            if check() {
                return Ok(End::Ready);
            }
            if !docker::is_running(container) {
                return Ok(End::Stopped);
            }
            if waited > READY_TIMEOUT {
                return Ok(End::TimedOut);
            }
        }
        unreachable!()
    })?;
    print!("\r\x1b[2K");
    io::stdout().flush()?;

    match end {
        End::Ready => Ok(true),
        End::Cancelled => {
            println!("{DIM}  Cancelled. {container} keeps starting in the background.{RESET}\n");
            Ok(false)
        }
        End::Stopped => bail!("{container} stopped while starting. See why with: docker logs {container}"),
        End::TimedOut => {
            println!("{RED}{BOLD}✘{RESET} {service} is still not accepting connections after {}s.", start.elapsed().as_secs());
            println!("{DIM}  Check docker logs {container}, then try again.{RESET}\n");
            Ok(false)
        }
    }
}

/// Follow the container's logs until q, Esc or Ctrl-C. The terminal stays in
/// raw mode so those keys reach us instead of killing super-docker, which is
/// why newlines are translated by hand.
fn logs(container: &str) -> Result<()> {
    println!("{BLUE}{BOLD}◆{RESET} Logs of {BOLD}{container}{RESET} {DIM}(last 200 lines, following) · q or esc to go back{RESET}\n");
    let mut child = Command::new("docker")
        .args(["logs", "-f", "--tail", "200", container])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to run docker logs")?;
    let pumps: Vec<_> = [
        child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
        child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .map(|mut src| {
        thread::spawn(move || {
            let mut buf = [0u8; 8192];
            while let Ok(n) = src.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let mut fixed = Vec::with_capacity(n + 64);
                for &b in &buf[..n] {
                    if b == b'\n' {
                        fixed.push(b'\r');
                    }
                    fixed.push(b);
                }
                let mut out = io::stdout().lock();
                let _ = out.write_all(&fixed);
                let _ = out.flush();
            }
        })
    })
    .collect();

    let ended = raw(|| {
        loop {
            if event::poll(Duration::from_millis(150))?
                && let Event::Key(k) = event::read()?
                && k.kind == KeyEventKind::Press
                && is_cancel(k.code, k.modifiers)
            {
                let _ = child.kill();
                return Ok(false);
            }
            if child.try_wait()?.is_some() {
                return Ok(true);
            }
        }
    })?;
    let _ = child.wait();
    for p in pumps {
        let _ = p.join();
    }
    if ended {
        println!("\n{DIM}  {container} stopped, so its logs ended.{RESET}");
        pause()?;
    }
    Ok(())
}

/// Wait for any key, so a message stays readable before the dashboard returns.
fn pause() -> Result<()> {
    print!("{DIM}  Press any key to go back to super-docker{RESET}");
    io::stdout().flush()?;
    raw(|| {
        loop {
            if let Event::Key(k) = event::read()?
                && k.kind == KeyEventKind::Press
            {
                return Ok(());
            }
        }
    })?;
    println!();
    Ok(())
}

/// Inline yes/no in the same style as the TUI: `y`/`n` answer at once,
/// `h`/`l`, arrows or Tab toggle, Enter confirms, Esc/q/Ctrl-C mean no.
fn confirm(question: &str) -> Result<bool> {
    let mut yes = true;
    let answer = raw(|| {
        loop {
            draw(question, yes)?;
            let Event::Key(k) = event::read()? else { continue };
            if k.kind != KeyEventKind::Press {
                continue;
            }
            match k.code {
                _ if is_cancel(k.code, k.modifiers) => return Ok(false),
                KeyCode::Char('y' | 'Y') => return Ok(true),
                KeyCode::Char('n' | 'N') => return Ok(false),
                KeyCode::Enter => return Ok(yes),
                KeyCode::Char('h' | 'l' | 'j' | 'k')
                | KeyCode::Left
                | KeyCode::Right
                | KeyCode::Up
                | KeyCode::Down
                | KeyCode::Tab
                | KeyCode::BackTab => yes = !yes,
                _ => {}
            }
        }
    })?;

    let shown = if answer { "Yes" } else { "No" };
    print!("\r\x1b[2K{GREEN}{BOLD}✔{RESET} {question} {BOLD}{shown}{RESET}\r\n\n");
    io::stdout().flush()?;
    Ok(answer)
}

fn draw(question: &str, yes: bool) -> Result<()> {
    let opt = |label: &str, on: bool| {
        if on { format!("{BLUE}{BOLD}● {label}{RESET}") } else { format!("{DIM}○ {label}{RESET}") }
    };
    print!(
        "\r\x1b[2K{BLUE}{BOLD}◆{RESET} {BOLD}{question}{RESET}  {}  {}   {DIM}y/n · h/l · enter{RESET}",
        opt("Yes", yes),
        opt("No", !yes)
    );
    io::stdout().flush()?;
    Ok(())
}
