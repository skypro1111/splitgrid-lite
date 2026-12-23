//! Signing a window in to SplitGrid Remote: WorkOS AuthKit with PKCE, as a public client (the Electron app's
//! workos-auth.ts). Lite ships no secret: the browser signs the user in, WorkOS sends the code back to
//! `workos-auth://callback` (the scheme Lite's bundle claims, see scripts/bundle.sh), and the code plus the PKCE
//! verifier buy the tokens.
//!
//! Each window (environment) signs in on its own: a login is matched to its window by `state`, and the tokens are
//! kept per environment, sealed with Lite's credential key (crate::secrets), in `remote-auth.json`. Never the
//! Keychain, never Electron's `workos-auth.json`, never logged.
//!
//! Refresh tokens rotate on every use (the old one stays valid for a 30 s grace period, then is dead), so a
//! refresh is done under one lock and the new pair is written before the access token is used. Only a 400/401
//! answer (`invalid_grant`) ends the sign-in; network errors, 408, 429 and 5xx keep it and are retried.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64URL;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::secrets::SecretBox;

/// The SplitGrid AuthKit application: public, not a secret. Must match the relay's WORKOS_CLIENT_ID.
pub const DEFAULT_CLIENT_ID: &str = "client_01KVBN9K9JT08JJAV7AAW53B18";
pub const AUTHORIZE_URL: &str = "https://api.workos.com/user_management/authorize";
pub const TOKEN_URL: &str = "https://api.workos.com/user_management/authenticate";
pub const SCHEME: &str = "workos-auth";
pub const REDIRECT_URI: &str = "workos-auth://callback";
/// How long a started login waits for its callback.
pub const LOGIN_TTL: Duration = Duration::from_secs(10 * 60);
/// An access token this close to its expiry is refreshed first.
pub const REFRESH_MARGIN_SECS: u64 = 60;
const TOKEN_FILE: &str = "remote-auth.json";
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);

pub fn client_id() -> String {
    std::env::var("SPLITGRID_WORKOS_CLIENT_ID").ok().filter(|c| !c.trim().is_empty()).unwrap_or_else(|| DEFAULT_CLIENT_ID.to_owned())
}

// ── PKCE and the authorize URL ──────────────────────────────────────────────

pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

impl Pkce {
    pub fn new() -> Self {
        Self::from_parts(B64URL.encode(rand::random::<[u8; 32]>()), B64URL.encode(rand::random::<[u8; 16]>()))
    }

    /// S256: the challenge is base64url(sha256(verifier)).
    pub fn from_parts(verifier: String, state: String) -> Self {
        let challenge = B64URL.encode(Sha256::digest(verifier.as_bytes()));
        Pkce { verifier, challenge, state }
    }
}

pub fn authorize_url(client_id: &str, pkce: &Pkce) -> String {
    let params = [
        ("client_id", client_id),
        ("redirect_uri", REDIRECT_URI),
        ("response_type", "code"),
        ("provider", "authkit"),
        ("code_challenge", &pkce.challenge),
        ("code_challenge_method", "S256"),
        ("state", &pkce.state),
    ];
    let query: Vec<String> = params.iter().map(|(k, v)| format!("{k}={}", encode(v))).collect();
    format!("{AUTHORIZE_URL}?{}", query.join("&"))
}

/// Percent-encode everything but RFC 3986's unreserved characters.
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                (Some(h), Some(l)) => {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                    continue;
                }
                _ => out.push(b'%'),
            },
            b'+' => out.push(b' '),
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ── The callback ────────────────────────────────────────────────────────────

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Callback {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
}

/// `workos-auth://callback?code=…&state=…` → its parameters; None for any other URL.
pub fn parse_callback(url: &str) -> Option<Callback> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case(SCHEME) {
        return None;
    }
    let rest = rest.split('#').next().unwrap_or("");
    let (host, query) = rest.split_once('?').unwrap_or((rest, ""));
    if !host.trim_end_matches('/').eq_ignore_ascii_case("callback") {
        return None;
    }
    let mut cb = Callback::default();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let v = Some(decode(v)).filter(|v| !v.is_empty());
        match decode(k).as_str() {
            "code" => cb.code = v,
            "state" => cb.state = v,
            "error" => cb.error = v,
            _ => {}
        }
    }
    Some(cb)
}

// ── Logins in progress ──────────────────────────────────────────────────────

pub struct PendingLogin {
    pub env: String,
    pub verifier: String,
    started: Instant,
}

// The verifier stays out of any output.
impl std::fmt::Debug for PendingLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingLogin").field("env", &self.env).finish_non_exhaustive()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum CallbackError {
    /// No login of ours has this state (or it was already used): ignored.
    UnknownState,
    Expired,
    /// WorkOS said no (the user cancelled, …), or sent no code.
    Denied(String),
}

