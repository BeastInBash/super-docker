mod anim;
mod app;
mod clipboard;
mod compose;
mod connect;
mod docker;
mod input;
mod inspect;
mod keys;
mod services;
mod ui;

use std::io::{self, IsTerminal};
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use ratatui::DefaultTerminal;
use ratatui::crossterm::cursor::SetCursorStyle;
use ratatui::crossterm::event::{self, Event, KeyEventKind};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};

use app::{App, Mode, Outcome, Plan, Screen};
use services::get;

/// Spin up databases and dev services in Docker through an interactive TUI.
#[derive(Parser)]
#[command(
    name = "super-docker",
    version,
    about,
    after_help = "Press ? inside the app, or run `super-docker keys`, for the keymap."
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,

    /// Skip the picker and go straight to a service (e.g. postgres, redis, mongo)
    #[arg(short, long)]
    service: Option<String>,

    /// Print the docker command instead of running it
    #[arg(long)]
    dry_run: bool,

    /// Update super-docker to the latest release on GitHub
    #[arg(short, long, conflicts_with_all = ["service", "dry_run"])]
    update: bool,
}

#[derive(Subcommand)]
enum Cmd {
    /// List containers started by super-docker
    Ps,
    /// List the services super-docker can run
    Services,
    /// Print the keymap cheatsheet (the same one `?` shows in the app)
    Keys {
        /// Print it as Markdown tables, as in the README
        #[arg(long)]
        markdown: bool,
    },
}

const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const BLUE: &str = "\x1b[38;2;36;150;237m";
const GREEN: &str = "\x1b[38;2;80;200;120m";
const RESET: &str = "\x1b[0m";

