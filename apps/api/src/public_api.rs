use std::{
    borrow::Cow,
    collections::{HashMap, VecDeque},
    fmt,
    io::Write as _,
    sync::{
        Arc, Mutex as StdMutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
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
use flate2::{Compression, write::GzEncoder};
use serde::{
    Deserialize, Serialize,
    de::{self, Deserializer, IgnoredAny, MapAccess, Visitor},
};
use tokio::sync::Mutex;

const MANIFEST_URL: &str =
    "https://github.com/joswayski/captures/releases/download/preview/latest.json";
pub(crate) const MAX_BODY_BYTES: usize = 32 * 1024;
const MAX_FEEDBACK_CLIENTS: usize = 10_000;
const MANIFEST_TTL: Duration = Duration::from_secs(60);
const MANIFEST_STALE_WHILE_REVALIDATE: Duration = Duration::from_secs(10 * 60);
const MANIFEST_FAILURE_BACKOFF: Duration = Duration::from_secs(30);
const FEEDBACK_COOLDOWN: Duration = Duration::from_secs(60);

const JSON_CONTENT_TYPE: HeaderValue = HeaderValue::from_static("application/json");
const MANIFEST_CONTENT_TYPE: HeaderValue =
    HeaderValue::from_static("application/json; charset=utf-8");

#[derive(Clone)]
pub struct ApiState(Arc<ApiStateInner>);

struct ApiStateInner {
    client: reqwest::Client,
    webhook_client: Option<reqwest::Client>,
    webhook: Option<String>,
    manifest_url: Box<str>,
    manifest: RwLock<ManifestCache>,
    manifest_refresh: Mutex<()>,
    background_refresh: AtomicBool,
    feedback_clients: StdMutex<FeedbackRateLimiter>,
}

/// Amortized O(1) FIFO-evicting rate limiter for fixed-window feedback cooldowns.
#[derive(Default)]
struct FeedbackRateLimiter {
    entries: HashMap<ClientKey, Instant>,
    order: VecDeque<(ClientKey, Instant)>,
}

impl FeedbackRateLimiter {
    fn check_and_record(&mut self, client: ClientKey, now: Instant) -> Result<(), u64> {
        if let Some(&previous) = self.entries.get(&client) {
            let elapsed = now.saturating_duration_since(previous);
            if elapsed < FEEDBACK_COOLDOWN {
                return Err(FEEDBACK_COOLDOWN.saturating_sub(elapsed).as_secs().max(1));
            }
        }
        // Expire stale/timed-out entries from the FIFO head in O(1) amortized time.
        while let Some(&(key, timestamp)) = self.order.front() {
            let is_live = self.entries.get(&key) == Some(&timestamp);
            if !is_live {
                self.order.pop_front();
                continue;
            }
            if now.saturating_duration_since(timestamp) >= FEEDBACK_COOLDOWN {
                self.order.pop_front();
                self.entries.remove(&key);
            } else {
                break;
            }
        }
        // If still at capacity after pruning expired entries, evict the oldest live key.
        while self.entries.len() >= MAX_FEEDBACK_CLIENTS && !self.entries.contains_key(&client) {
            let Some((key, timestamp)) = self.order.pop_front() else {
                break;
            };
            if self.entries.get(&key) == Some(&timestamp) {
                self.entries.remove(&key);
            }
        }
        self.entries.insert(client, now);
        self.order.push_back((client, now));
        Ok(())
    }

    fn remove(&mut self, client: &ClientKey) {
        self.entries.remove(client);
    }
}

#[derive(Default)]
struct ManifestCache {
    current: Option<CachedManifest>,
    retry_after: Option<Instant>,
}

#[derive(Clone)]
struct ManifestPayload {
    bytes: Bytes,
    gzip_bytes: Option<Bytes>,
    etag: HeaderValue,
    etag_gzip: Option<HeaderValue>,
}

struct CachedManifest {
    payload: ManifestPayload,
    upstream_etag: Option<HeaderValue>,
    fetched: Instant,
    expires: Instant,
}

#[derive(Clone, Copy, Eq, PartialEq, Hash)]
enum ClientKey {
    Unknown,
    Hash([u8; 8]),
}

impl ClientKey {
    fn from_headers(headers: &HeaderMap) -> Self {
        let Some(client) = headers
            .get("cf-connecting-ip")
            .or_else(|| headers.get("x-real-ip"))
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            return Self::Unknown;
        };
        if client == "unknown" {
            return Self::Unknown;
        }
        let hash = digest::digest(&digest::SHA256, client.as_bytes());
        let mut prefix = [0_u8; 8];
        prefix.copy_from_slice(&hash.as_ref()[..8]);
        Self::Hash(prefix)
    }

    fn fingerprint(self) -> Cow<'static, str> {
        match self {
            Self::Unknown => Cow::Borrowed("unknown"),
            Self::Hash(bytes) => {
                let mut hex = String::with_capacity(16);
                for byte in bytes {
                    use std::fmt::Write as _;
                    let _ = write!(&mut hex, "{byte:02x}");
                }
                Cow::Owned(hex)
            }
        }
    }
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
        let webhook_client = webhook.as_ref().map(|_| {
            reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(5))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_else(|_| client.clone())
        });
        Self(Arc::new(ApiStateInner {
            client,
            webhook_client,
            webhook,
            manifest_url: Box::from(manifest_url),
            manifest: RwLock::new(ManifestCache::default()),
            manifest_refresh: Mutex::new(()),
            background_refresh: AtomicBool::new(false),
            feedback_clients: StdMutex::new(FeedbackRateLimiter::default()),
        }))
    }

    /// Warm the updater manifest cache in the background on server startup so
    /// the first client request after a pod boot does not wait on GitHub.
    pub fn spawn_manifest_warmup(&self) {
        let state = Arc::clone(&self.0);
        tokio::spawn(async move {
            let _ = refresh_manifest(&state).await;
        });
    }
}

