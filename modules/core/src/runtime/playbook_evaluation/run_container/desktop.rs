//! Docker Desktop as a program: its version, its stop and start, and what
//! else runs on it.

use std::time::Duration;

use super::arguments::LABEL_SERVER;
use super::{ANSWER_MAX_BYTES, ContainerAnswer, ContainerRuntime, split};

const ASK_TIMEOUT: Duration = Duration::from_secs(10);
const STOP_TIMEOUT: Duration = Duration::from_secs(120);
const START_TIMEOUT: Duration = Duration::from_secs(180);
/// The first one with the `docker desktop` commands.
const FIRST_VERSION: (u32, u32) = (4, 37);
/// As the contract bounds a name.
const NAME_MAX_CHARS: usize = 256;

/// Of a line like `Docker Desktop 4.37.1 (178610)`.
fn version_in(platform: &str) -> Option<(u32, u32)> {
    let version = platform.trim().strip_prefix("Docker Desktop ")?;
    let mut parts = version.split(['.', ' ']);
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

/// Blocking, all of it.
impl ContainerRuntime {
    /// Whether it can be stopped and started with a command.
    pub(crate) fn desktop_has_commands(&self) -> bool {
        let version = ["version", "--format", "{{.Server.Platform.Name}}"];
        let version = self
            .call(&version, ASK_TIMEOUT)
            .filter(ContainerAnswer::success)
            .and_then(|answer| version_in(&String::from_utf8(answer.stdout).ok()?));
        version.is_some_and(|version| version >= FIRST_VERSION)
            && self.desktop_did("status", ASK_TIMEOUT)
    }

    pub(crate) fn stop_desktop(&self) -> bool {
        self.desktop_did("stop", STOP_TIMEOUT)
    }

    pub(crate) fn start_desktop(&self) -> bool {
        self.desktop_did("start", START_TIMEOUT)
    }

    fn desktop_did(&self, what: &str, timeout: Duration) -> bool {
        self.call(&["desktop", what], timeout)
            .is_some_and(|answer| answer.success())
    }

    /// The names of all running containers this server did not start, sorted.
    /// `None` when the engine does not say.
    pub(crate) fn other_running_containers(&self) -> Option<Vec<String>> {
        let own = self.saved_server_id().ok()?;
        let format = format!("{{{{.Names}}}}\t{{{{.Label \"{LABEL_SERVER}\"}}}}");
        let answer = self.call(&["ps", "--no-trunc", "--format", &format], ASK_TIMEOUT)?;
        // One that was cut off is no whole answer.
        if !answer.success() || answer.stdout.len() >= split(ANSWER_MAX_BYTES).0 {
            return None;
        }
        let mut names = String::from_utf8(answer.stdout)
            .ok()?
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| line.split_once('\t').unwrap_or((line, "")))
            .filter(|(_, server)| own.as_deref() != Some(server.trim()))
            .map(|(name, _)| name.trim().chars().take(NAME_MAX_CHARS).collect())
            .collect::<Vec<String>>();
        names.sort();
        names.dedup();
        Some(names)
    }
}

#[cfg(test)]
mod tests {
    use super::version_in;

    #[test]
    fn the_version_is_read_from_the_platforms_name() {
        assert_eq!(
            version_in("Docker Desktop 4.37.1 (178610)\n"),
            Some((4, 37))
        );
        assert_eq!(version_in("Docker Desktop 5.0"), Some((5, 0)));
        for other in ["", "Docker Engine - Community", "Docker Desktop next"] {
            assert_eq!(version_in(other), None);
        }
    }
}
