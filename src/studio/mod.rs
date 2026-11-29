//! Native studio input/overlay lifecycle and the final, fail-closed video redaction pass.
mod model;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "linux")]
mod x11;
use gst::prelude::*;
use gstreamer as gst;
pub use model::{CaptureGeometry, Point, Tool};
use model::{Item, Scene};
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::JoinHandle,
    time::Instant,
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct StudioSettings {
    pub click_halo: bool,
    pub click_sound: bool,
    pub shortcuts: bool,
    pub canvas: bool,
    pub halo_radius: f32,
    pub left_color: [u8; 4],
    pub right_color: [u8; 4],
    pub click_volume: f32,
    pub key_seconds: f64,
    pub key_corner: u8,
    pub pen_color: [u8; 4],
    pub pen_width: f32,
    /// None keeps normal ink; only 2 and 3 second fading ink are accepted.
    pub ink_seconds: Option<u8>,
}
impl Default for StudioSettings {
    fn default() -> Self {
        Self {
            click_halo: false,
            click_sound: false,
            shortcuts: false,
            canvas: false,
            halo_radius: 32.,
            left_color: [255, 190, 30, 255],
            right_color: [80, 160, 255, 255],
            click_volume: 0.5,
            key_seconds: 2.,
            key_corner: 2,
            pen_color: [255, 50, 60, 255],
            pen_width: 5.,
            ink_seconds: Some(3),
        }
    }
}
impl StudioSettings {
    pub fn enabled(&self) -> bool {
        self.click_halo || self.click_sound || self.shortcuts || self.canvas
    }
    pub(crate) fn validate(&self) -> Result<(), String> {
        if !self.halo_radius.is_finite()
            || !(4. ..=200.).contains(&self.halo_radius)
            || !self.click_volume.is_finite()
            || !(0. ..=1.).contains(&self.click_volume)
            || !self.pen_width.is_finite()
            || !(1. ..=100.).contains(&self.pen_width)
            || !self.key_seconds.is_finite()
            || !(0.2..=10.).contains(&self.key_seconds)
            || self.key_corner > 3
            || self.ink_seconds.is_some_and(|n| n != 2 && n != 3)
        {
            return Err("Invalid studio effect size, volume, position or timing".into());
        }
        Ok(())
    }
}
// index, drag origin, original bounds, resize mode, last proposed bounds
type MaskDrag = (usize, Point, Vec<Point>, bool, Vec<Point>);
struct State {
    scene: Scene,
    geometry: CaptureGeometry,
    tool: Tool,
    drawing: bool,
    paused: bool,
    drag: Option<usize>,
    mask_drag: Option<MaskDrag>,
    settings: StudioSettings,
    click_audio: Vec<(f64, bool)>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            scene: Scene::default(),
            geometry: CaptureGeometry::default(),
            tool: Tool::Pen,
            drawing: false,
            paused: false,
            drag: None,
            mask_drag: None,
            settings: StudioSettings::default(),
            click_audio: Vec::new(),
        }
    }
}
#[derive(Default)]
pub struct StudioControl {
    state: Mutex<State>,
    error: Mutex<Option<String>>,
}
impl StudioControl {
    pub fn tool(&self) -> Tool {
        self.state.lock().unwrap().tool
    }
    pub fn set_tool(&self, tool: Tool) {
        let mut s = self.state.lock().unwrap();
        s.tool = tool;
    }
    pub fn set_drawing(&self, on: bool) {
        let mut s = self.state.lock().unwrap();
        s.drawing = on && s.settings.canvas;
        s.drag = None;
    }
    pub fn toggle_drawing(&self) {
        let mut s = self.state.lock().unwrap();
        s.drawing = !s.drawing && s.settings.canvas;
        s.drag = None;
    }
    pub fn drawing(&self) -> bool {
        self.state.lock().unwrap().drawing
    }
    pub fn toggle_hints(&self) {
        let mut s = self.state.lock().unwrap();
        s.paused = !s.paused;
    }
    pub fn hints_paused(&self) -> bool {
        self.state.lock().unwrap().paused
    }
    pub fn undo(&self) {
        let mut s = self.state.lock().unwrap();
        s.scene.items.pop();
        s.drag = None;
    }
    pub fn clear(&self) {
        let mut s = self.state.lock().unwrap();
        s.scene.items.clear();
        s.drag = None;
    }
    pub fn set_geometry(&self, g: CaptureGeometry) {
        self.state.lock().unwrap().geometry = g;
    }
    pub fn geometry(&self) -> CaptureGeometry {
        self.state.lock().unwrap().geometry
    }
    /// Update masks during a drag with the union of old/new bounds; commit on release.
    pub fn move_mask(&self, index: usize, a: Point, b: Point, commit: bool) -> Result<(), String> {
        let mut s = self.state.lock().unwrap();
        let i = s.scene.items.get_mut(index).ok_or("Mask does not exist")?;
        if !i.tool.is_mask() {
            return Err("Item is not a mask".into());
        }
        if commit {
            i.points = vec![a, b]
        } else {
            let old = i.points.clone();
            let mut min = a;
            let mut max = b;
            for p in old {
                min.x = min.x.min(p.x).min(b.x);
                min.y = min.y.min(p.y).min(b.y);
                max.x = max.x.max(p.x).max(a.x);
                max.y = max.y.max(p.y).max(a.y);
            }
            i.points = vec![min, max]
        }
        Ok(())
    }
    fn fail(&self, error: String) {
        *self.error.lock().unwrap() = Some(error);
    }
    fn pointer(&self, p: Point, left: bool, right: bool, now: f64) {
        let mut s = self.state.lock().unwrap();
        if left || right {
            if s.drawing {
                if s.tool == Tool::Select {
                    s.mask_drag = None;
                    for (index, item) in s.scene.items.iter().enumerate().rev() {
                        if !item.tool.is_mask() || item.points.len() < 2 {
                            continue;
                        }
                        let a = item.points[0];
                        let b = item.points[1];
                        let resize = (p.x - b.x).abs() < 20. && (p.y - b.y).abs() < 20.;
                        if resize
                            || (p.x >= a.x.min(b.x)
                                && p.x <= a.x.max(b.x)
                                && p.y >= a.y.min(b.y)
                                && p.y <= a.y.max(b.y))
                        {
                            s.mask_drag =
                                Some((index, p, item.points.clone(), resize, item.points.clone()));
                            break;
                        }
                    }
                    return;
                }
                let item = Item {
                    tool: s.tool,
                    points: vec![p, p],
                    born: now,
                    color: if s.tool.is_mask() {
                        [0, 0, 0, 255]
                    } else {
                        s.settings.pen_color
                    },
                    width: s.settings.pen_width,
                    lifetime: s.settings.ink_seconds.map(|n| n as f64),
                };
                s.scene.items.push(item);
                s.drag = Some(s.scene.items.len() - 1);
            } else if !s.paused {
                if s.settings.click_halo {
                    s.scene.clicks.push((p, right, now))
                }
                if s.settings.click_sound {
                    s.click_audio.push((now, right));
                }
            }
        }
    }
    fn motion(&self, p: Point, down: bool) {
        let mut s = self.state.lock().unwrap();
        if let Some((index, start, original, resize, latest)) = s.mask_drag.clone() {
            if !down {
                if let Some(item) = s.scene.items.get_mut(index) {
                    item.points = latest;
                }
                s.mask_drag = None;
                return;
            }
            let dx = p.x - start.x;
            let dy = p.y - start.y;
            let mut next = original.clone();
            if resize {
                next[1].x += dx;
                next[1].y += dy
            } else {
                for q in &mut next {
                    q.x += dx;
                    q.y += dy
                }
            }
            if let Some(item) = s.scene.items.get_mut(index) {
                let a = original[0];
                let b = original[1];
                let c = next[0];
                let d = next[1];
                item.points = vec![
                    Point {
                        x: a.x.min(b.x).min(c.x).min(d.x),
                        y: a.y.min(b.y).min(c.y).min(d.y),
                    },
                    Point {
                        x: a.x.max(b.x).max(c.x).max(d.x),
                        y: a.y.max(b.y).max(c.y).max(d.y),
                    },
                ];
            }
            s.mask_drag = Some((index, start, original, resize, next));
            return;
        }
        if !down {
            s.drag = None;
            return;
        }
        if let Some(i) = s.drag {
            if let Some(item) = s.scene.items.get_mut(i) {
                if matches!(item.tool, Tool::Pen | Tool::Highlighter) {
                    item.points.push(p)
                } else if let Some(last) = item.points.last_mut() {
                    *last = p
                }
            }
        }
    }
    fn key(&self, key: &str, ctrl: bool, alt: bool, super_key: bool, shift: bool, now: f64) {
        if key == "Escape" {
            self.set_drawing(false);
            return;
        }
        // These explicit chords work without keeping a typed-key history.
        if ctrl && alt && key.eq_ignore_ascii_case("d") {
            self.toggle_drawing();
            return;
        }
        if ctrl && alt && key.eq_ignore_ascii_case("h") {
            self.toggle_hints();
            return;
        }
        let mut s = self.state.lock().unwrap();
        if ctrl && key.eq_ignore_ascii_case("z") && s.drawing {
            s.scene.items.pop();
            s.drag = None;
            return;
        }
        if !s.paused && s.settings.shortcuts {
            if let Some(label) = model::shortcut(key, ctrl, alt, super_key, shift) {
                s.scene.shortcut = Some((label, now));
            }
        }
    }
    fn overlay(&self, w: usize, h: usize, g: CaptureGeometry, now: f64) -> Vec<u8> {
        let (scene, settings) = {
            let mut s = self.state.lock().unwrap();
            s.scene.expire(now);
            (s.scene.clone(), s.settings.clone())
        };
        scene.mapped(g, w, h).map_or_else(
            || vec![0; w * h * 4],
            |mut scene| {
                let mut previews = Vec::new();
                for item in &scene.items {
                    if item.tool.is_mask() {
                        let mut preview = item.clone();
                        preview.tool = Tool::Rectangle;
                        preview.color = [255, 160, 20, 255];
                        preview.width = 2.;
                        preview.lifetime = None;
                        previews.push(preview);
                    }
                }
                scene.items.extend(previews);
                scene.paint(
                    w,
                    h,
                    now,
                    settings.halo_radius,
                    settings.left_color,
                    settings.right_color,
                    settings.key_seconds,
                    settings.key_corner,
                )
            },
        )
    }
}
pub struct StudioSession {
    control: Arc<StudioControl>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    audio: Option<JoinHandle<()>>,
    audio_stop: Arc<AtomicBool>,
    audio_src: Option<gstreamer_app::AppSrc>,
    started: Instant,
    enabled: bool,
    probe: Option<(gst::Pad, gst::PadProbeId)>,
}
impl StudioSession {
    pub fn start(settings: &StudioSettings, control: Arc<StudioControl>) -> Result<Self, String> {
        settings.validate()?;
        let enabled = settings.enabled();
        let stop = Arc::new(AtomicBool::new(false));
        let started = Instant::now();
        {
            let mut s = control.state.lock().unwrap();
            s.settings = settings.clone();
            s.geometry = CaptureGeometry::default();
            s.scene = Scene::default();
            s.click_audio.clear();
            s.drag = None;
            s.mask_drag = None;
            s.drawing = false;
            s.paused = false;
        }
        *control.error.lock().unwrap() = None;
        let mut session = Self {
            control: control.clone(),
            stop: stop.clone(),
            thread: None,
            audio: None,
            audio_stop: Arc::new(AtomicBool::new(false)),
            audio_src: None,
            started,
            enabled,
            probe: None,
        };
        if enabled {
            #[cfg(target_os = "linux")]
            {
                if std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland")
                    || std::env::var_os("WAYLAND_DISPLAY").is_some()
                {
                    return Err("Global studio tools require an Ubuntu X11 session; Wayland recording remains available with studio tools disabled".into());
                }
                session.thread = Some(x11::start(control, stop, started)?);
            }
            #[cfg(target_os = "windows")]
            {
                session.thread = Some(windows::start(control, stop, started)?);
            }
            #[cfg(not(any(target_os = "linux", target_os = "windows")))]
            {
                return Err("Studio tools are unsupported on this platform".into());
            }
        }
        Ok(session)
    }
    pub fn audio_branch(&self, index: usize) -> String {
        if self.enabled && self.control.state.lock().unwrap().settings.click_sound {
            "appsrc name=studio_click_audio is-live=true format=time do-timestamp=false caps=audio/x-raw,format=F32LE,rate=48000,channels=1,layout=interleaved ! queue ! audioconvert ! audioresample ! audio/x-raw,format=S16LE,rate=48000,channels=1 ! voaacenc bitrate=96000 ! aacparse ! taginject name=studio_click_tags tags=\"title=Click Effects\" ! queue ! mux.audio_INDEX ".replace("INDEX", &index.to_string())
        } else {
            String::new()
        }
    }
    /// Hide native input feedback as soon as recording stops, even if a driver
    /// takes time to finalize. Keep the video redaction probe until teardown.
    pub fn stop_input(&self) {
        self.stop.store(true, Ordering::Release);
    }
    pub fn finish_audio(&mut self) {
        self.audio_stop.store(true, Ordering::Release);
        if let Some(t) = self.audio.take() {
            let _ = t.join();
        }
        if let Some(src) = self.audio_src.take() {
            let _ = src.end_of_stream();
        }
    }
    pub fn check(&self) -> Result<(), String> {
        self.control
            .error
            .lock()
            .unwrap()
            .clone()
            .map_or(Ok(()), Err)
    }
    pub fn attach_pipeline(&mut self, pipeline: &gst::Pipeline) -> Result<(), String> {
        if !self.enabled {
            return Ok(());
        }
        let element = pipeline
            .by_name("studio_overlay")
            .ok_or("Studio video identity is missing")?;
        let pad = element
            .static_pad("src")
            .ok_or("Studio video pad is missing")?;
        let control = self.control.clone();
        let started = self.started;
        let id = pad
            .add_probe(gst::PadProbeType::BUFFER, move |pad, info| {
                let Some(gst::PadProbeData::Buffer(ref mut buffer)) = info.data else {
                    return gst::PadProbeReturn::Ok;
                };
                let Some(caps) = pad.current_caps() else {
                    control.fail("Studio frame caps unavailable".into());
                    return gst::PadProbeReturn::Drop;
                };
                let Ok(video) = gstreamer_video::VideoInfo::from_caps(&caps) else {
                    control.fail("Studio frame geometry unavailable".into());
                    return gst::PadProbeReturn::Drop;
                };
                let w = video.width() as usize;
                let h = video.height() as usize;
                let stride = video.stride()[0] as usize;
                if video.format() != gstreamer_video::VideoFormat::Bgra
                    || w == 0
                    || h == 0
                    || stride < w * 4
                {
                    control.fail("Studio requires valid BGRA frames".into());
                    return gst::PadProbeReturn::Drop;
                }
                let Ok(mut map) = buffer.make_mut().map_writable() else {
                    control.fail("Cannot securely map studio video frame".into());
                    return gst::PadProbeReturn::Drop;
                };
                if map.len() < stride * h {
                    control.fail("Studio frame is truncated".into());
                    return gst::PadProbeReturn::Drop;
                }
                let (scene, geometry, _settings) = {
                    let mut s = control.state.lock().unwrap();
                    s.scene.expire(started.elapsed().as_secs_f64());
                    (s.scene.clone(), s.geometry, s.settings.clone())
                };
                let masks = scene.items.iter().any(|i| i.tool.is_mask());
                if masks && control.error.lock().unwrap().is_some() {
                    black(&mut map, w, h, stride);
                    return gst::PadProbeReturn::Ok;
                }
                let mapped = scene.mapped(geometry, w, h);
                if mapped.is_none() && masks {
                    black(&mut map, w, h, stride);
                    control.fail(
                        "Capture coordinate mapping failed: video redacted completely".into(),
                    );
                    return gst::PadProbeReturn::Ok;
                }
                if let Some(scene) = mapped {
                    // X11 desktop capture already contains the native overlay. Windows explicitly excludes it.
                    #[cfg(target_os = "windows")]
                    {
                        let overlay = scene.paint(
                            w,
                            h,
                            started.elapsed().as_secs_f64(),
                            _settings.halo_radius,
                            _settings.left_color,
                            _settings.right_color,
                            _settings.key_seconds,
                            _settings.key_corner,
                        );
                        composite(&mut map, &overlay, w, h, stride);
                    }
                    scene.redact(&mut map, w, h, stride);
                }
                gst::PadProbeReturn::Ok
            })
            .ok_or("Cannot install studio video processor")?;
        self.probe = Some((pad, id));
        if let Some(tags) = pipeline.by_name("studio_click_tags") {
            tags.set_property("tags", "title=(string)\"Click Effects\"");
        }
        if let Some(element) = pipeline.by_name("studio_click_audio") {
            let app = element
                .dynamic_cast::<gstreamer_app::AppSrc>()
                .map_err(|_| "Invalid click sound appsrc")?;
            self.audio_src = Some(app.clone());
            let audio_stop = self.audio_stop.clone();
            let stop = self.stop.clone();
            let control = self.control.clone();
            let clock = pipeline.clone();
            self.audio = Some(std::thread::spawn(move || {
                let mut sample = 0u64;
                let mut voices: Vec<(u64, bool)> = Vec::new();
                while !stop.load(Ordering::Acquire) && !audio_stop.load(Ordering::Acquire) {
                    let mut data = Vec::with_capacity(480 * 4);
                    let (events, volume) = {
                        let mut s = control.state.lock().unwrap();
                        (std::mem::take(&mut s.click_audio), s.settings.click_volume)
                    };
                    for (_, right) in events {
                        voices.push((sample, right));
                    }
                    for n in 0..480 {
                        let t = sample + n;
                        let mut v = 0f32;
                        for (at, right) in &voices {
                            let age = (t - *at) as f32 / 48000.;
                            if age < 0.035 {
                                let frequency = if *right { 650. } else { 1050. };
                                v += (age * frequency * std::f32::consts::TAU).sin()
                                    * (1. - age / 0.035)
                                    * volume
                                    * 0.7;
                            }
                        }
                        data.extend_from_slice(&v.clamp(-1., 1.).to_le_bytes());
                    }
                    voices.retain(|(at, _)| sample.saturating_sub(*at) < 1680);
                    let mut buffer = gst::Buffer::from_mut_slice(data);
                    {
                        let b = buffer.get_mut().unwrap();
                        b.set_pts(gst::ClockTime::from_nseconds(
                            sample * 1_000_000_000 / 48000,
                        ));
                        b.set_duration(gst::ClockTime::from_mseconds(10));
                    }
                    if let Err(e) = app.push_buffer(buffer) {
                        if !stop.load(Ordering::Acquire) {
                            control.fail(format!("Click Effects audio failed: {e}"));
                        }
                        break;
                    }
                    sample += 480;
                    // Follow the pipeline running time and provide silence continuously.
                    let deadline = sample * 1_000_000_000 / 48000;
                    if let Some(now) = clock.current_running_time() {
                        if deadline > now.nseconds() {
                            std::thread::sleep(std::time::Duration::from_nanos(
                                (deadline - now.nseconds()).min(10_000_000),
                            ));
                        }
                    } else {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                }
            }));
        } else if self.control.state.lock().unwrap().settings.click_sound {
            return Err("Click Effects audio track missing from recording pipeline".into());
        }
        Ok(())
    }
}
impl Drop for StudioSession {
    fn drop(&mut self) {
        crate::recording::trace_event(format_args!("STOP_TRACE studio drop begin"));
        self.stop.store(true, Ordering::Release);
        self.finish_audio();
        if let Some(t) = self.thread.take() {
            crate::recording::trace_event(format_args!("STOP_TRACE studio thread join begin"));
            let _ = t.join();
            crate::recording::trace_event(format_args!("STOP_TRACE studio thread join end"));
        }
        if let Some(t) = self.audio.take() {
            let _ = t.join();
        }
        if let Some((p, id)) = self.probe.take() {
            p.remove_probe(id)
        }
        if let Ok(mut s) = self.control.state.lock() {
            s.drawing = false;
            s.drag = None;
            s.mask_drag = None;
        }
    }
}
fn black(frame: &mut [u8], w: usize, h: usize, stride: usize) {
    for y in 0..h {
        for x in 0..w {
            frame[y * stride + x * 4..y * stride + x * 4 + 4].copy_from_slice(&[0, 0, 0, 255]);
        }
    }
}
#[cfg(target_os = "windows")]
fn composite(frame: &mut [u8], overlay: &[u8], w: usize, h: usize, stride: usize) {
    for y in 0..h {
        for x in 0..w {
            let p = y * stride + x * 4;
            let q = (y * w + x) * 4;
            let a = overlay[q + 3] as u32;
            for c in 0..3 {
                frame[p + c] =
                    (overlay[q + c] as u32 + frame[p + c] as u32 * (255 - a) / 255).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn new_session_discards_geometry_from_previous_recording() {
        let c = Arc::new(StudioControl::default());
        c.set_geometry(CaptureGeometry {
            x: 0.,
            y: 0.,
            width: 1920.,
            height: 1080.,
        });
        let session = StudioSession::start(&StudioSettings::default(), c.clone()).unwrap();
        assert_eq!(c.geometry(), CaptureGeometry::default());
        drop(session);
    }
    #[test]
    fn default_tools_disabled_and_old_settings_deserialize() {
        let s: StudioSettings = serde_json::from_str("{}").unwrap();
        assert!(!s.enabled());
        assert_eq!(s.ink_seconds, Some(3));
    }
    #[test]
    fn invalid_drawing_options_are_rejected() {
        let mut s = StudioSettings {
            ink_seconds: Some(1),
            ..Default::default()
        };
        assert!(s.validate().is_err());
        s.ink_seconds = Some(3);
        s.pen_width = f32::NAN;
        assert!(s.validate().is_err());
    }
    #[test]
    fn active_mask_drag_covers_old_and_new_rectangles() {
        let c = StudioControl::default();
        {
            let mut s = c.state.lock().unwrap();
            s.settings.canvas = true;
            s.drawing = true;
            s.tool = Tool::Solid;
        }
        c.pointer(Point { x: 0., y: 0. }, true, false, 0.);
        c.motion(Point { x: 10., y: 10. }, true);
        c.motion(Point { x: 10., y: 10. }, false);
        c.move_mask(0, Point { x: 20., y: 20. }, Point { x: 30., y: 30. }, false)
            .unwrap();
        let s = c.state.lock().unwrap();
        assert_eq!(
            s.scene.items[0].points,
            vec![Point { x: 0., y: 0. }, Point { x: 30., y: 30. }]
        );
    }
    #[test]
    fn escape_returns_to_click_through_and_undo_removes_one_item() {
        let c = StudioControl::default();
        {
            let mut s = c.state.lock().unwrap();
            s.settings.canvas = true;
        }
        c.set_drawing(true);
        c.pointer(Point { x: 1., y: 1. }, true, false, 0.);
        c.motion(Point { x: 5., y: 5. }, true);
        c.key("Escape", false, false, false, false, 1.);
        assert!(!c.drawing());
        c.undo();
        assert!(c.state.lock().unwrap().scene.items.is_empty());
    }
    #[test]
    fn click_halo_grows_and_fades_without_sleep() {
        let mut scene = Scene::default();
        scene.clicks.push((Point { x: 40., y: 40. }, false, 0.));
        let a = scene.paint(80, 80, 0., 32., [255, 0, 0, 255], [0, 0, 255, 255], 2., 2);
        let b = scene.paint(80, 80, 0.3, 32., [255, 0, 0, 255], [0, 0, 255, 255], 2., 2);
        let bounds = |p: &[u8]| {
            p.chunks_exact(4)
                .enumerate()
                .filter(|(_, v)| v[3] > 0)
                .map(|(n, _)| n % 80)
                .max()
                .unwrap()
        };
        assert!(bounds(&b) > bounds(&a));
        scene.expire(0.61);
        assert!(scene
            .paint(80, 80, 0.61, 32., [255, 0, 0, 255], [0, 0, 255, 255], 2., 2)
            .iter()
            .all(|p| *p == 0));
    }
    #[test]
    fn pipeline_final_mask_redacts_real_video_pixels() {
        gst::init().unwrap();
        let pipeline=gst::parse::launch("videotestsrc num-buffers=1 pattern=white ! video/x-raw,format=BGRA,width=32,height=24 ! identity name=studio_overlay ! appsink name=result sync=false").unwrap().downcast::<gst::Pipeline>().unwrap();
        let c = Arc::new(StudioControl::default());
        c.set_geometry(CaptureGeometry {
            x: 0.,
            y: 0.,
            width: 32.,
            height: 24.,
        });
        {
            let mut s = c.state.lock().unwrap();
            s.scene.items.push(Item {
                tool: Tool::Solid,
                points: vec![Point { x: 4., y: 3. }, Point { x: 12., y: 10. }],
                born: 0.,
                color: [0, 0, 0, 255],
                width: 1.,
                lifetime: Some(2.),
            });
        }
        let mut session = StudioSession {
            control: c,
            stop: Arc::new(AtomicBool::new(false)),
            thread: None,
            audio: None,
            audio_stop: Arc::new(AtomicBool::new(false)),
            audio_src: None,
            started: Instant::now(),
            enabled: true,
            probe: None,
        };
        session.attach_pipeline(&pipeline).unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        let sink = pipeline
            .by_name("result")
            .unwrap()
            .downcast::<gstreamer_app::AppSink>()
            .unwrap();
        let sample = sink
            .try_pull_sample(gst::ClockTime::from_seconds(5))
            .unwrap();
        let map = sample.buffer().unwrap().map_readable().unwrap();
        assert_eq!(
            &map[(5 * 32 + 5) * 4..(5 * 32 + 5) * 4 + 4],
            &[0, 0, 0, 255]
        );
        assert_eq!(&map[0..4], &[255, 255, 255, 255]);
        pipeline.set_state(gst::State::Null).unwrap();
    }
    #[test]
    fn invalid_mapping_never_emits_unmasked_video() {
        gst::init().unwrap();
        let pipeline=gst::parse::launch("videotestsrc num-buffers=1 pattern=white ! video/x-raw,format=BGRA,width=16,height=16 ! identity name=studio_overlay ! appsink name=result sync=false").unwrap().downcast::<gst::Pipeline>().unwrap();
        let c = Arc::new(StudioControl::default());
        {
            let mut s = c.state.lock().unwrap();
            s.scene.items.push(Item {
                tool: Tool::Solid,
                points: vec![Point { x: 0., y: 0. }, Point { x: 1., y: 1. }],
                born: 0.,
                color: [0, 0, 0, 255],
                width: 1.,
                lifetime: None,
            });
        }
        let mut session = StudioSession {
            control: c,
            stop: Arc::new(AtomicBool::new(false)),
            thread: None,
            audio: None,
            audio_stop: Arc::new(AtomicBool::new(false)),
            audio_src: None,
            started: Instant::now(),
            enabled: true,
            probe: None,
        };
        session.attach_pipeline(&pipeline).unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        let sink = pipeline
            .by_name("result")
            .unwrap()
            .downcast::<gstreamer_app::AppSink>()
            .unwrap();
        let sample = sink
            .try_pull_sample(gst::ClockTime::from_seconds(5))
            .unwrap();
        let map = sample.buffer().unwrap().map_readable().unwrap();
        assert!(map.chunks_exact(4).all(|p| p == [0, 0, 0, 255]));
        assert!(session.check().is_err());
        pipeline.set_state(gst::State::Null).unwrap();
    }
    #[test]
    fn click_audio_emits_silence_then_effect_and_finishes_without_blocking() {
        gst::init().unwrap();
        let pipeline=gst::parse::launch("videotestsrc is-live=true ! video/x-raw,format=BGRA,width=16,height=16 ! identity name=studio_overlay ! fakesink sync=false appsrc name=studio_click_audio is-live=true format=time caps=audio/x-raw,format=F32LE,rate=48000,channels=1,layout=interleaved ! appsink name=click_result sync=false").unwrap().downcast::<gst::Pipeline>().unwrap();
        let c = Arc::new(StudioControl::default());
        c.state.lock().unwrap().settings.click_sound = true;
        let mut session = StudioSession {
            control: c.clone(),
            stop: Arc::new(AtomicBool::new(false)),
            thread: None,
            audio: None,
            audio_stop: Arc::new(AtomicBool::new(false)),
            audio_src: None,
            started: Instant::now(),
            enabled: true,
            probe: None,
        };
        session.attach_pipeline(&pipeline).unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        let sink = pipeline
            .by_name("click_result")
            .unwrap()
            .downcast::<gstreamer_app::AppSink>()
            .unwrap();
        let sample = sink
            .try_pull_sample(gst::ClockTime::from_seconds(3))
            .unwrap();
        assert!(sample
            .buffer()
            .unwrap()
            .map_readable()
            .unwrap()
            .iter()
            .all(|v| *v == 0));
        c.pointer(Point { x: 5., y: 5. }, true, false, 0.);
        let mut audible = false;
        for _ in 0..30 {
            let sample = sink
                .try_pull_sample(gst::ClockTime::from_seconds(1))
                .unwrap();
            if sample
                .buffer()
                .unwrap()
                .map_readable()
                .unwrap()
                .iter()
                .any(|v| *v != 0)
            {
                audible = true;
                break;
            }
        }
        assert!(audible);
        let before = Instant::now();
        session.finish_audio();
        assert!(before.elapsed() < std::time::Duration::from_secs(1));
        pipeline.set_state(gst::State::Null).unwrap();
        assert!(session.check().is_ok());
    }
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires a private X11 display with compositor; run with XDG_SESSION_TYPE=x11 and WAYLAND_DISPLAY unset"]
    fn native_x11_click_overlay_drawing_and_cleanup() {
        use x11rb::{
            connection::Connection,
            protocol::{
                shape::{ConnectionExt as ShapeExt, SK},
                xproto::ConnectionExt,
            },
        };
        let (conn, screen) = x11rb::connect(None).unwrap();
        let root = conn.setup().roots[screen].root;
        let before = conn.query_tree(root).unwrap().reply().unwrap().children;
        let c = Arc::new(StudioControl::default());
        let settings = StudioSettings {
            click_halo: true,
            canvas: true,
            ..Default::default()
        };
        let session = StudioSession::start(&settings, c.clone()).unwrap();
        let children = conn.query_tree(root).unwrap().reply().unwrap().children;
        let overlay = *children.iter().find(|id| !before.contains(id)).unwrap();
        let wait_shape = |empty: bool| {
            let deadline = Instant::now() + std::time::Duration::from_secs(3);
            loop {
                let actual = conn
                    .shape_get_rectangles(overlay, SK::INPUT)
                    .unwrap()
                    .reply()
                    .unwrap()
                    .rectangles
                    .is_empty();
                if actual == empty {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "native input shape did not switch"
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };

        assert!(conn
            .shape_get_rectangles(overlay, SK::INPUT)
            .unwrap()
            .reply()
            .unwrap()
            .rectangles
            .is_empty());
        let injected=std::process::Command::new("python3").args(["-c",r#"import ctypes
x=ctypes.CDLL('libX11.so.6');t=ctypes.CDLL('libXtst.so.6');x.XOpenDisplay.restype=ctypes.c_void_p
x.XFlush.argtypes=[ctypes.c_void_p];x.XCloseDisplay.argtypes=[ctypes.c_void_p];t.XTestFakeMotionEvent.argtypes=[ctypes.c_void_p,ctypes.c_int,ctypes.c_int,ctypes.c_int,ctypes.c_ulong];t.XTestFakeButtonEvent.argtypes=[ctypes.c_void_p,ctypes.c_uint,ctypes.c_int,ctypes.c_ulong]
d=x.XOpenDisplay(None);t.XTestFakeMotionEvent(d,-1,160,120,0);t.XTestFakeButtonEvent(d,1,1,0);t.XTestFakeButtonEvent(d,1,0,0);x.XFlush(d);x.XCloseDisplay(d)
"#]).status().unwrap();
        assert!(injected.success());
        let deadline = Instant::now() + std::time::Duration::from_secs(2);
        while c.state.lock().unwrap().scene.clicks.is_empty() && Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!({ c.state.lock().unwrap().scene.clicks.len() }, 1);
        let image = conn
            .get_image(
                x11rb::protocol::xproto::ImageFormat::Z_PIXMAP,
                root,
                80,
                40,
                160,
                160,
                u32::MAX,
            )
            .unwrap()
            .reply()
            .unwrap();
        assert!(
            image.data.chunks_exact(4).any(|p| p[2] > 100 && p[1] > 50),
            "desktop capture contains native orange halo; max {:?}; session {:?}",
            image.data.chunks_exact(4).max_by_key(|p| p[2]).unwrap(),
            session.check()
        );
        c.set_drawing(true);
        wait_shape(false);
        assert!(!conn
            .shape_get_rectangles(overlay, SK::INPUT)
            .unwrap()
            .reply()
            .unwrap()
            .rectangles
            .is_empty());
        c.set_tool(Tool::Solid);
        let injected=std::process::Command::new("python3").args(["-c",r#"import ctypes,time
x=ctypes.CDLL('libX11.so.6');t=ctypes.CDLL('libXtst.so.6');x.XOpenDisplay.restype=ctypes.c_void_p;x.XFlush.argtypes=[ctypes.c_void_p];x.XCloseDisplay.argtypes=[ctypes.c_void_p]
t.XTestFakeMotionEvent.argtypes=[ctypes.c_void_p,ctypes.c_int,ctypes.c_int,ctypes.c_int,ctypes.c_ulong];t.XTestFakeButtonEvent.argtypes=[ctypes.c_void_p,ctypes.c_uint,ctypes.c_int,ctypes.c_ulong];t.XTestFakeKeyEvent.argtypes=[ctypes.c_void_p,ctypes.c_uint,ctypes.c_int,ctypes.c_ulong]
d=x.XOpenDisplay(None);t.XTestFakeButtonEvent(d,1,1,0);x.XFlush(d);time.sleep(.04);t.XTestFakeMotionEvent(d,-1,240,200,0);x.XFlush(d);time.sleep(.04);t.XTestFakeButtonEvent(d,1,0,0);t.XTestFakeKeyEvent(d,9,1,0);t.XTestFakeKeyEvent(d,9,0,0);x.XFlush(d);x.XCloseDisplay(d)
"#]).status().unwrap();
        assert!(injected.success());
        wait_shape(true);
        assert!(conn
            .shape_get_rectangles(overlay, SK::INPUT)
            .unwrap()
            .reply()
            .unwrap()
            .rectangles
            .is_empty());
        assert!(!c.drawing());
        assert_eq!(c.state.lock().unwrap().scene.items.len(), 1);
        assert!(session.check().is_ok());
        drop(session);
        assert!(!conn
            .query_tree(root)
            .unwrap()
            .reply()
            .unwrap()
            .children
            .contains(&overlay));
    }

    #[test]
    fn select_moves_mask_using_union_until_release() {
        let c = StudioControl::default();
        {
            let mut s = c.state.lock().unwrap();
            s.settings.canvas = true;
            s.drawing = true;
            s.tool = Tool::Solid;
        }
        c.pointer(Point { x: 10., y: 10. }, true, false, 0.);
        c.motion(Point { x: 100., y: 100. }, true);
        c.motion(Point { x: 100., y: 100. }, false);
        c.set_tool(Tool::Select);
        c.pointer(Point { x: 20., y: 20. }, true, false, 1.);
        c.motion(Point { x: 40., y: 40. }, true);
        assert_eq!(
            c.state.lock().unwrap().scene.items[0].points,
            vec![Point { x: 10., y: 10. }, Point { x: 120., y: 120. }]
        );
        c.motion(Point { x: 40., y: 40. }, false);
        assert_eq!(
            c.state.lock().unwrap().scene.items[0].points,
            vec![Point { x: 30., y: 30. }, Point { x: 120., y: 120. }]
        );
    }

    #[test]
    fn encoded_and_decoded_video_retains_solid_mask() {
        gst::init().unwrap();
        let pipeline=gst::parse::launch("videotestsrc num-buffers=1 pattern=white ! video/x-raw,format=BGRA,width=64,height=48 ! identity name=studio_overlay ! videoconvert ! x264enc tune=zerolatency ! h264parse ! avdec_h264 ! videoconvert ! video/x-raw,format=BGRA ! appsink name=result sync=false").unwrap().downcast::<gst::Pipeline>().unwrap();
        let c = Arc::new(StudioControl::default());
        c.set_geometry(CaptureGeometry {
            x: 0.,
            y: 0.,
            width: 64.,
            height: 48.,
        });
        c.state.lock().unwrap().scene.items.push(Item {
            tool: Tool::Solid,
            points: vec![Point { x: 16., y: 16. }, Point { x: 48., y: 32. }],
            born: 0.,
            color: [0, 0, 0, 255],
            width: 1.,
            lifetime: None,
        });
        let mut session = StudioSession {
            control: c,
            stop: Arc::new(AtomicBool::new(false)),
            thread: None,
            audio: None,
            audio_stop: Arc::new(AtomicBool::new(false)),
            audio_src: None,
            started: Instant::now(),
            enabled: true,
            probe: None,
        };
        session.attach_pipeline(&pipeline).unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        let sink = pipeline
            .by_name("result")
            .unwrap()
            .downcast::<gstreamer_app::AppSink>()
            .unwrap();
        let sample = sink
            .try_pull_sample(gst::ClockTime::from_seconds(5))
            .unwrap();
        let map = sample.buffer().unwrap().map_readable().unwrap();
        assert!(map[(24 * 64 + 32) * 4..(24 * 64 + 32) * 4 + 3]
            .iter()
            .all(|v| *v < 10));
        assert!(map[0..3].iter().all(|v| *v > 245));
        pipeline.set_state(gst::State::Null).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "private Xvfb/compositor endurance test; default duration one hour"]
    fn long_studio_x11_synthetic_multitrack() {
        gst::init().unwrap();
        let seconds = std::env::var("CAPRA_STUDIO_STRESS_SECONDS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(3600);
        assert!(seconds > 0);
        let output = std::env::var("CAPRA_STUDIO_ARTIFACT_DIR").unwrap_or_else(|_| "/tmp".into());
        let path = std::path::Path::new(&output)
            .join(format!("studio-endurance-{}.mkv", std::process::id()));
        assert!(!path.exists());
        let c = Arc::new(StudioControl::default());
        let mut session = StudioSession::start(
            &StudioSettings {
                canvas: true,
                click_halo: true,
                click_sound: true,
                shortcuts: true,
                ..Default::default()
            },
            c.clone(),
        )
        .unwrap();
        let effects = session.audio_branch(2);
        let description = format!(
            r#"matroskamux name=mux streamable=true max-cluster-duration=2000000000 ! filesink location={} ximagesrc use-damage=false show-pointer=true ! video/x-raw,framerate=30/1 ! videoconvert ! video/x-raw,format=BGRA ! identity name=studio_overlay ! videoconvert ! x264enc tune=zerolatency speed-preset=veryfast bitrate=500 key-int-max=60 ! h264parse ! queue ! mux.video_0 audiotestsrc is-live=true freq=440 ! audioconvert ! audio/x-raw,format=S16LE,rate=48000,channels=1 ! voaacenc ! aacparse ! taginject name=endurance_desktop_tags tags="title=Desktop Audio" ! queue ! mux.audio_0 audiotestsrc is-live=true freq=880 ! audioconvert ! audio/x-raw,format=S16LE,rate=48000,channels=1 ! voaacenc ! aacparse ! taginject name=endurance_microphone_tags tags="title=Microphone" ! queue ! mux.audio_1 {}"#,
            format_args!(
                "\"{}\"",
                path.to_string_lossy()
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"")
            ),
            effects
        );
        let pipeline = gst::parse::launch(&description)
            .unwrap()
            .downcast::<gst::Pipeline>()
            .unwrap();
        for (name, title) in [
            ("endurance_desktop_tags", "Desktop Audio"),
            ("endurance_microphone_tags", "Microphone"),
        ] {
            pipeline
                .by_name(name)
                .unwrap()
                .set_property("tags", format!("title=(string)\"{title}\""));
        }
        session.attach_pipeline(&pipeline).unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        let bus = pipeline.bus().unwrap();
        let clock = Instant::now();
        let mut ticks = 0u64;
        c.set_tool(Tool::Solid);
        c.set_drawing(true);
        c.pointer(Point { x: 10., y: 10. }, true, false, 0.);
        c.motion(Point { x: 100., y: 100. }, true);
        c.motion(Point { x: 100., y: 100. }, false);
        c.set_drawing(false);
        while clock.elapsed().as_secs() < seconds {
            let now = clock.elapsed().as_secs_f64();
            let x = 160. + (ticks % 300) as f32;
            c.pointer(
                Point { x, y: 200. },
                ticks.is_multiple_of(2),
                !ticks.is_multiple_of(2),
                now,
            );
            c.set_tool(Tool::Pen);
            c.set_drawing(true);
            c.pointer(Point { x, y: 300. }, true, false, now);
            c.motion(
                Point {
                    x: x + 30.,
                    y: 330.,
                },
                true,
            );
            c.motion(
                Point {
                    x: x + 30.,
                    y: 330.,
                },
                false,
            );
            c.set_drawing(false);
            c.key("P", true, false, false, true, now);
            session.check().unwrap();
            if let Some(error) = bus.pop_filtered(&[gst::MessageType::Error]) {
                panic!("endurance pipeline error: {error:?}")
            }
            if ticks.is_multiple_of(100) {
                println!(
                    "studio endurance elapsed={:.1}s file={} items={} {}",
                    now,
                    path.display(),
                    c.state.lock().unwrap().scene.items.len(),
                    std::fs::read_to_string("/proc/self/status")
                        .unwrap_or_default()
                        .lines()
                        .find(|l| l.starts_with("VmRSS:"))
                        .unwrap_or("")
                );
            }
            ticks += 1;
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        session.finish_audio();
        assert!(pipeline.send_event(gst::event::Eos::new()));
        let terminal = bus
            .timed_pop_filtered(
                gst::ClockTime::from_seconds(15),
                &[gst::MessageType::Eos, gst::MessageType::Error],
            )
            .expect("endurance EOS timeout");
        assert_eq!(terminal.type_(), gst::MessageType::Eos);
        pipeline.set_state(gst::State::Null).unwrap();
        session.check().unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() > 1000);
        println!(
            "ENDURANCE_COMPLETE seconds={seconds} file={}",
            path.display()
        );
    }
}
