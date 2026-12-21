//! Unified `50 MiB` inventory decoder (`inventory.json` & AES-128-CBC AlecaFrame `lastData.dat`),
//! recursive depth-6 envelope unwrapper, lossless 64-bit JSON pretty-printer, and post-EOM diffing.

use std::collections::{BTreeMap, BTreeSet};

use aes::Aes128;
use cbc::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};
use serde_json::Value;

use crate::{
    CurrencyBalances, DomainError, InternalPath, InventoryHolding, MasteryXpRecord, MissionRun,
    MissionRunItem, NormalizedInventory, OwnedRiven, PendingRecipe, SyndicateStanding,
    decode_mongo_oid_ms,
};

pub const MAX_INVENTORY_BYTES: usize = 50 * 1024 * 1024;
const MAX_ENVELOPE_DEPTH: usize = 6;

const ALECA_KEY: &[u8; 16] = b"LEO-ALEC\tEO-ALEC";
const ALECA_IV: &[u8; 16] = b"12FGB36-LE3-q=9\0";

type Aes128CbcDec = cbc::Decryptor<Aes128>;

/// Decrypt an AlecaFrame `lastData.dat` payload (AES-128-CBC + PKCS#7) into valid UTF-8 JSON bytes.
pub fn decrypt_alecaframe_dat(ciphertext: &[u8]) -> Result<Vec<u8>, DomainError> {
    if ciphertext.is_empty() || ciphertext.len() > MAX_INVENTORY_BYTES {
        return Err(DomainError::Parse(
            "AlecaFrame payload is empty or exceeds 50 MiB cap".into(),
        ));
    }
    if !ciphertext.len().is_multiple_of(16) {
        return Err(DomainError::Parse(
            "AlecaFrame ciphertext is not 16-byte AES block aligned".into(),
        ));
    }
    let mut buf = ciphertext.to_vec();
    let plain = Aes128CbcDec::new(ALECA_KEY.into(), ALECA_IV.into())
        .decrypt_padded_mut::<Pkcs7>(&mut buf)
        .map_err(|_| {
            DomainError::Parse("AlecaFrame AES-128-CBC PKCS#7 decryption failed".into())
        })?;
    // Reject non-UTF-8 payloads explicitly per spec.
    let s = std::str::from_utf8(plain).map_err(|_| {
        DomainError::Parse("decrypted AlecaFrame payload is not valid UTF-8".into())
    })?;
    Ok(s.as_bytes().to_vec())
}

/// Unwrap nested inventory envelopes (`InventoryJson|inventoryJson|inventory_json|payload|data`,
/// max depth 6, supporting both objects and double-encoded JSON strings) and validate DE shape.
pub fn decode_inventory_payload(
    raw_bytes: &[u8],
    is_alecaframe: bool,
) -> Result<(Vec<u8>, NormalizedInventory), DomainError> {
    if raw_bytes.len() > MAX_INVENTORY_BYTES {
        return Err(DomainError::Parse(
            "inventory payload exceeds 50 MiB limit".into(),
        ));
    }
    let utf8_bytes = if is_alecaframe {
        decrypt_alecaframe_dat(raw_bytes)?
    } else {
        std::str::from_utf8(raw_bytes)
            .map_err(|_| DomainError::Parse("inventory JSON is not valid UTF-8".into()))?;
        raw_bytes.to_vec()
    };

    let root: Value = serde_json::from_slice(&utf8_bytes)
        .map_err(|e| DomainError::Parse(format!("invalid inventory JSON: {e}")))?;
    let unwrapped = unwrap_envelope(root, 0)?;
    validate_inventory_shape(&unwrapped)?;
    let normalized = normalize_inventory_value(&unwrapped);
    Ok((utf8_bytes, normalized))
}

