//! 詢問、錯誤與進度視窗。Linux 沒有各桌面通用的系統對話框，畫在 mfm 的介面裡。
//!
//! 背景執行緒把要問的事排進佇列並等待回答，介面每一幀由 [`show_dialogs`] 畫出最前面的一個。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Align2, Layout, RichText};

use crate::i18n::{fill, t};
use crate::platform::transfer::{Answer, Kind, Progress, display_name};
use crate::views::details::{format_size, format_time};

/// 操作失敗要列出的項目數上限。
const LISTED: usize = 8;
/// 很快就做完的操作不顯示進度視窗。
const SHOW_AFTER: Duration = Duration::from_millis(600);
const WIDTH: f32 = 420.0;

struct Alert {
    title: String,
    detail: String,
    /// 最後一個按鈕對應 Esc。
    buttons: Vec<&'static str>,
    /// 會破壞資料的按鈕，不能是預設按鈕。
    destructive: Option<usize>,
    checkbox: Option<&'static str>,
}

/// 按下的按鈕與核取方塊是否勾選。
type Response = (usize, bool);

struct Request {
    number: u64,
    alert: Alert,
    checked: bool,
    /// 已經把鍵盤焦點交給預設按鈕。
    focused: bool,
    reply: Option<Sender<Response>>,
}

struct Running {
    title: &'static str,
    progress: Arc<Progress>,
    started: Instant,
}

struct State {
    requests: VecDeque<Request>,
    running: Vec<Running>,
    next: u64,
}

static STATE: Mutex<State> = Mutex::new(State {
    requests: VecDeque::new(),
    running: Vec::new(),
    next: 0,
});
static CONTEXT: OnceLock<egui::Context> = OnceLock::new();

pub fn init(ctx: &egui::Context) {
    let _ = CONTEXT.set(ctx.clone());
}

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// 排進佇列；沒有介面（測試）時回傳 `false`。
fn push(alert: Alert, reply: Option<Sender<Response>>) -> bool {
    let Some(ctx) = CONTEXT.get() else {
        return false;
    };
    let mut state = state();
    state.next += 1;
    let number = state.next;
    state.requests.push_back(Request {
        number,
        alert,
        checked: false,
        focused: false,
        reply,
    });
    drop(state);
    ctx.request_repaint();
    true
}

/// 等待使用者回答；只能從背景執行緒呼叫。
fn ask(alert: Alert) -> Option<Response> {
    let (tx, rx) = channel();
    if !push(alert, Some(tx)) {
        return None;
    }
    rx.recv().ok()
}

/// 大小與修改日期，讓使用者分辨同名的兩個項目。
fn describe(path: &Path) -> String {
    let Ok(meta) = path.symlink_metadata() else {
        return String::new();
    };
    let date = format_time(meta.modified().ok());
    if meta.is_dir() {
        date
    } else {
        format!("{}, {date}", format_size(meta.len()))
    }
}

/// 詢問同名項目怎麼處理；第二個值表示套用到之後同類的衝突。
pub fn ask_conflict(source: &Path, target: &Path, kind: Kind) -> (Answer, bool) {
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
        title: fill("目的地已經有「{name}」", &[("name", display_name(target))]),
        detail: format!(
            "{}\n{}",
            fill("原有的：{info}", &[("info", describe(target))]),
            fill("要放進來的：{info}", &[("info", describe(source))])
        ),
        buttons,
        destructive: (kind == Kind::File).then_some(1),
        checkbox: Some(t("套用到其他同名項目")),
    };
    match ask(alert) {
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
    ask(alert).is_some_and(|(button, _)| button == 0)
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
    push(alert, None);
}

