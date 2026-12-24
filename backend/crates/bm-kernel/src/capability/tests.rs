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
