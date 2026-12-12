# vector-obsidian-server

Obsidian-compatible Markdown knowledge base with hybrid vector search, a task tracker and a
REST API for agents (Pi Agent).

- **Source of truth**: Markdown files in an Obsidian vault, one folder per project (`{vault.root}/{project}/`)
- **Search**: hybrid sqlite-vec KNN + FTS5 BM25, fused with Reciprocal Rank Fusion (k = 60); the keyword side ignores English/Russian stopwords and needs half of the query's content words
- **Embeddings**: in-process ONNX Runtime, sentence-transformers model (384 dim, RU/EN)
- **Ingestion**: file watcher (debounced) + serial ingest queue; heading-aware chunks sized in model tokens, wikilinks, `#tags`, frontmatter Properties
- **Auth**: Argon2id-hashed Bearer tokens (`read` < `write` < `admin`), global or restricted to projects
- **Deploy**: single binary + systemd

See [SPEC.md](SPEC.md) for the full design.

## Quick start (local, no model)

```bash
cargo build --release
cp config.toml.example config.toml      # set database.path, vault.root; provider = "hash" for a model-free trial

./target/release/vector-obsidian-server migrate        # required once, and after upgrades
./target/release/vector-obsidian-server admin project create --name my-proj
./target/release/vector-obsidian-server admin token create --name pi-agent --scopes write --ttl 90d
./target/release/vector-obsidian-server            # runs the server (same as `serve`)
```

`provider = "hash"` uses a lexical hashing embedder, so search works without model files.
Use it only to try things out; production uses `provider = "onnx"`.

## Embedding model (production)

The binary loads ONNX Runtime dynamically (`ort` with `load-dynamic`; tested with 1.32.0, 1.20 is rejected):

1. Get `libonnxruntime` for the target platform (ONNX Runtime 1.32.0 release archive) and set
   `ORT_DYLIB_PATH` or `embeddings.ort_dylib_path`.
2. Get a 384-dim sentence-transformers model exported to ONNX, plus its `tokenizer.json`. Tested with
   the INT8 export of `paraphrase-multilingual-MiniLM-L12-v2`
   (`Xenova/paraphrase-multilingual-MiniLM-L12-v2`: `onnx/model_quantized.onnx`, `tokenizer.json`;
   save the model under the file name in `embeddings.model_path`).
   There is no published multilingual *L6* model, so the L12 one stands in for the SPEC's L6.
3. Point `embeddings.model_path` / `embeddings.tokenizer_path` at them.

