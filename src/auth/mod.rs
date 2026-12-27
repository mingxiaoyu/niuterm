//! Gateway peer-credential and administrator header verification (fail-closed).

use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerCred {
    pub uid: u32,
    pub gid: u32,
    pub pid: i32,
}

/// Authenticated fnOS administrator user ID, inserted by the auth middleware.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthenticatedUser(pub u32);

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AuthError {
    #[error("untrusted gateway peer uid {actual}, expected {expected}")]
    UntrustedPeer { actual: u32, expected: u32 },
    #[error("untrusted gateway peer gid {actual}, expected {expected}")]
    UntrustedGroup { actual: u32, expected: u32 },
    #[error("invalid X-Trim-Userid header")]
    InvalidUserId,
    #[error("administrator flag missing or not true")]
    NotAdmin,
    #[error("unexpected origin")]
    InvalidOrigin,
}

/// Verify the Unix Socket peer and fnOS gateway headers.
///
/// All requests (static assets, API, WebSocket, lease renewal) must pass this
/// check. Never relax socket permissions or run as root to bypass it.
pub fn verify_peer(
    cred: &PeerCred,
    trusted_uid: u32,
    trusted_gid: Option<u32>,
    user_id: &str,
    is_admin: &str,
) -> Result<u32, AuthError> {
    if cred.uid != trusted_uid {
        return Err(AuthError::UntrustedPeer {
            actual: cred.uid,
            expected: trusted_uid,
        });
    }
    if let Some(gid) = trusted_gid
        && cred.gid != gid
    {
        return Err(AuthError::UntrustedGroup {
            actual: cred.gid,
            expected: gid,
        });
    }
    if user_id.is_empty() || !user_id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(AuthError::InvalidUserId);
    }
    if is_admin != "true" {
        return Err(AuthError::NotAdmin);
    }
    user_id.parse::<u32>().map_err(|_| AuthError::InvalidUserId)
}

/// Parse a `host[:port]` authority (supports bracketed IPv6) into
/// `(lowercase_host, port)`.
fn parse_host_port(authority: &str) -> Option<(String, Option<u16>)> {
    let authority = authority.trim();
    if authority.is_empty() || authority.contains('@') || authority.contains('/') {
        return None;
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = format!("[{}]", rest[..end].to_ascii_lowercase());
        let after = &rest[end + 1..];
        let port = if after.is_empty() {
            None
        } else {
            Some(after.strip_prefix(':')?.parse().ok()?)
        };
        return Some((host, port));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() && !host.contains(':') => {
            Some((host.to_ascii_lowercase(), Some(port.parse().ok()?)))
        }
        Some(_) => None,
        None => Some((authority.to_ascii_lowercase(), None)),
    }
}

fn parse_origin(origin: &str) -> Option<(bool, String, Option<u16>)> {
    let (scheme, rest) = origin.split_once("://")?;
    let https = match scheme.to_ascii_lowercase().as_str() {
        "https" => true,
        "http" => false,
        _ => return None,
    };
    let authority = rest.split('/').next().unwrap_or("");
    let (host, port) = parse_host_port(authority)?;
    Some((https, host, port))
}

/// fnOS FN Connect / mobile app origins use these HTTPS domains.
fn is_fn_connect_host(host: &str) -> bool {
    host == "fnos.net"
        || host.ends_with(".fnos.net")
        || host == "5ddd.com"
        || host.ends_with(".5ddd.com")
}

/// Verify same-origin for requests that carry an `Origin` header.
///
/// An absent `Origin` is allowed because the fnOS gateway may not forward it.
/// Compatibility with the fnOS gateway (same behavior as the gateway proxy):
/// - `Sec-Fetch-Site: same-origin` is trusted; cross-site/same-site is rejected.
/// - the gateway strips the port from `Host` (e.g. `Host: nas.local` while
///   `Origin: http://nas.local:5666`), so a portless `Host` matches by hostname.
/// - FN Connect / app WebSocket origins on fnOS domains are allowed when the
///   gateway rewrites `Host` to `localhost` or a LAN IP.
pub fn verify_origin(
    origin: Option<&str>,
    host: Option<&str>,
    sec_fetch_site: Option<&str>,
    is_websocket: bool,
    allowed_origins: &[String],
) -> Result<(), AuthError> {
    let Some(origin) = origin.filter(|o| !o.is_empty()) else {
        return Ok(());
    };
    let (https, origin_host, origin_port) = parse_origin(origin).ok_or(AuthError::InvalidOrigin)?;
    let site = sec_fetch_site.unwrap_or("").to_ascii_lowercase();
    if site == "cross-site" || site == "same-site" {
        return Err(AuthError::InvalidOrigin);
    }
    if site == "same-origin" {
        return Ok(());
    }
    let Some((host_name, host_port)) = host.and_then(parse_host_port) else {
        return Err(AuthError::InvalidOrigin);
    };
    if host_name != origin_host {
        if allowed_origins
            .iter()
            .any(|allowed| allowed.trim().eq_ignore_ascii_case(origin))
        {
            return Ok(());
        }
        if is_websocket && https && is_fn_connect_host(&origin_host) {
            return Ok(());
        }
        return Err(AuthError::InvalidOrigin);
    }
    // Gateway strips Host port; absence of a port means hostname match is enough.
    let Some(host_port) = host_port else {
        return Ok(());
    };
    let origin_default_port = if https { 443 } else { 80 };
    if origin_port.unwrap_or(origin_default_port) == host_port {
        Ok(())
    } else {
        Err(AuthError::InvalidOrigin)
    }
}

