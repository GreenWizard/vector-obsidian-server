# vector-obsidian-server

Obsidian-compatible Markdown knowledge base with vector search, task tracking, and Pi Agent integration.

## Overview

- **Source of truth**: Markdown files in Obsidian vault structure (`~/vault/{project}/`)
- **Search**: Hybrid vector (sqlite-vec) + BM25 (FTS5) via Reciprocal Rank Fusion
- **Embeddings**: Local ONNX Runtime, INT8 quantized `paraphrase-multilingual-MiniLM-L6-v2` (384 dim, RU/EN)
- **Auth**: Argon2id-hashed Bearer tokens, global with optional project restrictions
- **API**: REST (Axum) — specs, attachments, search, tasks, projects
- **CLI**: Admin subcommands in same binary (`vector-obsidian-server admin ...`)
- **Deploy**: Single binary on Hetzner via systemd, backed by server snapshots

## Quick Start

```bash
# Build
cargo build --release

# Run migrations
./vector-obsidian-server migrate

# Create project
./vector-obsidian-server admin project create --name "my-proj" --path "/home/user/vault/my-proj"

# Create agent token
./vector-obsidian-server admin token create --name "pi-agent" --scopes write --ttl 90d

# Run server
./vector-obsidian-server
```

## Specification

See [SPEC.md](SPEC.md) for complete architecture, API, schema, and deployment details.

## Project Structure

```
vector-obsidian-server/
├── SPEC.md              # Complete specification
├── Cargo.toml           # Workspace root
├── crates/
│   ├── kb-core/         # Domain models, schema, migrations
│   ├── kb-ingest/       # Watcher, chunker, embedder
│   ├── kb-api/          # Axum routes, middleware
│   ├── kb-cli/          # Clap admin commands
│   └── vector-obsidian-server/       # Binary entrypoint
├── config.toml.example  # Configuration template
├── migrations/          # sqlx migrations
└── models/              # ONNX model files (not in repo)
```

## License

MIT
