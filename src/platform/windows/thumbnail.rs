//! 系統縮圖（圖片、影片、PDF 等）；沒有縮圖的檔案回傳大圖示。

use std::os::windows::fs::MetadataExt;
use std::path::Path;

use windows::Win32::Foundation::SIZE;
use windows::Win32::Globalization::{CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};
use windows::Win32::Graphics::Gdi::DeleteObject;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize, IBindCtx,
};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF, SIIGBF_ICONONLY,
    SIIGBF_RESIZETOFIT, SIIGBF_THUMBNAILONLY,
};
use windows::core::PCWSTR;

use super::{Pixels, wide};

/// 雲端硬碟裡尚未下載的檔案；讀取內容會觸發下載。
pub fn is_online_only(path: &Path) -> bool {
    // FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS、FILE_ATTRIBUTE_RECALL_ON_OPEN、OFFLINE
    const REMOTE: u32 = 0x0040_0000 | 0x0004_0000 | 0x0000_1000;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & REMOTE != 0)
}

/// 邊長不超過 `size` 的縮圖，沒有時改用圖示，預乘 alpha 的 RGBA。
/// 可能耗時，只能在背景執行緒呼叫。
pub fn thumbnail(path: &Path, size: usize) -> Option<Pixels> {
    let flags = if is_online_only(path) {
        SIIGBF_ICONONLY
    } else {
        SIIGBF_RESIZETOFIT
    };
    shell_image(path, size, flags)
}

/// 只要檔案內容的縮圖，產生不出來時回傳 `None`。呼叫前要先排除尚未下載的檔案。
pub fn content_thumbnail(path: &Path, size: usize) -> Option<Pixels> {
    shell_image(path, size, SIIGBF_RESIZETOFIT | SIIGBF_THUMBNAILONLY)
}

/// 檔案類型的大圖示，不讀取內容。
pub fn large_icon(path: &Path, size: usize) -> Option<Pixels> {
    shell_image(path, size, SIIGBF_ICONONLY)
}

fn shell_image(path: &Path, size: usize, flags: SIIGBF) -> Option<Pixels> {
    let name = wide(path);
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let image = (|| {
            let factory: IShellItemImageFactory =
                SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None::<&IBindCtx>).ok()?;
            let size = SIZE {
                cx: size as i32,
                cy: size as i32,
            };
            let bitmap = factory.GetImage(size, flags).ok()?;
            let image = super::dragimage::read_bitmap(bitmap);
            let _ = DeleteObject(bitmap.into());
            image
        })();
        if com.is_ok() {
            CoUninitialize();
        }
        let image = image?;
        let mut pixels = image.pixels;
        for p in pixels.as_chunks_mut::<4>().0 {
            p.swap(0, 2); // BGRA -> RGBA
        }
        Some((image.width, image.height, pixels))
    }
}

/// 用系統的 ANSI 字碼頁解讀文字（繁體中文系統為 Big5）。
pub fn decode_ansi(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    unsafe {
        let flags = MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0);
        let length = MultiByteToWideChar(CP_ACP, flags, bytes, None);
        if length <= 0 {
            return None;
        }
        let mut wide = vec![0u16; length as usize];
        MultiByteToWideChar(CP_ACP, flags, bytes, Some(&mut wide));
        Some(String::from_utf16_lossy(&wide))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_of_a_folder() {
        let (width, height, pixels) = thumbnail(&std::env::temp_dir(), 96).unwrap();
        assert!(width > 0 && width <= 96 && height <= 96);
        assert_eq!(pixels.len(), width * height * 4);
    }
}
