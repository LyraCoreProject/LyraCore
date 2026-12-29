//! Who may use the HTTP port: the Operator, and no web page of another site.

use crate::auth::{AuthorizationRejection, SpacetimeAuth, SpacetimeAuthHeader, SpacetimeCreds};
use crate::{ControlStateDelegate, NodeDelegate};
use anyhow::{anyhow, Context, Result};
use axum::body::Body;
use axum::extract::{FromRequestParts, MatchedPath, Request, State};
use axum::middleware::{from_fn_with_state, Next};
use axum::response::{IntoResponse, Response};
use axum::Router;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use futures::StreamExt;
use http::uri::Authority;
use http::{header, HeaderName, Method, StatusCode, Uri};
use serde::Deserialize;
use spacetimedb::identity::Identity;
use std::fs::{read_to_string, OpenOptions};
use std::io::{ErrorKind, Write};
use std::net::{IpAddr, Ipv4Addr};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::time::timeout;

/// Names the file that holds the Operator's token.
const TOKEN_FILE: &str = "LYRACORE_NATIVE_OPERATOR_TOKEN";

const NOT_THE_OPERATOR: &str = "Only the Operator may use this port, and this request does not \
carry their token. LYRACORE_NATIVE_OPERATOR_TOKEN names the file that holds it, which is \
.lyracore/native-owner-token by default. Pass --config-path .lyracore/native-cli.toml to `spacetime`.";

const PEER_CALL: &str = "/v1/database/:name_or_identity/call-from-database/:reducer";

const REFUSED_BODY_BYTES: usize = 64 << 20;
const REFUSED_BODY_TIME: Duration = Duration::from_secs(10);

static OPERATOR: OnceLock<Identity> = OnceLock::new();

/// Learns who the Operator is from the file that the environment names. Call this before the port opens.
pub async fn know_operator(
    ctx: &(impl NodeDelegate + ControlStateDelegate + ?Sized),
) -> Result<()> {
    let Some(path) = std::env::var_os(TOKEN_FILE) else {
        log::warn!("{TOKEN_FILE} is not set, so nobody can use the HTTP port of this Host");
        return Ok(());
    };
    read_operator(ctx, Path::new(&path)).await
}

/// If the file is missing, this writes the token of a new Operator, who owns no existing Realm.
pub async fn read_operator(
    ctx: &(impl NodeDelegate + ControlStateDelegate + ?Sized),
    path: &Path,
) -> Result<()> {
    let shown = path.display();
    let token = match read_to_string(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let operator = SpacetimeAuth::alloc(ctx).await;
            let operator = operator.map_err(|_| anyhow!("cannot sign a token for the Operator"))?;
            let token = operator.creds.token();
            let mut options = OpenOptions::new();
            let file = options.write(true).create_new(true).mode(0o600).open(path);
            file.and_then(|mut file| file.write_all(token.as_bytes()))
                .with_context(|| format!("cannot write the Operator's token to {shown}"))?;
            token.to_owned()
        }
        read => read.with_context(|| format!("cannot read the Operator's token from {shown}"))?,
    };
    let operator =
        identity(token.trim()).with_context(|| format!("{shown} does not hold a token"))?;
    let _ = OPERATOR.set(operator);
    Ok(())
}

/// Whose token this claims to be. `refuse_strangers` checks the signature.
fn identity(token: &str) -> Option<Identity> {
    #[derive(Deserialize)]
    struct Claims {
        iss: String,
        sub: String,
    }
    let payload = URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?;
    let Claims { iss, sub } = serde_json::from_slice(&payload).ok()?;
    Some(Identity::from_claims(&iss, &sub))
}

/// Puts both rules in front of every route of the finished `router`. `listen` is the address that the
/// port listens on.
pub fn guard<S>(router: Router, ctx: S, listen: IpAddr) -> Router
where
    S: NodeDelegate + Clone + 'static,
{
    router
        .layer(axum::Extension(listen))
        .layer(from_fn_with_state(ctx, refuse_strangers::<S>))
        .layer(from_fn_with_state(listen, refuse_other_sites))
}

