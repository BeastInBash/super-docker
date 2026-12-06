//! Service catalogue: every supported service, the questions it asks and how
//! the answers turn into a `docker run` invocation.

use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::time::{SystemTime, UNIX_EPOCH};

use ratatui::style::Color;

pub type Answers = HashMap<String, String>;

/// Answer for `key`, or an empty string when it was never asked.
pub fn get<'a>(a: &'a Answers, key: &str) -> &'a str {
    a.get(key).map(String::as_str).unwrap_or("")
}

pub fn is_yes(a: &Answers, key: &str) -> bool {
    get(a, key) == "yes"
}

#[derive(Clone, Debug, PartialEq)]
pub enum FieldKind {
    Text,
    Password,
    Port,
    Number,
    Select(Vec<String>),
    Confirm,
}

#[derive(Clone)]
pub enum DefaultValue {
    Static(String),
    Derived(fn(&Answers) -> String),
}

type Validator = fn(&str, &Answers) -> Result<(), String>;

#[derive(Clone)]
pub struct Field {
    pub key: &'static str,
    pub label: String,
    pub help: String,
    pub kind: FieldKind,
    pub default: DefaultValue,
    pub optional: bool,
    pub when: Option<fn(&Answers) -> bool>,
    pub validate: Option<Validator>,
}

impl Field {
    fn new(key: &'static str, label: &str, help: &str, kind: FieldKind) -> Self {
        Self {
            key,
            label: label.to_string(),
            help: help.to_string(),
            kind,
            default: DefaultValue::Static(String::new()),
            optional: false,
            when: None,
            validate: None,
        }
    }

    pub fn text(key: &'static str, label: &str, help: &str) -> Self {
        Self::new(key, label, help, FieldKind::Text)
    }

    /// Password field, pre-loaded with a freshly generated password as default.
    pub fn password(key: &'static str, label: &str, help: &str) -> Self {
        Self::new(key, label, help, FieldKind::Password).default(&generate_password(20))
    }

    pub fn port(key: &'static str, label: &str, container: u16) -> Self {
        let help = format!(
            "Port on your machine that forwards to the container's port {container}."
        );
        Self::new(key, label, &help, FieldKind::Port).default(&container.to_string())
    }

    pub fn number(key: &'static str, label: &str, help: &str, default: u32) -> Self {
        Self::new(key, label, help, FieldKind::Number).default(&default.to_string())
    }

    pub fn select(key: &'static str, label: &str, help: &str, options: &[&str]) -> Self {
        let opts: Vec<String> = options.iter().map(|s| s.to_string()).collect();
        let first = opts.first().cloned().unwrap_or_default();
        Self::new(key, label, help, FieldKind::Select(opts)).default(&first)
    }

    pub fn confirm(key: &'static str, label: &str, help: &str, default: bool) -> Self {
        Self::new(key, label, help, FieldKind::Confirm).default(if default { "yes" } else { "no" })
    }

    pub fn default(mut self, v: &str) -> Self {
        self.default = DefaultValue::Static(v.to_string());
        self
    }

    pub fn derived(mut self, f: fn(&Answers) -> String) -> Self {
        self.default = DefaultValue::Derived(f);
        self
    }

    pub fn optional(mut self) -> Self {
        self.optional = true;
        self
    }

    pub fn when(mut self, f: fn(&Answers) -> bool) -> Self {
        self.when = Some(f);
        self
    }

    pub fn validate(mut self, f: Validator) -> Self {
        self.validate = Some(f);
        self
    }

    pub fn default_value(&self, a: &Answers) -> String {
        match &self.default {
            DefaultValue::Static(s) => s.clone(),
            DefaultValue::Derived(f) => f(a),
        }
    }

    pub fn visible(&self, a: &Answers) -> bool {
        self.when.is_none_or(|f| f(a))
    }

    pub fn is_secret(&self) -> bool {
        self.kind == FieldKind::Password
    }

    pub fn is_text_like(&self) -> bool {
        matches!(
            self.kind,
            FieldKind::Text | FieldKind::Password | FieldKind::Port | FieldKind::Number
        )
    }
}

#[derive(Clone, Copy)]
pub struct PortSpec {
    pub key: &'static str,
    pub label: &'static str,
    pub container: u16,
}

