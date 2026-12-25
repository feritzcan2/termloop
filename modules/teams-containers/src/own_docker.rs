//! A job's own Docker: an engine in a container beside it, empty at the start
//! and gone at the end. The server's engine is never handed to a job.
//!
//! The engine runs without root. Its container gets the two rights that
//! make a user namespace with more than one user, and the tunnel device for
//! that namespace's network; everything it starts has rights inside that
//! namespace only. It shares the network of the job, on which nothing but the
//! run's proxy exists, and has no right to change it.
//!
//! The job itself gets nothing wider: three folders it can only read (the
//! engine's socket and data, and the programs) and a few variables.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use termloop_domain::{RunNetwork, RunWorkspaceStorage};
use termloop_invocation::OwnDockerContext;

use super::arguments::{
    CONTAINER_LIFETIME_GRACE, HOME, PROXY_VARIABLES, RUN_WAITS_MAX, labels, run_user,
};
use super::image_build::engine_words;
use super::proxy::{NO_PROXY, PROXY_URL, engine_error};
use super::{
    ANSWER_MAX_BYTES, CREATE_TIMEOUT, ContainerAnswer, ContainerProgram, ContainerRuntime,
    INSPECT_TIMEOUT, RunContainer, RunContainerFailure, RunContainerRequest, lock,
};

mod shares;

use shares::{Lean, Share};

/// Docker's own image of its engine for a user without root, with its command
/// line, Compose, and Buildx. Only a setup or an admin downloads it.
pub const OWN_DOCKER_IMAGE: &str = "docker:29-dind-rootless";
const NAME_SUFFIX: &str = "-docker";
/// Where the job finds all of it. The engine sees its two at the same place.
const FOLDER: &str = "/termloop-docker";
pub(super) const DATA_FOLDER: &str = "/termloop-docker/data";
const SOCKET_FOLDER: &str = "/termloop-docker/run";
const SOCKET: &str = "unix:///termloop-docker/run/docker.sock";
const READY_TIMEOUT: Duration = Duration::from_secs(40);
const READY_PAUSE: Duration = Duration::from_millis(200);
const PIDS_MAX: &str = "4096";
/// Containers people give a name to in one repository.
const NAMES_MAX: usize = 100;

/// Starts the engine as the job's user, `$1:$2`, for at most `$3` seconds: a
/// folder of the workspace that a container mounts then has the job's owner.
/// Its first lines need no capability, as root owns those files. Addresses of
/// its networks keep clear of the run's own.
const START: &str = r#"set -e
first=100000
for id in "$1" "$2"; do if [ "$id" -ge 100000 ] && [ "$id" -lt 165536 ]; then first=300000; fi; done
sed -i "/^[^:]*:[^:]*:$1:/d" /etc/passwd
echo "agent:x:$1:$2::/tmp/agent:/bin/sh" >> /etc/passwd
for list in /etc/subuid /etc/subgid; do echo "agent:$first:65536" > "$list"; done
mkdir -m 777 /tmp/agent /tmp/agent/run
export XDG_RUNTIME_DIR=/tmp/agent/run NETWORKS=10.212
case "$(ip -o -4 address)" in *" 10.212."*) NETWORKS=10.222;; esac
exec timeout -s TERM "$3" su agent -s /bin/sh -c 'exec docker-init -- rootlesskit --net=slirp4netns --mtu=1500 --port-driver=builtin --copy-up=/etc --copy-up=/run --state-dir=/tmp/agent/kit dockerd --log-level=warn --host=unix:///termloop-docker/run/docker.sock --data-root=/termloop-docker/data/engine --exec-root=/tmp/agent/exec --pidfile=/tmp/agent/pid --bip="$NETWORKS.0.1/24" --default-address-pool="base=$NETWORKS.128.0/17,size=24" --host-gateway-ip=10.0.2.2'"#;
/// The names containers of the repository's compose files call each other by.
/// It reads what others wrote, so what it prints is checked.
const NAMES: &str = r#"find /workspace -maxdepth 4 -name node_modules -prune -o -type f \( -name 'compose*.y*ml' -o -name 'docker-compose*.y*ml' \) -print 2>/dev/null | head -n 20 | while read -r file; do awk '
/^services:/ { inside = 1; depth = 0; next }
/^[^ \t#]/ { inside = 0 }
inside && match($0, /^ +/) {
  if (!depth) depth = RLENGTH
  name = $1
  if (RLENGTH == depth && sub(/:$/, "", name)) print name
  if ($1 == "container_name:" || $1 == "hostname:") print $2
}' "$file" 2>/dev/null; done; exit 0"#;
/// Gives the job's user the command line's configuration and its programs,
/// after those of its own image.
const CONFIGURE: &str = r#"mkdir -p "$HOME/.docker" && printf '%s' "$1" > "$HOME/.docker/config.json" && printf '%s\n' 'PATH="$PATH:/termloop-docker/tools/bin"' 'export PATH' >> "$HOME/.profile""#;

const KILLED_INSIDE: &str = "[TermLoop: something in this job's own Docker was killed, because this job and its Docker reached the memory they share. Look which container is gone. Start fewer or smaller containers, or say that this could not be done here.]";
const GONE: &str = "[TermLoop: this job's own Docker ended and does not come back. Containers cannot be used any more in this run. Say so in your result where it matters.]";
const GONE_FOR_MEMORY: &str = "[TermLoop: this job's own Docker ran out of the memory it shares with this job, and ended. It does not come back: containers cannot be used any more in this run. Say so in your result where it matters.]";

/// Whether a run gets one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OwnDocker {
    #[default]
    Off,
    /// The Project's are on, but this run is about a change from outside.
    ForMembersOnly,
    /// It is on and could not be given.
    Unavailable,
    /// All is there for one that starts later, when it is asked for.
    Prepared,
    Started,
}

