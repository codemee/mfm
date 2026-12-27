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
| macOS 整合 | `objc2` 系列（AppKit、Foundation、Quick Look） |
| Linux 整合 | `wayland-client`、`x11rb`、`zbus` |

## 模組

```
src/
├─ main.rs          啟動
├─ launch.rs        啟動參數
├─ app.rs           版面、快捷鍵、動作與背景事件
├─ chrome.rs        兼任標題列的主工具列
├─ settings.rs      「⋯」設定面板：語言、外觀、桌面整合、配色、版本
├─ i18n.rs          介面語言與英文對照表
├─ feditor/         與 FEditor 有關的部分：讀它的設定、資料夾優先順序
├─ tab.rs           單一頁籤：路徑、歷史、排序、篩選、選取
├─ layout.rs        窗格放大與還原、依標色篩選頁籤
├─ fs.rs            背景列目錄、監看、自然排序
├─ search.rs        背景搜尋子資料夾
├─ sidebar.rs       快速存取、最愛與資料夾樹
├─ preview.rs       預覽窗格
├─ tex.rs           把只有數學式的 .tex 切成一條條公式
├─ thumbs.rs        縮圖工作執行緒與快取
├─ dnd.rs           拖放規則與放置區域（與平台無關）
├─ config.rs        設定的內容與讀寫，各視窗共用設定的同步
├─ session.rs       每個視窗的版面檔，下次開啟時還原哪些視窗
├─ theme.rs         配色套用到介面、工具列圖示
├─ views/           詳細清單、圖示檢視、路徑列、框選
└─ platform/
   ├─ windows/      右鍵功能表、檔案操作、剪貼簿、拖放、圖示與縮圖、
   │                快速存取、自繪標題列的視窗行為
   ├─ macos/        同一組介面的 macOS 實作（見下方）
   ├─ linux/        Linux 實作（見下方）
   ├─ transfer.rs、fileops.rs、compress.rs
   │                macOS 與 Linux 共用的複製、移動、刪除、改名與壓縮
   ├─ undo.rs       復原紀錄，各平台共用
   ├─ trash.rs      資源回收筒在介面裡的位置與項目
   ├─ ds_store.rs   讀取 macOS 垃圾桶記錄的原始位置
   └─ keys.rs       各平台的快捷鍵與提示文字
assets/             應用程式圖示與產生腳本（`uv run assets/make_icon.py`，
                    macOS 版為 `uv run assets/make_macos_icon.py`）、
                    macOS 打包腳本、Linux 選單項目
build.rs            Windows 內嵌圖示，macOS 內嵌 Info.plist
```

上層只使用 `platform` 匯出的介面，不自行判斷平台。

## 與 FEditor 共用的模組

```
            ┌─ egui-kit-syntax   斷詞、內建語言、自訂語言檔
            ├─ egui-kit-markdown Markdown、數學式、圖表的解析與繪製
  egui-kit ─┼─ egui-kit-scheme   配色格式、內建配色
            └─ egui-kit-tr       翻譯掛鉤
                 ▲          ▲
                mfm      FEditor
```

- 以 git tag 引用，版本寫在 `Cargo.toml`。
- 翻譯表在 mfm，啟動時用 `egui_kit_tr::set_translator` 接上。
- 語言檔與配色檔的資料夾由 mfm 決定：自己的在前，FEditor 的在後。
- 本機同時修改兩邊時的做法，見 `egui-kit` 的 README。

## Markdown 與圖表預覽

- 解析在背景執行緒，繪製用 `egui_kit_markdown::show`；`.mmd`、`.dot`、`.tex` 轉成單一區塊後走同一條路。
- 啟動時用 `egui_kit_markdown::set_host` 提供配色、按鈕圖示、字型，以及「這個檔可不可以讀」（雲端硬碟未下載的圖片不讀）。
- 網頁連結只放行 `http`、`https`、`mailto`，其他協定可能啟動任意程式。
- SVG 由 `resvg` 畫成貼圖。

## 資料流

```
 介面繪製 ──Action──▶ App ──▶ platform（背景執行緒／系統）
    ▲                                  │
    └────── Event、channel ◀───────────┘
```

繪製途中不直接改版面或執行耗時工作：畫面操作先收集成 `Action`，繪製後才處理。

## 依標色篩選頁籤

```
 完整版面 ──filtered──▶ 只含頁籤編號的版面 ──繪製──▶ write_back ──▶ 完整版面
```

