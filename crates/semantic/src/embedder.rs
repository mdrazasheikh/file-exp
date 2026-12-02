use crate::{Result, SemanticError};
use candle_core::{DType, Device, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::bert::{BertModel, Config};
use std::path::Path;
use tokenizers::{PaddingParams, PaddingStrategy, Tokenizer, TruncationParams};

/// Default model (user-approved): multilingual, 384-dim, BERT architecture.
pub const MODEL_NAME: &str = "multilingual-e5-small";
const MAX_TOKENS: usize = 512;

/// Sentence embedder: BERT + mean pooling + L2 normalisation (E5 / sentence-transformers
/// style). E5 models expect "query: " / "passage: " prefixes.
pub struct Embedder {
    model: BertModel,
    tokenizer: Tokenizer,
    device: Device,
    dims: usize,
    name: String,
}

fn model_err(e: impl std::fmt::Display) -> SemanticError {
    SemanticError::Model(e.to_string())
}

impl Embedder {
    /// Load `config.json`, `tokenizer.json` and `model.safetensors` from `dir`. Local files
    /// only — this never touches the network.
    pub fn load(dir: &Path, name: &str) -> Result<Embedder> {
        let read = |f: &str| {
            std::fs::read(dir.join(f))
                .map_err(|e| model_err(format!("{}: {e}", dir.join(f).display())))
        };
        let config: Config = serde_json::from_slice(&read("config.json")?).map_err(model_err)?;
        let mut tokenizer = Tokenizer::from_bytes(read("tokenizer.json")?).map_err(model_err)?;
        let pad_id = tokenizer
            .token_to_id("<pad>")
            .or_else(|| tokenizer.token_to_id("[PAD]"))
            .unwrap_or(0);
        tokenizer.with_padding(Some(PaddingParams {
            strategy: PaddingStrategy::BatchLongest,
            pad_id,
            ..Default::default()
        }));
        tokenizer
            .with_truncation(Some(TruncationParams {
                max_length: MAX_TOKENS,
                ..Default::default()
            }))
            .map_err(model_err)?;
        let device = pick_device();
        // f32 everywhere: candle's BERT builds the attention mask as (1 - mask) * f32::MIN,
        // which is 0 * -inf = NaN in f16.
        let dtype = DType::F32;
        let weights = read("model.safetensors")?;
        // Buffered (not mmapped) loading keeps this crate free of `unsafe`.
        let vb = VarBuilder::from_buffered_safetensors(weights, dtype, &device)?;
        let model = BertModel::load(vb, &config)?;
        tracing::info!(model = name, device = ?device, "embedding model loaded");
        let e = Embedder {
            model,
            tokenizer,
            device,
            dims: config.hidden_size,
            name: name.to_string(),
        };
        // Warm-up: the first GPU run compiles shaders (~10 s); do it now, not on a query.
        e.embed_query("warm up")?;
        Ok(e)
    }

    pub fn dims(&self) -> usize {
        self.dims
    }

    pub fn model_name(&self) -> &str {
        &self.name
    }

    pub fn device_name(&self) -> &'static str {
        if self.device.is_metal() {
            "Metal GPU"
        } else {
            "CPU"
        }
    }

    pub fn embed_query(&self, q: &str) -> Result<Vec<f32>> {
        let mut v = self.embed(&[format!("query: {q}")])?;
        Ok(v.pop().unwrap_or_default())
    }

    /// Embed documents/names (adds the E5 "passage: " prefix).
    pub fn embed_passages(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let texts: Vec<String> = texts.iter().map(|t| format!("passage: {t}")).collect();
        self.embed(&texts)
    }

    /// Raw embedding of already-prefixed texts: unit-length vectors.
    pub fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(vec![]);
        }
        let enc = self
            .tokenizer
            .encode_batch(texts.to_vec(), true)
            .map_err(model_err)?;
        let len = enc.first().map_or(0, |e| e.get_ids().len());
        let b = enc.len();
        let mut ids = Vec::with_capacity(b * len);
        let mut mask = Vec::with_capacity(b * len);
        for e in &enc {
            ids.extend_from_slice(e.get_ids());
            mask.extend_from_slice(e.get_attention_mask());
        }
        let ids = Tensor::from_vec(ids, (b, len), &self.device)?;
        let mask = Tensor::from_vec(mask, (b, len), &self.device)?;
        let types = ids.zeros_like()?;
        let hidden = self
            .model
            .forward(&ids, &types, Some(&mask))?
            .to_dtype(DType::F32)?; // (b, len, h); pool in f32
        // Mean pooling over real (non-padding) tokens.
        let m = mask.to_dtype(DType::F32)?.unsqueeze(2)?; // (b, len, 1)
        let summed = hidden.broadcast_mul(&m)?.sum(1)?; // (b, h)
        let counts = m.sum(1)?.clamp(1e-9, f64::MAX)?; // (b, 1)
        let pooled = summed.broadcast_div(&counts)?;
        let norm = pooled
            .sqr()?
            .sum_keepdim(1)?
            .sqrt()?
            .clamp(1e-12, f64::MAX)?;
        let out = pooled.broadcast_div(&norm)?.to_vec2::<f32>()?;
        if out.iter().flatten().any(|x| !x.is_finite()) {
            return Err(model_err("model produced non-finite values"));
        }
        Ok(out)
    }
}

fn pick_device() -> Device {
    if std::env::var("OE_DEVICE").as_deref() == Ok("cpu") {
        return Device::Cpu;
    }
    Device::new_metal(0).unwrap_or(Device::Cpu)
}
