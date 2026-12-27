//! 磁碟的剩餘空間，以及退出 USB 磁碟。

use std::path::{Component, Path, Prefix};
use std::time::Duration;

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Child, CM_Get_Parent, CM_Get_Sibling, CM_Request_Device_EjectW, CR_SUCCESS,
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO, PNP_VETO_TYPE, PNP_VetoOutstandingOpen,
    PNP_VetoPendingClose, PNP_VetoWindowsApp, PNP_VetoWindowsService, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA, SetupDiDestroyDeviceInfoList,
    SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
};
use windows::Win32::Foundation::{
    ERROR_NO_MEDIA_IN_DRIVE, ERROR_NOT_READY, GENERIC_READ, GENERIC_WRITE, HANDLE,
};
use windows::Win32::Storage::FileSystem::{
    BusTypeUsb, CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
    FILE_SHARE_WRITE, GetDiskFreeSpaceExW, GetDriveTypeW, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME, GUID_DEVINTERFACE_DISK, IOCTL_STORAGE_CHECK_VERIFY2,
    IOCTL_STORAGE_EJECT_MEDIA, IOCTL_STORAGE_GET_DEVICE_NUMBER, IOCTL_STORAGE_QUERY_PROPERTY,
    PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR, STORAGE_DEVICE_NUMBER,
    STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
};
use windows::Win32::System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE};
use windows::core::{Owned, PCWSTR, Result};

use super::wide;
use crate::i18n::{fill, t};
use crate::platform::Space;

/// 磁碟忙碌時重試幾次；mfm 自己也可能剛好在讀取。
const RETRIES: usize = 6;
const RETRY_DELAY: Duration = Duration::from_millis(400);

/// `path` 所在磁碟的空間；也適用於網路上的共用資料夾。
pub fn space(path: &Path) -> Option<Space> {
    // 網路路徑的結尾一定要有反斜線
    let folder = wide(&path.join(""));
    let mut space = Space { free: 0, total: 0 };
    unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(folder.as_ptr()),
            Some(&mut space.free),
            Some(&mut space.total),
            None,
        )
    }
    .ok()?;
    (space.total > 0).then_some(space)
}

/// 路徑所在的磁碟代號。
pub(super) fn letter(path: &Path) -> Option<char> {
    match path.components().next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                Some(char::from(letter.to_ascii_uppercase()))
            }
            _ => None,
        },
        _ => None,
    }
}

fn drive_type(letter: char) -> u32 {
    let root = wide(Path::new(&format!("{letter}:\\")));
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) }
}

fn open(name: &[u16], access: u32) -> Result<Owned<HANDLE>> {
    unsafe {
        let handle = CreateFileW(
            PCWSTR(name.as_ptr()),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )?;
        Ok(Owned::new(handle))
    }
}

fn open_volume(letter: char, access: u32) -> Result<Owned<HANDLE>> {
    open(&wide(Path::new(&format!(r"\\.\{letter}:"))), access)
}

fn control(device: HANDLE, code: u32) -> Result<()> {
    unsafe { DeviceIoControl(device, code, None, 0, None, 0, Some(&mut 0), None) }
}

/// 讀取裝置資訊。
fn query<I, O: Default>(device: HANDLE, code: u32, input: Option<&I>) -> Option<O> {
    let mut output = O::default();
    unsafe {
        DeviceIoControl(
            device,
            code,
            input.map(|i| std::ptr::from_ref(i).cast()),
            input.map_or(0, |_| size_of::<I>() as u32),
            Some((&raw mut output).cast()),
            size_of::<O>() as u32,
            Some(&mut 0),
            None,
        )
    }
    .ok()?;
    Some(output)
}

fn is_usb(letter: char) -> bool {
    let query_property = || {
        let volume = open_volume(letter, 0).ok()?;
        let input = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceProperty,
            QueryType: PropertyStandardQuery,
            ..Default::default()
        };
        query::<_, STORAGE_DEVICE_DESCRIPTOR>(*volume, IOCTL_STORAGE_QUERY_PROPERTY, Some(&input))
    };
    query_property().is_some_and(|d| d.BusType == BusTypeUsb)
}

