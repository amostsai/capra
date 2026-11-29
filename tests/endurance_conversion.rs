//! Explicit post-capture acceptance: preserve the source and run the production converter.
use std::{path::PathBuf, process::Command};

#[test]
#[ignore = "requires CAPRA_ENDURANCE_FILE pointing to a completed one-hour fixture"]
fn completed_hour_preserves_three_tracks_and_decodes() {
    gstreamer::init().unwrap();
    let source =
        PathBuf::from(std::env::var_os("CAPRA_ENDURANCE_FILE").expect("CAPRA_ENDURANCE_FILE"));
    let converted = capra::media::convert_mkv(&source, true, |_| {}).unwrap();
    assert!(source.is_file(), "acceptance always preserves original MKV");
    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_streams",
            "-show_format",
            "-of",
            "json",
        ])
        .arg(&converted.mp4)
        .output()
        .unwrap();
    assert!(probe.status.success());
    let probe: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
    let duration: f64 = probe["format"]["duration"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(duration >= 3599.0, "duration {duration}");
    let names: Vec<_> = probe["streams"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["codec_type"] == "audio")
        .map(|s| s["tags"]["handler_name"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(
        names,
        [
            "Playback Mix",
            "Desktop Audio",
            "Microphone",
            "Click Effects"
        ]
    );
    let decoded = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-xerror", "-i"])
        .arg(&converted.mp4)
        // Preserve VFR timestamps: the null encoder's guessed frame-rate clock can
        // otherwise collapse distinct input timestamps and report false DTS errors.
        .args([
            "-map",
            "0",
            "-enc_time_base:v",
            "-1",
            "-fps_mode",
            "passthrough",
            "-f",
            "null",
            "-",
        ])
        .output()
        .unwrap();
    assert!(
        decoded.status.success(),
        "{}",
        String::from_utf8_lossy(&decoded.stderr)
    );
    assert!(
        decoded.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&decoded.stderr)
    );
    println!(
        "HOUR_ACCEPTANCE duration={duration} mp4={}",
        converted.mp4.display()
    );
}
