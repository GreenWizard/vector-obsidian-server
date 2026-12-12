# vector-obsidian-server — Specification

**Project:** `vector-obsidian-server` — Obsidian + sqlite-vec Knowledge Base for Pi Agent  
**Target:** Hobby server (Hetzner, SSH), local-first, single binary  
**Stack:** Rust 2024, Axum, SQLite + sqlite-vec + FTS5, ONNX Runtime (INT8), sqlx, clap, tracing

---

## 1. Core Requirements

| ID | Requirement |
|----|-------------|
| R1 | **Task Tracker** — Unified store for human + agent tasks; status, priority, assignee, due dates, tags |
| R2 | **Project Knowledge** — Markdown files as source of truth; vector + full-text search; per-project folders |
| R3 | **API + Token Auth** — REST API with Bearer tokens; global tokens with optional project restrictions |
| R4 | **Project Folders** — Strict isolation: `/vault/{project}/` — no cross-project leakage unless explicitly queried |
| R5 | **Compile-Time Safety** — sqlx (checked SQL), Axum (typed routes), serde (validated schemas) |

---

## 2. Functional Scope

### 2.1 Knowledge Ingestion
- Watch `~/vault/{project}/` for `.md` changes (create/update/delete) via `notify` — auto-ingests on change
- **Specs API** (`POST/PUT/DELETE/GET /specs/{path}`) — agents create/update/delete .md files directly; watcher picks up changes
- **Attachments API** (`POST/GET/DELETE /attachments/{path}`) — agents upload/download/delete binary files; stored in `attachments/` per project
- **Obsidian Compliance**:
  - `.obsidian/` per project — **ignored by watcher**; user manages via Obsidian app
  - `templates/` — watched, indexed; templates usable in frontmatter
  - `daily/` — watched, indexed; standard markdown
  - `.canvas` files — **ignored** (binary JSON)
  - Frontmatter = Properties; strict schema validates
  - Wikilinks `[[target]]` + embeds `![[image.png]]` parsed and indexed
  - Tags `#tag` extracted from content and frontmatter
  - Aliases (frontmatter) → searchable
- Heading-aware chunking: target 256 tokens, 32 overlap, preserve `heading_path`
- Embed via ONNX Runtime (INT8): `paraphrase-multilingual-MiniLM-L6-v2` (384 dim, RU/EN)
- Upsert chunks to sqlite-vec with `project_id`, `source_path`, `source_hash`, `chunk_hash`
- Extract wikilinks `[[target]]` → populate `chunk_links` index table
- Extract `#tags` from content → add to chunk tags
- Strict frontmatter schema: required `title`, `tags`; optional `date`, `aliases`, `status`, `project`

### 2.2 Search API
- Hybrid: vector similarity (sqlite-vec) + BM25 (FTS5) via **RRF (k=60)**
- Cross-project search enabled by default; optional `project_ids[]` filter
- Returns: chunk text + provenance (`source_path`, `heading_path`, `chunk_idx`, `project_id`) — no separate chunk fetch needed

### 2.3 Task Tracker API
- CRUD tasks: `id`, `project_id`, `title`, `description`, `status`, `priority`, `assignee_type`, `assignee_id`, `due_date`, `tags`, `metadata`
- Assignee: `human:{user_id}` | `agent:{agent_id}` (string IDs, validated at application layer)
- Query filters: `project_ids[]`, `assignee_type`, `assignee_id`, `status`, `tags`, `since` (for polling)
- Agent polling: `GET /tasks?assignee_type=agent&assignee_id=X&since=timestamp`

### 2.4 Auth & Tokens
- **Tokens created ONLY via CLI** (`vector-obsidian-server admin token create ...`)
- Global tokens with optional `project_ids` restriction (JSON array; NULL = all projects)
- Scopes: `read`, `write`, `admin` (search/tasks/files included in write)
- Argon2id hashed storage; token prefix visible (`vos_abc123`)
- TTL per token (default 90d), manual rotation via CLI
- No API versioning — breaking changes = new binary deploy
- **Projects created via API** (`POST /projects`)

---

## 3. Technical Decisions

