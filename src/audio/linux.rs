use super::{quote, Application, AudioMode, AudioOptions};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    process::{Command, Stdio},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::Duration,
};

fn command(program: &str, args: &[&str]) -> Result<String, String> {
    let mut child = Command::new(program)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{program}: {e}"))?;
    let mut stdout = child.stdout.take().ok_or("missing subprocess stdout")?;
    let mut stderr = child.stderr.take().ok_or("missing subprocess stderr")?;
    let out_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        bytes
    });
    let err_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.read_to_end(&mut bytes);
        bytes
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if std::time::Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10))
            }
            other => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!("{program} 音訊服務逾時或失效: {other:?}"));
            }
        }
    };
    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    let output = std::process::Output {
        status: status?,
        stdout,
        stderr,
    };
    if !output.status.success() {
        return Err(format!(
            "{program}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().into())
}
fn graph() -> Result<Vec<Value>, String> {
    serde_json::from_str(&command("pw-dump", &[])?).map_err(|e| format!("PipeWire 音訊圖無效: {e}"))
}
fn prop<'a>(object: &'a Value, key: &str) -> &'a str {
    object["info"]["props"][key].as_str().unwrap_or("")
}
fn application(node: &Value) -> Option<Application> {
    if prop(node, "media.class") != "Stream/Output/Audio" {
        return None;
    }
    let binary = prop(node, "application.process.binary");
    let appid = prop(node, "application.id");
    let id = if !appid.is_empty() {
        format!("app:{appid}")
    } else if !binary.is_empty() {
        format!("binary:{binary}")
    } else {
        return None;
    };
    let name = prop(node, "application.name");
    let pid = node["info"]["props"]["application.process.id"]
        .as_u64()
        .map(|p| p.to_string())
        .unwrap_or_else(|| prop(node, "application.process.id").to_owned());
    Some(Application {
        id,
        name: format!(
            "{} (PID {pid})",
            if name.is_empty() { binary } else { name }
        ),
    })
}
pub fn applications() -> Result<Vec<Application>, String> {
    let mut apps = BTreeMap::new();
    for node in graph()? {
        if let Some(app) = application(&node) {
            apps.entry(app.id.clone()).or_insert(app);
        }
    }
    Ok(apps.into_values().collect())
}
pub fn microphone() -> Result<String, String> {
    let source = command("pactl", &["get-default-source"])?;
    if source.is_empty() {
        return Err("找不到麥克風".into());
    }
    Ok(format!(
        "pulsesrc device={} do-timestamp=true",
        quote(&source)
    ))
}
struct Route {
    name: String,
    module: String,
    stop: Option<mpsc::Sender<()>>,
    worker: Option<thread::JoinHandle<()>>,
    error: Arc<Mutex<Option<String>>>,
}
impl Drop for Route {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        // Removing our sink destroys all its capture links; existing playback links survive.
        let _ = command("pactl", &["unload-module", &self.module]);
    }
}
pub struct Capture {
    source: String,
    route: Option<Route>,
}
impl Capture {
    pub fn start(options: &AudioOptions) -> Result<Self, String> {
        if options.mode == AudioMode::All {
            let sink = command("pactl", &["get-default-sink"])?;
            if sink.is_empty() {
                return Err("找不到桌面音訊輸出裝置".into());
            }
            return Ok(Self {
                source: format!(
                    "pulsesrc device={} do-timestamp=true",
                    quote(&format!("{sink}.monitor"))
                ),
                route: None,
            });
        }
        graph()?; // Isolation requires PipeWire; never fall back to global monitor.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let name = format!(
            "capra_capture_{}_{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let module = command(
            "pactl",
            &[
                "load-module",
                "module-null-sink",
                &format!("sink_name={name}"),
                "channels=2",
                "rate=48000",
                "sink_properties=\"device.description=capra-private-capture node.virtual=true node.hidden=true priority.session=0\"",
            ],
        )?;
        let error = Arc::new(Mutex::new(None));
        let mut route = Route {
            name,
            module,
            stop: None,
            worker: None,
            error,
        };
        let mut links = BTreeSet::new();
        if let Err(e) = update(&route.name, options, &mut links) {
            return Err(format!("無法建立隔離音訊路由: {e}"));
        }
        let (tx, rx) = mpsc::channel();
        let worker_name = route.name.clone();
        let worker_options = options.clone();
        let worker_error = route.error.clone();
        route.worker = Some(thread::spawn(move || loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if let Err(e) = update(&worker_name, &worker_options, &mut links) {
                *worker_error.lock().unwrap_or_else(|p| p.into_inner()) =
                    Some(format!("隔離音訊路由失效，已停止錄影: {e}"));
                break;
            }
        }));
        route.stop = Some(tx);
        Ok(Self {
            source: format!(
                "pulsesrc device={} do-timestamp=true",
                quote(&format!("{}.monitor", route.name))
            ),
            route: Some(route),
        })
    }
    pub fn source(&self) -> String {
        self.source.clone()
    }
    pub fn prepare_stop(&self) {
        if let Some(route) = &self.route {
            if let Some(stop) = &route.stop {
                let _ = stop.send(());
            }
        }
    }
    pub fn check(&self) -> Result<(), String> {
        if let Some(route) = &self.route {
            if let Some(error) = &*route.error.lock().unwrap_or_else(|p| p.into_inner()) {
                return Err(error.clone());
            }
        }
        Ok(())
    }
    pub fn attach_pipeline(&self, _: &gstreamer::Pipeline) -> Result<(), String> {
        self.check()
    }
}

