//! Text embedders.
//!
//! * [`OrtEmbedder`] — ONNX Runtime (sentence-transformers model, mean pooling, L2 norm).
//! * [`HashEmbedder`] — deterministic feature hashing; no model files. Dev/test only.

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;
use tokenizers::{PaddingParams, PaddingStrategy, Tokenizer, TruncationParams};
use vos_core::config::{EmbeddingProvider, EmbeddingsConfig};
use vos_core::{EMBEDDING_DIM, Error, Result};

/// Text embedder.
#[async_trait::async_trait]
pub trait EmbeddingService: Send + Sync {
    /// Embed texts (L2-normalised vectors of [`EmbeddingService::dimension`] floats).
    async fn embed_batch(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>>;

    async fn embed(&self, text: &str) -> Result<Vec<f32>> {
        self.embed_batch(&[text]).await?.pop().ok_or_else(|| Error::Embedding("empty embedding result".into()))
    }

    /// Number of model tokens in `text` (without special tokens); used to size chunks.
    fn count_tokens(&self, text: &str) -> usize;

    fn dimension(&self) -> usize;
}

/// Texts embedded per ONNX Runtime call.
const BATCH_SIZE: usize = 16;

static ORT_ENV: OnceLock<std::result::Result<ort::environment::Environment, String>> = OnceLock::new();

fn ort_environment(dylib: Option<&Path>) -> Result<ort::environment::Environment> {
    ORT_ENV
        .get_or_init(|| {
            let env_path = std::env::var_os("ORT_DYLIB_PATH").filter(|p| !p.is_empty());
            let path = dylib.map(Path::to_path_buf).or(env_path.map(Into::into));
            let builder = match path {
                Some(p) => ort::init_from(&p).map_err(|e| format!("failed to load ONNX Runtime from {}: {e}", p.display()))?,
                None => ort::init(),
            };
            builder.with_name("vos").build().map_err(|e| format!("failed to create ONNX Runtime environment: {e}"))
        })
        .clone()
        .map_err(Error::Embedding)
}

fn ort_err(e: impl std::fmt::Display) -> Error {
    Error::Embedding(format!("ONNX Runtime error: {e}"))
}

struct OrtInner {
    session: Mutex<Session>,
    /// Truncating, padding tokenizer for model input.
    tokenizer: Tokenizer,
    /// Same vocabulary without truncation/padding, for counting.
    counter: Tokenizer,
    input_names: Vec<String>,
    dimension: usize,
}

/// ONNX Runtime embedder for sentence-transformers models exported to ONNX
/// (inputs `input_ids`, `attention_mask`, optional `token_type_ids`; output
/// `last_hidden_state` or `sentence_embedding`).
#[derive(Clone)]
pub struct OrtEmbedder {
    inner: Arc<OrtInner>,
}

impl OrtEmbedder {
    /// Load the model and tokenizer.
    pub fn new(config: &EmbeddingsConfig) -> Result<Self> {
        for (what, p) in [("model", &config.model_path), ("tokenizer", &config.tokenizer_path)] {
            if !p.exists() {
                return Err(Error::Embedding(format!("{what} file not found: {}", p.display())));
            }
        }
        let env = ort_environment(config.ort_dylib_path.as_deref())?;

        let mut counter = Tokenizer::from_file(&config.tokenizer_path)
            .map_err(|e| Error::Embedding(format!("failed to load tokenizer: {e}")))?;
        counter.with_truncation(None).map_err(|e| Error::Embedding(format!("tokenizer truncation: {e}")))?;
        counter.with_padding(None);
        let mut tokenizer = counter.clone();
        let pad_id = ["<pad>", "[PAD]"].iter().find_map(|t| tokenizer.token_to_id(t)).unwrap_or(0);
        let pad_token = tokenizer.id_to_token(pad_id).unwrap_or_else(|| "[PAD]".into());
        tokenizer
            .with_truncation(Some(TruncationParams { max_length: config.max_seq_len.max(8), ..Default::default() }))
            .map_err(|e| Error::Embedding(format!("tokenizer truncation: {e}")))?;
        tokenizer.with_padding(Some(PaddingParams {
            strategy: PaddingStrategy::BatchLongest,
            pad_id,
            pad_token,
            ..Default::default()
        }));

        let session = Session::builder(&env)
            .map_err(ort_err)?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(ort_err)?
            .with_intra_threads(config.num_threads.max(1))
            .map_err(ort_err)?
            .commit_from_file(&config.model_path)
            .map_err(ort_err)?;
        let input_names: Vec<String> = session.inputs().iter().map(|i| i.name().to_string()).collect();

        let embedder = Self {
            inner: Arc::new(OrtInner { session: Mutex::new(session), tokenizer, counter, input_names, dimension: EMBEDDING_DIM }),
        };
        // Fail fast on a model/dimension mismatch instead of at first ingest.
        let probe = embedder.embed_blocking(&["probe".to_string()])?;
        let got = probe.first().map(Vec::len).unwrap_or(0);
        if got != EMBEDDING_DIM {
            return Err(Error::Embedding(format!(
                "model produces {got}-dim embeddings; the database schema stores {EMBEDDING_DIM}-dim vectors"
            )));
        }
        Ok(embedder)
    }

