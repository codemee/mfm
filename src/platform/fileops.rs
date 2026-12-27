//! 移到垃圾桶、從垃圾桶還原與清空、永久刪除、複製、搬移、重新命名與復原（macOS 與 Linux 共用）。每個操作在自己的執行緒上執行，
//! 介面（進度、同名衝突、錯誤）由各系統的 `dialogs` 顯示。

use std::collections::HashMap;
use std::io::{ErrorKind, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::native::copy::rename_exclusive;
use super::native::{dialogs, trash, trash_items, untrashed, with_pool};
use super::transfer::{self as engine, Answer, Cancelled, Job, Kind, Progress, display_name};
use super::undo::{self, Step};
use crate::i18n::{fill, t};

type Done = Box<dyn FnOnce() + Send>;

pub(super) fn spawn(work: impl FnOnce() + Send + 'static, done: Done) {
    std::thread::spawn(move || {
        with_pool(work);
        done();
    });
}

/// 執行期間顯示進度視窗。
pub(super) fn with_progress<T>(title: &'static str, work: impl FnOnce(&Progress) -> T) -> T {
    /// 就算途中發生 panic，也要關掉視窗。
    struct Finish(Arc<Progress>);
    impl Drop for Finish {
        fn drop(&mut self) {
            self.0.finished.store(true, Ordering::Relaxed);
        }
    }
    let finish = Finish(Arc::default());
    dialogs::show_progress(title, finish.0.clone());
    work(&finish.0)
}

/// 對話框標題用：單一項目顯示名稱，多個顯示數量。
fn summary(paths: &[PathBuf]) -> String {
    match paths {
        [path] => fill("「{name}」", &[("name", display_name(path))]),
        _ => fill("{count} 個項目", &[("count", paths.len().to_string())]),
    }
}

fn remove_all(paths: &[PathBuf]) {
    let mut errors = Vec::new();
    with_progress("正在刪除", |progress| {
        for path in paths {
            if engine::remove(path, progress, &mut errors).is_err() {
                break;
            }
        }
    });
    dialogs::report("有些項目無法刪除", &errors);
}

/// 壓縮選取的項目，壓縮檔放在同一個資料夾。
pub(super) fn compress(paths: Vec<PathBuf>, done: Done) {
    let work = move || {
        let result = with_progress("正在壓縮", |p| super::compress::compress(&paths, p));
        match result {
            Ok(file) => undo::record(file.map(Step::Created).into_iter().collect()),
            Err(error) => dialogs::message(t("無法壓縮").to_owned(), error.to_string()),
        }
    };
    spawn(work, done);
}

/// 在資料夾裡建立「新增資料夾」，名稱重複時加上編號。
pub(super) fn new_folder(parents: Vec<PathBuf>, done: Done) {
    let work = move || {
        for parent in parents {
            let mut target = parent.join(t("新增資料夾"));
            if target.symlink_metadata().is_ok() {
                target = engine::unique(&target, true, false);
            }
            match std::fs::create_dir(&target) {
                Ok(()) => undo::record(vec![Step::Created(target)]),
                Err(error) => {
                    let title = t("無法新增資料夾").to_owned();
                    dialogs::message(title, error.to_string());
                }
            }
        }
    };
    spawn(work, done);
}

fn confirm_removal(paths: &[PathBuf], detail: &'static str) -> bool {
    let title = fill("要永久刪除{items}嗎？", &[("items", summary(paths))]);
    dialogs::confirm(title, t(detail).to_owned(), t("永久刪除"))
}

pub fn delete(paths: Vec<PathBuf>, permanent: bool, done: Done) {
    let work = move || {
        if permanent {
            if confirm_removal(&paths, "這個動作無法復原。") {
                remove_all(&paths);
            }
            return;
        }
        let mut errors = Vec::new();
        let mut unsupported = Vec::new();
        let mut steps = Vec::new();
        with_progress("正在移到垃圾桶", |progress| {
            for path in &paths {
                if progress.cancelled() {
                    break;
                }
                progress.set_name(path);
                match trash(path) {
                    Ok(bin) => steps.push(Step::Trashed {
                        from: path.clone(),
                        bin,
                    }),
                    Err(e) if e.kind() == ErrorKind::Unsupported => unsupported.push(path.clone()),
                    Err(e) => errors.push((path.clone(), e.to_string())),
                }
            }
        });
        undo::record(steps);
        dialogs::report("有些項目無法移到垃圾桶", &errors);
        if !unsupported.is_empty()
            && confirm_removal(&unsupported, "這個磁碟沒有垃圾桶，刪除後無法復原。")
        {
            remove_all(&unsupported);
        }
    };
    spawn(work, done);
}

/// 撞名時詢問；「套用到其他同名項目」依種類分開記：取代檔案不代表同意合併資料夾。
fn ask_conflicts() -> impl FnMut(&Path, &Path, Kind) -> Answer {
    let mut remembered: HashMap<&'static str, Answer> = HashMap::new();
    move |source, target, kind| {
        let key = match kind {
            Kind::File => "file",
            Kind::Folder => "folder",
            Kind::Mixed => "mixed",
        };
        if let Some(&answer) = remembered.get(key) {
            return answer;
        }
        let (answer, all) = dialogs::ask_conflict(source, target, kind);
        if all {
            remembered.insert(key, answer);
        }
        answer
    }
}

pub fn transfer(paths: Vec<PathBuf>, folder: PathBuf, moving: bool, done: Done) {
    let title = if moving {
        "正在搬移"
    } else {
        "正在複製"
    };
    let work = move || {
        let errors = with_progress(title, |progress| {
            if engine::needs_copy(&paths, &folder, moving) {
                let total = engine::measure(&paths, progress);
                progress.total.store(total, Ordering::Relaxed);
            }
            let mut job = Job {
                progress,
                ask: &mut ask_conflicts(),
                trash: &trash,
                errors: Vec::new(),
                steps: Vec::new(),
            };
            // 取消時已經完成的項目保留，沒做完的不留下痕跡
            let _ = job.run(&paths, &folder, moving);
            undo::record(job.steps);
            job.errors
        });
        let title = if moving {
            "有些項目無法搬移"
        } else {
            "有些項目無法複製"
        };
        dialogs::report(title, &errors);
    };
    spawn(work, done);
}

/// 名稱不能用時回傳原因。
fn invalid_name(name: &str) -> Option<&'static str> {
    if name.trim().is_empty() || name == "." || name == ".." {
        Some(t("名稱不能是空白或只有點。"))
    } else if name.contains(['/', '\0']) {
        Some(t("名稱不能包含「/」。"))
    } else {
        None
    }
}