/// Full request check: peer credentials, gateway headers and same-origin.
#[allow(clippy::too_many_arguments)]
pub fn verify_request(
    cred: &PeerCred,
    cfg: &crate::config::Config,
    user_id: Option<&str>,
    is_admin: Option<&str>,
    origin: Option<&str>,
    host: Option<&str>,
    sec_fetch_site: Option<&str>,
    is_websocket: bool,
    skip_origin: bool,
) -> Result<u32, AuthError> {
    if !skip_origin {
        verify_origin(
            origin,
            host,
            sec_fetch_site,
            is_websocket,
            &cfg.allowed_origins(),
        )?;
    }
    verify_peer(
        cred,
        cfg.trusted_gateway_uid,
        cfg.trusted_gateway_gid,
        user_id.unwrap_or(""),
        is_admin.unwrap_or(""),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_untrusted_peer() {
        let cred = PeerCred {
            uid: 1000,
            gid: 1000,
            pid: 1,
        };
        assert_eq!(
            verify_peer(&cred, 0, None, "1000", "true"),
            Err(AuthError::UntrustedPeer {
                actual: 1000,
                expected: 0
            })
        );
    }

    #[test]
    fn accepts_digits_and_admin_only() {
        let cred = PeerCred {
            uid: 0,
            gid: 0,
            pid: 1,
        };
        assert_eq!(verify_peer(&cred, 0, None, "1001", "true"), Ok(1001));
        assert_eq!(
            verify_peer(&cred, 0, None, "1001", "false"),
            Err(AuthError::NotAdmin)
        );
        assert_eq!(
            verify_peer(&cred, 0, None, "root", "true"),
            Err(AuthError::InvalidUserId)
        );
    }

    #[test]
    fn skip_origin_still_verifies_peer() {
        use crate::config::Config;
        use clap::Parser;

        let cfg = Config::parse_from(["niuterm"]);
        let cred = PeerCred {
            uid: 0,
            gid: 0,
            pid: 1,
        };
        assert_eq!(
            verify_request(
                &cred,
                &cfg,
                Some("1000"),
                Some("true"),
                Some("https://evil.example"),
                Some("nas.local"),
                None,
                true,
                true
            ),
            Ok(1000)
        );
        assert_eq!(
            verify_request(
                &cred,
                &cfg,
                Some("1000"),
                Some("false"),
                Some("https://evil.example"),
                Some("nas.local"),
                None,
                true,
                true
            ),
            Err(AuthError::NotAdmin)
        );
    }

    #[test]
    fn origin_matches_host() {
        assert_eq!(
            verify_origin(None, Some("nas.local:8443"), None, false, &[]),
            Ok(())
        );
        assert_eq!(
            verify_origin(
                Some("https://nas.local:8443"),
                Some("nas.local:8443"),
                None,
                false,
                &[]
            ),
            Ok(())
        );
        assert_eq!(
            verify_origin(
                Some("http://nas.local:5666"),
                Some("nas.local"),
                None,
                false,
                &[]
            ),
            Ok(())
        );
        assert_eq!(
            verify_origin(
                Some("https://evil.example"),
                Some("nas.local:8443"),
                None,
                false,
                &[]
            ),
            Err(AuthError::InvalidOrigin)
        );
    }

    #[test]
    fn origin_handles_gateway_rewrites() {
        // Sec-Fetch-Site same-origin trusted even when gateway rewrites Host.
        assert_eq!(
            verify_origin(
                Some("http://nas.local:5666"),
                Some("localhost"),
                Some("same-origin"),
                false,
                &[]
            ),
            Ok(())
        );
        // Cross-site / same-site always rejected.
        assert_eq!(
            verify_origin(
                Some("http://nas.local:5666"),
                Some("localhost"),
                Some("cross-site"),
                false,
                &[]
            ),
            Err(AuthError::InvalidOrigin)
        );
        // FN Connect WebSocket origins allowed when Host is rewritten.
        assert_eq!(
            verify_origin(
                Some("https://abc.app.5ddd.com:5666"),
                Some("localhost"),
                None,
                true,
                &[]
            ),
            Ok(())
        );
        // Same FN Connect origin rejected for plain HTTP assets.
        assert_eq!(
            verify_origin(
                Some("https://abc.app.5ddd.com:5666"),
                Some("localhost"),
                None,
                false,
                &[]
            ),
            Err(AuthError::InvalidOrigin)
        );
        // Explicit allowlist.
        assert_eq!(
            verify_origin(
                Some("https://proxy.example"),
                Some("localhost"),
                None,
                false,
                &["https://proxy.example".to_owned()]
            ),
            Ok(())
        );
    }
}
