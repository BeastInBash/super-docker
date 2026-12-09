//! `docker inspect`, boiled down to what a developer looks for: how to get in
//! (user, password, port, URL), then ports, networks, mounts and environment.

use std::process::Command;

use crate::docker::{self, Container};
use crate::services::{Answers, Service, get, is_yes};

/// Shown in place of a hidden secret.
pub const MASK: &str = "••••••••";

/// One value on the inspect screen. Every string in `hide` is masked until
/// secrets are revealed (a password, or the password inside a URL).
#[derive(Clone, Debug)]
pub struct Item {
    pub label: String,
    pub value: String,
    pub hide: Vec<String>,
}

impl Item {
    fn plain(label: impl Into<String>, value: impl Into<String>) -> Self {
        Item { label: label.into(), value: value.into(), hide: vec![] }
    }

    fn secret(label: impl Into<String>, value: impl Into<String>) -> Self {
        let value = value.into();
        let hide = if value.is_empty() { vec![] } else { vec![value.clone()] };
        Item { label: label.into(), value, hide }
    }

    pub fn is_secret(&self) -> bool {
        !self.hide.is_empty()
    }

    pub fn shown(&self, reveal: bool) -> String {
        if self.value.is_empty() {
            return "(empty)".into();
        }
        if reveal || self.hide.is_empty() {
            return self.value.clone();
        }
        if self.hide.contains(&self.value) {
            return MASK.into();
        }
        self.hide.iter().fold(self.value.clone(), |v, h| v.replace(h.as_str(), MASK))
    }
}

#[derive(Clone, Debug, Default)]
pub struct Detail {
    pub name: String,
    /// How to reach the service: credentials, host port, connection URLs.
    pub access: Vec<Item>,
    pub overview: Vec<Item>,
    /// (container port, where it is published on the host).
    pub ports: Vec<(String, String)>,
    /// (network, IP address, gateway).
    pub networks: Vec<[String; 3]>,
    /// (type, volume or host path, path in the container, rw/ro).
    pub mounts: Vec<[String; 4]>,
    pub env: Vec<Item>,
    pub labels: Vec<(String, String)>,
    /// Index in `access` of what `y` copies: the connection URL, else the first
    /// published address.
    pub primary: Option<usize>,
}

/// One `kind\tfield…` line per fact, so no JSON parser is needed.
/// Docker evaluates this against the raw JSON with missing keys as errors,
/// so every key that can be absent is read with `index`.
const TEMPLATE: &str = concat!(
    "id\t{{.Id}}\n",
    "image\t{{.Config.Image}}\n",
    "created\t{{.Created}}\n",
    "state\t{{.State.Status}}\n",
    "exit\t{{.State.ExitCode}}\n",
    "started\t{{.State.StartedAt}}\n",
    "finished\t{{.State.FinishedAt}}\n",
    "health\t{{with index .State \"Health\"}}{{index . \"Status\"}}{{end}}\n",
    "restart\t{{with index .HostConfig \"RestartPolicy\"}}{{index . \"Name\"}}{{end}}\n",
    "restarts\t{{index . \"RestartCount\"}}\n",
    "memory\t{{index .HostConfig \"Memory\"}}\n",
    "workdir\t{{index .Config \"WorkingDir\"}}\n",
    "user\t{{index .Config \"User\"}}\n",
    "{{range index .Config \"Entrypoint\"}}entry\t{{.}}\n{{end}}",
    "{{range index .Config \"Cmd\"}}cmd\t{{.}}\n{{end}}",
    "{{range index .Config \"Env\"}}env\t{{.}}\n{{end}}",
    "{{range $p, $_ := index .Config \"ExposedPorts\"}}exposed\t{{$p}}\n{{end}}",
    "{{range $p, $b := index .HostConfig \"PortBindings\"}}bound\t{{$p}}\t{{range $b}}{{index . \"HostIp\"}}|{{index . \"HostPort\"}} {{end}}\n{{end}}",
    "{{range $p, $b := index .NetworkSettings \"Ports\"}}live\t{{$p}}\t{{range $b}}{{index . \"HostIp\"}}|{{index . \"HostPort\"}} {{end}}\n{{end}}",
    "{{range $n, $c := index .NetworkSettings \"Networks\"}}net\t{{$n}}\t{{index $c \"IPAddress\"}}\t{{index $c \"Gateway\"}}\n{{end}}",
    "{{range index . \"Mounts\"}}mount\t{{index . \"Type\"}}\t{{with index . \"Name\"}}{{.}}{{else}}{{index . \"Source\"}}{{end}}\t{{index . \"Destination\"}}\t{{index . \"RW\"}}\n{{end}}",
    "{{range $k, $v := index .Config \"Labels\"}}label\t{{$k}}\t{{$v}}\n{{end}}",
);

