//! 介面語言（做法沿用 FEditor）：介面字串以中文原文當 key，英文從對照表查。
//! 有參數的字串寫成 `{名稱}`，用 [`fill`] 代入。

use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LangChoice {
    /// 中文系統用中文，其餘用英文。
    #[default]
    System,
    Chinese,
    English,
}

impl LangChoice {
    /// 點一下按鈕時的下一個選項。
    pub fn next(self) -> Self {
        match self {
            Self::System => Self::Chinese,
            Self::Chinese => Self::English,
            Self::English => Self::System,
        }
    }

    /// 語言名稱用各自的語言寫，在看不懂的介面裡也找得到。
    pub fn label(self) -> &'static str {
        match self {
            Self::System => t("跟隨系統"),
            Self::Chinese => "中文",
            Self::English => "English",
        }
    }
}

static ENGLISH_MODE: AtomicBool = AtomicBool::new(false);

/// 套用使用者的選擇；之後的每次繪製都會用新的語言。
pub fn apply(choice: LangChoice) {
    let english = match choice {
        LangChoice::Chinese => false,
        LangChoice::English => true,
        LangChoice::System => {
            !sys_locale::get_locale().is_some_and(|tag| tag.to_ascii_lowercase().starts_with("zh"))
        }
    };
    ENGLISH_MODE.store(english, Ordering::Relaxed);
}

fn lookup(zh: &str) -> Option<&'static str> {
    ENGLISH.iter().find(|(k, _)| *k == zh).map(|&(_, en)| en)
}

