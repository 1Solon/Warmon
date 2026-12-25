//! Pure Warframe 1999 / The Old Peace KIM dialogue graph solver and `DialogueHistory` state.
//!
//! Zero IO, zero async, zero OS dependencies. Consumes `kim.browse.wf` dialogue JSON graphs,
//! `en.json` localization strings, player `DialogueHistory` booleans/counters from inventory sync,
//! and live `EE.log` node progression to produce deterministic optimal choice walkthroughs.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Optimization objective for KIM dialogue path selection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KimOptimizeMode {
    /// Maximize total Chemistry delta; prefer non-dead-end flag-setting routes on ties.
    #[default]
    MaxChemistry,
    /// Maximize Chemistry and break ties strongly toward romance, trust, and repair flags.
    RomanceAndTrust,
}

impl KimOptimizeMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::MaxChemistry => "Max Chemistry",
            Self::RomanceAndTrust => "Romance & Trust",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::MaxChemistry => "Max Chem",
            Self::RomanceAndTrust => "Romance",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::MaxChemistry => Self::RomanceAndTrust,
            Self::RomanceAndTrust => Self::MaxChemistry,
        }
    }
}

/// Independent Warframe KIM romance groups — you may romance one Protoframe per group concurrently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KimRomanceGroup {
    /// Warframe 1999 — The Hex (Arthur, Aoi, Eleanor, Amir, Quincy, Lettie).
    Hex,
    /// The Old Peace — Devil's Triad (Marie, Roathe, Lyon).
    Triad,
}

impl KimRomanceGroup {
    pub const ALL: [Self; 2] = [Self::Hex, Self::Triad];

    pub fn label(self) -> &'static str {
        match self {
            Self::Hex => "The Hex (1999)",
            Self::Triad => "Devil's Triad (Old Peace)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Hex => "Hex",
            Self::Triad => "Triad",
        }
    }
}

/// Metadata for a known KIM dialogue graph hosted on `kim.browse.wf`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KimCharacterMeta {
    /// File stem used in `https://kim.browse.wf/data/{file_stem}Dialogue_rom.dialogue.json`.
    pub file_stem: &'static str,
    /// Human-readable display name.
    pub display_name: &'static str,
    /// In-game KIM handle.
    pub handle: &'static str,
    /// Romance exclusivity group (`Some(Hex)` or `Some(Triad)`), or `None` if non-romanceable.
    pub romance_group: Option<KimRomanceGroup>,
    /// Conversation ID prefixes belonging to this dialogue graph (case-insensitive).
    pub convo_prefixes: &'static [&'static str],
    /// Known aliases (character name, handle, internal names; alphanumeric lowercase).
    pub aliases: &'static [&'static str],
}

pub const KIM_CHARACTERS: &[KimCharacterMeta] = &[
    KimCharacterMeta {
        file_stem: "Arthur",
        display_name: "Arthur",
        handle: "BroadsWord",
        romance_group: Some(KimRomanceGroup::Hex),
        convo_prefixes: &["arthur"],
        aliases: &["arthur", "broadsword"],
    },
    KimCharacterMeta {
        file_stem: "Aoi",
        display_name: "Aoi",
        handle: "xX GLIMMER Xx",
        romance_group: Some(KimRomanceGroup::Hex),
        convo_prefixes: &["aoi"],
        aliases: &["aoi", "xxglimmerxx", "xglimmerx", "xglimmex"],
    },
    KimCharacterMeta {
        file_stem: "Eleanor",
        display_name: "Eleanor",
        handle: "Salem",
        romance_group: Some(KimRomanceGroup::Hex),
        convo_prefixes: &["eleanor"],
        aliases: &["eleanor", "salem"],
    },
    KimCharacterMeta {
        file_stem: "Jabir",
        display_name: "Amir",
        handle: "H16h V0I7463",
        romance_group: Some(KimRomanceGroup::Hex),
        convo_prefixes: &["amir", "jabir"],
        aliases: &["amir", "jabir", "h16hv0i7463", "h16hv0l7463", "amirprot"],
    },
    KimCharacterMeta {
        file_stem: "Quincy",
        display_name: "Quincy",
        handle: "Soldja1Shot1kil",
        romance_group: Some(KimRomanceGroup::Hex),
        convo_prefixes: &["quincy"],
        aliases: &["quincy", "soldja1shot1kil", "soldja"],
    },
    KimCharacterMeta {
        file_stem: "Lettie",
        display_name: "Lettie",
        handle: "Belladonna ~(@",
        romance_group: Some(KimRomanceGroup::Hex),
        convo_prefixes: &["lettie"],
        aliases: &["lettie", "belladonna", "belladona"],
    },
    KimCharacterMeta {
        file_stem: "Flare",
        display_name: "Flare",
        handle: "Liminus_Star",
        romance_group: None,
        convo_prefixes: &["flare"],
        aliases: &["flare", "liminusstar", "liminus"],
    },
    KimCharacterMeta {
        file_stem: "Kaya",
        display_name: "Kaya",
        handle: "KOLTrial_5115",
        romance_group: None,
        convo_prefixes: &["kaya"],
        aliases: &["kaya", "koltrial5115", "koltrial"],
    },
    KimCharacterMeta {
        file_stem: "MinervaVelemir",
        display_name: "Minerva & Velimir",
        handle: "MomToxicated / PapaPolar",
        romance_group: None,
        convo_prefixes: &["minvel", "minerva", "velimir", "melimir"],
        aliases: &[
            "minervavelemir",
            "minerva",
            "velimir",
            "melimir",
            "momtoxicated",
            "papapolar",
            "minvel",
        ],
    },
    KimCharacterMeta {
        file_stem: "Marie",
        display_name: "Marie",
        handle: "Marie",
        romance_group: Some(KimRomanceGroup::Triad),
        convo_prefixes: &["marie"],
        aliases: &["marie"],
    },
    KimCharacterMeta {
        file_stem: "Roathe",
        display_name: "Roathe",
        handle: "Roathe",
        romance_group: Some(KimRomanceGroup::Triad),
        convo_prefixes: &["roathe"],
        aliases: &["roathe"],
    },
    KimCharacterMeta {
        file_stem: "Lyon",
        display_name: "Lyon",
        handle: "Lyon",
        romance_group: Some(KimRomanceGroup::Triad),
        convo_prefixes: &["lyon"],
        aliases: &["lyon"],
    },
    KimCharacterMeta {
        file_stem: "Loid",
        display_name: "Loid",
        handle: "Loid",
        romance_group: None,
        convo_prefixes: &["loid"],
        aliases: &["loid"],
    },
    KimCharacterMeta {
        file_stem: "Hex",
        display_name: "The Hex",
        handle: "Hex Group Chat",
        romance_group: None,
        convo_prefixes: &["hex"],
        aliases: &["hex", "thehex"],
    },
];

fn alnum_lower(input: &str) -> String {
    input
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Resolve a `KimCharacterMeta` from a conversation ID like `"AmirRank3Convo2"` or `"MinVelRank1Convo1"`.
pub fn kim_character_for_convo_id(convo_id: &str) -> Option<&'static KimCharacterMeta> {
    let lower = convo_id.trim().to_ascii_lowercase();
    KIM_CHARACTERS.iter().find(|meta| {
        meta.convo_prefixes
            .iter()
            .any(|prefix| lower.starts_with(prefix))
    })
}

/// Resolve a `KimCharacterMeta` from an in-game handle, name, or `DialogueName` path.
pub fn kim_character_for_name_or_path(raw: &str) -> Option<&'static KimCharacterMeta> {
    let trimmed = raw.trim();
    if let Some(stem) = extract_file_stem_from_dialogue_path(trimmed)
        && let Some(meta) = KIM_CHARACTERS
            .iter()
            .find(|m| m.file_stem.eq_ignore_ascii_case(stem))
    {
        return Some(meta);
    }
    let key = alnum_lower(trimmed);
    if key.is_empty() {
        return None;
    }
    if let Some(exact) = KIM_CHARACTERS
        .iter()
        .find(|m| m.file_stem.eq_ignore_ascii_case(&key) || m.aliases.iter().any(|a| *a == key))
    {
        return Some(exact);
    }
    KIM_CHARACTERS.iter().find(|m| {
        m.aliases
            .iter()
            .any(|a| key.starts_with(a) || a.starts_with(&key))
    })
}

/// Extract the `kim.browse.wf` file stem from a Warframe `DialogueName` path, e.g.
/// `"/Lotus/Types/Gameplay/1999Wf/Dialogue/JabirDialogue_rom.dialogue"` -> `"Jabir"`.
pub fn extract_file_stem_from_dialogue_path(path: &str) -> Option<&str> {
    let tail = path.rsplit('/').next()?;
    tail.strip_suffix("Dialogue_rom.dialogue")
        .or_else(|| tail.strip_suffix("Dialogue_rom.dialogue.json"))
        .or_else(|| tail.strip_suffix("Dialogue.dialogue"))
}

// ============================================================================
// 1. Account KIM State from Warframe `inventory.json` (`DialogueHistory`)
// ============================================================================

/// Per-character KIM progress synced from `inventory.json` -> `DialogueHistory.Dialogues[]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KimCharacterAccountState {
    pub file_stem: String,
    pub dialogue_name: String,
    pub rank: i32,
    pub chemistry: i32,
    pub booleans: BTreeSet<String>,
    pub counters: BTreeMap<String, i32>,
    pub queued_dialogues: Vec<String>,
    pub completed_ids: BTreeSet<String>,
    pub available_date_ms: Option<i64>,
    pub available_gift_date_ms: Option<i64>,
    pub bounty_chem_expiry_ms: Option<i64>,
}

