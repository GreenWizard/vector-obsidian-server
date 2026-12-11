-- Initial schema for vector-obsidian-server
-- Based on SPEC.md database schema

-- Projects
CREATE TABLE projects (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL UNIQUE,
    description TEXT,
    vault_path  TEXT NOT NULL,
    created_at  TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    updated_at  TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

-- API Tokens (GLOBAL, optional project restrictions)
CREATE TABLE api_tokens (
    id              TEXT PRIMARY KEY,
    token_hash      TEXT NOT NULL,
    token_prefix    TEXT NOT NULL,
    name            TEXT,
    scopes          TEXT NOT NULL,
    project_ids     TEXT,
    expires_at      TIMESTAMP,
    created_at      TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    last_used_at    TIMESTAMP
);

-- Knowledge Chunks (vector + FTS + metadata)
CREATE TABLE chunks (
    id              TEXT PRIMARY KEY,
    project_id      TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    source_path     TEXT NOT NULL,
    source_hash     TEXT NOT NULL,
    chunk_idx       INTEGER NOT NULL,
    chunk_text      TEXT NOT NULL,
    heading_path    TEXT,
    frontmatter     TEXT,
    tags            TEXT,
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

-- Triggers to keep FTS in sync
CREATE TRIGGER chunks_fts_insert AFTER INSERT ON chunks BEGIN
    INSERT INTO chunks_fts(rowid, chunk_text, heading_path, tags)
    VALUES (new.rowid, new.chunk_text, new.heading_path, new.tags);
END;

CREATE TRIGGER chunks_fts_delete AFTER DELETE ON chunks BEGIN
    INSERT INTO chunks_fts(chunks_fts, rowid, chunk_text, heading_path, tags)
    VALUES ('delete', old.rowid, old.chunk_text, old.heading_path, old.tags);
END;

CREATE TRIGGER chunks_fts_update AFTER UPDATE ON chunks BEGIN
    INSERT INTO chunks_fts(chunks_fts, rowid, chunk_text, heading_path, tags)
    VALUES ('delete', old.rowid, old.chunk_text, old.heading_path, old.tags);
    INSERT INTO chunks_fts(rowid, chunk_text, heading_path, tags)
    VALUES (new.rowid, new.chunk_text, new.heading_path, new.tags);
END;

-- sqlite-vec virtual table (384 dim)
CREATE VIRTUAL TABLE chunks_vec USING vec0(
    embedding FLOAT[384]
);

-- Trigger to keep vec in sync (rowid matches chunks rowid)
CREATE TRIGGER chunks_vec_insert AFTER INSERT ON chunks BEGIN
    INSERT INTO chunks_vec(rowid, embedding)
    VALUES (new.rowid, new.embedding);
END;

CREATE TRIGGER chunks_vec_delete AFTER DELETE ON chunks BEGIN
    DELETE FROM chunks_vec WHERE rowid = old.rowid;
END;

CREATE TRIGGER chunks_vec_update AFTER UPDATE ON chunks BEGIN
    UPDATE chunks_vec SET embedding = new.embedding WHERE rowid = new.rowid;
END;

-- Wikilinks index
CREATE TABLE chunk_links (
    id                  TEXT PRIMARY KEY,
    source_chunk_id     TEXT NOT NULL REFERENCES chunks(id) ON DELETE CASCADE,
    target_path         TEXT NOT NULL,
    target_heading      TEXT,
    link_text           TEXT,
    resolved_chunk_id   TEXT REFERENCES chunks(id),
    created_at          TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX idx_links_source ON chunk_links(source_chunk_id);
CREATE INDEX idx_links_target ON chunk_links(target_path);
CREATE INDEX idx_links_resolved ON chunk_links(resolved_chunk_id);

-- Tasks (human + agent)
CREATE TABLE tasks (
    id              TEXT PRIMARY KEY,
    project_id      TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    title           TEXT NOT NULL,
    description     TEXT,
    status          TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open','in_progress','review','done','blocked')),
    priority        INTEGER DEFAULT 3 CHECK (priority BETWEEN 1 AND 4),
    assignee_type   TEXT CHECK (assignee_type IN ('human','agent')),
    assignee_id     TEXT,
    due_date        TIMESTAMP,
    tags            TEXT,
    metadata        TEXT,
    created_at      TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    updated_at      TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    completed_at    TIMESTAMP
);
CREATE INDEX idx_tasks_project ON tasks(project_id);
CREATE INDEX idx_tasks_assignee ON tasks(assignee_type, assignee_id);
CREATE INDEX idx_tasks_status ON tasks(project_id, status);
CREATE INDEX idx_tasks_updated ON tasks(updated_at);

-- Trigger to set completed_at when status changes to done
CREATE TRIGGER tasks_completed_at AFTER UPDATE ON tasks
WHEN new.status = 'done' AND old.status != 'done' BEGIN
    UPDATE tasks SET completed_at = CURRENT_TIMESTAMP WHERE id = new.id;
END;