fn unwrap_envelope(mut val: Value, depth: usize) -> Result<Value, DomainError> {
    const KEYS: &[&str] = &[
        "InventoryJson",
        "inventoryJson",
        "inventory_json",
        "payload",
        "data",
    ];
    if depth >= MAX_ENVELOPE_DEPTH {
        return Ok(val);
    }
    if let Value::String(ref s) = val
        && let Ok(parsed) = serde_json::from_str::<Value>(s)
    {
        return unwrap_envelope(parsed, depth + 1);
    }
    if let Some(obj) = val.as_object_mut() {
        for key in KEYS {
            if let Some(inner) = obj.remove(*key) {
                return unwrap_envelope(inner, depth + 1);
            }
        }
    }
    Ok(val)
}

fn validate_inventory_shape(val: &Value) -> Result<(), DomainError> {
    const REQUIRED_ANY: &[&str] = &[
        "Suits",
        "RawUpgrades",
        "Upgrades",
        "Arcanes",
        "LevelKeys",
        "MiscItems",
    ];
    let Some(obj) = val.as_object() else {
        return Err(DomainError::Parse(
            "unwrapped inventory payload must be a JSON object".into(),
        ));
    };
    let has_array = REQUIRED_ANY
        .iter()
        .any(|k| obj.get(*k).is_some_and(Value::is_array));
    if !has_array {
        return Err(DomainError::Parse(
            "inventory JSON missing expected Warframe arrays (Suits/RawUpgrades/Upgrades/Arcanes/LevelKeys/MiscItems)".into(),
        ));
    }
    Ok(())
}