/// Full player KIM account state extracted from Warframe's raw inventory JSON.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KimAccountState {
    pub year_iteration: Option<i32>,
    /// Keyed by `file_stem` (e.g. `"Arthur"`, `"Jabir"`, `"MinervaVelemir"`).
    pub characters: BTreeMap<String, KimCharacterAccountState>,
    /// Union of all set KIM booleans across all characters (handles cross-character checks like `ArthurDating` in Eleanor's graph).
    pub all_booleans: BTreeSet<String>,
}

impl KimAccountState {
    pub fn is_synced(&self) -> bool {
        !self.characters.is_empty()
    }

    pub fn character(&self, file_stem: &str) -> Option<&KimCharacterAccountState> {
        self.characters.get(file_stem)
    }

    /// Return all known boolean flags for a character (combining character-local and cross-character flags).
    pub fn booleans_for(&self, file_stem: &str) -> BTreeSet<String> {
        let mut out = self.all_booleans.clone();
        if let Some(ch) = self.characters.get(file_stem) {
            out.extend(ch.booleans.iter().cloned());
        }
        out
    }

    /// Return known counters for a character.
    pub fn counters_for(&self, file_stem: &str) -> BTreeMap<String, i32> {
        self.characters
            .get(file_stem)
            .map_or_default(|c| c.counters.clone())
    }

    /// Pick a good queued or recently completed conversation ID for preview/testing.
    pub fn sample_convo_id(&self) -> Option<(String, String)> {
        for (stem, ch) in &self.characters {
            if let Some(q) = ch.queued_dialogues.first()
                && kim_character_for_convo_id(q).is_some()
            {
                return Some((stem.clone(), q.clone()));
            }
        }
        for (stem, ch) in &self.characters {
            if let Some(c) = ch.completed_ids.iter().next_back()
                && kim_character_for_convo_id(c).is_some()
            {
                return Some((stem.clone(), c.clone()));
            }
        }
        None
    }
}

fn parse_mongo_date_ms(val: Option<&Value>) -> Option<i64> {
    let v = val?;
    if let Some(n) = v.as_i64() {
        return Some(n);
    }
    let inner = v.get("$date")?;
    if let Some(n) = inner.as_i64() {
        return Some(n);
    }
    inner
        .get("$numberLong")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<i64>().ok())
}

fn parse_counters(val: Option<&Value>) -> BTreeMap<String, i32> {
    let mut out = BTreeMap::new();
    let Some(arr) = val.and_then(Value::as_array) else {
        return out;
    };
    for item in arr {
        if let Some(s) = item.as_str() {
            let mut parts = s.rsplitn(2, char::is_whitespace);
            if let (Some(num_str), Some(name)) = (parts.next(), parts.next())
                && let Ok(n) = num_str.trim().parse::<i32>()
            {
                out.insert(name.trim().to_owned(), n);
            }
        } else if let Some(obj) = item.as_object()
            && let Some(name) = obj
                .get("Name")
                .or_else(|| obj.get("Key"))
                .and_then(Value::as_str)
            && let Some(val) = obj
                .get("Value")
                .or_else(|| obj.get("Count"))
                .and_then(Value::as_i64)
        {
            out.insert(name.to_owned(), val as i32);
        }
    }
    out
}

/// Extract `KimAccountState` from a raw Warframe `inventory.json` `serde_json::Value`.
pub fn extract_kim_account_state(raw_inv: &Value) -> KimAccountState {
    let mut state = KimAccountState::default();
    let Some(dh) = raw_inv.get("DialogueHistory") else {
        return state;
    };
    state.year_iteration = dh
        .get("YearIteration")
        .and_then(Value::as_i64)
        .map(|n| n as i32);

    let Some(dialogues) = dh.get("Dialogues").and_then(Value::as_array) else {
        return state;
    };

    for entry in dialogues {
        let Some(dialogue_name) = entry.get("DialogueName").and_then(Value::as_str) else {
            continue;
        };
        let Some(file_stem) = extract_file_stem_from_dialogue_path(dialogue_name) else {
            continue;
        };

        let mut booleans = BTreeSet::new();
        if let Some(arr) = entry.get("Booleans").and_then(Value::as_array) {
            for b in arr.iter().filter_map(Value::as_str) {
                if !b.is_empty() {
                    booleans.insert(b.to_owned());
                    state.all_booleans.insert(b.to_owned());
                }
            }
        }

        let queued_dialogues = entry
            .get("QueuedDialogues")
            .and_then(Value::as_array)
            .map_or_default(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(ToOwned::to_owned)
                    .collect()
            });

        let mut completed_ids = BTreeSet::new();
        if let Some(arr) = entry.get("Completed").and_then(Value::as_array) {
            for item in arr {
                if let Some(id) = item.get("Id").and_then(Value::as_str) {
                    completed_ids.insert(id.to_owned());
                }
            }
        }

        let char_state = KimCharacterAccountState {
            file_stem: file_stem.to_owned(),
            dialogue_name: dialogue_name.to_owned(),
            rank: entry.get("Rank").and_then(Value::as_i64).unwrap_or(0) as i32,
            chemistry: entry.get("Chemistry").and_then(Value::as_i64).unwrap_or(0) as i32,
            booleans,
            counters: parse_counters(entry.get("Counters")),
            queued_dialogues,
            completed_ids,
            available_date_ms: parse_mongo_date_ms(entry.get("AvailableDate")),
            available_gift_date_ms: parse_mongo_date_ms(entry.get("AvailableGiftDate")),
            bounty_chem_expiry_ms: parse_mongo_date_ms(entry.get("BountyChemExpiry")),
        };
        state.characters.insert(file_stem.to_owned(), char_state);
    }

    state
}

// ============================================================================
// 2. `kim.browse.wf` Dialogue Graph Model
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KimNodeKind {
    Start,
    End,
    Dialogue,
    PlayerChoice,
    Chemistry,
    SetBoolean,
    ResetBoolean,
    CheckBoolean,
    CheckBooleanScript,
    CheckMultiBoolean,
    CheckCounter,
    IncCounter,
    Other,
}

#[derive(Debug, Clone, Deserialize)]
pub struct KimMultiOutput {
    #[serde(rename = "Expression", default)]
    pub expression: String,
    #[serde(rename = "Outgoing", default)]
    pub outgoing: Vec<usize>,
    #[serde(rename = "Values", default)]
    pub values: Vec<i32>,
    #[serde(rename = "CompareOperators", default)]
    pub compare_operators: Vec<i32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct KimScriptRef {
    #[serde(rename = "Script", default)]
    pub script: String,
    #[serde(rename = "Function", default)]
    pub function: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct KimRawNode {
    #[serde(rename = "type", default)]
    pub node_type: String,
    #[serde(rename = "Id")]
    pub id: Option<usize>,
    #[serde(rename = "Content")]
    pub content: Option<String>,
    #[serde(rename = "CounterName")]
    pub counter_name: Option<String>,
    #[serde(rename = "LocTag")]
    pub loc_tag: Option<String>,
    #[serde(rename = "ChemistryDelta", default)]
    pub chemistry_delta: i32,
    #[serde(rename = "Outgoing", default)]
    pub outgoing: Vec<usize>,
    #[serde(rename = "TrueNodes", default)]
    pub true_nodes: Vec<usize>,
    #[serde(rename = "FalseNodes", default)]
    pub false_nodes: Vec<usize>,
    #[serde(rename = "Outputs", default)]
    pub outputs: Vec<KimMultiOutput>,
    #[serde(rename = "Script")]
    pub script: Option<KimScriptRef>,
}

impl KimRawNode {
    pub fn kind(&self) -> KimNodeKind {
        match self.node_type.rsplit('/').next().unwrap_or("") {
            "StartDialogueNode" => KimNodeKind::Start,
            "EndDialogueNode" => KimNodeKind::End,
            "DialogueNode" => KimNodeKind::Dialogue,
            "PlayerChoiceDialogueNode" => KimNodeKind::PlayerChoice,
            "ChemistryDialogueNode" => KimNodeKind::Chemistry,
            "SetBooleanDialogueNode" => KimNodeKind::SetBoolean,
            "ResetBooleanDialogueNode" => KimNodeKind::ResetBoolean,
            "CheckBooleanDialogueNode" => KimNodeKind::CheckBoolean,
            "CheckBooleanScriptDialogueNode" => KimNodeKind::CheckBooleanScript,
            "CheckMultiBooleanDialogueNode" => KimNodeKind::CheckMultiBoolean,
            "CheckCounterDialogueNode" => KimNodeKind::CheckCounter,
            "IncCounterDialogueNode" => KimNodeKind::IncCounter,
            _ => KimNodeKind::Other,
        }
    }

    /// Flag or script label checked by a conditional node.
    pub fn script_flag_label(&self) -> Option<String> {
        if let Some(c) = self.content.as_deref()
            && !c.trim().is_empty()
        {
            return Some(c.trim().to_owned());
        }
        if let Some(s) = &self.script
            && !s.function.trim().is_empty()
        {
            return Some(s.function.trim().to_owned());
        }
        None
    }
}

/// Parsed KIM dialogue graph indexed by node ID and `StartDialogueNode` conversation ID.
#[derive(Debug, Clone)]
pub struct KimDialogueGraph {
    pub file_stem: String,
    pub nodes: Vec<KimRawNode>,
    pub id_to_idx: HashMap<usize, usize>,
    pub starts_by_convo_id: HashMap<String, usize>,
}

/// Upper bound on parsed KIM dialogue nodes per graph to prevent memory exhaustion on malformed upstream JSON.
pub const MAX_KIM_GRAPH_NODES: usize = 16_384;
/// Upper bound on recursion depth during KIM DAG traversal.
const MAX_SOLVER_DEPTH: usize = 256;
/// Upper bound on evaluated `(node, state)` evaluations per solve call.
const MAX_SOLVER_STATES: usize = 25_000;

impl KimDialogueGraph {
    pub fn parse(file_stem: impl Into<String>, raw_json: &[u8]) -> Result<Self, serde_json::Error> {
        let nodes: Vec<KimRawNode> = serde_json::from_slice(raw_json)?;
        if nodes.len() > MAX_KIM_GRAPH_NODES {
            return Err(serde::de::Error::custom(format!(
                "KIM dialogue graph exceeds maximum node limit ({} > {MAX_KIM_GRAPH_NODES})",
                nodes.len()
            )));
        }
        let mut id_to_idx = HashMap::with_capacity(nodes.len());
        let mut starts_by_convo_id = HashMap::new();
        for (idx, n) in nodes.iter().enumerate() {
            let nid = n.id.unwrap_or(idx);
            id_to_idx.entry(nid).or_insert(idx);
            if n.kind() == KimNodeKind::Start
                && let Some(content) = n.content.as_deref()
                && !content.is_empty()
            {
                starts_by_convo_id.insert(content.to_owned(), nid);
            }
        }
        Ok(Self {
            file_stem: file_stem.into(),
            nodes,
            id_to_idx,
            starts_by_convo_id,
        })
    }

    pub fn node(&self, node_id: usize) -> Option<&KimRawNode> {
        if self.id_to_idx.is_empty() {
            self.nodes.get(node_id)
        } else {
            self.id_to_idx
                .get(&node_id)
                .and_then(|&idx| self.nodes.get(idx))
        }
    }

    pub fn start_node_for(&self, convo_id: &str) -> Option<usize> {
        self.starts_by_convo_id.get(convo_id).copied().or_else(|| {
            self.starts_by_convo_id
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(convo_id))
                .map(|(_, &v)| v)
        })
    }

    pub fn text_for(&self, node_id: usize, loc: &HashMap<String, String>) -> String {
        let Some(node) = self.node(node_id) else {
            return String::new();
        };
        let Some(tag) = node.loc_tag.as_deref() else {
            return String::new();
        };
        loc.get(tag).map_or_default(|s| normalize_kim_text(s))
    }
}

/// Normalize KIM dialogue text (newlines, `<LINE_SEPARATOR>`, repeated whitespace).
pub fn normalize_kim_text(raw: &str) -> String {
    let cleaned = raw
        .replace("\\r\\n", " ")
        .replace("\r\n", " ")
        .replace('\n', " ")
        .replace("<LINE_SEPARATOR>", " ");
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ============================================================================
// 3. Solution Snapshot & Pure Memoized DAG Solver
// ============================================================================

/// An alternate choice that ties the optimal choice on score at a decision point.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KimAlternativeChoice {
    pub node_id: usize,
    pub text: String,
    pub sets_flags: Vec<String>,
}

/// A strictly worse sibling choice to avoid at a decision point.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KimTrapChoice {
    pub node_id: usize,
    pub text: String,
    pub chemistry_loss: i32,
    pub ends_early: bool,
    #[serde(default)]
    pub locks_out_romance: bool,
}

