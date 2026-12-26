//! 右鍵功能表。Finder 的功能表無法嵌入其他程式，用 `NSMenu` 做出相近的項目；
//! 「分享」與「服務」的內容由系統提供。

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSApplication, NSEvent, NSEventModifierFlags, NSMenu, NSMenuItem, NSModalResponseOK,
    NSOpenPanel, NSPasteboard, NSPasteboardTypeString, NSPerformService, NSRunningApplication,
    NSSharingServicePicker, NSWorkspace, NSWorkspaceOpenConfiguration,
};
use objc2_foundation::{NSArray, NSError, NSFileManager, NSPoint, NSString, NSURL};
use objc2_uniform_type_identifiers::UTTypeApplication;

use super::main_loop::on_main;
use super::transfer::display_name;
use super::{clipboard, dialogs, file_url, icons, responder};
use crate::i18n::{fill, t};
use crate::platform::{self, MenuTarget, fileops};

/// 功能表結束時呼叫；參數為 `true` 表示使用者選了「重新命名」，由清單自己處理。
type Done = Box<dyn FnOnce(bool) + Send>;

#[derive(Clone)]
enum Command {
    Open,
    OpenWith(PathBuf),
    OpenWithOther,
    Reveal,
    Terminal,
    QuickLook,
    Info,
    Rename,
    Copy,
    Cut,
    Paste,
    CopyPath,
    Compress,
    NewFolder,
    Trash,
    DeletePermanently,
}

struct State {
    /// 選取的項目；空白處的功能表為資料夾本身。
    paths: Vec<PathBuf>,
    commands: RefCell<Vec<Command>>,
    done: Cell<Option<Done>>,
    /// 分享選單顯示期間要保留。
    picker: RefCell<Option<Retained<NSSharingServicePicker>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = State]
    struct Handler;

    impl Handler {
        #[unsafe(method(choose:))]
        fn choose(&self, sender: &NSMenuItem) {
            let command = usize::try_from(sender.tag())
                .ok()
                .and_then(|i| self.ivars().commands.borrow().get(i).cloned());
            if let Some(command) = command {
                self.perform(command);
            }
        }
    }
);

thread_local! {
    /// 功能表項目不保留 target，留到下一次開啟功能表為止。
    static CURRENT: RefCell<Option<Retained<Handler>>> = const { RefCell::new(None) };
}

impl Handler {
    fn perform(&self, command: Command) {
        let paths = self.ivars().paths.clone();
        let Some(done) = self.ivars().done.take() else {
            return;
        };
        let mtm = self.mtm();
        // 交給背景執行的操作，完成時才通知介面
        let finished = |done: Done| Box::new(move || done(false)) as Box<dyn FnOnce() + Send>;
        match command {
            Command::Rename => return done(true),
            Command::Trash => return platform::delete(paths, false, finished(done)),
            Command::DeletePermanently => return platform::delete(paths, true, finished(done)),
            Command::Compress => return fileops::compress(paths, finished(done)),
            Command::NewFolder => return fileops::new_folder(paths, finished(done)),
            Command::Paste => {
                if let (Some((sources, cut)), Some(folder)) =
                    (super::clipboard_get(), paths.into_iter().next())
                {
                    if cut {
                        super::clipboard_clear();
                    }
                    return platform::transfer(sources, folder, cut, finished(done));
                }
            }
            Command::Open => paths.iter().for_each(|p| super::open(p)),
            Command::OpenWith(app) => open_with(&paths, &app),
            Command::OpenWithOther => {
                if let Some(app) = choose_application(mtm) {
                    open_with(&paths, &app);
                }
            }
            Command::Reveal => {
                // 系統的功能會交給使用者選的程式，可能就是 mfm 自己
                if super::opens_folders() == Some(true) {
                    let failed = t("無法在 Finder 中顯示");
                    finder_service("Finder/Reveal", &paths, failed);
                } else {
                    NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&urls(&paths));
                }
            }
            Command::Terminal => {
                let terminal = NSWorkspace::sharedWorkspace()
                    .URLForApplicationWithBundleIdentifier(&NSString::from_str(
                        "com.apple.Terminal",
                    ))
                    .and_then(|url| url.to_file_path());
                if let Some(terminal) = terminal {
                    open_with(&paths, &terminal);
                }
            }
            Command::QuickLook => responder::quick_look(&paths, mtm),
            Command::Info => finder_service("Finder/Show Info", &paths, t("無法顯示資訊")),
            Command::Copy => {
                super::clipboard_set(&paths, false);
            }
            Command::Cut => {
                super::clipboard_set(&paths, true);
            }
            Command::CopyPath => {
                let text: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
                let board = NSPasteboard::generalPasteboard();
                board.clearContents();
                board.setString_forType(&NSString::from_str(&text.join("\n")), unsafe {
                    NSPasteboardTypeString
                });
            }
        }
        done(false);
    }
}

