//! Making a Project's image without the engine's own builder, whose cache
//! grows with every setup and cannot be told from other people's. A container
//! of this server gets the parts and the commands of a plan, and what it then
//! holds becomes the image.
//!
//! Whatever runs in it is root there and nowhere else: it has no path, socket
//! or credential of the server, and reaches only the hosts it was given.

use std::sync::Arc;
use std::time::Duration;

use super::arguments::{
    HOME, LABEL_SERVER, OWN_PROXY_VARIABLES, PROXY_VARIABLES, container_user,
    installing_confinement, labels, mountable,
};
use super::images::{EnvironmentImage, ImageFailure, LABEL_ENVIRONMENT, printed};
use super::own_docker::OwnDocker;
use super::{
    ANSWER_MAX_BYTES, COPY_TIMEOUT, CREATE_TIMEOUT, ContainerAnswer, ContainerRuntime,
    RunCommandRefusal, RunContainer, RunContainerFailure, RunContainerRequest, lock,
};

const PULL_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const PART_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(20 * 60);
const COMMIT_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// A registry that does not answer once often does a moment later.
const PULL_ATTEMPTS: usize = 2;
const OUTPUT_MAX_BYTES: usize = 64 * 1_024;
pub(crate) const DEFAULT_PATH: &str =
    "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// Where a part's folders are on their way from one image to the other: the
/// builder's home, which does not become part of the image.
const PARTS_FOLDER: &str = "/termloop-parts";
const COPY_OUT: &str = r#"for folder; do mkdir -p "/termloop-parts/parts$folder" && cp -a "$folder/." "/termloop-parts/parts$folder/" || exit 1; done"#;
const COPY_IN: &str = r#"for folder; do mkdir -p "$folder" && cp -a "$HOME/parts$folder/." "$folder/" || exit 1; done; rm -rf "$HOME/parts""#;
/// Both of its output streams, in order.
const RUN: &str = r#"exec "$@" 2>&1"#;
/// Names the run's user and its home in the image's own list. Java asks that
/// list, not the environment, where the home is.
const NAME_USER: &str = r#"if grep -q "^[^:]*:[^:]*:$1:" /etc/passwd; then sed -i "s|^\([^:]*:[^:]*:$1:[^:]*:[^:]*\):[^:]*:|\1:$3:|" /etc/passwd; else echo "termloop:x:$1:$2:TermLoop:$3:/bin/sh" >> /etc/passwd; fi && { grep -q "^[^:]*:[^:]*:$2:" /etc/group || echo "termloop:x:$2:" >> /etc/group; }"#;
/// `.git` only points at a folder on the server. The one that takes its place
/// belongs to the server's user, not to the builder's root.
const TIDY_REPOSITORY: &str = r#"rm -rf /workspace/.git && printf '[safe]\n\tdirectory = /workspace\n' >> "$HOME/.gitconfig""#;

/// What an image is made of. The words of a recipe are this server's own; a
/// `script` is a setup agent's and runs only in the builder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ImagePlan {
    pub(crate) base: String,
    /// Folders of other images to copy, in order.
    pub(crate) copies: Vec<(String, String)>,
    /// Those of them it is made without when they cannot be had.
    pub(crate) optional: Vec<String>,
    /// Each an argument vector.
    pub(crate) commands: Vec<Vec<String>>,
    pub(crate) script: Option<String>,
    pub(crate) environment: Vec<(String, String)>,
    /// Where programs are, before the usual folders.
    pub(crate) paths: Vec<String>,
}

impl ImagePlan {
    fn path(&self) -> String {
        let mut paths = self.paths.clone();
        paths.push(DEFAULT_PATH.into());
        paths.join(":")
    }

    /// All of it as text a person can read, which also names the image.
    pub(crate) fn text(&self) -> String {
        let mut text = format!("FROM {}\n", self.base);
        for (image, folder) in &self.copies {
            text.push_str(&format!("COPY --from={image} {folder}/ {folder}/\n"));
        }
        for command in &self.commands {
            let words = serde_json::to_string(command).expect("strings serialize");
            text.push_str(&format!("RUN {words}\n"));
        }
        if let Some(script) = &self.script {
            let script = serde_json::to_string(script).expect("a string serializes");
            text.push_str(&format!("SCRIPT {script}\n"));
        }
        for change in self.changes() {
            text.push_str(&format!("{change}\n"));
        }
        text
    }