/// One player choice step along the recommended KIM walkthrough.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KimChoiceStep {
    pub node_id: usize,
    pub text: String,
    pub chemistry_gain: i32,
    pub sets_flags: Vec<String>,
    pub resets_flags: Vec<String>,
    pub alternatives: Vec<KimAlternativeChoice>,
    pub traps: Vec<KimTrapChoice>,
    pub completed: bool,
}

/// Complete live solution rendered in the KIM Guide overlay.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KimGuideSolution {
    pub character_name: String,
    pub file_stem: String,
    pub handle: String,
    pub convo_id: String,
    pub current_node_id: Option<usize>,
    pub rank: Option<i32>,
    pub current_chemistry: Option<i32>,
    pub account_flags_synced: bool,
    pub mode: KimOptimizeMode,
    /// True when this character is the user's selected Romance Target in Settings.
    pub is_romance_target: bool,
    /// True when the user selected a *different* Romance Target, so dating flags are avoided here.
    pub avoid_romance: bool,
    pub best_chemistry_delta: i32,
    pub current_npc_line: Option<String>,
    pub steps: Vec<KimChoiceStep>,
    pub flags_set: Vec<String>,
    pub flags_reset: Vec<String>,
    pub active_flags_used: Vec<String>,
    pub assumed_flags: Vec<String>,
    pub flag_overrides: BTreeMap<String, bool>,
    pub completed: bool,
    pub is_preview: bool,
    pub loading: bool,
    pub error: Option<String>,
}

