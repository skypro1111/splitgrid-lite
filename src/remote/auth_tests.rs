// Sign-in: PKCE, the callback, logins by state, tokens at rest, the token endpoint's answers. No network.

use std::time::{Duration, Instant};

use super::*;

#[test]
fn pkce_follows_rfc_7636() {
    // RFC 7636, appendix B.
    let p = Pkce::from_parts("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into(), "st".into());
    assert_eq!(p.challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    let a = Pkce::new();
    let b = Pkce::new();
    assert_ne!((a.verifier.as_str(), a.state.as_str()), (b.verifier.as_str(), b.state.as_str()));
    assert!(a.verifier.len() >= 43, "RFC 7636 minimum");
}

#[test]
fn the_authorize_url() {
    let p = Pkce::from_parts("v".into(), "a+b/c".into());
    let url = authorize_url("client_x", &p);
    assert!(url.starts_with("https://api.workos.com/user_management/authorize?client_id=client_x&"));
    assert!(url.contains("&redirect_uri=workos-auth%3A%2F%2Fcallback&"));
    assert!(url.contains("&code_challenge_method=S256&"));
    assert!(url.contains("&provider=authkit&"));
    assert!(url.ends_with("&state=a%2Bb%2Fc"));
}

#[test]
fn callback_urls() {
    let cb = parse_callback("workos-auth://callback?code=01ABC&state=a%2Bb%2Fc").unwrap();
    assert_eq!(cb, Callback { code: Some("01ABC".into()), state: Some("a+b/c".into()), error: None });
    let cb = parse_callback("WORKOS-AUTH://callback/?error=access_denied&state=s#frag").unwrap();
    assert_eq!((cb.error.as_deref(), cb.state.as_deref(), cb.code), (Some("access_denied"), Some("s"), None));
    assert!(parse_callback("workos-auth://other?code=1").is_none());
    assert!(parse_callback("https://callback?code=1").is_none());
    assert!(parse_callback("not a url").is_none());
    assert_eq!(parse_callback("workos-auth://callback").unwrap(), Callback::default());
}

#[test]
fn a_callback_finds_its_window_by_state_once() {
    let t0 = Instant::now();
    let (a, b) = (Pkce::from_parts("va".into(), "sa".into()), Pkce::from_parts("vb".into(), "sb".into()));
    let mut logins = Logins::default();
    logins.begin("env-a", &a, t0);
    logins.begin("env-b", &b, t0);
    assert!(logins.is_pending("env-a", t0));

    let cb = |state: &str| Callback { code: Some("c".into()), state: Some(state.into()), error: None };
    let (p, code) = logins.take(&cb("sb"), t0).unwrap();
    assert_eq!((p.env.as_str(), p.verifier.as_str(), code.as_str()), ("env-b", "vb", "c"));
    assert_eq!(logins.take(&cb("sb"), t0).unwrap_err(), (None, CallbackError::UnknownState), "used once");
    assert_eq!(logins.take(&cb("nope"), t0).unwrap_err(), (None, CallbackError::UnknownState));
    assert_eq!(logins.take(&Callback { code: Some("c".into()), ..Default::default() }, t0).unwrap_err().1, CallbackError::UnknownState);

    // Expired after ten minutes.
    assert_eq!(logins.take(&cb("sa"), t0 + LOGIN_TTL + Duration::from_secs(1)).unwrap_err(), (Some("env-a".into()), CallbackError::Expired));

    // WorkOS's error ends the login; a new login of the same window replaces its old one.
    logins.begin("env-a", &a, t0);
    let denied = Callback { error: Some("access_denied".into()), state: Some("sa".into()), code: None };
    assert_eq!(logins.take(&denied, t0).unwrap_err(), (Some("env-a".into()), CallbackError::Denied("access_denied".into())));
    logins.begin("env-a", &a, t0);
    let a2 = Pkce::from_parts("va2".into(), "sa2".into());
    logins.begin("env-a", &a2, t0);
    assert_eq!(logins.take(&cb("sa"), t0).unwrap_err().1, CallbackError::UnknownState);
    assert_eq!(logins.take(&cb("sa2"), t0).unwrap().0.verifier, "va2");
    logins.begin("env-a", &a, t0);
    logins.cancel("env-a");
    assert!(!logins.is_pending("env-a", t0));
}

#[test]
fn tokens_are_sealed_per_env_and_survive_a_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let keys = SecretBox::open(dir.path()).unwrap();
    let auth = StoredAuth {
        access_token: "access-SECRET-1".into(),
        refresh_token: "refresh-SECRET-1".into(),
        user: AuthUser { id: "user_1".into(), email: "ada@example.com".into(), first_name: Some("Ada".into()), last_name: None },
    };
    assert!(load(dir.path(), &keys, "env-a").is_none());
    store(dir.path(), &keys, "env-a", Some(&auth)).unwrap();
    let raw = std::fs::read_to_string(token_path(dir.path())).unwrap();
    assert!(!raw.contains("SECRET") && !raw.contains("ada@"), "sealed at rest");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(token_path(dir.path())).unwrap().permissions().mode() & 0o777, 0o600);
    }

    let again = SecretBox::open(dir.path()).unwrap();
    assert_eq!(load(dir.path(), &again, "env-a"), Some(auth.clone()));
    assert!(load(dir.path(), &again, "env-b").is_none(), "per environment");
    assert!(!format!("{auth:?}").contains("SECRET"), "Debug hides the tokens");

    store(dir.path(), &keys, "env-a", None).unwrap();
    assert!(load(dir.path(), &keys, "env-a").is_none());
    assert_eq!(auth.user.display(), "Ada <ada@example.com>");
}

