//! 右鍵功能表。Linux 沒有各桌面通用的檔案功能表，畫在 mfm 的介面裡。
//!
//! [`ContextMenu::show`] 記下要顯示的功能表，每一幀由 [`show_menu`] 畫出來。

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Mutex, MutexGuard};

use eframe::egui::{self, Button, Popup, PopupKind, TextureHandle, Ui};

use super::launch::{self, Application};
use super::{Pixels, clipboard, icons};
use crate::i18n::{fill, t};
use crate::platform::{self, MenuTarget, Shortcut, fileops, hint, transfer::display_name};

type Done = Box<dyn FnOnce(bool) + Send>;

#[derive(Clone)]
enum Command {
    Open,
    OpenWith(Application),
    OpenWithOther,
    Browse,
    Reveal,
    Terminal,
    Properties,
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

/// 可以打開檔案的應用程式；第一個是不是預設。
struct Applications {
    items: Vec<(Application, Option<TextureHandle>)>,
    has_default: bool,
}

type Found = (Vec<(Application, Option<Pixels>)>, bool);

struct Menu {
    number: u64,
    /// 選取的項目；空白處的功能表為資料夾本身。
    paths: Vec<PathBuf>,
    background: bool,
    /// 選取的項目裡有資料夾。
    folders: bool,
    extended: bool,
    can_paste: bool,
    at: Option<egui::Pos2>,
    loading: Receiver<Found>,
    applications: Option<Applications>,
    done: Done,
}

static MENU: Mutex<Option<Menu>> = Mutex::new(None);

fn menu() -> MutexGuard<'static, Option<Menu>> {
    MENU.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct ContextMenu;

impl ContextMenu {
    pub fn new() -> Self {
        Self
    }

