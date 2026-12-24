//! Typed TOML configuration models for `config.toml`, `overlay.toml`, and `workspaces.toml`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::sidebar::{NavEntry, SIDEBAR_WIDTH_DEFAULT, SidebarState};
use crate::{GameDataLocale, InventorySource, KimOptimizeMode, KimRomanceGroup};

/// All 6 live HUD Overlay Roles (`GLOSSARY.md` & `ADR-0005` + KIM Guide).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayRole {
    RelicRewards,
    RelicPlanner,
    RivenLeft,
    RivenRight,
    TradeNotification,
    KimGuide,
}

impl OverlayRole {
    pub const ALL: [Self; 6] = [
        Self::RelicRewards,
        Self::RelicPlanner,
        Self::RivenLeft,
        Self::RivenRight,
        Self::TradeNotification,
        Self::KimGuide,
    ];

    /// Parse a serialized snake_case role key, returning `None` for retired/unknown roles
    /// (such as legacy `arbi_summary`) so older `overlay.toml` files migrate cleanly.
    pub fn from_config_key(key: &str) -> Option<Self> {
        match key {
            "relic_rewards" => Some(Self::RelicRewards),
            "relic_planner" => Some(Self::RelicPlanner),
            "riven_left" => Some(Self::RivenLeft),
            "riven_right" => Some(Self::RivenRight),
            "trade_notification" => Some(Self::TradeNotification),
            "kim_guide" => Some(Self::KimGuide),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnchorCorner {
    #[default]
    TopLeft,
    TopCenter,
    TopRight,
    CenterLeft,
    Center,
    CenterRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

/// Game-window-relative normalized position (`0.0..=1.0`) and reference corner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OverlayAnchor {
    pub corner: AnchorCorner,
    pub norm_x: f32,
    pub norm_y: f32,
}

impl Default for OverlayAnchor {
    fn default() -> Self {
        Self {
            corner: AnchorCorner::TopCenter,
            norm_x: 0.5,
            norm_y: 0.12,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentDensity {
    Compact,
    #[default]
    Comfortable,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LandingRoutePref {
    #[default]
    Smart,
    Dashboard,
    LastActive,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyConfig {
    pub scan_relic_rewards: Option<String>,
    pub toggle_interactive_unlock: Option<String>,
    pub scan_riven: Option<String>,
    pub trade_rep: Option<String>,
    pub toggle_relic_planner: Option<String>,
    pub dismiss_overlays: Option<String>,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            scan_relic_rewards: Some("F8".to_owned()),
            toggle_interactive_unlock: Some("F7".to_owned()),
            scan_riven: Some("F6".to_owned()),
            trade_rep: Some("F9".to_owned()),
            toggle_relic_planner: None,
            dismiss_overlays: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundMode {
    #[default]
    BuiltIn,
    Custom,
    OsSystem,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SourceRoutePref {
    pub native: bool,
    pub sound: bool,
    pub webhook_ids: Vec<String>,
}

impl Default for SourceRoutePref {
    fn default() -> Self {
        Self {
            native: true,
            sound: true,
            webhook_ids: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebhookTargetMeta {
    pub id: String,
    pub label: String,
    /// `"discord"` or `"generic"`
    pub kind: String,
    pub enabled: bool,
    pub masked_url_preview: String,
    pub subscribed_sources: Vec<String>,
    pub discord_mention_user_id: Option<String>,
    pub paused_invalid_endpoint: bool,
}

impl Default for WebhookTargetMeta {
    fn default() -> Self {
        Self {
            id: String::new(),
            label: "Webhook".to_owned(),
            kind: "discord".to_owned(),
            enabled: true,
            masked_url_preview: String::new(),
            subscribed_sources: Vec::new(),
            discord_mention_user_id: None,
            paused_invalid_endpoint: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationsConfig {
    pub master_enabled: bool,
    pub quiet_hours_enabled: bool,
    /// `HH:MM` local 24h start
    pub quiet_hours_start: String,
    /// `HH:MM` local 24h end
    pub quiet_hours_end: String,
    pub suppress_webhooks_during_quiet_hours: bool,
    pub native_only_while_game_running: bool,
    pub respect_os_dnd_for_audio: bool,
    pub trade_desktop_notifications: bool,
    pub notify_ingame_whisper_while_focused: bool,
    pub hide_dm_preview_in_notifications: bool,
    pub redact_partner_names_in_webhooks: bool,
    pub windows_reminder_mode: bool,
    pub sound_mode: SoundMode,
    pub custom_sound_filename: Option<String>,
    pub master_volume: f32,
    pub routes: BTreeMap<String, SourceRoutePref>,
    /// Non-secret metadata only; actual URLs live exclusively in OS keyring (`SecretStore`).
    pub webhook_targets: Vec<WebhookTargetMeta>,
}

impl Default for NotificationsConfig {
    fn default() -> Self {
        let mut routes = BTreeMap::new();
        for src in [
            "world_state",
            "arbi_schedule",
            "whisper",
            "trade_toast",
            "market_alerts",
        ] {
            routes.insert(src.to_owned(), SourceRoutePref::default());
        }
        // InventorySelections defaults to webhook-only (zero desktop toast/audio noise).
        routes.insert(
            "inventory_selections".to_owned(),
            SourceRoutePref {
                native: false,
                sound: false,
                webhook_ids: Vec::new(),
            },
        );
        Self {
            master_enabled: true,
            quiet_hours_enabled: false,
            quiet_hours_start: "23:00".to_owned(),
            quiet_hours_end: "08:00".to_owned(),
            suppress_webhooks_during_quiet_hours: false,
            native_only_while_game_running: false,
            respect_os_dnd_for_audio: true,
            trade_desktop_notifications: false,
            notify_ingame_whisper_while_focused: false,
            hide_dm_preview_in_notifications: false,
            redact_partner_names_in_webhooks: false,
            windows_reminder_mode: false,
            sound_mode: SoundMode::BuiltIn,
            custom_sound_filename: None,
            master_volume: 0.8,
            routes,
            webhook_targets: Vec::new(),
        }
    }
}

/// Saved presentation mode for the main desktop window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WindowPresentation {
    #[default]
    Windowed,
    Maximized,
    Fullscreen,
}

/// Main application configuration persisted atomically in `<data_dir>/config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub ui_locale: String,
    pub game_data_locale: GameDataLocale,
    pub theme_preset: String,
    pub overlay_theme_override: Option<String>,
    pub ui_scale: f32,
    pub density: ContentDensity,
    pub landing_route: LandingRoutePref,
    pub last_active_route: Option<String>,
    pub auto_focus_search: bool,
    pub close_to_tray: bool,
    pub launch_at_login: bool,
    pub block_dll_injection: bool,
    pub setup_completed: bool,
    pub inventory_source: InventorySource,
    pub inventory_file_path: Option<String>,
    pub alecaframe_file_path: Option<String>,
    pub post_eom_heap_diff_enabled: bool,
    pub dbwin_enabled: bool,
    pub ee_log_override: Option<String>,
    pub proton_log_override: Option<String>,
    pub manual_account_id: Option<String>,
    pub wfm_auto_ingame: bool,
    pub wfm_auto_close_trades: bool,
    pub wfm_owned_trickle_enabled: bool,
    pub hide_claimable: bool,
    pub hide_founder_mastery_items: bool,
    pub include_partner_names: bool,
    pub ocr_debug_images_enabled: bool,
    pub manual_game_ui_scale: Option<f32>,
    pub hotkeys: HotkeyConfig,
    pub notifications: NotificationsConfig,
    pub main_window_bounds: Option<[i32; 4]>,
    pub main_window_presentation: WindowPresentation,
    pub main_window_display_uuid: Option<String>,
    pub kim_optimize_mode: KimOptimizeMode,
    /// Per-group KIM romance target `file_stem`s (e.g. `Hex -> "Eleanor"`, `Triad -> "Marie"`).
    pub kim_romance_targets: BTreeMap<KimRomanceGroup, String>,
    /// Legacy single-target field folded into `kim_romance_targets` on load.
    #[serde(default, skip_serializing)]
    pub kim_romance_target: Option<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            ui_locale: "en-US".to_owned(),
            game_data_locale: GameDataLocale::Auto,
            theme_preset: "orokin-dark".to_owned(),
            overlay_theme_override: None,
            ui_scale: 1.0,
            density: ContentDensity::Comfortable,
            landing_route: LandingRoutePref::Smart,
            last_active_route: None,
            auto_focus_search: true,
            close_to_tray: false,
            launch_at_login: false,
            block_dll_injection: true,
            setup_completed: false,
            inventory_source: InventorySource::None,
            inventory_file_path: None,
            alecaframe_file_path: None,
            post_eom_heap_diff_enabled: true,
            dbwin_enabled: true,
            ee_log_override: None,
            proton_log_override: None,
            manual_account_id: None,
            wfm_auto_ingame: false,
            wfm_auto_close_trades: false,
            wfm_owned_trickle_enabled: true,
            hide_claimable: false,
            hide_founder_mastery_items: true,
            include_partner_names: false,
            ocr_debug_images_enabled: false,
            manual_game_ui_scale: None,
            hotkeys: HotkeyConfig::default(),
            notifications: NotificationsConfig::default(),
            main_window_bounds: None,
            main_window_presentation: WindowPresentation::Windowed,
            main_window_display_uuid: None,
            kim_optimize_mode: KimOptimizeMode::MaxChemistry,
            kim_romance_targets: BTreeMap::new(),
            kim_romance_target: None,
        }
    }
}

impl AppConfig {
    /// Fold legacy single `kim_romance_target` into `kim_romance_targets` by romance group.
    pub fn migrate_legacy_kim_romance_target(&mut self) {
        if let Some(legacy) = self.kim_romance_target.take()
            && let Some(meta) = crate::kim_character_for_name_or_path(&legacy)
            && let Some(group) = meta.romance_group
        {
            self.kim_romance_targets
                .entry(group)
                .or_insert_with(|| meta.file_stem.to_owned());
        }
    }
}

/// Per-role overlay customization persisted in `<data_dir>/overlay.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayRoleConfig {
    pub enabled: bool,
    pub anchor: OverlayAnchor,
    pub display_uuid: Option<String>,
    pub opacity: f32,
    pub density: ContentDensity,
    pub scale: f32,
    pub auto_hide_seconds: u32,
    pub rep_extension_seconds: u32,
    pub max_cards: usize,
    pub max_reward_rows: usize,
    pub field_toggles: BTreeMap<String, bool>,
    pub section_order: Vec<String>,
}

impl Default for OverlayRoleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            anchor: OverlayAnchor::default(),
            display_uuid: None,
            opacity: 0.90,
            density: ContentDensity::Comfortable,
            scale: 1.0,
            auto_hide_seconds: 15,
            rep_extension_seconds: 5,
            max_cards: 5,
            max_reward_rows: 6,
            field_toggles: BTreeMap::new(),
            section_order: Vec::new(),
        }
    }
}

fn deserialize_overlay_roles<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<OverlayRole, OverlayRoleConfig>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct OverlayRolesVisitor;

    impl<'de> serde::de::Visitor<'de> for OverlayRolesVisitor {
        type Value = BTreeMap<OverlayRole, OverlayRoleConfig>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a map of overlay role keys to OverlayRoleConfig")
        }

        fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
        where
            A: serde::de::MapAccess<'de>,
        {
            let mut roles = BTreeMap::new();
            while let Some(key) = map.next_key::<String>()? {
                if let Some(role) = OverlayRole::from_config_key(&key) {
                    let cfg = map.next_value::<OverlayRoleConfig>()?;
                    roles.insert(role, cfg);
                } else {
                    // Drop retired/unknown overlay roles (e.g. legacy `arbi_summary`)
                    // without discarding the user's remaining overlay settings.
                    let _ = map.next_value::<serde::de::IgnoredAny>()?;
                }
            }
            Ok(roles)
        }
    }

    deserializer.deserialize_map(OverlayRolesVisitor)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayConfig {
    #[serde(deserialize_with = "deserialize_overlay_roles")]
    pub roles: BTreeMap<OverlayRole, OverlayRoleConfig>,
}

impl Default for OverlayConfig {
    fn default() -> Self {
        let mut roles = BTreeMap::new();
        roles.insert(
            OverlayRole::RelicRewards,
            OverlayRoleConfig {
                anchor: OverlayAnchor {
                    corner: AnchorCorner::TopCenter,
                    norm_x: 0.50,
                    norm_y: 0.14,
                },
                auto_hide_seconds: 15,
                section_order: vec![
                    "header".into(),
                    "price_bar".into(),
                    "status_chips".into(),
                    "set_parts".into(),
                ],
                ..Default::default()
            },
        );
        roles.insert(
            OverlayRole::RelicPlanner,
            OverlayRoleConfig {
                anchor: OverlayAnchor {
                    corner: AnchorCorner::TopRight,
                    norm_x: 0.98,
                    norm_y: 0.10,
                },
                auto_hide_seconds: 120,
                ..Default::default()
            },
        );
        roles.insert(
            OverlayRole::RivenLeft,
            OverlayRoleConfig {
                anchor: OverlayAnchor {
                    corner: AnchorCorner::CenterLeft,
                    norm_x: 0.03,
                    norm_y: 0.50,
                },
                section_order: vec![
                    "header".into(),
                    "stats".into(),
                    "best_attributes".into(),
                    "similar_listings".into(),
                ],
                ..Default::default()
            },
        );
        roles.insert(
            OverlayRole::RivenRight,
            OverlayRoleConfig {
                anchor: OverlayAnchor {
                    corner: AnchorCorner::CenterRight,
                    norm_x: 0.97,
                    norm_y: 0.50,
                },
                section_order: vec![
                    "header".into(),
                    "stats".into(),
                    "best_attributes".into(),
                    "similar_listings".into(),
                ],
                ..Default::default()
            },
        );
        roles.insert(
            OverlayRole::TradeNotification,
            OverlayRoleConfig {
                anchor: OverlayAnchor {
                    corner: AnchorCorner::BottomRight,
                    norm_x: 0.98,
                    norm_y: 0.92,
                },
                auto_hide_seconds: 10,
                rep_extension_seconds: 5,
                ..Default::default()
            },
        );
        roles.insert(
            OverlayRole::KimGuide,
            OverlayRoleConfig {
                anchor: OverlayAnchor {
                    corner: AnchorCorner::TopRight,
                    norm_x: 0.98,
                    norm_y: 0.08,
                },
                opacity: 0.94,
                auto_hide_seconds: 6,
                ..Default::default()
            },
        );
        Self { roles }
    }
}

impl OverlayConfig {
    /// Ensure every known `OverlayRole` (including newly introduced roles like `KimGuide`)
    /// has a default entry when loading an older `overlay.toml` from disk.
    pub fn ensure_all_roles(&mut self) {
        let defaults = Self::default();
        for (role, cfg) in defaults.roles {
            self.roles.entry(role).or_insert(cfg);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PopoutWindowSpec {
    pub target_id: String,
    pub bounds: [i32; 4],
    pub pinned: bool,
}

/// The pre-flat-**Sidebar** default order. A **Workspace** still holding exactly this list
/// never customised its order, so it follows the [`NavEntry::ALL`] order instead.
const PREVIOUS_DEFAULT_SIDEBAR_ORDER: [&str; 15] = [
    "dashboard",
    "inventory",
    "foundry",
    "mastery",
    "relics",
    "rivens",
    "market",
    "market_analysis",
    "world",
    "syndicates",
    "missions",
    "run_analysis",
    "stats",
    "wiki",
    "settings",
];

/// Named Workspace layout (`Default` + up to 20 user-named workspaces in `workspaces.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceLayout {
    pub name: String,
    pub sidebar_collapsed: bool,
    /// Last expanded **Sidebar** width in px, kept while collapsed to the **Rail**.
    pub sidebar_width: u16,
    pub sidebar_order: Vec<String>,
    pub hidden_routes: Vec<String>,
    pub dashboard_widgets: Vec<String>,
    pub world_sections: Vec<String>,
    pub market_analysis_sections: Vec<String>,
    pub popouts: Vec<PopoutWindowSpec>,
}

impl Default for WorkspaceLayout {
    fn default() -> Self {
        Self {
            name: "Default".to_owned(),
            sidebar_collapsed: false,
            sidebar_width: SIDEBAR_WIDTH_DEFAULT,
            sidebar_order: default_sidebar_order(),
            hidden_routes: Vec::new(),
            dashboard_widgets: vec![
                "planet_cycles".into(),
                "void_fissures".into(),
                "foundry_ready".into(),
                "market_alerts".into(),
                "mastery_goals".into(),
                "baro_kiteer".into(),
                "inventory_value".into(),
                "trade_summary".into(),
                "last_mission".into(),
            ],
            world_sections: vec![
                "week_overview".into(),
                "planet_cycles".into(),
                "reset_timers".into(),
                "prime_resurgence".into(),
                "circuit".into(),
                "steel_path_honors".into(),
                "void_fissures".into(),
                "fissure_alerts".into(),
                "invasions".into(),
                "darvo".into(),
                "vendor_rotations".into(),
                "nightwave".into(),
                "baro_live".into(),
                "syndicate_bounties".into(),
            ],
            market_analysis_sections: vec![
                "pnl_summary".into(),
                "market_pulse".into(),
                "time_charts".into(),
                "worth_today".into(),
                "top_items".into(),
                "item_type_rollup".into(),
                "top_partners".into(),
                "yoy_comparison".into(),
                "trade_ledger".into(),
            ],
            popouts: Vec::new(),
        }
    }
}

fn default_sidebar_order() -> Vec<String> {
    listed_nav_entries().map(|e| e.id().to_owned()).collect()
}

/// **Nav Entries** that appear in the list, in default order (Settings is pinned below it).
fn listed_nav_entries() -> impl Iterator<Item = NavEntry> {
    NavEntry::ALL.into_iter().filter(|e| e.is_listed())
}

impl WorkspaceLayout {
    /// The saved **Sidebar** state, with the width clamped in case the file was edited by hand.
    pub fn sidebar_state(&self) -> SidebarState {
        SidebarState::new(self.sidebar_collapsed, self.sidebar_width)
    }

    /// Write the **Sidebar** back: its state, plus its order in current form (a never-customised
    /// previous default order is replaced by the current default).
    pub fn set_sidebar_state(&mut self, state: SidebarState) {
        self.sidebar_collapsed = state.collapsed;
        self.sidebar_width = state.width;
        if !self.has_customised_order() {
            self.sidebar_order = default_sidebar_order();
        }
    }

    fn has_customised_order(&self) -> bool {
        !self
            .sidebar_order
            .iter()
            .eq(PREVIOUS_DEFAULT_SIDEBAR_ORDER.iter())
    }

    /// Visible **Nav Entries** in display order.
    pub fn nav_entries(&self) -> Vec<NavEntry> {
        let saved: &[String] = if self.has_customised_order() {
            &self.sidebar_order
        } else {
            &[]
        };
        let known_saved = saved
            .iter()
            .filter_map(|id| NavEntry::from_id(id))
            .filter(|e| e.is_listed());

        let mut entries = Vec::with_capacity(NavEntry::ALL.len());
        for entry in known_saved.chain(listed_nav_entries()) {
            if !entries.contains(&entry) && !self.hidden_routes.iter().any(|h| h == entry.id()) {
                entries.push(entry);
            }
        }
        entries
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspacesConfig {
    pub active_workspace: String,
    pub restore_popouts_on_switch: bool,
    pub default_workspace: WorkspaceLayout,
    pub named: Vec<WorkspaceLayout>,
}

impl Default for WorkspacesConfig {
    fn default() -> Self {
        Self {
            active_workspace: "Default".to_owned(),
            restore_popouts_on_switch: true,
            default_workspace: WorkspaceLayout::default(),
            named: Vec::new(),
        }
    }
}

impl WorkspacesConfig {
    pub const MAX_NAMED_WORKSPACES: usize = 20;

    pub fn active(&self) -> &WorkspaceLayout {
        match self.active_named_index() {
            Some(i) => &self.named[i],
            None => &self.default_workspace,
        }
    }

    /// The active **Workspace** for editing, falling back to `Default` like [`Self::active`].
    pub fn active_mut(&mut self) -> &mut WorkspaceLayout {
        match self.active_named_index() {
            Some(i) => &mut self.named[i],
            None => &mut self.default_workspace,
        }
    }

    fn active_named_index(&self) -> Option<usize> {
        if self.active_workspace == "Default" {
            return None;
        }
        self.named
            .iter()
            .position(|w| w.name == self.active_workspace)
    }

    pub fn upsert_named(&mut self, layout: WorkspaceLayout) -> bool {
        if layout.name.trim().is_empty() || layout.name == "Default" {
            return false;
        }
        if let Some(existing) = self.named.iter_mut().find(|w| w.name == layout.name) {
            *existing = layout;
            return true;
        }
        if self.named.len() >= Self::MAX_NAMED_WORKSPACES {
            return false;
        }
        self.named.push(layout);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidebar::SidebarSize;

    fn ids(entries: &[NavEntry]) -> Vec<&'static str> {
        entries.iter().map(|e| e.id()).collect()
    }

    #[test]
    fn default_sidebar_lists_nav_entries_in_flat_order_without_settings() {
        let layout = WorkspaceLayout::default();
        assert_eq!(
            ids(&layout.nav_entries()),
            vec![
                "dashboard",
                "inventory",
                "foundry",
                "mastery",
                "stats",
                "world",
                "syndicates",
                "market",
                "market_analysis",
                "relics",
                "wiki",
                "rivens",
                "missions",
            ]
        );
    }

    fn layout_with_order(order: &[&str]) -> WorkspaceLayout {
        WorkspaceLayout {
            sidebar_order: order.iter().map(|&id| id.to_owned()).collect(),
            ..WorkspaceLayout::default()
        }
    }

    #[test]
    fn customised_order_is_kept_and_missing_entries_are_appended() {
        let layout = layout_with_order(&["wiki", "market", "settings", "wiki", "bogus"]);
        let entries = ids(&layout.nav_entries());
        assert_eq!(&entries[..2], &["wiki", "market"]);
        assert_eq!(
            &entries[2..],
            &[
                "dashboard",
                "inventory",
                "foundry",
                "mastery",
                "stats",
                "world",
                "syndicates",
                "market_analysis",
                "relics",
                "rivens",
                "missions",
            ]
        );
    }

    #[test]
    fn workspace_saved_with_the_previous_default_order_gets_the_new_default() {
        let previous_default = layout_with_order(&PREVIOUS_DEFAULT_SIDEBAR_ORDER);
        assert_eq!(
            previous_default.nav_entries(),
            WorkspaceLayout::default().nav_entries()
        );
    }

    #[test]
    fn hidden_nav_entries_are_left_out() {
        let layout = WorkspaceLayout {
            hidden_routes: vec!["wiki".into(), "stats".into()],
            ..WorkspaceLayout::default()
        };
        let entries = ids(&layout.nav_entries());
        assert_eq!(entries.len(), 11);
        assert!(!entries.contains(&"wiki"));
        assert!(!entries.contains(&"stats"));
    }

    #[test]
    fn workspace_saved_before_resizing_existed_opens_at_the_default_width() {
        let layout: WorkspaceLayout =
            serde_json::from_str(r#"{"name":"Farming","sidebar_collapsed":false}"#)
                .expect("old workspace parses");
        assert_eq!(layout.sidebar_state().size(), SidebarSize::Expanded(300));
    }

    #[test]
    fn hand_edited_out_of_range_width_in_a_workspace_is_clamped() {
        let too_wide = WorkspaceLayout {
            sidebar_width: 5000,
            ..WorkspaceLayout::default()
        };
        assert_eq!(too_wide.sidebar_state().size(), SidebarSize::Expanded(400));
    }

    #[test]
    fn sidebar_changes_land_on_the_active_named_workspace() {
        let mut workspaces = WorkspacesConfig::default();
        assert!(workspaces.upsert_named(WorkspaceLayout {
            name: "Trading".into(),
            ..WorkspaceLayout::default()
        }));
        workspaces.active_workspace = "Trading".into();

        workspaces.active_mut().sidebar_collapsed = true;

        assert!(workspaces.active().sidebar_collapsed);
        assert!(!workspaces.default_workspace.sidebar_collapsed);
    }

    #[test]
    fn sidebar_changes_fall_back_to_default_when_the_active_workspace_is_missing() {
        let mut workspaces = WorkspacesConfig {
            active_workspace: "Deleted".into(),
            ..WorkspacesConfig::default()
        };
        workspaces.active_mut().sidebar_width = 250;
        assert_eq!(workspaces.default_workspace.sidebar_width, 250);
    }

    #[test]
    fn saving_the_sidebar_rewrites_a_previous_default_order_on_disk() {
        let mut layout = layout_with_order(&PREVIOUS_DEFAULT_SIDEBAR_ORDER);
        layout.set_sidebar_state(SidebarState::default().toggled());
        assert_eq!(
            layout.sidebar_order,
            WorkspaceLayout::default().sidebar_order
        );
        assert!(layout.sidebar_collapsed);
    }

    #[test]
    fn saving_the_sidebar_keeps_a_customised_order() {
        let mut layout = layout_with_order(&["wiki", "market"]);
        layout.set_sidebar_state(SidebarState::default());
        assert_eq!(
            layout.sidebar_order,
            vec!["wiki".to_owned(), "market".to_owned()]
        );
    }

    #[test]
    fn a_hand_edited_width_is_clamped_before_it_can_be_saved_back() {
        let mut layout = WorkspaceLayout {
            sidebar_width: 5000,
            ..WorkspaceLayout::default()
        };
        assert_eq!(layout.sidebar_state().width, 400);
        layout.set_sidebar_state(layout.sidebar_state().toggled());
        assert_eq!(layout.sidebar_width, 400);
    }

    #[test]
    fn overlay_config_migrates_legacy_arbi_summary_without_losing_customizations() {
        let legacy_json = serde_json::json!({
            "roles": {
                "arbi_summary": {
                    "enabled": true,
                    "opacity": 0.77,
                    "anchor": { "corner": "top_left", "norm_x": 0.1, "norm_y": 0.2 }
                },
                "relic_rewards": {
                    "enabled": false,
                    "opacity": 0.65,
                    "anchor": { "corner": "bottom_left", "norm_x": 0.25, "norm_y": 0.85 },
                    "auto_hide_seconds": 42
                }
            }
        });
        let mut parsed: OverlayConfig =
            serde_json::from_value(legacy_json).expect("legacy overlay config parses");
        parsed.ensure_all_roles();
        assert_eq!(parsed.roles.len(), OverlayRole::ALL.len());
        let relic = parsed
            .roles
            .get(&OverlayRole::RelicRewards)
            .expect("relic role kept");
        assert!(!relic.enabled);
        assert!((relic.opacity - 0.65).abs() < f32::EPSILON);
        assert_eq!(relic.anchor.corner, AnchorCorner::BottomLeft);
        assert_eq!(relic.auto_hide_seconds, 42);
        assert!(parsed.roles.contains_key(&OverlayRole::KimGuide));
    }
}
