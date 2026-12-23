//! 拖曳時跟著游標的預覽圖：系統圖示（或已快取的縮圖），多選時疊放並標示數量。

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{COLORREF, HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, DIB_RGB_COLORS, DeleteObject,
    GetDC, GetDIBits, GetObjectW, HBITMAP, ReleaseDC,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IBindCtx, IDataObject};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{
    CLSID_DragDropHelper, DSH_ALLOWDROPDESCRIPTIONTEXT, IDragSourceHelper2, IShellItemImageFactory,
    SHCreateItemFromParsingName, SHDRAGIMAGE, SIIGBF, SIIGBF_ICONONLY, SIIGBF_INCACHEONLY,
    SIIGBF_THUMBNAILONLY,
};
use windows::core::{PCWSTR, Result};

use super::wide;

/// 由上而下排列、預乘 alpha 的 BGRA 像素。
pub(super) struct Image {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

/// 最多疊幾張圖示。
const STACK: usize = 3;
/// 徽章底色（BGRA）。
const BADGE: [u8; 4] = [212, 120, 0, 255];

fn header(width: usize, height: usize) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

pub(super) fn read_bitmap(bitmap: HBITMAP) -> Option<Image> {
    unsafe {
        let mut info = BITMAP::default();
        let got = GetObjectW(
            bitmap.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut info).cast::<c_void>()),
        );
        if got == 0 || info.bmWidth <= 0 || info.bmHeight <= 0 {
            return None;
        }
        let (width, height) = (info.bmWidth as usize, info.bmHeight as usize);
        let mut pixels = vec![0u8; width * height * 4];
        let dc = GetDC(None);
        let lines = GetDIBits(
            dc,
            bitmap,
            0,
            height as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut header(width, height),
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, dc);
        // 有些縮圖沒有 alpha 通道，整張視為不透明
        if pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
            pixels
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .for_each(|p| p[3] = 255);
        }
        premultiply_if_straight(&mut pixels);
        (lines != 0).then_some(Image {
            width,
            height,
            pixels,
        })
    }
}

/// 拖曳圖需要預乘 alpha；系統回傳的圖示有些並未預乘（顏色值大於 alpha 即可判斷）。
fn premultiply_if_straight(pixels: &mut [u8]) {
    let (pixels, _) = pixels.as_chunks_mut::<4>();
    if pixels.iter().all(|p| p[..3].iter().all(|&c| c <= p[3])) {
        return;
    }
    for p in pixels {
        let alpha = u32::from(p[3]);
        for c in &mut p[..3] {
            *c = (u32::from(*c) * alpha / 255) as u8;
        }
    }
}

/// 單一項目的圖。只用快取中的縮圖，避免大檔案或網路磁碟讓拖曳卡住。
fn item_image(path: &Path, size: usize) -> Option<Image> {
    let name = wide(path);
    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None::<&IBindCtx>) }.ok()?;
    let size = SIZE {
        cx: size as i32,
        cy: size as i32,
    };
    let get = |flags: SIIGBF| unsafe { factory.GetImage(size, flags) };
    let bitmap = get(SIIGBF_THUMBNAILONLY | SIIGBF_INCACHEONLY)
        .or_else(|_| get(SIIGBF_ICONONLY))
        .ok()?;
    let image = read_bitmap(bitmap);
    unsafe {
        let _ = DeleteObject(bitmap.into());
    }
    image
}

impl Image {
    fn blend(&mut self, x: usize, y: usize, color: [u8; 4]) {
        if x >= self.width || y >= self.height {
            return;
        }
        let at = (y * self.width + x) * 4;
        let keep = 255 - u32::from(color[3]);
        for (target, source) in self.pixels[at..at + 4].iter_mut().zip(color) {
            *target = (u32::from(source) + u32::from(*target) * keep / 255).min(255) as u8;
        }
    }

    fn draw(&mut self, image: &Image, left: usize, top: usize) {
        for y in 0..image.height {
            for x in 0..image.width {
                let at = (y * image.width + x) * 4;
                let mut color = [0; 4];
                color.copy_from_slice(&image.pixels[at..at + 4]);
                self.blend(left + x, top + y, color);
            }
        }
    }

    /// 右下角的數量徽章：膠囊形底色加 3×5 點陣數字。
    fn badge(&mut self, count: usize, unit: usize) {
        // 每個數字由上而下 5 列，每列 3 位元
        const DIGITS: [u16; 10] = [
            0o75557, 0o26227, 0o71747, 0o71717, 0o55711, 0o74717, 0o74757, 0o71111, 0o75757,
            0o75717,
        ];
        let digits: Vec<usize> = count
            .min(999)
            .to_string()
            .bytes()
            .map(|b| usize::from(b - b'0'))
            .collect();
        let text_width = (digits.len() * 4 - 1) * unit;
        let height = 9 * unit;
        let width = (text_width + 4 * unit).max(height);
        let (left, top) = (
            self.width.saturating_sub(width),
            self.height.saturating_sub(height),
        );
        let radius = height as f32 / 2.0;
        for y in 0..height {
            for x in 0..width {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let nearest = px.clamp(radius, width as f32 - radius);
                let edge = radius - (px - nearest).hypot(py - radius);
                let cover = edge.clamp(0.0, 1.0);
                let color = BADGE.map(|c| (f32::from(c) * cover) as u8);
                self.blend(left + x, top + y, color);
            }
        }
        let start = (left + (width - text_width) / 2, top + 2 * unit);
        for (i, &digit) in digits.iter().enumerate() {
            for row in 0..5 {
                for column in 0..3 {
                    if DIGITS[digit] >> ((4 - row) * 3 + 2 - column) & 1 == 0 {
                        continue;
                    }
                    for dy in 0..unit {
                        for dx in 0..unit {
                            self.blend(
                                start.0 + (i * 4 + column) * unit + dx,
                                start.1 + row * unit + dy,
                                [255; 4],
                            );
                        }
                    }
                }
            }
        }
    }
}

