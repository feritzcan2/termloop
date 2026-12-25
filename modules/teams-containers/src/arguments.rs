//! The argument vectors that create a run's containers and volumes. Every
//! value is one argument; a new one must be decided here and in its test.

use std::path::Path;
use std::time::Duration;

use termloop_domain::{RunNetwork, RunWorkspaceStorage};

use super::cache::{CACHE_FOLDER, RunCacheMount};
use super::cache_layer::{CHANGES_FOLDER, PREPARE_LAYER};
use super::kept_tree::PREPARE_TREE_LAYER;
use super::packages::SEED_FOLDER;
use super::proxy::{NO_PROXY, PROXY_URL, network_name};
use super::public_only::{WayOut, holder_name};
use super::{ContainerProgram, RUN_PIDS_MAX, RunContainerRequest};

pub(super) const LABEL_SERVER: &str = "dev.termloop.server";
pub(super) const LABEL_RUN: &str = "dev.termloop.run";
/// Marks a dependency cache, with its Project.
pub(super) const LABEL_CACHE: &str = "dev.termloop.cache";
/// Whose files a dependency cache holds, all of them writable for that user.
pub(super) const LABEL_CACHE_USER: &str = "dev.termloop.cache-user";
pub(super) const LABEL_PROJECT: &str = "dev.termloop.project";
pub(super) const HOME: &str = "/home/termloop";
/// Used when the checkout's owner is root or unknown; never root.
pub(super) const FALLBACK_USER: u32 = 10_001;
/// How long a started container may exist beyond its run's total time before
/// it ends by itself, should the daemon no longer be there to remove it.
pub(super) const CONTAINER_LIFETIME_GRACE: Duration = Duration::from_secs(10 * 60);
/// How long the commands of one run may wait for memory together.
pub const RUN_WAITS_MAX: Duration = Duration::from_secs(60 * 60);

/// The container's first process. It outlives every command, a killed one
/// included, and ends the container by itself after `$1` seconds.
pub(super) const KEEPALIVE: &str =
    r#"end=$(($(date +%s) + $1)); while [ "$(date +%s)" -lt "$end" ]; do sleep 5 & wait; done"#;
/// Every spelling of a proxy variable. The container program may fill them
/// from its own configuration unless they are given.
pub(super) const PROXY_VARIABLES: [&str; 10] = [
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "FTP_PROXY",
    "ftp_proxy",
    "NO_PROXY",
    "no_proxy",
    "ALL_PROXY",
    "all_proxy",
];
/// The same for tools that do not read those, where a run with the internet
/// has it by a proxy.
pub(super) const OWN_PROXY_VARIABLES: [(&str, &str); 3] = [
    (
        "JAVA_TOOL_OPTIONS",
        "-Dhttp.proxyHost=termloop-proxy -Dhttp.proxyPort=3128 -Dhttps.proxyHost=termloop-proxy -Dhttps.proxyPort=3128",
    ),
    ("YARN_HTTP_PROXY", PROXY_URL),
    ("YARN_HTTPS_PROXY", PROXY_URL),
];
/// Makes fresh volumes writable for the run's user, as a folder in memory is.
/// Root of the container needs no capability for it: it owns them.
const PREPARE: &str = r#"chmod 1777 "$@""#;

/// The volumes a run keeps its files in, each with its folder in the
/// container. None when they are kept in memory.
pub(super) fn run_volumes(
    name: &str,
    request: &RunContainerRequest,
) -> Vec<(String, &'static str)> {
    match request.environment.effective_workspace_storage() {
        RunWorkspaceStorage::Memory => vec![],
        RunWorkspaceStorage::Disk => {
            let workspace = (format!("{name}-workspace"), "/workspace");
            let home = (format!("{name}-home"), HOME);
            match request.tree.filled() {
                Some(_) => vec![home],
                None => vec![workspace, home],
            }
        }
    }
}

/// The volumes a run may write, which are readied for its user before it
/// starts and measured while it lasts. A warm-up's cache outlives it, and so
/// does a tree that is built.
pub(super) fn writable_volumes(
    name: &str,
    request: &RunContainerRequest,
) -> Vec<(String, &'static str)> {
    let mut volumes = run_volumes(name, request);
    if let Some(volume) = request.cache.filled() {
        volumes.push((volume.to_owned(), CACHE_FOLDER));
    }
    if let Some(volume) = request.tree.filled() {
        volumes.push((volume.to_owned(), "/workspace"));
    }
    volumes
}

pub(super) fn prepare_name(name: &str) -> String {
    format!("{name}-prepare")
}

/// What marks everything a run has on the engine as this server's, so it is
/// found again after a restart.
pub(super) fn labels(server_id: &str, request: &RunContainerRequest) -> [String; 6] {
    [
        "--label".into(),
        format!("{LABEL_SERVER}={server_id}"),
        "--label".into(),
        format!("{LABEL_RUN}={}", request.run_id),
        "--label".into(),
        format!("{LABEL_PROJECT}={}", request.environment.project_id),
    ]
}