| Area | Decision |
|------|----------|
| **Language** | Rust 2024 edition |
| **Web Framework** | Axum (typed handlers, Tower middleware) |
| **Database** | SQLite + sqlite-vec + FTS5 (single file, zero-config) |
| **Query Layer** | sqlx (compile-time checked SQL) |
| **Embeddings** | ONNX Runtime in-process, INT8 quantized, 1 thread |
| **Model** | `paraphrase-multilingual-MiniLM-L6-v2` (384 dim, ~55 MB, RU/EN) |
| **File Watching** | `notify` crate (cross-platform, debounced) |
| **Chunking** | Heading-aware Markdown splitter (256 tokens / 32 overlap) |
| **Wikilinks** | Store raw + `chunk_links` index table; resolve at query time |
| **Attachments** | Stored in `attachments/` per project; API for upload/download/delete; referenced via `![[image.png]]`; **not indexed** (binary); watcher ignores non-`.md` files |
| **Obsidian Config** | `.obsidian/` folder per project; **watcher ignores**; API does not manage; user edits via Obsidian directly |
| **Templates** | `templates/` folder; `.md` files watched and indexed; usable via `{{template: name}}` in frontmatter |
| **Canvas** | `.canvas` files (JSON); **not indexed** (binary JSON); watcher ignores |
| **Daily Notes** | `daily/` folder; standard `.md` files; watched and indexed normally |
| **Properties** | Frontmatter = Properties; strict schema validates required fields |
| **Auth** | Argon2id hashed tokens; middleware validates scopes + optional `project_ids` |
| **Project Isolation** | SQL-level: every query filtered by `project_id` (or `project_ids` IN list) |
| **Config** | TOML + env override (`figment`) |
| **Deployment** | Single binary + systemd unit on Hetzner |
| **Backups** | Hetzner server snapshots (image-based) |
| **Observability** | `tracing` + `tracing-subscriber` (JSON stdout, `request_id`, `latency_ms`, `project_id`) |
| **Admin CLI** | Subcommands in same binary (`vector-obsidian-server admin ...`) |
| **Scaling** | Single DB v1; monitor at 500K chunks; shard by project later if needed |

---

## 4. Database Schema (sqlx compile-time checked)

