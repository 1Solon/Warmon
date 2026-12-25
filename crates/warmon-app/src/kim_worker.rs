//! Live KIM dialogue tracker, `kim.browse.wf` cache-backed asset loader, and dedicated fast worker.
//!
//! Runs on its own Tokio channel (`kim_tx`/`kim_rx`) so live KIM overlay opens and step transitions
//! are never head-of-line blocked behind `RefreshWorldState`, `SyncInventoryNow`, or `RefreshCatalog`.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;

use tokio::sync::{mpsc, watch};
use warmon_domain::{
    KimAccountState, KimDialogueGraph, KimGuideSolution, KimNodeKind, KimOptimizeMode,
    KimRomanceGroup, KimSolveInput, OverlayRole, apply_node_side_effects,
    build_sample_preview_solution, extract_kim_account_state, kim_character_for_convo_id,
    kim_character_for_name_or_path, solve_kim_conversation,
};
use warmon_network::{Clock, KIM_CACHE_TTL_MS, KimClient};
use warmon_storage::CacheDb;

use crate::KimTelemetryEvent;
use crate::config_worker::ConfigCommand;
use crate::state::{ConfigState, KimOverlayState, TelemetryState};

const KIM_EN_DICT_CACHE_KEY: &str = "kim:en_dict";

fn kim_graph_cache_key(file_stem: &str) -> String {
    format!("kim:graph:{file_stem}")
}

/// Commands routed to the dedicated low-latency KIM worker task.
#[derive(Debug)]
pub enum KimWorkerCommand {
    Telemetry(KimTelemetryEvent),
    AssetsLoaded {
        generation: Option<u64>,
        file_stem: Option<String>,
        dict_requested: bool,
        en_dict: Option<Arc<HashMap<String, String>>>,
        graph: Option<Arc<KimDialogueGraph>>,
        dict_error: Option<String>,
        graph_error: Option<String>,
    },
    /// Warm `en.json` and optional character graphs into RAM in the background.
    PrewarmAssets {
        file_stems: Vec<String>,
        cache_only_dict: bool,
    },
    SetOptimizeMode(KimOptimizeMode),
    SetRomanceTarget {
        group: KimRomanceGroup,
        target: Option<String>,
    },
    SyncConfig {
        mode: KimOptimizeMode,
        targets: BTreeMap<KimRomanceGroup, String>,
    },
    ToggleFlagOverride {
        flag: String,
    },
    Dismiss,
    AutoHide {
        generation: u64,
    },
    Preview {
        convo_id: Option<String>,
    },
    SyncAccount(Arc<KimAccountState>),
}

/// Static dependencies passed into [`spawn_kim_worker`].
pub struct KimWorkerDeps {
    pub initial_mode: KimOptimizeMode,
    pub initial_romance_targets: BTreeMap<KimRomanceGroup, String>,
    pub initial_account: KimAccountState,
    pub cache_db: Arc<CacheDb>,
    pub kim_client: KimClient,
    pub cfg_tx: watch::Sender<Arc<ConfigState>>,
    pub config_tx: mpsc::UnboundedSender<ConfigCommand>,
    pub tel_tx: watch::Sender<Arc<TelemetryState>>,
    pub clock: Arc<dyn Clock>,
}

#[derive(Debug, Clone)]
struct ActiveKimSession {
    convo_id: String,
    file_stem: String,
    visited_nodes: Vec<usize>,
    /// True after the first `Dialogue: Populating player choices` following start or a `NodeVisited`.
    /// A subsequent `Populating player choices` without an intervening `NodeVisited` indicates a
    /// `PlayerChoice -> PlayerChoice` chain where Warframe emits no `Node <id>` line.
    choices_populated_since_node: bool,
    /// Queued chained `Populating player choices` advances waiting for `en_dict` + `graph` to load.
    pending_chained_choices: u32,
    /// Trailing entries in `visited_nodes` inferred speculatively from consecutive
    /// `Populating player choices` lines; popped if a later confirmed `NodeVisited` diverges.
    speculative_node_count: usize,
    /// Ensures this conversation's confirmed side effects are folded into `session_*_deltas` at most once.
    session_deltas_committed: bool,
    /// Snapshot of prior-conversation session deltas captured when this session opened so
    /// saving this conversation never double-counts its own effects in the completed overlay.
    prior_flag_deltas: BTreeMap<String, bool>,
    prior_counter_deltas: BTreeMap<String, i32>,
    completed: bool,
    is_preview: bool,
    flag_overrides: BTreeMap<String, bool>,
    /// Optional per-conversation manual mode toggle (overrides automatic romance-target selection).
    mode_override: Option<KimOptimizeMode>,
    generation: u64,
}

/// Outcome of handling a live telemetry event inside [`KimRuntimeState`].
#[derive(Debug, Default)]
pub struct KimEventEffects {
    pub needs_fetch: Option<(u64, String)>,
    pub prewarm_stems: Vec<String>,
    pub schedule_autohide_gen: Option<u64>,
    pub should_publish: bool,
}

/// Stateful coordinator for KIM live overlay sessions owned by the dedicated KIM worker task.
pub struct KimRuntimeState {
    account: KimAccountState,
    last_raw_inv_ts: Option<u64>,
    en_dict: Option<Arc<HashMap<String, String>>>,
    graphs: HashMap<String, Arc<KimDialogueGraph>>,
    dict_in_flight: bool,
    graphs_in_flight: HashSet<String>,
    active: Option<ActiveKimSession>,
    session_flag_deltas: BTreeMap<String, bool>,
    session_counter_deltas: BTreeMap<String, i32>,
    mode: KimOptimizeMode,
    romance_targets: BTreeMap<KimRomanceGroup, String>,
    visible: bool,
    chat_open: bool,
    game_focused: bool,
    generation: u64,
    dict_error: Option<String>,
    graph_errors: HashMap<String, String>,
}

impl KimRuntimeState {
    pub fn new(
        initial_mode: KimOptimizeMode,
        initial_romance_targets: BTreeMap<KimRomanceGroup, String>,
        initial_raw_inv: Option<&(serde_json::Value, u64)>,
    ) -> Self {
        let mut this = Self::from_account(
            initial_mode,
            initial_romance_targets,
            KimAccountState::default(),
        );
        this.sync_account_from_raw(initial_raw_inv);
        this
    }

    pub fn from_account(
        initial_mode: KimOptimizeMode,
        initial_romance_targets: BTreeMap<KimRomanceGroup, String>,
        account: KimAccountState,
    ) -> Self {
        Self {
            account,
            last_raw_inv_ts: None,
            en_dict: None,
            graphs: HashMap::new(),
            dict_in_flight: false,
            graphs_in_flight: HashSet::new(),
            active: None,
            session_flag_deltas: BTreeMap::new(),
            session_counter_deltas: BTreeMap::new(),
            mode: initial_mode,
            romance_targets: initial_romance_targets,
            visible: false,
            chat_open: false,
            game_focused: true,
            generation: 0,
            dict_error: None,
            graph_errors: HashMap::new(),
        }
    }

