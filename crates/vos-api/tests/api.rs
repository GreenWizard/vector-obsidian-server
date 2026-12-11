//! End-to-end API tests: real SQLite + sqlite-vec + FTS5, temporary vault, hash embedder.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;
use vos_api::AppState;
use vos_core::{Config, CreateProjectRequest, CreateTokenRequest, Scope};
use vos_ingest::HashEmbedder;

struct Harness {
    app: Router,
    state: Arc<AppState>,
    vault: PathBuf,
    _tmp: tempfile::TempDir,
    admin: String,
}

impl Harness {
    async fn new(watch: bool) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let mut config = Config::default();
        config.database.path = tmp.path().join("kb.db");
        config.vault.root = tmp.path().join("vault");
        config.ingest.debounce_ms = 100;
        config.auth.argon2_memory_kib = 1024;
        config.auth.argon2_iterations = 1;
        config.auth.argon2_parallelism = 1;
        let pool = vos_api::db::connect(&config.database.path).await.unwrap();
        vos_api::db::migrate(&pool).await.unwrap();
        let state = Arc::new(AppState::from_parts(config, pool, Arc::new(HashEmbedder::new(384)), watch).unwrap());
        let app = vos_api::create_router(state.clone());
        let vault = tmp.path().join("vault");
        let mut h = Self { app, state, vault, _tmp: tmp, admin: String::new() };
        h.admin = h.token(&[Scope::Admin], None).await;
        h
    }

    async fn token(&self, scopes: &[Scope], projects: Option<Vec<String>>) -> String {
        let (_, plaintext) = self
            .state
            .tokens
            .create(CreateTokenRequest { name: "test".into(), scopes: scopes.to_vec(), ttl_days: None, project_ids: projects })
            .await
            .unwrap();
        plaintext
    }

    async fn send(&self, method: &str, uri: &str, token: Option<&str>, body: Option<Value>) -> (StatusCode, Value) {
        let mut req = Request::builder().method(method).uri(uri);
        if let Some(t) = token {
            req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        let req = match body {
            Some(b) => req.header(header::CONTENT_TYPE, "application/json").body(Body::from(b.to_string())),
            None => req.body(Body::empty()),
        }
        .unwrap();
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
        let value = if bytes.is_empty() { Value::Null } else { serde_json::from_slice(&bytes).unwrap_or(Value::String(String::from_utf8_lossy(&bytes).into())) };
        (status, value)
    }

    async fn project(&self, name: &str) -> Value {
        let (status, body) = self.send("POST", "/projects", Some(&self.admin), Some(json!({"name": name}))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        self.state.queue.flush().await;
        body
    }

    async fn search(&self, token: &str, query: &str, projects: Option<Vec<&str>>) -> (StatusCode, Value) {
        let mut body = json!({"query": query, "limit": 10});
        if let Some(p) = projects {
            body["project_ids"] = json!(p);
        }
        self.send("POST", "/search", Some(token), Some(body)).await
    }

    async fn chunk_count(&self, project_id: &str) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM chunks WHERE project_id = ?").bind(project_id).fetch_one(&self.state.pool).await.unwrap()
    }
}

fn paths(results: &Value) -> Vec<String> {
    results["results"].as_array().unwrap().iter().map(|r| r["source_path"].as_str().unwrap().to_string()).collect()
}