pub fn can_eject(drive: &Path) -> bool {
    letter(drive).is_some_and(|letter| match drive_type(letter) {
        DRIVE_REMOVABLE => true,
        // 外接硬碟和內建硬碟的類型相同，要看接在哪裡
        DRIVE_FIXED => is_usb(letter),
        _ => false,
    })
}

/// 沒有媒體的抽取式磁碟：空的讀卡機插槽，或是媒體已經退出、裝置還接著。
pub(super) fn is_empty(letter: char) -> bool {
    if drive_type(letter) != DRIVE_REMOVABLE {
        return false;
    }
    // 其他錯誤（例如正在換媒體）不算，仍然列出
    let empty = [ERROR_NOT_READY, ERROR_NO_MEDIA_IN_DRIVE].map(|e| e.to_hresult());
    open_volume(letter, FILE_READ_ATTRIBUTES.0)
        .and_then(|volume| control(*volume, IOCTL_STORAGE_CHECK_VERIFY2))
        .is_err_and(|e| empty.contains(&e.code()))
}

fn device_number(device: HANDLE) -> Option<(u32, u32)> {
    let number: STORAGE_DEVICE_NUMBER =
        query(device, IOCTL_STORAGE_GET_DEVICE_NUMBER, None::<&()>)?;
    Some((number.DeviceType, number.DeviceNumber))
}

/// 系統的磁碟清單，用完要釋放。
struct Disks(HDEVINFO);

