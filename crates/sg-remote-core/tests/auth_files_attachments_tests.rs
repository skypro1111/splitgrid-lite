use std::collections::{HashMap, HashSet};

use sg_remote_core::attachments::{
    Attachment, AttachmentKind, LONG_PASTE_LIMIT, PastedText, UploadAnswer, UploadState, UploadTarget, attachment_prompt, attachments_ready,
    decode_upload_answer, is_upload_ext, pasted_text, prompt_display_text, upload_ext_for_name, upload_failure, upload_origin_key,
    upload_retryable, upload_url, uploads_to_start,
};
use sg_remote_core::auth::{
    AuthCallback, LoginError, TokenError, auth_user_display, base64url_encode, build_authorize_url, build_token_exchange_body,
    build_token_refresh_body, classify_token_response, code_from_callback, generate_pkce, jwt_exp, needs_refresh, parse_callback_url,
    parse_tokens_response, pkce_from,
};
use sg_remote_core::files::{file_failure, file_size_text, file_url, local_file_name};
use sg_remote_core::protocol::{FwdMsg, Item, ItemFile, ToViewer, decode_to_viewer};
use sg_remote_core::relay::relay_target;

fn jwt(exp: i64) -> String {
    let payload = format!(r#"{{"sub":"user_1","exp":{exp}}}"#);
    format!("h.{}.s", base64url_encode(payload.into_bytes()))
}

#[test]
fn pkce_authorize_url_and_callback_ios_and_android() {
    // RFC 7636 Appendix B test vector.
    let p = pkce_from("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".to_string(), "st".to_string());
    assert_eq!(p.challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");

    let a = generate_pkce();
    let b = generate_pkce();
    assert_ne!(a.verifier, b.verifier);
    assert_ne!(a.state, b.state);
    assert!(a.verifier.len() >= 43);
    assert!(!format!("{a}").contains(&a.verifier));
    assert!(!format!("{a:?}").contains(&a.verifier));

    // Default iOS redirect_uri
    let url = build_authorize_url(Some("client_x".to_string()), None, pkce_from("v".to_string(), "a+b/c".to_string()));
    assert!(url.starts_with("https://api.workos.com/user_management/authorize?client_id=client_x&"));
    assert!(url.contains("&redirect_uri=workos-auth%3A%2F%2Fcallback&"));
    assert!(url.contains("&response_type=code&"));
    assert!(url.contains("&code_challenge_method=S256&"));
    assert!(url.contains("&provider=authkit&"));
    assert!(url.ends_with("&state=a%2Bb%2Fc"));

    let default_cid_url = build_authorize_url(None, None, pkce_from("v".to_string(), "s".to_string()));
    assert!(default_cid_url.contains("client_id=client_01KVBN9K9JT08JJAV7AAW53B18&"));

    // Custom Android redirect_uri
    let android_redirect = "dev.splitgrid.remote://auth/callback".to_string();
    let android_url = build_authorize_url(None, Some(android_redirect.clone()), pkce_from("v".to_string(), "st".to_string()));
    assert!(android_url.contains("&redirect_uri=dev.splitgrid.remote%3A%2F%2Fauth%2Fcallback&"));
    assert_eq!(
        parse_callback_url(
            "dev.splitgrid.remote://auth/callback?code=XYZ&state=st".to_string(),
            Some(android_redirect.clone())
        ),
        Some(AuthCallback {
            code: Some("XYZ".to_string()),
            state: Some("st".to_string()),
            error: None,
        })
    );
    assert_eq!(
        code_from_callback(
            "dev.splitgrid.remote://auth/callback?code=XYZ&state=st".to_string(),
            pkce_from("v".to_string(), "st".to_string()),
            Some(android_redirect)
        ),
        Ok("XYZ".to_string())
    );

    // Default callback parsing
    assert_eq!(
        parse_callback_url("workos-auth://callback?code=01ABC&state=a%2Bb%2Fc".to_string(), None),
        Some(AuthCallback {
            code: Some("01ABC".to_string()),
            state: Some("a+b/c".to_string()),
            error: None,
        })
    );
    assert_eq!(
        parse_callback_url("WORKOS-AUTH://callback/?error=access_denied&state=s#frag".to_string(), None),
        Some(AuthCallback {
            code: None,
            state: Some("s".to_string()),
            error: Some("access_denied".to_string()),
        })
    );
    assert_eq!(
        parse_callback_url("workos-auth://callback?error=a+b%zz".to_string(), None),
        Some(AuthCallback {
            code: None,
            state: None,
            error: Some("a b%zz".to_string()),
        })
    );
    assert_eq!(parse_callback_url("workos-auth://other?code=1".to_string(), None), None);
    assert_eq!(parse_callback_url("https://callback?code=1".to_string(), None), None);
    assert_eq!(parse_callback_url("not a url".to_string(), None), None);
    assert_eq!(parse_callback_url("workos-auth://callback".to_string(), None), Some(AuthCallback::default()));

    let p = pkce_from("v".to_string(), "st".to_string());
    assert_eq!(
        code_from_callback("workos-auth://callback?code=C&state=st".to_string(), p.clone(), None),
        Ok("C".to_string())
    );
    assert_eq!(
        code_from_callback("workos-auth://callback?code=C&state=other".to_string(), p.clone(), None),
        Err(LoginError::UnknownState)
    );
    assert_eq!(
        code_from_callback("workos-auth://callback?code=C".to_string(), p.clone(), None),
        Err(LoginError::UnknownState)
    );
    assert_eq!(
        code_from_callback("workos-auth://callback?error=access_denied&state=st".to_string(), p.clone(), None),
        Err(LoginError::Denied {
            reason: "access_denied".to_string()
        })
    );
    assert_eq!(
        code_from_callback("workos-auth://callback?state=st".to_string(), p, None),
        Err(LoginError::Denied {
            reason: "no code".to_string()
        })
    );
}

#[test]
fn jwt_expiry_token_parsing_and_request_bodies() {
    assert_eq!(jwt_exp(jwt(1000)), Some(1000.0));
    assert!(!needs_refresh(jwt(1000), 900.0));
    assert!(needs_refresh(jwt(1000), 950.0));
    assert!(needs_refresh("garbage".to_string(), 0.0));
    let odd = format!("h.{}.s", base64url_encode(br#"{"exp":12}"#.to_vec()));
    assert_eq!(jwt_exp(odd), Some(12.0));

    assert_eq!(classify_token_response(200, b"{}".to_vec()), None);
    assert_eq!(
        classify_token_response(400, br#"{"error":"invalid_grant"}"#.to_vec()),
        Some(TokenError::Terminal {
            reason: "HTTP 400: invalid_grant".to_string()
        })
    );
    assert_eq!(
        classify_token_response(401, vec![]),
        Some(TokenError::Terminal {
            reason: "HTTP 401".to_string()
        })
    );
    for status in [408, 429, 500, 502, 503, 504] {
        assert!(matches!(classify_token_response(status, vec![]), Some(TokenError::Transient { .. })));
    }

    let body = br#"{"access_token":"a1","refresh_token":"r1","user":{"id":"user_1","email":"e@x","first_name":"F","last_name":null}}"#.to_vec();
    let got = parse_tokens_response(body, None).unwrap();
    assert_eq!(got.access_token, "a1");
    assert_eq!(got.refresh_token, "r1");
    assert_eq!(got.user.first_name.as_deref(), Some("F"));
    assert_eq!(got.user.last_name, None);
    assert_eq!(auth_user_display(got.user.clone()), "F <e@x>");
    assert!(!format!("{got}").contains("a1") && !format!("{got:?}").contains("r1"));

    let rotated = parse_tokens_response(br#"{"access_token":"a2","refresh_token":"r2"}"#.to_vec(), Some(got.user.clone())).unwrap();
    assert_eq!(rotated.refresh_token, "r2");
    assert_eq!(rotated.user.id, "user_1");

    assert!(matches!(
        parse_tokens_response(br#"{"access_token":"a2"}"#.to_vec(), Some(got.user.clone())),
        Err(TokenError::Transient { .. })
    ));
    assert!(matches!(
        parse_tokens_response(b"<html>".to_vec(), Some(got.user)),
        Err(TokenError::Transient { .. })
    ));

    let ex = build_token_exchange_body(Some("cid".to_string()), "CODE".to_string(), "VER".to_string());
    assert_eq!(
        ex,
        r#"{"client_id":"cid","code":"CODE","code_verifier":"VER","grant_type":"authorization_code"}"#
    );
    let rf = build_token_refresh_body(Some("cid".to_string()), "REF".to_string());
    assert_eq!(rf, r#"{"client_id":"cid","grant_type":"refresh_token","refresh_token":"REF"}"#);
}

#[test]
fn files_and_attachments() {
    let real = relay_target("https://relay.example".to_string(), false).unwrap();
    let fu = file_url(real.clone(), "d:e".to_string(), "s1".to_string(), "/Users/me/My Drive/a+b&c.png".to_string()).unwrap();
    assert!(fu.starts_with("https://relay.example/api/file?"));
    assert!(fu.contains("a%2Bb%26c.png"));
    let dev = relay_target("http://localhost:3217".to_string(), true).unwrap();
    assert_eq!(
        file_url(dev.clone(), "p".to_string(), "s".to_string(), "/x.png".to_string()).as_deref(),
        Some("http://localhost:3217/api/file?producer=p&session=s&path=/x.png")
    );

    let it: Item = serde_json::from_str(
        r#"{"id":"a","seq":1,"kind":"assistant","text":"x","files":[{"path":"/p/a.png","name":"a.png","size":5,"kind":"image"},{"name":"no path"}]}"#,
    )
    .unwrap();
    assert_eq!(
        it.files,
        Some(vec![ItemFile {
            path: "/p/a.png".to_string(),
            name: "a.png".to_string(),
            size: 5.0,
            kind: "image".to_string(),
        }])
    );
    let none: Item = serde_json::from_str(r#"{"id":"b","seq":2,"kind":"assistant","files":"bad"}"#).unwrap();
    assert_eq!(none.files, None);

    assert!(file_failure(403, Some("opening files is off in this window".to_string())).contains("Settings → Remote"));
    assert!(file_failure(413, Some("too_large".to_string())).contains("100 MB"));
    assert_eq!(file_failure(500, None), "Couldn't get the file (HTTP 500).");
    assert_eq!(local_file_name("a/b.png".to_string()), "a_b.png");
    assert_eq!(local_file_name(".env".to_string()), "file.env");
    assert_eq!(file_size_text(820_000.0), "820 KB");
    assert_eq!(file_size_text(12_400_000.0), "12.4 MB");

    // Upload URLs
    let uu = upload_url(real.clone(), "d:e".to_string(), "s+1".to_string(), "jpg".to_string()).unwrap();
    assert!(uu.starts_with("https://relay.example/api/upload?"));
    assert!(uu.contains("s%2B1"));
    assert_eq!(
        upload_url(dev.clone(), "p".to_string(), "s".to_string(), "txt".to_string()).as_deref(),
        Some("http://localhost:3217/api/upload?producer=p&session=s&ext=txt")
    );

    // Extensions
    assert_eq!(upload_ext_for_name("Report.PDF".to_string()), "pdf");
    assert_eq!(upload_ext_for_name("archive.tar.gz".to_string()), "gz");
    assert_eq!(upload_ext_for_name("Makefile".to_string()), "bin");
    assert_eq!(upload_ext_for_name(".env".to_string()), "bin");
    assert_eq!(upload_ext_for_name("a.".to_string()), "bin");
    assert_eq!(upload_ext_for_name("a.toolongextension".to_string()), "bin");
    assert_eq!(upload_ext_for_name("a.ü".to_string()), "bin");
    assert_eq!(upload_ext_for_name("a.mp_4".to_string()), "bin");
    assert_eq!(upload_ext_for_name("a.1234567890".to_string()), "1234567890");
    assert!(is_upload_ext("heic".to_string()) && !is_upload_ext(String::new()) && !is_upload_ext("JPG".to_string()));

    // Prompt text & display text
    assert_eq!(
        attachment_prompt("  look at this \n".to_string(), vec!["/u/a.jpg".to_string(), "/u/b.txt".to_string()]),
        "look at this\n\n[Attached: /u/a.jpg]\n[Attached: /u/b.txt]"
    );
    assert_eq!(attachment_prompt(" ".to_string(), vec!["/u/a.jpg".to_string()]), "[Attached: /u/a.jpg]");
    assert_eq!(attachment_prompt("hi".to_string(), vec![]), "hi");

    let up = "/Users/me/Library/Application Support/SplitGrid/remote-uploads/s1/20261217-145631-vedcb9.jpg";
    let chip = ItemFile {
        path: up.to_string(),
        name: "20261217-145631-vedcb9.jpg".to_string(),
        size: 1.0,
        kind: "image".to_string(),
    };
    let text = attachment_prompt("What is this?".to_string(), vec![up.to_string(), "/tmp/gone.png".to_string()]);
    assert_eq!(prompt_display_text(text.clone(), vec![chip.clone()]), "What is this?\n\n[Attached: /tmp/gone.png]");
    assert_eq!(
        prompt_display_text(attachment_prompt(String::new(), vec![up.to_string()]), vec![chip.clone()]),
        ""
    );
    assert_eq!(prompt_display_text(text.clone(), vec![]), text);
    assert_eq!(
        prompt_display_text(format!("see [Attached: {up}] here"), vec![chip]),
        format!("see [Attached: {up}] here")
    );

    // Long pastes (UTF-16 units)
    assert_eq!(pasted_text("short".to_string()), PastedText::Insert { text: "short".to_string() });
    let exact = "a".repeat(LONG_PASTE_LIMIT as usize);
    assert_eq!(pasted_text(exact.clone()), PastedText::Insert { text: exact.clone() });
    let long = format!("{exact}b");
    assert_eq!(pasted_text(long.clone()), PastedText::Attach { data: long.into_bytes() });
    let emoji = "😀".repeat(2001);
    assert_eq!(pasted_text(emoji.clone()), PastedText::Attach { data: emoji.into_bytes() });

    // Upload answers & failures
    assert_eq!(
        decode_upload_answer(br#"{"path":"/Users/me/x/1-a.jpg","size":3}"#.to_vec()),
        Some(UploadAnswer {
            path: "/Users/me/x/1-a.jpg".to_string(),
            size: 3,
        })
    );
    assert_eq!(decode_upload_answer(br#"{"path":"relative.jpg","size":3}"#.to_vec()), None);
    assert_eq!(decode_upload_answer(b"{\"path\":\"/a\\nb\",\"size\":3}".to_vec()), None);
    assert_eq!(decode_upload_answer(br#"{"error":"x"}"#.to_vec()), None);

    assert!(upload_failure(409, Some("uploads_unsupported".to_string())).contains("update it"));
    assert!(upload_failure(413, Some("too_large".to_string())).contains("25 MB"));
    assert!(upload_failure(502, Some("quota".to_string())).contains("200 MB"));
    assert_eq!(upload_failure(502, Some("weird".to_string())), "Upload failed (weird).");
    assert_eq!(upload_failure(500, None), "Upload failed (HTTP 500).");
    assert!(!upload_retryable(413, None) && !upload_retryable(502, Some("too_large".to_string())) && upload_retryable(429, None));

    // Hello uploads flag
    let frame = r#"{"t":"fwd","producerId":"d:e","msg":{"t":"hello","v":1,"producerId":"d:e","deviceId":"d","envId":"e","control":true,"uploads":true}}"#;
    let Some(ToViewer::Fwd {
        msg: FwdMsg::Hello { hello: h },
        ..
    }) = decode_to_viewer(frame.to_string())
    else {
        panic!("not a hello");
    };
    assert!(h.uploads);

    // Origins & upload scheduling
    let other = relay_target("https://other.example".to_string(), false).unwrap();
    let keys = HashSet::from([
        upload_origin_key(real.clone(), Some("u1".to_string())),
        upload_origin_key(real, Some("u2".to_string())),
        upload_origin_key(other, Some("u1".to_string())),
        upload_origin_key(dev, None),
    ]);
    assert_eq!(keys.len(), 4);

    let t = UploadTarget {
        producer_id: "p".to_string(),
        session_id: "s".to_string(),
        origin: String::new(),
    };
    let mk_a = |id: &str, seq: i32, state: UploadState| Attachment {
        id: id.to_string(),
        seq,
        name: id.to_string(),
        kind: AttachmentKind::File,
        ext: "bin".to_string(),
        size: 1,
        local_path: None,
        target: t.clone(),
        state,
    };
    let lists = HashMap::from([
        (
            "x".to_string(),
            vec![
                mk_a("1", 1, UploadState::Uploading { progress: 0.5 }),
                mk_a("3", 3, UploadState::Queued),
                mk_a("5", 5, UploadState::Queued),
            ],
        ),
        (
            "y".to_string(),
            vec![
                mk_a("2", 2, UploadState::Queued),
                mk_a("4", 4, UploadState::Uploaded { path: "/p".to_string() }),
            ],
        ),
    ]);
    assert_eq!(
        uploads_to_start(lists.clone(), 3).iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        vec!["2", "3"]
    );
    assert!(uploads_to_start(lists, 1).is_empty());
    assert!(attachments_ready(vec![mk_a("4", 4, UploadState::Uploaded { path: "/p".to_string() })]));
    assert!(!attachments_ready(vec![mk_a(
        "4",
        4,
        UploadState::Failed {
            message: "x".to_string(),
            retry: true,
        }
    )]));
    assert!(attachments_ready(vec![]));
}
