//! Escolha do mouse a capturar, pelo sysfs (sem abrir nenhum nó).
//!
//! Regra (adaptada do CursorPie, MIT, ver `sys.rs`): só dispositivos físicos — nunca um caminho sob
//! `/devices/virtual/` (é assim que o próprio clone, o ydotool e similares aparecem) — com REL_X,
//! REL_Y, BTN_LEFT, BTN_SIDE ou BTN_EXTRA, e sem eixos absolutos.

use crate::sys::{BTN_EXTRA, BTN_LEFT, BTN_SIDE, REL_X, REL_Y};
use std::path::{Path, PathBuf};

/// Bitmap do sysfs (`capabilities/*`): palavras hexadecimais de 64 bits, a mais significativa
/// primeiro.
pub fn parse_caps(s: &str) -> Vec<u64> {
    let mut words: Vec<u64> = s
        .split_whitespace()
        .map(|w| u64::from_str_radix(w, 16).unwrap_or(0))
        .collect();
    words.reverse();
    words
}

pub fn has(words: &[u64], bit: u16) -> bool {
    let (w, b) = (bit as usize / 64, bit as usize % 64);
    words.get(w).is_some_and(|x| x & (1u64 << b) != 0)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Ok,
    Virtual,
    NoRelXY,
    NoLeft,
    NoSideButtons,
    HasAbs,
}

pub fn judge(is_virtual: bool, key: &str, rel: &str, abs: &str) -> Verdict {
    let (key, rel, abs) = (parse_caps(key), parse_caps(rel), parse_caps(abs));
    if is_virtual {
        Verdict::Virtual
    } else if !(has(&rel, REL_X) && has(&rel, REL_Y)) {
        Verdict::NoRelXY
    } else if !has(&key, BTN_LEFT) {
        Verdict::NoLeft
    } else if !(has(&key, BTN_SIDE) || has(&key, BTN_EXTRA)) {
        Verdict::NoSideButtons
    } else if abs.iter().any(|&w| w != 0) {
        Verdict::HasAbs
    } else {
        Verdict::Ok
    }
}

pub struct Candidate {
    pub node: PathBuf,
    pub name: String,
    pub verdict: Verdict,
}

/// `true` se o nó `/dev/input/eventN` pertence a um dispositivo virtual.
pub fn is_virtual(node: &Path) -> bool {
    let Some(ev) = node.file_name() else {
        return true;
    };
    std::fs::canonicalize(Path::new("/sys/class/input").join(ev))
        .map(|p| p.to_string_lossy().contains("/devices/virtual/"))
        .unwrap_or(true)
}

pub fn scan() -> Vec<Candidate> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir("/sys/class/input") else {
        return out;
    };
    let mut names: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("event"))
        .collect();
    names.sort_by_key(|n| n[5..].parse::<u32>().unwrap_or(u32::MAX));
    for ev in names {
        let dev = Path::new("/sys/class/input").join(&ev).join("device");
        let read = |f: &str| std::fs::read_to_string(dev.join(f)).unwrap_or_default();
        let node = PathBuf::from("/dev/input").join(&ev);
        let verdict = judge(
            is_virtual(&node),
            &read("capabilities/key"),
            &read("capabilities/rel"),
            &read("capabilities/abs"),
        );
        out.push(Candidate {
            node,
            name: read("name").trim().to_owned(),
            verdict,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Bitmaps reais desta máquina (/proc/bus/input/devices, 2026-12-02).
    const MOUSE_KEY: &str = "ffff0000 0 0 0 0";
    const MOUSE_REL: &str = "1943";
    const KBD_KEY: &str = "1000000000007 ff9f207ac14057ff febeffdfffefffff fffffffffffffffe";

    #[test]
    fn real_gaming_mouse_is_accepted() {
        assert_eq!(judge(false, MOUSE_KEY, MOUSE_REL, "0"), Verdict::Ok);
    }

    #[test]
    fn same_caps_but_virtual_is_refused() {
        assert_eq!(judge(true, MOUSE_KEY, MOUSE_REL, "0"), Verdict::Virtual);
    }

    #[test]
    fn keyboard_interface_and_abs_node_are_refused() {
        assert_eq!(judge(false, KBD_KEY, "0", "0"), Verdict::NoRelXY);
        assert_eq!(judge(false, "0", "0", "10000000000"), Verdict::NoRelXY);
        assert_eq!(
            judge(false, MOUSE_KEY, MOUSE_REL, "10000000000"),
            Verdict::HasAbs
        );
    }

    #[test]
    fn mouse_without_side_buttons_is_refused() {
        // só BTN_LEFT, BTN_RIGHT, BTN_MIDDLE
        assert_eq!(
            judge(false, "70000 0 0 0 0", "3", "0"),
            Verdict::NoSideButtons
        );
    }
}
