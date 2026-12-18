use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex as StdMutex, RwLock},
    time::{Duration, Instant},
};

use aws_lc_rs::digest;
use axum::{
    Json,
    body::Bytes,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use tokio::sync::Mutex;

const MANIFEST_URL: &str =
    "https://github.com/joswayski/captures/releases/download/preview/latest.json";
pub(crate) const MAX_BODY_BYTES: usize = 32 * 1024;
const MAX_FEEDBACK_CLIENTS: usize = 10_000;
const MANIFEST_TTL: Duration = Duration::from_secs(60);
const MANIFEST_FAILURE_BACKOFF: Duration = Duration::from_secs(30);
const FEEDBACK_COOLDOWN: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct ApiState {
    client: reqwest::Client,
    webhook_client: reqwest::Client,
    webhook: Option<String>,
    manifest_url: Arc<str>,
    manifest: Arc<RwLock<ManifestCache>>,
    manifest_refresh: Arc<Mutex<()>>,
    feedback_clients: Arc<StdMutex<FeedbackRateLimiter>>,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum ClientKey {
    Unknown,
    Hash([u8; 8]),
}

#[derive(Default)]
struct FeedbackRateLimiter {
    entries: HashMap<ClientKey, Instant>,
    order: VecDeque<(ClientKey, Instant)>,
}

impl FeedbackRateLimiter {
    fn check_and_record(&mut self, key: ClientKey, now: Instant) -> Result<(), u64> {
        if let Some(&previous) = self.entries.get(&key) {
            let elapsed = now.saturating_duration_since(previous);
            if elapsed < FEEDBACK_COOLDOWN {
                return Err(FEEDBACK_COOLDOWN.saturating_sub(elapsed).as_secs().max(1));
            }
        }
        // Amortized O(1) eviction: pop expired/stale queue heads first, then
        // evict the oldest live entry if still at capacity.
        while self.entries.len() >= MAX_FEEDBACK_CLIENTS {
            let Some((old_key, old_time)) = self.order.pop_front() else {
                break;
            };
            if self.entries.get(&old_key) == Some(&old_time) {
                self.entries.remove(&old_key);
            }
        }
        self.entries.insert(key, now);
        self.order.push_back((key, now));
        Ok(())
    }

    fn remove(&mut self, key: ClientKey) {
        self.entries.remove(&key);
    }
}

#[derive(Default)]
struct ManifestCache {
    current: Option<CachedManifest>,
    retry_after: Option<Instant>,
}

struct CachedManifest {
    bytes: Bytes,
    etag: HeaderValue,
    upstream_etag: Option<HeaderValue>,
    fetched: Instant,
    expires: Instant,
}

fn valid_manifest(bytes: &[u8]) -> bool {
    serde_json::from_slice::<Value>(bytes).is_ok_and(|value| {
        value
            .get("version")
            .and_then(Value::as_str)
            .is_some_and(|v| !v.trim().is_empty())
            && value.get("platforms").is_some_and(Value::is_object)
    })
}

fn compute_etag(bytes: &[u8]) -> HeaderValue {
    let hash = digest::digest(&digest::SHA256, bytes);
    let mut tag = String::with_capacity(18);
    tag.push('"');
    for byte in &hash.as_ref()[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut tag, "{byte:02x}");
    }
    tag.push('"');
    HeaderValue::from_str(&tag).expect("hex ETag")
}

fn matches_if_none_match(headers: &HeaderMap, etag: &HeaderValue) -> bool {
    let Ok(target) = etag.to_str() else {
        return false;
    };
    let target = target.strip_prefix("W/").unwrap_or(target);
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|list| list.split(','))
        .map(str::trim)
        .any(|candidate| {
            candidate == "*" || candidate.strip_prefix("W/").unwrap_or(candidate) == target
        })
}

impl ApiState {
    pub fn new(webhook: Option<String>) -> Self {
        Self::with_manifest_url(webhook, MANIFEST_URL)
    }