async fn refuse_strangers<S: NodeDelegate>(
    State(ctx): State<S>,
    request: Request,
    next: Next,
) -> Response {
    let route = request.extensions().get().map(MatchedPath::as_str);
    let route = route.unwrap_or_default();
    // A Peer Shard calls with a token of its own, which this route checks with the key of this Host.
    if request.method() == Method::POST && route == PEER_CALL {
        return next.run(request).await;
    }
    let open = open_to_strangers(request.method(), route);
    let (mut parts, body) = request.into_parts();
    let admitted = match SpacetimeCreds::from_request_parts(&parts) {
        Ok(None) => open,
        Ok(Some(creds)) => {
            let claimed = identity(creds.token());
            claimed.is_some() && claimed.as_ref() == OPERATOR.get()
        }
        Err(error) => return refuse(AuthorizationRejection::from(error), body).await,
    };
    if !admitted {
        return refuse((StatusCode::FORBIDDEN, NOT_THE_OPERATOR), body).await;
    }
    // The comparison comes first, so that this Host asks only the issuer of its own Operator about a
    // signature.
    if let Err(rejection) = SpacetimeAuthHeader::from_request_parts(&mut parts, &ctx).await {
        return refuse(rejection, body).await;
    }
    next.run(Request::from_parts(parts, body)).await
}

/// Reads what the caller still sends, because most programs report a broken pipe instead of the
/// refusal when the port closes while they send. A Module of a refused publish fits in the limit.
async fn refuse(refusal: impl IntoResponse, body: Body) -> Response {
    let mut left = REFUSED_BODY_BYTES;
    let mut chunks = body.into_data_stream();
    let read = async {
        while let Some(Ok(chunk)) = chunks.next().await {
            let Some(rest) = left.checked_sub(chunk.len()) else {
                break;
            };
            left = rest;
        }
    };
    let _ = timeout(REFUSED_BODY_TIME, read).await;
    refusal.into_response()
}

/// Whether a request may come without a token. None of these answers with rows of a Shard.
fn open_to_strangers(method: &Method, route: &str) -> bool {
    // A browser asks with OPTIONS, and without the token, before a local page may send it.
    if method == Method::OPTIONS {
        return true;
    }
    match route {
        "/v1/ping" => true,
        // The `spacetime` CLI looks up a Shard's name and identity without its token.
        "/v1/database/:name_or_identity/identity" | "/v1/database/:name_or_identity/names" => {
            method == Method::GET
        }
        _ => false,
    }
}

/// Refuses what a page of another site can make a browser send.
async fn refuse_other_sites(
    State(listen): State<IpAddr>,
    request: Request,
    next: Next,
) -> Response {
    let refusal = refusal(&request, listen);
    match refusal {
        Some(refusal) => (StatusCode::FORBIDDEN, refusal).into_response(),
        None => next.run(request).await,
    }
}

/// A browser puts the site of the page in `Origin`; other programs send none. A site can also point
/// its own name at this machine, so that the browser takes both for one site. `Host` then holds that
/// name, so the port answers to addresses only.
fn refusal<B>(request: &http::Request<B>, listen: IpAddr) -> Option<&'static str> {
    let read = |name: HeaderName| {
        let value = request.headers().get(name)?;
        Some(value.to_str().unwrap_or_default())
    };
    // HTTP/2 sends the authority instead of `Host`.
    let authority = request.uri().authority().map(Authority::as_str);
    let host = read(header::HOST).or(authority).unwrap_or_default();
    let ours = |ip: IpAddr| ip.is_loopback() || ip == listen || listen.is_unspecified();
    if !address(host).is_some_and(ours) {
        return Some("Use the IP address that this port listens on, or localhost.");
    }
    let local = |origin| address(origin).is_some_and(|ip| ip.is_loopback());
    if !read(header::ORIGIN).is_none_or(local) {
        return Some("This port does not answer web pages of other sites.");
    }
    None
}

