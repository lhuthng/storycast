//! [`ChatterboxTurbo`], the top-level TTS pipeline for Chatterbox-Turbo.

use crate::{
    config,
    language_model::KvCacheDevice,
    model::{self, Precision, RestrictedPrecision},
    models::{conditional_decoder, language_model, speech_encoder, token_embedder},
};
use ndarray::{concatenate, prelude::*};
use num_traits::Float;
use ort::{environment::Environment, session::builder::SessionBuilder};
use std::{fmt::Display, fs, num::NonZero, path::Path, sync::Mutex};
use thiserror::Error;
use tokenizers::Tokenizer;
use typed_floats::tf32;

/// Errors that can occur while loading or running [`ChatterboxTurbo`].
#[derive(Debug, Error)]
pub enum Error {
    /// An `ort` error not already covered by [`Error::Model`].
    #[error("An ONNX runtime error occurred: {0}")]
    Onnx(#[from] ort::Error),
    /// Text tokenization failed.
    #[error("A tokenizer error occurred: {0}")]
    Tokenizer(#[from] tokenizers::Error),
    /// Loading or writing audio failed.
    #[error("An audio error occurred: {0}")]
    Audio(#[from] crate::audio::Error),
    /// A filesystem operation failed.
    #[error("An I/O error occurred: {0}")]
    Io(#[from] std::io::Error),
    /// One of the four ONNX components failed to load or run.
    #[error("A model error occurred: {0}")]
    Model(#[from] crate::models::model::Error),
}

static DEFAULT_ENVIRONMENT: Mutex<Option<Environment>> = Mutex::new(None);

/// The ONNX Runtime [`Environment`] used by every `load*` method that doesn't
/// take one. ONNX Runtime allows only one environment per process, so it's
/// built on first use and shared afterwards. Pass it to [`SessionBuilder`]s you
/// build for [`LoadOptions`], so they share the environment too.
///
/// To configure the environment yourself (e.g. environment-wide execution
/// providers or logging), build it with [`ort::init`] **before** calling anything
/// in this crate, and use the `*_with_environment` methods. Once you've built
/// one, this function returns an error, because ONNX Runtime refuses a second
/// environment.
pub fn default_environment() -> Result<Environment, Error> {
    let mut slot = DEFAULT_ENVIRONMENT
        .lock()
        .expect("default environment lock poisoned");
    if let Some(environment) = slot.as_ref() {
        return Ok(environment.clone());
    }
    let environment = ort::init().build()?;
    *slot = Some(environment.clone());
    Ok(environment)
}

/// Factory for lazily constructing `speech_encoder`'s [`SessionBuilder`].
pub struct SpeechEncoderBuilder(
    Box<dyn Fn(&Environment) -> Result<SessionBuilder, ort::Error> + Send + Sync>,
);

impl SpeechEncoderBuilder {
    pub fn new(
        f: impl Fn(&Environment) -> Result<SessionBuilder, ort::Error> + Send + Sync + 'static,
    ) -> Self {
        Self(Box::new(f))
    }
}

impl std::fmt::Debug for SpeechEncoderBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SpeechEncoderBuilder(..)")
    }
}

/// Configures [`ChatterboxTurbo::load_with_options`] (and
/// [`ChatterboxTurbo::load_with_environment_and_options`]): which [`model::Variant`]
/// each of the four components loads, and an optional `ort` [`SessionBuilder`]
/// per component (e.g. to select an execution provider). `S`/`T`/`L`/`C` are
/// the precisions of the speech encoder, token embedder, language model, and
/// conditional decoder respectively.
pub struct LoadOptions<S, T, L, C>
where
    S: Float,
    T: Float,
    L: Float,
    C: Float,
{
    pub speech_encoder: speech_encoder::Metadata<S>,
    pub speech_encoder_session_builder: Option<SessionBuilder>,
    /// Defer loading `speech_encoder` until `prepare_voice`, then drop it immediately.
    pub lazy_speech_encoder: bool,
    pub speech_encoder_builder_fn: Option<SpeechEncoderBuilder>,
    pub token_embedder: token_embedder::Metadata<T>,
    pub token_embedder_session_builder: Option<SessionBuilder>,
    pub language_model: language_model::Metadata<L>,
    pub language_model_session_builder: Option<SessionBuilder>,
    pub language_model_kv_device: KvCacheDevice,
    pub conditional_decoder: conditional_decoder::Metadata<C>,
    pub conditional_decoder_session_builder: Option<SessionBuilder>,
    /// Sample rate (Hz) of the generated waveform.
    pub sample_rate: u32,
    /// Number of KV heads in the language model's attention, for sizing its KV
    /// cache.
    pub num_kv_heads: usize,
    /// Per-head dimension in the language model's attention, for sizing its KV
    /// cache.
    pub head_dim: usize,
}

impl Default for LoadOptions<f32, f32, f32, f32> {
    fn default() -> Self {
        Self {
            speech_encoder: speech_encoder::Metadata {
                variant: model::Variant::<f32>::FP32,
            },
            speech_encoder_session_builder: None,
            lazy_speech_encoder: false,
            speech_encoder_builder_fn: None,
            token_embedder: token_embedder::Metadata {
                variant: model::Variant::<f32>::FP32,
            },
            token_embedder_session_builder: None,
            language_model: language_model::Metadata {
                variant: model::Variant::<f32>::Q4,
            },
            language_model_session_builder: None,
            language_model_kv_device: KvCacheDevice::default(),
            conditional_decoder: conditional_decoder::Metadata {
                variant: model::Variant::<f32>::FP32,
            },
            conditional_decoder_session_builder: None,
            sample_rate: 24000,
            num_kv_heads: 16,
            head_dim: 64,
        }
    }
}

#[cfg(feature = "cuda")]
#[cfg_attr(docsrs, doc(cfg(feature = "cuda")))]
impl LoadOptions<f32, f32, half::f16, f32> {
    /// A preset for running on a CUDA GPU (`device_id`, usually `0`).
    ///
    /// - The language model uses the `q4f16` graph
    ///   ([`model::Variant::<f16>::Q4_FP16`](model::Variant)). Use an fp16
    ///   graph on CUDA: ONNX Runtime's CUDA `GroupQueryAttention` kernel only
    ///   supports fp16/bf16, so with an fp32 graph every layer's attention
    ///   falls back to the CPU and data crosses between the two on every
    ///   generated token.
    /// - The KV cache stays in GPU memory between steps
    ///   ([`KvCacheDevice::Cuda`]).
    /// - The speech encoder and conditional decoder run on CUDA at fp32.
    /// - The token embedder stays on the CPU. It only runs once per request
    ///   (speech tokens are looked up in a table built at load time), so the
    ///   GPU would gain nothing there.
    ///
    /// Uses the crate's [`default_environment`]; see
    /// [`Self::cuda_with_environment`] to supply your own.
    pub fn cuda(device_id: i32) -> Result<Self, Error> {
        Self::cuda_with_environment(&default_environment()?, device_id)
    }

    /// Like [`Self::cuda`], with session builders created from `environment`.
    ///
    /// Each session registers its own execution provider and ignores any set on
    /// `environment`, so this works whether or not the environment already
    /// registers CUDA.
    pub fn cuda_with_environment(environment: &Environment, device_id: i32) -> Result<Self, Error> {
        use ort::session::Session;

        let cuda_builder = || -> Result<SessionBuilder, Error> {
            Ok(Session::builder(environment)?
                .with_no_environment_execution_providers()
                .and_then(|builder| {
                    builder.with_execution_providers([ort::ep::CUDA::default()
                        .with_device_id(device_id)
                        .build()
                        .error_on_failure()])
                })
                .map_err(ort::Error::<()>::from)?)
        };
        let cpu_builder = Session::builder(environment)?
            .with_no_environment_execution_providers()
            .map_err(ort::Error::<()>::from)?;

        Ok(Self {
            speech_encoder: speech_encoder::Metadata {
                variant: model::Variant::<f32>::FP32,
            },
            speech_encoder_session_builder: Some(cuda_builder()?),
            lazy_speech_encoder: false,
            speech_encoder_builder_fn: None,
            token_embedder: token_embedder::Metadata {
                variant: model::Variant::<f32>::FP32,
            },
            token_embedder_session_builder: Some(cpu_builder),
            language_model: language_model::Metadata {
                variant: model::Variant::<half::f16>::Q4_FP16,
            },
            language_model_session_builder: Some(cuda_builder()?),
            language_model_kv_device: KvCacheDevice::Cuda { device_id },
            conditional_decoder: conditional_decoder::Metadata {
                variant: model::Variant::<f32>::FP32,
            },
            conditional_decoder_session_builder: Some(cuda_builder()?),
            sample_rate: 24000,
            num_kv_heads: 16,
            head_dim: 64,
        })
    }
}

/// A reference voice, encoded once by the speech encoder and reusable across
/// any number of [`ChatterboxTurbo::generate_with_voice`] calls.
#[derive(Debug, Clone)]
pub struct VoiceConditioning {
    /// Prepended to the text embeddings before the language model's first step.
    condition_embeddings: ArrayD<f32>,
    /// The reference clip's own speech tokens, prepended in `decode_audio`.
    prompt_token: ArrayD<i64>,
    speaker_embeddings: ArrayD<f32>,
    speaker_features: ArrayD<f32>,
}

/// The full TTS pipeline: text + a reference voice clip to generated speech.
/// Owns one loaded instance of each of the four ONNX components.
#[derive(Debug)]
pub struct ChatterboxTurbo<S, T, L, C>
where
    S: RestrictedPrecision,
    T: RestrictedPrecision,
    L: Precision,
    C: RestrictedPrecision,
{
    tokenizer: Tokenizer,
    environment: Environment,
    speech_encoder_meta: speech_encoder::Metadata<S>,
    speech_encoder_builder_fn: Option<SpeechEncoderBuilder>,
    pub speech_encoder: Option<speech_encoder::Model<S>>,
    pub token_embedder: token_embedder::Model<T>,
    pub language_model: language_model::Model<L>,
    pub conditional_decoder: conditional_decoder::Model<C>,
    pub sample_rate: u32,
    pub num_kv_heads: usize,
    pub head_dim: usize,
}

impl ChatterboxTurbo<f32, f32, f32, f32> {
    /// Loads all four components with the CPU defaults (see
    /// [`LoadOptions::default`]). On a CUDA GPU, use `load_cuda` instead
    /// (`cuda` feature).
    pub fn load() -> Result<Self, Error> {
        Self::load_with_environment(&default_environment()?)
    }

    /// Like [`Self::load`], in a caller-supplied ONNX Runtime [`Environment`].
    pub fn load_with_environment(environment: &Environment) -> Result<Self, Error> {
        Self::load_with_environment_and_options(environment, LoadOptions::default())
    }
}

#[cfg(feature = "cuda")]
#[cfg_attr(docsrs, doc(cfg(feature = "cuda")))]
impl ChatterboxTurbo<f32, f32, half::f16, f32> {
    /// Loads all four components with the [`LoadOptions::cuda`] preset, on CUDA
    /// device `device_id` (usually `0`).
    pub fn load_cuda(device_id: i32) -> Result<Self, Error> {
        Self::load_cuda_with_environment(&default_environment()?, device_id)
    }

    /// Like [`Self::load_cuda`], in a caller-supplied ONNX Runtime
    /// [`Environment`].
    pub fn load_cuda_with_environment(
        environment: &Environment,
        device_id: i32,
    ) -> Result<Self, Error> {
        Self::load_with_environment_and_options(
            environment,
            LoadOptions::cuda_with_environment(environment, device_id)?,
        )
    }
}

impl<S, T, L, C> ChatterboxTurbo<S, T, L, C>
where
    S: RestrictedPrecision,
    T: RestrictedPrecision,
    L: Precision,
    C: RestrictedPrecision,
{
    const START_SPEECH_TOKEN: i64 = 6561;
    const STOP_SPEECH_TOKEN: i64 = 6562;

    /// Loads all four components per `options`, using each component's own
    /// [`SessionBuilder`] when provided, or a default one from the crate's
    /// [`default_environment`] otherwise.
    pub fn load_with_options(options: LoadOptions<S, T, L, C>) -> Result<Self, Error> {
        Self::load_with_environment_and_options(&default_environment()?, options)
    }

    /// Like [`Self::load_with_options`], with components that have no
    /// [`SessionBuilder`] of their own loaded in `environment`.
    pub fn load_with_environment_and_options(
        environment: &Environment,
        options: LoadOptions<S, T, L, C>,
    ) -> Result<Self, Error> {
        let tokenizer = Tokenizer::from_file(
            config::TOKENIZER_PATH
                .read()
                .expect("TOKENIZER_PATH lock poisoned")
                .clone(),
        )?;
        let mut model = Self {
            tokenizer,
            environment: environment.clone(),
            speech_encoder_meta: options.speech_encoder,
            speech_encoder_builder_fn: options.speech_encoder_builder_fn,
            speech_encoder: if options.lazy_speech_encoder {
                None
            } else if let Some(builder) = options.speech_encoder_session_builder {
                Some(speech_encoder::Model::load_with_builder(
                    options.speech_encoder,
                    builder,
                )?)
            } else {
                Some(speech_encoder::Model::load(
                    environment,
                    options.speech_encoder,
                )?)
            },
            token_embedder: if let Some(builder) = options.token_embedder_session_builder {
                token_embedder::Model::load_with_builder(options.token_embedder, builder)?
            } else {
                token_embedder::Model::load(environment, options.token_embedder)?
            },
            language_model: if let Some(builder) = options.language_model_session_builder {
                language_model::Model::load_with_builder(
                    options.language_model_kv_device,
                    options.language_model,
                    builder,
                    options.num_kv_heads,
                    options.head_dim,
                )?
            } else {
                language_model::Model::load(
                    environment,
                    options.language_model_kv_device,
                    options.language_model,
                    options.num_kv_heads,
                    options.head_dim,
                )?
            },
            conditional_decoder: if let Some(builder) = options.conditional_decoder_session_builder
            {
                conditional_decoder::Model::load_with_builder(options.conditional_decoder, builder)?
            } else {
                conditional_decoder::Model::load(environment, options.conditional_decoder)?
            },
            sample_rate: options.sample_rate,
            num_kv_heads: options.num_kv_heads,
            head_dim: options.head_dim,
        };
        model
            .token_embedder
            .build_speech_table((Self::STOP_SPEECH_TOKEN + 1) as usize)?;
        Ok(model)
    }

    /// Decodes, resamples, and encodes a reference clip (any format supported
    /// by the `audio` module) into a reusable [`VoiceConditioning`].
    pub fn prepare_voice(
        &mut self,
        reference_audio_bytes: Vec<u8>,
    ) -> Result<VoiceConditioning, Error> {
        let audio_values = model::from_f32(self.prepare_audio_input(reference_audio_bytes)?);
        let encoding = if let Some(encoder) = self.speech_encoder.as_mut() {
            encoder.encode_reference_audio(audio_values)?
        } else {
            let mut encoder = if let Some(builder_fn) = self.speech_encoder_builder_fn.as_ref() {
                let builder = (builder_fn.0)(&self.environment)?;
                speech_encoder::Model::load_with_builder(self.speech_encoder_meta, builder)?
            } else {
                speech_encoder::Model::load(&self.environment, self.speech_encoder_meta)?
            };
            encoder.encode_reference_audio(audio_values)?
        };
        Ok(VoiceConditioning {
            condition_embeddings: model::to_f32(encoding.condition_embeddings),
            prompt_token: encoding.prompt_token,
            speaker_embeddings: model::to_f32(encoding.speaker_embeddings),
            speaker_features: model::to_f32(encoding.speaker_features),
        })
    }

    /// Like [`Self::prepare_voice`], but reads the reference audio from a file
    /// path.
    pub fn prepare_voice_from_file(
        &mut self,
        reference_audio_path: impl AsRef<Path>,
    ) -> Result<VoiceConditioning, Error> {
        self.prepare_voice(fs::read(reference_audio_path)?)
    }

    fn prepare_audio_input(&self, reference_audio_bytes: Vec<u8>) -> Result<ArrayD<f32>, Error> {
        Ok(crate::audio::load(reference_audio_bytes, self.sample_rate)?)
    }

    fn prepare_text_input(&self, text: &str) -> Result<ArrayD<i64>, Error> {
        let encoding = self.tokenizer.encode(text, true)?;
        let ids: Vec<i64> = encoding.get_ids().iter().map(|&id| id as i64).collect();
        let seq_len = ids.len();
        Ok(Array2::from_shape_vec((1, seq_len), ids)
            .expect("ids length should match shape")
            .into_dyn())
    }

    /// Slices out the last position's logits, applies the repetition penalty
    /// once per unique generated token, then samples using the reference
    /// Turbo settings (temperature, top-k, top-p). Temperature 0 is greedy.
    fn sample_next_token(
        generate_tokens: &[i64],
        logits: ArrayD<f32>,
        options: &GenerateOptions,
        rng: &mut Rng,
    ) -> i64 {
        let mut scores: Vec<f32> = logits.slice(s![.., -1, ..]).iter().copied().collect();
        let vocab = scores.len();
        let penalty: f32 = options.repetition_penalty.into();
        if penalty != 1.0 {
            let mut penalized = vec![false; vocab];
            for &id in generate_tokens {
                if id < 0 || id == Self::START_SPEECH_TOKEN || id == Self::STOP_SPEECH_TOKEN {
                    continue;
                }
                let idx = id as usize;
                if idx < vocab && !penalized[idx] {
                    penalized[idx] = true;
                    let value = scores[idx];
                    scores[idx] = if value < 0.0 {
                        value * penalty
                    } else {
                        value / penalty
                    };
                }
            }
        }
        let start = Self::START_SPEECH_TOKEN as usize;
        let stop = Self::STOP_SPEECH_TOKEN as usize;
        for (idx, score) in scores.iter_mut().enumerate() {
            if idx >= start && idx != stop {
                *score = f32::NEG_INFINITY;
            }
        }
        if vocab == 0 {
            0
        } else if !(options.temperature > 0.0) {
            scores
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| a.total_cmp(b))
                .map(|(idx, _)| idx as i64)
                .expect("row should not be empty")
        } else {
            for score in &mut scores {
                *score /= options.temperature;
            }
            let mut order: Vec<usize> = (0..vocab).collect();
            if options.top_k > 0 && options.top_k < order.len() {
                order.select_nth_unstable_by(options.top_k - 1, |&a, &b| {
                    scores[b].total_cmp(&scores[a])
                });
                order.truncate(options.top_k);
            }
            order.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]));
            let max = scores[order[0]];
            let mut weighted: Vec<(usize, f64)> = order
                .into_iter()
                .map(|idx| (idx, ((scores[idx] - max) as f64).exp()))
                .collect();
            let total: f64 = weighted.iter().map(|(_, weight)| weight).sum();
            if options.top_p < 1.0 {
                let mut cumulative = 0.0;
                let mut keep = weighted.len();
                for (idx, (_, weight)) in weighted.iter().enumerate() {
                    cumulative += weight / total;
                    if cumulative > options.top_p as f64 {
                        keep = idx + 1;
                        break;
                    }
                }
                weighted.truncate(keep);
            }
            let total: f64 = weighted.iter().map(|(_, weight)| weight).sum();
            let draw = rng.next_f64() * total;
            let mut cumulative = 0.0;
            let mut chosen = weighted
                .last()
                .map(|(idx, _)| *idx)
                .expect("order should not be empty");
            for &(idx, weight) in &weighted {
                cumulative += weight;
                if draw < cumulative {
                    chosen = idx;
                    break;
                }
            }
            chosen as i64
        }
    }

    /// Generates speech for `text`, using the voice from
    /// `reference_audio_bytes` (any format supported by the `audio` module).
    /// Returns mono [[`f32`]] samples at `self.sample_rate`.
    pub fn generate(
        &mut self,
        text: &str,
        reference_audio_bytes: Vec<u8>,
        options: GenerateOptions,
    ) -> Result<Vec<f32>, Error> {
        let voice = self.prepare_voice(reference_audio_bytes)?;
        self.generate_with_voice(text, &voice, options)
    }

    /// Generates speech for `text`, using the voice from
    /// `reference_audio_bytes` (any format supported by the `audio` module).
    /// Returns mono [[`f32`]] samples at `self.sample_rate`.
    pub fn generate_with_voice(
        &mut self,
        text: &str,
        voice: &VoiceConditioning,
        options: GenerateOptions,
    ) -> Result<Vec<f32>, Error> {
        let mut input_ids = self.prepare_text_input(text)?;

        let mut generate_tokens: Vec<i64> =
            Vec::with_capacity(options.max_new_tokens.get() as usize + 2);
        generate_tokens.push(Self::START_SPEECH_TOKEN);
        let mut rng = Rng::new(options.seed);
        let mut attention_mask = Array2::default(Ix2::default());
        let mut position_ids: Array2<i64> = Array::default(Ix2::default());
        let mut batch_size = 0;
        let mut total_len = 0;

        for tokens_generated in 0..options.max_new_tokens.get() {
            // token_embedder's output is typed T; normalized to f32 immediately
            // since that's what language_model's inputs_embeds always needs
            let mut input_embeds = if tokens_generated == 0 {
                // Prefill: the text prompt, embedded by the graph once per
                // request.
                model::to_f32(self.token_embedder.embed_tokens(input_ids.clone())?)
            } else {
                // Generation: speech tokens, looked up in the prebuilt table.
                self.token_embedder.embed_speech_tokens(&input_ids)?
            };

            if tokens_generated == 0 {
                input_embeds = concatenate![Axis(1), voice.condition_embeddings, input_embeds];

                // Initialize cache and LLM inputs
                let &[b, seq_len, ..] = input_embeds.shape() else {
                    unreachable!("input_embeds should have at least 2 dimensions")
                };
                batch_size = b;
                total_len = seq_len;
                self.language_model.init_past_key_values(batch_size)?;
                let (mask, ids) = language_model::Model::<L>::init_mask(batch_size, seq_len);
                attention_mask = mask;
                position_ids = ids;
            }

            let logits = self.language_model.step_language_model(
                input_embeds,
                &attention_mask,
                &position_ids,
            )?;
            let next_token = Self::sample_next_token(&generate_tokens, logits, &options, &mut rng);
            generate_tokens.push(next_token);
            if next_token == Self::STOP_SPEECH_TOKEN {
                break;
            }

            input_ids = ArrayD::from_shape_vec(IxDyn(&[1, 1]), vec![next_token])
                .expect("one token per batch");
            total_len += 1;
            attention_mask = Array2::ones((batch_size, total_len));
            position_ids = Array2::from_elem((batch_size, 1), (total_len - 1) as i64);
        }
        // Free the KV cache before the 768 MB conditional decoder runs.
        self.language_model.clear_past_key_values();

        // decode_audio unconditionally strips the last token, assuming it's the
        // stop token. If we hit max_new_tokens without ever sampling one,
        // append it so a real generated token doesn't get silently discarded
        // instead.
        if generate_tokens.last() != Some(&Self::STOP_SPEECH_TOKEN) {
            generate_tokens.push(Self::STOP_SPEECH_TOKEN);
        }
        let token_len = generate_tokens.len();
        let generate_tokens = Array2::from_shape_vec((1, token_len), generate_tokens)
            .expect("token count matches shape")
            .into_dyn();
        let wav = self.conditional_decoder.decode_audio(
            voice.prompt_token.clone(),
            &generate_tokens,
            model::from_f32(voice.speaker_embeddings.clone()),
            model::from_f32(voice.speaker_features.clone()),
        )?;
        Ok(model::to_f32(wav).into_iter().collect())
    }

    /// Like [`Self::generate`], but reads the reference audio from a file path.
    pub fn generate_with_ref_file(
        &mut self,
        text: &str,
        reference_audio_path: impl AsRef<Path>,
        options: GenerateOptions,
    ) -> Result<Vec<f32>, Error> {
        let target_audio_bytes = fs::read(reference_audio_path)?;
        self.generate(text, target_audio_bytes, options)
    }

    /// Like [`Self::generate`], but writes the result to a WAV file instead of
    /// returning samples.
    pub fn generate_with_output(
        &mut self,
        text: &str,
        reference_audio_bytes: Vec<u8>,
        output_path: impl AsRef<Path>,
        options: GenerateOptions,
    ) -> Result<(), Error> {
        let generated_samples = self.generate(text, reference_audio_bytes, options)?;
        Ok(crate::audio::write(
            &generated_samples,
            self.sample_rate,
            output_path,
        )?)
    }

    /// Combines [`Self::generate_with_ref_file`] and
    /// [`Self::generate_with_output`]: reads the reference audio from a path
    /// and writes the result to a WAV file.
    pub fn generate_with_files(
        &mut self,
        text: &str,
        reference_audio_path: impl AsRef<Path>,
        output_path: impl AsRef<Path>,
        options: GenerateOptions,
    ) -> Result<(), Error> {
        let reference_audio_bytes = fs::read(reference_audio_path)?;
        self.generate_with_output(text, reference_audio_bytes, output_path, options)
    }
}

