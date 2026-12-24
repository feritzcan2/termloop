//! Which product a daemon serves. Chosen once, when it starts.

/// The setting a daemon reads its product from.
pub const DAEMON_PRODUCT_VARIABLE: &str = "TERMLOOP_PRODUCT";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DaemonProduct {
    /// One person's app. Nothing of TermLoop Teams runs.
    #[default]
    Desktop,
    /// A server for a team, with everything Desktop has as well.
    Teams,
}

impl DaemonProduct {
    pub const ALL: [Self; 2] = [Self::Desktop, Self::Teams];

    /// `None` when the setting is absent. Any value but the two names is
    /// refused: a mistyped Teams server must not start as something else.
    pub fn from_setting(value: Option<&str>) -> Result<Self, String> {
        let Some(value) = value else {
            return Ok(Self::default());
        };
        Self::ALL
            .into_iter()
            .find(|product| product.as_str() == value)
            .ok_or_else(|| {
                format!(
                    "{DAEMON_PRODUCT_VARIABLE} must be teams or desktop, not '{}'; \
                     leave it out for a Desktop daemon",
                    value.escape_debug()
                )
            })
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Teams => "teams",
        }
    }

    pub const fn is_teams(self) -> bool {
        matches!(self, Self::Teams)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_names_are_products_and_none_is_desktop() {
        assert_eq!(
            DaemonProduct::from_setting(None),
            Ok(DaemonProduct::Desktop)
        );
        for product in DaemonProduct::ALL {
            assert_eq!(
                DaemonProduct::from_setting(Some(product.as_str())),
                Ok(product)
            );
        }
        for wrong in ["", "Teams", "team", " teams", "1"] {
            let message = DaemonProduct::from_setting(Some(wrong)).unwrap_err();
            assert!(message.contains(DAEMON_PRODUCT_VARIABLE), "{message}");
            assert!(message.contains(&format!("'{wrong}'")), "{message}");
        }
    }
}