    fn changes(&self) -> Vec<String> {
        self.environment
            .iter()
            .map(|(name, value)| format!("ENV {name}=\"{value}\""))
            .chain([format!("ENV PATH=\"{}\"", self.path())])
            .collect()
    }

    /// The same for the shells of the builder, which has the variables only
    /// once it is an image.
    fn profile(&self) -> String {
        self.environment
            .iter()
            .map(|(name, value)| format!("export {name}=\"{value}\"\n"))
            .chain([format!("export PATH=\"{}\"\n", self.path())])
            .collect()
    }

    /// Every image it needs, each once.
    pub(crate) fn images(&self) -> Vec<&str> {
        let mut images = vec![self.base.as_str()];
        for (image, _) in &self.copies {
            if !images.contains(&image.as_str()) {
                images.push(image);
            }
        }
        images
    }

    /// Whether making it needs the network, beside the images themselves.
    pub(crate) fn fetches(&self) -> bool {
        !self.commands.is_empty() || self.script.is_some()
    }
}

impl ContainerRuntime {
    /// The user of every run of this server, whose name and home its images
    /// know.
    pub(crate) fn image_user(&self) -> String {
        let owner = self
            .identity_path
            .parent()
            .and_then(termloop_platform::path_owner);
        container_user(owner, self.is_rootless())
    }

    /// Makes the image unless it is there. `request` says what the builder may
    /// use and which hosts it reaches. Blocking.
    pub(crate) fn make_environment_image(
        self: &Arc<Self>,
        hash: &str,
        plan: &ImagePlan,
        request: &RunContainerRequest,
    ) -> Result<(), ImageFailure> {
        match self
            .environment_image(hash)
            .ok_or(ImageFailure::RuntimeUnavailable)?
        {
            EnvironmentImage::Ready => return Ok(()),
            EnvironmentImage::Foreign => {
                return Err(ImageFailure::Failed(
                    "An image of this name is not this server's own.".into(),
                ));
            }
            EnvironmentImage::Absent => {}
        }
        let builder = self.open_builder(plan, request)?;
        let made = plan
            .script
            .as_deref()
            .map_or(Ok(()), |script| builder.runs_script(script))
            .and_then(|()| self.keep_as_image(&builder, hash, plan));
        let over_budget = builder.is_over_disk_budget();
        builder.remove();
        if over_budget {
            return Err(ImageFailure::TooLarge);
        }
        made
    }

    /// A container with everything of the plan but its script, whose commands
    /// run as its root. Blocking.
    pub(crate) fn open_builder(
        self: &Arc<Self>,
        plan: &ImagePlan,
        request: &RunContainerRequest,
    ) -> Result<Arc<RunContainer>, ImageFailure> {
        let plan = &self.with_what_can_be_had(plan)?;
        let mut request = request.clone();
        request.makes_image = true;
        request.environment.image = plan.base.clone();
        let builder = self.create(&request).map_err(|failure| match failure {
            RunContainerFailure::RuntimeUnavailable => ImageFailure::RuntimeUnavailable,
            RunContainerFailure::DiskLimit => ImageFailure::TooLarge,
            _ => ImageFailure::Failed("The container it is made in could not be started.".into()),
        })?;
        let filled = self.fill(&builder, plan, &request);
        if let Err(failure) = filled {
            builder.remove();
            return Err(failure);
        }
        if request.docker == OwnDocker::Started {
            builder.start_docker();
        }
        Ok(builder)
    }

    fn fill(
        &self,
        builder: &RunContainer,
        plan: &ImagePlan,
        request: &RunContainerRequest,
    ) -> Result<(), ImageFailure> {
        let server_id = self
            .swept_server_id()
            .ok_or(ImageFailure::RuntimeUnavailable)?;
        for image in plan.images() {
            let folders = plan
                .copies
                .iter()
                .filter(|(from, _)| from == image)
                .map(|(_, folder)| folder.clone())
                .collect::<Vec<_>>();
            if folders.is_empty() {
                continue;
            }
            self.worked(
                &part_arguments(&server_id, &builder.name, image, &folders, request),
                PART_TIMEOUT,
            )?;
            self.worked(&inside(&builder.name, COPY_IN, &folders), PART_TIMEOUT)?;
        }
        for command in &plan.commands {
            self.worked(&inside(&builder.name, RUN, command), COMMAND_TIMEOUT)?;
        }
        self.worked(
            &inside(
                &builder.name,
                r#"printf %s "$1" > "$HOME/.profile""#,
                &[plan.profile()],
            ),
            CREATE_TIMEOUT,
        )
    }

