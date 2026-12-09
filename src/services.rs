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
    vec![
        postgres(),
        mysql(),
        mariadb(),
        mongodb(),
        redis(),
        rabbitmq(),
        memcached(),
        valkey(),
        kafka(),
        clickhouse(),
        neo4j(),
        qdrant(),
        mailpit(),
    ]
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
        fields: redis_like_fields,
        env: |_| vec![],
        docker_args: none_args,
        args: |a| redis_like_args(a, "redis-server"),
        connection: redis_like_connection,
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

fn redis_like_fields() -> Vec<Field> {
    vec![
        Field::confirm("auth", "Require a password?", "Sets `requirepass` so clients must AUTH.", false),
        Field::password("password", "Password", "Password clients must send. Press Enter to keep the generated one.")
            .when(|a| is_yes(a, "auth")),
        Field::confirm("aof", "Enable AOF persistence?", "Append-only file: logs every write so data survives restarts.", false),
    ]
}

fn redis_like_args(a: &Answers, server: &str) -> Vec<String> {
    let mut cmd = vec![];
    if is_yes(a, "auth") {
        cmd.extend(["--requirepass".to_string(), get(a, "password").to_string()]);
    }
    if is_yes(a, "aof") {
        cmd.extend(["--appendonly".to_string(), "yes".to_string()]);
    }
    if !cmd.is_empty() {
        cmd.insert(0, server.into());
    }
    cmd
}