    pub(crate) fn with_manifest_url(webhook: Option<String>, manifest_url: &str) -> Self {
        crate::ensure_tls_provider();
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let webhook_client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_else(|_| client.clone());
        Self {
            client,
            webhook_client,
            webhook,
            manifest_url: Arc::from(manifest_url),
            manifest: Arc::new(RwLock::new(ManifestCache::default())),
            manifest_refresh: Arc::new(Mutex::new(())),
            feedback_clients: Arc::new(StdMutex::new(FeedbackRateLimiter::default())),
        }
    }
}

pub async fn preview(State(state): State<ApiState>, headers: HeaderMap) -> Response {
    if let Some((response, needs_refresh)) = cached_manifest(&state, &headers, false) {
        if needs_refresh {
            spawn_manifest_refresh(state);
        }
        return response;
    }
    // Single-flight cold refresh so concurrent requests don't stampede GitHub;
    // waiters re-check the freshly populated cache.
    let _refresh_guard = state.manifest_refresh.lock().await;
    if let Some((response, _)) = cached_manifest(&state, &headers, false) {
        return response;
    }
    refresh_manifest_locked(&state).await;
    cached_manifest(&state, &headers, true)
        .map(|(response, _)| response)
        .unwrap_or_else(|| {
            api_json(
                StatusCode::BAD_GATEWAY,
                json!({"error":"updater manifest is unavailable"}),
                None,
            )
        })
}

fn spawn_manifest_refresh(state: ApiState) {
    let Ok(guard) = state.manifest_refresh.clone().try_lock_owned() else {
        return;
    };
    tokio::spawn(async move {
        let _guard = guard;
        refresh_manifest_locked(&state).await;
    });
}

async fn refresh_manifest_locked(state: &ApiState) {
    let upstream_etag = state
        .manifest
        .read()
        .ok()
        .and_then(|cache| cache.current.as_ref().and_then(|c| c.upstream_etag.clone()));
    let mut request = state
        .client
        .get(state.manifest_url.as_ref())
        .header(header::ACCEPT, "application/json")
        .header(header::USER_AGENT, "captures-api")
        .timeout(Duration::from_secs(5));
    if let Some(etag) = upstream_etag {
        request = request.header(header::IF_NONE_MATCH, etag);
    }
    let fetched = request.send().await;
    match fetched {
        Ok(response) if response.status() == StatusCode::NOT_MODIFIED => {
            let now = Instant::now();
            if let Ok(mut cache) = state.manifest.write() {
                if let Some(current) = cache.current.as_mut() {
                    current.fetched = now;
                    current.expires = now + MANIFEST_TTL;
                }
                cache.retry_after = None;
            }
            return;
        }
        Ok(mut response) if response.status().is_success() => {
            const MAX_MANIFEST_BYTES: usize = 256 * 1024;
            let upstream_etag = response.headers().get(header::ETAG).cloned();
            if response
                .content_length()
                .is_none_or(|len| len <= MAX_MANIFEST_BYTES as u64)
            {
                let mut bytes = Vec::with_capacity(
                    response
                        .content_length()
                        .and_then(|len| usize::try_from(len).ok())
                        .unwrap_or(4096)
                        .min(MAX_MANIFEST_BYTES),
                );
                let mut stream_ok = true;
                loop {
                    match response.chunk().await {
                        Ok(Some(chunk)) => {
                            if bytes.len() + chunk.len() > MAX_MANIFEST_BYTES {
                                tracing::warn!("updater manifest exceeded byte limit");
                                stream_ok = false;
                                break;
                            }
                            bytes.extend_from_slice(&chunk);
                        }
                        Ok(None) => break,
                        Err(err) => {
                            tracing::warn!(error = %err, "failed reading updater manifest stream");
                            stream_ok = false;
                            break;
                        }
                    }
                }
                if stream_ok && valid_manifest(&bytes) {
                    let etag = compute_etag(&bytes);
                    let payload = Bytes::from(bytes);
                    let now = Instant::now();
                    if let Ok(mut cache) = state.manifest.write() {
                        cache.current = Some(CachedManifest {
                            bytes: payload,
                            etag,
                            upstream_etag,
                            fetched: now,
                            expires: now + MANIFEST_TTL,
                        });
                        cache.retry_after = None;
                    }
                    return;
                } else if stream_ok {
                    tracing::warn!("updater manifest payload failed schema validation");
                }
            } else {
                tracing::warn!("updater manifest content-length exceeded byte limit");
            }
        }
        Ok(response) => {
            tracing::warn!(status = %response.status(), "updater manifest upstream returned error");
        }
        Err(err) => {
            tracing::warn!(error = %err, "updater manifest upstream request failed");
        }
    }
    if let Ok(mut cache) = state.manifest.write() {
        cache.retry_after = Some(Instant::now() + MANIFEST_FAILURE_BACKOFF);
    }
}

