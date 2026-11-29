use crate::{
    lifecycle::Phase,
    settings::{Settings, VideoBackend},
};
#[cfg(target_os = "linux")]
use ashpd::desktop::screencast::{CursorMode, PersistMode, Screencast, SourceType};
use gstreamer::{self as gst, prelude::*};
use std::{
    path::Path,
    sync::mpsc::{Receiver, TryRecvError},
    time::{Duration, Instant},
};

#[cfg(test)]
use std::process::Command;
#[cfg(target_os = "linux")]
use std::{future::Future, os::fd::AsRawFd};

pub const MIN_FREE_BYTES: u64 = 256 * 1024 * 1024;
pub fn log_event(message: std::fmt::Arguments<'_>) {
    trace_event(message);
}
pub(crate) fn trace_event(message: std::fmt::Arguments<'_>) {
    crate::diagnostics::record(message);
    if std::env::var_os("CAPRA_TRACE").is_some() {
        eprintln!("{message}");
    }
}

pub fn quote(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}
fn stopped(stop: &Receiver<()>) -> bool {
    matches!(stop.try_recv(), Ok(()) | Err(TryRecvError::Disconnected))
}
#[cfg(target_os = "linux")]
async fn interruptible<F, T>(future: F, stop: &Receiver<()>) -> Result<Option<T>, String>
where
    F: Future<Output = Result<T, ashpd::Error>>,
{
    let mut future = Box::pin(future);
    loop {
        if stopped(stop) {
            return Ok(None);
        }
        match async_std::future::timeout(Duration::from_millis(100), future.as_mut()).await {
            Ok(result) => return result.map(Some).map_err(|e| format!("螢幕授權失敗: {e}")),
            Err(_) => continue,
        }
    }
}
struct PipelineGuard(gst::Pipeline);
impl Drop for PipelineGuard {
    fn drop(&mut self) {
        let _ = self.0.set_state(gst::State::Null);
    }
}

/// Only a real EOS is a successful finalization; bus inactivity is not success.
pub fn finish_pipeline(pipeline: &gst::Pipeline, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    let bus = pipeline.bus().ok_or("無法取得影音訊息匯流排")?;
    let sources = pipeline
        .iterate_sources()
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("無法取得錄影來源: {e}"))?;
    trace_event(format_args!(
        "STOP_TRACE source count {}: {:?}",
        sources.len(),
        sources.iter().map(|s| s.name()).collect::<Vec<_>>()
    ));
    if sources.is_empty() {
        return Err("無法送出停止事件".into());
    }
    // Each source must receive EOS independently. Sending through the whole bin
    // synchronously can wait on one branch before other mux inputs get their EOS.
    let mut pending = sources.len();
    let mut accepted = false;
    let (tx, rx) = std::sync::mpsc::channel();
    for source in sources {
        let tx = tx.clone();
        source.call_async(move |source| {
            trace_event(format_args!("STOP_TRACE send EOS {} begin", source.name()));
            let accepted = source.send_event(gst::event::Eos::new());
            trace_event(format_args!(
                "STOP_TRACE send EOS {} end {accepted}",
                source.name()
            ));
            let _ = tx.send(accepted);
        });
    }
    drop(tx);
    loop {
        for sent in rx.try_iter() {
            pending -= 1;
            accepted |= sent;
        }
        if pending == 0 && !accepted {
            return Err("無法送出停止事件".into());
        }
        if Instant::now() >= deadline {
            return Err("等待錄影收尾逾時".into());
        }
        if let Some(msg) = bus.timed_pop_filtered(
            gst::ClockTime::from_mseconds(100),
            &[gst::MessageType::Eos, gst::MessageType::Error],
        ) {
            match msg.view() {
                gst::MessageView::Eos(..) => return Ok(()),
                gst::MessageView::Error(e) => return Err(format!("錄影收尾失敗: {}", e.error())),
                _ => {}
            }
        }
    }
}

