use super::*;
#[test]
fn independent_tracks_are_ordered_and_tagged() {
    let s = AudioSession::from_sources(
        Some("audiotestsrc is-live=true freq=440".into()),
        Some("audiotestsrc is-live=true freq=880".into()),
        1.,
        1.,
    );
    let branches = s.pipeline_branches();
    assert!(branches.find("Desktop Audio").unwrap() < branches.find("Microphone").unwrap());
    assert_eq!(branches.matches("voaacenc").count(), 2);
    assert!(!branches.contains("audiomixer"));
}
#[test]
fn rules_and_old_settings() {
    let options: AudioOptions = serde_json::from_str("{}").unwrap();
    assert_eq!(options, AudioOptions::default());
    assert!(options.allows("anything"));
    let mut options = AudioOptions {
        mode: AudioMode::Include,
        applications: vec![],
    };
    assert!(!options.allows("anything"));
    options.applications.push("binary:firefox".into());
    assert!(options.allows("binary:firefox"));
    assert!(!options.allows("binary:discord"));
    options.mode = AudioMode::Exclude;
    assert!(!options.allows("binary:firefox"));
    assert!(options.allows("binary:discord"));
}
#[test]
fn muted_and_absent_tracks() {
    let s = AudioSession::from_sources(None, Some("audiotestsrc is-live=true".into()), 1., 0.);
    let branches = s.pipeline_branches();
    assert!(!branches.contains("Desktop Audio"));
    assert!(branches.contains("volume=0"));
    assert!(branches.contains("Microphone"));
}

