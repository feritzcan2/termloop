# TermLoop Teams on your own server

There are two ways to install it:

| | One command on a Linux host | Container |
| --- | --- | --- |
| Review pull requests and follow merges | yes | yes |
| Agents that build, test and write code | **yes** | no |
| Needs | Docker, Git, systemd | Docker with Compose |

## Install on a Linux host

Everything is built in Docker, so nothing else has to be installed. It takes
about 10 minutes, 4 GB of memory and 15 GB of disk space the first time.

```sh
git clone https://github.com/feritzcan2/termloop.git
cd termloop/deploy/teams
./install.sh
```

Run it as the user who will own the server, not as root. A user of its own
is best, because the agents can read what that user can. If something is missing, the script says what
to do and stops before it changes anything.

It ends with the four steps that are left: open the dashboard, enter a one-time
code, sign the agent in, and connect GitHub. After that:

- **Another port:** `./install.sh --port 9000`.
- **Behind your own TLS proxy:** `./install.sh --origin https://teams.example.com`,
  and forward that address to `http://127.0.0.1:8480` with WebSocket upgrades
  and the `Origin` header unchanged.
- **Upgrade:** `git pull && ./install.sh`. It keeps your settings, and a copy of
  the state from before the upgrade in `~/.local/share/termloop-teams`.
- **Manage it:** with `~/.local/bin/termloopctl`, as the dashboard shows.
- **Log:** `journalctl --user -u termloop-teams`.

The rest of this page is about the container.

## In a container

This runs the server and its web dashboard behind a bundled
reverse proxy (Caddy). The daemon listens on loopback only; the two containers
share one network namespace, and only the proxy is published, on
`127.0.0.1:8480` by default.

You need Docker with BuildKit and Docker Compose 2.24 or newer, and about 4 GB
of memory for the build. The image builds for `linux/arm64` and `linux/amd64`.

Run every command below in this directory (`deploy/teams`).

## Build and start

Settings go in a file named `.env` here. All are optional, and none is secret:

| Setting | Default | Meaning |
| --- | --- | --- |
| `TERMLOOP_PORT` | `8480` | Host port of the dashboard |
| `TERMLOOP_BIND` | `127.0.0.1` | Host address it is published on |
| `CLAUDE_CODE_VERSION` | empty | Exact Claude Code version to build in, such as `2.1.356` |
| `CODEX_VERSION` | empty | Exact Codex version to build in, such as `0.179.0` |
| `TERMLOOP_IMAGE_TAG` | `local` | Tag of the built image |

```sh
docker compose up -d --build --wait
docker compose ps
```

The first start creates the data volume and turns the dashboard on. It does
that once; what you change later with `termloopctl access` is kept.

### Teams mode

A TermLoop daemon runs TermLoop Teams only when it starts with
`TERMLOOP_PRODUCT=teams`. The image and `install.sh` set it, so there is nothing to do here.
Set it yourself for a server you install in another way: in the environment
of the daemon's service, before it starts. Without it the daemon is a Desktop
one. It then keeps everything Teams stored, but runs none of it and serves no
dashboard, until it is started with the setting again.

### Agent CLIs

The image contains neither Claude Code nor Codex by default. They are separate
products with their own licenses and release schedules, and they add about
350 MB of compressed image. Choose one of these ways:

- **In the image, pinned.** Set the version in `.env` and rebuild. This suits
  servers that must be reproducible. Both come from their official npm packages.
- **On the volume.** `docker compose exec termloop termloopctl agent install --agent claude`
  (or `codex`) installs the current version for the server's user. It survives
  image upgrades, and it is used in preference to one in the image.

**Codex needs one more setting.** Codex runs commands in its own sandbox,
which needs user namespaces, and Docker's default seccomp profile blocks them.
Without them a read-only Codex agent cannot run any command. Add
`compose.codex.yaml` to turn that profile off for the daemon's container:

```sh
docker compose -f compose.yaml -f compose.codex.yaml up -d
```

This exposes more of the host's kernel to the container, so leave it out if you
use only Claude Code. On hosts that enforce AppArmor (Ubuntu, for example) you
may also have to allow it there.

## First-time set-up

1. **Allow the dashboard's address.** Browsers are refused until their exact
   origin is listed. The command replaces the list; repeat `--allow-origin` for
   more than one.

   ```sh
   docker compose exec termloop termloopctl access browser --allow-origin http://localhost:8480
   ```

   Use the scheme, host and port you type in the browser. Anything but
   `localhost` and `127.0.0.1` must be `https`.

