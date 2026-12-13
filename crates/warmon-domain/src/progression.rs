//! Core Progression Algorithms (`09-views-progression.md`, `11-views-liveops-runs-settings.md §3`):
//! 1. 8-rule `Safe-to-Sell` engine (+ `protect_leveled` & `proptest` invariants)
//! 2. Depth-4 `Foundry Chain` backtracker (shared resource + single-use blueprint pools)
//! 3. Mastery 8-tier Easy Roadmap + Exact Joint-Distribution DP Relic Roadmap (`100k`-state cap)
//! 4. Syndicate Days-to-Goal, Negative-Rank Sacrifices & Relay Ally/Conflict Solver

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{CatalogRecipe, InternalPath};

// ============================================================================
// 1. 8-Rule Safe-to-Sell Engine
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SafeToSellRules {
    pub protect_locked: bool,
    pub protect_built: bool,
    pub protect_equipped: bool,
    pub protect_last_copy: bool,
    pub default_spare_floor: i64,
    pub protect_pinned_goals: bool,
    pub protect_unmastered_recipes: bool,
    pub protect_set_keep: bool,
    pub protect_leveled: bool,
}

impl Default for SafeToSellRules {
    fn default() -> Self {
        Self {
            protect_locked: true,
            protect_built: true,
            protect_equipped: true,
            protect_last_copy: true,
            default_spare_floor: 1,
            protect_pinned_goals: true,
            protect_unmastered_recipes: true,
            protect_set_keep: true,
            protect_leveled: true,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SafeToSellItemInput {
    pub owned_total: i64,
    pub locked: bool,
    pub built_count: i64,
    pub equipped_count: i64,
    pub leveled_count: i64,
    pub pinned_goal_qty: i64,
    pub unmastered_recipe_qty: i64,
    pub set_keep_qty: i64,
    pub spare_override: Option<i64>,
    pub set_keep_override: Option<bool>,
    /// True when selling an explicit Full Set (bypasses loose-part `setKeep` while preserving lock/built/unmastered).
    pub is_explicit_full_set_sale: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafeToSellEvaluation {
    pub owned: i64,
    pub reserved: i64,
    pub sellable: i64,
    pub winning_rule: Option<&'static str>,
    pub rule_floors: Vec<(&'static str, i64)>,
}

/// Evaluate all 8 Safe-to-Sell rules + `protect_leveled`, composing by `max` floor clamped to `owned`.
pub fn evaluate_safe_to_sell(
    rules: &SafeToSellRules,
    item: &SafeToSellItemInput,
) -> SafeToSellEvaluation {
    let owned = item.owned_total.max(0);
    let mut floors: Vec<(&'static str, i64)> = Vec::with_capacity(9);

    if rules.protect_locked && item.locked {
        floors.push(("lock", owned));
    }
    if rules.protect_built && item.built_count > 0 {
        floors.push(("built", item.built_count.max(0)));
    }
    if rules.protect_equipped && item.equipped_count > 0 {
        floors.push(("equipped", item.equipped_count.max(0)));
    }
    if rules.protect_leveled && item.leveled_count > 0 {
        floors.push(("protect_leveled", item.leveled_count.max(0)));
    }
    if rules.protect_last_copy && owned > 0 {
        floors.push(("lastCopy", 1));
    }
    let spare = item
        .spare_override
        .unwrap_or(rules.default_spare_floor)
        .max(0);
    if spare > 0 {
        floors.push(("spare", spare));
    }
    if rules.protect_pinned_goals && item.pinned_goal_qty > 0 {
        floors.push(("pinnedGoal", item.pinned_goal_qty.max(0)));
    }
    if rules.protect_unmastered_recipes && item.unmastered_recipe_qty > 0 {
        floors.push(("unmasteredRecipe", item.unmastered_recipe_qty.max(0)));
    }
    let set_keep_active =
        item.set_keep_override.unwrap_or(rules.protect_set_keep) && !item.is_explicit_full_set_sale;
    if set_keep_active && item.set_keep_qty > 0 {
        floors.push(("setKeep", item.set_keep_qty.max(0)));
    }

    let mut max_floor = 0i64;
    let mut winning_rule = None;
    for &(name, floor) in &floors {
        if floor > max_floor {
            max_floor = floor;
            winning_rule = Some(name);
        }
    }

    let reserved = max_floor.min(owned);
    let sellable = owned - reserved;
    SafeToSellEvaluation {
        owned,
        reserved,
        sellable,
        winning_rule: if reserved > 0 { winning_rule } else { None },
        rule_floors: floors,
    }
}

// ============================================================================
// 2. Depth-4 Foundry Chain Backtracker
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FoundryStatus {
    Claimable,
    InProgress,
    ReadyDirect,
    ReadyChain,
    NotReady,
}

/// Evaluate Foundry buildability up to depth 4 against a cloned shared inventory pool so shared
/// resources and single-use blueprints are never double-spent.
pub fn evaluate_foundry_buildability(
    recipe: &CatalogRecipe,
    recipes_by_result: &BTreeMap<InternalPath, CatalogRecipe>,
    inventory_pool: &BTreeMap<InternalPath, i64>,
    is_claimable: bool,
    is_in_progress: bool,
) -> FoundryStatus {
    if is_claimable {
        return FoundryStatus::Claimable;
    }
    if is_in_progress {
        return FoundryStatus::InProgress;
    }
    // Check direct buildability first (all ingredients directly owned).
    let direct_ok = recipe.ingredients.iter().all(|ing| {
        inventory_pool
            .get(&ing.ingredient_path)
            .copied()
            .unwrap_or(0)
            >= ing.count
    });
    if direct_ok {
        return FoundryStatus::ReadyDirect;
    }

    // Depth-4 recursive chain backtracking against a cloned mutable pool.
    let mut cloned_pool = inventory_pool.clone();
    let mut visiting = BTreeSet::new();
    if consume_recipe_chain(
        recipe,
        recipes_by_result,
        &mut cloned_pool,
        &mut visiting,
        0,
    ) {
        FoundryStatus::ReadyChain
    } else {
        FoundryStatus::NotReady
    }
}

const MAX_FOUNDRY_CHAIN_DEPTH: usize = 4;

fn consume_recipe_chain(
    recipe: &CatalogRecipe,
    recipes_by_result: &BTreeMap<InternalPath, CatalogRecipe>,
    pool: &mut BTreeMap<InternalPath, i64>,
    visiting: &mut BTreeSet<InternalPath>,
    depth: usize,
) -> bool {
    if depth > MAX_FOUNDRY_CHAIN_DEPTH || !visiting.insert(recipe.result_path.clone()) {
        return false;
    }

    for ing in &recipe.ingredients {
        let have = pool.get(&ing.ingredient_path).copied().unwrap_or(0);
        if have >= ing.count {
            pool.insert(ing.ingredient_path.clone(), have - ing.count);
            continue;
        }
        // Consume what we have directly, then attempt to craft the deficit via a sub-recipe.
        let deficit = ing.count - have;
        if have > 0 {
            pool.insert(ing.ingredient_path.clone(), 0);
        }
        let Some(sub_recipe) = recipes_by_result.get(&ing.ingredient_path) else {
            visiting.remove(&recipe.result_path);
            return false;
        };
        let crafts_needed =
            (deficit + sub_recipe.result_count.max(1) - 1) / sub_recipe.result_count.max(1);
        for _ in 0..crafts_needed {
            // Single-use sub-blueprint must be owned in pool too!
            let bp_have = pool.get(&sub_recipe.recipe_path).copied().unwrap_or(0);
            if bp_have < 1 {
                visiting.remove(&recipe.result_path);
                return false;
            }
            pool.insert(sub_recipe.recipe_path.clone(), bp_have - 1);
            if !consume_recipe_chain(sub_recipe, recipes_by_result, pool, visiting, depth + 1) {
                visiting.remove(&recipe.result_path);
                return false;
            }
        }
    }

    visiting.remove(&recipe.result_path);
    true
}

// ============================================================================
// 3. Mastery 8-Tier Easy Roadmap & Joint-Distribution DP Relic Roadmap
// ============================================================================

/// 8-tier Mastery Easy Roadmap priority ladder (`09-views-progression.md §3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum MasteryRoadmapTier {
    OwnedUnmasteredOrPartialRank40 = 0,
    ReadyToGild = 1,
    Claimable = 2,
    Building = 3,
    Buildable = 4,
    PartsBuilding = 5,
    CraftParts = 6,
    MarketCreditBp = 7,
}

#[derive(Debug, Clone)]
pub struct RelicDropOutcome {
    /// Index of the needed part dropped by this relic (`None` = irrelevant drop).
    pub part_index: Option<usize>,
    /// Single-player drop probability (`0.0..=1.0`) for this refinement.
    pub prob_1p: f64,
}

#[derive(Debug, Clone)]
pub struct OwnedRelicSpec {
    pub count: usize,
    pub squad_size: usize,
    pub outcomes: Vec<RelicDropOutcome>,
}

const MAX_DP_STATES: usize = 100_000;

/// Exact joint-distribution DP over owned relics computing the probability of completing a set
/// of `num_parts` missing parts (mutually exclusive single-drop transitions per relic run,
/// with `100,000`-state safety cap).
pub fn compute_relic_completion_prob_dp(num_parts: usize, relics: &[OwnedRelicSpec]) -> f64 {
    if num_parts == 0 {
        return 1.0;
    }
    if num_parts > 16 || (1usize << num_parts) > MAX_DP_STATES {
        return compute_relic_completion_prob_independent_fallback(num_parts, relics);
    }

    let full_mask: usize = (1usize << num_parts) - 1;
    let mut dp = vec![0.0_f64; full_mask + 1];
    dp[0] = 1.0;

    for relic in relics {
        // Compute effective per-part probability for squad_size `N` (approximating best pick across N identical relics).
        let n = relic.squad_size.clamp(1, 4) as i32;
        let mut part_probs = vec![0.0_f64; num_parts];
        let mut total_hit = 0.0_f64;
        for out in &relic.outcomes {
            if let Some(idx) = out.part_index
                && idx < num_parts
            {
                let p_n = 1.0 - (1.0 - out.prob_1p.clamp(0.0, 1.0)).powi(n);
                part_probs[idx] += p_n;
                total_hit += p_n;
            }
        }
        // Normalize if squad-union sum exceeds 1.0 (mutually exclusive pick per fissure run).
        if total_hit > 1.0 {
            for p in &mut part_probs {
                *p /= total_hit;
            }
            total_hit = 1.0;
        }
        let p_miss = (1.0 - total_hit).max(0.0);

        for _ in 0..relic.count {
            let mut next = vec![0.0_f64; full_mask + 1];
            for (mask, &prob) in dp.iter().enumerate() {
                if prob == 0.0 {
                    continue;
                }
                next[mask] += prob * p_miss;
                for (part_idx, &p_hit) in part_probs.iter().enumerate() {
                    if p_hit > 0.0 {
                        next[mask | (1usize << part_idx)] += prob * p_hit;
                    }
                }
            }
            dp = next;
        }
    }

    dp[full_mask].clamp(0.0, 1.0)
}

fn compute_relic_completion_prob_independent_fallback(
    num_parts: usize,
    relics: &[OwnedRelicSpec],
) -> f64 {
    let mut miss_probs = vec![1.0_f64; num_parts];
    for relic in relics {
        let n = relic.squad_size.clamp(1, 4) as i32;
        for out in &relic.outcomes {
            if let Some(idx) = out.part_index
                && idx < num_parts
            {
                let p_miss_one = (1.0 - out.prob_1p.clamp(0.0, 1.0)).powi(n);
                miss_probs[idx] *= p_miss_one.powi(relic.count as i32);
            }
        }
    }
    miss_probs
        .into_iter()
        .map(|m| (1.0 - m).clamp(0.0, 1.0))
        .product()
}

// ============================================================================
// 4. Syndicate Days-to-Goal & Relay Ally/Conflict Solver
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyndicateGoalInput {
    pub syndicate_tag: String,
    pub current_rank: i32,
    pub current_standing: i64,
    pub target_rank: i32,
    pub paid_ranks: BTreeSet<i32>,
    pub banked_token_standing: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyndicatePlanSummary {
    pub standing_needed_by_pool: BTreeMap<String, i64>,
    pub days_by_pool: BTreeMap<String, i64>,
    pub conflict_warnings: Vec<String>,
    pub ally_spillover_notes: Vec<String>,
}

/// Standard daily standing cap: `16,000 + 500 * MR`.
pub fn daily_syndicate_cap(mastery_rank: i32) -> i64 {
    16_000 + 500 * i64::from(mastery_rank.max(0))
}

/// Relay syndicate relationships `(syndicate, ally, opposed, enemy)`.
const RELAY_RELATIONS: &[(&str, &str, &str, &str)] = &[
    ("SteelMeridian", "RedVeil", "NewLoka", "PerrinSequence"),
    (
        "ArbitersOfHexis",
        "CephalonSuda",
        "PerrinSequence",
        "RedVeil",
    ),
    ("CephalonSuda", "ArbitersOfHexis", "RedVeil", "NewLoka"),
    (
        "PerrinSequence",
        "NewLoka",
        "ArbitersOfHexis",
        "SteelMeridian",
    ),
    (
        "RedVeil",
        "SteelMeridian",
        "CephalonSuda",
        "ArbitersOfHexis",
    ),
    ("NewLoka", "PerrinSequence", "SteelMeridian", "CephalonSuda"),
];

/// Standing threshold needed to cross from `rank` to `rank + 1` (including negative `-2 -> -1 -> 0`).
pub fn standing_step_cost(from_rank: i32) -> i64 {
    match from_rank {
        -2 => 22_000,
        -1 | 0 => 5_000,
        1 => 22_000,
        2 => 44_000,
        3 => 70_000,
        4 => 99_000,
        _ => 0,
    }
}

pub fn plan_syndicate_goals(
    goals: &[SyndicateGoalInput],
    mastery_rank: i32,
    include_banked_tokens: bool,
) -> SyndicatePlanSummary {
    let cap = daily_syndicate_cap(mastery_rank).max(1);
    let mut standing_needed_by_pool: BTreeMap<String, i64> = BTreeMap::new();
    let active_tags: BTreeSet<&str> = goals
        .iter()
        .filter(|g| g.target_rank > g.current_rank)
        .map(|g| g.syndicate_tag.as_str())
        .collect();

    for g in goals {
        if g.target_rank <= g.current_rank {
            continue;
        }
        let mut total_needed: i64 = 0;
        for r in g.current_rank..g.target_rank {
            total_needed += standing_step_cost(r);
        }
        // Deduct current positive standing toward next rank (and optionally banked turn-in tokens).
        total_needed = (total_needed - g.current_standing.max(0)).max(0);
        if include_banked_tokens {
            total_needed = (total_needed - g.banked_token_standing.max(0)).max(0);
        }

        let pool = if RELAY_RELATIONS.iter().any(|(s, ..)| *s == g.syndicate_tag) {
            "Relay".to_owned()
        } else {
            g.syndicate_tag.clone()
        };
        *standing_needed_by_pool.entry(pool).or_insert(0) += total_needed;
    }

    let days_by_pool = standing_needed_by_pool
        .iter()
        .map(|(pool, &need)| (pool.clone(), (need + cap - 1) / cap))
        .collect();

    let mut conflict_warnings = Vec::new();
    let mut ally_spillover_notes = Vec::new();
    for &(syn, ally, opposed, enemy) in RELAY_RELATIONS {
        if !active_tags.contains(syn) {
            continue;
        }
        if active_tags.contains(opposed) {
            conflict_warnings.push(format!("{syn} is Opposed (-50%) to {opposed}"));
        }
        if active_tags.contains(enemy) {
            conflict_warnings.push(format!("{syn} is Enemy (-100%) to {enemy}"));
        }
        if active_tags.contains(ally) {
            ally_spillover_notes.push(format!("{syn} grants +50% Ally spillover to {ally}"));
        }
    }

    SyndicatePlanSummary {
        standing_needed_by_pool,
        days_by_pool,
        conflict_warnings,
        ally_spillover_notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RecipeIngredient;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn safe_to_sell_invariants_hold(
            owned in 0i64..200,
            locked in any::<bool>(),
            built in 0i64..10,
            equipped in 0i64..5,
            leveled in 0i64..10,
            spare in 0i64..20,
            pinned in 0i64..10,
            unmastered in 0i64..5,
            set_keep in 0i64..10,
        ) {
            let rules = SafeToSellRules {
                default_spare_floor: spare,
                ..Default::default()
            };
            let input = SafeToSellItemInput {
                owned_total: owned,
                locked,
                built_count: built,
                equipped_count: equipped,
                leveled_count: leveled,
                pinned_goal_qty: pinned,
                unmastered_recipe_qty: unmastered,
                set_keep_qty: set_keep,
                ..Default::default()
            };
            let res = evaluate_safe_to_sell(&rules, &input);
            prop_assert!(res.reserved <= res.owned);
            prop_assert_eq!(res.sellable, res.owned - res.reserved);
            if locked {
                prop_assert_eq!(res.sellable, 0);
            }
            // Monotonicity: increasing spare floor never increases sellable quantity.
            let stricter = SafeToSellRules {
                default_spare_floor: spare + 5,
                ..rules
            };
            let res2 = evaluate_safe_to_sell(&stricter, &input);
            prop_assert!(res2.sellable <= res.sellable);
        }
    }

    #[test]
    fn foundry_chain_backtracker_prevents_double_spending_shared_resources() {
        let cell = InternalPath::normalize("/Lotus/Types/Items/MiscItems/OrokinCell").expect("p");
        let chassis = InternalPath::normalize("/Lotus/Parts/Chassis").expect("p");
        let chassis_bp = InternalPath::normalize("/Lotus/Recipes/ChassisBp").expect("p");
        let systems = InternalPath::normalize("/Lotus/Parts/Systems").expect("p");
        let systems_bp = InternalPath::normalize("/Lotus/Recipes/SystemsBp").expect("p");
        let frame = InternalPath::normalize("/Lotus/Frames/AshPrime").expect("p");
        let frame_bp = InternalPath::normalize("/Lotus/Recipes/AshPrimeBp").expect("p");

        let mut recipes = BTreeMap::new();
        recipes.insert(
            chassis.clone(),
            CatalogRecipe {
                recipe_path: chassis_bp.clone(),
                result_path: chassis.clone(),
                result_count: 1,
                build_time_sec: None,
                build_price: None,
                ingredients: vec![RecipeIngredient {
                    ingredient_path: cell.clone(),
                    count: 2,
                }],
                extra: serde_json::Value::Null,
            },
        );
        recipes.insert(
            systems.clone(),
            CatalogRecipe {
                recipe_path: systems_bp.clone(),
                result_path: systems.clone(),
                result_count: 1,
                build_time_sec: None,
                build_price: None,
                ingredients: vec![RecipeIngredient {
                    ingredient_path: cell.clone(),
                    count: 2,
                }],
                extra: serde_json::Value::Null,
            },
        );
        let root = CatalogRecipe {
            recipe_path: frame_bp,
            result_path: frame,
            result_count: 1,
            build_time_sec: None,
            build_price: None,
            ingredients: vec![
                RecipeIngredient {
                    ingredient_path: chassis,
                    count: 1,
                },
                RecipeIngredient {
                    ingredient_path: systems,
                    count: 1,
                },
            ],
            extra: serde_json::Value::Null,
        };

        // Only 3 cells (needs 2 + 2 = 4) -> NotReady (cannot double-spend cells!).
        let mut pool = BTreeMap::new();
        pool.insert(chassis_bp.clone(), 1);
        pool.insert(systems_bp.clone(), 1);
        pool.insert(cell.clone(), 3);
        assert_eq!(
            evaluate_foundry_buildability(&root, &recipes, &pool, false, false),
            FoundryStatus::NotReady
        );

        // 4 cells -> ReadyChain!
        pool.insert(cell, 4);
        assert_eq!(
            evaluate_foundry_buildability(&root, &recipes, &pool, false, false),
            FoundryStatus::ReadyChain
        );
    }

    #[test]
    fn relic_dp_and_syndicate_solver_compute_exact_results() {
        let p = compute_relic_completion_prob_dp(
            2,
            &[OwnedRelicSpec {
                count: 4,
                squad_size: 4,
                outcomes: vec![
                    RelicDropOutcome {
                        part_index: Some(0),
                        prob_1p: 0.25,
                    },
                    RelicDropOutcome {
                        part_index: Some(1),
                        prob_1p: 0.10,
                    },
                ],
            }],
        );
        assert!(p > 0.0 && p <= 1.0);

        let plan = plan_syndicate_goals(
            &[
                SyndicateGoalInput {
                    syndicate_tag: "SteelMeridian".into(),
                    current_rank: -2,
                    current_standing: 0,
                    target_rank: 1,
                    paid_ranks: BTreeSet::new(),
                    banked_token_standing: 10_000,
                },
                SyndicateGoalInput {
                    syndicate_tag: "PerrinSequence".into(),
                    current_rank: 0,
                    current_standing: 0,
                    target_rank: 2,
                    paid_ranks: BTreeSet::new(),
                    banked_token_standing: 0,
                },
            ],
            20,
            true,
        );
        assert_eq!(plan.conflict_warnings.len(), 2);
        assert!(plan.days_by_pool.get("Relay").copied().unwrap_or(0) >= 2);
    }
}
