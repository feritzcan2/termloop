//! Private package registries: which they are, the password an admin gave for
//! one, and the relay that adds it to requests outside of every container.

#![forbid(unsafe_code)]

mod echo;
pub mod named;
mod reach;
mod relay;
#[cfg(any(test, feature = "test-support"))]
mod stand_in;
mod stored;
#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use termloop_platform::SecureSecret;
use zeroize::Zeroizing;

pub use relay::{
    RELAY_BRIDGE, RELAY_PORT_FIRST, RegistryRelay, RelayFailure, RelayedRegistry, RelayedUse,
};
#[cfg(any(test, feature = "test-support"))]
pub use stand_in::{Asked, StandInAnswer, StandInRegistry};
pub use stored::{RegistryAcceptance, StoredRegistries, StoredRegistry};
pub use stored::{
    from_document as registries_from_private_document,
    to_document as registries_to_private_document,
};

const HOST_MAX_BYTES: usize = 253;
const USER_MAX_BYTES: usize = 256;
const PASSWORD_MAX_BYTES: usize = 8 * 1024;
const HTTPS: u16 = 443;
/// Who a password without a user name is sent for. Registries that take a
/// token as the password look at nothing else.
const NO_USER: &str = "token";

/// Whose packages a registry has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RegistryKind {
    Nuget,
    Npm,
    Maven,
    Pip,
    Composer,
    Rubygems,
    Go,
    Cargo,
}

/// A registry's name with its port, unless that is the one of HTTPS.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RegistryHost {
    name: String,
    port: u16,
}

impl RegistryHost {
    /// `None` for anything but a plain name or an IPv4 address.
    pub fn parse(text: &str) -> Option<Self> {
        let (name, port) = match text.split_once(':') {
            Some((name, port)) => {
                let is_plain = port.bytes().all(|byte| byte.is_ascii_digit());
                (
                    name,
                    port.parse().ok().filter(|port| is_plain && *port > 0)?,
                )
            }
            None => (text, HTTPS),
        };
        let is_label = |label: &str| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        };
        // Numbers are an address only when they are written as one.
        let is_address = name.parse::<std::net::Ipv4Addr>().is_ok();
        let last = name.rsplit('.').next().unwrap_or_default();
        (name.len() <= HOST_MAX_BYTES
            && name.split('.').all(is_label)
            && (is_address || last.bytes().any(|byte| byte.is_ascii_alphabetic())))
        .then(|| Self {
            name: name.to_ascii_lowercase(),
            port,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Whether this computer finds it on an address that is not public, which
    /// no container reaches. Blocking, for as long as looking up a name takes.
    pub fn is_on_private_address(&self) -> bool {
        use std::net::{IpAddr, ToSocketAddrs as _};
        let is_private = |address: IpAddr| match address.to_canonical() {
            IpAddr::V4(address) => {
                let [first, second, ..] = address.octets();
                address.is_private()
                    || address.is_loopback()
                    || address.is_link_local()
                    || (first == 100 && (64..128).contains(&second))
            }
            IpAddr::V6(address) => {
                address.is_loopback()
                    || address.is_unique_local()
                    || address.is_unicast_link_local()
            }
        };
        (self.name.as_str(), self.port)
            .to_socket_addrs()
            .is_ok_and(|mut found| found.any(|address| is_private(address.ip())))
    }

    fn is_origin_of(&self, url: &reqwest::Url) -> bool {
        url.scheme() == "https"
            && url.host_str() == Some(&self.name)
            && url.port_or_known_default() == Some(self.port)
    }
}

impl std::fmt::Display for RegistryHost {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.name)?;
        if self.port == HTTPS {
            return Ok(());
        }
        write!(formatter, ":{}", self.port)
    }
}

impl TryFrom<String> for RegistryHost {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text).ok_or("not a host")
    }
}

impl From<RegistryHost> for String {
    fn from(host: RegistryHost) -> Self {
        host.to_string()
    }
}

/// Never printed.
#[derive(Clone)]
pub struct RegistryCredential {
    user: Option<String>,
    password: Arc<SecureSecret>,
}