/// The address in a `Host` or `Origin` header. The only name that has one is `localhost`.
fn address(header: &str) -> Option<IpAddr> {
    let uri: Uri = header.parse().ok()?;
    let host = uri.host()?;
    if host.eq_ignore_ascii_case("localhost") {
        return Some(Ipv4Addr::LOCALHOST.into());
    }
    host.trim_matches(['[', ']']).parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::TokenClaims;
    use spacetimedb::auth::JwtKeys;

    const LOOPBACK: &str = "127.0.0.1";

    fn admits(listen: &str, host: &str, origin: Option<&str>) -> bool {
        let mut request = http::Request::builder().header(header::HOST, host);
        if let Some(origin) = origin {
            request = request.header(header::ORIGIN, origin);
        }
        refusal(&request.body(()).unwrap(), listen.parse().unwrap()).is_none()
    }

    #[test]
    fn a_request_without_a_host_header_uses_its_authority() {
        let listen = LOOPBACK.parse().unwrap();
        for (uri, expected) in [
            ("http://localhost:3000/v1/ping", true),
            ("http://example.com:3000/v1/ping", false),
            ("/v1/ping", false),
        ] {
            let request = http::Request::builder().uri(uri).body(()).unwrap();
            assert_eq!(refusal(&request, listen).is_none(), expected, "{uri}");
        }
    }

    #[test]
    fn programs_and_local_pages_pass() {
        for host in [
            "127.0.0.1:3000",
            "localhost:3000",
            "LocalHost",
            "[::1]:3000",
            "127.0.0.1:13000",
        ] {
            assert!(admits(LOOPBACK, host, None), "{host}");
            for origin in [
                "http://localhost:5173",
                "http://127.0.0.1:3000",
                "https://[::1]:8443",
            ] {
                assert!(admits(LOOPBACK, host, Some(origin)), "{host} {origin}");
            }
        }
    }

    #[test]
    fn pages_of_other_sites_are_refused() {
        for origin in [
            "https://example.com",
            "http://localhost.example.com",
            "http://127.0.0.1.example.com:3000",
            "http://192.168.1.5:3000",
            "null",
            "",
        ] {
            assert!(
                !admits(LOOPBACK, "127.0.0.1:3000", Some(origin)),
                "{origin}"
            );
        }
    }

    #[test]
    fn other_names_for_this_machine_are_refused() {
        for listen in [LOOPBACK, "192.168.1.5", "0.0.0.0", "::"] {
            for host in [
                "example.com:3000",
                "localhost.example.com:3000",
                "127.0.0.1.example.com",
                "",
            ] {
                assert!(!admits(listen, host, None), "{listen} {host}");
            }
        }
    }

    #[test]
    fn the_listen_address_decides_which_addresses_pass() {
        let lan = "192.168.1.5:3000";
        assert!(!admits(LOOPBACK, lan, None));
        assert!(!admits("192.168.1.6", lan, None));
        for listen in ["192.168.1.5", "0.0.0.0", "::"] {
            assert!(admits(listen, lan, None), "{listen}");
            assert!(admits(listen, "127.0.0.1:3000", None), "{listen}");
            assert!(
                !admits(listen, lan, Some("https://example.com")),
                "{listen}"
            );
        }
    }

    #[test]
    fn a_token_names_its_identity() {
        let claims = TokenClaims::new("localhost".into(), "operator".into());
        let (_, token) = claims
            .encode_and_sign(&JwtKeys::generate().unwrap().private)
            .unwrap();
        assert_eq!(identity(&token), Some(claims.id()));
        for broken in ["", "token", "a.b.c"] {
            assert_eq!(identity(broken), None, "{broken}");
        }
    }
}
