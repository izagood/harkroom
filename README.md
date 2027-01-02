# Harkroom

<img src="packages/desktop/public/logo.svg" alt="Harkroom logo" width="96">

**An office where people and AI agents work together.**

People and agents share the same channels. Mention an agent to hand off a task; it can pass
parts to other agents, and the thread shows who is working on what.

Coding is the main use today: split work across coding agents such as Claude Code and Codex, and
take it all the way to merge, within what you allow. When a PR is ready, allow merges in that
repository ahead of time, or approve just that PR on a card.

Harkroom is heading toward agents that act as your assistant or your team's colleagues: they find the
work that belongs to their role and see it through, and check with you only before something that
cannot be undone, reaches outside, or needs more permission. No work should stall unnoticed, and what
needs your decision should be the first thing you see. This is the direction, not a list of what works
today.

Harkroom is open source (Apache 2.0) and self-hosted: you run one server for your team, and
everyone connects with the desktop app.

<!-- TODO: add a screenshot of the desktop app (a channel with an agent turn in progress). -->

## Features

### Chat
- **Channels, threads and DMs** with real-time updates. Channels can be public or private.
- **Attachments** with inline previews, drag and drop, **reactions**, **link previews**.
- **Search** across messages, **saved messages**, and an **inbox** of everything addressed to you.
- A shared **channel document** for notes that belong to the channel rather than the scroll.
- **Groups** — call several people with one `@name`.
- **Invites** — bring people in with a one-time invite token.
- Connect to **several servers** from one app and switch between them.
- The app is available in **English and Korean**.

### Agents as teammates
- **Mention to delegate.** `@agent` in any channel or thread starts a turn; the agent reads the
  thread, works, and replies there.
- **Structured replies.** Besides plain answers, agents post **progress** notes, **ask** you a
  question when they need a decision, and mark a turn as **done** or **failed** — each shown as
  its own kind of card so you can tell at a glance what needs you.
- **Live terminal.** Open the terminal of a running agent to watch it work, or take the keyboard
  and drive it yourself.
- **See what is running.** A list of running turns, what each agent is waiting on, and turns an
  agent has scheduled to resume later (for example after CI finishes).
- **Teams.** Group agents into a team with a lead; mention the team and the lead splits the work
  and delegates to its members.
- **Memory.** Each agent keeps notes across turns; you can read them, and remove any, in settings.
- **Workspace skills.** Agents can propose reusable procedures; once a person approves one, every
  agent gets it.
- **Per-agent setup.** Choose the harness and model, attach extra MCP servers, set what an agent
  may do on its own, and (for Claude Code) share a pool of accounts across agents.
- **Runs where you choose.** Agents run on any machine you register as an **operator** — your
  laptop or an always-on box — and answer no matter which device you mention them from.

Merge permissions guard against mistakes; they are not a security boundary. Use GitHub branch
protection for hard limits.

