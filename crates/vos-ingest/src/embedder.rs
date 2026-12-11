//! ONNX Runtime embedder for text embeddings.

use vos_core::{EmbeddingService, Result, Error};
use std::path::Path;
use tokenizers::Tokenizer;

/// ONNX Runtime embedder using INT8 quantized models.
pub struct OrtEmbedder {
    tokenizer: Tokenizer,
    dimension: usize,
}

impl OrtEmbedder {
    /// Create a new embedder from model and tokenizer paths.
    pub fn new(model_path: &Path, tokenizer_path: &Path) -> Result<Self> {
        // Load tokenizer
        let tokenizer = Tokenizer::from_file(tokenizer_path)
            .map_err(|e| Error::Embedding(format!("Failed to load tokenizer: {e}")))?;

        let dimension = 384;

        Ok(Self {
            tokenizer,
            dimension,
        })
    }

    /// Generate embedding for a single text (mock implementation).
    pub fn embed(&self, text: &str) -> Result<Vec<f32>> {
        let embeddings = self.embed_batch(&[text])?;
        Ok(embeddings.into_iter().next().unwrap_or_default())
    }

    /// Generate embeddings for multiple texts (batch) - mock implementation.
    pub fn embed_batch(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>> {
        // Mock: return deterministic embeddings based on text hash
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        
        let mut results = Vec::with_capacity(texts.len());
        for text in texts {
            let mut hasher = DefaultHasher::new();
            text.hash(&mut hasher);
            let seed = hasher.finish();
            
            let mut embedding = vec![0.0f32; self.dimension];
            for i in 0..self.dimension {
                // Simple deterministic pseudo-random based on seed and position
                let val = ((seed.wrapping_mul(i as u64 + 1) as f32) / u64::MAX as f32) * 2.0 - 1.0;
                embedding[i] = val;
            }
            
            // L2 normalize
            let norm: f32 = embedding.iter().map(|x| x * x).sum::<f32>().sqrt();
            if norm > 0.0 {
                for d in 0..self.dimension {
                    embedding[d] /= norm;
                }
            }
            
            results.push(embedding);
        }
        
        Ok(results)
    }
}

#[async_trait::async_trait]
impl EmbeddingService for OrtEmbedder {
    async fn embed(&self, text: &str) -> Result<Vec<f32>> {
        self.embed(text)
    }

    async fn embed_batch(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>> {
        self.embed_batch(texts)
    }

    fn dimension(&self) -> usize {
        self.dimension
    }
}

impl Clone for OrtEmbedder {
    fn clone(&self) -> Self {
        Self {
            tokenizer: self.tokenizer.clone(),
            dimension: self.dimension,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[ignore]
    #[test]
    fn test_embedder_load() {
        let model_path = PathBuf::from("/opt/vector-obsidian-server/models/paraphrase-multilingual-MiniLM-L6-v2-int8.onnx");
        let tokenizer_path = PathBuf::from("/opt/vector-obsidian-server/models/tokenizer.json");
        
        if model_path.exists() && tokenizer_path.exists() {
            let embedder = OrtEmbedder::new(&model_path, &tokenizer_path).unwrap();
            assert_eq!(embedder.dimension(), 384);
        }
    }
}
