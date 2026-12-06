# super-docker

Spin up databases and dev services in Docker from a friendly terminal UI: no flags to remember.

```
super-docker
```

Pick a service, answer a few questions (each with a sensible default), review the generated
`docker run` command, and launch. When the container is up you get its connection string and
handy commands for logs, shell, stop and removal. For databases, super-docker then offers to
drop you straight into the database's own shell.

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

Every service also asks for the container name, image tag (or any custom tag), host port(s),
a named volume for persistent data (where relevant) and a restart policy.

Answers are checked as you go: host ports that are already in use, container names that already
exist and invalid tags or names are caught before anything runs. Passwords default to a random
20-character value.

## Install

```sh
cargo install --git https://github.com/BeastInBash/super-docker
```

Or from a clone: `cargo install --path .`

To update later:

```sh
super-docker --update         # or -u
```

This reinstalls from the latest commit on GitHub with cargo, and skips the build when you
already have it.

## Usage

```sh
super-docker                  # interactive wizard
super-docker -s postgres      # skip the picker (aliases: pg, mongo, rabbit, …)
super-docker --dry-run        # print the docker command instead of running it
super-docker ps               # list containers started by super-docker
super-docker services         # list supported services
```

Containers are labelled `managed-by=super-docker`.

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

## Keybindings

**Lists (service picker, option questions, review)**

| Key                 | Action                     |
|---------------------|----------------------------|
| `j` / `k`, `↓` / `↑` | move                       |
| `gg` / `G`          | top / bottom               |
| `1`–`9`             | pick an item directly      |
| `Enter` / `l` / `→` | choose                     |
| `h` / `Esc` / `←`   | back to previous question  |
| `q`                 | quit (asks first)          |

**Text inputs** are modal, like vim. They start in INSERT mode (bar cursor). `Esc` switches to
NORMAL mode (block cursor).

| INSERT                         | NORMAL                                         |
|--------------------------------|------------------------------------------------|
| `Enter` / `↓` next question    | `j` / `Enter` next, `k` previous question      |
| `↑` / `Shift-Tab` previous     | `h` `l` `w` `b` `e` `0` `^` `$` motions        |
| `Tab` load default to edit     | `i` `a` `I` `A` insert; `s` `S` `C` change     |
| `Ctrl-w` delete word           | `x` `X` `D`, `dd` `dw` `d$` `d0` delete        |
| `Ctrl-u` delete to start       | `cc` `cw` `c$` change                          |
| `Ctrl-a` / `Ctrl-e` home / end | `gg` start of line                             |
| `Ctrl-r` reveal password       | `Ctrl-r` reveal password, `q` quit             |

An empty input uses the default shown in grey.

**Yes/No**: `y` / `n` answer straight away, `h` / `l` or `Tab` toggle, `Enter` confirm.

**Connect now?** (after launch): `y` / `n` answer straight away, `h` / `l` or `Tab` toggle,
`Enter` confirm, `Esc` or `q` skip.

**Review**: `Enter` launch, `c` save as compose file, `e` edit the highlighted answer, `Tab` show/hide secrets, `Esc` back.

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
  connect.rs   "connect now?" prompt and the database shell handoff
```

`cargo test -- --include-ignored` also checks every service's compose file with
`docker compose config` (needs Docker).

To add a service, add a constructor in `services.rs` and list it in `services::all()`.
