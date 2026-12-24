//! Two-layer native GPUI theme system (`ADR-0006`):
//! - 4 built-in presets (`Orokin Dark`, `Void Black`, `Orokin Light`, `High Contrast Dark`)
//! - Sparse `themes/*.toml` overrides with clean fallback to `extends` preset
//! - Real WCAG 2.1 contrast ratio math

use std::collections::BTreeMap;

use gpui::{App, Global, Hsla, Pixels, Rgba, px, rgb};
use serde::{Deserialize, Serialize};

/// Subtle corner radius scale (`pip`/`xs`/`sm`/`md`/`lg`) shared across `warmon-ui`.
pub const RADIUS_PIP: f32 = 2.0;
pub const RADIUS_XS: f32 = 3.0;
pub const RADIUS_SM: f32 = 5.0;
pub const RADIUS_MD: f32 = 7.0;
pub const RADIUS_LG: f32 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HexColor(pub u32);

impl HexColor {
    pub fn parse_hex(raw: &str) -> Option<Self> {
        let stripped = raw.trim().trim_start_matches('#');
        if stripped.len() != 6 {
            return None;
        }
        u32::from_str_radix(stripped, 16).ok().map(Self)
    }

    pub fn to_rgb_u8(self) -> (u8, u8, u8) {
        (
            ((self.0 >> 16) & 0xFF) as u8,
            ((self.0 >> 8) & 0xFF) as u8,
            (self.0 & 0xFF) as u8,
        )
    }

    pub fn to_gpui_rgb(self) -> Rgba {
        rgb(self.0)
    }

    pub fn to_hsla(self) -> Hsla {
        self.to_gpui_rgb().into()
    }

    /// Return this color as `Hsla` with an explicit alpha channel (`0.0..=1.0`).
    pub fn with_alpha(self, alpha: f32) -> Hsla {
        let mut h: Hsla = self.to_gpui_rgb().into();
        h.a = alpha.clamp(0.0, 1.0);
        h
    }
}