    /// Embed texts synchronously (CPU-bound; call from a blocking thread).
    pub fn embed_blocking(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let mut out = Vec::with_capacity(texts.len());
        for batch in texts.chunks(BATCH_SIZE) {
            out.extend(self.embed_batch_inner(batch)?);
        }
        Ok(out)
    }

    fn embed_batch_inner(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let inner = &self.inner;
        let encodings = inner
            .tokenizer
            .encode_batch(texts.to_vec(), true)
            .map_err(|e| Error::Embedding(format!("tokenization failed: {e}")))?;
        let batch = encodings.len();
        let seq = encodings.iter().map(|e| e.get_ids().len()).max().unwrap_or(0).max(1);

        let mut ids = vec![0i64; batch * seq];
        let mut mask = vec![0i64; batch * seq];
        let mut types = vec![0i64; batch * seq];
        for (b, enc) in encodings.iter().enumerate() {
            for (t, ((&id, &m), &ty)) in
                enc.get_ids().iter().zip(enc.get_attention_mask()).zip(enc.get_type_ids()).enumerate()
            {
                ids[b * seq + t] = id as i64;
                mask[b * seq + t] = m as i64;
                types[b * seq + t] = ty as i64;
            }
        }

        let shape = [batch as i64, seq as i64];
        let mut inputs: Vec<(String, ort::session::SessionInputValue<'_>)> = Vec::new();
        for name in &inner.input_names {
            let data = match name.as_str() {
                "input_ids" => ids.clone(),
                "attention_mask" => mask.clone(),
                "token_type_ids" => types.clone(),
                other => return Err(Error::Embedding(format!("unsupported model input '{other}'"))),
            };
            let tensor = Tensor::from_array((shape, data)).map_err(ort_err)?;
            inputs.push((name.clone(), tensor.into()));
        }

        let mut session = inner.session.lock().map_err(|_| Error::Embedding("ONNX session poisoned".into()))?;
        let outputs = session.run(inputs).map_err(ort_err)?;

        let pooled = if let Some(value) = outputs.get("sentence_embedding") {
            let (shape, data) = value.try_extract_tensor::<f32>().map_err(ort_err)?;
            let dim = *shape.last().unwrap_or(&0) as usize;
            data.chunks(dim.max(1)).map(<[f32]>::to_vec).collect::<Vec<_>>()
        } else {
            let value = outputs
                .get("last_hidden_state")
                .unwrap_or_else(|| &outputs[0]);
            let (shape, data) = value.try_extract_tensor::<f32>().map_err(ort_err)?;
            if shape.len() != 3 {
                return Err(Error::Embedding(format!("unexpected output shape {shape:?}")));
            }
            let (s, d) = (shape[1] as usize, shape[2] as usize);
            (0..batch)
                .map(|b| {
                    let mut acc = vec![0f32; d];
                    let mut count = 0f32;
                    for t in 0..s.min(seq) {
                        if mask[b * seq + t] == 0 {
                            continue;
                        }
                        count += 1.0;
                        let row = &data[(b * s + t) * d..(b * s + t + 1) * d];
                        acc.iter_mut().zip(row).for_each(|(a, v)| *a += v);
                    }
                    acc.iter_mut().for_each(|a| *a /= count.max(1.0));
                    acc
                })
                .collect()
        };
        Ok(pooled.into_iter().map(l2_normalize).collect())
    }
}

#[async_trait::async_trait]
impl EmbeddingService for OrtEmbedder {
    async fn embed_batch(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>> {
        let this = self.clone();
        let owned: Vec<String> = texts.iter().map(|s| s.to_string()).collect();
        tokio::task::spawn_blocking(move || this.embed_blocking(&owned))
            .await
            .map_err(|e| Error::Embedding(format!("embedding task failed: {e}")))?
    }

    fn count_tokens(&self, text: &str) -> usize {
        match self.inner.counter.encode(text, false) {
            Ok(encoding) => encoding.len(),
            Err(_) => text.split_whitespace().count(),
        }
    }

    fn dimension(&self) -> usize {
        self.inner.dimension
    }
}

/// Deterministic feature-hashing embedder (lower-cased word unigrams + character trigrams).
///
/// Texts sharing words get similar vectors, so hybrid search behaves sensibly in tests and
/// local development without model files. Not a semantic model — do not use in production.
#[derive(Debug, Clone)]
pub struct HashEmbedder {
    dimension: usize,
}

impl HashEmbedder {
    pub fn new(dimension: usize) -> Self {
        Self { dimension: dimension.max(1) }
    }

