//! Command line: server (default), admin subcommands, migrations.

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use sqlx::SqlitePool;
use vos_api::projects::Projects;
use vos_api::tokens::Tokens;
use vos_core::{Config, CreateProjectRequest, CreateTokenRequest, Error, Result, Scope};

#[derive(Parser, Debug)]
#[command(name = "vector-obsidian-server", version)]
#[command(about = "Obsidian + sqlite-vec knowledge base for Pi Agent", long_about = None)]
pub struct Cli {
    /// Config file (default: ./config.toml, then /etc/vector-obsidian-server/config.toml)
    #[arg(short, long, global = true, env = "VOS_CONFIG")]
    pub config: Option<PathBuf>,

    /// Without a subcommand the HTTP server runs.
    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Run the HTTP server (default)
    Serve,
    /// Admin subcommands
    Admin {
        #[command(subcommand)]
        command: AdminCommands,
    },
    /// Apply pending database migrations (or revert the last one)
    Migrate {
        /// Revert the most recently applied migration (drops its tables and data)
        #[arg(long)]
        revert: bool,
    },
}

#[derive(Subcommand, Debug)]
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

#[derive(Subcommand, Debug)]
pub enum ProjectCommands {
    /// Create a project (its folder must be inside vault.root; it is created if missing).
    /// A running server picks it up within seconds.
    Create {
        #[arg(short, long)]
        name: String,
        /// Vault folder (default: {vault.root}/{name})
        #[arg(short, long)]
        path: Option<String>,
        #[arg(short, long)]
        description: Option<String>,
    },
    /// List all projects
    List,
}

#[derive(Subcommand, Debug)]
pub enum TokenCommands {
    /// Create a token (the plaintext token is printed once)
    Create {
        #[arg(short, long)]
        name: String,
        /// Scopes, comma-separated: read, write, admin (write includes search, tasks, files)
        #[arg(short, long, value_delimiter = ',', required = true)]
        scopes: Vec<Scope>,
        /// Time to live: days as `90` or `90d`; `0` = never expires (default: auth.token_ttl_default_days)
        #[arg(short, long, value_parser = parse_ttl_days)]
        ttl: Option<u64>,
        /// Restrict the token to these project ids or names (comma-separated; default: all projects)
        #[arg(long, value_delimiter = ',')]
        project_ids: Option<Vec<String>>,
    },
    /// Revoke a token (takes effect immediately, also on a running server)
    Revoke {
        #[arg(short, long)]
        id: String,
    },
    /// List all tokens
    List,
}

#[derive(Subcommand, Debug)]
pub enum DbCommands {
    /// Vacuum the database
    Vacuum,
    /// Show database statistics
    Stats,
}

/// Parse `90`, `90d` → days.
pub fn parse_ttl_days(s: &str) -> std::result::Result<u64, String> {
    let digits = s.trim().strip_suffix(['d', 'D']).unwrap_or(s.trim());
    digits.parse::<u64>().map_err(|_| format!("invalid TTL '{s}': expected days, e.g. 90 or 90d"))
}

pub async fn run_migrate(config: &Config, revert: bool) -> Result<()> {
    let pool = vos_api::db::connect(&config.database.path).await?;
    if revert {
        match vos_api::db::revert_last(&pool).await? {
            Some(version) => println!("Reverted migration {version}"),
            None => println!("No migration to revert"),
        }
    } else {
        vos_api::db::migrate(&pool).await?;
        println!("Database ready: {}", config.database.path.display());
    }
    Ok(())
}

pub async fn run_admin(command: AdminCommands, config: &Config) -> Result<()> {
    let pool = vos_api::db::connect(&config.database.path).await?;
    vos_api::db::ensure_migrated(&pool).await?;
    match command {
        AdminCommands::Project { command } => run_project(command, pool, config).await,
        AdminCommands::Token { command } => run_token(command, pool, config).await,
        AdminCommands::Db { command } => run_db(command, pool).await,
    }
}

async fn run_project(command: ProjectCommands, pool: SqlitePool, config: &Config) -> Result<()> {
    let projects = Projects::new(pool, config.vault.root.clone());
    match command {
        ProjectCommands::Create { name, path, description } => {
            let project = projects.create(CreateProjectRequest { name, description, vault_path: path }).await?;
            println!("Created project: {} ({})", project.name, project.id);
            println!("  Folder: {}", project.vault_path);
        }
        ProjectCommands::List => {
            let list = projects.list().await?;
            if list.is_empty() {
                println!("No projects found");
            }
            for p in list {
                println!("{}  {}  {}", p.id, p.name, p.vault_path);
            }
        }
    }
    Ok(())
}

