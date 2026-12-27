//! 退出 USB 磁碟：透過 UDisks2 卸載並切斷電源。沒有 UDisks2 的系統不提供。

use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

use crate::i18n::t;

const SERVICE: &str = "org.freedesktop.UDisks2";
const BLOCK: &str = "org.freedesktop.UDisks2.Block";
const DRIVE: &str = "org.freedesktop.UDisks2.Drive";
const ENCRYPTED: &str = "org.freedesktop.UDisks2.Encrypted";
const FILESYSTEM: &str = "org.freedesktop.UDisks2.Filesystem";
/// 磁碟忙碌時重試幾次；mfm 自己也可能剛好在讀取。
const RETRIES: usize = 5;
const RETRY_DELAY: Duration = Duration::from_millis(400);

type Properties = HashMap<String, OwnedValue>;
type Objects = HashMap<OwnedObjectPath, HashMap<String, Properties>>;

fn bus() -> zbus::Result<&'static Connection> {
    static BUS: OnceLock<Connection> = OnceLock::new();
    if let Some(bus) = BUS.get() {
        return Ok(bus);
    }
    let bus = Connection::system()?;
    Ok(BUS.get_or_init(|| bus))
}

fn objects() -> zbus::Result<Objects> {
    let manager = Proxy::new(
        bus()?,
        SERVICE,
        "/org/freedesktop/UDisks2",
        "org.freedesktop.DBus.ObjectManager",
    )?;
    manager.call("GetManagedObjects", &())
}

fn flag(properties: &Properties, name: &str) -> bool {
    let value = properties.get(name);
    value.is_some_and(|v| v.downcast_ref::<bool>().unwrap_or(false))
}

fn text(properties: &Properties, name: &str) -> String {
    let value = properties.get(name);
    value
        .and_then(|v| v.downcast_ref::<String>().ok())
        .unwrap_or_default()
}

/// 指向另一個物件的屬性；`/` 表示沒有。
fn link(properties: &Properties, name: &str) -> Option<String> {
    let value = properties.get(name)?;
    let path = value.downcast_ref::<ObjectPath>().ok()?;
    (path.as_str() != "/").then(|| path.as_str().to_owned())
}

/// 掛載位置是以 NUL 結尾的位元組。
fn mount_points(filesystem: &Properties) -> Vec<PathBuf> {
    let Some(value) = filesystem.get("MountPoints") else {
        return Vec::new();
    };
    let points = value
        .try_clone()
        .ok()
        .and_then(|v| Vec::<Vec<u8>>::try_from(v).ok());
    points
        .unwrap_or_default()
        .iter()
        .map(|bytes| {
            let bytes = bytes.strip_suffix(b"\0").unwrap_or(bytes);
            PathBuf::from(OsStr::from_bytes(bytes))
        })
        .collect()
}

fn properties<'a>(objects: &'a Objects, path: &str, interface: &str) -> Option<&'a Properties> {
    let (_, interfaces) = objects.iter().find(|(p, _)| p.as_str() == path)?;
    interfaces.get(interface)
}

/// 分割區所在的磁碟；加密的磁碟要從解鎖後的裝置找回原本的分割區。
fn drive_of(objects: &Objects, block: &Properties) -> Option<String> {
    link(block, "Drive").or_else(|| {
        let backing = link(block, "CryptoBackingDevice")?;
        link(properties(objects, &backing, BLOCK)?, "Drive")
    })
}

/// 掛載在 `mount` 的磁碟；系統磁碟與不能移除的磁碟回傳 `None`。
fn removable_drive(objects: &Objects, mount: &Path) -> Option<String> {
    let block = objects.values().find_map(|interfaces| {
        let mounted = mount_points(interfaces.get(FILESYSTEM)?);
        mounted.iter().any(|p| p == mount).then_some(())?;
        interfaces.get(BLOCK)
    })?;
    let path = drive_of(objects, block)?;
    let drive = properties(objects, &path, DRIVE)?;
    let external = matches!(
        text(drive, "ConnectionBus").as_str(),
        "usb" | "sdio" | "ieee1394"
    );
    let removable = external || flag(drive, "MediaRemovable") || flag(drive, "Ejectable");
    (removable && !flag(block, "HintSystem")).then_some(path)
}

pub fn can_eject(mount: &Path) -> bool {
    mount != Path::new("/")
        && objects().is_ok_and(|objects| removable_drive(&objects, mount).is_some())
}

fn call(path: &str, interface: &str, method: &str) -> zbus::Result<()> {
    let options: HashMap<&str, Value> = HashMap::new();
    Proxy::new(bus()?, SERVICE, path, interface)?.call_method(method, &(options,))?;
    Ok(())
}

fn is_busy(error: &zbus::Error) -> bool {
    matches!(error, zbus::Error::MethodError(name, ..) if name.ends_with(".DeviceBusy"))
}

