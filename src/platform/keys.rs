//! 各平台的快捷鍵。介面只用 [`Shortcut`] 查詢，按鍵與提示文字都以這裡的表為準。

use eframe::egui::{self, Key, Modifiers};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortcut {
    NewTab,
    CloseTab,
    Back,
    Forward,
    Up,
    Refresh,
    Open,
    EditPath,
    Filter,
    /// 連子資料夾一起找。
    Search,
    /// 開啟項目所在的資料夾。
    Locate,
    Details,
    Grid,
    Large,
    Sidebar,
    Preview,
    Favorite,
    ShowHidden,
    Undo,
    Copy,
    Cut,
    Paste,
    Delete,
    DeletePermanently,
    Rename,
    NewFolder,
    SelectAll,
}

type Binding = (Modifiers, Key);

const NONE: Modifiers = Modifiers::NONE;
const COMMAND: Modifiers = Modifiers::COMMAND;
const COMMAND_SHIFT: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);
#[cfg(target_os = "macos")]
const COMMAND_ALT: Modifiers = Modifiers::COMMAND.plus(Modifiers::ALT);
const ALT: Modifiers = Modifiers::ALT;

/// 每個功能的按鍵，第一組用在提示文字。
#[cfg(not(target_os = "macos"))]
fn bindings(shortcut: Shortcut) -> &'static [Binding] {
    use Shortcut::*;
    match shortcut {
        NewTab => &[(COMMAND, Key::T)],
        CloseTab => &[(COMMAND, Key::W)],
        Back => &[(ALT, Key::ArrowLeft), (NONE, Key::Backspace)],
        Forward => &[(ALT, Key::ArrowRight)],
        Up => &[(ALT, Key::ArrowUp)],
        Refresh => &[(NONE, Key::F5)],
        Open => &[(NONE, Key::Enter)],
        Locate => &[(COMMAND, Key::Enter)],
        Search => &[(COMMAND_SHIFT, Key::F)],
        EditPath => &[(COMMAND, Key::L)],
        Filter => &[(COMMAND, Key::F)],
        Details => &[(COMMAND, Key::Num1)],
        Grid => &[(COMMAND, Key::Num2)],
        Large => &[(COMMAND, Key::Num3)],
        Sidebar => &[(COMMAND, Key::B)],
        Preview => &[(ALT, Key::P)],
        Favorite => &[(COMMAND, Key::D)],
        ShowHidden => &[(COMMAND, Key::H)],
        Undo => &[(COMMAND, Key::Z)],
        Copy => &[(COMMAND, Key::C)],
        Cut => &[(COMMAND, Key::X)],
        Paste => &[(COMMAND, Key::V)],
        Delete => &[(NONE, Key::Delete)],
        DeletePermanently => &[(Modifiers::SHIFT, Key::Delete)],
        Rename => &[(NONE, Key::F2)],
        NewFolder => &[(COMMAND_SHIFT, Key::N)],
        SelectAll => &[(COMMAND, Key::A)],
    }
}

