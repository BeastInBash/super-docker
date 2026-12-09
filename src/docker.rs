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

// ---------------------------------------------------------------- containers

#[derive(Clone, Debug, PartialEq)]
pub struct Container {
    pub name: String,
    pub image: String,
    pub running: bool,
    /// Human status from docker, e.g. "Up 3 hours" or "Exited (0) 2 days ago".
    pub status: String,
    /// Published ports as "host→container/proto", without IPv4/IPv6 duplicates.
    pub ports: Vec<String>,
    /// The super-docker service id from the container's label, if it has one.
    pub service: String,
}

/// Every container, running ones first. `None` when docker can't be reached.
pub fn containers() -> Option<Vec<Container>> {
    const FORMAT: &str = "{{.Names}}\t{{.Image}}\t{{.State}}\t{{.Status}}\t{{.Ports}}\t{{.Label \"super-docker.service\"}}";
    let out = Command::new("docker").args(["ps", "-a", "--format", FORMAT]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let mut list: Vec<Container> = String::from_utf8_lossy(&out.stdout).lines().filter_map(parse_container).collect();
    list.sort_by(|a, b| b.running.cmp(&a.running).then_with(|| a.name.cmp(&b.name)));
    Some(list)
}

fn parse_container(line: &str) -> Option<Container> {
    let mut f = line.split('\t');
    let name = f.next()?.to_string();
    let image = f.next()?.to_string();
    let running = f.next()? == "running";
    let status = f.next().unwrap_or("").to_string();
    let ports = short_ports(f.next().unwrap_or(""));
    let service = f.next().unwrap_or("").to_string();
    Some(Container { name, image, running, status, ports, service })
}

/// "0.0.0.0:5432->5432/tcp, [::]:5432->5432/tcp, 8080/tcp" → ["5432→5432/tcp"].
/// Unpublished ports are left out: they can't be reached from the host anyway.
fn short_ports(s: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for p in s.split(", ") {
        let Some((host, inner)) = p.split_once("->") else { continue };
        let host_port = host.rsplit(':').next().unwrap_or(host);
        let item = format!("{host_port}→{inner}");
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

pub fn is_running(container: &str) -> bool {
    Command::new("docker")
        .args(["inspect", "-f", "{{.State.Running}}", container])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "true")
}

/// The catalogue service a container runs: from super-docker's label, else
/// from its image (`postgres:16`, `docker.io/library/redis`, `mongo@sha256:…`).
pub fn service_of<'a>(c: &Container, services: &'a [Service]) -> Option<&'a Service> {
    if let Some(s) = services.iter().find(|s| s.id == c.service) {
        return Some(s);
    }
    // Drop the tag or digest, then Docker Hub's implied prefixes, and compare
    // the whole repository path: `qdrant/qdrant` matches, `myorg/postgres` doesn't.
    let (path, last) = c.image.rsplit_once('/').unwrap_or(("", &c.image));
    let last = last.split(['@', ':']).next().unwrap_or(last);
    let repo = if path.is_empty() { last.to_string() } else { format!("{path}/{last}") };
    let repo = repo.trim_start_matches("docker.io/").trim_start_matches("library/");
    services.iter().find(|s| s.image == repo)
}

/// Rebuild the answers a client needs (user, password, database…) from what
/// the container was started with, so existing containers open logged in.
pub fn answers_from(container: &str, service_id: &str) -> Answers {
    let out = Command::new("docker")
        .args([
            "inspect",
            "-f",
            "{{range .Config.Env}}{{println .}}{{end}}--super-docker-cmd--\n{{range .Config.Cmd}}{{println .}}{{end}}",
            container,
        ])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let (env, cmd) = out.split_once("--super-docker-cmd--\n").unwrap_or((&out, ""));
    let env: Vec<(&str, &str)> = env.lines().filter_map(|l| l.split_once('=')).collect();
    let cmd: Vec<&str> = cmd.lines().collect();
    answers_for(container, service_id, &env, &cmd)
}

pub fn answers_for(container: &str, service_id: &str, env: &[(&str, &str)], cmd: &[&str]) -> Answers {
    let var = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.to_string()))
            .unwrap_or_default()
    };
    let mut a = Answers::new();
    let mut set = |k: &str, v: String| {
        a.insert(k.to_string(), v);
    };
    set("name", container.to_string());
    match service_id {
        "postgres" => {
            let user = Some(var(&["POSTGRES_USER"])).filter(|u| !u.is_empty()).unwrap_or_else(|| "postgres".into());
            let db = Some(var(&["POSTGRES_DB"])).filter(|d| !d.is_empty()).unwrap_or_else(|| user.clone());
            set("password", var(&["POSTGRES_PASSWORD"]));
            set("user", user);
            set("db", db);
        }
        "mysql" => {
            set("root_password", var(&["MYSQL_ROOT_PASSWORD"]));
            set("db", var(&["MYSQL_DATABASE"]));
            set("user", var(&["MYSQL_USER"]));
            set("user_password", var(&["MYSQL_PASSWORD"]));
        }
        "mariadb" => {
            set("root_password", var(&["MARIADB_ROOT_PASSWORD", "MYSQL_ROOT_PASSWORD"]));
            set("db", var(&["MARIADB_DATABASE", "MYSQL_DATABASE"]));
            set("user", var(&["MARIADB_USER", "MYSQL_USER"]));
            set("user_password", var(&["MARIADB_PASSWORD", "MYSQL_PASSWORD"]));
        }
        "clickhouse" => {
            let user = var(&["CLICKHOUSE_USER"]);
            let db = var(&["CLICKHOUSE_DB"]);
            set("user", if user.is_empty() { "default".into() } else { user });
            set("password", var(&["CLICKHOUSE_PASSWORD"]));
            set("db", if db.is_empty() { "default".into() } else { db });
        }
        "neo4j" => {
            let auth = var(&["NEO4J_AUTH"]);
            set("password", auth.split_once('/').map(|(_, p)| p.to_string()).unwrap_or_default());
        }
        "qdrant" => {
            let key = var(&["QDRANT__SERVICE__API_KEY"]);
            set("auth", if key.is_empty() { "no" } else { "yes" }.into());
            set("password", key);
        }
        "rabbitmq" => {
            let user = var(&["RABBITMQ_DEFAULT_USER"]);
            let pass = var(&["RABBITMQ_DEFAULT_PASS"]);
            set("user", if user.is_empty() { "guest".into() } else { user });
            set("password", if pass.is_empty() { "guest".into() } else { pass });
        }
        "mongodb" => {
            let user = var(&["MONGO_INITDB_ROOT_USERNAME"]);
            set("auth", if user.is_empty() { "no" } else { "yes" }.into());
            set("user", user);
            set("password", var(&["MONGO_INITDB_ROOT_PASSWORD"]));
        }
        "redis" | "valkey" => {
            let pw = cmd.windows(2).find(|w| w[0] == "--requirepass").map(|w| w[1].to_string()).unwrap_or_default();
            set("auth", if pw.is_empty() { "no" } else { "yes" }.into());
            set("password", pw);
        }
        _ => {}
    }
    a
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Job {
    Start,
    Stop,
    Restart,
    Remove,
}