    pub fn mode(&self) -> KimOptimizeMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: KimOptimizeMode) {
        self.mode = mode;
        if let Some(active) = self.active.as_mut() {
            active.mode_override = Some(mode);
        }
    }

    pub fn romance_targets(&self) -> &BTreeMap<KimRomanceGroup, String> {
        &self.romance_targets
    }

    pub fn set_romance_targets(&mut self, targets: BTreeMap<KimRomanceGroup, String>) {
        self.romance_targets = targets;
        if let Some(active) = self.active.as_mut() {
            active.mode_override = None;
        }
    }

    pub fn set_romance_target(&mut self, group: KimRomanceGroup, target: Option<String>) {
        if let Some(stem) = target {
            self.romance_targets.insert(group, stem);
        } else {
            self.romance_targets.remove(&group);
        }
        // Clear any per-session manual override so the new romance target takes effect immediately.
        if let Some(active) = self.active.as_mut() {
            active.mode_override = None;
        }
    }

    /// Resolve `(effective_mode, is_romance_target, avoid_romance)` for a character graph.
    /// Exclusivity is scoped per `KimRomanceGroup` so you can concurrently romance one Hex
    /// Protoframe and one Devil's Triad Protoframe without blocking each other.
    fn effective_policy(
        &self,
        file_stem: &str,
        mode_override: Option<KimOptimizeMode>,
    ) -> (KimOptimizeMode, bool, bool) {
        let char_group =
            kim_character_for_name_or_path(file_stem).and_then(|meta| meta.romance_group);
        let group_target =
            char_group.and_then(|g| self.romance_targets.get(&g).map(String::as_str));
        let is_target = group_target.is_some_and(|t| t.eq_ignore_ascii_case(file_stem));
        let other_same_group_selected = group_target.is_some() && !is_target;
        let effective_mode = mode_override.unwrap_or(if is_target {
            KimOptimizeMode::RomanceAndTrust
        } else if other_same_group_selected {
            KimOptimizeMode::MaxChemistry
        } else {
            self.mode
        });
        let avoid_romance =
            other_same_group_selected && effective_mode != KimOptimizeMode::RomanceAndTrust;
        (effective_mode, is_target, avoid_romance)
    }

    pub fn has_dict(&self) -> bool {
        self.en_dict.is_some()
    }

    pub fn has_graph(&self, file_stem: &str) -> bool {
        self.graphs.contains_key(file_stem)
    }

    pub fn queued_file_stems(&self) -> Vec<String> {
        self.account
            .characters
            .iter()
            .filter(|(_, ch)| !ch.queued_dialogues.is_empty())
            .map(|(stem, _)| stem.clone())
            .collect()
    }

    /// Replace `KimAccountState` after an inventory sync.
    pub fn set_account(&mut self, next: KimAccountState) {
        self.account = next;
        // Fresh inventory sync supersedes earlier in-session deltas.
        self.session_flag_deltas.clear();
        self.session_counter_deltas.clear();
    }

    /// Refresh `KimAccountState` whenever a newer raw inventory snapshot is available.
    pub fn sync_account_from_raw(&mut self, raw_inv: Option<&(serde_json::Value, u64)>) {
        let Some((val, ts)) = raw_inv else {
            return;
        };
        if self.last_raw_inv_ts == Some(*ts) {
            return;
        }
        let next = extract_kim_account_state(val);
        self.last_raw_inv_ts = Some(*ts);
        self.set_account(next);
    }

    /// Fold confirmed visited nodes of the active conversation into prior-conversation
    /// `session_*_deltas` at most once when the conversation completes or closes.
    fn commit_active_session_deltas(&mut self) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        if active.is_preview || active.session_deltas_committed {
            return;
        }
        let Some(graph) = self.graphs.get(&active.file_stem) else {
            return;
        };
        let confirmed_len = active
            .visited_nodes
            .len()
            .saturating_sub(active.speculative_node_count);
        for &nid in &active.visited_nodes[..confirmed_len] {
            apply_node_side_effects(
                graph,
                nid,
                &mut self.session_flag_deltas,
                &mut self.session_counter_deltas,
            );
        }
        active.session_deltas_committed = true;
    }

    /// Process a live KIM `EE.log` / real-time debug event.
    #[must_use]
    pub fn handle_telemetry_event(
        &mut self,
        event: KimTelemetryEvent,
        overlay_enabled: bool,
    ) -> KimEventEffects {
        let mut fx = KimEventEffects::default();

        match event {
            KimTelemetryEvent::MessengerOpened => {
                // Pre-warm `en.json` and every queued Protoframe graph while the player browses
                // contacts so clicking a chat opens with zero network or JSON-parse latency.
                fx.prewarm_stems = self.queued_file_stems();
            }
            KimTelemetryEvent::DialogueStarted { convo_id } => {
                let Some(meta) = kim_character_for_convo_id(&convo_id) else {
                    tracing::debug!(convo_id, "ignoring unrecognized non-KIM dialogue start");
                    return fx;
                };
                self.commit_active_session_deltas();
                self.generation = self.generation.saturating_add(1);
                let generation = self.generation;
                let file_stem = meta.file_stem.to_owned();
                self.dict_error = None;
                self.graph_errors.remove(&file_stem);
                self.active = Some(ActiveKimSession {
                    convo_id,
                    file_stem: file_stem.clone(),
                    visited_nodes: Vec::new(),
                    choices_populated_since_node: false,
                    pending_chained_choices: 0,
                    speculative_node_count: 0,
                    session_deltas_committed: false,
                    prior_flag_deltas: self.session_flag_deltas.clone(),
                    prior_counter_deltas: self.session_counter_deltas.clone(),
                    completed: false,
                    is_preview: false,
                    flag_overrides: BTreeMap::new(),
                    mode_override: None,
                    generation,
                });
                self.chat_open = true;
                self.game_focused = true;
                self.visible = overlay_enabled;
                fx.should_publish = true;
                if self.en_dict.is_none() || !self.graphs.contains_key(&file_stem) {
                    fx.needs_fetch = Some((generation, file_stem));
                }
            }
            KimTelemetryEvent::SessionRecovered(session) => {
                let Some(meta) = kim_character_for_convo_id(&session.convo_id) else {
                    return fx;
                };
                self.commit_active_session_deltas();
                self.generation = self.generation.saturating_add(1);
                let generation = self.generation;
                let file_stem = meta.file_stem.to_owned();
                self.dict_error = None;
                self.graph_errors.remove(&file_stem);
                let mut visited_nodes = Vec::new();
                for node in session.visited_nodes {
                    if handle_matches_active(&file_stem, &node.handle)
                        && visited_nodes.last().copied() != Some(node.node_id)
                    {
                        visited_nodes.push(node.node_id);
                    }
                }
                let choices_populated_since_node = session.choices_populated_since_node > 0;
                let pending_chained_choices =
                    session.choices_populated_since_node.saturating_sub(1);
                self.active = Some(ActiveKimSession {
                    convo_id: session.convo_id,
                    file_stem: file_stem.clone(),
                    visited_nodes,
                    choices_populated_since_node,
                    pending_chained_choices,
                    speculative_node_count: 0,
                    session_deltas_committed: false,
                    prior_flag_deltas: self.session_flag_deltas.clone(),
                    prior_counter_deltas: self.session_counter_deltas.clone(),
                    completed: false,
                    is_preview: false,
                    flag_overrides: BTreeMap::new(),
                    mode_override: None,
                    generation,
                });
                // Apply recovered dialogue and focus state atomically to avoid an unfocused flash.
                self.chat_open = true;
                self.game_focused = session.game_focused;
                self.visible = overlay_enabled && session.game_focused;
                self.drain_pending_chained_choices();
                fx.should_publish = true;
                if self.en_dict.is_none() || !self.graphs.contains_key(&file_stem) {
                    fx.needs_fetch = Some((generation, file_stem));
                }
            }
            KimTelemetryEvent::NodeVisited { node_id, handle } => {
                if let Some(active) = self.active.as_mut() {
                    if active.is_preview {
                        return fx;
                    }
                    if !handle_matches_active(&active.file_stem, &handle) {
                        return fx;
                    }
                    active.choices_populated_since_node = false;
                    active.pending_chained_choices = 0;
                    // Reconcile any speculative `PlayerChoice -> PlayerChoice` steps against the
                    // newly confirmed `Node <id>`.
                    if active.speculative_node_count > 0 {
                        let consistent = self.graphs.get(&active.file_stem).is_none_or(|g| {
                            active.visited_nodes.last().copied().is_some_and(|spec_id| {
                                spec_id == node_id || node_reachable_within(g, spec_id, node_id, 8)
                            })
                        });
                        if !consistent {
                            let keep = active
                                .visited_nodes
                                .len()
                                .saturating_sub(active.speculative_node_count);
                            active.visited_nodes.truncate(keep);
                        }
                        active.speculative_node_count = 0;
                    }
                    if active.visited_nodes.last().copied() != Some(node_id) {
                        active.visited_nodes.push(node_id);
                        fx.should_publish = true;
                    }
                }
            }
            KimTelemetryEvent::ChoicesPopulated => {
                let queued = if let Some(active) = self.active.as_mut() {
                    if active.is_preview || active.completed {
                        false
                    } else if !active.choices_populated_since_node {
                        active.choices_populated_since_node = true;
                        false
                    } else {
                        active.pending_chained_choices =
                            active.pending_chained_choices.saturating_add(1);
                        true
                    }
                } else {
                    false
                };
                if queued && self.drain_pending_chained_choices() {
                    fx.should_publish = true;
                }
            }
            KimTelemetryEvent::DialogueSaved { convo_id } => {
                let matched_gen = self
                    .active
                    .as_mut()
                    .filter(|a| a.convo_id.eq_ignore_ascii_case(&convo_id))
                    .map(|active| {
                        active.completed = true;
                        active.generation
                    });
                if let Some(generation) = matched_gen {
                    self.commit_active_session_deltas();
                    self.chat_open = false;
                    fx.schedule_autohide_gen = Some(generation);
                    fx.should_publish = true;
                }
            }
            KimTelemetryEvent::DialogueClosed => {
                self.chat_open = false;
                if self.active.as_ref().is_some_and(|a| !a.is_preview) {
                    self.commit_active_session_deltas();
                    self.generation = self.generation.saturating_add(1);
                    self.visible = false;
                    fx.should_publish = true;
                }
            }
            KimTelemetryEvent::GameFocusChanged { focused } => {
                self.game_focused = focused;
                if let Some(active) = &self.active
                    && !active.is_preview
                {
                    let next_vis =
                        focused && self.chat_open && !active.completed && overlay_enabled;
                    if self.visible != next_vis {
                        self.visible = next_vis;
                        fx.should_publish = true;
                    }
                }
            }
            KimTelemetryEvent::DialogueQueued {
                character,
                convo_id,
            } => {
                if let Some(meta) = kim_character_for_convo_id(&convo_id)
                    .or_else(|| kim_character_for_name_or_path(&character))
                {
                    let entry = self
                        .account
                        .characters
                        .entry(meta.file_stem.to_owned())
                        .or_default();
                    if entry.file_stem.is_empty() {
                        meta.file_stem.clone_into(&mut entry.file_stem);
                    }
                    if !entry.queued_dialogues.iter().any(|q| q == &convo_id) {
                        entry.queued_dialogues.push(convo_id);
                    }
                    if !self.graphs.contains_key(meta.file_stem) {
                        fx.prewarm_stems.push(meta.file_stem.to_owned());
                    }
                }
            }
        }

        fx
    }

    /// Drain any queued chained `Populating player choices` advances once `en_dict` and the
    /// active character graph are both loaded.
    fn drain_pending_chained_choices(&mut self) -> bool {
        let mut advanced_any = false;
        while let Some(active) = &self.active {
            if active.is_preview || active.completed || active.pending_chained_choices == 0 {
                break;
            }
            if self.en_dict.is_none() || !self.graphs.contains_key(&active.file_stem) {
                break;
            }
            if let Some(active) = self.active.as_mut() {
                active.pending_chained_choices = active.pending_chained_choices.saturating_sub(1);
            }
            if self.try_advance_chained_player_choice() {
                advanced_any = true;
            }
        }
        advanced_any
    }

    /// When two consecutive `Dialogue: Populating player choices` lines arrive without an
    /// intervening `Node <id>`, the player clicked a `PlayerChoice` whose immediate next screen
    /// is another `PlayerChoice` (no NPC typing delay). Speculatively advance past the active
    /// recommended choice if it transitions directly to another `PlayerChoice`.
    fn try_advance_chained_player_choice(&mut self) -> bool {
        let Some(active) = &self.active else {
            return false;
        };
        let (Some(dict), Some(graph)) = (&self.en_dict, self.graphs.get(&active.file_stem)) else {
            return false;
        };
        let (effective_mode, is_romance_target, avoid_romance) =
            self.effective_policy(&active.file_stem, active.mode_override);
        let sol = solve_kim_conversation(&KimSolveInput {
            graph,
            loc: dict,
            convo_id: &active.convo_id,
            account_state: Some(&self.account),
            visited_nodes: &active.visited_nodes,
            session_flag_deltas: &self.session_flag_deltas,
            session_counter_deltas: &self.session_counter_deltas,
            flag_overrides: &active.flag_overrides,
            mode: effective_mode,
            is_romance_target,
            avoid_romance,
            completed: active.completed,
            is_preview: active.is_preview,
        });
        let Some(next_step) = sol.steps.iter().find(|s| !s.completed) else {
            return false;
        };
        if !choice_leads_directly_to_player_choice(graph, next_step.node_id) {
            return false;
        }
        let step_id = next_step.node_id;
        if let Some(active) = self.active.as_mut()
            && active.visited_nodes.last().copied() != Some(step_id)
        {
            active.visited_nodes.push(step_id);
            active.speculative_node_count = active.speculative_node_count.saturating_add(1);
            return true;
        }
        false
    }

    /// Start an interactive preview of the KIM overlay (triggered from Settings → Overlay).
    pub fn start_preview(&mut self, requested_convo_id: Option<String>) -> Option<(u64, String)> {
        let target_sample = self.romance_targets.values().find_map(|stem| {
            self.account
                .character(stem)
                .and_then(|ch| {
                    ch.queued_dialogues
                        .first()
                        .or_else(|| ch.completed_ids.iter().next_back())
                        .cloned()
                })
                .map(|id| (stem.clone(), id))
        });
        let (file_stem, convo_id) = requested_convo_id
            .and_then(|id| kim_character_for_convo_id(&id).map(|m| (m.file_stem.to_owned(), id)))
            .or(target_sample)
            .or_else(|| self.account.sample_convo_id())
            .unwrap_or_else(|| ("Arthur".to_owned(), "ArthurRank3Convo4".to_owned()));

        self.generation = self.generation.saturating_add(1);
        let generation = self.generation;
        self.dict_error = None;
        self.graph_errors.remove(&file_stem);
        self.active = Some(ActiveKimSession {
            convo_id,
            file_stem: file_stem.clone(),
            visited_nodes: Vec::new(),
            choices_populated_since_node: false,
            pending_chained_choices: 0,
            speculative_node_count: 0,
            session_deltas_committed: false,
            prior_flag_deltas: BTreeMap::new(),
            prior_counter_deltas: BTreeMap::new(),
            completed: false,
            is_preview: true,
            flag_overrides: BTreeMap::new(),
            mode_override: None,
            generation,
        });
        self.visible = true;

        if self.en_dict.is_none() || !self.graphs.contains_key(&file_stem) {
            Some((generation, file_stem))
        } else {
            None
        }
    }

    pub fn apply_loaded_assets(
        &mut self,
        generation: Option<u64>,
        file_stem: Option<String>,
        en_dict: Option<Arc<HashMap<String, String>>>,
        graph: Option<Arc<KimDialogueGraph>>,
        error: Option<String>,
    ) {
        let dict_requested = en_dict.is_some();
        let (dict_error, graph_error) = if file_stem.is_some() && graph.is_none() {
            (None, error)
        } else {
            (error, None)
        };
        self.apply_loaded_assets_with_completion(
            generation,
            file_stem,
            dict_requested,
            en_dict,
            graph,
            dict_error,
            graph_error,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply_loaded_assets_with_completion(
        &mut self,
        _generation: Option<u64>,
        file_stem: Option<String>,
        dict_requested: bool,
        en_dict: Option<Arc<HashMap<String, String>>>,
        graph: Option<Arc<KimDialogueGraph>>,
        dict_error: Option<String>,
        graph_error: Option<String>,
    ) {
        // Track dictionary and per-graph lifecycle independently so a graph error can never
        // clear `dict_in_flight` and a later dictionary success can never erase a graph error.
        if dict_requested {
            self.dict_in_flight = false;
            if let Some(dict) = en_dict {
                self.en_dict = Some(dict);
                self.dict_error = None;
            } else if let Some(err) = dict_error {
                self.dict_error = Some(err);
            }
        } else if let Some(dict) = en_dict {
            self.en_dict = Some(dict);
            self.dict_error = None;
        }

        if let Some(stem) = file_stem {
            self.graphs_in_flight.remove(&stem);
            if let Some(g) = graph {
                self.graphs.insert(stem.clone(), g);
                self.graph_errors.remove(&stem);
                // Only fold into prior-conversation session deltas if this conversation already finished
                // before its graph arrived (active conversations keep their effects in `visited_nodes`).
                if self.active.as_ref().is_some_and(|a| {
                    a.file_stem == stem && a.completed && !a.session_deltas_committed
                }) {
                    self.commit_active_session_deltas();
                }
            } else if let Some(err) = graph_error {
                self.graph_errors.insert(stem, err);
            }
        }
        // Apply any chained `Populating player choices` that arrived while assets were loading.
        self.drain_pending_chained_choices();
    }

    pub fn toggle_flag_override(&mut self, flag: &str) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        let current = active
            .flag_overrides
            .get(flag)
            .copied()
            .unwrap_or_else(|| self.account.all_booleans.contains(flag));
        active.flag_overrides.insert(flag.to_owned(), !current);
    }

    pub fn dismiss(&mut self) {
        self.visible = false;
        self.chat_open = false;
    }

    pub fn auto_hide_if_generation(&mut self, generation: u64) -> bool {
        if self
            .active
            .as_ref()
            .is_some_and(|a| a.generation == generation)
            && self.visible
        {
            self.visible = false;
            true
        } else {
            false
        }
    }

    /// Build the immutable `KimOverlayState` snapshot for `TelemetryState`.
    pub fn build_overlay_state(&self) -> KimOverlayState {
        let solution = self.active.as_ref().map(|active| {
            let meta = kim_character_for_convo_id(&active.convo_id)
                .or_else(|| kim_character_for_name_or_path(&active.file_stem));
            let (effective_mode, is_romance_target, avoid_romance) =
                self.effective_policy(&active.file_stem, active.mode_override);

            if let (Some(dict), Some(graph)) = (&self.en_dict, self.graphs.get(&active.file_stem)) {
                solve_kim_conversation(&KimSolveInput {
                    graph,
                    loc: dict,
                    convo_id: &active.convo_id,
                    account_state: Some(&self.account),
                    visited_nodes: &active.visited_nodes,
                    session_flag_deltas: &active.prior_flag_deltas,
                    session_counter_deltas: &active.prior_counter_deltas,
                    flag_overrides: &active.flag_overrides,
                    mode: effective_mode,
                    is_romance_target,
                    avoid_romance,
                    completed: active.completed,
                    is_preview: active.is_preview,
                })
            } else if let Some(err) = self
                .graph_errors
                .get(&active.file_stem)
                .or(self.dict_error.as_ref())
            {
                if active.is_preview {
                    // Offline preview fallback so Settings -> Test KIM Overlay always renders cleanly.
                    let mut preview = build_sample_preview_solution(effective_mode);
                    preview.is_romance_target = is_romance_target;
                    preview.avoid_romance = avoid_romance;
                    preview
                } else {
                    KimGuideSolution {
                        character_name: meta.map_or_else(
                            || active.file_stem.clone(),
                            |m| m.display_name.to_owned(),
                        ),
                        file_stem: active.file_stem.clone(),
                        handle: meta
                            .map_or_else(|| active.file_stem.clone(), |m| m.handle.to_owned()),
                        convo_id: active.convo_id.clone(),
                        account_flags_synced: self.account.is_synced(),
                        mode: effective_mode,
                        is_romance_target,
                        avoid_romance,
                        is_preview: active.is_preview,
                        loading: false,
                        error: Some(err.clone()),
                        ..Default::default()
                    }
                }
            } else {
                KimGuideSolution {
                    character_name: meta
                        .map_or_else(|| active.file_stem.clone(), |m| m.display_name.to_owned()),
                    file_stem: active.file_stem.clone(),
                    handle: meta.map_or_else(|| active.file_stem.clone(), |m| m.handle.to_owned()),
                    convo_id: active.convo_id.clone(),
                    rank: self.account.character(&active.file_stem).map(|c| c.rank),
                    current_chemistry: self
                        .account
                        .character(&active.file_stem)
                        .map(|c| c.chemistry),
                    account_flags_synced: self.account.is_synced(),
                    mode: effective_mode,
                    is_romance_target,
                    avoid_romance,
                    is_preview: active.is_preview,
                    loading: true,
                    ..Default::default()
                }
            }
        });

        KimOverlayState {
            visible: self.visible,
            solution,
            account_synced: self.account.is_synced(),
            account_character_count: self.account.characters.len(),
        }
    }

    /// Publish `kim_overlay` atomically into `TelemetryState` via `send_if_modified`.
    pub fn publish(&self, tel_tx: &watch::Sender<Arc<TelemetryState>>) {
        let kim_state = self.build_overlay_state();
        tel_tx.send_if_modified(|cur| {
            if cur.kim_overlay == kim_state {
                return false;
            }
            let mut next = (**cur).clone();
            next.kim_overlay = kim_state;
            *cur = Arc::new(next);
            true
        });
    }
}

