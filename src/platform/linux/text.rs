//! 舊式編碼的文字檔。Linux 沒有「系統字碼頁」，依介面語言挑最可能的編碼，規則和 macOS 相同。

use encoding_rs::{BIG5, EUC_KR, Encoding, GB18030, SHIFT_JIS, WINDOWS_1252};

fn encodings(locale: &str) -> Vec<&'static Encoding> {
    let locale = locale.to_ascii_lowercase().replace('_', "-");
    let simplified = ["zh-hans", "zh-cn", "zh-sg"];
    if simplified.iter().any(|p| locale.starts_with(p)) {
        vec![GB18030, BIG5]
    } else if locale.starts_with("zh") {
        vec![BIG5, GB18030]
    } else if locale.starts_with("ja") {
        vec![SHIFT_JIS]
    } else if locale.starts_with("ko") {
        vec![EUC_KR]
    } else {
        vec![WINDOWS_1252]
    }
}

fn decode_for(bytes: &[u8], locale: &str) -> String {
    for encoding in encodings(locale) {
        // 只讀檔案開頭時，最後一個字可能被截斷
        for cut in 0..4.min(bytes.len() + 1) {
            let bytes = &bytes[..bytes.len() - cut];
            if let Some(text) = encoding.decode_without_bom_handling_and_without_replacement(bytes)
            {
                return text.into_owned();
            }
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

/// 用使用者語言慣用的編碼解讀不是 UTF-8 的文字（繁體中文為 Big5）。
pub fn decode_ansi(bytes: &[u8]) -> Option<String> {
    let locale = sys_locale::get_locale().unwrap_or_default();
    Some(decode_for(bytes, &locale))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_by_language() {
        let bytes = [0xA4, 0xA4, 0xA4, 0xE5, b'a'];
        assert_eq!(decode_for(&bytes, "zh-TW"), "中文a");
        // 最後一個字只有一半
        assert_eq!(decode_for(&bytes[..3], "zh_TW.UTF-8"), "中");
        assert_eq!(decode_for(&[], "zh-TW"), "");
        assert_eq!(decode_for(&[0xD6, 0xD0], "zh-CN"), "中");
        assert_eq!(decode_for(&[0x93, 0xFA], "ja-JP"), "日");
        assert_eq!(decode_for(&[0xE9], "fr-FR"), "é");
    }
}
