use serde_json::Value;
use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::Stdio,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug)]
pub struct ConversionResult {
    pub mp4: PathBuf,
    pub mkv_retained: bool,
    pub warning: Option<String>,
}
struct TemporaryFile(PathBuf);
impl Drop for TemporaryFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}
fn probe(path: &Path, count: bool) -> Result<Value, String> {
    let mut cmd = crate::platform::command("ffprobe");
    cmd.args(["-v", "error"]);
    if count {
        cmd.arg("-count_packets");
    }
    let result = cmd
        .args([
            "-show_entries",
            "stream=index,codec_type,nb_read_packets:stream_disposition=default:stream_tags=title,handler_name:format=duration,format_name:format_tags=encoder",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .map_err(|e| format!("無法執行 ffprobe，請安裝 FFmpeg: {e}"))?;
    if !result.status.success() {
        return Err(format!(
            "無法讀取影片 {}: {}",
            path.display(),
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    serde_json::from_slice(&result.stdout).map_err(|e| format!("無法讀取影片資訊: {e}"))
}
fn has_video(info: &Value) -> bool {
    info["streams"]
        .as_array()
        .is_some_and(|streams| streams.iter().any(|s| s["codec_type"] == "video"))
}
fn duration(info: &Value) -> Option<f64> {
    info["format"]["duration"]
        .as_str()?
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n > 0.0)
}

fn track_title(info: &Value, stream: &Value) -> Option<String> {
    let tags = stream["tags"].as_object()?;
    let raw = tags.get("title").and_then(Value::as_str).or_else(|| {
        tags.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("title"))
            .and_then(|(_, v)| v.as_str())
    })?;
    // matroskamux serializes generic string tags; TrackName itself is correct,
    // but ffprobe merges generic TITLE over it. Decode only this known writer.
    if raw.starts_with('"')
        && info["format"]["tags"]["encoder"]
            .as_str()
            .is_some_and(|s| s.contains("GStreamer"))
    {
        use std::str::FromStr;
        if let Ok(tags) = gstreamer::Structure::from_str(&format!("tags,title=(string){raw}")) {
            if let Ok(title) = tags.get::<String>("title") {
                return Some(title);
            }
        }
    }
    Some(raw.to_string())
}
fn audio_titles(info: &Value) -> Vec<Option<String>> {
    info["streams"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["codec_type"] == "audio")
        .map(|s| track_title(info, s))
        .collect()
}
fn audio_metadata(info: &Value, offset: usize) -> Vec<String> {
    let mut result = Vec::new();
    for (index, title) in audio_titles(info).into_iter().enumerate() {
        let index = index + offset;
        if let Some(title) = title {
            for key in ["title", "handler_name"] {
                result.push(format!("-metadata:s:a:{index}"));
                result.push(format!("{key}={title}"));
            }
        }
    }
    result
}

// Mix only capra's known independent sources, never foreign language tracks.
fn needs_playback_mix(info: &Value) -> bool {
    let names = audio_titles(info);
    names.len() > 1
        && names.iter().all(|s| {
            matches!(
                s.as_deref(),
                Some("Desktop Audio" | "Microphone" | "Click Effects")
            )
        })
        && names.iter().collect::<std::collections::HashSet<_>>().len() == names.len()
}
fn playback_mix_filter(count: usize) -> String {
    let mut graph = Vec::new();
    for i in 0..count {
        // Fill delayed starts and timestamp gaps rather than moving speech earlier.
        graph.push(format!("[0:a:{i}]aresample=48000:async=1:first_pts=0,aformat=sample_fmts=fltp:channel_layouts=stereo[capra_mix_{i}]"));
    }
    let inputs: String = (0..count).map(|i| format!("[capra_mix_{i}]")).collect();
    graph.push(format!("{inputs}amix=inputs={count}:duration=longest:normalize=0,alimiter=limit=0.95:level=0:latency=1[capra_playback_mix]"));
    graph.join(";")
}
fn original_output(output: &Value, mixed: bool) -> Result<Value, String> {
    let mut result = output.clone();
    if mixed {
        let streams = result["streams"]
            .as_array_mut()
            .ok_or("缺少輸出軌道，MKV 已保留")?;
        let index = streams
            .iter()
            .position(|s| s["codec_type"] == "audio")
            .ok_or("缺少混音軌，MKV 已保留")?;
        let mix = streams.remove(index);
        if mix["tags"]["handler_name"] != "Playback Mix"
            || mix["disposition"]["default"].as_u64() != Some(1)
        {
            return Err("預設混音軌未正確建立，MKV 已保留".into());
        }
        if streams
            .iter()
            .any(|s| s["codec_type"] == "audio" && s["disposition"]["default"].as_u64() != Some(0))
        {
            return Err("原始音軌不應覆蓋預設混音播放，MKV 已保留".into());
        }
    }
    Ok(result)
}
fn validate_playback_mix(
    output: &Value,
    packets: &std::collections::HashMap<u64, PacketSpan>,
) -> Result<(), String> {
    let streams = output["streams"].as_array().ok_or("缺少輸出軌道")?;
    let span = |s: &Value| packets.get(&s["index"].as_u64().unwrap_or(u64::MAX));
    let mut audio = streams.iter().filter(|s| s["codec_type"] == "audio");
    let mixed = audio
        .next()
        .and_then(span)
        .ok_or("混音軌沒有資料，MKV 已保留")?;
    let originals: Vec<_> = audio.filter_map(span).collect();
    let start = originals
        .iter()
        .filter_map(|s| s.start)
        .chain(
            streams
                .iter()
                .filter(|s| s["codec_type"] == "video")
                .filter_map(|s| span(s).and_then(|p| p.start)),
        )
        .reduce(f64::min)
        .ok_or("原始軌道缺少時間戳")?;
    let end = originals
        .iter()
        .filter_map(|s| s.end)
        .reduce(f64::max)
        .ok_or("原始音軌缺少結尾")?;
    if mixed.count == 0
        || mixed.start.is_none_or(|v| (v - start).abs() > 0.12)
        || mixed.end.is_none_or(|v| (v - end).abs() > 0.12)
    {
        return Err("混音軌時間線不完整，MKV 已保留".into());
    }
    Ok(())
}

#[derive(Default, Debug, Clone)]
struct PacketSpan {
    count: u64,
    start: Option<f64>,
    end: Option<f64>,
    max_duration: f64,
}
fn packet_spans(path: &Path) -> Result<std::collections::HashMap<u64, PacketSpan>, String> {
    let mut child = crate::platform::command("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "packet=stream_index,pts_time,dts_time,duration_time,size",
            "-of",
            "compact=p=0:nk=0",
        ])
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("無法驗證音軌時間線: {e}"))?;
    let mut spans = std::collections::HashMap::<u64, PacketSpan>::new();
    let reader = BufReader::new(child.stdout.take().ok_or("無法讀取音軌驗證結果")?);
    for line in reader.lines() {
        let line = line.map_err(|e| format!("讀取音軌時間線失敗: {e}"))?;
        let values: std::collections::HashMap<_, _> =
            line.split('|').filter_map(|v| v.split_once('=')).collect();
        let Some(index) = values
            .get("stream_index")
            .and_then(|v| v.parse::<u64>().ok())
        else {
            continue;
        };
        if values
            .get("size")
            .and_then(|v| v.parse::<u64>().ok())
            .is_none_or(|n| n == 0)
        {
            continue;
        }
        let span = spans.entry(index).or_default();
        span.count += 1;
        let pts = values
            .get("pts_time")
            .and_then(|v| v.parse::<f64>().ok())
            .or_else(|| values.get("dts_time").and_then(|v| v.parse::<f64>().ok()))
            .filter(|v| v.is_finite());
        let duration = values
            .get("duration_time")
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 0.)
            .unwrap_or(0.);
        span.max_duration = span.max_duration.max(duration);
        if let Some(pts) = pts {
            span.start = Some(span.start.map_or(pts, |v| v.min(pts)));
            let end = pts + duration;
            span.end = Some(span.end.map_or(end, |v| v.max(end)));
        }
    }
    if !child.wait().map_err(|e| e.to_string())?.success() {
        return Err("音軌封包驗證失敗，MKV 已保留".into());
    }
    Ok(spans)
}
fn validate_timelines(
    source: &Value,
    output: &Value,
    src: &std::collections::HashMap<u64, PacketSpan>,
    dst: &std::collections::HashMap<u64, PacketSpan>,
) -> Result<(), String> {
    let ordered = |info: &Value| -> Vec<Value> {
        let all = info["streams"].as_array().cloned().unwrap_or_default();
        all.iter()
            .filter(|s| s["codec_type"] == "video")
            .chain(all.iter().filter(|s| s["codec_type"] == "audio"))
            .cloned()
            .collect()
    };
    let a = ordered(source);
    let b = ordered(output);
    if a.len() != b.len() {
        return Err("轉換後音軌數量改變，MKV 已保留".into());
    }
    let start = |stream: &Value, map: &std::collections::HashMap<u64, PacketSpan>| {
        map.get(&stream["index"].as_u64().unwrap_or(u64::MAX))
            .and_then(|s| s.start)
    };
    let base_a = a
        .first()
        .and_then(|s| start(s, src))
        .ok_or("來源缺少可驗證的時間戳，MKV 已保留")?;
    let base_b = b
        .first()
        .and_then(|s| start(s, dst))
        .ok_or("轉換後缺少可驗證的時間戳，MKV 已保留")?;
    for (before, after) in a.iter().zip(&b) {
        let span_a = src
            .get(&before["index"].as_u64().unwrap_or(u64::MAX))
            .ok_or("來源軌道缺少封包，MKV 已保留")?;
        let span_b = dst
            .get(&after["index"].as_u64().unwrap_or(u64::MAX))
            .ok_or("輸出軌道缺少封包，MKV 已保留")?;
        if span_a.count == 0 || span_a.count != span_b.count {
            return Err("轉換前後軌道封包數量不符，MKV 已保留".into());
        }
        let (Some(a0), Some(a1), Some(b0), Some(b1)) =
            (span_a.start, span_a.end, span_b.start, span_b.end)
        else {
            return Err("音軌時間線無法確認，MKV 已保留".into());
        };
        let tolerance = 0.12_f64.max(2. * span_a.max_duration.max(span_b.max_duration));
        if ((a0 - base_a) - (b0 - base_b)).abs() > tolerance
            || ((a1 - base_a) - (b1 - base_b)).abs() > tolerance
        {
            return Err("轉換後音軌起訖時間不完整，MKV 已保留".into());
        }
    }
    Ok(())
}