/// Spawn the dedicated low-latency KIM worker task isolated from slow HTTP/memory-scan commands.
pub fn spawn_kim_worker(
    rt: &tokio::runtime::Handle,
    deps: KimWorkerDeps,
) -> mpsc::UnboundedSender<KimWorkerCommand> {
    let (kim_tx, mut kim_rx) = mpsc::unbounded_channel::<KimWorkerCommand>();
    let kim_tx_loop = kim_tx.clone();
    let rt_loop = rt.clone();

    rt.spawn(async move {
        let KimWorkerDeps {
            initial_mode,
            initial_romance_targets,
            initial_account,
            cache_db,
            kim_client,
            cfg_tx,
            config_tx,
            tel_tx,
            clock,
        } = deps;

        let mut kim_state =
            KimRuntimeState::from_account(initial_mode, initial_romance_targets, initial_account);

        while let Some(cmd) = kim_rx.recv().await {
            match cmd {
                KimWorkerCommand::Telemetry(ev) => {
                    let kim_role_cfg = cfg_tx
                        .borrow()
                        .overlay
                        .roles
                        .get(&OverlayRole::KimGuide)
                        .cloned();
                    let overlay_enabled = kim_role_cfg.as_ref().is_none_or(|c| c.enabled);
                    let auto_hide_secs = kim_role_cfg
                        .as_ref()
                        .map_or(6, |c| u64::from(c.auto_hide_seconds));
                    let fx = kim_state.handle_telemetry_event(ev, overlay_enabled);
                    if fx.should_publish {
                        kim_state.publish(&tel_tx);
                    }
                    let had_fetch = fx.needs_fetch.is_some();
                    if let Some((generation, file_stem)) = fx.needs_fetch {
                        let need_dict = !kim_state.has_dict() && !kim_state.dict_in_flight;
                        let need_graph = !kim_state.has_graph(&file_stem)
                            && !kim_state.graphs_in_flight.contains(&file_stem);
                        if need_dict {
                            kim_state.dict_in_flight = true;
                        }
                        if need_graph {
                            kim_state.graphs_in_flight.insert(file_stem.clone());
                        }
                        if need_dict || need_graph {
                            spawn_kim_asset_load(
                                &rt_loop,
                                KimAssetLoadRequest {
                                    cache_db: Arc::clone(&cache_db),
                                    kim_client: kim_client.clone(),
                                    kim_tx: kim_tx_loop.clone(),
                                    generation: Some(generation),
                                    file_stem: Some(file_stem),
                                    need_dict,
                                    need_graph,
                                    cache_only_dict: false,
                                    now_ms: clock.now_ms() as i64,
                                },
                            );
                        }
                    }
                    if !fx.prewarm_stems.is_empty()
                        || (!kim_state.has_dict() && !had_fetch && kim_state.account.is_synced())
                    {
                        trigger_prewarm(
                            &rt_loop,
                            &mut kim_state,
                            &cache_db,
                            &kim_client,
                            &kim_tx_loop,
                            fx.prewarm_stems,
                            false,
                            clock.now_ms() as i64,
                        );
                    }
                    if let Some(generation) = fx.schedule_autohide_gen
                        && auto_hide_secs > 0
                    {
                        let tx = kim_tx_loop.clone();
                        rt_loop.spawn(async move {
                            tokio::time::sleep(std::time::Duration::from_secs(auto_hide_secs))
                                .await;
                            let _ = tx.send(KimWorkerCommand::AutoHide { generation });
                        });
                    }
                }
                KimWorkerCommand::PrewarmAssets {
                    file_stems,
                    cache_only_dict,
                } => {
                    trigger_prewarm(
                        &rt_loop,
                        &mut kim_state,
                        &cache_db,
                        &kim_client,
                        &kim_tx_loop,
                        file_stems,
                        cache_only_dict,
                        clock.now_ms() as i64,
                    );
                }
                KimWorkerCommand::AssetsLoaded {
                    generation,
                    file_stem,
                    dict_requested,
                    en_dict,
                    graph,
                    dict_error,
                    graph_error,
                } => {
                    let had_dict_error = dict_error.is_some();
                    kim_state.apply_loaded_assets_with_completion(
                        generation,
                        file_stem,
                        dict_requested,
                        en_dict,
                        graph,
                        dict_error,
                        graph_error,
                    );
                    // If a cache-only dictionary prewarm finished with a miss while an active
                    // conversation/preview is waiting for the dictionary, immediately launch the
                    // live network dictionary download.
                    if dict_requested
                        && !had_dict_error
                        && !kim_state.has_dict()
                        && !kim_state.dict_in_flight
                        && let Some(active_gen) = kim_state.active.as_ref().map(|a| a.generation)
                    {
                        kim_state.dict_in_flight = true;
                        spawn_kim_asset_load(
                            &rt_loop,
                            KimAssetLoadRequest {
                                cache_db: Arc::clone(&cache_db),
                                kim_client: kim_client.clone(),
                                kim_tx: kim_tx_loop.clone(),
                                generation: Some(active_gen),
                                file_stem: None,
                                need_dict: true,
                                need_graph: false,
                                cache_only_dict: false,
                                now_ms: clock.now_ms() as i64,
                            },
                        );
                    }
                    if kim_state.visible || kim_state.active.is_some() {
                        kim_state.publish(&tel_tx);
                    }
                }
                KimWorkerCommand::SetOptimizeMode(mode) => {
                    kim_state.set_mode(mode);
                    let _ = config_tx.send(ConfigCommand::SetKimOptimizeMode(mode));
                    kim_state.publish(&tel_tx);
                }
                KimWorkerCommand::SetRomanceTarget { group, target } => {
                    kim_state.set_romance_target(group, target.clone());
                    let _ = config_tx.send(ConfigCommand::SetKimRomanceTarget { group, target });
                    kim_state.publish(&tel_tx);
                }
                KimWorkerCommand::SyncConfig { mode, targets } => {
                    let mode_changed = kim_state.mode() != mode;
                    let targets_changed = kim_state.romance_targets() != &targets;
                    if mode_changed {
                        kim_state.set_mode(mode);
                    }
                    if targets_changed {
                        kim_state.set_romance_targets(targets);
                    }
                    if mode_changed || targets_changed {
                        kim_state.publish(&tel_tx);
                    }
                }
                KimWorkerCommand::ToggleFlagOverride { flag } => {
                    kim_state.toggle_flag_override(&flag);
                    kim_state.publish(&tel_tx);
                }
                KimWorkerCommand::Dismiss => {
                    kim_state.dismiss();
                    kim_state.publish(&tel_tx);
                }
                KimWorkerCommand::AutoHide { generation } => {
                    if kim_state.auto_hide_if_generation(generation) {
                        kim_state.publish(&tel_tx);
                    }
                }
                KimWorkerCommand::Preview { convo_id } => {
                    let needs_fetch = kim_state.start_preview(convo_id);
                    kim_state.publish(&tel_tx);
                    if let Some((generation, file_stem)) = needs_fetch {
                        let need_dict = !kim_state.has_dict() && !kim_state.dict_in_flight;
                        let need_graph = !kim_state.has_graph(&file_stem)
                            && !kim_state.graphs_in_flight.contains(&file_stem);
                        if need_dict {
                            kim_state.dict_in_flight = true;
                        }
                        if need_graph {
                            kim_state.graphs_in_flight.insert(file_stem.clone());
                        }
                        if need_dict || need_graph {
                            spawn_kim_asset_load(
                                &rt_loop,
                                KimAssetLoadRequest {
                                    cache_db: Arc::clone(&cache_db),
                                    kim_client: kim_client.clone(),
                                    kim_tx: kim_tx_loop.clone(),
                                    generation: Some(generation),
                                    file_stem: Some(file_stem),
                                    need_dict,
                                    need_graph,
                                    cache_only_dict: false,
                                    now_ms: clock.now_ms() as i64,
                                },
                            );
                        }
                    }
                }
                KimWorkerCommand::SyncAccount(account) => {
                    kim_state.set_account((*account).clone());
                    if kim_state.visible || kim_state.active.is_some() {
                        kim_state.publish(&tel_tx);
                    }
                }
            }
        }
    });

    kim_tx
}