enum CacheLookup {
    Hit {
        payload: ManifestPayload,
        age: u64,
        stale: bool,
        trigger_refresh: bool,
    },
    BackedOffEmpty,
    Miss,
}

struct BackgroundRefreshGuard(Arc<ApiStateInner>);

impl Drop for BackgroundRefreshGuard {
    fn drop(&mut self) {
        self.0.background_refresh.store(false, Ordering::Release);
    }
}

pub async fn preview(State(state): State<ApiState>, headers: HeaderMap) -> Response {
    let if_none_match = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok());
    let want_gzip = accepts_gzip(
        headers
            .get(header::ACCEPT_ENCODING)
            .and_then(|v| v.to_str().ok()),
    );

    match lookup_manifest(&state.0, false, true) {
        CacheLookup::Hit {
            payload,
            age,
            stale,
            trigger_refresh,
        } => {
            if trigger_refresh
                && state
                    .0
                    .background_refresh
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
            {
                let bg_state = Arc::clone(&state.0);
                tokio::spawn(async move {
                    let _guard = BackgroundRefreshGuard(Arc::clone(&bg_state));
                    let _ = refresh_manifest(&bg_state).await;
                });
            }
            return manifest_response(payload, age, stale, if_none_match, want_gzip);
        }
        CacheLookup::BackedOffEmpty => {
            return api_static_json(
                StatusCode::BAD_GATEWAY,
                br#"{"error":"updater manifest is unavailable"}"#,
                None,
            );
        }
        CacheLookup::Miss => {}
    }

    if let Some((payload, age, stale)) = refresh_manifest(&state.0).await {
        return manifest_response(payload, age, stale, if_none_match, want_gzip);
    }

    match lookup_manifest(&state.0, true, false) {
        CacheLookup::Hit {
            payload,
            age,
            stale,
            ..
        } => manifest_response(payload, age, stale, if_none_match, want_gzip),
        CacheLookup::BackedOffEmpty | CacheLookup::Miss => api_static_json(
            StatusCode::BAD_GATEWAY,
            br#"{"error":"updater manifest is unavailable"}"#,
            None,
        ),
    }
}