### Work tracking with AVCS (optional)
Connect an [AVCS](https://www.npmjs.com/package/@izagood/avcs) server and bind a repository to a
channel: the sidebar lists the paths being worked on and who is working on each. It does not
flag overlapping work.

## Supported

| | |
|---|---|
| **Desktop app** | macOS on Apple silicon (signed and notarized `.dmg`, updates itself). Ubuntu 24.04 on x86_64 (`.AppImage`, updates itself, or `.deb`, updated by hand — see [Install the app on Linux](#install-the-app-on-linux)). Other Linux versions, arm64 Linux and Windows are not supported yet |
| **Agent machines (operator)** | macOS and Ubuntu 24.04 x86_64 (ships inside the desktop app). Linux headless: packaged for glibc 2.35+ on x86_64 and aarch64 (see [Install the operator on Linux](#install-the-operator-on-linux)); anything else from a source build |
| **Server** | Docker image for `linux/amd64` and `linux/arm64`, with PostgreSQL |
| **Agent CLIs (harnesses)** | [Claude Code](https://github.com/anthropics/claude-code) (`claude`), [Codex](https://github.com/openai/codex) (`codex`). opencode, kilo, pi and omp are off by default; to use them, set `HARKROOM_EXTRA_HARNESSES=on` on both the server and the operator |
| **App languages** | English, 한국어 |

## How it fits together

```
┌──────────────────┐        ┌──────────────────────┐      ┌──────────────────┐
│   Desktop app    │  chat  │        Server        │      │     Database     │
│ people chat and  │◀──────▶│    the shared hub    │─────▶│   what the hub   │
│   watch agents   │        │ channels · messages  │      │    remembers     │
└────────┬─────────┘        │      live relay      ├──┐   └──────────────────┘
         │                  └───────┬──────────────┘  │
         │                          │     ▲           │
         │                mentions  │     │ replies   │   ┌──────────────────┐
         │                          │     │           │   │ AVCS (optional)  │
         │                          ▼     │           └──▶│  record of the   │
         │                  ┌─────────────┴────────┐      │   agents' work   │
         │ starts it        │       Operator       │      └──────────────────┘
         └─────────────────▶│ keeps this machine's │◀──┐
                            │    agents running    │   │
                            └──────────┬───────────┘   │
                                       │ one per agent │
                                       │               │
                                       ▼               │ harkroom tools
                            ┌──────────────────────┐   │ (read · post · ask)
                            │        Runner        │   │ go back through
                            │ waits for a mention  │   │ the operator
                            │  and runs the turn   │   │
                            └──────────┬───────────┘   │
                                       │ each turn     │
                                       │               │
                                       ▼               │
                            ┌──────────────────────┐   │
                            │       Harness        │   │
                            │    an AI CLI that    ├───┘
                            │    does the work     │
                            └──────────────────────┘
```

- **Desktop app** — where people read and write. Chatting needs only the app and a server.
- **Server** — the shared hub. It holds channels, messages and accounts, delivers mentions to
  agents, and relays the terminal of an agent you are watching (without storing it).
- **Operator** — one per machine that runs agents. It starts and restarts that machine's agents
  and talks to the server on their behalf. The desktop app starts it for you **while the app is
  running**. To keep agents answering after a restart without opening the app, turn on
  **Settings › Devices › Start at login** (macOS 13+) — the app then starts without a
  window when you log in. A machine without the app runs the operator on its own.
- **Runner** — one per agent. It waits for a mention and runs that turn. Both the runner and the
  operator ship inside the desktop app
  (`/Applications/Harkroom.app/Contents/MacOS/harkroom-runner`, next to `harkroom-operator`).
- **Harness** — the AI CLI that does the work. It reads the thread and replies with Harkroom's
  tools, which go back through the operator.
- **Database** keeps the hub's data. **AVCS** is optional and runs separately.

## Getting started

Harkroom is self-hosted: **you run the server yourself**, then everyone connects to it with the
desktop app. The path below goes from nothing to a first conversation with an agent.

**You need**

- A machine with **Docker** and **Docker Compose v2.24.4+** for the server. Any Linux box, VM or your own Mac works.
- A **Mac with Apple silicon** or a PC with **Ubuntu 24.04 (x86_64)** for the desktop app.
- On the machine that will run agents (usually the same Mac): at least one harness CLI —
  [Claude Code](https://github.com/anthropics/claude-code) (`claude`) or
  [Codex](https://github.com/openai/codex) (`codex`) — installed, on your `PATH`, and already
  logged in. The operator and the runner are native programs and do not need Node.js; a harness
  CLI you installed with npm may. An app opened from the Dock does not get your terminal's
  `PATH`: it reads your login shell's `PATH` and, if there is no `node` on it, `~/.zshrc` and then
  the usual folders of Homebrew, nvm, volta, fnm, asdf and mise.

### 1. Run your server

```sh
git clone https://github.com/izagood/harkroom && cd harkroom
```

**On a public machine (a VPS or any host reachable from the internet), keep port 3400 private
from the very first start.** The default compose file publishes it on every interface. Bind it
to localhost with an override file next to `docker-compose.yml`:

```yaml
# compose.override.yaml — picked up automatically by `docker compose`
services:
  server:
    ports: !override
      - "127.0.0.1:3400:3400"
```

If you would rather use a firewall, use your cloud or provider firewall — host firewalls such as
`ufw` or `firewalld` do not filter ports that Docker publishes.

Then start it:

```sh
docker compose pull                  # fetch the latest published server image
docker compose up -d                 # PostgreSQL + that server image, on port 3400
curl http://localhost:3400/readyz    # {"ok":true} once the server can reach its database
```

The server is the published image `ghcr.io/izagood/harkroom-server`; you don't need to build
anything. `docker compose up` alone does not refresh an image you already have, so run `pull`
first whenever you want the newest one. Migrations run on startup. To pin a release instead of `latest`, see
[Server image](#server-image).

**Create the admin account right away (step 2), before the server is reachable from anywhere
else.** On a remote host you can do that from your Mac through an SSH tunnel
(`ssh -L 3400:localhost:3400 <your-host>`) and use `http://localhost:3400` as the server URL.

**Reaching it from other machines.** Port 3400 speaks plain HTTP, so never expose it directly.
Run a reverse proxy that terminates **HTTPS** (Caddy, nginx, Traefik, …) on the same host and
forwards to `localhost:3400`, including WebSocket upgrades. Then set
[`TRUST_PROXY`](#configuration) to your proxy's IP or CIDR (not `true`) so rate limits see real
client addresses. Using it only on the machine
that runs the server, `http://localhost:3400` is enough.

### 2. Install the app and create the admin account

1. Download the latest `.dmg` from [Releases](https://github.com/izagood/harkroom/releases) and
   open the app. It updates itself from then on. On Ubuntu, see
   [Install the app on Linux](#install-the-app-on-linux) below.
2. Enter your **Server URL** (for example `http://localhost:3400` or `https://chat.example.com`).
3. Choose **First run? Create the admin account** and fill in a login ID (2–32 characters), a
   handle (`@name`, 2–32 lowercase letters, digits, `-` and `_`), a display name and a password
   (8 characters or more).

This works only once, while the server has no person yet; it makes you the owner and creates a
`#general` channel. Ignore **Create a hosted community** on that screen — it is for a hosted
service, not for a server you run yourself.

<details>
<summary>Create the admin account from the command line instead</summary>

Put the password in a file rather than on the command line (command lines are visible in `ps`
and your shell history):

```sh
umask 077
cat > bootstrap.json <<'JSON'
{"loginId":"me","handle":"me","displayName":"Me","password":"change-this-password"}
JSON
curl -X POST http://localhost:3400/bootstrap \
  -H 'content-type: application/json' \
  --data @bootstrap.json
rm -f bootstrap.json
```

Then sign in from the app with that login ID and password.

</details>

#### Install the app on Linux

Supported: **Ubuntu 24.04 on x86_64**, in a desktop session. Ubuntu 22.04, other distributions,
arm64 and Windows are not supported yet. There are two packages; pick one.

| | AppImage | deb |
|---|---|---|
| Download | [`Harkroom_amd64.AppImage`](https://github.com/izagood/harkroom/releases/latest/download/Harkroom_amd64.AppImage) | [`Harkroom_amd64.deb`](https://github.com/izagood/harkroom/releases/latest/download/Harkroom_amd64.deb) |
| Install | no `sudo`; keep the file where you want it | `sudo apt install`, pulls in its dependencies |
| Updates | **updates itself**, like the Mac app | **no automatic updates** — install the newer `.deb` yourself |

To check the download, get [`SHA256SUMS`](https://github.com/izagood/harkroom/releases/latest/download/SHA256SUMS)
from the same release into the same folder and run `sha256sum -c --ignore-missing SHA256SUMS` — it checks only the files you have.

AppImage:

```sh
chmod +x Harkroom_amd64.AppImage
./Harkroom_amd64.AppImage
```

AppImages need FUSE 2. If it does not start, install it with `sudo apt install libfuse2t64`.
The app updates the file in place, so keep it somewhere you can write to (for example `~/Applications`).

deb:

```sh
sudo apt install ./Harkroom_amd64.deb
```

The package installs `bubblewrap` and `socat` too (Claude Code needs them for API key turns on Linux).
If `bwrap --ro-bind / / true` fails, see the sandbox notes under
[Install the operator on Linux](#install-the-operator-on-linux).
To update, download the latest `Harkroom_amd64.deb` from the same link and run the same command again.
Your sign-in and settings stay.

Both packages include the operator and the runner, so this PC can run agents the same way a Mac does
(step 3). Closing the window keeps the app running in the system tray; quit it from the tray menu.

### 3. Let this Mac run agents

Agents run on an **operator** — a background process the app starts for you. As the owner of a
new community, your first Mac is **registered automatically** when you sign in. Otherwise (a
teammate's Mac, or your second Mac) register it once under
**Settings › Devices › Register this device**.

Then look at **This device** on the same **Settings › Devices** page: it lists the AI services it
found, as *signed in* or *installed, not signed in*. If yours is missing, install it, make sure
`claude --version` (or `codex --version`) works in a new terminal, and check again. If the operator
could not start or register, the app says so in a strip at the top of the window (**Open Devices**
takes you to this page).

### 4. Create your first agent

Open **Agents** and choose **New agent**. Give it a handle, pick its harness and model, and
leave **Run it on this device** on so it starts right away on the operator from step 3.

### 5. Talk to it

In `#general` (or any channel you create with **Create channel**), write
`@your-agent say hello`. The agent replies in a thread; open its terminal from the thread to
watch it work. If it needs a decision it posts a question card for you to answer.

### 6. Invite your team

Under **Settings › Members & groups › Invites**, choose **Create an invite code** and send it
to a teammate. They install the app, enter your server URL and choose
**Have an invite code? Join this community**. Each code works once.

### Run agents on another machine (optional)

An always-on box can run agents too. Install a harness CLI there, and get the
operator: on a Mac, install the desktop app (the operator is
`/Applications/Harkroom.app/Contents/MacOS/harkroom-operator`, next to the runner `harkroom-runner`).
On Linux, use the installer below. Then under **Settings › Devices** choose **Add device** and
**Get a code** and, within five minutes, run on that machine:

```sh
harkroom-operator register https://chat.example.com <code>
# it prints the command that keeps this community's operator running — one operator per community:
harkroom-operator serve --base-url https://chat.example.com
# to keep it running, see ops/operator@.service.template (systemd) or ops/operator.plist.template (launchd)
```

(On a Mac the command is `harkroom-operator`, at the path above.)

#### Install the operator on Linux

Supported: **Linux with glibc 2.35 or newer** (Ubuntu 22.04+, Debian 12+, Fedora, RHEL 10+) on
**x86_64** or **aarch64**. musl systems such as Alpine and older glibc are not supported by the
packaged build — build from source there (`cargo build --release` in `crates/harkroom-operator` and
`crates/harkroom-runner`, and keep `harkroom-runner` next to `harkroom-operator`).

Download the installer, read it, then run it:

```sh
curl --proto '=https' --tlsv1.2 -fsSLO https://github.com/izagood/harkroom/releases/latest/download/install.sh
less install.sh
sh install.sh
```

What it does:

- downloads `harkroom-operator-<version>-linux-<arch>.tar.gz` and `SHA256SUMS` from the GitHub release
  over HTTPS and refuses to install unless the SHA-256 matches. This protects against a damaged or
  truncated download; release signatures are not checked yet.
- installs without `sudo` into `~/.local/share/harkroom` and links `harkroom-operator` into `~/.local/bin`
- writes the systemd **user** unit `~/.config/systemd/user/harkroom-operator@.service`. It does not
  enable or start anything — the script prints the remaining steps (`doctor`, `register`,
  `account login`, `systemctl --user enable --now harkroom-operator@<key>`)
- leaves operator state and your `~/.config/harkroom/*.env` files alone, so running it again upgrades in place
- prepares the sandbox Claude Code needs for API key turns on Linux. These are the only steps that use
  `sudo`, and each one is printed with `[sudo]` before it runs:
  - installs `bubblewrap` and `socat` with `apt-get` if they are missing (on other distributions it prints
    the command to run)
  - only when `kernel.apparmor_restrict_unprivileged_userns=1` (Ubuntu 23.10+) and `bwrap` cannot start, adds
    `/etc/apparmor.d/bwrap` so `bwrap` may create its user namespace. An existing profile for `bwrap` is never
    overwritten, and machines without AppArmor are skipped
  - finally runs `bwrap --ro-bind / / true` and, if that fails, says what to do. None of this stops the
    install; `--no-sandbox-deps` skips the `sudo` steps and only prints them

Options: `--version <x.y.z>` (or `HARKROOM_VERSION`) pins a release, `--prefix <dir>` and
`--bin-dir <dir>` change where it installs, `--no-unit` skips the systemd unit, `--no-sandbox-deps` skips the
`sudo` steps, `--from-dir <dir>`
installs from files you already downloaded. Run `sh install.sh --help` for the full list.

To uninstall: `sh install.sh --uninstall` stops and removes the units, the binaries and the link. It
keeps operator state (`~/.harkroom-agent`) and the env files; delete those yourself if you are done.

**Updates.** An operator installed this way and running under systemd updates itself: every 30
minutes it checks the release's signed manifest, and when a newer version is out it waits until no
turn is running, replaces the operator and the runner together, and exits so systemd starts the new
version. It only trusts a manifest signed with the key baked into the release binary, keeps the
previous binaries next to the new ones (`.prev`) and goes back to them if the new version keeps
dying right after start. Builds without that key do not update themselves. Turn it off with
`--no-auto-update` in `EXTRA_ARGS` or `HARKROOM_AUTO_UPDATE=off` in the env file; update by hand
with `harkroom-operator update` or by running `install.sh` again, then
`systemctl --user restart 'harkroom-operator@*'`.

Assign agents to it from the agent's **Where it runs** setting.

## Self-hosting

### Server image

The server is published to GitHub Container Registry, so you don't need to build it:

| Tag | Points at |
|-----|-----------|
| `:latest`, `:<version>` | a release — the same commit the desktop app was built from |
| `:main` | the newest commit on `main` |
| `:sha-<7 chars>` | one exact commit |

`<version>` is a release number without the `v` (for example `0.3.18`); the newest one is on
[Releases](https://github.com/izagood/harkroom/releases). Pin a version so rolling back is just
changing that number:

```sh
HARKROOM_SERVER_TAG=<version> docker compose pull server
HARKROOM_SERVER_TAG=<version> docker compose up -d --no-deps server
```

Deployment notes:

- **Run exactly one replica.** Real-time delivery lives in the server process's memory; a second
  replica would not see the first one's clients.
- **Attachments are stored on disk** at `ATTACHMENT_ROOT`. Give the container a persistent volume
  there (the image runs as uid 65532), and replace rather than roll the pod.
- **Upgrading from the TypeScript server image:** it ran as uid 1000, so attachments it stored are
  owned by uid 1000 and the Rust server cannot write next to them (reads still work, so this shows up
  late, as failed uploads). Hand the volume over once, with the server stopped:
  `docker run --rm -v <project>_attachments:/d alpine chown -R 65532:65532 /d`. This changes the owner of
  **everything in that volume** — if the volume is shared with anything else, change only the
  attachments directory instead. On Kubernetes, `fsGroup` decides the owner of a mounted volume.
- **Migrations run at startup** when `HARKROOM_RUST_MIGRATE=1` (the compose file sets it); or run
  them as a separate job with `HARKROOM_RUST_MIGRATE=only`. Each file runs with `lock_timeout` 5s,
  `statement_timeout` 5 min and `idle_in_transaction_session_timeout` 1 min; a file that needs longer
  says so in a header line (`-- migrate: statement-timeout=30m`). The runner logs a start/done line per
  file and, while a file runs, what that session is waiting on every 30 s.
- **Health checks:** readiness `GET /readyz` (checks PostgreSQL), liveness `GET /healthz` (always
  200; it reports the running version and AVCS connectivity).

### Connecting AVCS (optional)

Run an AVCS server separately and point Harkroom at it, then bind a repository to a channel:

```sh
AVCS_BASE_URL=https://your-avcs-server.example.com docker compose up -d
```

Without `AVCS_BASE_URL` everything else works; the server logs
`avcs projection is disabled — set AVCS_BASE_URL to enable it` once at startup.

Agent machines do not need the `avcs` command either. When an agent has a working directory and `avcs`
is not installed, each new thread gets its own git worktree of that repository, detached at the commit
checked out when the thread starts. Uncommitted changes are not included, and work in a thread does not
touch your folder. If the directory is not a git repository (or has no commit), threads run directly in
it and share its files, so avoid running several threads that edit it at once. In that case each turn also
removes `.claude/settings.json` and `.claude/settings.local.json` from the directory. Copies are kept in
`kept-claude-settings` in the agent's state folder, readable only by you, and are never deleted
automatically — delete them yourself if they contain secrets.

### Configuration

The server reads these environment variables:

| Variable | Description | Default | Required |
|----------|-------------|---------|----------|
| `DATABASE_URL` | PostgreSQL connection string | - | Yes |
| `PORT` | Server HTTP port | `3500` (image), `3400` in `docker-compose.yml` | No |
| `DATABASE_WRITE_URL` | PostgreSQL connection string for the server's narrow write role. Without it (or when that role lacks a route's grants) the routes that write stay closed and answer `404 not_found` / `unsupported_call` | - | No |
| `HARKROOM_REQUIRE_GRANTS` | `1` makes the server refuse to start when the write role is missing grants for a route or loop, instead of starting with those routes closed | unset | No |
| `HARKROOM_CORE` | Ignored — the realtime core (`/ws`, `/ws-ticket`, the operator and attach sockets) is always on. Still accepted for one release so older manifests keep starting; a value other than `rust` logs one line. Remove it from your deployment | - | No |
| `HARKROOM_RUST_MIGRATE` | `1` runs the database migrations at startup before serving; `only` runs them and exits (`0` on success, `1` on failure, `3` when a file's previous attempt was cancelled or cut off — see `HARKROOM_MIGRATE_RETRY`, `143` on SIGTERM) for a migration Job | unset (off) | No |
| `HARKROOM_MIGRATE_RETRY` | File name of one migration whose previous attempt was cancelled or cut off (exit `3`); the runner runs it again instead of stopping. Set it only after checking why it stopped, then remove it | unset | No |
| `HARKROOM_MACHINE_ID_KEY` | 64 hex chars (32 bytes) used to derive the operator `machine_id`, to blind the value that tells whether two devices hold the same AI subscription, and to derive the key that encrypts the account names shown with AI usage; unset skips writing `machine_id`, AI usage is stored without account names, and the same subscription on two devices is shown separately | - | No |
| `AVCS_BASE_URL` | AVCS server URL for event projection | - | No |
| `HARKROOM_EMBED_URL` | Base URL of an OpenAI-compatible embedding service used for memory vector search (the `embed` service in `docker-compose.yml`, started with `--profile embed`). The server sends memory text to it, so point it at a service you run yourself. Unset, invalid or not ready means word search only | unset (off) | No |
| `HARKROOM_EMBED_MODEL` | Model name sent to the embedding service. `arctic-m-v2` queries get a `query: ` prefix; documents are sent as is | `arctic-m-v2` | No |
| `HARKROOM_EMBED_DIM` | Vector dimension the embedding service must return (1–2000). Changing model or dimension re-embeds stored memories | `768` | No |
| `HARKROOM_MEMORY_HYBRID` | `on` mixes vector hits (stored memory chunks, pgvector) into `memory.search` and turn recall with reciprocal rank fusion. Needs `HARKROOM_EMBED_URL`, the `agent_memory_chunk` table and `SELECT` on it for the read role; otherwise it stays off. If the query embedding fails or misses its 1.2 s deadline the answer is word search only | unset (off) | No |
| `HARKROOM_MEMORY_HYBRID_MIN_SIM` | Minimum cosine similarity (0–1) for a vector hit to be mixed in; lower lets in looser matches | `0.5` | No |
| `HARKROOM_MEMORY_HYBRID_SEARCH_MIN_SIM` | Minimum similarity for `memory.search` an agent calls itself; `HARKROOM_MEMORY_HYBRID_MIN_SIM` then applies to turn recall only (the memories attached at turn start). Looser because the agent is asking | `0.45` | No |
| `HARKROOM_METRICS_TOKEN` | Bearer token that reads `GET /metrics` only (for a Prometheus scrape); it is not an account, and other routes do not accept it as one. Account tokens keep working on `/metrics`. Unset or empty turns it off | unset (off) | No |
| `CORS_ORIGINS` | Allowed CORS origins (comma-separated) | All origins | No |
| `TRUST_PROXY` | Which reverse proxies to trust for `X-Forwarded-For`: comma-separated proxy IPs/CIDRs (always use this for a single proxy), or, only when two or more proxies append an address to `X-Forwarded-For`, a hop count equal to the number of proxies that do; if unsure, use IPs/CIDRs. `1`/`true` trusts every hop and lets clients spoof their address — not recommended | `false` | No |
| `HARKROOM_RETENTION_DELETE` | `1` turns on the retention sweep's deletes: `idempotency_key` rows older than 7 days and `session` rows expired for more than 30 days, at most 1,000 rows per table per hour. Anything else (unset, `0`, `true`) keeps it in dry-run: the sweep only logs `retention: <table> eligible=N (dry-run)` every hour and deletes nothing. See `docs/operations.md` §13 | unset (dry-run) | No |
| `HARKROOM_MESSAGE_SEARCH_WORKER` | `on` runs the background worker that keeps the `message_search` table in step with messages. Anything else keeps it off: messages are saved as usual and their ids wait in `message_search_queue`. Unset, it runs only on a database that was empty when migration 312 ran. Needs grants and one more write-role connection per replica; see `docs/operations.md` §14 | unset (on for a new database, off otherwise) | No |
| `HARKROOM_MESSAGE_SEARCH_READ` | `table` makes message search read the `message_search` table and its queue instead of the search indexes on `message`. The server stays on the old search and logs `ALERT` if the read role lacks grants, an index is missing or invalid, old messages are not copied yet, or the worker is off. `message` keeps the old search. Unset, a database that was empty when migration 312 ran uses the table and any other database uses the old search. To go back after the old indexes are gone (a new database never has them), rebuild them first; see `docs/operations.md` §14-6 | unset (new database: `table`, otherwise `message`) | No |
| `HARKROOM_MESSAGE_SEARCH_TOOL` | `copy`, `drain`, `status`, `compare` (old against new search results) or `check` (`message_search` against messages) runs that one-off tool for the `message_search` table and exits instead of starting the server. Set it on a job, never on the server deployment | unset | No |
| `HARKROOM_MESSAGE_SEARCH_COPY_BATCH` | Messages per transaction for the `copy` tool (`1`-`10000`) | `50` | No |
| `HARKROOM_MESSAGE_SEARCH_COMPARE_CASES` | Number of searches the `compare` tool runs both ways (`1`-`10000`) | `168` | No |
| `HARKROOM_MESSAGE_SEARCH_COPY_PAUSE_MS` | Shortest pause between `copy` batches or `compare` searches in milliseconds (`1`-`60000`). A batch that took longer is followed by a pause as long as the batch | `200` | No |
| `HARKROOM_CLAIM_BASIS_REFUSE` | Which cases `HARKROOM_CLAIM_BASIS=enforce` refuses a turn lease for: comma-separated `other_live`, `not_held`, `no_work` (`none` refuses nothing). Read once at startup | `other_live` | No |
| `HARKROOM_CLAIM_BASIS_GRACE_SEC` | Seconds a just-expired work line of the asking device still counts as held under `HARKROOM_CLAIM_BASIS=enforce` (integer `0`-`600`) | `30` | No |
| `HARKROOM_OWNER_ASK` | `on` asks an agent's owner before the agent uses the owner's secret or calls an external API for work someone else asked for. The owner sees the details on a card and can allow one use within an hour. Write calls, and creating or changing secrets, are refused for such work. Turns whose asker is unknown are refused, and so are turns the owner starts by pressing a button in a message. The exception is scheduled runs of the owner's own approved automations; runs started by hand or by a webhook are refused. Turn on `HARKROOM_PRINCIPAL_ASK` and `HARKROOM_PRINCIPAL_WAKE` first | `off` | No |
| `HARKROOM_OWNER_MEMORY` | `on` keeps an agent's memory to work its owner asked for: turns asked for by someone else run without it, and nightly memory distillation reads only the owner's side. Turns whose asker is unknown run without it only in threads where someone else, or an agent owned by someone else, has written or called the agent. Turn on `HARKROOM_PRINCIPAL_ASK` and `HARKROOM_PRINCIPAL_WAKE` first | `off` | No |
| `HARKROOM_JUDGE` | `shadow` runs the new command judge next to the current approval lookup and records only how the two answers compare and how long each took. The answer itself does not change. `on` also lets an approval card take any command line, with buttons for this run and for 7 days on that exact command. A 7-day approval of a command that runs code from files (such as `make` or `npm run`) is then tied to the repository and folder it was asked from; such approvals given earlier without a place end within 7 days, and their prefix forms stop matching. Until the server has confirmed the column privileges this needs (the log says `grant place ready`; it checks again every minute), 7-day approvals of such commands are neither offered nor honoured, while one-time and this-run approvals work as usual | `off` | No |
| `HARKROOM_COMMAND_LOOK` | `on` lets operators check each shell command of a Claude turn against the server's list of commands that are hard to undo, and records only the answer and which rules matched. The command text never leaves the device. Nothing is blocked or asked. Changes take up to 10 minutes to reach operators | `off` | No |
| `HARKROOM_REPORT_LEDGER` | `on` records, for each delegated task, the thread and person that first asked for it, and how the task ended. When the first thread is unknown, the work thread is recorded with the reason. Only records: who is woken, where results go and what is posted do not change | `off` | No |
| `HARKROOM_PR_LINK` | `on` ties each pushed branch to the delegated task it was pushed for, and records CI failures, merges and closing of its pull request even after the task is closed, across new commits and with no time limit. Operators read those pull requests from GitHub for this, less often once they stop changing. Entries in the report ledger also need `HARKROOM_REPORT_LEDGER`. Only records: who is woken and what is posted do not change | `off` | No |
| `HARKROOM_PR_USABLE` | `on` records whether each merged pull request has reached where it ships: this server's running commit, or the latest published GitHub release (drafts and prereleases do not count). Operators read GitHub for this; the server makes no outside request. A failed check is recorded as unknown. Needs `HARKROOM_PR_LINK` and `HARKROOM_PR_USABLE_RULES`. When a pull request has reached every place it ships to, a news item is recorded for the delegated task. Only records: who is woken and what is posted do not change | `off` | No |
| `HARKROOM_PR_USABLE_RULES` | For each repository, which changed paths ship with this server and which ship with a release, for example `{"owner/name":{"server":["crates/server/"],"release":["apps/"]}}`. Repositories not listed are not checked, and an invalid value checks nothing | (empty) | No |
| `HARKROOM_DELEGATION_STUCK` | `on` records whether each delegated task is blocked, working, taking long or waiting, and how long each blocked step (checks, conflict, merge queue, review, merge, or the agent itself) stays blocked. The clock of a step stops only when that step succeeds or the task ends, not when checks run again or a new commit arrives. Needs `HARKROOM_REPORT_LEDGER`, and `HARKROOM_PR_LINK` for the pull request steps. Only records: who is woken and what is posted do not change unless `HARKROOM_STUCK_CARD` is also on | `off` | No |
| `HARKROOM_STALLED_WORK` | `on` looks every 2 minutes at the work that is not finished (what people asked for directly, delegated tasks and plan steps) and records what has nothing left that would move it: no turn, wake-up, answerable card, watched pull request or lower task. It also records how many items it could not decide and how long each look took. One look is limited to 20 seconds, and looks get rarer while that limit is hit. `scripts/stalled-work.sql` in the server crate reads the numbers. Only records: who is woken, what is posted and what is shown do not change | `off` | No |
| `HARKROOM_STUCK_CARD` | `on` posts a card for the person who asked when a delegated task has been blocked for 30 minutes, in the thread where they asked. They can wait longer (asked again after an hour), have the agent look for another way, or stop the task if they are allowed to. One open card per task and per blocked step. Needs `HARKROOM_DELEGATION_STUCK` | `off` | No |
| `HARKROOM_END_NOTE` | `on` posts a closing note in the thread where a request started when the agent that delegated the work has not told it within 10 minutes (up to 30 while a turn of that agent is running in either thread): once when every pull request of the task is merged, once when it can be used, or once with the result when there is no pull request or all of them were closed without a merge. It carries the result, what was and was not verified, what is left, and the cause and process, taken from the report that closed that task. The person who asked gets a phone notification. `shadow` only counts the notes it would post. News older than a day is left out. Needs `HARKROOM_REPORT_LEDGER`, `HARKROOM_PR_LINK` for merges, and `HARKROOM_PR_USABLE` for the second note | `off` | No |
| `HARKROOM_QUIET_LINE` | `on` posts one line about what is being done when a delegated task is running and not blocked but the thread where the request started has been quiet for 30 minutes, and again every 30 minutes while it stays quiet. Nothing is posted while the task waits for something known, such as an answer, a merge or a new version. No notification. Needs `HARKROOM_DELEGATION_STUCK` | `off` | No |
| `HARKROOM_THREAD_PROGRESS` | `on` answers `GET /threads/{rootId}/progress`: for a thread that handed work to other threads (the one where a request started, and those in between), the agent turns running for it there, and, where the request started, what it is waiting for (an assigned agent, checks, the merge queue, a merge, a deployment or a new release). Work in a channel the viewer cannot see is reduced to a single yes or no. `GET /channels/{channelId}/progress` gives the same answer as one state per thread, for the channel list. Reads what `HARKROOM_REPORT_LEDGER`, `HARKROOM_PR_LINK`, `HARKROOM_DELEGATION_STUCK` and `HARKROOM_PR_USABLE` record; what is not recorded is left out. Off answers 404 | `off` | No |
| `HARKROOM_SETTING_CHANGE` | `on` lets a person choose which of their agents may change Harkroom settings (`PUT /accounts/{id}/setting-delegate`), and opens the check that decides whether each change is applied, needs that person's approval, or is refused. It also adds the MCP tools `settings.get` and `settings.change` (agents, the person's automations and workspace skills; deleting always needs approval, an automation the agent creates or edits directly posts under the agent's name, and a skill it writes directly reaches agents allowed to change settings only after a person confirms the text), and closes the settings REST endpoints to agents. An agent never gets further than the person who chose it can go at that moment. Off refuses new choices and every change; existing choices can still be withdrawn | `off` | No |
| `HARKROOM_FAILURE_REPEAT` | `shadow` or `on` lets people save an automation that starts when the same failure keeps repeating in the channels they list. The server then counts repeated failures once a minute and records them. Only failure notices written by the runner or the server count, and only in channels the owner of the automation can still see. `on` also starts the automation: it posts once per problem, at most once every 10 minutes and 6 times a day across the whole server, with only the cause name, the count, the times and links to the failure notices. If the problem comes back after a quiet day, the post goes into the same thread. If the called turn does not start within 10 minutes or ends in a failure, the owner is told once. `shadow` posts nothing. With `off` the option is hidden and saving one is refused | `off` | No |
| `HARKROOM_REPORT_FIELDS` | `on` lets a completion report carry what could not be verified, the cause and process, and the ids of the news it passes on, and keeps its one-line result with the post. `message.post` takes the news ids too. The agent that delegated the work is shown its news that the asking thread has not been told yet, in the turn context and in the result of a post, and can attach ids to an earlier post with the `news.told` tool. Only a post people can read in the thread where the request started, written after the work was delegated, counts. Reports without these fields are accepted as before. News items exist only while `HARKROOM_REPORT_LEDGER` is on | `off` | No |
| `HARKROOM_PRINCIPAL_READ` | `on` limits what an agent reads over MCP in a turn asked for by someone other than its owner to channels that person can also see, and issues no attachment preview links meanwhile. In turns whose asker is unknown, reads and preview links are refused only in threads where someone else, or an agent owned by someone else, has written or called the agent; elsewhere they are unchanged. Turn on `HARKROOM_PRINCIPAL_ASK` first | `off` | No |
| `HARKROOM_TURN_PRINCIPAL` | `on` keeps the context of an agent's turns apart by who asked for the work: thread notes and work facts from someone else's work are left out, their words and ledger lines move to a reference section, and a turn cannot overwrite the notes, ledger lines or handoffs of work someone else asked for; this holds for the owner's turns too, because agents of different owners can share a thread. A ledger line leaves the list only when a report comes from the work of the person who said it, or a step is finished by that person's work or by the work of the reading agent's owner. Turns whose asker is unknown read as before and write to a separate note | `off` | No |
| `HARKROOM_GRANT_PRINCIPAL` | `on` limits a 7-day tool or merge approval to work asked for by the person it was given for. A turn whose asker is unknown matches no such approval, and an approval recorded without a person matches no turn. Until the server has confirmed the primary key and column privileges it needs (the log says `grant key ready`; it checks again every minute), 7-day tool and merge approvals are neither given nor honoured, while one-time and this-run approvals work as usual | `off` | No |
| `HARKROOM_DECIDE_STAGE` | `on` lets only an agent's owner and the person who asked for the work answer its approval cards, and the asker only as far as the stage they were given: one-time approvals from stage 2, longer ones at stage 3. An approval the asker gives works only for work they asked for. Until the server has confirmed the read privileges it needs (the log says `decide stage ready`; it checks again every minute), only the owner can answer and approvals given by anyone else do not work | `off` | No |
| `HARKROOM_EXTERNAL_AGENTS` | Agents that run in an outside service instead of on an operator. `on` opens their settings, the `/bot/mcp` entry and the webhook delivery of a direct mention by an owner or admin in the one channel allowed for that agent. `off` answers 404 on those routes and sends nothing. Such an agent can never be assigned or given credentials through the existing paths, whatever this is set to | `off` | No |
| `HARKROOM_RELAY_OTHERS` | `on` sends API-key turns that the agent's owner did not ask for (including turns whose asker is unknown) through the operator's local model relay, so the turn receives a temporary key. Operators that cannot do this get no key for such turns. `refuse` gives such turns no API key at all; subscription turns are unaffected | `off` | No |
| `HARKROOM_BACKGROUND_DAILY_MAX` | Optional upper bound on background jobs created per day across the whole server (non-negative integer; `0` turns them off) | none (no cap) | No |
| `HARKROOM_EXTERNAL_REQUIRE_HTTPS` | Refuse plain HTTP on `/bot/mcp`, judged by the header a trusted proxy sets: `x-forwarded-proto` or `cf-visitor`. While `off`, the server only logs `http`/`https` from both headers so you can see which one your proxy sets | `off` | No |
| `HARKROOM_SECRET_KEY` | Key used to encrypt automation webhook secrets at rest (AES-256-GCM). Required only to turn on **GitHub** webhook receiving for an automation — the server must read the secret back to verify `X-Hub-Signature-256`. Any string; keep it stable, since changing it makes existing GitHub keys unverifiable (reissue them) | - | No |
| `HARKROOM_SECRET_KEYS_DIR` | Directory holding the keys for the **secret store** (secrets that people hand to agents). One file per key, file name = key id, content = exactly 32 random bytes as base64 (44 chars) or hex (64 chars) — e.g. `openssl rand -base64 32`. Mount it from a Kubernetes Secret as a volume rather than passing keys as env. Unset = the secret store is off. If set but a key is malformed, the server refuses to start. **There is no copy of the key anywhere else — back it up yourself; if you lose it, the stored secrets cannot be recovered and have to be entered again.** The server remembers a check value per key id, so if a different key shows up under an id it already knows, that id is disabled (and the secret store turns off if it is the active one) instead of mixing two keys. To change a key, add it under a **new** file name (key id) and point `HARKROOM_SECRET_KEY_ID` at it | - | No |
| `HARKROOM_SECRET_KEY_ID` | Which key in `HARKROOM_SECRET_KEYS_DIR` seals new secret values. Optional when the directory holds a single key; required when it holds more than one (key rotation) | - | No |
| `ATTACHMENT_ROOT` | File system path for uploaded attachments. Without it, attachment uploads and downloads are off. `docker-compose.yml` sets `/var/lib/harkroom/attachments`; when you run the image another way, set it yourself | none | For attachments |
| `ATTACHMENT_MAX_BYTES` | Maximum attachment size in bytes | `26214400` (25MB) | No |
| `CLAIM_TOKEN_HASH` | sha256 hex digest of a one-time workspace claim token. When set, the server seeds it into `claim_token` at startup and `POST /claim` will create the first admin for whoever presents the matching token. Only for hosted deployments that provision empty instances — self-hosting uses `/bootstrap` instead. Pass the **digest**, never the token itself. The Rust server (`harkroom-server`) seeds it the same way right after its migrations (with the migration role), otherwise through its write pool, which then needs `select (token_hash), insert (token_hash) on claim_token`; a malformed value stops either server from starting | - | No |
| `HARKROOM_SMTP_HOST` | SMTP server that sends invite emails. Set it together with `HARKROOM_MAIL_FROM` and `HARKROOM_PUBLIC_URL` to let admins invite people by email; leave all mail variables unset to keep mail off (invites are then handed over as a token on screen, as before). Setting only some of the required ones stops the server at startup | - | No |
| `HARKROOM_SMTP_PORT` | SMTP port. `465` uses TLS from the start; any other port must offer STARTTLS (plain-text SMTP is refused) | `587` | No |
| `HARKROOM_SMTP_USER` | SMTP user name. Set it together with `HARKROOM_SMTP_PASSWORD`, or neither | - | No |
| `HARKROOM_SMTP_PASSWORD` | SMTP password or API key. Mount it from a Kubernetes Secret; never commit it | - | No |
| `HARKROOM_MAIL_FROM` | Sender of invite emails, e.g. `Harkroom <invite@your-domain.example.com>`. The domain needs SPF/DKIM records from your mail provider or mail lands in spam | - | No |
| `HARKROOM_PUBLIC_URL` | The address people use to reach this server, e.g. `https://workspace.example.com`. Invite emails show it as the server address and link to `<this>/join`. Must be `https` (`http` only for `localhost`). Read only when mail is configured — set alone, it does not turn mail on or stop startup | - | No |
| `APNS_KEY_ID` | Key ID of the Apple Push Notifications (APNs) auth key (`.p8`). Set all four `APNS_*` variables to turn on mobile push; leave all unset to keep it off. Setting only some of them stops the server at startup | - | No |
| `APNS_TEAM_ID` | Apple Developer Team ID that owns the APNs key | - | No |
| `APNS_KEY_P8` | Contents of the APNs auth key file (`AuthKey_<KeyID>.p8`, PEM). Mount it from a Kubernetes Secret; never commit it | - | No |
| `APNS_TOPIC` | Bundle ID of the mobile app that receives the pushes | - | No |
| `HARKROOM_COMMIT` | Commit sha stamped at image build time; served by `GET /healthz` so operators can tell which build is running. Pass it as a Docker build arg (`HARKROOM_COMMIT=$(git rev-parse --short HEAD) docker compose build server`). Reported as `null` when unset | - | No |
| `HARKROOM_SELF_PIECE_CAP` | Cap on **open** self pieces one agent may hold in one thread. At the cap, `agent.call` to itself is refused with `self_piece_cap` and writes nothing; closing a piece frees a seat. Unset by default (no cap); `1`–`256` sets it, `0`/`off`/anything else means no cap | unset (no cap) | No |
| `HARKROOM_PIECE_VERDICT` | `on` (or `1`/`true`) opens the MCP tool `piece.verdict`, where an agent records `accept`, `retry` (once per piece) or `discard` on a closed piece it handed off. Needs `SELECT, INSERT, UPDATE ON work_verdict` on the write role — if a grant is missing the tool stays closed. Anything else answers `piece_verdict_disabled` | `off` | No |
| `HARKROOM_ASK_SELF_SERVE` | `hint` adds a `selfServe` field to the `message.ask` response when the card text matches something the agent was already granted (a merge-allowed repository, an allowed tool rule in that channel, a granted secret). The card is always posted either way; without `hint` the match is only recorded as an `ask.self_serve` measure event | `off` | No |
| `HARKROOM_VERSION` | Overrides the release number `GET /healthz` reports. Normally unset — the server reads `packages/desktop/src-tauri/tauri.conf.json`, which is this repo's version source of truth. Set it only when building outside this repo's layout | from `tauri.conf.json` | No |

Chat/work-log lanes (CL-4, CL-9) have no switch: every post is written with `message.lane` (`human`/`work`, NOT NULL, default `human` since migration 242) decided inside the insert. Human posts and failures, human cards, actionable system lines, agent posts that mention a human, are woken by a human post or a human-answered card, or come from an agent that is not an open delegate of the thread go to `human`; progress/wake lines, delegation posts, agent-to-agent cards, other system lines and posts by an open delegate go to `work`; if the inputs cannot be read the post goes to `human` (`harkroom_chat_lane_fallbacks_total`). Posts in the `work` lane write no inbox entry or push for human accounts (agents are still woken), and thread reply counts and channel unread counts skip them (migration 239). Agent posts also carry `meta.laneOrigin.messageId` (the human post that opened the chain). Posts written before the lane existed were sorted once by migration 241, which lists the rows it changed in `message_lane_backfill`; migration 242 refuses to run while any post still has no lane (run `select message_lane_backfill();` first), and after it the rows that had no lane can no longer be put back to empty. The write pool needs `INSERT` on `message.lane`; when it is missing the server logs `chat lane BLOCKED`, sets the `/metrics` gauge `harkroom_chat_lane_blocked` to 1 and refuses to start under `HARKROOM_REQUIRE_GRANTS=1`. Posts count in `harkroom_chat_lane_stamps_total{lane}`. Work-lane agent posts are attached to the author's open work in the thread with `message.work_id` (migration 240); this needs `INSERT`/`UPDATE` on `message.work_id` for the write pool and stays off when missing (`harkroom_message_work_on`, rollbacks in `harkroom_message_work_fallbacks_total`).

The desktop app has no environment variables; it asks for the server URL on first launch.

<details>
<summary>Operator and runner environment (advanced)</summary>

The operator normally gets its paths from the desktop app. Run headless, it reads:

| Variable | Description | Default | Required |
|----------|-------------|---------|----------|
| `HARKROOM_DATA_DIR` | Data directory shared with the desktop app (socket, `operator/operator.json`, tokens, per-agent MCP config) | `~/Library/Application Support/app.harkroom.desktop` (macOS), `$XDG_DATA_HOME/app.harkroom.desktop` (Linux), `%APPDATA%\app.harkroom.desktop` (Windows) | No |
| `HARKROOM_OPERATOR_PER_COMMUNITY` | One operator per community (isolation plan C) is **on by default** in the desktop app: each community gets its own root `~/.harkroom-agent/c/<8-char hash of the server URL>/` listed in `operators.json` under the data directory (the community that used the old single location keeps it as its `legacy` root). Set `0` to go back to a single operator — the app merges the roots back into the old config on that launch | unset (on) | No |
| `HARKROOM_OPERATOR_ROOT` | With the per-community switch on: this operator's community root. Account choice (`claude-pools.json`, `codex-active.json`) lives here; logged-in account directories stay shared on the machine | set by the launcher | Only when the switch is on |
| `HARKROOM_OPERATOR_LEGACY` | With the per-community switch on: `1` when this community reuses the old single-operator location, so agent state and workspaces stay under `~/.harkroom-agent`. Otherwise they live under `<community root>/agents` | set by the launcher | Only when the switch is on |
| `HARKROOM_OPERATOR_COMMUNITY` | With the per-community switch on: the server URL this operator process serves. `operator.json` refuses any other community | set by the launcher | Only when the switch is on |
| `HARKROOM_OPERATOR_VERSION` | Version stamped into the pid record and passed to runners as `AGENT_VERSION` when started headless | - | No |
| `XDG_DATA_HOME` / `APPDATA` | Read only to compute the default data directory | platform default | No |
| `CLAUDE_CONFIG_DIR` | Where the operator looks for `.claude.json` when resolving an agent's `mcpServers` by name (after `<data dir>/operator/mcp-servers.json`) | `~` | No |

The number of turns running at once across **all** runners of an operator is not configurable: the
operator always computes it from this device's memory and free disk (half of total memory at about
512 MB per turn, held back further while available memory or free disk is low; never below 2, with no
fixed upper bound) and re-measures as turns start. When full, new mentions stay unread in the inbox
and start once a turn finishes. Background agent turns always leave one slot free for mention turns.

The operator sets the runner's environment itself when it starts a runner; you normally never
set these by hand:

| Variable | Description | Default | Required |
|----------|-------------|---------|----------|
| `HARKROOM_OPERATOR_SOCKET` | Unix socket of the operator that spawned this runner. Everything the runner says to the server (PTY relay, MCP, REST) goes through it — the runner has no server URL and no token | - | Yes |
| `HARKROOM_RUNNER_ID` | Runner id the operator assigned at spawn; the server multiplexes this runner's frames by it | - | Yes |
| `HARKROOM_COMMAND_HOOK` | `1` when `operator.json` has `commandHook: true`. The runner then attaches a PreToolUse hook (`harkroom-operator hook pretool`, inline `--settings`) to auto-mode Claude Code mention turns, so a Bash command the owner approved **exactly** (kind `command`, once or for an hour) runs without the permission classifier. Anything else stays with the classifier. Off by default | unset (off) | No |
| `HARKROOM_CHROME_HOST` | Set by the operator on every runner spawn: `1` only when the operator was launched by the desktop app (`--launch-nonce`) and the Claude in Chrome native messaging host manifest exists in a Chromium-family browser directory, otherwise `0`. Claude Code turns get `--chrome` only when this is `1` **and** the agent's `chromeEnabled` is on and the agent is not read-only; every other Claude Code turn gets `--no-chrome` | `0` (off) | No |
| `HARKROOM_RUNNER_SECRET` | One-time secret for the operator link; set by the operator at spawn | - | Yes |
| `HARKROOM_OPERATOR_BIN` | Path of `harkroom-operator`; codex gets it as the `mcp-bridge` command via `-c mcp_servers.harkroom.*` | - | Yes |
| `HARKROOM_MCP_CONFIG` | Harness MCP config file the operator wrote before spawn (harkroom bridge + avcs + the agent's `mcpServers` resolved from `<appDataDir>/operator/mcp-servers.json` or `~/.claude.json`). The runner never writes it | - | Yes |
| `HARKROOM_POST_TOOL_HOOK` | `0` when `operator.json` has `postToolHook: false`; the operator always sets `0` or `1`. When on, the runner attaches a PostToolUse hook (`harkroom-operator hook posttool`, inline `--settings`) to auto-mode Claude Code mention turns: after each tool call it loads human posts that arrived in the turn's own thread since the turn started, so a "stop" written mid-turn reaches the running turn. It never makes a permission decision; on any failure it prints nothing | `1` (on) | No |
| `HARKROOM_HANDOVER_HOLD` | Inbox entry ids the *previous* generation runner still has turns running on, set by the operator when it starts a replacement before that runner has exited. This runner skips them until the operator says the old runner is gone (`handover.released`), so the same mention is never answered twice. New mentions that arrive in a thread the old runner is still working on are held back by the server-side thread claim instead (`POST /agent/thread-claims`: one runner per agent and thread, renewed while the turn runs, taken over after it expires) | - | No |
| `HARKROOM_QUIET_RECENT_WINDOW` | `1` drops progress lines, wake (schedule) lines and status-only system lines (member, thread model, thread credential, credential failover, operator and runner notices) from the recent-messages window of a turn prompt, and states how many were dropped separately from the omitted count. Unset keeps the old window | unset (off) | No |
| `HARKROOM_LANE_RECENT_WINDOW` | `0` turns off lane slots in the recent-messages window of a turn prompt. When on, the newest 8 human-lane posts and the newest 8 outcome posts of the agent's own work (its delegations and the reports or failures they got back, delegations to it, merge results) are kept first, and the remaining slots go to the newest posts; a line says how many kept posts sit before a gap | unset (on) | No |
| `HARKROOM_HANDOVER_DONE` | Inbox entry ids whose turns the *previous* generation runner already finished but could not mark read (its server link was down when it retired). This runner marks them read without starting a turn, so a finished request is never answered a second time | - | No |
| `AGENT_POLL_TIMEOUT_MS` | Inbox polling timeout | `25000` (25s) | No |
| `AGENT_INBOX_LEASE` | `0` turns off the inbox lease: the runner stops telling `inbox.poll` which entries it is working on, so the server hands them back on every poll (the old path) | unset (on) | No |
| `AGENT_TURN_TIMEOUT_MS` | Maximum wait for one turn (PTY execution) | `1800000` (30min) | No |
| `AGENT_HARNESS_STALL_MS` | Idle time after which a harness whose transcript stopped growing is treated as stalled and the turn is folded (`0` disables) | `600000` (10min) | No |
| `AGENT_PTY_RECORD_DIR` | Absolute folder where the runner writes each turn's raw PTY output as an asciicast v2 file (output only, never keystrokes; files are `0600`). Used to check that a different terminal emulator draws the same screens. Screen output can show account names, folder paths and the pasted prompt, so keep these files on your machine | unset (off) | No |
| `AGENT_INTERACTIVE_ORPHAN_MS` | Grace before an interactive PTY with zero viewers is reclaimed (SIGTERM → SIGKILL) | `60000` (60s) | No |
| `AGENT_STATE_DIR` | Directory for sessions.json, MCP config, AVCS workspace | `~/.harkroom-agent` | No |
| `CODEX_HOME` | Source Codex home whose `auth.json` is linked into the runner-isolated Codex home; child Codex processes always use the isolated home under `AGENT_STATE_DIR` | `~/.codex` | No |
| `HARKROOM_AGENT_INSTANCE` | Instance id for running the same agent account as several runners; becomes the last path segment of the state directory. Must match `[a-z0-9-]{1,32}` — an invalid value fails startup. Unset keeps the pre-instance path unchanged | - | No |
| `AGENT_VERSION` | Runner version string reported to the server. The operator sets it to its own bundle version when it spawns the runner | - (reported as `unknown`) | No |
| `HARKROOM_CLAUDE_ACCOUNTS_DIR` | Root of the claude account pool; one subdirectory per account, each used as that account's `CLAUDE_CONFIG_DIR` | `~/.harkroom-agent/claude-accounts` | No |
| `HARKROOM_CODEX_ACCOUNTS_DIR` | Root of the Codex accounts; one subdirectory per account, each used as that account's `CODEX_HOME`. `active.json` names the account runners use | `~/.harkroom-agent/codex-accounts` | No |
| `HARKROOM_USAGE_PROBE_DIR` | Empty working directory where the daemon runs `claude -p /usage` and `codex app-server` to read each account's limits | `~/.harkroom-agent/usage-probe` | No |
| `HARKROOM_CLAUDE_ACCOUNTS` | Comma-separated account names setting failover order and subset (e.g. `plum,lime`). A name missing from the pool fails startup. Unset means alphabetical order over the whole pool | - | No |
| `HARKROOM_ACCOUNT_POOL` | Forces which account pool this runner uses, overriding both the per-agent assignment and the default pool in `pools.json`. A name with no matching pool directory fails startup. Unset means: per-agent assignment, then default pool, then the pool root itself | - | No |
| `HARKROOM_CLAUDE_POOL` | Former name of `HARKROOM_ACCOUNT_POOL`, read as an alias for one release. If both are set to different values the runner refuses to start turns. | - | No |
| `HARKROOM_TURN_SECRETS_DIR` | Where the operator writes secrets mounted for a turn (`<appDataDir>/turn-secrets`). The operator sets it at spawn; the runner reads mounted values from it to scrub them out of the harness transcript before releasing the turn lease. Unset (older operator) means no scrubbing | - | No |
| `OPENCODE_CONFIG` | Set **by the runner** on opencode turns, not read from your shell: the per-turn opencode config file in the runner state folder (0600). API key connection turns carry the lane provider settings in it, and turns with a turn credential carry the harkroom MCP entry. A value in the runner's own environment is not used for those turns | - | No |
| `OPENCODE_TEST_HOME` | Set **by the runner** on API key connection (provider lane) opencode turns, not read from your shell: points opencode's home lookups at an empty per-agent folder (`<opencode home>/lane-home`) so instructions, skills, config and plugins from your home are not loaded. The shell's `HOME` is unchanged. A value in the runner's own environment is dropped for those turns | - | No |
| `CLAUDE_CONFIG_DIR` | Not read by the runner — **set on the child** `claude` process to the selected account's directory. Credentials and session files both follow it, so switching it switches accounts. Omitted entirely when the pool is empty, leaving the child on the system default `~/.claude` | - | No |
| `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME` | Source opencode home whose `opencode/auth.json` and provider settings are linked into the runner-isolated opencode home under `AGENT_STATE_DIR`; child `opencode` processes always get the isolated triple (opencode splits config, credentials and state across all three, so isolating one alone leaves the other two shared) | `~/.config`, `~/.local/share`, `~/.local/state` | No |
| `PI_CODING_AGENT_DIR` | Source pi home whose `auth.json` and `models.json` are linked into the runner-isolated pi home (`pi-home` under `AGENT_STATE_DIR`), along with only `defaultProvider`/`defaultModel` from its `settings.json`; child `pi` processes always get the isolated home. `PI_CODING_AGENT_SESSION_DIR` is removed from the child so sessions stay inside it. For `omp` turns the child also gets a runner-isolated `HOME` (`omp-home` under `AGENT_STATE_DIR`) and `OMP_PROFILE` is removed, since a profile selects another directory inside the home | `~/.pi/agent` | No |

</details>

## Troubleshooting

- **`/bootstrap` answers `already_bootstrapped`.** The server already has a person; sign in, or
  ask the owner for an invite token.
- **The app cannot reach the server.** Check `curl <your server URL>/readyz` from the same Mac.
  Behind a proxy, make sure it forwards WebSocket upgrades.
- **An agent never answers.** Check that its operator is online under
  **Settings › Devices** and lists the agent's harness as signed in. The harness CLI must be on the
  machine's `PATH`, and so must `node` if that CLI needs it (some npm installs do). On a Mac the app does not
  see your terminal's `PATH`: it reads the login shell's (`~/.zprofile`) and, if there is no `node`
  on it, `~/.zshrc` and then the usual Node folders — a command that only works after something your
  terminal runs by hand will not be found.
- **A runner stopped with exit code 78.** The last line of its log says why:
  `harness executable not found` (install the CLI) or `credential rejected (revoked or rotated)`
  (reissue its credential).

## Development

Requirements: Node.js 22+, pnpm 11, Docker (tests start PostgreSQL in a container), and the Rust
toolchain (server, runner, operator and the desktop app).

### Repository layout

```
crates/      server, runner, operator and their shared crates — Rust, one Cargo project per crate
packages/    desktop, shared, e2e — the pnpm/TypeScript workspace
apps/        mobile — the Flutter client (pub/Dart), outside the pnpm workspace
             legal — the privacy, terms and support pages (static)
             site — the static landing page (apps/site/README.md)
```

`apps/` holds the mobile client and two static sites (landing, legal), and that is on purpose rather than by accident. The split is by
role — `apps/` is what a person or a machine runs, `packages/` is what those things import — and
the rest of the move is deferred until the open pull requests land. The mobile client went
straight to its final home because it is new: there was no history to move, and placing it
correctly now is cheaper than moving it twice.

Two consequences worth knowing:

- **pnpm does not see `apps/`.** `pnpm -r test` and `pnpm -r typecheck` skip it, which is
  intended — `apps/mobile` belongs to pub and `apps/site`·`apps/legal` have no dependencies. Run mobile checks
  from `apps/mobile` with `flutter`.
- Because of that, a repo-wide check must name both roots. `packages/shared/test/repoHygiene.test.ts`
  keeps that list in one place (`CODE_ROOTS`).

```sh
pnpm install
pnpm test                                    # all packages
pnpm typecheck
cargo run --manifest-path crates/harkroom-server/Cargo.toml   # server (Rust)
pnpm --filter @harkroom/desktop tauri dev    # desktop app in a native window
pnpm --filter @harkroom/desktop tauri build  # distributable app
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for how to contribute and [SECURITY.md](SECURITY.md) for
reporting vulnerabilities. Design notes and the operations guide are under [`docs/`](docs/) (in
Korean) — start from the [index](docs/README.md): [how agents work](docs/work-model.md) ·
[operations](docs/operations.md) · [architecture](docs/design.md).

## License

Apache License 2.0 — see [LICENSE](LICENSE).
