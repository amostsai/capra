#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
extern crate gpui_kit as gpui;
mod ui;

use capra::controller::RecorderApp;
use capra::platform::{self, Instance, InstanceResult};
use gpui_kit::{
    component::{Theme, ThemeMode},
    *,
};
use std::sync::mpsc::channel;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().any(|arg| arg == "--version" || arg == "-V") {
        println!("capra {}", capra::APP_VERSION);
        return Ok(());
    }
    platform::initialize_runtime();
    let toggle = std::env::args().any(|arg| arg == "--toggle");
    let action = if toggle { "toggle" } else { "focus" };
    let InstanceResult::Primary(mut instance) =
        Instance::start(&platform::config_directory(), action)?
    else {
        return Ok(());
    };
    if toggle {
        eprintln!("未發現運行中的錄影主程式");
        return Ok(());
    }
    if let Err(error) = capra::diagnostics::initialize(&platform::config_directory()) {
        eprintln!("無法建立診斷紀錄: {error}");
    }
    capra::recording::log_event(format_args!("APP_START version={}", capra::APP_VERSION));
    gstreamer::init()?;
    let rx = std::mem::replace(&mut instance.events, channel().1);
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Light, None, cx);
            Theme::update(cx, |theme| {
                theme.font_family = if cfg!(windows) {
                    "Microsoft JhengHei UI"
                } else {
                    "Noto Sans CJK TC"
                }
                .into();
                theme.font_size = px(18.);
                theme.colors.primary = rgb(0x087f8c).into();
                theme.colors.primary_hover = rgb(0x096c77).into();
                theme.colors.primary_active = rgb(0x075c65).into();
                theme.colors.primary_foreground = rgb(0xffffff).into();
                theme.colors.ring = rgb(0x087f8c).into();
            });
            cx.bind_keys([
                KeyBinding::new("f9", ui::ToggleRecording, Some("Recorder")),
                KeyBinding::new("ctrl-q", ui::CloseRecorder, Some("Recorder")),
            ]);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let bounds = Bounds::centered(None, size(px(1200.), px(880.)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some(format!("capra {}", capra::APP_VERSION).into()),
                        appears_transparent: false,
                        ..Default::default()
                    }),
                    window_min_size: Some(size(px(1020.), px(760.))),
                    app_id: Some("capra".into()),
                    window_decorations: Some(WindowDecorations::Client),
                    app_owns_titlebar_drag: true,
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    let view = cx.new(|cx| ui::RecorderView::new(RecorderApp::new(rx), window, cx));
                    let weak = view.downgrade();
                    window.on_window_should_close(cx, move |_, cx| {
                        weak.update(cx, |view, cx| {
                            let allowed = view.app.request_close();
                            cx.notify();
                            allowed
                        })
                        .unwrap_or(true)
                    });
                    view
                },
            )
            .expect("無法建立錄影視窗");
            cx.activate(true);
        });
    Ok(())
}
