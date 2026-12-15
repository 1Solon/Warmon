//! `cache.db` embedded SQLite store: versioned wipe-and-rebuild, `FTS5` dual-locale search,
//! seed hydration, upstream sync metadata, ephemeral WFM snapshots, and 256 MiB icon LRU index.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use rusqlite::{Connection, OptionalExtension, params};
use warmon_domain::{
    ArbiScheduleEntry, CatalogItem, CatalogRecipe, CatalogRelic, DropSource, InternalPath,
    MarketSlug, MarketVariant, MyMarketOrder, MyRivenContract, PriceSnapshot, RecipeIngredient,
    RelicReward, SeedBundle, WfmCatalogItem, WfmOrderSummary,
};

use crate::StorageError;

pub const CACHE_SCHEMA_VERSION: u32 = 2;
const CACHE_SCHEMA_SQL: &str = include_str!("../schema/cache.sql");

/// Search hit returned by `cache.db::catalog_search_fts` (Wiki `Item` mode & `Ctrl+K` Palette).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogSearchHit {
    pub internal_path: InternalPath,
    pub name_en: String,
    pub market_slug: Option<MarketSlug>,
    pub category: String,
    pub vaulted: bool,
    pub tradable: bool,
    pub ducats: Option<i32>,
}

/// Search hit returned by `cache.db::drops_search_fts` (Wiki `Place` / `Enemy` / `Item` drops).
#[derive(Debug, Clone, PartialEq)]
pub struct DropSearchHit {
    pub id: i64,
    pub item_name: String,
    pub internal_path: Option<InternalPath>,
    pub source_kind: String,
    pub location: String,
    pub rotation: Option<String>,
    pub rarity: Option<String>,
    pub chance: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncMeta {
    pub source_key: String,
    pub etag: Option<String>,
    pub version_hash: Option<String>,
    pub last_fetched_at_ms: i64,
    pub expires_at_ms: Option<i64>,
}

/// Thread-safe handle to wipe-and-rebuildable `cache.db`.
pub struct CacheDb {
    path: Option<PathBuf>,
    conn: Mutex<Connection>,
    was_rebuilt: bool,
}

impl CacheDb {
    /// Open `cache.db`, wiping and recreating cleanly if missing, corrupt, or schema-mismatched.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, StorageError> {
        let path = path.into();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut needs_rebuild = !path.exists();
        if !needs_rebuild {
            match Connection::open(&path) {
                Ok(c) => {
                    let version = c
                        .pragma_query_value::<u32, _>(None, "user_version", |r| r.get(0))
                        .ok();
                    let quick_ok = c
                        .pragma_query_value::<String, _>(None, "quick_check", |r| r.get(0))
                        .is_ok_and(|s| s.eq_ignore_ascii_case("ok"));
                    if version != Some(CACHE_SCHEMA_VERSION) || !quick_ok {
                        needs_rebuild = true;
                    }
                }
                Err(_) => {
                    needs_rebuild = true;
                }
            }
        }

        if needs_rebuild {
            remove_sqlite_files(&path);
        }

        let conn = Connection::open(&path)?;
        apply_cache_pragmas(&conn, true)?;
        if needs_rebuild {
            init_cache_schema(&conn)?;
        }
        Ok(Self {
            path: Some(path),
            conn: Mutex::new(conn),
            was_rebuilt: needs_rebuild,
        })
    }