impl OwnDocker {
    pub fn has_place(self) -> bool {
        matches!(self, Self::Prepared | Self::Started)
    }
}

pub(super) fn docker_name(name: &str) -> String {
    format!("{name}{NAME_SUFFIX}")
}

/// The run's container this one is the Docker of.
pub(super) fn job_of(container: &str) -> Option<&str> {
    container.strip_suffix(NAME_SUFFIX)
}

/// Its volumes, each with its folder. Both go with the run.
pub(super) fn docker_volumes(name: &str) -> [(String, &'static str); 2] {
    [
        (format!("{name}-docker-data"), DATA_FOLDER),
        (format!("{name}-docker-run"), SOCKET_FOLDER),
    ]
}

/// Adds to the arguments that create the job's container what it needs to use
/// one, all of it read-only.
pub(super) fn mount_in(name: &str, arguments: &mut Vec<String>) {
    let mut added = Vec::new();
    for (volume, folder) in docker_volumes(name) {
        added.extend(["--volume".into(), format!("{volume}:{folder}:ro,nocopy")]);
    }
    added.extend([
        "--mount".into(),
        format!(
            "type=image,source={OWN_DOCKER_IMAGE},image-subpath=usr/local,target={FOLDER}/tools"
        ),
    ]);
    for variable in [
        format!("DOCKER_HOST={SOCKET}"),
        // It shares the network, so a published port is here and not at a
        // gateway, and everything goes with the run without a helper.
        "TESTCONTAINERS_HOST_OVERRIDE=localhost".into(),
        "TESTCONTAINERS_RYUK_DISABLED=true".into(),
    ] {
        added.extend(["--env".into(), variable]);
    }
    let options = arguments
        .iter()
        .position(|argument| argument == "--")
        .unwrap_or(arguments.len());
    arguments.splice(options..options, added);
}

/// The one command line that starts the engine. These are all the rights it
/// has beyond those of a job.
pub(super) fn docker_arguments(
    server_id: &str,
    name: &str,
    request: &RunContainerRequest,
    user: &str,
    memory_mb: u32,
) -> Vec<String> {
    let environment = &request.environment;
    let memory = format!("{memory_mb}m");
    let lifetime = Duration::from_secs(environment.total_seconds.into())
        + CONTAINER_LIFETIME_GRACE
        + RUN_WAITS_MAX;
    let (user, group) = user.split_once(':').unwrap_or((user, user));
    // Kept when it ends, so that it can still be asked why.
    let mut arguments = ["run", "--detach", "--pull=never", "--name"]
        .map(str::to_owned)
        .to_vec();
    arguments.push(docker_name(name));
    arguments.extend(labels(server_id, request));
    arguments.extend(
        [
            "--network",
            &format!("container:{name}"),
            "--user",
            "0:0",
            "--cap-drop=ALL",
            // Of the program that maps the users of a namespace.
            "--cap-add=SETUID",
            "--cap-add=SETGID",
            // The usual lists refuse a user what makes namespaces and mounts.
            "--security-opt=seccomp=unconfined",
            "--security-opt=apparmor=unconfined",
            // Without it no container inside gets a /proc of its own.
            "--security-opt=systempaths=unconfined",
            "--device=/dev/net/tun",
            "--pids-limit",
            PIDS_MAX,
            "--memory",
            &memory,
            "--memory-swap",
            &memory,
            "--cpus",
            &environment.cpus.to_string(),
            "--oom-score-adj=500",
            "--tmpfs",
            "/tmp:rw,exec,nosuid,nodev,size=256m,mode=1777",
            // The image asks for volumes here, which nothing would remove.
            "--tmpfs",
            "/var/lib/docker:ro,size=4k",
            "--tmpfs",
            "/home/rootless/.local/share/docker:ro,size=4k",
        ]
        .map(str::to_owned),
    );
    let shared = [
        (format!("{name}-workspace"), "/workspace"),
        (format!("{name}-home"), HOME),
    ];
    for (volume, folder) in shared.into_iter().chain(docker_volumes(name)) {
        arguments.extend(["--volume".into(), format!("{volume}:{folder}:rw,nocopy")]);
    }
    for variable in PROXY_VARIABLES {
        let value = match variable.to_ascii_uppercase().as_str() {
            "HTTP_PROXY" | "HTTPS_PROXY" => PROXY_URL,
            "NO_PROXY" => NO_PROXY,
            _ => "",
        };
        arguments.extend(["--env".into(), format!("{variable}={value}")]);
    }
    arguments.extend(
        [
            "--no-healthcheck",
            "--entrypoint",
            "sh",
            "--",
            OWN_DOCKER_IMAGE,
            "-c",
            START,
            "termloop",
            user,
            group,
            &lifetime.as_secs().to_string(),
        ]
        .map(str::to_owned),
    );
    arguments
}

/// What the command line reads: where its plugins are, and the proxy that
/// containers and builds are given. A name in `names` is never asked of it.
fn configuration(names: &[String]) -> String {
    let direct = ["host.docker.internal", ".internal"]
        .into_iter()
        .chain(names.iter().map(String::as_str));
    let direct = [NO_PROXY]
        .into_iter()
        .chain(direct)
        .collect::<Vec<_>>()
        .join(",");
    json!({
        "cliPluginsExtraDirs": [format!("{FOLDER}/tools/libexec/docker/cli-plugins")],
        "proxies": { "default": {
            "httpProxy": PROXY_URL, "httpsProxy": PROXY_URL, "noProxy": direct,
        }},
    })
    .to_string()
}

/// Those of the printed lines that are plain names, each once.
fn names_in(printed: &[u8]) -> Vec<String> {
    let mut names = Vec::new();
    for line in String::from_utf8_lossy(printed).lines() {
        let name = line.trim().trim_matches(['"', '\'']);
        let is_plain = (1..=63).contains(&name.len())
            && name.starts_with(|first: char| first.is_ascii_alphanumeric())
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte));
        if is_plain && !names.iter().any(|known| known == name) {
            names.push(name.to_owned());
        }
        if names.len() == NAMES_MAX {
            break;
        }
    }
    names
}