fn urls(paths: &[PathBuf]) -> Retained<NSArray<NSURL>> {
    let urls: Vec<_> = paths.iter().filter_map(|p| file_url(p)).collect();
    NSArray::from_retained_slice(&urls)
}

fn open_with(paths: &[PathBuf], app: &Path) {
    let Some(url) = file_url(app) else {
        return;
    };
    let name = display_name(app);
    let finished = RcBlock::new(
        move |_app: *mut NSRunningApplication, error: *mut NSError| {
            // SAFETY: 系統傳入的錯誤物件在回呼期間有效
            if let Some(error) = unsafe { error.as_ref() } {
                dialogs::message(
                    fill("無法用「{name}」打開", &[("name", name.clone())]),
                    error.localizedDescription().to_string(),
                );
            }
        },
    );
    NSWorkspace::sharedWorkspace().openURLs_withApplicationAtURL_configuration_completionHandler(
        &urls(paths),
        &url,
        &NSWorkspaceOpenConfiguration::configuration(),
        Some(&finished),
    );
}

/// 讓使用者自己挑應用程式。
fn choose_application(mtm: MainThreadMarker) -> Option<PathBuf> {
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setDirectoryURL(file_url(Path::new("/Applications")).as_deref());
    // SAFETY: 系統提供的常數
    panel.setAllowedContentTypes(&NSArray::from_slice(&[unsafe { UTTypeApplication }]));
    if panel.runModal() != NSModalResponseOK {
        return None;
    }
    panel.URLs().firstObject()?.to_file_path()
}

/// 使用 Finder 提供的服務，不需要自動化權限。`failed` 是沒有回應時的標題。
fn finder_service(name: &str, paths: &[PathBuf], failed: &str) {
    let board = NSPasteboard::pasteboardWithUniqueName();
    clipboard::write(&board, paths, false);
    if !NSPerformService(&NSString::from_str(name), Some(&board)) {
        dialogs::message(failed.to_owned(), t("Finder 沒有回應。").to_owned());
    }
}

/// 可以打開所有選取檔案的應用程式，預設的排第一，其餘依名稱排序。
fn applications(paths: &[PathBuf]) -> (Option<PathBuf>, Vec<(String, PathBuf)>) {
    /// 選取很多檔案時，只看前幾個就足以決定清單。
    const CHECKED: usize = 20;
    let workspace = NSWorkspace::sharedWorkspace();
    let candidates = |path: &PathBuf| -> Vec<PathBuf> {
        file_url(path)
            .map(|url| workspace.URLsForApplicationsToOpenURL(&url))
            .iter()
            .flat_map(|apps| apps.iter())
            .filter_map(|url| url.to_file_path())
            .collect()
    };
    let mut paths = paths.iter().take(CHECKED);
    let Some(first) = paths.next() else {
        return (None, Vec::new());
    };
    let default = file_url(first)
        .and_then(|url| workspace.URLForApplicationToOpenURL(&url))
        .and_then(|url| url.to_file_path());
    let mut apps = candidates(first);
    for path in paths {
        let others = candidates(path);
        apps.retain(|app| others.contains(app));
    }
    let default = default.filter(|d| apps.contains(d));
    let manager = NSFileManager::defaultManager();
    let mut named: Vec<(String, PathBuf)> = apps
        .into_iter()
        .filter_map(|app| {
            let name = manager.displayNameAtPath(&NSString::from_str(app.to_str()?));
            let name = name.to_string();
            Some((name.trim_end_matches(".app").to_owned(), app))
        })
        .collect();
    named.sort_by(|a, b| crate::fs::natural_cmp(&a.0, &b.0));
    // 同名的應用程式（裝了兩份）附上所在資料夾
    let names: Vec<String> = named.iter().map(|(name, _)| name.clone()).collect();
    for (name, app) in &mut named {
        if names.iter().filter(|n| *n == name).count() > 1
            && let Some(folder) = app.parent()
        {
            *name = format!("{name} — {}", folder.display());
        }
    }
    (default, named)
}