/// Publish a verified MP4 without overwriting anything; only then apply retention.
pub fn convert_mkv(
    source: &Path,
    keep_mkv: bool,
    mut progress: impl FnMut(f32),
) -> Result<ConversionResult, String> {
    if !source
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("mkv"))
    {
        return Err("請選擇 MKV 檔案".into());
    }
    let source_info = probe(source, false)?;
    let source_packets = packet_spans(source)?;
    if !has_video(&source_info)
        || !source_info["format"]["format_name"]
            .as_str()
            .unwrap_or("")
            .contains("matroska")
    {
        return Err("來源不是含有畫面的 MKV 錄影".into());
    }
    let source_streams = source_info["streams"]
        .as_array()
        .ok_or("來源缺少影音軌道")?;
    if source_streams
        .iter()
        .filter(|s| s["codec_type"] == "video")
        .count()
        != 1
        || source_streams
            .iter()
            .any(|s| s["codec_type"] != "video" && s["codec_type"] != "audio")
    {
        return Err("此 MKV 含有額外影像、字幕或附件軌道，目前不支援完整轉換；來源已保留".into());
    }
    let mixed = needs_playback_mix(&source_info);
    let audio_count = audio_titles(&source_info).len();
    let folder = parent(source);
    let size = source.metadata().map_err(|e| e.to_string())?.len();
    let available = fs2::available_space(folder).map_err(|e| format!("無法讀取磁碟空間: {e}"))?;
    let mix_bytes = if mixed {
        let seconds = source_streams
            .iter()
            .filter(|s| s["codec_type"] == "audio")
            .filter_map(|s| source_packets.get(&s["index"].as_u64()?))
            .filter_map(|p| p.end)
            .reduce(f64::max)
            .unwrap_or(0.)
            .max(0.);
        (seconds * 24_000.).ceil() as u64
    } else {
        0
    };
    if available
        < size
            .saturating_add(mix_bytes)
            .saturating_add(64 * 1024 * 1024)
    {
        return Err("磁碟空間不足以產生 MP4，MKV 已保留；請清出空間後重試".into());
    }
    let stem = source.file_stem().ok_or("無效檔名")?.to_string_lossy();
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let temp = TemporaryFile(folder.join(format!(
        ".{stem}.converting-{}-{nonce}.mp4",
        std::process::id()
    )));
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp.0)
        .map_err(|e| format!("無法建立暫存 MP4: {e}"))?;
    let log = TemporaryFile(temp.0.with_extension("log"));
    let stderr = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&log.0)
        .map_err(|e| format!("無法建立轉換紀錄: {e}"))?;
    let mut command = crate::platform::command("ffmpeg");
    command
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostats",
            "-y",
            "-i",
        ])
        .arg(source);
    if mixed {
        command.args([
            "-filter_complex",
            &playback_mix_filter(audio_count),
            "-map",
            "0:v:0",
            "-map",
            "[capra_playback_mix]",
            "-map",
            "0:a?",
            "-c",
            "copy",
            "-c:a:0",
            "aac",
            "-b:a:0",
            "192k",
            "-metadata:s:a:0",
            "title=Playback Mix",
            "-metadata:s:a:0",
            "handler_name=Playback Mix",
            "-disposition:a:0",
            "default",
        ]);
        for i in 1..=audio_count {
            command.args([format!("-disposition:a:{i}"), "0".into()]);
        }
    } else {
        command.args(["-map", "0:v:0", "-map", "0:a?", "-c", "copy"]);
    }
    let mut child = command
        .args(["-movflags", "+faststart", "-progress", "pipe:1"])
        .args(audio_metadata(&source_info, usize::from(mixed)))
        .arg(&temp.0)
        .stdout(Stdio::piped())
        .stderr(stderr)
        .spawn()
        .map_err(|e| format!("無法執行 ffmpeg，請安裝 FFmpeg；MKV 已保留: {e}"))?;
    progress(0.0);
    let total = duration(&source_info);
    let reader = BufReader::new(child.stdout.take().ok_or("無法讀取轉換進度")?);
    for line in reader.lines() {
        let Ok(line) = line else { break };
        if let (Some(us), Some(total)) = (
            line.strip_prefix("out_time_us=")
                .and_then(|s| s.parse::<f64>().ok()),
            total,
        ) {
            progress((us / 1_000_000.0 / total).clamp(0.0, 0.99) as f32);
        }
        if total.is_none() {
            if let Some(bytes) = line
                .strip_prefix("total_size=")
                .and_then(|s| s.parse::<f64>().ok())
            {
                progress((bytes / (size.max(1) as f64)).clamp(0.0, 0.99) as f32);
            }
        }
    }
    let status = child.wait().map_err(|e| format!("等待轉換失敗: {e}"))?;
    if !status.success() {
        let details = fs::read_to_string(&log.0).unwrap_or_default();
        let tail: String = details
            .chars()
            .rev()
            .take(2000)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        return Err(format!("MP4 轉換失敗，MKV 已保留: {tail}"));
    }
    let output_info = probe(&temp.0, true)?;
    let output_packets = packet_spans(&temp.0)?;
    let originals = original_output(&output_info, mixed)?;
    validate_timelines(&source_info, &originals, &source_packets, &output_packets)?;
    if mixed {
        validate_playback_mix(&output_info, &output_packets)?;
    }
    let streams = output_info["streams"]
        .as_array()
        .ok_or("轉換結果缺少影音軌道，MKV 已保留")?;
    let expected_titles = audio_titles(&source_info);
    let actual_audio: Vec<_> = streams
        .iter()
        .filter(|s| s["codec_type"] == "audio")
        .collect();
    for (index, title) in expected_titles.iter().enumerate() {
        if let Some(title) = title {
            if actual_audio
                .get(index + usize::from(mixed))
                .and_then(|s| s["tags"]["handler_name"].as_str())
                != Some(title.as_str())
            {
                return Err("MP4 音軌名稱未完整保留，MKV 已保留".into());
            }
        }
    }
    let source_audio = source_info["streams"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["codec_type"] == "audio")
        .count();
    let output_audio = streams
        .iter()
        .filter(|s| s["codec_type"] == "audio")
        .count();
    if !has_video(&output_info)
        || duration(&output_info).is_none()
        || source_audio + usize::from(mixed) != output_audio
        || streams.iter().any(|s| {
            s["nb_read_packets"]
                .as_str()
                .and_then(|n| n.parse::<u64>().ok())
                .unwrap_or(0)
                == 0
        })
    {
        return Err("轉換結果沒有完整的影音資料，MKV 已保留".into());
    }
    crate::platform::sync_file(&temp.0).map_err(|e| format!("寫入 MP4 失敗，MKV 已保留: {e}"))?;
    let mut index = 0_u32;
    let output = loop {
        let target = if index == 0 {
            source.with_extension("mp4")
        } else {
            folder.join(format!("{stem}_converted_{index}.mp4"))
        };
        match crate::platform::publish_no_replace(&temp.0, &target) {
            Ok(()) => break target,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                index = index.checked_add(1).ok_or("同名輸出過多")?;
            }
            Err(e) => return Err(format!("發布 MP4 失敗，MKV 已保留: {e}")),
        }
    };
    crate::platform::sync_directory(folder)
        .map_err(|e| format!("MP4 已產生但無法確認目錄寫入，MKV 已保留: {e}"))?;
    let mut warning = None;
    let mut mkv_retained = true;
    if !keep_mkv {
        match fs::remove_file(source) {
            Ok(()) => {
                mkv_retained = false;
            }
            Err(e) => {
                warning = Some(format!("MP4 已完成，但無法刪除 MKV: {e}"));
            }
        }
    }
    progress(1.0);
    Ok(ConversionResult {
        mp4: output,
        mkv_retained,
        warning,
    })
}