/// Inputs to the pure KIM DAG solver.
pub struct KimSolveInput<'a> {
    pub graph: &'a KimDialogueGraph,
    pub loc: &'a HashMap<String, String>,
    pub convo_id: &'a str,
    pub account_state: Option<&'a KimAccountState>,
    /// Nodes visited in order during the active conversation (`EE.log`).
    pub visited_nodes: &'a [usize],
    /// Session-accumulated boolean deltas from earlier convos in the same game session.
    pub session_flag_deltas: &'a BTreeMap<String, bool>,
    /// Session-accumulated counter deltas from earlier convos in the same game session.
    pub session_counter_deltas: &'a BTreeMap<String, i32>,
    /// Manual user overrides toggled in the overlay UI.
    pub flag_overrides: &'a BTreeMap<String, bool>,
    pub mode: KimOptimizeMode,
    /// True when this character is the user's selected Romance Target.
    pub is_romance_target: bool,
    /// True when a *different* character is the user's selected Romance Target (keep this chat platonic).
    pub avoid_romance: bool,
    pub completed: bool,
    pub is_preview: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SolverKey {
    node_id: usize,
    flag_deltas: Vec<(String, bool)>,
    counter_deltas: Vec<(String, i32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BranchEval {
    chemistry: i32,
    /// Positive milestone score for dating/flirt/romance flags on this character.
    romance_milestone: i32,
    /// Count of romance lockout flags (`*NoDate`, `*NoFlirt`, `*FlirtNo`, resetting `*Dating`/`IsDating`).
    romance_lockouts: i32,
    /// Count of dating-initiation flags (`IsDating`, `*Dating`, `*WillDate`) for platonic protection.
    dating_initiations: i32,
    /// Secondary trust/warmth heuristic score.
    trust_score: i32,
    flag_bonus: i32,
    ends_cleanly: bool,
    /// Ordered node IDs on the optimal path starting at this node.
    path: Vec<usize>,
    /// Flags actively read as true from account/session/overrides along the winning path.
    active_flags_used: Vec<String>,
    /// Unset/script flags assumed false along the winning path.
    assumed_flags: Vec<String>,
}

impl BranchEval {
    fn rank_tuple(
        &self,
        mode: KimOptimizeMode,
        avoid_romance: bool,
    ) -> (i32, i32, i32, i32, i32, i32) {
        let terminal_score = i32::from(self.ends_cleanly);
        match mode {
            KimOptimizeMode::RomanceAndTrust => {
                // Never lock out romance, prioritize romance/flirt milestones, then Chemistry & trust.
                let lockout_safe = i32::from(self.romance_lockouts == 0);
                (
                    terminal_score,
                    lockout_safe,
                    self.romance_milestone,
                    self.chemistry,
                    self.trust_score,
                    self.flag_bonus,
                )
            }
            KimOptimizeMode::MaxChemistry => {
                // When staying loyal to another romance target, avoid accidentally initiating dating here.
                let platonic_safe = if avoid_romance {
                    i32::from(self.dating_initiations == 0)
                } else {
                    1
                };
                (
                    terminal_score,
                    platonic_safe,
                    self.chemistry,
                    self.flag_bonus,
                    self.trust_score,
                    0,
                )
            }
        }
    }
}

struct SolverCtx<'a> {
    graph: &'a KimDialogueGraph,
    base_booleans: BTreeSet<String>,
    account_flags_synced: bool,
    base_counters: BTreeMap<String, i32>,
    overrides: &'a BTreeMap<String, bool>,
    mode: KimOptimizeMode,
    avoid_romance: bool,
    memo: HashMap<SolverKey, BranchEval>,
    states_evaluated: usize,
    budget_exceeded: bool,
}

type FlagMap = BTreeMap<String, bool>;
type CounterMap = BTreeMap<String, i32>;
type ChoiceBranch = (usize, FlagMap, CounterMap);

struct StepChildrenResult {
    children: Vec<usize>,
    next_flags: FlagMap,
    next_counters: CounterMap,
    active: Vec<String>,
    assumed: Vec<String>,
}

impl SolverCtx<'_> {
    fn lookup_bool(
        &self,
        name: &str,
        deltas: &BTreeMap<String, bool>,
        is_script: bool,
    ) -> (bool, bool, bool) {
        // Returns (value, was_explicitly_active, was_assumed_false)
        if let Some(&v) = deltas.get(name) {
            return (v, v, false);
        }
        if let Some(&v) = self.overrides.get(name) {
            return (v, v, false);
        }
        if self.base_booleans.contains(name) {
            return (true, true, false);
        }
        if is_script || !self.account_flags_synced {
            (false, false, true)
        } else {
            (false, false, false)
        }
    }

    fn lookup_counter(&self, name: &str, deltas: &BTreeMap<String, i32>) -> i32 {
        let base = self.base_counters.get(name).copied().unwrap_or(0);
        let delta = deltas.get(name).copied().unwrap_or(0);
        base.saturating_add(delta)
    }

    fn eval_multi_bool_expr(
        &self,
        expr: &str,
        deltas: &BTreeMap<String, bool>,
    ) -> (bool, Vec<String>, Vec<String>) {
        let trimmed = expr.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("false") {
            return (false, Vec::new(), Vec::new());
        }
        if trimmed.eq_ignore_ascii_case("true") {
            return (true, Vec::new(), Vec::new());
        }
        let mut active = Vec::new();
        let mut assumed = Vec::new();
        // Support `||` and `&&` and unary `!`
        for or_part in trimmed.split("||") {
            let mut and_ok = true;
            for atom in or_part.split("&&") {
                let a = atom.trim();
                let (neg, flag_name) = match a.strip_prefix('!') {
                    Some(rest) => (true, rest.trim()),
                    None => (false, a),
                };
                if flag_name.is_empty() {
                    continue;
                }
                let (val, was_active, was_assumed) = self.lookup_bool(flag_name, deltas, false);
                if was_active {
                    active.push(flag_name.to_owned());
                }
                if was_assumed {
                    assumed.push(flag_name.to_owned());
                }
                let effective = if neg { !val } else { val };
                if !effective {
                    and_ok = false;
                }
            }
            if and_ok {
                return (true, active, assumed);
            }
        }
        (false, active, assumed)
    }

    fn eval_counter_output(value: i32, out: &KimMultiOutput) -> bool {
        let expr = out.expression.trim();
        if expr.eq_ignore_ascii_case("false") {
            return false;
        }
        if let (Some(&op), Some(&rhs)) = (out.compare_operators.first(), out.values.first()) {
            // Warframe CompareOperators observed in kim.browse.wf:
            // 0: <, 1: <=, 2: ==, 3: !=, 4: >=, 5: >
            return match op {
                0 => value < rhs,
                1 => value <= rhs,
                2 => value == rhs,
                3 => value != rhs,
                4 => value >= rhs,
                5 => value > rhs,
                _ => eval_counter_expr_str(value, expr),
            };
        }
        eval_counter_expr_str(value, expr)
    }

    /// Resolve outgoing child node IDs from `node_id` given current deltas.
    fn step_children(
        &self,
        node_id: usize,
        flag_deltas: &FlagMap,
        counter_deltas: &CounterMap,
    ) -> StepChildrenResult {
        let Some(node) = self.graph.node(node_id) else {
            return StepChildrenResult {
                children: Vec::new(),
                next_flags: flag_deltas.clone(),
                next_counters: counter_deltas.clone(),
                active: Vec::new(),
                assumed: Vec::new(),
            };
        };
        let mut next_flags = flag_deltas.clone();
        let mut next_counters = counter_deltas.clone();
        let mut active = Vec::new();
        let mut assumed = Vec::new();

        let children = match node.kind() {
            KimNodeKind::End => Vec::new(),
            KimNodeKind::SetBoolean => {
                if let Some(name) = node.content.as_deref()
                    && !name.is_empty()
                {
                    next_flags.insert(name.to_owned(), true);
                }
                node.outgoing.clone()
            }
            KimNodeKind::ResetBoolean => {
                if let Some(name) = node.content.as_deref()
                    && !name.is_empty()
                {
                    next_flags.insert(name.to_owned(), false);
                }
                node.outgoing.clone()
            }
            KimNodeKind::IncCounter => {
                if let Some((name, delta)) = parse_inc_counter(node.content.as_deref()) {
                    *next_counters.entry(name).or_insert(0) += delta;
                }
                node.outgoing.clone()
            }
            KimNodeKind::CheckBoolean => {
                let name = node.content.as_deref().unwrap_or("");
                let (val, was_active, was_assumed) = self.lookup_bool(name, flag_deltas, false);
                if was_active && !name.is_empty() {
                    active.push(name.to_owned());
                }
                if was_assumed && !name.is_empty() {
                    assumed.push(name.to_owned());
                }
                if val {
                    node.true_nodes.clone()
                } else {
                    node.false_nodes.clone()
                }
            }
            KimNodeKind::CheckBooleanScript => {
                let label = node.script_flag_label();
                let (val, was_active, was_assumed) = match label.as_deref() {
                    Some(name) => self.lookup_bool(name, flag_deltas, true),
                    None => (false, false, false),
                };
                if was_active && let Some(name) = label.as_ref() {
                    active.push(name.clone());
                }
                if was_assumed && let Some(name) = label {
                    assumed.push(name);
                }
                if val {
                    node.true_nodes.clone()
                } else {
                    node.false_nodes.clone()
                }
            }
            KimNodeKind::CheckMultiBoolean => {
                let mut matched = Vec::new();
                let mut fallback = Vec::new();
                for out in &node.outputs {
                    if out.expression.trim().eq_ignore_ascii_case("false") {
                        fallback.extend(out.outgoing.iter().copied());
                        continue;
                    }
                    let (ok, act, ass) = self.eval_multi_bool_expr(&out.expression, flag_deltas);
                    active.extend(act);
                    assumed.extend(ass);
                    if ok {
                        matched.extend(out.outgoing.iter().copied());
                    }
                }
                if matched.is_empty() {
                    fallback
                } else {
                    matched
                }
            }
            KimNodeKind::CheckCounter => {
                let counter_name = node
                    .counter_name
                    .as_deref()
                    .or_else(|| node.content.as_deref().and_then(|c| c.split(',').next()))
                    .unwrap_or("")
                    .trim();
                let val = self.lookup_counter(counter_name, counter_deltas);
                let mut matched = Vec::new();
                let mut fallback = Vec::new();
                for out in &node.outputs {
                    if out.expression.trim().eq_ignore_ascii_case("false") {
                        fallback.extend(out.outgoing.iter().copied());
                        continue;
                    }
                    if Self::eval_counter_output(val, out) {
                        matched.extend(out.outgoing.iter().copied());
                        break;
                    }
                }
                if matched.is_empty() {
                    fallback
                } else {
                    matched
                }
            }
            _ => node.outgoing.clone(),
        };
        StepChildrenResult {
            children,
            next_flags,
            next_counters,
            active,
            assumed,
        }
    }

    fn best(
        &mut self,
        node_id: usize,
        flag_deltas: &BTreeMap<String, bool>,
        counter_deltas: &BTreeMap<String, i32>,
        visiting: &mut Vec<usize>,
    ) -> BranchEval {
        if visiting.contains(&node_id) {
            return BranchEval {
                chemistry: -100_000,
                romance_milestone: -100_000,
                romance_lockouts: 1,
                dating_initiations: 0,
                trust_score: -100_000,
                flag_bonus: 0,
                ends_cleanly: false,
                path: Vec::new(),
                active_flags_used: Vec::new(),
                assumed_flags: Vec::new(),
            };
        }

        if visiting.len() >= MAX_SOLVER_DEPTH || self.states_evaluated >= MAX_SOLVER_STATES {
            self.budget_exceeded = true;
            return BranchEval {
                chemistry: 0,
                romance_milestone: 0,
                romance_lockouts: 0,
                dating_initiations: 0,
                trust_score: 0,
                flag_bonus: 0,
                ends_cleanly: false,
                path: vec![node_id],
                active_flags_used: Vec::new(),
                assumed_flags: Vec::new(),
            };
        }

        let key = SolverKey {
            node_id,
            flag_deltas: flag_deltas.iter().map(|(k, &v)| (k.clone(), v)).collect(),
            counter_deltas: counter_deltas
                .iter()
                .map(|(k, &v)| (k.clone(), v))
                .collect(),
        };
        if let Some(cached) = self.memo.get(&key) {
            return cached.clone();
        }
        self.states_evaluated += 1;

        let Some(node) = self.graph.node(node_id) else {
            return BranchEval {
                chemistry: 0,
                romance_milestone: 0,
                romance_lockouts: 0,
                dating_initiations: 0,
                trust_score: 0,
                flag_bonus: 0,
                ends_cleanly: false,
                path: Vec::new(),
                active_flags_used: Vec::new(),
                assumed_flags: Vec::new(),
            };
        };

        let base_chem = if node.kind() == KimNodeKind::Chemistry {
            node.chemistry_delta
        } else {
            0
        };
        let node_score = classify_kim_flag(node);

        let StepChildrenResult {
            children,
            next_flags,
            next_counters,
            active: step_active,
            assumed: step_assumed,
        } = self.step_children(node_id, flag_deltas, counter_deltas);

        if children.is_empty() {
            let res = BranchEval {
                chemistry: base_chem,
                romance_milestone: node_score.romance_milestone,
                romance_lockouts: node_score.romance_lockouts,
                dating_initiations: node_score.dating_initiations,
                trust_score: node_score.trust_score,
                flag_bonus: node_score.flag_bonus,
                ends_cleanly: node.kind() == KimNodeKind::End,
                path: vec![node_id],
                active_flags_used: step_active,
                assumed_flags: step_assumed,
            };
            self.memo.insert(key, res.clone());
            return res;
        }

        visiting.push(node_id);
        let mut best_child: Option<BranchEval> = None;
        for child_id in children {
            if self.graph.node(child_id).is_none() {
                continue;
            }
            let cand = self.best(child_id, &next_flags, &next_counters, visiting);
            let better = match &best_child {
                None => true,
                Some(prev) => {
                    cand.rank_tuple(self.mode, self.avoid_romance)
                        > prev.rank_tuple(self.mode, self.avoid_romance)
                }
            };
            if better {
                best_child = Some(cand);
            }
        }
        visiting.pop();

        let res = if let Some(mut win) = best_child {
            let mut path = Vec::with_capacity(win.path.len() + 1);
            path.push(node_id);
            path.extend(win.path);
            let mut active = step_active;
            active.append(&mut win.active_flags_used);
            let mut assumed = step_assumed;
            assumed.append(&mut win.assumed_flags);
            BranchEval {
                chemistry: base_chem + win.chemistry,
                romance_milestone: node_score.romance_milestone + win.romance_milestone,
                romance_lockouts: node_score.romance_lockouts + win.romance_lockouts,
                dating_initiations: node_score.dating_initiations + win.dating_initiations,
                trust_score: node_score.trust_score + win.trust_score,
                flag_bonus: node_score.flag_bonus + win.flag_bonus,
                ends_cleanly: win.ends_cleanly,
                path,
                active_flags_used: active,
                assumed_flags: assumed,
            }
        } else {
            BranchEval {
                chemistry: base_chem,
                romance_milestone: node_score.romance_milestone,
                romance_lockouts: node_score.romance_lockouts,
                dating_initiations: node_score.dating_initiations,
                trust_score: node_score.trust_score,
                flag_bonus: node_score.flag_bonus,
                ends_cleanly: node.kind() == KimNodeKind::End,
                path: vec![node_id],
                active_flags_used: step_active,
                assumed_flags: step_assumed,
            }
        };

        self.memo.insert(key, res.clone());
        res
    }

    /// Collect all player choice options reachable immediately from `node_id` (passing through
    /// immediate `CheckBoolean`/`CheckMultiBoolean`/`CheckCounter` gates without crossing dialogue lines).
    fn collect_immediate_choices(
        &self,
        node_id: usize,
        flag_deltas: &FlagMap,
        counter_deltas: &CounterMap,
        out: &mut Vec<ChoiceBranch>,
        seen_gates: &mut BTreeSet<usize>,
        depth: usize,
    ) {
        if depth > 8 || !seen_gates.insert(node_id) {
            return;
        }
        let StepChildrenResult {
            children,
            next_flags: nf,
            next_counters: nc,
            ..
        } = self.step_children(node_id, flag_deltas, counter_deltas);
        for child_id in children {
            let Some(child) = self.graph.node(child_id) else {
                continue;
            };
            match child.kind() {
                KimNodeKind::PlayerChoice => {
                    if !out.iter().any(|(id, _, _)| *id == child_id) {
                        out.push((child_id, nf.clone(), nc.clone()));
                    }
                }
                KimNodeKind::CheckBoolean
                | KimNodeKind::CheckBooleanScript
                | KimNodeKind::CheckMultiBoolean
                | KimNodeKind::CheckCounter => {
                    self.collect_immediate_choices(child_id, &nf, &nc, out, seen_gates, depth + 1);
                }
                _ => {}
            }
        }
    }
}