#[test]
fn expiry_and_refresh_decisions() {
    let jwt = |exp: u64| format!("h.{}.s", B64URL.encode(format!(r#"{{"sub":"user_1","exp":{exp}}}"#)));
    assert_eq!(jwt_exp(&jwt(1000)), Some(1000));
    assert!(!needs_refresh(&jwt(1000), 900));
    assert!(needs_refresh(&jwt(1000), 950), "inside the margin");
    assert!(needs_refresh("garbage", 0), "unreadable counts as expired");
}

#[test]
fn token_endpoint_answers() {
    assert_eq!(classify(200, "{}"), Ok(()));
    assert_eq!(classify(400, r#"{"error":"invalid_grant"}"#), Err(TokenError::Terminal("HTTP 400: invalid_grant".into())));
    assert!(matches!(classify(401, ""), Err(TokenError::Terminal(_))));
    for s in [408, 429, 500, 502, 503, 504] {
        assert!(matches!(classify(s, ""), Err(TokenError::Transient(_))), "{s}");
    }

    let body = r#"{"access_token":"a1","refresh_token":"r1","user":{"id":"user_1","email":"e@x","first_name":"F","last_name":null}}"#;
    let got = parse_tokens(body, None).unwrap();
    assert_eq!((got.access_token.as_str(), got.refresh_token.as_str(), got.user.first_name.as_deref()), ("a1", "r1", Some("F")));
    // A refresh: the new (rotated) refresh token, the user kept.
    let rotated = parse_tokens(r#"{"access_token":"a2","refresh_token":"r2"}"#, Some(&got.user)).unwrap();
    assert_eq!((rotated.refresh_token.as_str(), rotated.user.id.as_str()), ("r2", "user_1"));
    assert!(parse_tokens(r#"{"access_token":"a2"}"#, Some(&got.user)).is_err());
}

#[test]
fn signed_out_env_has_no_token() {
    let dir = tempfile::tempdir().unwrap();
    let keys = SecretBox::open(dir.path()).unwrap();
    assert!(matches!(access_token(dir.path(), &keys, "env-a"), Err(TokenError::Terminal(_))));
}
