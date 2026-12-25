//! Which commands are told of the proxy, where a run has one. It is then the
//! only way out, and only variables tell programs of it. The Project's own
//! tests read those as well: a library that makes connections then sends the
//! ones to its own test server to the proxy, and fails for no reason of the
//! code. So only a command that says it downloads has them.
//!
//! This is no rule of the network. That has no other way out for any command,
//! and one that names the proxy itself may use it as before.

use std::borrow::Cow;

use termloop_domain::RunNetwork;

use super::arguments::{OWN_PROXY_VARIABLES, PROXY_VARIABLES};
use super::{CommandUser, RunCommandOutput};

/// What programs say when they look for a host outside.
const FOUND_NO_HOST: &[&str] = &[
    "EAI_AGAIN",
    "ENOTFOUND",
    "Could not resolve",
    "Couldn't resolve",
    "Name or service not known",
    "Temporary failure in name resolution",
    "Temporary failure resolving",
    "UnknownHostException",
    "dns error",
    "failed to lookup address",
    "no such host",
];

const NO_PROXY_WAS_NAMED: &str = "[TermLoop: this command ran without the proxy's variables, so no host outside the container could be found. If it was meant to download something, run it again with downloads set to true. If it is a test that needs the real internet, it cannot pass here, whatever the code is.]";

/// `command` as the container's shell gets it. Only what the run itself set is
/// taken away: other variables of these names are the image's.
pub(super) fn as_sent(
    user: CommandUser,
    has_proxy: bool,
    network: RunNetwork,
    command: &str,
) -> Cow<'_, str> {
    if user != CommandUser::OwnWithoutProxy || !has_proxy {
        return Cow::Borrowed(command);
    }
    let own = OWN_PROXY_VARIABLES
        .iter()
        .filter(|_| network == RunNetwork::Internet)
        .map(|(name, _)| *name);
    let names = PROXY_VARIABLES.into_iter().chain(own).collect::<Vec<_>>();
    Cow::Owned(format!("unset {}\n{command}", names.join(" ")))
}

/// Adds why, when a command failed because it could not find a host.
pub(super) fn explained(user: CommandUser, has_proxy: bool, output: &mut RunCommandOutput) {
    if user == CommandUser::OwnWithoutProxy
        && has_proxy
        && output.exit_code != Some(0)
        && FOUND_NO_HOST
            .iter()
            .any(|words| output.output.contains(words))
    {
        output.output = format!("{}\n{NO_PROXY_WAS_NAMED}", output.output.trim_end());
    }
}