2. **Pair the first administrator.** Open the dashboard, then issue a code and
   enter it there. It works once, for two minutes.

   ```sh
   docker compose exec termloop termloopctl access pair --name "Your name"
   ```

   Add `--scope readOnly` for someone who may only watch.

3. **Sign the agents in.** This prints a link to open in your own browser.

   ```sh
   docker compose exec termloop termloopctl agent login --agent claude
   docker compose exec termloop termloopctl agent login --agent codex
   docker compose exec termloop termloopctl agent status
   ```

4. **Connect GitHub.** Sign `gh` in, and let Git use that sign-in:

   ```sh
   docker compose exec termloop gh auth login --hostname github.com --git-protocol https
   docker compose exec termloop gh auth setup-git
   ```

   Then create the server's GitHub App on the dashboard's GitHub page.

5. **Add a project.** Keep repositories on the volume, under `/data/projects`:

   ```sh
   docker compose exec termloop git clone https://github.com/<owner>/<repo>.git /data/projects/<repo>
   docker compose exec termloop termloopctl project-create --name <name> --folder /data/projects/<repo>
   docker compose exec termloop termloopctl teams status --project <project id>
   ```

   `teams status` lists what is still missing and the command for each.

## Reaching it from other machines

**Behind your own TLS proxy.** Leave the default publish address and forward
`https://teams.example.com` to `http://127.0.0.1:8480`, including WebSocket
upgrades. Pass the `Origin` header on unchanged. Then allow the origin:

```sh
docker compose exec termloop termloopctl access browser --allow-origin https://teams.example.com
```

**With the bundled proxy.** It obtains and renews the certificate itself. The
name must resolve to this host, and ports 80 and 443 must be reachable. This
publishes on every address of the host.

```sh
echo 'TERMLOOP_HOSTNAME=teams.example.com' >> .env
docker compose -f compose.yaml -f compose.tls.yaml up -d --build --wait
docker compose exec termloop termloopctl access browser --allow-origin https://teams.example.com
```

To avoid repeating `-f`, set
`COMPOSE_FILE=compose.yaml:compose.tls.yaml` in `.env`.

For a quick look from your own machine, an SSH tunnel is enough:
`ssh -L 8480:127.0.0.1:8480 <server>`, then open `http://localhost:8480`.

## Upgrade

Back up first. Then update the checkout, and build and replace the containers:

```sh
git pull
docker compose build
docker compose up -d --wait
```

The daemon migrates its own state when it starts. To go back to an older
version, restore the backup you made with it. Running agents stop during the
upgrade.

## Backup and restore

Everything that lasts is in the `data` volume. Stop the daemon for a consistent
copy:

```sh
docker compose stop termloop
docker compose run --rm --no-deps -T --entrypoint tar termloop -C /data -czf - . > termloop-backup.tgz
docker compose start termloop
```

Treat that file as a secret. To restore, stop the daemon and unpack into an
empty volume:

```sh
docker compose run --rm --no-deps -T --entrypoint tar termloop -C /data -xzf - < termloop-backup.tgz
```

The `proxy-data` volume holds only TLS certificates, which can be issued again.

## Not available in the image

Agents with the `run` or `write` permission need a container engine to start a
separate container for each run, and this image has none. Mounting the host's
Docker socket would give this container control of the host, so do not do it;
use [the installation on a Linux host](#install-on-a-linux-host) for those agents.

Such steps wait with "container runtime unavailable". Read-only agents, the
dashboard, the GitHub App and published verdicts work without an engine.

## Security notes

- Only the proxy is published, and only on the host's loopback unless you change
  `TERMLOOP_BIND` or add `compose.tls.yaml`.
- The daemon and its agents run as uid 10001 without capabilities and cannot
  gain any. For a bind mount in place of the volume, make the directory
  writable by that uid.
- The volume holds the agent and GitHub sign-ins and the GitHub App's private
  key. The key is encrypted, but its encryption key is on the same volume, so
  whoever can read the volume can use them.
- Agents run as the same user as the daemon, so they can read the volume too.
  Give this server access only to repositories you trust.
- Anyone who can run `docker` on the host is an administrator of this server.

## If something is wrong

- `docker compose logs termloop` shows the daemon's log.
- **The dashboard answers 502 although `termloop` is healthy.** The proxy was
  restarted alone, so the daemon is still in its old network. Run
  `docker compose restart proxy`; Compose restarts both.
- **The dashboard loads but cannot connect or pair.** Its address is not an
  allowed origin; `docker compose exec termloop termloopctl access status` lists
  them.
- **"This daemon does not run TermLoop Teams."** It was started without
  `TERMLOOP_PRODUCT=teams`; see [Teams mode](#teams-mode).
- **It is not back after the host restarted.** Run `docker compose up -d`.
