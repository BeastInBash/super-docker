//! After a database starts: offer to open its interactive client (psql,
//! mongosh, redis-cli…) inside the container, once the server is ready.

use std::io::{self, IsTerminal, Write};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::crossterm::terminal;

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
    wait_ready(svc, name, &client)?;

    println!("{DIM}  Opening {} in {name}. Leave it with {}.{RESET}\n", client.name, quit_hint(client.name));
    let mut cmd = exec(name, &client, &client.cmd, true);
    let status = cmd.status().context("failed to run docker exec")?;
    println!();
    if status.success() {
        println!("{DIM}  Closed {}. {name} keeps running.{RESET}\n", client.name);
    } else {
        println!("{DIM}  {} exited with {status}. {name} keeps running.{RESET}\n", client.name);
    }
    Ok(())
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

fn wait_ready(svc: &Service, container: &str, client: &Client) -> Result<()> {
    const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    let start = Instant::now();
    let mut out = io::stdout();
    let mut frame = 0;
    loop {
        let ok = exec(container, client, &client.ready, false)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            print!("\r\x1b[2K");
            out.flush()?;
            return Ok(());
        }
        if !running(container) {
            print!("\r\x1b[2K");
            out.flush()?;
            bail!("{container} stopped while starting. See why with: docker logs {container}");
        }
        let waited = start.elapsed();
        if waited > READY_TIMEOUT {
            print!("\r\x1b[2K");
            out.flush()?;
            println!("{RED}{BOLD}✘{RESET} {} is still not accepting connections after {}s.", svc.name, waited.as_secs());
            println!("{DIM}  Check docker logs {container}, then connect with the Shell command above.{RESET}\n");
            return Ok(());
        }
        // Each check takes a moment itself, so the spinner advances per check.
        print!(
            "\r\x1b[2K  {BLUE}{}{RESET} Waiting for {} to accept connections {DIM}{}s · Ctrl-C to cancel{RESET}",
            FRAMES[frame % FRAMES.len()],
            svc.name,
            waited.as_secs()
        );
        out.flush()?;
        frame += 1;
        thread::sleep(Duration::from_millis(400));
    }
}

fn running(container: &str) -> bool {
    Command::new("docker")
        .args(["inspect", "-f", "{{.State.Running}}", container])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "true")
}

/// Inline yes/no in the same style as the TUI: `y`/`n` answer at once,
/// `h`/`l`, arrows or Tab toggle, Enter confirms, Esc/q/Ctrl-C mean no.
fn confirm(question: &str) -> Result<bool> {
    let mut yes = true;
    terminal::enable_raw_mode()?;
    let answer = (|| -> Result<bool> {
        loop {
            draw(question, yes)?;
            let Event::Key(k) = event::read()? else { continue };
            if k.kind != KeyEventKind::Press {
                continue;
            }
            match k.code {
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => return Ok(false),
                KeyCode::Char('y' | 'Y') => return Ok(true),
                KeyCode::Char('n' | 'N' | 'q') | KeyCode::Esc => return Ok(false),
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
    })();
    terminal::disable_raw_mode()?;
    let answer = answer?;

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