/// 組功能表用的小工具。
struct Builder<'a> {
    menu: Retained<NSMenu>,
    handler: &'a Handler,
    mtm: MainThreadMarker,
}

impl<'a> Builder<'a> {
    fn new(handler: &'a Handler, mtm: MainThreadMarker) -> Self {
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        Self { menu, handler, mtm }
    }

    fn add(&self, title: &str, command: Command) -> Retained<NSMenuItem> {
        let mut commands = self.handler.ivars().commands.borrow_mut();
        // SAFETY: `choose:` 由 Handler 實作
        let item = unsafe {
            let item = self.menu.addItemWithTitle_action_keyEquivalent(
                &NSString::from_str(title),
                Some(sel!(choose:)),
                &NSString::new(),
            );
            item.setTarget(Some(AsRef::<AnyObject>::as_ref(self.handler)));
            item
        };
        item.setTag(commands.len() as isize);
        commands.push(command);
        item
    }

    /// 同時顯示快捷鍵。
    fn add_key(&self, title: &str, command: Command, key: &str, option: bool) {
        let item = self.add(title, command);
        item.setKeyEquivalent(&NSString::from_str(key));
        let mut flags = NSEventModifierFlags::Command;
        if option {
            flags |= NSEventModifierFlags::Option;
        }
        item.setKeyEquivalentModifierMask(flags);
    }

    fn separator(&self) {
        self.menu.addItem(&NSMenuItem::separatorItem(self.mtm));
    }

    fn submenu(&self, title: &str, submenu: &NSMenu) {
        let item = NSMenuItem::new(self.mtm);
        item.setTitle(&NSString::from_str(title));
        self.menu.addItem(&item);
        item.setSubmenu(Some(submenu));
    }
}

/// 鍵盤的 delete 鍵。
const BACKSPACE: &str = "\u{8}";

fn application_menu(
    handler: &Handler,
    paths: &[PathBuf],
    mtm: MainThreadMarker,
) -> Retained<NSMenu> {
    let builder = Builder::new(handler, mtm);
    let (default, apps) = applications(paths);
    let add = |title: &str, app: &Path| {
        let item = builder.add(title, Command::OpenWith(app.to_path_buf()));
        item.setImage(icons::sized_icon(app, 16.0).as_deref());
    };
    if let Some((name, app)) = apps.iter().find(|(_, app)| Some(app) == default.as_ref()) {
        add(&fill("{name}（預設）", &[("name", name.clone())]), app);
        builder.separator();
    }
    let mut others = false;
    for (name, app) in apps.iter().filter(|(_, app)| Some(app) != default.as_ref()) {
        add(name, app);
        others = true;
    }
    if others {
        builder.separator();
    }
    builder.add(t("其他…"), Command::OpenWithOther);
    builder.menu
}

/// 由系統填入內容的「服務」子功能表。
fn services_menu(mtm: MainThreadMarker) -> Retained<NSMenu> {
    let menu = NSMenu::new(mtm);
    NSApplication::sharedApplication(mtm).setServicesMenu(Some(&menu));
    menu
}

