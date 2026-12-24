//! Dual-SQLite (`user.db` + `cache.db`) storage, atomic TOML configs, and disk caches.

pub mod backup;
pub mod cache_db;
pub mod toml_config;
pub mod user_db;

use std::path::{Path, PathBuf};
use thiserror::Error;

pub use backup::{UserBackupManifest, create_user_backup_zip, restore_user_backup_zip};
pub use cache_db::{
    CACHE_SCHEMA_VERSION, CacheDb, CatalogReplacePolicy, CatalogSearchHit, DropSearchHit,
    IconEvictionOutcome, IconPublishEntry, IconPublishOutcome, SyncMeta,
};
pub use toml_config::{load_toml_or_default, save_toml_atomic};
pub use user_db::{CURRENT_USER_SCHEMA_VERSION, InventoryCommitParams, UserDb};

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

        // Hydrating a live catalog replaces stale synthetic rows instead of leaving duplicate paths behind.
        rebuilt
            .hydrate_seed_bundle(&bundle)
            .expect("hydrate synthetic");
        let live_bundle = SeedBundle {
            schema_version: 1,
            kind: "live".to_owned(),
            catalog_items: vec![warmon_domain::CatalogItem {
                internal_path: warmon_domain::InternalPath::normalize(
                    "/Lotus/Powersuits/Ninja/AshPrime",
                )
                .expect("valid"),
                category: "Warframe".to_owned(),
                name_en: "Ash Prime".to_owned(),
                localized_names: std::collections::BTreeMap::new(),
                mastery_req: Some(0),
                tradable: false,
                vaulted: false,
                ducats: None,
                max_rank: None,
                texture_path: None,
                extra: serde_json::Value::Null,
            }],
            ..Default::default()
        };
        rebuilt
            .hydrate_seed_bundle(&live_bundle)
            .expect("hydrate live");
        let after = rebuilt.load_catalog_items().expect("load items");
        assert_eq!(after.len(), 1);
        assert_eq!(
            after[0].internal_path.as_str(),
            "/Lotus/Powersuits/Ninja/AshPrime"
        );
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

    #[test]
    fn partial_catalog_policy_preserves_existing_items() {
        use warmon_domain::{CatalogItem, InternalPath};
        let cache = CacheDb::open_in_memory().expect("mem cache");
        let mk_item = |path: &str, cat: &str, name: &str| CatalogItem {
            internal_path: InternalPath::normalize_lossy(path),
            category: cat.into(),
            name_en: name.into(),
            localized_names: std::collections::BTreeMap::new(),
            mastery_req: None,
            tradable: true,
            vaulted: false,
            ducats: Some(45),
            max_rank: None,
            texture_path: Some("/Lotus/Interface/Icons/Braton.png".into()),
            extra: serde_json::Value::Null,
        };
        let full = SeedBundle {
            catalog_items: vec![
                mk_item("/Lotus/Weapons/Tenno/Braton", "Weapon", "Braton"),
                mk_item("/Lotus/Powersuits/Excalibur", "Warframe", "Excalibur"),
            ],
            ..Default::default()
        };
        cache.hydrate_seed_bundle(&full).expect("full hydrate");

        // Partial refresh with missing texture/ducats/tradable must NOT overwrite richer cached metadata
        // AND must not wipe missing categories when `replace_items == false`.
        let partial_excal = CatalogItem {
            internal_path: InternalPath::normalize_lossy("/Lotus/Powersuits/Excalibur"),
            category: "Warframe".into(),
            name_en: "Excalibur".into(),
            localized_names: std::collections::BTreeMap::new(),
            mastery_req: None,
            tradable: false,
            vaulted: false,
            ducats: None,
            max_rank: None,
            texture_path: None,
            extra: serde_json::Value::Null,
        };
        let partial = SeedBundle {
            catalog_items: vec![
                partial_excal,
                mk_item("/Lotus/Powersuits/Volt", "Warframe", "Volt"),
            ],
            ..Default::default()
        };
        cache
            .hydrate_seed_bundle_with_policy(&partial, CatalogReplacePolicy::merge_only(), None)
            .expect("partial merge");
        let all = cache.load_catalog_items().expect("load items");
        assert_eq!(all.len(), 3);
        assert!(all.iter().any(|i| i.name_en == "Braton"));
        assert!(all.iter().any(|i| i.name_en == "Volt"));
        let excal = all
            .iter()
            .find(|i| i.name_en == "Excalibur")
            .expect("excal preserved");
        assert!(excal.tradable, "partial merge must not clear tradable");
        assert_eq!(excal.ducats, Some(45), "partial merge must keep ducats");
        assert!(
            excal.texture_path.is_some(),
            "partial merge must preserve existing texture_path"
        );
    }

    #[test]
    fn legacy_overlay_toml_with_arbi_summary_preserves_other_roles() {
        use warmon_domain::{AnchorCorner, OverlayRole};
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join("overlay.toml");
        std::fs::write(
            &path,
            r#"
[roles.arbi_summary]
enabled = true
opacity = 0.85

[roles.arbi_summary.anchor]
corner = "top_left"
norm_x = 0.1
norm_y = 0.1

[roles.relic_rewards]
enabled = false
opacity = 0.62
auto_hide_seconds = 33

[roles.relic_rewards.anchor]
corner = "bottom_right"
norm_x = 0.91
norm_y = 0.88
"#,
        )
        .expect("write legacy overlay.toml");

        let (mut loaded, err): (OverlayConfig, _) =
            load_toml_or_default(&path).expect("load legacy overlay.toml");
        assert!(err.is_none(), "expected clean migration, got: {err:?}");
        loaded.ensure_all_roles();
        let relic = loaded
            .roles
            .get(&OverlayRole::RelicRewards)
            .expect("relic_rewards preserved");
        assert!(!relic.enabled);
        assert!((relic.opacity - 0.62).abs() < 1e-4);
        assert_eq!(relic.auto_hide_seconds, 33);
        assert_eq!(relic.anchor.corner, AnchorCorner::BottomRight);
        assert!(loaded.roles.contains_key(&OverlayRole::KimGuide));
    }

    #[test]
    fn shared_content_addressed_icon_is_not_unlinked_while_another_key_references_it() {
        let cache = CacheDb::open_in_memory().expect("mem cache");
        let first = cache
            .record_icons_batch_and_evict(
                &[
                    ("k1".into(), "shared_sha".into(), "png".into(), 60),
                    ("k2".into(), "shared_sha".into(), "png".into(), 60),
                ],
                100,
                150,
            )
            .expect("batch1");
        assert_eq!(first.evicted_keys, Vec::<String>::new());

        // Touch k2 so k1 is oldest; adding k3 evicts k1 ONLY, keeping `shared_sha` referenced by k2.
        let _ = cache
            .lookup_icons_batch(&["k2".into()], 200)
            .expect("touch k2");
        let second = cache
            .record_icons_batch_and_evict(
                &[("k3".into(), "other_sha".into(), "png".into(), 70)],
                300,
                150,
            )
            .expect("batch2");
        assert_eq!(second.evicted_keys, vec!["k1".to_owned()]);
        assert!(
            second.unreferenced_files.is_empty(),
            "shared_sha is still referenced by k2"
        );

        // Adding k4 evicts k2 as well -> now `shared_sha` has 0 refs and can be unlinked.
        let third = cache
            .record_icons_batch_and_evict(
                &[("k4".into(), "fourth_sha".into(), "png".into(), 100)],
                400,
                150,
            )
            .expect("batch3");
        assert!(third.evicted_keys.contains(&"k2".to_owned()));
        assert!(
            third
                .unreferenced_files
                .contains(&("shared_sha".to_owned(), "png".to_owned()))
        );
    }

    #[test]
    fn commit_inventory_snapshot_rejects_account_mismatch_atomically() {
        use warmon_domain::{AccountBinding, CurrencyBalances, NormalizedInventory};
        let db = UserDb::open_in_memory().expect("mem user db");
        db.upsert_account_binding(&AccountBinding {
            account_id: "acct_bound_1".into(),
            display_name: Some("BoundTenno".into()),
            bound_at_ms: 100,
            updated_at_ms: 100,
        })
        .expect("bind");

        let inv = NormalizedInventory {
            currencies: CurrencyBalances {
                platinum: 777,
                ..Default::default()
            },
            ..Default::default()
        };
        let err = db
            .commit_inventory_snapshot(&InventoryCommitParams {
                account_id: Some("acct_other_2"),
                display_name: None,
                allow_bind_if_unbound: true,
                force_rebind: false,
                allow_unidentified_when_bound: false,
                raw_json: br#"{"Platinum":777}"#,
                last_inventory_sync_oid: Some("oid_bad"),
                sync_at_ms: 200,
                source: "test",
                captured_at_ms: 200,
                normalized: &inv,
                mission_run: None,
            })
            .expect_err("account mismatch must fail");
        let err_msg = err.to_string();
        assert!(
            !err_msg.contains("acct_bound_1") && !err_msg.contains("acct_other_2"),
            "mismatch error must not leak account IDs: {err_msg}"
        );
        assert!(db.load_latest_raw_inventory().expect("load raw").is_none());
        assert_eq!(db.load_currencies().expect("currencies").platinum, 0);

        // Unidentified snapshot rejected on already-bound profile when disallowed.
        assert!(
            db.commit_inventory_snapshot(&InventoryCommitParams {
                account_id: None,
                display_name: None,
                allow_bind_if_unbound: true,
                force_rebind: false,
                allow_unidentified_when_bound: false,
                raw_json: br#"{"Platinum":777}"#,
                last_inventory_sync_oid: Some("oid_anon"),
                sync_at_ms: 200,
                source: "test",
                captured_at_ms: 200,
                normalized: &inv,
                mission_run: None,
            })
            .is_err()
        );

        // Force rebind succeeds atomically inside the same transaction.
        db.commit_inventory_snapshot(&InventoryCommitParams {
            account_id: Some("acct_other_2"),
            display_name: Some("AltTenno"),
            allow_bind_if_unbound: true,
            force_rebind: true,
            allow_unidentified_when_bound: false,
            raw_json: br#"{"Platinum":777}"#,
            last_inventory_sync_oid: Some("oid_rebind"),
            sync_at_ms: 300,
            source: "test",
            captured_at_ms: 300,
            normalized: &inv,
            mission_run: None,
        })
        .expect("force rebind commits");
        assert_eq!(
            db.get_account_binding()
                .expect("binding")
                .map(|b| b.account_id),
            Some("acct_other_2".into())
        );
        assert_eq!(db.load_currencies().expect("currencies").platinum, 777);
    }

    #[test]
    fn backup_restore_preserves_wal_data_in_pre_restore_and_cleans_sidecars() {
        let src_tmp = tempfile::tempdir().expect("src");
        let src_paths = DataPaths::new(src_tmp.path());
        src_paths.ensure_dirs().expect("dirs");
        let src_db = UserDb::open(src_paths.user_db()).expect("src db");
        src_db
            .upsert_account_binding(&warmon_domain::AccountBinding {
                account_id: "backup_acct".into(),
                display_name: Some("BackupTenno".into()),
                bound_at_ms: 10,
                updated_at_ms: 10,
            })
            .expect("bind src");
        let zip_path = src_tmp.path().join("backup.zip");
        create_user_backup_zip(&src_db, &src_paths, &zip_path, 1_000).expect("create backup");
        drop(src_db);

        let dst_tmp = tempfile::tempdir().expect("dst");
        let dst_paths = DataPaths::new(dst_tmp.path());
        dst_paths.ensure_dirs().expect("dst dirs");
        {
            let dst_db = UserDb::open(dst_paths.user_db()).expect("dst db");
            dst_db
                .upsert_account_binding(&warmon_domain::AccountBinding {
                    account_id: "wal_acct".into(),
                    display_name: Some("WalTenno".into()),
                    bound_at_ms: 20,
                    updated_at_ms: 20,
                })
                .expect("bind dst");
        }
        // Leave a bogus sidecar file to verify restore cleans sidecars before swapping.
        let wal_sidecar = dst_paths.root().join("user.db-wal");
        std::fs::write(&wal_sidecar, b"stale-wal").ok();

        restore_user_backup_zip(&zip_path, &dst_paths).expect("restore");
        assert!(!wal_sidecar.exists());

        let pre = dst_paths.root().join("user.db.bak-pre-restore");
        let pre_db = UserDb::open(&pre).expect("open pre-restore");
        assert_eq!(
            pre_db
                .get_account_binding()
                .expect("pre binding")
                .map(|b| b.account_id),
            Some("wal_acct".into())
        );

        let restored_db = UserDb::open(dst_paths.user_db()).expect("open restored");
        assert_eq!(
            restored_db
                .get_account_binding()
                .expect("restored binding")
                .map(|b| b.account_id),
            Some("backup_acct".into())
        );
        drop(restored_db);

        // Fault-injection test: failing on the second config file (`overlay.toml`) rolls back
        // BOTH `user.db` AND `config.toml` cleanly!
        let fault_tmp = tempfile::tempdir().expect("fault");
        let fault_paths = DataPaths::new(fault_tmp.path());
        fault_paths.ensure_dirs().expect("fault dirs");
        {
            let fdb = UserDb::open(fault_paths.user_db()).expect("fault db");
            fdb.upsert_account_binding(&warmon_domain::AccountBinding {
                account_id: "orig_acct".into(),
                display_name: None,
                bound_at_ms: 1,
                updated_at_ms: 1,
            })
            .expect("bind orig");
        }
        save_toml_atomic(
            &fault_paths.config_toml(),
            &AppConfig {
                ui_scale: 1.42,
                ..Default::default()
            },
        )
        .expect("save orig config");
        save_toml_atomic(&fault_paths.overlay_toml(), &OverlayConfig::default())
            .expect("save orig overlay");

        // Build a zip containing user.db + config.toml + overlay.toml.
        let bak_src = tempfile::tempdir().expect("bak_src");
        let bak_src_paths = DataPaths::new(bak_src.path());
        bak_src_paths.ensure_dirs().expect("bak_src dirs");
        let bak_db = UserDb::open(bak_src_paths.user_db()).expect("bak db");
        bak_db
            .upsert_account_binding(&warmon_domain::AccountBinding {
                account_id: "new_acct".into(),
                display_name: None,
                bound_at_ms: 2,
                updated_at_ms: 2,
            })
            .expect("bind new");
        save_toml_atomic(
            &bak_src_paths.config_toml(),
            &AppConfig {
                ui_scale: 0.90,
                ..Default::default()
            },
        )
        .expect("save new config");
        save_toml_atomic(&bak_src_paths.overlay_toml(), &OverlayConfig::default())
            .expect("save new overlay");
        let full_zip = bak_src.path().join("full.zip");
        create_user_backup_zip(&bak_db, &bak_src_paths, &full_zip, 500).expect("zip");
        drop(bak_db);

        assert!(
            backup::restore_user_backup_zip_with_fault(
                &full_zip,
                &fault_paths,
                Some("overlay.toml")
            )
            .is_err()
        );
        let after_db = UserDb::open(fault_paths.user_db()).expect("reopen after rollback");
        assert_eq!(
            after_db
                .get_account_binding()
                .expect("orig binding restored")
                .map(|b| b.account_id),
            Some("orig_acct".into())
        );
        let (after_cfg, _): (AppConfig, _) =
            load_toml_or_default(&fault_paths.config_toml()).expect("load orig cfg");
        assert!((after_cfg.ui_scale - 1.42).abs() < 1e-4);

        // Concurrent live writer holding an open SQLite write lock must block restore cleanly.
        drop(after_db);
        let live_conn = rusqlite::Connection::open(fault_paths.user_db()).expect("open live");
        live_conn
            .execute_batch("BEGIN EXCLUSIVE;")
            .expect("begin exclusive");
        assert!(restore_user_backup_zip(&full_zip, &fault_paths).is_err());
        let _ = live_conn.execute_batch("ROLLBACK;");
        drop(live_conn);

        // Restoring into an empty profile with a mid-restore config failure removes the newly
        // created `user.db` and `config.toml` so no half-created profile files remain.
        let fresh_tmp = tempfile::tempdir().expect("fresh");
        let fresh_paths = DataPaths::new(fresh_tmp.path());
        fresh_paths.ensure_dirs().expect("fresh dirs");
        assert!(
            backup::restore_user_backup_zip_with_fault(
                &full_zip,
                &fresh_paths,
                Some("overlay.toml")
            )
            .is_err()
        );
        assert!(!fresh_paths.user_db().exists());
        assert!(!fresh_paths.config_toml().exists());

        // Attempting to open `UserDb` BETWEEN snapshot completion and file replacement MUST fail
        // cleanly because restore holds the exclusive OS profile lock across the full operation.
        let opened_mid_restore = std::cell::Cell::new(false);
        backup::restore_user_backup_zip_with_hook(
            &full_zip,
            &fault_paths,
            None,
            Some(&|p| {
                opened_mid_restore.set(UserDb::open(p.user_db()).is_ok());
            }),
        )
        .expect("restore succeeds");
        assert!(
            !opened_mid_restore.get(),
            "UserDb::open must be blocked while restore holds exclusive profile lock"
        );

        // And an open `UserDb` blocks restore cleanly before any mutation occurs.
        let held_db = UserDb::open(fault_paths.user_db()).expect("reopen after restore");
        assert!(restore_user_backup_zip(&full_zip, &fault_paths).is_err());
        drop(held_db);

        // If rollback itself fails (e.g., rollback source removed during replacement), recovery
        // files MUST be preserved in a unique `.restore-recovery-*` directory, the error MUST
        // report the rollback failure, and a subsequent restore retry MUST NOT destroy them.
        let rb_err = backup::restore_user_backup_zip_with_hook(
            &full_zip,
            &fault_paths,
            Some("overlay.toml"),
            Some(&|p| {
                if let Ok(rd) = std::fs::read_dir(p.root()) {
                    for entry in rd.flatten() {
                        if entry
                            .file_name()
                            .to_string_lossy()
                            .starts_with(".restore-stage-")
                        {
                            let _ = std::fs::remove_file(entry.path().join("rollback/config.toml"));
                        }
                    }
                }
            }),
        )
        .expect_err("fault must fail");
        assert!(
            rb_err.to_string().contains("rollback ALSO failed"),
            "rollback failure must be reported: {rb_err}"
        );
        let recovery_dir = std::fs::read_dir(fault_paths.root())
            .expect("read root")
            .flatten()
            .find(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".restore-recovery-")
            })
            .expect("recovery directory preserved")
            .path();
        assert!(recovery_dir.join("user.db.bak-pre-restore").exists());

        // Retrying restoration while unresolved recovery files exist MUST refuse cleanly and
        // preserve the recovery directory and original pre-restore backup intact.
        let retry_err = restore_user_backup_zip(&full_zip, &fault_paths)
            .expect_err("retry must refuse while unresolved recovery directory exists");
        assert!(
            retry_err
                .to_string()
                .contains("unresolved restore recovery directory"),
            "unexpected retry error: {retry_err}"
        );
        assert!(recovery_dir.exists());
        assert!(recovery_dir.join("user.db.bak-pre-restore").exists());

        // Even if renaming `.restore-stage-*` -> `.restore-recovery-*` had failed (leaving a
        // `.restore-stage-*` directory with `.recovery-preserved`), subsequent restores MUST STILL
        // refuse to run and leave the recovery files untouched.
        let stage_fallback_dir = fault_paths.root().join(".restore-stage-rename-fallback");
        std::fs::rename(&recovery_dir, &stage_fallback_dir).expect("simulate rename fallback");
        assert!(stage_fallback_dir.join(".recovery-preserved").exists());
        let retry_fallback_err = restore_user_backup_zip(&full_zip, &fault_paths)
            .expect_err("retry must refuse when marked .restore-stage-* recovery dir exists");
        assert!(
            retry_fallback_err
                .to_string()
                .contains("unresolved restore recovery directory"),
            "unexpected fallback retry error: {retry_fallback_err}"
        );
        assert!(stage_fallback_dir.join("user.db.bak-pre-restore").exists());
    }

    #[test]
    fn partial_merge_preserves_richer_existing_category_name_and_extra_metadata() {
        let db = CacheDb::open_in_memory().expect("cache db");
        let path = warmon_domain::InternalPath::normalize("/Lotus/Types/Sentinels/CarrierPrime")
            .expect("path");
        let rich = warmon_domain::SeedBundle {
            schema_version: 1,
            kind: "full".into(),
            catalog_items: vec![warmon_domain::CatalogItem {
                internal_path: path.clone(),
                category: "Companion".into(),
                name_en: "Carrier Prime".into(),
                localized_names: std::collections::BTreeMap::new(),
                mastery_req: Some(0),
                tradable: false,
                vaulted: true,
                ducats: Some(45),
                max_rank: Some(30),
                texture_path: Some("/Lotus/Interface/Icons/CarrierPrime.png".into()),
                extra: serde_json::json!({"description": "Armored sentinel"}),
            }],
            ..Default::default()
        };
        db.hydrate_seed_bundle(&rich).expect("hydrate rich");

        // Partial refresh brings a WFM-derived fallback row with generic category `"Misc"`,
        // slug-like name, and only `wfm_slug` in `extra`: richer existing DE fields MUST survive
        // while still absorbing supplemental `wfm_slug` + `tradable = true`.
        let partial = warmon_domain::SeedBundle {
            schema_version: 1,
            kind: "partial".into(),
            catalog_items: vec![warmon_domain::CatalogItem {
                internal_path: path.clone(),
                category: "Misc".into(),
                name_en: "carrier_prime_set".into(),
                localized_names: std::collections::BTreeMap::new(),
                mastery_req: None,
                tradable: true,
                vaulted: false,
                ducats: None,
                max_rank: None,
                texture_path: None,
                extra: serde_json::json!({"wfm_slug": "carrier_prime_set"}),
            }],
            ..Default::default()
        };
        db.hydrate_seed_bundle_with_policy(
            &partial,
            CatalogReplacePolicy {
                replace_items: false,
                replace_recipes: false,
                replace_relics: false,
                replace_drops: false,
            },
            None,
        )
        .expect("partial merge");

        let items = db.load_catalog_items().expect("load items");
        let merged = items
            .iter()
            .find(|i| i.internal_path == path)
            .expect("carrier prime preserved");
        assert_eq!(merged.category, "Companion");
        assert_eq!(merged.name_en, "Carrier Prime");
        assert_eq!(
            merged.texture_path.as_deref(),
            Some("/Lotus/Interface/Icons/CarrierPrime.png")
        );
        assert!(merged.tradable);
        assert!(merged.vaulted);
        assert_eq!(merged.extra["description"], "Armored sentinel");
        assert_eq!(merged.extra["wfm_slug"], "carrier_prime_set");
    }

    #[test]
    fn publish_icons_batch_and_evict_preserves_shared_hash_across_interleaved_batches() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let icon_dir = tmp.path().join("icons");
        let db = CacheDb::open_in_memory().expect("cache db");
        let shared_bytes = vec![0x89u8, b'P', b'N', b'G', 1, 2, 3, 4, 5, 6];
        let shared_sha = "deadbeef01";
        let shared_path = icon_dir.join(format!("{shared_sha}.png"));

        // Publish key A with shared bytes (size 10) at t=100 under max_bytes=15.
        let out_a = db
            .publish_icons_batch_and_evict(
                &icon_dir,
                &[IconPublishEntry {
                    source_key: "/Lotus/A".into(),
                    sha256: shared_sha.into(),
                    ext: "png".into(),
                    bytes: shared_bytes.clone(),
                }],
                100,
                15,
            )
            .expect("publish A");
        assert_eq!(out_a.published_paths.len(), 1);
        assert!(shared_path.exists());

        // Publish key B with the EXACT SAME content hash under max_bytes=15 (total 20 > 15):
        // key A is evicted in the same critical section, yet key B still references `shared_sha`,
        // so the shared file MUST stay intact on disk!
        let out_b = db
            .publish_icons_batch_and_evict(
                &icon_dir,
                &[IconPublishEntry {
                    source_key: "/Lotus/B".into(),
                    sha256: shared_sha.into(),
                    ext: "png".into(),
                    bytes: shared_bytes,
                }],
                200,
                15,
            )
            .expect("publish B");
        assert_eq!(out_b.evicted_keys, vec!["/Lotus/A".to_owned()]);
        assert!(
            shared_path.exists(),
            "shared content-addressed file must not be deleted while key B still references it"
        );

        // Now publish a different hash key C (size 12) under max_bytes=15: key B is evicted and
        // zero keys remain referencing `shared_sha`, so the old shared file IS cleaned up atomically.
        let out_c = db
            .publish_icons_batch_and_evict(
                &icon_dir,
                &[IconPublishEntry {
                    source_key: "/Lotus/C".into(),
                    sha256: "cafebabe02".into(),
                    ext: "png".into(),
                    bytes: vec![1u8; 12],
                }],
                300,
                15,
            )
            .expect("publish C");
        assert_eq!(out_c.evicted_keys, vec!["/Lotus/B".to_owned()]);
        assert!(
            !shared_path.exists(),
            "unreferenced content file should be removed once all referencing keys are evicted"
        );
        assert!(icon_dir.join("cafebabe02.png").exists());
    }

    #[test]
    fn force_rebind_failure_after_binding_update_rolls_back_atomically() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let db_path = tmp.path().join("user.db");
        let db = UserDb::open(&db_path).expect("open user.db");

        let inv_a = warmon_domain::NormalizedInventory {
            account_id: Some("acct_original".into()),
            display_name: Some("OriginalTenno".into()),
            sync_at_ms: 1_000,
            ..Default::default()
        };
        db.commit_inventory_snapshot(&InventoryCommitParams {
            account_id: inv_a.account_id.as_deref(),
            display_name: inv_a.display_name.as_deref(),
            allow_bind_if_unbound: true,
            force_rebind: false,
            allow_unidentified_when_bound: false,
            raw_json: br#"{"AccountId":"acct_original"}"#,
            last_inventory_sync_oid: None,
            sync_at_ms: 1_000,
            source: "live_memory",
            captured_at_ms: 1_000,
            normalized: &inv_a,
            mission_run: None,
        })
        .expect("initial commit");

        // Inject a deterministic SQLite trigger failure AFTER `account_binding` is updated.
        let trigger_conn = rusqlite::Connection::open(&db_path).expect("trigger conn");
        trigger_conn
            .execute_batch(
                "CREATE TRIGGER fail_after_rebind
                 BEFORE INSERT ON inventory_raw_snapshots
                 BEGIN
                     SELECT RAISE(ABORT, 'injected post-binding failure');
                 END;",
            )
            .expect("create trigger");
        drop(trigger_conn);

        let inv_b = warmon_domain::NormalizedInventory {
            account_id: Some("acct_rebind_fail".into()),
            display_name: Some("OtherTenno".into()),
            sync_at_ms: 2_000,
            ..Default::default()
        };
        let err = db
            .commit_inventory_snapshot(&InventoryCommitParams {
                account_id: inv_b.account_id.as_deref(),
                display_name: inv_b.display_name.as_deref(),
                allow_bind_if_unbound: true,
                force_rebind: true,
                allow_unidentified_when_bound: false,
                raw_json: br#"{"AccountId":"acct_rebind_fail"}"#,
                last_inventory_sync_oid: None,
                sync_at_ms: 2_000,
                source: "inventory_file",
                captured_at_ms: 2_000,
                normalized: &inv_b,
                mission_run: None,
            })
            .expect_err("post-binding trigger failure must abort commit");
        assert!(err.to_string().contains("injected post-binding failure"));

        // Binding must remain `acct_original` because the entire transaction rolled back.
        let binding = db
            .get_account_binding()
            .expect("binding query")
            .expect("binding present");
        assert_eq!(binding.account_id, "acct_original");
        assert_eq!(binding.display_name.as_deref(), Some("OriginalTenno"));
    }
}