async fn refresh_manifest(state: &ApiStateInner) -> Option<(ManifestPayload, u64, bool)> {
    // Single-flight refresh so concurrent requests after cache expiry don't
    // stampede GitHub; waiters re-check the freshly populated cache.
    let _refresh_guard = state.manifest_refresh.lock().await;
    if let CacheLookup::Hit {
        payload,
        age,
        stale,
        trigger_refresh: false,
    } = lookup_manifest(state, false, false)
    {
        return Some((payload, age, stale));
    }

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

    match request.send().await {
        Ok(response) if response.status() == StatusCode::NOT_MODIFIED => {
            let now = Instant::now();
            let refreshed_etag = response.headers().get(header::ETAG).cloned();
            if let Ok(mut cache) = state.manifest.write()
                && let Some(current) = cache.current.as_mut()
            {
                current.fetched = now;
                current.expires = now + MANIFEST_TTL;
                if let Some(etag) = refreshed_etag {
                    current.upstream_etag = Some(etag);
                }
                let result = (current.payload.clone(), 0, false);
                cache.retry_after = None;
                return Some(result);
            }
        }
        Ok(mut response) if response.status().is_success() => {
            const MAX_MANIFEST_BYTES: usize = 256 * 1024;
            let response_upstream_etag = response.headers().get(header::ETAG).cloned();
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
                if stream_ok && is_valid_manifest(&bytes) {
                    let payload = build_manifest_payload(bytes);
                    let now = Instant::now();
                    if let Ok(mut cache) = state.manifest.write() {
                        cache.current = Some(CachedManifest {
                            payload: payload.clone(),
                            upstream_etag: response_upstream_etag,
                            fetched: now,
                            expires: now + MANIFEST_TTL,
                        });
                        cache.retry_after = None;
                    }
                    return Some((payload, 0, false));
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
    None
}

fn build_manifest_payload(bytes: Vec<u8>) -> ManifestPayload {
    let (etag, etag_gzip) = compute_etags(&bytes);
    let gzip_bytes = compress_gzip(&bytes).filter(|gz| gz.len() < bytes.len());
    let etag_gzip = gzip_bytes.as_ref().map(|_| etag_gzip);
    ManifestPayload {
        bytes: Bytes::from(bytes),
        gzip_bytes,
        etag,
        etag_gzip,
    }
}

fn compress_gzip(bytes: &[u8]) -> Option<Bytes> {
    let mut encoder = GzEncoder::new(Vec::with_capacity(bytes.len() / 2), Compression::default());
    encoder.write_all(bytes).ok()?;
    encoder.finish().ok().map(Bytes::from)
}

fn lookup_manifest(state: &ApiStateInner, allow_stale: bool, allow_swr: bool) -> CacheLookup {
    let Ok(cache) = state.manifest.read() else {
        return CacheLookup::Miss;
    };
    let now = Instant::now();
    if let Some(value) = cache.current.as_ref() {
        let backed_off = cache.retry_after.is_some_and(|until| now < until);
        let expired = now >= value.expires;
        if !expired || allow_stale || backed_off {
            let age = now.saturating_duration_since(value.fetched).as_secs();
            return CacheLookup::Hit {
                payload: value.payload.clone(),
                age,
                stale: allow_stale || expired,
                trigger_refresh: false,
            };
        }
        if allow_swr
            && now.saturating_duration_since(value.expires) <= MANIFEST_STALE_WHILE_REVALIDATE
        {
            let age = now.saturating_duration_since(value.fetched).as_secs();
            return CacheLookup::Hit {
                payload: value.payload.clone(),
                age,
                stale: true,
                trigger_refresh: true,
            };
        }
        return CacheLookup::Miss;
    }
    if !allow_stale && cache.retry_after.is_some_and(|until| now < until) {
        return CacheLookup::BackedOffEmpty;
    }
    CacheLookup::Miss
}

fn accepts_gzip(header_value: Option<&str>) -> bool {
    let Some(header_value) = header_value else {
        return false;
    };
    header_value.split(',').any(|entry| {
        let mut parts = entry.split(';');
        let Some(encoding) = parts.next().map(str::trim) else {
            return false;
        };
        if !encoding.eq_ignore_ascii_case("gzip") {
            return false;
        }
        for param in parts {
            let param = param.trim();
            if let Some(q) = param
                .strip_prefix("q=")
                .or_else(|| param.strip_prefix("Q="))
            {
                return q.trim().parse::<f32>().is_ok_and(|weight| weight > 0.0);
            }
        }
        true
    })
}

fn manifest_response(
    payload: ManifestPayload,
    age: u64,
    stale: bool,
    if_none_match: Option<&str>,
    want_gzip: bool,
) -> Response {
    let cache_control = HeaderValue::from_static(if stale {
        "public, max-age=15"
    } else {
        "public, max-age=60"
    });
    let vary = HeaderValue::from_static("Accept-Encoding");
    let (body, etag, is_gzip) = match (want_gzip, payload.gzip_bytes, payload.etag_gzip) {
        (true, Some(gz), Some(gz_etag)) => (gz, gz_etag, true),
        _ => (payload.bytes, payload.etag, false),
    };
    if let Some(candidate) = if_none_match
        && etag_matches(candidate, etag.to_str().unwrap_or_default())
    {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        let headers = response.headers_mut();
        headers.insert(header::ETAG, etag);
        headers.insert(header::CACHE_CONTROL, cache_control);
        headers.insert(header::AGE, HeaderValue::from(age));
        headers.insert(header::VARY, vary);
        return response;
    }
    let mut response = (StatusCode::OK, body).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, MANIFEST_CONTENT_TYPE);
    headers.insert(header::ETAG, etag);
    headers.insert(header::CACHE_CONTROL, cache_control);
    headers.insert(header::AGE, HeaderValue::from(age));
    headers.insert(header::VARY, vary);
    if is_gzip {
        headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    response
}

fn compute_etags(bytes: &[u8]) -> (HeaderValue, HeaderValue) {
    let hash = digest::digest(&digest::SHA256, bytes);
    let mut plain = String::with_capacity(34);
    plain.push('"');
    for byte in &hash.as_ref()[..16] {
        use std::fmt::Write as _;
        let _ = write!(&mut plain, "{byte:02x}");
    }
    let mut gzip = String::with_capacity(39);
    gzip.push_str(&plain);
    gzip.push_str("-gzip\"");
    plain.push('"');
    (
        HeaderValue::from_str(&plain).expect("ascii hex etag"),
        HeaderValue::from_str(&gzip).expect("ascii hex gzip etag"),
    )
}

fn etag_matches(if_none_match: &str, etag: &str) -> bool {
    let trimmed = if_none_match.trim();
    if trimmed == "*" {
        return true;
    }
    trimmed.split(',').any(|token| {
        let candidate = token.trim();
        let candidate = candidate.strip_prefix("W/").unwrap_or(candidate);
        candidate == etag
    })
}

/// Zero-allocation schema validation for the updater manifest: requires a
/// top-level JSON object with a non-empty `version` string and a `platforms`
/// object, skipping all remaining keys/values without building a `Value` DOM.
fn is_valid_manifest(bytes: &[u8]) -> bool {
    struct ManifestValidity(bool);

    struct NonEmptyString(bool);
    impl<'de> Deserialize<'de> for NonEmptyString {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct StringVisitor;
            impl<'de> Visitor<'de> for StringVisitor {
                type Value = NonEmptyString;
                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str("any JSON value")
                }
                fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                    Ok(NonEmptyString(!v.trim().is_empty()))
                }
                fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                    Ok(NonEmptyString(false))
                }
                fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                    Ok(NonEmptyString(false))
                }
                fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                    Ok(NonEmptyString(false))
                }
                fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                    Ok(NonEmptyString(false))
                }
                fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                    Ok(NonEmptyString(false))
                }
                fn visit_seq<A: de::SeqAccess<'de>>(
                    self,
                    mut seq: A,
                ) -> Result<Self::Value, A::Error> {
                    while seq.next_element::<IgnoredAny>()?.is_some() {}
                    Ok(NonEmptyString(false))
                }
                fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                    while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                    Ok(NonEmptyString(false))
                }
            }
            deserializer.deserialize_any(StringVisitor)
        }
    }

    struct IsObject(bool);
    impl<'de> Deserialize<'de> for IsObject {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct ObjectVisitor;
            impl<'de> Visitor<'de> for ObjectVisitor {
                type Value = IsObject;
                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str("any JSON value")
                }
                fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                    while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                    Ok(IsObject(true))
                }
                fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                    Ok(IsObject(false))
                }
                fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                    Ok(IsObject(false))
                }
                fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                    Ok(IsObject(false))
                }
                fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                    Ok(IsObject(false))
                }
                fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                    Ok(IsObject(false))
                }
                fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                    Ok(IsObject(false))
                }
                fn visit_seq<A: de::SeqAccess<'de>>(
                    self,
                    mut seq: A,
                ) -> Result<Self::Value, A::Error> {
                    while seq.next_element::<IgnoredAny>()?.is_some() {}
                    Ok(IsObject(false))
                }
            }
            deserializer.deserialize_any(ObjectVisitor)
        }
    }

    enum ManifestKey {
        Version,
        Platforms,
        Other,
    }
    impl<'de> Deserialize<'de> for ManifestKey {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct KeyVisitor;
            impl Visitor<'_> for KeyVisitor {
                type Value = ManifestKey;
                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str("manifest key")
                }
                fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                    Ok(match v {
                        "version" => ManifestKey::Version,
                        "platforms" => ManifestKey::Platforms,
                        _ => ManifestKey::Other,
                    })
                }
            }
            deserializer.deserialize_str(KeyVisitor)
        }
    }

    impl<'de> Deserialize<'de> for ManifestValidity {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct RootVisitor;
            impl<'de> Visitor<'de> for RootVisitor {
                type Value = ManifestValidity;
                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str("manifest object")
                }
                fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                    let mut version_ok = false;
                    let mut platforms_ok = false;
                    while let Some(key) = map.next_key::<ManifestKey>()? {
                        match key {
                            ManifestKey::Version => {
                                version_ok = map.next_value::<NonEmptyString>()?.0;
                            }
                            ManifestKey::Platforms => {
                                platforms_ok = map.next_value::<IsObject>()?.0;
                            }
                            ManifestKey::Other => {
                                let _ = map.next_value::<IgnoredAny>()?;
                            }
                        }
                    }
                    Ok(ManifestValidity(version_ok && platforms_ok))
                }
            }
            deserializer.deserialize_map(RootVisitor)
        }
    }

    serde_json::from_slice::<ManifestValidity>(bytes).is_ok_and(|v| v.0)
}

