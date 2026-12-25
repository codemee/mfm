//! 接在 egui 與視窗之間，補上 Linux 需要的處理。
//!
//! egui 內建的 Linux 剪貼簿沒有啟用：它會另外建立一個 Wayland 資料裝置，GNOME 每次只把拖放
//! 事件交給其中一個，拖曳就會時好時壞。文字的複製貼上因此也由 `clipboard` 處理。

use eframe::egui::{Context, Event, FullOutput, OutputCommand, Plugin, RawInput};

use super::{clipboard, dragdrop};

/// 沒有啟用剪貼簿時，egui 只記著程式自己複製的文字，而且是空的就不會送出貼上事件。
/// 先放這段文字，之後每次貼上再換成系統剪貼簿的內容。
const PLACEHOLDER: &str = "mfm";

#[derive(Default)]
pub struct Bridge {
    primed: bool,
}

impl Plugin for Bridge {
    fn debug_name(&self) -> &'static str {
        "mfm-linux"
    }

    fn input_hook(&mut self, _ctx: &Context, input: &mut RawInput) {
        dragdrop::adjust_input(input);
        dragdrop::external(input);
        for event in &mut input.events {
            if let Event::Paste(text) = event {
                let current = clipboard::text().unwrap_or_default();
                *text = current.replace("\r\n", "\n");
            }
        }
    }

    fn output_hook(&mut self, _ctx: &Context, output: &mut FullOutput) {
        let commands = &mut output.platform_output.commands;
        for command in commands.iter_mut() {
            if let OutputCommand::CopyText(text) = command {
                clipboard::set_text(std::mem::replace(text, PLACEHOLDER.into()));
            }
        }
        if !std::mem::replace(&mut self.primed, true) {
            commands.push(OutputCommand::CopyText(PLACEHOLDER.into()));
        }
    }
}
