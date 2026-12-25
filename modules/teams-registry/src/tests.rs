use std::io::{PipeReader, PipeWriter, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use super::reach::{Reach, decoded};
use super::*;

const SECRET: &str = "acme-s3cret-value";

fn host(text: &str) -> RegistryHost {
    RegistryHost::parse(text).unwrap()
}

fn credential(user: Option<&str>) -> RegistryCredential {
    RegistryCredential::new(user, SECRET.as_bytes()).unwrap()
}

/// What the Perl bridge does in its container, on this computer.
struct Bridge {
    addresses: Vec<SocketAddr>,
}

fn say(to: &Mutex<PipeWriter>, kind: u8, id: u32, content: &[u8]) {
    let mut frame = vec![kind];
    frame.extend(id.to_be_bytes());
    frame.extend((content.len() as u32).to_be_bytes());
    frame.extend(content);
    let _ = to.lock().unwrap().write_all(&frame);
}

fn bridge(doors: usize) -> (Bridge, PipeReader, PipeWriter) {
    let (from_bridge, to_relay) = std::io::pipe().unwrap();
    let (mut from_relay, to_bridge) = std::io::pipe().unwrap();
    let to_relay = Arc::new(Mutex::new(to_relay));
    let open = Arc::new(Mutex::new(
        std::collections::HashMap::<u32, TcpStream>::new(),
    ));
    let mut addresses = vec![];
    for door in 0..doors {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        addresses.push(listener.local_addr().unwrap());
        let (to_relay, open) = (to_relay.clone(), open.clone());
        std::thread::spawn(move || {
            for (at, stream) in listener.incoming().enumerate() {
                let mut stream = stream.unwrap();
                let id = (door * 1_000 + at + 1) as u32;
                open.lock().unwrap().insert(id, stream.try_clone().unwrap());
                say(&to_relay, 1, id, &[door as u8]);
                let to_relay = to_relay.clone();
                std::thread::spawn(move || {
                    let mut buffer = [0; 4096];
                    while let Ok(length @ 1..) = stream.read(&mut buffer) {
                        say(&to_relay, 2, id, &buffer[..length]);
                    }
                    say(&to_relay, 3, id, &[]);
                });
            }
        });
    }
    let answers = to_relay.clone();
    std::thread::spawn(move || {
        let mut head = [0; 9];
        while from_relay.read_exact(&mut head).is_ok() {
            let id = u32::from_be_bytes(head[1..5].try_into().unwrap());
            let mut content = vec![0; u32::from_be_bytes(head[5..].try_into().unwrap()) as usize];
            from_relay.read_exact(&mut content).unwrap();
            if head[0] == 2 {
                let stream = open.lock().unwrap().get(&id).unwrap().try_clone();
                let _ = stream.unwrap().write_all(&content);
                say(&answers, 4, id, &(content.len() as u32).to_be_bytes());
            } else if head[0] == 3 {
                let stream = open.lock().unwrap().remove(&id).unwrap();
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        }
    });
    say(&to_relay, 1, 0, &[]);
    (Bridge { addresses }, from_bridge, to_bridge)
}

struct Placed {
    registry: StandInRegistry,
    relay: RegistryRelay,
    client: reqwest::blocking::Client,
}

const NAME: &str = "packages.acme.test";

fn placed(
    feeds: &[(RegistryKind, &str)],
    user: Option<&str>,
    answers: impl Fn(&Asked, u16) -> StandInAnswer + Send + Sync + 'static,
) -> Placed {
    let registry = StandInRegistry::start(NAME, answers);
    let (bridge, from, to) = bridge(1);
    let relay = RegistryRelay::start(
        vec![RelayedRegistry {
            host: host(&format!("{NAME}:{}", registry.port())),
            credential: credential(user),
            feeds: feeds
                .iter()
                .map(|(kind, path)| (*kind, (*path).to_owned()))
                .collect(),
            files: vec![],
        }],
        &registry.client(NAME),
        from,
        to,
        true,
    )
    .unwrap();
    let authority = reqwest::Certificate::from_pem(relay.authority_pem().as_bytes()).unwrap();
    let client = reqwest::blocking::Client::builder()
        .proxy(reqwest::Proxy::https(format!("http://{}", bridge.addresses[0])).unwrap())
        .redirect(reqwest::redirect::Policy::none())
        .tls_certs_only([authority])
        .build()
        .unwrap();
    Placed {
        registry,
        relay,
        client,
    }
}

impl Placed {
    /// The bridge's address stands in for the port the client names.
    fn url(&self, path: &str) -> String {
        format!("https://{NAME}{path}")
    }

    fn get(&self, path: &str) -> reqwest::blocking::Response {
        self.client.get(self.url(path)).send().unwrap()
    }

    fn used(&self) -> RelayedUse {
        *self.relay.uses().values().next().unwrap()
    }
}

#[test]
fn a_host_is_a_plain_name_with_its_port() {
    for (text, shown) in [
        ("pkgs.dev.azure.com", "pkgs.dev.azure.com"),
        ("NPM.Acme.com:443", "npm.acme.com"),
        ("nexus:8443", "nexus:8443"),
        ("10.0.0.7:8443", "10.0.0.7:8443"),
    ] {
        assert_eq!(host(text).to_string(), shown);
    }
    for text in [
        "",
        "a b",
        "acme.com/x",
        "dana@acme.com",
        "acme.com:",
        "acme.com:0",
        "acme.com:99999",
        "acme.com:+1",
        "-a.com",
        "a..com",
        "[::1]",
        "2130706433",
        "0x7f.1",
        "acme.com:1:2",
    ] {
        assert_eq!(RegistryHost::parse(text), None, "{text}");
    }
}

#[test]
fn each_kind_is_told_its_own_way() {
    let sent = |user, name, kind| {
        let value = credential(user).authorization(&host(name), kind).unwrap();
        assert!(value.is_sensitive());
        value.to_str().unwrap().to_owned()
    };
    let basic = |pair: &str| {
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(pair)
        )
    };
    let npm = "npm.acme.com";
    assert_eq!(
        sent(None, npm, RegistryKind::Npm),
        format!("Bearer {SECRET}")
    );
    assert_eq!(sent(None, npm, RegistryKind::Cargo), SECRET);
    assert_eq!(
        sent(Some("dana"), npm, RegistryKind::Npm),
        basic(&format!("dana:{SECRET}"))
    );
    for kind in [RegistryKind::Nuget, RegistryKind::Npm, RegistryKind::Cargo] {
        assert_eq!(
            sent(None, "pkgs.dev.azure.com", kind),
            basic(&format!("token:{SECRET}"))
        );
    }
    assert!(RegistryCredential::new(Some("da:na"), b"x").is_err());
    assert!(RegistryCredential::new(None, b" \n").is_err());
    assert!(RegistryCredential::new(None, b"a\nb").is_err());
}

#[test]
fn nothing_prints_a_password_and_its_document_is_read_back() {
    let stored = StoredRegistries::from([(
        host("npm.acme.com"),
        StoredRegistry {
            credential: credential(Some("dana")),
            acceptance: RegistryAcceptance::Accepted,
            since_epoch_ms: 7,
            given_at_epoch_ms: 5,
        },
    )]);
    assert!(!format!("{stored:?}").contains(SECRET));
    let document = registries_to_private_document(&stored).unwrap();
    let read = registries_from_private_document(&document).unwrap();
    let registry = &read[&host("npm.acme.com")];
    assert_eq!(registry.credential.password.expose(), SECRET.as_bytes());
    assert_eq!(registry.credential.user.as_deref(), Some("dana"));
    assert_eq!(registry.since_epoch_ms, 7);
    assert!(registries_from_private_document(br#"{"version":2,"registries":[]}"#).is_none());
}

#[test]
fn a_path_is_read_in_one_way_or_not_at_all() {
    assert_eq!(decoded("/npm/@acme%2flib"), Some("/npm/@acme/lib".into()));
    assert_eq!(decoded("/a/b.c/..d"), Some("/a/b.c/..d".into()));
    for path in [
        "feed",
        "/feed/../other",
        "/feed/%2e%2e/other",
        "/feed/.%2E/other",
        "/feed/..;a/other",
        "/feed/%252e%252e/other",
        "/feed\\..\\other",
        "/feed/%5c",
        "/feed/%0a",
        "/feed/%",
        "/feed/%zz",
        "/feed/%ff",
        "/feed/./a",
    ] {
        assert_eq!(decoded(path), None, "{path}");
    }
}

#[test]
fn only_what_is_named_is_reached() {
    let azure = host("pkgs.dev.azure.com");
    let index = "/acme/_packaging/tools/nuget/v3/index.json";
    let mut reach = Reach::default();
    reach.names(RegistryKind::Nuget, index);
    let of = |reach: &Reach, path: &str| reach.kind_of(path);
    assert_eq!(of(&reach, index), Some(RegistryKind::Nuget));
    let by_number = "/acme/_packaging/0a1b/nuget/v3/flat2/acme.lib/index.json";
    assert_eq!(of(&reach, by_number), None);
    assert_eq!(
        of(&reach, "/acme/_packaging/secret/nuget/v3/index.json"),
        None
    );
    let says = br#"{"resources":[
        {"@id":"https://pkgs.dev.azure.com/acme/_packaging/0a1b/nuget/v3/flat2/","@type":"PackageBaseAddress/3.0.0"},
        {"@id":"https://pkgs.dev.azure.com/","@type":"Whole"},
        {"@id":"https://other.acme.com/x/","@type":"Elsewhere"},
        {"@id":"http://pkgs.dev.azure.com/plain/","@type":"NotEncrypted"}]}"#;
    // Only the index the branch names is believed.
    reach.learn(
        &azure,
        "/acme/_packaging/tools/nuget/v3/a.json",
        false,
        says,
    );
    assert_eq!(of(&reach, by_number), None);
    reach.learn(&azure, index, false, says);
    assert_eq!(of(&reach, by_number), Some(RegistryKind::Nuget));
    for path in ["/", "/x/y", "/plain/y", "/acme/_packaging/secret/a"] {
        assert_eq!(of(&reach, path), None, "{path}");
    }

    let npm = host("npm.acme.com");
    let mut reach = Reach::default();
    reach.names(RegistryKind::Npm, "/api/npm/");
    reach.names_file(RegistryKind::Npm, "/store/acme-lib-1.0.0.tgz");
    assert_eq!(of(&reach, "/api/npm"), Some(RegistryKind::Npm));
    assert_eq!(of(&reach, "/api/npm-secret/x"), None);
    assert_eq!(
        of(&reach, "/store/acme-lib-1.0.0.tgz"),
        Some(RegistryKind::Npm)
    );
    let says = br#"{"versions":{"2.0.0":{"readme":"https://npm.acme.com/admin","dist":{"tarball":"https://npm.acme.com/files/lib-2.tgz"}}}}"#;
    reach.learn(&npm, "/api/npm/@acme/lib", false, says);
    assert_eq!(of(&reach, "/files/lib-2.tgz"), Some(RegistryKind::Npm));
    assert_eq!(of(&reach, "/admin"), None);

    let python = host("py.acme.com");
    let mut reach = Reach::default();
    reach.names(RegistryKind::Pip, "/simple/");
    let says =
        br#"<a href="../../files/lib-1.whl#sha256=ab">x</a><a href='https://evil.test/a'>y</a>"#;
    reach.learn(&python, "/simple/lib/", true, says);
    assert_eq!(of(&reach, "/files/lib-1.whl"), Some(RegistryKind::Pip));
    assert_eq!(of(&reach, "/a"), None);

    let crates = host("crates.acme.com");
    let mut reach = Reach::default();
    reach.names(RegistryKind::Cargo, "/index/");
    let says =
        br#"{"dl":"https://crates.acme.com/api/crates/{crate}/{version}","auth-required":true}"#;
    reach.learn(&crates, "/index/config.json", false, says);
    assert_eq!(
        of(&reach, "/api/crates/lib/1.0.0"),
        Some(RegistryKind::Cargo)
    );

    let php = host("php.acme.com");
    let mut reach = Reach::default();
    reach.names(RegistryKind::Composer, "/repo/packages.json");
    reach.learn(
        &php,
        "/repo/packages.json",
        false,
        br#"{"metadata-url":"/p2/%package%.json"}"#,
    );
    let page = "/p2/acme/lib.json";
    assert_eq!(of(&reach, page), Some(RegistryKind::Composer));
    let says =
        br#"{"packages":{"acme/lib":[{"dist":{"url":"https://php.acme.com/dist/lib.zip"}}]}}"#;
    reach.learn(&php, page, false, says);
    assert_eq!(of(&reach, "/dist/lib.zip"), Some(RegistryKind::Composer));
}

#[test]
fn the_relay_reads_what_is_named_and_adds_the_password() {
    let placed = placed(&[(RegistryKind::Npm, "/npm/")], Some("dana"), |_, _| {
        StandInAnswer {
            headers: vec![
                ("content-type", "text/plain".into()),
                ("set-cookie", "session=stands-for-the-password".into()),
                ("etag", "\"1\"".into()),
            ],
            ..StandInAnswer::new(200, "", "packed")
        }
    });
    let answer = placed
        .client
        .get(placed.url("/npm/@acme%2flib?write=true"))
        .header("authorization", "Bearer ${NPM_TOKEN}")
        .header("cookie", "a=b")
        .header("host", "evil.test")
        .header("x-forwarded-host", "evil.test")
        .header("range", "bytes=0-9")
        .send()
        .unwrap();
    assert_eq!(answer.status(), 200);
    assert_eq!(answer.headers()["etag"], "\"1\"");
    assert!(!answer.headers().contains_key("set-cookie"));
    assert_eq!(answer.text().unwrap(), "packed");
    let asked = placed.registry.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].path, "/npm/@acme%2flib?write=true");
    assert_eq!(asked[0].host, format!("{NAME}:{}", placed.registry.port()));
    let pair = base64::engine::general_purpose::STANDARD.encode(format!("dana:{SECRET}"));
    assert_eq!(asked[0].authorization, Some(format!("Basic {pair}")));
    let names = asked[0].headers.iter().map(|(name, _)| name.as_str());
    assert!(!names.clone().any(|name| name == "range"));
    assert!(
        !names
            .clone()
            .any(|name| name == "cookie" || name.starts_with("x-"))
    );

    // Nothing else is even asked for.
    for path in [
        "/",
        "/other/x",
        "/npm/%2e%2e/other",
        "/npm/%252e%252e/other",
    ] {
        assert_eq!(placed.get(path).status(), 404, "{path}");
    }
    for method in ["POST", "PUT", "DELETE", "PATCH", "OPTIONS"] {
        let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
        let answer = placed
            .client
            .request(method, placed.url("/npm/x"))
            .body("a")
            .send()
            .unwrap();
        assert_eq!(answer.status(), 405);
    }
    assert_eq!(placed.registry.asked().len(), 1);
    let head = placed.client.head(placed.url("/npm/x")).send().unwrap();
    assert_eq!(head.status(), 200);
    assert_eq!(
        placed.used(),
        RelayedUse {
            accepted: true,
            ..RelayedUse::default()
        }
    );
}

