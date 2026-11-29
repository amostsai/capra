# Windows 0.2.5 停止錄影死結修正

## 實際故障證據

使用者於 2026-11-29 在 0.2.4、Windows 本機 Videos 資料夾錄影。診斷記錄顯示其他五個來源的 EOS 呼叫已返回，只有 `d3d11screencapturesrc0` 顯示 begin 而無 end。30 秒後等待 EOS 逾時；接著 Null begin 永久沒有 end。尚未進入 MP4 轉換，與共享資料夾無關。這定位到 D3D11 停止／管線關閉路徑，不能僅憑記錄判斷底層是顯示驅動、鎖或哪個擷取 API 內部函式。

## 修改

- Windows 擷取來源使用固定內部名稱 `capra_desktop_capture`。停止時於來源 src pad 安裝 IDLE probe，等待目前畫面通過後，直接送 EOS 至下游 peer。避免進入捕捉來源的 `send_event`／unlock 路徑，仍等待真正的管線 EOS 才算收尾成功。
- Null 狀態轉換移至獨立清理執行緒，等待上限 5 秒。guard destructor 不會同步重試同一個關閉呼叫。
- 關閉失敗時回報失敗並保留原始 MKV；不做同步、MP4 轉換或來源刪除，也不宣稱 MKV 已完整寫入。清理仍未結束時拒絕另一筆錄影，避免累積卡住的擷取管線；可關閉程式後重新啟動。
- 停止時立即通知原生互動效果執行緒退出，避免收尾期間仍顯示按鍵提示。
- H.264／AAC 及播放混音／原始獨立音軌維持既有功能。

## 回歸測試

兩個測試先在修正前失敗：

1. 模擬來源 pad 丟棄 EOS，舊程式等待 EOS 逾時；新程式從下游送出有序 EOS，能完成收尾。
2. 使用真實 GStreamer identity 的 7 秒處理延遲，使 Null 關閉等待。舊程式阻塞約 7 秒；新程式約 5 秒回報失敗，guard 不會再次阻塞，且拒絕在尚未清理前啟動另一筆錄影。

另外使用同一來源邊界完成實際合成影片 MKV 收尾及 MP4 轉換，檢查媒體流程仍有效。

2026-11-30：Linux 核心測試 58 項通過、4 項依環境規則略過；平台 2 項、播放混音 2 項及音軌標籤 1 項通過。fmt、Clippy（warnings 視為錯誤）通過。獨立程式碼審查沒有發現阻擋問題。

Windows MSVC release 編譯成功。Wine 10 執行 Windows PE：核心 58 項、平台 2 項、播放混音 2 項及音軌標籤 1 項，共 63 項通過、1 項略過、0 項失敗。兩個新回歸測試亦在 Windows PE 通過。套件元件檢查通過：十個必要 GStreamer 外掛、FFmpeg／FFprobe、合成雙音軌 MKV／MP4 轉換與全軌解碼、440／880 Hz 音軌分離、中文與空格路徑。

第一次 Wine 外掛掃描超過 120 秒；Windows PE 測試完成後，獨立重跑相同套件檢查成功（exit 0）。首次失敗及重跑成功紀錄均隨套件保留。此現象不視為原生 D3D11 錄影成功的證據。

Windows `capra.exe` SHA-256：`a3160789a806101930fe4c9396f6c84d15676112f887a432535856408ec028b2`。

## 原生驗收限制

本次沒有取得使用者原生 D3D11 死結程序的執行緒快照，也未在同一 Windows 顯示驅動重跑。因此測試證明替代 EOS 路徑與逾時行為，不能當作已排除所有驅動問題或完成 Windows 長錄影驗收。關閉仍逾時時，背景清理執行緒會留到完成或程序退出；來源檔應等 Capra 程序結束後再嘗試轉換。

PowerShell 讀取最新 UTF-8 診斷檔：

```powershell
Get-ChildItem "$env:APPDATA\capra\diagnostics" -Filter *.log |
  Sort-Object LastWriteTime -Descending |
  Select-Object -First 1 |
  Get-Content -Encoding UTF8 -Tail 100
```
