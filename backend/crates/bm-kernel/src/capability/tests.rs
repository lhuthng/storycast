use super::*;

#[test]
fn engines_with_weights_are_advertised_and_empty_ones_are_not() {
    let dir = tempfile::tempdir().unwrap();
    let origins = dir.path();
    let chatterbox = origins.join("engines/chatterbox/models");
    std::fs::create_dir_all(&chatterbox).unwrap();
    std::fs::write(chatterbox.join("model.onnx"), b"weights").unwrap();
    std::fs::create_dir_all(origins.join("engines/vieneu")).unwrap();
    std::fs::create_dir_all(origins.join("engines/empty/models")).unwrap();
    std::fs::write(origins.join("engines/empty/readme.txt"), b"no models").unwrap();
    let engines = probe_engines(origins);
    assert_eq!(engines, vec!["tts:chatterbox".to_owned()]);
}

#[test]
fn disabled_capabilities_are_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let models = dir.path().join("engines/chatterbox");
    std::fs::create_dir_all(&models).unwrap();
    std::fs::write(models.join("model.onnx"), b"weights").unwrap();
    let caps = detect(dir.path(), &["tts:chatterbox".to_owned()]);
    assert!(!caps.contains(&"tts:chatterbox".to_owned()));
    assert!(detect(dir.path(), &[]).contains(&"tts:chatterbox".to_owned()));
}

#[test]
fn multi_backend_model_advertised_without_bm_tts_when_non_onnx_backend_exists() {
    let dir = tempfile::tempdir().unwrap();
    let engine = dir.path().join("engines/chatterbox");
    std::fs::create_dir_all(engine.join("weights/mlx")).unwrap();
    std::fs::write(engine.join("weights/mlx/model.safetensors"), b"mlx").unwrap();
    std::fs::write(engine.join("driver_mlx.py"), b"# driver").unwrap();
    std::fs::write(
        engine.join("model.lua"),
        r#"
return {
  name = "chatterbox",
  backends = {
    { id = "mlx", kind = "python", entry = "driver_mlx.py", weights = "weights/mlx", tags = { "mlx" } },
    { id = "onnx", kind = "onnx", weights = "weights/onnx", tags = { "onnx", "cpu" } },
  },
}
"#,
    )
    .unwrap();
    // Without bm-tts, the MLX python backend still makes chatterbox runnable.
    assert_eq!(
        probe_engines_for(dir.path(), false),
        vec!["tts:chatterbox".to_owned()]
    );
    // Selection picks mlx automatically when bm-tts is absent, and honors explicit override.
    let obj = crate::engine::manifest(&engine.join("model.lua"))
        .unwrap()
        .as_object()
        .unwrap()
        .clone();
    let backends = crate::engine::parse_backends(&obj).unwrap();
    let picked = crate::engine::select_backend("chatterbox", &backends, &engine, None, false).unwrap();
    assert_eq!(picked.backend_id(), "mlx");
    let forced = crate::engine::select_backend("chatterbox", &backends, &engine, Some("onnx"), true).unwrap();
    assert_eq!(forced.backend_id(), "onnx");
    assert_eq!(forced.weights_dir(&engine), engine.join("weights/onnx"));
}
