//! 系統縮圖（Quick Look）；沒有縮圖的檔案回傳大圖示。

use std::os::macos::fs::MetadataExt;
use std::path::Path;
use std::sync::mpsc::channel;
use std::time::Duration;

use block2::RcBlock;
use objc2::AnyThread;
use objc2::rc::autoreleasepool;
use objc2_core_foundation::CGSize;
use objc2_foundation::NSError;
use objc2_quick_look_thumbnailing::{
    QLThumbnailGenerationRequest, QLThumbnailGenerationRequestRepresentationTypes,
    QLThumbnailGenerator, QLThumbnailRepresentation,
};

use super::{Pixels, file_url, icons};

/// 產生縮圖的外掛沒有回應時，等這麼久就改用圖示。
const TIMEOUT: Duration = Duration::from_secs(15);

/// 這個大小以上是預覽窗格的大圖。
const LARGE: usize = 512;

/// 雲端硬碟裡尚未下載的檔案；讀取內容會觸發下載。
pub fn is_online_only(path: &Path) -> bool {
    // sys/stat.h 的 SF_DATALESS
    const DATALESS: u32 = 0x4000_0000;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.st_flags() & DATALESS != 0)
}

fn quick_look(path: &Path, size: usize) -> Option<Pixels> {
    let url = file_url(path)?;
    let (tx, rx) = channel();
    // SAFETY: 參數型別正確，回呼只傳送純資料
    unsafe {
        let request =
            QLThumbnailGenerationRequest::initWithFileAtURL_size_scale_representationTypes(
                QLThumbnailGenerationRequest::alloc(),
                &url,
                CGSize::new(size as f64, size as f64),
                1.0,
                QLThumbnailGenerationRequestRepresentationTypes::Thumbnail,
            );
        // 圖示檢視加上和 Finder 一樣的頁面外框，白底文件才看得出邊界；大張預覽不加
        request.setIconMode(size < LARGE);
        let name = path.to_path_buf();
        let finished = RcBlock::new(
            move |found: *mut QLThumbnailRepresentation, error: *mut NSError| {
                if let Some(error) = error.as_ref() {
                    let (domain, code) = (error.domain(), error.code());
                    eprintln!("Quick Look: {domain} {code}: {}", name.display());
                }
                let pixels = found
                    .as_ref()
                    .and_then(|found| icons::cg_pixels(&found.CGImage(), size));
                let _ = tx.send(pixels);
            },
        );
        let generator = QLThumbnailGenerator::sharedGenerator();
        generator.generateBestRepresentationForRequest_completionHandler(&request, &finished);
        match rx.recv_timeout(TIMEOUT) {
            Ok(pixels) => pixels,
            Err(_) => {
                eprintln!("Quick Look: timeout: {}", path.display());
                generator.cancelRequest(&request);
                None
            }
        }
    }
}

/// 只要檔案內容的縮圖，產生不出來時回傳 `None`。呼叫前要先排除尚未下載的檔案。
pub fn content_thumbnail(path: &Path, size: usize) -> Option<Pixels> {
    autoreleasepool(|_| quick_look(path, size))
}

/// 檔案類型的大圖示，不讀取內容。
pub fn large_icon(path: &Path, size: usize) -> Option<Pixels> {
    autoreleasepool(|_| icons::large_icon(path, size))
}

/// 邊長不超過 `size` 的縮圖，沒有時改用圖示，預乘 alpha 的 RGBA。可能耗時，只能在背景執行緒呼叫。
pub fn thumbnail(path: &Path, size: usize) -> Option<Pixels> {
    autoreleasepool(|_| {
        let meta = path.symlink_metadata().ok()?;
        let found = if meta.is_dir() || is_online_only(path) {
            None
        } else {
            quick_look(path, size)
        };
        found.or_else(|| icons::large_icon(path, size))
    })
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

    #[test]
    fn thumbnail_of_an_image() {
        let image = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/images/main.png");
        // 大張預覽保持原圖比例，不加外框
        let (width, height, _) = thumbnail(&image, LARGE).unwrap();
        assert!(width == LARGE && height < LARGE, "{width}×{height}");
        // 小縮圖是有內容的圖片，不是這種檔案的通用圖示
        let small = thumbnail(&image, 200).unwrap();
        assert!(small.0 <= 200 && small.1 <= 200);
        assert_ne!(small, icons::large_icon(&image, 200).unwrap());
    }
}