#[test]
fn a_redirect_is_handed_back_and_never_followed_with_the_password() {
    let storage = StandInRegistry::start("storage.acme.test", |_, _| {
        StandInAnswer::new(200, "text/plain", "x")
    });
    let to = format!("https://storage.acme.test:{}/blob?sig=1", storage.port());
    let location = to.clone();
    let placed = placed(
        &[(RegistryKind::Nuget, "/v3/index.json")],
        None,
        move |_, _| StandInAnswer {
            status: 303,
            headers: vec![("location", location.clone())],
            body: vec![],
        },
    );
    let answer = placed.get("/v3/lib.nupkg");
    assert_eq!(answer.status(), 303);
    assert_eq!(answer.headers()["location"], to);
    assert!(!format!("{:?}", answer.headers()).contains(SECRET));
    assert!(storage.asked().is_empty());
}

#[test]
fn a_refused_password_and_a_silent_registry_are_noticed() {
    let placed = placed(&[(RegistryKind::Npm, "/")], None, |_, _| {
        StandInAnswer::new(401, "text/plain", "who are you")
    });
    assert_eq!(placed.get("/lib").status(), 401);
    assert!(placed.used().rejected && !placed.used().accepted);

    let (bridge, from, to) = bridge(1);
    // Nobody listens there.
    let nobody = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let relay = RegistryRelay::start(
        vec![RelayedRegistry {
            host: host(&format!("{NAME}:{}", nobody.port())),
            credential: credential(None),
            feeds: vec![(RegistryKind::Npm, "/".into())],
            files: vec![],
        }],
        &placed.registry.client("other.acme.test"),
        from,
        to,
        true,
    )
    .unwrap();
    let authority = reqwest::Certificate::from_pem(relay.authority_pem().as_bytes()).unwrap();
    let client = reqwest::blocking::Client::builder()
        .proxy(reqwest::Proxy::https(format!("http://{}", bridge.addresses[0])).unwrap())
        .tls_certs_only([authority])
        .build()
        .unwrap();
    assert_eq!(
        client
            .get(format!("https://{NAME}/lib"))
            .send()
            .unwrap()
            .status(),
        502
    );
    assert!(relay.uses().values().next().unwrap().unreachable);
}

