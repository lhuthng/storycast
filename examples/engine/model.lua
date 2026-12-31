-- Minimal engine manifest. Place at origins/engines/<name>/model.lua.
-- Weights/model files live alongside it in models/.
return {
  name = "example-onnx-engine",
  summary = "Example local ONNX TTS engine.",
  covers = {
    "local ONNX synthesis",
    "deterministic punctuation cleanup",
  },
  limits = "CPU ONNX only.",
  runtime = {
    kind = "onnx",
    languages = { "en-US" },
    tags = { "onnx", "cpu", "local" },
  },
  source = {
    kind = "huggingface",
    repo = "org/model-repo",
  },
}