fn studio_source_supported(backend: VideoBackend, interactive: bool) -> bool {
    interactive
        && if cfg!(windows) {
            matches!(backend, VideoBackend::Auto | VideoBackend::WindowsDesktop)
        } else {
            matches!(backend, VideoBackend::Auto | VideoBackend::X11)
        }
}
fn finalize_recording(
    pipeline: &gst::Pipeline,
    path: &Path,
    ended: bool,
    error: Option<String>,
) -> Result<bool, String> {
    crate::recording::trace_event(format_args!("STOP_TRACE eos begin"));
    let eos = if ended {
        Ok(())
    } else {
        finish_pipeline(pipeline, Duration::from_secs(30))
    };
    trace_event(format_args!("STOP_TRACE eos end {eos:?}; null begin"));
    let closed = pipeline
        .set_state(gst::State::Null)
        .map_err(|e| format!("關閉錄影檔失敗: {e}"));
    trace_event(format_args!("STOP_TRACE null end {closed:?}; sync begin"));
    let synced = crate::platform::sync_file(path).map_err(|e| format!("寫入 MKV 失敗: {e}"));
    crate::recording::trace_event(format_args!("STOP_TRACE sync end {synced:?}"));
    // Report recovery only after closing the sink and checking the actual file.
    let retained = path.metadata().is_ok_and(|m| m.is_file() && m.len() > 0);
    let mut failures = Vec::new();
    if let Some(error) = error {
        failures.push(error);
    }
    if let Err(error) = eos {
        failures.push(error);
    }
    if let Err(error) = closed {
        failures.push(error);
    }
    if let Err(error) = synced {
        failures.push(error);
    }
    if !retained {
        failures.push(format!(
            "未寫入有效錄影資料，沒有可救援的影片（{}）",
            path.display()
        ));
    }
    if failures.is_empty() {
        Ok(true)
    } else {
        if retained {
            failures.push(format!("MKV 已保留於 {}，可從救援頁重試", path.display()));
        }
        Err(failures.join("；"))
    }
}

