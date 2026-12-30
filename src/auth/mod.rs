//! Gateway peer-credential and user identity header verification (fail-closed).

use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerCred {
    pub uid: u32,
    pub gid: u32,
    pub pid: i32,
}

/// Authenticated fnOS user identity, inserted by the auth middleware.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedUser {
    pub uid: u32,
    pub username: String,
    pub is_admin: bool,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AuthError {
    #[error("untrusted gateway peer uid {actual}, expected {expected}")]
    UntrustedPeer { actual: u32, expected: u32 },
    #[error("untrusted gateway peer gid {actual}, expected {expected}")]
    UntrustedGroup { actual: u32, expected: u32 },
    #[error("invalid X-Trim-Userid header")]
    InvalidUserId,
    #[error("invalid X-Trim-Isadmin header")]
    InvalidIsAdmin,
    #[error("invalid X-Trim-Username header")]
    InvalidUsername,
    #[error("unexpected origin")]
    InvalidOrigin,
}

/// Reject usernames that could escape or confuse the per-user data directory.
/// Only single-component names made of letters/digits and `_.-` are accepted.
pub fn validate_username(username: &str) -> bool {
    let mut chars = username.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if username.len() > 64 || username.contains("..") || first == '.' {
        return false;
    }
    username
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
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
    username: &str,
) -> Result<AuthenticatedUser, AuthError> {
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
    let is_admin = match is_admin {
        "true" => true,
        "false" => false,
        _ => return Err(AuthError::InvalidIsAdmin),
    };
    if !validate_username(username) {
        return Err(AuthError::InvalidUsername);
    }
    let uid = user_id
        .parse::<u32>()
        .map_err(|_| AuthError::InvalidUserId)?;
    Ok(AuthenticatedUser {
        uid,
        username: username.to_owned(),
        is_admin,
    })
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
    username: Option<&str>,
    origin: Option<&str>,
    host: Option<&str>,
    sec_fetch_site: Option<&str>,
    is_websocket: bool,
    skip_origin: bool,
) -> Result<AuthenticatedUser, AuthError> {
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
        username.unwrap_or(""),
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
            verify_peer(&cred, 0, None, "1000", "true", "alice"),
            Err(AuthError::UntrustedPeer {
                actual: 1000,
                expected: 0
            })
        );
    }

    #[test]
    fn accepts_all_valid_gateway_users() {
        let cred = PeerCred {
            uid: 0,
            gid: 0,
            pid: 1,
        };
        let expected_admin = AuthenticatedUser {
            uid: 1001,
            username: "alice".to_owned(),
            is_admin: true,
        };
        assert_eq!(
            verify_peer(&cred, 0, None, "1001", "true", "alice"),
            Ok(expected_admin)
        );
        assert_eq!(
            verify_peer(&cred, 0, None, "1001", "false", "alice"),
            Ok(AuthenticatedUser {
                uid: 1001,
                username: "alice".to_owned(),
                is_admin: false,
            })
        );
        assert_eq!(
            verify_peer(&cred, 0, None, "root", "true", "alice"),
            Err(AuthError::InvalidUserId)
        );
        assert_eq!(
            verify_peer(&cred, 0, None, "1001", "maybe", "alice"),
            Err(AuthError::InvalidIsAdmin)
        );
        assert_eq!(
            verify_peer(&cred, 0, None, "1001", "true", ""),
            Err(AuthError::InvalidUsername)
        );
    }

    #[test]
    fn validates_usernames_against_path_traversal() {
        for ok in ["abc", "alice-01", "user.name", "User_01"] {
            assert!(validate_username(ok), "{ok} should be accepted");
        }
        for bad in [
            "",
            ".",
            "..",
            "../admin",
            "a/b",
            "a\\b",
            "a..b",
            ".hidden",
            "用户",
            "a b",
            "a: b",
            "abc\n",
            &"a".repeat(65),
        ] {
            assert!(!validate_username(bad), "{bad:?} should be rejected");
        }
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
                Some("false"),
                Some("alice"),
                Some("https://evil.example"),
                Some("nas.local"),
                None,
                true,
                true
            ),
            Ok(AuthenticatedUser {
                uid: 1000,
                username: "alice".to_owned(),
                is_admin: false,
            })
        );
        assert_eq!(
            verify_request(
                &cred,
                &cfg,
                Some("1000"),
                Some("true"),
                Some("../admin"),
                Some("https://evil.example"),
                Some("nas.local"),
                None,
                true,
                true
            ),
            Err(AuthError::InvalidUsername)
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