#[derive(Clone)]
pub struct Service {
    pub id: &'static str,
    pub aliases: &'static [&'static str],
    pub name: &'static str,
    pub tagline: &'static str,
    pub image: &'static str,
    pub color: Color,
    pub versions: &'static [&'static str],
    pub ports: &'static [PortSpec],
    /// Where the service keeps its data inside the container (enables volume questions).
    pub data_dir: Option<fn(&Answers) -> String>,
    /// Service-specific questions, asked after name/version/ports.
    pub fields: fn() -> Vec<Field>,
    pub env: fn(&Answers) -> Vec<(String, String)>,
    /// Extra `docker run` flags (flag, value).
    pub docker_args: fn(&Answers) -> Vec<(String, String)>,
    /// Command/arguments passed after the image.
    pub args: fn(&Answers) -> Vec<String>,
    pub connection: fn(&Answers) -> Vec<(&'static str, String)>,
    pub shell: fn(&Answers) -> String,
    /// Interactive database client offered right after the container starts.
    pub client: Option<fn(&Answers) -> Client>,
}

/// An interactive client run inside the container with `docker exec -it`.
pub struct Client {
    /// What the user is offered, e.g. "psql".
    pub name: &'static str,
    /// Environment for both commands. Values travel through docker's own
    /// environment (`-e KEY`), so passwords never show up in `ps` on the host.
    pub env: Vec<(&'static str, String)>,
    /// The interactive shell.
    pub cmd: Vec<String>,
    /// Exits 0 once the server accepts connections. It must fail while the
    /// image's first-start setup runs its temporary, local-only server.
    pub ready: Vec<String>,
}

fn sh(script: &str) -> Vec<String> {
    vec!["sh".into(), "-c".into(), script.into()]
}

pub const CUSTOM_TAG: &str = "custom…";

impl Service {
    /// The full, ordered list of questions for this service.
    pub fn questions(&self) -> Vec<Field> {
        let mut versions: Vec<&str> = self.versions.to_vec();
        versions.push(CUSTOM_TAG);

        let mut f = vec![
            Field::text(
                "name",
                "Container name",
                "Unique name for the container. Used with docker logs/exec/stop.",
            )
            .default(self.id)
            .validate(validate_docker_name),
            Field::select(
                "version",
                "Image version",
                &format!("Which tag of the `{}` image to run.", self.image),
                &versions,
            ),
            Field::text("custom_tag", "Custom tag", "Any tag published for this image on Docker Hub.")
                .when(|a| get(a, "version") == CUSTOM_TAG)
                .validate(validate_tag),
        ];
        for p in self.ports {
            f.push(Field::port(p.key, p.label, p.container));
        }
        f.extend((self.fields)());
        if self.data_dir.is_some() {
            f.push(Field::confirm(
                "persist",
                "Persist data?",
                "Store data in a Docker named volume so it survives removing or recreating the container.",
                true,
            ));
            f.push(
                Field::text("volume", "Volume name", "Docker named volume that stores the data.")
                    .derived(|a| format!("{}-data", get(a, "name")))
                    .when(|a| is_yes(a, "persist"))
                    .validate(validate_docker_name),
            );
        }
        f.push(Field::select(
            "restart",
            "Restart policy",
            "What Docker should do when the container stops or the machine reboots.",
            &["unless-stopped", "no", "always", "on-failure"],
        ));
        f
    }

    pub fn image_ref(&self, a: &Answers) -> String {
        format!("{}:{}", self.image, tag(a))
    }

    pub fn matches(&self, query: &str) -> bool {
        let q = query.to_ascii_lowercase();
        self.id == q || self.name.to_ascii_lowercase() == q || self.aliases.contains(&q.as_str())
    }
}

/// The image tag chosen by the user (resolving the "custom" option).
pub fn tag(a: &Answers) -> String {
    match get(a, "version") {
        CUSTOM_TAG => get(a, "custom_tag").to_string(),
        "" => "latest".to_string(),
        v => v.to_string(),
    }
}

/// Percent-encode a URL userinfo/path component.
pub fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// Random alphanumeric password (ambiguous characters removed). Uses std's
/// randomly-keyed SipHash, which is plenty for local development credentials.
pub fn generate_password(len: usize) -> String {
    const CHARS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let state = RandomState::new();
    (0..len)
        .map(|i| {
            let mut h = state.build_hasher();
            h.write_usize(i);
            h.write_u128(nanos);
            CHARS[(h.finish() % CHARS.len() as u64) as usize] as char
        })
        .collect()
}

// ---------------------------------------------------------------- validators

fn validate_docker_name(v: &str, _: &Answers) -> Result<(), String> {
    let mut chars = v.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_alphanumeric());
    if first_ok && chars.all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c)) {
        Ok(())
    } else {
        Err("Use letters, digits, '_', '.' or '-' and start with a letter or digit".into())
    }
}