/// The one of a run that has a place for it.
pub(super) struct Beside {
    pub(super) name: String,
    server_id: String,
    user: String,
    request: RunContainerRequest,
    state: std::sync::Mutex<BesideState>,
    /// Held while the limits of the two change.
    sharing: std::sync::Mutex<()>,
}

#[derive(Default)]
struct BesideState {
    /// `None` before it started and after its end.
    share: Option<Share>,
    has_failed: bool,
    kills: u64,
    /// What the agent has not been told yet.
    news: Option<&'static str>,
}

impl ContainerRuntime {
    /// What a run gets of what it asks for. Its files have to be in volumes
    /// then: a folder in memory has no second container.
    pub(super) fn plan_docker(
        &self,
        request: &mut RunContainerRequest,
        rootless: bool,
    ) -> Result<(), RunContainerFailure> {
        if !request.docker.has_place() {
            return Ok(());
        }
        let missing = if self.program != ContainerProgram::Docker || rootless {
            Some("this container engine cannot hold one")
        } else if request.environment.network != RunNetwork::Internet {
            Some("the Project's network is not the internet through the proxy")
        } else if !self.has_image(OWN_DOCKER_IMAGE)? {
            Some("its image is not downloaded yet")
        } else {
            None
        };
        if let Some(missing) = missing {
            (self.warn)(&format!("a run got no Docker of its own: {missing}"));
            request.docker = OwnDocker::Unavailable;
        } else {
            request.environment.workspace_storage = Some(RunWorkspaceStorage::Disk);
        }
        Ok(())
    }