pub async fn feedback(State(state): State<ApiState>, headers: HeaderMap, body: Bytes) -> Response {
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    if origin.is_some_and(|v| !allowed_origin(v)) {
        return api_static_json(
            StatusCode::FORBIDDEN,
            br#"{"error":"origin not allowed"}"#,
            origin,
        );
    }
    if body.len() > MAX_BODY_BYTES {
        return api_static_json(
            StatusCode::PAYLOAD_TOO_LARGE,
            br#"{"error":"request body is too large"}"#,
            origin,
        );
    }
    let feedback = match parse_feedback_bytes(&body) {
        Ok(v) => v,
        Err(FeedbackParseError::InvalidJson) => {
            return api_static_json(
                StatusCode::BAD_REQUEST,
                br#"{"error":"request body must be valid JSON"}"#,
                origin,
            );
        }
        Err(FeedbackParseError::Validation(error)) => {
            return api_error_json(StatusCode::BAD_REQUEST, &error, origin);
        }
    };
    let (Some(webhook), Some(webhook_client)) = (&state.0.webhook, &state.0.webhook_client) else {
        return api_static_json(
            StatusCode::SERVICE_UNAVAILABLE,
            br#"{"error":"feedback service is not configured"}"#,
            origin,
        );
    };
    let client = ClientKey::from_headers(&headers);
    let now = Instant::now();
    {
        let mut limits = state
            .0
            .feedback_clients
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Err(retry_after) = limits.check_and_record(client, now) {
            let mut response = api_static_json(
                StatusCode::TOO_MANY_REQUESTS,
                br#"{"error":"please wait a minute before sending more feedback"}"#,
                origin,
            );
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(retry_after));
            return response;
        }
    }
    let client_tag = client.fingerprint();
    let payload = build_discord_payload(&feedback, &client_tag);
    let result = webhook_client
        .post(webhook)
        .timeout(Duration::from_secs(10))
        .json(&payload)
        .send()
        .await;
    match result {
        Ok(response) if response.status().is_success() => {
            api_static_json(StatusCode::CREATED, br#"{"ok":true}"#, origin)
        }
        Ok(response) => {
            let status = response.status();
            tracing::warn!(%status, "discord feedback webhook returned non-success");
            // Keep the client rate-limited when Discord itself throttles us so
            // callers cannot immediately amplify 429s against the webhook.
            if status != StatusCode::TOO_MANY_REQUESTS {
                state
                    .0
                    .feedback_clients
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&client);
            }
            api_static_json(
                StatusCode::BAD_GATEWAY,
                br#"{"error":"failed to deliver feedback"}"#,
                origin,
            )
        }
        Err(err) => {
            tracing::warn!(error = %err, "discord feedback webhook request failed");
            state
                .0
                .feedback_clients
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&client);
            api_static_json(
                StatusCode::BAD_GATEWAY,
                br#"{"error":"failed to deliver feedback"}"#,
                origin,
            )
        }
    }
}