/// What every container that holds a run's image is denied and limited to.
fn confinement(request: &RunContainerRequest) -> Vec<String> {
    let memory = format!("{}m", request.environment.memory_mb);
    let mut arguments = vec![
        "--cap-drop=ALL".into(),
        "--security-opt=no-new-privileges".into(),
        "--pids-limit".into(),
        RUN_PIDS_MAX.to_string(),
        "--memory".into(),
        memory.clone(),
        "--memory-swap".into(),
        memory,
        "--cpus".into(),
        request.environment.cpus.to_string(),
        // When the engine itself has none left, a run goes before anything
        // else that people have there.
        "--oom-score-adj=500".into(),
        "--read-only".into(),
    ];
    if request.is_background() {
        // Runs go before it: it is the first to be killed, and gets little of
        // a processor that somebody else wants.
        arguments.retain(|argument| argument != "--oom-score-adj=500");
        arguments.extend(["--oom-score-adj=1000".into(), "--cpu-shares=64".into()]);
    }
    arguments
}

/// The same for a container in which programs are installed: its own files can
/// be written, and root in it may do what a package manager does. Each of
/// these is needed by `apt-get`: files get owners (CHOWN) and modes (FOWNER),
/// folders of other users are written (DAC_OVERRIDE), and it downloads as a
/// user of its own (SETGID, SETUID). A user who is not root gets none of them.
pub(super) fn installing_confinement(request: &RunContainerRequest) -> Vec<String> {
    let mut arguments = confinement(request);
    arguments.retain(|argument| argument != "--read-only");
    for capability in ["CHOWN", "DAC_OVERRIDE", "FOWNER", "SETGID", "SETUID"] {
        arguments.push(format!("--cap-add={capability}"));
    }
    arguments
}

pub(super) fn volume_arguments(
    server_id: &str,
    volume: &str,
    request: &RunContainerRequest,
) -> Vec<String> {
    let mut arguments = vec!["volume".to_owned(), "create".into()];
    arguments.extend(labels(server_id, request));
    arguments.extend(["--".into(), volume.into()]);
    arguments
}