#[allow(clippy::too_many_arguments)]
fn trigger_prewarm(
    rt: &tokio::runtime::Handle,
    kim_state: &mut KimRuntimeState,
    cache_db: &Arc<CacheDb>,
    kim_client: &KimClient,
    kim_tx: &mpsc::UnboundedSender<KimWorkerCommand>,
    file_stems: Vec<String>,
    cache_only_dict: bool,
    now_ms: i64,
) {
    if !kim_state.has_dict() && !kim_state.dict_in_flight {
        kim_state.dict_in_flight = true;
        spawn_kim_asset_load(
            rt,
            KimAssetLoadRequest {
                cache_db: Arc::clone(cache_db),
                kim_client: kim_client.clone(),
                kim_tx: kim_tx.clone(),
                generation: None,
                file_stem: None,
                need_dict: true,
                need_graph: false,
                cache_only_dict,
                now_ms,
            },
        );
    }
    for stem in file_stems {
        if !kim_state.has_graph(&stem) && !kim_state.graphs_in_flight.contains(&stem) {
            kim_state.graphs_in_flight.insert(stem.clone());
            spawn_kim_asset_load(
                rt,
                KimAssetLoadRequest {
                    cache_db: Arc::clone(cache_db),
                    kim_client: kim_client.clone(),
                    kim_tx: kim_tx.clone(),
                    generation: None,
                    file_stem: Some(stem),
                    need_dict: false,
                    need_graph: true,
                    cache_only_dict: false,
                    now_ms,
                },
            );
        }
    }
}

