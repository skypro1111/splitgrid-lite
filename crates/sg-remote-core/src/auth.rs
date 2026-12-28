use std::collections::BTreeMap;
use std::fmt;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::json_util::{encode_sorted_object, js_trim};

/// The public SplitGrid WorkOS AuthKit application id (not a secret).
pub const WORKOS_CLIENT_ID: &str = "client_01KVBN9K9JT08JJAV7AAW53B18";
pub const WORKOS_AUTHORIZE_URL: &str = "https://api.workos.com/user_management/authorize";
pub const WORKOS_TOKEN_URL: &str = "https://api.workos.com/user_management/authenticate";
pub const WORKOS_DEFAULT_REDIRECT_URI: &str = "workos-auth://callback";
pub const WORKOS_REFRESH_MARGIN_SECS: f64 = 60.0;

#[uniffi::export]
pub fn workos_client_id() -> String {
    WORKOS_CLIENT_ID.to_string()
}

#[uniffi::export]
pub fn workos_token_url() -> String {
    WORKOS_TOKEN_URL.to_string()
}

#[uniffi::export]
pub fn workos_default_redirect_uri() -> String {
    WORKOS_DEFAULT_REDIRECT_URI.to_string()
}

// ── PKCE & Authorize URL ─────────────────────────────────────────────────────

#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

/// Never print the PKCE verifier in debug/display output.
impl fmt::Debug for Pkce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PKCE(…)")
    }
}

impl fmt::Display for Pkce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PKCE(…)")
    }
}

/// Generates a fresh RFC 7636 PKCE verifier (32 random bytes, base64url), S256 challenge, and state (16 random bytes).
#[uniffi::export]
pub fn generate_pkce() -> Pkce {
    let mut verifier_bytes = [0u8; 32];
    let mut state_bytes = [0u8; 16];
    let mut rng = rand::rng();
    rng.fill_bytes(&mut verifier_bytes);
    rng.fill_bytes(&mut state_bytes);
    pkce_from(URL_SAFE_NO_PAD.encode(verifier_bytes), URL_SAFE_NO_PAD.encode(state_bytes))
}

/// Computes an S256 `Pkce` from an explicit `verifier` and `state`.
#[uniffi::export]
pub fn pkce_from(verifier: String, state: String) -> Pkce {
    let hash = Sha256::digest(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(hash);
    Pkce {
        verifier,
        challenge,
        state,
    }
}

#[uniffi::export]
pub fn base64url_encode(data: Vec<u8>) -> String {
    URL_SAFE_NO_PAD.encode(data)
}

#[uniffi::export]
pub fn base64url_decode(s: String) -> Option<Vec<u8>> {
    let trimmed = s.trim_matches('=');
    if trimmed.len() % 4 == 1 {
        return None;
    }
    URL_SAFE_NO_PAD.decode(trimmed.as_bytes()).ok()
}

/// Percent-encodes everything except RFC 3986 unreserved characters (`A-Za-z0-9-._~`).
#[uniffi::export]
pub fn percent_encode(s: String) -> String {
    percent_encode_str(&s)
}

pub(crate) fn percent_encode_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Percent-decodes with `+` as space (form encoding); broken `%` escapes stay as typed.
#[uniffi::export]
pub fn percent_decode(s: String) -> String {
    percent_decode_str(&s)
}

pub(crate) fn percent_decode_str(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let hex = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'A'..=b'F' => Some(b - b'A' + 10),
            b'a'..=b'f' => Some(b - b'a' + 10),
            _ => None,
        }
    };
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(h * 16 + l);
            i += 3;
            continue;
        }
        out.push(if b == b'+' { b' ' } else { b });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Builds the WorkOS AuthKit authorize URL.
/// `client_id` defaults to `WORKOS_CLIENT_ID`; `redirect_uri` defaults to `"workos-auth://callback"`
/// (pass an Android app custom scheme or App Link redirect URI when needed).
#[uniffi::export]
pub fn build_authorize_url(client_id: Option<String>, redirect_uri: Option<String>, pkce: Pkce) -> String {
    let cid = client_id.as_deref().filter(|s| !s.is_empty()).unwrap_or(WORKOS_CLIENT_ID);
    let ruri = redirect_uri.as_deref().filter(|s| !s.is_empty()).unwrap_or(WORKOS_DEFAULT_REDIRECT_URI);
    let params = [
        ("client_id", cid),
        ("redirect_uri", ruri),
        ("response_type", "code"),
        ("provider", "authkit"),
        ("code_challenge", &pkce.challenge),
        ("code_challenge_method", "S256"),
        ("state", &pkce.state),
    ];
    let query: Vec<String> = params.iter().map(|(k, v)| format!("{k}={}", percent_encode_str(v))).collect();
    format!("{WORKOS_AUTHORIZE_URL}?{}", query.join("&"))
}

