use crate::json_util::js_trim;

pub const DEFAULT_RELAY_URL: &str = "https://stream.splitgrid.dev";
pub const DEV_RELAY_TOKEN: &str = "dev";
pub const MAX_WS_MESSAGE_BYTES: u64 = 64 * 1024 * 1024;

#[uniffi::export]
pub fn default_relay_url() -> String {
    DEFAULT_RELAY_URL.to_string()
}

/// Where the viewer socket goes, and how it authenticates.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum RelayTarget {
    /// A real relay over TLS, with the WorkOS access token.
    Authenticated { socket_url: String },
    /// Dev mode: a local relay (`DEV_FAKE_AUTH=1`) over plain ws, with bearer token `"dev"`.
    Dev { socket_url: String },
}

impl RelayTarget {
    pub fn socket_url(&self) -> &str {
        match self {
            RelayTarget::Authenticated { socket_url } | RelayTarget::Dev { socket_url } => socket_url,
        }
    }

    /// Converts `wss://...` → `https://...` and `ws://...` → `http://...`, keeping host and port, replacing path.
    pub(crate) fn http_base(&self) -> Option<String> {
        let url = self.socket_url();
        let (scheme, rest) = url.split_once("://")?;
        let http_scheme = match scheme {
            "wss" => "https",
            "ws" => "http",
            _ => return None,
        };
        let authority = rest.split('/').next().unwrap_or(rest);
        if authority.is_empty() {
            return None;
        }
        Some(format!("{http_scheme}://{authority}"))
    }
}

#[uniffi::export]
pub fn relay_socket_url(target: RelayTarget) -> String {
    target.socket_url().to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum RelayUrlError {
    #[error("Enter the relay's address, like https://stream.splitgrid.dev.")]
    Invalid,
    #[error("The relay must use https. Plain http is allowed only for localhost in dev mode.")]
    Insecure,
}

/// Validates a user-entered relay address and turns it into a WebSocket `RelayTarget`.
/// A real token only ever goes over TLS; `dev` only to `localhost`.
#[uniffi::export]
pub fn relay_target(address: String, dev_mode: bool) -> Result<RelayTarget, RelayUrlError> {
    let text = js_trim(&address);
    let Some((scheme_raw, rest)) = text.split_once("://") else {
        return Err(RelayUrlError::Invalid);
    };
    let scheme = scheme_raw.to_ascii_lowercase();
    if rest.is_empty() {
        return Err(RelayUrlError::Invalid);
    }
    // Authority is everything up to the first `/`, `?`, or `#`.
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || authority.chars().any(char::is_whitespace) {
        return Err(RelayUrlError::Invalid);
    }
    let (host, port) = split_host_port(authority).ok_or(RelayUrlError::Invalid)?;
    if host.is_empty() {
        return Err(RelayUrlError::Invalid);
    }
    let host_port = match port {
        Some(p) => format!("{host}:{p}"),
        None => host.to_string(),
    };
    match scheme.as_str() {
        "https" | "wss" => Ok(RelayTarget::Authenticated {
            socket_url: format!("wss://{host_port}/ws/viewer"),
        }),
        "http" | "ws" => {
            if !dev_mode || !host.eq_ignore_ascii_case("localhost") {
                return Err(RelayUrlError::Insecure);
            }
            Ok(RelayTarget::Dev {
                socket_url: format!("ws://{host_port}/ws/viewer"),
            })
        }
        _ => Err(RelayUrlError::Invalid),
    }
}

fn split_host_port(authority: &str) -> Option<(&str, Option<u16>)> {
    if let Some(bracketed) = authority.strip_prefix('[') {
        let close = bracketed.find(']')?;
        let host = &authority[..=close + 1];
        let after = &bracketed[close + 1..];
        if after.is_empty() {
            return Some((host, None));
        }
        let port_str = after.strip_prefix(':')?;
        let port = port_str.parse::<u16>().ok()?;
        return Some((host, Some(port)));
    }
    if let Some((h, p)) = authority.rsplit_once(':') {
        if h.is_empty() || h.contains(':') {
            return None;
        }
        let port = p.parse::<u16>().ok()?;
        Some((h, Some(port)))
    } else {
        Some((authority, None))
    }
}

/// Seconds before reconnect attempt `attempt` (1, 2, …): 1 s doubling up to 15 s, ±25 % jitter (`random` in 0..<1).
#[uniffi::export]
pub fn backoff_delay(attempt: i32, random: f64) -> f64 {
    let clamped = attempt.clamp(0, 5);
    let base = (0.5 * 2.0_f64.powi(clamped)).min(15.0);
    base * (0.75 + random * 0.5)
}

/// Human-readable message for an HTTP upgrade refusal from the relay.
#[uniffi::export]
pub fn relay_refusal_text(status: i32) -> String {
    match status {
        401 => "The relay refused the sign-in (HTTP 401).".to_string(),
        403 => "The relay refused this account or app (HTTP 403).".to_string(),
        503 => "The relay can't check sign-ins right now (HTTP 503).".to_string(),
        other => format!("The relay refused the connection (HTTP {other})."),
    }
}