fn handle_matches_active(active_stem: &str, handle: &str) -> bool {
    handle.is_empty()
        || kim_character_for_name_or_path(handle).is_none_or(|m| {
            m.file_stem == active_stem
                || (active_stem == "Hex" && m.romance_group == Some(KimRomanceGroup::Hex))
        })
}

fn direct_neighbors(node: &warmon_domain::KimRawNode) -> impl Iterator<Item = usize> + '_ {
    node.outgoing
        .iter()
        .copied()
        .chain(node.true_nodes.iter().copied())
        .chain(node.false_nodes.iter().copied())
        .chain(node.outputs.iter().flat_map(|o| o.outgoing.iter().copied()))
}

/// True if `choice_id` is a `PlayerChoice` that can transition straight to another `PlayerChoice`
/// without crossing an NPC `DialogueNode` or `EndDialogueNode`.
fn choice_leads_directly_to_player_choice(graph: &KimDialogueGraph, choice_id: usize) -> bool {
    let Some(start) = graph.node(choice_id) else {
        return false;
    };
    if start.kind() != KimNodeKind::PlayerChoice {
        return false;
    }
    let mut visited = HashSet::new();
    let mut queue: VecDeque<(usize, usize)> = VecDeque::new();
    for next in direct_neighbors(start) {
        queue.push_back((next, 1));
    }
    while let Some((nid, depth)) = queue.pop_front() {
        if depth > 6 || !visited.insert(nid) {
            continue;
        }
        let Some(node) = graph.node(nid) else {
            continue;
        };
        match node.kind() {
            KimNodeKind::PlayerChoice => return true,
            KimNodeKind::Dialogue | KimNodeKind::End => {}
            _ => {
                for next in direct_neighbors(node) {
                    queue.push_back((next, depth + 1));
                }
            }
        }
    }
    false
}

fn node_reachable_within(
    graph: &KimDialogueGraph,
    from: usize,
    target: usize,
    max_depth: usize,
) -> bool {
    if from == target {
        return true;
    }
    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    queue.push_back((from, 0usize));
    visited.insert(from);
    while let Some((nid, depth)) = queue.pop_front() {
        if depth >= max_depth {
            continue;
        }
        let Some(node) = graph.node(nid) else {
            continue;
        };
        for next in direct_neighbors(node) {
            if next == target {
                return true;
            }
            if visited.insert(next) {
                queue.push_back((next, depth + 1));
            }
        }
    }
    false
}

/// Parameters for a background `cache.db` + `kim.browse.wf` asset fetch.
pub struct KimAssetLoadRequest {
    pub cache_db: Arc<CacheDb>,
    pub kim_client: KimClient,
    pub kim_tx: mpsc::UnboundedSender<KimWorkerCommand>,
    pub generation: Option<u64>,
    pub file_stem: Option<String>,
    pub need_dict: bool,
    pub need_graph: bool,
    pub cache_only_dict: bool,
    pub now_ms: i64,
}

/// Spawn a non-blocking task to load `en.json` and `{file_stem}Dialogue_rom.dialogue.json`
/// in parallel from `cache.db` (or `kim.browse.wf` on cache miss/expiry), parsing JSON off the
/// Tokio async worker pool via `spawn_blocking`.
pub fn spawn_kim_asset_load(rt: &tokio::runtime::Handle, req: KimAssetLoadRequest) {
    let KimAssetLoadRequest {
        cache_db,
        kim_client,
        kim_tx,
        generation,
        file_stem,
        need_dict,
        need_graph,
        cache_only_dict,
        now_ms,
    } = req;
    rt.spawn(async move {
        let dict_fut = async {
            if !need_dict {
                return Ok(None);
            }
            load_or_fetch_dict(&cache_db, &kim_client, now_ms, cache_only_dict)
                .await
                .map(|opt| opt.map(Arc::new))
        };
        let graph_fut = async {
            let Some(stem) = file_stem.as_deref() else {
                return Ok(None);
            };
            if !need_graph {
                return Ok(None);
            }
            load_or_fetch_graph(&cache_db, &kim_client, stem, now_ms)
                .await
                .map(|g| Some(Arc::new(g)))
        };

        let (dict_res, graph_res) = tokio::join!(dict_fut, graph_fut);

        let mut loaded_dict = None;
        let mut loaded_graph = None;
        let mut dict_error = None;
        let mut graph_error = None;

        match dict_res {
            Ok(d) => loaded_dict = d,
            Err(e) => dict_error = Some(format!("Failed to load KIM dictionary: {e}")),
        }
        match graph_res {
            Ok(g) => loaded_graph = g,
            Err(e) => {
                let stem = file_stem.as_deref().unwrap_or("KIM");
                graph_error = Some(format!("Failed to load {stem} KIM dialogue: {e}"));
            }
        }

        let _ = kim_tx.send(KimWorkerCommand::AssetsLoaded {
            generation,
            file_stem,
            dict_requested: need_dict,
            en_dict: loaded_dict,
            graph: loaded_graph,
            dict_error,
            graph_error,
        });
    });
}

