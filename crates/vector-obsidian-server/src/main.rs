//! vector-obsidian-server binary entrypoint.

use std::sync::Arc;

use anyhow::Context;
use clap::Parser;
use tracing_subscriber::{EnvFilter, Layer, layer::SubscriberExt, util::SubscriberInitExt};
use vos_api::AppState;
use vos_cli::commands::{Cli, Commands, run_admin, run_migrate};
use vos_core::Config;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let config = Config::load_from(cli.config.as_deref()).context("failed to load configuration")?;
    let command = cli.command.unwrap_or(Commands::Serve);
    let serving = matches!(command, Commands::Serve);
    init_tracing(&config, serving);

    match command {
        Commands::Serve => serve(config).await,
        Commands::Migrate { revert } => Ok(run_migrate(&config, revert).await?),
        Commands::Admin { command } => Ok(run_admin(command, &config).await?),
    }
}

fn init_tracing(config: &Config, serving: bool) {
    // Admin commands print human-readable output; keep their logs to warnings.
    let default_level = if serving { config.logging.level.as_str() } else { "warn" };
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_level));
    let fmt = if config.logging.json && serving {
        tracing_subscriber::fmt::layer().json().with_current_span(true).boxed()
    } else {
        tracing_subscriber::fmt::layer().with_writer(std::io::stderr).boxed()
    };
    tracing_subscriber::registry().with(filter).with(fmt).init();
}

async fn serve(config: Config) -> anyhow::Result<()> {
    let addr = format!("{}:{}", config.server.host, config.server.port);
    let state = Arc::new(AppState::new(config).await.context("failed to initialise server")?);
    state.start_background().await.context("failed to start project watchers")?;

    let app = vos_api::create_router(state);
    let listener = tokio::net::TcpListener::bind(&addr).await.with_context(|| format!("cannot bind {addr}"))?;
    tracing::info!(%addr, version = env!("CARGO_PKG_VERSION"), "server listening");
    axum::serve(listener, app).with_graceful_shutdown(shutdown_signal()).await?;
    tracing::info!("server stopped");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
