//! Contract tests for repository traits.
//!
//! These tests define the expected behavior of repository implementations.
//! They will be run against the SQLx implementation in vos-api.

use vos_core::models::*;
use vos_core::repositories::*;
use vos_core::services::IngestionService;
use async_trait::async_trait;

/// Test suite for ProjectRepository implementations.
pub async fn test_project_repository(repo: &dyn ProjectRepository) {
    let project = Project {
        id: new_id(),
        name: "test-project".to_string(),
        description: Some("Test".to_string()),
        vault_path: "/vault/test-project".to_string(),
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };

    // Create
    let created = repo.create(&project).await.unwrap();
    assert_eq!(created.id, project.id);
    assert_eq!(created.name, project.name);

    // Get
    let fetched = repo.get(&project.id).await.unwrap();
    assert!(fetched.is_some());
    assert_eq!(fetched.unwrap().name, "test-project");

    // List
    let list = repo.list().await.unwrap();
    assert!(!list.is_empty());

    // Update vault path
    let updated = repo.update_vault_path(&project.id, "/vault/new-path").await.unwrap();
    assert!(updated.is_some());
    assert_eq!(updated.unwrap().vault_path, "/vault/new-path");

    // Delete
    let deleted = repo.delete(&project.id).await.unwrap();
    assert!(deleted);

    let not_found = repo.get(&project.id).await.unwrap();
    assert!(not_found.is_none());
}

/// Test suite for TokenRepository implementations.
pub async fn test_token_repository(repo: &dyn TokenRepository) {
    let token = ApiToken {
        id: new_id(),
        token_hash: "hash123".to_string(),
        token_prefix: "vos_abc123".to_string(),
        name: Some("test-token".to_string()),
        scopes: r#"["write"]"#.to_string(),
        project_ids: None,
        expires_at: Some(chrono::Utc::now() + chrono::Duration::days(90)),
        created_at: chrono::Utc::now(),
        last_used_at: None,
    };

    // Create
    let created = repo.create(&token).await.unwrap();
    assert_eq!(created.token_prefix, "vos_abc123");

    // Get by prefix
    let by_prefix = repo.get_by_prefix("vos_abc123").await.unwrap();
    assert!(by_prefix.is_some());
    assert_eq!(by_prefix.unwrap().id, token.id);

    // Get by ID
    let by_id = repo.get_by_id(&token.id).await.unwrap();
    assert!(by_id.is_some());

    // List
    let list = repo.list().await.unwrap();
    assert!(!list.is_empty());

    // Update last used
    repo.update_last_used(&token.id).await.unwrap();

    // Delete
    let deleted = repo.delete(&token.id).await.unwrap();
    assert!(deleted);
}

