//! A registry, or a page of the proxy before it, can repeat what it was
//! asked with. Such an answer never reaches the container: neither the
//! password nor the form it was sent in.

use std::sync::Arc;

use hyper::body::Bytes;
use hyper::header::{self, HeaderMap, HeaderValue};
use memchr::memmem;
use zeroize::Zeroizing;

use super::RegistryCredential;

/// A shorter password is found by the form it was sent in only: its letters
/// would be in half of all answers.
const PLAIN_MIN_BYTES: usize = 8;

/// The password in the forms an answer could hold it in.
#[derive(Clone)]
pub(super) struct Echo(Arc<Vec<Zeroizing<Vec<u8>>>>);

impl Echo {
    pub(super) fn of(credential: &RegistryCredential, authorization: &HeaderValue) -> Self {
        use base64::Engine as _;
        let password = credential.password.expose();
        // After `Basic` or `Bearer`.
        let sent = authorization.as_bytes();
        let sent = sent.rsplit(|byte| *byte == b' ').next().unwrap_or(sent);
        let mut forms = vec![];
        if sent != password || password.len() >= PLAIN_MIN_BYTES {
            forms.push(Zeroizing::new(sent.to_vec()));
        }
        if password.len() >= PLAIN_MIN_BYTES {
            let mut in_address = Zeroizing::new(Vec::with_capacity(password.len() * 3));
            for byte in password {
                if byte.is_ascii_alphanumeric() || b"-._~".contains(byte) {
                    in_address.push(*byte);
                } else {
                    in_address.extend(format!("%{byte:02X}").into_bytes());
                }
            }
            let encoded = base64::engine::general_purpose::STANDARD.encode(password);
            forms.push(Zeroizing::new(password.to_vec()));
            forms.push(in_address);
            forms.push(Zeroizing::new(encoded.into_bytes()));
            if let Ok(text) = std::str::from_utf8(password)
                && let Ok(quoted) = serde_json::to_string(text).map(Zeroizing::new)
            {
                forms.push(Zeroizing::new(
                    quoted[1..quoted.len() - 1].as_bytes().to_vec(),
                ));
            }
        }
        Self(Arc::new(forms))
    }

    fn is_in(&self, content: &[u8]) -> bool {
        self.0
            .iter()
            .any(|form| memmem::find(content, form).is_some())
    }

    /// Text that is packed cannot be looked through, and nobody asked for it.
    pub(super) fn is_in_head(&self, headers: &HeaderMap) -> bool {
        let text_of = |name| {
            headers
                .get(name)
                .and_then(|value: &HeaderValue| value.to_str().ok())
                .unwrap_or_default()
                .to_ascii_lowercase()
        };
        let packing = text_of(header::CONTENT_ENCODING);
        let kind = text_of(header::CONTENT_TYPE);
        let is_packed_text = !matches!(packing.as_str(), "" | "identity")
            && ["text", "json", "html", "xml"]
                .iter()
                .any(|text| kind.contains(text));
        is_packed_text || headers.values().any(|value| self.is_in(value.as_bytes()))
    }

    pub(super) fn watch(&self) -> Watch {
        Watch {
            echo: self.clone(),
            held: Vec::new(),
        }
    }
}

/// Looks through an answer that arrives in parts.
pub(super) struct Watch {
    echo: Echo,
    /// The end of what came, which can be the beginning of the password.
    held: Vec<u8>,
}

impl Watch {
    /// What may go on, or `None` once the password was in it.
    pub(super) fn passes(&mut self, part: &[u8]) -> Option<Bytes> {
        self.held.extend_from_slice(part);
        if self.echo.is_in(&self.held) {
            return None;
        }
        let longest = self.echo.0.iter().map(|form| form.len()).max();
        let kept = longest.unwrap_or(1).saturating_sub(1).min(self.held.len());
        let rest = self.held.split_off(self.held.len() - kept);
        Some(Bytes::from(std::mem::replace(&mut self.held, rest)))
    }

    /// The end, which was looked through already.
    pub(super) fn ends(&mut self) -> Bytes {
        Bytes::from(std::mem::take(&mut self.held))
    }
}