    /// Downloads the image when it is not there. Blocking. False when jobs
    /// have to do without one.
    pub fn ensure_docker_image(&self) -> bool {
        let ended = self.have_image(OWN_DOCKER_IMAGE);
        if let Err(failure) = &ended {
            let why = engine_words(failure);
            (self.warn)(&format!(
                "the image of the jobs' own Docker is missing: {why}"
            ));
        }
        ended.is_ok()
    }

    pub(super) fn beside(
        &self,
        server_id: &str,
        name: &str,
        request: &RunContainerRequest,
        rootless: bool,
    ) -> Option<Beside> {
        request.docker.has_place().then(|| Beside {
            name: docker_name(name),
            server_id: server_id.to_owned(),
            user: if request.makes_image {
                self.image_user()
            } else {
                run_user(request, rootless)
            },
            request: request.clone(),
            state: std::sync::Mutex::default(),
            sharing: std::sync::Mutex::default(),
        })
    }
}

impl RunContainer {
    /// Starts it, once. False when the job has to do without. Blocking.
    pub fn start_docker(self: &Arc<Self>) -> bool {
        let Some(beside) = &self.docker else {
            return false;
        };
        {
            let state = lock(&beside.state);
            if state.share.is_some() || state.has_failed {
                return state.share.is_some();
            }
        }
        let started = self.try_start_docker(beside);
        if started.is_none() {
            lock(&beside.state).has_failed = true;
            self.runtime.remove(&beside.name);
            self.limit_memory(&self.name, self.allowed_mb());
        }
        started.is_some()
    }

