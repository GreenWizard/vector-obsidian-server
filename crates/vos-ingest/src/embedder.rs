//! ONNX Runtime embedder for text embeddings.

use vos_core::{EmbeddingService, Result, Error};
use ort::{GraphOptimizationLevel, Session};
use std::path::Path;
use tokenizers::Tokenizer;

/// ONNX Runtime embedder using INT8 quantized models.
pub struct OrtEmbedder {
    session: Session,
    tokenizer: Tokenizer,
    dimension: usize,
}

impl OrtEmbedder {
    /// Create a new embedder from model and tokenizer paths.
    pub fn new(model_path: &Path, tokenizer_path: &Path) -> Result<Self> {
        // Load tokenizer
        let tokenizer = Tokenizer::from_file(tokenizer_path)
            .map_err(|e| Error::Embedding(format!("Failed to load tokenizer: {e}")))?;

        // Create ONNX session
        let session = ort::Session::builder()?
            .with_optimization_level(ort::GraphOptimizationLevel::Level3)?
            .with_intra_threads(1)?
            .commit_from_file(model_path)
            .map_err(|e| Error::Embedding(format!("Failed to load ONNX model: {e}")))?;

        // Get dimension from model output
        let dimension = 384; // Known for paraphrase-multilingual-MiniLM-L6-v2

        Ok(Self {
            session,
            tokenizer,
            dimension,
        })
    }

    /// Generate embedding for a single text.
    pub fn embed(&self, text: &str) -> Result<Vec<f32>> {
        let embeddings = self.embed_batch(&[text])?;
        Ok(embeddings.into_iter().next().unwrap_or_default())
    }

    /// Generate embeddings for multiple texts (batch).
    pub fn embed_batch(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }

        // Tokenize all texts
        let mut all_input_ids = Vec::new();
        let mut all_attention_mask = Vec::new();
        let mut max_len = 0;

        for text in texts {
            let encoding = self.tokenizer
                .encode(text, true)
                .map_err(|e| Error::Embedding(format!("Tokenization failed: {e}")))?;
            
            let input_ids: Vec<i64> = encoding.get_ids().iter().map(|&x| x as i64).collect();
            let attention_mask: Vec<i64> = encoding.get_attention_mask().iter().map(|&x| x as i64).collect();
            
            max_len = max_len.max(input_ids.len());
            all_input_ids.push(input_ids);
            all_attention_mask.push(attention_mask);
        }

        // Pad to max length
        let batch_size = texts.len();
        let mut padded_input_ids = vec![vec![0i64; max_len]; batch_size];
        let mut padded_attention_mask = vec![vec![0i64; max_len]; batch_size];

        for i in 0..batch_size {
            let len = all_input_ids[i].len();
            padded_input_ids[i][..len].copy_from_slice(&all_input_ids[i]);
            padded_attention_mask[i][..len].copy_from_slice(&all_attention_mask[i]);
        }

        // Flatten for ONNX input
        let input_ids_flat: Vec<i64> = padded_input_ids.into_iter().flatten().collect();
        let attention_mask_flat: Vec<i64> = padded_attention_mask.into_iter().flatten().collect();

        // Create input tensors
        let input_ids_tensor = ort::value::Tensor::from_array((
            &[batch_size as i64, max_len as i64],
            input_ids_flat.as_slice(),
        ))?;
        let attention_mask_tensor = ort::value::Tensor::from_array((
            &[batch_size as i64, max_len as i64],
            attention_mask_flat.as_slice(),
        ))?;

        // Run inference
        let outputs = self.session.run(ort::inputs! {
            "input_ids" => input_ids_tensor,
            "attention_mask" => attention_mask_tensor,
        })?;

        // Extract embeddings (assuming mean pooling over last hidden state)
        // The model output is typically (batch_size, seq_len, hidden_dim)
        let embeddings_tensor = outputs["last_hidden_state"]
            .try_extract_tensor::<f32>()?;

        let shape = embeddings_tensor.shape();
        let batch_size = shape[0] as usize;
        let seq_len = shape[1] as usize;
        let hidden_dim = shape[2] as usize;

        let mut results = Vec::with_capacity(batch_size);
        let data = embeddings_tensor.as_slice().unwrap();

        for b in 0..batch_size {
            let mut embedding = vec![0.0f32; hidden_dim];
            let mut valid_tokens = 0;

            for s in 0..seq_len {
                let mask_idx = b * seq_len + s;
                if mask_idx < attention_mask_flat.len() && attention_mask_flat[mask_idx] == 1 {
                    let offset = (b * seq_len + s) * hidden_dim;
                    for d in 0..hidden_dim {
                        embedding[d] += data[offset + d];
                    }
                    valid_tokens += 1;
                }
            }

            if valid_tokens > 0 {
                for d in 0..hidden_dim {
                    embedding[d] /= valid_tokens as f32;
                }
            }

            // L2 normalize
            let norm: f32 = embedding.iter().map(|x| x * x).sum::<f32>().sqrt();
            if norm > 0.0 {
                for d in 0..hidden_dim {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    // These tests require actual model files - skipped in CI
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