mod api;
mod config;
mod db;
mod performance;

use std::sync::Arc;

use anyhow::Result;
use tracing::info;

use crate::config::Config;
use crate::performance::Perf;

#[tokio::main]
async fn main() -> Result<()> {
    dotenvy::dotenv().ok();

    let default_filter = "info".to_string();
    let filter = std::env::var("RUST_LOG")
        .or_else(|_| std::env::var("LOG_LEVEL"))
        .unwrap_or(default_filter);
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_new(&filter)
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init()
        .ok();

    let config = Arc::new(Config::from_env().map_err(anyhow::Error::msg)?);

    let _sentry_guard = if config.sentry_dsn.is_empty() {
        None
    } else {
        Some(sentry::init((
            config.sentry_dsn.clone(),
            sentry::ClientOptions {
                environment: Some(config.environment.clone().into()),
                ..Default::default()
            },
        )))
    };

    info!(
        app = %config.app_name,
        environment = %config.environment,
        debug = config.debug,
        "Starting stream_stats application..."
    );
    info!("Waiting for database...");
    let pool = db::connect_with_retry(&config.database_url).await?;
    info!("Applying database schema...");
    db::apply_schema(&pool).await?;

    let perf = Perf::start(
        &config.sentry_dsn,
        &config.environment,
        config.sentry_traces_sample_rate,
    );
    let state = api::AppState {
        pool,
        config: config.clone(),
        perf,
    };
    let app = api::router(state);

    let addr = format!("{}:{}", config.host, config.port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    info!("Application startup complete! Listening on {addr}");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    info!("Shutting down stream_stats application...");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