```sql
-- Projects
CREATE TABLE projects (
    id          TEXT PRIMARY KEY,           -- ULID
    name        TEXT NOT NULL UNIQUE,
    description TEXT,
    vault_path  TEXT NOT NULL,              -- absolute path on server
    created_at  TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    updated_at  TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

-- API Tokens (GLOBAL, optional project restrictions)
CREATE TABLE api_tokens (
    id              TEXT PRIMARY KEY,       -- ULID
    token_hash      TEXT NOT NULL,          -- Argon2id(token)
    token_prefix    TEXT NOT NULL,          -- "vos_abc123"
    name            TEXT,                   -- "pi-agent", "ci-cd", "human-cli"
    scopes          TEXT NOT NULL,          -- JSON: ["read","write","admin"] (hierarchical; write covers search/tasks/files)
    project_ids     TEXT,                   -- JSON array of project_ids; NULL = all projects (global)
    expires_at      TIMESTAMP,              -- NULL = no expiry
    created_at      TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    last_used_at    TIMESTAMP
);

-- Knowledge Chunks (vector + FTS + metadata)
CREATE TABLE chunks (
    id              TEXT PRIMARY KEY,       -- SHA256(source_path + chunk_idx + content_hash)
    project_id      TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    source_path     TEXT NOT NULL,          -- relative to vault_root
    source_hash     TEXT NOT NULL,          -- SHA256 of full file content
    chunk_idx       INTEGER NOT NULL,
    chunk_text      TEXT NOT NULL,
    heading_path    TEXT,                   -- "## Architecture > ### Database"
    frontmatter     TEXT,                   -- JSON (validated against schema)
    tags            TEXT,                   -- JSON array from frontmatter + inferred
    embedding       BLOB,                   -- sqlite-vec vector (384 dim)
    created_at      TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    updated_at      TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX idx_chunks_project ON chunks(project_id);
CREATE INDEX idx_chunks_source ON chunks(project_id, source_path);
CREATE INDEX idx_chunks_updated ON chunks(updated_at);

-- FTS5 virtual table (contentless, triggers sync)
CREATE VIRTUAL TABLE chunks_fts USING fts5(
    chunk_text, heading_path, tags,
    content='chunks', content_rowid='rowid',
    tokenize='porter unicode61'
);

-- sqlite-vec virtual table (384 dim)
CREATE VIRTUAL TABLE chunks_vec USING vec0(
    embedding FLOAT[384]
);

-- Wikilinks index
CREATE TABLE chunk_links (
    id                  TEXT PRIMARY KEY,       -- ULID
    source_chunk_id     TEXT NOT NULL REFERENCES chunks(id) ON DELETE CASCADE,
    target_path         TEXT NOT NULL,          -- "architecture/database.md"
    target_heading      TEXT,                   -- "## Schema" (if [[path#heading]])
    link_text           TEXT,                   -- "database schema" (if [[path|alias]])
    resolved_chunk_id   TEXT REFERENCES chunks(id),
    created_at          TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX idx_links_source ON chunk_links(source_chunk_id);
CREATE INDEX idx_links_target ON chunk_links(target_path);
CREATE INDEX idx_links_resolved ON chunk_links(resolved_chunk_id);

-- Tasks (human + agent)
CREATE TABLE tasks (
    id              TEXT PRIMARY KEY,       -- ULID
    project_id      TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    title           TEXT NOT NULL,
    description     TEXT,
    status          TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open','in_progress','review','done','blocked')),
    priority        INTEGER DEFAULT 3 CHECK (priority BETWEEN 1 AND 4),
    assignee_type   TEXT CHECK (assignee_type IN ('human','agent')),
    assignee_id     TEXT,                   -- "user_123" or "agent_pi_001"
    due_date        TIMESTAMP,
    tags            TEXT,                   -- JSON array
    metadata        TEXT,                   -- JSON (links to chunks, PRs, etc.)
    created_at      TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    updated_at      TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    completed_at    TIMESTAMP
);
CREATE INDEX idx_tasks_project ON tasks(project_id);
CREATE INDEX idx_tasks_assignee ON tasks(assignee_type, assignee_id);
CREATE INDEX idx_tasks_status ON tasks(project_id, status);
CREATE INDEX idx_tasks_updated ON tasks(updated_at);
```

---

## 5. API Endpoints

| Method | Path | Auth | Description |
|--------|------|------|-------------|
| **Projects** |
| POST   | `/projects`       | Write (global token) | Create project |
| GET    | `/projects`       | Token (read) | List the projects the token can access |
| GET    | `/projects/{id}`  | Any token  | Project info |
| DELETE | `/projects/{id}`  | Admin      | Delete project (cascades chunks, tasks, links) |
| **Tokens** (create via CLI only) |
| GET    | `/tokens`         | Admin      | List tokens (no hashes) |
| DELETE | `/tokens/{id}`    | Admin      | Revoke token |
| **Search** |
| POST   | `/search`         | Token (read) | Hybrid search (body: `query`, `project_ids[]?`, `limit?`) |
| **Specs** (Markdown files) |
| POST   | `/specs`          | Token (write) | Create .md file (body: `project_id`, `path`, `content`, `frontmatter?`) |
| PUT    | `/specs/{path}`   | Token (write) | Update .md file (body: `content`, `frontmatter?`) |
| DELETE | `/specs/{path}`   | Token (write) | Delete .md file (body: `project_id`) — also removes chunks |
| GET    | `/specs/{path}`   | Token (read)  | Get raw .md file content + frontmatter |
| **Attachments** |
| POST   | `/attachments`    | Token (write) | Upload attachment (multipart: `project_id`, `path`, `file`) |
| GET    | `/attachments/{path}` | Token (read) | Download attachment |
| DELETE | `/attachments/{path}` | Token (write) | Delete attachment (body: `project_id`) |
| **Sources** |
| DELETE | `/sources/{path}` | Token (write) | Delete all chunks for source (body: `project_id`) |
| **Tasks** |
| POST   | `/tasks`          | Token (write) | Create task (body: `project_id`, `title`, ...) |
| GET    | `/tasks`          | Token (read)  | List tasks (filters: `project_ids[]`, `assignee_type`, `assignee_id`, `status`, `tags`, `since`) |
| GET    | `/tasks/{id}`     | Token (read)  | Get task |
| PATCH  | `/tasks/{id}`     | Token (write) | Update task |
| DELETE | `/tasks/{id}`     | Token (write) | Delete task |
| **System** |
| GET    | `/health`         | None        | Liveness |
| GET    | `/status`         | Any token   | Server stats, queue depth, chunk counts |