- 完整版面一直是唯一的資料來源，保存、快捷鍵與新增、關閉頁籤都直接作用在它上面。
- 篩選後的版面每一幀重新產生；畫完只寫回作用中頁籤、焦點、頁籤列捲動與分隔線位置。
- 不用 `egui_dock` 的 `filter_map_tabs`：移除巢狀分割旁的窗格時，它沒有一併搬移子節點。

## 搜尋子資料夾

- 搜尋期間 `Tab::entries` 換成搜尋結果，選取、檢視、檔案操作因此不必另外處理；原本的內容留在 `Search::listing`，結束時放回。
- 由淺到深逐層尋找，不進入符號連結與目錄連接點，避免繞圈子。
- 停止打字 0.25 秒後才開始。只對名稱符合的項目讀取大小與日期。
- mfm 的檔案操作結束後以同樣的條件重找：先移除已經不存在的項目，找完才整批換掉，捲動位置不會跑掉。
- 結果可能來自不同的資料夾：同時選到資料夾和裡面的項目時只處理外層；Windows 的功能表改向桌面資料夾要求並傳入絕對 PIDL，因為一般資料夾的 `IShellFolder::GetUIObjectOf` 只接受自己裡面的項目。

## 資源回收筒

- 用一個不存在的路徑代表（`platform::trash_path`），寫法和系統相同，頁籤的歷史、保存與還原因此不必另外處理。
- `Entry::path` 是項目在回收筒裡的實際位置，預覽與縮圖照常運作；`Entry::trashed` 記著原本的位置，`modified` 換成刪除的時間。
- 還原記成「新產生的項目」，復原時就會再丟回回收筒。還原、永久刪除與清空之後，從復原紀錄去掉已經不在回收筒裡的項目。

| 系統 | 列出內容 | 原本的位置 |
|---|---|---|
| Windows | Shell 的資源回收筒資料夾 | 同名的 `$I…` 檔案 |
| macOS | `~/.Trash` 與各磁碟的 `.Trashes/使用者編號`，需要「完整磁碟取用權限」 | 垃圾桶的 `.DS_Store`（`platform/ds_store.rs`）；Finder 還沒寫入時查復原紀錄 |
| Linux | 家目錄與各掛載點的垃圾桶 | `.trashinfo`；其他磁碟上的紀錄不能指到磁碟外面 |

## 執行緒

| 工作 | 執行位置 | 原因 |
|---|---|---|
| 列目錄、查磁碟與顯示名稱 | 各自的背景執行緒 | 沒有回應的網路磁碟不能卡住介面 |
| 搜尋子資料夾 | 背景執行緒，每 0.15 秒送出找到的項目；換條件時取消舊的 | 先找到的先顯示，大型資料夾不會卡住介面 |
| 查剩餘空間、退出磁碟 | 各自的背景執行緒；退出期間側邊欄不讀取那個磁碟 | 寫完資料才會退出，可能要等很久 |
| 右鍵功能表 | 專屬 STA 執行緒與隱藏視窗 | 功能表是 modal 迴圈，第三方擴充也可能卡住 |
| 複製、移動、刪除、重新命名 | 各自的執行緒跑 `IFileOperation` | 使用系統進度框、衝突處理與資源回收筒 |
| 拖出檔案 | 主執行緒的訊息迴圈 | `SHDoDragDrop` 必須在視窗執行緒，且不能在 egui 繪製途中 |
| 縮圖 | 3 條工作執行緒，後要求先處理 | 捲動時看得到的項目先出現 |

上表的功能表、檔案操作與拖放是 Windows 的做法，macOS 如下：

| 工作 | 執行位置 | 原因 |
|---|---|---|
| 功能表、對話框、開始拖曳 | 主執行緒，用 `main_loop::on_main` 排到事件處理之外 | AppKit 只能在主執行緒使用，而 winit 的事件處理不能重入 |
| 複製、移動、刪除、壓縮 | 各自的執行緒；要詢問時用 `ask_main` 等待主執行緒的回答 | 大量檔案不能卡住介面 |

## Windows 整合要點

