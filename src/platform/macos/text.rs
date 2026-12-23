//! 舊式編碼的文字檔。macOS 沒有「系統字碼頁」，依介面語言挑最可能的編碼。

use objc2_core_foundation::CFString;

const WINDOWS_LATIN: u32 = 0x0500;
const SHIFT_JIS: u32 = 0x0420;
const KOREAN: u32 = 0x0422;
const BIG5: u32 = 0x0423;
const GB18030: u32 = 0x0632;

fn encodings(locale: &str) -> &'static [u32] {
    let locale = locale.to_ascii_lowercase();
    let simplified = ["zh-hans", "zh-cn", "zh-sg"];
    if simplified.iter().any(|p| locale.starts_with(p)) {
        &[GB18030, BIG5]
    } else if locale.starts_with("zh") {
        &[BIG5, GB18030]
    } else if locale.starts_with("ja") {
        &[SHIFT_JIS]
    } else if locale.starts_with("ko") {
        &[KOREAN]
    } else {
        &[WINDOWS_LATIN]
    }
}

fn decode(bytes: &[u8], encoding: u32) -> Option<String> {
    // SAFETY: 指標與長度來自同一個切片
    let text = unsafe {
        CFString::with_bytes(None, bytes.as_ptr(), bytes.len() as isize, encoding, false)
    };
    text.map(|t| t.to_string())
}

fn decode_for(bytes: &[u8], locale: &str) -> String {
    for &encoding in encodings(locale) {
        // 只讀檔案開頭時，最後一個字可能被截斷
        for cut in 0..4.min(bytes.len() + 1) {
            if let Some(text) = decode(&bytes[..bytes.len() - cut], encoding) {
                return text;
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
    fn decodes_big5() {
        let bytes = [0xA4, 0xA4, 0xA4, 0xE5, b'a'];
        assert_eq!(decode_for(&bytes, "zh-Hant-TW"), "中文a");
        // 最後一個字只有一半
        assert_eq!(decode_for(&bytes[..3], "zh-TW"), "中");
        assert_eq!(decode_for(&[], "zh-TW"), "");
        assert_eq!(decode_for(&[0xD6, 0xD0], "zh-Hans-CN"), "中");
    }
}
