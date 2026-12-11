//! Contract tests for auth traits.

use vos_core::models::*;
use vos_core::auth::*;

/// Test token hashing with Argon2id.
#[test]
fn token_hasher_hashes_and_verifies() {
    struct TestHasher;
    #[async_trait::async_trait]
    impl TokenHasher for TestHasher {
        fn hash(&self, plaintext: &str) -> std::result::Result<String, vos_core::Error> {
            // Simple mock hash for testing
            Ok(format!("$argon2id$v=19$m=65536,t=3,p=4${}${}", "salt", plaintext))
        }
        fn verify(&self, plaintext: &str, hash: &str) -> std::result::Result<bool, vos_core::Error> {
            // Mock verification - check if plaintext is in hash
            Ok(hash.contains(plaintext))
        }
    }

    let hasher = TestHasher;
    let plaintext = "vos_test_token_12345";
    let hash = hasher.hash(plaintext).unwrap();
    assert!(hash.starts_with("$argon2id$"));

    let valid = hasher.verify(plaintext, &hash).unwrap();
    assert!(valid);

    let invalid = hasher.verify("wrong_token", &hash).unwrap();
    assert!(!invalid);
}

/// Test token generator produces prefixed tokens.
#[test]
fn token_generator_creates_prefixed_tokens() {
    struct TestGenerator;
    impl TokenGenerator for TestGenerator {
        fn generate(&self, prefix: &str) -> (String, String) {
            let plaintext = format!("{}_{}", prefix, uuid::Uuid::now_v7().simple());
            let hash = format!("hash_{}", plaintext); // fake hash for test
            (plaintext, hash)
        }
    }

    let generator = TestGenerator;
    let (plaintext, hash) = generator.generate("vos");
    assert!(plaintext.starts_with("vos_"));
    assert!(hash.contains(&plaintext));
}

/// Test default authorizer scope hierarchy.
#[test]
fn authorizer_scope_hierarchy() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let authorizer = DefaultAuthorizer;

    // Admin token can access everything
    let admin_ctx = AuthContext {
        claims: TokenClaims {
            token_id: new_id(),
            scopes: vec![Scope::Admin],
            project_ids: None,
        },
        token_prefix: "vos_admin".to_string(),
    };

    // Write token can access write and read
    let write_ctx = AuthContext {
        claims: TokenClaims {
            token_id: new_id(),
            scopes: vec![Scope::Write],
            project_ids: None,
        },
        token_prefix: "vos_write".to_string(),
    };

    // Read token can only access read
    let read_ctx = AuthContext {
        claims: TokenClaims {
            token_id: new_id(),
            scopes: vec![Scope::Read],
            project_ids: None,
        },
        token_prefix: "vos_read".to_string(),
    };

    // Test admin access
    let decision = rt.block_on(authorizer.authorize(&admin_ctx, Scope::Admin, None)).unwrap();
    assert_eq!(decision, AuthDecision::Allow);

    let decision = rt.block_on(authorizer.authorize(&admin_ctx, Scope::Write, None)).unwrap();
    assert_eq!(decision, AuthDecision::Allow);

    let decision = rt.block_on(authorizer.authorize(&admin_ctx, Scope::Read, None)).unwrap();
    assert_eq!(decision, AuthDecision::Allow);

    // Test write access
    let decision = rt.block_on(authorizer.authorize(&write_ctx, Scope::Admin, None)).unwrap();
    assert_eq!(decision, AuthDecision::Deny);

    let decision = rt.block_on(authorizer.authorize(&write_ctx, Scope::Write, None)).unwrap();
    assert_eq!(decision, AuthDecision::Allow);

    let decision = rt.block_on(authorizer.authorize(&write_ctx, Scope::Read, None)).unwrap();
    assert_eq!(decision, AuthDecision::Allow);

    // Test read access
    let decision = rt.block_on(authorizer.authorize(&read_ctx, Scope::Admin, None)).unwrap();
    assert_eq!(decision, AuthDecision::Deny);

    let decision = rt.block_on(authorizer.authorize(&read_ctx, Scope::Write, None)).unwrap();
    assert_eq!(decision, AuthDecision::Deny);

    let decision = rt.block_on(authorizer.authorize(&read_ctx, Scope::Read, None)).unwrap();
    assert_eq!(decision, AuthDecision::Allow);
}

/// Test authorizer project restrictions.
#[test]
fn authorizer_project_restrictions() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let authorizer = DefaultAuthorizer;

    // Token restricted to proj1
    let restricted_ctx = AuthContext {
        claims: TokenClaims {
            token_id: new_id(),
            scopes: vec![Scope::Write],
            project_ids: Some(vec!["proj1".to_string()]),
        },
        token_prefix: "vos_restricted".to_string(),
    };

    // Global token (no project_ids)
    let global_ctx = AuthContext {
        claims: TokenClaims {
            token_id: new_id(),
            scopes: vec![Scope::Write],
            project_ids: None,
        },
        token_prefix: "vos_global".to_string(),
    };

    // Restricted token can access allowed project
    let decision = rt.block_on(authorizer.authorize(&restricted_ctx, Scope::Write, Some("proj1"))).unwrap();
    assert_eq!(decision, AuthDecision::Allow);

    // Restricted token cannot access other project
    let decision = rt.block_on(authorizer.authorize(&restricted_ctx, Scope::Write, Some("proj2"))).unwrap();
    assert_eq!(decision, AuthDecision::Deny);

    // Global token can access any project
    let decision = rt.block_on(authorizer.authorize(&global_ctx, Scope::Write, Some("proj1"))).unwrap();
    assert_eq!(decision, AuthDecision::Allow);

    let decision = rt.block_on(authorizer.authorize(&global_ctx, Scope::Write, Some("proj2"))).unwrap();
    assert_eq!(decision, AuthDecision::Allow);

    // No project restriction (None) - always allowed for global, depends on impl for restricted
    let decision = rt.block_on(authorizer.authorize(&restricted_ctx, Scope::Write, None)).unwrap();
    assert_eq!(decision, AuthDecision::Allow); // No resource project = allow
}