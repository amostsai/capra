use std::{path::Path, process::Command};
fn probe(path: &Path) -> serde_json::Value {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a",
            "-show_streams",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .unwrap();
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}
fn compressed_hash(path: &Path, audio: usize) -> Vec<u8> {
    let result = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(path)
        .args([
            "-map",
            &format!("0:a:{audio}"),
            "-c",
            "copy",
            "-f",
            "hash",
            "-hash",
            "sha256",
            "-",
        ])
        .output()
        .unwrap();
    assert!(result.status.success());
    result.stdout
}
fn samples(path: &Path, start: &str) -> Vec<f32> {
    let result = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(path)
        .args([
            "-ss", start, "-t", "0.25", "-map", "0:a:0", "-ac", "1", "-ar", "48000", "-f", "f32le",
            "-",
        ])
        .output()
        .unwrap();
    assert!(result.status.success());
    result
        .stdout
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
        .collect()
}
fn magnitude(samples: &[f32], frequency: f64) -> f64 {
    let (mut re, mut im) = (0., 0.);
    for (i, v) in samples.iter().enumerate() {
        let phase = std::f64::consts::TAU * frequency * i as f64 / 48000.;
        re += *v as f64 * phase.cos();
        im += *v as f64 * phase.sin();
    }
    re.hypot(im) / samples.len() as f64
}
#[test]
fn default_mix_plays_both_sources_preserves_delay_and_original_packets() {
    let dir = std::env::temp_dir().join(format!("capra-playback-mix-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("來源 錄影.mkv");
    let r = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-n",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x120:rate=30",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-itsoffset",
            "0.4",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=880:sample_rate=48000",
            "-t",
            "1.5",
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:a",
            "-c:v",
            "libx264",
            "-c:a",
            "aac",
            "-metadata:s:a:0",
            "title=Desktop Audio",
            "-metadata:s:a:1",
            "title=Microphone",
        ])
        .arg(&source)
        .status()
        .unwrap();
    assert!(r.success());
    let converted = capra::media::convert_mkv(&source, true, |_| {}).unwrap();
    let data = probe(&converted.mp4);
    let tracks = data["streams"].as_array().unwrap();
    let names: Vec<_> = tracks
        .iter()
        .map(|s| s["tags"]["handler_name"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(names, ["Playback Mix", "Desktop Audio", "Microphone"]);
    let defaults: Vec<_> = tracks
        .iter()
        .map(|s| s["disposition"]["default"].as_u64().unwrap())
        .collect();
    assert_eq!(defaults, [1, 0, 0]);
    assert_eq!(
        compressed_hash(&source, 0),
        compressed_hash(&converted.mp4, 1)
    );
    assert_eq!(
        compressed_hash(&source, 1),
        compressed_hash(&converted.mp4, 2)
    );
    let early = samples(&converted.mp4, "0");
    assert!(magnitude(&early, 440.) > 0.02);
    assert!(
        magnitude(&early, 880.) < 0.002,
        "microphone must retain its 400 ms delay"
    );
    let later = samples(&converted.mp4, "0.7");
    assert!(magnitude(&later, 440.) > 0.02);
    assert!(
        magnitude(&later, 880.) > 0.02,
        "default track must contain microphone"
    );
    assert!(source.exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn only_independent_capra_sources_are_mixed_including_click_effects() {
    for (case, titles, mixed) in [
        ("foreign", vec!["English", "French"], false),
        ("single", vec!["Microphone"], false),
        (
            "clicks",
            vec!["Desktop Audio", "Microphone", "Click Effects"],
            true,
        ),
    ] {
        let dir = std::env::temp_dir().join(format!("capra-mix-{case}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("recording.mkv");
        let mut command = Command::new("ffmpeg");
        command.args([
            "-nostdin",
            "-v",
            "error",
            "-n",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x120:rate=10",
        ]);
        for (i, _) in titles.iter().enumerate() {
            command.args([
                "-f",
                "lavfi",
                "-i",
                &format!("sine=frequency={}:sample_rate=48000", 440 * (i + 1)),
            ]);
        }
        command.args(["-t", "0.6", "-map", "0:v", "-c:v", "libx264", "-c:a", "aac"]);
        for (i, title) in titles.iter().enumerate() {
            command.args([
                "-map",
                &format!("{}:a", i + 1),
                &format!("-metadata:s:a:{i}"),
                &format!("title={title}"),
            ]);
        }
        assert!(command.arg(&source).status().unwrap().success());
        let result = capra::media::convert_mkv(&source, false, |_| {}).unwrap();
        assert!(
            !source.exists(),
            "validated conversion honors retention setting"
        );
        let data = probe(&result.mp4);
        let tracks = data["streams"].as_array().unwrap();
        let offset = usize::from(mixed);
        assert_eq!(tracks.len(), titles.len() + offset);
        for (i, title) in titles.iter().enumerate() {
            assert_eq!(tracks[i + offset]["tags"]["handler_name"], *title);
        }
        if mixed {
            assert_eq!(tracks[0]["tags"]["handler_name"], "Playback Mix");
            let mix = samples(&result.mp4, "0.1");
            for frequency in [440., 880., 1320.] {
                assert!(
                    magnitude(&mix, frequency) > 0.02,
                    "missing source {frequency}"
                );
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
#[ignore = "requires CAPRA_PLAYBACK_FIXTURE pointing to an explicitly prepared MKV copy"]
fn prepared_recording_gets_default_mix_and_decodes_all_tracks() {
    gstreamer::init().unwrap();
    let source = std::path::PathBuf::from(std::env::var_os("CAPRA_PLAYBACK_FIXTURE").unwrap());
    let result = capra::media::convert_mkv(&source, true, |_| {}).unwrap();
    let data = probe(&result.mp4);
    let tracks = data["streams"].as_array().unwrap();
    assert_eq!(tracks.len(), 3);
    assert_eq!(tracks[0]["tags"]["handler_name"], "Playback Mix");
    assert_eq!(tracks[0]["disposition"]["default"], 1);
    for i in 0..2 {
        assert_eq!(
            compressed_hash(&source, i),
            compressed_hash(&result.mp4, i + 1)
        );
        assert_eq!(tracks[i + 1]["disposition"]["default"], 0);
    }
    let decoded = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-xerror", "-i"])
        .arg(&result.mp4)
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
    println!("PLAYBACK_ACCEPTANCE mp4={}", result.mp4.display());
}
