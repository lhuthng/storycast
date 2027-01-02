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

#[test]
fn probe_emits_precision_caps_and_gates_platform_and_requires() {
    let dir = tempfile::tempdir().unwrap();
    let engine = dir.path().join("engines/chatterbox");
    std::fs::create_dir_all(engine.join("weights/q4")).unwrap();
    std::fs::create_dir_all(engine.join("weights/fp16")).unwrap();
    std::fs::write(engine.join("weights/q4/m.onnx"), b"q4").unwrap();
    std::fs::write(engine.join("weights/fp16/m.safetensors"), b"fp16").unwrap();
    std::fs::write(
        engine.join("model.lua"),
        r#"
return {
  name = "chatterbox",
  default_precision = "q4",
  backends = {
    { id = "onnx", kind = "onnx", precision = "q4", platforms = { "any" }, weights = "weights/q4" },
    { id = "mlx", kind = "command", precision = "fp16", platforms = { "any" }, command = { "sh", "-c", "true" }, weights = "weights/fp16" },
    { id = "bad_os", kind = "command", precision = "fp32", platforms = { "plan9-riscv" }, command = { "sh" } },
    { id = "bad_req", kind = "command", precision = "q8", requires = { "definitely_missing_storycast_bin_xyz" }, command = { "sh" } },
  },
}
"#,
    )
    .unwrap();
    let caps = probe_engines_for(dir.path(), true);
    assert!(caps.contains(&"tts:chatterbox".to_owned()), "{caps:?}");
    assert!(caps.contains(&"tts:chatterbox@q4".to_owned()), "{caps:?}");
    assert!(caps.contains(&"tts:chatterbox@fp16".to_owned()), "{caps:?}");
    assert!(!caps.contains(&"tts:chatterbox@fp32".to_owned()), "{caps:?}");
    assert!(!caps.contains(&"tts:chatterbox@q8".to_owned()), "{caps:?}");
}

#[test]
fn fleet_precision_gate_is_strict_for_non_default_precision() {
    let q4_only = vec!["tts:chatterbox".to_owned(), "tts:chatterbox@q4".to_owned()];
    let both = vec![
        "tts:chatterbox".to_owned(),
        "tts:chatterbox@q4".to_owned(),
        "tts:chatterbox@fp16".to_owned(),
    ];
    assert!(crate::fleet::can_run_for_precision(
        &q4_only,
        crate::steps::StepId::RenderSpeak,
        Some("chatterbox"),
        Some("q4"),
    ));
    assert!(!crate::fleet::can_run_for_precision(
        &q4_only,
        crate::steps::StepId::RenderSpeak,
        Some("chatterbox"),
        Some("fp16"),
    ));
    assert!(crate::fleet::can_run_for_precision(
        &both,
        crate::steps::StepId::RenderSpeak,
        Some("chatterbox"),
        Some("fp16"),
    ));
    // Default/unset stays backward-compatible with legacy workers.
    assert!(crate::fleet::can_run_for_precision(
        &["tts:chatterbox".to_owned()],
        crate::steps::StepId::RenderSpeak,
        Some("chatterbox"),
        None,
    ));
}

#[test]
fn detect_disable_subsumes_precision_variants() {
    let dir = tempfile::tempdir().unwrap();
    let engine = dir.path().join("engines/chatterbox");
    std::fs::create_dir_all(engine.join("weights/fp16")).unwrap();
    std::fs::write(engine.join("weights/fp16/m.safetensors"), b"fp16").unwrap();
    std::fs::write(
        engine.join("model.lua"),
        r#"
return {
  name = "chatterbox",
  backends = {
    { id = "mlx", kind = "command", precision = "fp16", command = { "sh" }, weights = "weights/fp16" },
  },
}
"#,
    )
    .unwrap();
    let caps = detect(dir.path(), &["tts:chatterbox".to_owned()]);
    assert!(!caps.iter().any(|c| c.starts_with("tts:chatterbox")), "{caps:?}");
}
