//! 讀取 Finder 的 `.DS_Store`。垃圾桶裡的項目原本在哪裡，macOS 只記在這個檔案。
//!
//! 格式沒有公開，依照 `ds_store`（Python）等專案整理的結果：檔案分成許多區塊，
//! 其中 `DSDB` 是一棵 B 樹，每筆紀錄是「檔名、四個字元的欄位、值」。

use std::collections::HashMap;

/// 「放回原處」的位置與名稱。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PutBack {
    /// 原本的資料夾，相對於磁碟的最上層。
    pub folder: String,
    /// 原本的名稱；和垃圾桶裡的名稱可能不同。
    pub name: String,
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let bytes = self.data.get(self.at..self.at.checked_add(count)?)?;
        self.at += count;
        Some(bytes)
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }

    /// 長度（字元數）加上 UTF-16。
    fn text(&mut self) -> Option<String> {
        let count = self.u32()? as usize;
        let bytes = self.take(count.checked_mul(2)?)?;
        let units = bytes.as_chunks::<2>().0.iter();
        let units: Vec<u16> = units.map(|&b| u16::from_be_bytes(b)).collect();
        Some(String::from_utf16_lossy(&units))
    }
}

struct Store<'a> {
    data: &'a [u8],
    blocks: Vec<u32>,
    found: HashMap<String, PutBack>,
    /// 還能再讀幾個節點；檔案損壞時才不會繞圈子。
    budget: usize,
}

impl<'a> Store<'a> {
    fn block(&self, number: u32) -> Option<Reader<'a>> {
        let address = *self.blocks.get(number as usize)?;
        // 低 5 位元是大小（2 的次方），其餘是位置；位置從第 4 個位元組起算
        let start = (address & !0x1f) as usize + 4;
        let end = start.checked_add(1usize.checked_shl(address & 0x1f)?)?;
        let data = self.data.get(start..end.min(self.data.len()))?;
        Some(Reader { data, at: 0 })
    }

    fn node(&mut self, number: u32) -> Option<()> {
        self.budget = self.budget.checked_sub(1)?;
        let mut node = self.block(number)?;
        let last = node.u32()?;
        for _ in 0..node.u32()? {
            if last != 0 {
                let child = node.u32()?;
                self.node(child)?;
            }
            self.record(&mut node)?;
        }
        if last != 0 {
            self.node(last)?;
        }
        Some(())
    }

    fn record(&mut self, node: &mut Reader) -> Option<()> {
        let file = node.text()?;
        let field = node.take(4)?;
        match node.take(4)? {
            b"bool" => _ = node.take(1)?,
            b"long" | b"shor" | b"type" => _ = node.take(4)?,
            b"comp" | b"dutc" => _ = node.take(8)?,
            b"blob" => {
                let length = node.u32()? as usize;
                node.take(length)?;
            }
            b"ustr" => {
                let value = node.text()?;
                match field {
                    b"ptbL" => self.found.entry(file).or_default().folder = value,
                    b"ptbN" => self.found.entry(file).or_default().name = value,
                    _ => {}
                }
            }
            _ => return None,
        }
        Some(())
    }
}

/// 以垃圾桶裡的檔名為鍵；看不懂的部分略過，已經讀到的仍然回傳。
pub fn put_back(data: &[u8]) -> HashMap<String, PutBack> {
    let mut store = Store {
        data,
        blocks: Vec::new(),
        found: HashMap::new(),
        budget: 0,
    };
    let _ = read(&mut store);
    store.found
}

fn read(store: &mut Store) -> Option<()> {
    let mut header = Reader {
        data: store.data,
        at: 4,
    };
    if header.take(4)? != b"Bud1" {
        return None;
    }
    let mut root = Reader {
        data: store.data,
        at: header.u32()? as usize + 4,
    };
    let count = root.u32()? as usize;
    root.u32()?;
    let table = root.at;
    let addresses = root.take(count.checked_mul(4)?)?;
    let addresses = addresses.as_chunks::<4>().0.iter();
    store.blocks = addresses.map(|&b| u32::from_be_bytes(b)).collect();
    store.budget = count;
    // 位置表以 256 個為單位
    root.at = table + count.next_multiple_of(256) * 4;
    for _ in 0..root.u32()? {
        let length = root.take(1)?[0] as usize;
        let name = root.take(length)?;
        let number = root.u32()?;
        if name == b"DSDB" {
            let first = store.block(number)?.u32()?;
            return store.node(first);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 用 Python 的 `ds_store` 產生，分成兩層、好幾個節點。
    const SAMPLE: &[u8] = include_bytes!("testdata/trash.DS_Store");

    #[test]
    fn reads_where_items_came_from() {
        let found = put_back(SAMPLE);
        assert_eq!(found.len(), 61);
        assert_eq!(
            found["報告 10-20-30.txt"],
            PutBack {
                folder: "Users/me/文件/".into(),
                name: "報告.txt".into(),
            }
        );
        assert_eq!(found["file 59.txt"].folder, "Users/me/Desktop/59/");
    }

    #[test]
    fn damaged_files_are_harmless() {
        assert!(put_back(b"").is_empty());
        assert!(put_back(&[0xff; 64]).is_empty());
        for length in (0..SAMPLE.len()).step_by(97) {
            put_back(&SAMPLE[..length]);
            let mut broken = SAMPLE.to_vec();
            broken[length] ^= 0xff;
            put_back(&broken);
        }
    }
}
