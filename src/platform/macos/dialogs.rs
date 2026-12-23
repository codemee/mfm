//! 系統樣式的警告框與檔案操作的進度視窗。

use std::cell::RefCell;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSBackingStoreType, NSButton,
    NSControlStateValueOn, NSLineBreakMode, NSPanel, NSProgressIndicator, NSTextField,
    NSWindowStyleMask,
};
use objc2_foundation::{
    NSByteCountFormatter, NSByteCountFormatterCountStyle, NSDate, NSDateFormatter,
    NSDateFormatterStyle, NSObject, NSPoint, NSRect, NSRunLoop, NSRunLoopCommonModes, NSSize,
    NSString, NSTimer,
};

use super::main_loop::{ask_main, on_main};
use super::transfer::{Answer, Kind, Progress, display_name};
use crate::i18n::{fill, t};

/// 操作失敗要列出的項目數上限。
const LISTED: usize = 8;
/// 很快就做完的操作不顯示進度視窗。
const SHOW_AFTER: Duration = Duration::from_millis(600);

struct Alert {
    title: String,
    detail: String,
    /// 最後一個按鈕對應 Esc。
    buttons: Vec<&'static str>,
    /// 會破壞資料的按鈕，不能用 Return 觸發。
    destructive: Option<usize>,
    checkbox: Option<&'static str>,
}

impl Alert {
    /// 回傳（按下的按鈕, 核取方塊是否勾選）。
    fn run(&self, mtm: MainThreadMarker) -> (usize, bool) {
        let alert = NSAlert::new(mtm);
        alert.setAlertStyle(NSAlertStyle::Warning);
        alert.setMessageText(&NSString::from_str(&self.title));
        alert.setInformativeText(&NSString::from_str(&self.detail));
        for (i, title) in self.buttons.iter().enumerate() {
            let button = alert.addButtonWithTitle(&NSString::from_str(title));
            if self.destructive == Some(i) {
                button.setHasDestructiveAction(true);
                button.setKeyEquivalent(&NSString::new());
            } else if i + 1 == self.buttons.len() && i > 0 {
                button.setKeyEquivalent(&NSString::from_str("\u{1b}"));
            }
        }
        if let Some(title) = self.checkbox {
            alert.setShowsSuppressionButton(true);
            if let Some(button) = alert.suppressionButton() {
                button.setTitle(&NSString::from_str(title));
            }
        }
        let response = alert.runModal() - NSAlertFirstButtonReturn;
        let checked = alert
            .suppressionButton()
            .is_some_and(|b| b.state() == NSControlStateValueOn);
        let last = self.buttons.len() - 1;
        (usize::try_from(response).unwrap_or(last).min(last), checked)
    }
}

/// 大小與修改日期，讓使用者分辨同名的兩個項目。
fn describe(path: &Path) -> String {
    let Ok(meta) = path.symlink_metadata() else {
        return String::new();
    };
    let date = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| {
            let date = NSDate::dateWithTimeIntervalSince1970(d.as_secs_f64());
            NSDateFormatter::localizedStringFromDate_dateStyle_timeStyle(
                &date,
                NSDateFormatterStyle::MediumStyle,
                NSDateFormatterStyle::ShortStyle,
            )
            .to_string()
        })
        .unwrap_or_default();
    if meta.is_dir() {
        return date;
    }
    let size = NSByteCountFormatter::stringFromByteCount_countStyle(
        meta.len() as i64,
        NSByteCountFormatterCountStyle::File,
    );
    format!("{size}, {date}")
}

/// 詢問同名項目怎麼處理；第二個值表示套用到之後同類的衝突。
pub fn ask_conflict(source: &Path, target: &Path, kind: Kind) -> (Answer, bool) {
    let title = fill("目的地已經有「{name}」", &[("name", display_name(target))]);
    let detail = format!(
        "{}\n{}",
        fill("原有的：{info}", &[("info", describe(target))]),
        fill("要放進來的：{info}", &[("info", describe(source))])
    );
    let mut answers = vec![Answer::KeepBoth];
    let mut buttons = vec![t("保留兩者")];
    match kind {
        Kind::File => {
            answers.push(Answer::Overwrite);
            buttons.push(t("取代"));
        }
        Kind::Folder => {
            answers.push(Answer::Overwrite);
            buttons.push(t("合併"));
        }
        Kind::Mixed => {}
    }
    answers.extend([Answer::Skip, Answer::Stop]);
    buttons.extend([t("略過"), t("停止")]);
    let alert = Alert {
        title,
        detail,
        buttons,
        destructive: (kind == Kind::File).then_some(1),
        checkbox: Some(t("套用到其他同名項目")),
    };
    match ask_main(move |mtm| alert.run(mtm)) {
        Some((button, all)) => (answers[button], all),
        None => (Answer::Stop, true),
    }
}

/// 確認後回傳 `true`；預設按鈕是取消。
pub fn confirm(title: String, detail: String, action: &'static str) -> bool {
    let alert = Alert {
        title,
        detail,
        buttons: vec![action, t("取消")],
        destructive: Some(0),
        checkbox: None,
    };
    ask_main(move |mtm| alert.run(mtm)).is_some_and(|(button, _)| button == 0)
}