/// The short container that readies `volumes`. It has nothing else: no
/// network, no checkout, and a fixed command.
pub(super) fn prepare_arguments(
    server_id: &str,
    name: &str,
    request: &RunContainerRequest,
    volumes: &[(String, &'static str)],
    on_tree: bool,
) -> Vec<String> {
    let mut arguments = ["run", "--rm", "--pull=never", "--name", &prepare_name(name)]
        .map(str::to_owned)
        .to_vec();
    arguments.extend(labels(server_id, request));
    arguments.extend(["--network", "none", "--user", "0:0"].map(str::to_owned));
    arguments.extend(confinement(request));
    for (volume, folder) in volumes {
        arguments.extend(["--volume".into(), format!("{volume}:{folder}:rw,nocopy")]);
    }
    let mut script = if volumes.iter().any(|(_, folder)| *folder == CHANGES_FOLDER) {
        PREPARE_LAYER.to_owned()
    } else {
        PREPARE.to_owned()
    };
    if on_tree {
        script.push_str(PREPARE_TREE_LAYER);
    }
    arguments.extend(
        [
            "--no-healthcheck",
            "--entrypoint",
            "sh",
            "--",
            &request.environment.image,
            "-c",
            &script,
            "termloop",
        ]
        .map(str::to_owned),
    );
    arguments.extend(volumes.iter().map(|(_, folder)| (*folder).to_owned()));
    arguments
}

/// How long its containers may exist, should nobody be there to remove them.
pub(super) fn lifetime(request: &RunContainerRequest) -> Duration {
    Duration::from_secs(request.environment.total_seconds.into())
        + CONTAINER_LIFETIME_GRACE
        + RUN_WAITS_MAX
}

/// The one command line that creates a run's container. `None` when the
/// checkout's path cannot be written as a mount.
pub(super) fn create_arguments(
    program: ContainerProgram,
    server_id: &str,
    name: &str,
    request: &RunContainerRequest,
    way: WayOut<'_>,
    rootless: bool,
) -> Option<Vec<String>> {
    let environment = &request.environment;
    let mounted = if request.makes_image {
        vec![]
    } else {
        let source = mountable(&request.source)?;
        let mut mounted = vec![
            "--mount".to_owned(),
            format!("type=bind,source={source},target=/source,readonly"),
        ];
        if let Some(git) = request.git.as_deref().and_then(mountable) {
            mounted.extend([
                "--mount".into(),
                format!("type=bind,source={git},target=/termloop-git,readonly"),
            ]);
        }
        mounted
    };
    // Folders in memory count towards its limit, which bounds them together.
    // Each one's own bound keeps a full disk an error the command sees
    // instead of the end of its processes.
    let folder = |path: &str, parts: u32| {
        let copy_up = match program {
            ContainerProgram::Docker => "",
            ContainerProgram::Podman => ",notmpcopyup",
        };
        format!(
            "{path}:rw,exec,nosuid,nodev,size={}m,mode=1777{copy_up}",
            environment.memory_mb / parts
        )
    };
    let mut arguments = ["run", "--detach", "--rm", "--pull=never", "--name", name]
        .map(str::to_owned)
        .to_vec();
    arguments.extend(labels(server_id, request));
    arguments.extend([
        "--network".into(),
        match way {
            WayOut::Engine if environment.network == RunNetwork::Open => "bridge".into(),
            WayOut::Engine => "none".into(),
            WayOut::Proxy(_) => network_name(name),
            WayOut::Direct(_) => format!("container:{}", holder_name(name)),
        },
        "--user".into(),
        if request.makes_image {
            "0:0".into()
        } else {
            run_user(request, rootless)
        },
    ]);
    arguments.extend(if request.installs_programs() {
        installing_confinement(request)
    } else {
        confinement(request)
    });
    if run_volumes(name, request).is_empty() {
        for path in ["/workspace", HOME] {
            arguments.extend(["--tmpfs".into(), folder(path, 2)]);
        }
    }
    for (volume, path) in writable_volumes(name, request) {
        arguments.extend(["--volume".into(), format!("{volume}:{path}:rw,nocopy")]);
    }
    match &request.cache {
        RunCacheMount::None | RunCacheMount::Fill(_) => {}
        RunCacheMount::Refill { from, .. } => {
            arguments.extend(["--volume".into(), format!("{from}:{SEED_FOLDER}:ro,nocopy")])
        }
        RunCacheMount::Empty => arguments.extend([
            "--tmpfs".into(),
            format!("{CACHE_FOLDER}:ro,noexec,nosuid,nodev,size=4k,mode=755"),
        ]),
        RunCacheMount::ReadOnly(volume) => arguments.extend([
            "--volume".into(),
            format!("{volume}:{CACHE_FOLDER}:ro,nocopy"),
        ]),
    }
    arguments.extend(["--tmpfs".into(), folder("/tmp", 4)]);
    arguments.extend(mounted);
    arguments.extend([
        "--workdir".into(),
        "/workspace".into(),
        "--env".into(),
        format!("HOME={HOME}"),
        "--env".into(),
        "CI=1".into(),
    ]);
    let proxied = matches!(way, WayOut::Proxy(_));
    for variable in PROXY_VARIABLES {
        let value = match variable.to_ascii_uppercase().as_str() {
            "HTTP_PROXY" | "HTTPS_PROXY" if proxied => PROXY_URL,
            "NO_PROXY" if proxied => NO_PROXY,
            _ => "",
        };
        arguments.extend(["--env".into(), format!("{variable}={value}")]);
    }
    if proxied && environment.network == RunNetwork::Internet {
        for (variable, value) in OWN_PROXY_VARIABLES {
            arguments.extend(["--env".into(), format!("{variable}={value}")]);
        }
    }
    if proxied {
        // The engine still answers for names on the run's own network. Names
        // outside are the proxy's to resolve, so no query leaves the run.
        arguments.extend(["--dns".into(), "127.0.0.1".into()]);
    }
    if program == ContainerProgram::Podman {
        arguments.extend([
            // The mounted checkout keeps its owner for the user above.
            "--userns=keep-id".into(),
            // Without it the program adds unbounded writable folders.
            "--read-only-tmpfs=false".into(),
        ]);
    }
    arguments.extend([
        "--no-healthcheck".into(),
        "--entrypoint".into(),
        "sh".into(),
        "--".into(),
        environment.image.clone(),
        "-c".into(),
        KEEPALIVE.into(),
        "termloop".into(),
        lifetime(request).as_secs().to_string(),
    ]);
    Some(arguments)
}

/// `path` when it can be part of a mount, which is one comma-separated
/// record.
pub(super) fn mountable(path: &Path) -> Option<&str> {
    path.to_str().filter(|text| {
        path.is_absolute()
            && !text
                .chars()
                .any(|character| matches!(character, ',' | '"') || character.is_control())
    })
}

/// The user a run's commands run as.
pub(super) fn run_user(request: &RunContainerRequest, rootless: bool) -> String {
    container_user(termloop_platform::path_owner(&request.source), rootless)
}

/// Commands run as the checkout's owner, who can read it, and never as the
/// server's root. In a rootless engine that owner is called 0: every other
/// number is a user of the engine's own, who can read none of its files.
pub(super) fn container_user(owner: Option<(u32, u32)>, rootless: bool) -> String {
    match owner {
        _ if rootless => "0:0".into(),
        Some((user, group)) if user != 0 => {
            format!("{user}:{}", if group == 0 { user } else { group })
        }
        _ => format!("{FALLBACK_USER}:{FALLBACK_USER}"),
    }
}
