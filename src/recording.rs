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
// A timed-out native state change must not strand the recorder worker or be
// retried synchronously by Drop. Keep the pipeline alive in its cleanup thread.
static PENDING_SHUTDOWNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
struct ShutdownTicket;
impl Drop for ShutdownTicket {
    fn drop(&mut self) {
        PENDING_SHUTDOWNS.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}
struct PipelineGuard(gst::Pipeline, std::cell::Cell<bool>);
impl PipelineGuard {
    fn new(pipeline: gst::Pipeline) -> Self {
        Self(pipeline, std::cell::Cell::new(false))
    }
    fn close(&self) -> Result<(), String> {
        if self.1.replace(true) {
            return Err("錄影管線已開始關閉，不重複等待".into());
        }
        let pipeline = self.0.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        PENDING_SHUTDOWNS.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let ticket = ShutdownTicket;
        std::thread::Builder::new()
            .name("capra-pipeline-close".into())
            .spawn(move || {
                let result = pipeline
                    .set_state(gst::State::Null)
                    .map(|_| ())
                    .map_err(|e| format!("關閉錄影檔失敗: {e}"));
                drop(pipeline);
                drop(ticket);
                let _ = tx.send(result);
            })
            .map_err(|e| format!("無法啟動錄影管線關閉工作: {e}"))?;
        rx.recv_timeout(Duration::from_secs(5)).map_err(|_| {
            "關閉錄影管線逾時；請關閉並重新啟動 Capra，MKV 尚未確認完成寫入".to_string()
        })?
    }
}
impl Drop for PipelineGuard {
    fn drop(&mut self) {
        if !self.1.get() {
            let _ = self.close();
        }
    }
}

/// Only a real EOS is a successful finalization; bus inactivity is not success.
pub fn finish_pipeline(pipeline: &gst::Pipeline, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    trace_event(format_args!(
        "STOP_TRACE clock name={:?} running={:?}",
        pipeline.clock().map(|c| c.name()),
        pipeline.current_running_time()
    ));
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
            if source.name() == "capra_desktop_capture" {
                // Do not enter GstBaseSrc::send_event for D3D11: its unlock /
                // streaming-lock path can deadlock and retain the state lock.
                // An IDLE probe orders EOS after the current frame, directly
                // on the downstream peer. Later frames encounter downstream EOS.
                let Some(pad) = source.static_pad("src") else {
                    let _ = tx.send(false);
                    return;
                };
                let name = source.name();
                pad.add_probe(gst::PadProbeType::IDLE, move |pad, _| {
                    trace_event(format_args!(
                        "STOP_TRACE desktop IDLE enter {name} thread={:?}",
                        std::thread::current().id()
                    ));
                    trace_event(format_args!("STOP_TRACE desktop peer EOS begin {name}"));
                    let accepted = pad
                        .peer()
                        .is_some_and(|peer| peer.send_event(gst::event::Eos::new()));
                    trace_event(format_args!(
                        "STOP_TRACE desktop downstream EOS {name} end {accepted}"
                    ));
                    let _ = tx.send(accepted);
                    gst::PadProbeReturn::Remove
                });
            } else {
                let accepted = source.send_event(gst::event::Eos::new());
                trace_event(format_args!(
                    "STOP_TRACE send EOS {} end {accepted}",
                    source.name()
                ));
                let _ = tx.send(accepted);
            }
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

fn install_eos_trace(pipeline: &gst::Pipeline) {
    for element in pipeline.iterate_elements().into_iter().flatten() {
        for pad in element.pads() {
            let name = format!("{}:{}", element.name(), pad.name());
            pad.add_probe(gst::PadProbeType::EVENT_DOWNSTREAM, move |_, info| {
                if info
                    .event()
                    .is_some_and(|e| matches!(e.view(), gst::EventView::Eos(_)))
                {
                    trace_event(format_args!(
                        "STOP_TRACE pad EOS {name} thread={:?}",
                        std::thread::current().id()
                    ));
                }
                gst::PadProbeReturn::Ok
            });
        }
    }
}

fn video_rate_element(windows: bool) -> &'static str {
    if windows {
        // A slow capture/overlay/encoder must not generate more work by
        // filling every timestamp gap with duplicate frames. Keep the real
        // capture timestamps and cap the maximum rate instead.
        "videorate drop-only=true"
    } else {
        "videorate"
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
    guard: &PipelineGuard,
    path: &Path,
    ended: bool,
    error: Option<String>,
) -> Result<bool, String> {
    let pipeline = &guard.0;
    crate::recording::trace_event(format_args!("STOP_TRACE eos begin"));
    let eos = if ended {
        Ok(())
    } else {
        finish_pipeline(pipeline, Duration::from_secs(30))
    };
    trace_event(format_args!("STOP_TRACE eos end {eos:?}; null begin"));
    let closed = guard.close();
    if let Err(error) = closed {
        trace_event(format_args!("STOP_TRACE null failed {error}"));
        // The sink may still be open. Do not sync, convert, delete, or claim
        // successful finalization while the native cleanup thread is blocked.
        return Err(format!("{error}；原始檔保留於 {}", path.display()));
    }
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
    if stopped(stop) {
        return Ok(false);
    }
    if PENDING_SHUTDOWNS.load(std::sync::atomic::Ordering::Acquire) != 0 {
        return Err("前次影音來源仍未關閉，請重新啟動 Capra 後再錄影".into());
    }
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
       {"d3d11screencapturesrc name=capra_desktop_capture monitor-index=0 show-cursor=true do-timestamp=true".into()}
   };
   if stopped(stop){return Ok(false);}
   let rate=video_rate_element(cfg!(windows));
   let video=format!("{source} ! videoconvert ! {rate} ! video/x-raw,framerate={fps}/1 ! videoconvert ! video/x-raw,format=BGRA ! identity name=studio_overlay ! videoconvert ! queue ! x264enc tune=zerolatency speed-preset=veryfast bitrate={bitrate} key-int-max={} ! h264parse ! queue ! mux.",fps*2);
   let audio=crate::audio::AudioSession::start(&settings.audio,settings.record_system,settings.record_mic,if settings.system_muted{0.}else{settings.system_volume},if settings.mic_muted{0.}else{settings.mic_volume})?;
   let mut studio=crate::studio::StudioSession::start(&settings.studio,control)?;
   let effect_index=usize::from(settings.record_system)+usize::from(settings.record_mic);
   let effects=studio.audio_branch(effect_index);
   let audio_branches=audio.pipeline_branches();
   let desc=format!("matroskamux name=mux streamable=true max-cluster-duration=2000000000 ! filesink location={} {video} {audio_branches} {effects}",quote(&path.to_string_lossy()));
   let pipeline=gst::parse::launch(&desc).map_err(|e|format!("建立錄影管線失敗: {e}"))?.dynamic_cast::<gst::Pipeline>().map_err(|_|"無法建立錄影管線")?;
   let guard=PipelineGuard::new(pipeline);let pipeline=&guard.0;
   audio.attach_pipeline(pipeline)?;
   studio.attach_pipeline(pipeline)?;
   install_eos_trace(pipeline);
   pipeline.set_state(gst::State::Playing).map_err(|e|format!("啟動錄影失敗: {e}"))?;
   trace_event(format_args!("PIPELINE_CLOCK name={:?} running={:?}",pipeline.clock().map(|c|c.name()),pipeline.current_running_time()));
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
   studio.stop_input();
   audio.prepare_stop();
   trace_event(format_args!("STOP_TRACE prepare audio end; click audio begin"));
   studio.finish_audio();
   crate::recording::trace_event(format_args!("STOP_TRACE click audio end"));
   finalize_recording(&guard,path,ended,runtime_error)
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
    fn delayed_desktop_frames_do_not_create_a_backlog_that_blocks_stop() {
        use std::sync::{
            atomic::{AtomicU64, AtomicUsize, Ordering},
            Arc,
        };
        gst::init().unwrap();
        let desc = format!("appsrc name=capra_desktop_capture is-live=true format=time caps=video/x-raw,format=BGRA,width=16,height=16,framerate=30/1 ! {} ! identity name=slow sleep-time=10000 ! fakesink sync=false", video_rate_element(true));
        let guard = PipelineGuard::new(
            gst::parse::launch(&desc)
                .unwrap()
                .downcast::<gst::Pipeline>()
                .unwrap(),
        );
        let source = guard
            .0
            .by_name("capra_desktop_capture")
            .unwrap()
            .downcast::<gstreamer_app::AppSrc>()
            .unwrap();
        let (entered, received) = std::sync::mpsc::channel();
        let frames = Arc::new(AtomicUsize::new(0));
        let last = Arc::new(AtomicU64::new(0));
        let count = frames.clone();
        let pts = last.clone();
        guard
            .0
            .by_name("slow")
            .unwrap()
            .static_pad("sink")
            .unwrap()
            .add_probe(gst::PadProbeType::BUFFER, move |_, info| {
                if let Some(buffer) = info.buffer() {
                    pts.store(buffer.pts().unwrap().nseconds(), Ordering::Release);
                    if count.fetch_add(1, Ordering::AcqRel) == 2 {
                        let _ = entered.send(());
                    }
                }
                gst::PadProbeReturn::Ok
            });
        guard.0.set_state(gst::State::Playing).unwrap();
        // Sparse input is realistic when a slow transform/encoder holds the
        // capture thread. Filling the gap costs more work and amplifies lag.
        for stamp in [0, 33_333_333, 20_000_000_000] {
            let mut buffer = gst::Buffer::from_mut_slice(vec![255u8; 16 * 16 * 4]);
            let b = buffer.get_mut().unwrap();
            b.set_pts(gst::ClockTime::from_nseconds(stamp));
            b.set_duration(gst::ClockTime::from_nseconds(33_333_333));
            source.push_buffer(buffer).unwrap();
        }
        received.recv_timeout(Duration::from_secs(2)).unwrap();
        let stopped = finish_pipeline(&guard.0, Duration::from_millis(250));
        let closed = guard.close();
        assert!(closed.is_ok());
        assert!(stopped.is_ok(), "sparse video must stop without draining hundreds of duplicates: {stopped:?}; frames={}",frames.load(Ordering::Acquire));
        assert_eq!(frames.load(Ordering::Acquire), 3);
        assert_eq!(
            last.load(Ordering::Acquire),
            20_000_000_000,
            "preserve real timestamps rather than compressing the recording"
        );
    }

    #[test]
    fn desktop_eos_bypasses_a_source_that_cannot_forward_eos() {
        gst::init().unwrap();
        let pipeline = gst::parse::launch(
            "videotestsrc name=capra_desktop_capture is-live=true ! queue ! fakesink",
        )
        .unwrap()
        .downcast::<gst::Pipeline>()
        .unwrap();
        let guard = PipelineGuard::new(pipeline);
        let source = guard.0.by_name("capra_desktop_capture").unwrap();
        // Model the capture source failing to forward EOS. The downstream
        // encoder/mux must still receive an ordered EOS without that call.
        source.static_pad("src").unwrap().add_probe(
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
        let result = finish_pipeline(&guard.0, Duration::from_millis(800));
        assert!(
            result.is_ok(),
            "capture source EOS must be bypassed: {result:?}"
        );
    }

    #[test]
    fn blocked_pipeline_close_has_a_deadline() {
        gst::init().unwrap();
        let pipeline = gst::parse::launch(
            "videotestsrc is-live=true ! identity name=slow sleep-time=7000000 ! fakesink",
        )
        .unwrap()
        .downcast::<gst::Pipeline>()
        .unwrap();
        let (entered, wait) = std::sync::mpsc::sync_channel(1);
        pipeline
            .by_name("slow")
            .unwrap()
            .static_pad("sink")
            .unwrap()
            .add_probe(gst::PadProbeType::BUFFER, move |_, _| {
                let _ = entered.try_send(());
                gst::PadProbeReturn::Remove
            });
        pipeline.set_state(gst::State::Playing).unwrap();
        wait.recv_timeout(Duration::from_secs(2)).unwrap();
        let path =
            std::env::temp_dir().join(format!("capra-blocked-close-{}.mkv", std::process::id()));
        std::fs::write(&path, b"retained recording").unwrap();
        let guard = PipelineGuard::new(pipeline);
        let started = Instant::now();
        let result = finalize_recording(&guard, &path, true, None);
        drop(guard);
        let elapsed = started.elapsed();
        let (_stop, receiver) = std::sync::mpsc::channel();
        assert!(record(&Settings::default(), &path, &receiver, |_, _| {})
            .unwrap_err()
            .contains("前次影音來源仍未關閉"));
        std::fs::remove_file(path).unwrap();
        assert!(
            elapsed < Duration::from_secs(6),
            "shutdown blocked for {elapsed:?}"
        );
        assert!(result.unwrap_err().contains("關閉錄影管線逾時"));
    }

    #[test]
    fn empty_recording_does_not_claim_a_recoverable_mkv() {
        gst::init().unwrap();
        let path =
            std::env::temp_dir().join(format!("capra-empty-stop-{}.mkv", std::process::id()));
        std::fs::write(&path, b"").unwrap();
        let guard = PipelineGuard::new(gst::Pipeline::new());
        let error = finalize_recording(&guard, &path, true, Some("capture source failed".into()))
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
        let guard = PipelineGuard::new(pipeline);
        assert!(
            finalize_recording(&guard, &path, false, Some("audio route failed".into()))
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
        let guard = PipelineGuard::new(pipeline);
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
        let desc=format!("matroskamux name=mux streamable=true max-cluster-duration=2000000000 ! filesink location={} videotestsrc name=capra_desktop_capture is-live=true ! video/x-raw,width=160,height=120,framerate=30/1 ! x264enc tune=zerolatency key-int-max=30 ! h264parse ! queue ! mux. audiotestsrc is-live=true ! audioconvert ! audio/x-raw,format=S16LE,rate=48000,channels=2 ! voaacenc bitrate=192000 ! aacparse ! queue ! mux.",quote(&path.to_string_lossy()));
        let guard = PipelineGuard::new(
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