fn rename_item(path: &Path, name: &str) -> Result<()> {
    let target = path.with_file_name(name);
    match rename_exclusive(path, &target) {
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            // 只改大小寫時，不分大小寫的磁碟會說目標已經存在
            let old = path.file_name().unwrap_or_default().to_string_lossy();
            let same = old != name
                && old.to_lowercase() == name.to_lowercase()
                && engine::same_file(&path.symlink_metadata()?, &target.symlink_metadata()?);
            if same {
                std::fs::rename(path, &target)
            } else {
                Err(e)
            }
        }
        result => result,
    }
}

pub fn rename(path: PathBuf, name: String, done: Done) {
    let work = move || {
        let title = || {
            fill(
                "無法把「{old}」改名為「{new}」",
                &[("old", display_name(&path)), ("new", name.clone())],
            )
        };
        if display_name(&path) == name {
            return;
        }
        if let Some(reason) = invalid_name(&name) {
            dialogs::message(title(), reason.to_owned());
            return;
        }
        match rename_item(&path, &name) {
            Ok(()) => undo::record(vec![Step::Moved {
                to: path.with_file_name(&name),
                from: path,
            }]),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                dialogs::message(title(), t("這個位置已經有同名的項目。").to_owned());
            }
            Err(e) => dialogs::message(title(), e.to_string()),
        }
    };
    spawn(work, done);
}

/// 把垃圾桶裡的項目放回去；每一項是（在垃圾桶裡的位置, 原本的位置）。
pub fn restore(items: Vec<(PathBuf, PathBuf)>, done: Done) {
    let work = move || {
        let (errors, steps) = with_progress("正在還原", |progress| {
            let mut job = Job {
                progress,
                ask: &mut ask_conflicts(),
                trash: &trash,
                errors: Vec::new(),
                steps: Vec::new(),
            };
            restore_items(&mut job, items);
            (job.errors, job.steps)
        });
        undo::forget_missing();
        undo::record(steps);
        dialogs::report("有些項目無法還原", &errors);
    };
    spawn(work, done);
}