fn cached_manifest(
    state: &ApiState,
    headers: &HeaderMap,
    after_refresh: bool,
) -> Option<(Response, bool)> {
    let cache = state.manifest.read().ok()?;
    let now = Instant::now();
    if let Some(value) = cache.current.as_ref() {
        let backed_off = cache.retry_after.is_some_and(|until| now < until);
        let expired = now >= value.expires;
        let needs_refresh = !after_refresh && !backed_off && expired;
        let age = now.saturating_duration_since(value.fetched).as_secs();
        let is_stale = expired;
        let response = if matches_if_none_match(headers, &value.etag) {
            manifest_not_modified(value.etag.clone(), age, is_stale)
        } else {
            manifest_response(value.bytes.clone(), value.etag.clone(), age, is_stale)
        };
        return Some((response, needs_refresh));
    }
    if !after_refresh && cache.retry_after.is_some_and(|until| now < until) {
        return Some((
            api_json(
                StatusCode::BAD_GATEWAY,
                json!({"error":"updater manifest is unavailable"}),
                None,
            ),
            false,
        ));
    }
    None
}

fn apply_manifest_headers(headers: &mut HeaderMap, etag: HeaderValue, age: u64, stale: bool) {
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if stale {
            "public, max-age=15"
        } else {
            "public, max-age=60"
        }),
    );
    headers.insert(header::ETAG, etag);
    headers.insert(header::AGE, HeaderValue::from(age));
}

fn manifest_not_modified(etag: HeaderValue, age: u64, stale: bool) -> Response {
    let mut response = StatusCode::NOT_MODIFIED.into_response();
    apply_manifest_headers(response.headers_mut(), etag, age, stale);
    response
}

fn manifest_response(bytes: Bytes, etag: HeaderValue, age: u64, stale: bool) -> Response {
    let mut response = (StatusCode::OK, bytes).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    apply_manifest_headers(response.headers_mut(), etag, age, stale);
    response
}