    /// 在滑鼠位置顯示。`extended` 為按住 Shift，多出永久刪除。
    pub fn show(&self, target: MenuTarget, extended: bool, done: Done) {
        let (paths, background) = match target {
            MenuTarget::Items(paths) => (paths, false),
            MenuTarget::Background(path) => (vec![path], true),
        };
        if paths.is_empty() {
            return done(false);
        }
        let folders = background || paths.iter().any(|p| p.is_dir());
        let (tx, loading) = channel();
        if !folders {
            let paths = paths.clone();
            // 要讀取很多設定檔，不能擋住畫面
            std::thread::spawn(move || {
                let (apps, has_default) = launch::applications(&paths);
                let apps = apps.into_iter().map(|app| {
                    let icon = app.icon.as_ref();
                    let icon = icon.and_then(|icon| icons::application(icon, 32));
                    (app, icon)
                });
                let _ = tx.send((apps.collect(), has_default));
            });
        }
        let mut current = menu();
        let number = current.as_ref().map_or(0, |m| m.number) + 1;
        let previous = current.replace(Menu {
            number,
            paths,
            background,
            folders,
            extended,
            can_paste: background && clipboard::has_files(),
            at: None,
            loading,
            applications: None,
            done,
        });
        drop(current);
        if let Some(previous) = previous {
            (previous.done)(false);
        }
    }
}

/// 功能表開著的時候，按鍵不當成快捷鍵。
pub fn menu_open() -> bool {
    menu().is_some()
}

/// 每一幀在其他介面之後呼叫。
pub fn show_menu(ctx: &egui::Context) {
    let mut current = menu();
    let Some(menu) = current.as_mut() else {
        return;
    };
    let pointer = ctx
        .pointer_latest_pos()
        .unwrap_or(ctx.content_rect().center());
    let at = *menu.at.get_or_insert(pointer);
    if let Ok((apps, has_default)) = menu.loading.try_recv() {
        let apps = apps.into_iter().map(|(app, icon)| {
            let icon = icon.and_then(|pixels| crate::views::texture(ctx, pixels));
            (app, icon)
        });
        menu.applications = Some(Applications {
            items: apps.collect(),
            has_default,
        });
    }
    let mut open = true;
    let mut chosen = None;
    let id = egui::Id::unique(("context-menu", menu.number));
    Popup::new(id, ctx.clone(), at, egui::LayerId::background())
        .kind(PopupKind::Menu)
        .layout(egui::Layout::top_down_justified(egui::Align::Min))
        .style(egui::containers::menu::menu_style)
        .gap(0.0)
        .open_bool(&mut open)
        .show(|ui| {
            // 視窗很矮時可以捲動
            let height = ui.ctx().content_rect().height() - 24.0;
            egui::ScrollArea::vertical()
                .max_height(height)
                .show(ui, |ui| {
                    if menu.background {
                        background_menu(ui, menu, &mut chosen);
                    } else {
                        item_menu(ui, menu, &mut chosen);
                    }
                });
        });
    if chosen.is_none() && open {
        return;
    }
    let menu = current.take();
    drop(current);
    if let Some(menu) = menu {
        match chosen {
            Some(command) => perform(ctx, command, menu.paths, menu.done),
            None => (menu.done)(false),
        }
    }
    ctx.request_repaint();
}

/// 一個項目；`shortcut` 是同功能的快捷鍵。
fn item(
    ui: &mut Ui,
    chosen: &mut Option<Command>,
    title: &str,
    shortcut: Option<Shortcut>,
    command: Command,
) {
    let mut button = Button::new(title);
    if let Some(shortcut) = shortcut {
        button = button.shortcut_text(hint(shortcut));
    }
    if ui.add(button).clicked() {
        *chosen = Some(command);
        ui.close();
    }
}

fn item_menu(ui: &mut Ui, menu: &Menu, chosen: &mut Option<Command>) {
    let mut add = |ui: &mut Ui, title: &str, shortcut, command| {
        item(ui, chosen, title, shortcut, command);
    };
    let single = menu.paths.len() == 1;
    if menu.folders {
        // 雙擊就會在 mfm 裡打開，這裡提供系統的檔案管理員
        add(ui, t("在系統檔案管理員中打開"), None, Command::Browse);
    } else {
        add(ui, t("打開"), None, Command::Open);
        let mut picked = None;
        ui.menu_button(t("打開檔案的應用程式"), |ui| {
            application_menu(ui, menu.applications.as_ref(), single, &mut picked);
        });
        if picked.is_some() {
            *chosen = picked;
            ui.close();
            return;
        }
    }
    let mut add = |ui: &mut Ui, title: &str, shortcut, command| {
        item(ui, chosen, title, shortcut, command);
    };
    add(ui, t("在系統檔案管理員中顯示"), None, Command::Reveal);
    if menu.folders && single {
        add(ui, t("在終端機中打開"), None, Command::Terminal);
    }
    ui.separator();
    add(ui, t("剪下"), Some(Shortcut::Cut), Command::Cut);
    add(ui, t("複製"), Some(Shortcut::Copy), Command::Copy);
    add(ui, t("複製路徑"), None, Command::CopyPath);
    ui.separator();
    if single {
        add(ui, t("重新命名"), Some(Shortcut::Rename), Command::Rename);
    }
    let title = match menu.paths.as_slice() {
        [path] => fill(
            "壓縮「{name}」",
            &[("name", shortened(&display_name(path)))],
        ),
        paths => fill("壓縮 {count} 個項目", &[("count", paths.len().to_string())]),
    };
    add(ui, &title, None, Command::Compress);
    ui.separator();
    add(ui, t("移到垃圾桶"), Some(Shortcut::Delete), Command::Trash);
    if menu.extended {
        let shortcut = Some(Shortcut::DeletePermanently);
        add(ui, t("永久刪除…"), shortcut, Command::DeletePermanently);
    }
    ui.separator();
    add(ui, t("內容"), None, Command::Properties);
}

/// 太長的名稱會把功能表撐得很寬。
fn shortened(name: &str) -> String {
    const LONGEST: usize = 24;
    if name.chars().count() <= LONGEST {
        return name.to_owned();
    }
    let start: String = name.chars().take(LONGEST - 1).collect();
    format!("{start}…")
}

fn application_menu(
    ui: &mut Ui,
    apps: Option<&Applications>,
    single: bool,
    chosen: &mut Option<Command>,
) {
    let Some(apps) = apps else {
        ui.weak(t("讀取中…"));
        ui.ctx().request_repaint();
        return;
    };
    for (i, (app, icon)) in apps.items.iter().enumerate() {
        let default = i == 0 && apps.has_default;
        let title = if default {
            fill("{name}（預設）", &[("name", app.name.clone())])
        } else {
            app.name.clone()
        };
        let button = match icon {
            Some(icon) => {
                let size = egui::vec2(16.0, 16.0);
                Button::image_and_text(egui::Image::new((icon.id(), size)), title)
            }
            None => Button::new(title),
        };
        if ui.add(button).clicked() {
            *chosen = Some(Command::OpenWith(app.clone()));
            ui.close();
        }
        if default && apps.items.len() > 1 {
            ui.separator();
        }
    }
    if apps.items.is_empty() {
        ui.weak(t("沒有適合的應用程式"));
    }
    if single {
        ui.separator();
        item(ui, chosen, t("其他…"), None, Command::OpenWithOther);
    }
}

fn background_menu(ui: &mut Ui, menu: &Menu, chosen: &mut Option<Command>) {
    let mut add = |ui: &mut Ui, title: &str, shortcut, command| {
        item(ui, chosen, title, shortcut, command);
    };
    let shortcut = Some(Shortcut::NewFolder);
    add(ui, t("新增資料夾"), shortcut, Command::NewFolder);
    if menu.can_paste {
        add(ui, t("貼上"), Some(Shortcut::Paste), Command::Paste);
    }
    ui.separator();
    add(ui, t("在系統檔案管理員中打開"), None, Command::Browse);
    add(ui, t("在終端機中打開"), None, Command::Terminal);
    ui.separator();
    add(ui, t("複製路徑"), None, Command::CopyPath);
    add(ui, t("內容"), None, Command::Properties);
}

fn perform(ctx: &egui::Context, command: Command, paths: Vec<PathBuf>, done: Done) {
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
                (clipboard::clipboard_get(), paths.into_iter().next())
            {
                // 剪下後貼回原處等於沒有動作
                let same = sources.iter().all(|p| p.parent() == Some(folder.as_path()));
                if !(cut && same) {
                    if cut {
                        clipboard::clipboard_clear();
                    }
                    return platform::transfer(sources, folder, cut, finished(done));
                }
            }
        }
        Command::Open => paths.iter().for_each(|p| launch::open(p)),
        Command::OpenWith(app) => app.open(&paths),
        Command::OpenWithOther => {
            if let Some(path) = paths.into_iter().next() {
                launch::choose_application(path);
            }
        }
        Command::Browse => launch::browse(paths.into_iter().filter(|p| p.is_dir()).collect()),
        Command::Reveal => launch::reveal(paths),
        Command::Terminal => paths.iter().for_each(|p| launch::terminal(p)),
        Command::Properties => launch::properties(paths),
        Command::Copy => {
            clipboard::clipboard_set(&paths, false);
        }
        Command::Cut => {
            clipboard::clipboard_set(&paths, true);
        }
        Command::CopyPath => {
            let text: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
            ctx.copy_text(text.join("\n"));
        }
    }
    done(false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortens_only_long_names() {
        assert_eq!(shortened("短.txt"), "短.txt");
        assert_eq!(shortened(&"長".repeat(40)).chars().count(), 24);
    }
}