---

## 6. Admin CLI

```bash
vector-obsidian-server                          # Run HTTP server
vector-obsidian-server admin                    # Admin subcommands
vector-obsidian-server admin project create --name "my-proj" --path "/vault/my-proj"
vector-obsidian-server admin project list
vector-obsidian-server admin token create --name "pi-agent" --scopes write --ttl 90d [--project-ids proj1,proj2]
vector-obsidian-server admin token revoke --id <token_id>
vector-obsidian-server admin token list
vector-obsidian-server admin db vacuum
vector-obsidian-server admin db stats
vector-obsidian-server migrate [--revert]       # Apply sqlx migrations (up) / revert the last one (down)
vector-obsidian-server --version
vector-obsidian-server --help
```

---

## 7. Configuration

```toml
# config.toml
[server]
host = "0.0.0.0"
port = 8080

[database]
path = "/var/lib/vector-obsidian-server/kb.db"

[vault]
root = "/home/user/vault"           # contains project folders

[embeddings]
model_path = "/opt/vector-obsidian-server/models/paraphrase-multilingual-MiniLM-L12-v2-int8.onnx"
tokenizer_path = "/opt/vector-obsidian-server/models/tokenizer.json"
dimension = 384
num_threads = 1

[ingest]
chunk_target_tokens = 256
chunk_overlap_tokens = 32
debounce_ms = 500

[auth]
token_ttl_default_days = 90
argon2_memory_kib = 65536
argon2_iterations = 3
argon2_parallelism = 4

[logging]
level = "info"
json = true
```

Environment variables override (e.g., `VOS_DATABASE__PATH=/custom/path.db`).

---

## 8. Deployment (Hetzner)

```
vector-obsidian-server binary          → /usr/local/bin/vector-obsidian-server
config.toml               → /etc/vector-obsidian-server/config.toml
model files               → /opt/vector-obsidian-server/models/
systemd unit              → /etc/systemd/system/vector-obsidian-server.service
data directory            → /var/lib/vector-obsidian-server/ (kb.db, WAL)
logs                      → systemd journald (JSON)
backups                   → Hetzner server snapshots (daily)

# Vault structure (per project)
/home/user/vault/
├── project-a/
│   ├── .obsidian/              # Obsidian config (ignored by watcher)
│   │   ├── app.json            # App settings
│   │   ├── appearance.json     # Theme, CSS
│   │   ├── core-plugins.json   # Enabled core plugins
│   │   ├── community-plugins.json
│   │   ├── workspace           # Pane layout
│   │   └── workspace-mobile
│   ├── notes/
│   │   └── decision.md
│   ├── attachments/
│   │   └── diagram.png
│   ├── templates/              # Template files
│   ├── canvas/                 # .canvas files
│   └── daily/                  # Daily notes (optional)
└── project-b/
    └── ...
```

**systemd unit:**
```ini
[Unit]
Description=vector-obsidian-server Knowledge Base
After=network.target

[Service]
Type=simple
User=vector-obsidian-server
ExecStart=/usr/local/bin/vector-obsidian-server
Restart=on-failure
Environment=RUST_LOG=info

[Install]
WantedBy=multi-user.target
```

---

## 9. Pi Agent Integration (MCP Wrapper)