fn main() -> Result<()> {
    let cli = Cli::parse();
    if cli.update {
        return update();
    }
    let catalogue = services::all();

    match cli.command {
        Some(Cmd::Services) => {
            for s in &catalogue {
                println!("{BOLD}{:<11}{RESET} {:<11} {DIM}{}{RESET}", s.id, s.name, s.tagline);
            }
            return Ok(());
        }
        Some(Cmd::Keys { markdown }) => {
            if markdown {
                print!("{}", keys::markdown());
            } else {
                print!("{}", keys::plain(io::stdout().is_terminal()));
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
    let result = loop {
        match run(&mut terminal, &mut app) {
            // Hand the terminal to the container session, then come back to the dashboard.
            Ok(Outcome::Attach(action)) => {
                suspend()?;
                connect::attach(&action, &app.services)?;
                resume(&mut terminal)?;
                app.status = None;
                app.refresh();
            }
            other => break other,
        }
    };
    let _ = execute!(io::stdout(), SetCursorStyle::DefaultUserShape);
    ratatui::restore();

    match result? {
        Outcome::Attach(_) => unreachable!("handled while the TUI runs"),
        Outcome::Quit => {
            println!("{DIM}Nothing started. Bye!{RESET}");
            Ok(())
        }
        Outcome::Launch(plan) => launch(&plan, cli.dry_run, docker_ok),
        Outcome::Compose(plan, export) => write_compose(&plan, &export, cli.dry_run, docker_ok),
    }
}

fn suspend() -> Result<()> {
    execute!(io::stdout(), SetCursorStyle::DefaultUserShape, LeaveAlternateScreen)?;
    terminal::disable_raw_mode()?;
    // Start each session on a clean screen; earlier output stays in scrollback.
    execute!(io::stdout(), terminal::Clear(terminal::ClearType::All), ratatui::crossterm::cursor::MoveTo(0, 0))?;
    Ok(())
}

fn resume(terminal: &mut DefaultTerminal) -> Result<()> {
    terminal::enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen)?;
    terminal.clear()?;
    Ok(())
}

/// How often the home screen reloads the container list.
const REFRESH: Duration = Duration::from_secs(2);
/// Frame time of the home screen's animation.
const FRAME: Duration = Duration::from_millis(80);

fn run(terminal: &mut DefaultTerminal, app: &mut App) -> Result<Outcome> {
    let mut bar_cursor = None;
    let started = Instant::now();
    let mut refreshed = Instant::now();
    loop {
        app.tick = (started.elapsed().as_millis() / FRAME.as_millis()) as u64;
        terminal.draw(|f| ui::draw(f, app))?;

        // Drawn first so its "Stopping…" message is on screen while it runs.
        if let Some((job, name)) = app.job.take() {
            app.run_job(job, &name);
            continue;
        }

        // Vim-like cursor shape: thin bar while inserting, block in normal mode.
        let want_bar = app.screen == Screen::Question && app.mode == Mode::Insert;
        if bar_cursor != Some(want_bar) {
            let style = if want_bar { SetCursorStyle::SteadyBar } else { SetCursorStyle::SteadyBlock };
            execute!(io::stdout(), style)?;
            bar_cursor = Some(want_bar);
        }

        // The home screen animates, so it wakes every frame; other screens only on input.
        let home = app.screen == Screen::Services;
        if !event::poll(if home { FRAME } else { REFRESH })? {
            if home && refreshed.elapsed() >= REFRESH {
                app.refresh();
                refreshed = Instant::now();
            }
            continue;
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
    connect::offer(svc, a)
}

fn write_compose(plan: &Plan, export: &services::Answers, dry_run: bool, docker_ok: bool) -> Result<()> {
    let svc = &plan.service;
    let a = &plan.answers;
    let target = compose::target(export);

    if dry_run {
        let (yaml, env) = compose::render(svc, a, services::is_yes(export, compose::ENV));
        println!("{DIM}# would write {}{RESET}\n{yaml}", target.display());
        if !env.is_empty() {
            println!("{DIM}# would set in .env{RESET}");
            for (k, v) in env {
                println!("{k}={v}");
            }
        }
        return Ok(());
    }

    let written = compose::write(svc, a, export)?;
    let dir = written.file.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    println!("\n{GREEN}{BOLD}✔{RESET} Wrote {BOLD}{}{RESET}", written.file.display());
    if let Some(env) = &written.env_file {
        println!("{GREEN}{BOLD}✔{RESET} Saved passwords to {BOLD}{}{RESET} {DIM}(keep it out of git){RESET}", env.display());
    }

    // -f is only needed for a non-default file name inside that folder.
    let file_flag = match written.file.file_name().and_then(|n| n.to_str()) {
        Some("compose.yaml") | Some("docker-compose.yml") | None => String::new(),
        Some(n) => format!(" -f {n}"),
    };
    let started = services::is_yes(export, compose::UP);
    if started {
        if !docker_ok {
            bail!("the Docker daemon is not reachable. Start Docker, then run: cd {} && docker compose up -d", dir.display());
        }
        println!("\n{BLUE}{BOLD}◆{RESET} Starting {BOLD}{}{RESET} with docker compose\n", svc.name);
        let status = Command::new("docker")
            .args(["compose", "up", "-d"])
            .current_dir(&dir)
            .status()
            .context("failed to run docker compose")?;
        if !status.success() {
            bail!("docker compose up failed ({status})");
        }
        println!("\n{GREEN}{BOLD}✔{RESET} {BOLD}{}{RESET} is up and running\n", get(a, "name"));
        for (label, value) in (svc.connection)(a) {
            println!("  {DIM}{label:<12}{RESET} {BOLD}{value}{RESET}");
        }
    }

    let cd = if dir == std::env::current_dir().unwrap_or_default() {
        String::new()
    } else {
        format!("cd {} && ", docker::shell_quote(&dir.display().to_string()))
    };
    println!();
    for (label, value) in [
        ("Start", format!("{cd}docker compose{file_flag} up -d")),
        ("Logs", format!("{cd}docker compose{file_flag} logs -f {}", svc.id)),
        ("Stop", format!("{cd}docker compose{file_flag} down")),
    ] {
        println!("  {DIM}{label:<12}{RESET} {value}");
    }
    println!();
    if started {
        connect::offer(svc, a)?;
    }
    Ok(())
}

/// Reinstall from the GitHub repository with cargo. cargo skips the build
/// when the installed binary already comes from the latest commit.
/// Update from the latest GitHub release with its installer script, so no
/// Rust toolchain is needed. Before the first release, falls back to cargo.
fn update() -> Result<()> {
    let repo = env!("CARGO_PKG_REPOSITORY");
    let current = env!("CARGO_PKG_VERSION");
    println!("{BLUE}{BOLD}◆{RESET} Checking for updates {DIM}(installed: v{current}){RESET}\n");

    let Some(tag) = latest_release(repo) else {
        return update_with_cargo(repo);
    };
    let latest = tag.trim_start_matches('v');
    if !is_newer(latest, current) {
        println!("{GREEN}{BOLD}✔{RESET} super-docker v{current} is the latest version");
        return Ok(());
    }
    println!("  Updating {BOLD}v{current}{RESET} → {BOLD}v{latest}{RESET}\n");

    let mut cmd = if cfg!(windows) {
        let url = format!("{repo}/releases/download/{tag}/super-docker-installer.ps1");
        let mut c = Command::new("powershell");
        c.args(["-ExecutionPolicy", "Bypass", "-NoProfile", "-Command", &format!("irm {url} | iex")]);
        c
    } else {
        let url = format!("{repo}/releases/download/{tag}/super-docker-installer.sh");
        let mut c = Command::new("sh");
        c.args(["-c", &format!("curl --proto '=https' --tlsv1.2 -LsSf '{url}' | sh")]);
        c
    };
    // "Unmanaged" installs put the binary straight into this folder and don't touch PATH.
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
        cmd.env("SUPER_DOCKER_UNMANAGED_INSTALL", dir);
    }
    let status = cmd.status().context("failed to run the installer")?;
    if !status.success() {
        bail!("the update failed ({status}). The installed version is unchanged");
    }
    println!("\n{GREEN}{BOLD}✔{RESET} super-docker is now v{latest}");
    Ok(())
}

/// Tag of the latest GitHub release (`v0.2.0`), from where `/releases/latest`
/// redirects. `None` when there is no release or GitHub can't be reached.
fn latest_release(repo: &str) -> Option<String> {
    let out = Command::new("curl")
        .args(["-fsSL", "-o", if cfg!(windows) { "NUL" } else { "/dev/null" }, "-w", "%{url_effective}"])
        .arg(format!("{repo}/releases/latest"))
        .output()
        .ok()?;
    let url = String::from_utf8_lossy(&out.stdout);
    url.rsplit_once("/releases/tag/").map(|(_, tag)| tag.trim().to_string()).filter(|t| !t.is_empty())
}

/// Compares `1.2.3` style versions; anything unparsable counts as not newer.
fn is_newer(latest: &str, current: &str) -> bool {
    let parse = |v: &str| -> Option<Vec<u64>> {
        v.split(['-', '+']).next()?.split('.').map(|n| n.parse().ok()).collect()
    };
    match (parse(latest), parse(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

fn update_with_cargo(repo: &str) -> Result<()> {
    println!("  {DIM}No release found on GitHub; building the latest commit with cargo.{RESET}\n");
    let status = match Command::new("cargo").args(["install", "--locked", "--git", repo, "super-docker"]).status() {
        Ok(s) => s,
        Err(e) if e.kind() == io::ErrorKind::NotFound => bail!(
            "couldn't find a release on GitHub, and cargo is not installed to build one. \
             Check your connection, or see {repo}#install"
        ),
        Err(e) => return Err(e).context("failed to run cargo"),
    };
    if !status.success() {
        bail!("the update failed ({status}). The installed version is unchanged");
    }
    println!("\n{GREEN}{BOLD}✔{RESET} super-docker is up to date");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn compares_versions_numerically() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("0.10.0", "0.9.3"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
        assert!(!is_newer("garbage", "0.1.0"));
    }
}
