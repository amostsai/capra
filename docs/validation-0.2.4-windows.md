# Windows 11 0.2.4 發行驗證

本次將 Ubuntu 0.2.4 相同原始碼編譯為 Windows 11 x64。包括側欄／標題版本顯示、停止後忽略延遲的錄影狀態訊息，以及有上限、非阻塞的本機診斷紀錄。

本版保留軟體 H.264／AAC、MKV 錄製與 MP4 轉換、預設混音及獨立音軌，沒有新增硬體 H.265。

2026-11-29 驗證結果：

- Windows MSVC release 編譯成功。
- Wine 10 執行 Windows PE 測試：61 項通過、1 項略過、0 項失敗。
- 隨附 GStreamer 必要元件與 FFmpeg／FFprobe 啟動成功。
- MKV／MP4 雙音軌轉換、解碼、440／880 Hz 音軌分離及中文含空格路徑檢查通過。
- 詳細結果隨套件提供於 `PACKAGE-CHECKS.json`、`WINDOWS-PE-CHECKS.json` 與測試紀錄。

原始碼 commit：`ddaf4d8abd79b83dadd61c897592c9970827a904`。

`capra.exe` SHA-256：`efe2a06f0447a56e3c04a86417d2ccd20ef8676d83faa92a903eb47cf044b513`。

使用完整解壓縮的 `capra.cmd` 啟動；不得只搬移 capra.exe。診斷紀錄位於 `%APPDATA%\capra\diagnostics`。本次沒有啟動原生 Windows 虛擬機，不將過往 0.2.3 的原生測試當作此版本已通過 Windows 11 桌面／WASAPI／長錄影驗收。
