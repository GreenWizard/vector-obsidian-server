//! Contract tests for vos-core models.
//!
//! These tests verify that data models conform to the SPEC.md requirements.

use vos_core::models::*;

#[test]
fn project_model_has_required_fields() {
    let project = Project {
        id: new_id(),
        name: "test-project".to_string(),
        description: Some("A test project".to_string()),
        vault_path: "/vault/test-project".to_string(),
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };

    assert!(!project.id.is_empty());
    assert_eq!(project.name, "test-project");
    assert!(project.vault_path.starts_with("/vault/"));
}

#[test]
fn project_ulid_is_time_sortable() {
    let id1 = new_id();
    std::thread::sleep(std::time::Duration::from_millis(2));
    let id2 = new_id();

    // ULIDs are lexicographically sortable by time
    assert!(id1 < id2);
}

#[test]
fn api_token_has_required_fields() {
    let token = ApiToken {
        id: new_id(),
        token_hash: "$argon2id$v=19$m=65536,t=3,p=4$...".to_string(),
        token_prefix: "vos_abc123".to_string(),
        name: Some("pi-agent".to_string()),
        scopes: r#"["write"]"#.to_string(),
        project_ids: None, // global
        expires_at: Some(chrono::Utc::now() + chrono::Duration::days(90)),
        created_at: chrono::Utc::now(),
        last_used_at: None,
    };

    assert!(token.token_prefix.starts_with("vos_"));
    assert!(token.scopes.contains("write"));
    assert!(token.project_ids.is_none()); // global token
}

