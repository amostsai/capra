use super::windows_rules::{roots as selected, Process};
use super::windows_sources::clocked;
use super::{Application, AudioMode, AudioOptions};
use gstreamer::{self as gst, prelude::*};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    process::Stdio,
    sync::{mpsc, Arc, Mutex},
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
};
struct ProcessHandle(usize);
impl Drop for ProcessHandle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0 as _);
        }
    }
}
fn processes() -> Result<Vec<Process>, String> {
    let mut child = crate::platform::command("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("windows_sessions.ps1"),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("無法列舉 WASAPI 工作階段: {e}"))?;
    let mut stdout = child.stdout.take().ok_or("missing WASAPI stdout")?;
    let mut stderr = child.stderr.take().ok_or("missing WASAPI stderr")?;
    let out_reader = thread::spawn(move || {
        let mut b = Vec::new();
        let _ = stdout.read_to_end(&mut b);
        b
    });
    let err_reader = thread::spawn(move || {
        let mut b = Vec::new();
        let _ = stderr.read_to_end(&mut b);
        b
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if std::time::Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break Err("WASAPI 工作階段列舉逾時或失效".to_owned());
            }
        }
    };
    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    let out = std::process::Output {
        status: status?,
        stdout,
        stderr,
    };
    if !out.status.success() {
        return Err(format!(
            "WASAPI 工作階段列舉失敗: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("WASAPI 工作階段資料無效: {e}"))
}
pub fn applications() -> Result<Vec<Application>, String> {
    let mut apps = BTreeMap::new();
    for p in processes()?.into_iter().filter(|p| p.active) {
        if !p.path.is_empty() {
            apps.entry(p.id()).or_insert(Application {
                id: p.id(),
                name: format!("{} (PID {})", p.name, p.pid),
            });
        }
    }
    Ok(apps.into_values().collect())
}
pub fn microphone() -> Result<String, String> {
    Ok(clocked(
        "wasapi2src do-timestamp=true low-latency=true",
        "capra_microphone_clock",
    ))
}
struct Monitor {
    stop: mpsc::Sender<()>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Drop for Monitor {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}
pub struct Capture {
    options: AudioOptions,
    error: Arc<Mutex<Option<String>>>,
    monitor: Mutex<Option<Monitor>>,
    excluded: Option<(u32, Arc<ProcessHandle>)>,
}
impl Capture {
    pub fn start(options: &AudioOptions) -> Result<Self, String> {
        let excluded = if options.mode == AudioMode::Exclude {
            let processes = processes()?;
            let roots = selected(options, &processes)?;
            let pid = *roots.iter().next().ok_or("找不到排除目標")?;
            let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
            if handle.is_null() {
                return Err("無法監看排除目標程序生命週期，拒絕啟動隔離".into());
            }
            Some((pid, Arc::new(ProcessHandle(handle as usize))))
        } else {
            if options.mode == AudioMode::Include {
                selected(options, &processes()?)?;
            }
            None
        };
        Ok(Self {
            options: options.clone(),
            excluded,
            error: Arc::new(Mutex::new(None)),
            monitor: Mutex::new(None),
        })
    }
    pub fn source(&self) -> String {
        if self.options.mode == AudioMode::All {
            clocked(
                "wasapi2src loopback=true do-timestamp=true low-latency=true",
                "capra_system_clock",
            )
        } else if let Some((pid, _)) = &self.excluded {
            clocked(&format!("wasapi2src loopback=true loopback-mode=exclude-process-tree loopback-target-pid={pid} do-timestamp=true low-latency=true ! valve name=capra_desktop_gate"),"capra_exclusion_clock")
        } else {
            "audiotestsrc is-live=true wave=silence ! audio/x-raw,rate=48000,channels=2 ! capra_desktop_mix. audiomixer name=capra_desktop_mix ignore-inactive-pads=true".into()
        }
    }
    pub fn prepare_stop(&self) {
        self.monitor
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
    }
    pub fn check(&self) -> Result<(), String> {
        match &*self.error.lock().unwrap_or_else(|e| e.into_inner()) {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }
    pub fn attach_pipeline(&self, pipeline: &gst::Pipeline) -> Result<(), String> {
        if self.options.mode == AudioMode::All {
            return Ok(());
        }
        if let Some((_, handle)) = &self.excluded {
            if unsafe { WaitForSingleObject(handle.0 as _, 0) } != WAIT_TIMEOUT {
                return Err("排除目標在錄影開始前已結束".into());
            }

            let gate = pipeline
                .by_name("capra_desktop_gate")
                .ok_or("找不到排除音訊安全閘")?;
            let handle = handle.clone();
            let error = self.error.clone();
            let (tx, rx) = mpsc::channel();
            let worker = thread::spawn(move || loop {
                match unsafe { WaitForSingleObject(handle.0 as _, 100) } {
                    WAIT_TIMEOUT => {
                        if rx.try_recv().is_ok() {
                            break;
                        }
                    }
                    status => {
                        gate.set_property("drop", true);
                        *error.lock().unwrap_or_else(|p| p.into_inner()) =
                            Some(if status == WAIT_OBJECT_0 {
                                "排除目標已結束；為避免重新啟動程序漏錄，已停止錄影".into()
                            } else {
                                "排除目標監看失效，已停止錄影".into()
                            });
                        break;
                    }
                }
            });
            *self.monitor.lock().unwrap_or_else(|p| p.into_inner()) = Some(Monitor {
                stop: tx,
                worker: Some(worker),
            });
            return Ok(());
        }
        let mixer = pipeline
            .by_name("capra_desktop_mix")
            .ok_or("找不到桌面音訊混音器")?;
        let initial = selected(&self.options, &processes()?)?;
        let mut bins = BTreeMap::new();
        update(pipeline, &mixer, &initial, &mut bins)?;
        let options = self.options.clone();
        let pipeline = pipeline.clone();
        let error = self.error.clone();
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || loop {
            if !matches!(
                rx.recv_timeout(Duration::from_millis(500)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ) {
                break;
            }
            let result = processes()
                .and_then(|p| selected(&options, &p))
                .and_then(|s| update(&pipeline, &mixer, &s, &mut bins));
            if let Err(e) = result {
                // Close every owned capture source immediately on policy failure.
                for (_, bin) in bins {
                    let _ = bin.set_state(gst::State::Null);
                }
                *error.lock().unwrap_or_else(|p| p.into_inner()) = Some(e);
                break;
            }
        });
        *self.monitor.lock().unwrap_or_else(|p| p.into_inner()) = Some(Monitor {
            stop: tx,
            worker: Some(worker),
        });
        Ok(())
    }
}
fn update(
    pipeline: &gst::Pipeline,
    mixer: &gst::Element,
    desired: &BTreeSet<u32>,
    bins: &mut BTreeMap<u32, gst::Bin>,
) -> Result<(), String> {
    for pid in bins
        .keys()
        .copied()
        .filter(|p| !desired.contains(p))
        .collect::<Vec<_>>()
    {
        if let Some(bin) = bins.remove(&pid) {
            bin.set_state(gst::State::Null).map_err(|e| e.to_string())?;
            let pad = bin.static_pad("src").ok_or("missing process source pad")?;
            if let Some(peer) = pad.peer() {
                let _ = pad.unlink(&peer);
                mixer.release_request_pad(&peer);
            }
            pipeline.remove(&bin).map_err(|e| e.to_string())?;
        }
    }
    for pid in desired
        .iter()
        .filter(|p| !bins.contains_key(p))
        .copied()
        .collect::<Vec<_>>()
    {
        let bin=gst::parse::bin_from_description(&format!("wasapi2src loopback=true loopback-mode=include-process-tree loopback-target-pid={pid} do-timestamp=true low-latency=true ! audioconvert ! audioresample ! audio/x-raw,rate=48000,channels=2 ! queue"),true).map_err(|e|e.to_string())?;
        pipeline.add(&bin).map_err(|e| e.to_string())?;
        let src = bin.static_pad("src").ok_or("missing process source pad")?;
        let sink = mixer
            .request_pad_simple("sink_%u")
            .ok_or("無法建立程序音訊輸入")?;
        src.link(&sink).map_err(|e| e.to_string())?;
        bin.sync_state_with_parent().map_err(|e| e.to_string())?;
        bins.insert(pid, bin);
    }
    Ok(())
}