// ── Callback parsing ─────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct AuthCallback {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
}

/// Parses an OAuth callback URL matching `expected_redirect_uri` (defaults to `"workos-auth://callback"`).
/// Scheme and host/path are matched case-insensitively with trailing slashes stripped. Returns `None` for any other URL.
#[uniffi::export]
pub fn parse_callback_url(url: String, expected_redirect_uri: Option<String>) -> Option<AuthCallback> {
    let expected = expected_redirect_uri
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(WORKOS_DEFAULT_REDIRECT_URI);
    let (exp_scheme, exp_rest) = expected.split_once("://")?;
    let exp_target = exp_rest.split(['?', '#']).next().unwrap_or("").trim_end_matches('/');

    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case(exp_scheme) {
        return None;
    }
    let no_frag = rest.split('#').next().unwrap_or("");
    let (target_raw, query) = match no_frag.split_once('?') {
        Some((t, q)) => (t, q),
        None => (no_frag, ""),
    };
    if !target_raw.trim_end_matches('/').eq_ignore_ascii_case(exp_target) {
        return None;
    }

    let mut cb = AuthCallback::default();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k_raw, v_raw) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        let v = percent_decode_str(v_raw);
        let val = if v.is_empty() { None } else { Some(v) };
        match percent_decode_str(k_raw).as_str() {
            "code" => cb.code = val,
            "state" => cb.state = val,
            "error" => cb.error = val,
            _ => {}
        }
    }
    Some(cb)
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum LoginError {
    /// The callback is for another login (or none): ignore it.
    #[error("unknown state")]
    UnknownState,
    /// WorkOS denied the login (user cancelled, etc.) or sent no code.
    #[error("{reason}")]
    Denied { reason: String },
}

/// Validates a callback URL against `pkce` and returns its authorization code.
#[uniffi::export]
pub fn code_from_callback(url: String, pkce: Pkce, expected_redirect_uri: Option<String>) -> Result<String, LoginError> {
    let cb = parse_callback_url(url, expected_redirect_uri).ok_or(LoginError::UnknownState)?;
    if cb.state.as_deref() != Some(pkce.state.as_str()) {
        return Err(LoginError::UnknownState);
    }
    if let Some(err) = cb.error {
        return Err(LoginError::Denied { reason: err });
    }
    cb.code.ok_or_else(|| LoginError::Denied {
        reason: "no code".to_string(),
    })
}

// ── Tokens & JWT ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct AuthUser {
    pub id: String,
    pub email: String,
    pub first_name: Option<String>,
    pub last_name: Option<String>,
}

/// `"Ada Lovelace <ada@example.com>"`, or the email alone (or name alone if email is empty).
#[uniffi::export]
pub fn auth_user_display(user: AuthUser) -> String {
    let parts: Vec<&str> = [user.first_name.as_deref(), user.last_name.as_deref()]
        .into_iter()
        .flatten()
        .filter(|s| !js_trim(s).is_empty())
        .collect();
    let name = parts.join(" ");
    match (name.is_empty(), user.email.is_empty()) {
        (true, _) => user.email,
        (false, true) => name,
        (false, false) => format!("{name} <{}>", user.email),
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct StoredAuth {
    pub access_token: String,
    pub refresh_token: String,
    pub user: AuthUser,
}

/// Never print tokens in debug/display output.
impl fmt::Debug for StoredAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "StoredAuth(user: {})", self.user.id)
    }
}

impl fmt::Display for StoredAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "StoredAuth(user: {})", self.user.id)
    }
}

/// Reads the `exp` claim (Unix seconds) of a JWT without verifying its signature (the relay verifies).
#[uniffi::export]
pub fn jwt_exp(token: String) -> Option<f64> {
    let mut parts = token.split('.');
    let _header = parts.next()?;
    let payload = parts.next()?;
    let decoded = base64url_decode(payload.to_string())?;
    let val: Value = serde_json::from_slice(&decoded).ok()?;
    let exp = val.as_object()?.get("exp")?.as_f64()?;
    if exp.is_finite() && exp >= 0.0 { Some(exp) } else { None }
}

