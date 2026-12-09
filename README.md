# super-docker

Spin up databases and dev services in Docker from a friendly terminal UI: no flags to remember.

```
super-docker
```

Pick a service, answer a few questions (each with a sensible default), review the generated
`docker run` command, and launch. When the container is up you get its connection string and
handy commands for logs, shell, stop and removal. For databases, super-docker then offers to
drop you straight into the database's own shell.

![The home screen: services to set up, your containers, and the PostgreSQL details panel](images/img-1.png)

## Supported services

| Service    | Image       | Asks about                                             |
|------------|-------------|--------------------------------------------------------|
| PostgreSQL | `postgres`  | user, password, database                               |
| MySQL      | `mysql`     | root password, database, optional extra user           |
| MariaDB    | `mariadb`   | root password, database, optional extra user           |
| MongoDB    | `mongo`     | auth on/off, root user, password                       |
| Redis      | `redis`     | password on/off, AOF persistence                       |
| RabbitMQ   | `rabbitmq`  | AMQP + management ports, user, password                |
| Memcached  | `memcached` | memory limit, max connections                          |
| Valkey     | `valkey/valkey` | password on/off, AOF persistence (a Redis fork)    |
| Kafka      | `apache/kafka` | default partitions, topic auto-creation (KRaft, no ZooKeeper) |
| ClickHouse | `clickhouse` | HTTP + native ports, user, password, database         |
| Neo4j      | `neo4j`     | Bolt + browser ports, password for `neo4j`             |
| Qdrant     | `qdrant/qdrant` | REST + gRPC ports, optional API key                |
| Mailpit    | `axllent/mailpit` | SMTP + web inbox ports, messages to keep         |

Every service also asks for the container name, image tag (or any custom tag), host port(s),
a named volume for persistent data (where relevant) and a restart policy.

Answers are checked as you go: host ports that are already in use, container names that already
exist and invalid tags or names are caught before anything runs. Passwords default to a random
20-character value.

## Install

You only need Docker. No Rust toolchain required.

**macOS and Linux**

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/BeastInBash/super-docker/releases/latest/download/super-docker-installer.sh | sh
```

**Windows** (PowerShell)

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/BeastInBash/super-docker/releases/latest/download/super-docker-installer.ps1 | iex"
```

The installer picks the right build for your system and puts `super-docker` on your `PATH`.
You can also download a build yourself from the
[releases page](https://github.com/BeastInBash/super-docker/releases): Linux (x86_64,
ARM64), macOS (Intel, Apple Silicon) and Windows (x86_64).

**With cargo** (builds from source):

```sh
cargo install --locked --git https://github.com/BeastInBash/super-docker
```

### Update

```sh
super-docker --update         # or -u
```

This checks GitHub for a newer release and installs it in place of the current binary. If
there's no release yet, it builds the latest commit with cargo instead.

## Usage

```sh
super-docker                  # interactive wizard
super-docker -s postgres      # skip the picker (aliases: pg, mongo, rabbit, …)
super-docker --dry-run        # print the docker command instead of running it
super-docker ps               # list containers started by super-docker
super-docker services         # list supported services
super-docker keys             # print the keymap cheatsheet
```

Containers are labelled `managed-by=super-docker`.

The wizard asks one question at a time, each with a default:

![Step 1: the container name, with its default filled in](images/img-2.png)

![Step 2: choosing the image version from a list](images/img-3.png)

## Dashboard: your containers

The home screen lists the services you can set up and, below them, your containers: every
running container on the machine, not only the ones super-docker started. `a` shows stopped
ones too. The list refreshes every 2 seconds. `Tab` jumps between the two lists, and `j`/`k` move
through both.

![The dashboard with a running PostgreSQL container selected](images/img-4.png)

On a container:

| Key   | Does                                                                     |
|-------|--------------------------------------------------------------------------|
| `↵`   | Open it: the database's client, logged in, for Postgres, MySQL, MariaDB, MongoDB, Redis, Valkey, ClickHouse and Neo4j; bash (or sh) for anything else. A stopped container is started first. |
| `y`   | Copy its connection URL to the clipboard                                 |
| `i`   | Inspect: login details, ports, networks, mounts, environment and labels (see below) |
| `s`   | Open a shell (bash, or sh when the image has no bash)                    |
| `L`   | Follow its logs; `q` or `Esc` goes back                                  |
| `S`   | Stop / start                                                             |
| `R`   | Restart                                                                  |
| `dd`  | Remove (asks first; named volumes are kept)                              |

