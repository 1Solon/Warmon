//! Dual-SQLite (`user.db` + `cache.db`) storage, atomic TOML configs, and disk caches.

pub mod backup;
pub mod cache_db;
pub mod toml_config;
pub mod user_db;

use std::path::{Path, PathBuf};
use thiserror::Error;

pub use backup::{UserBackupManifest, create_user_backup_zip, restore_user_backup_zip};
pub use cache_db::{CACHE_SCHEMA_VERSION, CacheDb, CatalogSearchHit, DropSearchHit, SyncMeta};
pub use toml_config::{load_toml_or_default, save_toml_atomic};
pub use user_db::{CURRENT_USER_SCHEMA_VERSION, UserDb};

/// Storage-layer error type.
#[derive(Debug, Error)]
pub enum StorageError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    SerdeJson(#[from] serde_json::Error),
    #[error("toml decode error: {0}")]
    TomlDe(#[from] toml::de::Error),
    #[error("toml encode error: {0}")]
    TomlSer(#[from] toml::ser::Error),
    #[error("schema integrity error: {0}")]
    Schema(String),
}

/// Canonical on-disk directory layout rooted at `<data_dir>`.
#[derive(Debug, Clone)]
pub struct DataPaths {
    root: PathBuf,
}

impl DataPaths {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn user_db(&self) -> PathBuf {
        self.root.join("user.db")
    }

    pub fn cache_db(&self) -> PathBuf {
        self.root.join("cache.db")
    }

    pub fn config_toml(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    pub fn overlay_toml(&self) -> PathBuf {
        self.root.join("overlay.toml")
    }

    pub fn workspaces_toml(&self) -> PathBuf {
        self.root.join("workspaces.toml")
    }

    pub fn themes_dir(&self) -> PathBuf {
        self.root.join("themes")
    }

    pub fn sounds_dir(&self) -> PathBuf {
        self.root.join("sounds")
    }

    pub fn icon_cache_dir(&self) -> PathBuf {
        self.root.join("cache").join("icons")
    }

    pub fn runs_arbi_dir(&self) -> PathBuf {
        self.root.join("logs").join("runs").join("arbi")
    }

    pub fn runs_pt_dir(&self) -> PathBuf {
        self.root.join("logs").join("runs").join("pt")
    }

    pub fn ocr_debug_dir(&self) -> PathBuf {
        self.root.join("debug").join("ocr")
    }

    pub fn app_logs_dir(&self) -> PathBuf {
        self.root.join("logs").join("app")
    }

    /// Create the standard directory tree under `<data_dir>`.
    pub fn ensure_dirs(&self) -> Result<(), StorageError> {
        for dir in [
            self.root.clone(),
            self.themes_dir(),
            self.sounds_dir(),
            self.icon_cache_dir(),
            self.runs_arbi_dir(),
            self.runs_pt_dir(),
            self.app_logs_dir(),
        ] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use warmon_domain::{
        AppConfig, ImportBatch, MarketSlug, MarketVariant, OverlayConfig, PriceHistoryDay,
        SeedBundle, TradeDirection, TradeItemLine, TradeRecord, WorkspacesConfig,
    };

    #[test]
    fn data_paths_creates_standard_layout() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = DataPaths::new(tmp.path());
        paths.ensure_dirs().expect("ensure dirs");
        assert!(paths.themes_dir().is_dir());
        assert!(paths.icon_cache_dir().is_dir());
        assert!(paths.runs_arbi_dir().is_dir());
        assert!(paths.runs_pt_dir().is_dir());
    }

    #[test]
    fn atomic_toml_configs_round_trip_and_recover_from_corruption() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = DataPaths::new(tmp.path());

        let cfg = AppConfig {
            ui_scale: 1.25,
            setup_completed: true,
            ..Default::default()
        };
        save_toml_atomic(&paths.config_toml(), &cfg).expect("save config");
        let (loaded, err): (AppConfig, _) =
            load_toml_or_default(&paths.config_toml()).expect("load config");
        assert!(err.is_none());
        assert_eq!(loaded.ui_scale, 1.25);
        assert!(loaded.setup_completed);

        let ov = OverlayConfig::default();
        save_toml_atomic(&paths.overlay_toml(), &ov).expect("save overlay");
        let (loaded_ov, err): (OverlayConfig, _) =
            load_toml_or_default(&paths.overlay_toml()).expect("load overlay");
        assert!(err.is_none());
        assert_eq!(loaded_ov.roles.len(), 6);

        let ws = WorkspacesConfig::default();
        save_toml_atomic(&paths.workspaces_toml(), &ws).expect("save workspaces");
        let (loaded_ws, err): (WorkspacesConfig, _) =
            load_toml_or_default(&paths.workspaces_toml()).expect("load workspaces");
        assert!(err.is_none());
        assert_eq!(loaded_ws.active_workspace, "Default");

        // Corrupt TOML falls back cleanly without crashing and creates `.toml.corrupt` backup.
        std::fs::write(paths.config_toml(), "not = [valid toml").expect("write corrupt");
        let (fallback, warn): (AppConfig, _) =
            load_toml_or_default(&paths.config_toml()).expect("fallback");
        assert!(warn.is_some());
        assert!(!fallback.setup_completed);
        assert!(paths.config_toml().with_extension("toml.corrupt").exists());
    }

    #[test]
    fn dual_sqlite_hydrates_synthetic_seed_runs_fts5_and_survives_cache_wipe() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = DataPaths::new(tmp.path());
        paths.ensure_dirs().expect("dirs");

        let user_db = UserDb::open(paths.user_db()).expect("open user.db");
        assert_eq!(
            user_db.schema_version().expect("ver"),
            CURRENT_USER_SCHEMA_VERSION
        );

        let cache_db = CacheDb::open(paths.cache_db()).expect("open cache.db");
        assert!(cache_db.was_rebuilt());

        let seed_raw = include_str!("../../../tests/fixtures/seed/synthetic_seed.json");
        let bundle: SeedBundle = serde_json::from_str(seed_raw).expect("parse synthetic seed");
        cache_db
            .hydrate_seed_bundle(&bundle)
            .expect("hydrate cache.db");
        user_db
            .upsert_baro_visits(&bundle.baro_visits)
            .expect("seed baro visits into user.db");

        // Dual-locale FTS5 search on catalog_search_fts and drops_search_fts.
        let hits = cache_db.search_catalog("Ash Prime", 20).expect("fts items");
        assert!(hits.iter().any(|h| h.name_en == "Ash Prime"));
        let drop_hits = cache_db
            .search_drops("Serration", Some("Enemy"), 20)
            .expect("fts drops");
        assert_eq!(drop_hits.len(), 1);
        assert_eq!(drop_hits[0].location, "Grineer Scorpion");

        // Locally accrued >90d price history lives in user.db.
        let variant =
            MarketVariant::new(MarketSlug::new("ash_prime_set").expect("slug"), None, None);
        user_db
            .upsert_price_history_days(&[PriceHistoryDay {
                variant: variant.clone(),
                day_utc: "2024-01-01".into(),
                volume: 42,
                min_price: Some(90.0),
                max_price: Some(120.0),
                open_price: Some(100.0),
                closed_price: Some(110.0),
                avg_price: Some(105.0),
                wa_price: Some(106.0),
                median: Some(105.0),
                donch_top: Some(120.0),
                donch_bot: Some(90.0),
            }])
            .expect("upsert history");

        // Corrupt cache.db -> automatic wipe-and-rebuild without losing user.db Baro or >90d history!
        drop(cache_db);
        std::fs::write(paths.cache_db(), b"corrupt sqlite bytes!").expect("corrupt cache");
        let rebuilt = CacheDb::open(paths.cache_db()).expect("self-heal cache.db");
        assert!(rebuilt.was_rebuilt());
        assert_eq!(user_db.load_baro_visits().expect("baro").len(), 2);
        assert_eq!(
            user_db.load_price_history(&variant).expect("history").len(),
            1
        );
    }

    #[test]
    fn import_batch_rollback_preserves_user_edited_trades() {
        let user_db = UserDb::open_in_memory().expect("mem user.db");
        user_db
            .insert_import_batch(&ImportBatch {
                id: "batch-1".into(),
                kind: "gdpr".into(),
                source_filename: "trades.csv".into(),
                imported_at_ms: 1_000,
                inserted_count: 2,
                skipped_count: 0,
                rolled_back_at_ms: None,
            })
            .expect("insert batch");

        for (id, src_id) in [("t1", "s1"), ("t2", "s2")] {
            user_db
                .insert_trade(&TradeRecord {
                    id: id.into(),
                    occurred_at_ms: 2_000,
                    trade_type: "sale".into(),
                    partner_name: Some("TennoA".into()),
                    plat_gained: 50,
                    plat_spent: 0,
                    credits_tax: Some(2_000),
                    source: "gdpr".into(),
                    source_record_id: Some(src_id.into()),
                    import_batch_id: Some("batch-1".into()),
                    log_stamp: None,
                    notes: None,
                    edited_at_ms: None,
                    items: vec![TradeItemLine {
                        direction: TradeDirection::Given,
                        internal_path: None,
                        market_slug: Some(MarketSlug::new("ash_prime_set").expect("slug")),
                        item_name: "Ash Prime Set".into(),
                        quantity: 1,
                        mod_rank: -1,
                        subtype: String::new(),
                    }],
                })
                .expect("insert trade");
        }

        // User edits t1 -> must be preserved on rollback while untouched t2 is deleted.
        user_db
            .update_trade_notes_and_edit_stamp("t1", Some("kept note"), 3_000)
            .expect("edit t1");
        let (deleted, preserved) = user_db
            .rollback_import_batch("batch-1", 4_000)
            .expect("rollback");
        assert_eq!(deleted, 1);
        assert_eq!(preserved, 1);
        let remaining = user_db.load_trades().expect("trades");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "t1");
    }

    #[test]
    fn icon_cache_lru_evicts_oldest_past_budget() {
        let cache = CacheDb::open_in_memory().expect("mem cache");
        let ev1 = cache
            .record_icon_and_evict("k1", "h1", "png", 60, 100, 100)
            .expect("rec1");
        assert_eq!(ev1.len(), 0);
        let ev2 = cache
            .record_icon_and_evict("k2", "h2", "png", 60, 200, 100)
            .expect("rec2");
        assert_eq!(ev2, vec![("h1".to_owned(), "png".to_owned())]);
    }

    #[test]
    fn icon_cache_load_all_and_batch_lookup_refresh_lru() {
        let cache = CacheDb::open_in_memory().expect("mem cache");
        cache
            .record_icon_and_evict("k1", "h1", "png", 50, 100, 200)
            .expect("rec1");
        cache
            .record_icon_and_evict("k2", "h2", "webp", 50, 200, 200)
            .expect("rec2");

        let mut all = cache.load_all_cached_icons().expect("load all");
        all.sort();
        assert_eq!(
            all,
            vec![
                ("k1".to_owned(), "h1".to_owned(), "png".to_owned()),
                ("k2".to_owned(), "h2".to_owned(), "webp".to_owned()),
            ]
        );

        // Batch-touch `k1` at t=300 so `k2` (t=200) becomes the oldest and gets evicted next.
        let hits = cache
            .lookup_icons_batch(&["k1".to_owned(), "missing".to_owned()], 300)
            .expect("batch lookup");
        assert_eq!(
            hits,
            vec![("k1".to_owned(), "h1".to_owned(), "png".to_owned())]
        );

        let evicted = cache
            .record_icon_and_evict("k3", "h3", "png", 120, 400, 200)
            .expect("rec3");
        assert_eq!(evicted, vec![("h2".to_owned(), "webp".to_owned())]);
    }

    #[test]
    fn personal_profile_round_trips_in_user_db() {
        use warmon_domain::{
            CodexScanEntry, IntrinsicsProgress, PersonalProfileSummary, ProgressPair,
            StarChartProgress,
        };
        let db = UserDb::open_in_memory().expect("mem user db");
        assert!(db.load_personal_profile().expect("empty").is_none());

        let profile = PersonalProfileSummary {
            account_id: "0123456789abcdef01234567".to_owned(),
            display_name: Some("TennoTester".to_owned()),
            mastery_rank: Some(29),
            star_chart: StarChartProgress {
                normal: ProgressPair {
                    done: 240,
                    total: 250,
                },
                junctions: ProgressPair {
                    done: 13,
                    total: 13,
                },
                steel_path: ProgressPair {
                    done: 120,
                    total: 250,
                },
                steel_path_junctions: ProgressPair { done: 9, total: 13 },
            },
            intrinsics: IntrinsicsProgress {
                railjack: ProgressPair {
                    done: 45,
                    total: 50,
                },
                drifter: ProgressPair {
                    done: 38,
                    total: 40,
                },
            },
            codex_scans: vec![CodexScanEntry {
                internal_path: "/Lotus/Types/Enemies/Grineer/GrineerLancer".to_owned(),
                scans: 22,
            }],
            synced_at_ms: 1_700_000_000_000,
        };
        db.save_personal_profile(&profile, Some(b"{}"))
            .expect("save profile");
        let loaded = db
            .load_personal_profile()
            .expect("load profile")
            .expect("some profile");
        assert_eq!(loaded, profile);
    }
}
