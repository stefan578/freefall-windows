use freefall_runtime::{Config, audio, speech_models};
use std::sync::atomic::AtomicBool;

#[test]
fn local_speech_short_audio_and_unknown_models_are_explicit() {
    let mut config = Config {
        stt: "whisper:small".into(),
        ..Config::default()
    };
    assert_eq!(
        audio::transcribe(&config, &[0; 100], 24000, &AtomicBool::new(false)).unwrap(),
        ""
    );
    config.stt = "whisper:not-a-model".into();
    assert!(
        audio::transcribe(&config, &[0; 100], 24000, &AtomicBool::new(false))
            .unwrap_err()
            .contains("unknown on-device")
    );
    assert!(speech_models::model("../../elsewhere").is_err());
}
#[test]
fn status_catalog_matches_original_model_bytes() {
    let models = speech_models::list_models().unwrap();
    assert_eq!(models.len(), 4);
    for m in models {
        let catalog = speech_models::model(&m.spec).unwrap();
        assert_eq!(
            m.total_bytes,
            catalog.files.iter().map(|f| f.bytes).sum::<u64>()
        );
        assert_eq!(m.installed, m.downloaded_bytes == m.total_bytes);
        assert_eq!(m.path.file_name().unwrap(), catalog.folder);
    }
}
