//! 縮圖與預覽圖。常見圖檔自己解碼；其他類型（PDF、影片、HEIC 等）交給系統安裝的縮圖程式，
//! Office 文件由 LibreOffice 轉出第一頁。都沒有時回傳 `None`。

use std::collections::HashMap;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use image::{DynamicImage, ImageDecoder, ImageReader};

use super::Pixels;
use super::trash::encode;

/// 外部程式沒有回應時，等這麼久就放棄。
const TIMEOUT: Duration = Duration::from_secs(20);
/// 這個大小以上是預覽窗格的大圖。
const LARGE: usize = 512;
/// 保留的文件預覽圖數量。
const CACHED: usize = 200;

pub fn is_online_only(_path: &Path) -> bool {
    false
}

/// 檔案類型的大圖示；尚未實作。
pub fn large_icon(_path: &Path, _size: usize) -> Option<Pixels> {
    None
}

/// 邊長不超過 `size` 的縮圖，預乘 alpha 的 RGBA。可能耗時，只能在背景執行緒呼叫。
pub fn thumbnail(path: &Path, size: usize) -> Option<Pixels> {
    content_thumbnail(path, size)
}

/// 只要檔案內容的縮圖，產生不出來時回傳 `None`。
pub fn content_thumbnail(path: &Path, size: usize) -> Option<Pixels> {
    // 具名管道等特殊檔案一讀就會卡住
    if !path.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
        return None;
    }
    let extension = path.extension()?.to_str()?.to_lowercase();
    let image = match extension.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "tif" | "tiff" | "ico" => decode(path),
        _ => None,
    };
    let image = image.or_else(|| {
        if is_office(&extension) {
            office(path, size)
        } else {
            system(path, &extension, size)
        }
    })?;
    Some(pixels(image, size))
}

/// 解碼並依照拍攝方向轉正。
fn decode(path: &Path) -> Option<DynamicImage> {
    let reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder.orientation().ok();
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    if let Some(orientation) = orientation {
        image.apply_orientation(orientation);
    }
    Some(image)
}

fn pixels(image: DynamicImage, size: usize) -> Pixels {
    let limit = size as u32;
    let image = if image.width() > limit || image.height() > limit {
        image.thumbnail(limit, limit)
    } else {
        image
    };
    let image = image.into_rgba8();
    let (width, height) = image.dimensions();
    let mut pixels = image.into_raw();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        for color in &mut pixel[..3] {
            *color = ((u16::from(*color) * alpha + 127) / 255) as u8;
        }
    }
    (width as usize, height as usize, pixels)
}