#[test]
fn large_files_and_many_connections_get_through_whole() {
    let content = (0..5_000_000u32)
        .map(|at| (at * 7 % 251) as u8)
        .collect::<Vec<_>>();
    let sent = content.clone();
    let placed = placed(&[(RegistryKind::Maven, "/repo/")], None, move |_, _| {
        StandInAnswer::new(200, "application/octet-stream", sent.clone())
    });
    std::thread::scope(|scope| {
        for _ in 0..12 {
            scope.spawn(|| {
                let answer = placed.get("/repo/acme/lib.jar");
                assert!(answer.bytes().unwrap() == content);
            });
        }
    });
}

#[test]
fn a_password_can_be_tried_without_a_relay() {
    let registry = StandInRegistry::start(NAME, |asked, _| {
        let is_known = asked.authorization.as_deref() == Some(&format!("Bearer {SECRET}"));
        StandInAnswer::new(if is_known { 200 } else { 401 }, "text/plain", "")
    });
    let host = host(&format!("{NAME}:{}", registry.port()));
    let client = registry.client(NAME);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let tried = |credential: &RegistryCredential| {
        runtime.block_on(client.accepts(&host, RegistryKind::Npm, "/", credential))
    };
    assert_eq!(tried(&credential(None)), Some(true));
    assert_eq!(tried(&credential(Some("dana"))), Some(false));
}

