//! SigLIP: a vision transformer for pictures and a text transformer for
//! phrases whose outputs live in the same space.
//!
//! Weights use the names of the Hugging Face `SiglipModel` checkpoints.

use candle_core::{D, Module, Result, Tensor};
use candle_nn::{Conv2dConfig, Embedding, LayerNorm, Linear, VarBuilder};
use serde::Deserialize;

/// The part of a Hugging Face `config.json` this model reads.
#[derive(Clone, Debug, Deserialize)]
pub struct Config {
    pub text_config: TowerConfig,
    pub vision_config: TowerConfig,
}

/// One tower of the model.
#[derive(Clone, Debug, Deserialize)]
pub struct TowerConfig {
    #[serde(default = "defaults::hidden")]
    pub hidden_size: usize,
    #[serde(default = "defaults::intermediate")]
    pub intermediate_size: usize,
    #[serde(default = "defaults::heads")]
    pub num_attention_heads: usize,
    #[serde(default = "defaults::layers")]
    pub num_hidden_layers: usize,
    #[serde(default = "defaults::eps")]
    pub layer_norm_eps: f64,
    #[serde(default = "defaults::act")]
    pub hidden_act: String,
    /// Text only: tokens per phrase.
    #[serde(default = "defaults::positions")]
    pub max_position_embeddings: usize,
    /// Text only.
    #[serde(default = "defaults::vocabulary")]
    pub vocab_size: usize,
    /// Vision only: width and height of the input picture.
    #[serde(default = "defaults::image")]
    pub image_size: usize,
    /// Vision only.
    #[serde(default = "defaults::patch")]
    pub patch_size: usize,
    #[serde(default = "defaults::channels")]
    pub num_channels: usize,
}

/// The values of `google/siglip-base-patch16-224`, which configurations may
/// leave out.
mod defaults {
    pub const fn hidden() -> usize {
        768
    }
    pub const fn intermediate() -> usize {
        3072
    }
    pub const fn heads() -> usize {
        12
    }
    pub const fn layers() -> usize {
        12
    }
    pub const fn eps() -> f64 {
        1e-6
    }
    pub fn act() -> String {
        "gelu_pytorch_tanh".into()
    }
    pub const fn positions() -> usize {
        64
    }
    pub const fn vocabulary() -> usize {
        32_000
    }
    pub const fn image() -> usize {
        224
    }
    pub const fn patch() -> usize {
        16
    }
    pub const fn channels() -> usize {
        3
    }
}

fn layer_norm(size: usize, eps: f64, vb: &VarBuilder<'_>) -> Result<LayerNorm> {
    candle_nn::layer_norm(size, eps, vb.clone())
}

struct Attention {
    query: Linear,
    key: Linear,
    value: Linear,
    out: Linear,
    heads: usize,
}

impl Attention {
    fn new(config: &TowerConfig, vb: &VarBuilder<'_>) -> Result<Self> {
        let size = config.hidden_size;
        Ok(Self {
            query: candle_nn::linear(size, size, vb.pp("q_proj"))?,
            key: candle_nn::linear(size, size, vb.pp("k_proj"))?,
            value: candle_nn::linear(size, size, vb.pp("v_proj"))?,
            out: candle_nn::linear(size, size, vb.pp("out_proj"))?,
            heads: config.num_attention_heads,
        })
    }

    /// The attention of `queries` over `keys`, both `(batch, tokens, size)`.
    fn forward(&self, queries: &Tensor, keys: &Tensor) -> Result<Tensor> {
        attend(
            &self.query.forward(queries)?,
            &self.key.forward(keys)?,
            &self.value.forward(keys)?,
            self.heads,
        )
        .and_then(|attended| self.out.forward(&attended))
    }
}

