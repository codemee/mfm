//! 復原紀錄（各平台共用）：檔案操作完成後記下做了哪些事，復原時倒著做回去。
//!
//! 紀錄只留在記憶體，關閉程式就清空。實際的還原由各平台的 `fileops` 執行。

#[cfg(any(windows, test))]
use std::collections::{HashMap, HashSet};
#[cfg(any(windows, test))]
use std::path::Path;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

/// 最多可以往回復原幾次。
const LIMIT: usize = 100;

/// 檔案操作裡可以復原的一個步驟。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Step {
    /// 搬移或改名；復原時搬回 `from`。
    Moved { from: PathBuf, to: PathBuf },
    /// 新產生的項目（副本、新資料夾、壓縮檔）；復原時移到垃圾桶，不會永久刪除。
    Created(PathBuf),
    /// 移到垃圾桶，`bin` 是在垃圾桶裡的位置；復原時放回 `from`。
    Trashed { from: PathBuf, bin: PathBuf },
}

/// 每一筆是一次操作的所有步驟，依執行順序排列。
static HISTORY: Mutex<Vec<Vec<Step>>> = Mutex::new(Vec::new());
/// 連按時一次只復原一筆，前一筆做完才輪到下一筆。
static TURN: Mutex<()> = Mutex::new(());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// 記下一次操作；什麼都沒做成時不記。
pub(super) fn record(mut steps: Vec<Step>) {
    // 系統沒有回報垃圾桶裡的位置，放不回來
    steps.retain(|s| !matches!(s, Step::Trashed { bin, .. } if bin.as_os_str().is_empty()));
    if steps.is_empty() {
        return;
    }
    let mut history = lock(&HISTORY);
    if history.len() >= LIMIT {
        history.remove(0);
    }
    history.push(steps);
}

/// 取出最近一次操作交給 `revert`；沒有可以復原的操作時不呼叫。
pub(super) fn latest(revert: impl FnOnce(Vec<Step>)) {
    let _turn = lock(&TURN);
    let steps = lock(&HISTORY).pop();
    if let Some(steps) = steps {
        revert(steps);
    }
}

/// 還在垃圾桶裡、可以復原的項目：在垃圾桶裡的位置對應到原本的位置。
#[cfg(any(target_os = "macos", test))]
pub(super) fn trashed() -> std::collections::HashMap<PathBuf, PathBuf> {
    let history = lock(&HISTORY);
    let steps = history.iter().flatten();
    steps
        .filter_map(|step| match step {
            Step::Trashed { from, bin } => Some((bin.clone(), from.clone())),
            _ => None,
        })
        .collect()
}

/// 從垃圾桶還原或清掉之後呼叫：不在垃圾桶裡的項目不必再復原，
/// 否則 `Ctrl+Z` 會先碰到這些做不了的紀錄。
pub(super) fn forget_missing() {
    lock(&HISTORY).retain_mut(|steps| {
        steps
            .retain(|s| !matches!(s, Step::Trashed { bin, .. } if bin.symlink_metadata().is_err()));
        !steps.is_empty()
    });
}

/// 只差大小寫的改名：不分大小寫的磁碟上，改名後舊名稱仍然查得到。
#[cfg(any(windows, test))]
fn only_case_differs(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

#[cfg(any(windows, test))]
fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// 整理系統回報的步驟：去掉其實沒有完成的（略過、來源刪不掉），
/// 以及上層資料夾已經整個處理、不必再個別還原的內容。
#[cfg(any(windows, test))]
pub(super) fn tidy(mut steps: Vec<Step>) -> Vec<Step> {
    steps.retain(|step| match step {
        // 來源還在表示沒有真的搬走，目標可能是別的檔案
        Step::Moved { from, to } => exists(to) && (!exists(from) || only_case_differs(from, to)),
        Step::Created(path) => exists(path),
        Step::Trashed { bin, .. } => exists(bin),
    });
    let mut moved = HashMap::new();
    let mut created = HashSet::new();
    for step in &steps {
        match step {
            Step::Moved { from, to } => {
                moved.insert(to.clone(), from.clone());
            }
            Step::Created(path) => {
                created.insert(path.clone());
            }
            Step::Trashed { .. } => {}
        }
    }
    steps.retain(|step| match step {
        Step::Moved { from, to } => !to.ancestors().skip(1).any(|folder| {
            let (Some(origin), Ok(rest)) = (moved.get(folder), to.strip_prefix(folder)) else {
                return false;
            };
            origin.join(rest) == *from
        }),
        Step::Created(path) => !path.ancestors().skip(1).any(|f| created.contains(f)),
        Step::Trashed { .. } => true,
    });
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved(from: PathBuf, to: PathBuf) -> Step {
        Step::Moved { from, to }
    }

    #[test]
    fn forgets_items_no_longer_in_the_trash() {
        let bin = std::env::temp_dir().join(format!("mfm-forget-{}", std::process::id()));
        std::fs::write(&bin, "").unwrap();
        let step = |bin: &Path| Step::Trashed {
            from: "原處".into(),
            bin: bin.to_path_buf(),
        };
        let gone = bin.with_extension("不見了");
        record(vec![step(&bin)]);
        record(vec![step(&gone)]);
        forget_missing();
        let known = trashed();
        assert!(known.contains_key(&bin) && !known.contains_key(&gone));
        std::fs::remove_file(&bin).unwrap();
        forget_missing();
        assert!(!trashed().contains_key(&bin));
    }

    #[test]
    fn tidy_keeps_only_what_happened() {
        let dir = std::env::temp_dir().join(format!("mfm-tidy-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("to/d/sub")).unwrap();
        for name in ["to/d/sub/x.txt", "to/y.txt", "to/kept.txt", "kept.txt"] {
            std::fs::write(dir.join(name), "").unwrap();
        }
        let p = |name: &str| dir.join(name);
        // 整個搬走的資料夾只留一步；來源還在、目標不在的都不算
        let steps = tidy(vec![
            moved(p("d/sub/x.txt"), p("to/d/sub/x.txt")),
            moved(p("d"), p("to/d")),
            moved(p("y.txt"), p("to/y.txt")),
            moved(p("kept.txt"), p("to/kept.txt")),
            moved(p("gone.txt"), p("to/gone.txt")),
        ]);
        assert_eq!(
            steps,
            [moved(p("d"), p("to/d")), moved(p("y.txt"), p("to/y.txt"))]
        );
        // 從別處搬進新位置的項目，不能算在上層資料夾裡
        let steps = vec![
            moved(p("d"), p("to/d")),
            moved(p("other.txt"), p("to/d/sub/x.txt")),
        ];
        assert_eq!(tidy(steps.clone()), steps);
        let steps = tidy(vec![
            Step::Created(p("to/d/sub")),
            Step::Created(p("to/d")),
            Step::Created(p("to/none")),
        ]);
        assert_eq!(steps, [Step::Created(p("to/d"))]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