    fn try_start_docker(self: &Arc<Self>, beside: &Beside) -> Option<()> {
        let total_mb = self.allowed_mb();
        let used_mb = self.memory_of(&self.name).map_or(0, |now| now.used_mb);
        let docker_mb = shares::docker_share(total_mb, used_mb, 0, Lean::None);
        if !self.limit_memory(&self.name, total_mb - docker_mb) {
            (self.runtime.warn)("a run's memory could not be shared with a Docker of its own");
            return None;
        }
        let arguments = docker_arguments(
            &beside.server_id,
            &self.name,
            &beside.request,
            &beside.user,
            docker_mb,
        );
        let answer = self
            .runtime
            .cli
            .call(&arguments, CREATE_TIMEOUT, ANSWER_MAX_BYTES);
        if !answer.as_ref().is_some_and(ContainerAnswer::success) {
            let why = engine_error(answer.as_ref());
            (self.runtime.warn)(&format!("a run's own Docker could not be created: {why}"));
            return None;
        }
        let began = Instant::now();
        let ask = [
            // Its socket is that user's, and root there may do nothing.
            "exec",
            "--user",
            &beside.user,
            "--",
            &beside.name,
            "docker",
            "--host",
            SOCKET,
            "version",
        ];
        while !self
            .runtime
            .call(&ask, INSPECT_TIMEOUT)
            .is_some_and(|answer| answer.success())
        {
            if began.elapsed() > READY_TIMEOUT || self.is_closed() || !self.is_docker_up(beside) {
                let said = ["logs", "--tail", "5", "--", &beside.name];
                let said = self.runtime.call(&said, INSPECT_TIMEOUT);
                let why = engine_error(said.as_ref());
                (self.runtime.warn)(&format!("a run's own Docker did not start: {why}"));
                return None;
            }
            std::thread::sleep(READY_PAUSE);
        }
        let names = [
            "exec",
            "--user",
            &beside.user,
            "--",
            &beside.name,
            "sh",
            "-c",
            NAMES,
        ];
        let names = self
            .runtime
            .call(&names, INSPECT_TIMEOUT)
            .map(|answer| names_in(&answer.stdout))
            .unwrap_or_default();
        let configure = [
            "exec",
            "--",
            &self.name,
            "sh",
            "-c",
            CONFIGURE,
            "termloop",
            &configuration(&names),
        ];
        self.runtime
            .call(&configure, INSPECT_TIMEOUT)
            .filter(ContainerAnswer::success)?;
        lock(&beside.state).share = Some(Share::new(docker_mb));
        self.share_memory().ok()
    }

    fn is_docker_up(&self, beside: &Beside) -> bool {
        self.ended_docker(beside).is_none()
    }

    /// `None` while it runs, else whether it ended for want of memory.
    fn ended_docker(&self, beside: &Beside) -> Option<bool> {
        let format = "{{.State.Running}} {{.State.OOMKilled}}";
        let ask = ["inspect", "--type", "container", "--format", format, "--"];
        let answer = self
            .runtime
            .call(&[&ask[..], &[&beside.name]].concat(), INSPECT_TIMEOUT)?;
        match answer.stdout.trim_ascii() {
            b"false true" => Some(true),
            b"false false" => Some(false),
            // An engine that does not answer says nothing of this one.
            _ => None,
        }
    }

    /// Whether commands may use one now.
    pub(crate) fn has_docker(&self) -> bool {
        self.docker
            .as_ref()
            .is_some_and(|beside| lock(&beside.state).share.is_some())
    }

    pub(super) fn docker_context(&self) -> OwnDockerContext {
        match self.asked_docker {
            OwnDocker::Off => OwnDockerContext::Off,
            OwnDocker::ForMembersOnly => OwnDockerContext::ForMembersOnly,
            _ if self.has_docker() => OwnDockerContext::Running,
            _ => OwnDockerContext::Unavailable,
        }
    }

    /// Puts what happened to it before what a command printed.
    pub(super) fn with_docker_news(&self, output: String) -> String {
        let Some(beside) = &self.docker else {
            return output;
        };
        if self.has_docker() {
            self.look_at_docker(beside);
        }
        match lock(&beside.state).news.take() {
            Some(news) => format!("{news}\n{output}"),
            None => output,
        }
    }

    /// What it uses, and whether something in it was killed since the last
    /// look or all of it is gone.
    fn look_at_docker(&self, beside: &Beside) -> Option<u32> {
        let news = match self.memory_of(&beside.name) {
            Some(now) => {
                let mut state = lock(&beside.state);
                if now.kills <= state.kills {
                    return Some(now.used_mb);
                }
                state.kills = now.kills;
                if let Some(share) = &mut state.share {
                    share.lean = Lean::ToDocker;
                }
                state.news = Some(KILLED_INSIDE);
                KILLED_INSIDE
            }
            None if self.is_closed() => return None,
            None => {
                let news = if self.ended_docker(beside)? {
                    GONE_FOR_MEMORY
                } else {
                    GONE
                };
                let mut state = lock(&beside.state);
                state.share.take()?;
                state.news = Some(news);
                drop(state);
                self.limit_memory(&self.name, self.allowed_mb());
                news
            }
        };
        if news != GONE {
            self.note_kill_in_docker();
        }
        None
    }
}

#[cfg(test)]
mod tests;
