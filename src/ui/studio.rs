use super::*;
use capra::{audio::AudioMode, studio::Tool};

impl RecorderView {
    fn refresh_audio_apps(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.audio_loading || self.app.busy() {
            return;
        }
        self.audio_loading = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async { capra::audio::applications() })
                .await;
            let _ = this.update_in(cx, |view, _, cx| {
                view.audio_loading = false;
                match result {
                    Ok(apps) => {
                        view.audio_apps = apps;
                        view.audio_apps_error = None
                    }
                    Err(e) => view.audio_apps_error = Some(e),
                };
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn audio_isolation(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.app.busy();
        let mut modes = div().flex().flex_wrap().gap_2();
        for (id, mode, label) in [
            ("audio-all", AudioMode::All, "全部系統聲音"),
            ("audio-include", AudioMode::Include, "僅錄製勾選軟體"),
            ("audio-exclude", AudioMode::Exclude, "排除勾選軟體"),
        ] {
            modes = modes.child(
                Button::new(id)
                    .label(label)
                    .selected(self.app.settings.audio.mode == mode)
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.app.settings.audio.mode = mode;
                        this.changed(cx)
                    })),
            );
        }
        let mut apps = div().flex().flex_col().gap_3();
        for (index, app) in self.audio_apps.iter().enumerate() {
            let id = app.id.clone();
            apps = apps.child(setting_row(
                app.name.clone(),
                app.id.clone(),
                Switch::new(("audio-app", index))
                    .accessibility_label(format!("錄製規則：{}", app.name))
                    .checked(self.app.settings.audio.applications.contains(&id))
                    .disabled(busy || self.app.settings.audio.mode == AudioMode::All)
                    .on_change(cx.listener(move |this, on, _, cx| {
                        this.app.settings.audio.applications.retain(|v| v != &id);
                        if *on {
                            this.app.settings.audio.applications.push(id.clone());
                        }
                        this.changed(cx);
                    })),
            ));
        }
        let count = self.app.settings.audio.applications.len();
        card().flex().flex_col().gap_4()
            .child(section("分軌與應用程式音訊","MKV 保留獨立音軌；MP4 預設同時播放系統聲音與麥克風，並保留分軌。"))
            .child(muted("Playback Mix 為預設混音，另存 Desktop Audio ／ Microphone ／ Click Effects。剪輯分軌時請靜音 Playback Mix，避免聲音重複。"))
            .child(modes)
            .child(div().flex().items_center().justify_between().gap_3().child(muted(format!("已儲存 {count} 個應用程式規則"))).child(Button::new("refresh-audio-apps").label(if self.audio_loading {"讀取中…"}else{"更新軟體清單"}).disabled(busy||self.audio_loading).on_click(cx.listener(|this,_,window,cx|this.refresh_audio_apps(window,cx)))))
            .child(apps)
            .when(self.audio_apps.is_empty(),|body|body.child(muted("請先讓軟體播放聲音，再更新清單。僅包含模式沒有符合來源時錄製靜音。")))
            .when(cfg!(windows),|body|body.child(muted("Windows 排除模式目前限一個已啟動的程序樹；目標退出會安全停止。多重排除不會退回成錄製全部聲音。")))
            .when_some(self.audio_apps_error.clone(),|body,e|body.child(div().text_color(rgb(0xb83245)).child(e)))
    }
    pub(super) fn studio_settings(&self, cx: &mut Context<Self>) -> Div {
        let busy = self.app.busy();
        let supported = capra::platform::interactive_supported()
            && self.app.settings.video_backend != VideoBackend::WaylandPipeWire;
        let disabled = busy || !supported;
        let prefs = &self.app.settings.studio;
        let mut root =
            card()
                .flex()
                .flex_col()
                .gap_4()
                .child(section(
                    "教學與操作提示",
                    "Ubuntu X11／Windows 可使用；開啟後於下一次錄影生效。",
                ))
                .when(!supported, |body| {
                    body.child(div().text_color(rgb(0xad781c)).child(
                        "此來源不支援互動工具：請切換至 X11／Windows 桌面，或停用互動工具。",
                    ))
                    .child(
                        Button::new("studio-disable-all")
                            .label("停用互動工具")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let s = &mut this.app.settings.studio;
                                s.click_halo = false;
                                s.click_sound = false;
                                s.shortcuts = false;
                                s.canvas = false;
                                this.changed(cx)
                            })),
                    )
                })
                .child(setting_row(
                    "點擊擴散光圈",
                    "左鍵與右鍵使用不同顏色，點擊後擴散淡出。",
                    Switch::new("studio-halo")
                        .accessibility_label("點擊擴散光圈")
                        .checked(prefs.click_halo)
                        .disabled(disabled)
                        .on_change(cx.listener(|this, on, _, cx| {
                            this.app.settings.studio.click_halo = *on;
                            this.changed(cx)
                        })),
                ))
                .child(setting_row(
                    "點擊音效",
                    "獨立音軌，不混入系統聲音或麥克風。",
                    Switch::new("studio-sound")
                        .accessibility_label("點擊音效")
                        .checked(prefs.click_sound)
                        .disabled(disabled)
                        .on_change(cx.listener(|this, on, _, cx| {
                            this.app.settings.studio.click_sound = *on;
                            this.changed(cx)
                        })),
                ))
                .child(setting_row(
                    "快捷鍵可視化",
                    "只顯示快捷鍵與導覽按鍵，不顯示一般文字輸入。",
                    Switch::new("studio-keys")
                        .accessibility_label("快捷鍵可視化")
                        .checked(prefs.shortcuts)
                        .disabled(disabled)
                        .on_change(cx.listener(|this, on, _, cx| {
                            this.app.settings.studio.shortcuts = *on;
                            this.changed(cx)
                        })),
                ))
                .child(setting_row(
                    "即時畫筆與遮罩",
                    "Ctrl + Alt + D 切換繪圖，Escape 返回一般操作。",
                    Switch::new("studio-canvas")
                        .accessibility_label("即時畫筆與遮罩")
                        .checked(prefs.canvas)
                        .disabled(disabled)
                        .on_change(cx.listener(|this, on, _, cx| {
                            this.app.settings.studio.canvas = *on;
                            this.changed(cx)
                        })),
                ));
        let mut sizes = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(muted("光圈大小"));
        for (i, value) in [16., 32., 48., 64.].into_iter().enumerate() {
            sizes = sizes.child(
                Button::new(("halo-size", i))
                    .label(format!("{} px", value as u32))
                    .selected(prefs.halo_radius == value)
                    .disabled(disabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.app.settings.studio.halo_radius = value;
                        this.changed(cx)
                    })),
            );
        }
        root = root.child(sizes);
        let mut volumes = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(muted("音效音量"));
        for (i, value) in [0.25, 0.5, 0.75, 1.].into_iter().enumerate() {
            volumes = volumes.child(
                Button::new(("click-volume", i))
                    .label(format!("{}%", (value * 100.) as u32))
                    .selected(prefs.click_volume == value)
                    .disabled(disabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.app.settings.studio.click_volume = value;
                        this.changed(cx)
                    })),
            );
        }
        root = root.child(volumes);
        let mut positions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(muted("快捷鍵位置"));
        for (i, label) in ["左上", "右上", "左下", "右下"].into_iter().enumerate() {
            positions = positions.child(
                Button::new(("key-position", i))
                    .label(label)
                    .selected(prefs.key_corner == i as u8)
                    .disabled(disabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.app.settings.studio.key_corner = i as u8;
                        this.changed(cx)
                    })),
            );
        }
        root = root.child(positions);
        let mut durations = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(muted("按鍵停留"));
        for (i, seconds) in [1., 2., 3., 5.].into_iter().enumerate() {
            durations = durations.child(
                Button::new(("key-duration", i))
                    .label(format!("{} 秒", seconds as u32))
                    .selected(prefs.key_seconds == seconds)
                    .disabled(disabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.app.settings.studio.key_seconds = seconds;
                        this.changed(cx)
                    })),
            );
        }
        root = root.child(durations);
        let mut fading = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(muted("筆跡保留"));
        for (i, value, label) in [
            (0, None, "持續保留"),
            (1, Some(2), "2 秒淡出"),
            (2, Some(3), "3 秒淡出"),
        ] {
            fading = fading.child(
                Button::new(("ink-fade", i as usize))
                    .label(label)
                    .selected(prefs.ink_seconds == value)
                    .disabled(disabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.app.settings.studio.ink_seconds = value;
                        this.changed(cx)
                    })),
            );
        }
        root = root.child(fading);
        let mut widths = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(muted("畫筆寬度"));
        for (i, width) in [3., 5., 10., 20.].into_iter().enumerate() {
            widths = widths.child(
                Button::new(("pen-width", i))
                    .label(format!("{} px", width as u32))
                    .selected(prefs.pen_width == width)
                    .disabled(disabled)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.app.settings.studio.pen_width = width;
                        this.changed(cx)
                    })),
            );
        }
        root = root.child(widths);
        let palette = [
            ("紅", [255, 50, 60, 255]),
            ("黃", [255, 200, 40, 255]),
            ("藍", [60, 150, 255, 255]),
            ("綠", [30, 200, 110, 255]),
            ("紫", [170, 90, 230, 255]),
        ];
        for (kind, title) in [(0, "畫筆顏色"), (1, "左鍵光圈"), (2, "右鍵光圈")] {
            let mut colors = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(muted(title));
            for (index, (name, color)) in palette.into_iter().enumerate() {
                let current = match kind {
                    0 => prefs.pen_color,
                    1 => prefs.left_color,
                    _ => prefs.right_color,
                };
                colors = colors.child(
                    Button::new((SharedString::from(format!("studio-color-{kind}")), index))
                        .label(name)
                        .selected(current == color)
                        .disabled(disabled)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            match kind {
                                0 => this.app.settings.studio.pen_color = color,
                                1 => this.app.settings.studio.left_color = color,
                                _ => this.app.settings.studio.right_color = color,
                            };
                            this.changed(cx)
                        })),
                );
            }
            root = root.child(colors);
        }
        root.child(muted("遮罩持續保留，不隨筆跡淡出。Ctrl + Alt + H 暫停／恢復操作提示；繪圖模式可用 Ctrl + Z 復原。"))
    }
    pub(super) fn live_canvas(&self, cx: &mut Context<Self>) -> Div {
        let ready = self.app.lifecycle.phase == Phase::Recording;
        let mut tools = div().flex().flex_wrap().gap_2();
        for (i, tool, label) in [
            (8, Tool::Select, "移動／縮放遮罩"),
            (0, Tool::Pen, "自由筆"),
            (1, Tool::Highlighter, "螢光筆"),
            (2, Tool::Arrow, "箭頭"),
            (3, Tool::Rectangle, "矩形"),
            (4, Tool::Ellipse, "圓形"),
            (5, Tool::Mosaic, "馬賽克"),
            (6, Tool::Blur, "模糊"),
            (7, Tool::Solid, "實色遮罩"),
        ] {
            tools = tools.child(
                Button::new(("live-tool", i as usize))
                    .label(label)
                    .selected(self.app.studio.tool() == tool)
                    .disabled(!ready)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.app.studio.set_tool(tool);
                        cx.notify()
                    })),
            );
        }
        card()
            .flex()
            .flex_col()
            .gap_3()
            .child(section(
                "即時畫筆",
                "先選工具，再用 Ctrl + Alt + D 進入畫筆；Escape 可返回一般操作。",
            ))
            .child(tools)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("live-drawing")
                            .label(if self.app.studio.drawing() {
                                "退出畫筆模式"
                            } else {
                                "進入畫筆模式"
                            })
                            .selected(self.app.studio.drawing())
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app.studio.toggle_drawing();
                                cx.notify()
                            })),
                    )
                    .child(
                        Button::new("live-undo")
                            .label("復原")
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app.studio.undo();
                                cx.notify()
                            })),
                    )
                    .child(
                        Button::new("live-clear")
                            .label("清除標註與遮罩")
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app.studio.clear();
                                cx.notify()
                            })),
                    )
                    .child(
                        Button::new("live-pause")
                            .label(if self.app.studio.hints_paused() {
                                "恢復操作提示"
                            } else {
                                "暫停操作提示"
                            })
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app.studio.toggle_hints();
                                cx.notify()
                            })),
                    ),
            )
    }
}