/// 每個功能的按鍵，第一組用在提示文字。盡量和 Finder 相同；
/// `⌘H` 是系統的「隱藏」，顯示隱藏項目改用 Finder 的 `⇧⌘.`。
#[cfg(target_os = "macos")]
fn bindings(shortcut: Shortcut) -> &'static [Binding] {
    use Shortcut::*;
    match shortcut {
        NewTab => &[(COMMAND, Key::T)],
        CloseTab => &[(COMMAND, Key::W)],
        Back => &[(COMMAND, Key::OpenBracket), (ALT, Key::ArrowLeft)],
        Forward => &[(COMMAND, Key::CloseBracket), (ALT, Key::ArrowRight)],
        Up => &[(COMMAND, Key::ArrowUp), (ALT, Key::ArrowUp)],
        Refresh => &[(COMMAND, Key::R), (NONE, Key::F5)],
        Open => &[
            (NONE, Key::Enter),
            (COMMAND, Key::ArrowDown),
            (COMMAND, Key::O),
        ],
        Locate => &[(COMMAND, Key::Enter)],
        Search => &[(COMMAND_SHIFT, Key::F)],
        EditPath => &[(COMMAND, Key::L), (COMMAND_SHIFT, Key::G)],
        Filter => &[(COMMAND, Key::F)],
        Details => &[(COMMAND, Key::Num1)],
        Grid => &[(COMMAND, Key::Num2)],
        Large => &[(COMMAND, Key::Num3)],
        Sidebar => &[(COMMAND, Key::B)],
        Preview => &[(COMMAND_SHIFT, Key::P), (ALT, Key::P)],
        Favorite => &[(COMMAND, Key::D)],
        ShowHidden => &[(COMMAND_SHIFT, Key::Period)],
        Undo => &[(COMMAND, Key::Z)],
        Copy => &[(COMMAND, Key::C)],
        Cut => &[(COMMAND, Key::X)],
        Paste => &[(COMMAND, Key::V)],
        // Mac 鍵盤的 delete 鍵在 egui 裡是 Backspace
        Delete => &[(COMMAND, Key::Backspace), (NONE, Key::Delete)],
        DeletePermanently => &[
            (COMMAND_ALT, Key::Backspace),
            (Modifiers::SHIFT, Key::Delete),
        ],
        Rename => &[(NONE, Key::F2)],
        NewFolder => &[(COMMAND_SHIFT, Key::N)],
        SelectAll => &[(COMMAND, Key::A)],
    }
}

/// macOS 的「移到垃圾桶」與「永久刪除」只差一個修飾鍵，必須完全相符；
/// 其他平台沿用 egui 的寬鬆比對（多按 Shift 也算）。
fn matches(held: Modifiers, wanted: Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        held.matches_exact(wanted)
    } else {
        held.matches_logically(wanted)
    }
}

/// 這一幀是否按了快捷鍵。
pub fn pressed(ctx: &egui::Context, shortcut: Shortcut) -> bool {
    // 復原：`Ctrl+Shift+Z` 通常是重做，不能當成復原；按住不放也只復原一次
    let undo = shortcut == Shortcut::Undo;
    let matches = |held: Modifiers, wanted: Modifiers| {
        matches(held, wanted) && !(undo && (held.shift || held.alt))
    };
    let mut held_down = false;
    ctx.input_mut(|input| {
        let hit = bindings(shortcut).iter().any(|&(modifiers, key)| {
            let before = input.events.len();
            input.events.retain(|event| {
                let egui::Event::Key {
                    key: k,
                    modifiers: m,
                    pressed: true,
                    repeat,
                    ..
                } = event
                else {
                    return true;
                };
                let hit = *k == key && matches(*m, modifiers);
                held_down |= hit && *repeat;
                !hit
            });
            input.events.len() != before
        });
        hit && !(undo && held_down)
    })
}

/// 這一幀在清單上打的字；快捷鍵附帶的字不算。
///
/// 要在 [`pressed`] 之前呼叫：它會取走按鍵事件，就分不出文字是哪一組按鍵打的。
pub fn typed(ctx: &egui::Context) -> String {
    ctx.input(|input| {
        // 文字緊接在它的按鍵後面。不能只看 `input.modifiers`：
        // 快速按放 `Alt+P` 時，這一幀結束前 Alt 已經放開
        let mut held = input.modifiers;
        let mut typed = String::new();
        for event in &input.events {
            match event {
                egui::Event::ModifiersChanged(modifiers)
                | egui::Event::Key {
                    modifiers,
                    pressed: true,
                    ..
                } => held = *modifiers,
                egui::Event::Text(text) if !held.alt && !held.command => typed += text,
                _ => {}
            }
        }
        typed
    })
}

/// 開在新頁籤等操作要按住的鍵，接在「點擊」前面。
pub const COMMAND_PREFIX: &str = if cfg!(target_os = "macos") {
    "⌘"
} else {
    "Ctrl+"
};