async fn run_token(command: TokenCommands, pool: SqlitePool, config: &Config) -> Result<()> {
    let tokens = Tokens::new(pool.clone(), &config.auth)?;
    match command {
        TokenCommands::Create { name, scopes, ttl, project_ids } => {
            let projects = Projects::new(pool, config.vault.root.clone());
            let project_ids = match project_ids {
                Some(keys) => {
                    let mut ids = Vec::new();
                    for key in keys.iter().map(|k| k.trim()).filter(|k| !k.is_empty()) {
                        ids.push(projects.get(key).await?.id);
                    }
                    Some(ids)
                }
                None => None,
            };
            let (token, plaintext) = tokens.create(CreateTokenRequest { name, scopes, ttl_days: ttl, project_ids }).await?;
            println!("Token created:");
            println!("  ID:       {}", token.id);
            println!("  Name:     {}", token.name.as_deref().unwrap_or("-"));
            println!("  Prefix:   {}", token.token_prefix);
            println!("  Scopes:   {}", join(token.scopes.iter().map(Scope::as_str)));
            println!("  Expires:  {}", token.expires_at.map(|e| e.to_rfc3339()).unwrap_or_else(|| "never".into()));
            println!("  Projects: {}", token.project_ids.map(|ids| ids.join(",")).unwrap_or_else(|| "(global)".into()));
            println!();
            println!("Plaintext token (shown once, cannot be recovered):");
            println!("{plaintext}");
        }
        TokenCommands::Revoke { id } => {
            if !tokens.revoke(&id).await? {
                return Err(Error::NotFound(format!("token {id} not found")));
            }
            println!("Token revoked: {id}");
        }
        TokenCommands::List => {
            let list = tokens.list().await?;
            if list.is_empty() {
                println!("No tokens found");
            }
            for t in list {
                println!(
                    "{}  {}  {}  scopes={}  projects={}  expires={}  last_used={}",
                    t.id,
                    t.token_prefix,
                    t.name.as_deref().unwrap_or("-"),
                    join(t.scopes.iter().map(Scope::as_str)),
                    t.project_ids.map(|ids| ids.join(",")).unwrap_or_else(|| "(global)".into()),
                    t.expires_at.map(|e| e.to_rfc3339()).unwrap_or_else(|| "never".into()),
                    t.last_used_at.map(|e| e.to_rfc3339()).unwrap_or_else(|| "never".into()),
                );
            }
        }
    }
    Ok(())
}

async fn run_db(command: DbCommands, pool: SqlitePool) -> Result<()> {
    match command {
        DbCommands::Vacuum => {
            sqlx::query("VACUUM").execute(&pool).await?;
            println!("Database vacuumed");
        }
        DbCommands::Stats => {
            let (projects, sources, chunks, links, embeds, tasks, tokens): (i64, i64, i64, i64, i64, i64, i64) = sqlx::query_as(
                "SELECT (SELECT COUNT(*) FROM projects),
                        (SELECT COUNT(*) FROM (SELECT DISTINCT project_id, source_path FROM chunks)),
                        (SELECT COUNT(*) FROM chunks),
                        (SELECT COUNT(*) FROM chunk_links WHERE embed = 0),
                        (SELECT COUNT(*) FROM chunk_links WHERE embed = 1),
                        (SELECT COUNT(*) FROM tasks),
                        (SELECT COUNT(*) FROM api_tokens)",
            )
            .fetch_one(&pool)
            .await?;
            let size = vos_api::db::size_bytes(&pool).await?;
            println!("Database statistics:");
            println!("  Projects: {projects}");
            println!("  Sources:  {sources}");
            println!("  Chunks:   {chunks}");
            println!("  Links:    {links} (+ {embeds} embeds)");
            println!("  Tasks:    {tasks}");
            println!("  Tokens:   {tokens}");
            println!("  Size:     {size} bytes ({:.2} MiB)", size as f64 / 1024.0 / 1024.0);
        }
    }
    Ok(())
}

fn join<'a>(items: impl Iterator<Item = &'a str>) -> String {
    items.collect::<Vec<_>>().join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ttl() {
        assert_eq!(parse_ttl_days("90d"), Ok(90));
        assert_eq!(parse_ttl_days("30"), Ok(30));
        assert_eq!(parse_ttl_days("0"), Ok(0));
        assert!(parse_ttl_days("3w").is_err());
    }

    #[test]
    fn parses_cli() {
        let cli = Cli::try_parse_from([
            "vos", "admin", "token", "create", "--name", "pi-agent", "--scopes", "read,write", "--ttl", "90d", "--project-ids", "a,b",
        ])
        .unwrap();
        match cli.command {
            Some(Commands::Admin { command: AdminCommands::Token { command: TokenCommands::Create { scopes, ttl, project_ids, .. } } }) => {
                assert_eq!(scopes, vec![Scope::Read, Scope::Write]);
                assert_eq!(ttl, Some(90));
                assert_eq!(project_ids, Some(vec!["a".to_string(), "b".to_string()]));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(Cli::try_parse_from(["vos", "admin", "token", "create", "--name", "x", "--scopes", "root"]).is_err());
        assert!(matches!(Cli::try_parse_from(["vos", "migrate", "--revert"]).unwrap().command, Some(Commands::Migrate { revert: true })));
        assert!(Cli::try_parse_from(["vos"]).unwrap().command.is_none());
    }
}
