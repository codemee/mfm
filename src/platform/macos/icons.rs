//! 系統檔案圖示與顯示名稱。

use std::path::Path;

use objc2::Message;
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{
    NSCompositingOperation, NSGraphicsContext, NSImage, NSImageNameTrashEmpty,
    NSImageNameTrashFull, NSWorkspace,
};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo, kCGColorSpaceSRGB,
};
use objc2_foundation::{NSFileManager, NSString};
use objc2_uniform_type_identifiers::{UTType, UTTypeData, UTTypeFolder};

use super::Pixels;

/// 清單圖示的像素數（Retina 螢幕上 16 點）。
const ICON: usize = 32;

/// 建立 RGBA 點陣圖並在上面繪製，回傳預乘 alpha 的像素。
fn render(width: usize, height: usize, draw: impl FnOnce(&CGContext, CGRect)) -> Option<Pixels> {
    let mut pixels = vec![0u8; width * height * 4];
    // SAFETY: 緩衝區大小符合參數，而且比繪圖環境活得久
    let context: CFRetained<CGContext> = unsafe {
        let space = CGColorSpace::with_name(Some(kCGColorSpaceSRGB))?;
        CGBitmapContextCreate(
            pixels.as_mut_ptr().cast(),
            width,
            height,
            8,
            width * 4,
            Some(&space),
            CGImageAlphaInfo::PremultipliedLast.0,
        )?
    };
    let area = CGRect::new(CGPoint::ZERO, CGSize::new(width as f64, height as f64));
    draw(&context, area);
    drop(context);
    Some((width, height, pixels))
}

/// 畫成邊長 `size` 的正方形；系統會挑最接近的解析度。
pub(super) fn image_pixels(image: &NSImage, size: usize) -> Option<Pixels> {
    render(size, size, |context, area| {
        let context = NSGraphicsContext::graphicsContextWithCGContext_flipped(context, false);
        NSGraphicsContext::saveGraphicsState_class();
        NSGraphicsContext::setCurrentContext(Some(&context));
        image.drawInRect_fromRect_operation_fraction(
            area,
            CGRect::ZERO,
            NSCompositingOperation::Copy,
            1.0,
        );
        NSGraphicsContext::restoreGraphicsState_class();
    })
}

/// 依原本比例，長寬都不超過 `limit`。
pub(super) fn cg_pixels(image: &CGImage, limit: usize) -> Option<Pixels> {
    let (width, height) = (CGImage::width(Some(image)), CGImage::height(Some(image)));
    if width == 0 || height == 0 {
        return None;
    }
    let scale = (limit as f64 / width.max(height) as f64).min(1.0);
    let fit = |v: usize| ((v as f64 * scale).round() as usize).max(1);
    render(fit(width), fit(height), |context, area| {
        CGContext::draw_image(Some(context), area, Some(image));
    })
}

/// 清單圖示的貼圖使用未預乘的像素。
fn unmultiply((width, height, mut pixels): Pixels) -> Pixels {
    for p in pixels.as_chunks_mut::<4>().0 {
        let alpha = u32::from(p[3]);
        if alpha != 0 && alpha != 255 {
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    (width, height, pixels)
}

/// 只依副檔名查詢，不讀取檔案本身，可以安全地在介面執行緒呼叫。
pub fn file_icon(path: &Path, is_dir: bool) -> Option<Pixels> {
    autoreleasepool(|_| {
        let kind: Retained<UTType> = if is_dir {
            // SAFETY: 系統提供的常數
            unsafe { UTTypeFolder }.retain()
        } else {
            path.extension()
                .and_then(|e| {
                    UTType::typeWithFilenameExtension(&NSString::from_str(&e.to_string_lossy()))
                })
                .unwrap_or_else(|| unsafe { UTTypeData }.retain())
        };
        let icon = NSWorkspace::sharedWorkspace().iconForContentType(&kind);
        image_pixels(&icon, ICON).map(unmultiply)
    })
}

/// 系統顯示名稱（例如「下載項目」、「Macintosh HD」）與專屬圖示。
/// 會實際存取該路徑，網路磁碟可能很慢，只能在背景執行緒呼叫。
pub fn shell_info(path: &Path) -> Option<(String, Option<Pixels>)> {
    if path.symlink_metadata().is_err() {
        return None;
    }
    autoreleasepool(|_| {
        let text = NSString::from_str(path.to_str()?);
        let name = NSFileManager::defaultManager().displayNameAtPath(&text);
        let icon = NSWorkspace::sharedWorkspace().iconForFile(&text);
        Some((name.to_string(), image_pixels(&icon, ICON).map(unmultiply)))
    })
}

/// 垃圾桶的圖示。
pub fn trash_icon(full: bool) -> Option<Pixels> {
    autoreleasepool(|_| {
        // SAFETY: 系統提供的常數
        let name = unsafe {
            if full {
                NSImageNameTrashFull
            } else {
                NSImageNameTrashEmpty
            }
        };
        image_pixels(&*NSImage::imageNamed(name)?, ICON).map(unmultiply)
    })
}

/// 項目自己的大圖示。
pub(super) fn large_icon(path: &Path, size: usize) -> Option<Pixels> {
    let text = NSString::from_str(path.to_str()?);
    image_pixels(&NSWorkspace::sharedWorkspace().iconForFile(&text), size)
}

/// 給系統介面（功能表、拖曳）用的圖示，邊長為 `size` 點。
pub(super) fn sized_icon(path: &Path, size: f64) -> Option<Retained<NSImage>> {
    let text = NSString::from_str(path.to_str()?);
    let icon = NSWorkspace::sharedWorkspace().iconForFile(&text);
    icon.setSize(CGSize::new(size, size));
    Some(icon)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visible((width, height, pixels): &Pixels) -> bool {
        assert_eq!(pixels.len(), width * height * 4);
        pixels.as_chunks::<4>().0.iter().any(|p| p[3] != 0)
    }

    #[test]
    fn icons_have_content() {
        assert!(visible(&file_icon(Path::new("a.txt"), false).unwrap()));
        assert!(visible(&file_icon(Path::new("沒有副檔名"), false).unwrap()));
        let folder = file_icon(Path::new("folder"), true).unwrap();
        assert!(visible(&folder));
        for full in [false, true] {
            assert!(visible(&trash_icon(full).unwrap()));
        }
        assert_ne!(folder, file_icon(Path::new("a.txt"), false).unwrap());
    }

    #[test]
    fn root_has_a_name() {
        let (name, icon) = shell_info(Path::new("/")).unwrap();
        assert!(!name.is_empty() && name != "/");
        assert!(visible(&icon.unwrap()));
        assert!(shell_info(Path::new("/不存在的路徑")).is_none());
    }
}
