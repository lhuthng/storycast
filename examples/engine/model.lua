-- Minimal engine manifest. Place at origins/engines/<name>/model.lua.
-- Weights/model files live alongside it in models/.
return {
  name = "example-onnx-engine",
  runtime = {
    kind = "onnx",
    languages = { "en-US" },
  },
  source = {
    kind = "huggingface",
    repo = "org/model-repo",
  },
}