/// Whether the access token should be refreshed before use (unreadable tokens count as expired).
#[uniffi::export]
pub fn needs_refresh(access_token: String, now_secs: f64) -> bool {
    let Some(exp) = jwt_exp(access_token) else {
        return true;
    };
    now_secs + WORKOS_REFRESH_MARGIN_SECS >= exp
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum TokenError {
    /// The sign-in is over (`invalid_grant`, revoked, …): sign in again.
    #[error("{reason}")]
    Terminal { reason: String },
    /// Try again later; the sign-in stands.
    #[error("{reason}")]
    Transient { reason: String },
}

/// Classifies a WorkOS token endpoint HTTP response; `None` on 2xx success.
#[uniffi::export]
pub fn classify_token_response(status: i32, body: Vec<u8>) -> Option<TokenError> {
    if (200..=299).contains(&status) {
        return None;
    }
    let obj = serde_json::from_slice::<Value>(&body).ok().and_then(|v| v.as_object().cloned());
    let code = obj
        .as_ref()
        .and_then(|o| o.get("error").or_else(|| o.get("code")))
        .and_then(Value::as_str)
        .unwrap_or("");
    let reason = if code.is_empty() {
        format!("HTTP {status}")
    } else {
        format!("HTTP {status}: {code}")
    };
    match status {
        408 | 429 | 500..=599 => Some(TokenError::Transient { reason }),
        _ => Some(TokenError::Terminal { reason }),
    }
}

/// Parses a successful token endpoint body into `StoredAuth`; a refresh without a `user` object keeps `previous`.
#[uniffi::export]
pub fn parse_tokens_response(body: Vec<u8>, previous: Option<AuthUser>) -> Result<StoredAuth, TokenError> {
    let bad = || TokenError::Transient {
        reason: "unreadable token response".to_string(),
    };
    let val: Value = serde_json::from_slice(&body).map_err(|_| bad())?;
    let obj = val.as_object().ok_or_else(bad)?;
    let non_empty_str = |key: &str| -> Option<String> {
        obj.get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    };
    let access_token = non_empty_str("access_token").ok_or_else(bad)?;
    let refresh_token = non_empty_str("refresh_token").ok_or_else(bad)?;
    let user = if let Some(u) = obj.get("user").and_then(Value::as_object) {
        AuthUser {
            id: u.get("id").and_then(Value::as_str).unwrap_or("").to_string(),
            email: u.get("email").and_then(Value::as_str).unwrap_or("").to_string(),
            first_name: u.get("first_name").and_then(Value::as_str).map(ToOwned::to_owned),
            last_name: u.get("last_name").and_then(Value::as_str).map(ToOwned::to_owned),
        }
    } else if let Some(prev) = previous {
        prev
    } else {
        return Err(bad());
    };
    Ok(StoredAuth {
        access_token,
        refresh_token,
        user,
    })
}

/// Builds the JSON POST body for exchanging a WorkOS authorization code + PKCE verifier for tokens.
#[uniffi::export]
pub fn build_token_exchange_body(client_id: Option<String>, code: String, verifier: String) -> String {
    let cid = client_id.as_deref().filter(|s| !s.is_empty()).unwrap_or(WORKOS_CLIENT_ID);
    let mut map: BTreeMap<&str, Value> = BTreeMap::new();
    map.insert("client_id", Value::String(cid.to_string()));
    map.insert("grant_type", Value::String("authorization_code".to_string()));
    map.insert("code", Value::String(code));
    map.insert("code_verifier", Value::String(verifier));
    encode_sorted_object(map)
}

/// Builds the JSON POST body for refreshing a WorkOS access token with a rotating refresh token.
#[uniffi::export]
pub fn build_token_refresh_body(client_id: Option<String>, refresh_token: String) -> String {
    let cid = client_id.as_deref().filter(|s| !s.is_empty()).unwrap_or(WORKOS_CLIENT_ID);
    let mut map: BTreeMap<&str, Value> = BTreeMap::new();
    map.insert("client_id", Value::String(cid.to_string()));
    map.insert("grant_type", Value::String("refresh_token".to_string()));
    map.insert("refresh_token", Value::String(refresh_token));
    encode_sorted_object(map)
}
