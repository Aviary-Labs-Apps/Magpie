//! Unit tests for the bundled icon font, the `Icon` enum, and the
//! bundled codepoints verification.

use crate::icons::{self, Icon};
use std::fs;
use std::path::{Path, PathBuf};

const ALL_ICONS: [Icon; 83] = [
    Icon::Devices,
    Icon::Mirror,
    Icon::Files,
    Icon::Apps,
    Icon::Stream,
    Icon::Settings,
    Icon::Terminal,
    Icon::Dock,
    Icon::OpenInNew,
    Icon::PanelLeft,
    Icon::PanelRight,
    Icon::LayoutStudio,
    Icon::LayoutLean,
    Icon::MoreVert,
    Icon::ChevronRight,
    Icon::ChevronDown,
    Icon::ArrowBack,
    Icon::ArrowForward,
    Icon::Close,
    Icon::Menu,
    Icon::Usb,
    Icon::Wifi,
    Icon::WifiOff,
    Icon::Smartphone,
    Icon::Lock,
    Icon::LockOpen,
    Icon::Warning,
    Icon::Error,
    Icon::CheckCircle,
    Icon::Info,
    Icon::Sync,
    Icon::Refresh,
    Icon::Add,
    Icon::Link,
    Icon::LinkOff,
    Icon::Key,
    Icon::Home,
    Icon::Back,
    Icon::RecentApps,
    Icon::RotateRight,
    Icon::Power,
    Icon::ScreenOff,
    Icon::VolumeUp,
    Icon::VolumeDown,
    Icon::VolumeMute,
    Icon::Notifications,
    Icon::Keyboard,
    Icon::Mouse,
    Icon::TouchApp,
    Icon::Pinch,
    Icon::DisplaySettings,
    Icon::Cast,
    Icon::Screenshot,
    Icon::Record,
    Icon::RecordStop,
    Icon::PlayArrow,
    Icon::Pause,
    Icon::Stop,
    Icon::ContentCopy,
    Icon::ContentPaste,
    Icon::Folder,
    Icon::FolderOpen,
    Icon::FolderPlus,
    Icon::File,
    Icon::ApkInstall,
    Icon::Upload,
    Icon::Download,
    Icon::Delete,
    Icon::Search,
    Icon::Filter,
    Icon::Sort,
    Icon::Launch,
    Icon::CleanData,
    Icon::Check,
    Icon::Cancel,
    Icon::Tune,
    Icon::DarkMode,
    Icon::LightMode,
    Icon::Pin,
    Icon::PinOff,
    Icon::Fullscreen,
    Icon::FullscreenExit,
    Icon::Palette,
];

fn is_snake_case(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('_')
        && !name.ends_with('_')
        && !name.contains("__")
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn is_in_pua_range(cp: char) -> bool {
    let c = cp as u32;
    (0xE000..=0xF8FF).contains(&c)
}

fn is_emoji(cp: char) -> bool {
    let c = cp as u32;
    (0x1F300..=0x1FAFF).contains(&c) || (0x2600..=0x27BF).contains(&c) || c == 0xFE0F
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_rs_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
}

#[test]
fn every_icon_variant_has_snake_case_ligature() {
    for icon in ALL_ICONS {
        let lig = icon.ligature();
        assert!(!lig.is_empty(), "ligature must not be empty for {icon:?}");
        assert!(
            is_snake_case(lig),
            "ligature must be ASCII snake_case: {lig}"
        );
    }
}

#[test]
fn every_icon_codepoint_is_in_pua_range() {
    for icon in ALL_ICONS {
        assert!(
            is_in_pua_range(icon.codepoint()),
            "codepoint out of PUA range for {icon:?}"
        );
    }
}

#[test]
fn icon_codepoints_match_bundled_codepoints() {
    const CODEPOINTS: &[u8] =
        include_bytes!("../../../assets/fonts/MaterialSymbolsRounded.codepoints");
    let mut map = std::collections::BTreeMap::new();
    for line in String::from_utf8_lossy(CODEPOINTS).lines() {
        let mut parts = line.split_whitespace();
        if let (Some(name), Some(hex)) = (parts.next(), parts.next()) {
            map.insert(name.to_string(), hex.to_string());
        }
    }
    for icon in ALL_ICONS {
        let lig = icon.ligature();
        if let Some(hex) = map.get(lig) {
            let expected = u32::from_str_radix(hex, 16).unwrap();
            assert_eq!(
                icon.codepoint() as u32,
                expected,
                "codepoint mismatch for {lig}: {:?} vs {hex}",
                icon.codepoint()
            );
        } else {
            let hex = format!("{:x}", icon.codepoint() as u32);
            assert!(
                map.values().any(|v| *v == hex),
                "codepoint {hex} for {lig} is not in the codepoints file"
            );
        }
    }
}

#[test]
fn no_emoji_in_magpie_ui_sources() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    collect_rs_files(&src, &mut files);
    assert!(!files.is_empty(), "no source files found");
    for path in files {
        let content = fs::read_to_string(&path).unwrap();
        for ch in content.chars() {
            assert!(
                !is_emoji(ch),
                "{} contains an emoji character",
                path.display()
            );
        }
    }
}

#[test]
fn bundled_font_bytes_are_valid_ttf() {
    let bytes = icons::font_bytes();
    assert!(!bytes.is_empty(), "font bytes must not be empty");
    for slice in &bytes {
        assert!(!slice.is_empty(), "font slice must not be empty");
        assert!(slice.len() >= 4, "font slice must have magic bytes");
        let magic = &slice[..4];
        assert!(
            magic == b"\x00\x01\x00\x00" || magic == b"OTTO" || magic == b"true",
            "invalid TTF magic bytes"
        );
    }
}

#[test]
fn has_bundled_icon_font_returns_true() {
    assert!(icons::has_bundled_icon_font());
}
