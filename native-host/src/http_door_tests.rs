use crate::{StandaloneEnv, StandaloneOptions};
use spacetimedb::config::CertificateAuthority;
use spacetimedb::db::{Config, Storage};
use spacetimedb::util::jobs::JobCores;
use spacetimedb_client_api::auth::{validate_token, SpacetimeAuth, TokenClaims};
use spacetimedb_client_api::http_door;
use spacetimedb_client_api::routes::{database::DatabaseRoutes, identity::IdentityRoutes, router};
use spacetimedb_paths::cli::{PrivKeyPath, PubKeyPath};
use spacetimedb_paths::server::ServerDataDir;
use spacetimedb_paths::FromPathUnchecked;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The port of a Host that has no database, so an admitted request for one gets 404.
#[tokio::test]
async fn the_http_port_answers_only_the_operator() {
    let directory = tempfile::tempdir().unwrap();
    let at = |name: &str| directory.path().join(name);
    let data = Arc::new(ServerDataDir::from_path_unchecked(at("data")));
    data.create().unwrap();
    let keys = CertificateAuthority {
        jwt_pub_key_path: PubKeyPath(at("public")),
        jwt_priv_key_path: PrivKeyPath(at("private")),
    };
    keys.get_or_create_keys().unwrap();
    let options = StandaloneOptions {
        db_config: Config {
            storage: Storage::Memory,
            page_pool_max_size: None,
        },
        durability: Default::default(),
        websocket: Default::default(),
        module_http: Default::default(),
        wasm: Default::default(),
        v8: Default::default(),
    };
    let env = StandaloneEnv::init(options, &keys, data, JobCores::without_pinned_cores())
        .await
        .unwrap();
    let token_file = at("operator-token");
    http_door::read_operator(&*env, &token_file).await.unwrap();
    let operator = std::fs::read_to_string(token_file).unwrap();
    let Ok(stranger) = SpacetimeAuth::alloc(&*env).await else {
        panic!("the Host signed no token");
    };
    let other_keys = spacetimedb::auth::JwtKeys::generate().unwrap();
    let forge = |claims: TokenClaims| claims.encode_and_sign(&other_keys.private).unwrap().1;
    let claims = validate_token(&*env, &operator).await.unwrap();
    let forged = forge(TokenClaims::new(claims.issuer, claims.subject));
    let issuer = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let issuer_url = format!("http://{}", issuer.local_addr().unwrap());
    let foreign = forge(TokenClaims::new(issuer_url.into(), "stranger".into()));
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    tokio::spawn(async move {
        while issuer.accept().await.is_ok() {
            count.fetch_add(1, Ordering::SeqCst);
        }
    });

    let routes = router(
        &env,
        DatabaseRoutes::default(),
        IdentityRoutes::default(),
        axum::Router::new(),
    );
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = listener.local_addr().unwrap();
    let guarded = http_door::guard(routes.with_state(env.clone()), env, port.ip());
    tokio::spawn(async move { axum::serve(listener, guarded).await });

    for (expected, method, path) in [
        (200, "GET", "/v1/ping"),
        (404, "GET", "/v1/database/realm/identity"),
        (404, "GET", "/v1/database/realm/names"),
        (404, "POST", "/v1/database/realm/call-from-database/receive"),
        (200, "OPTIONS", "/v1/database/realm/sql"),
    ] {
        assert_eq!(
            ask(port, method, path, None).await,
            expected,
            "{method} {path}"
        );
    }
    for (method, path) in [
        ("GET", "/v1/database/realm/subscribe"),
        ("POST", "/v1/database/realm/sql"),
        ("POST", "/v1/database/realm/call/claim_operator"),
        ("GET", "/v1/database/realm/schema"),
        ("GET", "/v1/database/realm/logs"),
        ("GET", "/v1/database/realm/route/page"),
        ("GET", "/v1/database/realm"),
        ("PUT", "/v1/database/realm"),
        ("PUT", "/v1/database/realm/names"),
        ("POST", "/v1/database"),
        ("POST", "/v1/identity"),
        ("GET", "/v1/metrics"),
        ("GET", "/internal/heap"),
        ("GET", "/v1/database/realm/call-from-database/../sql"),
        ("GET", "/v1/database/realm/call-from-database/receive"),
        ("GET", "/nowhere"),
    ] {
        for token in [None, Some(stranger.creds.token()), Some(&foreign)] {
            assert_eq!(ask(port, method, path, token).await, 403, "{method} {path}");
        }
        assert_eq!(
            ask(port, method, path, Some(&forged)).await,
            401,
            "{method} {path}"
        );
    }
    // Another person's token opens nothing, and the port asks no issuer about it.
    for path in [
        "/v1/ping",
        "/v1/database/realm/identity",
        "/v1/database/realm/names",
    ] {
        assert_eq!(ask(port, "GET", path, Some(&foreign)).await, 403, "{path}");
        let path = format!("{path}?token={foreign}");
        assert_eq!(ask(port, "GET", &path, None).await, 403, "{path}");
    }
    let sql = format!("/v1/database/realm/sql?token={foreign}");
    assert_eq!(ask(port, "POST", &sql, None).await, 403);
    // The caller sends a whole Module before it reads why the port refuses it.
    let module = vec![0; 40 << 20];
    let publish = send(port, "PUT", "/v1/database/realm", None, &module);
    assert_eq!(publish.await, 403);
    let peer_call = "/v1/database/realm/call-from-database/receive";
    ask(port, "POST", peer_call, Some(&foreign)).await;
    assert_eq!(asked.load(Ordering::SeqCst), 0);

    for (expected, method, path) in [
        (404, "POST", "/v1/database/realm/sql"),
        (404, "GET", "/v1/database/realm/schema"),
        (200, "POST", "/v1/identity"),
        (200, "GET", "/v1/metrics"),
        (404, "GET", "/nowhere"),
    ] {
        let status = ask(port, method, path, Some(&operator)).await;
        assert_eq!(status, expected, "{method} {path}");
    }
}

/// The status that the port answers with.
async fn ask(port: SocketAddr, method: &str, path: &str, token: Option<&str>) -> u16 {
    send(port, method, path, token, b"").await
}

async fn send(
    port: SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: &[u8],
) -> u16 {
    let length = body.len();
    let token = token.map_or(String::new(), |token| {
        format!("Authorization: Bearer {token}\r\n")
    });
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {port}\r\nConnection: close\r\nContent-Length: {length}\r\n{token}\r\n"
    );
    let mut stream = TcpStream::connect(port).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    stream.write_all(body).await.unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.unwrap();
    let answer = String::from_utf8_lossy(&answer);
    answer.split(' ').nth(1).unwrap().parse().unwrap()
}
