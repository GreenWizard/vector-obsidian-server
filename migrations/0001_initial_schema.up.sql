-- Initial schema for vector-obsidian-server (see SPEC.md §4).
-- Requires the sqlite-vec extension (registered by the server before connecting).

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
    token_prefix    TEXT NOT NULL UNIQUE,
    name            TEXT,
    scopes          TEXT NOT NULL,
    project_ids     TEXT,
    expires_at      TIMESTAMP,
    created_at      TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    last_used_at    TIMESTAMP
);

-- Knowledge Chunks (vector + FTS + metadata)
-- `rid` is an explicit INTEGER PRIMARY KEY so the rowid shared with chunks_fts / chunks_vec
-- survives VACUUM (implicit rowids of tables with a TEXT primary key may be renumbered).
CREATE TABLE chunks (
    rid             INTEGER PRIMARY KEY,
    id              TEXT NOT NULL UNIQUE,   -- SHA256(project_id, source_path, chunk_idx, chunk hash)
    project_id      TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    source_path     TEXT NOT NULL,
    note            TEXT NOT NULL,          -- lower-cased file name without .md (wikilink lookup)
    source_hash     TEXT NOT NULL,
    chunk_idx       INTEGER NOT NULL,
    chunk_text      TEXT NOT NULL,
    heading_path    TEXT,
    frontmatter     TEXT,                   -- JSON
    tags            TEXT,                   -- JSON array (frontmatter + inline #tags)
    aliases         TEXT,                   -- JSON array (title + frontmatter aliases), searchable
    embedding       BLOB,                   -- little-endian f32[384]
    created_at      TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
    updated_at      TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX idx_chunks_project ON chunks(project_id);
CREATE INDEX idx_chunks_source ON chunks(project_id, source_path);
CREATE INDEX idx_chunks_updated ON chunks(updated_at);
CREATE INDEX idx_chunks_note ON chunks(project_id, note);

-- FTS5 external-content table, kept in sync by triggers
CREATE VIRTUAL TABLE chunks_fts USING fts5(
    chunk_text, heading_path, tags, aliases,
    content='chunks', content_rowid='rid',
    tokenize='porter unicode61'
);

CREATE TRIGGER chunks_fts_insert AFTER INSERT ON chunks BEGIN
    INSERT INTO chunks_fts(rowid, chunk_text, heading_path, tags, aliases)
    VALUES (new.rid, new.chunk_text, new.heading_path, new.tags, new.aliases);
END;

CREATE TRIGGER chunks_fts_delete AFTER DELETE ON chunks BEGIN
    INSERT INTO chunks_fts(chunks_fts, rowid, chunk_text, heading_path, tags, aliases)
    VALUES ('delete', old.rid, old.chunk_text, old.heading_path, old.tags, old.aliases);
END;

CREATE TRIGGER chunks_fts_update AFTER UPDATE OF chunk_text, heading_path, tags, aliases ON chunks BEGIN
    INSERT INTO chunks_fts(chunks_fts, rowid, chunk_text, heading_path, tags, aliases)
    VALUES ('delete', old.rid, old.chunk_text, old.heading_path, old.tags, old.aliases);
    INSERT INTO chunks_fts(rowid, chunk_text, heading_path, tags, aliases)
    VALUES (new.rid, new.chunk_text, new.heading_path, new.tags, new.aliases);
END;

-- sqlite-vec virtual table (384 dim), rowid = chunks.rid. `project_id` is a partition key, so a
-- KNN query restricted to one project searches only that project's vectors.
CREATE VIRTUAL TABLE chunks_vec USING vec0(
    project_id TEXT PARTITION KEY,
    embedding FLOAT[384]
);

CREATE TRIGGER chunks_vec_insert AFTER INSERT ON chunks
WHEN new.embedding IS NOT NULL BEGIN
    INSERT INTO chunks_vec(rowid, project_id, embedding) VALUES (new.rid, new.project_id, new.embedding);
END;

CREATE TRIGGER chunks_vec_delete AFTER DELETE ON chunks BEGIN
    DELETE FROM chunks_vec WHERE rowid = old.rid;
END;

CREATE TRIGGER chunks_vec_update AFTER UPDATE OF embedding, project_id ON chunks BEGIN
    DELETE FROM chunks_vec WHERE rowid = old.rid;
    INSERT INTO chunks_vec(rowid, project_id, embedding)
    SELECT new.rid, new.project_id, new.embedding WHERE new.embedding IS NOT NULL;
END;

-- Wikilinks and embeds, stored raw and resolved at query time (SPEC q4).
CREATE TABLE chunk_links (
    id                  TEXT PRIMARY KEY,
    source_chunk_id     TEXT NOT NULL REFERENCES chunks(id) ON DELETE CASCADE,
    target_path         TEXT NOT NULL,
    target_heading      TEXT,
    link_text           TEXT,
    embed               INTEGER NOT NULL DEFAULT 0,   -- 1 for ![[…]]
    created_at          TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX idx_links_source ON chunk_links(source_chunk_id);
CREATE INDEX idx_links_target ON chunk_links(target_path);

-- Tasks (human + agent). completed_at is maintained by the application.
CREATE TABLE tasks (
    id              TEXT PRIMARY KEY,
    project_id      TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    title           TEXT NOT NULL,
    description     TEXT,
    status          TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open','in_progress','review','done','blocked')),
    priority        INTEGER NOT NULL DEFAULT 3 CHECK (priority BETWEEN 1 AND 4),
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