impl Job {
    pub fn doing(self) -> &'static str {
        match self {
            Job::Start => "Starting",
            Job::Stop => "Stopping",
            Job::Restart => "Restarting",
            Job::Remove => "Removing",
        }
    }

    pub fn done(self) -> &'static str {
        match self {
            Job::Start => "Started",
            Job::Stop => "Stopped",
            Job::Restart => "Restarted",
            Job::Remove => "Removed",
        }
    }

    /// Run it, returning docker's error message on failure.
    pub fn run(self, container: &str) -> Result<(), String> {
        let args: &[&str] = match self {
            Job::Start => &["start"],
            Job::Stop => &["stop"],
            Job::Restart => &["restart"],
            Job::Remove => &["rm", "-f"],
        };
        let out = Command::new("docker")
            .args(args)
            .arg(container)
            .output()
            .map_err(|e| format!("failed to run docker: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            let err = String::from_utf8_lossy(&out.stderr);
            Err(err.trim().trim_start_matches("Error response from daemon: ").to_string())
        }
    }
}

pub fn shell_quote(s: &str) -> String {
    let safe = !s.is_empty()
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=@,+%•".contains(c));
    if safe { s.to_string() } else { format!("'{}'", s.replace('\'', r"'\''")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services;

    fn container(image: &str, label: &str) -> Container {
        Container {
            name: "x".into(),
            image: image.into(),
            running: true,
            status: String::new(),
            ports: vec![],
            service: label.into(),
        }
    }

    #[test]
    fn parses_docker_ps_lines() {
        let c = parse_container(
            "pg\tpostgres:18\trunning\tUp 2 hours\t0.0.0.0:5432->5432/tcp, [::]:5432->5432/tcp, 9000/tcp\tpostgres",
        )
        .unwrap();
        assert_eq!(c.name, "pg");
        assert!(c.running);
        assert_eq!(c.ports, vec!["5432→5432/tcp"]);
        assert_eq!(c.service, "postgres");
        let stopped = parse_container("old\tredis\texited\tExited (0) 2 days ago\t\t").unwrap();
        assert!(!stopped.running);
        assert!(stopped.ports.is_empty());
    }

    #[test]
    fn recognises_services_by_label_or_official_image() {
        let all = services::all();
        let id = |c: &Container| service_of(c, &all).map(|s| s.id);
        assert_eq!(id(&container("postgres:18", "")), Some("postgres"));
        assert_eq!(id(&container("docker.io/library/redis:7.2", "")), Some("redis"));
        assert_eq!(id(&container("mongo@sha256:abc", "")), Some("mongodb"));
        assert_eq!(id(&container("myorg/postgres:16", "")), None);
        assert_eq!(id(&container("custom-image", "mariadb")), Some("mariadb"));
        assert_eq!(id(&container("nginx", "")), None);
        assert_eq!(id(&container("qdrant/qdrant:v1.20", "")), Some("qdrant"));
        assert_eq!(id(&container("docker.io/valkey/valkey:9.2", "")), Some("valkey"));
        assert_eq!(id(&container("apache/kafka@sha256:abc", "")), Some("kafka"));
        assert_eq!(id(&container("clickhouse:lts", "")), Some("clickhouse"));
    }

    #[test]
    fn rebuilds_client_answers_from_container_config() {
        let pg = answers_for("db", "postgres", &[("POSTGRES_PASSWORD", "pw")], &[]);
        assert_eq!((get(&pg, "user"), get(&pg, "db"), get(&pg, "password")), ("postgres", "postgres", "pw"));

        let maria = answers_for("m", "mariadb", &[("MYSQL_ROOT_PASSWORD", "r"), ("MARIADB_DATABASE", "app")], &[]);
        assert_eq!((get(&maria, "root_password"), get(&maria, "db")), ("r", "app"));

        let mongo = answers_for("m", "mongodb", &[], &[]);
        assert!(!is_yes(&mongo, "auth"));

        let redis = answers_for("r", "redis", &[], &["redis-server", "--requirepass", "s3cret", "--appendonly", "yes"]);
        assert!(is_yes(&redis, "auth"));
        assert_eq!(get(&redis, "password"), "s3cret");
    }
}