pub async fn feedback_options(headers: HeaderMap) -> Response {
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    if origin.is_some_and(|v| !allowed_origin(v)) {
        return api_static_json(
            StatusCode::FORBIDDEN,
            br#"{"error":"origin not allowed"}"#,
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
    response.headers_mut().insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("86400"),
    );
    response
}

struct Feedback {
    message: String,
    contact: Option<String>,
    category: &'static str,
    source: &'static str,
    app: Option<String>,
    os: Option<String>,
    os_version: Option<String>,
    arch: Option<String>,
}

enum FeedbackParseError {
    InvalidJson,
    Validation(Cow<'static, str>),
}

enum RawFieldValue {
    Null,
    String(String),
    NonString,
}

impl<'de> Deserialize<'de> for RawFieldValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct FieldVisitor;
        impl<'de> Visitor<'de> for FieldVisitor {
            type Value = RawFieldValue;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(RawFieldValue::Null)
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                let trimmed = v.trim();
                if trimmed.is_empty() {
                    Ok(RawFieldValue::Null)
                } else {
                    Ok(RawFieldValue::String(trimmed.to_owned()))
                }
            }
            fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
                let trimmed = v.trim();
                if trimmed.is_empty() {
                    Ok(RawFieldValue::Null)
                } else if trimmed.len() == v.len() {
                    Ok(RawFieldValue::String(v))
                } else {
                    Ok(RawFieldValue::String(trimmed.to_owned()))
                }
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(RawFieldValue::NonString)
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(RawFieldValue::NonString)
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(RawFieldValue::NonString)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(RawFieldValue::NonString)
            }
            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(RawFieldValue::NonString)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(RawFieldValue::NonString)
            }
        }
        deserializer.deserialize_any(FieldVisitor)
    }
}

#[derive(Default)]
struct RawFeedbackObject {
    message: Option<RawFieldValue>,
    contact: Option<RawFieldValue>,
    category: Option<RawFieldValue>,
    source: Option<RawFieldValue>,
    app_version: Option<RawFieldValue>,
    os: Option<RawFieldValue>,
    os_version: Option<RawFieldValue>,
    arch: Option<RawFieldValue>,
}

enum RawRoot {
    Object(RawFeedbackObject),
    NotObject,
}

