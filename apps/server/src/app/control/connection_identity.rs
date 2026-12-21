//! `system.connectionIdentity`: what the server knows about the calling
//! connection, and nothing about any other one.

use termloop_contract::current::{
    AccessScope, ConnectionIdentityDeviceDto, SystemConnectionIdentityResult,
};

use super::{ClientScope, ConnectionOrigin};

/// The calling connection's own identity. `device_name` is asked only for
/// the caller's own device id, so no other device can be named here. A
/// device whose name is gone (revoked mid-request) is named by its id, as a
/// hand decision attributes it.
pub(super) fn connection_identity(
    origin: ConnectionOrigin,
    scope: ClientScope,
    remote_device_id: Option<&str>,
    device_name: impl FnOnce(&str) -> Option<String>,
) -> Result<SystemConnectionIdentityResult, String> {
    let scope = match scope {
        ClientScope::Full => AccessScope::Full,
        ClientScope::ReadOnly => AccessScope::ReadOnly,
        ClientScope::Companion | ClientScope::Hook => {
            return Err("this credential has no connection identity".to_owned());
        }
    };
    match (origin, remote_device_id) {
        (ConnectionOrigin::LocalEpoch, _) => Ok(SystemConnectionIdentityResult {
            origin: "local".to_owned(),
            scope,
            device: None,
        }),
        (ConnectionOrigin::RemoteDevice, Some(device_id)) => Ok(SystemConnectionIdentityResult {
            origin: "device".to_owned(),
            scope,
            device: Some(ConnectionIdentityDeviceDto {
                device_id: device_id.to_owned(),
                device_name: device_name(device_id).unwrap_or_else(|| device_id.to_owned()),
            }),
        }),
        (ConnectionOrigin::RemoteDevice, None) => {
            Err("remote connection has no device credential".to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: &str = "0123456789abcdef0123456789abcdef";
    const OTHER: &str = "fedcba9876543210fedcba9876543210";

    fn registry(id: &str) -> Option<String> {
        match id {
            OWN => Some("Ayşe".to_owned()),
            OTHER => Some("Someone else".to_owned()),
            _ => None,
        }
    }

    #[test]
    fn a_local_connection_reports_only_its_origin_and_scope() {
        for (scope, expected) in [
            (ClientScope::Full, AccessScope::Full),
            (ClientScope::ReadOnly, AccessScope::ReadOnly),
        ] {
            let identity = connection_identity(ConnectionOrigin::LocalEpoch, scope, None, |_| {
                panic!("a local connection never reads the device registry")
            })
            .unwrap();
            assert_eq!(
                identity,
                SystemConnectionIdentityResult {
                    origin: "local".to_owned(),
                    scope: expected,
                    device: None,
                }
            );
        }
    }

    #[test]
    fn a_device_learns_its_own_id_name_and_scope_and_nothing_else() {
        for (scope, expected, wire) in [
            (ClientScope::ReadOnly, AccessScope::ReadOnly, "readOnly"),
            (ClientScope::Full, AccessScope::Full, "full"),
        ] {
            let mut asked = Vec::new();
            let identity =
                connection_identity(ConnectionOrigin::RemoteDevice, scope, Some(OWN), |id| {
                    asked.push(id.to_owned());
                    registry(id)
                })
                .unwrap();
            assert_eq!(asked, vec![OWN.to_owned()]);
            assert_eq!(identity.scope, expected);
            let encoded = serde_json::to_value(&identity).unwrap();
            assert_eq!(
                encoded,
                serde_json::json!({
                    "origin": "device",
                    "scope": wire,
                    "device": {"deviceId": OWN, "deviceName": "Ayşe"},
                })
            );
            let text = encoded.to_string();
            assert!(!text.contains(OTHER));
            assert!(!text.contains("Someone else"));
            assert!(termloop_contract::current::validate_method_result(
                "system.connectionIdentity",
                &encoded
            ));
        }
    }

    #[test]
    fn a_missing_name_falls_back_to_the_id_and_other_credentials_have_none() {
        let identity = connection_identity(
            ConnectionOrigin::RemoteDevice,
            ClientScope::ReadOnly,
            Some(OWN),
            |_| None,
        )
        .unwrap();
        assert_eq!(identity.device.unwrap().device_name, OWN);
        for scope in [ClientScope::Companion, ClientScope::Hook] {
            assert!(
                connection_identity(ConnectionOrigin::LocalEpoch, scope, None, registry).is_err()
            );
        }
        assert!(
            connection_identity(
                ConnectionOrigin::RemoteDevice,
                ClientScope::Full,
                None,
                registry
            )
            .is_err()
        );
    }
}