fn write(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

#[tokio::test]
async fn auth_is_enforced() {
    let h = Harness::new(false).await;
    let (status, body) = h.send("GET", "/health", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ok");

    assert_eq!(h.send("GET", "/status", None, None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(h.send("GET", "/status", Some("vos_garbage"), None).await.0, StatusCode::UNAUTHORIZED);
    let forged = format!("{}{}", &h.admin[..12], "x".repeat(32));
    assert_eq!(h.send("GET", "/status", Some(&forged), None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(h.send("GET", "/status", Some(&h.admin), None).await.0, StatusCode::OK);

    // read token: no admin endpoints, no writes
    let read = h.token(&[Scope::Read], None).await;
    assert_eq!(h.send("POST", "/projects", Some(&read), Some(json!({"name": "nope"}))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(h.send("GET", "/tokens", Some(&read), None).await.0, StatusCode::FORBIDDEN);
    let p = h.project("alpha").await;
    let (status, _) = h
        .send("POST", "/tasks", Some(&read), Some(json!({"project_id": p["id"], "title": "nope"})))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // tokens list never exposes hashes; revocation takes effect immediately
    let (status, tokens) = h.send("GET", "/tokens", Some(&h.admin), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(tokens.as_array().unwrap().iter().all(|t| t.get("token_hash").is_none()));
    let read_id = tokens.as_array().unwrap().iter().find(|t| t["scopes"] == json!(["read"])).unwrap()["id"].as_str().unwrap().to_string();
    assert_eq!(h.send("GET", "/status", Some(&read), None).await.0, StatusCode::OK);
    assert_eq!(h.send("DELETE", &format!("/tokens/{read_id}"), Some(&h.admin), None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(h.send("GET", "/status", Some(&read), None).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn expired_tokens_are_rejected() {
    let h = Harness::new(false).await;
    let token = h.token(&[Scope::Read], None).await;
    sqlx::query("UPDATE api_tokens SET expires_at = ? WHERE token_prefix = ?")
        .bind(chrono::Utc::now() - chrono::Duration::days(1))
        .bind(&token[..12])
        .execute(&h.state.pool)
        .await
        .unwrap();
    assert_eq!(h.send("GET", "/status", Some(&token), None).await.0, StatusCode::UNAUTHORIZED);
}

/// Any token lists the projects it can access; global write tokens create; only admins delete.
#[tokio::test]
async fn project_permissions() {
    let h = Harness::new(false).await;
    let alpha = h.project("alpha").await;
    let aid = alpha["id"].as_str().unwrap().to_string();
    let names = |list: &Value| list.as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();

    let writer = h.token(&[Scope::Write], None).await;
    let (status, created) = h.send("POST", "/projects", Some(&writer), Some(json!({"name": "beta", "description": "by an agent"}))).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert!(h.vault.join("beta").is_dir());
    let (status, body) = h.send("POST", "/projects", Some(&writer), Some(json!({"name": "x", "vault_path": "/etc"}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "folder still confined to the vault: {body}");

    let read = h.token(&[Scope::Read], None).await;
    let (status, list) = h.send("GET", "/projects", Some(&read), None).await;
    assert_eq!((status, names(&list)), (StatusCode::OK, vec!["alpha".to_string(), "beta".to_string()]));

    let only_alpha = h.token(&[Scope::Write], Some(vec![aid])).await;
    let (_, list) = h.send("GET", "/projects", Some(&only_alpha), None).await;
    assert_eq!(names(&list), vec!["alpha"], "a restricted token sees only its projects");
    let (status, body) = h.send("POST", "/projects", Some(&only_alpha), Some(json!({"name": "gamma"}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    for token in [&read, &writer, &only_alpha] {
        assert_eq!(h.send("DELETE", "/projects/beta", Some(token), None).await.0, StatusCode::FORBIDDEN);
    }
    assert_eq!(h.send("DELETE", "/projects/beta", Some(&h.admin), None).await.0, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn projects_lifecycle() {
    let h = Harness::new(false).await;
    let p = h.project("alpha").await;
    let vault_path = PathBuf::from(p["vault_path"].as_str().unwrap());
    assert!(vault_path.is_dir());
    assert!(vault_path.ends_with("alpha"));

    assert_eq!(h.send("POST", "/projects", Some(&h.admin), Some(json!({"name": "alpha"}))).await.0, StatusCode::CONFLICT);
    for bad in [json!({"name": "../x"}), json!({"name": "ok", "vault_path": "/etc"}), json!({"name": "ok2", "vault_path": "../../x"})] {
        let (status, body) = h.send("POST", "/projects", Some(&h.admin), Some(bad.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad} → {body}");
    }

    // by id and by name
    let (status, got) = h.send("GET", &format!("/projects/{}", p["id"].as_str().unwrap()), Some(&h.admin), None).await;
    assert_eq!((status, got["name"].as_str()), (StatusCode::OK, Some("alpha")));
    assert_eq!(h.send("GET", "/projects/alpha", Some(&h.admin), None).await.0, StatusCode::OK);

    let (_, list) = h.send("GET", "/projects", Some(&h.admin), None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);

    // delete cascades the index but keeps vault files
    write(&vault_path, "note.md", "---\ntitle: N\ntags: [x]\n---\nsome text");
    h.send("POST", "/projects/alpha/ingest", Some(&h.admin), None).await;
    h.state.queue.flush().await;
    let id = p["id"].as_str().unwrap();
    assert!(h.chunk_count(id).await > 0);
    assert_eq!(h.send("DELETE", "/projects/alpha", Some(&h.admin), None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(h.chunk_count(id).await, 0);
    let vec_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM chunks_vec").fetch_one(&h.state.pool).await.unwrap();
    assert_eq!(vec_rows, 0);
    assert!(vault_path.join("note.md").exists());
    assert_eq!(h.send("GET", "/projects/alpha", Some(&h.admin), None).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn specs_crud_and_search() {
    let h = Harness::new(false).await;
    let p = h.project("kb").await;
    let pid = p["id"].as_str().unwrap();
    let writer = h.token(&[Scope::Write], None).await;

    // strict frontmatter
    let (status, body) = h
        .send("POST", "/specs", Some(&writer), Some(json!({"project_id": "kb", "path": "notes/db.md", "content": "no frontmatter"})))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, _) = h
        .send("POST", "/specs", Some(&writer), Some(json!({"project_id": "kb", "path": "notes/db.md", "content": "x", "frontmatter": {"title": "T", "tags": []}})))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = h
        .send("POST", "/specs", Some(&writer), Some(json!({"project_id": "kb", "path": "notes/db.md", "content": "x", "frontmatter": {"title": "T", "tags": ["t"], "colour": "red"}})))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "unknown keys are rejected: {body}");
    assert!(body["message"].as_str().unwrap().contains("colour"));

    // path safety
    for bad in ["../escape.md", "/abs.md", ".obsidian/x.md", "notes/x.txt"] {
        let (status, body) = h
            .send("POST", "/specs", Some(&writer), Some(json!({"project_id": "kb", "path": bad, "content": "x", "frontmatter": {"title": "T", "tags": ["t"]}})))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
    }

    let (status, spec) = h
        .send(
            "POST",
            "/specs",
            Some(&writer),
            Some(json!({
                "project_id": "kb",
                "path": "notes/database.md",
                "frontmatter": {"title": "Database design", "tags": ["arch"], "aliases": ["storage"]},
                "content": "# Schema\n\nWe use SQLite with sqlite-vec for embeddings. #decision\n\n## Backups\n\nHetzner snapshots run nightly."
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{spec}");
    assert_eq!(spec["frontmatter"]["title"], "Database design");
    let on_disk = std::fs::read_to_string(h.vault.join("kb/notes/database.md")).unwrap();
    assert!(on_disk.starts_with("---\n") && on_disk.contains("title: Database design"), "{on_disk}");
    assert_eq!(
        h.send("POST", "/specs", Some(&writer), Some(json!({"project_id": "kb", "path": "notes/database.md", "content": "x", "frontmatter": {"title": "T", "tags": ["t"]}}))).await.0,
        StatusCode::CONFLICT
    );

    // indexed before the response
    assert_eq!(h.chunk_count(pid).await, 2);

    // hybrid search with provenance, tags from frontmatter + inline
    let (status, res) = h.search(&writer, "nightly snapshots", None).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let top = &res["results"][0];
    assert_eq!(top["source_path"], "notes/database.md");
    assert_eq!(top["heading_path"], "# Schema > ## Backups");
    assert_eq!(top["project_id"], pid);
    let (_, res) = h.search(&writer, "sqlite embeddings", None).await;
    assert_eq!(res["results"][0]["heading_path"], "# Schema");
    assert_eq!(res["results"][0]["tags"], json!(["arch", "decision"]));
    // aliases are searchable
    let (_, res) = h.search(&writer, "storage", None).await;
    assert_eq!(paths(&res)[0], "notes/database.md");

    // get (project by query param), list
    let (status, got) = h.send("GET", "/specs/notes/database.md?project_id=kb", Some(&writer), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(got["content"].as_str().unwrap().starts_with("# Schema"));
    assert_eq!(h.send("GET", "/specs/notes/database.md", Some(&writer), None).await.0, StatusCode::BAD_REQUEST);
    let (_, list) = h.send("GET", "/specs?project_id=kb&prefix=notes/", Some(&writer), None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);

    // update keeps frontmatter, re-indexes
    let (status, updated) = h
        .send("PUT", "/specs/notes/database.md", Some(&writer), Some(json!({"project_id": "kb", "content": "# Schema\n\nNow on PostgreSQL replicas."})))
        .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["frontmatter"]["title"], "Database design");
    let (_, res) = h.search(&writer, "postgresql replicas", None).await;
    assert!(res["results"][0]["chunk_text"].as_str().unwrap().contains("PostgreSQL"));
    assert_eq!(h.chunk_count(pid).await, 1);
    assert_eq!(
        h.send("PUT", "/specs/notes/missing.md?project_id=kb", Some(&writer), Some(json!({"content": "x"}))).await.0,
        StatusCode::NOT_FOUND
    );

    // delete removes file and chunks (project_id in JSON body)
    let (status, _) = h.send("DELETE", "/specs/notes/database.md", Some(&writer), Some(json!({"project_id": "kb"}))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(!h.vault.join("kb/notes/database.md").exists());
    assert_eq!(h.chunk_count(pid).await, 0);
    let fts_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM chunks_fts WHERE chunks_fts MATCH 'postgresql'").fetch_one(&h.state.pool).await.unwrap();
    assert_eq!(fts_rows, 0);
    assert_eq!(h.send("DELETE", "/specs/notes/database.md?project_id=kb", Some(&writer), None).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn project_isolation() {
    let h = Harness::new(false).await;
    let a = h.project("alpha").await;
    let b = h.project("beta").await;
    let (aid, bid) = (a["id"].as_str().unwrap().to_string(), b["id"].as_str().unwrap().to_string());
    write(&h.vault.join("alpha"), "a.md", "Shared keyword zebra in alpha");
    write(&h.vault.join("beta"), "b.md", "Shared keyword zebra in beta");
    h.send("POST", "/projects/alpha/ingest", Some(&h.admin), None).await;
    h.send("POST", "/projects/beta/ingest", Some(&h.admin), None).await;
    h.state.queue.flush().await;

    // global token: cross-project by default, filterable
    let (_, res) = h.search(&h.admin, "zebra", None).await;
    let mut got = paths(&res);
    got.sort();
    assert_eq!(got, vec!["a.md", "b.md"]);
    let (_, res) = h.search(&h.admin, "zebra", Some(vec!["beta"])).await;
    assert_eq!(paths(&res), vec!["b.md"]);

    // restricted token only sees its project
    let only_a = h.token(&[Scope::Write], Some(vec![aid.clone()])).await;
    let (_, res) = h.search(&only_a, "zebra", None).await;
    assert_eq!(paths(&res), vec!["a.md"]);
    assert_eq!(h.search(&only_a, "zebra", Some(vec!["beta"])).await.0, StatusCode::FORBIDDEN);
    assert_eq!(h.send("GET", &format!("/projects/{bid}"), Some(&only_a), None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(h.send("GET", "/specs/b.md?project_id=beta", Some(&only_a), None).await.0, StatusCode::FORBIDDEN);

    let (status, task) = h.send("POST", "/tasks", Some(&h.admin), Some(json!({"project_id": bid, "title": "beta task"}))).await;
    assert_eq!(status, StatusCode::CREATED);
    let tid = task["id"].as_str().unwrap();
    assert_eq!(h.send("GET", &format!("/tasks/{tid}"), Some(&only_a), None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(h.send("PATCH", &format!("/tasks/{tid}"), Some(&only_a), Some(json!({"status": "done"}))).await.0, StatusCode::NOT_FOUND);
    let (_, tasks) = h.send("GET", "/tasks", Some(&only_a), None).await;
    assert!(tasks.as_array().unwrap().is_empty());
    assert_eq!(h.send("POST", "/tasks", Some(&only_a), Some(json!({"project_id": bid, "title": "x"}))).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn tasks_and_agent_polling() {
    let h = Harness::new(false).await;
    let p = h.project("work").await;
    let pid = p["id"].as_str().unwrap();
    let agent = h.token(&[Scope::Write], None).await;

    let (status, body) = h.send("POST", "/tasks", Some(&agent), Some(json!({"project_id": "work", "title": "x", "priority": 9}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(h.send("POST", "/tasks", Some(&agent), Some(json!({"project_id": "nope", "title": "x"}))).await.0, StatusCode::NOT_FOUND);

    let before = chrono::Utc::now();
    let mut ids = Vec::new();
    for (title, assignee, tags) in [("index vault", "pi_001", vec!["ingest"]), ("write docs", "pi_001", vec!["docs"]), ("review", "human_1", vec!["docs"])] {
        let kind = if assignee.starts_with("pi") { "agent" } else { "human" };
        let (status, task) = h
            .send("POST", "/tasks", Some(&agent), Some(json!({"project_id": "work", "title": title, "assignee_type": kind, "assignee_id": assignee, "tags": tags, "priority": 2})))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{task}");
        assert_eq!(task["project_id"], pid);
        assert_eq!(task["status"], "open");
        ids.push(task["id"].as_str().unwrap().to_string());
    }

    let (_, polled) = h
        .send("GET", &format!("/tasks?assignee_type=agent&assignee_id=pi_001&since={}", before.to_rfc3339_opts(chrono::SecondsFormat::Micros, true)), Some(&agent), None)
        .await;
    let titles: Vec<&str> = polled.as_array().unwrap().iter().map(|t| t["title"].as_str().unwrap()).collect();
    assert_eq!(titles, vec!["index vault", "write docs"], "polling returns oldest change first");

    let (_, docs) = h.send("GET", "/tasks?tags=docs&project_ids=work", Some(&agent), None).await;
    assert_eq!(docs.as_array().unwrap().len(), 2);
    let (_, docs) = h.send("GET", "/tasks?tags[]=docs&tags[]=ingest", Some(&agent), None).await;
    assert_eq!(docs.as_array().unwrap().len(), 0);

    // completing a task sets completed_at and bumps updated_at, so pollers see it
    let cursor = polled[1]["updated_at"].as_str().unwrap().to_string();
    let (status, done) = h.send("PATCH", &format!("/tasks/{}", ids[0]), Some(&agent), Some(json!({"status": "done"}))).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert!(done["completed_at"].is_string());
    let (_, changed) = h
        .send("GET", &format!("/tasks?assignee_type=agent&assignee_id=pi_001&since={}", urlencode(&cursor)), Some(&agent), None)
        .await;
    assert_eq!(changed.as_array().unwrap().len(), 1, "{changed}");
    assert_eq!(changed[0]["status"], "done");
    let (_, reopened) = h.send("PATCH", &format!("/tasks/{}", ids[0]), Some(&agent), Some(json!({"status": "in_progress"}))).await;
    assert!(reopened["completed_at"].is_null());

    // PATCH null clears a field (unassign)
    let (status, unassigned) =
        h.send("PATCH", &format!("/tasks/{}", ids[1]), Some(&agent), Some(json!({"assignee_type": null, "assignee_id": null}))).await;
    assert_eq!(status, StatusCode::OK, "{unassigned}");
    assert!(unassigned["assignee_id"].is_null() && unassigned["assignee_type"].is_null());
    assert_eq!(unassigned["title"], "write docs", "absent fields are kept");
    assert_eq!(unassigned["tags"], json!(["docs"]));
    assert_eq!(
        h.send("PATCH", &format!("/tasks/{}", ids[1]), Some(&agent), Some(json!({"assignee_id": "x"}))).await.0,
        StatusCode::BAD_REQUEST,
        "assignee_id needs an assignee_type"
    );

    let (_, open) = h.send("GET", "/tasks?status=open", Some(&agent), None).await;
    assert_eq!(open.as_array().unwrap().len(), 2);
    assert_eq!(h.send("DELETE", &format!("/tasks/{}", ids[2]), Some(&agent), None).await.0, StatusCode::NO_CONTENT);
    assert_eq!(h.send("GET", &format!("/tasks/{}", ids[2]), Some(&agent), None).await.0, StatusCode::NOT_FOUND);
}

/// Tasks sharing an `updated_at` are not skipped when a poll page ends between them.
#[tokio::test]
async fn polling_cursor_handles_equal_timestamps() {
    let h = Harness::new(false).await;
    h.project("work").await;
    for title in ["a", "b", "c"] {
        h.send("POST", "/tasks", Some(&h.admin), Some(json!({"project_id": "work", "title": title, "assignee_type": "agent", "assignee_id": "pi"}))).await;
    }
    let same = chrono::Utc::now();
    sqlx::query("UPDATE tasks SET updated_at = ?").bind(same).execute(&h.state.pool).await.unwrap();
    let since = urlencode(&(same - chrono::Duration::seconds(1)).to_rfc3339());

    let mut seen = Vec::new();
    let mut cursor = format!("since={since}");
    loop {
        let (status, page) = h.send("GET", &format!("/tasks?assignee_id=pi&limit=1&{cursor}"), Some(&h.admin), None).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        let Some(task) = page.as_array().unwrap().first() else { break };
        seen.push(task["title"].as_str().unwrap().to_string());
        cursor = format!("since={}&since_id={}", urlencode(task["updated_at"].as_str().unwrap()), task["id"].as_str().unwrap());
    }
    seen.sort();
    assert_eq!(seen, vec!["a", "b", "c"]);
}

fn urlencode(s: &str) -> String {
    s.replace('+', "%2B").replace(':', "%3A")
}

#[tokio::test]
async fn attachments_roundtrip() {
    let h = Harness::new(false).await;
    h.project("files").await;
    let writer = h.token(&[Scope::Write], None).await;

    let boundary = "XBOUNDARY";
    let body = format!(
        "--{b}\r\nContent-Disposition: form-data; name=\"project_id\"\r\n\r\nfiles\r\n\
         --{b}\r\nContent-Disposition: form-data; name=\"path\"\r\n\r\ndiagrams/arch.png\r\n\
         --{b}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"arch.png\"\r\nContent-Type: image/png\r\n\r\nPNGDATA\r\n\
         --{b}--\r\n",
        b = boundary
    );
    let req = Request::builder()
        .method("POST")
        .uri("/attachments")
        .header(header::AUTHORIZATION, format!("Bearer {writer}"))
        .header(header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
        .body(Body::from(body))
        .unwrap();
    let res = h.app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::CREATED);
    assert_eq!(std::fs::read(h.vault.join("files/attachments/diagrams/arch.png")).unwrap(), b"PNGDATA");

    // an existing attachment is replaced only with overwrite=true
    let upload = |overwrite: bool, data: &str| {
        let extra = if overwrite { format!("--{boundary}\r\nContent-Disposition: form-data; name=\"overwrite\"\r\n\r\ntrue\r\n") } else { String::new() };
        let body = format!(
            "--{b}\r\nContent-Disposition: form-data; name=\"project_id\"\r\n\r\nfiles\r\n{extra}\
             --{b}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"arch.png\"\r\n\r\n{data}\r\n--{b}--\r\n",
            b = boundary
        );
        Request::builder()
            .method("POST")
            .uri("/attachments")
            .header(header::AUTHORIZATION, format!("Bearer {writer}"))
            .header(header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
            .body(Body::from(body))
            .unwrap()
    };
    assert_eq!(h.app.clone().oneshot(upload(false, "A")).await.unwrap().status(), StatusCode::CREATED, "new path: arch.png at the top");
    assert_eq!(h.app.clone().oneshot(upload(false, "B")).await.unwrap().status(), StatusCode::CONFLICT);
    assert_eq!(h.app.clone().oneshot(upload(true, "C")).await.unwrap().status(), StatusCode::CREATED);
    assert_eq!(std::fs::read(h.vault.join("files/attachments/arch.png")).unwrap(), b"C");

    let req = Request::builder()
        .uri("/attachments/diagrams/arch.png?project_id=files")
        .header(header::AUTHORIZATION, format!("Bearer {writer}"))
        .body(Body::empty())
        .unwrap();
    let res = h.app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "image/png");
    assert_eq!(&axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap()[..], b"PNGDATA");

    let (_, list) = h.send("GET", "/attachments?project_id=files", Some(&writer), None).await;
    let listed: Vec<&str> = list.as_array().unwrap().iter().map(|a| a["path"].as_str().unwrap()).collect();
    assert_eq!(listed, vec!["arch.png", "diagrams/arch.png"]);
    assert_eq!(h.send("GET", "/attachments/../../kb.db?project_id=files", Some(&writer), None).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(h.send("DELETE", "/attachments/diagrams/arch.png", Some(&writer), Some(json!({"project_id": "files"}))).await.0, StatusCode::NO_CONTENT);
    assert_eq!(h.send("GET", "/attachments/diagrams/arch.png?project_id=files", Some(&writer), None).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn vault_ingest_links_and_sources() {
    let h = Harness::new(false).await;
    let p = h.project("vault").await;
    let pid = p["id"].as_str().unwrap();
    let root = h.vault.join("vault");
    write(&root, "notes/index.md", "---\ntitle: Index\ntags: [moc]\n---\n# Index\n\nStart at [[architecture/database#Backups|backups]] and [[missing-note]].\n![[diagram.png]]");
    write(&root, "architecture/database.md", "# Database\n\nSQLite.\n\n## Backups\n\nSnapshots.");
    write(&root, "daily/2026-12-11.md", "Daily note about #standup");
    write(&root, ".obsidian/workspace.md", "ignored");
    write(&root, "canvas/board.canvas", "{}");
    write(&root, "attachments/readme.md", "ignored too");

    let (status, _) = h.send("POST", &format!("/projects/{pid}/ingest"), Some(&h.admin), None).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    h.state.queue.flush().await;

    let sources: Vec<String> = sqlx::query_scalar("SELECT DISTINCT source_path FROM chunks WHERE project_id = ? ORDER BY 1")
        .bind(pid)
        .fetch_all(&h.state.pool)
        .await
        .unwrap();
    assert_eq!(sources, vec!["architecture/database.md", "daily/2026-12-11.md", "notes/index.md"]);

    // links are resolved at query time and returned with each search result
    async fn index_links(h: &Harness) -> Vec<Value> {
        let (_, res) = h.search(&h.admin, "start", Some(vec!["vault"])).await;
        let hit = res["results"].as_array().unwrap().iter().find(|r| r["source_path"] == "notes/index.md").expect("index.md found").clone();
        hit["links"].as_array().unwrap().clone()
    }
    let links = index_links(&h).await;
    let summary: Vec<(String, bool, Option<String>)> = links
        .iter()
        .map(|l| (l["target"].as_str().unwrap().to_string(), l["embed"].as_bool().unwrap(), l["resolved"]["heading_path"].as_str().map(String::from)))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("architecture/database".into(), false, Some("# Database > ## Backups".into())),
            ("missing-note".into(), false, None),
            ("diagram.png".into(), true, None),
        ]
    );
    assert_eq!(links[0]["alias"], "backups");
    assert_eq!(links[0]["resolved"]["source_path"], "architecture/database.md");
    assert!(links[1]["resolved"].is_null());

    // a target created later resolves without re-indexing the linking note
    write(&root, "missing-note.md", "Now it exists");
    h.send("POST", "/projects/vault/ingest", Some(&h.admin), None).await;
    h.state.queue.flush().await;
    assert_eq!(index_links(&h).await[1]["resolved"]["source_path"], "missing-note.md");

    // re-ingest is a no-op for unchanged files; removed files are pruned
    let before: i64 = h.chunk_count(pid).await;
    std::fs::remove_file(root.join("daily/2026-12-11.md")).unwrap();
    h.send("POST", "/projects/vault/ingest", Some(&h.admin), None).await;
    h.state.queue.flush().await;
    assert_eq!(h.chunk_count(pid).await, before - 1);

    // DELETE /sources removes chunks only
    let (status, body) = h.send("DELETE", "/sources/architecture/database.md?project_id=vault", Some(&h.admin), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["deleted_chunks"], 2);
    assert!(root.join("architecture/database.md").exists());

    let (status, st) = h.send("GET", "/status", Some(&h.admin), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(st["total_projects"], 1);
    assert_eq!(st["queue_depth"], 0);
    assert!(st["db_size_bytes"].as_i64().unwrap() > 0);
}

#[tokio::test]
async fn watcher_indexes_changes() {
    let h = Harness::new(true).await;
    let p = h.project("live").await;
    let pid = p["id"].as_str().unwrap().to_string();
    let root = h.vault.join("live");

    async fn wait_for(h: &Harness, pid: &str, pred: impl Fn(i64) -> bool) -> bool {
        for _ in 0..100 {
            h.state.queue.flush().await;
            if pred(h.chunk_count(pid).await) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        false
    }

    write(&root, "new.md", "# Fresh\n\nWatcher picked this up.");
    assert!(wait_for(&h, &pid, |n| n == 1).await, "new file indexed");
    write(&root, ".obsidian/app.md", "ignored");
    std::fs::remove_file(root.join("new.md")).unwrap();
    assert!(wait_for(&h, &pid, |n| n == 0).await, "deleted file removed from index");
}

/// Project-filtered vector search is not crowded out by a larger project with closer vectors.
#[tokio::test]
async fn project_filter_applies_inside_vector_search() {
    let h = Harness::new(false).await;
    h.project("big").await;
    h.project("small").await;
    for i in 0..40 {
        write(&h.vault.join("big"), &format!("n{i}.md"), &format!("runner runner note {i}"));
    }
    // "running" shares character trigrams with "runner" but no FTS term (porter: run ≠ runner)
    write(&h.vault.join("small"), "only.md", "running shoes");
    h.send("POST", "/projects/big/ingest", Some(&h.admin), None).await;
    h.send("POST", "/projects/small/ingest", Some(&h.admin), None).await;
    h.state.queue.flush().await;

    let (status, res) = h.search(&h.admin, "runner", Some(vec!["small"])).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(paths(&res), vec!["only.md"]);
    let (_, res) = h.search(&h.admin, "runner", None).await;
    assert_eq!(res["results"].as_array().unwrap().len(), 10);
}

/// Projects created or deleted outside the server (the CLI) are picked up by the project sync.
#[tokio::test]
async fn project_sync_follows_cli_changes() {
    let h = Harness::new(false).await;
    let project = h.state.projects.create(CreateProjectRequest { name: "cli".into(), ..Default::default() }).await.unwrap();
    write(Path::new(&project.vault_path), "a.md", "created by the CLI");
    assert_eq!(h.chunk_count(&project.id).await, 0);
    h.state.sync_projects().await.unwrap();
    h.state.queue.flush().await;
    assert_eq!(h.chunk_count(&project.id).await, 1);

    h.state.projects.delete(&project.id).await.unwrap();
    h.state.sync_projects().await.unwrap();
    h.state.sync_projects().await.unwrap(); // idempotent
}

/// `template: <name>` starts a new spec from `templates/<name>.md`.
#[tokio::test]
async fn spec_templates() {
    let h = Harness::new(false).await;
    h.project("kb").await;
    write(&h.vault.join("kb"), "templates/meeting.md", "---\ntags: [meeting]\nstatus: draft\n---\n# {{title}}\n\nDate: {{date}}\n\n## Notes\n");
    let (status, spec) = h
        .send(
            "POST",
            "/specs",
            Some(&h.admin),
            Some(json!({"project_id": "kb", "path": "meetings/m1.md", "frontmatter": {"title": "Kickoff", "template": "{{template: meeting}}"}, "content": "Agreed on scope."})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{spec}");
    assert_eq!(spec["frontmatter"], json!({"title": "Kickoff", "tags": ["meeting"], "status": "draft"}));
    let content = spec["content"].as_str().unwrap();
    assert!(content.starts_with("# Kickoff\n\nDate: 20"), "{content}");
    assert!(content.ends_with("## Notes\n\nAgreed on scope."), "{content}");

    let (status, body) = h
        .send("POST", "/specs", Some(&h.admin), Some(json!({"project_id": "kb", "path": "x.md", "frontmatter": {"title": "X", "tags": ["t"], "template": "nope"}})))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

/// Every route and method, taken from `routes.rs` itself (so routes added later are covered too),
/// rejects requests without a valid token, and those requests change nothing.
#[tokio::test]
async fn nothing_works_without_a_valid_token() {
    let h = Harness::new(false).await;
    let p = h.project("secure").await;
    let pid = p["id"].as_str().unwrap().to_string();
    let (_, task) = h.send("POST", "/tasks", Some(&h.admin), Some(json!({"project_id": "secure", "title": "keep me"}))).await;
    let tid = task["id"].as_str().unwrap().to_string();
    let spec = json!({"project_id": "secure", "path": "keep.md", "content": "body", "frontmatter": {"title": "K", "tags": ["t"]}});
    assert_eq!(h.send("POST", "/specs", Some(&h.admin), Some(spec)).await.0, StatusCode::CREATED);
    let token_id = h.send("GET", "/tokens", Some(&h.admin), None).await.1[0]["id"].as_str().unwrap().to_string();

    // Bad credentials: none, wrong scheme, malformed, a well-formed unknown token, the admin
    // token's prefix with a wrong secret, an expired token and a revoked token.
    let expired = h.token(&[Scope::Admin], None).await;
    sqlx::query("UPDATE api_tokens SET expires_at = ? WHERE token_prefix = ?")
        .bind(chrono::Utc::now() - chrono::Duration::seconds(1))
        .bind(&expired[..12])
        .execute(&h.state.pool)
        .await
        .unwrap();
    let revoked = h.token(&[Scope::Admin], None).await;
    assert_eq!(h.send("GET", "/status", Some(&revoked), None).await.0, StatusCode::OK, "valid before revocation (and now cached)");
    let revoked_id: String = sqlx::query_scalar("SELECT id FROM api_tokens WHERE token_prefix = ?").bind(&revoked[..12]).fetch_one(&h.state.pool).await.unwrap();
    assert_eq!(h.send("DELETE", &format!("/tokens/{revoked_id}"), Some(&h.admin), None).await.0, StatusCode::NO_CONTENT);
    let credentials: Vec<Option<String>> = vec![
        None,
        Some(format!("Basic {}", h.admin)),
        Some("Bearer".into()),
        Some("Bearer ".into()),
        Some("Bearer vos_".into()),
        Some(format!("Bearer {}", "vos_".to_string() + &"A".repeat(40))),
        Some(format!("Bearer {}{}", &h.admin[..12], "x".repeat(32))),
        Some(format!("Bearer {}x", h.admin)),
        Some(format!("Bearer {}", &h.admin[..43])),
        Some(format!("Bearer {expired}")),
        Some(format!("Bearer {revoked}")),
    ];

    // Routes and methods straight from the router definition.
    let source = include_str!("../src/routes.rs");
    let route_re = regex::Regex::new(r#"\.route\("([^"]+)",\s*(.+)\)"#).unwrap();
    let method_re = regex::Regex::new(r"\b(get|post|put|patch|delete)\(").unwrap();
    let mut checked = 0;
    for cap in route_re.captures_iter(source) {
        let path = cap[1]
            .replace(":id", if cap[1].starts_with("/tasks") { &tid } else if cap[1].starts_with("/tokens") { &token_id } else { &pid })
            .replace("*path", "keep.md");
        for m in method_re.captures_iter(&cap[2]) {
            let method = m[1].to_uppercase();
            let public = path == "/health";
            for credential in &credentials {
                let mut req = Request::builder().method(method.as_str()).uri(format!("{path}?project_id=secure"));
                if let Some(c) = credential {
                    req = req.header(header::AUTHORIZATION, c);
                }
                let body = json!({"project_id": "secure", "name": "evil", "title": "evil", "query": "body",
                                  "path": "evil.md", "content": "x", "frontmatter": {"title": "E", "tags": ["e"]}});
                let req = req.header(header::CONTENT_TYPE, "application/json").body(Body::from(body.to_string())).unwrap();
                let res = h.app.clone().oneshot(req).await.unwrap();
                if public {
                    assert_eq!(res.status(), StatusCode::OK, "{method} {path}");
                } else {
                    assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{method} {path} with {credential:?}");
                    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
                    let v: Value = serde_json::from_slice(&bytes).unwrap();
                    assert_eq!(v["error"], "Unauthorized", "no data in the body: {v}");
                }
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 25 * credentials.len(), "every route/method was exercised");

    // The health endpoint discloses nothing beyond liveness.
    let (_, health) = h.send("GET", "/health", None, None).await;
    assert_eq!(health.as_object().unwrap().keys().collect::<Vec<_>>(), vec!["status", "timestamp"]);

    // Nothing changed.
    let (_, projects) = h.send("GET", "/projects", Some(&h.admin), None).await;
    assert_eq!(projects.as_array().unwrap().len(), 1);
    assert!(!h.vault.join("evil").exists());
    assert_eq!(h.send("GET", &format!("/tasks/{tid}"), Some(&h.admin), None).await.0, StatusCode::OK);
    let (_, tasks) = h.send("GET", "/tasks", Some(&h.admin), None).await;
    assert_eq!(tasks.as_array().unwrap().len(), 1);
    assert!(h.vault.join("secure/keep.md").exists());
    assert!(!h.vault.join("secure/evil.md").exists());
    assert!(h.chunk_count(&pid).await > 0);
    let tokens: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM api_tokens").fetch_one(&h.state.pool).await.unwrap();
    assert_eq!(tokens, 2, "admin + expired; nothing revoked or added");

    // Unknown paths and wrong methods reveal nothing either.
    assert_eq!(h.send("GET", "/admin", None, None).await.0, StatusCode::NOT_FOUND);
    let (status, body) = h.send("PUT", "/tasks", None, None).await;
    assert!(matches!(status, StatusCode::METHOD_NOT_ALLOWED | StatusCode::UNAUTHORIZED), "{status}");
    assert!(body.is_null() || body["error"].is_string());
}
