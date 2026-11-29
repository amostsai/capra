# 0.2.2 Windows 停止錄影修正

使用者在 Windows 11 按停止後，顯示「正在停止並儲存」但計時持續且無法結束。

## 原因與修改

- Windows 音訊的 audiomixer 使用 `force-live=true`；即使所有輸入送出 EOS，仍繼續產生資料，導致 MKV 收尾無法完成。保留原有持續供應靜音的 live 來源作為時鐘，移除各種錄音模式的 force-live。
- 逐一非同步通知各來源 EOS，避免同步往整個多分支管線送出事件時，卡在尚未收到 EOS 的另一個混合器／mux 輸入；從送事件前開始計算收尾期限，仍只有真正收到管線 EOS 才視為成功。
- 停止／儲存／轉換時凍結錄影時長，畫面不再繼續累加。背景工作完成前仍禁止新錄影及提早關閉。
- 實際雙混合器測試另發現 streamable MKV 檔頭可能早於音軌名稱初始化。於 caps 傳遞前先排入音軌名稱，避免預設混音判斷漏掉來源。原始標籤仍隨音訊事件保留。
- 延用 0.2.1 的 MP4 預設 Playback Mix 與原始分軌，轉檔失敗保留 MKV。

## 驗證範圍

舊 force-live 管線的回歸測試已重現「所有輸入結束，混合器仍不送出 EOS」失敗；移除後通過。雙混合器／五個 live 來源的正式停止函式測試，檢查 EOS、MKV 兩個來源頻率與名稱、MP4 預設混音及分軌、成功後依設定刪除 MKV。

本機是 Ubuntu，不能代替 Windows 11 的 D3D11／WASAPI／實際裝置驗證。`tests/windows_recording_stop.rs` 提供需明確啟用的 Windows 桌面測試，實際擷取桌面與兩個音訊來源後停止及轉檔，並檢查停止耗時。不得把交叉編譯或 Wine 合成來源測試視為 Windows 11 實機通過。

Ubuntu 核心 54、平台 2、混音整合 2、音軌名稱整合 1 項測試通過，fmt／Clippy（warnings 視為錯誤）通過；雙混合器停止及轉檔測試另連續通過五次。Windows PE 的平台 2、音軌名稱 1、預設混音 2 項整合測試與 Windows 媒體套件檢查已在 Wine 通過。

Windows 冷啟動會先掃描 GStreamer 插件；強制中斷測試原本固定等四秒，可能在影片開始前就終止，導致誤判。測試改為等待實際寫入足夠資料再中斷，並保留啟動錯誤供診斷；不變更正式錄影的啟動等待時間。

最終 Windows PE 測試在 Wine 通過：核心 54、平台 2、音軌名稱 1、預設混音 2 項；包含等待實際錄影資料後強制中斷及 MKV 救援。硬體桌面測試維持明確略過，未宣稱 Windows 11 實機通過。

交付：`dist/windows-0.2.2/capra-windows-x64.zip`，包含 BUILD-INFO、SOURCE-PROVENANCE、PACKAGE-CHECKS、STOP-CHECKS、原則回歸及最終 Windows PE 測試紀錄、每檔 SHA256SUMS。請完整解壓縮至新資料夾並結束舊版，再執行 capra.cmd。