Python wrapper exposing:
- `vos_search(query, project_ids=None, limit=10)` → hybrid search results
- `vos_ingest(project_id, paths=None)` → trigger ingest
- `vos_task_create(project_id, title, description, assignee_type="agent", assignee_id="pi_001")`
- `vos_task_poll(assignee_id, since)` → new/updated tasks for agent
- `vos_spec_create(project_id, path, content, frontmatter)` → create .md
- `vos_spec_update(project_id, path, content, frontmatter)` → update .md
- `vos_spec_delete(project_id, path)` → delete .md
- `vos_attachment_upload(project_id, path, file_bytes)` → upload binary
- `vos_attachment_download(project_id, path)` → download binary
- `vos_attachment_delete(project_id, path)` → delete binary

Agent token: created via CLI with scopes `write` (includes search, tasks, files) and no `project_ids` restriction (global access).

---

## 10. Decision Log (Final)

```
q1: paraphrase-multilingual-MiniLM-L6-v2 INT8 (384 dim) — fits 1-2 GB, multilingual RU/EN
q2: ONNX only, INT8 quantized, 1 thread, in-process — no external server
q3: Heading-aware chunking, 256 tokens target, 32 overlap, keep heading_path
q4: Option C — Store Raw + Link Index table (chunk_links), resolve at query time
q5: Option A — Strict Schema (required: title, tags; optional: date, aliases, status, project)
q6: Option A — Single Table, String IDs (assignee_type TEXT, assignee_id TEXT)
q7: Option A — Polling (agent calls GET with since parameter, configurable interval)
q8: Option A — TTL per Token (default 90d) — GLOBAL tokens, optional project_ids restriction
q9: Option A — Flat Projects v1 (tokens global, cross-project search enabled)
q10: Option C — Reciprocal Rank Fusion (RRF, k=60) — parameter-free, robust ranking
q11: Option A — Single DB v1 (monitor at 500K chunks; shard by project later if needed)
q12: Hetzner Server Backups (snapshot/image-based; no application-level backup tooling)
q13: Option C — No Versioning (breaking changes = new binary deploy)
q14: Option A — Structured Logs Only (tracing, JSON stdout, request_id, latency_ms, project_id)
q15: Option A — Subcommands in Same Binary (vector-obsidian-server admin project create, token revoke, db vacuum, migrate)
```

---

---

## 11. Implementation Notes (v0.1)

Where the implementation differs from or refines the text above:

- **Schema**
  - `chunks` has an explicit `rid INTEGER PRIMARY KEY` (`id` stays the unique text id), so the rowid
    shared with `chunks_fts` / `chunks_vec` survives `VACUUM`.
  - `chunks` adds `aliases` (title + frontmatter aliases, FTS-indexed) and `note` (lower-cased file
    name, indexed, for wikilink lookup).
  - `chunks_vec` has `project_id` as a sqlite-vec partition key: a project-filtered search runs one
    KNN query per project, so a small project is never crowded out by a large one.
  - `chunk_links` drops `resolved_chunk_id` (links are resolved at query time, q4) and adds `embed`
    (1 for `![[…]]`).
  - `api_tokens.token_prefix` is unique. `completed_at` is maintained by the application.
  - Migrations are reversible (`*.up.sql` / `*.down.sql`) and explicit: the server and the admin
    commands refuse to run on an unmigrated database.
- **Chunk ids**: SHA256 of `project_id`, `source_path`, `chunk_idx` and the chunk hash (project id
  added so equal files in two projects do not collide).
- **Chunking**
  - Sizes are counted with the embedding model's tokenizer.
  - Chunks are whole top-level Markdown blocks copied verbatim. An oversized code block is split at
    line boundaries and every piece is re-fenced.
  - Overlap repeats whole trailing lines of prose, never code or tables.
  - Tags and links are taken from a chunk's own content, not from its overlap.
- **Embeddings**
  - The model input is `title + heading_path + chunk text`, truncated at `embeddings.max_seq_len`
    (default 512, so a 256-token chunk is never cut).
  - `embeddings.dimension` must be 384, the schema's vector size.
  - `embeddings.provider = "hash"` gives a model-free lexical embedder for dev/tests.
  - No multilingual MiniLM-*L6* model is published; `paraphrase-multilingual-MiniLM-L12-v2` (INT8
    ONNX, 384 dim) stands in.