async fn load_or_fetch_dict(
    cache_db: &Arc<CacheDb>,
    kim_client: &KimClient,
    now_ms: i64,
    cache_only: bool,
) -> Result<Option<HashMap<String, String>>, String> {
    let db = Arc::clone(cache_db);
    let cached = tokio::task::spawn_blocking(move || {
        let raw = db
            .load_cached_blob(KIM_EN_DICT_CACHE_KEY)
            .map_err(|e| e.to_string())?;
        let Some((bytes, updated_at)) = raw else {
            return Ok::<_, String>(None);
        };
        let fresh = now_ms.saturating_sub(updated_at) < KIM_CACHE_TTL_MS;
        let parsed = serde_json::from_slice::<HashMap<String, String>>(&bytes).ok();
        Ok(parsed.map(|p| (p, fresh)))
    })
    .await
    .map_err(|e| e.to_string())??;

    let stale_fallback = match cached {
        Some((parsed, true)) => return Ok(Some(parsed)),
        Some((parsed, false)) => Some(parsed),
        None => None,
    };

    if cache_only {
        return Ok(stale_fallback);
    }

    match kim_client.fetch_en_dict_raw().await {
        Ok((bytes, parsed)) => {
            let db = Arc::clone(cache_db);
            let _ = tokio::task::spawn_blocking(move || {
                db.save_cached_blob(KIM_EN_DICT_CACHE_KEY, &bytes, now_ms)
            })
            .await;
            Ok(Some(parsed))
        }
        Err(err) => {
            if let Some(fallback) = stale_fallback {
                tracing::warn!(%err, "using stale cached KIM dictionary after fetch failure");
                Ok(Some(fallback))
            } else {
                Err(err.to_string())
            }
        }
    }
}