    fn keep_as_image(
        &self,
        builder: &RunContainer,
        hash: &str,
        plan: &ImagePlan,
    ) -> Result<(), ImageFailure> {
        let unavailable = ImageFailure::RuntimeUnavailable;
        let server_id = self.swept_server_id().ok_or(unavailable.clone())?;
        let name = self.environment_image_name(hash).ok_or(unavailable)?;
        let user = self.image_user();
        let (user, group) = user.split_once(':').unwrap_or((&user, &user));
        self.worked(
            &inside(
                &builder.name,
                NAME_USER,
                &[user.into(), group.into(), HOME.into()],
            ),
            CREATE_TIMEOUT,
        )?;
        // The last look at what it holds; from here on none is possible.
        builder
            .keep_disk_budget()
            .map_err(|refusal| match refusal {
                RunCommandRefusal::DiskLimit => ImageFailure::TooLarge,
                _ => ImageFailure::RuntimeUnavailable,
            })?;
        lock(&builder.state).becomes_an_image = true;
        self.worked(
            &commit_arguments(&server_id, &builder.name, &name, hash, plan),
            COMMIT_TIMEOUT,
        )?;
        if self.environment_image(hash) == Some(EnvironmentImage::Ready) {
            Ok(())
        } else {
            Err(ImageFailure::Failed(
                "The engine does not have the image it just made.".into(),
            ))
        }
    }

    /// Pulls what the plan is made of, and leaves out what is optional and
    /// does not come.
    fn with_what_can_be_had(&self, plan: &ImagePlan) -> Result<ImagePlan, ImageFailure> {
        let mut had = plan.clone();
        for image in plan.images() {
            match self.have_image(image) {
                Err(ImageFailure::Download(_) | ImageFailure::Failed(_))
                    if plan.optional.iter().any(|optional| optional == image)
                        && !self.limits.cancelled.is_cancelled() =>
                {
                    had.copies.retain(|(from, _)| from != image);
                }
                ended => ended?,
            }
        }
        Ok(had)
    }

    /// Downloads one of the closed list's images when it is not there.
    pub(super) fn have_image(&self, image: &str) -> Result<(), ImageFailure> {
        if self
            .has_image(image)
            .map_err(|_| ImageFailure::RuntimeUnavailable)?
        {
            return Ok(());
        }
        let arguments = ["pull", "--quiet", "--", image].map(str::to_owned);
        let mut ended = Err(ImageFailure::RuntimeUnavailable);
        for _ in 0..PULL_ATTEMPTS {
            ended = self.worked(&arguments, PULL_TIMEOUT);
            if ended.is_ok() || self.limits.cancelled.is_cancelled() {
                break;
            }
        }
        ended.map_err(|failure| match failure {
            // One it does not have is no matter of trying later.
            ImageFailure::Failed(text) if !is_unknown_image(&text) => ImageFailure::Download(text),
            failure => failure,
        })
    }

    fn worked(&self, arguments: &[String], timeout: Duration) -> Result<(), ImageFailure> {
        let answer = self
            .cli
            .call(arguments, timeout, OUTPUT_MAX_BYTES.max(ANSWER_MAX_BYTES))
            .ok_or(ImageFailure::RuntimeUnavailable)?;
        if answer.success() {
            return Ok(());
        }
        Err(failed(&answer))
    }

    /// Copies the tracked branch into a builder, which mounts nothing of the
    /// server.
    pub(super) fn copy_into_builder(
        &self,
        name: &str,
        request: &RunContainerRequest,
    ) -> Option<()> {
        if request.source.as_os_str().is_empty() {
            return Some(());
        }
        let copy = |from: String, to: &str| {
            let to = format!("{name}:{to}");
            ["cp", "--quiet", "--", &from, &to].map(str::to_owned)
        };
        let did = |arguments: &[String]| {
            self.cli
                .call(arguments, COPY_TIMEOUT, ANSWER_MAX_BYTES)
                .is_some_and(|answer| answer.success())
        };
        let source = format!("{}/.", mountable(&request.source)?);
        if !did(&copy(source, "/workspace/")) || !did(&inside(name, TIDY_REPOSITORY, &[])) {
            return None;
        }
        if let Some(git) = request.git.as_deref().and_then(mountable)
            && !did(&copy(git.to_owned(), "/workspace/.git"))
        {
            did(&inside(name, "rm -rf /workspace/.git", &[]));
        }
        Some(())
    }
}

