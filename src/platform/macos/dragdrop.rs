//! 檔案拖放：主視窗上一層透明視圖作為放置目標，以及用 `NSDraggingSession` 拖出檔案。

use std::cell::RefCell;
use std::path::PathBuf;

use eframe::egui::{Pos2, pos2};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSDragOperation, NSDraggingContext, NSDraggingDestination,
    NSDraggingFormation, NSDraggingInfo, NSDraggingItem, NSDraggingSession, NSDraggingSource,
    NSEvent, NSEventModifierFlags, NSEventType, NSPasteboardWriting, NSView,
};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString};

use super::main_loop::on_main;
use super::{clipboard, file_url, hook, icons, main_window};
use crate::dnd::{self, Effect, Keys};

/// 拖曳圖示的邊長。
const ICON: f64 = 48.0;
/// 拖曳大量檔案時，只有前面幾個需要畫圖示。
const DRAWN: usize = 12;

/// 拖曳來源允許的操作。
fn allowed(mask: NSDragOperation, wanted: &[NSDragOperation]) -> Option<NSDragOperation> {
    wanted.iter().copied().find(|&w| mask.contains(w))
}

const MOVES: [NSDragOperation; 2] = [NSDragOperation::Move, NSDragOperation::Generic];

/// 規則和 Finder 相同：按住 Option 複製、按住 Command 搬移。
/// `dnd` 用 Windows 的名稱：`ctrl` 代表複製，`shift` 代表搬移。
fn keys(flags: NSEventModifierFlags, mask: NSDragOperation) -> Keys {
    let moving = flags.contains(NSEventModifierFlags::Command);
    let copying = flags.contains(NSEventModifierFlags::Option);
    Keys {
        // 來源不允許搬移時（例如瀏覽器）改為複製
        ctrl: copying || (!moving && allowed(mask, &MOVES).is_none()),
        shift: moving,
    }
}

fn operation(effect: Option<Effect>, mask: NSDragOperation) -> NSDragOperation {
    let wanted: &[NSDragOperation] = match effect {
        Some(Effect::Move) => &MOVES,
        Some(Effect::Copy) => &[NSDragOperation::Copy],
        // 只記下位置，檔案不會變動
        Some(Effect::Link) => &[
            NSDragOperation::Link,
            NSDragOperation::Copy,
            NSDragOperation::Generic,
        ],
        None => &[],
    };
    allowed(mask, wanted).unwrap_or(NSDragOperation::None)
}

define_class!(
    /// 蓋在整個視窗內容上的透明視圖。滑鼠事件照常穿過去，只接收拖放。
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<Vec<PathBuf>>]
    pub(super) struct DropView;

    unsafe impl NSObjectProtocol for DropView {}

    impl DropView {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView {
            std::ptr::null_mut()
        }

        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> Bool {
            Bool::YES
        }
    }

    unsafe impl NSDraggingDestination for DropView {
        #[unsafe(method(draggingEntered:))]
        fn entered(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            self.ivars().replace(clipboard::read(&info.draggingPasteboard()));
            self.over(info)
        }

        #[unsafe(method(draggingUpdated:))]
        fn updated(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            self.over(info)
        }

        #[unsafe(method(draggingExited:))]
        fn exited(&self, _info: Option<&ProtocolObject<dyn NSDraggingInfo>>) {
            self.ivars().take();
            dnd::leave();
            repaint();
        }

        #[unsafe(method(prepareForDragOperation:))]
        fn prepare(&self, _info: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            true
        }

        #[unsafe(method(performDragOperation:))]
        fn perform(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            let mask = info.draggingSourceOperationMask();
            let keys = keys(NSEvent::modifierFlags_class(), mask);
            let (paths, pos) = (self.ivars().take(), self.local(info));
            // 先確認來源允許這個操作，再排入工作
            let effect = dnd::hover(pos, &paths, keys);
            let accepted = operation(effect, mask) != NSDragOperation::None;
            if accepted {
                dnd::drop_at(pos, paths, keys);
            } else {
                dnd::leave();
            }
            repaint();
            accepted
        }
    }
);

fn repaint() {
    if let Some(ctx) = hook::context() {
        ctx.request_repaint();
    }
}