- **右鍵功能表**：轉送 `IContextMenu2/3` 訊息讓子功能表正常運作；「重新命名」攔下來改在清單內編輯，刪除、貼上與新增資料夾攔下來由 mfm 執行，才能復原。
- **復原**：系統沒有公開檔案總管的復原功能，改用 `IFileOperationProgressSink` 記下每個項目的新位置，再倒著搬回去。資源回收筒裡的項目直接用 `MoveFileExW` 改名放回原處。
- **剪貼簿**：`CF_HDROP` 加 `Preferred DropEffect`，與檔案總管互通。
- **鍵盤**：剪貼簿只有檔案時 egui 收不到 `Ctrl+V` 事件，改由視窗 subclass 攔截。
- **拖放**：停用 winit 內建拖放，自行實作 `IDropTarget`。介面每一幀公布「哪塊區域代表哪個資料夾」，系統通知時據此查詢。
- **雲端檔案**：帶有「存取時下載」屬性的檔案不讀取內容。
- **縮圖**：系統預設在沒有縮圖時默默改給圖示；預覽窗格要說明原因，先用 `SIIGBF_THUMBNAILONLY` 只要縮圖，失敗再取圖示。
- **預設的資料夾程式**（`folder_handler.rs`）：只寫 `HKEY_CURRENT_USER\Software\Classes`，刪掉就回到檔案總管。

  | 機碼 | 作用 |
  |---|---|
  | `Directory\shell\open`、`Drive\shell\open` | 資料夾與磁碟；同時設為預設動作，不論程式是否指名 `open` 都會用到 |
  | `CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow` | `Win+E`，以 `--show` 啟動 mfm；工作列的檔案總管圖示不受影響 |

  - 是否已設定以機碼裡的 `MfmManaged` 標記為準。沒有標記的同名機碼是別的程式建立的，不更動。
  - 原本的預設動作記在 `MfmPrevious`，還原時放回去。
  - 啟動時只在登記的執行檔已經不存在時才更新位置，執行另一份 mfm 不會改掉設定。
- **`Win+E`**（`win_e.rs`）：較新的 Windows 11（在組建 26300 確認）按下 `Win+E` 時直接開檔案總管，不執行上面的機碼。mfm 開著而且設定開啟時，用低階鍵盤掛鉤攔下這組按鍵。掛鉤在專用的執行緒，介面忙碌時才不會拖慢全系統的鍵盤；攔下後送出一個登記成快速鍵的無作用按鍵：收到快速鍵的程式才能把視窗帶到最前面，放開 Win 時也不會打開開始功能表。winit 登記的鍵盤原始輸入會讓 mfm 在最前面時掛鉤失效，所以取消登記。
- **退出 USB 磁碟**（`eject.rs`）：由磁碟代號找到實體磁碟，再對它所屬的 USB 裝置呼叫 `CM_Request_Device_EjectW`，和工作列的「安全地移除硬體」相同。記憶卡（內建插槽或多槽讀卡機）只退出媒體，讀卡機留著：鎖定、卸載後送出 `IOCTL_STORAGE_EJECT_MEDIA`。
- **磁碟要退出時放開它**（`removal.rs`）：監看資料夾會一直開著它，磁碟因此無法退出。監看 USB 磁碟時用 `RegisterDeviceNotification` 登記，系統詢問能不能退出時停止監看，從其他視窗、檔案總管或工作列退出時也有效。沒有退成時，2 秒內沒有再試才恢復監看。
- **交給已開啟的視窗**（`handoff.rs`）：帶資料夾或 `--show` 啟動時，依視窗屬性由上到下找 mfm 的主視窗，用 `WM_COPYDATA` 送出路徑後結束。啟動期間握著一個 mutex，同時開好幾個資料夾時才不會各開一個視窗。還原視窗用的 `--window` 不轉交。

## macOS 整合要點

| 檔案（`platform/macos/`） | 內容 |
|---|---|
| `main_loop.rs` | 把工作排到主執行緒 |
| `copy.rs`、`fileops.rs` | 複製單一檔案，以及垃圾桶與新增資料夾；核心在 `platform/transfer.rs` 與 `platform/fileops.rs`，和 Linux 共用 |
| `archive.rs` | 壓縮用的 `ditto`、`tar` 指令；流程在 `platform/compress.rs`，和 Linux 共用 |
| `dialogs.rs` | 詢問、錯誤與進度視窗 |
| `clipboard.rs`、`dragdrop.rs` | 剪貼簿與拖放 |
| `context_menu.rs`、`responder.rs` | 右鍵功能表，以及服務、快速查看需要的回應鏈物件 |
| `hook.rs` | 主視窗的事件掛鉤 |
| `folder_handler.rs`、`open_event.rs` | 「在 Finder 中顯示」改用 mfm，以及接收系統傳來的資料夾與檔案 |
| `title_bar.rs` | 工具列兼任標題列 |
| `eject.rs` | 剩餘空間與退出磁碟 |
| `icons.rs`、`thumbnail.rs`、`places.rs`、`text.rs` | 圖示、縮圖、磁碟與側邊欄、舊編碼文字 |