fn validate_tag(v: &str, _: &Answers) -> Result<(), String> {
    let ok = v.len() <= 128
        && v.chars().next().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        && v.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c));
    if ok { Ok(()) } else { Err("Not a valid Docker tag".into()) }
}

fn validate_identifier(v: &str, _: &Answers) -> Result<(), String> {
    if v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        Ok(())
    } else {
        Err("Use only letters, digits, '_' or '-'".into())
    }
}

fn validate_not_root(v: &str, a: &Answers) -> Result<(), String> {
    if v.eq_ignore_ascii_case("root") {
        return Err("'root' always exists. Pick another name or leave it empty".into());
    }
    validate_identifier(v, a)
}

// ------------------------------------------------------------------ catalogue

pub fn all() -> Vec<Service> {
    vec![postgres(), mysql(), mariadb(), mongodb(), redis(), rabbitmq(), memcached()]
}

fn none_args(_: &Answers) -> Vec<(String, String)> {
    vec![]
}

fn no_cmd(_: &Answers) -> Vec<String> {
    vec![]
}

fn postgres() -> Service {
    Service {
        id: "postgres",
        aliases: &["pg", "postgresql", "psql"],
        name: "PostgreSQL",
        tagline: "Powerful, open-source object-relational database.",
        image: "postgres",
        color: Color::Rgb(95, 150, 215),
        versions: &["18", "17", "16", "15", "14", "18-alpine", "17-alpine", "latest"],
        ports: &[PortSpec { key: "port", label: "Host port", container: 5432 }],
        // Postgres 18+ images moved the data directory up one level.
        data_dir: Some(|a| {
            let t = tag(a);
            let major = t.split(|c: char| !c.is_ascii_digit()).next().and_then(|s| s.parse::<u32>().ok());
            match major {
                Some(m) if m < 18 => "/var/lib/postgresql/data".into(),
                _ => "/var/lib/postgresql".into(),
            }
        }),
        fields: || {
            vec![
                Field::text("user", "Username", "Superuser created on first start (POSTGRES_USER).")
                    .default("postgres")
                    .validate(validate_identifier),
                Field::password(
                    "password",
                    "Password",
                    "Superuser password (POSTGRES_PASSWORD). Press Enter to keep the generated one.",
                ),
                Field::text("db", "Database name", "Database created on first start (POSTGRES_DB).")
                    .derived(|a| get(a, "user").to_string())
                    .validate(validate_identifier),
            ]
        },
        env: |a| {
            vec![
                ("POSTGRES_USER".into(), get(a, "user").into()),
                ("POSTGRES_PASSWORD".into(), get(a, "password").into()),
                ("POSTGRES_DB".into(), get(a, "db").into()),
            ]
        },
        docker_args: none_args,
        args: no_cmd,
        connection: |a| {
            vec![(
                "URL",
                format!(
                    "postgresql://{}:{}@localhost:{}/{}",
                    enc(get(a, "user")),
                    enc(get(a, "password")),
                    get(a, "port"),
                    enc(get(a, "db"))
                ),
            )]
        },
        shell: |a| format!("docker exec -it {} psql -U {} -d {}", get(a, "name"), get(a, "user"), get(a, "db")),
        // The setup server listens on no TCP port, so a TCP check only passes on the real one.
        client: Some(|a| Client {
            name: "psql",
            env: vec![("PGPASSWORD", get(a, "password").into())],
            cmd: vec!["psql".into(), "-U".into(), get(a, "user").into(), "-d".into(), get(a, "db").into()],
            ready: vec!["pg_isready".into(), "-q".into(), "-h".into(), "127.0.0.1".into(), "-U".into(), get(a, "user").into()],
        }),
    }
}