/// 目前語言的字串；英文模式查不到就退回中文。
pub fn t(zh: &'static str) -> &'static str {
    if ENGLISH_MODE.load(Ordering::Relaxed) {
        lookup(zh).unwrap_or(zh)
    } else {
        zh
    }
}

/// 翻譯範本後，把 `{名稱}` 換成對應的值。
pub fn fill(template: &'static str, args: &[(&str, String)]) -> String {
    args.iter()
        .fold(t(template).to_owned(), |text, (name, value)| {
            text.replace(&format!("{{{name}}}"), value)
        })
}

const ENGLISH: &[(&str, &str)] = &[
    // 資源回收筒
    ("資源回收筒", "Recycle Bin"),
    ("垃圾桶", "Trash"),
    ("清空資源回收筒", "Empty Recycle Bin"),
    ("清空垃圾桶", "Empty Trash"),
    ("還原", "Restore"),
    (
        "把選取的項目放回原本的位置",
        "Put the selected items back where they came from",
    ),
    (
        "永久刪除選取的項目",
        "Permanently delete the selected items",
    ),
    ("刪除日期", "Date deleted"),
    ("依刪除日期", "By date deleted"),
    ("原始位置", "Original location"),
    (
        "不明（還原時放到桌面）",
        "Unknown (restored to the desktop)",
    ),
    ("開啟系統設定", "Open System Settings"),
    ("正在還原", "Restoring"),
    ("有些項目無法還原", "Some items could not be restored"),
    ("無法清空垃圾桶", "Cannot empty the Trash"),
    ("要清空垃圾桶嗎？", "Empty the Trash?"),
    (
        "{count} 個項目會永久刪除，無法復原。",
        "{count} items will be permanently deleted. This cannot be undone.",
    ),
    (
        "macOS 不允許 mfm 讀取垃圾桶。請到「系統設定 → 隱私權與安全性 → 完整磁碟取用權限」加入 mfm，再重新開啟 mfm。",
        "macOS does not let mfm read the Trash. Add mfm in System Settings → Privacy & Security → Full Disk Access, then open mfm again.",
    ),
    // 主視窗
    ("無法開啟：{error}", "Cannot open: {error}"),
    (
        "篩選中：{shown} / {total} 個項目",
        "Filtered: {shown} of {total} items",
    ),
    ("{shown} 個項目", "{shown} items"),
    (
        "搜尋中，已找到 {count} 個項目",
        "Searching, {count} items found so far",
    ),
    (
        "找到 {count} 個項目（含子資料夾）",
        "{count} items found (including subfolders)",
    ),
    (
        "　只列出前 {limit} 個",
        "  only the first {limit} are listed",
    ),
    (
        "　{count} 個資料夾無法讀取",
        "  {count} folders could not be read",
    ),
    ("　已選取 {count} 個", "  {count} selected"),
    (
        "　｜　窗格已放大，雙擊頁籤還原",
        "  |  Pane zoomed, double-click the tab to restore",
    ),
    ("加到最愛", "Add to favorites"),
    ("複製頁籤", "Duplicate tab"),
    ("向右分割窗格", "Split right"),
    ("向下分割窗格", "Split down"),
    ("放大／還原窗格", "Zoom / restore pane"),
    ("雙擊", "Double-click"),
    ("關閉頁籤", "Close tab"),
    ("頁籤標色", "Tab color"),
    ("無標色", "No color"),
    ("紅色", "Red"),
    ("橘色", "Orange"),
    ("黃色", "Yellow"),
    ("綠色", "Green"),
    ("藍色", "Blue"),
    ("紫色", "Purple"),
    ("灰色", "Gray"),
    ("只顯示這個顏色的頁籤", "Show only tabs of this color"),
    ("只顯示{color}頁籤", "Show only tabs colored {color}"),
    ("只顯示沒有標色的頁籤", "Show only uncolored tabs"),
    ("顯示所有頁籤", "Show all tabs"),
    ("收合", "Collapse"),
    ("展開", "Expand"),
    ("新增資料夾", "New folder"),
    ("新增頁籤", "New tab"),
    ("無法建立資料夾：{error}", "Cannot create folder: {error}"),
    // 工具列與設定
    ("顯示／隱藏資料夾樹", "Show / hide folder tree"),
    ("顯示／隱藏預覽窗格", "Show / hide preview pane"),
    (
        "設定（語言、外觀、配色）",
        "Settings (language, appearance, colors)",
    ),
    ("最小化視窗", "Minimize"),
    ("最大化視窗", "Maximize"),
    ("還原視窗", "Restore"),
    ("關閉視窗", "Close"),
    ("介面", "Interface"),
    ("介面語言", "Language"),
    (
        "介面語言：{current}（點擊切換為「{next}」）",
        "Language: {current} (click for {next})",
    ),
    ("外觀", "Appearance"),
    (
        "外觀：{current}（點擊切換為「{next}」）",
        "Appearance: {current} (click for {next})",
    ),
    ("跟隨系統", "System"),
    ("淺色", "Light"),
    ("深色", "Dark"),
    ("配色", "Colors"),
    ("淺色配色", "Light scheme"),
    ("深色配色", "Dark scheme"),
    ("預設淺色", "Default light"),
    ("沿用 FEditor 的配色", "Use FEditor's schemes"),
    ("桌面整合", "Desktop"),
    ("加入應用程式選單", "Add to the application menu"),
    (
        "在應用程式選單與 Dock 顯示 mfm 的圖示；搬動執行檔後，下次啟動會自動更新",
        "Shows mfm with its icon in the application menu and the dock. If you move the program, this is updated the next time it starts.",
    ),
    (
        "無法更新應用程式選單：{path}：{error}",
        "Cannot update the application menu: {path}: {error}",
    ),
    (
        "{path} 不是 mfm 建立的，沒有更動",
        "{path} was not created by mfm and has not been changed",
    ),
    (
        "執行檔的路徑不能用在應用程式選單：{path}",
        "The program's path cannot be used in the application menu: {path}",
    ),
    ("用 mfm 開啟資料夾", "Open folders with mfm"),
    (
        "從桌面、其他程式或 Win+E 開啟資料夾時改用 mfm；取消勾選就還原",
        "Folders opened from the desktop, other programs or Win+E open in mfm. Clear the box to undo this.",
    ),
    (
        "從其他程式開啟資料夾時改用 mfm；取消勾選就還原",
        "Folders opened from other programs open in mfm. Clear the box to undo this.",
    ),
    (
        "「在 Finder 中顯示」改用 mfm",
        "Use mfm for \"Show in Finder\"",
    ),
    (
        "其他程式的「在 Finder 中顯示」改由 mfm 顯示；直接開啟資料夾仍使用 Finder。取消勾選就還原",
        "\"Show in Finder\" in other programs shows the file in mfm. Folders opened directly still use Finder. Clear the box to undo this.",
    ),
    (
        "請先把 mfm 移到「應用程式」資料夾，再重新打開",
        "Move mfm to the Applications folder and open it again first",
    ),
    (
        "無法變更「在 Finder 中顯示」使用的程式",
        "Cannot change the program used for \"Show in Finder\"",
    ),
    (
        "資料夾已設定由其他程式開啟，請先在那個程式裡取消：{key}",
        "Another program is set to open folders. Turn that off in the program first: {key}",
    ),
    (
        "無法變更開啟資料夾的程式：{error}",
        "Cannot change the program that opens folders: {error}",
    ),
    ("配色資料夾", "Themes folder"),
    ("語法資料夾", "Syntax folder"),
    // 自訂配色檔與語法檔的錯誤
    (
        "有自訂的配色檔或語法檔無法載入",
        "Some custom scheme or syntax files could not be loaded",
    ),
    ("{message}（FEditor 的檔案）", "{message} (FEditor's file)"),
    ("無法讀取配色檔 {label}", "Cannot read scheme file {label}"),
    ("無法讀取語言檔 {label}", "Cannot read syntax file {label}"),
    (
        "配色檔 {label} 有誤，已略過：{e}",
        "Skipped scheme file {label}: {e}",
    ),
    (
        "語言檔 {label} 有誤，已略過：{e}",
        "Skipped syntax file {label}: {e}",
    ),
    ("缺少 name", "name is missing"),
    ("缺少 extensions", "extensions is missing"),
    (
        "找不到 base 指定的配色「{b}」",
        "the scheme “{b}” given in base was not found",
    ),
    (
        "第 {} 行：需要「鍵 = 值」",
        "line {}: expected “key = value”",
    ),
    (
        "第 {} 行：不認得的設定「{}」",
        "line {}: unknown setting “{}”",
    ),
    (
        "第 {} 行：「{}」不是顏色，要寫成 #RRGGBB",
        "line {}: “{}” is not a color; write it as #RRGGBB",
    ),
    (
        "第 {} 行：mode 只能是 dark 或 light",
        "line {}: mode must be dark or light",
    ),
    (
        "第 {} 行：mode 只能是 code、markup、markdown、config",
        "line {}: mode must be code, markup, markdown or config",
    ),
    (
        "第 {} 行：block_comment 要寫「開頭, 結尾」兩項",
        "line {}: block_comment needs two items, “start, end”",
    ),
    (
        "第 {} 行：interpolation 要寫「開頭, 結尾」兩項，例如 {}",
        "line {}: interpolation needs two items, “start, end”, such as {}",
    ),
    (
        "第 {} 行：indent 只能是 none、brace、python",
        "line {}: indent must be none, brace or python",
    ),
    (
        "第 {} 行：wrap 只能是 align、hang",
        "line {}: wrap must be align or hang",
    ),
    (
        "{key} 要寫 true 或 false，不是「{value}」",
        "{key} must be true or false, not “{value}”",
    ),
    (
        "有 interpolation_in 但缺少 interpolation",
        "interpolation_in is set but interpolation is missing",
    ),
    (
        "interpolation_in 只能是 backtick、double、fstring，不是「{other}」",
        "interpolation_in must be backtick, double or fstring, not “{other}”",
    ),
    // 預覽
    ("預覽", "Preview"),
    ("關閉預覽窗格", "Close preview pane"),
    ("選取項目即可預覽", "Select an item to preview"),
    ("檔案是空的", "The file is empty"),
    (
        "尚未下載，不會為了預覽而下載",
        "Not downloaded; previewing does not download it",
    ),
    ("無法產生預覽", "Cannot create a preview"),
    ("已選取 {count} 個項目", "{count} items selected"),
    ("底色", "Background"),
    ("跟隨配色", "From color scheme"),
    ("白色", "White"),
    ("灰色", "Gray"),
    ("黑色", "Black"),
    ("棋盤格（看透明圖片）", "Checkerboard (transparency)"),
    ("大小合計", "Total size"),
    ("檔案數量", "Files"),
    ("　計算中…", "  counting…"),
    ("修改日期", "Modified"),
    ("沒有可用的預覽", "No preview available"),
    ("淺灰色", "Light gray"),
    ("米色", "Cream"),
    ("淺藍色", "Light blue"),
    ("淺綠色", "Light green"),
    ("淺粉色", "Light pink"),
    ("深灰色", "Dark gray"),
    ("灰藍色", "Slate"),
    ("深藍色", "Dark blue"),
    ("深綠色", "Dark green"),
    ("深紫色", "Dark purple"),
    ("深紅色", "Dark red"),
    ("深棕色", "Dark brown"),
    ("深青色", "Dark teal"),
    ("棋盤格", "Checkerboard"),
    (
        "無法排版預覽：只支援由數學式組成的 .tex，以下顯示原始碼",
        "No formatted preview: only math-only .tex files are supported; showing the source",
    ),
    (
        "無法排版預覽：這個 SVG 畫不出來，以下顯示原始碼",
        "No formatted preview: cannot draw this SVG; showing the source",
    ),
    // Markdown 預覽
    ("複製這張圖（圖片、SVG）", "Copy this image (picture, SVG)"),
    ("原始碼", "Source"),
    ("圖的大小不正確", "The diagram has an invalid size"),
    ("圖太大", "The diagram is too large"),
    ("找不到可用的字型", "No usable font was found"),
    ("正在繪圖…", "Drawing…"),
    (
        "Mermaid 圖畫不出來：{}",
        "Cannot draw this Mermaid diagram: {}",
    ),
    ("DOT 圖畫不出來：{}", "Cannot draw this DOT graph: {}"),
    ("數學式有誤：{}", "Cannot draw this formula: {}"),
    ("複製 Mermaid 原始碼", "Copy Mermaid source"),
    ("複製 DOT 原始碼", "Copy DOT source"),
    ("複製文字", "Copy text"),
    ("複製圖片", "Copy image"),
    ("複製 SVG", "Copy SVG"),
    ("另存為 SVG…", "Save as SVG…"),
    ("另存為 SVG", "Save as SVG"),
    ("SVG 圖檔", "SVG image"),
    ("另存為 PNG…", "Save as PNG…"),
    ("另存為 PNG", "Save as PNG"),
    ("PNG 圖檔", "PNG image"),
    (
        "複製這張圖（原始碼、文字、圖片、SVG）",
        "Copy this diagram (source, text, image, SVG)",
    ),
    (
        "另存這張圖（SVG、PNG 檔）",
        "Save this diagram (SVG or PNG file)",
    ),
    ("無法儲存檔案：{}", "Cannot save the file: {}"),
    ("複製 LaTeX 原始碼", "Copy LaTeX source"),
    (
        "複製這個公式（LaTeX、圖片、SVG）",
        "Copy this formula (LaTeX, image, SVG)",
    ),
    (
        "另存這個公式（SVG、PNG 檔）",
        "Save this formula (SVG or PNG file)",
    ),
    ("[圖片] {}", "[Image] {}"),
    ("（只顯示前 64 KB）", "(first 64 KB only)"),
    // 側邊欄
    ("快速存取", "Quick access"),
    ("最愛", "Favorites"),
    ("＋ 拖曳資料夾到此加入", "+ Drop a folder here"),
    ("本機", "This PC"),
    ("系統功能表…", "System menu…"),
    ("退出", "Eject"),
    ("剩餘 {free}，共 {total}", "{free} free of {total}"),
    ("無法退出「{name}」", "Cannot eject “{name}”"),
    (
        "有程式還在使用這個磁碟。請關閉磁碟裡的檔案，再試一次。",
        "A program is still using this disk. Close any files on it and try again.",
    ),
    ("使用中的程式：{name}", "In use by: {name}"),
    (
        "Windows 不允許退出這個磁碟（{code}）。",
        "Windows does not allow this disk to be ejected ({code}).",
    ),
    (
        "找不到這個磁碟，可能已經退出。",
        "This disk was not found. It may already have been ejected.",
    ),
    ("上移", "Move up"),
    ("下移", "Move down"),
    ("從最愛移除", "Remove from favorites"),
    ("在新頁籤開啟", "Open in new tab"),
    ("點擊", "click"),
    // 清單
    ("資料夾", "Folder"),
    ("檔案", "File"),
    ("{extension} 檔案", "{extension} file"),
    ("名稱", "Name"),
    ("類型", "Type"),
    ("大小", "Size"),
    // 路徑列
    ("上一頁", "Back"),
    ("下一頁", "Forward"),
    ("檢視與排序", "View and sort"),
    ("詳細清單", "Details"),
    ("中圖示", "Medium icons"),
    ("大圖示", "Large icons"),
    ("依名稱", "By name"),
    ("依修改日期", "By date modified"),
    ("依類型", "By type"),
    ("依大小", "By size"),
    ("預覽窗格", "Preview pane"),
    ("所有快捷鍵", "All shortcuts"),
    ("新增／關閉頁籤", "New / close tab"),
    ("雙擊頁籤", "Double-click tab"),
    ("上一頁／下一頁", "Back / forward"),
    ("上一層", "Up one level"),
    ("重新整理", "Refresh"),
    ("輸入路徑", "Edit path"),
    ("篩選", "Filter"),
    ("搜尋子資料夾", "Search subfolders"),
    ("開啟所在資料夾", "Open containing folder"),
    ("詳細清單／中圖示／大圖示", "Details / medium / large"),
    ("側邊欄", "Sidebar"),
    ("顯示隱藏項目", "Show hidden items"),
    ("複製／剪下／貼上", "Copy / cut / paste"),
    ("刪除／永久刪除", "Delete / delete permanently"),
    ("重新命名", "Rename"),
    ("全選／取消選取", "Select all / none"),
    ("跳到檔案", "Jump to file"),
    ("直接打名稱開頭", "Type its first letters"),
    ("篩選…", "Filter…"),
    ("搜尋子資料夾…", "Search subfolders…"),
    ("包含子資料夾", "Include subfolders"),
    ("位置", "Location"),
    ("目前資料夾", "This folder"),
    ("取消篩選 (Esc)", "Clear filter (Esc)"),
    // macOS 的右鍵功能表
    ("打開", "Open"),
    ("打開檔案的應用程式", "Open with"),
    ("{name}（預設）", "{name} (default)"),
    ("其他…", "Other…"),
    ("在 Finder 中打開", "Open in Finder"),
    ("在 Finder 中顯示", "Show in Finder"),
    ("在終端機中打開", "Open in Terminal"),
    ("快速查看", "Quick Look"),
    ("取得資訊", "Get Info"),
    ("拷貝", "Copy"),
    ("剪下", "Cut"),
    ("貼上", "Paste"),
    ("拷貝路徑", "Copy path"),
    ("壓縮「{name}」", "Compress “{name}”"),
    ("壓縮 {count} 個項目", "Compress {count} items"),
    ("分享…", "Share…"),
    ("服務", "Services"),
    ("移到垃圾桶", "Move to Trash"),
    ("永久刪除…", "Delete permanently…"),
    ("無法用「{name}」打開", "Cannot open with “{name}”"),
    ("無法顯示資訊", "Cannot show info"),
    ("無法在 Finder 中顯示", "Cannot show in Finder"),
    ("Finder 沒有回應。", "Finder did not respond."),
    ("封存.zip", "Archive.zip"),
    ("正在壓縮", "Compressing"),
    ("無法壓縮", "Cannot compress"),
    ("無法新增資料夾", "Cannot create the folder"),
    // Linux 的右鍵功能表與側邊欄
    ("在系統檔案管理員中打開", "Open in the system file manager"),
    ("在系統檔案管理員中顯示", "Show in the system file manager"),
    ("複製", "Copy"),
    ("複製路徑", "Copy path"),
    ("內容", "Properties"),
    ("讀取中…", "Loading…"),
    ("沒有適合的應用程式", "No suitable applications"),
    ("找不到這個應用程式。", "This application was not found."),
    (
        "系統的檔案管理員沒有回應",
        "The system file manager did not respond",
    ),
    ("無法打開終端機", "Cannot open a terminal"),
    ("找不到終端機程式。", "No terminal application was found."),
    (
        "找不到 zip 程式，請先用套件管理員安裝 zip。",
        "The zip program was not found. Install zip with your package manager.",
    ),
    ("檔案系統", "File system"),
    ("{server} 的 {share}", "{share} on {server}"),
    // macOS 與 Linux 的檔案操作
    ("無法打開「{name}」", "Cannot open “{name}”"),
    (
        "沒有可以打開它的應用程式，或檔案已經不存在。",
        "No application can open it, or the file no longer exists.",
    ),
    (" 拷貝", " copy"),
    ("無法處理這個項目", "This item cannot be processed"),
    (
        "不能放進自己或自己的子資料夾",
        "A folder cannot be placed inside itself",
    ),
    (
        "來源和目標是同一個檔案",
        "The source and the target are the same file",
    ),
    (
        "目標已經有同名的項目",
        "The destination already has an item with this name",
    ),
    (
        "不支援這種特殊檔案",
        "This kind of special file is not supported",
    ),
    (
        "複製期間來源有變動，已保留來源",
        "The source changed while copying and was kept",
    ),
    (
        "裡面掛載了其他磁碟，已略過",
        "Skipped because another disk is mounted inside",
    ),
    (
        "目的地已經有「{name}」",
        "“{name}” already exists in the destination",
    ),
    ("原有的：{info}", "Existing: {info}"),
    ("要放進來的：{info}", "Incoming: {info}"),
    ("保留兩者", "Keep both"),
    ("取代", "Replace"),
    ("合併", "Merge"),
    ("略過", "Skip"),
    ("停止", "Stop"),
    ("套用到其他同名項目", "Apply to other conflicts"),
    ("取消", "Cancel"),
    ("好", "OK"),
    ("…還有 {count} 個", "…and {count} more"),
    ("「{name}」", "“{name}”"),
    ("{count} 個項目", "{count} items"),
    ("正在刪除", "Deleting"),
    ("正在移到垃圾桶", "Moving to Trash"),
    ("正在搬移", "Moving"),
    ("正在複製", "Copying"),
    ("有些項目無法刪除", "Some items could not be deleted"),
    (
        "有些項目無法移到垃圾桶",
        "Some items could not be moved to the Trash",
    ),
    ("有些項目無法搬移", "Some items could not be moved"),
    ("有些項目無法複製", "Some items could not be copied"),
    ("要永久刪除{items}嗎？", "Permanently delete {items}?"),
    ("永久刪除", "Delete permanently"),
    ("這個動作無法復原。", "This cannot be undone."),
    (
        "這個磁碟沒有垃圾桶，刪除後無法復原。",
        "This disk has no Trash, so deleting cannot be undone.",
    ),
    (
        "名稱不能是空白或只有點。",
        "The name cannot be blank or only dots.",
    ),
    ("名稱不能包含「/」。", "The name cannot contain “/”."),
    ("正在復原", "Undoing"),
    ("有些項目無法復原", "Some items could not be restored"),
    ("復原檔案操作", "Undo file operation"),
    (
        "無法把「{old}」改名為「{new}」",
        "Cannot rename “{old}” to “{new}”",
    ),
    (
        "這個位置已經有同名的項目。",
        "An item with this name already exists here.",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// 取出程式（不含測試與註解）裡含中文的字串常值。
    fn chinese_literals(source: &str) -> Vec<String> {
        let source = source.split("#[cfg(test)]").next().unwrap_or_default();
        let mut found = Vec::new();
        for line in source.lines().filter(|l| !l.trim_start().starts_with("//")) {
            let mut chars = line.chars();
            while let Some(c) = chars.next() {
                if c == '/' && chars.clone().next() == Some('/') {
                    break;
                }
                if c != '"' {
                    continue;
                }
                let mut literal = String::new();
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => literal.extend(chars.next()),
                        c => literal.push(c),
                    }
                }
                if literal
                    .chars()
                    .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
                {
                    found.push(literal);
                }
            }
        }
        found
    }

    #[test]
    fn markdown_preview_strings_have_english() {
        let missing: Vec<&str> = egui_kit_markdown::STRINGS
            .iter()
            .copied()
            .filter(|s| lookup(s).is_none())
            .collect();
        assert!(missing.is_empty(), "缺英文：{missing:#?}");
    }

    #[test]
    fn custom_file_errors_have_english() {
        // 配色 crate 的清單還有編輯畫面用的顏色名稱，mfm 用不到；錯誤訊息都含參數或以「缺少」開頭
        let schemes = egui_kit_scheme::STRINGS
            .iter()
            .filter(|s| s.contains('{') || s.contains("行：") || s.starts_with("缺少"));
        let missing: Vec<&str> = schemes
            .chain(egui_kit_syntax::STRINGS)
            .copied()
            .filter(|s| lookup(s).is_none())
            .collect();
        assert!(missing.is_empty(), "缺英文：{missing:#?}");
    }

    #[test]
    fn every_interface_string_has_english() {
        let sources = [
            include_str!("app.rs"),
            include_str!("chrome.rs"),
            include_str!("feditor/mod.rs"),
            include_str!("preview.rs"),
            include_str!("settings.rs"),
            include_str!("sidebar.rs"),
            include_str!("views/details.rs"),
            include_str!("views/pathbar.rs"),
            include_str!("views/trash.rs"),
            include_str!("platform/trash.rs"),
            include_str!("platform/compress.rs"),
            include_str!("platform/fileops.rs"),
            include_str!("platform/windows/eject.rs"),
            include_str!("platform/windows/fileops.rs"),
            include_str!("platform/linux/archive.rs"),
            include_str!("platform/linux/context_menu.rs"),
            include_str!("platform/linux/copy.rs"),
            include_str!("platform/linux/desktop_entry.rs"),
            include_str!("platform/linux/dialogs.rs"),
            include_str!("platform/linux/eject.rs"),
            include_str!("platform/linux/launch.rs"),
            include_str!("platform/linux/places.rs"),
            include_str!("platform/linux/trash.rs"),
            include_str!("platform/transfer.rs"),
            include_str!("platform/macos/context_menu.rs"),
            include_str!("platform/macos/dialogs.rs"),
            include_str!("platform/macos/eject.rs"),
            include_str!("platform/macos/fileops.rs"),
            include_str!("platform/macos/mod.rs"),
        ];
        let missing: Vec<String> = sources
            .iter()
            .flat_map(|s| chinese_literals(s))
            // 語言按鈕上的字和語言自己的名稱不翻譯
            .filter(|s| s != "中" && s != "中文" && lookup(s).is_none())
            .collect();
        assert!(missing.is_empty(), "缺英文：{missing:#?}");
    }
}