fn eval_counter_expr_str(value: i32, expr: &str) -> bool {
    let e = expr.trim();
    for (op, cmp) in [
        (">=", (|a, b| a >= b) as fn(i32, i32) -> bool),
        ("<=", |a, b| a <= b),
        ("==", |a, b| a == b),
        ("!=", |a, b| a != b),
        (">", |a, b| a > b),
        ("<", |a, b| a < b),
    ] {
        if let Some((_, rhs)) = e.split_once(op)
            && let Ok(n) = rhs.trim().parse::<i32>()
        {
            return cmp(value, n);
        }
    }
    false
}

fn parse_inc_counter(content: Option<&str>) -> Option<(String, i32)> {
    let s = content?.trim();
    let mut parts = s.rsplitn(2, char::is_whitespace);
    let delta = parts.next()?.trim().parse::<i32>().ok()?;
    let name = parts.next()?.trim();
    if name.is_empty() {
        return None;
    }
    Some((name.to_owned(), delta))
}

#[derive(Debug, Clone, Copy, Default)]
struct FlagScore {
    romance_milestone: i32,
    romance_lockouts: i32,
    dating_initiations: i32,
    trust_score: i32,
    flag_bonus: i32,
}

/// Classify actual Warframe KIM `SetBoolean` / `ResetBoolean` flags into romance milestones,
/// lockouts (`*NoDate`, `*NoFlirt`, `*FlirtNo`, `*FailUnloved`, resetting `*Dating`/`IsDating`),
/// dating initiations (`IsDating`, `*Dating`, `*WillDate`), and general trust/warmth flags.
fn classify_kim_flag(node: &KimRawNode) -> FlagScore {
    let Some(flag) = node.content.as_deref() else {
        return FlagScore::default();
    };
    let low = flag.to_ascii_lowercase();
    // Ignore lore flags that mention breakup/love about other characters (e.g. `ArthurAoiBreakup`, `QuincyLovesKids`).
    let is_lore_only = low == "arthuraoibreakup"
        || low == "aoiarthurbreakup"
        || low == "quincyloveskids"
        || low == "minveldate";
    if is_lore_only {
        return FlagScore {
            flag_bonus: i32::from(node.kind() == KimNodeKind::SetBoolean),
            ..Default::default()
        };
    }

    let is_dating_flag = low == "isdating"
        || low.ends_with("dating")
        || low.ends_with("willdate")
        || low.ends_with("romance")
        || low.ends_with("loved")
        || low.ends_with("polyamorysuccess");
    let is_flirt_flag =
        (low.contains("flirt") && !low.contains("noflirt") && !low.contains("flirtno"))
            || low.contains("datingdeal") && !low.ends_with("dealno");
    let is_lockout_flag = low.ends_with("nodate")
        || low.ends_with("noflirt")
        || low.ends_with("flirtno")
        || low.ends_with("failunloved")
        || low.ends_with("dealno")
        || low.contains("norelationship");

    match node.kind() {
        KimNodeKind::SetBoolean => {
            if is_lockout_flag {
                FlagScore {
                    romance_lockouts: 1,
                    trust_score: -10,
                    ..Default::default()
                }
            } else if is_dating_flag {
                FlagScore {
                    romance_milestone: 100,
                    dating_initiations: 1,
                    trust_score: 12,
                    flag_bonus: 1,
                    ..Default::default()
                }
            } else if is_flirt_flag {
                FlagScore {
                    romance_milestone: 40,
                    trust_score: 8,
                    flag_bonus: 1,
                    ..Default::default()
                }
            } else if low.contains("apathy")
                || low.contains("reject")
                || low.contains("hurt")
                || low.contains("angry")
                || low.contains("unloved")
            {
                FlagScore {
                    trust_score: -8,
                    ..Default::default()
                }
            } else if low.contains("trust")
                || low.contains("repair")
                || low.contains("confess")
                || low.contains("forgive")
                || low.contains("apolog")
                || low.contains("promise")
                || low.contains("friend")
            {
                FlagScore {
                    trust_score: 6,
                    flag_bonus: 1,
                    ..Default::default()
                }
            } else {
                FlagScore {
                    trust_score: 1,
                    flag_bonus: 1,
                    ..Default::default()
                }
            }
        }
        KimNodeKind::ResetBoolean => {
            if is_dating_flag {
                FlagScore {
                    romance_lockouts: 1,
                    trust_score: -15,
                    ..Default::default()
                }
            } else if low.contains("apathy") || low.contains("angry") || low.contains("hurt") {
                FlagScore {
                    trust_score: 8,
                    flag_bonus: 1,
                    ..Default::default()
                }
            } else {
                FlagScore::default()
            }
        }
        _ => FlagScore::default(),
    }
}

