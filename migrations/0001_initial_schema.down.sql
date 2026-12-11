-- Reverts 0001_initial_schema.up.sql.
DROP TABLE IF EXISTS tasks;
DROP TABLE IF EXISTS chunk_links;
DROP TRIGGER IF EXISTS chunks_vec_update;
DROP TRIGGER IF EXISTS chunks_vec_delete;
DROP TRIGGER IF EXISTS chunks_vec_insert;
DROP TABLE IF EXISTS chunks_vec;
DROP TRIGGER IF EXISTS chunks_fts_update;
DROP TRIGGER IF EXISTS chunks_fts_delete;
DROP TRIGGER IF EXISTS chunks_fts_insert;
DROP TABLE IF EXISTS chunks_fts;
DROP TABLE IF EXISTS chunks;
DROP TABLE IF EXISTS api_tokens;
DROP TABLE IF EXISTS projects;
