//! The relay between a container that fetches a Project's packages and the
//! private registries its tracked branch names. It runs in this process: a
//! container without a way out hands it connections over a pipe, it ends
//! their TLS with a certificate of its own, and asks the registry again with
//! the password. Nothing that holds the password is ever in a container.
//!
//! It only reads, asks nothing but the registry's host for what
//! [`super::reach`] allows, and hands redirects back instead of following
//! them, so that no other host gets the password.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures_util::StreamExt as _;
use http_body_util::{BodyExt as _, Full, StreamBody, combinators::UnsyncBoxBody};
use hyper::body::{Bytes, Frame, Incoming};
use hyper::header::{self, HeaderMap, HeaderName};
use hyper::{Method, Request, Response, StatusCode};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, DuplexStream};
use tokio::sync::{Semaphore, mpsc};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls;

use super::echo::{Echo, Watch};
use super::reach::{Reach, decoded};
use super::{RegistryClient, RegistryCredential, RegistryHost, RegistryKind};

/// The program at the other end, for the Perl every proxy image has. Its
/// arguments are where it listens for each registry, as `address:port`.
pub const RELAY_BRIDGE: &str = include_str!("relay_bridge.pl");
/// Where a run's proxy finds the first registry; each further one has the next
/// port.
pub const RELAY_PORT_FIRST: u16 = 4431;
const REGISTRIES_MAX: usize = 16;
/// Of one connection on its way to the container.
const WINDOW: usize = 256 * 1024;
/// Of what the proxy says when it asks for a tunnel.
const TUNNEL_MAX_BYTES: usize = 16 * 1024;
const FRAME_MAX: usize = 1024 * 1024;
/// A longer index is handed on unread.
const INDEX_MAX_BYTES: usize = 64 * 1024 * 1024;

const REPEATS: &str =
    "The registry's answer cannot be shown to hold no password, so TermLoop keeps it back.\n";

const OPENED: u8 = 1;
const CONTENT: u8 = 2;
const OVER: u8 = 3;
const TAKEN: u8 = 4;
const GONE: u8 = 5;

/// What of a client's request the registry gets. Not `Range`: in slices an
/// answer could not be looked through, see [`super::echo`].
const ASKED: [HeaderName; 5] = [
    header::ACCEPT,
    header::IF_MATCH,
    header::IF_MODIFIED_SINCE,
    header::IF_NONE_MATCH,
    header::USER_AGENT,
];
/// What of an answer the client does not get: a cookie can stand for the
/// password, and the rest is about one connection only.
const KEPT_BACK: [&str; 11] = [
    "set-cookie",
    "set-cookie2",
    "authorization",
    "authentication-info",
    "alt-svc",
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "strict-transport-security",
    "transfer-encoding",
    "upgrade",
];

/// One registry with the password for it.
#[derive(Debug, Clone)]
pub struct RelayedRegistry {
    pub host: RegistryHost,
    pub credential: RegistryCredential,
    /// The path of each feed the tracked branch names.
    pub feeds: Vec<(RegistryKind, String)>,
    /// The paths of single files its lockfiles name.
    pub files: Vec<(RegistryKind, String)>,
}

/// What a registry answered to the password.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RelayedUse {
    pub accepted: bool,
    pub rejected: bool,
    pub unreachable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the relay could not start")]
pub struct RelayFailure;

struct Registry {
    host: RegistryHost,
    credential: RegistryCredential,
    reach: Mutex<Reach>,
    used: Mutex<RelayedUse>,
    client: RegistryClient,
}

type Body = UnsyncBoxBody<Bytes, std::io::Error>;

/// Ends with its owner.
pub struct RegistryRelay {
    runtime: Option<tokio::runtime::Runtime>,
    registries: Vec<Arc<Registry>>,
    authority_pem: String,
}