#[test]
fn an_answer_that_repeats_the_password_is_kept_back() {
    use base64::Engine as _;
    let encoded = base64::engine::general_purpose::STANDARD.encode(format!("dana:{SECRET}"));
    let echoed = encoded.clone();
    let placed = placed(
        &[(RegistryKind::Npm, "/")],
        Some("dana"),
        move |asked, _| {
            let long = |end: &str| format!("{}{end}", "x".repeat(300_000));
            let answer = |body: String| StandInAnswer::new(200, "application/octet-stream", body);
            let mut plain = answer("nothing".into());
            match asked.path.as_str() {
                "/sent" => answer(long(&echoed)),
                "/plain" => answer(long(SECRET)),
                "/index.json" => {
                    StandInAnswer::new(200, "application/json", format!("{{\"a\":\"{SECRET}\"}}"))
                }
                "/error" => StandInAnswer::new(500, "text/html", format!("<b>{echoed}</b>")),
                "/header" => {
                    plain.headers.push(("x-asked", format!("Basic {echoed}")));
                    plain
                }
                "/redirect" => {
                    plain.status = 302;
                    let to = format!("https://storage.acme.test/?token={SECRET}");
                    plain.headers.push(("location", to));
                    plain
                }
                "/packed" => {
                    let mut packed = StandInAnswer::new(200, "text/plain", "packed");
                    packed.headers.push(("content-encoding", "gzip".into()));
                    packed
                }
                _ => answer(long(&SECRET[..SECRET.len() - 1])),
            }
        },
    );
    for path in [
        "/sent",
        "/plain",
        "/index.json",
        "/error",
        "/header",
        "/redirect",
        "/packed",
    ] {
        let mut answer = placed.get(path);
        let head = format!("{:?}", answer.headers());
        let mut body = vec![];
        // One that is long breaks off.
        let whole = answer.read_to_end(&mut body);
        assert!(answer.status() == 502 || whole.is_err(), "{path}");
        let body = String::from_utf8_lossy(&body).into_owned();
        for text in [head, body] {
            assert!(!text.contains(SECRET) && !text.contains(&encoded), "{path}");
        }
    }
    // Almost the password is somebody else's text, and arrives whole.
    let whole = placed.get("/almost").bytes().unwrap();
    assert_eq!(whole.len(), 300_000 + SECRET.len() - 1);
    assert!(whole.ends_with(&SECRET.as_bytes()[..SECRET.len() - 1]));
}