fn normalize_inventory_value(val: &Value) -> NormalizedInventory {
    let account_id = val
        .get("AccountId")
        .or_else(|| val.get("accountId"))
        .and_then(|v| v.as_str().or_else(|| v.get("$oid").and_then(Value::as_str)))
        .map(ToOwned::to_owned);

    let last_inventory_sync_oid = val
        .pointer("/LastInventorySync/$oid")
        .or_else(|| val.get("LastInventorySync"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let sync_at_ms = last_inventory_sync_oid
        .as_deref()
        .and_then(decode_mongo_oid_ms)
        .unwrap_or(0);

    let mut holdings = Vec::new();
    let mut rivens = Vec::new();

    // Stackable arrays.
    for (field, cat) in [
        ("MiscItems", "Resource"),
        ("Recipes", "Blueprint"),
        ("RawUpgrades", "Mod"),
        ("VoidProjections", "Relic"),
        ("LevelKeys", "Misc"),
    ] {
        if let Some(arr) = val.get(field).and_then(Value::as_array) {
            for item in arr {
                let Some(raw_type) = item.get("ItemType").and_then(Value::as_str) else {
                    continue;
                };
                let path = InternalPath::normalize_lossy(raw_type);
                let qty = item.get("ItemCount").and_then(Value::as_i64).unwrap_or(1);
                let subtype = if cat == "Relic" {
                    "intact".to_owned()
                } else {
                    String::new()
                };
                holdings.push(InventoryHolding {
                    internal_path: path,
                    item_oid: String::new(),
                    category: cat.to_owned(),
                    mod_rank: -1,
                    subtype,
                    quantity: qty,
                    xp: None,
                    forma_count: None,
                    polarized: None,
                    equipped: false,
                    extra: Value::Null,
                });
            }
        }
    }

    // Unique instance arrays (Equipment, Mods/Rivens, Arcanes).
    for (field, cat) in [
        ("Suits", "Warframe"),
        ("LongGuns", "Primary"),
        ("Pistols", "Secondary"),
        ("Melee", "Melee"),
        ("SpaceSuits", "Archwing"),
        ("SpaceGuns", "Archgun"),
        ("SpaceMelee", "Archmelee"),
        ("Sentinels", "Companion"),
        ("SentinelWeapons", "Companion"),
        ("KubrowPets", "Companion"),
        ("MoaPets", "Companion"),
        ("MechSuits", "Necramech"),
        ("Hoverboards", "KDrive"),
        ("OperatorAmps", "Amp"),
        ("CrewShipHarnesses", "Plexus"),
        ("Upgrades", "Mod"),
        ("Arcanes", "Arcane"),
    ] {
        if let Some(arr) = val.get(field).and_then(Value::as_array) {
            for item in arr {
                let Some(raw_type) = item.get("ItemType").and_then(Value::as_str) else {
                    continue;
                };
                let path = InternalPath::normalize_lossy(raw_type);
                let oid = item
                    .pointer("/ItemId/$oid")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let xp = item.get("XP").and_then(Value::as_i64);
                let forma_count = item
                    .get("Polarized")
                    .and_then(Value::as_i64)
                    .map(|v| v as i32);

                // Extract Rivens separately ONLY when the upgrade is an actual Riven Mod
                // (Warframe puts all leveled regular mods in `Upgrades` with `{"lvl":N}`!).
                if field == "Upgrades"
                    && let Some(fp) = item.get("UpgradeFingerprint").and_then(Value::as_str)
                {
                    let fp_val = serde_json::from_str::<Value>(fp).ok();
                    let is_riven = path.as_str().contains("/Randomized/")
                        || path.as_str().contains("Riven")
                        || fp_val.as_ref().is_some_and(|v| {
                            v.get("compat").is_some()
                                || v.get("buffs").is_some()
                                || v.get("challenge").is_some()
                        });
                    if is_riven {
                        let seed_u64_text = fp_val
                            .as_ref()
                            .and_then(|v| v.get("seed").cloned())
                            .map(|s| s.to_string().trim_matches('"').to_owned());
                        let compat = fp_val
                            .as_ref()
                            .and_then(|v| v.get("compat").and_then(Value::as_str))
                            .map(InternalPath::normalize_lossy);
                        let rerolls = fp_val
                            .as_ref()
                            .and_then(|v| v.get("rerolls").and_then(Value::as_i64))
                            .unwrap_or(0) as i32;
                        let mod_rank = fp_val
                            .as_ref()
                            .and_then(|v| v.get("lvl").and_then(Value::as_i64))
                            .unwrap_or(0) as i32;
                        let is_veiled = fp_val
                            .as_ref()
                            .is_some_and(|v| v.get("challenge").is_some());
                        rivens.push(OwnedRiven {
                            item_oid: oid.clone(),
                            internal_path: path.clone(),
                            compat_path: compat,
                            weapon_slug: None,
                            polarity: fp_val
                                .as_ref()
                                .and_then(|v| v.get("pol").and_then(Value::as_str))
                                .map(ToOwned::to_owned),
                            mastery_req: fp_val
                                .as_ref()
                                .and_then(|v| v.get("lvlReq").and_then(Value::as_i64))
                                .map(|v| v as i32),
                            rerolls,
                            mod_rank,
                            is_veiled,
                            challenge_json: fp_val
                                .as_ref()
                                .and_then(|v| v.get("challenge"))
                                .map(Value::to_string),
                            fingerprint_raw: Some(fp.to_owned()),
                            buffs_json: fp_val
                                .as_ref()
                                .and_then(|v| v.get("buffs"))
                                .map(Value::to_string),
                            curse_json: fp_val
                                .as_ref()
                                .and_then(|v| v.get("curses"))
                                .map(Value::to_string),
                            seed_u64_text,
                            extra: Value::Null,
                        });
                    }
                }

                let mod_rank = item
                    .get("UpgradeFingerprint")
                    .and_then(Value::as_str)
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .and_then(|v| v.get("lvl").and_then(Value::as_i64))
                    .map_or(-1, |v| v as i32);

                holdings.push(InventoryHolding {
                    internal_path: path,
                    item_oid: oid,
                    category: cat.to_owned(),
                    mod_rank,
                    subtype: String::new(),
                    quantity: 1,
                    xp,
                    forma_count,
                    polarized: forma_count,
                    equipped: false,
                    extra: Value::Null,
                });
            }
        }
    }

    // Pending Foundry recipes.
    let pending_recipes = val
        .get("PendingRecipes")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|p| {
                    let raw_type = p.get("ItemType").and_then(Value::as_str)?;
                    let oid = p
                        .pointer("/ItemId/$oid")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    let completion_at_ms = p
                        .pointer("/CompletionDate/$date/$numberLong")
                        .and_then(|v| {
                            v.as_str()
                                .and_then(|s| s.parse::<i64>().ok())
                                .or_else(|| v.as_i64())
                        })
                        .unwrap_or(0);
                    Some(PendingRecipe {
                        item_oid: oid,
                        internal_path: InternalPath::normalize_lossy(raw_type),
                        completion_at_ms,
                    })
                })
                .collect()
        });

    // Syndicates.
    let syndicates = val
        .get("Affiliations")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|s| {
                    let tag = s.get("Tag").and_then(Value::as_str)?.to_owned();
                    Some(SyndicateStanding {
                        syndicate_tag: tag,
                        standing: s.get("Standing").and_then(Value::as_i64).unwrap_or(0),
                        title_rank: s.get("Title").and_then(Value::as_i64).unwrap_or(0) as i32,
                        daily_cap_remaining: None,
                    })
                })
                .collect()
        });

    let mastery_extras = crate::extract_inventory_mastery_extras(val);

    // Mastery XP (Warframes/Companions/Archwings/Mechs require 900k affinity for Rank 30; weapons 450k).
    let mastery_xp = val
        .get("XPInfo")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|x| {
                    let raw = x.get("ItemType").and_then(Value::as_str)?;
                    let xp = x.get("XP").and_then(Value::as_i64).unwrap_or(0);
                    let path = InternalPath::normalize_lossy(raw);
                    let req = if is_6k_mastery_path(path.as_str()) {
                        900_000
                    } else {
                        450_000
                    };
                    let helminth_subsumed = mastery_extras
                        .helminth_subsumed_paths
                        .contains(path.as_str());
                    let gilded = mastery_extras.gilded_paths.contains(path.as_str());
                    Some(MasteryXpRecord {
                        internal_path: path,
                        xp,
                        mastered: xp >= req,
                        helminth_subsumed,
                        gilded,
                    })
                })
                .collect()
        });

    let currencies = CurrencyBalances {
        platinum: val
            .get("PremiumCredits")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        regular_credits: val
            .get("RegularCredits")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        endo: val.get("FusionPoints").and_then(Value::as_i64).unwrap_or(0),
        ducats: find_misc_count(&holdings, "PrimeBucks"),
        aya: find_misc_count(&holdings, "RegalAya") + find_misc_count(&holdings, "Aya"),
        vitus_essence: find_misc_count(&holdings, "EliteAlert"),
        updated_at_ms: sync_at_ms,
    };

    NormalizedInventory {
        account_id,
        display_name: None,
        last_inventory_sync_oid,
        sync_at_ms,
        holdings,
        rivens,
        pending_recipes,
        syndicates,
        mastery_xp,
        currencies,
        mastery_extras,
    }
}