/// Scaled dot-product attention over `heads` heads.
fn attend(query: &Tensor, key: &Tensor, value: &Tensor, heads: usize) -> Result<Tensor> {
    let split = |tensor: &Tensor| -> Result<Tensor> {
        let (batch, tokens, size) = tensor.dims3()?;
        tensor
            .reshape((batch, tokens, heads, size / heads))?
            .transpose(1, 2)?
            .contiguous()
    };
    let (batch, tokens, size) = query.dims3()?;
    let (query, key, value) = (split(query)?, split(key)?, split(value)?);
    #[allow(clippy::cast_precision_loss)]
    let scale = 1.0 / ((size / heads) as f64).sqrt();
    let weights = candle_nn::ops::softmax_last_dim(&(query.matmul(&key.t()?)? * scale)?)?;
    weights
        .matmul(&value)?
        .transpose(1, 2)?
        .reshape((batch, tokens, size))
}

struct Mlp {
    up: Linear,
    down: Linear,
}

impl Mlp {
    fn new(config: &TowerConfig, vb: &VarBuilder<'_>) -> Result<Self> {
        Ok(Self {
            up: candle_nn::linear(config.hidden_size, config.intermediate_size, vb.pp("fc1"))?,
            down: candle_nn::linear(config.intermediate_size, config.hidden_size, vb.pp("fc2"))?,
        })
    }
}

impl Module for Mlp {
    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        // The tanh approximation of GELU, as the model was trained with.
        self.down.forward(&self.up.forward(x)?.gelu()?)
    }
}

struct Layer {
    norm1: LayerNorm,
    attention: Attention,
    norm2: LayerNorm,
    mlp: Mlp,
}

impl Module for Layer {
    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let normed = self.norm1.forward(x)?;
        let x = (x + self.attention.forward(&normed, &normed)?)?;
        &x + self.mlp.forward(&self.norm2.forward(&x)?)?
    }
}

struct Encoder {
    layers: Vec<Layer>,
}

