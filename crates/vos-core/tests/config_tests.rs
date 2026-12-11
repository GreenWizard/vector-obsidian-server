//! Configuration loading: spec defaults, TOML file, environment overrides, validation.

use std::path::PathBuf;

use vos_core::config::{Config, EmbeddingProvider};

#[test]
fn defaults_match_spec() {
    let c = Config::default();
    assert_eq!((c.server.host.as_str(), c.server.port), ("0.0.0.0", 8080));
    assert_eq!(c.database.path, PathBuf::from("/var/lib/vector-obsidian-server/kb.db"));
    assert_eq!(c.embeddings.provider, EmbeddingProvider::Onnx);
    assert_eq!((c.embeddings.dimension, c.embeddings.num_threads), (384, 1));
    assert_eq!((c.ingest.chunk_target_tokens, c.ingest.chunk_overlap_tokens, c.ingest.debounce_ms), (256, 32, 500));
    assert_eq!(c.auth.token_ttl_default_days, 90);
    assert!(c.logging.json);
    c.validate().unwrap();
}

/// One test touches the process environment, so nothing else here can race with it.
#[test]
fn file_env_overrides_and_validation() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("config.toml");
    std::fs::write(&file, "[server]\nport = 9000\n[embeddings]\nprovider = \"hash\"\n").unwrap();

    unsafe { std::env::set_var("VOS_DATABASE__PATH", "/custom/kb.db") };
    let c = Config::load_from(Some(&file)).unwrap();
    assert_eq!(c.server.port, 9000);
    assert_eq!(c.embeddings.provider, EmbeddingProvider::Hash);
    assert_eq!(c.database.path, PathBuf::from("/custom/kb.db"));
    assert_eq!(c.ingest.chunk_target_tokens, 256, "unset keys keep defaults");

    unsafe { std::env::set_var("VOS_EMBEDDINGS__DIMENSION", "768") };
    let err = Config::load_from(Some(&file)).unwrap_err().to_string();
    assert!(err.contains("384"), "{err}");
    unsafe {
        std::env::remove_var("VOS_DATABASE__PATH");
        std::env::remove_var("VOS_EMBEDDINGS__DIMENSION");
    }

    assert!(Config::load_from(Some(&dir.path().join("missing.toml"))).is_err());
}
