//! 系統是淺色還是深色。
//!
//! winit 在 Linux 查不到，egui 的「跟隨系統」就會用 `fallback_theme`（預設深色）。
//! 這裡向桌面環境查詢，把結果設成 `fallback_theme`，之後系統一改變就跟著更新。

use std::sync::mpsc::channel;
use std::time::Duration;

use eframe::egui::{self, Theme};
use zbus::blocking::Proxy;
use zbus::zvariant::{OwnedValue, Value};

use super::{icons, launch};

const NAMESPACE: &str = "org.freedesktop.appearance";
const KEY: &str = "color-scheme";

/// 啟動時最多等多久；回應得慢時先用 `gsettings` 的設定，之後再更新。
const PATIENCE: Duration = Duration::from_millis(500);

pub fn start(ctx: &egui::Context) {
    let (ready, wait) = channel();
    let background = ctx.clone();
    std::thread::spawn(move || {
        let ctx = background;
        let done = || {
            let _ = ready.send(());
        };
        if let Err(error) = follow_portal(&ctx, done) {
            eprintln!("無法從 XDG Desktop Portal 取得系統配色：{error}");
            read_gsettings(&ctx);
        }
        let _ = ready.send(());
    });
    // 第一個畫面就用對的配色，才不會閃一下
    if wait.recv_timeout(PATIENCE).is_err() {
        read_gsettings(ctx);
    }
}

fn read_gsettings(ctx: &egui::Context) {
    if let Some(scheme) = icons::setting("org.gnome.desktop.interface", KEY) {
        apply(ctx, scheme == "prefer-dark");
    }
}

fn follow_portal(ctx: &egui::Context, ready: impl FnOnce()) -> zbus::Result<()> {
    let proxy = Proxy::new(
        launch::bus()?,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )?;
    // 先訂閱再讀取，中間的改變才不會漏掉
    let changes = proxy.receive_signal("SettingChanged")?;
    let current: OwnedValue = proxy.call("Read", &(NAMESPACE, KEY))?;
    if let Some(dark) = is_dark(&current) {
        apply(ctx, dark);
    }
    ready();
    for change in changes {
        let body = change.body();
        if let Ok((namespace, key, value)) = body.deserialize::<(&str, &str, Value<'_>)>()
            && (namespace, key) == (NAMESPACE, KEY)
            && let Some(dark) = is_dark(&value)
        {
            apply(ctx, dark);
        }
    }
    Ok(())
}

/// 1 是深色，2 是淺色，0 是沒有偏好（當成淺色）。`Read` 的結果會多包一層。
fn is_dark(value: &Value<'_>) -> Option<bool> {
    match value {
        Value::Value(inner) => is_dark(inner),
        Value::U32(scheme) => Some(*scheme == 1),
        _ => None,
    }
}

fn apply(ctx: &egui::Context, dark: bool) {
    let theme = if dark { Theme::Dark } else { Theme::Light };
    ctx.options_mut(|options| options.fallback_theme = theme);
    ctx.request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_color_scheme() {
        let nested = |scheme: u32| Value::Value(Box::new(Value::U32(scheme)));
        assert_eq!(is_dark(&Value::U32(1)), Some(true));
        assert_eq!(is_dark(&nested(1)), Some(true));
        assert_eq!(is_dark(&nested(0)), Some(false));
        assert_eq!(is_dark(&nested(2)), Some(false));
        assert_eq!(is_dark(&Value::from("dark")), None);
    }
}