/// 用完就刪除的暫存資料夾。
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Option<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        // Ubuntu 的 AppArmor 規則只准 evince-thumbnailer 寫到這樣命名的資料夾
        let name = format!("evince-thumbnailer-mfm-{}-{number}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        fs::DirBuilder::new().mode(0o700).create(&dir).ok()?;
        Some(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// 執行外部程式並等它結束；逾時就連同它啟動的程式一起結束。
fn run(command: &mut Command) -> bool {
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
    let Ok(mut child) = child else {
        return false;
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if started.elapsed() < TIMEOUT => {
                std::thread::sleep(Duration::from_millis(15));
            }
            _ => break,
        }
    }
    // SAFETY: 負的編號代表整個行程群組；子行程還沒被回收，編號不會被別人重複使用
    unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
    let _ = child.wait();
    false
}

/// 系統的共用資料夾，使用者自己的在前。
fn data_dirs() -> Vec<PathBuf> {
    let system = std::env::var_os("XDG_DATA_DIRS")
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    directories::BaseDirs::new()
        .map(|dirs| dirs.data_dir().to_path_buf())
        .into_iter()
        .chain(std::env::split_paths(&system))
        // 有些環境變數漏了系統的資料夾
        .chain(["/usr/share".into()])
        .collect()
}

/// 副檔名對應的 MIME 類型（shared-mime-info 的 `globs2`，每行是「權重:類型:*.副檔名」）。
fn mime_types(globs: &str) -> HashMap<String, Vec<String>> {
    let mut types: HashMap<String, Vec<String>> = HashMap::new();
    for line in globs.lines().filter(|l| !l.starts_with('#')) {
        let mut fields = line.split(':').skip(1);
        if let (Some(mime), Some(glob)) = (fields.next(), fields.next())
            && let Some(extension) = glob.strip_prefix("*.")
        {
            types
                .entry(extension.to_lowercase())
                .or_default()
                .push(mime.to_owned());
        }
    }
    types
}

/// 縮圖程式的設定檔：能處理的類型與要執行的指令。
fn thumbnailer(entry: &str) -> Option<(Vec<&str>, &str)> {
    let value = |key: &str| {
        entry
            .lines()
            .find_map(|line| line.strip_prefix(key)?.trim_start().strip_prefix('='))
            .map(str::trim)
    };
    let types = value("MimeType")?.split(';').filter(|m| !m.is_empty());
    Some((types.collect(), value("Exec")?))
}

/// 副檔名對應的縮圖指令。
fn commands() -> &'static HashMap<String, Vec<String>> {
    static COMMANDS: OnceLock<HashMap<String, Vec<String>>> = OnceLock::new();
    COMMANDS.get_or_init(|| {
        let mut by_type: HashMap<String, Vec<String>> = HashMap::new();
        let mut types: HashMap<String, Vec<String>> = HashMap::new();
        for dir in data_dirs() {
            for file in fs::read_dir(dir.join("thumbnailers"))
                .into_iter()
                .flatten()
                .flatten()
            {
                let Ok(text) = fs::read_to_string(file.path()) else {
                    continue;
                };
                let Some((mimes, command)) = thumbnailer(&text) else {
                    continue;
                };
                for mime in mimes {
                    let commands = by_type.entry(mime.to_owned()).or_default();
                    if !commands.iter().any(|c| c == command) {
                        commands.push(command.to_owned());
                    }
                }
            }
            if let Ok(globs) = fs::read_to_string(dir.join("mime/globs2")) {
                for (extension, mimes) in mime_types(&globs) {
                    types.entry(extension).or_default().extend(mimes);
                }
            }
        }
        types
            .into_iter()
            .filter_map(|(extension, mimes)| {
                let commands: Vec<String> = mimes
                    .iter()
                    .filter_map(|mime| by_type.get(mime))
                    .flatten()
                    .cloned()
                    .collect();
                (!commands.is_empty()).then_some((extension, commands))
            })
            .collect()
    })
}

/// 用系統安裝的縮圖程式產生。
fn system(path: &Path, extension: &str, size: usize) -> Option<DynamicImage> {
    let commands = commands().get(extension)?;
    let scratch = Scratch::new()?;
    let output = scratch.0.join("thumbnail.png");
    commands.iter().find_map(|command| {
        let mut words = command.split_whitespace();
        let mut command = Command::new(words.next()?);
        for word in words {
            match word {
                "%s" => command.arg(size.to_string()),
                "%u" => command.arg(format!("file://{}", encode(path))),
                "%i" => command.arg(path),
                "%o" => command.arg(&output),
                word => command.arg(word),
            };
        }
        run(&mut command).then(|| decode(&output)).flatten()
    })
}

fn is_office(extension: &str) -> bool {
    matches!(
        extension,
        "doc"
            | "docx"
            | "docm"
            | "dot"
            | "dotx"
            | "odt"
            | "ott"
            | "xls"
            | "xlsx"
            | "xlsm"
            | "xlsb"
            | "ods"
            | "ots"
            | "ppt"
            | "pptx"
            | "pptm"
            | "pps"
            | "ppsx"
            | "odp"
            | "otp"
            | "odg"
            | "vsd"
            | "vsdx"
    )
}