pub fn load(c: &Container, svc: Option<&Service>) -> Result<Detail, String> {
    let out = Command::new("docker")
        .args(["inspect", "--type", "container", "-f", TEMPLATE, &c.name])
        .output()
        .map_err(|e| format!("could not run docker: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("docker inspect failed: {}", err.trim()));
    }
    Ok(parse(&c.name, &String::from_utf8_lossy(&out.stdout), svc))
}

fn parse(name: &str, raw: &str, svc: Option<&Service>) -> Detail {
    let rows: Vec<Vec<&str>> = raw.lines().map(|l| l.split('\t').collect()).collect();
    let one = |kind: &str| -> String {
        rows.iter().find(|r| r[0] == kind).and_then(|r| r.get(1)).map(|s| s.to_string()).unwrap_or_default()
    };
    let all = |kind: &str| -> Vec<&Vec<&str>> { rows.iter().filter(|r| r[0] == kind).collect() };

    let env: Vec<(&str, &str)> = all("env").iter().filter_map(|r| r.get(1)?.split_once('=')).collect();
    let cmd: Vec<&str> = all("cmd").iter().filter_map(|r| r.get(1).copied()).collect();
    let entry: Vec<&str> = all("entry").iter().filter_map(|r| r.get(1).copied()).collect();

    // Ports: the live bindings while running (they include random host ports), else the configured ones.
    let live = all("live");
    let bindings = if live.is_empty() { all("bound") } else { live };
    let mut ports: Vec<(String, String)> = vec![];
    for r in &bindings {
        let inner = r.get(1).unwrap_or(&"").to_string();
        let mut hosts: Vec<String> = vec![];
        for b in r.get(2).unwrap_or(&"").split_whitespace() {
            let (ip, port) = b.split_once('|').unwrap_or(("", b));
            if port.is_empty() {
                continue;
            }
            let h = if matches!(ip, "" | "0.0.0.0" | "::") { format!("localhost:{port}") } else { format!("{ip}:{port}") };
            if !hosts.contains(&h) {
                hosts.push(h);
            }
        }
        if !hosts.is_empty() {
            ports.push((inner, hosts.join(", ")));
        }
    }
    for r in all("exposed") {
        let p = r.get(1).unwrap_or(&"").to_string();
        if !ports.iter().any(|(inner, _)| *inner == p) {
            ports.push((p, "not published".into()));
        }
    }
    ports.sort_by_key(|(p, _)| p.split('/').next().and_then(|n| n.parse::<u32>().ok()).unwrap_or(u32::MAX));
    let host_port = |container: u16| {
        let key = format!("{container}/tcp");
        bindings.iter().find(|r| r.get(1) == Some(&key.as_str())).and_then(|r| {
            r.get(2)?.split_whitespace().filter_map(|b| b.split_once('|')).map(|(_, p)| p).find(|p| !p.is_empty())
        })
    };

    // Access: what you need to connect.
    let mut access = vec![];
    let mut primary = None;
    let mut secrets: Vec<String> = vec![];
    match svc {
        Some(s) => {
            let mut a = docker::answers_for(name, s.id, &env, &cmd);
            for p in s.ports {
                a.insert(p.key.into(), host_port(p.container).unwrap_or("").into());
            }
            a.insert("version".into(), one("image").rsplit_once(':').map(|(_, t)| t.to_string()).unwrap_or_default());
            access = service_access(s, &a);
            secrets.extend(access.iter().flat_map(|i| i.hide.clone()));
            for p in s.ports {
                let item = match host_port(p.container) {
                    Some(hp) => Item::plain(p.label.replace(" host port", "").replace("Host port", "Host"), format!("localhost:{hp}")),
                    None => Item::plain("Host", format!("{} not published", p.container)),
                };
                access.push(item);
            }
            if s.ports.iter().all(|p| host_port(p.container).is_some()) {
                for (label, url) in (s.connection)(&a) {
                    primary = primary.or(Some(access.len()));
                    let hide = secrets.iter().flat_map(|p| [crate::services::enc(p), p.clone()]).collect();
                    access.push(Item { label: label.into(), value: url, hide });
                }
            }
        }
        None => {
            for (k, v) in &env {
                if is_secret_key(k) {
                    access.push(Item::secret(*k, *v));
                    secrets.push(v.to_string());
                } else if is_user_key(k) {
                    access.push(Item::plain(*k, *v));
                }
            }
            for (inner, host) in &ports {
                if host != "not published" {
                    primary = primary.or(Some(access.len()));
                    access.push(Item::plain(format!("Port {inner}"), host.clone()));
                }
            }
        }
    }
    secrets.retain(|s| !s.is_empty());

    // Overview.
    let id = one("id");
    let state = one("state");
    let mut status = state.clone();
    if state == "exited" {
        status = format!("exited (code {})", one("exit"));
    }
    let health = one("health");
    if !health.is_empty() && state == "running" {
        status = format!("{status} · {health}");
    }
    let mut overview = vec![
        Item::plain("Status", status),
        Item::plain("Image", one("image")),
        Item::plain("ID", id.chars().take(12).collect::<String>()),
        Item::plain("Created", when(&one("created"))),
    ];
    if state == "running" {
        overview.push(Item::plain("Started", when(&one("started"))));
    } else if !one("finished").starts_with("0001") {
        overview.push(Item::plain("Stopped", when(&one("finished"))));
    }
    let restart = match one("restart").as_str() {
        "" | "no" => "no".to_string(),
        r => r.to_string(),
    };
    let count = one("restarts");
    overview.push(Item::plain(
        "Restart",
        if count == "0" || count.is_empty() { restart } else { format!("{restart} (restarted {count}×)") },
    ));
    let command: Vec<String> = entry.iter().chain(&cmd).map(|a| quote(a)).collect();
    if !command.is_empty() {
        overview.push(Item { label: "Command".into(), value: command.join(" "), hide: secrets.clone() });
    }
    let mem: u64 = one("memory").parse().unwrap_or(0);
    if mem > 0 {
        overview.push(Item::plain("Memory", format!("{} MiB", mem / (1024 * 1024))));
    }
    for (k, label) in [("workdir", "Workdir"), ("user", "Runs as")] {
        let v = one(k);
        if !v.is_empty() {
            overview.push(Item::plain(label, v));
        }
    }
    let labels: Vec<(String, String)> =
        all("label").iter().map(|r| (r[1].to_string(), r.get(2).unwrap_or(&"").to_string())).collect();
    if let Some((_, p)) = labels.iter().find(|(k, _)| k == "com.docker.compose.project") {
        overview.push(Item::plain("Compose", p.clone()));
    }

    let env = env
        .iter()
        .map(|(k, v)| {
            if is_secret_key(k) || secrets.iter().any(|s| s == v) {
                Item::secret(*k, *v)
            } else {
                Item::plain(*k, *v)
            }
        })
        .collect();
    let networks = all("net")
        .iter()
        .map(|r| {
            let f = |i: usize| r.get(i).filter(|s| !s.is_empty()).map_or("—".to_string(), |s| s.to_string());
            [f(1), f(2), f(3)]
        })
        .collect();
    let mounts = all("mount")
        .iter()
        .map(|r| {
            let f = |i: usize| r.get(i).unwrap_or(&"").to_string();
            [f(1), f(2), f(3), if f(4) == "true" { "rw".into() } else { "ro".into() }]
        })
        .collect();

    Detail { name: name.to_string(), access, overview, ports, networks, mounts, env, labels, primary }
}

/// Credentials for a service super-docker knows, from its rebuilt answers.
fn service_access(s: &Service, a: &Answers) -> Vec<Item> {
    let mut out = vec![];
    let mut put = |item: Item| {
        if !item.value.is_empty() {
            out.push(item);
        }
    };
    match s.id {
        "postgres" => {
            put(Item::plain("Username", get(a, "user")));
            put(Item::secret("Password", get(a, "password")));
            put(Item::plain("Database", get(a, "db")));
        }
        "mysql" | "mariadb" => {
            put(Item::plain("Username", "root"));
            put(Item::secret("Password", get(a, "root_password")));
            put(Item::plain("App user", get(a, "user")));
            put(Item::secret("App password", get(a, "user_password")));
            put(Item::plain("Database", get(a, "db")));
        }
        "mongodb" if is_yes(a, "auth") => {
            put(Item::plain("Username", get(a, "user")));
            put(Item::secret("Password", get(a, "password")));
            put(Item::plain("Auth DB", "admin"));
        }
        "redis" | "valkey" if is_yes(a, "auth") => put(Item::secret("Password", get(a, "password"))),
        "qdrant" if is_yes(a, "auth") => put(Item::secret("API key", get(a, "password"))),
        "mongodb" | "redis" | "valkey" | "qdrant" => put(Item::plain("Auth", "off (no password)")),
        "clickhouse" => {
            put(Item::plain("Username", get(a, "user")));
            put(Item::secret("Password", get(a, "password")));
            put(Item::plain("Database", get(a, "db")));
        }
        "neo4j" => {
            put(Item::plain("Username", "neo4j"));
            put(Item::secret("Password", get(a, "password")));
        }
        "mailpit" | "kafka" => put(Item::plain("Auth", "none")),
        "rabbitmq" => {
            put(Item::plain("Username", get(a, "user")));
            put(Item::secret("Password", get(a, "password")));
        }
        _ => {}
    }
    out
}

/// `DB_PASSWORD`, `SECRET_KEY`, `API_TOKEN`… but not `ACCESS_TOKEN_EXPIRE_MINUTES`
/// or `LLM_MAX_TOKENS`: the last word decides, unless the name says password/secret.
fn is_secret_key(k: &str) -> bool {
    let k = k.to_ascii_uppercase();
    let last = k.rsplit(['_', '-', '.']).next().unwrap_or(&k);
    matches!(last, "PASSWORD" | "PASSWD" | "PASS" | "PWD" | "SECRET" | "TOKEN" | "KEY" | "CREDENTIALS" | "AUTH")
        || k.contains("PASSWORD")
        || k.contains("SECRET")
}

fn is_user_key(k: &str) -> bool {
    let k = k.to_ascii_uppercase();
    k.ends_with("_USER") || k.ends_with("_USERNAME") || k == "USER" || k == "USERNAME"
}

/// "2026-12-07T09:41:03.123456789Z" → "2026-12-07 09:41:03 UTC".
fn when(ts: &str) -> String {
    match ts.split_once('T') {
        Some((date, time)) => {
            let time = time.split(['.', 'Z', '+']).next().unwrap_or(time);
            format!("{date} {time} UTC")
        }
        None => ts.to_string(),
    }
}

fn quote(arg: &str) -> String {
    if arg.is_empty() || arg.contains([' ', '"', '\'']) {
        format!("{arg:?}")
    } else {
        arg.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services;

    const PG: &str = "id\tabcdef0123456789\n\
image\tpostgres:18\n\
state\trunning\n\
started\t2026-12-07T09:41:03.123Z\n\
cmd\tpostgres\n\
env\tPOSTGRES_USER=app\n\
env\tPOSTGRES_PASSWORD=s3cr3t!\n\
env\tPOSTGRES_DB=shop\n\
env\tPATH=/usr/bin\n\
exposed\t5432/tcp\n\
live\t5432/tcp\t0.0.0.0|5433 ::|5433 \n\
net\tbridge\t172.17.0.2\t172.17.0.1\n\
mount\tvolume\tpgdata\t/var/lib/postgresql\ttrue\n";

    #[test]
    fn known_service_shows_credentials_port_and_masked_url() {
        let all = services::all();
        let pg = all.iter().find(|s| s.id == "postgres");
        let d = parse("db", PG, pg);
        let get = |l: &str| d.access.iter().find(|i| i.label == l).unwrap();
        assert_eq!(get("Username").value, "app");
        assert_eq!(get("Password").shown(false), MASK);
        assert_eq!(get("Password").shown(true), "s3cr3t!");
        assert_eq!(get("Host").value, "localhost:5433");
        assert_eq!(get("Database").value, "shop");
        assert_eq!(d.access[d.primary.unwrap()].label, "URL");
        let url = get("URL");
        assert_eq!(url.shown(true), "postgresql://app:s3cr3t%21@localhost:5433/shop");
        assert!(!url.shown(false).contains("s3cr3t"));
        assert_eq!(d.ports, vec![("5432/tcp".to_string(), "localhost:5433".to_string())]);
        let pw = d.env.iter().find(|i| i.label == "POSTGRES_PASSWORD").unwrap();
        assert!(pw.is_secret());
        assert!(!d.env.iter().find(|i| i.label == "PATH").unwrap().is_secret());
    }

    #[test]
    fn secret_names() {
        for k in ["DB_PASSWORD", "SECRET_KEY", "API_TOKEN", "OPENAI_API_KEY", "MYSQL_PWD", "AWS_SECRET_ACCESS_KEY"] {
            assert!(is_secret_key(k), "{k}");
        }
        for k in ["ACCESS_TOKEN_EXPIRE_MINUTES", "LLM_MAX_TOKENS", "DB_USER", "PATH", "PASSWORD_MIN_LENGTH_HINT"] {
            assert!(!is_secret_key(k) || k.contains("PASSWORD"), "{k}");
        }
    }

    #[test]
    fn unknown_service_guesses_from_env_and_flags_unpublished_ports() {
        let raw = "image\tacme/api\nstate\texited\nexit\t1\nenv\tAPI_TOKEN=xyz\nenv\tDB_USER=bob\nexposed\t8080/tcp\n";
        let d = parse("api", raw, None);
        assert_eq!(d.access.len(), 2);
        assert!(d.access.iter().any(|i| i.label == "API_TOKEN" && i.shown(false) == MASK));
        assert_eq!(d.ports, vec![("8080/tcp".to_string(), "not published".to_string())]);
        assert_eq!(d.overview[0].value, "exited (code 1)");
    }

    #[test]
    fn redis_password_in_command_is_hidden() {
        let all = services::all();
        let redis = all.iter().find(|s| s.id == "redis");
        let raw = "image\tredis:7\ncmd\tredis-server\ncmd\t--requirepass\ncmd\thunter2\n";
        let d = parse("r", raw, redis);
        let cmd = d.overview.iter().find(|i| i.label == "Command").unwrap();
        assert!(!cmd.shown(false).contains("hunter2"));
        assert!(cmd.shown(true).contains("hunter2"));
    }
}