fn is_unknown_image(text: &str) -> bool {
    ["manifest unknown", "not found", "no matching manifest"]
        .iter()
        .any(|said| text.contains(said))
}

/// What the engine said, in one bounded line.
pub(super) fn engine_words(failure: &ImageFailure) -> String {
    let said = match failure {
        ImageFailure::Failed(said) | ImageFailure::Download(said) => said,
        ImageFailure::NoSpace => "the engine's disk is full",
        _ => "the engine did not answer",
    };
    crate::runtime::playbook_fixer::submission::one_line(said, 400)
}

/// Why a step of the making did not work.
fn failed(answer: &ContainerAnswer) -> ImageFailure {
    let text = printed(answer);
    if text.contains("no space left on device") {
        ImageFailure::NoSpace
    } else {
        ImageFailure::Failed(text)
    }
}

impl RunContainer {
    /// Runs an agent's script as the builder's root, for as long as it has.
    fn runs_script(&self, script: &str) -> Result<(), ImageFailure> {
        let (code, output, _) = self
            .execute(
                script,
                self.command_timeout(),
                super::RUN_SETUP_OUTPUT_MAX_BYTES - 1_024,
            )
            .map_err(|refusal| match refusal {
                RunCommandRefusal::DiskLimit => ImageFailure::TooLarge,
                _ => ImageFailure::RuntimeUnavailable,
            })?;
        match code {
            Some(0) => Ok(()),
            _ if output.contains("No space left on device") => Err(ImageFailure::NoSpace),
            Some(_) => Err(ImageFailure::Failed(output)),
            None => Err(ImageFailure::Failed(format!(
                "{output}\nThe script did not end in time."
            ))),
        }
    }
}

fn inside(name: &str, script: &str, words: &[String]) -> Vec<String> {
    let mut arguments = ["exec", "--", name, "sh", "-c", script, "termloop"]
        .map(str::to_owned)
        .to_vec();
    arguments.extend_from_slice(words);
    arguments
}

/// The short container that hands folders of `image` to the builder.
pub(super) fn part_arguments(
    server_id: &str,
    builder: &str,
    image: &str,
    folders: &[String],
    request: &RunContainerRequest,
) -> Vec<String> {
    let mut arguments = ["run", "--rm", "--pull=never", "--name"]
        .map(str::to_owned)
        .to_vec();
    arguments.push(super::arguments::prepare_name(builder));
    arguments.extend(labels(server_id, request));
    arguments.extend(["--network", "none", "--user", "0:0"].map(str::to_owned));
    arguments.extend(installing_confinement(request));
    arguments.extend([
        "--volume".into(),
        format!("{builder}-home:{PARTS_FOLDER}:rw,nocopy"),
        "--no-healthcheck".into(),
        "--entrypoint".into(),
        "sh".into(),
        "--".into(),
        image.into(),
        "-c".into(),
        COPY_OUT.into(),
        "termloop".into(),
    ]);
    arguments.extend_from_slice(folders);
    arguments
}

/// The one command line that makes an image. The builder's proxy is no part
/// of it.
pub(super) fn commit_arguments(
    server_id: &str,
    builder: &str,
    name: &str,
    hash: &str,
    plan: &ImagePlan,
) -> Vec<String> {
    let mut arguments = vec!["commit".to_owned()];
    let labels = [
        format!("LABEL {LABEL_SERVER}={server_id}"),
        format!("LABEL {LABEL_ENVIRONMENT}={hash}"),
    ];
    let proxies = PROXY_VARIABLES
        .into_iter()
        .chain(OWN_PROXY_VARIABLES.map(|(variable, _)| variable))
        .map(|variable| format!("ENV {variable}=\"\""));
    for change in labels.into_iter().chain(proxies).chain(plan.changes()) {
        arguments.extend(["--change".into(), change]);
    }
    arguments.extend(["--".into(), builder.into(), name.into()]);
    arguments
}