pub fn record(
    settings: &Settings,
    path: &Path,
    stop: &Receiver<()>,
    report: impl Fn(Phase, String),
) -> Result<bool, String> {
    record_with_studio(settings, path, stop, Default::default(), report)
}
pub fn record_with_studio(
    settings: &Settings,
    path: &Path,
    stop: &Receiver<()>,
    control: std::sync::Arc<crate::studio::StudioControl>,
    report: impl Fn(Phase, String),
) -> Result<bool, String> {
    async_std::task::block_on(async {
        #[cfg(target_os = "linux")]
        let mut portal_session = None;
        #[cfg(target_os = "linux")]
        let mut pipewire_fd = None;
        let result:Result<bool,String>=async {
   #[cfg(target_os="linux")]
   macro_rules! wait { ($future:expr) => {match interruptible($future,stop).await? {Some(value)=>value,None=>return Ok(false)}}; }
   let fps=settings.target_fps;let bitrate=settings.video_bitrate;
   if settings.studio.enabled() && !studio_source_supported(settings.video_backend,crate::platform::interactive_supported()){return Err("互動效果僅支援原生桌面來源（Ubuntu X11／Windows），不支援 Portal 視窗來源".into());}
   let source:String={
       #[cfg(target_os="linux")]
       {
   let wayland=match settings.video_backend {VideoBackend::Auto=>std::env::var("XDG_SESSION_TYPE").map(|s|s.eq_ignore_ascii_case("wayland")).unwrap_or(false),VideoBackend::WaylandPipeWire=>true,VideoBackend::X11=>false,VideoBackend::WindowsDesktop=>return Err("Windows 畫面來源僅可在 Windows 使用".into())};
   if wayland{
    report(Phase::Starting,"請在系統視窗選擇要錄製的螢幕或視窗".into());
    let proxy=wait!(Screencast::new());
    portal_session=Some(wait!(proxy.create_session()));
    let session=portal_session.as_ref().unwrap();
    wait!(proxy.select_sources(session,CursorMode::Embedded,SourceType::Monitor|SourceType::Window,false,None,PersistMode::DoNot));
    let identifier=ashpd::WindowIdentifier::default();
    let response=wait!(proxy.start(session,&identifier)).response().map_err(|e|format!("畫面選擇已取消: {e}"))?;
    let node_id=response.streams().first().ok_or("未選取任何畫面")?.pipe_wire_node_id();
    let fd=wait!(proxy.open_pipe_wire_remote(session));let raw_fd=fd.as_raw_fd();pipewire_fd=Some(fd);
    format!("pipewiresrc fd={raw_fd} path={node_id} do-timestamp=true keepalive-time=1000")
   }else{"ximagesrc use-damage=0".into()}

       }
       #[cfg(target_os="windows")]
       {"d3d11screencapturesrc monitor-index=0 show-cursor=true do-timestamp=true".into()}
   };
   if stopped(stop){return Ok(false);}
   let video=format!("{source} ! videoconvert ! videorate ! video/x-raw,framerate={fps}/1 ! videoconvert ! video/x-raw,format=BGRA ! identity name=studio_overlay ! videoconvert ! queue ! x264enc tune=zerolatency speed-preset=veryfast bitrate={bitrate} key-int-max={} ! h264parse ! queue ! mux.",fps*2);
   let audio=crate::audio::AudioSession::start(&settings.audio,settings.record_system,settings.record_mic,if settings.system_muted{0.}else{settings.system_volume},if settings.mic_muted{0.}else{settings.mic_volume})?;
   let mut studio=crate::studio::StudioSession::start(&settings.studio,control)?;
   let effect_index=usize::from(settings.record_system)+usize::from(settings.record_mic);
   let effects=studio.audio_branch(effect_index);
   let audio_branches=audio.pipeline_branches();
   let desc=format!("matroskamux name=mux streamable=true max-cluster-duration=2000000000 ! filesink location={} {video} {audio_branches} {effects}",quote(&path.to_string_lossy()));
   let pipeline=gst::parse::launch(&desc).map_err(|e|format!("建立錄影管線失敗: {e}"))?.dynamic_cast::<gst::Pipeline>().map_err(|_|"無法建立錄影管線")?;
   let guard=PipelineGuard(pipeline);let pipeline=&guard.0;
   audio.attach_pipeline(pipeline)?;
   studio.attach_pipeline(pipeline)?;
   pipeline.set_state(gst::State::Playing).map_err(|e|format!("啟動錄影失敗: {e}"))?;
   report(Phase::Recording,format!("錄影中 → {}",path.display()));
   let bus=pipeline.bus().ok_or("無法取得錄影訊息")?;let mut last_disk_check=Instant::now();let mut ended=false;let mut runtime_error=None;
   loop{
    if stopped(stop){break;}
    if let Err(e)=audio.check().and_then(|_|studio.check()){runtime_error=Some(e);break;}
    if let Some(msg)=bus.timed_pop_filtered(gst::ClockTime::from_mseconds(100),&[gst::MessageType::Eos,gst::MessageType::Error]){
     match msg.view(){gst::MessageView::Eos(..)=>{ended=true;break;},gst::MessageView::Error(e)=>{runtime_error=Some(format!("錄影失敗 [{}]: {} ({})",e.src().map(|s|s.path_string().to_string()).unwrap_or_default(),e.error(),e.debug().map(|s|s.to_string()).unwrap_or_default()));break;},_=>{}}
    }
    if last_disk_check.elapsed()>=Duration::from_secs(2){
     let available=fs2::available_space(path.parent().unwrap_or(Path::new("."))).map_err(|e|format!("無法監控磁碟空間: {e}"))?;
     let recorded=path.metadata().map(|m|m.len()).unwrap_or(0);
     if available<recorded.saturating_add(MIN_FREE_BYTES){report(Phase::Saving,"磁碟空間不足，已提前停止並保留轉換所需空間".into());break;}
     last_disk_check=Instant::now();
    }
   }
   report(Phase::Saving,"正在完成 MKV 寫入，請稍候…".into());
   crate::recording::trace_event(format_args!("STOP_TRACE prepare audio begin"));
   audio.prepare_stop();
   trace_event(format_args!("STOP_TRACE prepare audio end; click audio begin"));
   studio.finish_audio();
   crate::recording::trace_event(format_args!("STOP_TRACE click audio end"));
   finalize_recording(pipeline,path,ended,runtime_error)
  }.await;
        #[cfg(target_os = "linux")]
        if let Some(session) = portal_session {
            let _ = async_std::future::timeout(Duration::from_secs(5), session.close()).await;
        }
        #[cfg(target_os = "linux")]
        drop(pipewire_fd);
        result
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_recording_does_not_claim_a_recoverable_mkv() {
        gst::init().unwrap();
        let path =
            std::env::temp_dir().join(format!("capra-empty-stop-{}.mkv", std::process::id()));
        std::fs::write(&path, b"").unwrap();
        let pipeline = gst::Pipeline::new();
        let error =
            finalize_recording(&pipeline, &path, true, Some("capture source failed".into()))
                .unwrap_err();
        assert!(error.contains("capture source failed"));
        assert!(error.contains("未寫入"));
        assert!(!error.contains("已保留"));
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn portal_window_source_cannot_use_desktop_studio_geometry() {
        assert!(!studio_source_supported(
            VideoBackend::WaylandPipeWire,
            true
        ));
        assert!(!studio_source_supported(VideoBackend::Auto, false));
        assert!(studio_source_supported(VideoBackend::Auto, true));
    }
    #[test]
    fn runtime_policy_failure_still_finishes_and_syncs_mkv() {
        gst::init().unwrap();
        let dir =
            std::env::temp_dir().join(format!("capra-safe-policy-stop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("recording_policy_failure.mkv");
        let description=format!("videotestsrc is-live=true ! video/x-raw,width=160,height=120,framerate=10/1 ! x264enc tune=zerolatency ! h264parse ! matroskamux streamable=true ! filesink location={}",quote(&path.to_string_lossy()));
        let pipeline = gst::parse::launch(&description)
            .unwrap()
            .downcast::<gst::Pipeline>()
            .unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        std::thread::sleep(Duration::from_millis(400));
        assert!(
            finalize_recording(&pipeline, &path, false, Some("audio route failed".into()))
                .unwrap_err()
                .contains("MKV")
        );
        assert!(path.metadata().unwrap().len() > 0);
        crate::media::convert_mkv(&path, true, |_| {}).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn finalization_requires_eos_not_just_an_idle_bus() {
        gst::init().unwrap();
        let pipeline = gst::parse::launch("videotestsrc is-live=true ! fakesink name=sink")
            .unwrap()
            .dynamic_cast::<gst::Pipeline>()
            .unwrap();
        let guard = PipelineGuard(pipeline);
        let sink = guard.0.by_name("sink").unwrap();
        sink.static_pad("sink").unwrap().add_probe(
            gst::PadProbeType::EVENT_DOWNSTREAM,
            |_, info| {
                if info
                    .event()
                    .is_some_and(|e| matches!(e.view(), gst::EventView::Eos(_)))
                {
                    gst::PadProbeReturn::Drop
                } else {
                    gst::PadProbeReturn::Ok
                }
            },
        );
        guard.0.set_state(gst::State::Playing).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(finish_pipeline(&guard.0, Duration::from_millis(200))
            .unwrap_err()
            .contains("逾時"));
    }
    #[test]
    fn real_gstreamer_mkv_finalizes_and_converts_with_audio() {
        gst::init().unwrap();
        let dir = std::env::temp_dir().join(format!("recorder-gst-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("recording_test.mkv");
        let desc=format!("matroskamux name=mux streamable=true max-cluster-duration=2000000000 ! filesink location={} videotestsrc is-live=true ! video/x-raw,width=160,height=120,framerate=30/1 ! x264enc tune=zerolatency key-int-max=30 ! h264parse ! queue ! mux. audiotestsrc is-live=true ! audioconvert ! audio/x-raw,format=S16LE,rate=48000,channels=2 ! voaacenc bitrate=192000 ! aacparse ! queue ! mux.",quote(&path.to_string_lossy()));
        let guard = PipelineGuard(
            gst::parse::launch(&desc)
                .unwrap()
                .dynamic_cast::<gst::Pipeline>()
                .unwrap(),
        );
        guard.0.set_state(gst::State::Playing).unwrap();
        std::thread::sleep(Duration::from_millis(1200));
        finish_pipeline(&guard.0, Duration::from_secs(5)).unwrap();
        drop(guard);
        let output = crate::media::convert_mkv(&path, true, |_| {}).unwrap();
        assert!(output.mp4.exists());
        assert!(path.exists());
        assert!(Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-xerror", "-i"])
            .arg(&output.mp4)
            .args(["-f", "null", "-"])
            .status()
            .unwrap()
            .success());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    #[cfg(target_os = "linux")]
    fn closing_before_portal_selection_is_expected_cancellation() {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(()).unwrap();
        let settings = Settings {
            video_backend: VideoBackend::WaylandPipeWire,
            ..Settings::default()
        };
        assert!(record(
            &settings,
            Path::new("/tmp/unused-cancelled.mkv"),
            &rx,
            |_, _| {}
        )
        .is_ok());
    }
}

#[cfg(test)]
mod crash_tests {
    use super::*;
    #[test]
    fn killed_gstreamer_recording_can_be_recovered_as_mp4() {
        let dir = std::env::temp_dir().join(format!("recorder crash 測試-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mkv = dir.join("recording_interrupted.mkv");
        let log = dir.join("capture.log");
        let mut child = crate::platform::command("gst-launch-1.0")
            .args(["-q", "matroskamux", "name=mux", "streamable=true", "max-cluster-duration=2000000000", "!", "filesink"])
            // gst-launch accepts one property per argument and Windows forward-slash paths.
            .arg(format!("location={}", mkv.to_string_lossy().replace('\\', "/")))
            .args("videotestsrc is-live=true pattern=snow ! video/x-raw,width=320,height=240,framerate=30/1 ! x264enc tune=zerolatency bitrate=1000 key-int-max=30 ! h264parse ! queue ! mux. audiotestsrc is-live=true ! audioconvert ! audio/x-raw,format=S16LE,rate=48000,channels=2 ! voaacenc bitrate=192000 ! aacparse ! queue ! mux.".split_whitespace())
            .stdout(std::process::Stdio::null())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        // A cold Windows plugin registry may still be scanning after four
        // seconds. Interrupt actual recording data, rather than startup.
        let deadline = Instant::now() + Duration::from_secs(30);
        let ready = loop {
            if mkv.metadata().is_ok_and(|m| m.len() > 64_000) {
                break true;
            }
            if child.try_wait().unwrap().is_some() || Instant::now() >= deadline {
                break false;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let _ = child.kill();
        child.wait().unwrap();
        assert!(
            ready,
            "capture never produced data: {}",
            std::fs::read_to_string(log).unwrap_or_default()
        );
        assert!(mkv.metadata().unwrap().len() > 10000);
        let result = crate::media::convert_mkv(&mkv, true, |_| {}).unwrap();
        assert!(mkv.exists());
        assert!(result.mp4.exists());
        assert!(Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-xerror", "-i"])
            .arg(&result.mp4)
            .args(["-f", "null", "-"])
            .status()
            .unwrap()
            .success());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
