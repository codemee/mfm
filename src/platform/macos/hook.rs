//! 主視窗的事件掛鉤。
//!
//! egui 只在剪貼簿有文字或圖片時才回報 `⌘V`，只有檔案時不一定有事件，
//! 所以在事件送進視窗之前先看一次。`Control`＋點擊也在這裡換成右鍵。

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use block2::RcBlock;
use eframe::egui;
use objc2::Message;
use objc2::rc::Retained;
use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags, NSEventType};

static PASTE: AtomicBool = AtomicBool::new(false);
static CONTEXT: OnceLock<egui::Context> = OnceLock::new();

/// 上次呼叫之後是否按過貼上鍵。
pub fn take_paste_request() -> bool {
    PASTE.swap(false, Ordering::Relaxed)
}

pub(super) fn context() -> Option<&'static egui::Context> {
    CONTEXT.get()
}

thread_local! {
    /// 最近一次按下左鍵的事件，開始拖曳時要交給系統。
    static MOUSE_DOWN: RefCell<Option<Retained<NSEvent>>> = const { RefCell::new(None) };
}

pub(super) fn last_mouse_down() -> Option<Retained<NSEvent>> {
    MOUSE_DOWN.with_borrow(|event| event.clone())
}

/// 實體鍵盤上 V 的位置，輸入法沒有回報拉丁字母時使用。
const KEY_V: u16 = 9;

fn is_paste(event: &NSEvent) -> bool {
    let flags = event.modifierFlags() & NSEventModifierFlags::DeviceIndependentFlagsMask;
    let others =
        NSEventModifierFlags::Shift | NSEventModifierFlags::Option | NSEventModifierFlags::Control;
    if !flags.contains(NSEventModifierFlags::Command)
        || flags.intersects(others)
        || event.isARepeat()
    {
        return false;
    }
    let typed = event
        .characters()
        .map(|c| c.to_string())
        .unwrap_or_default();
    if typed.is_ascii() && !typed.is_empty() {
        typed.eq_ignore_ascii_case("v")
    } else {
        event.keyCode() == KEY_V
    }
}

/// 把左鍵事件換成同一位置的右鍵事件。
fn as_right_click(event: &NSEvent, kind: NSEventType) -> Option<Retained<NSEvent>> {
    NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        kind,
        event.locationInWindow(),
        event.modifierFlags() & !NSEventModifierFlags::Control,
        event.timestamp(),
        event.windowNumber(),
        None,
        event.eventNumber(),
        event.clickCount(),
        event.pressure(),
    )
}

/// 主視窗建立後在主執行緒呼叫一次。
pub(super) fn install(window: isize, ctx: egui::Context) {
    let _ = CONTEXT.set(ctx);
    let converting = Cell::new(false);
    let handler = RcBlock::new(move |pointer: NonNull<NSEvent>| -> *mut NSEvent {
        // SAFETY: 系統傳入的事件在回呼期間有效
        let event = unsafe { pointer.as_ref() };
        if event.windowNumber() != window {
            return pointer.as_ptr();
        }
        let kind = event.r#type();
        let converted = if kind == NSEventType::KeyDown {
            if is_paste(event) {
                PASTE.store(true, Ordering::Relaxed);
                if let Some(ctx) = context() {
                    ctx.request_repaint();
                }
            }
            None
        } else if kind == NSEventType::LeftMouseDown {
            let control = event
                .modifierFlags()
                .contains(NSEventModifierFlags::Control);
            converting.set(control);
            MOUSE_DOWN.set(Some(event.retain()));
            control
                .then(|| as_right_click(event, NSEventType::RightMouseDown))
                .flatten()
        } else if converting.get() {
            // 按下時換成右鍵，拖曳與放開也要一致
            let target = if kind == NSEventType::LeftMouseUp {
                converting.set(false);
                NSEventType::RightMouseUp
            } else {
                NSEventType::RightMouseDragged
            };
            as_right_click(event, target)
        } else {
            None
        };
        converted.map_or(pointer.as_ptr(), Retained::autorelease_ptr)
    });
    let mask = NSEventMask::KeyDown
        | NSEventMask::LeftMouseDown
        | NSEventMask::LeftMouseUp
        | NSEventMask::LeftMouseDragged;
    // SAFETY: 回傳的是有效的事件指標
    let monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &handler) };
    // 程式執行期間一直需要，不移除
    std::mem::forget(monitor);
}

#[cfg(test)]
mod tests {
    use objc2_foundation::{NSPoint, NSString};

    use super::*;

    fn key(characters: &str, code: u16, flags: NSEventModifierFlags, repeat: bool) -> bool {
        let text = NSString::from_str(characters);
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown,
            NSPoint::new(0.0, 0.0),
            flags,
            0.0,
            0,
            None,
            &text,
            &text,
            repeat,
            code,
        )
        .unwrap();
        is_paste(&event)
    }

    #[test]
    fn recognises_paste() {
        let command = NSEventModifierFlags::Command;
        assert!(key("v", 9, command, false));
        // 注音輸入法作用中
        assert!(key("ㄒ", 9, command, false));
        // 其他鍵盤配置：同一個位置打出的是別的字母
        assert!(!key("k", 9, command, false));
        assert!(!key("v", 9, NSEventModifierFlags::empty(), false));
        assert!(!key("v", 9, command | NSEventModifierFlags::Shift, false));
        assert!(!key("v", 9, command, true));
    }

    #[test]
    fn control_click_becomes_right_click() {
        let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            NSEventType::LeftMouseDown,
            NSPoint::new(12.0, 34.0),
            NSEventModifierFlags::Control,
            0.0,
            0,
            None,
            0,
            1,
            1.0,
        )
        .unwrap();
        let event = as_right_click(&event, NSEventType::RightMouseDown).unwrap();
        assert_eq!(event.r#type(), NSEventType::RightMouseDown);
        assert_eq!(event.locationInWindow(), NSPoint::new(12.0, 34.0));
        assert!(
            !event
                .modifierFlags()
                .contains(NSEventModifierFlags::Control)
        );
    }
}