fn is_6k_mastery_path(path: &str) -> bool {
    path.contains("/Powersuits/")
        || path.contains("/Sentinels/SentinelPowersuits/")
        || path.contains("/KubrowPet/")
        || path.contains("/CatbrowPet/")
        || path.contains("/MoaPet/")
        || path.contains("/ZanukaPet/")
        || path.contains("/InfestedPredator/")
        || path.contains("/Hoverboard/")
        || path.contains("/EntratiMech/")
}

fn find_misc_count(holdings: &[InventoryHolding], needle: &str) -> i64 {
    holdings
        .iter()
        .filter(|h| h.internal_path.as_str().contains(needle))
        .map(|h| h.quantity)
        .sum()
}

/// Token-level lossless JSON pretty-printer preserving exact 64-bit integer literals (`u64` seeds/fp)
/// with zero floating-point round-tripping (`07-import-export-and-privacy.md §1`).
pub fn pretty_print_json_lossless(raw_json: &str) -> String {
    let mut out = String::with_capacity(raw_json.len() + raw_json.len() / 4);
    let mut indent: usize = 0;
    let mut in_string = false;
    let mut escape = false;

    for ch in raw_json.chars() {
        if in_string {
            out.push(ch);
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                out.push(ch);
            }
            '{' | '[' => {
                out.push(ch);
                indent += 1;
                out.push('\n');
                for _ in 0..indent {
                    out.push_str("  ");
                }
            }
            '}' | ']' => {
                indent = indent.saturating_sub(1);
                out.push('\n');
                for _ in 0..indent {
                    out.push_str("  ");
                }
                out.push(ch);
            }
            ',' => {
                out.push(ch);
                out.push('\n');
                for _ in 0..indent {
                    out.push_str("  ");
                }
            }
            ':' => {
                out.push_str(": ");
            }
            c if c.is_whitespace() => {}
            other => out.push(other),
        }
    }
    out.push('\n');
    out
}