/// Generation parameters for [`ChatterboxTurbo::generate`].
#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct GenerateOptions {
    /// Upper bound on generated speech tokens, before decoding stops even
    /// without a stop token.
    pub max_new_tokens: NonZero<u32>,
    /// Penalty applied to logits of tokens already generated, discouraging
    /// repetition.
    pub repetition_penalty: tf32::StrictlyPositiveFinite,
    /// Sampling temperature; 0 picks the highest-scoring token greedily.
    pub temperature: f32,
    /// Keep only the `top_k` highest logits (0 disables the cutoff).
    pub top_k: usize,
    /// Nucleus sampling cutoff (1.0 disables the cutoff).
    pub top_p: f32,
    /// Seed for the sampler; calls with the same seed and inputs are identical.
    pub seed: u64,
}

impl Default for GenerateOptions {
    fn default() -> Self {
        Self {
            max_new_tokens: 1024.try_into().unwrap(),
            repetition_penalty: 1.2.try_into().unwrap(),
            temperature: 0.8,
            top_k: 1000,
            top_p: 0.95,
            seed: 0,
        }
    }
}

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_add(0x9E37_79B9_7F4A_7C15))
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0)
    }
}

/// A bracketed tag (e.g. `[angry]`) Chatterbox recognizes when prepended to
/// input text, conditioning generation on that emotion or delivery style. See
/// [`ParalinguisticStrExt`].
#[derive(Debug, Clone, Copy)]
pub enum ParalinguisticTag {
    /// `[angry]`
    Angry,
    /// `[fear]`
    Fear,
    /// `[surprised]`
    Surprised,
    /// `[whispering]`
    Whispering,
    /// `[advertisement]`
    Advertisement,
    /// `[dramatic]`
    Dramatic,
    /// `[narration]`
    Narration,
    /// `[crying]`
    Crying,
    /// `[happy]`
    Happy,
    /// `[sarcastic]`
    Sarcastic,
    /// `[clear throat]`
    ClearThroat,
    /// `[sigh]`
    Sigh,
    /// `[shush]`
    Shush,
    /// `[cough]`
    Cough,
    /// `[groan]`
    Groan,
    /// `[sniff]`
    Sniff,
    /// `[gasp]`
    Gasp,
    /// `[chuckle]`
    Chuckle,
    /// `[laugh]`
    Laugh,
}

