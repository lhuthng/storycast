# Vendored: pocket-tts

Kyutai Pocket TTS runtime (Candle port), patched for the official English
2026-10 checkpoint. Upstream crate: `pocket-tts` 0.6.2, MIT OR Apache-2.0.

Patches:
- Load and prepend `flow_lm.bos_before_voice` (`insert_bos_before_voice: true`).
- Use `mimi.quantizer.dimension` for the speaker projection input (32, not 512).
- Downsample encoder 512 channels to latent 32 while keeping transposed upsample 512.
- Replace curly single quotes before text tokenization (`replace_characters`).
- Trim example/test/bench targets not carried in this tree.