/// 把最前面幾個項目的圖疊在一起；第一張在最上層。
fn compose(images: &[Image], count: usize, size: usize) -> Image {
    let step = size / 10;
    let layers = images.len().clamp(1, STACK);
    let side = size + step * (layers - 1);
    // 右側與下方留一點空間給徽章
    let margin = if count > 1 { size / 8 } else { 0 };
    let mut canvas = Image {
        width: side + margin,
        height: side + margin,
        pixels: vec![0; (side + margin) * (side + margin) * 4],
    };
    for (depth, image) in images.iter().take(STACK).enumerate().rev() {
        let left = depth * step + size.saturating_sub(image.width) / 2;
        let top = (layers - 1 - depth) * step + size.saturating_sub(image.height) / 2;
        canvas.draw(image, left, top);
    }
    if count > 1 {
        canvas.badge(count, (size / 32).max(2));
    }
    canvas
}

fn build(paths: &[PathBuf], size: usize) -> Option<Image> {
    let images: Vec<Image> = paths
        .iter()
        .take(STACK)
        .filter_map(|p| item_image(p, size))
        .collect();
    (!images.is_empty()).then(|| compose(&images, paths.len(), size))
}

/// 把預覽圖附加到資料物件，拖到任何程式上都會顯示。
pub(super) fn attach(data: &IDataObject, paths: &[PathBuf], window: HWND) -> Result<()> {
    let dpi = unsafe { GetDpiForWindow(window) }.max(96);
    let Some(image) = build(paths, 64 * dpi as usize / 96) else {
        return Ok(());
    };
    unsafe {
        let helper: IDragSourceHelper2 =
            CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER)?;
        // 允許目標顯示「移至…」「複製到…」等說明
        let _ = helper.SetFlags(DSH_ALLOWDROPDESCRIPTIONTEXT.0 as u32);
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(
            None,
            &header(image.width, image.height),
            DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        )?;
        std::ptr::copy_nonoverlapping(image.pixels.as_ptr(), bits.cast(), image.pixels.len());
        let info = SHDRAGIMAGE {
            sizeDragImage: SIZE {
                cx: image.width as i32,
                cy: image.height as i32,
            },
            ptOffset: POINT {
                x: image.width as i32 / 2,
                y: image.height as i32 * 3 / 4,
            },
            hbmpDragImage: bitmap,
            crColorKey: COLORREF(0xFFFF_FFFF),
        };
        // 成功後點陣圖歸系統所有
        if let Err(error) = helper.InitializeFromBitmap(&info, data) {
            let _ = DeleteObject(bitmap.into());
            return Err(error);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Ole::OleInitialize;

    use super::*;

    /// 實際向系統取圖並掛到資料物件上；設定 `MFM_DRAG_PREVIEW` 時另存成 BMP 供目視檢查。
    #[test]
    fn builds_and_attaches_preview() {
        let dir = std::env::temp_dir().join(format!("mfm-drag-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("folder")).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, "a").unwrap();
        unsafe {
            let _ = OleInitialize(None);
        }
        let mut paths = vec![dir.join("folder"), file];
        let image = build(&paths, 96).unwrap();
        let (pixels, _) = image.pixels.as_chunks::<4>();
        assert!(pixels.iter().any(|p| p[3] > 0));
        assert!(pixels.iter().all(|p| p[..3].iter().all(|&c| c <= p[3])));
        let data = super::super::dragdrop::data_object(&paths).unwrap();
        attach(&data, &paths, HWND::default()).unwrap();

        if let Some(out) = std::env::var_os("MFM_DRAG_PREVIEW") {
            paths.resize(12, paths[1].clone());
            let image = build(&paths, 96).unwrap();
            let mut bmp = b"BM".to_vec();
            bmp.extend((54 + image.pixels.len() as u32).to_le_bytes());
            bmp.extend([0; 4]);
            bmp.extend(54u32.to_le_bytes());
            bmp.extend(40u32.to_le_bytes());
            bmp.extend((image.width as i32).to_le_bytes());
            bmp.extend((-(image.height as i32)).to_le_bytes());
            bmp.extend([1, 0, 32, 0]);
            bmp.extend([0; 24]);
            // 合成到白底上方便觀看
            for p in image.pixels.as_chunks::<4>().0 {
                let white = 255 - p[3];
                bmp.extend([p[0] + white, p[1] + white, p[2] + white, 255]);
            }
            std::fs::write(out, bmp).unwrap();
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