/// The logins waiting for their callback, by `state`. One per environment: a new login replaces the old one.
#[derive(Default)]
pub struct Logins {
    by_state: HashMap<String, PendingLogin>,
}

impl Logins {
    pub fn begin(&mut self, env: &str, pkce: &Pkce, now: Instant) {
        self.by_state.retain(|_, p| p.env != env && now.duration_since(p.started) < LOGIN_TTL);
        self.by_state.insert(pkce.state.clone(), PendingLogin { env: env.to_owned(), verifier: pkce.verifier.clone(), started: now });
    }

    /// The login a callback answers, taken (a state is good once). A callback with WorkOS's error for a known
    /// state ends that login.
    pub fn take(&mut self, cb: &Callback, now: Instant) -> Result<(PendingLogin, String), (Option<String>, CallbackError)> {
        let Some(state) = cb.state.as_deref() else { return Err((None, CallbackError::UnknownState)) };
        let Some(pending) = self.by_state.remove(state) else { return Err((None, CallbackError::UnknownState)) };
        if now.duration_since(pending.started) >= LOGIN_TTL {
            return Err((Some(pending.env), CallbackError::Expired));
        }
        match (&cb.error, &cb.code) {
            (None, Some(code)) => Ok((pending, code.clone())),
            (err, _) => Err((Some(pending.env), CallbackError::Denied(err.clone().unwrap_or_else(|| "no code".into())))),
        }
    }

    pub fn cancel(&mut self, env: &str) {
        self.by_state.retain(|_, p| p.env != env);
    }

    #[cfg(test)]
    pub fn is_pending(&self, env: &str, now: Instant) -> bool {
        self.by_state.values().any(|p| p.env == env && now.duration_since(p.started) < LOGIN_TTL)
    }
}

// ── Tokens at rest ──────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthUser {
    pub id: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub first_name: Option<String>,
    #[serde(default)]
    pub last_name: Option<String>,
}

