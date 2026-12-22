//! The Tailscale adapter against a fake API served on a local socket.

#[cfg(test)]
mod cases {
    use std::future::IntoFuture;
    use std::sync::{Arc, Mutex};

    use aegis_adapters::BaseUrl;
    use aegis_adapters::tailscale::{ClientId, ClientSecret, OAuthCredentials, TailscaleApi};
    use aegis_application::{
        DeviceId, DeviceRef, DeviceTagging, EnrollError, Enrolled, Enrollment, KeyMinter,
        NodeRemover, StateVolume, TailnetCause, TailnetError,
    };
    use aegis_domain::{HostName, TailnetTag, TailnetTags};
    use axum::body::to_bytes;
    use axum::extract::{Path, Request, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::{IntoResponse, Response};
    use axum::routing::{delete, get, post};
    use axum::{Json, Router};
    use serde_json::{Value, json};
    use tokio::net::TcpListener;

    const CLIENT_ID: &str = "client-1";
    const CLIENT_SECRET: &str = "tskey-client-supersecret";
    const ACCESS_TOKEN: &str = "access-token-xyz";
    const MINTED_KEY: &str = "tskey-auth-minted";

    /// How the fake answers.
    #[derive(Clone)]
    enum Behavior {
        Normal,
        /// Every call except the token exchange answers this status.
        Status(StatusCode),
        /// Every call except the token exchange answers this status with this body.
        StatusWith(StatusCode, Value),
        /// Every call except the token exchange answers 400 with this body.
        Refuse(Value),
        /// Every call except the token exchange answers 400 with this plain text.
        RefuseText(String),
        /// The token exchange answers 400 with this body.
        RefuseToken(Value),
        /// Every answer has the right fields with the wrong types, holding the secret.
        Malformed,
        /// Every answer is larger than the client accepts.
        Oversized,
        /// The token exchange redirects to this URL.
        Redirect(String),
    }

    /// Everything the fake received, one line per request.
    #[derive(Clone)]
    struct Fake {
        log: Arc<Mutex<Vec<String>>>,
        behavior: Behavior,
    }

    struct Served {
        root: String,
        fake: Fake,
    }

    struct Harness {
        api: TailscaleApi,
        fake: Fake,
    }

    fn record(fake: &Fake, line: &str) {
        fake.log.lock().unwrap().push(line.to_owned());
    }

    fn lines(fake: &Fake) -> Vec<String> {
        fake.log.lock().unwrap().clone()
    }

    fn authorized(headers: &HeaderMap) -> bool {
        let expected = format!("Bearer {ACCESS_TOKEN}");
        headers
            .get("authorization")
            .is_some_and(|value| *value == *expected)
    }

    /// The answer to an authorized call: `answer`, or what the behavior makes of it.
    fn reply(fake: &Fake, headers: &HeaderMap, answer: Value) -> Response {
        let wrong = json!({ "key": [CLIENT_SECRET], "devices": [CLIENT_SECRET] });
        match (&fake.behavior, authorized(headers)) {
            (_, false) => StatusCode::UNAUTHORIZED.into_response(),
            (Behavior::Status(code), _) => (*code, Json(json!({}))).into_response(),
            (Behavior::StatusWith(code, body), _) => (*code, Json(body.clone())).into_response(),
            (Behavior::Refuse(body), _) => refusal(body),
            (Behavior::RefuseText(text), _) => plain_refusal(text),
            (Behavior::Malformed, _) => Json(wrong).into_response(),
            (Behavior::Oversized, _) => Json(json!({ "key": "k".repeat(2 << 20) })).into_response(),
            _ => Json(answer).into_response(),
        }
    }

    fn plain_refusal(text: &str) -> Response {
        (StatusCode::BAD_REQUEST, text.to_owned()).into_response()
    }

    fn refusal(body: &Value) -> Response {
        (StatusCode::BAD_REQUEST, Json(body)).into_response()
    }

    fn redirect(url: &str) -> Response {
        (StatusCode::TEMPORARY_REDIRECT, [("location", url)]).into_response()
    }

    async fn token(State(fake): State<Fake>, body: String) -> Response {
        record(&fake, &format!("POST /api/v2/oauth/token {body}"));
        let valid = body.contains(CLIENT_SECRET) && body.contains("grant_type=client_credentials");
        let granted = json!({ "access_token": ACCESS_TOKEN });
        let wrong = json!({ "access_token": [CLIENT_SECRET] });
        match (&fake.behavior, valid) {
            (Behavior::Redirect(url), _) => redirect(url),
            (Behavior::RefuseToken(body), _) => refusal(body),
            (_, false) => StatusCode::UNAUTHORIZED.into_response(),
            (Behavior::Malformed, _) => Json(wrong).into_response(),
            _ => Json(granted).into_response(),
        }
    }

    async fn keys(
        State(fake): State<Fake>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> Response {
        record(&fake, &format!("POST /api/v2/tailnet/-/keys {body}"));
        reply(&fake, &headers, json!({ "key": MINTED_KEY }))
    }

    async fn devices(State(fake): State<Fake>, headers: HeaderMap) -> Response {
        record(&fake, "GET /api/v2/tailnet/-/devices");
        let list = json!({ "devices": [
            { "id": "111", "hostname": "solo", "tags": ["tag:app"] },
            { "id": "222", "hostname": "twin", "tags": ["tag:app"] },
            { "id": "333", "hostname": "Twin", "tags": ["tag:app"] },
            { "id": "444", "tags": ["tag:app"] },
            { "id": "555", "hostname": "laptop" },
            { "id": "a/b", "hostname": "evil", "tags": ["tag:app"] },
        ]});
        reply(&fake, &headers, list)
    }

    async fn remove(
        State(fake): State<Fake>,
        headers: HeaderMap,
        Path(device): Path<String>,
    ) -> Response {
        record(&fake, &format!("DELETE /api/v2/device/{device}"));
        match device.as_str() {
            "gone" if authorized(&headers) => StatusCode::NOT_FOUND.into_response(),
            _ => reply(&fake, &headers, json!({})),
        }
    }

    async fn retag(State(fake): State<Fake>, request: Request) -> Response {
        let (parts, body) = request.into_parts();
        let body = to_bytes(body, 1024).await.unwrap();
        let body = String::from_utf8(body.to_vec()).unwrap();
        record(&fake, &format!("POST {} {body}", parts.uri.path()));
        reply(&fake, &parts.headers, json!({}))
    }

    fn router(fake: Fake) -> Router {
        Router::new()
            .route("/api/v2/oauth/token", post(token))
            .route("/api/v2/tailnet/-/keys", post(keys))
            .route("/api/v2/tailnet/-/devices", get(devices))
            .route("/api/v2/device/{device}", delete(remove))
            .route("/api/v2/device/{device}/tags", post(retag))
            .with_state(fake)
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    fn credentials(secret: &str) -> OAuthCredentials {
        OAuthCredentials::new(ClientId::new(CLIENT_ID), ClientSecret::new(secret))
    }

    async fn serve(behavior: Behavior) -> Served {
        let fake = Fake {
            log: Arc::default(),
            behavior,
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(axum::serve(listener, router(fake.clone())).into_future());
        Served { root, fake }
    }

    async fn harness_with(behavior: Behavior, secret: &str) -> Harness {
        let served = serve(behavior).await;
        let api = TailscaleApi::with_base(BaseUrl::new(served.root), credentials(secret)).unwrap();
        Harness {
            api,
            fake: served.fake,
        }
    }

    async fn harness() -> Harness {
        harness_with(Behavior::Normal, CLIENT_SECRET).await
    }

    fn tags(names: &[&str]) -> TailnetTags {
        names
            .iter()
            .map(|name| TailnetTag::new(*name).unwrap())
            .collect()
    }

    fn app_tags() -> TailnetTags {
        tags(&["tag:app"])
    }

    fn create_of(line: &str) -> Value {
        let body: Value = serde_json::from_str(line.split_once("keys ").unwrap().1).unwrap();
        body["capabilities"]["devices"]["create"].clone()
    }

    fn by_hostname(name: &str) -> DeviceRef {
        DeviceRef::Hostname(HostName::new(name).unwrap())
    }

    fn by_id(device: &str) -> DeviceRef {
        DeviceRef::Identifier(DeviceId::new(device).unwrap())
    }

    fn deleted_nothing(fake: &Fake) -> bool {
        lines(fake).iter().all(|line| !line.starts_with("DELETE"))
    }

    fn form_fields(request: &str) -> Vec<String> {
        let body = request.rsplit(' ').next().unwrap();
        let mut fields: Vec<String> = body.split('&').map(str::to_owned).collect();
        fields.sort();
        fields
    }

    fn leaks(text: &str) -> bool {
        text.contains(CLIENT_SECRET) || text.contains(MINTED_KEY)
    }

    fn device_id(device: &str) -> DeviceId {
        DeviceId::new(device).unwrap()
    }

    #[test]
    fn a_retag_sends_the_devices_scope_the_path_and_the_new_tags() {
        let runtime = runtime();
        let harness = runtime.block_on(harness());
        let wanted = tags(&["tag:app", "tag:web"]);
        let done = runtime.block_on(harness.api.set_tags(&device_id("111"), &wanted));
        assert_eq!(done, Ok(()));
        let seen = lines(&harness.fake);
        assert!(form_fields(&seen[0]).contains(&"scope=devices%3Acore".to_owned()));
        assert_eq!(
            seen[1],
            r#"POST /api/v2/device/111/tags {"tags":["tag:app","tag:web"]}"#
        );
    }

    #[test]
    fn a_refused_retag_is_a_closed_cause_without_the_answer() {
        let message = "requested tags [tag:app] are not permitted: secret-detail";
        let runtime = runtime();
        let refusal = Behavior::StatusWith(StatusCode::FORBIDDEN, json!({ "message": message }));
        let harness = runtime.block_on(harness_with(refusal, CLIENT_SECRET));
        let done = runtime.block_on(harness.api.set_tags(&device_id("111"), &app_tags()));
        let error = done.unwrap_err();
        assert_eq!(error, TailnetError::Refused(TailnetCause::TagDenied));
        assert!(!error.to_string().contains("secret-detail"));
    }

    #[test]
    fn the_tagged_devices_are_read_without_the_untagged_ones() {
        let runtime = runtime();
        let harness = runtime.block_on(harness());
        let devices = runtime.block_on(harness.api.tagged_devices()).unwrap();
        let shown = format!("{devices:?}");
        assert!(shown.contains("solo") && !shown.contains("laptop") && !shown.contains("evil"));
    }

    #[test]
    fn a_key_is_single_use_preauthorized_non_ephemeral_and_tagged() {
        let runtime = runtime();
        let harness = runtime.block_on(harness());
        let key = runtime.block_on(harness.api.mint(&tags(&["tag:app", "tag:web"])));
        assert_eq!(key.unwrap().expose(), MINTED_KEY);
        let seen = lines(&harness.fake);
        assert_eq!(seen.len(), 2);
        let create = create_of(&seen[1]);
        assert_eq!(create["reusable"], json!(false));
        assert_eq!(create["ephemeral"], json!(false));
        assert_eq!(create["preauthorized"], json!(true));
        assert_eq!(create["tags"], json!(["tag:app", "tag:web"]));
    }

    #[test]
    fn the_token_asks_only_for_the_scope_of_the_key() {
        let runtime = runtime();
        let harness = runtime.block_on(harness());
        runtime.block_on(harness.api.mint(&app_tags())).unwrap();
        let expected = [
            "client_id=client-1",
            "client_secret=tskey-client-supersecret",
            "grant_type=client_credentials",
            "scope=auth_keys",
        ];
        assert_eq!(form_fields(&lines(&harness.fake)[0]), expected);
    }

    #[test]
    fn the_token_asks_only_for_the_scope_of_deleting() {
        let runtime = runtime();
        let harness = runtime.block_on(harness());
        runtime.block_on(harness.api.remove(&by_id("111"))).unwrap();
        let fields = form_fields(&lines(&harness.fake)[0]);
        assert!(fields.contains(&"scope=devices%3Acore".to_owned()));
    }

    #[test]
    fn bad_credentials_are_rejected_without_leaking_the_secret() {
        let runtime = runtime();
        let harness = runtime.block_on(harness_with(Behavior::Normal, "wrong-secret"));
        let error = runtime.block_on(harness.api.mint(&app_tags())).unwrap_err();
        assert_eq!(
            error,
            TailnetError::Refused(TailnetCause::CredentialsRejected)
        );
        assert!(!error.to_string().contains("wrong-secret"));
        assert!(!format!("{:?}", harness.api).contains("wrong-secret"));
    }

    #[test]
    fn credentials_never_print_the_secret() {
        let secret = ClientSecret::new(CLIENT_SECRET);
        let both = credentials(CLIENT_SECRET);
        assert!(!leaks(&format!("{secret:?}")));
        assert!(!leaks(&format!("{both:?}")));
        let runtime = runtime();
        let harness = runtime.block_on(harness());
        assert!(!leaks(&format!("{:?}", harness.api)));
    }

    #[test]
    fn a_refused_call_is_rejected_whatever_the_endpoint() {
        let runtime = runtime();
        let refusal = Behavior::Status(StatusCode::FORBIDDEN);
        let harness = runtime.block_on(harness_with(refusal, CLIENT_SECRET));
        let minted = runtime.block_on(harness.api.mint(&app_tags()));
        let by_id = runtime.block_on(harness.api.remove(&by_id("111")));
        let named = runtime.block_on(harness.api.remove(&by_hostname("solo")));
        let scope = Err(TailnetError::Refused(TailnetCause::ScopeMissing));
        assert_eq!(minted.map(drop), scope);
        assert_eq!(by_id, scope);
        assert_eq!(named, scope);
    }

    fn cause_of(status: StatusCode, body: Value) -> TailnetCause {
        let runtime = runtime();
        let harness = runtime.block_on(harness_with(
            Behavior::StatusWith(status, body),
            CLIENT_SECRET,
        ));
        let error = runtime.block_on(harness.api.mint(&app_tags())).unwrap_err();
        assert!(!error.to_string().contains("secret-detail"), "{error}");
        error.cause()
    }

    #[test]
    fn a_forbidden_mint_that_names_a_tag_is_a_tag_the_client_may_not_use() {
        let message = "requested tags [tag:proxy] are invalid or not permitted: secret-detail";
        let cause = cause_of(StatusCode::FORBIDDEN, json!({ "message": message }));
        assert_eq!(cause, TailnetCause::TagDenied);
    }

    #[test]
    fn a_forbidden_mint_that_names_no_tag_is_a_missing_scope() {
        let body = json!({ "message": "calling actor does not have enough permissions" });
        assert_eq!(
            cause_of(StatusCode::FORBIDDEN, body),
            TailnetCause::ScopeMissing
        );
    }

    #[test]
    fn an_unauthorized_call_is_rejected_credentials() {
        let body = json!({ "message": "secret-detail" });
        let cause = cause_of(StatusCode::UNAUTHORIZED, body);
        assert_eq!(cause, TailnetCause::CredentialsRejected);
    }

    #[test]
    fn a_throttled_call_is_a_rate_limit_of_tailscale() {
        let cause = cause_of(StatusCode::TOO_MANY_REQUESTS, json!({}));
        assert_eq!(cause, TailnetCause::RateLimited);
    }

    #[test]
    fn a_failing_tailscale_is_unavailable() {
        let cause = cause_of(
            StatusCode::BAD_GATEWAY,
            json!({ "message": "secret-detail" }),
        );
        assert_eq!(cause, TailnetCause::Unavailable);
    }

    #[test]
    fn a_refusal_that_fits_no_cause_is_other_and_keeps_its_bounded_message() {
        let cause = cause_of(StatusCode::CONFLICT, json!({}));
        assert_eq!(cause, TailnetCause::Other);
    }

    fn refusal_of(body: Value) -> String {
        let runtime = runtime();
        let harness = runtime.block_on(harness_with(Behavior::Refuse(body), CLIENT_SECRET));
        let error = runtime.block_on(harness.api.mint(&app_tags())).unwrap_err();
        assert!(matches!(error, TailnetError::Rejected(_)));
        error.to_string()
    }

    #[test]
    fn a_refusal_reports_the_message_of_the_api() {
        let message = "requested tags [tag:aegis-controller] are invalid or not permitted";
        let shown = refusal_of(json!({ "message": message }));
        assert!(shown.contains("400 Bad Request"), "{shown}");
        assert!(shown.contains(message), "{shown}");
    }

    #[test]
    fn a_refusal_of_the_token_exchange_is_rejected_credentials_without_its_message() {
        let runtime = runtime();
        let body = json!({ "message": "invalid client" });
        let harness = runtime.block_on(harness_with(Behavior::RefuseToken(body), CLIENT_SECRET));
        let error = runtime.block_on(harness.api.mint(&app_tags())).unwrap_err();
        assert_eq!(error.cause(), TailnetCause::CredentialsRejected);
        assert!(!error.to_string().contains("invalid client"), "{error}");
    }

    #[test]
    fn a_long_message_is_cut_to_two_hundred_characters() {
        let shown = refusal_of(json!({ "message": "é".repeat(5000) }));
        let message = shown
            .split_once(": ")
            .unwrap()
            .1
            .split_once(": ")
            .unwrap()
            .1;
        assert_eq!(message.chars().count(), 201, "{shown}");
        assert!(message.ends_with('…'));
    }

    #[test]
    fn a_message_that_echoes_the_secret_is_withheld() {
        let shown = refusal_of(json!({ "message": format!("bad {CLIENT_SECRET} here") }));
        assert!(!leaks(&shown), "{shown}");
        assert!(shown.contains("withheld"), "{shown}");
    }

    #[test]
    fn a_message_that_holds_a_key_is_withheld() {
        let shown = refusal_of(json!({ "message": format!("key {MINTED_KEY} was refused") }));
        assert!(!shown.contains(MINTED_KEY), "{shown}");
        assert!(shown.contains("withheld"), "{shown}");
    }

    #[test]
    fn a_secret_cut_by_the_bound_is_still_withheld() {
        let padding = "x".repeat(190);
        let shown = refusal_of(json!({ "message": format!("{padding}{CLIENT_SECRET}") }));
        assert!(!shown.contains("tskey-"), "{shown}");
        assert!(shown.contains("withheld"), "{shown}");
    }

    #[test]
    fn a_body_without_a_message_keeps_the_status_only() {
        assert_eq!(
            refusal_of(json!({ "detail": "x" })),
            "tailscale refused the request: 400 Bad Request"
        );
        assert_eq!(
            refusal_of(json!({ "message": 7 })),
            "tailscale refused the request: 400 Bad Request"
        );
    }

    #[test]
    fn control_characters_in_a_message_cannot_forge_a_log_line() {
        let shown = refusal_of(json!({ "message": "first\nsecond\u{1b}[31m" }));
        assert!(
            !shown.contains('\n') && !shown.contains('\u{1b}'),
            "{shown:?}"
        );
    }

    #[test]
    fn a_token_refusal_that_echoes_a_secret_without_a_key_prefix_leaks_nothing() {
        let runtime = runtime();
        let body = json!({ "message": "bad plainsecret here" });
        let harness = runtime.block_on(harness_with(Behavior::RefuseToken(body), "plainsecret"));
        let error = runtime.block_on(harness.api.mint(&app_tags())).unwrap_err();
        assert!(!error.to_string().contains("plainsecret"), "{error}");
    }

    #[test]
    fn a_key_prefix_is_withheld_whatever_its_case() {
        let shown = refusal_of(json!({ "message": "got TSKEY-auth-abc" }));
        assert!(!shown.contains("abc"), "{shown}");
    }

    #[test]
    fn a_message_of_exactly_the_bound_is_not_cut() {
        let shown = refusal_of(json!({ "message": "a".repeat(200) }));
        assert!(shown.ends_with(&"a".repeat(200)), "{shown}");
    }

    #[test]
    fn an_empty_message_keeps_the_status_only() {
        assert_eq!(
            refusal_of(json!({ "message": "" })),
            "tailscale refused the request: 400 Bad Request"
        );
    }

    #[test]
    fn a_refused_delete_reports_the_message() {
        let runtime = runtime();
        let body = json!({ "message": "device is locked" });
        let harness = runtime.block_on(harness_with(Behavior::Refuse(body), CLIENT_SECRET));
        let error = runtime
            .block_on(harness.api.remove(&by_id("111")))
            .unwrap_err();
        assert!(error.to_string().contains("device is locked"), "{error}");
    }

    #[test]
    fn a_line_separator_in_a_message_is_blanked() {
        let shown = refusal_of(json!({ "message": "a\u{2028}b\u{202e}c" }));
        assert!(shown.ends_with("a b c"), "{shown:?}");
    }

    fn text_refusal_of(text: String) -> String {
        let runtime = runtime();
        let harness = runtime.block_on(harness_with(Behavior::RefuseText(text), CLIENT_SECRET));
        runtime
            .block_on(harness.api.mint(&app_tags()))
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn a_plain_text_refusal_keeps_the_status_only() {
        assert_eq!(
            text_refusal_of("<html>internal detail</html>".to_owned()),
            "tailscale refused the request: 400 Bad Request"
        );
    }

    #[test]
    fn an_oversized_refusal_keeps_the_status_only() {
        assert_eq!(
            text_refusal_of(format!(
                r#"{{"message":"visible","pad":"{}"}}"#,
                "x".repeat(2 << 20)
            )),
            "tailscale refused the request: 400 Bad Request"
        );
    }

    #[test]
    fn a_missing_route_is_not_a_missing_device() {
        let runtime = runtime();
        let missing = Behavior::Status(StatusCode::NOT_FOUND);
        let harness = runtime.block_on(harness_with(missing, CLIENT_SECRET));
        let minted = runtime.block_on(harness.api.mint(&app_tags()));
        let listed = runtime.block_on(harness.api.remove(&by_hostname("solo")));
        assert!(matches!(minted, Err(TailnetError::Rejected(_))));
        assert!(matches!(listed, Err(TailnetError::Rejected(_))));
    }

    #[test]
    fn an_unreadable_answer_fails_without_echoing_anything() {
        let runtime = runtime();
        let harness = runtime.block_on(harness_with(Behavior::Malformed, CLIENT_SECRET));
        let error = runtime.block_on(harness.api.mint(&app_tags())).unwrap_err();
        assert!(matches!(error, TailnetError::Unavailable(_)));
        assert!(!leaks(&error.to_string()));
        assert!(!leaks(&format!("{error:?}")));
    }

    #[test]
    fn an_unreadable_device_list_fails_without_deleting() {
        let runtime = runtime();
        let harness = runtime.block_on(harness_with(Behavior::Malformed, CLIENT_SECRET));
        let error = runtime
            .block_on(harness.api.remove(&by_hostname("solo")))
            .unwrap_err();
        assert!(matches!(error, TailnetError::Unavailable(_)));
        assert!(deleted_nothing(&harness.fake));
    }

    async fn closed_port() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    }

    #[test]
    fn an_unreachable_server_is_unavailable() {
        let runtime = runtime();
        let root = runtime.block_on(closed_port());
        let closed = TailscaleApi::with_base(BaseUrl::new(root), credentials(CLIENT_SECRET));
        let result = runtime.block_on(closed.unwrap().mint(&app_tags()));
        assert!(matches!(result, Err(TailnetError::Unavailable(_))));
    }

    #[test]
    fn an_answer_over_the_size_cap_is_refused() {
        let runtime = runtime();
        let harness = runtime.block_on(harness_with(Behavior::Oversized, CLIENT_SECRET));
        let error = runtime.block_on(harness.api.mint(&app_tags())).unwrap_err();
        assert!(matches!(error, TailnetError::Unavailable(_)));
        assert!(!error.to_string().contains("kkkk"));
    }

    #[test]
    fn a_redirect_is_not_followed_so_the_secret_goes_nowhere_else() {
        let runtime = runtime();
        let elsewhere = runtime.block_on(serve(Behavior::Normal));
        let target = format!("{}/api/v2/oauth/token", elsewhere.root);
        let harness = runtime.block_on(harness_with(Behavior::Redirect(target), CLIENT_SECRET));
        let result = runtime.block_on(harness.api.mint(&app_tags()));
        assert!(matches!(result, Err(TailnetError::Rejected(_))));
        assert_eq!(lines(&elsewhere.fake).len(), 0);
    }

    /// Nextest runs every test in a fresh process, so nothing has installed the TLS provider yet:
    /// the client must install it itself.
    #[test]
    fn the_official_client_builds_in_a_fresh_process() {
        assert!(TailscaleApi::new(credentials(CLIENT_SECRET)).is_ok());
    }

    #[test]
    fn a_base_url_that_would_expose_the_secret_is_refused() {
        let plain = BaseUrl::new("http://tailscale.example");
        let result = TailscaleApi::with_base(plain, credentials(CLIENT_SECRET));
        assert_eq!(result.unwrap_err(), TailnetError::InsecureBase);
    }

    #[test]
    fn a_device_is_deleted_by_id() {
        let runtime = runtime();
        let harness = runtime.block_on(harness());
        runtime.block_on(harness.api.remove(&by_id("111"))).unwrap();
        let seen = lines(&harness.fake);
        assert!(seen[0].starts_with("POST /api/v2/oauth/token"));
        assert_eq!(seen[1], "DELETE /api/v2/device/111");
    }

    #[test]
    fn a_device_is_deleted_by_its_only_hostname_match_ignoring_case() {
        let runtime = runtime();
        let harness = runtime.block_on(harness());
        runtime
            .block_on(harness.api.remove(&by_hostname("SOLO")))
            .unwrap();
        let seen = lines(&harness.fake);
        assert_eq!(seen[1], "GET /api/v2/tailnet/-/devices");
        assert_eq!(seen[2], "DELETE /api/v2/device/111");
    }

    #[test]
    fn an_ambiguous_or_unknown_hostname_deletes_nothing() {
        let runtime = runtime();
        let harness = runtime.block_on(harness());
        let twin = runtime.block_on(harness.api.remove(&by_hostname("twin")));
        let none = runtime.block_on(harness.api.remove(&by_hostname("nobody")));
        assert_eq!(twin, Err(TailnetError::AmbiguousHostname));
        assert_eq!(none, Err(TailnetError::NoSuchDevice));
        assert!(deleted_nothing(&harness.fake));
    }

    #[test]
    fn an_untagged_device_is_never_matched_by_hostname() {
        let runtime = runtime();
        let harness = runtime.block_on(harness());
        let result = runtime.block_on(harness.api.remove(&by_hostname("laptop")));
        assert_eq!(result, Err(TailnetError::NoSuchDevice));
        assert!(deleted_nothing(&harness.fake));
    }

    #[test]
    fn a_hostile_device_id_never_reaches_a_path() {
        let runtime = runtime();
        let harness = runtime.block_on(harness());
        let result = runtime.block_on(harness.api.remove(&by_hostname("evil")));
        assert!(matches!(result, Err(TailnetError::Unavailable(_))));
        assert!(deleted_nothing(&harness.fake));
    }

    #[test]
    fn a_device_that_is_already_gone_is_reported() {
        let runtime = runtime();
        let harness = runtime.block_on(harness());
        let result = runtime.block_on(harness.api.remove(&by_id("gone")));
        assert_eq!(result, Err(TailnetError::NoSuchDevice));
    }

    fn enroll(
        runtime: &tokio::runtime::Runtime,
        harness: Harness,
        volume: StateVolume,
    ) -> Result<Enrolled, EnrollError> {
        let enrollment = Enrollment::new(harness.api);
        runtime.block_on(enrollment.enroll(&app_tags(), volume))
    }

    #[test]
    fn existing_sidecar_state_makes_no_call_to_tailscale() {
        let runtime = runtime();
        let harness = runtime.block_on(harness());
        let fake = harness.fake.clone();
        let result = enroll(&runtime, harness, StateVolume::Populated);
        assert_eq!(result, Ok(Enrolled::AlreadyEnrolled));
        assert_eq!(lines(&fake).len(), 0);
    }

    #[test]
    fn an_empty_sidecar_state_mints_a_key_through_the_api() {
        let runtime = runtime();
        let harness = runtime.block_on(harness());
        let fake = harness.fake.clone();
        let result = enroll(&runtime, harness, StateVolume::Empty);
        assert!(matches!(result, Ok(Enrolled::Minted(_))));
        assert_eq!(lines(&fake).len(), 2);
    }
}