impl<'de> Deserialize<'de> for RawRoot {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        enum FeedbackKey {
            Message,
            Contact,
            Category,
            Source,
            AppVersion,
            Os,
            OsVersion,
            Arch,
            Other,
        }
        impl<'de> Deserialize<'de> for FeedbackKey {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct KeyVisitor;
                impl Visitor<'_> for KeyVisitor {
                    type Value = FeedbackKey;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        f.write_str("feedback field key")
                    }
                    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                        Ok(match v {
                            "message" => FeedbackKey::Message,
                            "contact" => FeedbackKey::Contact,
                            "category" => FeedbackKey::Category,
                            "source" => FeedbackKey::Source,
                            "app_version" => FeedbackKey::AppVersion,
                            "os" => FeedbackKey::Os,
                            "os_version" => FeedbackKey::OsVersion,
                            "arch" => FeedbackKey::Arch,
                            _ => FeedbackKey::Other,
                        })
                    }
                }
                deserializer.deserialize_str(KeyVisitor)
            }
        }

        struct RootVisitor;
        impl<'de> Visitor<'de> for RootVisitor {
            type Value = RawRoot;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut obj = RawFeedbackObject::default();
                while let Some(key) = map.next_key::<FeedbackKey>()? {
                    match key {
                        FeedbackKey::Message => obj.message = Some(map.next_value()?),
                        FeedbackKey::Contact => obj.contact = Some(map.next_value()?),
                        FeedbackKey::Category => obj.category = Some(map.next_value()?),
                        FeedbackKey::Source => obj.source = Some(map.next_value()?),
                        FeedbackKey::AppVersion => obj.app_version = Some(map.next_value()?),
                        FeedbackKey::Os => obj.os = Some(map.next_value()?),
                        FeedbackKey::OsVersion => obj.os_version = Some(map.next_value()?),
                        FeedbackKey::Arch => obj.arch = Some(map.next_value()?),
                        FeedbackKey::Other => {
                            let _ = map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(RawRoot::Object(obj))
            }
            fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(RawRoot::NotObject)
            }
            fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(RawRoot::NotObject)
            }
            fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(RawRoot::NotObject)
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(RawRoot::NotObject)
            }
            fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(RawRoot::NotObject)
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(RawRoot::NotObject)
            }
            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(RawRoot::NotObject)
            }
        }
        deserializer.deserialize_any(RootVisitor)
    }
}

fn parse_feedback_bytes(bytes: &[u8]) -> Result<Feedback, FeedbackParseError> {
    let raw =
        serde_json::from_slice::<RawRoot>(bytes).map_err(|_| FeedbackParseError::InvalidJson)?;
    let RawRoot::Object(obj) = raw else {
        return Err(FeedbackParseError::Validation(Cow::Borrowed(
            "request body must be a JSON object",
        )));
    };
    let message = validate_field(obj.message, "message", 8000, true)?.expect("required");
    let category = match validate_field(obj.category, "category", 128, false)? {
        None => "bug",
        Some(v) if v.eq_ignore_ascii_case("bug") => "bug",
        Some(v) if v.eq_ignore_ascii_case("idea") => "idea",
        Some(v) if v.eq_ignore_ascii_case("other") => "other",
        Some(v) if v.eq_ignore_ascii_case("crash") => "crash",
        Some(_) => {
            return Err(FeedbackParseError::Validation(Cow::Borrowed(
                "category must be one of: bug, idea, other, crash",
            )));
        }
    };
    let source = match validate_field(obj.source, "source", 128, false)? {
        None => "desktop",
        Some(v) if v.eq_ignore_ascii_case("desktop") => "desktop",
        Some(v) if v.eq_ignore_ascii_case("web") => "web",
        Some(_) => {
            return Err(FeedbackParseError::Validation(Cow::Borrowed(
                "source must be one of: desktop, web",
            )));
        }
    };
    Ok(Feedback {
        message,
        contact: validate_field(obj.contact, "contact", 200, false)?,
        category,
        source,
        app: validate_field(obj.app_version, "app_version", 128, false)?,
        os: validate_field(obj.os, "os", 128, false)?,
        os_version: validate_field(obj.os_version, "os_version", 128, false)?,
        arch: validate_field(obj.arch, "arch", 128, false)?,
    })
}

fn validate_field(
    value: Option<RawFieldValue>,
    name: &str,
    max: usize,
    required: bool,
) -> Result<Option<String>, FeedbackParseError> {
    match value {
        None | Some(RawFieldValue::Null) => {
            if required {
                Err(FeedbackParseError::Validation(Cow::Owned(format!(
                    "{name} is required"
                ))))
            } else {
                Ok(None)
            }
        }
        Some(RawFieldValue::NonString) => Err(FeedbackParseError::Validation(Cow::Owned(format!(
            "{name} must be a string"
        )))),
        Some(RawFieldValue::String(text)) => {
            if text.len() > max && text.chars().count() > max {
                return Err(FeedbackParseError::Validation(Cow::Owned(format!(
                    "{name} must be at most {max} characters"
                ))));
            }
            Ok(Some(text))
        }
    }
}

#[derive(Serialize)]
struct DiscordPayload<'a> {
    allowed_mentions: AllowedMentions,
    embeds: [DiscordEmbed<'a>; 1],
}