fn mysql_like_fields() -> Vec<Field> {
    vec![
        Field::password("root_password", "Root password", "Password for the root account. Press Enter to keep the generated one."),
        Field::text("db", "Database name", "Database created on first start. Leave empty to skip.")
            .default("app")
            .optional()
            .validate(validate_identifier),
        Field::text("user", "Extra username", "A non-root user with full access to the database. Leave empty to skip.")
            .optional()
            .validate(validate_not_root),
        Field::password("user_password", "Extra user's password", "Password for the extra user.")
            .when(|a| !get(a, "user").is_empty()),
    ]
}

fn mysql_like_env(a: &Answers, prefix: &str) -> Vec<(String, String)> {
    let mut env = vec![(format!("{prefix}_ROOT_PASSWORD"), get(a, "root_password").to_string())];
    if !get(a, "db").is_empty() {
        env.push((format!("{prefix}_DATABASE"), get(a, "db").into()));
    }
    if !get(a, "user").is_empty() {
        env.push((format!("{prefix}_USER"), get(a, "user").into()));
        env.push((format!("{prefix}_PASSWORD"), get(a, "user_password").into()));
    }
    env
}

fn mysql_like_connection(a: &Answers) -> Vec<(&'static str, String)> {
    let (port, db) = (get(a, "port"), enc(get(a, "db")));
    let mut out = vec![(
        "Root URL",
        format!("mysql://root:{}@127.0.0.1:{port}/{db}", enc(get(a, "root_password"))),
    )];
    if !get(a, "user").is_empty() {
        out.push((
            "User URL",
            format!("mysql://{}:{}@127.0.0.1:{port}/{db}", enc(get(a, "user")), enc(get(a, "user_password"))),
        ));
    }
    out
}

/// The setup server runs with --skip-networking, so a TCP ping only passes on the real one.
fn mysql_like_client(a: &Answers, client: &'static str, admin: &str) -> Client {
    let mut cmd = vec![client.to_string(), "-uroot".to_string()];
    if !get(a, "db").is_empty() {
        cmd.push(get(a, "db").to_string());
    }
    Client {
        name: client,
        env: vec![("MYSQL_PWD", get(a, "root_password").to_string())],
        cmd,
        ready: vec![admin.into(), "ping".into(), "-h127.0.0.1".into(), "-uroot".into(), "--silent".into()],
    }
}

fn mysql() -> Service {
    Service {
        id: "mysql",
        aliases: &[],
        name: "MySQL",
        tagline: "The world's most popular open-source relational database.",
        image: "mysql",
        color: Color::Rgb(240, 150, 60),
        versions: &["8.4", "lts", "innovation", "8.0", "latest"],
        ports: &[PortSpec { key: "port", label: "Host port", container: 3306 }],
        data_dir: Some(|_| "/var/lib/mysql".into()),
        fields: mysql_like_fields,
        env: |a| mysql_like_env(a, "MYSQL"),
        docker_args: none_args,
        args: no_cmd,
        connection: mysql_like_connection,
        shell: |a| format!("docker exec -it {} mysql -uroot -p", get(a, "name")),
        client: Some(|a| mysql_like_client(a, "mysql", "mysqladmin")),
    }
}

fn mariadb() -> Service {
    Service {
        id: "mariadb",
        aliases: &["maria"],
        name: "MariaDB",
        tagline: "Community-developed, drop-in MySQL replacement.",
        image: "mariadb",
        color: Color::Rgb(190, 140, 110),
        versions: &["11.8", "lts", "11.4", "10.11", "latest"],
        ports: &[PortSpec { key: "port", label: "Host port", container: 3306 }],
        data_dir: Some(|_| "/var/lib/mysql".into()),
        fields: mysql_like_fields,
        env: |a| mysql_like_env(a, "MARIADB"),
        docker_args: none_args,
        args: no_cmd,
        connection: mysql_like_connection,
        shell: |a| format!("docker exec -it {} mariadb -uroot -p", get(a, "name")),
        client: Some(|a| mysql_like_client(a, "mariadb", "mariadb-admin")),
    }
}