    pub fn embed_sync(&self, text: &str) -> Vec<f32> {
        let mut v = vec![0f32; self.dimension];
        let lower = text.to_lowercase();
        for word in lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
            let (i, sign) = self.bucket(word.as_bytes());
            v[i] += sign;
            let chars: Vec<char> = format!("^{word}$").chars().collect();
            for tri in chars.windows(3) {
                let s: String = tri.iter().collect();
                let (i, sign) = self.bucket(s.as_bytes());
                v[i] += 0.3 * sign;
            }
        }
        l2_normalize(v)
    }

    fn bucket(&self, bytes: &[u8]) -> (usize, f32) {
        // FNV-1a: stable across platforms and releases (unlike DefaultHasher).
        let mut h: u64 = 0xcbf29ce484222325;
        for b in bytes {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        ((h % self.dimension as u64) as usize, if (h >> 63) == 0 { 1.0 } else { -1.0 })
    }
}

#[async_trait::async_trait]
impl EmbeddingService for HashEmbedder {
    async fn embed_batch(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>> {
        Ok(texts.iter().map(|t| self.embed_sync(t)).collect())
    }

    /// Words stand in for tokens.
    fn count_tokens(&self, text: &str) -> usize {
        text.split_whitespace().count()
    }

    fn dimension(&self) -> usize {
        self.dimension
    }
}

/// Build the embedder selected by `embeddings.provider`.
pub fn build_embedder(config: &EmbeddingsConfig) -> Result<Arc<dyn EmbeddingService>> {
    match config.provider {
        EmbeddingProvider::Onnx => Ok(Arc::new(OrtEmbedder::new(config)?)),
        EmbeddingProvider::Hash => {
            tracing::warn!("embeddings.provider = \"hash\": lexical hashing embedder, not for production");
            Ok(Arc::new(HashEmbedder::new(EMBEDDING_DIM)))
        }
    }
}

fn l2_normalize(mut v: Vec<f32>) -> Vec<f32> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        v.iter_mut().for_each(|x| *x /= norm);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cosine(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b).map(|(x, y)| x * y).sum()
    }

    #[test]
    fn hash_embedder_is_deterministic_and_normalized() {
        let e = HashEmbedder::new(384);
        let a = e.embed_sync("SQLite vector search");
        assert_eq!(a.len(), 384);
        assert_eq!(a, e.embed_sync("sqlite VECTOR search"));
        assert!((cosine(&a, &a) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn hash_embedder_similarity_tracks_shared_words() {
        let e = HashEmbedder::new(384);
        let q = e.embed_sync("database schema migration");
        let near = e.embed_sync("the schema migration for the database");
        let far = e.embed_sync("гитара и музыка");
        assert!(cosine(&q, &near) > cosine(&q, &far) + 0.3);
    }

    #[test]
    fn missing_model_is_reported() {
        let cfg = EmbeddingsConfig { model_path: "/nonexistent/model.onnx".into(), ..Default::default() };
        let err = OrtEmbedder::new(&cfg).err().unwrap().to_string();
        assert!(err.contains("model file not found"), "{err}");
    }

    /// Runs only when a real model is available:
    /// `VOS_TEST_MODEL_DIR=/path/with/model.onnx+tokenizer.json ORT_DYLIB_PATH=... cargo test -- --ignored`
    #[test]
    #[ignore]
    fn onnx_embedder_semantic_similarity() {
        let dir = std::path::PathBuf::from(std::env::var("VOS_TEST_MODEL_DIR").expect("VOS_TEST_MODEL_DIR"));
        let cfg = EmbeddingsConfig {
            model_path: dir.join("model.onnx"),
            tokenizer_path: dir.join("tokenizer.json"),
            ..Default::default()
        };
        let e = OrtEmbedder::new(&cfg).unwrap();
        let v = e
            .embed_blocking(&[
                "How do I back up the database?".into(),
                "Резервное копирование базы данных".into(),
                "My favourite pizza topping".into(),
            ])
            .unwrap();
        assert_eq!(v[0].len(), 384);
        assert!(cosine(&v[0], &v[1]) > cosine(&v[0], &v[2]), "cross-lingual similarity should win");
        // the counter is not truncated at max_seq_len, and Russian takes more tokens than words
        let long = "слово ".repeat(1000);
        assert!(e.count_tokens(&long) > cfg.max_seq_len);
        assert!(e.count_tokens("Резервное копирование базы данных") > 4);
    }
}
