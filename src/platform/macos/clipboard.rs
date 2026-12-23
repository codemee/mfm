//! 檔案剪貼簿：以 `NSPasteboard` 的 file URL 和 Finder 互通。
//!
//! macOS 沒有「剪下檔案」的標準格式，另外放一個自己的標記，只有 mfm 認得；
//! 在 Finder 貼上時等於一般的複製。

use std::path::PathBuf;

use objc2::ClassType;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, ProtocolObject};
use objc2_app_kit::{
    NSPasteboard, NSPasteboardType, NSPasteboardTypeFileURL, NSPasteboardURLReadingFileURLsOnlyKey,
    NSPasteboardWriting,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSURL, ns_string};

use super::file_url;

fn cut_marker() -> &'static NSString {
    ns_string!("io.github.codemee.mfm.cut")
}

/// 表示檔案的剪貼簿格式：file URL 與舊式的檔名清單。
pub(super) fn file_types() -> [&'static NSPasteboardType; 2] {
    // 舊式常數已標示為過時，但仍有服務使用，直接寫名稱
    let names = ns_string!("NSFilenamesPboardType");
    // SAFETY: 系統提供的常數
    [unsafe { NSPasteboardTypeFileURL }, names]
}

/// 剪貼簿裡是否有檔案。只看格式，不讀內容。
pub(super) fn has_files() -> bool {
    NSPasteboard::generalPasteboard()
        .availableTypeFromArray(&NSArray::from_slice(&file_types()))
        .is_some()
}

/// 放進剪貼簿；拖曳用的剪貼簿也適用。
pub(super) fn write(board: &NSPasteboard, paths: &[PathBuf], cut: bool) -> bool {
    let urls: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = paths
        .iter()
        .filter_map(|p| file_url(p))
        .map(ProtocolObject::from_retained)
        .collect();
    if urls.is_empty() {
        return false;
    }
    board.clearContents();
    board.writeObjects(&NSArray::from_retained_slice(&urls))
        && (!cut || board.setString_forType(ns_string!("1"), cut_marker()))
}

/// 剪貼簿裡的檔案；不是檔案（文字、圖片）時為空。
pub(super) fn read(board: &NSPasteboard) -> Vec<PathBuf> {
    let classes: Retained<NSArray<AnyClass>> = NSArray::from_slice(&[NSURL::class()]);
    let only_files = NSNumber::new_bool(true);
    // SAFETY: 型別依 `readObjectsForClasses:options:` 的說明
    let found = unsafe {
        let options = NSDictionary::<NSString, AnyObject>::from_slices(
            &[NSPasteboardURLReadingFileURLsOnlyKey],
            &[AsRef::<AnyObject>::as_ref(&*only_files)],
        );
        board.readObjectsForClasses_options(&classes, Some(&options))
    };
    found
        .iter()
        .flat_map(|items| items.iter())
        .filter_map(|item| item.downcast::<NSURL>().ok())
        // Finder 可能給以檔案編號表示的網址，先換成路徑
        .filter_map(|url| url.filePathURL()?.to_file_path())
        .collect()
}

fn is_cut(board: &NSPasteboard) -> bool {
    board
        .types()
        .is_some_and(|types| types.iter().any(|t| &*t == cut_marker()))
}

pub fn clipboard_set(paths: &[PathBuf], cut: bool) -> bool {
    write(&NSPasteboard::generalPasteboard(), paths, cut)
}

/// 剪貼簿裡的檔案，以及是否為「剪下」。
pub fn clipboard_get() -> Option<(Vec<PathBuf>, bool)> {
    let board = NSPasteboard::generalPasteboard();
    let paths = read(&board);
    (!paths.is_empty()).then(|| (paths, is_cut(&board)))
}

/// 「剪下」中的檔案。只有看到自己的標記才讀內容：
/// 使用者沒有要貼上時讀取其他程式的剪貼簿，新版 macOS 會跳出隱私提示。
pub fn clipboard_cut() -> Vec<PathBuf> {
    let board = NSPasteboard::generalPasteboard();
    if is_cut(&board) {
        read(&board)
    } else {
        Vec::new()
    }
}

pub fn clipboard_clear() {
    NSPasteboard::generalPasteboard().clearContents();
}

/// 剪貼簿內容每次變動都會改變。
pub fn clipboard_sequence() -> u32 {
    NSPasteboard::generalPasteboard().changeCount() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        // 用自己的剪貼簿，不動到使用者的
        let board = NSPasteboard::pasteboardWithUniqueName();
        let file = std::env::temp_dir().join(format!("mfm-中文 {}.txt", std::process::id()));
        std::fs::write(&file, "a").unwrap();
        let paths = vec![file.clone(), std::env::temp_dir()];
        assert!(write(&board, &paths, false));
        let names = |paths: Vec<PathBuf>| -> Vec<PathBuf> {
            paths.iter().map(|p| p.canonicalize().unwrap()).collect()
        };
        assert_eq!(names(read(&board)), names(paths.clone()));
        assert!(!is_cut(&board));
        assert!(write(&board, &paths, true));
        assert!(is_cut(&board));
        assert_eq!(read(&board).len(), 2);
        board.clearContents();
        board.setString_forType(ns_string!("文字"), unsafe {
            objc2_app_kit::NSPasteboardTypeString
        });
        assert!(read(&board).is_empty() && !is_cut(&board));
        let _: () = unsafe { objc2::msg_send![&*board, releaseGlobally] };
        std::fs::remove_file(file).unwrap();
    }
}