impl AuthUser {
    /// "Ada Lovelace <ada@example.com>", or the email alone.
    pub fn display(&self) -> String {
        let name = [self.first_name.as_deref(), self.last_name.as_deref()].into_iter().flatten().filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join(" ");
        match (name.is_empty(), self.email.is_empty()) {
            (true, _) => self.email.clone(),
            (false, true) => name,
            (false, false) => format!("{name} <{}>", self.email),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredAuth {
    pub access_token: String,
    pub refresh_token: String,
    pub user: AuthUser,
}

// Never print the tokens.
impl std::fmt::Debug for StoredAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredAuth").field("user", &self.user.id).finish_non_exhaustive()
    }
}

#[derive(Default, Serialize, Deserialize)]
struct TokenFile {
    #[serde(default)]
    v: u8,
    /// env id → sealed StoredAuth JSON.
    #[serde(default)]
    envs: std::collections::BTreeMap<String, String>,
}

/// One writer at a time for the token file (every window, every refresh).
static FILE_LOCK: Mutex<()> = Mutex::new(());

pub fn token_path(dir: &Path) -> PathBuf {
    dir.join(TOKEN_FILE)
}

fn read_file(dir: &Path) -> TokenFile {
    std::fs::read(token_path(dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// The environment's tokens, if it is signed in (and they open with our key).
pub fn load(dir: &Path, keys: &SecretBox, env: &str) -> Option<StoredAuth> {
    let _g = FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let sealed = read_file(dir).envs.remove(env)?;
    serde_json::from_str(&keys.decrypt(&sealed)?).ok()
}

/// Keep (Some) or forget (None) an environment's tokens.
pub fn store(dir: &Path, keys: &SecretBox, env: &str, auth: Option<&StoredAuth>) -> anyhow::Result<()> {
    let _g = FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut file = read_file(dir);
    file.v = 1;
    match auth {
        Some(a) => {
            file.envs.insert(env.to_owned(), keys.encrypt(&serde_json::to_string(a)?));
        }
        None => {
            if file.envs.remove(env).is_none() {
                return Ok(());
            }
        }
    }
    let path = token_path(dir);
    crate::model::store::write_atomic(&path, &serde_json::to_vec_pretty(&file)?)?;
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

/// The `exp` claim (seconds) of a JWT, read without verifying it (the relay verifies).
pub fn jwt_exp(token: &str) -> Option<u64> {
    let payload = token.split('.').nth(1)?;
    let bytes = B64URL.decode(payload.trim_end_matches('=')).ok()?;
    serde_json::from_slice::<Value>(&bytes).ok()?.get("exp")?.as_u64()
}

/// Whether the access token should be refreshed before use (unreadable counts as expired).
pub fn needs_refresh(access_token: &str, now_secs: u64) -> bool {
    jwt_exp(access_token).is_none_or(|exp| now_secs + REFRESH_MARGIN_SECS >= exp)
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ── The token endpoint ──────────────────────────────────────────────────────

#[derive(Debug, PartialEq, Eq)]
pub enum TokenError {
    /// The sign-in is over (invalid_grant, revoked, …): sign in again.
    Terminal(String),
    /// Try again later; the sign-in stands.
    Transient(String),
}

/// What an answer from the token endpoint means (WorkOS's session-resilience rules).
pub fn classify(status: u16, body: &str) -> Result<(), TokenError> {
    let reason = || {
        let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
        let code = v.get("error").or_else(|| v.get("code")).and_then(Value::as_str).unwrap_or("");
        format!("HTTP {status}{}{code}", if code.is_empty() { "" } else { ": " })
    };
    match status {
        200..=299 => Ok(()),
        408 | 429 | 500..=599 => Err(TokenError::Transient(reason())),
        _ => Err(TokenError::Terminal(reason())),
    }
}

/// The tokens and user of a successful answer; a refresh without a user keeps `previous`.
pub fn parse_tokens(body: &str, previous: Option<&AuthUser>) -> Result<StoredAuth, TokenError> {
    let bad = || TokenError::Transient("unreadable token response".into());
    let v: Value = serde_json::from_str(body).map_err(|_| bad())?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).filter(|t| !t.is_empty()).map(str::to_owned);
    let (access_token, refresh_token) = (s("access_token").ok_or_else(bad)?, s("refresh_token").ok_or_else(bad)?);
    let user = match v.get("user") {
        Some(u) if u.is_object() => {
            let f = |k: &str| u.get(k).and_then(Value::as_str).map(str::to_owned);
            AuthUser { id: f("id").unwrap_or_default(), email: f("email").unwrap_or_default(), first_name: f("first_name"), last_name: f("last_name") }
        }
        _ => previous.cloned().ok_or_else(bad)?,
    };
    Ok(StoredAuth { access_token, refresh_token, user })
}

fn post(body: Value) -> Result<String, TokenError> {
    let config = ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(HTTP_TIMEOUT)).build();
    let agent = ureq::Agent::new_with_config(config);
    let mut resp = agent
        .post(TOKEN_URL)
        .header("content-type", "application/json")
        .send(body.to_string())
        .map_err(|e| TokenError::Transient(format!("network: {e}")))?;
    let status = resp.status().as_u16();
    let text = resp.body_mut().read_to_string().unwrap_or_default();
    classify(status, &text)?;
    Ok(text)
}

/// Trade a callback's code (and the login's verifier) for tokens.
pub fn exchange_code(code: &str, verifier: &str) -> Result<StoredAuth, TokenError> {
    let text = post(json!({ "client_id": client_id(), "grant_type": "authorization_code", "code": code, "code_verifier": verifier }))?;
    parse_tokens(&text, None)
}

fn refresh(current: &StoredAuth) -> Result<StoredAuth, TokenError> {
    let text = post(json!({ "client_id": client_id(), "grant_type": "refresh_token", "refresh_token": current.refresh_token }))?;
    parse_tokens(&text, Some(&current.user))
}

/// One refresh at a time in the whole process: a rotated refresh token must be saved before anyone uses it.
static REFRESH_LOCK: Mutex<()> = Mutex::new(());

/// A usable access token for `env`: the stored one, or a refreshed one (saved first). `Terminal` has already
/// forgotten the sign-in.
pub fn access_token(dir: &Path, keys: &SecretBox, env: &str) -> Result<String, TokenError> {
    let _g = REFRESH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(current) = load(dir, keys, env) else { return Err(TokenError::Terminal("not signed in".into())) };
    if !needs_refresh(&current.access_token, now_secs()) {
        return Ok(current.access_token);
    }
    match refresh(&current) {
        Ok(fresh) => {
            store(dir, keys, env, Some(&fresh)).map_err(|e| TokenError::Transient(format!("saving the tokens: {e}")))?;
            Ok(fresh.access_token)
        }
        Err(TokenError::Terminal(why)) => {
            let _ = store(dir, keys, env, None);
            Err(TokenError::Terminal(why))
        }
        Err(e) => Err(e),
    }
}

/// Forget `env`'s sign-in. Under the refresh lock: a refresh finishing later must not write it back.
pub fn sign_out(dir: &Path, keys: &SecretBox, env: &str) -> anyhow::Result<()> {
    let _g = REFRESH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    store(dir, keys, env, None)
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;
