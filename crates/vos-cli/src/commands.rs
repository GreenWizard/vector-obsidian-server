//! Admin CLI commands.

use clap::{Args, Parser, Subcommand};
use vos_core::{Config, Result};
use vos_core::models::Scope;
use sqlx::SqlitePool;
use ulid::Ulid;
use chrono::Utc;
use argon2::{Config as ArgonConfig, ThreadMode, Variant, Version};
use rand::Rng;

/// CLI arguments.
#[derive(Parser)]
#[command(name = "vector-obsidian-server")]
#[command(about = "Obsidian + sqlite-vec Knowledge Base for Pi Agent", long_about = None)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

/// Top-level commands.
#[derive(Subcommand)]
pub enum Commands {
    /// Admin subcommands
    Admin {
        #[command(subcommand)]
        command: AdminCommands,
    },
    /// Run database migrations
    Migrate,
    /// Show version
    Version,
}

/// Admin subcommands.
#[derive(Subcommand)]
pub enum AdminCommands {
    /// Project management
    Project {
        #[command(subcommand)]
        command: ProjectCommands,
    },
    /// Token management
    Token {
        #[command(subcommand)]
        command: TokenCommands,
    },
    /// Database management
    Db {
        #[command(subcommand)]
        command: DbCommands,
    },
}

/// Project commands.
#[derive(Subcommand)]
pub enum ProjectCommands {
    /// Create a new project
    Create {
        /// Project name
        #[arg(short, long)]
        name: String,
        /// Vault path
        #[arg(short, long)]
        path: String,
        /// Description
        #[arg(short, long)]
        description: Option<String>,
    },
    /// List all projects
    List,
}

/// Token commands.
#[derive(Subcommand)]
pub enum TokenCommands {
    /// Create a new token (returns plaintext token once)
    Create {
        /// Token name
        #[arg(short, long)]
        name: String,
        /// Scopes (comma-separated: read,write,admin)
        #[arg(short, long, value_delimiter = ',')]
        scopes: Vec<Scope>,
        /// TTL in days
        #[arg(short, long, default_value = "90")]
        ttl: u64,
        /// Project IDs to restrict access (comma-separated)
        #[arg(long, value_delimiter = ',')]
        project_ids: Option<Vec<String>>,
    },
    /// Revoke a token
    Revoke {
        /// Token ID
        #[arg(short, long)]
        id: String,
    },
    /// List all tokens
    List,
}

/// Database commands.
#[derive(Subcommand)]
pub enum DbCommands {
    /// Vacuum database
    Vacuum,
    /// Show database stats
    Stats,
}

