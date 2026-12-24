//! What the daemon's product decides here: which control methods it answers
//! and what it runs. Read once at start; nothing changes it afterwards.

use termloop_core::{CoreRuntime, DAEMON_PRODUCT_VARIABLE, DaemonProduct};

mod methods;

pub(super) fn from_environment() -> Result<DaemonProduct, String> {
    let value = std::env::var_os(DAEMON_PRODUCT_VARIABLE);
    DaemonProduct::from_setting(
        value
            .as_deref()
            .map(|value| value.to_string_lossy())
            .as_deref(),
    )
}

pub(super) fn answers(product: DaemonProduct, method: &str) -> bool {
    product.is_teams() || !methods::TEAMS_METHODS.contains(&method)
}

/// What `system.capabilities` lists.
pub(super) fn answered_methods(product: DaemonProduct) -> Vec<&'static str> {
    termloop_contract::current::METHODS
        .iter()
        .copied()
        .filter(|method| answers(product, method))
        .collect()
}

/// Says once that a Desktop daemon leaves alone what it found.
pub(super) fn warn_about_kept_teams_data(product: DaemonProduct, core: &CoreRuntime) {
    if !product.is_teams() && core.holds_teams_data() {
        tracing::warn!(
            "this state holds TermLoop Teams data, which is kept and not used; start the daemon with {DAEMON_PRODUCT_VARIABLE}=teams to use it"
        );
    }
}

#[cfg(test)]
mod tests;
