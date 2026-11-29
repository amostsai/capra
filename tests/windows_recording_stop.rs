//! Run explicitly on an interactive Windows desktop; captures a short test recording.
#![cfg(target_os = "windows")]
use capra::{recording, settings::Settings};
use std::{
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

#[test]
#[ignore = "requires an interactive Windows desktop and CAPRA_WINDOWS_TEST_DIR"]
fn real_desktop_and_both_audio_sources_stop_with_recoverable_video() {
    capra::platform::initialize_runtime();
    gstreamer::init().unwrap();
    let directory = PathBuf::from(
        std::env::var_os("CAPRA_WINDOWS_TEST_DIR").expect("explicit test output directory"),
    );
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("recording_native_stop_{}.mkv", std::process::id()));
    let settings = Settings {
        record_system: true,
        record_mic: true,
        studio: capra::studio::StudioSettings {
            click_halo: true,
            click_sound: true,
            shortcuts: true,
            canvas: true,
            ..Default::default()
        },
        ..Settings::default()
    };
    let (tx, rx) = mpsc::channel();
    let timer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(5));
        let stopped_at = Instant::now();
        let _ = tx.send(());
        stopped_at
    });
    let result = recording::record(&settings, &path, &rx, |phase, message| {
        eprintln!("{phase:?}: {message}")
    });
    let stop_elapsed = timer.join().unwrap().elapsed();
    eprintln!(
        "stop elapsed: {stop_elapsed:?}; result: {result:?}; bytes: {:?}",
        path.metadata().map(|m| m.len())
    );
    assert_eq!(result.unwrap(), true);
    assert!(
        stop_elapsed < Duration::from_secs(10),
        "stop must finish without a 30-second timeout"
    );
    assert!(path.metadata().unwrap().len() > 0);
    let output = capra::media::convert_mkv(&path, true, |_| {}).unwrap();
    assert!(output.mp4.exists());
}