pub async fn feedback(State(state): State<ApiState>, headers: HeaderMap, body: Bytes) -> Response {
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    if origin.is_some_and(|v| !allowed_origin(v)) {
        return api_json(
            StatusCode::FORBIDDEN,
            json!({"error":"origin not allowed"}),
            origin,
        );
    }
    if body.len() > MAX_BODY_BYTES {
        return api_json(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({"error":"request body is too large"}),
            origin,
        );
    }
    let value: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => {
            return api_json(
                StatusCode::BAD_REQUEST,
                json!({"error":"request body must be valid JSON"}),
                origin,
            );
        }
    };
    let feedback = match parse_feedback(&value) {
        Ok(v) => v,
        Err(error) => return api_json(StatusCode::BAD_REQUEST, json!({"error":error}), origin),
    };
    let Some(webhook) = &state.webhook else {
        return api_json(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error":"feedback service is not configured"}),
            origin,
        );
    };
    let client_ip = headers
        .get("cf-connecting-ip")
        .or_else(|| headers.get("x-real-ip"))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("unknown");
    let client_key = client_key_for(client_ip);
    let now = Instant::now();
    {
        let mut limits = state
            .feedback_clients
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Err(retry_after) = limits.check_and_record(client_key, now) {
            let mut response = api_json(
                StatusCode::TOO_MANY_REQUESTS,
                json!({"error":"please wait a minute before sending more feedback"}),
                origin,
            );
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(retry_after));
            return response;
        }
    }
    let client_tag = format_client_key(client_key);
    let result = state
        .webhook_client
        .post(webhook)
        .timeout(Duration::from_secs(10))
        .json(&discord_payload(&feedback, &client_tag))
        .send()
        .await;
    match result {
        Ok(response) if response.status().is_success() => {
            api_json(StatusCode::CREATED, json!({"ok":true}), origin)
        }
        Ok(response) => {
            let status = response.status();
            tracing::warn!(%status, "discord feedback webhook returned non-success");
            // Keep the client rate-limited when Discord itself throttles us so
            // callers cannot immediately amplify 429s against the webhook.
            if status != StatusCode::TOO_MANY_REQUESTS {
                state
                    .feedback_clients
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(client_key);
            }
            api_json(
                StatusCode::BAD_GATEWAY,
                json!({"error":"failed to deliver feedback"}),
                origin,
            )
        }
        Err(err) => {
            tracing::warn!(error = %err, "discord feedback webhook request failed");
            state
                .feedback_clients
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(client_key);
            api_json(
                StatusCode::BAD_GATEWAY,
                json!({"error":"failed to deliver feedback"}),
                origin,
            )
        }
    }
}

pub async fn feedback_options(headers: HeaderMap) -> Response {
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    if origin.is_some_and(|v| !allowed_origin(v)) {
        return api_json(
            StatusCode::FORBIDDEN,
            json!({"error":"origin not allowed"}),
            origin,
        );
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    add_cors(response.headers_mut(), origin);
    response.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("Content-Type"),
    );
    response.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("POST, OPTIONS"),
    );
    response
}

struct Feedback {
    message: String,
    contact: Option<String>,
    category: String,
    source: String,
    app: Option<String>,
    os: Option<String>,
    os_version: Option<String>,
    arch: Option<String>,
}
fn parse_feedback(value: &Value) -> Result<Feedback, String> {
    let object = value
        .as_object()
        .ok_or("request body must be a JSON object")?;
    let required = |name, max| string(object.get(name), name, max, true);
    let optional = |name, max| string(object.get(name), name, max, false);
    let message = required("message", 8000)?.expect("required");
    let category = optional("category", 128)?
        .unwrap_or_else(|| "bug".into())
        .to_lowercase();
    if !["bug", "idea", "other", "crash"].contains(&category.as_str()) {
        return Err("category must be one of: bug, idea, other, crash".into());
    }
    let source = optional("source", 128)?
        .unwrap_or_else(|| "desktop".into())
        .to_lowercase();
    if !["desktop", "web"].contains(&source.as_str()) {
        return Err("source must be one of: desktop, web".into());
    }
    Ok(Feedback {
        message,
        contact: optional("contact", 200)?,
        category,
        source,
        app: optional("app_version", 128)?,
        os: optional("os", 128)?,
        os_version: optional("os_version", 128)?,
        arch: optional("arch", 128)?,
    })
}
fn string(
    value: Option<&Value>,
    name: &str,
    max: usize,
    required: bool,
) -> Result<Option<String>, String> {
    if value.is_none()
        || value == Some(&Value::Null)
        || value == Some(&Value::String(String::new()))
    {
        return if required {
            Err(format!("{name} is required"))
        } else {
            Ok(None)
        };
    }
    let text = value
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{name} must be a string"))?
        .trim()
        .to_owned();
    if text.is_empty() {
        return if required {
            Err(format!("{name} is required"))
        } else {
            Ok(None)
        };
    }
    if text.chars().count() > max {
        return Err(format!("{name} must be at most {max} characters"));
    }
    Ok(Some(text))
}
fn client_key_for(client: &str) -> ClientKey {
    if client == "unknown" {
        return ClientKey::Unknown;
    }
    let hash = digest::digest(&digest::SHA256, client.as_bytes());
    let mut prefix = [0_u8; 8];
    prefix.copy_from_slice(&hash.as_ref()[..8]);
    ClientKey::Hash(prefix)
}