pub fn recoverable_files(directory: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(format!("無法掃描錄影資料夾: {e}")),
    };
    let mut pending = vec![];
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("recording_"))
            && path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("mkv"))
            && entry.metadata().is_ok_and(|m| m.is_file() && m.len() > 0)
            && !path.with_extension("mp4").exists()
        {
            pending.push(path);
        }
    }
    pending.sort();
    Ok(pending)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        process::Command,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    #[test]
    fn missing_mix_tail_or_default_disposition_blocks_publication() {
        use std::collections::HashMap;
        let info = serde_json::json!({"streams":[
            {"index":0,"codec_type":"video"},
            {"index":1,"codec_type":"audio","tags":{"handler_name":"Playback Mix"},"disposition":{"default":1}},
            {"index":2,"codec_type":"audio","disposition":{"default":0}},
            {"index":3,"codec_type":"audio","disposition":{"default":0}}
        ]});
        let mut packets = HashMap::from_iter((0..4).map(|i| {
            (
                i,
                PacketSpan {
                    count: 100,
                    start: Some(0.),
                    end: Some(10.),
                    max_duration: 0.022,
                },
            )
        }));
        assert!(original_output(&info, true).is_ok());
        assert!(validate_playback_mix(&info, &packets).is_ok());
        packets.get_mut(&1).unwrap().end = Some(9.);
        assert!(validate_playback_mix(&info, &packets).is_err());
        let mut incorrect = info.clone();
        incorrect["streams"][1]["disposition"]["default"] = 0.into();
        assert!(original_output(&incorrect, true).is_err());
        incorrect = info;
        incorrect["streams"][2]["disposition"]["default"] = 1.into();
        assert!(original_output(&incorrect, true).is_err());
    }
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!(
                "recorder-media-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn video(&self) -> PathBuf {
            let p = self.0.join("recording_測試 with spaces.mkv");
            assert!(Command::new("ffmpeg")
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=160x120:rate=30",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=sample_rate=48000",
                    "-t",
                    "2",
                    "-c:v",
                    "libx264",
                    "-preset",
                    "ultrafast",
                    "-g",
                    "15",
                    "-c:a",
                    "aac",
                    "-ac",
                    "2"
                ])
                .arg(&p)
                .status()
                .unwrap()
                .success());
            p
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn missing_audio_tail_and_packets_block_source_deletion() {
        use std::collections::HashMap;
        let info = serde_json::json!({"streams":[{"index":0,"codec_type":"video"},{"index":1,"codec_type":"audio"}]});
        let source = HashMap::from([
            (
                0,
                PacketSpan {
                    count: 300,
                    start: Some(0.),
                    end: Some(10.),
                    max_duration: 0.033,
                },
            ),
            (
                1,
                PacketSpan {
                    count: 470,
                    start: Some(0.),
                    end: Some(10.),
                    max_duration: 0.022,
                },
            ),
        ]);
        let mut output = source.clone();
        assert!(validate_timelines(&info, &info, &source, &output).is_ok());
        output.get_mut(&1).unwrap().end = Some(8.);
        assert!(validate_timelines(&info, &info, &source, &output).is_err());
        output = source.clone();
        output.get_mut(&1).unwrap().count -= 1;
        assert!(validate_timelines(&info, &info, &source, &output).is_err());
    }
    #[test]
    fn successful_conversion_keeps_mkv_when_requested() {
        let f = Fixture::new();
        let src = f.video();
        let mut progress = vec![];
        let r = convert_mkv(&src, true, |p| progress.push(p)).unwrap();
        assert!(src.exists());
        assert!(r.mp4.exists());
        assert!(r.mkv_retained);
        assert_eq!(progress.last(), Some(&1.0));
    }
    #[test]
    fn deletes_mkv_only_after_successful_mp4_publication() {
        let f = Fixture::new();
        let src = f.video();
        let r = convert_mkv(&src, false, |_| {}).unwrap();
        assert!(!src.exists());
        assert!(r.mp4.exists());
        assert!(!r.mkv_retained);
    }
    #[test]
    fn failed_conversion_preserves_source_and_existing_mp4() {
        let f = Fixture::new();
        let src = f.0.join("recording_broken.mkv");
        fs::write(&src, b"truncated header").unwrap();
        let dst = src.with_extension("mp4");
        fs::write(&dst, b"existing video").unwrap();
        assert!(convert_mkv(&src, false, |_| {}).is_err());
        assert_eq!(fs::read(&src).unwrap(), b"truncated header");
        assert_eq!(fs::read(&dst).unwrap(), b"existing video");
    }
    #[test]
    fn existing_mp4_is_never_overwritten() {
        let f = Fixture::new();
        let src = f.video();
        let dst = src.with_extension("mp4");
        fs::write(&dst, b"keep me").unwrap();
        let r = convert_mkv(&src, true, |_| {}).unwrap();
        assert_ne!(r.mp4, dst);
        assert_eq!(fs::read(dst).unwrap(), b"keep me");
    }
    #[test]
    fn detects_unfinished_recordings_but_not_retained_completed_ones() {
        let f = Fixture::new();
        let pending = f.0.join("recording_pending.mkv");
        fs::write(&pending, b"data").unwrap();
        fs::write(f.0.join("recording_done.mkv"), b"data").unwrap();
        fs::write(f.0.join("recording_done.mp4"), b"done").unwrap();
        fs::write(f.0.join("recording_empty.mkv"), b"").unwrap();
        fs::write(f.0.join("other.mkv"), b"data").unwrap();
        assert_eq!(recoverable_files(&f.0).unwrap(), vec![pending]);
    }
    #[test]
    fn truncated_mkv_can_be_remuxed_without_deleting_source() {
        let f = Fixture::new();
        let src = f.video();
        let file = fs::OpenOptions::new().write(true).open(&src).unwrap();
        let size = file.metadata().unwrap().len();
        file.set_len(size * 3 / 4).unwrap();
        drop(file);
        let r = convert_mkv(&src, true, |_| {}).unwrap();
        assert!(r.mp4.exists());
        assert!(src.exists());
    }
    #[test]
    fn unsupported_extra_tracks_never_allow_source_deletion() {
        let f = Fixture::new();
        let original = f.video();
        let src = f.0.join("recording_multiple.mkv");
        assert!(Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-i"])
            .arg(original)
            .args(["-map", "0:v:0", "-map", "0:v:0", "-map", "0:a:0", "-c", "copy"])
            .arg(&src)
            .status()
            .unwrap()
            .success());
        assert!(convert_mkv(&src, false, |_| {}).is_err());
        assert!(src.exists());
    }
    #[test]
    fn streamable_mkv_reports_progress_without_duration_metadata() {
        let f = Fixture::new();
        let original = f.video();
        let src = f.0.join("recording_live.mkv");
        assert!(Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-i"])
            .arg(original)
            .args(["-c", "copy", "-live", "1"])
            .arg(&src)
            .status()
            .unwrap()
            .success());
        assert!(duration(&probe(&src, false).unwrap()).is_none());
        let mut progress = vec![];
        convert_mkv(&src, true, |p| progress.push(p)).unwrap();
        assert!(progress.iter().any(|p| *p > 0.0 && *p < 1.0));
    }
}