/// 列出失敗的項目與原因；沒有失敗時不顯示。
pub fn report(title: &'static str, errors: &[(PathBuf, String)]) {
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

/// 開始顯示進度；`progress.finished` 設定後自動關閉。
pub fn show_progress(title: &'static str, progress: Arc<Progress>) {
    let Some(ctx) = CONTEXT.get() else {
        return;
    };
    state().running.push(Running {
        title,
        progress,
        started: Instant::now(),
    });
    ctx.request_repaint();
}

/// 有對話框等著回答，這時不處理快捷鍵。
pub fn dialog_open() -> bool {
    !state().requests.is_empty()
}

/// 每一幀在其他介面之後呼叫。
pub fn show_dialogs(ctx: &egui::Context) {
    let mut state = state();
    state
        .running
        .retain(|r| !r.progress.finished.load(Ordering::Relaxed));
    if !state.running.is_empty() {
        show_running(ctx, &state.running);
        ctx.request_repaint_after(Duration::from_millis(100));
    }
    if let Some(request) = state.requests.front_mut()
        && let Some(button) = show_alert(ctx, request)
        && let Some(request) = state.requests.pop_front()
    {
        if let Some(reply) = request.reply {
            let _ = reply.send((button, request.checked));
        }
        ctx.request_repaint();
    }
}

/// 回傳按下的按鈕。
fn show_alert(ctx: &egui::Context, request: &mut Request) -> Option<usize> {
    let alert = &request.alert;
    let last = alert.buttons.len() - 1;
    let default = if alert.destructive == Some(0) {
        last
    } else {
        0
    };
    let mut pressed = None;
    let id = egui::Id::unique(("dialog", request.number));
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(16.0);
    // egui 的遮罩是方的，會露出視窗的圓角，改由自己畫
    let below = egui::LayerId::new(egui::Order::Middle, egui::Id::unique("dialog-backdrop"));
    ctx.layer_painter(below).rect_filled(
        ctx.content_rect(),
        crate::chrome::window_corners(ctx),
        egui::Color32::from_black_alpha(100),
    );
    let modal = egui::Modal::new(id).backdrop_color(egui::Color32::TRANSPARENT);
    modal.frame(frame).show(ctx, |ui| {
        ui.set_width(WIDTH);
        ui.label(RichText::new(&alert.title).strong().size(16.0));
        ui.add_space(8.0);
        ui.label(&alert.detail);
        if let Some(text) = alert.checkbox {
            ui.add_space(8.0);
            ui.checkbox(&mut request.checked, text);
        }
        ui.add_space(12.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            for (i, &title) in alert.buttons.iter().enumerate().rev() {
                let mut text = RichText::new(title);
                if alert.destructive == Some(i) {
                    text = text.color(ui.visuals().error_fg_color);
                }
                let button = ui.button(text);
                if i == default && !request.focused {
                    button.request_focus();
                    request.focused = true;
                }
                if button.clicked() {
                    pressed = Some(i);
                }
            }
        });
    });
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        pressed = Some(last);
    }
    pressed
}

fn show_running(ctx: &egui::Context, running: &[Running]) {
    let visible = running.iter().filter(|r| r.started.elapsed() >= SHOW_AFTER);
    let mut visible = visible.peekable();
    if visible.peek().is_none() {
        return;
    }
    egui::Area::new(egui::Id::unique("file-progress"))
        .order(egui::Order::Foreground)
        .anchor(Align2::RIGHT_BOTTOM, [-16.0, -16.0])
        .show(ctx, |ui| {
            for item in visible {
                egui::Frame::window(ui.style()).show(ui, |ui| {
                    ui.set_width(WIDTH - 80.0);
                    show_one(ui, item);
                });
            }
        });
}

fn show_one(ui: &mut egui::Ui, item: &Running) {
    let progress = &item.progress;
    ui.label(RichText::new(t(item.title)).strong());
    let name = progress
        .name
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    ui.add(egui::Label::new(name).truncate());
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let cancel = egui::Button::new(t("取消"));
        if ui.add_enabled(!progress.cancelled(), cancel).clicked() {
            progress.cancel.store(true, Ordering::Relaxed);
        }
        let total = progress.total.load(Ordering::Relaxed);
        if total > 0 {
            let done = progress.done.load(Ordering::Relaxed);
            ui.add(egui::ProgressBar::new(done as f32 / total as f32).show_percentage());
        } else {
            ui.add(egui::Spinner::new());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ctx: &egui::Context, request: &mut Request, keys: &[egui::Key]) -> Option<usize> {
        let events = keys
            .iter()
            .map(|&key| egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            })
            .collect();
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut pressed = None;
        let mut output = ctx.run_ui(input, |ui| pressed = show_alert(ui.ctx(), request));
        output.textures_delta.clear();
        pressed
    }

    /// 顯示幾幀讓版面穩定，再按下按鍵。
    fn press(destructive: Option<usize>, key: egui::Key) -> Option<usize> {
        let ctx = egui::Context::default();
        let mut request = Request {
            number: 1,
            alert: Alert {
                title: "標題".into(),
                detail: "說明".into(),
                buttons: vec!["做", "取消"],
                destructive,
                checkbox: None,
            },
            checked: false,
            focused: false,
            reply: None,
        };
        for _ in 0..3 {
            assert_eq!(frame(&ctx, &mut request, &[]), None);
        }
        frame(&ctx, &mut request, &[key])
    }

    #[test]
    fn enter_never_destroys() {
        assert_eq!(press(Some(0), egui::Key::Enter), Some(1));
        // 「取代」不是第一個按鈕時，預設仍是第一個（保留兩者）
        assert_eq!(press(Some(1), egui::Key::Enter), Some(0));
        assert_eq!(press(None, egui::Key::Enter), Some(0));
        assert_eq!(press(None, egui::Key::Escape), Some(1));
        assert_eq!(press(Some(0), egui::Key::Escape), Some(1));
    }
}