impl Drop for RegistryRelay {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl RegistryRelay {
    /// Serves `registries`, one port each, to what the bridge says on `from`.
    /// Returns once the bridge listens, so the caller bounds the wait by
    /// ending the bridge. `has_proxy` says that connections come by a proxy,
    /// which asks for a tunnel first.
    pub fn start(
        registries: Vec<RelayedRegistry>,
        client: &RegistryClient,
        mut from: impl Read + Send + 'static,
        to: impl Write + Send + 'static,
        has_proxy: bool,
    ) -> Result<Self, RelayFailure> {
        if registries.is_empty() || registries.len() > REGISTRIES_MAX {
            return Err(RelayFailure);
        }
        let hosts = registries.iter().map(|registry| &registry.host);
        let (authority_pem, acceptors) = certificates(hosts).ok_or(RelayFailure)?;
        let registries = registries
            .into_iter()
            .map(|registry| {
                let mut reach = Reach::default();
                for (kind, path) in &registry.feeds {
                    reach.names(*kind, path);
                }
                for (kind, path) in &registry.files {
                    reach.names_file(*kind, path);
                }
                Arc::new(Registry {
                    host: registry.host,
                    credential: registry.credential,
                    reach: Mutex::new(reach),
                    used: Mutex::default(),
                    client: client.clone(),
                })
            })
            .collect::<Vec<_>>();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("registry-relay")
            .enable_all()
            .build()
            .map_err(|_| RelayFailure)?;
        let (kind, ..) = read_frame(&mut from).ok_or(RelayFailure)?;
        if kind != OPENED {
            return Err(RelayFailure);
        }
        let doors = registries.iter().cloned().zip(acceptors).collect();
        serve(runtime.handle(), doors, from, to, has_proxy).ok_or(RelayFailure)?;
        Ok(Self {
            runtime: Some(runtime),
            registries,
            authority_pem,
        })
    }

    /// Whom a client has to trust to accept the relay as those registries. It
    /// signed nothing else, and its key is gone.
    pub fn authority_pem(&self) -> &str {
        &self.authority_pem
    }

    pub fn uses(&self) -> BTreeMap<RegistryHost, RelayedUse> {
        self.registries
            .iter()
            .map(|registry| (registry.host.clone(), *lock(&registry.used)))
            .collect()
    }
}

pub(super) fn certificates<'a>(
    hosts: impl Iterator<Item = &'a RegistryHost>,
) -> Option<(String, Vec<TlsAcceptor>)> {
    use rcgen::{BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa};
    use rcgen::{Issuer, KeyPair, KeyUsagePurpose};
    let key = KeyPair::generate().ok()?;
    let mut authority = CertificateParams::default();
    authority
        .distinguished_name
        .push(DnType::CommonName, "TermLoop package relay");
    authority.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    authority.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let certificate = authority.self_signed(&key).ok()?;
    let issuer = Issuer::new(authority, key);
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let acceptors = hosts
        .map(|host| {
            let key = KeyPair::generate().ok()?;
            let mut leaf = CertificateParams::new(vec![host.name().to_owned()]).ok()?;
            leaf.distinguished_name.push(
                DnType::CommonName,
                "TermLoop package relay for one registry",
            );
            leaf.use_authority_key_identifier_extension = true;
            leaf.key_usages = vec![KeyUsagePurpose::DigitalSignature];
            leaf.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
            let leaf = leaf.signed_by(&key, &issuer).ok()?;
            let key = rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der());
            let config = rustls::ServerConfig::builder_with_provider(provider.clone())
                .with_safe_default_protocol_versions()
                .ok()?
                .with_no_client_auth()
                .with_single_cert(vec![leaf.der().clone()], key.into())
                .ok()?;
            Some(TlsAcceptor::from(Arc::new(config)))
        })
        .collect::<Option<Vec<_>>>()?;
    Some((certificate.pem(), acceptors))
}

fn read_frame(from: &mut impl Read) -> Option<(u8, u32, Vec<u8>)> {
    let mut head = [0; 9];
    from.read_exact(&mut head).ok()?;
    let number =
        |at: usize| u32::from_be_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
    let length = number(5) as usize;
    if length > FRAME_MAX {
        return None;
    }
    let mut content = vec![0; length];
    from.read_exact(&mut content).ok()?;
    Some((head[0], number(1), content))
}

