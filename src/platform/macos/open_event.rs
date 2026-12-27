//! 接收系統要 mfm 開啟的資料夾，以及「在 Finder 中顯示」的檔案。
//!
//! Finder 右鍵功能表的「服務」用剪貼簿傳來資料夾，其他的用「打開文件」的 Apple 事件；
//! mfm 還沒開時，啟動後才會收到。winit 的 `NSApplicationDelegate` 不處理這個事件，
//! 所以由自己的物件接手。

use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::Mutex;

use block2::RcBlock;
use eframe::egui;
use objc2::rc::Retained;
use objc2::runtime::NSObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSApplication, NSApplicationWillFinishLaunchingNotification, NSPasteboard};
use objc2_core_services::{kAEOpenDocuments, kCoreEventClass, keyDirectObject};
use objc2_foundation::{
    NSAppleEventDescriptor, NSAppleEventManager, NSNotification, NSNotificationCenter, NSString,
};

use super::{clipboard, context_menu, hook, is_package, main_window, opens_folders};

static PATHS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct Receiver;

    impl Receiver {
        #[unsafe(method(openDocuments:withReplyEvent:))]
        fn open_documents(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            let paths = paths(event);
            // mfm 只登記開啟資料夾，會收到檔案一定是「在 Finder 中顯示」。取消選項之後，
            // 執行中的程式還會繼續傳來，要轉給 Finder
            let is_file = |path: &PathBuf| !path.is_dir() || is_package(path);
            let (files, folders): (Vec<_>, Vec<_>) = paths.into_iter().partition(is_file);
            if opens_folders() != Some(false) || files.is_empty() {
                receive([folders, files].concat(), self.mtm());
                return;
            }
            context_menu::reveal_in_finder(&files);
            if !folders.is_empty() {
                receive(folders, self.mtm());
            } else if hook::context().is_none() {
                // 只為了顯示檔案而啟動，不必開視窗
                std::process::exit(0);
            }
        }

        /// 「服務」裡的「在 mfm 中打開」，名稱對應 `Info.plist` 的 `NSMessage`。
        #[unsafe(method(openFolders:userData:error:))]
        fn open_folders(
            &self,
            board: &NSPasteboard,
            _data: Option<&NSString>,
            _error: *mut *mut NSString,
        ) {
            receive(clipboard::read(board), self.mtm());
        }
    }
);

fn receive(paths: Vec<PathBuf>, mtm: MainThreadMarker) {
    if let Ok(mut received) = PATHS.lock() {
        received.extend(paths);
    }
    // 主視窗建立後才有；還沒建立時，第一幀就會來拿
    if let Some(ctx) = hook::context() {
        bring_to_front(mtm);
        ctx.request_repaint();
    }
}

/// 在 winit 啟動之前呼叫一次。
pub fn listen() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    // SAFETY: `NSObject` 的初始化方法
    let receiver: Retained<Receiver> = unsafe { msg_send![Receiver::alloc(mtm), init] };
    // 太早設定會被 `NSApplication` 自己的處理方式蓋掉
    let install = RcBlock::new(move |_: NonNull<NSNotification>| {
        // SAFETY: 方法的參數與事件處理的規定相同；這個區塊一直留著，`receiver` 也就一直存在
        unsafe {
            NSAppleEventManager::sharedAppleEventManager()
                .setEventHandler_andSelector_forEventClass_andEventID(
                    &receiver,
                    sel!(openDocuments:withReplyEvent:),
                    kCoreEventClass,
                    kAEOpenDocuments,
                );
            NSApplication::sharedApplication(mtm).setServicesProvider(Some(&receiver));
        }
    });
    // SAFETY: 通知在主執行緒送出，區塊也只在那裡執行
    let observer = unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSApplicationWillFinishLaunchingNotification),
            None,
            None,
            &install,
        )
    };
    // 整個程式執行期間都要接收
    std::mem::forget(observer);
}

fn paths(event: &NSAppleEventDescriptor) -> Vec<PathBuf> {
    let Some(files) = event.paramDescriptorForKeyword(keyDirectObject) else {
        return Vec::new();
    };
    let path = |file: Retained<NSAppleEventDescriptor>| file.fileURLValue()?.to_file_path();
    // 編號從 1 開始；只有一個檔案時可能不是清單
    match files.numberOfItems() {
        0 => path(files).into_iter().collect(),
        count => (1..=count)
            .filter_map(|index| path(files.descriptorAtIndex(index)?))
            .collect(),
    }
}

/// 縮到 Dock 裡的視窗不會重畫，不能等到下一幀才處理。
fn bring_to_front(mtm: MainThreadMarker) {
    if let Some(window) = main_window() {
        if window.isMiniaturized() {
            window.deminiaturize(None);
        }
        window.makeKeyAndOrderFront(None);
    }
    #[allow(deprecated)] // 取代它的 `activate` 需要 macOS 14
    NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
}

/// 上次呼叫之後收到的資料夾與檔案；每一幀呼叫。
pub fn take_folders(_ctx: &egui::Context) -> Vec<PathBuf> {
    PATHS
        .lock()
        .map(|mut paths| std::mem::take(&mut *paths))
        .unwrap_or_default()
}
