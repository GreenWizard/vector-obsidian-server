//! Contract tests for search traits.

use vos_core::models::*;
use vos_core::search::*;
use async_trait::async_trait;

/// Test RRF fusion produces correct ranking.
#[test]
fn rrf_fusion_ranks_correctly() {
    let fusion = RrfFusion::default();

    let chunk1 = Chunk {
        id: "chunk1".to_string(),
        project_id: "proj1".to_string(),
        source_path: "a.md".to_string(),
        source_hash: "h1".to_string(),
        chunk_idx: 0,
        chunk_text: "test".to_string(),
        heading_path: None,
        frontmatter: None,
        tags: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };
    let chunk2 = Chunk {
        id: "chunk2".to_string(),
        project_id: "proj1".to_string(),
        source_path: "a.md".to_string(),
        source_hash: "h1".to_string(),
        chunk_idx: 1,
        chunk_text: "test".to_string(),
        heading_path: None,
        frontmatter: None,
        tags: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };
    let chunk3 = Chunk {
        id: "chunk3".to_string(),
        project_id: "proj1".to_string(),
        source_path: "b.md".to_string(),
        source_hash: "h2".to_string(),
        chunk_idx: 0,
        chunk_text: "test".to_string(),
        heading_path: None,
        frontmatter: None,
        tags: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };

    // chunk1 appears in both vector (rank 1) and BM25 (rank 1) -> highest RRF
    // chunk2 appears only in vector (rank 2)
    // chunk3 appears only in BM25 (rank 2)
    let vector_results = vec![
        ScoredChunk { chunk: chunk1.clone(), score: 0.9, rank: 1 },
        ScoredChunk { chunk: chunk2.clone(), score: 0.8, rank: 2 },
    ];
    let bm25_results = vec![
        ScoredChunk { chunk: chunk1.clone(), score: 0.95, rank: 1 },
        ScoredChunk { chunk: chunk3.clone(), score: 0.85, rank: 2 },
    ];

    let fused = fusion.fuse(vector_results, bm25_results, 60);

    // chunk1 should be first (appears in both)
    assert_eq!(fused[0].chunk.id, "chunk1");
    assert!(fused[0].score > fused[1].score);

    // chunk2 and chunk3 follow (order depends on exact RRF scores)
    let ids: Vec<&str> = fused.iter().map(|c| c.chunk.id.as_str()).collect();
    assert!(ids.contains(&"chunk2"));
    assert!(ids.contains(&"chunk3"));
}

#[test]
fn rrf_fusion_with_empty_results() {
    let fusion = RrfFusion::default();

    let empty: Vec<ScoredChunk> = vec![];
    let results = fusion.fuse(empty.clone(), empty.clone(), 60);
    assert!(results.is_empty());
}

#[test]
fn rrf_fusion_single_source() {
    let fusion = RrfFusion::default();

    let chunk = Chunk {
        id: "chunk1".to_string(),
        project_id: "proj1".to_string(),
        source_path: "a.md".to_string(),
        source_hash: "h1".to_string(),
        chunk_idx: 0,
        chunk_text: "test".to_string(),
        heading_path: None,
        frontmatter: None,
        tags: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };

    let vector_results = vec![ScoredChunk { chunk: chunk.clone(), score: 0.9, rank: 1 }];
    let bm25_results: Vec<ScoredChunk> = vec![];

    let fused = fusion.fuse(vector_results, bm25_results, 60);
    assert_eq!(fused.len(), 1);
    assert_eq!(fused[0].chunk.id, "chunk1");
}

#[test]
fn chunker_trait_exists() {
    // Verify Chunker trait can be implemented
    struct TestChunker;
    #[async_trait::async_trait]
    impl Chunker for TestChunker {
        fn chunk(&self, markdown: &str, _source_path: &str) -> std::result::Result<Vec<ChunkSegment>, vos_core::Error> {
            Ok(vec![ChunkSegment {
                text: markdown.to_string(),
                heading_path: None,
                chunk_idx: 0,
                token_count: markdown.split_whitespace().count(),
            }])
        }
    }

    let chunker = TestChunker;
    let segments = chunker.chunk("# Heading\n\nContent", "test.md").unwrap();
    assert_eq!(segments.len(), 1);
    assert_eq!(segments[0].text, "# Heading\n\nContent");
}

#[test]
fn link_extractor_trait_exists() {
    struct TestExtractor;
    #[async_trait::async_trait]
    impl LinkExtractor for TestExtractor {
        fn extract_links(&self, markdown: &str, _source_path: &str) -> Vec<ExtractedLink> {
            // Simple regex-based extraction for test
            let mut links = Vec::new();
            for (idx, line) in markdown.lines().enumerate() {
                if line.contains("[[") {
                    links.push(ExtractedLink {
                        target_path: "target.md".to_string(),
                        target_heading: None,
                        link_text: None,
                        source_chunk_idx: idx as i32,
                    });
                }
            }
            links
        }
    }

    let extractor = TestExtractor;
    let links = extractor.extract_links("See [[target.md]] for more", "test.md");
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].target_path, "target.md");
}

#[test]
fn embedding_service_trait_exists() {
    struct TestEmbedder;
    #[async_trait::async_trait]
    impl EmbeddingService for TestEmbedder {
        async fn embed(&self, _text: &str) -> std::result::Result<Vec<f32>, vos_core::Error> {
            // Return deterministic fake embedding
            Ok(vec![0.1; 384])
        }
        async fn embed_batch(&self, texts: &[&str]) -> std::result::Result<Vec<Vec<f32>>, vos_core::Error> {
            Ok(texts.iter().map(|_| vec![0.1; 384]).collect())
        }
        fn dimension(&self) -> usize { 384 }
    }

    // Test via block_on
    let rt = tokio::runtime::Runtime::new().unwrap();
    let embedder = TestEmbedder;
    let embedding = rt.block_on(embedder.embed("test")).unwrap();
    assert_eq!(embedding.len(), 384);
    assert_eq!(embedder.dimension(), 384);
}

#[test]
fn search_query_builder_trait_exists() {
    struct TestBuilder;
    #[async_trait::async_trait]
    impl SearchQueryBuilder for TestBuilder {
        fn build_vector_search(&self, _embedding: &[f32], project_ids: &[String], limit: usize) -> String {
            format!("SELECT * FROM chunks_vec WHERE project_id IN ({}) LIMIT {}", project_ids.join(","), limit)
        }
        fn build_bm25_search(&self, query: &str, project_ids: &[String], limit: usize) -> String {
            format!("SELECT * FROM chunks_fts WHERE chunks_fts MATCH '{}' AND project_id IN ({}) LIMIT {}", query, project_ids.join(","), limit)
        }
        fn build_hybrid_search(&self, query: &str, _embedding: &[f32], project_ids: &[String], limit: usize) -> String {
            format!("WITH vec AS ({}), bm25 AS ({}) SELECT * FROM vec UNION SELECT * FROM bm25 LIMIT {}",
                self.build_vector_search(_embedding, project_ids, limit),
                self.build_bm25_search(query, project_ids, limit),
                limit)
        }
    }

    let builder = TestBuilder;
    let sql = builder.build_vector_search(&[0.1; 384], &["proj1".to_string()], 10);
    assert!(sql.contains("chunks_vec"));
    assert!(sql.contains("proj1"));
    assert!(sql.contains("LIMIT 10"));
}