fn frame(kind: u8, id: u32, content: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(9 + content.len());
    frame.push(kind);
    frame.extend(id.to_be_bytes());
    frame.extend((content.len() as u32).to_be_bytes());
    frame.extend(content);
    frame
}

/// One connection as the reading thread knows it.
struct Line {
    heard: Option<mpsc::UnboundedSender<Vec<u8>>>,
    room: Arc<Semaphore>,
    task: tokio::task::JoinHandle<()>,
}

/// Two threads for the pipe, which blocks, and tasks for the rest.
fn serve(
    runtime: &tokio::runtime::Handle,
    doors: Vec<(Arc<Registry>, TlsAcceptor)>,
    mut from: impl Read + Send + 'static,
    mut to: impl Write + Send + 'static,
    has_proxy: bool,
) -> Option<()> {
    let (say, mut said) = mpsc::unbounded_channel::<Vec<u8>>();
    let thread = |name: &str| std::thread::Builder::new().name(name.into());
    thread("registry-relay-out")
        .spawn(move || {
            while let Some(frame) = said.blocking_recv() {
                if to.write_all(&frame).and_then(|()| to.flush()).is_err() {
                    return;
                }
            }
        })
        .ok()?;
    let runtime = runtime.clone();
    thread("registry-relay-in")
        .spawn(move || {
            let mut lines = HashMap::<u32, Line>::new();
            while let Some((kind, id, content)) = read_frame(&mut from) {
                match kind {
                    OPENED => {
                        let door = content.first().and_then(|at| doors.get(usize::from(*at)));
                        let Some((registry, acceptor)) = door else {
                            continue;
                        };
                        lines.retain(|_, line| !line.task.is_finished());
                        let (heard, hears) = mpsc::unbounded_channel();
                        let room = Arc::new(Semaphore::new(WINDOW));
                        let task = runtime.spawn(connection(
                            registry.clone(),
                            acceptor.clone(),
                            Pipe {
                                id,
                                hears,
                                room: room.clone(),
                                say: say.clone(),
                            },
                            has_proxy,
                        ));
                        let heard = Some(heard);
                        lines.insert(id, Line { heard, room, task });
                    }
                    CONTENT => {
                        if let Some(heard) = lines.get(&id).and_then(|line| line.heard.as_ref()) {
                            let _ = heard.send(content);
                        }
                    }
                    OVER => {
                        if let Some(line) = lines.get_mut(&id) {
                            line.heard = None;
                        }
                    }
                    TAKEN => {
                        if let (Some(line), Ok(taken)) = (lines.get(&id), content.try_into()) {
                            let taken = u32::from_be_bytes(taken) as usize;
                            line.room.add_permits(taken.min(WINDOW));
                        }
                    }
                    GONE => {
                        if let Some(line) = lines.remove(&id) {
                            line.task.abort();
                        }
                    }
                    _ => break,
                }
            }
            for line in lines.into_values() {
                line.task.abort();
            }
        })
        .ok()?;
    Some(())
}

/// One connection's end of the pipe.
struct Pipe {
    id: u32,
    hears: mpsc::UnboundedReceiver<Vec<u8>>,
    room: Arc<Semaphore>,
    say: mpsc::UnboundedSender<Vec<u8>>,
}

impl Pipe {
    /// Carries both ways until the relay's side is over.
    async fn carry(self, stream: DuplexStream) {
        let Self {
            id,
            mut hears,
            room,
            say,
        } = self;
        let (mut read, mut write) = tokio::io::split(stream);
        let inward = async {
            while let Some(content) = hears.recv().await {
                if write.write_all(&content).await.is_err() {
                    break;
                }
                let taken = (content.len() as u32).to_be_bytes();
                let _ = say.send(frame(TAKEN, id, &taken));
            }
            let _ = write.shutdown().await;
            std::future::pending::<()>().await;
        };
        let outward = async {
            let mut buffer = vec![0; 32 * 1024];
            while let Ok(length @ 1..) = read.read(&mut buffer).await {
                let Ok(permit) = room.acquire_many(length as u32).await else {
                    break;
                };
                permit.forget();
                let _ = say.send(frame(CONTENT, id, &buffer[..length]));
            }
            let _ = say.send(frame(OVER, id, &[]));
        };
        tokio::select! {
            () = inward => {}
            () = outward => {}
        }
    }
}

