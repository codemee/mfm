# mfm：多窗格檔案管理器

[English](README.en.md) ｜ [技術文件](docs/architecture.md)

可以取代檔案總管、Finder 與 Linux「檔案」的桌面程式：窗格任意切割、每個窗格多個頁籤、拖曳就能重新排版，檔案操作與系統互通。

![mfm 主畫面](docs/images/main.png)

> 支援 **Windows**、**macOS**（Apple 晶片）與 **Linux**（Wayland、X11）。除了標明 Linux 的畫面，其餘取自 Windows 版。
>
> 內文以 `Ctrl` 表示的操作，在 macOS 改按 `⌘`；按鍵不同的另外列出。Linux 的按鍵和 Windows 相同。

## 安裝

### 下載執行檔

到 [Releases](https://github.com/codemee/mfm/releases) 下載最新版：

| 系統 | 檔案 |
|---|---|
| Windows（x64） | `mfm-版本-windows-x64.zip` |
| macOS（Apple 晶片） | `mfm-版本-macos-arm64.zip` |
| Linux（x64） | `mfm-版本-linux-x64.tar.gz` |
| Linux（ARM64） | `mfm-版本-linux-arm64.tar.gz` |

Windows 與 macOS 的執行檔**沒有**開發者簽章，系統無法確認發行者，第一次開啟時會被擋下。確定檔案是從上面的頁面下載的，再依下列步驟放行。

**Windows**

1. 解壓縮，執行裡面的 `mfm.exe`。
2. 出現「Windows 已保護您的電腦」時，按「其他資訊」，再按「仍要執行」。

開啟了「智慧型應用程式控制」的 Windows 11，或由公司管理的電腦，可能沒有「仍要執行」可選，這時請[自行編譯](#自行編譯)。

**macOS**

1. 解壓縮，把 `mfm.app` 拖到「應用程式」資料夾。
2. 打開 `mfm.app`，看到 Apple 無法驗證的警告時按「完成」，不要丟到垃圾桶。
3. 到「系統設定 → 隱私權與安全性」，往下捲動，按「強制打開」，再按「打開」。

每次更新版本都可能要重做一次。

**Linux**

需要 Ubuntu 24.04 或 glibc 2.39 以上的版本。解壓縮後執行裡面的 `mfm`：

```bash
tar -xzf mfm-版本-linux-arm64.tar.gz
./mfm-版本-linux-arm64/mfm
```

要讓應用程式選單與 Dock 顯示 mfm 的圖示：

1. 把 `mfm` 放到固定的位置，例如 `~/.local/bin`。
2. 開啟 mfm，按右上角的 `⋯`，勾選「加入應用程式選單」。
3. 重新開啟 mfm，Dock 就會換成 mfm 的圖示。

![加入應用程式選單](docs/images/app-menu.png)

- 之後搬動 `mfm`，下次啟動會自動更新。
- 取消勾選就會移除。

要核對下載的檔案，把下列指令的結果與同一頁的 `SHA256SUMS.txt` 比對：

```powershell
Get-FileHash .\mfm-版本-windows-x64.zip
```

```bash
shasum -a 256 mfm-版本-macos-arm64.zip    # macOS
sha256sum mfm-版本-linux-arm64.tar.gz       # Linux
```

### 自行編譯

#### Windows

1. 安裝 Rust（最新穩定版）與 Visual Studio Build Tools（C++ 工具）：
   ```powershell
   scoop install rustup
   ```
2. 下載並建置：
   ```powershell
   git clone https://github.com/codemee/mfm.git
   cd mfm
   cargo build --release
   ```
3. 執行 `target\release\mfm.exe`。後面加上資料夾路徑，會另開一個頁籤顯示它：
   ```powershell
   .\target\release\mfm.exe D:\照片
   ```

#### macOS

1. 安裝 Xcode 命令列工具與 Rust：
   ```bash
   xcode-select --install
   brew install rust
   ```
2. 下載並建置：
   ```bash
   git clone https://github.com/codemee/mfm.git
   cd mfm
   cargo build --release
   ```
3. 執行。後面可以加上資料夾路徑：
   ```bash
   ./target/release/mfm ~/Pictures
   ```

第一次瀏覽「桌面」「文件」「下載項目」等資料夾時，macOS 會詢問是否允許存取。

#### Linux

1. 安裝 Rust 與 C 編譯環境（以 Ubuntu 為例）：
   ```bash
   sudo apt install build-essential
   brew install rust
   ```
2. 下載並建置：
   ```bash
   git clone https://github.com/codemee/mfm.git
   cd mfm
   cargo build --release
   ```
3. 執行。後面可以加上資料夾路徑：
   ```bash
   ./target/release/mfm ~/圖片
   ```

有些功能會用到系統上的其他程式，沒有安裝時只少那一項：

| 程式 | 用途 |
|---|---|
| LibreOffice | 預覽 Word、Excel、PowerPoint 文件 |
| `zip` | 右鍵功能表的「壓縮」 |
| 系統的縮圖程式（桌面環境通常已內附） | PDF、影片等的縮圖與預覽 |

## 工具列

視窗標題列同時是工具列。拖曳空白處移動視窗，雙擊放大或還原；macOS 保留左邊的紅黃綠按鈕，雙擊的動作依「系統設定 → 桌面與 Dock」的選擇。

Linux 的視窗與其他 GNOME 程式一致：圓角、陰影、系統主題的視窗按鈕，按鈕的位置與順序依 GNOME 的設定。

![Linux 的視窗](docs/images/linux.png)

| 按鈕 | 功能 | Windows | macOS |
|:-:|---|---|---|
| ![資料夾樹](docs/images/icon-tree.png) | 顯示、隱藏側邊欄 | `Ctrl+B` | `⌘B` |
| ![預覽](docs/images/icon-preview.png) | 顯示、隱藏預覽窗格 | `Alt+P` | `⇧⌘P` |
| ![更多](docs/images/icon-more.png) | 介面語言、外觀與配色 | | |

## 窗格與頁籤

| 想做的事 | 操作 |
|---|---|
| 新增頁籤 | 頁籤列的 ![新增](docs/images/icon-add.png)，或 `Ctrl+T` |
| 關閉頁籤 | 頁籤上的 ×，或 `Ctrl+W` |
| 分割窗格 | 把頁籤拖到窗格的上、下、左、右，放開前會標示新窗格的位置 |
| 併入其他窗格 | 把頁籤拖到另一個窗格的頁籤列或中央 |
| 調整窗格大小 | 拖曳窗格間的分隔線 |
| 放大單一窗格／還原 | 雙擊頁籤 |

- 在頁籤上按右鍵：標色、加到最愛、複製頁籤、向右／向下分割、放大／還原、關閉。
- 作用中的窗格有外框，快捷鍵作用在這個窗格。
- 版面、頁籤和視窗大小會自動保存，下次開啟時還原。

### 用顏色把頁籤分組

替不同窗格裡的頁籤標上同一個顏色，就能一次只看這一組。

| 想做的事 | 操作 |
|---|---|
| 標色 | 在頁籤上按右鍵，點選顏色（共 7 色） |
| 取消標色 | 在頁籤上按右鍵，按顏色旁的 × |
| 只顯示某個顏色 | 點工具列上該顏色的圓點，或用頁籤的右鍵選單 |
| 只顯示沒有標色的頁籤 | 點工具列上的空心圓點 |
| 恢復顯示所有頁籤 | 再點一次圓點，或按圓點旁的 × |

- 頁籤名稱前面的圓點就是標色；工具列只列出使用中的顏色。
- 篩選時，沒有符合頁籤的窗格會暫時收起，恢復後版面不變。
- 篩選時新增的頁籤會自動標上同一個顏色；頁籤不能拖曳搬移。
- 標色會保存；重新開啟 mfm 時一律先顯示所有頁籤。

## 瀏覽資料夾

| 按鈕 | 功能 | Windows | macOS |
|:-:|---|---|---|
| ![上一頁](docs/images/icon-back.png) | 上一頁 | `Alt+←`、`Backspace` | `⌘[` |
| ![下一頁](docs/images/icon-forward.png) | 下一頁 | `Alt+→` | `⌘]` |
| ![上一層](docs/images/icon-up.png) | 上一層 | `Alt+↑` | `⌘↑` |
| ![重新整理](docs/images/icon-refresh.png) | 重新整理 | `F5` | `⌘R` |

- 點路徑列的任一層可直接跳過去；點路徑列空白處（或 `Ctrl+L`）可以輸入路徑。
- 雙擊開啟；`Ctrl`＋雙擊或中鍵點資料夾，會開在新頁籤。
- 資料夾內容有變動時會自動更新。

## 選取

| 想做的事 | 操作 |
|---|---|
| 框選多個項目 | 從空白處拖曳 |
| 保留原有選取再框選 | 按住 `Ctrl` 或 `Shift` 拖曳 |
| 全選／取消選取 | `Ctrl+A`／`Esc` |

## 檢視與排序

按 ![檢視](docs/images/icon-view.png) 選擇檢視方式與排序。詳細清單也可以直接點欄位標題排序。每個頁籤各自記住。

詳細清單的欄位寬度可以拖曳分隔線調整；雙擊分隔線，寬度會配合左邊那一欄的內容。

| 檢視 | Windows | macOS |
|---|---|---|
| 詳細清單 | `Ctrl+1` | `⌘1` |
| 中圖示 | `Ctrl+2` | `⌘2` |
| 大圖示 | `Ctrl+3` | `⌘3` |

同一個選單裡的「所有快捷鍵」列出全部按鍵。

## 即時篩選

![即時篩選](docs/images/filter.png)

- 按 ![篩選](docs/images/icon-search.png) 或 `Ctrl+F`，邊打字邊篩選目前資料夾（要包含子資料夾，見[搜尋子資料夾](#搜尋子資料夾)）。
- 用空白分隔多個詞時，每個詞都要符合；不分大小寫。
- `Enter` 選取第一個符合的項目，`Esc` 取消篩選。
- 被篩掉的項目會取消選取，刪除時不會波及看不到的檔案。

## 搜尋子資料夾

![搜尋子資料夾](docs/images/search.png)

按 `Ctrl+Shift+F`（macOS 為 `⇧⌘F`），或按篩選框旁的 ![包含子資料夾](docs/images/icon-subfolders.png)，輸入檔名就會連子資料夾一起找。

| 想做的事 | 操作 |
|---|---|
| 到檔案所在的資料夾 | 點「位置」欄，或選取後按 `Ctrl+Enter` |
| 回到搜尋結果 | 上一頁 |
| 改回只篩選目前資料夾 | 再按一次 ![包含子資料夾](docs/images/icon-subfolders.png)，或按 `Ctrl+F` |
| 結束搜尋 | `Esc` |

- 只比對檔案和資料夾的名稱，不找檔案內容。多個詞與大小寫的規則和即時篩選相同。
- 結果可以直接開啟、預覽、改名、複製、刪除或拖曳到別處。
- 不找隱藏的項目；按 `Ctrl+H` 顯示隱藏項目後才會一起找。
- 最多列出 10,000 個，超過時狀態列會說明，請多打幾個字縮小範圍。
- 其他程式新增或刪除檔案時，結果不會自動更新，請按 `F5` 重新搜尋。
- 不會進入捷徑或符號連結指向的資料夾。

## 側邊欄

| 區塊 | 內容 |
|---|---|
| 快速存取 | 檔案總管的「快速存取」、Finder 側邊欄的資料夾，或 Linux 的常用資料夾與「檔案」的書籤 |
| 最愛 | 自己挑的資料夾 |
| 本機 | 磁碟與資料夾樹 |

| 想做的事 | 操作 |
|---|---|
| 切換目前窗格的資料夾 | 點一下 |
| 開在新頁籤 | `Ctrl`＋點、中鍵，或右鍵選單 |
| 展開資料夾樹 | 點箭頭或雙擊 |
| 收合、展開「快速存取」或「最愛」 | 點區塊標題 |
| 加到最愛 | 把資料夾拖到「最愛」區，或按 `Ctrl+D`、用右鍵選單 |
| 排序、移除最愛 | 在最愛項目上按右鍵 |

## 預覽窗格

![Markdown 預覽](docs/images/preview.png)

| 選取的項目 | 顯示內容 | 「原始碼」按鈕 |
|---|---|:-:|
| Markdown（`.md`、`.markdown`、`.mdown`、`.mkd`） | 排版後的文件，含表格、程式碼上色、圖片、數學式、Mermaid 與 DOT 圖 | 有 |
| SVG（`.svg`） | 圖形 | 有 |
| 只由數學式組成的 `.tex` | 排版後的公式 | 有 |
| 圖表檔（`.mmd`、`.mermaid`、`.dot`、`.gv`） | 圖表 | 有 |
| 圖片 | 大圖 | |
| 其他文字檔 | 前 64 KB 的內容（支援 UTF-8、UTF-16、Big5），程式碼有語法上色，包括 HTML 裡的 CSS 與 JavaScript | |
| 影片、PDF、Office 文件等 | 系統縮圖；Linux 的 Office 文件由 LibreOffice 產生第一頁 | |
| 資料夾、多個項目 | 檔案數量與大小合計（含子資料夾） | |

- 右上角的「原始碼」在排版結果和原始內容之間切換。
- 完整的 LaTeX 文件不會排版，會說明原因並顯示原始碼。
- Markdown 超過 2 MB、SVG 超過 5 MB 時不排版。

### 複製與另存圖表、公式

滑鼠移到圖表、公式或 SVG 上，右上角出現兩個按鈕（按右鍵也是同一份選單）：

| 按鈕 | 功能 |
|:-:|---|
| ![複製](docs/images/icon-copy.png) | 複製原始碼、圖片、SVG（圖表另可複製圖中的文字） |
| ![另存](docs/images/icon-save.png) | 另存為 SVG 或 PNG 檔 |

### 預覽裡的連結

| 連結 | 點下去 |
|---|---|
| 網頁、電子郵件 | 用系統的瀏覽器或郵件程式開啟 |
| 本機資料夾 | 目前窗格切換到該資料夾 |
| 本機檔案 | 目前窗格帶到所在資料夾並選取，**不會執行** |
| 文件內的標題 | 捲到該段落 |

### 底色

右上角的小色塊可以挑選底色，方便看透明圖片：跟隨配色、16 個顏色、棋盤格。深色底會自動改用淺色文字。

![底色色票](docs/images/preview-colors.png)

### 只能顯示圖示時

下方會說明原因：

| 說明 | 情況 |
|---|---|
| 檔案是空的 | 檔案大小為 0 |
| 尚未下載 | 檔案還在雲端硬碟；選取不會觸發下載 |
| 無法產生預覽 | 圖片、PDF 或影片（MP4、M4V、MOV）損壞，或系統不支援 |

資料夾、壓縮檔、執行檔等本來就只有圖示的項目不會有說明。

## 語言、外觀與配色

![設定面板](docs/images/settings.png)

| 設定 | 選項 |
|---|---|
| 介面語言 | 跟隨系統、中文、English |
| 外觀 | 跟隨系統、淺色、深色。跟隨系統時，系統切換深淺色會立刻跟著變 |
| 桌面整合（Linux） | 加入應用程式選單，並顯示 mfm 的圖示 |
| 淺色／深色配色 | 內建配色與自訂配色（深色預設為 EVA） |
| 沿用 FEditor 的配色 | 有安裝 [FEditor](https://github.com/codemee/feditor) 時，使用它選的配色 |

面板最下方顯示目前的 mfm 版本。

### 自訂語法與配色

不需要安裝 FEditor。檔案格式與 FEditor 相同，按面板上的「語法資料夾」「配色資料夾」開啟位置。

都放在 mfm 的設定資料夾：

| 系統 | 設定資料夾 |
|---|---|
| Windows | `%APPDATA%\mfm\config` |
| macOS | `~/Library/Application Support/mfm` |
| Linux | `~/.config/mfm` |

| 類型 | 位置 |
|---|---|
| 語法 | `syntax/*.conf` |
| 配色 | `themes/*.conf` |

語法檔範例：

```ini
name = Test
extensions = mfmtest
keywords = hello world
```

配色檔範例（沒寫到的顏色沿用預設值）：

```ini
name = 我的深色
mode = dark
editor_bg = #10243a
text = #e8f0ff
syn_keyword = #ffb454
```

- 有安裝 FEditor 時，它的自訂語言檔也會載入；同一個副檔名以 mfm 的為準。
- 格式有誤的檔案會整個略過，其他檔案照常載入。`⋯` 按鈕會出現小圓點，設定面板下方列出檔名與原因（例如第幾行寫錯）；改好後重新開啟面板就會更新。
- 修改後重新開啟 mfm 生效。

## 檔案操作

### Windows 的右鍵功能表

在檔案上按右鍵會出現**系統原本的功能表**，包含「傳送到」「開啟檔案」以及壓縮軟體等第三方項目；在空白處按右鍵則是資料夾的功能表（含「新增」）。`Shift`＋右鍵顯示更多項目。

### macOS 的右鍵功能表

Finder 的功能表無法嵌入其他程式，mfm 提供相近的項目。`Control`＋點擊等於右鍵。

| 位置 | 項目 |
|---|---|
| 檔案、資料夾 | 打開、打開檔案的應用程式、在 Finder 中顯示、快速查看、取得資訊、重新命名、拷貝、剪下、拷貝路徑、壓縮、分享、服務、移到垃圾桶 |
| 空白處 | 新增資料夾、貼上、取得資訊、拷貝路徑、在 Finder 或終端機中打開、服務 |

- 按住 `Shift` 開啟功能表，會多出「永久刪除」。
- 複製、搬移遇到同名檔案時會先詢問，不會直接覆蓋；時間較長的操作會顯示進度，可以取消。

### Linux 的右鍵功能表

| 位置 | 項目 |
|---|---|
| 檔案、資料夾 | 打開、打開檔案的應用程式、在系統檔案管理員中顯示、內容、重新命名、複製、剪下、複製路徑、壓縮、移到垃圾桶 |
| 空白處 | 新增資料夾、貼上、內容、複製路徑、在系統檔案管理員或終端機中打開 |

- 按住 `Shift` 開啟功能表，會多出「永久刪除」。
- 複製、搬移遇到同名檔案時會先詢問，不會直接覆蓋；時間較長的操作會顯示進度，可以取消。

### 按鍵

| 功能 | Windows | macOS |
|---|---|---|
| 複製／剪下／貼上（與檔案總管、Finder、Linux「檔案」互通） | `Ctrl+C`／`Ctrl+X`／`Ctrl+V` | `⌘C`／`⌘X`／`⌘V` |
| 移到資源回收筒／垃圾桶 | `Delete` | `⌘⌫` |
| 永久刪除 | `Shift+Delete` | `⌥⌘⌫` |
| 重新命名 | `F2` | `F2` |
| 新增資料夾 | `Ctrl+Shift+N` | `⇧⌘N` |
| 顯示隱藏項目 | `Ctrl+H` | `⇧⌘.` |

### 拖放

可以拖到另一個窗格、資料夾、頁籤、路徑列、側邊欄，也能和檔案總管、Finder、Linux「檔案」等程式互拖。拖曳時在頁籤上停一下，會切換到那個頁籤，可以再放到裡面的資料夾。

| 情況 | 結果 |
|---|---|
| 同一個磁碟 | 移動 |
| 不同磁碟 | 複製 |
| 按住 `Ctrl`（macOS 為 `Option`） | 複製 |
| 按住 `Shift`（macOS 為 `⌘`） | 移動 |

## 已知限制

- Windows：右鍵功能表是傳統版（相當於 Windows 11 的「顯示更多選項」），系統沒有提供嵌入精簡版的方法。
- 只支援用滑鼠左鍵拖放。
- macOS：在 mfm 剪下、到 Finder 貼上時是複製，原檔會留著；在 mfm 裡貼上才會搬移。
- macOS：右鍵功能表沒有 Finder 的標籤顏色與第三方 Finder 延伸功能。
- Linux：從 mfm 拖到「檔案」時，由「檔案」決定，通常是複製；拖進 mfm 則依上表。
- Linux：不能用滑鼠中鍵貼上文字。
- Linux：視窗貼齊半邊螢幕時仍是圓角；使用 X11 時沒有視窗陰影。
- Linux：側邊欄只列出已經掛載的磁碟；更換系統的圖示主題後，重新開啟 mfm 才會更新。
- 只能搜尋檔名，不能搜尋檔案內容。
- 不能瀏覽 FTP 或壓縮檔內容。

## 授權

[GPL-3.0-or-later](LICENSE)
