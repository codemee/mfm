//! 磁碟的剩餘空間，以及退出 USB 磁碟與磁碟映像檔。

use std::path::Path;
use std::sync::mpsc::channel;
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::{Retained, autoreleasepool};
use objc2_foundation::{
    NSError, NSFileManager, NSFileManagerUnmountOptions, NSNumber, NSURL, NSURLResourceKey,
    NSURLVolumeAvailableCapacityForImportantUsageKey, NSURLVolumeAvailableCapacityKey,
    NSURLVolumeIsEjectableKey, NSURLVolumeIsInternalKey, NSURLVolumeIsRemovableKey,
    NSURLVolumeTotalCapacityKey,
};

use super::file_url;
use crate::i18n::t;
use crate::platform::Space;

/// 磁碟忙碌時重試幾次；mfm 自己也可能剛好在讀取。
const RETRIES: usize = 4;
const RETRY_DELAY: Duration = Duration::from_millis(500);

/// 值是數字的磁碟屬性。
fn number(url: &NSURL, key: &NSURLResourceKey) -> Option<Retained<NSNumber>> {
    let mut value = None;
    // SAFETY: 只用在值為 NSNumber 的屬性，型別不符時 `downcast` 會失敗
    unsafe { url.getResourceValue_forKey_error(&mut value, key) }.ok()?;
    value?.downcast::<NSNumber>().ok()
}

/// `path` 所在磁碟的空間。
pub fn space(path: &Path) -> Option<Space> {
    autoreleasepool(|_| {
        let url = file_url(path)?;
        let bytes = |key| u64::try_from(number(&url, key)?.longLongValue()).ok();
        // SAFETY: 系統提供的常數
        let (total, purgeable, free) = unsafe {
            (
                bytes(NSURLVolumeTotalCapacityKey)?,
                bytes(NSURLVolumeAvailableCapacityForImportantUsageKey),
                bytes(NSURLVolumeAvailableCapacityKey),
            )
        };
        // Finder 顯示的剩餘空間包含系統可以自動清掉的部分；外接磁碟沒有這個值
        let free = purgeable.filter(|&b| b > 0).or(free)?;
        (total > 0).then_some(Space { free, total })
    })
}

pub fn can_eject(volume: &Path) -> bool {
    if volume == Path::new("/") {
        return false;
    }
    autoreleasepool(|_| {
        let Some(url) = file_url(volume) else {
            return false;
        };
        let flag = |key| number(&url, key).map(|n| n.boolValue());
        // SAFETY: 系統提供的常數
        unsafe {
            flag(NSURLVolumeIsEjectableKey) == Some(true)
                || flag(NSURLVolumeIsRemovableKey) == Some(true)
                // 網路磁碟沒有這個值
                || flag(NSURLVolumeIsInternalKey) == Some(false)
        }
    })
}

/// 退出整個磁碟，包括其他分割區；只能從背景執行緒呼叫。
pub(in crate::platform) fn eject_drive(volume: &Path) -> Result<(), String> {
    let mut result = unmount(volume);
    for _ in 1..RETRIES {
        if result.is_ok() || !volume.exists() {
            return Ok(());
        }
        std::thread::sleep(RETRY_DELAY);
        result = unmount(volume);
    }
    result
}

fn unmount(volume: &Path) -> Result<(), String> {
    let (tx, rx) = channel();
    autoreleasepool(|_| {
        let missing = || t("找不到這個磁碟，可能已經退出。").to_owned();
        let url = file_url(volume).ok_or_else(missing)?;
        let done = RcBlock::new(move |error: *mut NSError| {
            // SAFETY: 系統傳入的錯誤在回呼期間有效；沒有錯誤時是 nil
            let error = unsafe { error.as_ref() };
            let _ = tx.send(error.map(|e| e.localizedDescription().to_string()));
        });
        let options = NSFileManagerUnmountOptions::AllPartitionsAndEjectDisk
            | NSFileManagerUnmountOptions::WithoutUI;
        // SAFETY: 區塊擷取的 `Sender` 可以在其他執行緒使用
        unsafe {
            NSFileManager::defaultManager()
                .unmountVolumeAtURL_options_completionHandler(&url, options, &done);
        }
        Ok::<(), String>(())
    })?;
    match rx.recv() {
        Ok(Some(error)) => Err(error),
        Ok(None) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    #[test]
    fn startup_disk_has_space_but_cannot_be_ejected() {
        let space = space(Path::new("/")).unwrap();
        assert!(space.free > 0 && space.free < space.total);
        assert!(!can_eject(Path::new("/")));
    }

    /// 用磁碟映像檔代替 USB 磁碟，實際退出一次。
    #[test]
    fn ejects_a_disk_image() {
        let dir = std::env::temp_dir().join(format!("mfm-eject-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let image = dir.join("disk.dmg");
        let volume = dir.join("volume");
        let hdiutil = |args: &[&str]| {
            let status = Command::new("hdiutil").args(args).status().unwrap();
            assert!(status.success(), "hdiutil {args:?}");
        };
        let (image, mount) = (image.to_str().unwrap(), volume.to_str().unwrap());
        hdiutil(&[
            "create", "-size", "4m", "-fs", "HFS+", "-volname", "mfm", image,
        ]);
        hdiutil(&["attach", image, "-nobrowse", "-mountpoint", mount]);
        std::fs::write(volume.join("a.txt"), "abc").unwrap();
        assert!(space(&volume).unwrap().total <= 4 << 20);
        assert!(can_eject(&volume));
        eject_drive(&volume).unwrap();
        assert!(!volume.join("a.txt").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
