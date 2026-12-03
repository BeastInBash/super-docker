mod app;
mod docker;
mod input;
mod services;
mod ui;

use std::io::{self, IsTerminal};
use std::process::Command;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use ratatui::DefaultTerminal;
use ratatui::crossterm::cursor::SetCursorStyle;
use ratatui::crossterm::event::{self, Event, KeyEventKind};
use ratatui::crossterm::execute;

use app::{App, Mode, Outcome, Plan, Screen};
use services::get;

/// Spin up databases and dev services in Docker through an interactive TUI.
#[derive(Parser)]
#[command(name = "super-docker", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,

    /// Skip the picker and go straight to a service (e.g. postgres, redis, mongo)
    #[arg(short, long)]
    service: Option<String>,

    /// Print the docker command instead of running it
    #[arg(long)]
    dry_run: bool,
}

#[derive(Subcommand)]
enum Cmd {
    /// List containers started by super-docker
    Ps,
    /// List the services super-docker can run
    Services,
}

const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const BLUE: &str = "\x1b[38;2;36;150;237m";
const GREEN: &str = "\x1b[38;2;80;200;120m";
const RESET: &str = "\x1b[0m";

fn main() -> Result<()> {
    let cli = Cli::parse();
    let catalogue = services::all();

    match cli.command {
        Some(Cmd::Services) => {
            for s in &catalogue {
                println!("{BOLD}{:<11}{RESET} {:<11} {DIM}{}{RESET}", s.id, s.name, s.tagline);
            }
            return Ok(());
        }
        Some(Cmd::Ps) => {
            let status = Command::new("docker")
                .args(["ps", "-a", "--filter", &format!("label={}", docker::MANAGED_LABEL)])
                .args(["--format", "table {{.Names}}\t{{.Image}}\t{{.Status}}\t{{.Ports}}"])
                .status()
                .context("failed to run docker. Is it installed?")?;
            std::process::exit(status.code().unwrap_or(1));
        }
        None => {}
    }

    let preselect = match &cli.service {
        Some(q) => match catalogue.iter().position(|s| s.matches(q)) {
            Some(i) => Some(i),
            None => {
                let ids: Vec<_> = catalogue.iter().map(|s| s.id).collect();
                bail!("unknown service '{q}'. Available: {}", ids.join(", "));
            }
        },
        None => None,
    };

    if !io::stdout().is_terminal() {
        bail!("super-docker needs an interactive terminal");
    }

    let info = docker::probe();
    let docker_ok = info.version.is_some();
    let mut app = App::new(catalogue, info, cli.dry_run, preselect);

    let mut terminal = ratatui::init();
    let result = run(&mut terminal, &mut app);
    let _ = execute!(io::stdout(), SetCursorStyle::DefaultUserShape);
    ratatui::restore();

    match result? {
        Outcome::Quit => {
            println!("{DIM}Nothing started. Bye!{RESET}");
            Ok(())
        }
        Outcome::Launch(plan) => launch(&plan, cli.dry_run, docker_ok),
    }
}

fn run(terminal: &mut DefaultTerminal, app: &mut App) -> Result<Outcome> {
    let mut bar_cursor = None;
    loop {
        terminal.draw(|f| ui::draw(f, app))?;

        // Vim-like cursor shape: thin bar while inserting, block in normal mode.
        let want_bar = app.screen == Screen::Question && app.mode == Mode::Insert;
        if bar_cursor != Some(want_bar) {
            let style = if want_bar { SetCursorStyle::SteadyBar } else { SetCursorStyle::SteadyBlock };
            execute!(io::stdout(), style)?;
            bar_cursor = Some(want_bar);
        }

        if let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            app.on_key(key);
        }
        if let Some(outcome) = app.outcome.take() {
            return Ok(outcome);
        }
    }
}

fn launch(plan: &Plan, dry_run: bool, docker_ok: bool) -> Result<()> {
    let svc = &plan.service;
    let a = &plan.answers;
    let cmd = docker::build(svc, a);

    if dry_run {
        println!("{}", cmd.pretty().join("\n"));
        return Ok(());
    }
    if !docker_ok {
        bail!("the Docker daemon is not reachable. Start Docker and try again");
    }

    let name = get(a, "name");
    println!("\n{BLUE}{BOLD}◆{RESET} Starting {BOLD}{}{RESET} {DIM}({}){RESET}\n", svc.name, svc.image_ref(a));
    let status = Command::new("docker").args(cmd.argv()).status().context("failed to run docker")?;
    if !status.success() {
        bail!("docker run failed ({status})");
    }

    println!("\n{GREEN}{BOLD}✔{RESET} {BOLD}{name}{RESET} is up and running\n");
    for (label, value) in (svc.connection)(a) {
        println!("  {DIM}{label:<12}{RESET} {BOLD}{value}{RESET}");
    }
    println!();
    let mut hints = vec![
        ("Logs", format!("docker logs -f {name}")),
        ("Shell", (svc.shell)(a)),
        ("Stop", format!("docker stop {name}")),
        ("Remove", format!("docker rm -f {name}")),
    ];
    if services::is_yes(a, "persist") {
        hints.push(("Wipe data", format!("docker volume rm {}", get(a, "volume"))));
    }
    for (label, value) in hints {
        println!("  {DIM}{label:<12}{RESET} {value}");
    }
    println!();
    Ok(())
}