/// 顯示訊息，不等待使用者關閉。
pub fn message(title: String, detail: String) {
    let alert = Alert {
        title,
        detail,
        buttons: vec![t("好")],
        destructive: None,
        checkbox: None,
    };
    on_main(move |mtm| {
        alert.run(mtm);
    });
}

/// 列出失敗的項目與原因；沒有失敗時不顯示。
pub fn report(title: &'static str, errors: &[(std::path::PathBuf, String)]) {
    if errors.is_empty() {
        return;
    }
    let mut lines: Vec<String> = errors
        .iter()
        .take(LISTED)
        .map(|(path, error)| format!("{}：{error}", display_name(path)))
        .collect();
    if errors.len() > LISTED {
        let count = (errors.len() - LISTED).to_string();
        lines.push(fill("…還有 {count} 個", &[("count", count)]));
    }
    message(t(title).to_owned(), lines.join("\n"));
}

define_class!(
    /// 進度視窗的取消按鈕。
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Arc<Progress>]
    struct CancelTarget;

    impl CancelTarget {
        #[unsafe(method(cancel:))]
        fn cancel(&self, sender: &NSButton) {
            self.ivars().cancel.store(true, Ordering::Relaxed);
            sender.setEnabled(false);
        }
    }
);

struct ProgressWindow {
    panel: Retained<NSPanel>,
    bar: Retained<NSProgressIndicator>,
    label: Retained<NSTextField>,
    /// 按鈕不會保留 target，要自己留著。
    _target: Retained<CancelTarget>,
}

impl ProgressWindow {
    fn new(mtm: MainThreadMarker, title: &str, progress: Arc<Progress>) -> Self {
        let rect =
            |x: f64, y: f64, w: f64, h: f64| NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            rect(0.0, 0.0, 400.0, 108.0),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        );
        // SAFETY: 由 `Retained` 管理，關閉時不能再多釋放一次
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setTitle(&NSString::from_str(title));
        panel.setHidesOnDeactivate(false);

        let label = NSTextField::labelWithString(&NSString::new(), mtm);
        label.setFrame(rect(20.0, 76.0, 360.0, 18.0));
        label.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);

        let bar = NSProgressIndicator::initWithFrame(
            NSProgressIndicator::alloc(mtm),
            rect(20.0, 50.0, 360.0, 20.0),
        );
        bar.setIndeterminate(true);
        bar.setMinValue(0.0);
        bar.setMaxValue(1.0);
        // SAFETY: 主執行緒，參數為 nil
        unsafe { bar.startAnimation(None) };

        let target = CancelTarget::alloc(mtm).set_ivars(progress);
        let target: Retained<CancelTarget> = unsafe { msg_send![super(target), init] };
        let button = unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::from_str(t("取消")),
                Some(AsRef::<AnyObject>::as_ref(&*target)),
                Some(sel!(cancel:)),
                mtm,
            )
        };
        button.setFrame(rect(290.0, 12.0, 90.0, 30.0));

        if let Some(content) = panel.contentView() {
            content.addSubview(&label);
            content.addSubview(&bar);
            content.addSubview(&button);
        }
        panel.center();
        // 不搶走主視窗的鍵盤焦點
        panel.orderFront(None);
        Self {
            panel,
            bar,
            label,
            _target: target,
        }
    }

    fn update(&self, progress: &Progress) {
        let name = progress
            .name
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        self.label.setStringValue(&NSString::from_str(&name));
        let total = progress.total.load(Ordering::Relaxed);
        if total > 0 {
            self.bar.setIndeterminate(false);
            let done = progress.done.load(Ordering::Relaxed);
            self.bar.setDoubleValue(done as f64 / total as f64);
        }
    }
}

/// 開始顯示進度；`progress.finished` 設定後自動關閉。
pub fn show_progress(title: &'static str, progress: Arc<Progress>) {
    on_main(move |_| {
        let started = Instant::now();
        let window: RefCell<Option<ProgressWindow>> = RefCell::new(None);
        let tick = RcBlock::new(move |timer: std::ptr::NonNull<NSTimer>| {
            // 計時器排在主執行緒的 run loop
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let mut window = window.borrow_mut();
            if progress.finished.load(Ordering::Relaxed) {
                if let Some(window) = window.take() {
                    window.panel.close();
                }
                // SAFETY: 系統傳入的計時器在回呼期間有效
                unsafe { timer.as_ref() }.invalidate();
                return;
            }
            if window.is_none() && started.elapsed() >= SHOW_AFTER {
                *window = Some(ProgressWindow::new(mtm, t(title), progress.clone()));
            }
            if let Some(window) = &*window {
                window.update(&progress);
            }
        });
        // SAFETY: 建立與執行都在主執行緒
        unsafe {
            let timer = NSTimer::timerWithTimeInterval_repeats_block(0.1, true, &tick);
            NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        }
    });
}
