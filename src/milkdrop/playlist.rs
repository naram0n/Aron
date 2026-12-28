//! Playlists: text files with one preset path per line, relative to the MilkDrop 3 folder.

use std::path::{Path, PathBuf};
use windows::Win32::Globalization::{CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};

/// Which presets to use: 1 all, 2 only `.milk2`, 3 only `.milk`, as in settings.ini.
pub fn wanted(path: &Path, filter: i32) -> bool {
    let ext = path.extension().map(|e| e.to_ascii_lowercase());
    match ext.as_ref().and_then(|e| e.to_str()) {
        Some("milk") => filter != 2,
        Some("milk2") => filter != 3,
        _ => false,
    }
}

/// Text in UTF-8, or in the system's code page, which the original program writes.
pub fn decode(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|e| {
        // Never more UTF-16 units than bytes.
        let mut wide = vec![0; e.as_bytes().len()];
        let flags = MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0);
        let n = unsafe { MultiByteToWideChar(CP_ACP, flags, e.as_bytes(), Some(&mut wide)) };
        String::from_utf16_lossy(&wide[..n as usize])
    })
}

pub fn read(path: &Path) -> std::io::Result<Vec<String>> {
    let text = decode(std::fs::read(path)?);
    Ok(text.lines().map(str::trim).filter(|l| wanted(Path::new(l), 1)).map(str::to_string).collect())
}

pub fn write(path: &Path, items: &[String]) -> Result<(), String> {
    crate::milkdrop::replace_file(path, items.iter().flat_map(|l| [l, "\r\n"]).collect::<String>().as_bytes())
}

/// The path as written in a playlist: relative where possible.
pub fn entry(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('/', "\\")
}

pub fn scan(dir: &Path, filter: i32, subfolders: bool) -> std::io::Result<Vec<PathBuf>> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir)?.flatten() {
        let path = e.path();
        // `file_type` does not follow links, so a link cannot send us in circles.
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            if subfolders {
                out.extend(scan(&path, filter, true).unwrap_or_default());
            }
        } else if wanted(&path, filter) {
            out.push(path);
        }
    }
    Ok(out)
}

#[derive(Clone, Copy)]
pub enum Move {
    Up,
    Down,
    Top,
    Bottom,
}

/// Moves the selected rows and returns where they are now.
pub fn shift(items: &mut Vec<String>, selected: &[usize], to: Move) -> Vec<usize> {
    let n = items.len();
    let mut on = vec![false; n];
    selected.iter().filter(|&&i| i < n).for_each(|&i| on[i] = true);
    let mut order: Vec<usize> = (0..n).collect();
    match to {
        Move::Up => (1..n).for_each(|i| if on[order[i]] && !on[order[i - 1]] { order.swap(i, i - 1) }),
        Move::Down => (1..n).rev().for_each(|i| if on[order[i - 1]] && !on[order[i]] { order.swap(i, i - 1) }),
        Move::Top => order.sort_by_key(|&i| !on[i]),
        Move::Bottom => order.sort_by_key(|&i| on[i]),
    }
    *items = order.iter().map(|&i| std::mem::take(&mut items[i])).collect();
    (0..n).filter(|&i| on[order[i]]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_move_together() {
        for (selected, to, want, now) in [
            (&[1, 2][..], Move::Up, "bcad", &[0, 1][..]),
            (&[0, 1], Move::Up, "abcd", &[0, 1]),
            (&[1, 2], Move::Down, "adbc", &[2, 3]),
            (&[3], Move::Down, "abcd", &[3]),
            (&[1, 3], Move::Top, "bdac", &[0, 1]),
            (&[0, 2], Move::Bottom, "bdac", &[2, 3]),
        ] {
            let mut v: Vec<String> = "abcd".chars().map(String::from).collect();
            assert_eq!(shift(&mut v, selected, to), now);
            assert_eq!(v.concat(), want);
        }
    }

    #[test]
    fn files_round_trip() {
        let dir = std::env::temp_dir().join(format!("milkdrop-rs-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        for f in ["a.milk", "b.MILK2", "c.txt", "sub/d.milk"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        let count = |filter, sub| scan(&dir, filter, sub).unwrap().len();
        assert_eq!([count(1, false), count(1, true), count(2, true), count(3, true)], [2, 3, 1, 2]);
        let list = dir.join("list.txt");
        let items = [entry(&dir, &dir.join("sub/d.milk")), "X:\\caf\u{e9}.milk2".to_string()];
        assert_eq!(items[0], "sub\\d.milk");
        write(&list, &items).unwrap();
        assert_eq!(read(&list).unwrap(), items);
        std::fs::write(&list, b"caf\xe9.milk\r\n\r\nnotes\r\n").unwrap();
        // The accent depends on the system's code page.
        let old = read(&list).unwrap();
        assert!(old.len() == 1 && old[0].starts_with("caf") && old[0].ends_with(".milk"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
