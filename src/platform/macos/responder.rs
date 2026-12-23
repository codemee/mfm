//! 掛在主視窗回應鏈裡的物件，提供「服務」要處理的檔案，以及控制快速查看視窗。
//!
//! 系統從焦點所在的視圖開始，沿著回應鏈找能處理的物件。`NSWindow` 不會把服務的查詢
//! 再往後傳，所以要插在 winit 的內容視圖和視窗之間。

use std::cell::RefCell;
use std::path::PathBuf;
use std::ptr::null_mut;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSApplication, NSPasteboard, NSPasteboardType, NSResponder, NSView};
use objc2_foundation::{NSArray, NSInteger, NSString, NSURL};
use objc2_quick_look_ui::{QLPreviewItem, QLPreviewPanel, QLPreviewPanelDataSource};

use super::{clipboard, file_url};

#[derive(Default)]
pub(super) struct State {
    /// 服務要處理的檔案，只在功能表開啟期間有內容。
    service: RefCell<Vec<PathBuf>>,
    /// 快速查看顯示的檔案。
    preview: RefCell<Vec<PathBuf>>,
}

define_class!(
    #[unsafe(super(NSResponder))]
    #[thread_kind = MainThreadOnly]
    #[ivars = State]
    pub(super) struct Responder;

    unsafe impl NSObjectProtocol for Responder {}

    /// 服務功能表。
    impl Responder {
        #[unsafe(method(validRequestorForSendType:returnType:))]
        fn valid_requestor(
            &self,
            send: Option<&NSPasteboardType>,
            back: Option<&NSPasteboardType>,
        ) -> *mut AnyObject {
            // 只提供檔案給服務使用，不接受服務改寫內容
            let files = send.is_some_and(|send| clipboard::file_types().contains(&send));
            if files && back.is_none() && !self.ivars().service.borrow().is_empty() {
                let this: &AnyObject = self;
                return std::ptr::from_ref(this).cast_mut();
            }
            null_mut()
        }

        #[unsafe(method(writeSelectionToPasteboard:types:))]
        fn write_selection(
            &self,
            board: &NSPasteboard,
            _types: &NSArray<NSPasteboardType>,
        ) -> Bool {
            clipboard::write(board, &self.ivars().service.borrow(), false).into()
        }
    }

    /// 快速查看。
    impl Responder {
        #[unsafe(method(acceptsPreviewPanelControl:))]
        fn accepts_control(&self, _panel: Option<&QLPreviewPanel>) -> Bool {
            Bool::YES
        }

        #[unsafe(method(beginPreviewPanelControl:))]
        fn begin_control(&self, panel: Option<&QLPreviewPanel>) {
            if let Some(panel) = panel {
                // SAFETY: 這個物件在程式執行期間都存在
                unsafe { panel.setDataSource(Some(ProtocolObject::from_ref(self))) };
            }
        }

        #[unsafe(method(endPreviewPanelControl:))]
        fn end_control(&self, panel: Option<&QLPreviewPanel>) {
            if let Some(panel) = panel {
                unsafe { panel.setDataSource(None) };
            }
        }
    }

    unsafe impl QLPreviewPanelDataSource for Responder {
        #[unsafe(method(numberOfPreviewItemsInPreviewPanel:))]
        fn count(&self, _panel: Option<&QLPreviewPanel>) -> NSInteger {
            self.ivars().preview.borrow().len() as NSInteger
        }

        #[unsafe(method_id(previewPanel:previewItemAtIndex:))]
        fn item(
            &self,
            _panel: Option<&QLPreviewPanel>,
            index: NSInteger,
        ) -> Option<Retained<ProtocolObject<dyn QLPreviewItem>>> {
            self.url_at(index).map(ProtocolObject::from_retained)
        }
    }
);

impl Responder {
    fn url_at(&self, index: NSInteger) -> Option<Retained<NSURL>> {
        let paths = self.ivars().preview.borrow();
        file_url(paths.get(usize::try_from(index).ok()?)?)
    }
}

thread_local! {
    static RESPONDER: RefCell<Option<Retained<Responder>>> = const { RefCell::new(None) };
}

/// 插在內容視圖的後面。
pub(super) fn install(view: &NSView, mtm: MainThreadMarker) {
    let this = Responder::alloc(mtm).set_ivars(State::default());
    let this: Retained<Responder> = unsafe { msg_send![super(this), init] };
    // SAFETY: 視圖不會保留它，由 `RESPONDER` 保留到程式結束
    unsafe {
        this.setNextResponder(view.nextResponder().as_deref());
        view.setNextResponder(Some(&this));
    }
    let types: Vec<&NSString> = clipboard::file_types().to_vec();
    NSApplication::sharedApplication(mtm)
        .registerServicesMenuSendTypes_returnTypes(&NSArray::from_slice(&types), &NSArray::new());
    RESPONDER.set(Some(this));
}

/// 設定服務要處理的檔案。功能表關閉後要清掉，
/// 否則之後用服務的快捷鍵時，會處理到已經沒有選取的檔案。
pub(super) fn set_service_paths(paths: &[PathBuf]) {
    RESPONDER.with_borrow(|responder| {
        if let Some(responder) = responder {
            responder.ivars().service.replace(paths.to_vec());
        }
    });
}

/// 開啟快速查看視窗。
pub(super) fn quick_look(paths: &[PathBuf], mtm: MainThreadMarker) {
    RESPONDER.with_borrow(|responder| {
        if let Some(responder) = responder {
            responder.ivars().preview.replace(paths.to_vec());
        }
    });
    let Some(panel) = (unsafe { QLPreviewPanel::sharedPreviewPanel(mtm) }) else {
        return;
    };
    if let Some(window) = super::main_window() {
        window.makeKeyWindow();
    }
    unsafe {
        if panel.isVisible() {
            panel.reloadData();
        } else {
            panel.makeKeyAndOrderFront(None);
        }
    }
}