#[derive(Serialize)]
struct AllowedMentions {
    parse: [&'static str; 0],
}

#[derive(Serialize)]
struct DiscordEmbed<'a> {
    title: &'static str,
    description: Cow<'a, str>,
    color: u32,
    fields: Vec<DiscordField<'a>>,
}

#[derive(Serialize)]
struct DiscordField<'a> {
    name: &'static str,
    value: Cow<'a, str>,
    inline: bool,
}

fn build_discord_payload<'a>(f: &'a Feedback, client: &'a str) -> DiscordPayload<'a> {
    let (title, color) = match f.category {
        "idea" => ("Idea", 0x58a6ff),
        "other" => ("Other feedback", 0x8b949e),
        "crash" => ("Crash report", 0xd29922),
        _ => ("Bug report", 0xef4650),
    };
    let mut fields = Vec::with_capacity(6);
    fields.push(DiscordField {
        name: "Category",
        value: Cow::Borrowed(f.category),
        inline: true,
    });
    fields.push(DiscordField {
        name: "Source",
        value: Cow::Borrowed(f.source),
        inline: true,
    });
    if let Some(v) = &f.app {
        fields.push(DiscordField {
            name: "App",
            value: Cow::Borrowed(v),
            inline: true,
        });
    }
    let system_parts = [f.os.as_deref(), f.os_version.as_deref(), f.arch.as_deref()];
    let mut system = String::new();
    for part in system_parts.into_iter().flatten() {
        if !system.is_empty() {
            system.push_str(" · ");
        }
        system.push_str(part);
    }
    if !system.is_empty() {
        fields.push(DiscordField {
            name: "System",
            value: Cow::Owned(system),
            inline: true,
        });
    }
    if let Some(v) = &f.contact {
        fields.push(DiscordField {
            name: "Contact",
            value: Cow::Borrowed(v),
            inline: true,
        });
    }
    fields.push(DiscordField {
        name: "Client",
        value: truncate(client, 64),
        inline: true,
    });
    DiscordPayload {
        allowed_mentions: AllowedMentions { parse: [] },
        embeds: [DiscordEmbed {
            title,
            description: description(f),
            color,
            fields,
        }],
    }
}

fn description<'a>(f: &'a Feedback) -> Cow<'a, str> {
    if f.category != "crash" {
        return truncate(&f.message, 4000);
    }
    let Some((intro, detail)) = f.message.split_once("\n\n") else {
        return truncate(&f.message, 4000);
    };
    // The wrapper `"\n\n```\n...\n```"` adds 10 characters around `detail`.
    let intro = truncate(intro.trim(), 3990);
    let budget = 4000usize.saturating_sub(intro.chars().count() + 10);
    if budget == 0 {
        return intro;
    }
    let detail_trimmed = detail.trim();
    let detail_sanitized: Cow<'_, str> = if detail_trimmed.contains("```") {
        Cow::Owned(detail_trimmed.replace("```", "'''"))
    } else {
        Cow::Borrowed(detail_trimmed)
    };
    Cow::Owned(format!(
        "{intro}\n\n```\n{}\n```",
        truncate(&detail_sanitized, budget)
    ))
}

fn truncate<'a>(v: &'a str, max: usize) -> Cow<'a, str> {
    if v.len() <= max {
        return Cow::Borrowed(v);
    }
    let keep = max.saturating_sub(1);
    let mut chars = v.char_indices();
    if let Some((cut, _)) = chars.nth(keep) {
        if chars.next().is_none() {
            // Exactly `max` Unicode scalar values.
            return Cow::Borrowed(v);
        }
        let mut out = String::with_capacity(cut + '…'.len_utf8());
        out.push_str(&v[..cut]);
        out.push('…');
        Cow::Owned(out)
    } else {
        Cow::Borrowed(v)
    }
}

fn allowed_origin(v: &str) -> bool {
    matches!(
        v,
        "https://captur.es" | "http://localhost:5174" | "http://127.0.0.1:5174"
    )
}

fn api_static_json(status: StatusCode, body: &'static [u8], origin: Option<&str>) -> Response {
    let mut r = (status, Bytes::from_static(body)).into_response();
    let headers = r.headers_mut();
    headers.insert(header::CONTENT_TYPE, JSON_CONTENT_TYPE);
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    add_cors(headers, origin);
    r
}

