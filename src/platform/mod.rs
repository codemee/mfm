//! 平台相關功能。上層只使用這裡匯出的介面，不自行判斷平台。

use std::path::PathBuf;

/// 要顯示右鍵功能表的對象。
pub enum MenuTarget {
    /// 同一個資料夾裡的一或多個項目。
    Items(Vec<PathBuf>),
    /// 資料夾空白處。
    Background(PathBuf),
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;

#[cfg(not(windows))]
mod other;
#[cfg(not(windows))]
pub use self::other::*;
