//! Embedded app assets layered over `gpui_kit`'s Lucide set: the **Sidebar** nav icons
//! (from WFHelper, see `assets/nav/NOTICE.md`) are compiled in so they paint on the first frame.

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

/// `("nav/<file>", bytes)`, written once per file.
macro_rules! nav_asset {
    ($file:literal) => {
        (
            concat!("nav/", $file),
            include_bytes!(concat!("../assets/nav/", $file)).as_slice(),
        )
    };
}

const NAV_ICONS: &[(&str, &[u8])] = &[
    nav_asset!("dashboard.png"),
    nav_asset!("inventory.png"),
    nav_asset!("foundry.png"),
    nav_asset!("mastery.png"),
    nav_asset!("stats.png"),
    nav_asset!("world.png"),
    nav_asset!("syndicates.png"),
    nav_asset!("market.png"),
    nav_asset!("market_analysis.png"),
    nav_asset!("relics.png"),
    nav_asset!("wiki.png"),
    nav_asset!("rivens.png"),
    nav_asset!("run_analysis.png"),
    nav_asset!("missions.png"),
    nav_asset!("settings.png"),
    nav_asset!("warframe_w.svg"),
];

/// WarMon's asset source: bundled nav icons first, then `gpui_kit`'s icons.
pub struct WarMonAssets;

impl AssetSource for WarMonAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = NAV_ICONS.iter().find(|(p, _)| *p == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        gpui_kit::assets::AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut out = gpui_kit::assets::AllAssets.list(path)?;
        out.extend(
            NAV_ICONS
                .iter()
                .filter(|(p, _)| p.starts_with(path))
                .map(|(p, _)| SharedString::from(*p)),
        );
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lucide_icons_still_load_through_the_layered_source() {
        for icon in [
            gpui_kit::assets::IconName::Settings,
            gpui_kit::assets::IconName::WindowMinimize,
            gpui_kit::assets::IconName::WindowMaximize,
            gpui_kit::assets::IconName::WindowRestore,
            gpui_kit::assets::IconName::WindowClose,
        ] {
            let path = icon.path();
            let bytes = WarMonAssets
                .load(&path)
                .expect("load")
                .expect("icon asset must exist");
            assert!(!bytes.is_empty(), "icon {path} must be non-empty");
        }
        let wf_w = WarMonAssets
            .load("nav/warframe_w.svg")
            .expect("load warframe_w")
            .expect("warframe_w.svg must exist");
        assert!(!wf_w.is_empty());
    }

    #[test]
    fn windows_app_icon_rc_and_ico_layers_are_valid_8bit_rgba() {
        let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let rc_text = std::fs::read_to_string(manifest_dir.join("assets/warmon.rc"))
            .expect("assets/warmon.rc must exist");
        assert!(
            rc_text.contains(r#"1 ICON "warmon.ico""#),
            "warmon.rc must bind Win32 resource ID 1 (loaded by gpui_platform_windows) to warmon.ico"
        );

        let ico = std::fs::read(manifest_dir.join("assets/warmon.ico"))
            .expect("assets/warmon.ico must exist");
        assert!(ico.len() >= 6, "ICO header truncated");
        assert_eq!(u16::from_le_bytes([ico[0], ico[1]]), 0, "ICO reserved != 0");
        assert_eq!(u16::from_le_bytes([ico[2], ico[3]]), 1, "ICO type != 1");
        let count = usize::from(u16::from_le_bytes([ico[4], ico[5]]));
        assert!(count >= 4, "ICO should contain multi-size icon layers");

        let mut sizes = Vec::with_capacity(count);
        for i in 0..count {
            let base = 6 + i * 16;
            assert!(ico.len() >= base + 16, "ICO directory entry {i} truncated");
            let w = if ico[base] == 0 {
                256
            } else {
                u32::from(ico[base])
            };
            let h = if ico[base + 1] == 0 {
                256
            } else {
                u32::from(ico[base + 1])
            };
            assert_eq!(w, h, "ICO entry {i} must be square");
            let byte_len =
                u32::from_le_bytes([ico[base + 8], ico[base + 9], ico[base + 10], ico[base + 11]])
                    as usize;
            let offset = u32::from_le_bytes([
                ico[base + 12],
                ico[base + 13],
                ico[base + 14],
                ico[base + 15],
            ]) as usize;
            let payload = ico
                .get(offset..offset + byte_len)
                .expect("ICO entry payload out of bounds");
            // Verify PNG-encoded 8-bit RGBA (color_type = 6) expected by Win32 LoadImageW.
            assert!(
                payload.len() >= 26 && &payload[0..8] == b"\x89PNG\r\n\x1a\n",
                "ICO entry {w}x{h} must be PNG-encoded"
            );
            assert_eq!(
                &payload[12..16],
                b"IHDR",
                "ICO entry {w}x{h} missing PNG IHDR"
            );
            assert_eq!(
                payload[24], 8,
                "ICO entry {w}x{h} must be 8-bit/channel (not 16-bit)"
            );
            assert_eq!(
                payload[25], 6,
                "ICO entry {w}x{h} must be RGBA (color type 6)"
            );
            sizes.push(w);
        }

        for required in [16, 32, 48, 256] {
            assert!(
                sizes.contains(&required),
                "warmon.ico missing required {required}x{required} layer (found {sizes:?})"
            );
        }
    }
}