fn describe(error: &zbus::Error) -> String {
    match error {
        _ if is_busy(error) => {
            t("有程式還在使用這個磁碟。請關閉磁碟裡的檔案，再試一次。").to_owned()
        }
        zbus::Error::MethodError(_, Some(detail), _) => detail.clone(),
        _ => error.to_string(),
    }
}

fn unmount(path: &str) -> zbus::Result<()> {
    for _ in 1..RETRIES {
        match call(path, FILESYSTEM, "Unmount") {
            Err(error) if is_busy(&error) => std::thread::sleep(RETRY_DELAY),
            result => return result,
        }
    }
    call(path, FILESYSTEM, "Unmount")
}

/// 卸載磁碟上的所有分割區，再切斷電源。
pub(in crate::platform) fn eject_drive(mount: &Path) -> Result<(), String> {
    let objects = objects().map_err(|e| describe(&e))?;
    let path = removable_drive(&objects, mount)
        .ok_or_else(|| t("找不到這個磁碟，可能已經退出。").to_owned())?;
    let on_drive: Vec<_> = objects
        .iter()
        .filter(|(_, interfaces)| {
            let block = interfaces.get(BLOCK);
            block.and_then(|b| drive_of(&objects, b)).as_ref() == Some(&path)
        })
        .collect();
    for (block, interfaces) in &on_drive {
        let mounted = interfaces.get(FILESYSTEM).map(mount_points);
        // 同一個分割區可能掛載在好幾個位置
        for _ in mounted.unwrap_or_default() {
            unmount(block.as_str()).map_err(|e| describe(&e))?;
        }
    }
    for (block, interfaces) in &on_drive {
        let unlocked = interfaces
            .get(ENCRYPTED)
            .is_some_and(|e| link(e, "CleartextDevice").is_some());
        if unlocked {
            call(block.as_str(), ENCRYPTED, "Lock").map_err(|e| describe(&e))?;
        }
    }
    // 到這裡資料都寫完了，可以安全移除；後面的步驟有些裝置不支援，失敗也沒關係
    let Some(drive) = properties(&objects, &path, DRIVE) else {
        return Ok(());
    };
    // 多槽讀卡機的其他插槽可能還在用，不能整台斷電
    let sibling = text(drive, "SiblingId");
    let alone = sibling.is_empty()
        || !objects.iter().any(|(other, interfaces)| {
            let other_drive = interfaces.get(DRIVE);
            other.as_str() != path && other_drive.is_some_and(|d| text(d, "SiblingId") == sibling)
        });
    let powered_off = alone && flag(drive, "CanPowerOff") && call(&path, DRIVE, "PowerOff").is_ok();
    if !powered_off && flag(drive, "Ejectable") {
        let _ = call(&path, DRIVE, "Eject");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(text: &str) -> OwnedValue {
        let path = OwnedObjectPath::try_from(text).unwrap();
        OwnedValue::try_from(Value::from(path)).unwrap()
    }

    fn mounted(at: &str) -> Properties {
        let mut bytes = at.as_bytes().to_vec();
        bytes.push(0);
        let points = OwnedValue::try_from(Value::from(vec![bytes])).unwrap();
        HashMap::from([("MountPoints".to_owned(), points)])
    }

    fn drive(bus: &str) -> HashMap<String, Properties> {
        let bus = OwnedValue::try_from(Value::from(bus)).unwrap();
        HashMap::from([(
            DRIVE.to_owned(),
            HashMap::from([("ConnectionBus".to_owned(), bus)]),
        )])
    }

    #[test]
    fn only_removable_disks_can_be_ejected() {
        let block = |link: &str, target: &str, mount: &str| {
            HashMap::from([
                (
                    BLOCK.to_owned(),
                    HashMap::from([(link.to_owned(), path(target))]),
                ),
                (FILESYSTEM.to_owned(), mounted(mount)),
            ])
        };
        let key = |text: &str| OwnedObjectPath::try_from(text).unwrap();
        let locked = HashMap::from([(
            BLOCK.to_owned(),
            HashMap::from([("Drive".to_owned(), path("/usb"))]),
        )]);
        let objects = Objects::from([
            (key("/usb"), drive("usb")),
            (key("/disk"), drive("")),
            (key("/sda1"), block("Drive", "/disk", "/data")),
            (key("/sdb1"), block("Drive", "/usb", "/media/me/MY USB")),
            (key("/sdb2"), locked),
            // 解鎖後的加密分割區
            (
                key("/dm0"),
                block("CryptoBackingDevice", "/sdb2", "/media/me/secret"),
            ),
            (key("/loop0"), block("Drive", "/", "/media/me/iso")),
        ]);
        let found = |mount: &str| removable_drive(&objects, Path::new(mount));
        assert_eq!(found("/media/me/MY USB").as_deref(), Some("/usb"));
        assert_eq!(found("/media/me/secret").as_deref(), Some("/usb"));
        assert_eq!(found("/data"), None);
        assert_eq!(found("/media/me/iso"), None);
        assert_eq!(found("/elsewhere"), None);
        assert!(!can_eject(Path::new("/")));
    }
}