/// Test suite for ChunkRepository implementations.
pub async fn test_chunk_repository(repo: &dyn ChunkRepository) {
    let project_id = new_id();
    let chunks = vec![
        Chunk {
            id: new_id(),
            project_id: project_id.clone(),
            source_path: "notes/a.md".to_string(),
            source_hash: "hash1".to_string(),
            chunk_idx: 0,
            chunk_text: "First chunk".to_string(),
            heading_path: Some("## Intro".to_string()),
            frontmatter: None,
            tags: Some(r#"["intro"]"#.to_string()),
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        },
        Chunk {
            id: new_id(),
            project_id: project_id.clone(),
            source_path: "notes/a.md".to_string(),
            source_hash: "hash1".to_string(),
            chunk_idx: 1,
            chunk_text: "Second chunk".to_string(),
            heading_path: Some("## Details".to_string()),
            frontmatter: None,
            tags: Some(r#"["details"]"#.to_string()),
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        },
    ];

    // Upsert batch
    let count = repo.upsert_batch(&chunks).await.unwrap();
    assert_eq!(count, 2);

    // Get by ID
    let chunk = repo.get(&chunks[0].id).await.unwrap();
    assert!(chunk.is_some());
    assert_eq!(chunk.unwrap().chunk_idx, 0);

    // List by project
    let listed = repo.list_by_project(&project_id, 10, 0).await.unwrap();
    assert_eq!(listed.len(), 2);

    // Count by project
    let cnt = repo.count_by_project(&project_id).await.unwrap();
    assert_eq!(cnt, 2);

    // Delete by source
    let deleted = repo.delete_by_source(&project_id, "notes/a.md").await.unwrap();
    assert_eq!(deleted, 2);

    let after_delete = repo.list_by_project(&project_id, 10, 0).await.unwrap();
    assert!(after_delete.is_empty());
}

/// Test suite for ChunkLinkRepository implementations.
pub async fn test_chunk_link_repository(repo: &dyn ChunkLinkRepository) {
    let link = ChunkLink {
        id: new_id(),
        source_chunk_id: new_id(),
        target_path: "other.md".to_string(),
        target_heading: Some("## Section".to_string()),
        link_text: Some("Other Section".to_string()),
        resolved_chunk_id: None,
        created_at: chrono::Utc::now(),
    };

    // Upsert
    let created = repo.upsert(&link).await.unwrap();
    assert_eq!(created.target_path, "other.md");

    // Get by source chunk
    let links = repo.get_by_source_chunk(&link.source_chunk_id).await.unwrap();
    assert_eq!(links.len(), 1);

    // Get by target path
    let by_target = repo.get_by_target_path("test-project", "other.md").await.unwrap();
    assert_eq!(by_target.len(), 1);

    // Delete by source chunk
    let deleted = repo.delete_by_source_chunk(&link.source_chunk_id).await.unwrap();
    assert_eq!(deleted, 1);
}

/// Test suite for TaskRepository implementations.
pub async fn test_task_repository(repo: &dyn TaskRepository) {
    let task = Task {
        id: new_id(),
        project_id: new_id(),
        title: "Test Task".to_string(),
        description: Some("Description".to_string()),
        status: TaskStatus::Open.as_str().to_string(),
        priority: TaskPriority::MEDIUM.0,
        assignee_type: Some(AssigneeType::Agent.as_str().to_string()),
        assignee_id: Some("agent_001".to_string()),
        due_date: Some(chrono::Utc::now() + chrono::Duration::days(7)),
        tags: Some(r#"["test"]"#.to_string()),
        metadata: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        completed_at: None,
    };

    // Create
    let created = repo.create(&task).await.unwrap();
    assert_eq!(created.title, "Test Task");

    // Get
    let fetched = repo.get(&task.id).await.unwrap();
    assert!(fetched.is_some());

    // Update
    let mut updated = fetched.unwrap();
    updated.status = TaskStatus::InProgress.as_str().to_string();
    let saved = repo.update(&updated).await.unwrap();
    assert_eq!(saved.status, "in_progress");

    // List with filters
    let filters = TaskFilters {
        project_ids: Some(vec![task.project_id.clone()]),
        assignee_type: Some(AssigneeType::Agent),
        assignee_id: Some("agent_001".to_string()),
        status: Some(TaskStatus::InProgress),
        tags: None,
        since: None,
    };
    let listed = repo.list(&filters, 10, 0).await.unwrap();
    assert_eq!(listed.len(), 1);

    // Poll by assignee
    let polled = repo.list_by_assignee(AssigneeType::Agent, "agent_001", None, 10).await.unwrap();
    assert_eq!(polled.len(), 1);

    // Delete
    let deleted = repo.delete(&task.id).await.unwrap();
    assert!(deleted);
}

/// Test suite for SearchRepository implementations.
pub async fn test_search_repository(repo: &dyn SearchRepository, _ingest: &dyn IngestionService) {
    // This test requires a populated index - run after ingestion tests
    let request = SearchRequest {
        query: "test query".to_string(),
        project_ids: None,
        limit: Some(10),
    };

    let claims = TokenClaims {
        token_id: new_id(),
        scopes: vec![Scope::Read],
        project_ids: None, // global
    };

    let result = repo.search(&request, &claims).await.unwrap();
    assert!(result.query_time_ms > 0);
    // Results may be empty if no data indexed
}

/// Test suite for SpecRepository implementations.
pub async fn test_spec_repository(repo: &dyn SpecRepository) {
    let project_id = new_id();
    let request = CreateSpecRequest {
        project_id: project_id.clone(),
        path: "notes/test.md".to_string(),
        content: "# Test\n\nContent".to_string(),
        frontmatter: Some(serde_json::json!({
            "title": "Test",
            "tags": ["test"]
        })),
    };

    // Create
    let created = repo.create(&request).await.unwrap();
    assert_eq!(created.path, "notes/test.md");
    assert!(created.content.contains("Test"));
    assert!(created.frontmatter.is_some());

    // Get
    let fetched = repo.get(&project_id, "notes/test.md").await.unwrap();
    assert!(fetched.is_some());

    // Update
    let updated = repo.update(&project_id, "notes/test.md", &UpdateSpecRequest {
        content: Some("# Test\n\nUpdated content".to_string()),
        frontmatter: None,
    }).await.unwrap();
    assert!(updated.content.contains("Updated"));

    // List
    let listed = repo.list(&project_id, None).await.unwrap();
    assert!(!listed.is_empty());

    // Delete
    let deleted = repo.delete(&project_id, "notes/test.md").await.unwrap();
    assert!(deleted);

    let not_found = repo.get(&project_id, "notes/test.md").await.unwrap();
    assert!(not_found.is_none());
}

/// Test suite for AttachmentRepository implementations.
pub async fn test_attachment_repository(repo: &dyn AttachmentRepository) {
    let project_id = new_id();
    let content = b"fake image data";
    let path = "attachments/test.png";

    // Upload
    let meta = repo.upload(&project_id, path, content, Some("image/png")).await.unwrap();
    assert_eq!(meta.path, path);
    assert_eq!(meta.size, content.len() as u64);
    assert_eq!(meta.mime_type, Some("image/png".to_string()));

    // Download
    let downloaded = repo.download(&project_id, path).await.unwrap();
    assert!(downloaded.is_some());
    assert_eq!(downloaded.unwrap(), content);

    // Get meta
    let meta = repo.get_meta(&project_id, path).await.unwrap();
    assert!(meta.is_some());

    // List
    let listed = repo.list(&project_id, None).await.unwrap();
    assert!(!listed.is_empty());

    // Delete
    let deleted = repo.delete(&project_id, path).await.unwrap();
    assert!(deleted);

    let not_found = repo.download(&project_id, path).await.unwrap();
    assert!(not_found.is_none());
}