async fn connection(registry: Arc<Registry>, acceptor: TlsAcceptor, pipe: Pipe, has_proxy: bool) {
    let (mut inner, outer) = tokio::io::duplex(64 * 1024);
    let serving = async move {
        if has_proxy && !takes_tunnel(&mut inner).await {
            return;
        }
        let Ok(stream) = acceptor.accept(inner).await else {
            return;
        };
        let service = hyper::service::service_fn(move |request| {
            let registry = registry.clone();
            async move { Ok::<_, std::convert::Infallible>(registry.answer(request).await) }
        });
        let _ = hyper::server::conn::http1::Builder::new()
            .serve_connection(hyper_util::rt::TokioIo::new(stream), service)
            .await;
    };
    tokio::join!(serving, pipe.carry(outer));
}

/// The run's proxy knows this as a proxy of its own, which it asks for a
/// tunnel first. Where to is settled already: each door has one registry.
async fn takes_tunnel(stream: &mut DuplexStream) -> bool {
    let mut asked = Vec::new();
    while !asked.ends_with(b"\r\n\r\n") {
        match stream.read_u8().await {
            Ok(byte) if asked.len() < TUNNEL_MAX_BYTES => asked.push(byte),
            _ => return false,
        }
    }
    asked.starts_with(b"CONNECT ")
        && stream
            .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
            .await
            .is_ok()
}

fn own_answer(status: StatusCode, says: &'static str) -> Response<Body> {
    let body = Full::new(Bytes::from_static(says.as_bytes()))
        .map_err(|never| match never {})
        .boxed_unsync();
    let mut response = Response::new(body);
    *response.status_mut() = status;
    response
}

impl Registry {
    async fn answer(&self, request: Request<Incoming>) -> Response<Body> {
        let method = request.method();
        if method != Method::GET && method != Method::HEAD {
            return own_answer(
                StatusCode::METHOD_NOT_ALLOWED,
                "TermLoop only reads from this registry.\n",
            );
        }
        // Whatever host the request names, only this registry is asked.
        let uri = request.uri();
        let allowed = decoded(uri.path())
            .and_then(|path| lock(&self.reach).kind_of(&path).map(|kind| (path, kind)));
        let Some((path, kind)) = allowed else {
            return own_answer(
                StatusCode::NOT_FOUND,
                "The Project's tracked branch does not name this address, so TermLoop did not ask for it.\n",
            );
        };
        let whole = uri.path_and_query().map_or("/", |path| path.as_str());
        let Some(authorization) = self.credential.authorization(&self.host, kind) else {
            return own_answer(StatusCode::BAD_GATEWAY, "The password cannot be sent.\n");
        };
        let echo = Echo::of(&self.credential, &authorization);
        let mut asks = self
            .client
            .0
            .request(method.clone(), format!("https://{}{whole}", self.host))
            .header(header::AUTHORIZATION, authorization);
        for name in &ASKED {
            for value in request.headers().get_all(name) {
                asks = asks.header(name, value);
            }
        }
        let Ok(answer) = asks.send().await else {
            lock(&self.used).unreachable = true;
            return own_answer(
                StatusCode::BAD_GATEWAY,
                "The server cannot reach this registry.\n",
            );
        };
        let status = answer.status();
        {
            let mut used = lock(&self.used);
            match status.as_u16() {
                401 | 403 => used.rejected = true,
                200..=399 => used.accepted = true,
                _ => {}
            }
        }
        if echo.is_in_head(answer.headers()) {
            return own_answer(StatusCode::BAD_GATEWAY, REPEATS);
        }
        let headers = answer
            .headers()
            .iter()
            .filter(|(name, _)| !KEPT_BACK.contains(&name.as_str()))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect::<HeaderMap>();
        let body = if method == Method::GET && status == StatusCode::OK {
            self.read_on_the_way(&path, &headers, answer, echo.watch())
                .await
        } else {
            looked_into(answer, echo.watch()).await
        };
        let body = match body {
            Ok(Some(body)) => body,
            Ok(None) => return own_answer(StatusCode::BAD_GATEWAY, REPEATS),
            Err(_) => {
                lock(&self.used).unreachable = true;
                return own_answer(
                    StatusCode::BAD_GATEWAY,
                    "The registry's answer broke off.\n",
                );
            }
        };
        let mut response = Response::new(body);
        *response.status_mut() = status;
        *response.headers_mut() = headers;
        response
    }

