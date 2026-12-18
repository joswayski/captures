mod config;
mod public_api;

#[cfg(test)]
mod regression_tests;

use axum::{
    Router,
    body::Bytes,
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use config::Config;

pub(crate) fn ensure_tls_provider() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

#[tokio::main]
async fn main() {
    ensure_tls_provider();
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
    if std::env::args().len() != 1 {
        eprintln!("usage: captures-api");
        std::process::exit(2);
    }
    let config = Config::from_env().unwrap_or_else(|e| {
        eprintln!("configuration error: {e}");
        std::process::exit(2)
    });
    let bind = config.bind;
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .unwrap_or_else(|_| {
            eprintln!("server bind failed");
            std::process::exit(2)
        });
    tracing::info!(%bind, "captures API listening");
    let state = public_api::ApiState::new(config.discord_webhook_url);
    state.spawn_manifest_warmup();
    axum::serve(listener, router_with_state(state))
        .with_graceful_shutdown(shutdown())
        .await
        .unwrap_or_else(|_| eprintln!("server stopped unexpectedly"));
}

#[cfg(test)]
fn router(discord_webhook_url: Option<String>) -> Router {
    router_with_state(public_api::ApiState::new(discord_webhook_url))
}

async fn health() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )],
        Bytes::from_static(br#"{"status":"ok"}"#),
    )
        .into_response()
}

fn router_with_state(state: public_api::ApiState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/api/health", get(health))
        .route("/api/updates/preview", get(public_api::preview))
        .route(
            "/api/feedback",
            post(public_api::feedback)
                .options(public_api::feedback_options)
                .layer(axum::extract::DefaultBodyLimit::max(
                    public_api::MAX_BODY_BYTES * 2,
                )),
        )
        .with_state(state)
}

async fn shutdown() {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("install SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = terminate.recv() => {},
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(test)]
mod tls_tests {
    use super::ensure_tls_provider;

    #[test]
    fn tls_provider_prefers_post_quantum_key_exchange() {
        ensure_tls_provider();
        let provider = rustls::crypto::CryptoProvider::get_default()
            .expect("ensure_tls_provider must install a default rustls provider");
        let first = provider
            .kx_groups
            .first()
            .expect("provider must expose key exchange groups");
        assert_eq!(first.name(), rustls::NamedGroup::X25519MLKEM768);
    }
}