// Node serials guard against registry IDs reused after an application restarts.
type Link = (u64, u64, u64, u64);
fn update(name: &str, options: &AudioOptions, existing: &mut BTreeSet<Link>) -> Result<(), String> {
    let objects = graph()?;
    let sink = objects
        .iter()
        .find(|o| prop(o, "node.name") == name)
        .ok_or("私有擷取裝置已消失")?;
    let sink_id = sink["id"].as_u64().ok_or("擷取裝置缺少 ID")?;
    let input_ports: Vec<_> = objects
        .iter()
        .filter(|o| {
            o["type"].as_str() == Some("PipeWire:Interface:Port")
                && prop(o, "port.direction") == "in"
                && o["info"]["props"]["node.id"].as_u64() == Some(sink_id)
        })
        .collect();
    if input_ports.is_empty() {
        return Err("私有裝置沒有音訊輸入埠".into());
    }
    let mut desired = BTreeSet::new();
    for node in &objects {
        let Some(app) = application(node) else {
            continue;
        };
        if !options.allows(&app.id) {
            continue;
        }
        let id = node["id"].as_u64().ok_or("音訊串流缺少 ID")?;
        let serial = node["info"]["props"]["object.serial"]
            .as_u64()
            .ok_or("音訊串流缺少 serial")?;
        for port in objects.iter().filter(|o| {
            o["type"].as_str() == Some("PipeWire:Interface:Port")
                && prop(o, "port.direction") == "out"
                && o["info"]["props"]["node.id"].as_u64() == Some(id)
        }) {
            let channel = prop(port, "audio.channel");
            for input in &input_ports {
                if channel == prop(input, "audio.channel") || channel == "MONO" {
                    desired.insert((
                        port["id"].as_u64().ok_or("輸出埠 ID 無效")?,
                        input["id"].as_u64().ok_or("輸入埠 ID 無效")?,
                        id,
                        serial,
                    ));
                }
            }
        }
    }
    // A vanished port removes its links automatically; disconnect only links still present.
    for link in existing.difference(&desired) {
        if objects.iter().any(|o| {
            o["type"].as_str() == Some("PipeWire:Interface:Link")
                && o["info"]["output-port-id"].as_u64() == Some(link.0)
                && o["info"]["input-port-id"].as_u64() == Some(link.1)
        }) {
            command("pw-link", &["-d", &link.0.to_string(), &link.1.to_string()])?;
        }
    }
    for link in desired.difference(existing) {
        command("pw-link", &[&link.0.to_string(), &link.1.to_string()])?;
    }
    // If another client removed an owned link, stop rather than silently continuing.
    for link in desired.intersection(existing) {
        if !objects.iter().any(|o| {
            o["type"].as_str() == Some("PipeWire:Interface:Link")
                && o["info"]["output-port-id"].as_u64() == Some(link.0)
                && o["info"]["input-port-id"].as_u64() == Some(link.1)
        }) {
            return Err("擷取連線中斷".into());
        }
    }
    *existing = desired;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gstreamer::{self as gst, prelude::*};
    pub(super) struct Playback {
        pub(super) module: String,
        pub(super) children: Vec<std::process::Child>,
    }
    impl Drop for Playback {
        fn drop(&mut self) {
            for child in &mut self.children {
                let _ = child.kill();
                let _ = child.wait();
            }
            let _ = command("pactl", &["unload-module", &self.module]);
        }
    }
    pub(super) fn play(name: &str, freq: u32, sink: &str) -> std::process::Child {
        Command::new("gst-launch-1.0")
            .args([
                "-q",
                "audiotestsrc",
                "is-live=true",
                &format!("freq={freq}"),
                "!",
                "audioconvert",
                "!",
                "pulsesink",
                &format!("device={sink}"),
                &format!("stream-properties=props,application.id=(string){name}"),
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap()
    }
    fn capture(options: AudioOptions, label: &str) -> std::path::PathBuf {
        let session = super::super::AudioSession::start(&options, true, false, 1., 1.).unwrap();
        let path =
            std::env::temp_dir().join(format!("capra-pw-{}-{label}.mkv", std::process::id()));
        let desc = format!(
            "matroskamux name=mux ! filesink location={} {}",
            quote(&path.to_string_lossy()),
            session.pipeline_branches()
        );
        let p = gst::parse::launch(&desc)
            .unwrap()
            .downcast::<gst::Pipeline>()
            .unwrap();
        session.attach_pipeline(&p).unwrap();
        p.set_state(gst::State::Playing).unwrap();
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(100));
            session.check().unwrap();
        }
        crate::recording::finish_pipeline(&p, Duration::from_secs(5)).unwrap();
        p.set_state(gst::State::Null).unwrap();
        drop(session);
        path
    }
    #[test]
    #[ignore = "requires a running PipeWire/PulseAudio session; creates only private test sinks"]
    fn real_pipewire_include_exclude_dynamic_and_cleanup() {
        gst::init().unwrap();
        let sink = format!("capra_test_playback_{}", std::process::id());
        let module = command(
            "pactl",
            &[
                "load-module",
                "module-null-sink",
                &format!("sink_name={sink}"),
                "channels=2",
                "rate=48000",
            ],
        )
        .unwrap();
        let mut playback = Playback {
            module,
            children: vec![],
        };
        playback.children.push(play("capra-test-a", 440, &sink));
        playback.children.push(play("capra-test-b", 880, &sink));
        playback.children.push(play("capra-test-c", 1320, &sink));
        std::thread::sleep(Duration::from_millis(600));
        let before = graph().unwrap();
        assert!(applications()
            .unwrap()
            .iter()
            .any(|a| a.id == "app:capra-test-a"));
        let path = capture(
            AudioOptions {
                mode: AudioMode::Include,
                applications: vec!["app:capra-test-a".into()],
            },
            "include",
        );
        assert!(
            super::super::tests::spectrum(&path, 0, 440.)
                > super::super::tests::spectrum(&path, 0, 880.) * 20.
        );
        assert!(
            super::super::tests::spectrum(&path, 0, 440.)
                > super::super::tests::spectrum(&path, 0, 1320.) * 20.
        );
        std::fs::remove_file(path).unwrap();
        let path = capture(
            AudioOptions {
                mode: AudioMode::Exclude,
                applications: vec!["app:capra-test-b".into(), "app:capra-test-c".into()],
            },
            "exclude",
        );
        assert!(
            super::super::tests::spectrum(&path, 0, 440.)
                > super::super::tests::spectrum(&path, 0, 880.) * 20.
        );
        assert!(
            super::super::tests::spectrum(&path, 0, 440.)
                > super::super::tests::spectrum(&path, 0, 1320.) * 20.
        );
        std::fs::remove_file(path).unwrap();
        let path = capture(
            AudioOptions {
                mode: AudioMode::Include,
                applications: vec![],
            },
            "empty",
        );
        assert!(super::super::tests::spectrum(&path, 0, 440.) < 0.001);
        assert!(super::super::tests::spectrum(&path, 0, 880.) < 0.001);
        assert!(super::super::tests::spectrum(&path, 0, 1320.) < 0.001);
        std::fs::remove_file(path).unwrap();
        let original_sink = before
            .iter()
            .find(|o| prop(o, "node.name") == sink)
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let after = graph().unwrap();
        assert!(!after
            .iter()
            .any(|o| prop(o, "node.name")
                .starts_with(&format!("capra_capture_{}_", std::process::id()))));
        // Original playback nodes still link to the exact same private playback sink.
        for link in before.iter().filter(|o| {
            o["type"].as_str() == Some("PipeWire:Interface:Link")
                && o["info"]["input-node-id"].as_u64() == Some(original_sink)
        }) {
            assert!(after.iter().any(|o| o["id"] == link["id"]
                && o["info"]["output-port-id"] == link["info"]["output-port-id"]
                && o["info"]["input-port-id"] == link["info"]["input-port-id"]));
        }
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    use gstreamer::{self as gst, prelude::*};
    #[test]
    #[ignore = "requires running PipeWire; private sinks and synthetic playback only"]
    fn late_application_restart_and_broken_route_fail_closed() {
        gst::init().unwrap();
        let sink = format!("capra_dynamic_playback_{}", std::process::id());
        let module = command(
            "pactl",
            &[
                "load-module",
                "module-null-sink",
                &format!("sink_name={sink}"),
            ],
        )
        .unwrap();
        let mut playback = super::tests::Playback {
            module,
            children: vec![],
        };
        let options = AudioOptions {
            mode: AudioMode::Include,
            applications: vec!["app:capra-late-selected".into()],
        };
        let capture = Capture::start(&options).unwrap();
        let path = std::env::temp_dir().join(format!("capra-dynamic-{}.wav", std::process::id()));
        let pipeline=gst::parse::launch(&format!("{} ! audioconvert ! audio/x-raw,format=S16LE,rate=48000,channels=1 ! wavenc ! filesink location={}",capture.source(),quote(&path.to_string_lossy()))).unwrap().downcast::<gst::Pipeline>().unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        playback
            .children
            .push(super::tests::play("capra-late-rejected", 880, &sink));
        playback
            .children
            .push(super::tests::play("capra-late-selected", 440, &sink));
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(100));
            capture.check().unwrap();
        }
        let child = playback.children.last_mut().unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        playback
            .children
            .push(super::tests::play("capra-late-selected", 440, &sink));
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(100));
            capture.check().unwrap();
        }
        crate::recording::finish_pipeline(&pipeline, Duration::from_secs(5)).unwrap();
        pipeline.set_state(gst::State::Null).unwrap();
        assert!(
            super::super::tests::spectrum(&path, 0, 440.)
                > super::super::tests::spectrum(&path, 0, 880.) * 20.
        );
        std::fs::remove_file(path).unwrap();
        let objects = graph().unwrap();
        let name = &capture.route.as_ref().unwrap().name;
        let sink_id = objects
            .iter()
            .find(|o| prop(o, "node.name") == name)
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let link = objects
            .iter()
            .find(|o| {
                o["type"].as_str() == Some("PipeWire:Interface:Link")
                    && o["info"]["input-node-id"].as_u64() == Some(sink_id)
            })
            .unwrap();
        command(
            "pw-link",
            &["-d", &link["id"].as_u64().unwrap().to_string()],
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        while capture.check().is_ok() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            capture.check().is_err(),
            "removed capture link must produce a failure"
        );
    }
}
