//! Typed TOML configuration models for `config.toml`, `overlay.toml`, and `workspaces.toml`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{GameDataLocale, InventorySource};

/// All 6 live HUD Overlay Roles (`GLOSSARY.md` & `ADR-0005`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayRole {
    RelicRewards,
    RelicPlanner,
    RivenLeft,
    RivenRight,
    ArbiSummary,
    TradeNotification,
}

impl OverlayRole {
    pub const ALL: [Self; 6] = [
        Self::RelicRewards,
        Self::RelicPlanner,
        Self::RivenLeft,
        Self::RivenRight,
        Self::ArbiSummary,
        Self::TradeNotification,
    ];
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
    pub arbi_pt_tracking_enabled: bool,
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
            arbi_pt_tracking_enabled: true,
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
        }
    }
}

/// Per-role overlay customization persisted in `<data_dir>/overlay.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayRoleConfig {
    pub enabled: bool,
    pub anchor: OverlayAnchor,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayConfig {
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
            OverlayRole::ArbiSummary,
            OverlayRoleConfig {
                anchor: OverlayAnchor {
                    corner: AnchorCorner::TopRight,
                    norm_x: 0.98,
                    norm_y: 0.06,
                },
                auto_hide_seconds: 30,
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
        Self { roles }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PopoutWindowSpec {
    pub target_id: String,
    pub bounds: [i32; 4],
    pub pinned: bool,
}

/// Named Workspace layout (`Default` + up to 20 user-named workspaces in `workspaces.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceLayout {
    pub name: String,
    pub sidebar_collapsed: bool,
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
            sidebar_order: vec![
                "dashboard".into(),
                "inventory".into(),
                "foundry".into(),
                "mastery".into(),
                "relics".into(),
                "rivens".into(),
                "market".into(),
                "market_analysis".into(),
                "world".into(),
                "syndicates".into(),
                "missions".into(),
                "run_analysis".into(),
                "stats".into(),
                "wiki".into(),
                "settings".into(),
            ],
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
                "recent_runs".into(),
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
        if self.active_workspace == "Default" {
            return &self.default_workspace;
        }
        self.named
            .iter()
            .find(|w| w.name == self.active_workspace)
            .unwrap_or(&self.default_workspace)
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