fn item_menu(handler: &Handler, extended: bool, mtm: MainThreadMarker) -> Retained<NSMenu> {
    let paths = &handler.ivars().paths;
    let builder = Builder::new(handler, mtm);
    let folders = paths
        .iter()
        .any(|p| p.metadata().is_ok_and(|m| super::is_folder(p, &m)));
    if folders {
        // 雙擊就會在 mfm 裡打開，這裡提供 Finder
        builder.add(t("在 Finder 中打開"), Command::Open);
    } else {
        builder.add(t("打開"), Command::Open);
        builder.submenu(
            t("打開檔案的應用程式"),
            &application_menu(handler, paths, mtm),
        );
    }
    builder.add(t("在 Finder 中顯示"), Command::Reveal);
    if folders && paths.len() == 1 {
        builder.add(t("在終端機中打開"), Command::Terminal);
    }
    builder.separator();
    builder.add(t("快速查看"), Command::QuickLook);
    builder.add(t("取得資訊"), Command::Info);
    if paths.len() == 1 {
        builder.add(t("重新命名"), Command::Rename);
    }
    builder.separator();
    builder.add_key(t("拷貝"), Command::Copy, "c", false);
    builder.add_key(t("剪下"), Command::Cut, "x", false);
    builder.add(t("拷貝路徑"), Command::CopyPath);
    builder.separator();
    let title = match paths.as_slice() {
        [path] => fill("壓縮「{name}」", &[("name", display_name(path))]),
        _ => fill("壓縮 {count} 個項目", &[("count", paths.len().to_string())]),
    };
    builder.add(&title, Command::Compress);
    let items = urls(paths);
    // SAFETY: NSURL 是可以分享的型別
    let picker = unsafe {
        NSSharingServicePicker::initWithItems(
            NSSharingServicePicker::alloc(),
            items.cast_unchecked(),
        )
    };
    let share = picker.standardShareMenuItem(mtm);
    share.setTitle(&NSString::from_str(t("分享…")));
    builder.menu.addItem(&share);
    handler.ivars().picker.replace(Some(picker));
    builder.submenu(t("服務"), &services_menu(mtm));
    builder.separator();
    builder.add_key(t("移到垃圾桶"), Command::Trash, BACKSPACE, false);
    if extended {
        builder.add_key(t("永久刪除…"), Command::DeletePermanently, BACKSPACE, true);
    }
    builder.menu
}

fn background_menu(handler: &Handler, mtm: MainThreadMarker) -> Retained<NSMenu> {
    let builder = Builder::new(handler, mtm);
    builder.add(t("新增資料夾"), Command::NewFolder);
    if clipboard::has_files() {
        builder.add_key(t("貼上"), Command::Paste, "v", false);
    }
    builder.separator();
    builder.add(t("取得資訊"), Command::Info);
    builder.add(t("拷貝路徑"), Command::CopyPath);
    builder.separator();
    builder.add(t("在 Finder 中打開"), Command::Open);
    builder.add(t("在終端機中打開"), Command::Terminal);
    builder.submenu(t("服務"), &services_menu(mtm));
    builder.menu
}

fn run(target: MenuTarget, extended: bool, at: NSPoint, done: Done, mtm: MainThreadMarker) {
    let (paths, background) = match target {
        MenuTarget::Items(paths) => (paths, false),
        MenuTarget::Background(path) => (vec![path], true),
    };
    if paths.is_empty() {
        return done(false);
    }
    responder::set_service_paths(&paths);
    let handler = Handler::alloc(mtm).set_ivars(State {
        paths,
        commands: RefCell::default(),
        done: Cell::new(Some(done)),
        picker: RefCell::default(),
    });
    let handler: Retained<Handler> = unsafe { msg_send![super(handler), init] };
    let app = NSApplication::sharedApplication(mtm);
    let services = app.servicesMenu();
    let menu = if background {
        background_menu(&handler, mtm)
    } else {
        item_menu(&handler, extended, mtm)
    };
    CURRENT.set(Some(handler.clone()));
    // 沒有指定視圖時，位置是螢幕座標；這個呼叫到功能表關閉才返回
    menu.popUpMenuPositioningItem_atLocation_inView(None, at, None);
    app.setServicesMenu(services.as_deref());
    // 選取的動作可能在功能表關閉後才送達，下一輪再判斷是否為取消
    on_main(|_| {
        responder::set_service_paths(&[]);
        let done = CURRENT.with_borrow(|h| h.as_ref().and_then(|h| h.ivars().done.take()));
        if let Some(done) = done {
            done(false);
        }
    });
}

pub struct ContextMenu;

impl ContextMenu {
    pub fn new() -> Self {
        Self
    }

    /// 在滑鼠位置顯示。`extended` 為按住 Shift，多出永久刪除。
    pub fn show(&self, target: MenuTarget, extended: bool, done: Done) {
        let at = NSEvent::mouseLocation();
        on_main(move |mtm| run(target, extended, at, done, mtm));
    }
}