/// 完成後 `job.steps` 是復原用的步驟：把還原的項目再丟回垃圾桶。
fn restore_items(job: &mut Job, items: Vec<(PathBuf, PathBuf)>) {
    // 倒著做的步驟，排反過來才會依照清單的順序
    let steps = items.into_iter().rev();
    let steps = steps.map(|(bin, from)| Step::Trashed { from, bin });
    revert(job, steps.collect());
    for step in &mut job.steps {
        if let Step::Moved { to, .. } = step {
            *step = Step::Created(std::mem::take(to));
        }
    }
}

/// 永久刪除垃圾桶裡的項目；每一項是（在垃圾桶裡的位置, 原本的名稱）。
pub fn purge(items: Vec<(PathBuf, String)>, done: Done) {
    let work = move || {
        let names: Vec<PathBuf> = items.iter().map(|(_, name)| name.into()).collect();
        if confirm_removal(&names, "這個動作無法復原。") {
            purge_items(items.into_iter().map(|(bin, _)| bin).collect());
        }
    };
    spawn(work, done);
}

/// 確認後清空所有磁碟的垃圾桶。
pub fn empty_trash(done: Done) {
    let work = || {
        let items = match trash_items() {
            Ok(items) => items,
            Err(error) => {
                dialogs::message(t("無法清空垃圾桶").to_owned(), error);
                return;
            }
        };
        let count = [("count", items.len().to_string())];
        let detail = fill("{count} 個項目會永久刪除，無法復原。", &count);
        // 只刪確認之前就在裡面的項目，等待回答時才丟進去的留著
        if !items.is_empty()
            && dialogs::confirm(t("要清空垃圾桶嗎？").to_owned(), detail, t("清空垃圾桶"))
        {
            purge_items(items.into_iter().map(|item| item.bin).collect());
        }
    };
    spawn(work, done);
}

fn purge_items(bins: Vec<PathBuf>) {
    remove_all(&bins);
    for bin in &bins {
        if bin.symlink_metadata().is_err() {
            untrashed(bin);
        }
    }
    undo::forget_missing();
}

/// 復原最近一次檔案操作。
pub fn undo(done: Done) {
    let work = || {
        undo::latest(|steps| {
            let (errors, unsupported) = with_progress("正在復原", |progress| {
                let mut job = Job {
                    progress,
                    ask: &mut ask_conflicts(),
                    trash: &trash,
                    errors: Vec::new(),
                    steps: Vec::new(),
                };
                let unsupported = revert(&mut job, steps);
                (job.errors, unsupported)
            });
            dialogs::report("有些項目無法復原", &errors);
            if !unsupported.is_empty()
                && confirm_removal(&unsupported, "這個磁碟沒有垃圾桶，刪除後無法復原。")
            {
                remove_all(&unsupported);
            }
        });
    };
    spawn(work, done);
}

/// 倒著還原每個步驟，回傳因為磁碟沒有垃圾桶而還沒刪除的項目。
fn revert(job: &mut Job, steps: Vec<Step>) -> Vec<PathBuf> {
    // 搬回其他磁碟時要逐檔複製
    let total: u64 = steps
        .iter()
        .filter_map(|step| match step {
            Step::Moved { from, to } | Step::Trashed { from, bin: to } => Some((from, to)),
            Step::Created(_) => None,
        })
        .filter_map(|(from, to)| {
            let paths = std::slice::from_ref(to);
            let folder = from.ancestors().skip(1).find(|p| p.exists())?;
            engine::needs_copy(paths, folder, true).then(|| engine::measure(paths, job.progress))
        })
        .sum();
    job.progress.total.store(total, Ordering::Relaxed);
    let mut unsupported = Vec::new();
    for step in steps.into_iter().rev() {
        if job.progress.cancelled() {
            break;
        }
        match step {
            Step::Created(path) => {
                job.progress.set_name(&path);
                match (job.trash)(&path) {
                    Ok(_) => {}
                    Err(e) if e.kind() == ErrorKind::Unsupported => unsupported.push(path),
                    Err(e) => job.errors.push((path, e.to_string())),
                }
            }
            Step::Moved { from, to } => {
                if put_back(job, &to, &from).is_err() {
                    break;
                }
            }
            Step::Trashed { from, bin } => match put_back(job, &bin, &from) {
                Ok(true) => untrashed(&bin),
                Ok(false) => {}
                Err(Cancelled) => break,
            },
        }
    }
    unsupported
}

