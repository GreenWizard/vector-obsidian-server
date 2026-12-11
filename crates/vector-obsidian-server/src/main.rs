//! vector-obsidian-server binary entrypoint.

use std::sync::Arc;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
use vos_core::{Config, Result};
use vos_api::state::AppState;
use vos_cli::commands;

#[tokio::main]
async fn main() -> Result<()> {
    // Load configuration
    let config = Config::load()?;

    // Initialize tracing
    init_tracing(&config)?;

    // Parse CLI args
    let matches = commands::cli().get_matches();

    match matches.subcommand() {
        Some(("admin", sub_matches)) => {
            commands::run_admin(sub_matches, &config).await
        }
        Some(("migrate", _)) => {
            run_migrations(&config).await
        }
        None => {
            run_server(config).await
        }
        _ => {
            eprintln!("Unknown command");
            std::process::exit(1);
        }
    }
}

fn init_tracing(config: &Config) -> Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(&config.logging.level));

    let fmt_layer = if config.logging.json {
        tracing_subscriber::fmt::layer().json().boxed()
    } else {
        tracing_subscriber::fmt::layer().boxed()
    };

    tracing_subscriber::registry()
        .with(filter)
        .with(fmt_layer)
        .init();

    Ok(())
}

async fn run_migrations(config: &Config) -> Result<()> {
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}", config.database.path.display())).await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    tracing::info!("Migrations completed");
    Ok(())
}

async fn run_server(config: Config) -> Result<()> {
    let state = AppState::new(config.clone()).await?;
    let app = vos_api::routes::create_router(Arc::new(state));

    let addr = format!("{}:{}", config.server.host, config.server.port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("Server listening on {}", addr);

    axum::serve(listener, app).await?;
    Ok(())
}