//! 縮圖的背景載入與快取。後要求的先處理，捲動中看得到的項目最快出現。

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::SystemTime;

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};

use crate::platform;

const WORKERS: usize = 3;
/// 排隊超過這個數量時放棄最早的要求（多半已經捲出畫面）。
const QUEUE_LIMIT: usize = 200;
/// 快取超過這個數量時丟掉最久沒用到的。
const CACHE_LIMIT: usize = 600;

/// 路徑、修改時間（檔案改變後重新產生）、邊長。
type Key = (PathBuf, Option<SystemTime>, usize);
type Queue = Arc<(Mutex<VecDeque<Key>>, Condvar)>;
type Loaded = (Key, Option<platform::Pixels>);

struct Slot {
    texture: Option<TextureHandle>,
    used: u64,
}

pub struct Thumbs {
    slots: HashMap<Key, Slot>,
    queue: Queue,
    results: (Sender<Loaded>, Receiver<Loaded>),
    workers: usize,
    frame: u64,
}

impl Default for Thumbs {
    fn default() -> Self {
        Self {
            slots: HashMap::new(),
            queue: Arc::default(),
            results: channel(),
            workers: 0,
            frame: 0,
        }
    }
}

/// 有些顯示卡讀整塊全透明的貼圖區域時會讀出雜色（資料夾圖示上下出現紅色塊）。
/// 把全透明像素隔一格改成 1/255 的黑色，肉眼看不出來，區塊內容就不會全部相同。
pub fn break_up_transparency(width: usize, pixels: &mut [u8]) {
    for (i, p) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        if p[3] == 0 && (i % width + i / width).is_multiple_of(2) {
            *p = [0, 0, 0, 1];
        }
    }
}

/// 把預乘 alpha 的像素上傳成貼圖。
pub fn upload(ctx: &egui::Context, (w, h, mut pixels): platform::Pixels) -> TextureHandle {
    break_up_transparency(w, &mut pixels);
    let image = ColorImage::from_rgba_premultiplied([w, h], &pixels);
    ctx.load_texture("thumbnail", image, TextureOptions::LINEAR)
}

impl Thumbs {
    /// 每一幀開始時呼叫：接收背景結果並整理快取。
    pub fn begin_frame(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        while let Ok((key, pixels)) = self.results.1.try_recv() {
            if let Some(slot) = self.slots.get_mut(&key) {
                slot.texture = pixels.map(|p| upload(ctx, p));
            }
        }
        if self.slots.len() > CACHE_LIMIT {
            let mut used: Vec<u64> = self.slots.values().map(|s| s.used).collect();
            used.sort_unstable();
            // 這一幀用到的一定保留
            let threshold = used[used.len() - CACHE_LIMIT / 2].min(self.frame - 1);
            self.slots.retain(|_, s| s.used >= threshold);
        }
    }

    /// 回傳已經載好的縮圖；還沒有就排入背景工作。
    pub fn get(
        &mut self,
        ctx: &egui::Context,
        path: &Path,
        modified: Option<SystemTime>,
        size: usize,
    ) -> Option<TextureHandle> {
        let key = (path.to_path_buf(), modified, size);
        if let Some(slot) = self.slots.get_mut(&key) {
            slot.used = self.frame;
            return slot.texture.clone();
        }
        self.start_workers(ctx);
        self.slots.insert(
            key.clone(),
            Slot {
                texture: None,
                used: self.frame,
            },
        );
        let (queue, ready) = &*self.queue;
        let mut queue = queue.lock().unwrap_or_else(|e| e.into_inner());
        queue.push_back(key);
        if queue.len() > QUEUE_LIMIT
            && let Some(dropped) = queue.pop_front()
        {
            // 移除紀錄，下次看到時可以再要求
            self.slots.remove(&dropped);
        }
        ready.notify_one();
        None
    }

    fn start_workers(&mut self, ctx: &egui::Context) {
        while self.workers < WORKERS {
            self.workers += 1;
            let (queue, results, ctx) = (self.queue.clone(), self.results.0.clone(), ctx.clone());
            std::thread::spawn(move || {
                loop {
                    let key = {
                        let (queue, ready) = &*queue;
                        let mut queue = queue.lock().unwrap_or_else(|e| e.into_inner());
                        loop {
                            match queue.pop_back() {
                                Some(key) => break key,
                                None => {
                                    queue = ready.wait(queue).unwrap_or_else(|e| e.into_inner());
                                }
                            }
                        }
                    };
                    let pixels = platform::thumbnail(&key.0, key.2);
                    if results.send((key, pixels)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            });
        }
    }
}