/// 把 `now` 搬回 `origin`；原來的位置有別的項目時詢問，不會直接覆蓋。
fn put_back(job: &mut Job, now: &Path, origin: &Path) -> std::result::Result<bool, Cancelled> {
    let prepared = now.symlink_metadata().and_then(|meta| {
        // 合併資料夾之後，原本的資料夾已經刪除
        if let Some(parent) = origin.parent() {
            std::fs::create_dir_all(parent)?;
        }
        Ok(meta)
    });
    let meta = match prepared {
        Ok(meta) => meta,
        Err(error) => {
            job.errors.push((origin.to_path_buf(), error.to_string()));
            return Ok(false);
        }
    };
    // 改名改回去；只差大小寫時不能當成撞名
    if now.parent() == origin.parent()
        && let Some(name) = origin.file_name().and_then(|n| n.to_str())
        && rename_item(now, name).is_ok()
    {
        return Ok(true);
    }
    job.place(now, origin.to_path_buf(), &meta, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 執行 `work` 之後復原，回傳復原時的錯誤數。垃圾桶用 `dir` 裡的資料夾代替。
    fn undo_after(dir: &Path, answer: Answer, work: impl FnOnce(&mut Job)) -> usize {
        let progress = Progress::default();
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let mut job = Job {
            progress: &progress,
            ask: &mut |_, _, _| answer,
            trash: &|path| {
                let target = engine::unique(&bin.join(path.file_name().unwrap()), false, false);
                std::fs::rename(path, &target).map(|()| target)
            },
            errors: Vec::new(),
            steps: Vec::new(),
        };
        work(&mut job);
        assert!(job.errors.is_empty(), "{:?}", job.errors);
        let steps = std::mem::take(&mut job.steps);
        assert!(revert(&mut job, steps).is_empty());
        job.errors.len()
    }

    /// 資料夾裡所有檔案的相對路徑與內容。
    fn tree(dir: &Path) -> Vec<(PathBuf, String)> {
        let mut found = Vec::new();
        let mut queue = vec![dir.to_path_buf()];
        while let Some(folder) = queue.pop() {
            for item in std::fs::read_dir(folder).unwrap() {
                let path = item.unwrap().path();
                if path.is_dir() {
                    queue.push(path);
                } else {
                    let text = std::fs::read_to_string(&path).unwrap();
                    found.push((path.strip_prefix(dir).unwrap().to_path_buf(), text));
                }
            }
        }
        found.sort();
        found
    }

    /// 複製與搬移，連同取代、合併、保留兩者，復原後都要和原來一模一樣。
    #[test]
    fn undo_restores_everything() {
        for moving in [false, true] {
            for answer in [Answer::Overwrite, Answer::KeepBoth, Answer::Skip] {
                let name = format!("mfm-undo-{moving}-{answer:?}-{}", std::process::id());
                let dir = std::env::temp_dir().join(name);
                let _ = std::fs::remove_dir_all(&dir);
                let work = dir.join("work");
                for (path, text) in [
                    ("from/a.txt", "新"),
                    ("from/only.txt", "o"),
                    ("from/d/x.txt", "新 x"),
                    ("from/d/sub/y.txt", "y"),
                    ("to/a.txt", "舊"),
                    ("to/d/x.txt", "舊 x"),
                    ("to/d/z.txt", "z"),
                ] {
                    let path = work.join(path);
                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                    std::fs::write(path, text).unwrap();
                }
                let work = work.canonicalize().unwrap();
                let before = tree(&work);
                let sources = ["a.txt", "only.txt", "d"].map(|n| work.join("from").join(n));
                let errors = undo_after(&dir, answer, |job| {
                    job.run(&sources, &work.join("to"), moving).unwrap();
                    assert_ne!(tree(&work), before);
                });
                assert_eq!(errors, 0);
                assert_eq!(tree(&work), before, "{moving} {answer:?}");
                std::fs::remove_dir_all(dir).unwrap();
            }
        }
    }

    #[test]
    fn undo_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("mfm-undo-taken-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
        std::fs::write(&b, "搬走的").unwrap();
        std::fs::write(&a, "後來的").unwrap();
        let step = |from: &Path, to: &Path| Step::Moved {
            from: from.to_path_buf(),
            to: to.to_path_buf(),
        };
        undo_after(&dir, Answer::KeepBoth, |job| job.steps.push(step(&a, &b)));
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "後來的");
        assert_eq!(
            std::fs::read_to_string(dir.join("a 2.txt")).unwrap(),
            "搬走的"
        );
        // 只差大小寫的改名，以及已經不見的項目
        rename_item(&a, "A.txt").unwrap();
        let upper = dir.join("A.txt");
        let errors = undo_after(&dir, Answer::Stop, |job| {
            job.steps.push(step(&dir.join("x"), &dir.join("不見了")));
            job.steps.push(step(&a, &upper));
        });
        assert_eq!(errors, 1);
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(names.contains(&"a.txt".into()) && !names.contains(&"A.txt".into()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 從垃圾桶還原；再復原一次就回到垃圾桶。
    #[test]
    fn restoring_can_be_undone() {
        let dir = std::env::temp_dir().join(format!("mfm-restore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bin = dir.join("bin");
        std::fs::create_dir_all(bin.join("d")).unwrap();
        std::fs::write(bin.join("a.2.txt"), "丟掉的").unwrap();
        std::fs::write(bin.join("d/x.txt"), "x").unwrap();
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let file = dir.join("work/a.txt");
        std::fs::write(&file, "後來的").unwrap();
        // 原本的資料夾不見了要重新建立
        let folder = dir.join("work/gone/d");
        let errors = undo_after(&dir, Answer::Overwrite, |job| {
            let items = vec![
                (bin.join("a.2.txt"), file.clone()),
                (bin.join("d"), folder.clone()),
            ];
            restore_items(job, items);
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "丟掉的");
            assert_eq!(std::fs::read_to_string(folder.join("x.txt")).unwrap(), "x");
        });
        assert_eq!(errors, 0);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "後來的");
        assert!(!folder.exists() && bin.join("d 2/x.txt").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 真正的垃圾桶：列得出來，刪除後連紀錄都不留。
    #[test]
    fn lists_and_purges_the_trash() {
        let base = directories::BaseDirs::new().unwrap();
        let name = format!(".mfm-purge-{}", std::process::id());
        let dir = base.home_dir().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.canonicalize().unwrap().join("mfm 清除測試.txt");
        std::fs::write(&file, "內容").unwrap();
        let bin = trash(&file).unwrap();
        // macOS 可能不允許讀取垃圾桶
        if let Ok(items) = trash_items() {
            let item = items.iter().find(|i| i.bin == bin).unwrap();
            if cfg!(target_os = "linux") {
                assert_eq!(item.from.as_ref(), Some(&file));
            }
        }
        purge_items(vec![bin.clone()]);
        assert!(bin.symlink_metadata().is_err());
        if let Ok(items) = trash_items() {
            assert!(items.iter().all(|i| i.bin != bin));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 經過真正的垃圾桶再放回來。
    #[test]
    fn undo_takes_items_out_of_the_trash() {
        // 暫存資料夾可能在沒有垃圾桶的磁碟上
        let base = directories::BaseDirs::new().unwrap();
        let dir = base
            .home_dir()
            .join(format!(".mfm-undo-trash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("mfm 復原測試.txt");
        std::fs::write(&file, "內容").unwrap();
        let bin = trash(&file).unwrap();
        assert!(!file.exists());
        undo_after(&dir, Answer::Stop, |job| {
            job.steps.push(Step::Trashed {
                from: file.clone(),
                bin: bin.clone(),
            });
        });
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "內容");
        assert!(bin.symlink_metadata().is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rename_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("mfm-rename-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        assert!(rename_item(&a, "b.txt").is_err());
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "b");
        // 只改大小寫
        rename_item(&a, "A.txt").unwrap();
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(names.contains(&"A.txt".into()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_bad_names() {
        for name in ["", " ", ".", "..", "a/b"] {
            assert!(invalid_name(name).is_some(), "{name}");
        }
        assert!(invalid_name("中文.txt").is_none());
    }
}