fn mongodb() -> Service {
    Service {
        id: "mongodb",
        aliases: &["mongo"],
        name: "MongoDB",
        tagline: "Document database built for developer productivity.",
        image: "mongo",
        color: Color::Rgb(90, 190, 110),
        versions: &["8.0", "7.0", "6.0", "latest"],
        ports: &[PortSpec { key: "port", label: "Host port", container: 27017 }],
        data_dir: Some(|_| "/data/db".into()),
        fields: || {
            vec![
                Field::confirm("auth", "Enable authentication?", "Create a root user and require login.", true),
                Field::text("user", "Root username", "MONGO_INITDB_ROOT_USERNAME")
                    .default("admin")
                    .when(|a| is_yes(a, "auth"))
                    .validate(validate_identifier),
                Field::password("password", "Root password", "MONGO_INITDB_ROOT_PASSWORD. Press Enter to keep the generated one.")
                    .when(|a| is_yes(a, "auth")),
            ]
        },
        env: |a| {
            if !is_yes(a, "auth") {
                return vec![];
            }
            vec![
                ("MONGO_INITDB_ROOT_USERNAME".into(), get(a, "user").into()),
                ("MONGO_INITDB_ROOT_PASSWORD".into(), get(a, "password").into()),
            ]
        },
        docker_args: none_args,
        args: no_cmd,
        connection: |a| {
            let url = if is_yes(a, "auth") {
                format!(
                    "mongodb://{}:{}@localhost:{}/?authSource=admin",
                    enc(get(a, "user")),
                    enc(get(a, "password")),
                    get(a, "port")
                )
            } else {
                format!("mongodb://localhost:{}", get(a, "port"))
            };
            vec![("URL", url)]
        },
        shell: |a| {
            if is_yes(a, "auth") {
                format!("docker exec -it {} mongosh -u {} -p --authenticationDatabase admin", get(a, "name"), get(a, "user"))
            } else {
                format!("docker exec -it {} mongosh", get(a, "name"))
            }
        },
        // The setup server only listens on 127.0.0.1, the real one on every
        // interface, so readiness is checked on the container's own address.
        client: Some(|a| {
            let auth = is_yes(a, "auth");
            let mut env = vec![];
            let mut cmd = "exec mongosh".to_string();
            if auth {
                env = vec![("SD_USER", get(a, "user").to_string()), ("SD_PASSWORD", get(a, "password").to_string())];
                cmd.push_str(r#" -u "$SD_USER" -p "$SD_PASSWORD" --authenticationDatabase admin"#);
            }
            Client {
                name: "mongosh",
                env,
                cmd: sh(&cmd),
                ready: sh(r#"mongosh --quiet --host "$(hostname -i | cut -d' ' -f1)" --eval 'db.runCommand({ ping: 1 }).ok' >/dev/null"#),
            }
        }),
    }
}

fn redis() -> Service {
    Service {
        id: "redis",
        aliases: &[],
        name: "Redis",
        tagline: "In-memory data store: cache, queues, pub/sub and more.",
        image: "redis",
        color: Color::Rgb(230, 80, 70),
        versions: &["8", "7.4", "7.2", "8-alpine", "latest"],
        ports: &[PortSpec { key: "port", label: "Host port", container: 6379 }],
        data_dir: Some(|_| "/data".into()),
        fields: || {
            vec![
                Field::confirm("auth", "Require a password?", "Sets `requirepass` so clients must AUTH.", false),
                Field::password("password", "Password", "Password clients must send. Press Enter to keep the generated one.")
                    .when(|a| is_yes(a, "auth")),
                Field::confirm(
                    "aof",
                    "Enable AOF persistence?",
                    "Append-only file: logs every write so data survives restarts.",
                    false,
                ),
            ]
        },
        env: |_| vec![],
        docker_args: none_args,
        args: |a| {
            let mut cmd = vec![];
            if is_yes(a, "auth") {
                cmd.extend(["--requirepass".to_string(), get(a, "password").to_string()]);
            }
            if is_yes(a, "aof") {
                cmd.extend(["--appendonly".to_string(), "yes".to_string()]);
            }
            if !cmd.is_empty() {
                cmd.insert(0, "redis-server".into());
            }
            cmd
        },
        connection: |a| {
            let url = if is_yes(a, "auth") {
                format!("redis://:{}@localhost:{}", enc(get(a, "password")), get(a, "port"))
            } else {
                format!("redis://localhost:{}", get(a, "port"))
            };
            vec![("URL", url)]
        },
        shell: |a| {
            let ask = if is_yes(a, "auth") { " --askpass" } else { "" };
            format!("docker exec -it {} redis-cli{ask}", get(a, "name"))
        },
        client: Some(|a| {
            let env = if is_yes(a, "auth") { vec![("REDISCLI_AUTH", get(a, "password").to_string())] } else { vec![] };
            Client {
                name: "redis-cli",
                env,
                cmd: vec!["redis-cli".into()],
                ready: sh("redis-cli ping | grep -q PONG"),
            }
        }),
    }
}

fn rabbitmq() -> Service {
    Service {
        id: "rabbitmq",
        aliases: &["rabbit", "amqp"],
        name: "RabbitMQ",
        tagline: "Reliable message broker speaking AMQP, MQTT and STOMP.",
        image: "rabbitmq",
        color: Color::Rgb(255, 110, 40),
        versions: &["4-management", "4", "3-management", "3", "management", "latest"],
        ports: &[
            PortSpec { key: "port", label: "AMQP host port", container: 5672 },
            PortSpec { key: "ui_port", label: "Management UI host port", container: 15672 },
        ],
        data_dir: Some(|_| "/var/lib/rabbitmq".into()),
        fields: || {
            vec![
                Field::text(
                    "user",
                    "Username",
                    "Default user (RABBITMQ_DEFAULT_USER). Note: 'guest' can't log in from outside the container.",
                )
                .default("admin")
                .validate(validate_identifier),
                Field::password("password", "Password", "RABBITMQ_DEFAULT_PASS. Press Enter to keep the generated one."),
            ]
        },
        env: |a| {
            vec![
                ("RABBITMQ_DEFAULT_USER".into(), get(a, "user").into()),
                ("RABBITMQ_DEFAULT_PASS".into(), get(a, "password").into()),
            ]
        },
        // RabbitMQ keys its data directory by node name, which derives from the hostname.
        docker_args: |a| vec![("--hostname".into(), get(a, "name").into())],
        args: no_cmd,
        connection: |a| {
            let mut out = vec![(
                "AMQP URL",
                format!("amqp://{}:{}@localhost:{}", enc(get(a, "user")), enc(get(a, "password")), get(a, "port")),
            )];
            if tag(a).contains("management") {
                out.push(("Dashboard", format!("http://localhost:{}", get(a, "ui_port"))));
            }
            out
        },
        shell: |a| format!("docker exec -it {} rabbitmq-diagnostics status", get(a, "name")),
        client: None,
    }
}

fn memcached() -> Service {
    Service {
        id: "memcached",
        aliases: &["memcache"],
        name: "Memcached",
        tagline: "Simple, high-performance distributed memory cache.",
        image: "memcached",
        color: Color::Rgb(160, 190, 90),
        versions: &["1.6", "1.6-alpine", "alpine", "latest"],
        ports: &[PortSpec { key: "port", label: "Host port", container: 11211 }],
        data_dir: None,
        fields: || {
            vec![
                Field::number("memory", "Memory limit (MB)", "Maximum memory used for items (-m).", 64),
                Field::number("connections", "Max connections", "Maximum simultaneous connections (-c).", 1024),
            ]
        },
        env: |_| vec![],
        docker_args: none_args,
        args: |a| {
            vec!["-m".into(), get(a, "memory").into(), "-c".into(), get(a, "connections").into()]
        },
        connection: |a| vec![("Address", format!("localhost:{}", get(a, "port")))],
        shell: |a| format!("docker exec -it {} sh", get(a, "name")),
        client: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answers(svc: &Service) -> Answers {
        let mut a = Answers::new();
        for f in svc.questions() {
            let v = f.default_value(&a);
            a.insert(f.key.to_string(), v);
        }
        a.insert("auth".into(), "yes".into());
        a.entry("password".into()).or_insert_with(|| "pw-secret".into());
        a
    }

    #[test]
    fn databases_offer_a_client_without_passwords_on_the_command_line() {
        for svc in all() {
            let is_db = ["postgres", "mysql", "mariadb", "mongodb", "redis"].contains(&svc.id);
            let Some(client) = svc.client.map(|f| f(&answers(&svc))) else {
                assert!(!is_db, "{} should offer a client", svc.id);
                continue;
            };
            assert!(is_db, "{} unexpectedly offers a client", svc.id);
            let a = answers(&svc);
            for key in ["password", "root_password"] {
                let pw = get(&a, key);
                if pw.is_empty() {
                    continue;
                }
                for arg in client.cmd.iter().chain(&client.ready) {
                    assert!(!arg.contains(pw), "{}: password in argv {arg:?}", svc.id);
                }
            }
        }
    }
}
