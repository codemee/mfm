//! 在主執行緒的 run loop 中執行工作。
//!
//! 對話框、功能表與拖曳都有自己的巢狀迴圈，不能在 winit 的事件處理（egui 繪製）途中開始，
//! 否則 winit 會因為重入而中止程式。這裡排進 run loop，等目前的事件處理完才執行。

use std::cell::Cell;
use std::sync::mpsc::channel;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2_core_foundation::{CFRunLoop, kCFRunLoopCommonModes};

pub fn on_main(work: impl FnOnce(MainThreadMarker) + Send + 'static) {
    let work = Cell::new(Some(work));
    let block = RcBlock::new(move || {
        if let (Some(work), Some(mtm)) = (work.take(), MainThreadMarker::new()) {
            work(mtm);
        }
    });
    if let Some(run_loop) = CFRunLoop::main() {
        // SAFETY: 區塊擷取的內容是 Send，且只會在主執行緒執行一次
        unsafe { run_loop.perform_block(kCFRunLoopCommonModes.map(|m| m.as_ref()), Some(&block)) };
        run_loop.wake_up();
    }
}

/// 在主執行緒執行並等待結果；只能從背景執行緒呼叫。程式正在結束時回傳 `None`。
pub fn ask_main<T: Send + 'static>(
    work: impl FnOnce(MainThreadMarker) -> T + Send + 'static,
) -> Option<T> {
    debug_assert!(MainThreadMarker::new().is_none(), "會卡住主執行緒");
    let (tx, rx) = channel();
    on_main(move |mtm| {
        let _ = tx.send(work(mtm));
    });
    rx.recv().ok()
}