/// WCAG 2.1 relative luminance (`0.0..=1.0`).
pub fn relative_luminance(color: HexColor) -> f64 {
    let (red, green, blue) = color.to_rgb_u8();
    let lin = |ch: u8| {
        let norm = f64::from(ch) / 255.0;
        if norm <= 0.03928 {
            norm / 12.92
        } else {
            ((norm + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(red) + 0.7152 * lin(green) + 0.0722 * lin(blue)
}

/// WCAG 2.1 contrast ratio (`1.0..=21.0`).
pub fn contrast_ratio(fg: HexColor, bg: HexColor) -> f64 {
    let l1 = relative_luminance(fg);
    let l2 = relative_luminance(bg);
    let (lighter, darker) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (lighter + 0.05) / (darker + 0.05)
}

/// WCAG AA compliance check (`>= 4.5` normal text, `>= 3.0` large text).
pub fn meets_wcag_aa(fg: HexColor, bg: HexColor, large_text: bool) -> bool {
    let threshold = if large_text { 3.0 } else { 4.5 };
    contrast_ratio(fg, bg) >= threshold
}

#[derive(Debug, Clone, PartialEq)]
pub struct BasePalette {
    pub background: HexColor,
    pub surface: HexColor,
    pub elevated: HexColor,
    pub foreground: HexColor,
    pub muted: HexColor,
    pub border: HexColor,
    pub primary: HexColor,
    pub accent: HexColor,
    pub success: HexColor,
    pub warning: HexColor,
    pub danger: HexColor,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WarMonSemantic {
    pub rarity_common: HexColor,
    pub rarity_uncommon: HexColor,
    pub rarity_rare: HexColor,
    pub rarity_legendary: HexColor,
    pub currency_plat: HexColor,
    pub currency_ducats: HexColor,
    pub currency_credits: HexColor,
    pub currency_endo: HexColor,
    pub currency_aya: HexColor,
    pub currency_vitus: HexColor,
    pub presence_ingame: HexColor,
    pub presence_online: HexColor,
    pub presence_invisible: HexColor,
    pub badge_vaulted: HexColor,
    pub badge_mastered: HexColor,
    pub grade_s: HexColor,
    pub grade_a: HexColor,
    pub grade_b: HexColor,
    pub grade_c: HexColor,
    pub grade_f: HexColor,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WarMonTheme {
    pub id: String,
    pub name: String,
    pub palette: BasePalette,
    pub semantic: WarMonSemantic,
}

impl Global for WarMonTheme {}

impl WarMonTheme {
    pub const PRESET_IDS: [&'static str; 4] = [
        "orokin-dark",
        "void-black",
        "orokin-light",
        "high-contrast-dark",
    ];

    pub fn preset(id: &str) -> Self {
        let semantic_dark = WarMonSemantic {
            rarity_common: HexColor(0x00A1_7C55),
            rarity_uncommon: HexColor(0x00C0_C8D4),
            rarity_rare: HexColor(0x00E6_C05E),
            rarity_legendary: HexColor(0x00E8_ECFF),
            currency_plat: HexColor(0x007C_C6FE),
            currency_ducats: HexColor(0x00F2_C94C),
            currency_credits: HexColor(0x009B_C59D),
            currency_endo: HexColor(0x0060_D394),
            currency_aya: HexColor(0x008A_E1FC),
            currency_vitus: HexColor(0x00F2_994A),
            presence_ingame: HexColor(0x00B3_88FF),
            presence_online: HexColor(0x004A_DE80),
            presence_invisible: HexColor(0x008A_94A6),
            badge_vaulted: HexColor(0x00F5_9E0B),
            badge_mastered: HexColor(0x0038_BDF8),
            grade_s: HexColor(0x0034_D399),
            grade_a: HexColor(0x0060_A5FA),
            grade_b: HexColor(0x00FB_BF24),
            grade_c: HexColor(0x00FB_923C),
            grade_f: HexColor(0x00F8_7171),
        };

        match id {
            "void-black" => Self {
                id: "void-black".to_owned(),
                name: "Void Black".to_owned(),
                palette: BasePalette {
                    background: HexColor(0x0007_080C),
                    surface: HexColor(0x0010_1219),
                    elevated: HexColor(0x0018_1C26),
                    foreground: HexColor(0x00F3_F6FC),
                    muted: HexColor(0x0094_A3B8),
                    border: HexColor(0x0024_2A38),
                    primary: HexColor(0x00D4_AF37),
                    accent: HexColor(0x0038_BDF8),
                    success: HexColor(0x0022_C55E),
                    warning: HexColor(0x00F5_9E0B),
                    danger: HexColor(0x00EF_4444),
                },
                semantic: semantic_dark,
            },
            "orokin-light" => Self {
                id: "orokin-light".to_owned(),
                name: "Orokin Light".to_owned(),
                palette: BasePalette {
                    background: HexColor(0x00F5_F3EE),
                    surface: HexColor(0x00FF_FFFF),
                    elevated: HexColor(0x00EA_E5DA),
                    foreground: HexColor(0x0018_1A20),
                    muted: HexColor(0x004B_5563),
                    border: HexColor(0x00D1_C8B6),
                    primary: HexColor(0x008A_6515),
                    accent: HexColor(0x0003_69A1),
                    success: HexColor(0x0015_803D),
                    warning: HexColor(0x00B4_5309),
                    danger: HexColor(0x00B9_1C1C),
                },
                semantic: WarMonSemantic {
                    rarity_legendary: HexColor(0x0037_4151),
                    ..semantic_dark
                },
            },
            "high-contrast-dark" => Self {
                id: "high-contrast-dark".to_owned(),
                name: "High Contrast Dark".to_owned(),
                palette: BasePalette {
                    background: HexColor(0x0000_0000),
                    surface: HexColor(0x000D_0F14),
                    elevated: HexColor(0x0018_1C24),
                    foreground: HexColor(0x00FF_FFFF),
                    muted: HexColor(0x00D1_D5DB),
                    border: HexColor(0x009C_A3AF),
                    primary: HexColor(0x00FF_D54F),
                    accent: HexColor(0x0067_E8F9),
                    success: HexColor(0x004A_DE80),
                    warning: HexColor(0x00FB_BF24),
                    danger: HexColor(0x00FF_6B6B),
                },
                semantic: semantic_dark,
            },
            _ => Self {
                id: "orokin-dark".to_owned(),
                name: "Orokin Dark".to_owned(),
                palette: BasePalette {
                    background: HexColor(0x000A_0E17),
                    surface: HexColor(0x0011_1827),
                    elevated: HexColor(0x001A_2234),
                    foreground: HexColor(0x00E8_E4DC),
                    muted: HexColor(0x008B_93A5),
                    border: HexColor(0x0024_2B3B),
                    primary: HexColor(0x00D4_A843),
                    accent: HexColor(0x0060_A5FA),
                    success: HexColor(0x004A_DE80),
                    warning: HexColor(0x00FB_BF24),
                    danger: HexColor(0x00F8_7171),
                },
                semantic: WarMonSemantic {
                    rarity_common: HexColor(0x009C_7B56),
                    rarity_uncommon: HexColor(0x00B8_C4D4),
                    rarity_rare: HexColor(0x00F0_C95C),
                    rarity_legendary: HexColor(0x00E8_ECFF),
                    currency_plat: HexColor(0x0060_A5FA),
                    currency_ducats: HexColor(0x00D4_A843),
                    currency_credits: HexColor(0x009B_C59D),
                    currency_endo: HexColor(0x004A_DE80),
                    currency_aya: HexColor(0x007D_D3FC),
                    currency_vitus: HexColor(0x00F5_9E0B),
                    presence_ingame: HexColor(0x00B0_7FD4),
                    presence_online: HexColor(0x004A_DE80),
                    presence_invisible: HexColor(0x008B_93A5),
                    badge_vaulted: HexColor(0x00FB_BF24),
                    badge_mastered: HexColor(0x0060_A5FA),
                    grade_s: HexColor(0x004A_DE80),
                    grade_a: HexColor(0x006A_AB7A),
                    grade_b: HexColor(0x00FA_CC15),
                    grade_c: HexColor(0x00F9_7316),
                    grade_f: HexColor(0x00EF_4444),
                },
            },
        }
    }

    /// Deepest chrome color (`#060A12` in Orokin Dark) for sidebar, titlebar, and artwork wells.
    pub fn bg_deep(&self) -> HexColor {
        match self.id.as_str() {
            "void-black" => HexColor(0x0002_0304),
            "orokin-light" => HexColor(0x00E8_E4DA),
            "high-contrast-dark" => HexColor(0x0000_0000),
            _ => HexColor(0x0006_0A12),
        }
    }

    /// Hover surface tint (`#1F2B3F` in Orokin Dark).
    pub fn bg_hover(&self) -> HexColor {
        match self.id.as_str() {
            "void-black" => HexColor(0x001E_2330),
            "orokin-light" => HexColor(0x00E0_DCD0),
            "high-contrast-dark" => HexColor(0x0026_2626),
            _ => HexColor(0x001F_2B3F),
        }
    }

    /// Signature subtle Orokin hairline border (`rgba(212, 168, 67, 0.14)` in dark themes).
    pub fn hairline_border(&self) -> Hsla {
        if self.is_light() {
            self.palette.border.to_hsla()
        } else {
            self.palette.primary.with_alpha(0.14)
        }
    }

    /// Stronger Orokin border highlight on card hover / active selection (`rgba(212, 168, 67, 0.34)`).
    pub fn strong_border(&self) -> Hsla {
        if self.is_light() {
            self.palette.primary.with_alpha(0.45)
        } else {
            self.palette.primary.with_alpha(0.34)
        }
    }

    /// High-contrast foreground text/icon color used on solid `palette.danger` fills (e.g. window close hover).
    pub const fn on_danger(&self) -> HexColor {
        HexColor(0x00FF_FFFF)
    }

    /// Subtle corner radius for tiny status pips, dots, and evolution bars (`2px`–`6px` markers).
    pub fn radius_pip(&self) -> Pixels {
        px(RADIUS_PIP)
    }

    /// Subtle corner radius for tags, checkboxes, progress bars, scrollbar thumbs, and tiny pips.
    pub fn radius_xs(&self) -> Pixels {
        px(RADIUS_XS)
    }

    /// Subtle corner radius for compact controls, icon/artwork wells, and nested recessed tiles.
    pub fn radius_sm(&self) -> Pixels {
        px(RADIUS_SM)
    }

    /// Subtle corner radius for standard buttons, tabs, inputs, sidebar rows, and grid cards.
    pub fn radius_md(&self) -> Pixels {
        px(RADIUS_MD)
    }

    /// Subtle corner radius for section panels, floating popovers, modals, drawers, and window frame.
    pub fn radius_lg(&self) -> Pixels {
        px(RADIUS_LG)
    }

    pub fn is_light(&self) -> bool {
        relative_luminance(self.palette.background) > 0.4
    }

    /// Synchronize `gpui-kit`'s global component theme with this `WarMonTheme` so native inputs,
    /// carets, selections, and scrollbars match WarMon's active palette seamlessly.
    pub fn sync_gpui_kit(&self, cx: &mut App) {
        let mode = if self.is_light() {
            gpui_kit::component::ThemeMode::Light
        } else {
            gpui_kit::component::ThemeMode::Dark
        };
        gpui_kit::component::Theme::change(mode, None, cx);
        let kit_theme = gpui_kit::component::Theme::global_mut(cx);
        kit_theme.radius = self.radius_md();
        kit_theme.radius_lg = self.radius_lg();
        kit_theme.window_radius = self.radius_lg();
        kit_theme.colors.window_border = self.hairline_border();
        kit_theme.colors.background = self.palette.background.to_hsla();
        kit_theme.colors.foreground = self.palette.foreground.to_hsla();
        kit_theme.colors.muted = self.palette.elevated.to_hsla();
        kit_theme.colors.muted_foreground = self.palette.muted.to_hsla();
        kit_theme.colors.border = self.palette.border.to_hsla();
        kit_theme.colors.input = self.palette.border.to_hsla();
        kit_theme.colors.primary = self.palette.primary.to_hsla();
        kit_theme.colors.primary_foreground = self.palette.background.to_hsla();
        kit_theme.colors.accent = self.palette.elevated.to_hsla();
        kit_theme.colors.accent_foreground = self.palette.foreground.to_hsla();
        kit_theme.colors.ring = self.palette.primary.with_alpha(0.65);
        kit_theme.colors.caret = self.palette.primary.to_hsla();
        kit_theme.colors.selection = self.palette.primary.with_alpha(0.24);
    }

    /// Evaluate WCAG AA contrast health between primary text and background/surface.
    pub fn wcag_fg_bg_ratio(&self) -> f64 {
        contrast_ratio(self.palette.foreground, self.palette.background)
    }
}

#[derive(Debug, Deserialize, Serialize)]
struct SparseThemeFile {
    meta: SparseThemeMeta,
    #[serde(default)]
    palette: BTreeMap<String, String>,
    #[serde(default)]
    semantic: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize, Serialize)]
struct SparseThemeMeta {
    name: String,
    #[serde(default = "default_extends")]
    extends: String,
}

fn default_extends() -> String {
    "orokin-dark".to_owned()
}

/// Parse a sparse user `themes/*.toml` file, extending its chosen built-in preset.
/// Returns `Err(String)` with a user-facing error message on invalid TOML or hex colors.
pub fn parse_sparse_theme_toml(id: &str, raw_toml: &str) -> Result<WarMonTheme, String> {
    let parsed: SparseThemeFile =
        toml::from_str(raw_toml).map_err(|e| format!("TOML error: {e}"))?;
    let mut theme = WarMonTheme::preset(&parsed.meta.extends);
    id.clone_into(&mut theme.id);
    theme.name = parsed.meta.name;

    for (k, v) in &parsed.palette {
        let Some(hex) = HexColor::parse_hex(v) else {
            return Err(format!("invalid hex color `{v}` for palette.{k}"));
        };
        match k.as_str() {
            "background" => theme.palette.background = hex,
            "surface" => theme.palette.surface = hex,
            "elevated" => theme.palette.elevated = hex,
            "foreground" => theme.palette.foreground = hex,
            "muted" => theme.palette.muted = hex,
            "border" => theme.palette.border = hex,
            "primary" => theme.palette.primary = hex,
            "accent" => theme.palette.accent = hex,
            "success" => theme.palette.success = hex,
            "warning" => theme.palette.warning = hex,
            "danger" => theme.palette.danger = hex,
            _ => {}
        }
    }

    for (k, v) in &parsed.semantic {
        let Some(hex) = HexColor::parse_hex(v) else {
            return Err(format!("invalid hex color `{v}` for semantic.{k}"));
        };
        match k.as_str() {
            "currency_plat" => theme.semantic.currency_plat = hex,
            "currency_ducats" => theme.semantic.currency_ducats = hex,
            "badge_vaulted" => theme.semantic.badge_vaulted = hex,
            "badge_mastered" => theme.semantic.badge_mastered = hex,
            _ => {}
        }
    }

    Ok(theme)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_four_builtin_presets_pass_wcag_aa() {
        for id in WarMonTheme::PRESET_IDS {
            let t = WarMonTheme::preset(id);
            assert!(
                meets_wcag_aa(t.palette.foreground, t.palette.background, false),
                "preset {id} failed WCAG AA fg/bg"
            );
            assert!(
                meets_wcag_aa(t.palette.foreground, t.palette.surface, false),
                "preset {id} failed WCAG AA fg/surface"
            );
        }
    }

    #[test]
    fn sparse_toml_theme_overrides_preset_and_rejects_bad_hex() {
        let toml_src = r##"
[meta]
name = "Custom Gold"
extends = "void-black"

[palette]
primary = "#FFD700"
"##;
        let theme = parse_sparse_theme_toml("custom-gold", toml_src).expect("valid sparse theme");
        assert_eq!(theme.name, "Custom Gold");
        assert_eq!(theme.palette.background, HexColor(0x0007_080C));
        assert_eq!(theme.palette.primary, HexColor(0x00FF_D700));

        let bad = "[meta]\nname = \"Bad\"\n[palette]\nprimary = \"not-hex\"\n";
        assert!(parse_sparse_theme_toml("bad", bad).is_err());
    }
}