#[test]
fn token_scopes_are_valid() {
    let scopes = vec![Scope::Read, Scope::Write, Scope::Admin];
    let json = serde_json::to_string(&scopes).unwrap();
    assert_eq!(json, r#"["read","write","admin"]"#);
}

#[test]
fn token_scope_from_str() {
    assert_eq!(Scope::from_str("read"), Some(Scope::Read));
    assert_eq!(Scope::from_str("write"), Some(Scope::Write));
    assert_eq!(Scope::from_str("admin"), Some(Scope::Admin));
    assert_eq!(Scope::from_str("invalid"), None);
}

#[test]
fn chunk_model_has_vector_fields() {
    let chunk = Chunk {
        id: new_id(),
        project_id: new_id(),
        source_path: "notes/decision.md".to_string(),
        source_hash: "sha256:...".to_string(),
        chunk_idx: 0,
        chunk_text: "This is chunk content".to_string(),
        heading_path: Some("## Architecture > ### Database".to_string()),
        frontmatter: Some(r#"{"title":"Test","tags":["arch"]}"#.to_string()),
        tags: Some(r#"["arch","decision"]"#.to_string()),
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };

    assert_eq!(chunk.chunk_idx, 0);
    assert!(chunk.heading_path.is_some());
    assert!(chunk.frontmatter.is_some());
    assert!(chunk.tags.is_some());
}

#[test]
fn chunk_link_model_has_required_fields() {
    let link = ChunkLink {
        id: new_id(),
        source_chunk_id: new_id(),
        target_path: "architecture/database.md".to_string(),
        target_heading: Some("## Schema".to_string()),
        link_text: Some("database schema".to_string()),
        resolved_chunk_id: None,
        created_at: chrono::Utc::now(),
    };

    assert!(!link.target_path.is_empty());
    assert!(link.target_heading.is_some());
    assert!(link.link_text.is_some());
}

#[test]
fn task_model_has_all_fields() {
    let task = Task {
        id: new_id(),
        project_id: new_id(),
        title: "Implement search".to_string(),
        description: Some("Add hybrid search".to_string()),
        status: TaskStatus::InProgress.as_str().to_string(),
        priority: TaskPriority::HIGH.0,
        assignee_type: Some(AssigneeType::Agent.as_str().to_string()),
        assignee_id: Some("agent_pi_001".to_string()),
        due_date: Some(chrono::Utc::now() + chrono::Duration::days(7)),
        tags: Some(r#"["search","backend"]"#.to_string()),
        metadata: Some(r#"{"pr":123}"#.to_string()),
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        completed_at: None,
    };

    assert_eq!(task.status, "in_progress");
    assert_eq!(task.priority, 1);
    assert_eq!(task.assignee_type.as_deref(), Some("agent"));
    assert_eq!(task.assignee_id.as_deref(), Some("agent_pi_001"));
}

#[test]
fn task_status_enum_values() {
    assert_eq!(TaskStatus::Open.as_str(), "open");
    assert_eq!(TaskStatus::InProgress.as_str(), "in_progress");
    assert_eq!(TaskStatus::Review.as_str(), "review");
    assert_eq!(TaskStatus::Done.as_str(), "done");
    assert_eq!(TaskStatus::Blocked.as_str(), "blocked");
}

#[test]
fn task_priority_bounds() {
    assert!(TaskPriority::new(1).is_some());
    assert!(TaskPriority::new(2).is_some());
    assert!(TaskPriority::new(3).is_some());
    assert!(TaskPriority::new(4).is_some());
    assert!(TaskPriority::new(0).is_none());
    assert!(TaskPriority::new(5).is_none());
}

#[test]
fn assignee_type_values() {
    assert_eq!(AssigneeType::Human.as_str(), "human");
    assert_eq!(AssigneeType::Agent.as_str(), "agent");
}

#[test]
fn spec_model_has_required_fields() {
    let spec = Spec {
        project_id: new_id(),
        path: "decisions/redis.md".to_string(),
        content: "# Redis Config\n\nUse allkeys-lru".to_string(),
        frontmatter: Some(serde_json::json!({
            "title": "Redis Config",
            "tags": ["redis", "config"]
        })),
    };

    assert!(spec.path.ends_with(".md"));
    assert!(!spec.content.is_empty());
}

#[test]
fn frontmatter_validation_requires_title_and_tags() {
    let valid = Frontmatter {
        title: "Test".to_string(),
        tags: vec!["tag1".to_string()],
        ..Default::default()
    };
    assert!(valid.validate().is_ok());

    let missing_title = Frontmatter {
        title: "".to_string(),
        tags: vec!["tag1".to_string()],
        ..Default::default()
    };
    assert!(missing_title.validate().is_err());

    let missing_tags = Frontmatter {
        title: "Test".to_string(),
        tags: vec![],
        ..Default::default()
    };
    assert!(missing_tags.validate().is_err());
}

#[test]
fn search_request_model() {
    let req = SearchRequest {
        query: "redis config".to_string(),
        project_ids: Some(vec!["proj1".to_string()]),
        limit: Some(10),
    };

    assert_eq!(req.query, "redis config");
    assert_eq!(req.project_ids.as_ref().unwrap().len(), 1);
    assert_eq!(req.limit, Some(10));
}

#[test]
fn search_response_model() {
    let resp = SearchResponse {
        results: vec![SearchResult {
            chunk_id: new_id(),
            project_id: new_id(),
            source_path: "notes/decision.md".to_string(),
            heading_path: Some("## Config".to_string()),
            chunk_text: "Use allkeys-lru".to_string(),
            score: 0.95,
            chunk_idx: 0,
            tags: Some(vec!["redis".to_string()]),
        }],
        total: 1,
        query_time_ms: 15,
    };

    assert_eq!(resp.results.len(), 1);
    assert_eq!(resp.total, 1);
    assert!(resp.query_time_ms > 0);
}

#[test]
fn task_filters_model() {
    let filters = TaskFilters {
        project_ids: Some(vec!["proj1".to_string()]),
        assignee_type: Some(AssigneeType::Agent),
        assignee_id: Some("agent_001".to_string()),
        status: Some(TaskStatus::Open),
        tags: Some(vec!["backend".to_string()]),
        since: Some(chrono::Utc::now() - chrono::Duration::hours(24)),
    };

    assert!(filters.project_ids.is_some());
    assert_eq!(filters.assignee_type, Some(AssigneeType::Agent));
    assert_eq!(filters.status, Some(TaskStatus::Open));
}

#[test]
fn attachment_meta_model() {
    let meta = AttachmentMeta {
        project_id: new_id(),
        path: "attachments/diagram.png".to_string(),
        size: 1024 * 1024,
        mime_type: Some("image/png".to_string()),
        modified_at: chrono::Utc::now(),
    };

    assert!(meta.path.starts_with("attachments/"));
    assert_eq!(meta.mime_type.as_deref(), Some("image/png"));
}

#[test]
fn status_response_model() {
    let status = StatusResponse {
        version: "0.1.0".to_string(),
        uptime_seconds: 3600,
        total_projects: 2,
        total_chunks: 1500,
        total_tasks: 42,
        queue_depth: 0,
        db_size_bytes: 50 * 1024 * 1024,
    };

    assert_eq!(status.version, "0.1.0");
    assert!(status.total_chunks > 0);
}

#[test]
fn health_response_model() {
    let health = HealthResponse {
        status: "ok".to_string(),
        timestamp: chrono::Utc::now(),
    };

    assert_eq!(health.status, "ok");
}