async fn load_or_fetch_graph(
    cache_db: &Arc<CacheDb>,
    kim_client: &KimClient,
    file_stem: &str,
    now_ms: i64,
) -> Result<KimDialogueGraph, String> {
    let cache_key = kim_graph_cache_key(file_stem);
    let db = Arc::clone(cache_db);
    let key_clone = cache_key.clone();
    let stem_owned = file_stem.to_owned();
    let cached = tokio::task::spawn_blocking(move || {
        let raw = db.load_cached_blob(&key_clone).map_err(|e| e.to_string())?;
        let Some((bytes, updated_at)) = raw else {
            return Ok::<_, String>(None);
        };
        let fresh = now_ms.saturating_sub(updated_at) < KIM_CACHE_TTL_MS;
        let parsed = KimDialogueGraph::parse(&stem_owned, &bytes).ok();
        Ok(parsed.map(|p| (p, fresh)))
    })
    .await
    .map_err(|e| e.to_string())??;

    let stale_fallback = match cached {
        Some((parsed, true)) => return Ok(parsed),
        Some((parsed, false)) => Some(parsed),
        None => None,
    };

    match kim_client.fetch_dialogue_graph_raw(file_stem).await {
        Ok((bytes, parsed)) => {
            let db = Arc::clone(cache_db);
            let _ = tokio::task::spawn_blocking(move || {
                db.save_cached_blob(&cache_key, &bytes, now_ms)
            })
            .await;
            Ok(parsed)
        }
        Err(err) => {
            if let Some(fallback) = stale_fallback {
                tracing::warn!(%err, file_stem, "using stale cached KIM graph after fetch failure");
                Ok(fallback)
            } else {
                Err(err.to_string())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_state_tracks_live_convo_nodes_and_autohide_generation() {
        let inv = serde_json::json!({
            "DialogueHistory": {
                "Dialogues": [{
                    "DialogueName": "/Lotus/Types/Gameplay/1999Wf/Dialogue/KayaDialogue_rom.dialogue",
                    "Rank": 1,
                    "Chemistry": 20,
                    "Booleans": ["KayaSetKid"],
                    "QueuedDialogues": ["KayaRank1Convo2"]
                }]
            }
        });
        let mut st = KimRuntimeState::new(
            KimOptimizeMode::MaxChemistry,
            BTreeMap::new(),
            Some(&(inv, 1_000)),
        );
        assert!(st.account.is_synced());

        let fx = st.handle_telemetry_event(
            KimTelemetryEvent::DialogueStarted {
                convo_id: "KayaRank1Convo1".into(),
            },
            true,
        );
        let (gen1, stem) = fx.needs_fetch.expect("needs asset load");
        assert_eq!(stem, "Kaya");
        assert!(fx.schedule_autohide_gen.is_none());

        let raw_graph = serde_json::to_vec(&serde_json::json!([
            {"type":"/EE/Types/Engine/StartDialogueNode","Id":0,"Content":"KayaRank1Convo1","Outgoing":[1]},
            {"type":"/EE/Types/Engine/DialogueNode","Id":1,"LocTag":"n1","Outgoing":[2, 3]},
            {"type":"/EE/Types/Engine/PlayerChoiceDialogueNode","Id":2,"LocTag":"c1","Outgoing":[4]},
            {"type":"/EE/Types/Engine/PlayerChoiceDialogueNode","Id":3,"LocTag":"c2","Outgoing":[5]},
            {"type":"/EE/Types/Engine/ChemistryDialogueNode","Id":4,"ChemistryDelta":20,"Outgoing":[5]},
            {"type":"/EE/Types/Engine/EndDialogueNode","Id":5}
        ]))
        .expect("json");
        let graph = Arc::new(KimDialogueGraph::parse("Kaya", &raw_graph).expect("parse"));
        let mut dict = HashMap::new();
        dict.insert("n1".into(), "Can everybody time travel?".into());
        dict.insert("c1".into(), "Good day to you too.".into());
        dict.insert("c2".into(), "Bye. [End.]".into());

        st.apply_loaded_assets(
            Some(gen1),
            Some("Kaya".into()),
            Some(Arc::new(dict)),
            Some(graph),
            None,
        );
        let snap = st.build_overlay_state();
        assert!(snap.visible);
        let sol = snap.solution.expect("solution");
        assert_eq!(sol.best_chemistry_delta, 20);
        assert_eq!(sol.steps.len(), 1);
        assert_eq!(sol.steps[0].node_id, 2);
        assert!(!sol.steps[0].completed);

        // Node 2 clicked in-game -> step 0 marked completed.
        let _ = st.handle_telemetry_event(
            KimTelemetryEvent::NodeVisited {
                node_id: 2,
                handle: "KOLTrial_5115".into(),
            },
            true,
        );
        let snap2 = st.build_overlay_state();
        assert!(snap2.solution.expect("sol2").steps[0].completed);

        // Saving schedules auto-hide for gen1.
        let save_fx = st.handle_telemetry_event(
            KimTelemetryEvent::DialogueSaved {
                convo_id: "KayaRank1Convo1".into(),
            },
            true,
        );
        assert_eq!(save_fx.schedule_autohide_gen, Some(gen1));
        assert!(st.auto_hide_if_generation(gen1));
        assert!(!st.build_overlay_state().visible);

        // Starting another convo, alt-tabbing out/in, and closing chat mid-convo.
        let _ = st.handle_telemetry_event(
            KimTelemetryEvent::DialogueStarted {
                convo_id: "KayaRank1Convo1".into(),
            },
            true,
        );
        assert!(st.build_overlay_state().visible);

        let _ =
            st.handle_telemetry_event(KimTelemetryEvent::GameFocusChanged { focused: false }, true);
        assert!(!st.build_overlay_state().visible);

        let _ =
            st.handle_telemetry_event(KimTelemetryEvent::GameFocusChanged { focused: true }, true);
        assert!(st.build_overlay_state().visible);

        let _ = st.handle_telemetry_event(KimTelemetryEvent::DialogueClosed, true);
        assert!(!st.build_overlay_state().visible);

        // Regaining focus after chat was closed must NOT re-open the overlay.
        let _ =
            st.handle_telemetry_event(KimTelemetryEvent::GameFocusChanged { focused: true }, true);
        assert!(!st.build_overlay_state().visible);
    }

    #[test]
    fn consecutive_choices_populated_advances_chained_player_choices() {
        let mut st = KimRuntimeState::new(KimOptimizeMode::MaxChemistry, BTreeMap::new(), None);
        let raw_graph = serde_json::to_vec(&serde_json::json!([
            {"type":"/EE/Types/Engine/StartDialogueNode","Id":0,"Content":"QuincyRank3Convo2","Outgoing":[1]},
            {"type":"/EE/Types/Engine/DialogueNode","Id":1,"LocTag":"n1","Outgoing":[2]},
            {"type":"/EE/Types/Engine/PlayerChoiceDialogueNode","Id":2,"LocTag":"c1","Outgoing":[3]},
            {"type":"/EE/Types/Engine/PlayerChoiceDialogueNode","Id":3,"LocTag":"c2","Outgoing":[4]},
            {"type":"/EE/Types/Engine/PlayerChoiceDialogueNode","Id":4,"LocTag":"c3","Outgoing":[5]},
            {"type":"/EE/Types/Engine/DialogueNode","Id":5,"LocTag":"n2","Outgoing":[6]},
            {"type":"/EE/Types/Engine/EndDialogueNode","Id":6}
        ]))
        .expect("json");
        let graph = Arc::new(KimDialogueGraph::parse("Quincy", &raw_graph).expect("parse"));
        let mut dict = HashMap::new();
        dict.insert("n1".into(), "Tell me the story".into());
        dict.insert("c1".into(), "Part one".into());
        dict.insert("c2".into(), "Part two".into());
        dict.insert("c3".into(), "Part three".into());
        dict.insert("n2".into(), "Whoa.".into());

        let fx = st.handle_telemetry_event(
            KimTelemetryEvent::DialogueStarted {
                convo_id: "QuincyRank3Convo2".into(),
            },
            true,
        );
        let (gen1, _) = fx.needs_fetch.expect("needs fetch");
        st.apply_loaded_assets(
            Some(gen1),
            Some("Quincy".into()),
            Some(Arc::new(dict)),
            Some(graph),
            None,
        );

        // 1st Populating player choices: choices [2] just appeared -> stay on step 2.
        let fx1 = st.handle_telemetry_event(KimTelemetryEvent::ChoicesPopulated, true);
        assert!(!fx1.should_publish);
        let sol1 = st.build_overlay_state().solution.expect("sol1");
        assert_eq!(
            sol1.steps.iter().find(|s| !s.completed).map(|s| s.node_id),
            Some(2)
        );

        // 2nd Populating player choices (no Node line): player clicked 2 -> advance to 3!
        let fx2 = st.handle_telemetry_event(KimTelemetryEvent::ChoicesPopulated, true);
        assert!(fx2.should_publish);
        let sol2 = st.build_overlay_state().solution.expect("sol2");
        assert_eq!(
            sol2.steps.iter().find(|s| !s.completed).map(|s| s.node_id),
            Some(3)
        );

        // 3rd Populating player choices: player clicked 3 -> advance to 4!
        let fx3 = st.handle_telemetry_event(KimTelemetryEvent::ChoicesPopulated, true);
        assert!(fx3.should_publish);
        let sol3 = st.build_overlay_state().solution.expect("sol3");
        assert_eq!(
            sol3.steps.iter().find(|s| !s.completed).map(|s| s.node_id),
            Some(4)
        );

        // Confirmed Node 4 arrives -> completes step 4 cleanly.
        let fx4 = st.handle_telemetry_event(
            KimTelemetryEvent::NodeVisited {
                node_id: 4,
                handle: "Soldja1Shot1kil".into(),
            },
            true,
        );
        assert!(fx4.should_publish);
        let sol4 = st.build_overlay_state().solution.expect("sol4");
        assert!(sol4.steps.iter().all(|s| s.completed));
    }

    #[test]
    fn romance_targets_are_scoped_per_group_for_hex_and_triad() {
        let mut targets = BTreeMap::new();
        targets.insert(KimRomanceGroup::Hex, "Eleanor".to_owned());
        targets.insert(KimRomanceGroup::Triad, "Marie".to_owned());
        let st = KimRuntimeState::new(KimOptimizeMode::MaxChemistry, targets, None);

        // Both selected targets (one per group) get RomanceAndTrust + is_romance_target.
        assert_eq!(
            st.effective_policy("Eleanor", None),
            (KimOptimizeMode::RomanceAndTrust, true, false)
        );
        assert_eq!(
            st.effective_policy("Marie", None),
            (KimOptimizeMode::RomanceAndTrust, true, false)
        );
        // Other members of Hex and Triad get platonic protection (`avoid_romance = true`).
        assert_eq!(
            st.effective_policy("Arthur", None),
            (KimOptimizeMode::MaxChemistry, false, true)
        );
        assert_eq!(
            st.effective_policy("Roathe", None),
            (KimOptimizeMode::MaxChemistry, false, true)
        );
        // Non-romanceable characters (Kaya, Flare, etc.) stay plain MaxChemistry.
        assert_eq!(
            st.effective_policy("Kaya", None),
            (KimOptimizeMode::MaxChemistry, false, false)
        );
    }

    #[test]
    fn cold_cache_prewarm_miss_clears_dict_in_flight_for_subsequent_fetches() {
        let mut st = KimRuntimeState::new(KimOptimizeMode::MaxChemistry, BTreeMap::new(), None);
        st.dict_in_flight = true;

        // Simulate boot cache-only prewarm returning Ok(None) (neither dict nor error).
        st.apply_loaded_assets_with_completion(None, None, true, None, None, None, None);
        assert!(
            !st.dict_in_flight,
            "cache-only miss must clear dict_in_flight"
        );

        let fx = st.handle_telemetry_event(
            KimTelemetryEvent::DialogueStarted {
                convo_id: "ArthurRank1Convo1".into(),
            },
            true,
        );
        assert!(fx.needs_fetch.is_some());

        // Graph-only failure while dictionary is in flight must NOT clear `dict_in_flight`,
        // and a subsequent dictionary success must NOT erase the graph error!
        st.dict_in_flight = true;
        st.apply_loaded_assets_with_completion(
            None,
            Some("Arthur".into()),
            false,
            None,
            None,
            None,
            Some("graph 503".into()),
        );
        assert!(
            st.dict_in_flight,
            "graph-only error must not clear dict_in_flight"
        );

        st.apply_loaded_assets_with_completion(
            None,
            None,
            true,
            Some(Arc::new(HashMap::new())),
            None,
            None,
            None,
        );
        assert!(!st.dict_in_flight);
        let ov = st.build_overlay_state();
        let sol = ov.solution.expect("solution present");
        assert!(
            !sol.loading,
            "must surface graph error instead of loading forever"
        );
        assert_eq!(sol.error.as_deref(), Some("graph 503"));
    }

    #[test]
    fn active_conversation_counter_effects_are_not_double_counted_before_save() {
        let json = serde_json::json!([
            {"type": "/EE/Types/Engine/StartDialogueNode", "Id": 0, "Content": "ArthurRank1Convo1", "Outgoing": [1]},
            {"type": "/EE/Types/Engine/IncCounterDialogueNode", "Id": 1, "Content": "Trust 1", "Outgoing": [2]},
            {
                "type": "/EE/Types/Engine/CheckCounterDialogueNode",
                "Id": 2,
                "CounterName": "Trust",
                "Outputs": [
                    {"Expression": "Trust >= 2", "CompareOperators": [4], "Values": [2], "Outgoing": [3]},
                    {"Expression": "false", "Outgoing": [4]}
                ]
            },
            {"type": "/EE/Types/Engine/PlayerChoiceDialogueNode", "Id": 3, "LocTag": "hi", "Outgoing": [5]},
            {"type": "/EE/Types/Engine/PlayerChoiceDialogueNode", "Id": 4, "LocTag": "lo", "Outgoing": [5]},
            {"type": "/EE/Types/Engine/EndDialogueNode", "Id": 5}
        ]);
        let graph = Arc::new(
            KimDialogueGraph::parse("Arthur", &serde_json::to_vec(&json).expect("json"))
                .expect("parse"),
        );
        let mut dict = HashMap::new();
        dict.insert("hi".into(), "High".into());
        dict.insert("lo".into(), "Low".into());

        let mut st = KimRuntimeState::new(KimOptimizeMode::MaxChemistry, BTreeMap::new(), None);
        let fx = st.handle_telemetry_event(
            KimTelemetryEvent::DialogueStarted {
                convo_id: "ArthurRank1Convo1".into(),
            },
            true,
        );
        let (gen1, _) = fx.needs_fetch.expect("fetch");
        st.apply_loaded_assets(
            Some(gen1),
            Some("Arthur".into()),
            Some(Arc::new(dict)),
            Some(graph),
            None,
        );

        let _ = st.handle_telemetry_event(
            KimTelemetryEvent::NodeVisited {
                node_id: 1,
                handle: "BroadsWord".into(),
            },
            true,
        );
        // Trust = 0 + 1 = 1 (< 2) => must choose Low (4), NOT High (3) from double counting!
        let sol = st.build_overlay_state().solution.expect("solution");
        assert_eq!(sol.steps.first().map(|s| s.node_id), Some(4));
        assert!(st.session_counter_deltas.is_empty());

        // Saving the conversation commits Trust +1 to session_counter_deltas once,
        // and the completed overlay solution must STILL not double-count Trust!
        let _ = st.handle_telemetry_event(
            KimTelemetryEvent::DialogueSaved {
                convo_id: "ArthurRank1Convo1".into(),
            },
            true,
        );
        assert_eq!(st.session_counter_deltas.get("Trust").copied(), Some(1));
        let sol_after_save = st
            .build_overlay_state()
            .solution
            .expect("solution after save");
        assert!(sol_after_save.completed);
        assert_eq!(
            sol_after_save.steps.first().map(|s| s.node_id),
            Some(4),
            "completed overlay must keep Low branch instead of double-counting saved deltas"
        );
    }

    #[test]
    fn hex_group_chat_tracks_nodes_from_individual_member_handles() {
        let json = serde_json::json!([
            {"type": "/EE/Types/Engine/StartDialogueNode", "Id": 306, "Content": "HexMinVelConvo1", "Outgoing": [307]},
            {"type": "/EE/Types/Engine/DialogueNode", "Id": 307, "Outgoing": [318]},
            {"type": "/EE/Types/Engine/PlayerChoiceDialogueNode", "Id": 318, "LocTag": "c1", "Outgoing": [320]},
            {"type": "/EE/Types/Engine/DialogueNode", "Id": 320, "Outgoing": [322]},
            {"type": "/EE/Types/Engine/PlayerChoiceDialogueNode", "Id": 322, "LocTag": "c2", "Outgoing": [325]},
            {"type": "/EE/Types/Engine/EndDialogueNode", "Id": 325}
        ]);
        let graph = Arc::new(
            KimDialogueGraph::parse("Hex", &serde_json::to_vec(&json).expect("json"))
                .expect("parse"),
        );
        let mut dict = HashMap::new();
        dict.insert("c1".into(), "First choice".into());
        dict.insert("c2".into(), "Second choice".into());

        let mut st = KimRuntimeState::new(KimOptimizeMode::MaxChemistry, BTreeMap::new(), None);
        let fx = st.handle_telemetry_event(
            KimTelemetryEvent::DialogueStarted {
                convo_id: "HexMinVelConvo1".into(),
            },
            true,
        );
        let (gen1, stem) = fx.needs_fetch.expect("fetch");
        assert_eq!(stem, "Hex");
        st.apply_loaded_assets(
            Some(gen1),
            Some("Hex".into()),
            Some(Arc::new(dict)),
            Some(graph),
            None,
        );

        let fx_node1 = st.handle_telemetry_event(
            KimTelemetryEvent::NodeVisited {
                node_id: 307,
                handle: "Salem".into(),
            },
            true,
        );
        assert!(
            fx_node1.should_publish,
            "Hex group chat must accept member handle 'Salem'"
        );

        let fx_node2 = st.handle_telemetry_event(
            KimTelemetryEvent::NodeVisited {
                node_id: 318,
                handle: "H16h V0l7463".into(),
            },
            true,
        );
        assert!(
            fx_node2.should_publish,
            "Hex group chat must accept member handle 'H16h V0l7463'"
        );
        let sol = st.build_overlay_state().solution.expect("solution");
        assert_eq!(sol.current_node_id, Some(318));
        assert!(
            sol.steps[0].completed,
            "first choice (318) must be marked completed once visited"
        );
        assert_eq!(sol.steps[1].node_id, 322);
        assert!(!sol.steps[1].completed);

        // Observed live Amir handle `H16h V0l7463` (with lowercase 'l') resolves cleanly to Jabir.
        assert_eq!(
            kim_character_for_name_or_path("H16h V0l7463").map(|m| m.file_stem),
            Some("Jabir")
        );

        // Non-Hex characters (e.g. Roathe from Devil's Triad) must be rejected in Hex group chat.
        let fx_unrelated = st.handle_telemetry_event(
            KimTelemetryEvent::NodeVisited {
                node_id: 322,
                handle: "Roathe".into(),
            },
            true,
        );
        assert!(
            !fx_unrelated.should_publish,
            "Hex group chat must reject non-Hex handle 'Roathe'"
        );

        // 1-on-1 chats must still reject mismatched Hex members.
        let _ = st.handle_telemetry_event(
            KimTelemetryEvent::DialogueStarted {
                convo_id: "ArthurRank3Convo3".into(),
            },
            true,
        );
        let fx_mismatch = st.handle_telemetry_event(
            KimTelemetryEvent::NodeVisited {
                node_id: 100,
                handle: "Salem".into(),
            },
            true,
        );
        assert!(
            !fx_mismatch.should_publish,
            "1-on-1 Arthur chat must reject Eleanor's handle 'Salem'"
        );
    }

    #[test]
    fn bootstrap_recovery_preserves_chained_choices_with_delayed_assets_and_unfocused_state() {
        let json = serde_json::json!([
            {"type": "/EE/Types/Engine/StartDialogueNode", "Id": 0, "Content": "QuincyRank3Convo4", "Outgoing": [1]},
            {"type": "/EE/Types/Engine/DialogueNode", "Id": 1, "Outgoing": [2]},
            {"type": "/EE/Types/Engine/PlayerChoiceDialogueNode", "Id": 2, "LocTag": "c1", "Outgoing": [3]},
            {"type": "/EE/Types/Engine/PlayerChoiceDialogueNode", "Id": 3, "LocTag": "c2", "Outgoing": [4]},
            {"type": "/EE/Types/Engine/PlayerChoiceDialogueNode", "Id": 4, "LocTag": "c3", "Outgoing": [5]},
            {"type": "/EE/Types/Engine/EndDialogueNode", "Id": 5}
        ]);
        let graph = Arc::new(
            KimDialogueGraph::parse("Quincy", &serde_json::to_vec(&json).expect("json"))
                .expect("parse"),
        );
        let mut dict = HashMap::new();
        dict.insert("c1".into(), "Step 1".into());
        dict.insert("c2".into(), "Step 2".into());
        dict.insert("c3".into(), "Step 3".into());
        let dict = Arc::new(dict);

        // 1. Live reference: start -> node 1 -> 3 consecutive `ChoicesPopulated` (advances past 2 and 3).
        let mut live = KimRuntimeState::new(KimOptimizeMode::MaxChemistry, BTreeMap::new(), None);
        let _ = live.handle_telemetry_event(
            KimTelemetryEvent::DialogueStarted {
                convo_id: "QuincyRank3Convo4".into(),
            },
            true,
        );
        live.apply_loaded_assets(
            Some(1),
            Some("Quincy".into()),
            Some(Arc::clone(&dict)),
            Some(Arc::clone(&graph)),
            None,
        );
        let _ = live.handle_telemetry_event(
            KimTelemetryEvent::NodeVisited {
                node_id: 1,
                handle: "Soldja1Shot1kil".into(),
            },
            true,
        );
        for _ in 0..3 {
            let _ = live.handle_telemetry_event(KimTelemetryEvent::ChoicesPopulated, true);
        }
        let live_sol = live.build_overlay_state().solution.expect("live sol");

        // 2. Bootstrap recovery with delayed assets + unfocused game state.
        let mut boot = KimRuntimeState::new(KimOptimizeMode::MaxChemistry, BTreeMap::new(), None);
        let fx = boot.handle_telemetry_event(
            KimTelemetryEvent::SessionRecovered(warmon_domain::BootstrapKimSession {
                convo_id: "QuincyRank3Convo4".into(),
                started_stamp: Some("100.000".into()),
                started_uptime_ms: Some(100_000),
                last_uptime_ms: Some(105_000),
                visited_nodes: vec![warmon_domain::BootstrapKimNode {
                    node_id: 1,
                    handle: "Soldja1Shot1kil".into(),
                    log_stamp: Some("101.000".into()),
                }],
                choices_populated_since_node: 3,
                game_focused: false,
            }),
            true,
        );
        assert!(fx.needs_fetch.is_some());
        assert!(
            !boot.build_overlay_state().visible,
            "unfocused bootstrap recovery must not flash visible=true"
        );

        // Assets arrive later -> pending chained choices must drain and match live solution!
        boot.apply_loaded_assets(
            Some(1),
            Some("Quincy".into()),
            Some(dict),
            Some(graph),
            None,
        );
        let boot_sol = boot.build_overlay_state().solution.expect("boot sol");
        assert_eq!(
            boot_sol
                .steps
                .iter()
                .map(|s| (s.node_id, s.completed))
                .collect::<Vec<_>>(),
            live_sol
                .steps
                .iter()
                .map(|s| (s.node_id, s.completed))
                .collect::<Vec<_>>(),
            "bootstrap chained choices after delayed asset load must match live progression"
        );
        // Regaining focus displays the recovered session immediately.
        let _ = boot
            .handle_telemetry_event(KimTelemetryEvent::GameFocusChanged { focused: true }, true);
        assert!(boot.build_overlay_state().visible);
    }
}