fn api_error_json(status: StatusCode, error: &str, origin: Option<&str>) -> Response {
    #[derive(Serialize)]
    struct ErrorBody<'a> {
        error: &'a str,
    }
    let mut r = (status, Json(ErrorBody { error })).into_response();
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
    use std::time::{Duration, Instant};

    use axum::http::{StatusCode, header};

    use super::{
        ClientKey, FEEDBACK_COOLDOWN, Feedback, FeedbackRateLimiter, accepts_gzip,
        build_manifest_payload, description, etag_matches, is_valid_manifest, manifest_response,
        truncate,
    };

    #[test]
    fn crash_description_stays_within_discord_4000_char_limit() {
        for intro_len in [3985, 3989, 3990, 3991, 4050] {
            let feedback = Feedback {
                category: "crash",
                message: format!("{}\n\n{}", "a".repeat(intro_len), "b".repeat(500)),
                contact: None,
                source: "desktop",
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

    #[test]
    fn manifest_validator_checks_version_and_platforms_without_dom() {
        assert!(is_valid_manifest(
            br#"{"version":"2026.12.1601","notes":"hi","platforms":{"darwin-aarch64":{"url":"https://x"}}}"#
        ));
        assert!(!is_valid_manifest(br#"{"version":"   ","platforms":{}}"#));
        assert!(!is_valid_manifest(
            br#"{"version":"2026.12.1601","platforms":[]}"#
        ));
        assert!(!is_valid_manifest(br#"{"version":123,"platforms":{}}"#));
        assert!(!is_valid_manifest(br#"[]"#));
        assert!(!is_valid_manifest(br#"not json"#));
    }

    #[test]
    fn etag_matching_handles_exact_weak_lists_and_wildcard() {
        assert!(etag_matches("\"abc\"", "\"abc\""));
        assert!(etag_matches("W/\"abc\"", "\"abc\""));
        assert!(etag_matches("\"other\", W/\"abc\"", "\"abc\""));
        assert!(etag_matches("*", "\"abc\""));
        assert!(!etag_matches("\"other\"", "\"abc\""));
    }

    #[test]
    fn truncate_handles_exact_ascii_and_unicode_boundaries() {
        assert_eq!(truncate("hello", 5), "hello");
        assert_eq!(truncate("hello!", 5), "hell…");
        assert_eq!(truncate("ééééé", 5), "ééééé");
        assert_eq!(truncate("éééééé", 5), "éééé…");
    }

    #[test]
    fn accepts_gzip_respects_qvalues_and_case() {
        assert!(accepts_gzip(Some("gzip, deflate, br")));
        assert!(accepts_gzip(Some("br, GZIP;q=0.8")));
        assert!(!accepts_gzip(Some("gzip;q=0")));
        assert!(!accepts_gzip(Some("gzip;q=0.000")));
        assert!(!accepts_gzip(Some("br, deflate")));
        assert!(!accepts_gzip(None));
    }

    #[test]
    fn manifest_response_serves_precompressed_gzip_with_distinct_etag() {
        let raw = format!(
            r#"{{"version":"2026.12.1801","notes":"{}","platforms":{{}}}}"#,
            "release notes ".repeat(200)
        )
        .into_bytes();
        let payload = build_manifest_payload(raw.clone());
        assert!(
            payload
                .gzip_bytes
                .as_ref()
                .is_some_and(|gz| gz.len() < raw.len())
        );

        let plain = manifest_response(payload.clone(), 0, false, None, false);
        assert_eq!(plain.status(), StatusCode::OK);
        assert!(plain.headers().get(header::CONTENT_ENCODING).is_none());
        assert_eq!(plain.headers()[header::VARY], "Accept-Encoding");
        let plain_etag = plain.headers()[header::ETAG].to_str().unwrap().to_owned();

        let gzip = manifest_response(payload.clone(), 0, false, None, true);
        assert_eq!(gzip.status(), StatusCode::OK);
        assert_eq!(gzip.headers()[header::CONTENT_ENCODING], "gzip");
        assert_eq!(gzip.headers()[header::VARY], "Accept-Encoding");
        let gzip_etag = gzip.headers()[header::ETAG].to_str().unwrap().to_owned();
        assert_ne!(plain_etag, gzip_etag);

        let not_mod = manifest_response(payload, 5, false, Some(&gzip_etag), true);
        assert_eq!(not_mod.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(not_mod.headers()[header::ETAG], gzip_etag.as_str());
        assert_eq!(not_mod.headers()[header::VARY], "Accept-Encoding");
    }

    #[test]
    fn feedback_rate_limiter_enforces_cooldown_and_prunes_expired_fifo() {
        let mut limiter = FeedbackRateLimiter::default();
        let t0 = Instant::now();
        let a = ClientKey::Hash([1; 8]);
        let b = ClientKey::Hash([2; 8]);
        assert!(limiter.check_and_record(a, t0).is_ok());
        assert!(
            limiter
                .check_and_record(a, t0 + Duration::from_secs(5))
                .is_err()
        );
        assert!(
            limiter
                .check_and_record(b, t0 + Duration::from_secs(10))
                .is_ok()
        );
        // After cooldown elapses, `a` is pruned and accepted again.
        assert!(limiter.check_and_record(a, t0 + FEEDBACK_COOLDOWN).is_ok());
        limiter.remove(&b);
        assert!(limiter.check_and_record(b, t0 + FEEDBACK_COOLDOWN).is_ok());
    }
}
