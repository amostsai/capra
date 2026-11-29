# capra

Rust 桌面錄影工具，使用 **GPUI Component / GPUI Kit 0.8.1** 介面。Ubuntu 支援 Wayland（Desktop Portal / PipeWire）及 X11，系統聲音與麥克風分軌儲存；另提供 Windows 11 原生後端與待實機驗證的 Windows 版本。

<img src="assets/capra-logo.png" alt="capra logo" width="200">

圖示原稿保留於 `assets/capra-logo.png`；`assets/icons/` 包含 Ubuntu hicolor 所需的各尺寸 PNG，會隨安裝包一起安裝。介面圖示內嵌於執行檔，可單獨搬移執行檔。

介面分為「錄影、錄影救援、設定」三個頁面，以左側導覽切換。主頁提供錄影計時、音訊開關與畫質選項，設定頁會自動記住調整。

新增的教學工具包含系統／麥克風分軌、應用程式音訊包含／排除、左右鍵光圈與獨立音效、快捷鍵顯示、即時畫筆及持續遮罩。MP4 預設播放包含所有已啟用來源的 Playback Mix，並保留獨立音軌供剪輯（剪輯分軌時請靜音 Playback Mix）。完整操作與平台限制見 [教學工具使用說明](docs/studio-guide.md)。桌面互動限 Ubuntu X11／Windows；Wayland 保留錄影與音訊。

![錄影主頁](docs/ui/recorder.png)

[設定畫面](docs/ui/settings.png) · [救援畫面](docs/ui/recovery.png)

## 錄影與安全儲存

1. 點主頁右側紅色圓圈開始錄影，Wayland 使用者依系統視窗選擇畫面。
2. 錄影先寫入 MKV，停止後完成收尾，再轉成 MP4；視訊與獨立音軌直接複製，多來源時另編碼預設混音軌。
3. 錄影中右側按鈕改為紅色方塊，點擊後停止並顯示儲存／轉換狀態；處理期間按鈕停用，不能開始另一段錄影。F9 也可開始／停止。
4. 關閉視窗會先停止、完成寫檔與轉換，再退出。轉換失敗時視窗保留錯誤訊息，MKV 也會留下。

設定頁的「保留 MKV 原檔」預設開啟。取消勾選後，只有在 MP4 成功產生、確認包含有效影音資料並完成檔案同步後，才會刪除 MKV。轉換失敗時一律保留來源。自動播放與開啟資料夾維持獨立選項。

設定會自動儲存到 `$XDG_CONFIG_HOME/capra/settings.json`，沒有指定 XDG_CONFIG_HOME 時使用 `~/.config/capra/settings.json`；Windows 使用 `%APPDATA%/capra/settings.json`。

## 當機後救援 / MKV 轉 MP4

重新啟動時，程式會掃描設定的儲存目錄，列出沒有對應 MP4 的 `recording_*.mkv`。在「錄影救援」頁可按「救援轉換」，也能手動選擇、輸入路徑或拖入 MKV。

- 轉換直接複製視訊與原始音軌，多個 capra 音訊來源會額外編碼預設 Playback Mix；不覆蓋既有 MP4；同名時另存 `_converted_N.mp4`。
- 目前支援一個視訊軌道及多個音訊軌道。含額外影像、字幕或附件的 MKV 會明確拒絕，避免遺失未轉出的內容。
- 斷電可能讓最後一小段資料尚未落盤，甚至損壞檔案系統；MKV 無法保證每次完整恢復。
- 正常錄影預留短 cluster，降低對檔尾索引的依賴。轉換使用暫存檔，確認成功後才發布正式 MP4。
- 空間不足會提前停止錄影。若不足以轉 MP4，先清出空間，再於救援頁重試。
- 保留 MKV 時需要同時存放 MKV 與 MP4，需同時容納兩份影音資料，另加混音音軌的空間。

## 相依環境與執行

### Ubuntu 發行檔

本機產出的檔案位於 `dist/`：

- `capra`：可直接啟動的 Ubuntu 26.04 x86_64 執行檔，執行 `./dist/capra`。
- `capra_0.2.4_ubuntu26.04_amd64.deb`：Ubuntu 26.04 x86_64 安裝套件。
- `capra-0.2.4-ubuntu26.04-x86_64.tar.gz`：執行檔及執行說明。
- `SHA256SUMS`：檔案校驗碼。

安裝方式：`sudo apt install ./dist/capra_0.2.4_ubuntu26.04_amd64.deb`。
此版本在 Ubuntu 26.04 建置，不能視為 Ubuntu 22.04／24.04 相容版本；舊版需要另外使用對應的建置環境。

重新打包：先完成 release 建置，再執行 `python3 tools/package-ubuntu.py target/release/capra`。打包工具依主機套件資料庫產生原生函式庫版本需求，不包含個人設定或錄影。

直接執行的 Ubuntu 版本仍需要系統已安裝 GStreamer、FFmpeg 等執行相依套件；應用程式音訊隔離另需要 `pipewire-bin`。Windows 原生及交叉建置／封裝方式見 [Windows 說明](docs/windows-build.md)，原生執行驗證狀態須依建置紀錄確認，不能以編譯成功代替實機驗收。

### Windows 11 發行檔

