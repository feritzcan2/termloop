//! What this server's runs have on the engine right now. Only read: nothing
//! is removed, and nothing without this server's label is ever listed.

use std::time::Duration;

use super::arguments::{LABEL_RUN, LABEL_SERVER};
use super::{ANSWER_MAX_BYTES, ContainerRuntime, split};

const LIST_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunPart {
    pub is_network: bool,
    pub name: String,
    /// `None` when the engine did not say.
    pub run_id: Option<String>,
}

impl ContainerRuntime {
    /// The containers and networks of this server's runs. `None` when the
    /// engine does not say. Blocking, for well under a minute.
    pub fn remaining_run_parts(&self) -> Option<Vec<RunPart>> {
        // Before the first container there is no identity, and so nothing.
        let Some(server_id) = self.saved_server_id().ok()? else {
            return Some(vec![]);
        };
        let containers = format!("{{{{.Names}}}}\t{{{{.Label \"{LABEL_RUN}\"}}}}");
        let containers = ["ps", "--all", "--no-trunc", "--format", &containers];
        let mut parts = self.labelled(&containers, &server_id, false)?;
        let networks = ["network", "ls", "--format", "{{.Name}}"];
        let networks = self.labelled(&networks, &server_id, true)?;
        if !networks.is_empty() {
            // Not every program can list a network with its label.
            let format = format!("{{{{.Name}}}}\t{{{{index .Labels \"{LABEL_RUN}\"}}}}");
            let mut arguments = vec!["network", "inspect", "--format", &format, "--"];
            arguments.extend(networks.iter().map(|network| network.name.as_str()));
            let named = self
                .call(&arguments, LIST_TIMEOUT)
                .filter(|answer| answer.success())
                .and_then(|answer| self.parts_in(&answer.stdout, true));
            // One of them went away meanwhile: which run each is of stays open.
            parts.extend(named.unwrap_or(networks));
        }
        Some(parts)
    }

    fn labelled(
        &self,
        command: &[&str],
        server_id: &str,
        is_network: bool,
    ) -> Option<Vec<RunPart>> {
        let server = format!("label={LABEL_SERVER}={server_id}");
        let run = format!("label={LABEL_RUN}");
        let filters = ["--filter", server.as_str(), "--filter", run.as_str()];
        let answer = self.call(&[command, &filters].concat(), LIST_TIMEOUT)?;
        // One that was cut off is no whole answer.
        if !answer.success() || answer.stdout.len() >= split(ANSWER_MAX_BYTES).0 {
            return None;
        }
        self.parts_in(&answer.stdout, is_network)
    }

    fn parts_in(&self, lines: &[u8], is_network: bool) -> Option<Vec<RunPart>> {
        Some(
            std::str::from_utf8(lines)
                .ok()?
                .lines()
                .map(|line| line.trim().split_once('\t').unwrap_or((line.trim(), "")))
                .filter(|(name, _)| self.is_own_name(name))
                .map(|(name, run_id)| RunPart {
                    is_network,
                    name: name.to_owned(),
                    run_id: Some(run_id.trim())
                        .filter(|id| !id.is_empty() && *id != "<no value>")
                        .map(str::to_owned),
                })
                .collect(),
        )
    }
}
