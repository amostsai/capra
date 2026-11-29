use std::{path::Path, process::Command};
#[test]
fn named_desktop_and_microphone_tracks_survive_mp4_conversion() {
    let dir = std::env::temp_dir().join(format!("capra-track-metadata-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("recording_multitrack.mkv");
    assert!(Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x120:rate=10",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=880:sample_rate=48000",
            "-t",
            "0.5",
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
            "title=Microphone"
        ])
        .arg(&source)
        .status()
        .unwrap()
        .success());
    let result = capra::media::convert_mkv(&source, true, |_| {}).unwrap();
    let data = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a",
            "-show_entries",
            "stream_tags=title,handler_name",
            "-of",
            "json",
        ])
        .arg(&result.mp4)
        .output()
        .unwrap();
    let data: serde_json::Value = serde_json::from_slice(&data.stdout).unwrap();
    let names: Vec<_> = data["streams"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["tags"]["handler_name"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(names, vec!["Playback Mix", "Desktop Audio", "Microphone"]);
    assert!(Path::new(&result.mp4).is_file());
    std::fs::remove_dir_all(dir).unwrap();
}