/// Run the CLI.
pub async fn run(cli: Cli, config: Config) -> Result<()> {
    match cli.command {
        Commands::Admin { command } => run_admin(command, config).await,
        Commands::Migrate => run_migrate(config).await,
        Commands::Version => {
            println!("vector-obsidian-server {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
    }
}

/// Run admin commands.
pub async fn run_admin(command: AdminCommands, config: Config) -> Result<()> {
    let pool = SqlitePool::connect(&format!("sqlite://{}", config.database.path.display())).await?;

    match command {
        AdminCommands::Project { command } => run_project(command, pool).await,
        AdminCommands::Token { command } => run_token(command, pool, config).await,
        AdminCommands::Db { command } => run_db(command, pool).await,
    }
}

/// Run project commands.
async fn run_project(command: ProjectCommands, pool: SqlitePool) -> Result<()> {
    match command {
        ProjectCommands::Create { name, path, description } => {
            let project = vos_core::models::Project {
                id: Ulid::generate().to_string(),
                name,
                description,
                vault_path: path,
                created_at: Utc::now(),
                updated_at: Utc::now(),
            };

            sqlx::query(
                r#"INSERT INTO projects (id, name, description, vault_path, created_at, updated_at)
                   VALUES (?, ?, ?, ?, ?, ?)"#
            )
            .bind(&project.id)
            .bind(&project.name)
            .bind(&project.description)
            .bind(&project.vault_path)
            .bind(project.created_at)
            .bind(project.updated_at)
            .execute(&pool)
            .await?;

            println!("Created project: {} ({})", project.name, project.id);
            Ok(())
        }
        ProjectCommands::List => {
            let projects = sqlx::query_as::<_, vos_core::models::Project>(
                "SELECT * FROM projects ORDER BY created_at DESC"
            )
            .fetch_all(&pool)
            .await?;

            if projects.is_empty() {
                println!("No projects found");
            } else {
                for p in projects {
                    println!("{} - {} ({})", p.id, p.name, p.vault_path);
                }
            }
            Ok(())
        }
    }
}

/// Run token commands.
async fn run_token(command: TokenCommands, pool: SqlitePool, config: Config) -> Result<()> {
    match command {
        TokenCommands::Create { name, scopes, ttl, project_ids } => {
            let (plaintext, hash) = generate_token("vos");
            let token_id = Ulid::generate().to_string();
            let prefix = plaintext.split('_').take(2).collect::<Vec<_>>().join("_");

            let expires_at = if ttl > 0 {
                Some(Utc::now() + chrono::Duration::days(ttl as i64))
            } else {
                None
            };

            sqlx::query(
                r#"INSERT INTO api_tokens (id, token_hash, token_prefix, name, scopes, project_ids, expires_at, created_at, last_used_at)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)"#
            )
            .bind(&token_id)
            .bind(&hash)
            .bind(&prefix)
            .bind(&name)
            .bind(serde_json::to_string(&scopes)?)
            .bind(project_ids.map(|ids| serde_json::to_string(&ids)).transpose()?)
            .bind(expires_at)
            .bind(Utc::now())
            .bind(None::<chrono::DateTime<Utc>>)
            .execute(&pool)
            .await?;

            println!("Token created:");
            println!("  ID: {}", token_id);
            println!("  Name: {}", name);
            println!("  Prefix: {}", prefix);
            println!("  Scopes: {}", scopes.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(","));
            println!("  TTL: {} days", ttl);
            if let Some(ids) = project_ids {
                println!("  Project IDs: {}", ids.join(","));
            } else {
                println!("  Project IDs: (global)");
            }
            println!();
            println!("Plaintext token (save this - cannot be recovered):");
            println!("{}", plaintext);
            Ok(())
        }
        TokenCommands::Revoke { id } => {
            let result = sqlx::query("DELETE FROM api_tokens WHERE id = ?")
                .bind(&id)
                .execute(&pool)
                .await?;

            if result.rows_affected() > 0 {
                println!("Token revoked: {}", id);
            } else {
                println!("Token not found: {}", id);
            }
            Ok(())
        }
        TokenCommands::List => {
            let tokens = sqlx::query_as::<_, vos_core::models::ApiToken>(
                "SELECT * FROM api_tokens ORDER BY created_at DESC"
            )
            .fetch_all(&pool)
            .await?;

            if tokens.is_empty() {
                println!("No tokens found");
            } else {
                for t in tokens {
                    let scopes: Vec<Scope> = serde_json::from_str(&t.scopes).unwrap_or_default();
                    let project_ids: Option<Vec<String>> = t.project_ids.and_then(|s| serde_json::from_str(&s).ok());
                    println!("{} - {} - {} - scopes: {} - projects: {}",
                        t.id,
                        t.token_prefix,
                        t.name.as_deref().unwrap_or("-"),
                        scopes.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(","),
                        project_ids.map(|ids| ids.join(",")).unwrap_or_else(|| "(global)".to_string())
                    );
                }
            }
            Ok(())
        }
    }
}

/// Run database commands.
async fn run_db(command: DbCommands, pool: SqlitePool) -> Result<()> {
    match command {
        DbCommands::Vacuum => {
            sqlx::query("VACUUM").execute(&pool).await?;
            println!("Database vacuumed");
            Ok(())
        }
        DbCommands::Stats => {
            let projects = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM projects").fetch_one(&pool).await?;
            let chunks = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM chunks").fetch_one(&pool).await?;
            let tasks = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM tasks").fetch_one(&pool).await?;
            let links = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM chunk_links").fetch_one(&pool).await?;
            let tokens = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM api_tokens").fetch_one(&pool).await?;
            let db_size = sqlx::query_scalar::<_, i64>("PRAGMA page_count * page_size").fetch_one(&pool).await?;

            println!("Database Statistics:");
            println!("  Projects: {}", projects);
            println!("  Chunks: {}", chunks);
            println!("  Tasks: {}", tasks);
            println!("  Links: {}", links);
            println!("  Tokens: {}", tokens);
            println!("  Size: {} bytes ({:.2} MB)", db_size, db_size as f64 / 1024.0 / 1024.0);
            Ok(())
        }
    }
}

/// Run migrations.
async fn run_migrate(config: Config) -> Result<()> {
    let pool = SqlitePool::connect(&format!("sqlite://{}", config.database.path.display())).await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    println!("Migrations completed");
    Ok(())
}

/// Generate a token with argon2id hash.
fn generate_token(prefix: &str) -> (String, String) {
    let random_part: String = rand::thread_rng()
        .sample_iter(&rand::distributions::Alphanumeric)
        .take(32)
        .map(char::from)
        .collect();
    let plaintext = format!("{}_{}", prefix, random_part);

    let config = ArgonConfig {
        variant: Variant::Argon2id,
        version: Version::Version13,
        mem_cost: 65536,
        time_cost: 3,
        lanes: 4,
        thread_mode: ThreadMode::Parallel,
        secret: &[],
        ad: &[],
        hash_length: 32,
    };

    let salt: [u8; 16] = rand::thread_rng().gen();
    let hash = argon2::hash_encoded(plaintext.as_bytes(), &salt, &config)
        .expect("Failed to hash token");

    (plaintext, hash)
}