impl Drop for Disks {
    fn drop(&mut self) {
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

/// 磁碟代號對應的實體磁碟（裝置節點）。
pub(super) fn find_disk(letter: char) -> Option<u32> {
    let wanted = device_number(*open_volume(letter, 0).ok()?)?;
    unsafe {
        let disks = Disks(
            SetupDiGetClassDevsW(
                Some(&GUID_DEVINTERFACE_DISK),
                PCWSTR::null(),
                None,
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
            .ok()?,
        );
        for index in 0.. {
            let mut interface = SP_DEVICE_INTERFACE_DATA {
                cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                ..Default::default()
            };
            // 沒有更多磁碟時結束
            SetupDiEnumDeviceInterfaces(
                disks.0,
                None,
                &GUID_DEVINTERFACE_DISK,
                index,
                &mut interface,
            )
            .ok()?;
            let mut size = 0;
            let _ = SetupDiGetDeviceInterfaceDetailW(
                disks.0,
                &interface,
                None,
                0,
                Some(&mut size),
                None,
            );
            // 用 u32 陣列才會對齊
            let mut buffer = vec![0u32; (size as usize).div_ceil(4).max(2)];
            let detail: *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W = buffer.as_mut_ptr().cast();
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            let mut info = SP_DEVINFO_DATA {
                cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            let found = SetupDiGetDeviceInterfaceDetailW(
                disks.0,
                &interface,
                Some(detail),
                size,
                None,
                Some(&mut info),
            );
            if found.is_err() {
                continue;
            }
            let path = PCWSTR((&raw const (*detail).DevicePath).cast());
            let number = open(path.as_wide_with_nul(), 0)
                .ok()
                .and_then(|disk| device_number(*disk));
            if number == Some(wanted) {
                return Some(info.DevInst);
            }
        }
    }
    None
}

trait WithNul {
    /// 包含結尾的 NUL。
    unsafe fn as_wide_with_nul(&self) -> &[u16];
}

impl WithNul for PCWSTR {
    unsafe fn as_wide_with_nul(&self) -> &[u16] {
        // SAFETY: 由呼叫端保證是以 NUL 結尾的有效字串
        unsafe { std::slice::from_raw_parts(self.0, self.len() + 1) }
    }
}

/// 磁碟所屬的 USB 裝置，以及上面是不是還有別的磁碟（例如多槽讀卡機）。
fn usb_device(disk: u32) -> Option<(u32, bool)> {
    let (mut device, mut first, mut second) = (0, 0, 0);
    unsafe {
        if CM_Get_Parent(&mut device, disk, 0) != CR_SUCCESS {
            return None;
        }
        let shared = CM_Get_Child(&mut first, device, 0) == CR_SUCCESS
            && CM_Get_Sibling(&mut second, first, 0) == CR_SUCCESS;
        Some((device, shared))
    }
}

fn busy() -> String {
    t("有程式還在使用這個磁碟。請關閉磁碟裡的檔案，再試一次。").to_owned()
}

/// 退出整個磁碟，包括其他分割區；只能從背景執行緒呼叫。
///
/// 開著這個磁碟的 mfm 視窗（包括自己）會收到系統通知並放開，見 [`super::removal`]。
pub(in crate::platform) fn eject_drive(drive: &Path) -> std::result::Result<(), String> {
    let gone = || t("找不到這個磁碟，可能已經退出。").to_owned();
    let letter = letter(drive).ok_or_else(gone)?;
    let removable = drive_type(letter) == DRIVE_REMOVABLE;
    if is_usb(letter) {
        let (device, shared) = find_disk(letter).and_then(usb_device).ok_or_else(gone)?;
        // 只退出記憶卡，讀卡機留著，之後才能再插卡
        if !(shared && removable) {
            return remove_device(device);
        }
    }
    eject_media(letter)
}

/// 和工作列的「安全地移除硬體」相同。
fn remove_device(device: u32) -> std::result::Result<(), String> {
    let mut reason = String::new();
    for attempt in 0..RETRIES {
        if attempt > 0 {
            std::thread::sleep(RETRY_DELAY);
        }
        let mut veto = PNP_VETO_TYPE::default();
        let mut name = [0u16; 260];
        // 傳入 `veto` 時系統不會自己顯示訊息
        let result =
            unsafe { CM_Request_Device_EjectW(device, Some(&mut veto), Some(&mut name), 0) };
        if result == CR_SUCCESS && veto == PNP_VETO_TYPE::default() {
            return Ok(());
        }
        let length = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        let name = String::from_utf16_lossy(&name[..length]);
        let by_program = [PNP_VetoWindowsApp, PNP_VetoWindowsService].contains(&veto);
        if by_program || [PNP_VetoOutstandingOpen, PNP_VetoPendingClose].contains(&veto) {
            reason = busy();
        } else {
            let code = format!("{}-{}", result.0, veto.0);
            reason = fill("Windows 不允許退出這個磁碟（{code}）。", &[("code", code)]);
        }
        // 其他情況的名稱是裝置代號，看了也沒有幫助
        if by_program && !name.is_empty() {
            reason += "\n";
            reason += &fill("使用中的程式：{name}", &[("name", name)]);
        }
    }
    Err(reason)
}

/// 獨占磁碟，之後才能卸載；回傳的磁碟關閉時解除。
pub(super) fn lock_volume(letter: char) -> std::result::Result<Owned<HANDLE>, String> {
    let volume = open_volume(letter, GENERIC_READ.0 | GENERIC_WRITE.0).map_err(|e| e.message())?;
    for attempt in 0..RETRIES {
        if attempt > 0 {
            std::thread::sleep(RETRY_DELAY);
        }
        if control(*volume, FSCTL_LOCK_VOLUME).is_ok() {
            return Ok(volume);
        }
    }
    Err(busy())
}

/// 只退出媒體，例如讀卡機裡的記憶卡。
fn eject_media(letter: char) -> std::result::Result<(), String> {
    let volume = lock_volume(letter)?;
    control(*volume, FSCTL_DISMOUNT_VOLUME)
        .and_then(|()| control(*volume, IOCTL_STORAGE_EJECT_MEDIA))
        .map_err(|e| e.message())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system_drive() -> std::path::PathBuf {
        let windows = std::env::var_os("SystemRoot").unwrap();
        Path::new(&windows).ancestors().last().unwrap().into()
    }

    #[test]
    fn system_drive_has_space_but_cannot_be_ejected() {
        let drive = system_drive();
        let space = space(&drive).unwrap();
        assert!(space.free > 0 && space.free < space.total);
        assert_eq!(
            super::space(&drive.join("Windows")).unwrap().total,
            space.total
        );
        assert!(!can_eject(&drive));
        assert_eq!(super::space(Path::new(r"C:\no\such\folder")), None);
    }

    #[test]
    fn finds_the_disk_behind_a_letter() {
        let letter = letter(&system_drive()).unwrap();
        let disk = find_disk(letter).unwrap();
        assert!(usb_device(disk).is_some());
        assert!(!is_usb(letter));
        assert!(!is_empty(letter));
        assert!(super::super::drives().contains(&system_drive()));
    }
}