fn format_client_key(key: ClientKey) -> String {
    match key {
        ClientKey::Unknown => "unknown".to_owned(),
        ClientKey::Hash(prefix) => {
            let mut hex = String::with_capacity(16);
            for byte in prefix {
                use std::fmt::Write as _;
                let _ = write!(&mut hex, "{byte:02x}");
            }
            hex
        }
    }
}

fn discord_payload(f: &Feedback, client: &str) -> Value {
    let (title, color) = match f.category.as_str() {
        "idea" => ("Idea", 0x58a6ff),
        "other" => ("Other feedback", 0x8b949e),
        "crash" => ("Crash report", 0xd29922),
        _ => ("Bug report", 0xef4650),
    };
    let mut fields = vec![
        json!({"name":"Category","value":f.category,"inline":true}),
        json!({"name":"Source","value":f.source,"inline":true}),
    ];
    if let Some(v) = &f.app {
        fields.push(json!({"name":"App","value":v,"inline":true}));
    }
    let system = [f.os.as_deref(), f.os_version.as_deref(), f.arch.as_deref()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    if !system.is_empty() {
        fields.push(json!({"name":"System","value":system,"inline":true}));
    }
    if let Some(v) = &f.contact {
        fields.push(json!({"name":"Contact","value":v,"inline":true}));
    }
    fields.push(json!({"name":"Client","value":truncate(client,64),"inline":true}));
    json!({
        "allowed_mentions": {"parse": []},
        "embeds": [{"title":title,"description":description(f),"color":color,"fields":fields}]
    })
}
fn description(f: &Feedback) -> String {
    if f.category != "crash" {
        return truncate(&f.message, 4000);
    }
    let Some((intro, detail)) = f.message.split_once("\n\n") else {
        return truncate(&f.message, 4000);
    };
    let detail = detail.trim().replace("```", "'''");
    // The wrapper `"\n\n```\n...\n```"` adds 10 characters around `detail`.
    let intro = truncate(intro.trim(), 3990);
    let budget = 4000usize.saturating_sub(intro.chars().count() + 10);
    if budget == 0 {
        return intro;
    }
    format!("{intro}\n\n```\n{}\n```", truncate(&detail, budget))
}
fn truncate(v: &str, max: usize) -> String {
    if v.chars().count() <= max {
        return v.into();
    }
    v.chars()
        .take(max.saturating_sub(1))
        .chain(std::iter::once('…'))
        .collect()
}
fn allowed_origin(v: &str) -> bool {
    matches!(
        v,
        "https://captur.es" | "http://localhost:5174" | "http://127.0.0.1:5174"
    )
}
fn api_json(status: StatusCode, value: Value, origin: Option<&str>) -> Response {
    let mut r = (status, Json(value)).into_response();
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    add_cors(r.headers_mut(), origin);
    r
}
fn add_cors(headers: &mut HeaderMap, origin: Option<&str>) {
    headers.insert(header::VARY, HeaderValue::from_static("Origin"));
    if let Some(v) = origin.filter(|v| allowed_origin(v)) {
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_str(v).expect("allowed origin"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{Feedback, description};

    #[test]
    fn crash_description_stays_within_discord_4000_char_limit() {
        for intro_len in [3985, 3989, 3990, 3991, 4050] {
            let feedback = Feedback {
                category: "crash".to_owned(),
                message: format!("{}\n\n{}", "a".repeat(intro_len), "b".repeat(500)),
                contact: None,
                source: "desktop".to_owned(),
                app: None,
                os: None,
                os_version: None,
                arch: None,
            };
            let rendered = description(&feedback);
            assert!(
                rendered.chars().count() <= 4000,
                "intro_len={intro_len} produced {} chars",
                rendered.chars().count()
            );
        }
    }
}
