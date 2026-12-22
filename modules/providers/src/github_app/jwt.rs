//! The JSON Web Token a GitHub App proves itself with (RS256).

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde_json::json;
use termloop_platform::SecureSecret;
use zeroize::Zeroizing;

/// `iat` is set this far back, so a server clock running ahead of GitHub's
/// does not make the token "issued in the future".
pub(super) const JWT_ISSUED_BEFORE_SECONDS: u64 = 60;
/// GitHub refuses more than ten minutes; one is left for clock skew.
pub(super) const JWT_VALID_FOR_SECONDS: u64 = 9 * 60;

pub(super) struct AppSigner {
    key: RsaKeyPair,
}

impl AppSigner {
    /// GitHub issues PKCS#1 (`RSA PRIVATE KEY`); PKCS#8 is accepted as well.
    pub(super) fn from_pem(pem: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(pem).ok()?.trim();
        let body = |label: &str| {
            text.strip_prefix(&format!("-----BEGIN {label}-----"))?
                .strip_suffix(&format!("-----END {label}-----"))
                .map(|body| {
                    Zeroizing::new(
                        body.bytes()
                            .filter(|byte| !byte.is_ascii_whitespace())
                            .collect::<Vec<u8>>(),
                    )
                })
        };
        let decode = |body: Zeroizing<Vec<u8>>| STANDARD.decode(&*body).ok().map(Zeroizing::new);
        let key = if let Some(body) = body("RSA PRIVATE KEY") {
            RsaKeyPair::from_der(&decode(body)?).ok()?
        } else {
            RsaKeyPair::from_pkcs8(&decode(body("PRIVATE KEY")?)?).ok()?
        };
        Some(Self { key })
    }

    pub(super) fn jwt(&self, app_id: u64, now_epoch_ms: u64) -> Option<SecureSecret> {
        let now = now_epoch_ms / 1_000;
        let header = json!({ "alg": "RS256", "typ": "JWT" });
        let claims = json!({
            "iat": now.saturating_sub(JWT_ISSUED_BEFORE_SECONDS),
            "exp": now.saturating_add(JWT_VALID_FOR_SECONDS),
            "iss": app_id.to_string(),
        });
        let signed = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let mut signature = vec![0; self.key.public_modulus_len()];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                signed.as_bytes(),
                &mut signature,
            )
            .ok()?;
        SecureSecret::new(format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature)).into_bytes())
    }
}