fn dedup_preserve_order(items: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for item in items {
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}

/// Apply `SetBoolean`/`ResetBoolean`/`IncCounter` effects of a single visited node.
pub fn apply_node_side_effects(
    graph: &KimDialogueGraph,
    node_id: usize,
    flag_deltas: &mut BTreeMap<String, bool>,
    counter_deltas: &mut BTreeMap<String, i32>,
) {
    let Some(node) = graph.node(node_id) else {
        return;
    };
    match node.kind() {
        KimNodeKind::SetBoolean => {
            if let Some(name) = node.content.as_deref()
                && !name.is_empty()
            {
                flag_deltas.insert(name.to_owned(), true);
            }
        }
        KimNodeKind::ResetBoolean => {
            if let Some(name) = node.content.as_deref()
                && !name.is_empty()
            {
                flag_deltas.insert(name.to_owned(), false);
            }
        }
        KimNodeKind::IncCounter => {
            if let Some((name, delta)) = parse_inc_counter(node.content.as_deref()) {
                *counter_deltas.entry(name).or_insert(0) += delta;
            }
        }
        _ => {}
    }
}

/// Solve the optimal KIM conversation path from the current node (or start node).
pub fn solve_kim_conversation(input: &KimSolveInput<'_>) -> KimGuideSolution {
    let meta = kim_character_for_convo_id(input.convo_id)
        .or_else(|| kim_character_for_name_or_path(&input.graph.file_stem));
    let character_name = meta.map_or_else(
        || input.graph.file_stem.clone(),
        |m| m.display_name.to_owned(),
    );
    let handle = meta.map_or_else(|| input.graph.file_stem.clone(), |m| m.handle.to_owned());

    let account_char = input
        .account_state
        .and_then(|acc| acc.character(&input.graph.file_stem));
    let account_flags_synced = input.account_state.is_some_and(KimAccountState::is_synced);

    let mut base_booleans = input
        .account_state
        .map_or_default(|acc| acc.booleans_for(&input.graph.file_stem));
    for (k, &v) in input.session_flag_deltas {
        if v {
            base_booleans.insert(k.clone());
        } else {
            base_booleans.remove(k);
        }
    }

    let mut base_counters = input
        .account_state
        .map_or_default(|acc| acc.counters_for(&input.graph.file_stem));
    for (k, &v) in input.session_counter_deltas {
        *base_counters.entry(k.clone()).or_insert(0) += v;
    }

    let mut solution = KimGuideSolution {
        character_name,
        file_stem: input.graph.file_stem.clone(),
        handle,
        convo_id: input.convo_id.to_owned(),
        current_node_id: input.visited_nodes.last().copied(),
        rank: account_char.map(|c| c.rank),
        current_chemistry: account_char.map(|c| c.chemistry),
        account_flags_synced,
        mode: input.mode,
        is_romance_target: input.is_romance_target,
        avoid_romance: input.avoid_romance,
        flag_overrides: input.flag_overrides.clone(),
        completed: input.completed,
        is_preview: input.is_preview,
        ..Default::default()
    };

    let Some(start_node) = input.graph.start_node_for(input.convo_id) else {
        solution.error = Some(format!(
            "Conversation '{}' not found in {} dialogue graph",
            input.convo_id, input.graph.file_stem
        ));
        return solution;
    };

    // Replay visited nodes to capture completed player choices, latest NPC line, and local deltas
    // for nodes strictly before `solve_root` (since `ctx.best(solve_root, ...)` and the path walk
    // starting at `solve_root` apply `solve_root`'s own side effects once).
    let solve_root_from_visited = input
        .visited_nodes
        .last()
        .copied()
        .filter(|&nid| input.graph.node(nid).is_some());
    let solve_root = solve_root_from_visited.unwrap_or(start_node);
    let side_effect_prefix_len = if solve_root_from_visited.is_some() {
        input.visited_nodes.len().saturating_sub(1)
    } else {
        input.visited_nodes.len()
    };

    let mut local_flag_deltas = BTreeMap::new();
    let mut local_counter_deltas = BTreeMap::new();
    let mut completed_steps = Vec::new();
    let mut current_npc_line: Option<String> = None;

    for (pos, &nid) in input.visited_nodes.iter().enumerate() {
        if pos < side_effect_prefix_len {
            apply_node_side_effects(
                input.graph,
                nid,
                &mut local_flag_deltas,
                &mut local_counter_deltas,
            );
        }
        if let Some(node) = input.graph.node(nid) {
            match node.kind() {
                KimNodeKind::PlayerChoice => {
                    let text = input.graph.text_for(nid, input.loc);
                    if !text.is_empty() {
                        completed_steps.push(KimChoiceStep {
                            node_id: nid,
                            text,
                            chemistry_gain: 0,
                            sets_flags: Vec::new(),
                            resets_flags: Vec::new(),
                            alternatives: Vec::new(),
                            traps: Vec::new(),
                            completed: true,
                        });
                    }
                }
                KimNodeKind::Dialogue => {
                    let text = input.graph.text_for(nid, input.loc);
                    if !text.is_empty() {
                        current_npc_line = Some(text);
                    }
                }
                _ => {}
            }
        }
    }

    let mut ctx = SolverCtx {
        graph: input.graph,
        base_booleans,
        account_flags_synced,
        base_counters,
        overrides: input.flag_overrides,
        mode: input.mode,
        avoid_romance: input.avoid_romance,
        memo: HashMap::new(),
        states_evaluated: 0,
        budget_exceeded: false,
    };

    let mut visiting = Vec::new();
    let best_eval = ctx.best(
        solve_root,
        &local_flag_deltas,
        &local_counter_deltas,
        &mut visiting,
    );

    // If no NPC line was seen from visited_nodes yet, inspect the leading DialogueNode on the path.
    if current_npc_line.is_none() {
        for &nid in &best_eval.path {
            if let Some(n) = input.graph.node(nid) {
                match n.kind() {
                    KimNodeKind::Dialogue => {
                        let text = input.graph.text_for(nid, input.loc);
                        if !text.is_empty() {
                            current_npc_line = Some(text);
                            break;
                        }
                    }
                    KimNodeKind::PlayerChoice => break,
                    _ => {}
                }
            }
        }
    }

    // Walk the winning path to extract ordered upcoming player choices, per-step Chemistry/flags,
    // tied alternatives, and strictly worse traps.
    let mut upcoming_steps: Vec<KimChoiceStep> = Vec::new();
    let mut flags_set = Vec::new();
    let mut flags_reset = Vec::new();
    let mut run_flags = local_flag_deltas;
    let mut run_counters = local_counter_deltas;

    for idx in 0..best_eval.path.len() {
        let nid = best_eval.path[idx];
        let Some(node) = input.graph.node(nid) else {
            continue;
        };

        // Check if this node branches to multiple player choices and inspect the upcoming winner.
        if let Some(&next_nid) = best_eval.path.get(idx + 1) {
            let mut siblings = Vec::new();
            let mut seen_gates = BTreeSet::new();
            ctx.collect_immediate_choices(
                nid,
                &run_flags,
                &run_counters,
                &mut siblings,
                &mut seen_gates,
                0,
            );

            // Identify which immediate choice leads to the winning path.
            let chosen_sibling = siblings.iter().find(|(cid, _, _)| {
                *cid == next_nid || best_eval.path[idx + 1..].iter().take(5).any(|p| p == cid)
            });

            if let Some(&(win_cid, ref win_f, ref win_c)) = chosen_sibling {
                let mut v = Vec::new();
                let win_eval = ctx.best(win_cid, win_f, win_c, &mut v);
                let mut alternatives = Vec::new();
                let mut traps = Vec::new();

                for (sib_id, sib_f, sib_c) in &siblings {
                    if *sib_id == win_cid {
                        continue;
                    }
                    let sib_text = input.graph.text_for(*sib_id, input.loc);
                    if sib_text.is_empty() {
                        continue;
                    }
                    let mut v2 = Vec::new();
                    let sib_eval = ctx.best(*sib_id, sib_f, sib_c, &mut v2);
                    let locks_out_romance = input.mode == KimOptimizeMode::RomanceAndTrust
                        && sib_eval.romance_lockouts > win_eval.romance_lockouts;
                    let unwanted_dating = input.avoid_romance
                        && sib_eval.dating_initiations > win_eval.dating_initiations;
                    let same_romance_tier = sib_eval.romance_lockouts == win_eval.romance_lockouts
                        && (input.mode != KimOptimizeMode::RomanceAndTrust
                            || sib_eval.romance_milestone == win_eval.romance_milestone)
                        && !unwanted_dating;
                    if sib_eval.chemistry == win_eval.chemistry
                        && sib_eval.ends_cleanly == win_eval.ends_cleanly
                        && same_romance_tier
                    {
                        let sib_sets = collect_path_flags_set(input.graph, &sib_eval.path);
                        alternatives.push(KimAlternativeChoice {
                            node_id: *sib_id,
                            text: sib_text,
                            sets_flags: sib_sets,
                        });
                    } else if sib_eval.chemistry < win_eval.chemistry
                        || !sib_eval.ends_cleanly
                        || locks_out_romance
                        || unwanted_dating
                    {
                        let loss = (win_eval.chemistry - sib_eval.chemistry).max(0);
                        let ends_early = sib_text.contains("[End")
                            || sib_text.contains("[Ignore")
                            || sib_eval.path.len() <= 3;
                        traps.push(KimTrapChoice {
                            node_id: *sib_id,
                            text: sib_text,
                            chemistry_loss: loss,
                            ends_early,
                            locks_out_romance,
                        });
                    }
                }

                // Avoid duplicating if the choice step was already pushed or is the already-visited root.
                let already_visited_root =
                    idx == 0 && input.visited_nodes.last().copied() == Some(win_cid);
                if !already_visited_root && !upcoming_steps.iter().any(|s| s.node_id == win_cid) {
                    let choice_text = input.graph.text_for(win_cid, input.loc);
                    if !choice_text.is_empty() {
                        upcoming_steps.push(KimChoiceStep {
                            node_id: win_cid,
                            text: choice_text,
                            chemistry_gain: 0,
                            sets_flags: Vec::new(),
                            resets_flags: Vec::new(),
                            alternatives,
                            traps,
                            completed: false,
                        });
                    }
                }
            }
        }

        match node.kind() {
            KimNodeKind::PlayerChoice => {
                // Skip the root node if it was the player choice we just clicked.
                let is_just_clicked_root =
                    idx == 0 && input.visited_nodes.last().copied() == Some(nid);
                if !is_just_clicked_root && !upcoming_steps.iter().any(|s| s.node_id == nid) {
                    let text = input.graph.text_for(nid, input.loc);
                    if !text.is_empty() {
                        upcoming_steps.push(KimChoiceStep {
                            node_id: nid,
                            text,
                            chemistry_gain: 0,
                            sets_flags: Vec::new(),
                            resets_flags: Vec::new(),
                            alternatives: Vec::new(),
                            traps: Vec::new(),
                            completed: false,
                        });
                    }
                }
            }
            KimNodeKind::Chemistry => {
                if let Some(last) = upcoming_steps.last_mut() {
                    last.chemistry_gain += node.chemistry_delta;
                }
            }
            KimNodeKind::SetBoolean => {
                if let Some(name) = node.content.as_deref()
                    && !name.is_empty()
                {
                    flags_set.push(name.to_owned());
                    if let Some(last) = upcoming_steps.last_mut()
                        && !last.sets_flags.iter().any(|f| f == name)
                    {
                        last.sets_flags.push(name.to_owned());
                    }
                }
            }
            KimNodeKind::ResetBoolean => {
                if let Some(name) = node.content.as_deref()
                    && !name.is_empty()
                {
                    flags_reset.push(name.to_owned());
                    if let Some(last) = upcoming_steps.last_mut()
                        && !last.resets_flags.iter().any(|f| f == name)
                    {
                        last.resets_flags.push(name.to_owned());
                    }
                }
            }
            _ => {}
        }

        apply_node_side_effects(input.graph, nid, &mut run_flags, &mut run_counters);
    }

    let mut all_steps = completed_steps;
    all_steps.extend(upcoming_steps);

    solution.best_chemistry_delta = best_eval.chemistry.max(0);
    solution.current_npc_line = current_npc_line;
    solution.steps = all_steps;
    solution.flags_set = dedup_preserve_order(flags_set);
    solution.flags_reset = dedup_preserve_order(flags_reset);
    solution.active_flags_used = dedup_preserve_order(best_eval.active_flags_used);
    solution.assumed_flags = dedup_preserve_order(best_eval.assumed_flags);
    if ctx.budget_exceeded {
        solution.error = Some(
            "KIM dialogue graph exceeded solver safety limits; showing partial path".to_owned(),
        );
    }
    solution
}

fn collect_path_flags_set(graph: &KimDialogueGraph, path: &[usize]) -> Vec<String> {
    let mut out = Vec::new();
    for &nid in path {
        if let Some(n) = graph.node(nid)
            && n.kind() == KimNodeKind::SetBoolean
            && let Some(name) = n.content.as_deref()
            && !name.is_empty()
            && !out.iter().any(|f| f == name)
        {
            out.push(name.to_owned());
        }
    }
    out
}

/// Offline sample preview solution used when the user clicks "Test KIM Overlay" without network/cache.
pub fn build_sample_preview_solution(mode: KimOptimizeMode) -> KimGuideSolution {
    KimGuideSolution {
        character_name: "Arthur".to_owned(),
        file_stem: "Arthur".to_owned(),
        handle: "BroadsWord".to_owned(),
        convo_id: "ArthurRank3Convo4".to_owned(),
        current_node_id: Some(12),
        rank: Some(3),
        current_chemistry: Some(150),
        account_flags_synced: true,
        mode,
        is_romance_target: mode == KimOptimizeMode::RomanceAndTrust,
        avoid_romance: false,
        best_chemistry_delta: 20,
        current_npc_line: Some("So, how'd you wind up in Duviri in the first place?".to_owned()),
        steps: vec![
            KimChoiceStep {
                node_id: 14,
                text: "That's... a really easy question with a really hard answer.".to_owned(),
                chemistry_gain: 5,
                sets_flags: vec!["ArthurDuviri".to_owned()],
                resets_flags: Vec::new(),
                alternatives: Vec::new(),
                traps: vec![KimTrapChoice {
                    node_id: 15,
                    text: "Doesn't matter. Drop it. [End.]".to_owned(),
                    chemistry_loss: 20,
                    ends_early: true,
                    locks_out_romance: false,
                }],
                completed: false,
            },
            KimChoiceStep {
                node_id: 22,
                text: "Winding up in an imaginary-turned-real Void realm isn't like walking to the corner store.".to_owned(),
                chemistry_gain: 15,
                sets_flags: vec!["ArthurDuviriInternal".to_owned()],
                resets_flags: Vec::new(),
                alternatives: vec![KimAlternativeChoice {
                    node_id: 23,
                    text: "It's not exactly a short story.".to_owned(),
                    sets_flags: vec!["ArthurDuviri".to_owned()],
                }],
                traps: Vec::new(),
                completed: false,
            },
        ],
        flags_set: vec!["ArthurDuviri".to_owned(), "ArthurDuviriInternal".to_owned()],
        flags_reset: Vec::new(),
        active_flags_used: vec!["ArthurICR".to_owned()],
        assumed_flags: Vec::new(),
        flag_overrides: BTreeMap::new(),
        completed: false,
        is_preview: true,
        loading: false,
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_graph_and_loc() -> (KimDialogueGraph, HashMap<String, String>) {
        let json = serde_json::json!([
            {
                "type": "/EE/Types/Engine/StartDialogueNode",
                "Id": 0,
                "Content": "EleanorRank3Convo4",
                "Outgoing": [1]
            },
            {
                "type": "/EE/Types/Engine/DialogueNode",
                "Id": 1,
                "LocTag": "npc_open",
                "Outgoing": [2, 3, 4]
            },
            {
                "type": "/EE/Types/Engine/PlayerChoiceDialogueNode",
                "Id": 2,
                "LocTag": "choice_good",
                "Outgoing": [5]
            },
            {
                "type": "/EE/Types/Engine/PlayerChoiceDialogueNode",
                "Id": 3,
                "LocTag": "choice_trap",
                "Outgoing": [9]
            },
            {
                "type": "/EE/Types/Engine/CheckBooleanDialogueNode",
                "Id": 4,
                "Content": "EleanorEntrati",
                "TrueNodes": [10],
                "FalseNodes": []
            },
            {
                "type": "/EE/Types/Engine/ChemistryDialogueNode",
                "Id": 5,
                "ChemistryDelta": 10,
                "Outgoing": [6, 7]
            },
            {
                "type": "/EE/Types/Engine/PlayerChoiceDialogueNode",
                "Id": 6,
                "LocTag": "choice_tie_plain",
                "Outgoing": [8]
            },
            {
                "type": "/EE/Types/Engine/PlayerChoiceDialogueNode",
                "Id": 7,
                "LocTag": "choice_tie_trust",
                "Outgoing": [12]
            },
            {
                "type": "/EE/Types/Engine/ChemistryDialogueNode",
                "Id": 8,
                "ChemistryDelta": 10,
                "Outgoing": [9]
            },
            {
                "type": "/EE/Types/Engine/EndDialogueNode",
                "Id": 9
            },
            {
                "type": "/EE/Types/Engine/PlayerChoiceDialogueNode",
                "Id": 10,
                "LocTag": "choice_secret",
                "Outgoing": [11]
            },
            {
                "type": "/EE/Types/Engine/ChemistryDialogueNode",
                "Id": 11,
                "ChemistryDelta": 35,
                "Outgoing": [9]
            },
            {
                "type": "/EE/Types/Engine/SetBooleanDialogueNode",
                "Id": 12,
                "Content": "EleanorTrustRepair",
                "Outgoing": [8]
            }
        ]);
        let raw = serde_json::to_vec(&json).expect("serialize");
        let graph = KimDialogueGraph::parse("Eleanor", &raw).expect("parse graph");
        let mut loc = HashMap::new();
        loc.insert(
            "npc_open".into(),
            "You've got another self out there...".into(),
        );
        loc.insert(
            "choice_good".into(),
            "Not quite. I'm the outsider here.".into(),
        );
        loc.insert("choice_trap".into(), "Drop it. [End.]".into());
        loc.insert("choice_tie_plain".into(), "Pretty much.".into());
        loc.insert("choice_tie_trust".into(), "I trust you with this.".into());
        loc.insert("choice_secret".into(), "You sound like Son.".into());
        (graph, loc)
    }

    #[test]
    fn respects_account_booleans_and_never_recommends_hidden_flag_gated_choice() {
        let (graph, loc) = sample_graph_and_loc();

        // Account synced WITHOUT EleanorEntrati -> must NOT recommend choice_secret (35 chem).
        let mut acc = KimAccountState::default();
        acc.characters.insert(
            "Eleanor".into(),
            KimCharacterAccountState {
                file_stem: "Eleanor".into(),
                rank: 3,
                chemistry: 130,
                ..Default::default()
            },
        );
        let sol = solve_kim_conversation(&KimSolveInput {
            graph: &graph,
            loc: &loc,
            convo_id: "EleanorRank3Convo4",
            account_state: Some(&acc),
            visited_nodes: &[],
            session_flag_deltas: &BTreeMap::new(),
            session_counter_deltas: &BTreeMap::new(),
            flag_overrides: &BTreeMap::new(),
            mode: KimOptimizeMode::RomanceAndTrust,
            is_romance_target: true,
            avoid_romance: false,
            completed: false,
            is_preview: false,
        });
        assert_eq!(sol.best_chemistry_delta, 20);
        assert_eq!(sol.steps.len(), 2);
        assert_eq!(sol.steps[0].node_id, 2);
        assert_eq!(sol.steps[0].traps.len(), 1);
        assert_eq!(sol.steps[0].traps[0].node_id, 3);
        // Romance mode breaks tie between choice_tie_plain (6) and choice_tie_trust (7) -> picks 7!
        assert_eq!(sol.steps[1].node_id, 7);
        assert!(sol.flags_set.contains(&"EleanorTrustRepair".to_owned()));
        assert_eq!(sol.steps[1].alternatives.len(), 1);
        assert_eq!(sol.steps[1].alternatives[0].node_id, 6);

        // Now add EleanorEntrati to account booleans -> unlocks choice_secret (35 chem)!
        acc.all_booleans.insert("EleanorEntrati".into());
        acc.characters
            .get_mut("Eleanor")
            .expect("eleanor")
            .booleans
            .insert("EleanorEntrati".into());
        let sol2 = solve_kim_conversation(&KimSolveInput {
            graph: &graph,
            loc: &loc,
            convo_id: "EleanorRank3Convo4",
            account_state: Some(&acc),
            visited_nodes: &[],
            session_flag_deltas: &BTreeMap::new(),
            session_counter_deltas: &BTreeMap::new(),
            flag_overrides: &BTreeMap::new(),
            mode: KimOptimizeMode::MaxChemistry,
            is_romance_target: false,
            avoid_romance: false,
            completed: false,
            is_preview: false,
        });
        assert_eq!(sol2.best_chemistry_delta, 35);
        assert_eq!(sol2.steps[0].node_id, 10);
        assert!(
            sol2.active_flags_used
                .contains(&"EleanorEntrati".to_owned())
        );
    }

    #[test]
    fn tracks_visited_nodes_and_extracts_dialogue_history() {
        let (graph, loc) = sample_graph_and_loc();
        let sol = solve_kim_conversation(&KimSolveInput {
            graph: &graph,
            loc: &loc,
            convo_id: "EleanorRank3Convo4",
            account_state: None,
            visited_nodes: &[1, 2],
            session_flag_deltas: &BTreeMap::new(),
            session_counter_deltas: &BTreeMap::new(),
            flag_overrides: &BTreeMap::new(),
            mode: KimOptimizeMode::RomanceAndTrust,
            is_romance_target: true,
            avoid_romance: false,
            completed: false,
            is_preview: false,
        });
        assert_eq!(sol.steps.len(), 2);
        assert!(sol.steps[0].completed);
        assert_eq!(sol.steps[0].node_id, 2);
        assert!(!sol.steps[1].completed);
        assert_eq!(sol.steps[1].node_id, 7);

        let inv = serde_json::json!({
            "DialogueHistory": {
                "YearIteration": 25,
                "Dialogues": [
                    {
                        "DialogueName": "/Lotus/Types/Gameplay/1999Wf/Dialogue/JabirDialogue_rom.dialogue",
                        "Rank": 3,
                        "Chemistry": 130,
                        "QueuedDialogues": ["AmirRank3Convo5"],
                        "Booleans": ["AmirOrdis1", "AmirCephalon1"],
                        "Completed": [{"Id": "AmirRank3Convo2"}]
                    }
                ]
            }
        });
        let extracted = extract_kim_account_state(&inv);
        assert!(extracted.is_synced());
        let amir = extracted.character("Jabir").expect("jabir");
        assert_eq!(amir.rank, 3);
        assert_eq!(amir.chemistry, 130);
        assert!(amir.booleans.contains("AmirCephalon1"));
        assert_eq!(amir.queued_dialogues, vec!["AmirRank3Convo5".to_owned()]);
        assert_eq!(
            kim_character_for_convo_id("AmirRank3Convo5").map(|m| m.file_stem),
            Some("Jabir")
        );
        assert_eq!(
            kim_character_for_convo_id("MinVelRank1Convo1").map(|m| m.file_stem),
            Some("MinervaVelemir")
        );
    }
}

#[cfg(test)]
mod romance_tests {
    use super::*;

    #[test]
    fn romance_target_prioritizes_dating_and_avoids_nodate_while_platonic_avoids_dating() {
        let json = serde_json::json!([
            {"type": "/EE/Types/Engine/StartDialogueNode", "Id": 0, "Content": "EleanorRank4Convo1", "Outgoing": [1]},
            {"type": "/EE/Types/Engine/DialogueNode", "Id": 1, "LocTag": "open", "Outgoing": [2, 3, 4]},
            {"type": "/EE/Types/Engine/PlayerChoiceDialogueNode", "Id": 2, "LocTag": "c_nodate", "Outgoing": [5]},
            {"type": "/EE/Types/Engine/PlayerChoiceDialogueNode", "Id": 3, "LocTag": "c_dating", "Outgoing": [6]},
            {"type": "/EE/Types/Engine/PlayerChoiceDialogueNode", "Id": 4, "LocTag": "c_platonic", "Outgoing": [7]},
            {"type": "/EE/Types/Engine/SetBooleanDialogueNode", "Id": 5, "Content": "EleanorNoDate", "Outgoing": [8]},
            {"type": "/EE/Types/Engine/SetBooleanDialogueNode", "Id": 6, "Content": "EleanorDating", "Outgoing": [9]},
            {"type": "/EE/Types/Engine/ChemistryDialogueNode", "Id": 7, "ChemistryDelta": 15, "Outgoing": [10]},
            {"type": "/EE/Types/Engine/ChemistryDialogueNode", "Id": 8, "ChemistryDelta": 25, "Outgoing": [10]},
            {"type": "/EE/Types/Engine/ChemistryDialogueNode", "Id": 9, "ChemistryDelta": 15, "Outgoing": [10]},
            {"type": "/EE/Types/Engine/EndDialogueNode", "Id": 10}
        ]);
        let raw = serde_json::to_vec(&json).expect("json");
        let graph = KimDialogueGraph::parse("Eleanor", &raw).expect("parse");
        let mut loc = HashMap::new();
        loc.insert("open".into(), "How do you feel about us?".into());
        loc.insert(
            "c_nodate".into(),
            "Let's stay strictly professional.".into(),
        );
        loc.insert("c_dating".into(), "I want to be with you.".into());
        loc.insert("c_platonic".into(), "You're a great friend.".into());

        // 1. Eleanor IS the selected romance target -> picks c_dating (3) even though c_nodate gives more Chem,
        //    and flags c_nodate (2) as `locks_out_romance`.
        let rom_sol = solve_kim_conversation(&KimSolveInput {
            graph: &graph,
            loc: &loc,
            convo_id: "EleanorRank4Convo1",
            account_state: None,
            visited_nodes: &[],
            session_flag_deltas: &BTreeMap::new(),
            session_counter_deltas: &BTreeMap::new(),
            flag_overrides: &BTreeMap::new(),
            mode: KimOptimizeMode::RomanceAndTrust,
            is_romance_target: true,
            avoid_romance: false,
            completed: false,
            is_preview: false,
        });
        assert_eq!(rom_sol.steps[0].node_id, 3);
        assert!(rom_sol.is_romance_target);
        assert!(
            rom_sol.steps[0]
                .traps
                .iter()
                .any(|t| t.node_id == 2 && t.locks_out_romance)
        );

        // 2. Another Protoframe is the romance target (`avoid_romance: true`) -> avoids EleanorDating (3)!
        let platonic_sol = solve_kim_conversation(&KimSolveInput {
            graph: &graph,
            loc: &loc,
            convo_id: "EleanorRank4Convo1",
            account_state: None,
            visited_nodes: &[],
            session_flag_deltas: &BTreeMap::new(),
            session_counter_deltas: &BTreeMap::new(),
            flag_overrides: &BTreeMap::new(),
            mode: KimOptimizeMode::MaxChemistry,
            is_romance_target: false,
            avoid_romance: true,
            completed: false,
            is_preview: false,
        });
        assert_ne!(platonic_sol.steps[0].node_id, 3);
        assert!(platonic_sol.avoid_romance);
        assert!(platonic_sol.steps[0].traps.iter().any(|t| t.node_id == 3));
    }

    #[test]
    fn solver_counts_visited_inc_counter_exactly_once_at_and_after_root() {
        // Start(0) -> IncCounter(1, "Trust 1") -> CheckCounter(2, >= 2 -> 3 high, else -> 4 low) -> End(5)
        let json = serde_json::json!([
            {"type": "/EE/Types/Engine/StartDialogueNode", "Id": 0, "Content": "ArthurCounterConvo", "Outgoing": [1]},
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
            {"type": "/EE/Types/Engine/PlayerChoiceDialogueNode", "Id": 3, "LocTag": "high_choice", "Outgoing": [5]},
            {"type": "/EE/Types/Engine/PlayerChoiceDialogueNode", "Id": 4, "LocTag": "low_choice", "Outgoing": [5]},
            {"type": "/EE/Types/Engine/EndDialogueNode", "Id": 5}
        ]);
        let raw = serde_json::to_vec(&json).expect("json");
        let graph = KimDialogueGraph::parse("Arthur", &raw).expect("parse");
        let mut loc = HashMap::new();
        loc.insert("high_choice".into(), "High trust branch".into());
        loc.insert("low_choice".into(), "Low trust branch".into());

        // Visiting node 1 (solve_root = 1): Trust starts at 0, +1 = 1 (< 2) => must pick low_choice (4), NOT double-count to 2!
        let at_inc = solve_kim_conversation(&KimSolveInput {
            graph: &graph,
            loc: &loc,
            convo_id: "ArthurCounterConvo",
            account_state: None,
            visited_nodes: &[0, 1],
            session_flag_deltas: &BTreeMap::new(),
            session_counter_deltas: &BTreeMap::new(),
            flag_overrides: &BTreeMap::new(),
            mode: KimOptimizeMode::MaxChemistry,
            is_romance_target: false,
            avoid_romance: false,
            completed: false,
            is_preview: false,
        });
        assert_eq!(at_inc.steps.len(), 1);
        assert_eq!(at_inc.steps[0].node_id, 4);

        // With prior completed-convo session delta Trust = +1, visiting node 1 brings Trust to 2 => high_choice (3).
        let mut prior_counters = BTreeMap::new();
        prior_counters.insert("Trust".to_owned(), 1);
        let at_threshold = solve_kim_conversation(&KimSolveInput {
            graph: &graph,
            loc: &loc,
            convo_id: "ArthurCounterConvo",
            account_state: None,
            visited_nodes: &[0, 1],
            session_flag_deltas: &BTreeMap::new(),
            session_counter_deltas: &prior_counters,
            flag_overrides: &BTreeMap::new(),
            mode: KimOptimizeMode::MaxChemistry,
            is_romance_target: false,
            avoid_romance: false,
            completed: false,
            is_preview: false,
        });
        assert_eq!(at_threshold.steps.len(), 1);
        assert_eq!(at_threshold.steps[0].node_id, 3);
    }

    #[test]
    fn solver_bounds_deep_acyclic_graph_without_panicking() {
        let depth = MAX_SOLVER_DEPTH + 40;
        let mut nodes = Vec::with_capacity(depth + 2);
        nodes.push(serde_json::json!({
            "type": "/EE/Types/Engine/StartDialogueNode",
            "Id": 0,
            "Content": "DeepConvo",
            "Outgoing": [1]
        }));
        for i in 1..=depth {
            nodes.push(serde_json::json!({
                "type": "/EE/Types/Engine/DialogueNode",
                "Id": i,
                "Outgoing": [i + 1]
            }));
        }
        nodes.push(serde_json::json!({
            "type": "/EE/Types/Engine/EndDialogueNode",
            "Id": depth + 1
        }));
        let raw = serde_json::to_vec(&nodes).expect("json");
        let graph = KimDialogueGraph::parse("Arthur", &raw).expect("parse");
        let sol = solve_kim_conversation(&KimSolveInput {
            graph: &graph,
            loc: &HashMap::new(),
            convo_id: "DeepConvo",
            account_state: None,
            visited_nodes: &[],
            session_flag_deltas: &BTreeMap::new(),
            session_counter_deltas: &BTreeMap::new(),
            flag_overrides: &BTreeMap::new(),
            mode: KimOptimizeMode::MaxChemistry,
            is_romance_target: false,
            avoid_romance: false,
            completed: false,
            is_preview: false,
        });
        assert!(sol.error.is_some());
    }
}