/// 用 LibreOffice 轉出第一頁。結果留在快取資料夾，同一份文件不必再轉。
fn office(path: &Path, size: usize) -> Option<DynamicImage> {
    static RUNNING: Mutex<()> = Mutex::new(());
    static WANTED: AtomicU64 = AtomicU64::new(0);

    let dirs = directories::ProjectDirs::from("", "", "mfm")?;
    let cache = dirs.cache_dir().join("documents");
    let meta = path.metadata().ok()?;
    let mut hasher = DefaultHasher::new();
    (path, meta.len(), meta.mtime(), meta.mtime_nsec()).hash(&mut hasher);
    let cached = cache.join(format!("{:016x}.png", hasher.finish()));
    if let Some(image) = decode(&cached) {
        return Some(image);
    }
    let preview = size >= LARGE;
    let ticket = if preview {
        WANTED.fetch_add(1, Ordering::Relaxed) + 1
    } else {
        0
    };
    // 同一份使用者設定只能有一個 LibreOffice 在用
    let _running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    // 等待期間使用者已經選了別的文件
    if preview && WANTED.load(Ordering::Relaxed) != ticket {
        return None;
    }
    let scratch = Scratch::new()?;
    // 用自己的設定，不影響使用者正開著的 LibreOffice，也不會執行文件裡的巨集
    let profile = encode(&dirs.cache_dir().join("libreoffice"));
    let converted = run(Command::new("soffice")
        .arg(format!("-env:UserInstallation=file://{profile}"))
        .args([
            "--headless",
            "--norestore",
            "--convert-to",
            "png",
            "--outdir",
        ])
        .arg(&scratch.0)
        .arg(path));
    if !converted {
        return None;
    }
    let output = fs::read_dir(&scratch.0).ok()?.flatten().next()?.path();
    let image = decode(&output)?;
    let _ = store(&output, &cache, &cached);
    Some(image)
}

/// 存進快取，並刪掉最舊的。
fn store(output: &Path, cache: &Path, cached: &Path) -> std::io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(cache)?;
    fs::copy(output, cached)?;
    let mut files: Vec<_> = fs::read_dir(cache)?
        .flatten()
        .filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path())))
        .collect();
    files.sort_unstable();
    for (_, old) in files.iter().rev().skip(CACHED) {
        fs::remove_file(old)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinks_images_but_never_enlarges_them() {
        let image = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/images/main.png");
        let (width, height, pixels) = thumbnail(&image, 200).unwrap();
        assert!(width == 200 && height < 200);
        assert_eq!(pixels.len(), width * height * 4);
        let icon = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icon-24.png");
        let (width, height) = image::image_dimensions(&icon).unwrap();
        let found = thumbnail(&icon, 200).unwrap();
        assert_eq!((found.0, found.1), (width as usize, height as usize));
    }

    #[test]
    fn colors_are_premultiplied() {
        let image = image::RgbaImage::from_pixel(1, 1, image::Rgba([200, 100, 0, 128]));
        let (_, _, pixels) = pixels(image.into(), 8);
        assert_eq!(pixels, [100, 50, 0, 128]);
    }

    #[test]
    fn reads_system_tables() {
        let types = mime_types("# 註解\n50:application/pdf:*.pdf\n50:text/x-c:*.C:cs\n");
        assert_eq!(types["pdf"], ["application/pdf"]);
        assert_eq!(types["c"], ["text/x-c"]);
        let entry = "[Thumbnailer Entry]\nTryExec=x\nExec=x -s %s %u %o\nMimeType=a/b;c/d;\n";
        assert_eq!(
            thumbnailer(entry),
            Some((vec!["a/b", "c/d"], "x -s %s %u %o"))
        );
    }

    #[test]
    fn a_missing_program_is_not_an_error() {
        assert!(!run(&mut Command::new("mfm-沒有這個程式")));
        assert!(!run(&mut Command::new("false")));
        assert!(run(&mut Command::new("true")));
    }
}
