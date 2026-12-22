use std::path::Path;

use windows::Win32::System::Com::{CoTaskMemFree, IBindCtx};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::SHParseDisplayName;
use windows::core::{PCWSTR, Result};

use super::wide;

/// 絕對 PIDL，離開範圍時釋放。
pub(super) struct Pidl(pub *mut ITEMIDLIST);

impl Pidl {
    pub fn parse(path: &Path) -> Result<Self> {
        let name = wide(path);
        let mut pidl = std::ptr::null_mut();
        unsafe {
            SHParseDisplayName(PCWSTR(name.as_ptr()), None::<&IBindCtx>, &mut pidl, 0, None)?;
        }
        Ok(Self(pidl))
    }
}

impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0 as *const _)) }
    }
}