    /// Open an in-memory `cache.db` initialized with `schema/cache.sql`.
    pub fn open_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        apply_cache_pragmas(&conn, false)?;
        init_cache_schema(&conn)?;
        Ok(Self {
            path: None,
            conn: Mutex::new(conn),
            was_rebuilt: true,
        })
    }

    pub fn was_rebuilt(&self) -> bool {
        self.was_rebuilt
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn lock_conn(&self) -> Result<MutexGuard<'_, Connection>, StorageError> {
        self.conn
            .lock()
            .map_err(|_| StorageError::Schema("cache.db mutex poisoned".into()))
    }

    /// Hydrate `cache.db` from a compressed `.zst` seed bundle (returning the parsed `SeedBundle`
    /// so the caller can also upsert `baro_visits` into `user.db`).
    pub fn hydrate_from_zst(&self, compressed: &[u8]) -> Result<SeedBundle, StorageError> {
        let json_bytes = zstd::stream::decode_all(compressed)
            .map_err(|e| StorageError::Schema(format!("zstd decode seed failed: {e}")))?;
        let bundle: SeedBundle = serde_json::from_slice(&json_bytes)?;
        self.hydrate_seed_bundle(&bundle)?;
        Ok(bundle)
    }

    /// Hydrate all static catalog tables and rebuild `FTS5` indexes atomically from `SeedBundle`.
    pub fn hydrate_seed_bundle(&self, bundle: &SeedBundle) -> Result<(), StorageError> {
        let mut conn = self.lock_conn()?;
        let _ = conn.pragma_update(None, "synchronous", "OFF");
        let tx = conn.transaction()?;

        {
            let mut stmt = tx.prepare(
                "INSERT OR REPLACE INTO catalog_items
                 (internal_path, category, name_en, localized_names_json, mastery_req, tradable, vaulted, ducats, max_rank, texture_path, extra_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            )?;
            for item in &bundle.catalog_items {
                let loc = serde_json::to_string(&item.localized_names)?;
                let extra = if item.extra.is_null() {
                    None
                } else {
                    Some(serde_json::to_string(&item.extra)?)
                };
                stmt.execute(params![
                    item.internal_path.as_str(),
                    item.category,
                    item.name_en,
                    loc,
                    item.mastery_req,
                    i32::from(item.tradable),
                    i32::from(item.vaulted),
                    item.ducats,
                    item.max_rank,
                    item.texture_path,
                    extra
                ])?;
            }
        }

        {
            let mut r_stmt = tx.prepare(
                "INSERT OR REPLACE INTO catalog_recipes
                 (recipe_path, result_path, result_count, build_time_sec, build_price, extra_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            let mut i_stmt = tx.prepare(
                "INSERT OR REPLACE INTO catalog_recipe_ingredients (recipe_path, ingredient_path, count)
                 VALUES (?1, ?2, ?3)",
            )?;
            for recipe in &bundle.catalog_recipes {
                let extra = if recipe.extra.is_null() {
                    None
                } else {
                    Some(serde_json::to_string(&recipe.extra)?)
                };
                r_stmt.execute(params![
                    recipe.recipe_path.as_str(),
                    recipe.result_path.as_str(),
                    recipe.result_count,
                    recipe.build_time_sec,
                    recipe.build_price,
                    extra
                ])?;
                for ing in &recipe.ingredients {
                    i_stmt.execute(params![
                        recipe.recipe_path.as_str(),
                        ing.ingredient_path.as_str(),
                        ing.count
                    ])?;
                }
            }
        }

        {
            let mut rel_stmt = tx.prepare(
                "INSERT OR REPLACE INTO catalog_relics (relic_path, tier, code, name_en, market_slug, vaulted)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            let mut rew_stmt = tx.prepare(
                "INSERT OR REPLACE INTO catalog_relic_rewards
                 (relic_path, reward_name, reward_internal_path, reward_market_slug, rarity, chance_intact, ducats)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for relic in &bundle.catalog_relics {
                rel_stmt.execute(params![
                    relic.relic_path.as_str(),
                    relic.tier,
                    relic.code,
                    relic.name_en,
                    relic.market_slug.as_ref().map(MarketSlug::as_str),
                    i32::from(relic.vaulted)
                ])?;
                for rew in &relic.rewards {
                    rew_stmt.execute(params![
                        relic.relic_path.as_str(),
                        rew.reward_name,
                        rew.reward_internal_path.as_ref().map(InternalPath::as_str),
                        rew.reward_market_slug.as_ref().map(MarketSlug::as_str),
                        rew.rarity,
                        rew.chance_intact,
                        rew.ducats
                    ])?;
                }
            }
        }

        if !bundle.catalog_drops.is_empty() {
            tx.execute("DELETE FROM catalog_drops", [])?;
            let mut stmt = tx.prepare(
                "INSERT INTO catalog_drops (item_name, internal_path, source_kind, location, rotation, rarity, chance)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for drop in &bundle.catalog_drops {
                stmt.execute(params![
                    drop.item_name,
                    drop.internal_path.as_ref().map(InternalPath::as_str),
                    drop.source_kind,
                    drop.location,
                    drop.rotation,
                    drop.rarity,
                    drop.chance
                ])?;
            }
        }

        {
            let mut w_stmt = tx.prepare(
                "INSERT OR REPLACE INTO catalog_riven_weapons (slug, internal_path, weapon_group, riven_type, disposition, extra_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for w in &bundle.catalog_riven_weapons {
                w_stmt.execute(params![
                    w.slug,
                    w.internal_path.as_ref().map(InternalPath::as_str),
                    w.weapon_group,
                    w.riven_type,
                    w.disposition,
                    serde_json::to_string(&w.extra)?
                ])?;
            }
            let mut a_stmt = tx.prepare(
                "INSERT OR REPLACE INTO catalog_riven_attributes (url_name, effect, positive_only, negative_only, exclusive_to_json, extra_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for a in &bundle.catalog_riven_attributes {
                let excl = a
                    .exclusive_to
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?;
                a_stmt.execute(params![
                    a.url_name,
                    a.effect,
                    i32::from(a.positive_only),
                    i32::from(a.negative_only),
                    excl,
                    serde_json::to_string(&a.extra)?
                ])?;
            }
            let mut g_stmt = tx.prepare(
                "INSERT OR REPLACE INTO catalog_riven_good_rolls (weapon_key, mandatory_json, optional_json, accepted_bad_json, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for g in &bundle.catalog_riven_good_rolls {
                g_stmt.execute(params![
                    g.weapon_key,
                    serde_json::to_string(&g.mandatory)?,
                    serde_json::to_string(&g.optional)?,
                    serde_json::to_string(&g.accepted_bad)?,
                    g.updated_at_ms
                ])?;
            }
        }

        {
            let mut stmt = tx.prepare(
                "INSERT OR REPLACE INTO arbi_schedule (epoch_sec, node_id) VALUES (?1, ?2)",
            )?;
            for entry in &bundle.arbi_schedule {
                stmt.execute(params![entry.epoch_sec, entry.node_id])?;
            }
        }

        {
            let mut item_stmt = tx.prepare(
                "INSERT OR REPLACE INTO wfm_items
                 (item_id, slug, internal_path, tags_json, ducats, trading_tax, tradable, set_root, max_rank, subtypes_json, detail_hydrated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL)",
            )?;
            for item in &bundle.wfm_items {
                item_stmt.execute(params![
                    item.item_id,
                    item.slug.as_str(),
                    item.internal_path.as_ref().map(InternalPath::as_str),
                    serde_json::to_string(&item.tags)?,
                    item.ducats,
                    item.trading_tax,
                    i32::from(item.tradable),
                    i32::from(item.set_root),
                    item.max_rank,
                    serde_json::to_string(&item.subtypes)?
                ])?;
            }
            let mut set_stmt = tx.prepare(
                "INSERT OR REPLACE INTO wfm_item_sets (set_slug, part_slug, quantity_in_set) VALUES (?1, ?2, ?3)",
            )?;
            for part in &bundle.wfm_item_sets {
                set_stmt.execute(params![
                    part.set_slug.as_str(),
                    part.part_slug.as_str(),
                    part.quantity_in_set
                ])?;
            }
        }

        rebuild_fts_in_tx(&tx)?;
        tx.commit()?;
        let _ = conn.pragma_update(None, "synchronous", "NORMAL");
        Ok(())
    }

    /// Rebuild `catalog_search_fts` and `drops_search_fts` from current relational tables.
    pub fn rebuild_fts(&self) -> Result<(), StorageError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        rebuild_fts_in_tx(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Search `catalog_search_fts` (dual-locale English + localized names + slug + tags), capped at `limit`.
    pub fn search_catalog(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<CatalogSearchHit>, StorageError> {
        let fts_query = sanitize_fts_query(query);
        if fts_query.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT c.internal_path, c.name_en, w.slug, c.category, c.vaulted, c.tradable, c.ducats
             FROM catalog_search_fts f
             JOIN catalog_items c ON c.internal_path = f.internal_path
             LEFT JOIN wfm_items w ON w.internal_path = c.internal_path
             WHERE catalog_search_fts MATCH ?1
             ORDER BY
               CASE WHEN lower(c.name_en) = lower(?2) THEN 0
                    WHEN lower(c.name_en) LIKE lower(?2) || '%' THEN 1
                    ELSE 2 END,
               bm25(catalog_search_fts)
             LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![fts_query, query.trim(), limit as i64], |r| {
            let p: String = r.get(0)?;
            let slug: Option<String> = r.get(2)?;
            Ok(CatalogSearchHit {
                internal_path: InternalPath::normalize_lossy(&p),
                name_en: r.get(1)?,
                market_slug: slug.and_then(|s| MarketSlug::new(&s).ok()),
                category: r.get(3)?,
                vaulted: r.get::<_, i32>(4)? != 0,
                tradable: r.get::<_, i32>(5)? != 0,
                ducats: r.get(6)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Search `drops_search_fts` (optionally filtering by `source_kind`), capped at `limit`.
    pub fn search_drops(
        &self,
        query: &str,
        source_kind_filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<DropSearchHit>, StorageError> {
        let fts_query = sanitize_fts_query(query);
        if fts_query.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT d.id, d.item_name, d.internal_path, d.source_kind, d.location, d.rotation, d.rarity, d.chance
             FROM drops_search_fts f
             JOIN catalog_drops d ON d.id = f.drop_id
             WHERE drops_search_fts MATCH ?1
               AND (?2 IS NULL OR d.source_kind = ?2)
             ORDER BY d.chance DESC
             LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![fts_query, source_kind_filter, limit as i64], |r| {
            let p: Option<String> = r.get(2)?;
            Ok(DropSearchHit {
                id: r.get(0)?,
                item_name: r.get(1)?,
                internal_path: p.map(|s| InternalPath::normalize_lossy(&s)),
                source_kind: r.get(3)?,
                location: r.get(4)?,
                rotation: r.get(5)?,
                rarity: r.get(6)?,
                chance: r.get(7)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    // ---- Sync Metadata ----

    pub fn get_sync_meta(&self, source_key: &str) -> Result<Option<SyncMeta>, StorageError> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT source_key, etag, version_hash, last_fetched_at_ms, expires_at_ms
             FROM upstream_sync_meta WHERE source_key = ?1",
            params![source_key],
            |r| {
                Ok(SyncMeta {
                    source_key: r.get(0)?,
                    etag: r.get(1)?,
                    version_hash: r.get(2)?,
                    last_fetched_at_ms: r.get(3)?,
                    expires_at_ms: r.get(4)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn upsert_sync_meta(&self, meta: &SyncMeta) -> Result<(), StorageError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT OR REPLACE INTO upstream_sync_meta (source_key, etag, version_hash, last_fetched_at_ms, expires_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                meta.source_key,
                meta.etag,
                meta.version_hash,
                meta.last_fetched_at_ms,
                meta.expires_at_ms
            ],
        )?;
        Ok(())
    }

    /// Persist a zstd-compressed auxiliary cache blob (e.g. `ExportChallenges`, locale dictionary).
    pub fn save_cached_blob(
        &self,
        cache_key: &str,
        payload: &[u8],
        updated_at_ms: i64,
    ) -> Result<(), StorageError> {
        let compressed = zstd::stream::encode_all(payload, 3)
            .map_err(|e| StorageError::Schema(format!("zstd compress blob failed: {e}")))?;
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT OR REPLACE INTO cached_blobs (cache_key, payload_zstd, updated_at_ms)
             VALUES (?1, ?2, ?3)",
            params![cache_key, compressed, updated_at_ms],
        )?;
        Ok(())
    }

    /// Load a zstd-compressed auxiliary cache blob and its last-updated timestamp.
    pub fn load_cached_blob(
        &self,
        cache_key: &str,
    ) -> Result<Option<(Vec<u8>, i64)>, StorageError> {
        let conn = self.lock_conn()?;
        let row: Option<(Vec<u8>, i64)> = conn
            .query_row(
                "SELECT payload_zstd, updated_at_ms FROM cached_blobs WHERE cache_key = ?1",
                params![cache_key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((blob, updated_at_ms)) = row else {
            return Ok(None);
        };
        let raw = zstd::stream::decode_all(blob.as_slice())
            .map_err(|e| StorageError::Schema(format!("zstd decompress blob failed: {e}")))?;
        Ok(Some((raw, updated_at_ms)))
    }

    // ---- Catalog Readers & Partial Updaters ----

    pub fn load_catalog_items(&self) -> Result<Vec<CatalogItem>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT internal_path, category, name_en, localized_names_json, mastery_req, tradable, vaulted, ducats, max_rank, texture_path, extra_json
             FROM catalog_items ORDER BY name_en COLLATE NOCASE",
        )?;
        let rows = stmt.query_map([], |r| {
            let p: String = r.get(0)?;
            let loc_raw: Option<String> = r.get(3)?;
            let extra_raw: Option<String> = r.get(10)?;
            Ok(CatalogItem {
                internal_path: InternalPath::normalize_lossy(&p),
                category: r.get(1)?,
                name_en: r.get(2)?,
                localized_names: loc_raw
                    .and_then(|s| serde_json::from_str::<BTreeMap<String, String>>(&s).ok())
                    .unwrap_or_default(),
                mastery_req: r.get(4)?,
                tradable: r.get::<_, i32>(5)? != 0,
                vaulted: r.get::<_, i32>(6)? != 0,
                ducats: r.get(7)?,
                max_rank: r.get(8)?,
                texture_path: r.get(9)?,
                extra: extra_raw
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or(serde_json::Value::Null),
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn load_catalog_recipes(&self) -> Result<Vec<CatalogRecipe>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT recipe_path, result_path, result_count, build_time_sec, build_price, extra_json FROM catalog_recipes",
        )?;
        let mut recipes: Vec<CatalogRecipe> = stmt
            .query_map([], |r| {
                let rp: String = r.get(0)?;
                let res: String = r.get(1)?;
                let extra_raw: Option<String> = r.get(5)?;
                Ok(CatalogRecipe {
                    recipe_path: InternalPath::normalize_lossy(&rp),
                    result_path: InternalPath::normalize_lossy(&res),
                    result_count: r.get(2)?,
                    build_time_sec: r.get(3)?,
                    build_price: r.get(4)?,
                    ingredients: Vec::new(),
                    extra: extra_raw
                        .and_then(|s| serde_json::from_str(&s).ok())
                        .unwrap_or(serde_json::Value::Null),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut ing_stmt = conn.prepare(
            "SELECT ingredient_path, count FROM catalog_recipe_ingredients WHERE recipe_path = ?1",
        )?;
        for rec in &mut recipes {
            rec.ingredients = ing_stmt
                .query_map(params![rec.recipe_path.as_str()], |r| {
                    let ip: String = r.get(0)?;
                    Ok(RecipeIngredient {
                        ingredient_path: InternalPath::normalize_lossy(&ip),
                        count: r.get(1)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
        }
        Ok(recipes)
    }

    pub fn load_catalog_relics(&self) -> Result<Vec<CatalogRelic>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT relic_path, tier, code, name_en, market_slug, vaulted FROM catalog_relics ORDER BY tier, code",
        )?;
        let mut relics: Vec<CatalogRelic> = stmt
            .query_map([], |r| {
                let rp: String = r.get(0)?;
                let slug: Option<String> = r.get(4)?;
                Ok(CatalogRelic {
                    relic_path: InternalPath::normalize_lossy(&rp),
                    tier: r.get(1)?,
                    code: r.get(2)?,
                    name_en: r.get(3)?,
                    market_slug: slug.and_then(|s| MarketSlug::new(&s).ok()),
                    vaulted: r.get::<_, i32>(5)? != 0,
                    rewards: Vec::new(),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut rew_stmt = conn.prepare(
            "SELECT reward_name, reward_internal_path, reward_market_slug, rarity, chance_intact, ducats
             FROM catalog_relic_rewards WHERE relic_path = ?1",
        )?;
        for relic in &mut relics {
            relic.rewards = rew_stmt
                .query_map(params![relic.relic_path.as_str()], |r| {
                    let ip: Option<String> = r.get(1)?;
                    let slug: Option<String> = r.get(2)?;
                    Ok(RelicReward {
                        reward_name: r.get(0)?,
                        reward_internal_path: ip.map(|s| InternalPath::normalize_lossy(&s)),
                        reward_market_slug: slug.and_then(|s| MarketSlug::new(&s).ok()),
                        rarity: r.get(3)?,
                        chance_intact: r.get(4)?,
                        ducats: r.get(5)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
        }
        Ok(relics)
    }

    pub fn replace_arbi_schedule(&self, entries: &[ArbiScheduleEntry]) -> Result<(), StorageError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM arbi_schedule", [])?;
        {
            let mut stmt =
                tx.prepare("INSERT INTO arbi_schedule (epoch_sec, node_id) VALUES (?1, ?2)")?;
            for e in entries {
                stmt.execute(params![e.epoch_sec, e.node_id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn load_arbi_schedule_range(
        &self,
        from_epoch_sec: i64,
        to_epoch_sec: i64,
    ) -> Result<Vec<ArbiScheduleEntry>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT epoch_sec, node_id FROM arbi_schedule WHERE epoch_sec >= ?1 AND epoch_sec <= ?2 ORDER BY epoch_sec ASC",
        )?;
        let rows = stmt.query_map(params![from_epoch_sec, to_epoch_sec], |r| {
            Ok(ArbiScheduleEntry {
                epoch_sec: r.get(0)?,
                node_id: r.get(1)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn replace_wfm_items(&self, items: &[WfmCatalogItem]) -> Result<(), StorageError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM wfm_items", [])?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO wfm_items (item_id, slug, internal_path, tags_json, ducats, trading_tax, tradable, set_root, max_rank, subtypes_json, detail_hydrated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL)",
            )?;
            for item in items {
                stmt.execute(params![
                    item.item_id,
                    item.slug.as_str(),
                    item.internal_path.as_ref().map(InternalPath::as_str),
                    serde_json::to_string(&item.tags)?,
                    item.ducats,
                    item.trading_tax,
                    i32::from(item.tradable),
                    i32::from(item.set_root),
                    item.max_rank,
                    serde_json::to_string(&item.subtypes)?
                ])?;
            }
        }
        rebuild_fts_in_tx(&tx)?;
        tx.commit()?;
        Ok(())
    }

    pub fn replace_drops(&self, drops: &[DropSource]) -> Result<(), StorageError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM catalog_drops", [])?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO catalog_drops (item_name, internal_path, source_kind, location, rotation, rarity, chance)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for d in drops {
                stmt.execute(params![
                    d.item_name,
                    d.internal_path.as_ref().map(InternalPath::as_str),
                    d.source_kind,
                    d.location,
                    d.rotation,
                    d.rarity,
                    d.chance
                ])?;
            }
        }
        rebuild_fts_in_tx(&tx)?;
        tx.commit()?;
        Ok(())
    }

    // ---- Price Snapshots, Active WFM Orders & Icon LRU ----

    pub fn upsert_price_snapshot(&self, snap: &PriceSnapshot) -> Result<(), StorageError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT OR REPLACE INTO wfm_price_snapshots
             (market_slug, mod_rank, subtype, top_sell_json, top_buy_json, live_min_sell, live_max_buy, wa_price_48h, median_48h, volume_48h, hydrated_at_ms, priority_tier)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                snap.variant.market_slug.as_str(),
                snap.variant.mod_rank,
                snap.variant.subtype,
                serde_json::to_string(&snap.top_sell)?,
                serde_json::to_string(&snap.top_buy)?,
                snap.live_min_sell,
                snap.live_max_buy,
                snap.wa_price_48h,
                snap.median_48h,
                snap.volume_48h,
                snap.hydrated_at_ms,
                snap.priority_tier
            ],
        )?;
        Ok(())
    }

    pub fn get_price_snapshot(
        &self,
        variant: &MarketVariant,
    ) -> Result<Option<PriceSnapshot>, StorageError> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT top_sell_json, top_buy_json, live_min_sell, live_max_buy, wa_price_48h, median_48h, volume_48h, hydrated_at_ms, priority_tier
             FROM wfm_price_snapshots WHERE market_slug = ?1 AND mod_rank = ?2 AND subtype = ?3",
            params![variant.market_slug.as_str(), variant.mod_rank, variant.subtype],
            |r| {
                let sell_raw: Option<String> = r.get(0)?;
                let buy_raw: Option<String> = r.get(1)?;
                Ok(PriceSnapshot {
                    variant: variant.clone(),
                    top_sell: sell_raw
                        .and_then(|s| serde_json::from_str::<Vec<WfmOrderSummary>>(&s).ok())
                        .unwrap_or_default(),
                    top_buy: buy_raw
                        .and_then(|s| serde_json::from_str::<Vec<WfmOrderSummary>>(&s).ok())
                        .unwrap_or_default(),
                    live_min_sell: r.get(2)?,
                    live_max_buy: r.get(3)?,
                    wa_price_48h: r.get(4)?,
                    median_48h: r.get(5)?,
                    volume_48h: r.get(6)?,
                    hydrated_at_ms: r.get(7)?,
                    priority_tier: r.get(8)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    /// Load all cached `wfm_price_snapshots` rows for instant startup valuation in UI slices.
    pub fn load_all_price_snapshots(&self) -> Result<Vec<PriceSnapshot>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(
            "SELECT market_slug, mod_rank, subtype, top_sell_json, top_buy_json, live_min_sell, live_max_buy, wa_price_48h, median_48h, volume_48h, hydrated_at_ms, priority_tier
             FROM wfm_price_snapshots",
        )?;
        let rows = stmt.query_map([], |r| {
            let slug_raw: String = r.get(0)?;
            let mod_rank: i32 = r.get(1)?;
            let subtype: String = r.get(2)?;
            let sell_raw: Option<String> = r.get(3)?;
            let buy_raw: Option<String> = r.get(4)?;
            let Ok(market_slug) = MarketSlug::new(&slug_raw) else {
                return Ok(None);
            };
            Ok(Some(PriceSnapshot {
                variant: MarketVariant {
                    market_slug,
                    mod_rank,
                    subtype,
                },
                top_sell: sell_raw
                    .and_then(|s| serde_json::from_str::<Vec<WfmOrderSummary>>(&s).ok())
                    .unwrap_or_default(),
                top_buy: buy_raw
                    .and_then(|s| serde_json::from_str::<Vec<WfmOrderSummary>>(&s).ok())
                    .unwrap_or_default(),
                live_min_sell: r.get(5)?,
                live_max_buy: r.get(6)?,
                wa_price_48h: r.get(7)?,
                median_48h: r.get(8)?,
                volume_48h: r.get(9)?,
                hydrated_at_ms: r.get(10)?,
                priority_tier: r.get(11)?,
            }))
        })?;
        let mut out = Vec::new();
        for row in rows {
            if let Some(snap) = row? {
                out.push(snap);
            }
        }
        Ok(out)
    }

    pub fn replace_my_orders(&self, orders: &[MyMarketOrder]) -> Result<(), StorageError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM wfm_my_orders", [])?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO wfm_my_orders
                 (order_id, item_id, market_slug, order_type, platinum, quantity, per_trade, mod_rank, subtype, amber_stars, cyan_stars, visible, synced_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            )?;
            for o in orders {
                stmt.execute(params![
                    o.order_id,
                    o.item_id,
                    o.variant.market_slug.as_str(),
                    o.order_type,
                    o.platinum,
                    o.quantity,
                    o.per_trade,
                    o.variant.mod_rank,
                    o.variant.subtype,
                    o.amber_stars,
                    o.cyan_stars,
                    i32::from(o.visible),
                    o.synced_at_ms
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn replace_my_riven_contracts(
        &self,
        contracts: &[MyRivenContract],
    ) -> Result<(), StorageError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM wfm_my_riven_contracts", [])?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO wfm_my_riven_contracts
                 (contract_id, weapon_slug, riven_name, buyout_price, starting_price, top_bid, is_direct_sell, visible, closed, payload_json, synced_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            )?;
            for c in contracts {
                stmt.execute(params![
                    c.contract_id,
                    c.weapon_slug,
                    c.riven_name,
                    c.buyout_price,
                    c.starting_price,
                    c.top_bid,
                    i32::from(c.is_direct_sell),
                    i32::from(c.visible),
                    i32::from(c.closed),
                    serde_json::to_string(&c.payload)?,
                    c.synced_at_ms
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Record an icon cache entry and evict oldest entries past `max_bytes` (default 256 MiB),
    /// returning `(sha256, ext)` pairs to unlink from `<data_dir>/cache/icons/`.
    pub fn record_icon_and_evict(
        &self,
        source_key: &str,
        sha256: &str,
        ext: &str,
        byte_size: i64,
        now_ms: i64,
        max_bytes: i64,
    ) -> Result<Vec<(String, String)>, StorageError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO icon_cache_index (source_key, sha256, ext, byte_size, last_accessed_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![source_key, sha256, ext, byte_size, now_ms],
        )?;
        let mut total: i64 = tx.query_row(
            "SELECT COALESCE(SUM(byte_size), 0) FROM icon_cache_index",
            [],
            |r| r.get(0),
        )?;
        let mut evicted = Vec::new();
        if total > max_bytes {
            let candidates: Vec<(String, String, String, i64)> = {
                let mut stmt = tx.prepare(
                    "SELECT source_key, sha256, ext, byte_size FROM icon_cache_index ORDER BY last_accessed_at_ms ASC",
                )?;
                stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                    .collect::<Result<Vec<_>, _>>()?
            };
            for (k, h, e, sz) in candidates {
                if total <= max_bytes {
                    break;
                }
                if k == source_key {
                    continue;
                }
                tx.execute(
                    "DELETE FROM icon_cache_index WHERE source_key = ?1",
                    params![k],
                )?;
                total -= sz;
                evicted.push((h, e));
            }
        }
        tx.commit()?;
        Ok(evicted)
    }

    pub fn lookup_icon(
        &self,
        source_key: &str,
        now_ms: i64,
    ) -> Result<Option<(String, String)>, StorageError> {
        let conn = self.lock_conn()?;
        let entry: Option<(String, String)> = conn
            .query_row(
                "SELECT sha256, ext FROM icon_cache_index WHERE source_key = ?1",
                params![source_key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if entry.is_some() {
            let _ = conn.execute(
                "UPDATE icon_cache_index SET last_accessed_at_ms = ?1 WHERE source_key = ?2",
                params![now_ms, source_key],
            );
        }
        Ok(entry)
    }

    /// Load all indexed icon `(source_key, sha256, ext)` rows in a single read for startup
    /// hydration so previously cached item icons render immediately on frame 1.
    pub fn load_all_cached_icons(&self) -> Result<Vec<(String, String, String)>, StorageError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare("SELECT source_key, sha256, ext FROM icon_cache_index")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Look up multiple icon cache entries and refresh their LRU timestamps inside a single
    /// transaction instead of issuing one auto-commit `UPDATE` per icon.
    pub fn lookup_icons_batch(
        &self,
        source_keys: &[String],
        now_ms: i64,
    ) -> Result<Vec<(String, String, String)>, StorageError> {
        if source_keys.is_empty() {
            return Ok(Vec::new());
        }
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction()?;
        let mut found = Vec::new();
        {
            let mut select_stmt =
                tx.prepare("SELECT sha256, ext FROM icon_cache_index WHERE source_key = ?1")?;
            let mut touch_stmt = tx.prepare(
                "UPDATE icon_cache_index SET last_accessed_at_ms = ?1 WHERE source_key = ?2",
            )?;
            for key in source_keys {
                if let Some((sha, ext)) = select_stmt
                    .query_row(params![key], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })
                    .optional()?
                {
                    let _ = touch_stmt.execute(params![now_ms, key]);
                    found.push((key.clone(), sha, ext));
                }
            }
        }
        tx.commit()?;
        Ok(found)
    }
}

fn apply_cache_pragmas(conn: &Connection, is_file: bool) -> Result<(), StorageError> {
    if is_file {
        conn.pragma_update(None, "journal_mode", "WAL")?;
    }
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "busy_timeout", 5_000)?;
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    Ok(())
}

fn init_cache_schema(conn: &Connection) -> Result<(), StorageError> {
    conn.execute_batch(CACHE_SCHEMA_SQL)?;
    conn.pragma_update(None, "user_version", CACHE_SCHEMA_VERSION)?;
    Ok(())
}

fn remove_sqlite_files(path: &Path) {
    let _ = fs::remove_file(path);
    let mut wal = path.as_os_str().to_os_string();
    wal.push("-wal");
    let _ = fs::remove_file(PathBuf::from(wal));
    let mut shm = path.as_os_str().to_os_string();
    shm.push("-shm");
    let _ = fs::remove_file(PathBuf::from(shm));
}

fn rebuild_fts_in_tx(tx: &rusqlite::Transaction<'_>) -> Result<(), StorageError> {
    tx.execute("DELETE FROM catalog_search_fts", [])?;
    tx.execute(
        "INSERT INTO catalog_search_fts (internal_path, name_en, localized_names, market_slug, category, tags)
         SELECT c.internal_path, c.name_en, COALESCE(c.localized_names_json, ''), COALESCE(w.slug, ''), c.category, COALESCE(w.tags_json, '')
         FROM catalog_items c
         LEFT JOIN wfm_items w ON w.internal_path = c.internal_path",
        [],
    )?;
    tx.execute("DELETE FROM drops_search_fts", [])?;
    tx.execute(
        "INSERT INTO drops_search_fts (drop_id, item_name, location, source_kind)
         SELECT id, item_name, location, source_kind FROM catalog_drops",
        [],
    )?;
    Ok(())
}

fn sanitize_fts_query(raw: &str) -> String {
    let tokens: Vec<String> = raw
        .split_whitespace()
        .map(|tok| {
            tok.chars()
                .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
                .collect::<String>()
        })
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{t}\"*"))
        .collect();
    tokens.join(" ")
}