Services are recognised by super-docker's label or by their image (`postgres:16`, `qdrant/qdrant`,
`redis`…), and their credentials are read from the container's settings, so containers you
started by hand open logged in too. Leaving the shell brings you back to the dashboard.

### Inspect

Press `i` on any container to inspect it. This is `docker inspect` cut down to what you
actually need, so you don't have to dig through hundreds of lines of JSON:

![The inspect screen for a stopped PostgreSQL container: access details, overview, ports, networks, mounts, environment and labels](images/img-6.png)

- **Access** (top left, in the service's colour) is how you get in: username, password,
  database, host port and a ready-to-copy connection URL. For MySQL/MariaDB the extra app user
  is shown too, and Mongo/Redis without a password say so. For containers super-docker doesn't
  recognise, it lists user- and secret-looking environment variables (`DB_USER`, `DB_PASSWORD`,
  `SECRET_KEY`, `API_TOKEN`…) and the published ports instead.
- **Overview** (top right): status, image, short ID, when it was created and started or
  stopped, restart policy, command, memory limit, working directory, the user it runs as and,
  for compose containers, the project name.
- **Ports · Networks · Mounts · Environment · Labels** (bottom) as tables: each container port
  and where it's published (or "not published"), each network with its IP and gateway, each
  volume or bind mount with where it's mounted and whether it's read-write, then every
  environment variable and label.

To copy something, press `y` for the connection URL, or the number shown next to any row of
the Access panel (`1` for the first, and so on). The real value is copied even while it's
hidden on screen. `y` on the dashboard copies a container's URL without opening Inspect.
Copying uses `wl-copy`, `xclip`, `xsel`, `pbcopy` or `clip` when available, and otherwise asks
the terminal to do it (OSC 52, which also works over SSH in most modern terminals).

Passwords and other secrets are hidden by default, including inside the URL, the command and
the environment table. `Tab` (or `p`) shows them and hides them again; they're hidden again
whenever you leave the screen. Scroll with `j`/`k`, `Ctrl-d`/`Ctrl-u`, `gg`/`G`; `r` reloads,
`Esc` or `h` goes back.

## Connect to the database

After a database starts (with `docker run`, or with "Start it now?" when saving a compose file),
super-docker asks whether to connect. Say yes and it waits until the server accepts connections,
then opens its client inside the container, already logged in:

| Service    | Client      | Logs in as                    |
|------------|-------------|-------------------------------|
| PostgreSQL | `psql`      | your user, your database      |
| MySQL      | `mysql`     | root, your database           |
| MariaDB    | `mariadb`   | root, your database           |
| MongoDB    | `mongosh`   | the root user (when auth is on) |
| Redis      | `redis-cli` | with the password (when set)  |

Passwords are handed over through Docker's environment, not the command line. Leaving the
client leaves the container running. The wait matters on first start: the official images run
a temporary setup server before the real one, and super-docker waits for the real one.

![psql opened inside the container, already logged in](images/img-5.png)

## Save as a compose file

On the review screen, press `c` instead of Enter to save the setup as a Docker Compose file
for any service. super-docker then asks:

- **Folder**: defaults to the current one; created if missing; `~` and relative paths work
- **File name**: `compose.yaml` (current standard) or `docker-compose.yml`
- **Overwrite?**: only asked when the file already exists
- **Keep passwords in a .env file?**: recommended; the compose file refers to `${POSTGRES_PASSWORD}`
  and so on, and the values go in `.env` next to it (readable only by you). An existing `.env` is
  updated, not replaced.
- **Start it now?**: runs `docker compose up -d` in that folder

With `--dry-run`, the compose file is printed instead of written.

## Keymap cheatsheet

Press `?` anywhere in the app (except while typing in a text field) to see this cheatsheet,
or print it in your terminal with:

```sh
super-docker keys
```

Text fields work like vim: they start in INSERT mode (bar cursor), and `Esc` switches to
NORMAL mode (block cursor). An empty field uses the default shown in grey. The prompt after
a launch that asks whether to connect takes `y` / `n`, `h` / `l` or `Tab` to toggle, `Enter`
to confirm, and `Esc` or `q` to skip.

<!-- keys:start -->
**Dashboard**

| Key | Action |
|-----|--------|
| `j k` `↓ ↑` | move through services and containers |
| `gg` `G` | top / bottom |
| `Tab` | switch between services and containers |
| `1-9` | set up that service |
| `Enter` `l` | set up the service / open the container |
| `a` | show / hide stopped containers |
| `r` | refresh the container list |
| `?` | this cheatsheet |
| `q` `Esc` | quit |

**On a container**

| Key | Action |
|-----|--------|
| `Enter` | open its client, logged in (starts it first) |
| `i` | inspect: login, ports, networks, mounts, env |
| `y` | copy its connection URL |
| `s` | open a shell (bash or sh) |
| `L` | follow its logs |
| `S` | stop / start |
| `R` | restart |
| `dd` | remove (asks first; volumes are kept) |

**Inspect**

| Key | Action |
|-----|--------|
| `y` | copy the connection URL |
| `1-9` | copy that row of Access (passwords too) |
| `Tab` `p` | show / hide passwords and secrets |
| `j k` `↓ ↑` | scroll |
| `Ctrl-d` `Ctrl-u` | page down / up |
| `gg` `G` | top / bottom |
| `r` | reload |
| `Esc` `h` | back to the dashboard |

**Choosing from a list**

| Key | Action |
|-----|--------|
| `j k` `↓ ↑` | move |
| `gg` `G` | top / bottom |
| `1-9` | pick an option directly |
| `Enter` `l` `→` | choose |
| `h` `Esc` `←` | previous question |

**Yes / No**

| Key | Action |
|-----|--------|
| `y` `n` | answer straight away |
| `h l` `Tab` | toggle |
| `Enter` | confirm |
| `k` `Esc` | previous question |

**Text input: INSERT**

| Key | Action |
|-----|--------|
| `Enter` `↓` | next question (empty = default) |
| `↑` `Shift-Tab` | previous question |
| `Tab` | load the default to edit it |
| `Ctrl-w` | delete word |
| `Ctrl-u` | delete to start |
| `Ctrl-a` `Ctrl-e` | start / end of line |
| `Ctrl-r` | reveal the password |
| `Esc` | NORMAL mode |

**Text input: NORMAL**

| Key | Action |
|-----|--------|
| `j` `Enter` | next question |
| `k` | previous question |
| `h l w b e 0 ^ $` | move |
| `i a I A` | insert |
| `x X D` | delete character / to end |
| `dd dw d$ d0` | delete line / word / to end / to start |
| `cc cw c$` `s S C` | change |
| `gg` | start of line |
| `Ctrl-r` | reveal the password |

**Review**

| Key | Action |
|-----|--------|
| `Enter` | launch (or print the command with --dry-run) |
| `c` | save as a compose file |
| `j k` | move |
| `e` | edit the highlighted answer |
| `Tab` | show / hide secrets |
| `Esc` | back |

**Everywhere**

| Key | Action |
|-----|--------|
| `?` | this cheatsheet (not while typing) |
| `q` | quit (asks first, except on the dashboard) |
| `Ctrl-c` | quit now |
<!-- keys:end -->

## Project layout

```
src/
  main.rs      CLI parsing, terminal setup, launching docker
  app.rs       wizard state machine and key handling
  ui.rs        ratatui rendering
  input.rs     single-line editor with vim motions
  services.rs  service catalogue: questions, env vars, connection info
  docker.rs    docker probing and command building
  compose.rs   compose file generation and .env handling
  connect.rs   interactive sessions: "connect now?", dashboard connect/shell/logs
  inspect.rs   docker inspect, summarised for the inspect screen
  keys.rs      the keymap cheatsheet (the ? overlay, `super-docker keys`, this README)
  anim.rs      the details panel's per-service animations
  clipboard.rs copying to the clipboard (system tool or OSC 52)
```

`cargo test -- --include-ignored` also checks every service's compose file with
`docker compose config` (needs Docker).

To add a service, add a constructor in `services.rs` and list it in `services::all()`.

## Releasing

Releases are built by [cargo-dist](https://github.com/axodotdev/cargo-dist)
(`.github/workflows/release.yml`, configured in `dist-workspace.toml`). To publish one:

1. Bump `version` in `Cargo.toml` (e.g. `0.2.0`) and commit.
2. Tag that commit with the same version and push the tag:

   ```sh
   git tag v0.2.0
   git push origin v0.2.0
   ```

GitHub Actions then builds every platform, creates the GitHub Release with the archives,
checksums and both installer scripts, and `super-docker --update` picks it up. After changing
`dist-workspace.toml`, run `dist generate` to refresh the workflow.
