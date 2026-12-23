# 技術文件

[English](architecture.en.md) ｜ [使用說明](../README.md)

## 技術組成

| 用途 | 套件 |
|---|---|
| 介面 | `eframe`／`egui` 0.38（Windows 上使用 DX12） |
| 窗格與頁籤 | `egui_dock` 0.23 |
| 虛擬化清單 | `egui_extras::TableBuilder` |
| 目錄監看 | `notify` |
| 語法上色、配色 | [`egui-kit`](https://github.com/codemee/egui-kit)（與 FEditor 共用） |
| 設定保存 | `serde` + `ron` |
| Windows 整合 | `windows` crate |

## 模組

```
src/
├─ main.rs          啟動
├─ app.rs           版面、快捷鍵、動作與背景事件
├─ chrome.rs        兼任標題列的主工具列
├─ settings.rs      「⋯」設定面板：語言、外觀、配色
├─ i18n.rs          介面語言與英文對照表
├─ feditor/         與 FEditor 有關的部分：讀它的設定、資料夾優先順序
├─ tab.rs           單一頁籤：路徑、歷史、排序、篩選、選取
├─ layout.rs        窗格放大與還原
├─ fs.rs            背景列目錄、監看、自然排序
├─ sidebar.rs       快速存取、最愛與資料夾樹
├─ preview.rs       預覽窗格
├─ thumbs.rs        縮圖工作執行緒與快取
├─ dnd.rs           拖放規則與放置區域（與平台無關）
├─ config.rs        設定讀寫
├─ theme.rs         配色套用到介面、工具列圖示
├─ views/           詳細清單、圖示檢視、路徑列、框選
└─ platform/
   ├─ windows/      右鍵功能表、檔案操作、剪貼簿、拖放、圖示與縮圖、
   │                快速存取、自繪標題列的視窗行為
   └─ other.rs      其他平台的暫時實作
assets/             應用程式圖示與產生腳本（`uv run assets/make_icon.py`）
build.rs            把圖示內嵌進 exe
```

上層只使用 `platform` 匯出的介面，不自行判斷平台。

## 與 FEditor 共用的模組

```
            ┌─ egui-kit-syntax   斷詞、內建語言、自訂語言檔
  egui-kit ─┼─ egui-kit-scheme   配色格式、內建配色
            └─ egui-kit-tr       翻譯掛鉤
                 ▲          ▲
                mfm      FEditor
```

- 以 git tag 引用，版本寫在 `Cargo.toml`。
- 翻譯表在 mfm，啟動時用 `egui_kit_tr::set_translator` 接上。
- 語言檔與配色檔的資料夾由 mfm 決定：自己的在前，FEditor 的在後。
- 本機同時修改兩邊時的做法，見 `egui-kit` 的 README。

## 資料流

```
 介面繪製 ──Action──▶ App ──▶ platform（背景執行緒／系統）
    ▲                                  │
    └────── Event、channel ◀───────────┘
```

繪製途中不直接改版面或執行耗時工作：畫面操作先收集成 `Action`，繪製後才處理。

## 執行緒

| 工作 | 執行位置 | 原因 |
|---|---|---|
| 列目錄、查磁碟與顯示名稱 | 各自的背景執行緒 | 沒有回應的網路磁碟不能卡住介面 |
| 右鍵功能表 | 專屬 STA 執行緒與隱藏視窗 | 功能表是 modal 迴圈，第三方擴充也可能卡住 |
| 複製、移動、刪除、重新命名 | 各自的執行緒跑 `IFileOperation` | 使用系統進度框、衝突處理與資源回收筒 |
| 拖出檔案 | 主執行緒的訊息迴圈 | `SHDoDragDrop` 必須在視窗執行緒，且不能在 egui 繪製途中 |
| 縮圖 | 3 條工作執行緒，後要求先處理 | 捲動時看得到的項目先出現 |

## Windows 整合要點

- **右鍵功能表**：轉送 `IContextMenu2/3` 訊息讓子功能表正常運作；「重新命名」攔下來改在清單內編輯。
- **剪貼簿**：`CF_HDROP` 加 `Preferred DropEffect`，與檔案總管互通。
- **鍵盤**：剪貼簿只有檔案時 egui 收不到 `Ctrl+V` 事件，改由視窗 subclass 攔截。
- **拖放**：停用 winit 內建拖放，自行實作 `IDropTarget`。介面每一幀公布「哪塊區域代表哪個資料夾」，系統通知時據此查詢。
- **雲端檔案**：帶有「存取時下載」屬性的檔案不讀取內容。

## 設定檔

位置：`%APPDATA%\mfm\config\layout.ron`。每 5 秒與結束時保存，先寫暫存檔再改名。

使用 RON 而非 JSON，因為版面資料含有無限大的座標值，JSON 無法往返。

## 開發

```powershell
cargo test
cargo clippy --all-targets
cargo run
```

部分測試會實際呼叫 Windows Shell（在暫存資料夾中複製、移動檔案，建立功能表與縮圖）。

## 語法與配色檔

- 位置：`%APPDATA%\mfm\config\syntax\`、`themes\`。
- 讀取順序：mfm 的資料夾優先，其次是 FEditor 的 `%APPDATA%\feditor\`。
