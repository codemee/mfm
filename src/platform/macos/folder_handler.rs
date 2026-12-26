//! 其他程式的「在 Finder 中顯示」改用 mfm。
//!
//! 系統讀取全域偏好設定的 `NSFileViewer` 決定由誰顯示檔案，改了立即生效；
//! 指定的程式不在了就自動回到 Finder。直接開啟資料夾一律由 Finder 處理，
//! `LSSetDefaultRoleHandlerForContentType` 對 `public.folder` 只會回報錯誤。

use objc2_core_foundation::{
    CFPreferencesCopyValue, CFPreferencesSetValue, CFPreferencesSynchronize, CFRetained, CFString,
    kCFPreferencesAnyApplication, kCFPreferencesAnyHost, kCFPreferencesCurrentUser,
};
use objc2_foundation::NSBundle;

use crate::i18n::t;

const VIEWER: &str = "NSFileViewer";
const FINDER: &str = "com.apple.finder";
/// 接手之前的設定，存在 mfm 自己的偏好設定裡。
const PREVIOUS: &str = "PreviousFileViewer";

/// mfm 的識別碼；不是從 `.app` 執行時系統找不到它，回傳 `None`。
fn bundle_id() -> Option<String> {
    let bundle = NSBundle::mainBundle();
    if !bundle.bundlePath().to_string().ends_with(".app") {
        return None;
    }
    Some(bundle.bundleIdentifier()?.to_string())
}

/// 全部程式共用的設定。
fn global() -> &'static CFString {
    // SAFETY: 系統提供的常數
    unsafe { kCFPreferencesAnyApplication }
}

fn read(domain: &CFString, key: &str) -> Option<String> {
    // SAFETY: 系統提供的常數
    let (user, host) = unsafe { (kCFPreferencesCurrentUser, kCFPreferencesAnyHost) };
    let value = CFPreferencesCopyValue(&CFString::from_str(key), domain, user, host)?;
    Some(value.downcast_ref::<CFString>()?.to_string())
}

/// `None` 刪除設定；回傳是否成功。
fn write(domain: &CFString, key: &str, value: Option<&str>) -> bool {
    let value: Option<CFRetained<CFString>> = value.map(CFString::from_str);
    // SAFETY: 系統提供的常數，值是字串
    unsafe {
        let (user, host) = (kCFPreferencesCurrentUser, kCFPreferencesAnyHost);
        CFPreferencesSetValue(
            &CFString::from_str(key),
            value.as_ref().map(|value| value.as_ref()),
            domain,
            user,
            host,
        );
        CFPreferencesSynchronize(domain, user, host)
    }
}

pub fn opens_folders() -> Option<bool> {
    let id = bundle_id()?;
    Some(is_viewer(read(global(), VIEWER).as_deref(), &id))
}

/// 系統不分大小寫比對識別碼。
fn is_viewer(viewer: Option<&str>, id: &str) -> bool {
    viewer.is_some_and(|viewer| viewer.eq_ignore_ascii_case(id))
}

pub fn set_opens_folders(on: bool) -> Result<(), String> {
    let Some(id) = bundle_id() else {
        return Ok(());
    };
    let viewer = read(global(), VIEWER);
    if is_viewer(viewer.as_deref(), &id) == on {
        return Ok(());
    }
    let own = CFString::from_str(&id);
    let done = if on {
        // 下載後沒搬動就執行時，系統會從暫時的位置啟動，之後就找不到
        if translocated(&NSBundle::mainBundle().bundlePath().to_string()) {
            return Err(t("請先把 mfm 移到「應用程式」資料夾，再重新打開").to_owned());
        }
        write(&own, PREVIOUS, viewer.as_deref()) && write(global(), VIEWER, Some(&id))
    } else {
        let previous = read(&own, PREVIOUS);
        // 不能只刪除設定：執行中的程式不會發現它不見了，會繼續交給 mfm
        let viewer = previous.as_deref().unwrap_or(FINDER);
        write(global(), VIEWER, Some(viewer)) && write(&own, PREVIOUS, None)
    };
    if done {
        Ok(())
    } else {
        Err(t("無法變更「在 Finder 中顯示」使用的程式").to_owned())
    }
}

fn translocated(bundle: &str) -> bool {
    bundle.contains("/AppTranslocation/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_its_own_setting() {
        let id = "io.github.codemee.mfm";
        assert!(is_viewer(Some("io.github.Codemee.mfm"), id));
        assert!(!is_viewer(Some("com.example.other"), id));
        assert!(!is_viewer(None, id));
    }

    #[test]
    fn notices_a_temporary_location() {
        assert!(translocated(
            "/private/var/folders/x/T/AppTranslocation/1-2/d/mfm.app"
        ));
        assert!(!translocated("/Applications/mfm.app"));
    }
}