At startup the server embeds a probe string and refuses to start if the model does not produce
384-dim vectors (the schema's size; `embeddings.dimension` must be 384). Chunks are sized with the
model's tokenizer (`ingest.chunk_target_tokens`, default 256); `embeddings.max_seq_len` (default 512)
must leave room for the title/heading prefix. Changing the model means re-indexing: delete the database, or remove
the projects' chunks and call `POST /projects/{id}/ingest`.

## Configuration

`--config <file>` / `$VOS_CONFIG`, else `./config.toml`, else `/etc/vector-obsidian-server/config.toml`.
Environment overrides: `VOS_<SECTION>__<KEY>` (e.g. `VOS_DATABASE__PATH=/data/kb.db`).
See [config.toml.example](config.toml.example).

## CLI

```
vector-obsidian-server [--config FILE]                 # run the HTTP server
vector-obsidian-server migrate [--revert]              # apply migrations / revert the last one
vector-obsidian-server admin project create --name NAME [--path DIR] [--description TEXT]
vector-obsidian-server admin project list
vector-obsidian-server admin token create --name NAME --scopes read,write,admin [--ttl 90d|0] [--project-ids a,b]
vector-obsidian-server admin token list
vector-obsidian-server admin token revoke --id ID
vector-obsidian-server admin db stats | vacuum
vector-obsidian-server --version
```

The server and the admin commands refuse to run until `migrate` has been applied. Tokens are created
only with the CLI; the plaintext is printed once, and revoking takes effect immediately. A project
folder must lie inside `vault.root` (default: `{vault.root}/{name}`) and is created if missing.
A running server picks up projects created or deleted with the CLI within 10 seconds.

## API

All endpoints except `/health` need `Authorization: Bearer vos_…`. Wherever a `project_id` is
accepted, the project's **name** works too. Errors are `{"error": …, "message": …}`.

| Method | Path | Scope | Notes |
|---|---|---|---|
| GET | `/health` | none | liveness |
| GET | `/status` | any | counts, queue depth, uptime, DB size |
| POST | `/projects` | write | `{name, description?, vault_path?}`; starts watching and indexing; not with a project-restricted token |
| GET | `/projects` | read | the projects the token can access |
| GET | `/projects/{id}` | read | |
| DELETE | `/projects/{id}` | admin | removes index, links, tasks; vault files stay |
| POST | `/projects/{id}/ingest` | write | queue a full re-index (unchanged files skipped) → 202 |
| GET | `/tokens` | admin | no hashes |
| DELETE | `/tokens/{id}` | admin | revoke |
| POST | `/search` | read | `{query, project_ids?, limit?}` (limit ≤ 100); cross-project by default; results carry resolved `links` |
| POST | `/specs` | write | `{project_id, path, content, frontmatter?}`; strict frontmatter (below); indexed before the response |
| GET | `/specs?project_id=&prefix=` | read | list |
| GET | `/specs/{path}?project_id=` | read | body + parsed frontmatter |
| PUT | `/specs/{path}` | write | `{project_id, content?, frontmatter?}` |
| DELETE | `/specs/{path}` | write | `project_id` in the body or query; deletes the file and its chunks |
| POST | `/attachments` | write | multipart: `project_id`, `path` (under `attachments/`), `file`, `overwrite?` (409 if the file exists) |
| GET | `/attachments?project_id=&prefix=` | read | list |
| GET | `/attachments/{path}?project_id=` | read | download |
| DELETE | `/attachments/{path}` | write | `project_id` in the body or query |
| DELETE | `/sources/{path}` | write | drop a file's or folder's chunks from the index; files untouched, so they come back on the next change or re-index |
| POST | `/tasks` | write | `{project_id, title, description?, status?, priority? (1–4), assignee_type?, assignee_id?, due_date?, tags?, metadata?}` |
| GET | `/tasks` | read | filters: `project_ids`, `assignee_type`, `assignee_id`, `status`, `tags`, `since`, `since_id`, `limit`, `offset` |
| GET/PATCH/DELETE | `/tasks/{id}` | read/write | PATCH: absent fields are kept, `null` clears (e.g. unassign) |

**Agent polling:** `GET /tasks?assignee_type=agent&assignee_id=pi_001&since=<updated_at>&since_id=<id>`
with the `updated_at` and `id` of the last task received. With `since`, results come oldest change
first; `since_id` makes paging safe when several tasks share a timestamp. List parameters accept
repeated keys, `key[]=` or comma-separated values.

**Spec frontmatter** is strict: `title` and `tags` (string or list) are required; `date`, `aliases`,
`status`, `project` are optional; other keys are rejected. On create, `template: meeting` (or
`template: "{{template: meeting}}"`) starts the note from `templates/meeting.md`, filling in
`{{title}}`, `{{date}}` and `{{time}}`; the template's frontmatter supplies defaults.

Project-restricted tokens see only their projects: other projects' search results and tasks are
filtered out, and asking for another project explicitly returns 403.

```bash
curl -H "Authorization: Bearer $TOKEN" -H 'content-type: application/json' \
     -d '{"query": "how are backups done?", "limit": 5}' http://localhost:8080/search
```

## What gets indexed

`.md` files in the project folder, including `templates/` and `daily/`. Skipped: hidden folders
(`.obsidian/`, `.trash/`, …), `attachments/`, `.canvas` and other non-Markdown files. Per chunk the
index stores the raw Markdown text, `heading_path` (`# A > ## B`), frontmatter (as JSON), tags
(frontmatter + inline `#tags`), and title + aliases (searchable). Chunks are whole Markdown blocks
(a long code block is split at line boundaries and re-fenced). Wikilinks (`[[note]]`,
`[[note#Heading|alias]]`, `[[#Heading]]`) and embeds (`![[image.png]]`) go into `chunk_links`, are
resolved Obsidian-style at query time and returned with each search result. Tags and links inside
code are ignored.

## Deploy (Hetzner)

```bash
cp config.toml.example config.toml    # first deploy only: edit vault.root, port, …
deploy/deploy.sh root@my-server       # or any sudoer; ssh aliases work
```

`deploy/deploy.sh` builds locally with `cargo-zigbuild` (needs `zig` and `cargo install cargo-zigbuild`)
for the server's CPU (x86_64 or aarch64) and glibc version, then over one ssh connection:

1. uploads the binary; the config and the systemd unit only if the server has none yet (an existing
   server config is never overwritten);
2. on first install: creates the `vector-obsidian-server` user, the database and vault directories,
   and downloads ONNX Runtime 1.32.0 and the model on the server (pinned URLs, sha256-checked);
3. checks that the new binary runs, stops the service, keeps the old binary as `….prev`, and runs
   `migrate` on the server (a failed migration restores the old binary and restarts it);
4. starts the service and waits for `/health` (on failure prints the journal).

Tokens and projects are then created on the server:
`sudo -u vector-obsidian-server vector-obsidian-server admin token create --name pi-agent --scopes write`.

Layout on the server:

```
binary        → /usr/local/bin/vector-obsidian-server
config        → /etc/vector-obsidian-server/config.toml
model files   → /opt/vector-obsidian-server/models/
onnxruntime   → /opt/vector-obsidian-server/lib/libonnxruntime.so
systemd unit  → deploy/vector-obsidian-server.service
data          → /var/lib/vector-obsidian-server/ (kb.db + WAL)
```

The service user needs write access to the vault (Specs/Attachments API) and to the data directory.
Back up with Hetzner snapshots.

## MCP server (agents)

`mcp/vos_mcp.py` (SPEC §9) exposes the API as MCP tools: `vos_search`, `vos_ingest`, `vos_spec_get`,
`vos_spec_create`, `vos_spec_update`, `vos_spec_delete`, `vos_task_create`, `vos_task_get`,
`vos_task_list`, `vos_task_update`, `vos_attachment_upload`, `vos_attachment_download`,
`vos_attachment_delete`, `vos_project_list`, `vos_project_create` (deleting a project stays
admin-only: it deletes its tasks).

Every task created through it gets a page `tasks/<slug>.md` in its project with the sections
**Analysis**, **Plan**, **Resolution** and **Revisions** (the task's `metadata.page` points to it).
`vos_task_update` appends a dated Revisions line on each status change (or with `revision_note`) and
keeps the page's frontmatter `status` in step. Tasks are created without an assignee.
It is a single-file `uv` script (dependencies resolved on first run). Register it with Claude Code:

```bash
claude mcp add --scope user vos -e VOS_URL=http://my-server:8080 -e VOS_TOKEN=vos_... \
    -- uv run --quiet --script /path/to/vector-obsidian-server/mcp/vos_mcp.py
```

Attachments move through files on the MCP client's machine (`local_file`, `save_to`) or base64.
Usage rules for agents (projects, strict frontmatter, search-before-write, task pages,
confirming deletes) are sent by the server itself as MCP `instructions` when a client connects, so
agents get them without reading this repository.

## Development

```bash
cargo test --workspace      # unit + end-to-end API tests (real SQLite/sqlite-vec, temp vault, hash embedder)
cargo clippy --workspace --all-targets

# real-model test
ORT_DYLIB_PATH=/path/libonnxruntime.dylib VOS_TEST_MODEL_DIR=/dir/with/model.onnx+tokenizer.json \
  cargo test -p vos-ingest onnx -- --ignored
```

```
crates/
├── vos-core/                 # models, config, errors
├── vos-ingest/               # markdown/frontmatter/links, chunker, embedders, pipeline, queue, watcher
├── vos-api/                  # db + migrations, projects, tokens, tasks, search, specs, attachments, auth, routes
├── vos-cli/                  # clap commands
└── vector-obsidian-server/   # binary
migrations/                   # sqlx migrations (reversible)
deploy/                       # systemd unit, deploy.sh
mcp/                          # MCP server (Python, uv script)
```

## License

MIT