impl std::fmt::Debug for RegistryCredential {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RegistryCredential(<redacted>)")
    }
}

/// Which part of a credential cannot be one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryCredentialMalformed {
    User,
    Password,
}

impl RegistryCredential {
    pub fn new(user: Option<&str>, password: &[u8]) -> Result<Self, RegistryCredentialMalformed> {
        let user = user.map(str::trim).filter(|user| !user.is_empty());
        // A colon ends the user's name in what is sent.
        if user.is_some_and(|user| {
            user.len() > USER_MAX_BYTES || user.contains(':') || user.chars().any(char::is_control)
        }) {
            return Err(RegistryCredentialMalformed::User);
        }
        // Copied with a stray line end or space around it more often than not.
        let password = password.trim_ascii();
        let password = (password.len() <= PASSWORD_MAX_BYTES
            && std::str::from_utf8(password).is_ok()
            && !password.iter().any(u8::is_ascii_control))
        .then(|| SecureSecret::new(password.to_vec()))
        .flatten()
        .ok_or(RegistryCredentialMalformed::Password)?;
        Ok(Self {
            user: user.map(str::to_owned),
            password: Arc::new(password),
        })
    }

    /// How a registry of this kind wants to be told.
    fn authorization(
        &self,
        host: &RegistryHost,
        kind: RegistryKind,
    ) -> Option<reqwest::header::HeaderValue> {
        let password = std::str::from_utf8(self.password.expose()).ok()?;
        let is_azure =
            host.name == "pkgs.dev.azure.com" || host.name.ends_with(".pkgs.visualstudio.com");
        let text = Zeroizing::new(match (&self.user, kind) {
            (None, RegistryKind::Npm) if !is_azure => format!("Bearer {password}"),
            (None, RegistryKind::Cargo) if !is_azure => password.to_owned(),
            (user, _) => {
                let user = user.as_deref().unwrap_or(NO_USER);
                let pair = Zeroizing::new(format!("{user}:{password}"));
                let encoded = Zeroizing::new(
                    base64::engine::general_purpose::STANDARD.encode(pair.as_bytes()),
                );
                format!("Basic {}", encoded.as_str())
            }
        });
        let mut value = reqwest::header::HeaderValue::from_str(&text).ok()?;
        value.set_sensitive(true);
        Some(value)
    }
}

/// What asks registries: it follows no redirect, so a credential never goes
/// to another host than the one it is for.
#[derive(Clone, Debug)]
pub struct RegistryClient(reqwest::Client);

impl RegistryClient {
    pub fn new() -> Option<Self> {
        Self::built(reqwest::Client::builder())
    }

    fn built(builder: reqwest::ClientBuilder) -> Option<Self> {
        builder
            .redirect(reqwest::redirect::Policy::none())
            .https_only(true)
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(90))
            .build()
            .ok()
            .map(Self)
    }

    /// One that finds `hosts` on this computer and trusts who signed them.
    #[cfg(any(test, feature = "test-support"))]
    pub fn on_this_computer(authority_pem: &str, hosts: &[(&str, std::net::SocketAddr)]) -> Self {
        let authority = reqwest::Certificate::from_pem(authority_pem.as_bytes()).unwrap();
        let builder = hosts.iter().fold(
            reqwest::Client::builder()
                .no_proxy()
                .tls_certs_only([authority]),
            |builder, (host, address)| builder.resolve(host, *address),
        );
        Self::built(builder).unwrap()
    }

    /// Whether the registry takes this credential for what `path` names.
    /// `None` when that does not tell, as when it does not answer.
    pub async fn accepts(
        &self,
        host: &RegistryHost,
        kind: RegistryKind,
        path: &str,
        credential: &RegistryCredential,
    ) -> Option<bool> {
        let answer = self
            .0
            .get(format!("https://{host}{path}"))
            .header(
                reqwest::header::AUTHORIZATION,
                credential.authorization(host, kind)?,
            )
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .ok()?;
        match answer.status().as_u16() {
            401 | 403 => Some(false),
            200..=299 => Some(true),
            _ => None,
        }
    }
}
