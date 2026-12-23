//! Who may use the HTTP port. Web pages of other sites may not, and only the Operator creates a database.

use crate::auth::SpacetimeAuth;
use crate::{ControlStateDelegate, NodeDelegate};
use anyhow::{anyhow, Context, Result};
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::{ErrorResponse, IntoResponse, Response};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use http::uri::Authority;
use http::{header, HeaderName, StatusCode, Uri};
use serde::Deserialize;
use spacetimedb::identity::Identity;
use std::fs::{read_to_string, OpenOptions};
use std::io::{ErrorKind, Write};
use std::net::{IpAddr, Ipv4Addr};
use std::os::unix::fs::OpenOptionsExt;
use std::sync::OnceLock;

/// Names the file that holds the Operator's token.
const TOKEN_FILE: &str = "LYRACORE_NATIVE_OPERATOR_TOKEN";

static OPERATOR: OnceLock<Identity> = OnceLock::new();

/// Learns who the Operator is from the token file. The first start makes the token, which only the
/// user that runs the Host can read. Call this before the port opens.
pub async fn know_operator(
    ctx: &(impl NodeDelegate + ControlStateDelegate + ?Sized),
) -> Result<()> {
    let Some(path) = std::env::var_os(TOKEN_FILE) else {
        log::warn!("{TOKEN_FILE} is not set, so nobody can create a database on this Host");
        return Ok(());
    };
    let shown = path.display();
    let token = match read_to_string(&path) {
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let operator = SpacetimeAuth::alloc(ctx).await;
            let operator = operator.map_err(|_| anyhow!("cannot sign a token for the Operator"))?;
            let token = operator.creds.token();
            let mut options = OpenOptions::new();
            let file = options.write(true).create_new(true).mode(0o600).open(&path);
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

/// Whose token this is. The port checks the signature when somebody uses the token.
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

pub(crate) fn allow_creation(auth: &SpacetimeAuth) -> Result<(), ErrorResponse> {
    if OPERATOR.get() == Some(&auth.claims.identity) {
        return Ok(());
    }
    let refusal = format!(
        "Only the Operator may create a database. {TOKEN_FILE} names the file with their token."
    );
    Err((StatusCode::FORBIDDEN, refusal).into())
}

/// Middleware that refuses what a page of another site can make a browser send. Its state is the
/// address that the port listens on.
pub async fn refuse_other_sites(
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
