//! Independent audio tracks and fail-closed application capture.
use gstreamer::{self as gst, prelude::*};
use serde::{Deserialize, Serialize};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(any(target_os = "windows", test))]
mod windows_rules;
#[cfg(any(target_os = "windows", test))]
mod windows_sources;
#[cfg(target_os = "linux")]
use linux as backend;
#[cfg(target_os = "windows")]
use windows as backend;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioMode {
    #[default]
    All,
    Include,
    Exclude,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioOptions {
    pub mode: AudioMode,
    /// Stable application identifiers, never PIDs or temporary PipeWire node IDs.
    pub applications: Vec<String>,
}
impl AudioOptions {
    pub fn allows(&self, id: &str) -> bool {
        match self.mode {
            AudioMode::All => true,
            AudioMode::Include => self.applications.iter().any(|rule| rule == id),
            AudioMode::Exclude => !self.applications.iter().any(|rule| rule == id),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Application {
    pub id: String,
    pub name: String,
}
pub fn applications() -> Result<Vec<Application>, String> {
    backend::applications()
}

pub(crate) fn quote(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}
fn track(source: &str, name: &str, volume: f32, index: usize) -> String {
    // Explicit request pad indices keep ordering independent of source scheduling.
    format!("{source} ! queue max-size-time=1000000000 ! audioconvert ! audioresample ! audio/x-raw,format=S16LE,rate=48000,channels=2 ! volume volume={volume} ! voaacenc bitrate=192000 ! aacparse ! taginject name=capra_audio_tags_{index} tags={} ! queue ! mux.audio_{index}", quote(&format!("title=(string)\"{name}\"")))
}
pub struct AudioSession {
    branches: String,
    titles: Vec<String>,
    resource: Option<backend::Capture>,
}
impl AudioSession {
    fn from_sources(
        system: Option<String>,
        mic: Option<String>,
        system_volume: f32,
        mic_volume: f32,
    ) -> Self {
        let mut branches = Vec::new();
        let mut titles = Vec::new();
        if let Some(source) = system {
            titles.push("Desktop Audio".into());
            branches.push(track(
                &source,
                "Desktop Audio",
                system_volume,
                branches.len(),
            ));
        }
        if let Some(source) = mic {
            titles.push("Microphone".into());
            branches.push(track(&source, "Microphone", mic_volume, branches.len()));
        }
        Self {
            branches: branches.join(" "),
            titles,
            resource: None,
        }
    }
    pub fn start(
        options: &AudioOptions,
        record_system: bool,
        record_mic: bool,
        system_volume: f32,
        mic_volume: f32,
    ) -> Result<Self, String> {
        if !system_volume.is_finite()
            || !mic_volume.is_finite()
            || system_volume < 0.
            || mic_volume < 0.
        {
            return Err("音訊音量必須是有限的非負數".into());
        }
        let (system, resource) = if record_system {
            let capture = backend::Capture::start(options)?;
            (Some(capture.source()), Some(capture))
        } else {
            (None, None)
        };
        let mic = if record_mic {
            Some(backend::microphone()?)
        } else {
            None
        };
        let mut session = Self::from_sources(system, mic, system_volume, mic_volume);
        session.resource = resource;
        Ok(session)
    }
    pub fn pipeline_branches(&self) -> String {
        self.branches.clone()
    }
    pub fn attach_pipeline(&self, pipeline: &gst::Pipeline) -> Result<(), String> {
        for (index, title) in self.titles.iter().enumerate() {
            let tags = pipeline
                .by_name(&format!("capra_audio_tags_{index}"))
                .ok_or("缺少音訊標籤元件")?;
            tags.set_property("tags", format!("title=(string)\"{title}\""));
            // A live mux can write its streamable header as soon as every pad
            // has caps, before taginject sees the first buffer. Queue the title
            // on the peer before caps, so its track name is initialized first.
            let title = title.clone();
            tags.static_pad("src").ok_or("缺少音訊標籤輸出")?.add_probe(
                gst::PadProbeType::EVENT_DOWNSTREAM,
                move |pad, info| {
                    if info
                        .event()
                        .is_some_and(|event| matches!(event.view(), gst::EventView::Caps(_)))
                    {
                        let mut list = gst::TagList::new();
                        list.get_mut()
                            .unwrap()
                            .add::<gst::tags::Title>(&title.as_str(), gst::TagMergeMode::Replace);
                        if let Some(peer) = pad.peer() {
                            peer.send_event(gst::event::Tag::new(list));
                        }
                    }
                    gst::PadProbeReturn::Ok
                },
            );
        }
        if let Some(resource) = &self.resource {
            resource.attach_pipeline(pipeline)?;
        }
        Ok(())
    }
    /// Stop backend graph enrollment before sending the pipeline EOS.
    pub fn prepare_stop(&self) {
        if let Some(resource) = &self.resource {
            resource.prepare_stop();
        }
    }
    pub fn check(&self) -> Result<(), String> {
        if let Some(resource) = &self.resource {
            resource.check()?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests;
