//! OLE 拖放：主視窗作為放置目標，以及用 `SHDoDragDrop` 拖出檔案。

use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use eframe::egui::{self, Pos2, pos2};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, POINTL, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, DVASPECT_CONTENT, FORMATETC, IBindCtx, IDataObject,
    TYMED_HGLOBAL,
};
use windows::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE,
    IDropTarget, IDropTarget_Impl, OleInitialize, RegisterDragDrop, ReleaseStgMedium,
};
use windows::Win32::System::SystemServices::{
    MK_CONTROL, MK_RBUTTON, MK_SHIFT, MODIFIERKEYS_FLAGS,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_LBUTTON};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, CLSID_DragDropHelper, HDROP, IDropTargetHelper,
    SHCreateShellItemArrayFromIDLists, SHDoDragDrop,
};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, PostMessageW, WM_LBUTTONUP};
use windows::core::{Ref, Result, implement};

use super::clipboard::paths_of;
use super::pidl::Pidl;
use crate::dnd::{self, Effect, Keys};

thread_local! {
    /// 等著在訊息迴圈中開始拖曳的項目。
    static PENDING: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
    static DRAGGING: Cell<bool> = const { Cell::new(false) };
}

/// 把主視窗註冊為放置目標。必須在建立視窗的執行緒上呼叫。
pub(super) fn register(window: HWND, ctx: egui::Context) {
    unsafe {
        let _ = OleInitialize(None);
        let helper = CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).ok();
        let target: IDropTarget = Target {
            window,
            ctx,
            helper,
            paths: RefCell::default(),
        }
        .into();
        if let Err(error) = RegisterDragDrop(window, &target) {
            eprintln!("無法註冊拖放目標：{error}");
        }
    }
}

/// 要求開始拖曳。實際的拖曳在訊息迴圈中進行，不能在 egui 繪製途中呼叫。
pub fn start_drag(paths: Vec<PathBuf>) {
    PENDING.set(paths);
    super::hook::post_drag();
}

/// 在主視窗的訊息處理中執行拖曳（modal 迴圈，期間介面照常重繪）。
pub(super) fn run_drag(window: HWND) {
    let paths = PENDING.take();
    // 放開得太快時不再開始拖曳
    let pressed = unsafe { GetKeyState(i32::from(VK_LBUTTON.0)) } < 0;
    if paths.is_empty() || !pressed || DRAGGING.replace(true) {
        return;
    }
    if let Ok(data) = data_object(&paths) {
        // 沒有預覽圖也能拖曳，失敗時忽略
        let _ = super::dragimage::attach(&data, &paths, window);
        // 目標自己完成搬移；不依回傳值刪除來源，避免誤刪
        let _ = unsafe {
            SHDoDragDrop(
                Some(window),
                &data,
                None,
                DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK,
            )
        };
    }
    DRAGGING.set(false);
    // 放開滑鼠的訊息被拖曳迴圈吃掉了，補送一個讓 egui 知道按鍵已放開
    unsafe {
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        let _ = ScreenToClient(window, &mut point);
        let position = ((point.y as u16 as u32) << 16) | point.x as u16 as u32;
        let _ = PostMessageW(
            Some(window),
            WM_LBUTTONUP,
            WPARAM(0),
            LPARAM(position as isize),
        );
    }
}

pub(super) fn data_object(paths: &[PathBuf]) -> Result<IDataObject> {
    let pidls = paths
        .iter()
        .map(|p| Pidl::parse(p))
        .collect::<Result<Vec<_>>>()?;
    let ids: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| p.0.cast_const()).collect();
    unsafe {
        SHCreateShellItemArrayFromIDLists(&ids)?.BindToHandler(None::<&IBindCtx>, &BHID_DataObject)
    }
}