fn redis_like_connection(a: &Answers) -> Vec<(&'static str, String)> {
    let url = if is_yes(a, "auth") {
        format!("redis://:{}@localhost:{}", enc(get(a, "password")), get(a, "port"))
    } else {
        format!("redis://localhost:{}", get(a, "port"))
    };
    vec![("URL", url)]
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

fn valkey() -> Service {
    Service {
        id: "valkey",
        aliases: &[],
        name: "Valkey",
        tagline: "Open-source Redis fork from the Linux Foundation; speaks the Redis protocol.",
        image: "valkey/valkey",
        color: Color::Rgb(110, 140, 255),
        versions: &["9.2", "9.1", "8.1", "9-alpine", "8-alpine", "latest"],
        ports: &[PortSpec { key: "port", label: "Host port", container: 6379 }],
        data_dir: Some(|_| "/data".into()),
        fields: redis_like_fields,
        env: |_| vec![],
        docker_args: none_args,
        args: |a| redis_like_args(a, "valkey-server"),
        connection: redis_like_connection,
        shell: |a| {
            let ask = if is_yes(a, "auth") { " --askpass" } else { "" };
            format!("docker exec -it {} valkey-cli{ask}", get(a, "name"))
        },
        client: Some(|a| {
            let env = if is_yes(a, "auth") {
                vec![("VALKEYCLI_AUTH", get(a, "password").to_string()), ("REDISCLI_AUTH", get(a, "password").to_string())]
            } else {
                vec![]
            };
            Client {
                name: "valkey-cli",
                env,
                cmd: vec!["valkey-cli".into()],
                ready: sh("valkey-cli ping | grep -q PONG"),
            }
        }),
    }
}

fn kafka() -> Service {
    Service {
        id: "kafka",
        aliases: &["apache-kafka"],
        name: "Kafka",
        tagline: "Apache Kafka event streaming, single node in KRaft mode (no ZooKeeper).",
        image: "apache/kafka",
        color: Color::Rgb(200, 200, 210),
        versions: &["4.4.0", "4.3.2", "4.2.2", "3.9.2", "latest"],
        ports: &[PortSpec { key: "port", label: "Host port", container: 9092 }],
        data_dir: Some(|_| "/var/lib/kafka/data".into()),
        fields: || {
            vec![
                Field::number("partitions", "Default partitions", "Partitions for topics created automatically (num.partitions).", 1),
                Field::confirm(
                    "auto_create",
                    "Create topics automatically?",
                    "Let producers and consumers create topics just by using them.",
                    true,
                ),
            ]
        },
        // Two listeners: HOST for your machine (localhost:<port>), INTERNAL for
        // tools in the container and other containers (<name>:19092).
        env: |a| {
            let name = get(a, "name");
            let mut env: Vec<(String, String)> = [
                ("KAFKA_NODE_ID", "1".to_string()),
                ("KAFKA_PROCESS_ROLES", "broker,controller".into()),
                ("KAFKA_LISTENERS", "HOST://:9092,INTERNAL://:19092,CONTROLLER://:9093".into()),
                ("KAFKA_ADVERTISED_LISTENERS", format!("HOST://localhost:{},INTERNAL://{name}:19092", get(a, "port"))),
                ("KAFKA_LISTENER_SECURITY_PROTOCOL_MAP", "HOST:PLAINTEXT,INTERNAL:PLAINTEXT,CONTROLLER:PLAINTEXT".into()),
                ("KAFKA_CONTROLLER_LISTENER_NAMES", "CONTROLLER".into()),
                ("KAFKA_INTER_BROKER_LISTENER_NAME", "INTERNAL".into()),
                ("KAFKA_CONTROLLER_QUORUM_VOTERS", "1@localhost:9093".into()),
                ("KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR", "1".into()),
                ("KAFKA_TRANSACTION_STATE_LOG_REPLICATION_FACTOR", "1".into()),
                ("KAFKA_TRANSACTION_STATE_LOG_MIN_ISR", "1".into()),
                ("KAFKA_GROUP_INITIAL_REBALANCE_DELAY_MS", "0".into()),
                ("KAFKA_NUM_PARTITIONS", get(a, "partitions").into()),
                ("KAFKA_AUTO_CREATE_TOPICS_ENABLE", if is_yes(a, "auto_create") { "true" } else { "false" }.into()),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
            if is_yes(a, "persist") {
                env.push(("KAFKA_LOG_DIRS".into(), "/var/lib/kafka/data".into()));
            }
            env
        },
        docker_args: |a| vec![("--hostname".into(), get(a, "name").into())],
        args: no_cmd,
        connection: |a| {
            vec![
                ("Bootstrap", format!("localhost:{}", get(a, "port"))),
                ("From containers", format!("{}:19092", get(a, "name"))),
            ]
        },
        shell: |a| {
            format!("docker exec -it {} /opt/kafka/bin/kafka-topics.sh --bootstrap-server localhost:9092 --list", get(a, "name"))
        },
        client: None,
    }
}

fn clickhouse() -> Service {
    Service {
        id: "clickhouse",
        aliases: &["ch"],
        name: "ClickHouse",
        tagline: "Column-oriented database for fast analytics over large data.",
        image: "clickhouse",
        color: Color::Rgb(250, 220, 70),
        versions: &["lts", "26.11", "26.10", "26.9", "latest"],
        ports: &[
            PortSpec { key: "port", label: "HTTP host port", container: 8123 },
            PortSpec { key: "native_port", label: "Native protocol host port", container: 9000 },
        ],
        data_dir: Some(|_| "/var/lib/clickhouse".into()),
        fields: || {
            vec![
                Field::text("user", "Username", "User created on first start (CLICKHOUSE_USER).")
                    .default("default")
                    .validate(validate_identifier),
                Field::password("password", "Password", "CLICKHOUSE_PASSWORD. Press Enter to keep the generated one."),
                Field::text("db", "Database name", "Database created on first start (CLICKHOUSE_DB).")
                    .default("default")
                    .validate(validate_identifier),
            ]
        },
        env: |a| {
            vec![
                ("CLICKHOUSE_USER".into(), get(a, "user").into()),
                ("CLICKHOUSE_PASSWORD".into(), get(a, "password").into()),
                ("CLICKHOUSE_DB".into(), get(a, "db").into()),
                ("CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT".into(), "1".into()),
            ]
        },
        docker_args: none_args,
        args: no_cmd,
        connection: |a| {
            vec![
                (
                    "HTTP URL",
                    format!(
                        "http://{}:{}@localhost:{}/?database={}",
                        enc(get(a, "user")),
                        enc(get(a, "password")),
                        get(a, "port"),
                        enc(get(a, "db"))
                    ),
                ),
                (
                    "Native URL",
                    format!(
                        "clickhouse://{}:{}@localhost:{}/{}",
                        enc(get(a, "user")),
                        enc(get(a, "password")),
                        get(a, "native_port"),
                        enc(get(a, "db"))
                    ),
                ),
                ("Web UI", format!("http://localhost:{}/play", get(a, "port"))),
            ]
        },
        shell: |a| format!("docker exec -it {} clickhouse-client --user {} --ask-password", get(a, "name"), get(a, "user")),
        // The first-start setup server only listens on localhost, so readiness is
        // checked on the container's own address.
        client: Some(|a| Client {
            name: "clickhouse-client",
            env: vec![
                ("CLICKHOUSE_USER", get(a, "user").to_string()),
                ("CLICKHOUSE_PASSWORD", get(a, "password").to_string()),
            ],
            cmd: vec!["clickhouse-client".into(), "--database".into(), get(a, "db").into()],
            ready: sh(r#"clickhouse-client --host "$(hostname -i | cut -d' ' -f1)" -q 'SELECT 1' >/dev/null"#),
        }),
    }
}

fn neo4j() -> Service {
    Service {
        id: "neo4j",
        aliases: &["graph"],
        name: "Neo4j",
        tagline: "Graph database queried with Cypher (Community edition).",
        image: "neo4j",
        color: Color::Rgb(70, 160, 220),
        versions: &["2026.10", "5.26", "latest"],
        ports: &[
            PortSpec { key: "port", label: "Bolt host port", container: 7687 },
            PortSpec { key: "ui_port", label: "Browser UI host port", container: 7474 },
        ],
        data_dir: Some(|_| "/data".into()),
        fields: || {
            vec![
                Field::password(
                    "password",
                    "Password for user neo4j",
                    "At least 8 characters (NEO4J_AUTH). Press Enter to keep the generated one.",
                )
                .validate(|v, _| {
                    if v.chars().count() >= 8 { Ok(()) } else { Err("Neo4j needs a password of at least 8 characters".into()) }
                }),
            ]
        },
        env: |a| vec![("NEO4J_AUTH".into(), format!("neo4j/{}", get(a, "password")))],
        docker_args: none_args,
        args: no_cmd,
        connection: |a| {
            vec![
                ("Bolt URL", format!("bolt://neo4j:{}@localhost:{}", enc(get(a, "password")), get(a, "port"))),
                ("Browser", format!("http://localhost:{}", get(a, "ui_port"))),
            ]
        },
        shell: |a| format!("docker exec -it {} cypher-shell -u neo4j", get(a, "name")),
        client: Some(|a| Client {
            name: "cypher-shell",
            env: vec![("NEO4J_USERNAME", "neo4j".into()), ("NEO4J_PASSWORD", get(a, "password").to_string())],
            cmd: vec!["cypher-shell".into()],
            ready: sh("cypher-shell 'RETURN 1' >/dev/null 2>&1"),
        }),
    }
}

fn qdrant() -> Service {
    Service {
        id: "qdrant",
        aliases: &["vector"],
        name: "Qdrant",
        tagline: "Vector database for similarity search and RAG.",
        image: "qdrant/qdrant",
        color: Color::Rgb(220, 60, 110),
        versions: &["v1.20", "v1", "latest"],
        ports: &[
            PortSpec { key: "port", label: "REST host port", container: 6333 },
            PortSpec { key: "grpc_port", label: "gRPC host port", container: 6334 },
        ],
        data_dir: Some(|_| "/qdrant/storage".into()),
        fields: || {
            vec![
                Field::confirm("auth", "Require an API key?", "Clients must send the key in the `api-key` header.", false),
                Field::password("password", "API key", "QDRANT__SERVICE__API_KEY. Press Enter to keep the generated one.")
                    .when(|a| is_yes(a, "auth")),
            ]
        },
        env: |a| {
            if is_yes(a, "auth") { vec![("QDRANT__SERVICE__API_KEY".into(), get(a, "password").into())] } else { vec![] }
        },
        docker_args: none_args,
        args: no_cmd,
        connection: |a| {
            vec![
                ("REST URL", format!("http://localhost:{}", get(a, "port"))),
                ("gRPC", format!("localhost:{}", get(a, "grpc_port"))),
                ("Dashboard", format!("http://localhost:{}/dashboard", get(a, "port"))),
            ]
        },
        shell: |a| format!("docker exec -it {} bash", get(a, "name")),
        client: None,
    }
}

fn mailpit() -> Service {
    Service {
        id: "mailpit",
        aliases: &["mail", "smtp"],
        name: "Mailpit",
        tagline: "Catches the email your app sends, with a web inbox to read it.",
        image: "axllent/mailpit",
        color: Color::Rgb(60, 190, 200),
        versions: &["v1.34", "v1", "latest"],
        ports: &[
            PortSpec { key: "port", label: "SMTP host port", container: 1025 },
            PortSpec { key: "ui_port", label: "Web UI host port", container: 8025 },
        ],
        data_dir: Some(|_| "/data".into()),
        fields: || {
            vec![Field::number(
                "max_messages",
                "Messages to keep",
                "Older messages are deleted past this many (MP_MAX_MESSAGES).",
                500,
            )]
        },
        env: |a| {
            let mut env = vec![("MP_MAX_MESSAGES".to_string(), get(a, "max_messages").to_string())];
            if is_yes(a, "persist") {
                env.push(("MP_DATABASE".into(), "/data/mailpit.db".into()));
            }
            env
        },
        docker_args: none_args,
        args: no_cmd,
        connection: |a| {
            vec![
                ("SMTP (no auth)", format!("localhost:{}", get(a, "port"))),
                ("Inbox", format!("http://localhost:{}", get(a, "ui_port"))),
            ]
        },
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
            let is_db = ["postgres", "mysql", "mariadb", "mongodb", "redis", "valkey", "clickhouse", "neo4j"].contains(&svc.id);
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