/// Post-EOM positive snapshot diffing (`02-domain-and-storage.md §5`, `04-inventory-and-telemetry.md §1`).
///
/// Accepts `next` only when `next.sync_at_ms > baseline.sync_at_ms && next.sync_at_ms >= mission_ended_at_ms - 30_000`.
pub fn diff_inventory_snapshots(
    run_id: String,
    baseline: &NormalizedInventory,
    next: &NormalizedInventory,
    mission_ended_at_ms: i64,
    mission_type: Option<String>,
    location: Option<String>,
    is_approximate: bool,
) -> Option<MissionRun> {
    if !is_approximate
        && (next.sync_at_ms <= baseline.sync_at_ms
            || next.sync_at_ms < mission_ended_at_ms - 30_000)
    {
        return None;
    }

    // Stackable deltas by normalized InternalPath.
    let mut base_stacks: BTreeMap<&str, i64> = BTreeMap::new();
    let mut base_oids: BTreeSet<&str> = BTreeSet::new();
    for h in &baseline.holdings {
        if h.item_oid.is_empty() {
            *base_stacks.entry(h.internal_path.as_str()).or_insert(0) += h.quantity;
        } else {
            base_oids.insert(h.item_oid.as_str());
        }
    }

    let mut next_stacks: BTreeMap<&str, i64> = BTreeMap::new();
    let mut new_unique_counts: BTreeMap<&str, i64> = BTreeMap::new();
    for h in &next.holdings {
        if h.item_oid.is_empty() {
            *next_stacks.entry(h.internal_path.as_str()).or_insert(0) += h.quantity;
        } else if !base_oids.contains(h.item_oid.as_str()) {
            *new_unique_counts
                .entry(h.internal_path.as_str())
                .or_insert(0) += 1;
        }
    }

    let mut gained_map: BTreeMap<String, i64> = BTreeMap::new();
    for (path, next_qty) in next_stacks {
        let prev_qty = base_stacks.get(path).copied().unwrap_or(0);
        let delta = next_qty - prev_qty;
        if delta > 0 {
            *gained_map.entry(path.to_owned()).or_insert(0) += delta;
        }
    }
    for (path, cnt) in new_unique_counts {
        if cnt > 0 {
            *gained_map.entry(path.to_owned()).or_insert(0) += cnt;
        }
    }

    let items: Vec<MissionRunItem> = gained_map
        .into_iter()
        .map(|(path_s, quantity)| {
            let item_name = path_s.rsplit('/').next().unwrap_or(&path_s).to_owned();
            MissionRunItem {
                internal_path: InternalPath::normalize_lossy(&path_s),
                item_name,
                quantity,
                est_plat_unit: None,
                est_ducats_unit: None,
            }
        })
        .collect();

    let credits_gained =
        (next.currencies.regular_credits - baseline.currencies.regular_credits).max(0);
    let endo_gained = (next.currencies.endo - baseline.currencies.endo).max(0);

    Some(MissionRun {
        id: run_id,
        ended_at_ms: mission_ended_at_ms,
        mission_type,
        location,
        end_reason: Some("completed".to_owned()),
        credits_gained,
        endo_gained,
        est_plat: None,
        est_ducats: None,
        sync_oid: next.last_inventory_sync_oid.clone(),
        is_approximate,
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cbc::cipher::BlockEncryptMut;

    #[test]
    fn alecaframe_aes128_cbc_decrypt_and_depth6_envelope_unwrap_work() {
        let inner = r#"{"Suits":[{"ItemType":"/Lotus/StoreItems/Powersuits/Ash/AshPrime","ItemId":{"$oid":"507f1f77bcf86cd799439011"}}],"RegularCredits":125000,"FusionPoints":4200,"LastInventorySync":{"$oid":"675c11223344556677889900"}}"#;
        let wrapped = serde_json::json!({ "data": { "InventoryJson": inner } }).to_string();

        // Encrypt using AlecaFrame key + IV.
        let mut buf = vec![0u8; wrapped.len() + 16];
        buf[..wrapped.len()].copy_from_slice(wrapped.as_bytes());
        let ct = cbc::Encryptor::<Aes128>::new(ALECA_KEY.into(), ALECA_IV.into())
            .encrypt_padded_mut::<Pkcs7>(&mut buf, wrapped.len())
            .expect("encrypt");

        let (_raw, inv) = decode_inventory_payload(ct, true).expect("decode alecaframe");
        assert_eq!(inv.currencies.regular_credits, 125_000);
        assert_eq!(inv.currencies.endo, 4_200);
        assert_eq!(inv.holdings.len(), 1);
        assert_eq!(
            inv.holdings[0].internal_path.as_str(),
            "/Lotus/Powersuits/Ash/AshPrime"
        );
    }

    #[test]
    fn lossless_pretty_printer_preserves_64bit_u64_literals() {
        let raw = r#"{"fp":18446744073709551615,"seed":9007199254740993}"#;
        let pretty = pretty_print_json_lossless(raw);
        assert!(pretty.contains("18446744073709551615"));
        assert!(pretty.contains("9007199254740993"));
    }

    #[test]
    fn post_eom_diff_enforces_freshness_and_positive_gains_only() {
        let base_json = br#"{"MiscItems":[{"ItemType":"/Lotus/Types/Items/MiscItems/OrokinCell","ItemCount":5}],"RegularCredits":10000,"FusionPoints":500,"LastInventorySync":{"$oid":"675c10000000000000000001"}}"#;
        let next_json = br#"{"MiscItems":[{"ItemType":"/Lotus/Types/Items/MiscItems/OrokinCell","ItemCount":8}],"RegularCredits":15000,"FusionPoints":900,"LastInventorySync":{"$oid":"675c10200000000000000001"}}"#;

        let (_, base) = decode_inventory_payload(base_json, false).expect("base");
        let (_, next) = decode_inventory_payload(next_json, false).expect("next");

        // Stale mission_ended_at_ms far after next.sync_at_ms is rejected.
        assert!(
            diff_inventory_snapshots(
                "r1".into(),
                &base,
                &next,
                next.sync_at_ms + 60_000,
                None,
                None,
                false
            )
            .is_none()
        );

        let run = diff_inventory_snapshots(
            "r1".into(),
            &base,
            &next,
            next.sync_at_ms,
            Some("Capture".into()),
            Some("Void/Ukko".into()),
            false,
        )
        .expect("fresh diff");
        assert_eq!(run.credits_gained, 5_000);
        assert_eq!(run.endo_gained, 400);
        assert_eq!(run.items.len(), 1);
        assert_eq!(run.items[0].quantity, 3);
    }

    #[test]
    fn leveled_regular_mods_are_not_classified_as_rivens() {
        let raw = br#"{
            "Upgrades": [
                {"ItemType":"/Lotus/Upgrades/Mods/Warframe/AvatarShieldMaxMod","ItemId":{"$oid":"507f1f77bcf86cd799439011"},"UpgradeFingerprint":"{\"lvl\":10}"},
                {"ItemType":"/Lotus/Upgrades/Mods/Randomized/LotusRifleRandomModRare","ItemId":{"$oid":"507f1f77bcf86cd799439012"},"UpgradeFingerprint":"{\"compat\":\"/Lotus/Weapons/Tenno/Rifle/LotusRifle\",\"lim\":123,\"lvl\":8,\"lvlReq\":12,\"rerolls\":4,\"pol\":\"AP_ATTACK\",\"buffs\":[{\"Tag\":\"WeaponCritChanceMod\",\"Value\":0.8}]}"}
            ]
        }"#;
        let (_, inv) = decode_inventory_payload(raw, false).expect("decode");
        assert_eq!(inv.holdings.len(), 2);
        assert_eq!(inv.rivens.len(), 1, "only real Rivens belong in inv.rivens");
        assert_eq!(inv.rivens[0].rerolls, 4);
    }
}