/// 資料物件裡的檔案路徑；不是檔案（例如拖曳文字）時為空。
fn files_in(data: &IDataObject) -> Vec<PathBuf> {
    let format = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    unsafe {
        let Ok(mut medium) = data.GetData(&format) else {
            return Vec::new();
        };
        let paths = paths_of(HDROP(medium.u.hGlobal.0));
        ReleaseStgMedium(&mut medium);
        paths
    }
}

#[implement(IDropTarget)]
struct Target {
    window: HWND,
    ctx: egui::Context,
    /// 顯示拖曳中的縮圖。
    helper: Option<IDropTargetHelper>,
    paths: RefCell<Vec<PathBuf>>,
}

fn keys(state: MODIFIERKEYS_FLAGS) -> Keys {
    Keys {
        ctrl: state.0 & MK_CONTROL.0 != 0,
        shift: state.0 & MK_SHIFT.0 != 0,
    }
}

impl Target {
    /// 螢幕座標轉成 egui 的點座標。
    fn local(&self, point: &POINTL) -> Pos2 {
        let mut p = POINT {
            x: point.x,
            y: point.y,
        };
        unsafe {
            let _ = ScreenToClient(self.window, &mut p);
        }
        let scale = self.ctx.pixels_per_point();
        pos2(p.x as f32 / scale, p.y as f32 / scale)
    }

    fn effect(effect: Option<Effect>, allowed: DROPEFFECT) -> DROPEFFECT {
        let wanted = match effect {
            Some(Effect::Move) => DROPEFFECT_MOVE,
            Some(Effect::Copy) => DROPEFFECT_COPY,
            Some(Effect::Link) => DROPEFFECT_LINK,
            None => return DROPEFFECT_NONE,
        };
        if allowed.0 & wanted.0 != 0 {
            wanted
        } else {
            DROPEFFECT_NONE
        }
    }

    fn over(&self, state: MODIFIERKEYS_FLAGS, point: &POINTL, effect: *mut DROPEFFECT) {
        // 右鍵拖曳在檔案總管中會跳出選單，這裡不支援，避免默默搬移檔案
        let moving = if state.0 & MK_RBUTTON.0 != 0 {
            dnd::leave();
            None
        } else {
            dnd::hover(self.local(point), &self.paths.borrow(), keys(state))
        };
        // SAFETY: OLE 保證指標有效
        unsafe { *effect = Self::effect(moving, *effect) };
        self.ctx.request_repaint();
    }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<'_, IDataObject>,
        state: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let data = data.ok()?;
        *self.paths.borrow_mut() = files_in(data);
        self.over(state, point, effect);
        if let Some(helper) = &self.helper {
            let p = POINT {
                x: point.x,
                y: point.y,
            };
            unsafe {
                let _ = helper.DragEnter(self.window, data, &p, *effect);
            }
        }
        Ok(())
    }

    fn DragOver(
        &self,
        state: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        self.over(state, point, effect);
        if let Some(helper) = &self.helper {
            let p = POINT {
                x: point.x,
                y: point.y,
            };
            unsafe {
                let _ = helper.DragOver(&p, *effect);
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        self.paths.borrow_mut().clear();
        dnd::leave();
        if let Some(helper) = &self.helper {
            unsafe {
                let _ = helper.DragLeave();
            }
        }
        self.ctx.request_repaint();
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<'_, IDataObject>,
        state: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let data = data.ok()?;
        let paths = self.paths.take();
        // 放開時按鍵狀態已不含滑鼠按鍵，以 DragOver 最後回報的效果判斷是否允許
        let moving = dnd::drop_at(self.local(point), paths, keys(state));
        unsafe { *effect = Target::effect(moving, *effect) };
        if let Some(helper) = &self.helper {
            let p = POINT {
                x: point.x,
                y: point.y,
            };
            unsafe {
                let _ = helper.Drop(data, &p, *effect);
            }
        }
        // 搬移由本程式自己完成，告訴來源不需要刪除原檔
        if moving == Some(Effect::Move) {
            unsafe { *effect = DROPEFFECT_NONE };
        }
        self.ctx.request_repaint();
        Ok(())
    }
}