impl DropView {
    /// 視窗座標轉成 egui 的點座標。
    fn local(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> Pos2 {
        let p = self.convertPoint_fromView(info.draggingLocation(), None);
        // egui 另有自己的縮放比例
        let native = self.window().map_or(1.0, |w| w.backingScaleFactor());
        let scale = hook::context().map_or(1.0, |ctx| native as f32 / ctx.pixels_per_point());
        pos2(p.x as f32 * scale, p.y as f32 * scale)
    }

    fn over(&self, info: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
        let mask = info.draggingSourceOperationMask();
        let keys = keys(NSEvent::modifierFlags_class(), mask);
        let effect = dnd::hover(self.local(info), &self.ivars().borrow(), keys);
        repaint();
        let operation = operation(effect, mask);
        if operation == NSDragOperation::None {
            dnd::reject();
        }
        operation
    }
}

/// 在主視窗的內容上加一層放置目標。
pub(super) fn install(view: &NSView, mtm: MainThreadMarker) {
    let this = DropView::alloc(mtm).set_ivars(RefCell::default());
    let this: Retained<DropView> = unsafe { msg_send![super(this), initWithFrame: view.bounds()] };
    this.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    let types: Vec<&NSString> = clipboard::file_types().to_vec();
    this.registerForDraggedTypes(&NSArray::from_slice(&types));
    view.addSubview(&this);
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct DragSource;

    unsafe impl NSObjectProtocol for DragSource {}

    unsafe impl NSDraggingSource for DragSource {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn mask(
            &self,
            _session: &NSDraggingSession,
            _context: NSDraggingContext,
        ) -> NSDragOperation {
            NSDragOperation::Copy
                | NSDragOperation::Move
                | NSDragOperation::Link
                | NSDragOperation::Generic
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn ended(&self, _session: &NSDraggingSession, _at: NSPoint, _operation: NSDragOperation) {
            // 搬移由放下的那一方完成，這裡不刪除來源，避免誤刪。
            // 放開滑鼠的事件被拖曳過程吃掉了，補送一個讓 egui 知道按鍵已放開
            on_main(|_| release_button());
        }
    }
);

fn release_button() {
    let Some(window) = main_window() else {
        return;
    };
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::LeftMouseUp,
        window.mouseLocationOutsideOfEventStream(),
        NSEventModifierFlags::empty(),
        0.0,
        window.windowNumber(),
        None,
        0,
        1,
        0.0,
    );
    if let Some(event) = event {
        // 直接交給視窗：放下後可能馬上出現對話框，排進佇列的事件會被它擋掉
        window.sendEvent(&event);
    }
}

thread_local! {
    /// 拖曳期間要保留的來源物件。
    static SOURCE: RefCell<Option<Retained<DragSource>>> = const { RefCell::new(None) };
}

fn dragging_items(paths: &[PathBuf], at: NSPoint) -> Vec<Retained<NSDraggingItem>> {
    let mut items = Vec::new();
    for path in paths {
        let Some(url) = file_url(path) else {
            continue;
        };
        let writer: Retained<ProtocolObject<dyn NSPasteboardWriting>> =
            ProtocolObject::from_retained(url);
        let item = NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), &writer);
        let image = (items.len() < DRAWN)
            .then(|| icons::sized_icon(path, ICON))
            .flatten();
        // 後面的圖示稍微錯開，看得出有好幾個
        let shift = items.len().min(DRAWN) as f64 * 4.0;
        let origin = NSPoint::new(at.x - ICON / 2.0 + shift, at.y - ICON / 2.0 + shift);
        let frame = NSRect::new(origin, NSSize::new(ICON, ICON));
        let contents = image.as_deref().map(|image| {
            let object: &AnyObject = image;
            object
        });
        // SAFETY: 內容是 NSImage
        unsafe { item.setDraggingFrame_contents(frame, contents) };
        items.push(item);
    }
    items
}

/// 開始拖曳。實際的拖曳要等目前的繪製結束，不能在 egui 繪製途中開始。
pub fn start_drag(paths: Vec<PathBuf>) {
    on_main(move |mtm| {
        // 放開得太快時不再開始拖曳
        if NSEvent::pressedMouseButtons() & 1 == 0 {
            return;
        }
        let (Some(window), Some(event)) = (main_window(), hook::last_mouse_down()) else {
            return;
        };
        let Some(view) = window.contentView() else {
            return;
        };
        let at = view.convertPoint_fromView(window.mouseLocationOutsideOfEventStream(), None);
        let items = dragging_items(&paths, at);
        if items.is_empty() {
            return;
        }
        let source: Retained<DragSource> = unsafe { msg_send![DragSource::alloc(mtm), init] };
        let session = view.beginDraggingSessionWithItems_event_source(
            &NSArray::from_retained_slice(&items),
            &event,
            ProtocolObject::from_ref(&*source),
        );
        session.setDraggingFormation(NSDraggingFormation::Pile);
        SOURCE.set(Some(source));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMAND: NSEventModifierFlags = NSEventModifierFlags::Command;
    const OPTION: NSEventModifierFlags = NSEventModifierFlags::Option;
    const ANY: NSEventModifierFlags = NSEventModifierFlags::empty();

    #[test]
    fn modifier_keys_follow_finder() {
        let all = NSDragOperation::Copy | NSDragOperation::Move | NSDragOperation::Generic;
        assert!(keys(OPTION, all).ctrl && !keys(OPTION, all).shift);
        assert!(keys(COMMAND, all).shift && !keys(COMMAND, all).ctrl);
        assert!(!keys(ANY, all).ctrl && !keys(ANY, all).shift);
        // 只能複製的來源
        assert!(keys(ANY, NSDragOperation::Copy).ctrl);
    }

    #[test]
    fn respects_what_the_source_allows() {
        let copy = NSDragOperation::Copy;
        assert_eq!(operation(Some(Effect::Copy), copy), copy);
        assert_eq!(operation(Some(Effect::Move), copy), NSDragOperation::None);
        assert_eq!(operation(None, copy), NSDragOperation::None);
        // 按住 Command 時系統只留下 Generic
        let generic = NSDragOperation::Generic;
        assert_eq!(operation(Some(Effect::Move), generic), generic);
        assert_eq!(operation(Some(Effect::Link), copy), copy);
    }
}