`dist/windows-0.2.6/capra-windows-x64.zip`：Windows 11 x64 完整套件，內含執行檔、GStreamer、FFmpeg 與必要 DLL。請先結束舊版，完整解壓縮到新資料夾，再執行 `capra.cmd`；不可只複製 `capra.exe`。介面顯示版本 0.2.6，修正 Windows 在畫面處理落後時的補幀積壓及停止收尾，編碼仍為 H.264。診斷紀錄位於 `%APPDATA%\capra\diagnostics`。

[本版驗證範圍與限制](docs/validation-0.2.6-windows.md)會區分 Windows PE／Wine 測試與原生 Windows 11 錄影驗收。

### 從原始碼建置

需要 **Rust 1.95.0 或更新版本**、可用的 Vulkan 圖形驅動、GStreamer 開發套件及對應的影像來源／H.264／AAC／Matroska 插件、FFmpeg（含 ffprobe）、PulseAudio 或 PipeWire 的 PulseAudio 相容層及 `pactl`。Wayland 另需可用的 xdg-desktop-portal 與桌面後端；檔案選擇器使用系統 Portal。中文字型使用系統的 Noto CJK 等字型。Linux 客戶端裝飾的標題列會透過安全關閉流程等待錄影完成。

```bash
# 使用 rustup 時會依 rust-toolchain.toml 選擇 Rust 1.95.0
cargo run
cargo build --release
./target/release/capra

# 這台電腦另有專案專用工具鏈，不變更系統 Rust
./tools/cargo.sh run
./tools/cargo.sh build --release
```

可於設定頁加入 Ubuntu 應用程式選單。啟動器會指向安裝時正在執行的二進位檔；請使用更新後的執行檔重新加入。F9 可開始／停止，跨視窗快捷鍵需先在設定頁註冊 GNOME 系統快捷鍵。

## 驗證

Windows 0.2.3 完成狀態更新修正見 [驗證紀錄](docs/validation-0.2.3.md)。0.2.2 停止錄影修正見 [驗證紀錄](docs/validation-0.2.2.md)。Ubuntu 0.2.4 的停止及版本顯示修正見 [驗證紀錄](docs/validation-0.2.4.md)；0.2.1 的播放混音修正見 [驗證紀錄](docs/validation-0.2.1.md)。0.2.0 的實際測試範圍與尚未完成項目見 [驗證紀錄](docs/validation-0.2.0.md)。

```bash
# 核心測試不需要載入 GPU 介面，可在無螢幕環境執行
./tools/cargo.sh test --no-default-features --lib
./tools/cargo.sh fmt --check
./tools/cargo.sh clippy --all-targets -- -D warnings
./tools/cargo.sh build
# 需要 Xvfb、libXtst 與 FFmpeg；會拒絕干擾正在執行的錄影程式
python3 tests/gui_close_smoke.py target/debug/capra
```

測試涵蓋正常 GStreamer 影音錄影、EOS 逾時、SIGKILL 中斷後的 MKV 救援、保留／刪除設定、損壞輸入、同名輸出、額外軌道保護、完成訊息競態與設定持久化。GUI 測試使用獨立 Xvfb 畫面，不錄製使用者桌面，檢查停止後立即關閉及錄影中直接關閉的實際流程。


## 開發結構

- `src/controller.rs`：錄影工作、訊息、設定與關閉協調，獨立於 UI 框架。
- `src/ui.rs`：GPUI Component 介面、輸入、開關、滑桿與頁面。
- `src/main.rs`：GPUI 啟動、單一實例 IPC 與原生視窗生命週期。
- `src/recording.rs`、`src/media.rs`：GStreamer 錄影與 FFmpeg 轉檔／救援。
- `src/platform.rs`：平台路徑、單一實例通訊、媒體工具、捷徑與安全發布。
- `src/audio/`：分軌與 PipeWire／WASAPI 應用程式音訊隔離。
- `src/studio/`：全域輸入、原生桌面疊圖、畫筆模型、音效與編碼前遮罩。

GPUI Kit 版本已固定，避免相依的 GPUI 快照不相容。其 GPUI 快照使用 Rust 1.95 的 `std::hint::cold_path`，因此系統 Rust 1.93 不足以編譯新版 UI。工具鏈安裝在使用者快取，不修改系統預設版本。其他開發環境可直接使用 rustup 的 1.95.0 工具鏈。

參考：[GPUI Kit](https://github.com/longbridge/gpui-kit)、[Rust cold_path](https://doc.rust-lang.org/std/hint/fn.cold_path.html)。

### Ubuntu 0.2.4

介面側欄與視窗標題顯示版本；也可執行 `capra --version`。本版補交 0.2.2／0.2.3 已有的停止計時凍結、各來源非同步 EOS 及視窗暫時不可用時重試狀態輪詢；並拒絕用延遲的啟動／錄影通知覆寫使用者已要求的停止狀態。

本機診斷記錄位於設定資料夾的 `diagnostics/`（Ubuntu 通常是 `~/.config/capra/diagnostics/`），記錄版本、錄影檔路徑與生命週期，不記錄影音內容；使用有上限的非阻塞佇列，磁碟寫入不阻塞停止按鈕。

目前發行編碼仍為 H.264（x264 軟體）與 AAC。硬體 HEVC（H.265）尚未實作；開源公開下載及使用硬體功能，都不代表已取得 HEVC 專利授權，散布範圍需另行確認。見 [Access Advance FAQ](https://accessadvance.com/faq/)。

本次檢查與限制詳見 [0.2.4 驗證紀錄](docs/validation-0.2.4.md)。尚未完成 Ubuntu Wayland 與音訊共同錄製 2 小時 46 分鐘的實時驗收，不能以短測替代。