- **Wikilinks**
  - Stored raw and resolved at query time.
  - Every search result carries its chunk's links and embeds, each with the note/heading it
    resolves to (`[[note]]` matches `note.md` anywhere in the project, case-insensitively, shortest
    path first; `#Heading` picks the chunk under that heading).
  - Links inside code are ignored. `[[#Heading]]` links to the same note.
- **Tokens**
  - `vos_` + 8-char lookup id + 32-char secret; the first 12 chars are the visible prefix.
  - Only the Argon2id check is cached; the token row is read on every request, so revocation and
    expiry (also through the CLI) apply immediately.
- **Scopes**: only `read`, `write`, `admin` (hierarchical). `write` covers search, tasks and files.
- **Project permissions** (widened so agents can manage projects through the MCP server): any token
  lists the projects it can access; a `write` token without `project_ids` creates projects (folder
  still confined to `vault.root`); deleting stays admin-only because it deletes the project's tasks.
- **Projects**
  - Folders must lie inside `vault.root`.
  - Wherever a `project_id` is accepted, the project name works too.
  - Path-addressed endpoints take `project_id` from the query or JSON body.
  - The server re-reads the project list every 10 s, so projects created or deleted with the CLI are
    picked up without a restart.
- **Search (keyword side)**: English and Russian stopwords are dropped from the BM25 query, and a
  chunk counts as a keyword hit only if it contains at least half of the query's content words.
  Without this, function words ("how", "как") and single shared words outranked strong vector
  matches in the fusion, which broke cross-lingual search. Fusion itself stays plain RRF (k=60).
- **Ingestion**
  - All index writes go through one serial queue.
  - Spec and source endpoints wait for their indexing before responding.
  - The watcher's later event for the same file is skipped by content hash.
  - `DELETE /sources/{path}` accepts a file or a folder and removes index entries only. The vault is
    the source of truth, so the next change to those files, or the next re-index, brings them back.
- **Specs**
  - Frontmatter is strict: only `title`, `tags`, `date`, `aliases`, `status`, `project` are allowed.
    `tags` and `aliases` may be a string or a list.
  - `template: <name>` (or `"{{template: <name>}}"`) on create starts the note from
    `templates/<name>.md`: its frontmatter supplies defaults, and `{{title}}`, `{{date}}`,
    `{{time}}` are filled in.
  - Vault files without frontmatter are still indexed; the strict schema applies to API writes.
- **Attachments**: `POST /attachments` returns 409 for an existing path unless the multipart field
  `overwrite=true` is sent.
- **Tasks**
  - PATCH distinguishes absent fields (kept) from `null` (cleared, e.g. to unassign).
  - Polling: with `since`, `GET /tasks` returns the oldest change first. Pass `since` + `since_id`
    (the last task's `updated_at` and `id`) to page without skipping tasks that share a timestamp.
- **Extra endpoints**: `GET /specs`, `GET /attachments` (lists), `POST /projects/{id}/ingest`
  (re-index, backs the MCP wrapper's `vos_ingest`).
- **Queries**: runtime-checked `sqlx::query` instead of `query!` macros. Compile-time checking would
  need a prepared offline cache built against a database with sqlite-vec loaded.
- **MCP wrapper (§9)**: `mcp/vos_mcp.py`, a single-file `uv` script; its usage rules travel as MCP
  `instructions`. Differences from §9:
  - Tasks have no default assignee (the owner is the only worker for now); `vos_task_poll` became
    `vos_task_list` (filters: project, status, tags, `since`/`since_id`), and `vos_task_get` was added.
  - Every task has a page `tasks/<slug>.md` in its project with the sections Analysis, Plan,
    Resolution and Revisions; the task's `metadata.page` holds its path. `vos_task_create` writes
    both (and deletes the task if the page fails); `vos_task_update` logs status changes and
    `revision_note` in Revisions and mirrors the status into the page's frontmatter. This is a
    convention of the wrapper; the REST API does not enforce it.
  - Also: `vos_spec_get`, `vos_project_list`, `vos_project_create`.

**Status:** v0.1 implemented