- **檔案操作**：用 `copyfile` 複製（APFS 上直接 clone）。先寫到 `.mfm-*.partial` 暫存檔，完成後用 `renamex_np` 的 `RENAME_EXCL` 改名，目標已存在就失敗，不會覆蓋。
- **剪貼簿**：file URL，與 Finder 互通。「剪下」是 mfm 自己的標記，其他程式看不到，貼上時視為複製。
- **鍵盤**：剪貼簿只有檔案時 egui 不一定收到 `⌘V`，由 `NSEvent` 的 local monitor 攔截；`Control`＋點擊也在這裡換成右鍵。
- **服務**：`NSWindow` 不會把服務的查詢傳給下一個回應者，所以 `Responder` 插在 winit 的視圖和視窗之間。
- **取得資訊**：呼叫 Finder 提供的 `Finder/Show Info` 服務，不需要自動化權限。
- **「在 Finder 中顯示」**（`folder_handler.rs`）：把全域偏好設定的 `NSFileViewer` 設成 mfm 的識別碼；原本的值存在 mfm 自己的偏好設定，取消時還原。執行中的程式第一次顯示檔案後就一直沿用當時的選擇，所以取消之後仍會收到檔案，由 mfm 轉給 Finder；為此才啟動的 mfm 不開視窗，轉完就結束。系統不接受更換 `public.folder` 的預設程式（`LSSetDefaultRoleHandlerForContentType` 回報 -50）。mfm 自己的「在 Finder 中顯示」使用 `Finder/Reveal` 服務，才不會回到 mfm。
- **接收資料夾與檔案**（`open_event.rs`）：系統傳來「打開文件」的 Apple 事件，winit 不處理，所以在 `NSApplicationWillFinishLaunchingNotification` 時換上自己的處理方式。`Info.plist` 的 `CFBundleDocumentTypes` 讓資料夾可以拖到 Dock 上的 mfm。Finder 的資料夾右鍵功能表沒有「打開檔案的應用程式」，改用 `NSServices` 在「服務」提供「在 mfm 中打開」。有好幾個 mfm 視窗時，由系統決定交給哪一個。
- **拖放**：蓋一層透明視圖接收拖放，`hitTest:` 回傳 nil 讓滑鼠事件穿過去。拖曳會吃掉放開滑鼠的事件，結束後要補送給 egui。mfm 作為來源時不刪除檔案，搬移由放下的一方完成。
- **標題列**：做法與 [FEditor](https://github.com/codemee/feditor/blob/main/docs/macos-titlebar.md) 相同。系統標題列設成透明，掛一條空的 `NSToolbar`（`unifiedCompact`），紅黃綠按鈕由系統置中在離上緣 20 點處，工具列的上下內縮據此計算，左邊留 78 點。全螢幕時收回留白並拿掉 `NSToolbar`，否則它會滑出來蓋住工具列。雙擊讀取 `AppleActionOnDoubleClick`；「填滿」沒有公開的 API，當成縮放。
- **縮圖**：`QLThumbnailGenerator` 只要求內容縮圖，失敗時改用檔案圖示，並把錯誤代碼寫到 stderr。
- **剩餘空間與退出磁碟**：剩餘空間和 Finder 相同，包含系統可以自動清掉的部分。退出用 `NSFileManager` 的 `unmountVolumeAtURL`，連同其他分割區。
- **同一磁碟**：比較裝置編號；查不到時當成不同磁碟，也就是複製。
- **系統資料夾名稱**：執行檔內嵌的 `Info.plist` 設定 `CFBundleAllowMixedLocalizations`，「下載項目」等名稱才會依系統語言顯示。

## Linux 整合要點

有些功能由外部程式提供，沒有安裝時只少那一項。

| 檔案（`platform/linux/`） | 內容 |
|---|---|
| `copy.rs` | 複製單一檔案，以及不覆蓋的改名 |
| `trash.rs` | 移到垃圾桶、列出內容 |
| `thumbnail.rs` | 縮圖與預覽圖 |
| `dialogs.rs` | 詢問、錯誤與進度，畫在 mfm 的介面裡 |
| `clipboard.rs` | 剪貼簿的格式與目前內容 |
| `dragdrop.rs` | 兩種視窗系統共用的拖放 |
| `wayland.rs` | Wayland 的剪貼簿與拖放 |
| `x11.rs`、`xdnd.rs` | X11 的剪貼簿、拖放 |
| `plugin.rs` | egui 外掛：文字的複製貼上，以及拖放需要的輸入調整 |
| `text.rs` | Big5 等舊式編碼的文字檔 |
| `context_menu.rs` | 右鍵功能表，畫在 mfm 的介面裡 |
| `launch.rs` | 開啟檔案、找出適合的應用程式、呼叫系統的檔案管理員與終端機 |
| `archive.rs` | 壓縮用的 `zip` 指令；流程在 `platform/compress.rs`，和 macOS 共用 |
| `icons.rs` | 桌面圖示主題、視窗按鈕的圖示與位置 |
| `shadow.rs` | 視窗陰影 |
| `appearance.rs` | 系統的淺色或深色 |
| `desktop_entry.rs` | 應用程式選單的項目與圖示、預設的資料夾程式 |
| `handoff.rs` | 把資料夾交給已開啟的視窗 |
| `places.rs` | 磁碟與常用資料夾 |
| `eject.rs` | 退出 USB 磁碟 |
| `xdg.rs` | freedesktop.org 的檔案類型、資料夾位置與網址編碼 |

- **檔案操作**：流程和 macOS 相同，改名用 `renameat2` 的 `RENAME_NOREPLACE`。btrfs、XFS 上直接共用區塊，稀疏檔案複製後仍是稀疏的。權限、時間與延伸屬性盡量保留，目標磁碟存不下時略過。
- **垃圾桶**：依照 freedesktop.org 的 Trash 規格，和 GNOME、KDE 的檔案管理員共用。不跨磁碟搬動內容；磁碟上不能建立垃圾桶時，確認後才永久刪除。
- **剪貼簿**：和「檔案」、Dolphin 互通，複製與剪下都分得出來。

  | 格式 | 用途 |
  |---|---|
  | `x-special/gnome-copied-files` | GNOME 系列，含複製或剪下 |
  | `text/uri-list` | 各程式通用的檔案清單 |
  | `application/x-kde-cutselection` | KDE 標示剪下 |
  | `text/plain` 等 | 貼到文字編輯器時是路徑 |

  - Wayland 只讓取得焦點的連線使用剪貼簿，所以共用 winit 的連線，事件排在自己的佇列。連線關閉前要先呼叫 `platform::shutdown` 停下背景執行緒。
  - X11 另開一條連線，用 XFixes 得知內容改變。
  - 內容一改變就在背景讀好；貼上時最多等 2 秒。
- **文字剪貼簿**：沒有啟用 eframe 的 `clipboard` 功能，改由 `plugin.rs` 接手。它會另建一個 Wayland 資料裝置，GNOME 每次只把拖放事件交給同一連線的其中一個，拖曳就會時好時壞。因此沒有滑鼠中鍵貼上。
- **拖放**：mfm 作為來源時不刪除檔案，搬移由放下的一方完成。

  | | Wayland | X11 |
  |---|---|---|
  | 拖出去 | `wl_data_device.start_drag`，之後的滑鼠事件由系統接手，要補送放開按鍵給 egui | 滑鼠由 winit 占用，定時查詢位置，依 XDND 通知滑鼠下的視窗 |
  | 拖進來 | 自己接收；檔案清單在背景讀取，讀完前先接受 | winit 接收檔案，mfm 查詢滑鼠位置後處理 |
  | 移動或複製 | 由系統依按鍵決定，mfm 提供預設的動作 | mfm 依按鍵決定 |

  X11 不能用 `XdndProxy` 把訊息改送到自己的視窗：GTK 4 從第二個訊息起就忽略它。
- **舊式編碼**：Linux 沒有系統字碼頁，依介面語言選擇，繁體中文先試 Big5、再試 GB18030，規則和 macOS 相同。
- **右鍵功能表**：Linux 沒有各桌面共通的檔案功能表，由 egui 繪製。

  | 項目 | 做法 |
  |---|---|
  | 打開檔案的應用程式 | 讀取 `mimeapps.list`、`mimeinfo.cache` 與 `.desktop` 檔；不列出要在終端機執行的程式 |
  | 其他… | `org.freedesktop.portal.OpenURI` |
  | 在系統檔案管理員中打開／顯示、內容 | `org.freedesktop.FileManager1` |
  | 在終端機中打開 | 依序找 `xdg-terminal-exec`、Ptyxis、GNOME 終端機、Konsole 等 |
  | 壓縮 | `zip` 程式 |

- **圖示**：依圖示主題規格找檔案，先看目前的主題，再看它繼承的主題。主題名稱由 `gsettings` 取得，改變後重新開啟 mfm 才會更新。
- **系統配色**（`appearance.rs`）：winit 在 Linux 查不到淺色或深色，改向 XDG Desktop Portal 查詢並訂閱變更，沒有回應時改用 `gsettings`。
- **退出 USB 磁碟**：透過 UDisks2 的 D-Bus 介面，依序卸載所有分割區、鎖上加密的分割區，再切斷電源；多槽讀卡機只退出媒體。UDisks2 標示為系統磁碟的不能退出。
- **側邊欄**：磁碟來自 `/proc/self/mounts`，只列根目錄、`/media`、`/mnt` 等使用者的磁碟，以及在「檔案」裡連線的網路磁碟（`$XDG_RUNTIME_DIR/gvfs`）；還沒掛載的不列出。快速存取是家目錄、XDG 使用者資料夾，以及「檔案」的書籤。
- **圖表字型**：先找 DejaVu Sans Mono 與 Noto Sans CJK，沒有時用 `fc-match` 詢問系統。
- **標題列**：GNOME 在 Wayland 上不替程式畫視窗外框，GTK 程式的按鈕、圓角與陰影也是 GTK 自己畫的。mfm 照同樣的外觀自繪：

  | 部分 | 做法 |
  |---|---|
  | 圓角 | 視窗設為透明，底色畫成半徑 12 點的圓角矩形（`chrome::window_background`）；最大化與全螢幕時是方角 |
  | 陰影 | Wayland 在主視窗底下放一個子表面（`shadow.rs`）；X11 沒有陰影 |
  | 按鈕圖示 | 圖示主題的 `window-*-symbolic`，沒有時自己畫 |
  | 按鈕位置 | GNOME 的 `button-layout` 設定，啟動時讀取；其他桌面固定在右邊 |
  | 縮放 | 視窗四周 5 點寬的區域，按下去交給視窗管理員（`chrome::resize_edges`） |

  - 各區塊不能另外鋪滿底色，否則會蓋掉圓角；對話框的遮罩也因此自己畫。
  - winit 不提供「貼齊半邊螢幕」的狀態，這時仍是圓角。
- **應用程式選單**（`desktop_entry.rs`）：執行檔不能內嵌圖示，選單與 Dock 的圖示由下列檔案提供，做法與 FEditor 相同。

  | 位置（`~/.local/share` 底下） | 內容 |
  |---|---|
  | `applications/mfm.desktop` | 以 `assets/mfm.desktop` 為範本，`Exec` 換成執行檔的位置，加上 `X-Mfm-Managed=true` 標記 |
  | `icons/hicolor/256x256/apps/mfm.png` | `assets/icon.png` |

  - 是否已加入以檔案為準，不記在設定檔裡；每次啟動時更新成目前執行檔的位置。
  - 只更新或移除有標記的檔案，以及依 0.2.1 以前的說明手動安裝的檔案；使用者自己寫的同名檔案不動。
  - 另外用 `gio` 設定檔案管理員裡執行檔的圖示。
- **預設的資料夾程式**：把 `mfm.desktop` 放到 `~/.config/mimeapps.list` 裡 `inode/directory` 的第一順位。原本的程式留在後面，拿掉 mfm 就還原。
- **交給已開啟的視窗**（`handoff.rs`）：每個 mfm 在 `$XDG_RUNTIME_DIR/mfm` 有一個 socket，取得焦點時更新它的時間，新啟動的 mfm 由新到舊嘗試。啟動期間鎖住 `startup.lock`，作用和 Windows 的 mutex 相同。
  - Wayland 要有啟動程式給的憑證（`XDG_ACTIVATION_TOKEN`）才能跳到最前面，隨路徑一起送出；選單項目的 `StartupNotify=true` 讓桌面提供它。winit 在 Wayland 不支援取得焦點，自己呼叫 `xdg_activation_v1`。
- **縮圖與預覽**：

  | 類型 | 產生方式 |
  |---|---|
  | PNG、JPEG、GIF、WebP、BMP、TIFF、ICO | 用 `image` 解碼，依拍攝方向轉正 |
  | PDF、影片、HEIC、SVG 等 | 系統安裝的縮圖程式（`/usr/share/thumbnailers`） |
  | Word、Excel、PowerPoint、OpenDocument | LibreOffice 轉出第一頁 |

  LibreOffice 使用 mfm 自己的設定資料夾，不影響正在開啟的視窗；一次只轉一份，結果留在 `~/.cache/mfm/documents`（最多 200 份）。沒有安裝時不顯示預覽圖。外部程式超過 20 秒沒有完成就結束它。

## 設定檔

位置：Windows 為 `%APPDATA%\mfm\config`，macOS 為 `~/Library/Application Support/mfm`，Linux 為 `~/.config/mfm`。寫入時先寫暫存檔再改名。

每個視窗是獨立的行程，彼此只透過這個資料夾溝通：

| 檔案 | 內容 | 寫入時機 |
|---|---|---|
| `settings.ron` | 所有視窗共用：最愛、`⋯` 的設定 | 有變更時立刻寫入 |
| `windows/編號.ron` | 開著的視窗：版面、大小、側邊欄與預覽窗格 | 有變更時每 5 秒 |
| `windows/編號.closed.ron` | 關閉的視窗，修改時間就是關閉的時間 | 關閉時由上一個檔案改名 |
| `windows/編號.lock` | 視窗開著時由它的行程鎖住 | |
| `lock` | 更動以上檔案時輪流使用的鎖 | |
| `layout.ron` | 0.2.3 以前的設定，只讀不寫；還沒有上面的檔案時沿用它的內容 | |

- **同步**：每個視窗監看 `settings.ron`，另外每 5 秒讀一次，沒有通知的網路磁碟也會更新。寫入前先讀出檔案，只套用自己改過的項目，兩個視窗同時更改時都會留下來。
- **還原**：啟動時沒有其他視窗開著，就還原 `windows` 裡所有的視窗：自己開最近的一個，其餘用 `mfm --window 編號` 各開一個行程。沒有正常關閉（當機、關機）的視窗也包含在內。
- **哪些不還原**：使用者只能逐一關閉視窗，所以用時間分辨是只關一個還是全部結束。關閉超過 1 分鐘而還有其他視窗開著，就由那些視窗刪除它的檔案。
- **已有視窗時再開啟**：先接回剛關閉的視窗；沒有的話，從最近有變動的視窗複製版面。

使用 RON 而非 JSON，因為版面資料含有無限大的座標值，JSON 無法往返。

## 開發

```powershell
cargo test
cargo clippy --all-targets
cargo run
```

部分測試會實際呼叫系統功能（在暫存資料夾中複製、移動檔案，建立縮圖；Windows 另外包括功能表）。

在 macOS 上可以檢查 Windows 版的程式碼：

```bash
rustup target add x86_64-pc-windows-msvc
cargo clippy --all-targets --target x86_64-pc-windows-msvc
```

## 發行

`.github/workflows/release.yml` 建置 Windows（x64）、macOS（Apple 晶片）與 Linux（x64、ARM64）執行檔：

- 推送版本標籤：建置並發布到 GitHub release。標籤必須等於 `v` 加上 `Cargo.toml` 的版本，否則中止。
- pull request（動到建置相關檔案時）與手動執行：只建置，檔案在該次執行的 artifacts。

```bash
# 先更新 Cargo.toml 與 Cargo.lock 的版本並合併到 main
git tag v0.1.0
git push origin v0.1.0
```

macOS 版由 `assets/bundle_macos.sh` 包成 `mfm.app`，只有臨時（ad-hoc）簽章，沒有公證；Windows 版沒有簽章。Linux 版在 Ubuntu 24.04 上建置，因此需要 glibc 2.39 以上。

## 語法與配色檔

- 位置：mfm 設定資料夾裡的 `syntax`、`themes`。
- 讀取順序：mfm 的資料夾優先，其次是 FEditor 的（Windows 為 `%APPDATA%\feditor\`，macOS 為 `~/Library/Application Support/feditor/`，Linux 為 `~/.config/feditor/`）。