impl Encoder {
    fn new(config: &TowerConfig, vb: &VarBuilder<'_>) -> Result<Self> {
        let layers = (0..config.num_hidden_layers)
            .map(|index| {
                let vb = vb.pp(format!("layers.{index}"));
                Ok(Layer {
                    norm1: layer_norm(
                        config.hidden_size,
                        config.layer_norm_eps,
                        &vb.pp("layer_norm1"),
                    )?,
                    attention: Attention::new(config, &vb.pp("self_attn"))?,
                    norm2: layer_norm(
                        config.hidden_size,
                        config.layer_norm_eps,
                        &vb.pp("layer_norm2"),
                    )?,
                    mlp: Mlp::new(config, &vb.pp("mlp"))?,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self { layers })
    }
}

impl Module for Encoder {
    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        self.layers
            .iter()
            .try_fold(x.clone(), |x, layer| layer.forward(&x))
    }
}

/// Pools patch features into one vector by attending from a learned probe.
struct AttentionPool {
    probe: Tensor,
    attention: Attention,
    norm: LayerNorm,
    mlp: Mlp,
}

impl AttentionPool {
    fn new(config: &TowerConfig, vb: &VarBuilder<'_>) -> Result<Self> {
        let size = config.hidden_size;
        // The pooling attention stores its projections packed together.
        let packed = vb.pp("attention");
        let weight = packed.get((3 * size, size), "in_proj_weight")?;
        let bias = packed.get(3 * size, "in_proj_bias")?;
        let part = |index: usize| -> Result<Linear> {
            Ok(Linear::new(
                weight.narrow(0, index * size, size)?,
                Some(bias.narrow(0, index * size, size)?),
            ))
        };
        Ok(Self {
            probe: vb.get((1, 1, size), "probe")?,
            attention: Attention {
                query: part(0)?,
                key: part(1)?,
                value: part(2)?,
                out: candle_nn::linear(size, size, packed.pp("out_proj"))?,
                heads: config.num_attention_heads,
            },
            norm: layer_norm(size, config.layer_norm_eps, &vb.pp("layernorm"))?,
            mlp: Mlp::new(config, &vb.pp("mlp"))?,
        })
    }
}

impl Module for AttentionPool {
    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let (batch, _, size) = x.dims3()?;
        let probe = self.probe.broadcast_as((batch, 1, size))?;
        let pooled = self.attention.forward(&probe, x)?;
        let pooled = (&pooled + self.mlp.forward(&self.norm.forward(&pooled)?)?)?;
        pooled.squeeze(1)
    }
}

/// Turns pictures into vectors.
pub struct VisionTower {
    patches: candle_nn::Conv2d,
    positions: Tensor,
    encoder: Encoder,
    norm: LayerNorm,
    pool: AttentionPool,
    pub image_size: usize,
}

impl VisionTower {
    pub fn new(config: &TowerConfig, vb: &VarBuilder<'_>) -> Result<Self> {
        let size = config.hidden_size;
        let embeddings = vb.pp("embeddings");
        let count = (config.image_size / config.patch_size).pow(2);
        Ok(Self {
            patches: candle_nn::conv2d(
                config.num_channels,
                size,
                config.patch_size,
                Conv2dConfig {
                    stride: config.patch_size,
                    ..Conv2dConfig::default()
                },
                embeddings.pp("patch_embedding"),
            )?,
            positions: embeddings.get((count, size), "position_embedding.weight")?,
            encoder: Encoder::new(config, &vb.pp("encoder"))?,
            norm: layer_norm(size, config.layer_norm_eps, &vb.pp("post_layernorm"))?,
            pool: AttentionPool::new(config, &vb.pp("head"))?,
            image_size: config.image_size,
        })
    }
}

impl Module for VisionTower {
    /// `(batch, channels, height, width)` pixels in `[-1, 1]` to `(batch, size)`.
    fn forward(&self, pixels: &Tensor) -> Result<Tensor> {
        let x = self
            .patches
            .forward(pixels)?
            .flatten_from(2)?
            .transpose(1, 2)?;
        let x = x.broadcast_add(&self.positions)?;
        let x = self.norm.forward(&self.encoder.forward(&x)?)?;
        self.pool.forward(&x)
    }
}

/// Turns phrases into vectors.
pub struct TextTower {
    tokens: Embedding,
    positions: Tensor,
    encoder: Encoder,
    norm: LayerNorm,
    head: Linear,
    pub length: usize,
}

impl TextTower {
    pub fn new(config: &TowerConfig, vb: &VarBuilder<'_>) -> Result<Self> {
        let size = config.hidden_size;
        let embeddings = vb.pp("embeddings");
        Ok(Self {
            tokens: candle_nn::embedding(
                config.vocab_size,
                size,
                embeddings.pp("token_embedding"),
            )?,
            positions: embeddings.get(
                (config.max_position_embeddings, size),
                "position_embedding.weight",
            )?,
            encoder: Encoder::new(config, &vb.pp("encoder"))?,
            norm: layer_norm(size, config.layer_norm_eps, &vb.pp("final_layer_norm"))?,
            head: candle_nn::linear(size, size, vb.pp("head"))?,
            length: config.max_position_embeddings,
        })
    }
}

impl Module for TextTower {
    /// `(batch, length)` token ids to `(batch, size)`.
    fn forward(&self, ids: &Tensor) -> Result<Tensor> {
        let x = self.tokens.forward(ids)?.broadcast_add(&self.positions)?;
        let x = self.norm.forward(&self.encoder.forward(&x)?)?;
        // The phrase is read at its last position.
        let last = x.dim(1)? - 1;
        self.head.forward(&x.narrow(1, last, 1)?.squeeze(1)?)
    }
}

/// Scales each row to unit length.
pub fn normalize(x: &Tensor) -> Result<Tensor> {
    x.broadcast_div(&x.sqr()?.sum_keepdim(D::Minus1)?.sqrt()?)
}
