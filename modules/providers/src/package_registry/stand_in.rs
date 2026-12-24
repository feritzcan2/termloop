//! A registry on this computer, for tests: HTTPS under names of its own, and
//! a memory of everything it was asked.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::{Request, Response};

use super::relay::certificates;
use super::{RegistryClient, RegistryHost};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub method: String,
    pub host: String,
    /// With its query.
    pub path: String,
    pub authorization: Option<String>,
    pub headers: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default)]
pub struct StandInAnswer {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

impl StandInAnswer {
    pub fn new(status: u16, content_type: &str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            headers: vec![("content-type", content_type.to_owned())],
            body: body.into(),
        }
    }
}

pub struct StandInRegistry {
    _runtime: tokio::runtime::Runtime,
    address: SocketAddr,
    authority_pem: String,
    asked: Arc<Mutex<Vec<Asked>>>,
}

impl StandInRegistry {
    /// `answers` is told the port, which absolute addresses need.
    pub fn start(
        name: &str,
        answers: impl Fn(&Asked, u16) -> StandInAnswer + Send + Sync + 'static,
    ) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let host = RegistryHost::parse(name).unwrap();
        let (authority_pem, mut acceptors) = certificates(std::iter::once(&host)).unwrap();
        let acceptor = acceptors.remove(0);
        let listener = runtime
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let address = listener.local_addr().unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let answers = Arc::new(answers);
        let memory = asked.clone();
        runtime.spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (acceptor, memory, answers) =
                    (acceptor.clone(), memory.clone(), answers.clone());
                tokio::spawn(async move {
                    let Ok(stream) = acceptor.accept(stream).await else {
                        return;
                    };
                    let service = hyper::service::service_fn(move |request: Request<Incoming>| {
                        let asked = asked_by(&request);
                        memory.lock().unwrap().push(asked.clone());
                        let answer = answers(&asked, address.port());
                        let mut response = Response::builder().status(answer.status);
                        for (name, value) in answer.headers {
                            response = response.header(name, value);
                        }
                        let response = response.body(Full::new(Bytes::from(answer.body)));
                        async move { response }
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(hyper_util::rt::TokioIo::new(stream), service)
                        .await;
                });
            }
        });
        Self {
            _runtime: runtime,
            address,
            authority_pem,
            asked,
        }
    }

    pub fn port(&self) -> u16 {
        self.address.port()
    }

    /// One that finds it by `name`.
    pub fn client(&self, name: &str) -> RegistryClient {
        RegistryClient::on_this_computer(&self.authority_pem, &[(name, self.address)])
    }

    pub fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }
}

fn asked_by(request: &Request<Incoming>) -> Asked {
    let headers = request
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.to_string(),
                String::from_utf8_lossy(value.as_bytes()).into(),
            )
        })
        .collect::<Vec<(String, String)>>();
    let header = |wanted: &str| {
        headers
            .iter()
            .find(|(name, _)| name == wanted)
            .map(|(_, value)| value.clone())
    };
    Asked {
        method: request.method().to_string(),
        host: header("host").unwrap_or_default(),
        path: request.uri().to_string(),
        authorization: header("authorization"),
        headers: headers.clone(),
    }
}
