# Vendored: chatterbox-rs

Resemble AI Chatterbox Turbo ONNX runtime. Upstream crate: `chatterbox-rs`
0.2.0, MIT OR Apache-2.0.

Patches:
- Replace greedy token selection with the reference sampler: temperature,
  top-k (1000), top-p (0.95), and a seeded PRNG (`GenerateOptions::temperature`,
  `top_k`, `top_p`, `seed`).
- Apply repetition penalty once per unique generated token; the upstream code
  penalized repeated tokens multiple times inside a row.
- Skip the start/stop tokens during repetition penalty, matching the reference.
- Mask reserved token ids (`>= 6561`, except stop `6562`) before sampling.
- Trim the `examples/` target from the crate manifest.
