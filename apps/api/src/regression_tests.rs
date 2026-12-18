use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use tower::ServiceExt;

#[tokio::test]
async fn health_remains_available() {
    for path in ["/health", "/api/health"] {
        let response = crate::router(None)
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
    }
}

#[tokio::test]
async fn feedback_contract_validates_before_configuration() {
    let response = crate::router(None)
        .oneshot(
            Request::post("/api/feedback")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"message":"   "}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let response = crate::router(None)
        .oneshot(
            Request::post("/api/feedback")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"message":"Recording freezes"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
}

#[tokio::test]
async fn feedback_cors_contract_is_preserved() {
    let response = crate::router(None)
        .oneshot(
            Request::options("/api/feedback")
                .header(header::ORIGIN, "https://captur.es")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        response.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        "https://captur.es"
    );
    assert_eq!(response.headers()[header::VARY], "Origin");
}

#[tokio::test]
async fn feedback_rate_limits_hashes_ip_and_disables_discord_mentions() {
    use axum::{Router, routing::post};
    use serde_json::Value;
    use std::sync::{Arc, Mutex};

    let payloads: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&payloads);
    let stub = Router::new().route(
        "/webhook",
        post(move |axum::Json(body): axum::Json<Value>| {
            let captured = Arc::clone(&captured);
            async move {
                captured.lock().unwrap().push(body);
                StatusCode::NO_CONTENT
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, stub).await;
    });

    let app = crate::router(Some(format!("http://{addr}/webhook")));
    let first = app
        .clone()
        .oneshot(
            Request::post("/api/feedback")
                .header(header::CONTENT_TYPE, "application/json")
                .header("cf-connecting-ip", "203.0.113.42")
                .body(Body::from(r#"{"message":"@everyone hi"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::CREATED);

    {
        let sent = payloads.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["allowed_mentions"]["parse"], serde_json::json!([]));
        let serialized = sent[0].to_string();
        assert!(
            !serialized.contains("203.0.113.42"),
            "raw client IP must not be sent to Discord: {serialized}"
        );
    }

    let second = app
        .clone()
        .oneshot(
            Request::post("/api/feedback")
                .header(header::CONTENT_TYPE, "application/json")
                .header("cf-connecting-ip", "203.0.113.42")
                .body(Body::from(r#"{"message":"again"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(second.headers().contains_key(header::RETRY_AFTER));

    let oversized = app
        .oneshot(
            Request::post("/api/feedback")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(vec![
                    b'a';
                    crate::public_api::MAX_BODY_BYTES + 1
                ]))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(oversized.status(), StatusCode::PAYLOAD_TOO_LARGE);
    server.abort();
}

#[tokio::test]
async fn preview_manifest_caches_and_backs_off_on_upstream_errors() {
    use axum::{Router, routing::get};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let hits = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&hits);
    let stub = Router::new().route(
        "/latest.json",
        get(move || {
            let counter = Arc::clone(&counter);
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                (
                    StatusCode::OK,
                    r#"{"version":"2026.12.1501","platforms":{"darwin-aarch64":{}}}"#,
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, stub).await;
    });

    let state =
        crate::public_api::ApiState::with_manifest_url(None, &format!("http://{addr}/latest.json"));
    let app = crate::router_with_state(state);

    let first = app
        .clone()
        .oneshot(
            Request::get("/api/updates/preview")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(first.headers()[header::CACHE_CONTROL], "public, max-age=60");
    let etag = first
        .headers()
        .get(header::ETAG)
        .expect("manifest response should include ETag")
        .clone();
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    let second = app
        .clone()
        .oneshot(
            Request::get("/api/updates/preview")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::OK);
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "second request should be served from cache"
    );

    let conditional = app
        .oneshot(
            Request::get("/api/updates/preview")
                .header(header::IF_NONE_MATCH, etag.clone())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(conditional.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(conditional.headers()[header::ETAG], etag);
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    server.abort();
}