    /// An index is read whole before the client has it, which may ask for
    /// what it names at once. `None` when it repeats the password.
    async fn read_on_the_way(
        &self,
        path: &str,
        headers: &HeaderMap,
        mut answer: reqwest::Response,
        mut watch: Watch,
    ) -> Result<Option<Body>, reqwest::Error> {
        let is = |kind: &str| {
            headers
                .get(header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| value.to_ascii_lowercase().contains(kind))
        };
        let is_html = is("html");
        if !is_html && !is("json") && !path.ends_with(".json") {
            return Ok(Some(streamed(answer, watch)));
        }
        let mut whole = Vec::new();
        while let Some(chunk) = answer.chunk().await? {
            let Some(part) = watch.passes(&chunk) else {
                return Ok(None);
            };
            whole.extend_from_slice(&part);
            if whole.len() > INDEX_MAX_BYTES {
                return Ok(Some(followed(whole.into(), streamed(answer, watch))));
            }
        }
        whole.extend_from_slice(&watch.ends());
        let whole = Bytes::from(whole);
        lock(&self.reach).learn(&self.host, path, is_html, &whole);
        Ok(Some(
            Full::new(whole)
                .map_err(|never| match never {})
                .boxed_unsync(),
        ))
    }
}

/// An answer that repeats the password in its first part is `None`, so that the
/// client is told why. A connection that only breaks off tells it nothing.
async fn looked_into(
    mut answer: reqwest::Response,
    mut watch: Watch,
) -> Result<Option<Body>, reqwest::Error> {
    while let Some(chunk) = answer.chunk().await? {
        match watch.passes(&chunk) {
            None => return Ok(None),
            Some(part) if part.is_empty() => {}
            Some(part) => return Ok(Some(followed(part, streamed(answer, watch)))),
        }
    }
    Ok(Some(
        Full::new(watch.ends())
            .map_err(|never| match never {})
            .boxed_unsync(),
    ))
}

fn followed(first: Bytes, rest: Body) -> Body {
    let first = futures_util::stream::iter([Ok(Frame::data(first))]);
    let rest = rest.into_data_stream().map(|part| part.map(Frame::data));
    StreamBody::new(first.chain(rest)).boxed_unsync()
}

/// The rest is looked through on its way. It breaks off before the password.
fn streamed(answer: reqwest::Response, watch: Watch) -> Body {
    let parts = futures_util::stream::unfold(Some((answer, watch)), |rest| async move {
        let (mut answer, mut watch) = rest?;
        match answer.chunk().await {
            Ok(Some(chunk)) => match watch.passes(&chunk) {
                Some(part) => Some((Ok(Frame::data(part)), Some((answer, watch)))),
                None => Some((Err(std::io::Error::other("the answer was kept back")), None)),
            },
            Ok(None) => Some((Ok(Frame::data(watch.ends())), None)),
            // Its text would name the address, which can hold a signature.
            Err(_) => Some((Err(std::io::Error::other("the answer broke off")), None)),
        }
    });
    StreamBody::new(parts).boxed_unsync()
}
