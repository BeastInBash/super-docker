//! Talking to Docker: probing the daemon, building and rendering the run command.

use std::net::TcpListener;
use std::process::Command;

use crate::services::{Answers, Service, get, is_yes};

pub const MANAGED_LABEL: &str = "managed-by=super-docker";

#[derive(Debug, Default)]
pub struct DockerInfo {
    /// Server version, or `None` when the daemon is unreachable.
    pub version: Option<String>,
    /// Names of all existing containers (running or not).
    pub containers: Vec<String>,
}

pub fn probe() -> DockerInfo {
    let output = |args: &[&str]| {
        Command::new("docker")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let version = output(&["version", "--format", "{{.Server.Version}}"]).filter(|v| !v.is_empty());
    let containers = if version.is_some() {
        output(&["ps", "-a", "--format", "{{.Names}}"])
            .map(|s| s.lines().map(str::to_string).collect())
            .unwrap_or_default()
    } else {
        vec![]
    };
    DockerInfo { version, containers }
}

/// True when nothing on this machine is listening on `port`.
pub fn port_free(port: u16) -> bool {
    TcpListener::bind(("0.0.0.0", port)).is_ok()
}

pub struct DockerCommand {
    pub flags: Vec<(String, Option<String>)>,
    pub image: String,
    pub args: Vec<String>,
}

impl DockerCommand {
    /// Arguments for `docker` (starting with `run`).
    pub fn argv(&self) -> Vec<String> {
        let mut v = vec!["run".to_string()];
        for (flag, value) in &self.flags {
            v.push(flag.clone());
            v.extend(value.clone());
        }
        v.push(self.image.clone());
        v.extend(self.args.iter().cloned());
        v
    }

    /// Multi-line, copy-pasteable shell rendering.
    pub fn pretty(&self) -> Vec<String> {
        let mut lines = vec!["docker run \\".to_string()];
        for (flag, value) in &self.flags {
            match value {
                Some(v) => lines.push(format!("  {flag} {} \\", shell_quote(v))),
                None => lines.push(format!("  {flag} \\")),
            }
        }
        let mut last = format!("  {}", self.image);
        for a in &self.args {
            last.push(' ');
            last.push_str(&shell_quote(a));
        }
        lines.push(last);
        lines
    }
}

pub fn build(svc: &Service, a: &Answers) -> DockerCommand {
    let mut flags: Vec<(String, Option<String>)> = vec![
        ("-d".into(), None),
        ("--name".into(), Some(get(a, "name").into())),
        ("--restart".into(), Some(get(a, "restart").into())),
    ];
    for p in svc.ports {
        flags.push(("-p".into(), Some(format!("{}:{}", get(a, p.key), p.container))));
    }
    for (k, v) in (svc.env)(a) {
        flags.push(("-e".into(), Some(format!("{k}={v}"))));
    }
    if let Some(dir) = svc.data_dir
        && is_yes(a, "persist")
    {
        flags.push(("-v".into(), Some(format!("{}:{}", get(a, "volume"), dir(a)))));
    }
    for (k, v) in (svc.docker_args)(a) {
        flags.push((k, Some(v)));
    }
    flags.push(("--label".into(), Some(MANAGED_LABEL.into())));
    flags.push(("--label".into(), Some(format!("super-docker.service={}", svc.id))));

    DockerCommand { flags, image: svc.image_ref(a), args: (svc.args)(a) }
}

pub fn shell_quote(s: &str) -> String {
    let safe = !s.is_empty()
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=@,+%•".contains(c));
    if safe { s.to_string() } else { format!("'{}'", s.replace('\'', r"'\''")) }
}
