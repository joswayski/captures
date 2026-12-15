use std::{
    collections::HashMap,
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
    feedback_clients: Arc<StdMutex<HashMap<String, Instant>>>,
}

#[derive(Default)]
struct ManifestCache {
    current: Option<CachedManifest>,
    retry_after: Option<Instant>,
}

struct CachedManifest {
    bytes: Bytes,
    fetched: Instant,
    expires: Instant,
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
            feedback_clients: Arc::new(StdMutex::new(HashMap::new())),
        }
    }
}

pub async fn preview(State(state): State<ApiState>) -> Response {
    if let Some(response) = cached_manifest(&state, false) {
        return response;
    }
    // Single-flight refresh so concurrent requests after cache expiry don't
    // stampede GitHub; waiters re-check the freshly populated cache.
    let _refresh_guard = state.manifest_refresh.lock().await;
    if let Some(response) = cached_manifest(&state, false) {
        return response;
    }
    let fetched = state
        .client
        .get(state.manifest_url.as_ref())
        .header(header::ACCEPT, "application/json")
        .header(header::USER_AGENT, "captures-api")
        .timeout(Duration::from_secs(5))
        .send()
        .await;
    match fetched {
        Ok(mut response) if response.status().is_success() => {
            const MAX_MANIFEST_BYTES: usize = 256 * 1024;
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
                if stream_ok
                    && let Ok(value) = serde_json::from_slice::<Value>(&bytes)
                    && value
                        .get("version")
                        .and_then(Value::as_str)
                        .is_some_and(|v| !v.trim().is_empty())
                    && value.get("platforms").is_some_and(Value::is_object)
                {
                    let payload = Bytes::from(bytes);
                    let now = Instant::now();
                    if let Ok(mut cache) = state.manifest.write() {
                        cache.current = Some(CachedManifest {
                            bytes: payload.clone(),
                            fetched: now,
                            expires: now + MANIFEST_TTL,
                        });
                        cache.retry_after = None;
                    }
                    return manifest_response(payload, 0, false);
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
    cached_manifest(&state, true).unwrap_or_else(|| {
        api_json(
            StatusCode::BAD_GATEWAY,
            json!({"error":"updater manifest is unavailable"}),
            None,
        )
    })
}

fn cached_manifest(state: &ApiState, stale: bool) -> Option<Response> {
    let cache = state.manifest.read().ok()?;
    let now = Instant::now();
    if let Some(value) = cache.current.as_ref() {
        let backed_off = cache.retry_after.is_some_and(|until| now < until);
        if !stale && !backed_off && now >= value.expires {
            return None;
        }
        let age = now.saturating_duration_since(value.fetched).as_secs();
        let is_stale = stale || now >= value.expires;
        return Some(manifest_response(value.bytes.clone(), age, is_stale));
    }
    if !stale && cache.retry_after.is_some_and(|until| now < until) {
        return Some(api_json(
            StatusCode::BAD_GATEWAY,
            json!({"error":"updater manifest is unavailable"}),
            None,
        ));
    }
    None
}

fn manifest_response(bytes: Bytes, age: u64, stale: bool) -> Response {
    let mut response = (StatusCode::OK, bytes).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if stale {
            "public, max-age=15"
        } else {
            "public, max-age=60"
        }),
    );
    response.headers_mut().insert(
        header::AGE,
        HeaderValue::from_str(&age.to_string()).expect("numeric age"),
    );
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
    let client = headers
        .get("cf-connecting-ip")
        .or_else(|| headers.get("x-real-ip"))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("unknown")
        .to_owned();
    let now = Instant::now();
    {
        let mut limits = state
            .feedback_clients
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(previous) = limits.get(&client) {
            let elapsed = now.saturating_duration_since(*previous);
            if elapsed < FEEDBACK_COOLDOWN {
                let retry_after = FEEDBACK_COOLDOWN.saturating_sub(elapsed).as_secs().max(1);
                let mut response = api_json(
                    StatusCode::TOO_MANY_REQUESTS,
                    json!({"error":"please wait a minute before sending more feedback"}),
                    origin,
                );
                if let Ok(value) = HeaderValue::from_str(&retry_after.to_string()) {
                    response.headers_mut().insert(header::RETRY_AFTER, value);
                }
                return response;
            }
        }
        if limits.len() >= MAX_FEEDBACK_CLIENTS {
            limits.retain(|_, time| now.saturating_duration_since(*time) < FEEDBACK_COOLDOWN);
            if limits.len() >= MAX_FEEDBACK_CLIENTS
                && let Some(oldest) = limits
                    .iter()
                    .min_by_key(|(_, time)| *time)
                    .map(|(key, _)| key.clone())
            {
                limits.remove(&oldest);
            }
        }
        limits.insert(client.clone(), now);
    }
    let client_tag = client_fingerprint(&client);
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
                    .remove(&client);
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
                .remove(&client);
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
fn client_fingerprint(client: &str) -> String {
    if client == "unknown" {
        return "unknown".to_owned();
    }
    let hash = digest::digest(&digest::SHA256, client.as_bytes());
    let mut hex = String::with_capacity(16);
    for byte in &hash.as_ref()[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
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
