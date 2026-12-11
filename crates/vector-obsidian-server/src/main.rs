//! vector-obsidian-server binary entrypoint.

use std::sync::Arc;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
use vos_core::{Config, Result};
use vos_api::state::AppState;
use vos_cli::commands::{run, Cli};
use clap::Parser;

#[tokio::main]
async fn main() -> Result<()> {
    // Load configuration
    let config = Config::load()?;

    // Initialize tracing
    init_tracing(&config)?;

    // Parse CLI args
    let cli = Cli::parse();

    match cli.command {
        vos_cli::commands::Commands::Admin { command } => {
            run_admin(command, config).await
        }
        vos_cli::commands::Commands::Migrate => {
            run_migrate(config).await
        }
        vos_cli::commands::Commands::Version => {
            println!("vector-obsidian-server {}", env!("CARGO_PKG_VERSION"));
            Ok(())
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

async fn run_admin(command: vos_cli::commands::AdminCommands, config: Config) -> Result<()> {
    use vos_cli::commands::run_admin;
    run_admin(command, config).await
}

async fn run_migrate(config: Config) -> Result<()> {
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}", config.database.path.display())).await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    println!("Migrations completed");
    Ok(())
}

async fn run_server(config: Config) -> Result<()> {
    // Initialize app state
    let mut state = AppState::new(config.clone()).await?;
    state.init_pipeline()?;
    let state = Arc::new(state);

    // Create router
    let app = vos_api::routes::create_router(state);

    // Start server
    let addr = format!("{}:{}", config.server.host, config.server.port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("Server listening on {}", addr);

    axum::serve(listener, app).await?;
    Ok(())
}