fn format((modifiers, key): Binding) -> String {
    let mac = cfg!(target_os = "macos");
    let mut out = String::new();
    let names = if mac {
        [
            ("⌥", modifiers.alt),
            ("⇧", modifiers.shift),
            ("⌘", modifiers.command),
        ]
    } else {
        [
            ("Ctrl+", modifiers.command),
            ("Alt+", modifiers.alt),
            ("Shift+", modifiers.shift),
        ]
    };
    for (name, on) in names {
        if on {
            out += name;
        }
    }
    out += match key {
        Key::ArrowLeft => "←",
        Key::ArrowRight => "→",
        Key::ArrowUp => "↑",
        Key::ArrowDown => "↓",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        Key::Period => ".",
        Key::Backspace if mac => "⌫",
        key => key.name(),
    };
    out
}

/// 選單與提示裡顯示的按鍵，例如 `Ctrl+B` 或 `⌘B`。
pub fn hint(shortcut: Shortcut) -> String {
    format(bindings(shortcut)[0])
}

/// 按鈕提示：說明文字後面用括號附上按鍵。
pub fn tip(text: &str, shortcut: Shortcut) -> String {
    format!("{text} ({})", hint(shortcut))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(modifiers: Modifiers, key: Key, wanted: Shortcut) -> bool {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            ..Default::default()
        };
        let mut hit = false;
        let mut output = ctx.run_ui(input, |ui| hit |= pressed(ui.ctx(), wanted));
        output.textures_delta.clear();
        hit
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn hints() {
        assert_eq!(hint(Shortcut::Sidebar), "Ctrl+B");
        assert_eq!(hint(Shortcut::NewFolder), "Ctrl+Shift+N");
        assert_eq!(hint(Shortcut::Back), "Alt+←");
        assert_eq!(hint(Shortcut::DeletePermanently), "Shift+Delete");
        assert_eq!(tip("篩選", Shortcut::Filter), "篩選 (Ctrl+F)");
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn hints() {
        assert_eq!(hint(Shortcut::Sidebar), "⌘B");
        assert_eq!(hint(Shortcut::NewFolder), "⇧⌘N");
        assert_eq!(hint(Shortcut::DeletePermanently), "⌥⌘⌫");
        assert_eq!(tip("篩選", Shortcut::Filter), "篩選 (⌘F)");
    }

    /// 移到垃圾桶和永久刪除只差一個修飾鍵，絕不能互相觸發。
    #[test]
    #[cfg(target_os = "macos")]
    fn trash_and_permanent_delete_are_distinct() {
        let command = Modifiers::MAC_CMD | Modifiers::COMMAND;
        let both = command | Modifiers::ALT;
        assert!(press(command, Key::Backspace, Shortcut::Delete));
        assert!(!press(command, Key::Backspace, Shortcut::DeletePermanently));
        assert!(press(both, Key::Backspace, Shortcut::DeletePermanently));
        assert!(!press(both, Key::Backspace, Shortcut::Delete));
        assert!(!press(NONE, Key::Backspace, Shortcut::Delete));
    }

    #[test]
    fn undo_is_not_redo() {
        let command = if cfg!(target_os = "macos") {
            Modifiers::MAC_CMD | Modifiers::COMMAND
        } else {
            Modifiers::CTRL | Modifiers::COMMAND
        };
        assert!(press(command, Key::Z, Shortcut::Undo));
        assert!(!press(command | Modifiers::SHIFT, Key::Z, Shortcut::Undo));
        assert!(!press(NONE, Key::Z, Shortcut::Undo));
    }

    #[test]
    fn shortcuts_are_not_typing() {
        let text = |modifiers| {
            let ctx = egui::Context::default();
            let input = egui::RawInput {
                events: vec![
                    egui::Event::ModifiersChanged(modifiers),
                    egui::Event::Text("p".into()),
                    // 同一幀裡就放開了
                    egui::Event::ModifiersChanged(NONE),
                ],
                ..Default::default()
            };
            let mut text = String::new();
            let mut output = ctx.run_ui(input, |ui| text = typed(ui.ctx()));
            output.textures_delta.clear();
            text
        };
        assert_eq!(text(NONE), "p");
        assert_eq!(text(Modifiers::SHIFT), "p");
        assert_eq!(text(ALT), "");
    }

    #[test]
    fn enter_opens() {
        assert!(press(NONE, Key::Enter, Shortcut::Open));
        assert!(!press(COMMAND, Key::Enter, Shortcut::Open));
        assert!(press(COMMAND, Key::Enter, Shortcut::Locate));
    }
}