pub(super) fn spectrum(path: &std::path::Path, stream: usize, freq: f64) -> f64 {
    let output = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args([
            "-map",
            &format!("0:a:{stream}"),
            "-ac",
            "1",
            "-ar",
            "48000",
            "-f",
            "f32le",
            "-",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let samples: Vec<f64> = output
        .stdout
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes(b.try_into().unwrap()) as f64)
        .collect();
    let (mut real, mut imaginary) = (0., 0.);
    for (index, sample) in samples.iter().enumerate() {
        let a = std::f64::consts::TAU * freq * index as f64 / 48000.;
        real += sample * a.cos();
        imaginary += sample * a.sin();
    }
    (real * real + imaginary * imaginary).sqrt() / samples.len() as f64
}
fn assert_tracks(path: &std::path::Path) {
    let output = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a",
            "-show_entries",
            "stream=index:stream_tags=title,handler_name",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .unwrap();
    let info: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let offset = usize::from(path.extension().is_some_and(|ext| ext == "mp4"));
    assert_eq!(info["streams"].as_array().unwrap().len(), 2 + offset);
    for (index, expected) in ["Desktop Audio", "Microphone"].iter().enumerate() {
        let tags = info["streams"][index + offset]["tags"].as_object().unwrap();
        let name = tags
            .iter()
            .find(|(k, _)| k.to_lowercase() == "title" || k.to_lowercase() == "handler_name")
            .unwrap()
            .1
            .as_str()
            .unwrap();
        // matroskamux writes generic TITLE with gst_value_serialize; its native
        // TrackName is unescaped. Decode that documented Gst string representation.
        let decoded = if name.starts_with('"') {
            use std::str::FromStr;
            gstreamer::Structure::from_str(&format!("tags,title=(string){name}"))
                .unwrap()
                .get::<String>("title")
                .unwrap()
        } else {
            name.to_owned()
        };
        assert_eq!(&decoded, expected);
    }
    assert!(spectrum(path, offset, 440.) > spectrum(path, offset, 880.) * 20.);
    assert!(spectrum(path, offset + 1, 880.) > spectrum(path, offset + 1, 440.) * 20.);
}
#[test]
fn synthetic_aac_tracks_preserve_frequency_order_and_titles_after_convert() {
    use gstreamer::{self as gst, prelude::*};
    gst::init().unwrap();
    let dir = std::env::temp_dir().join(format!("capra-multitrack-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mkv = dir.join("multitrack.mkv");
    let session = AudioSession::from_sources(
        Some("audiotestsrc is-live=true freq=440".into()),
        Some("audiotestsrc is-live=true freq=880".into()),
        1.,
        1.,
    );
    let desc=format!("matroskamux name=mux streamable=true ! filesink location={} videotestsrc is-live=true ! video/x-raw,width=160,height=120,framerate=30/1 ! x264enc tune=zerolatency ! h264parse ! queue ! mux.video_0 {}",quote(&mkv.to_string_lossy()),session.pipeline_branches());
    let pipeline = gst::parse::launch(&desc)
        .unwrap()
        .downcast::<gst::Pipeline>()
        .unwrap();
    session.attach_pipeline(&pipeline).unwrap();
    pipeline.set_state(gst::State::Playing).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    crate::recording::finish_pipeline(&pipeline, std::time::Duration::from_secs(5)).unwrap();
    pipeline.set_state(gst::State::Null).unwrap();
    assert_tracks(&mkv);
    let mp4 = crate::media::convert_mkv(&mkv, true, |_| {}).unwrap();
    assert_tracks(&mp4.mp4);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn real_muted_microphone_is_a_single_silent_track_and_disabled_sources_are_empty() {
    use gstreamer::{self as gst, prelude::*};
    gst::init().unwrap();
    let none = AudioSession::start(&AudioOptions::default(), false, false, 1., 1.).unwrap();
    assert!(none.pipeline_branches().is_empty());
    let path = std::env::temp_dir().join(format!("capra-muted-{}.mkv", std::process::id()));
    let session = AudioSession::from_sources(
        None,
        Some("audiotestsrc num-buffers=30 freq=880".into()),
        1.,
        0.,
    );
    let pipeline = gst::parse::launch(&format!(
        "matroskamux name=mux ! filesink location={} {}",
        quote(&path.to_string_lossy()),
        session.pipeline_branches()
    ))
    .unwrap()
    .downcast::<gst::Pipeline>()
    .unwrap();
    session.attach_pipeline(&pipeline).unwrap();
    pipeline.set_state(gst::State::Playing).unwrap();
    let event = pipeline
        .bus()
        .unwrap()
        .timed_pop_filtered(
            gst::ClockTime::from_seconds(5),
            &[gst::MessageType::Eos, gst::MessageType::Error],
        )
        .expect("finite audio pipeline must finish");
    pipeline.set_state(gst::State::Null).unwrap();
    assert!(matches!(event.view(), gst::MessageView::Eos(_)));
    let probe = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a",
            "-show_entries",
            "stream=index:stream_tags=title",
            "-of",
            "json",
        ])
        .arg(&path)
        .output()
        .unwrap();
    let info: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
    assert_eq!(info["streams"].as_array().unwrap().len(), 1);
    assert_eq!(info["streams"][0]["tags"]["TITLE"], "Microphone");
    assert!(spectrum(&path, 0, 880.) < 0.00001);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn windows_mixer_finishes_when_all_capture_sources_end() {
    use gstreamer::{self as gst, prelude::*};
    gst::init().unwrap();
    // Bound both synthetic inputs, including the silence fallback. A live silence
    // source already supplies the clock; the mixer must honor upstream EOS.
    let source = super::windows_sources::clocked(
        "audiotestsrc is-live=true num-buffers=10",
        "windows_clock",
    )
    .replace("wave=silence", "wave=silence num-buffers=10");
    let pipeline = gst::parse::launch(&format!("{source} ! fakesink"))
        .unwrap()
        .downcast::<gst::Pipeline>()
        .unwrap();
    pipeline.set_state(gst::State::Playing).unwrap();
    let terminal = pipeline.bus().unwrap().timed_pop_filtered(
        gst::ClockTime::from_seconds(2),
        &[gst::MessageType::Eos, gst::MessageType::Error],
    );
    pipeline.set_state(gst::State::Null).unwrap();
    assert!(
        terminal.is_some_and(|m| matches!(m.view(), gst::MessageView::Eos(_))),
        "all inputs ended but the Windows mixer kept recording"
    );
}

#[test]
fn windows_two_clocked_audio_branches_stop_and_convert_with_all_tracks() {
    use gstreamer::{self as gst, prelude::*};
    gst::init().unwrap();
    let dir = std::env::temp_dir().join(format!("capra-windows-stop-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("recording.mkv");
    let session = AudioSession::from_sources(
        Some(super::windows_sources::clocked(
            "audiotestsrc is-live=true freq=440",
            "system_clock",
        )),
        Some(super::windows_sources::clocked(
            "audiotestsrc is-live=true freq=880",
            "mic_clock",
        )),
        1.,
        1.,
    );
    let desc = format!("matroskamux name=mux streamable=true ! filesink location={} videotestsrc is-live=true ! video/x-raw,width=160,height=120,framerate=30/1 ! x264enc tune=zerolatency ! h264parse ! queue ! mux.video_0 {}", quote(&source.to_string_lossy()), session.pipeline_branches());
    let pipeline = gst::parse::launch(&desc)
        .unwrap()
        .downcast::<gst::Pipeline>()
        .unwrap();
    session.attach_pipeline(&pipeline).unwrap();
    pipeline.set_state(gst::State::Playing).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(700));
    let start = std::time::Instant::now();
    let stopped = crate::recording::finish_pipeline(&pipeline, std::time::Duration::from_secs(3));
    pipeline.set_state(gst::State::Null).unwrap();
    stopped.expect("Windows-style multi-source pipeline must complete EOS on stop");
    assert!(start.elapsed() < std::time::Duration::from_secs(3));
    assert_tracks(&source);
    let output = crate::media::convert_mkv(&source, false, |_| {}).unwrap();
    assert_tracks(&output.mp4);
    assert!(!source.exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn microphone_activity_keeps_desktop_audio_in_stems_and_playback_mix() {
    use gstreamer::{self as gst, prelude::*};
    use std::{path::Path, process::Command, time::Duration};
    fn magnitude(path: &Path, track: usize, start: &str, frequency: f64) -> f64 {
        let output = Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-i"])
            .arg(path)
            .args([
                "-ss",
                start,
                "-t",
                "0.25",
                "-map",
                &format!("0:a:{track}"),
                "-ac",
                "1",
                "-ar",
                "48000",
                "-f",
                "f32le",
                "-",
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let samples: Vec<_> = output
            .stdout
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()) as f64)
            .collect();
        assert!(samples.len() > 10000);
        let (mut re, mut im) = (0., 0.);
        for (i, value) in samples.iter().enumerate() {
            let phase = std::f64::consts::TAU * frequency * i as f64 / 48000.;
            re += value * phase.cos();
            im += value * phase.sin();
        }
        re.hypot(im) / samples.len() as f64
    }
    gst::init().unwrap();
    let folder = std::env::temp_dir().join(format!("capra-voice-activity-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let mkv = folder.join("recording.mkv");
    let audio = AudioSession::from_sources(
        Some(super::windows_sources::clocked(
            "audiotestsrc is-live=true freq=440 volume=0.2",
            "desktop_clock",
        )),
        Some(super::windows_sources::clocked(
            "audiotestsrc name=voice is-live=true freq=880 volume=0",
            "microphone_clock",
        )),
        0.6,
        1.5,
    );
    let desc = format!("matroskamux name=mux streamable=true ! filesink location={} videotestsrc is-live=true ! video/x-raw,width=160,height=120,framerate=10/1 ! x264enc tune=zerolatency ! h264parse ! queue ! mux.video_0 {}", quote(&mkv.to_string_lossy()), audio.pipeline_branches());
    let pipeline = gst::parse::launch(&desc)
        .unwrap()
        .downcast::<gst::Pipeline>()
        .unwrap();
    audio.attach_pipeline(&pipeline).unwrap();
    pipeline.set_state(gst::State::Playing).unwrap();
    let voice = pipeline.by_name("voice").unwrap();
    std::thread::sleep(Duration::from_millis(800));
    voice.set_property("volume", 0.6_f64);
    std::thread::sleep(Duration::from_millis(800));
    voice.set_property("volume", 0_f64);
    std::thread::sleep(Duration::from_millis(800));
    let stopped = crate::recording::finish_pipeline(&pipeline, Duration::from_secs(3));
    pipeline.set_state(gst::State::Null).unwrap();
    stopped.unwrap();
    let mp4 = crate::media::convert_mkv(&mkv, true, |_| {}).unwrap().mp4;
    for time in ["0.3", "1.1", "1.9"] {
        assert!(
            magnitude(&mkv, 0, time, 440.) > 0.02,
            "desktop MKV lost at {time}"
        );
        assert!(
            magnitude(&mp4, 1, time, 440.) > 0.02,
            "desktop MP4 lost at {time}"
        );
        assert!(
            magnitude(&mp4, 0, time, 440.) > 0.015,
            "desktop mix lost at {time}"
        );
    }
    for (path, track) in [(&mkv, 1), (&mp4, 2), (&mp4, 0)] {
        assert!(
            magnitude(path, track, "1.1", 880.) > 0.1,
            "active microphone missing: {} track {track}",
            path.display()
        );
        assert!(magnitude(path, track, "0.3", 880.) < 0.002);
        assert!(magnitude(path, track, "1.9", 880.) < 0.002);
    }
    std::fs::remove_dir_all(folder).unwrap();
}