impl ParalinguisticTag {
    /// The literal bracketed tag text, e.g. `"[angry]"`.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Angry => "[angry]",
            Self::Fear => "[fear]",
            Self::Surprised => "[surprised]",
            Self::Whispering => "[whispering]",
            Self::Advertisement => "[advertisement]",
            Self::Dramatic => "[dramatic]",
            Self::Narration => "[narration]",
            Self::Crying => "[crying]",
            Self::Happy => "[happy]",
            Self::Sarcastic => "[sarcastic]",
            Self::ClearThroat => "[clear throat]",
            Self::Sigh => "[sigh]",
            Self::Shush => "[shush]",
            Self::Cough => "[cough]",
            Self::Groan => "[groan]",
            Self::Sniff => "[sniff]",
            Self::Gasp => "[gasp]",
            Self::Chuckle => "[chuckle]",
            Self::Laugh => "[laugh]",
        }
    }
}

impl Display for ParalinguisticTag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Extension trait for prepending [`ParalinguisticTag`]s to text before passing
/// it to [`ChatterboxTurbo::generate`].
pub trait ParalinguisticStrExt {
    /// Prepends `tag` to the beginning of the text, conditioning the whole
    /// utterance on it.
    fn with_tag(&self, tag: ParalinguisticTag) -> String {
        self.with_tags(std::iter::once(tag))
    }
    /// Prepends `tags` (in order) to the beginning of the text, conditioning
    /// the whole utterance on all of them.
    fn with_tags(&self, tags: impl IntoIterator<Item = ParalinguisticTag>) -> String;
}

impl ParalinguisticStrExt for str {
    fn with_tags(&self, tags: impl IntoIterator<Item = ParalinguisticTag>) -> String {
        let prefix = tags
            .into_iter()
            .map(|t| t.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        format!("{prefix} {self}")
    }
}
