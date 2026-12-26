// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Layer-2 structural verification: codegen.
//!
//! `verify::check` (layer 1) only proves a candidate *compiles*. A
//! file can compile and still be the wrong card — wrong colour,
//! wrong power, a keyword silently dropped. Layer 2 closes that gap
//! for the structurally-checkable subset (T1/T2): instantiate the
//! candidate's `register()`, pull the `CardDefinition` back out, and
//! diff its characteristics against the Scryfall row the prompt was
//! built from.
//!
//! # Why codegen instead of a checker binary
//!
//! The candidate lives in `arcana-cards`'s scratch module
//! (`generated::_scratch::candidate`). `arcana-cards` depends only
//! on `arcana-core` — it cannot call an `arcana-gen` helper. And a
//! standalone bin that statically referenced `candidate::register`
//! would fail to compile whenever the scratch holds the `_noop`
//! bootstrap stub (fresh clone, pre-verify), poisoning ordinary
//! `cargo build`. So layer 2 is a `#[cfg(test)]` module *appended
//! to the candidate source itself*, emitting self-contained
//! `arcana-core`-only assertions. `cargo check` (layer 1) skips
//! `#[cfg(test)]` entirely, so the two layers stay independent;
//! `cargo test` runs the appended `structural` test.
//!
//! # Scope / honesty
//!
//! This is deliberately a *fingerprint* diff, not a semantic proof.
//! It catches the failure modes that matter at T1/T2 — wrong
//! identity, colour, type, P/T, dropped evergreen keyword — and
//! stays silent on what it cannot check robustly (parametrised
//! keywords like `Ward(_)`, ability bodies, non-integer P/T). A
//! green layer 2 means "the card's bones match Scryfall", not "the
//! rules text is correctly implemented".
//!
//! For T3 triggered cards it adds a *structural* trigger check: a
//! card whose oracle text introduces a triggered ability must
//! register at least that many `TriggeredAbilityDef`s, and — for
//! oracle phrasings that map unambiguously to one `TriggerCondition`
//! variant — at least one ability must carry that variant. This
//! closes the dominant T3 failure (the trigger silently dropped, the
//! card generated as a vanilla creature). It still does not verify
//! the trigger's *effect* — that stays a job for the semantic audit.

use crate::bakeoff::DumpRow;
use crate::scryfall::type_part;

/// The structural fingerprint a candidate must match. Built from a
/// [`DumpRow`]; rendered to Rust assertions by [`render_harness`].
#[derive(Debug, Clone)]
pub struct Expected {
    pub name: String,
    /// `Some(mv)` asserts `mana_cost` is present with that mana
    /// value; `None` asserts `mana_cost` is `None` (lands).
    pub mana_value: Option<u32>,
    /// The front face's mana symbols, sorted: `{1}{G}{U}` is not
    /// `{1}{G/U}{G/U}`, though their mana values agree. `None` for no cost,
    /// or for a symbol the engine cannot express.
    pub mana_symbols: Option<Vec<String>>,
    /// W, U, B, R, G membership.
    pub colors: [bool; 5],
    pub is_creature: bool,
    pub is_instant: bool,
    pub is_sorcery: bool,
    pub is_artifact: bool,
    pub is_enchantment: bool,
    pub is_land: bool,
    pub is_planeswalker: bool,
    /// The rest of the front face's type line: Kindred, Battle, the
    /// supertypes and the subtypes. `None` is not asserted.
    pub type_line: Option<ExpectedTypes>,
    /// `Some(Some(n))` → assert `Fixed(n)`. `Some(None)` → assert
    /// the field is `None`. `None` → don't assert (non-integer
    /// P/T like `*`).
    pub power: Option<Option<i32>>,
    pub toughness: Option<Option<i32>>,
    /// A printed `*` is `Some(0)` and a printed `1+*` is `Some(1)`: the
    /// field is asserted to be `Star` or `StarPlus(1)`, not a number in
    /// its place (A1.5fr).
    pub power_star: Option<i32>,
    pub toughness_star: Option<i32>,
    /// Starting loyalty and defense, read as `power` is: a planeswalker
    /// landed with a guessed loyalty passed every other check.
    pub loyalty: Option<Option<i32>>,
    pub defense: Option<Option<i32>>,
    /// The second face of a two-faced card, checked against the registered
    /// alternate face if the card has one.
    pub other_face: Option<ExpectedFace>,
    /// Evergreen `KeywordAbility` unit-variant idents that must be
    /// present. Non-mappable Scryfall keywords are dropped here
    /// rather than risk a false negative — see module docs.
    pub keywords: Vec<&'static str>,
    /// Land-subtype names (`"Forest"`, …) the card must carry as
    /// `KeywordAbility::Landwalk(<interned subtype>)`. Asserted with a
    /// guarded match that resolves the interned name back to a string.
    pub landwalk: Vec<&'static str>,
    /// Lower bound on the card's `triggered_abilities` count, derived
    /// from the number of trigger-introducing oracle lines. `0` for
    /// cards with no triggered ability — no assertion is emitted.
    /// Asserted as `>=` (never `==`): keyword-synthesised triggers can
    /// only add to the count, so an exact check would false-fail.
    pub min_triggered_abilities: usize,
    /// `TriggerCondition` variant idents at least one registered
    /// triggered ability must match. Populated only for oracle
    /// phrasings that map unambiguously to a single variant
    /// (self-dies, self-enters, "whenever you cast", upkeep). Ambiguous
    /// phrasings (bare "attacks", "a creature enters") are dropped —
    /// same discipline as parametrised keywords — and rely on the
    /// `min_triggered_abilities` presence check alone.
    pub trigger_kinds: Vec<&'static str>,
}

/// What the second face of a two-faced card must be registered with. Each
/// field reads as its namesake on [`Expected`]; an outer `None` is not asserted.
#[derive(Debug, Clone, PartialEq)]
pub struct ExpectedFace {
    /// `Some(None)`: the face has no mana cost.
    pub mana_symbols: Option<Option<Vec<String>>>,
    /// `None` for a face Scryfall lists no colors for (an Adventure, a split half).
    pub colors: Option<[bool; 5]>,
    pub power: Option<Option<i32>>,
    pub toughness: Option<Option<i32>>,
    pub power_star: Option<i32>,
    pub toughness_star: Option<i32>,
    pub loyalty: Option<Option<i32>>,
    /// The face's whole type line.
    pub type_line: Option<ExpectedTypes>,
}

/// A face's type line: a Lesson landed without its subtype, a Kindred
/// instant as a plain instant and a Snow creature without its supertype, and
/// each passed every other check.
#[derive(Debug, Clone, PartialEq)]
pub struct ExpectedTypes {
    /// The words before the dash, each one of [`TYPE_WORDS`].
    pub words: Vec<String>,
    /// The subtypes, sorted.
    pub subtypes: Vec<String>,
}

/// Each card type and supertype the engine holds, and the `Characteristics`
/// expression that reads it. The first seven are the `is_*` flags of [`Expected`].
const TYPE_WORDS: [(&str, &str); 13] = [
    ("Creature", "types.is_creature()"),
    ("Instant", "types.is_instant()"),
    ("Sorcery", "types.is_sorcery()"),
    ("Artifact", "types.is_artifact()"),
    ("Enchantment", "types.is_enchantment()"),
    ("Land", "types.is_land()"),
    ("Planeswalker", "types.is_planeswalker()"),
    ("Kindred", "types.has(TypeLine::KINDRED)"),
    ("Battle", "types.is_battle()"),
    ("Basic", "supertypes.is_basic()"),
    ("Legendary", "supertypes.is_legendary()"),
    ("Snow", "supertypes.is_snow()"),
    ("World", "supertypes.is_world()"),
];

impl ExpectedTypes {
    /// `None` for a line with a word the engine has no type for (a Hero, a
    /// Conspiracy) or a subtype that is not a plain word ("Human?").
    pub fn parse(line: &str) -> Option<Self> {
        let (left, right) = line.split_once(" — ").unwrap_or((line, ""));
        let words: Vec<String> =
            left.split_whitespace().map(|w| if w == "Tribal" { "Kindred" } else { w }.to_string()).collect();
        if !words.iter().all(|w| TYPE_WORDS.iter().any(|(known, _)| known == w)) {
            return None;
        }
        // Time Lord is the one subtype of two words (CR 205.3m).
        let right = right.replace("Time Lord", "Time_Lord");
        let mut subtypes: Vec<String> = right.split_whitespace().map(|s| s.replace('_', " ")).collect();
        if !subtypes.iter().all(|s| s.chars().all(|c| c.is_alphabetic() || " '-".contains(c))) {
            return None;
        }
        subtypes.sort();
        Some(Self { words, subtypes })
    }

    /// The assertions for the `Characteristics` expression `face`, leaving
    /// out the first `skip` of [`TYPE_WORDS`].
    fn assertions(&self, face: &str, label: &str, skip: usize) -> String {
        let mut a = String::new();
        for (word, read) in &TYPE_WORDS[skip..] {
            let want = self.words.iter().any(|w| w == word);
            a.push_str(&format!(
                "        if {face}.{read} != {want} {{\n\
                 \x20           bad.push(format!(\"{label}{word}: got {{}}, want {want}\", {face}.{read}));\n\
                 \x20       }}\n",
            ));
        }
        let want = &self.subtypes;
        a.push_str(&format!(
            "        {{\n\
             \x20           let mut got: Vec<&str> = {face}.subtypes.iter()\n\
             \x20               .filter_map(|s| reg.interner().resolve(s)).collect();\n\
             \x20           got.sort();\n\
             \x20           let want: Vec<&str> = vec!{want:?};\n\
             \x20           if got != want {{ bad.push(format!(\"{label}subtypes: got {{got:?}}, want {{want:?}}\")); }}\n\
             \x20       }}\n",
        ));
        a
    }
}

/// A cost's symbols in a fixed order, or `None` for one the engine cannot express.
fn sorted_symbols(cost: &str) -> Option<Vec<String>> {
    let cost = arcana_core::mana::ManaCost::parse(cost).ok()?;
    let mut symbols: Vec<_> = cost.components.iter().map(|m| m.to_string()).collect();
    symbols.sort();
    Some(symbols)
}

fn color_flags(colors: &[String]) -> [bool; 5] {
    ["W", "U", "B", "R", "G"].map(|c| colors.iter().any(|x| x == c))
}

impl Expected {
    /// Derive the fingerprint from a manifest row. Mirrors
    /// `scryfall`'s type-line splitting so a subtype that shares a
    /// type's text can't false-positive.
    ///
    /// `oracle` is the card's authoritative Scryfall oracle text (the
    /// caller pulls it from the dumped prompt). An empty `oracle`
    /// degrades cleanly to "no trigger assertions" — never a false
    /// quarantine — matching the dynamic-literal gate's policy.
    pub fn from_row(row: &DumpRow, oracle: &str) -> Self {
        // A multi-face card (DFC / transform / adventure / split-name)
        // registers ONLY its front face as the base; the back lives in an
        // `AlternateFace` (or is GAP'd debt). Scryfall reports the COMBINED
        // name (`"Front // Back"`), the combined type line
        // (`"Front types // Back types"`), and the combined keyword set —
        // so every front-scoped expectation must look at the front half
        // alone. The `" // "` separator is the authoritative, shape-agnostic
        // signal (Scryfall never puts it in a single-face name/type line),
        // which is why this is driven off the separator rather than an
        // enumerated shape list: it catches transforming Sagas and
        // non-creature-front transforms (Land/Artifact/Enchantment//Creature)
        // that no fixed shape list anticipated.
        let multiface =
            row.name.contains(" // ") || row.type_line.contains(" // ");
        let tp = type_part(front_face(&row.type_line));
        let has = |t: &str| tp.contains(t);
        // For multi-face shapes whose registered base is the front
        // face (Adventure / MDFC), the generated card implements only
        // the front face — the back/adventure half is an
        // `AlternateFace` (or GAP'd engine debt). The joined oracle
        // carries BOTH faces' text (separated by `\n---\n`), so
        // deriving trigger expectations from the whole thing would
        // demand triggers the front-face card legitimately doesn't
        // carry. Scope the trigger derivation to the front face.
        // Instant/Sorcery-only spells can carry real triggered abilities (cycle
        // triggers like Deem Worthy, cast triggers like Empyrial Storm, or
        // graveyard triggers like Punishing Fire), which MUST stay checked.
        // Only paragraphs phrased as spell-created delayed triggers ("When you
        // next…", "Whenever … this turn", "At the beginning of the next…")
        // resolve via `Effect::*` rather than `CardDefinition::triggered_abilities`.
        let is_spell_only = (has("Instant") || has("Sorcery"))
            && !has("Creature")
            && !has("Artifact")
            && !has("Enchantment")
            && !has("Land")
            && !has("Planeswalker");
        let trig_source = front_face_oracle(multiface, oracle);
        let mut trig_lines = trigger_lines(&trig_source);
        if is_spell_only {
            trig_lines.retain(|l| !is_spell_delayed_trigger_line(l));
        }

        // Multi-face cards: Scryfall's top-level `keywords` is the COMBINED
        // set across both faces, but the generated card implements only the
        // front face. When the front face isn't the keyword-bearer (e.g. a
        // Battle front whose keywords all live on the back-face creature, or
        // a transforming Saga whose evergreen keywords sit on the creature
        // back), asserting the combined keywords false-quarantines a correct
        // card. The manifest can't attribute a keyword to a face, so —
        // consistent with the front-scoped trigger derivation above — drop
        // the keyword/landwalk assertion for any multi-face card (degrade to
        // "no keyword assertion", never a false fail).
        let faces_only = multiface;

        // Mana value: Scryfall `cmc` is an integer for everything
        // T1/T2 touches (no X costs reach this path). A card with
        // no mana cost (land) must have `mana_cost: None`.
        let mana_value = if row.mana_cost.is_some() {
            Some(row.cmc.round() as u32)
        } else {
            None
        };

        let mana_symbols = row.mana_cost.as_deref().and_then(|c| sorted_symbols(front_face(c)));
        let other_face = row.other_face.as_ref().map(|face| ExpectedFace {
            mana_symbols: match face.mana_cost.as_deref() {
                None | Some("") => Some(None),
                Some(cost) => sorted_symbols(cost).map(Some),
            },
            colors: face.colors.as_deref().map(color_flags),
            power: pt_expectation(true, &face.power),
            toughness: pt_expectation(true, &face.toughness),
            power_star: star_expectation(true, &face.power),
            toughness_star: star_expectation(true, &face.toughness),
            loyalty: pt_expectation(true, &face.loyalty),
            type_line: face.type_line.as_deref().and_then(ExpectedTypes::parse),
        });

        Self {
            name: expected_base_name(row),
            mana_value,
            mana_symbols,
            colors: color_flags(&row.colors),
            is_creature: has("Creature"),
            is_instant: has("Instant"),
            is_sorcery: has("Sorcery"),
            is_artifact: has("Artifact"),
            is_enchantment: has("Enchantment"),
            is_land: has("Land"),
            is_planeswalker: has("Planeswalker"),
            type_line: ExpectedTypes::parse(front_face(&row.type_line)),
            power: pt_expectation(row.is_creature_row(), &row.power),
            toughness: pt_expectation(row.is_creature_row(), &row.toughness),
            power_star: star_expectation(row.is_creature_row(), &row.power),
            toughness_star: star_expectation(row.is_creature_row(), &row.toughness),
            loyalty: pt_expectation(true, &row.loyalty),
            defense: pt_expectation(true, &row.defense),
            other_face,
            keywords: if faces_only {
                Vec::new()
            } else {
                row.keywords.iter().filter_map(|k| evergreen_variant(k)).collect()
            },
            landwalk: if faces_only {
                Vec::new()
            } else {
                row.keywords.iter().filter_map(|k| landwalk_subtype(k)).collect()
            },
            trigger_kinds: confident_trigger_kinds(&trig_lines, &row.name),
            min_triggered_abilities: trig_lines.len(),
        }
    }
}

impl DumpRow {
    fn is_creature_row(&self) -> bool {
        // Front-face scoped: a `Land // Creature` transform registers a
        // non-creature front, so its P/T expectation must be skipped.
        type_part(front_face(&self.type_line)).contains("Creature")
    }
}

/// The front face of a multi-face string (name or type line). Scryfall
/// joins the two faces with `" // "`; single-face strings are returned
/// unchanged. This is the one shape-agnostic signal used throughout the
/// front-scoped expectations above.
fn front_face(s: &str) -> &str {
    s.split_once(" // ").map(|(front, _back)| front).unwrap_or(s)
}

/// The portion of the oracle text the registered base face is
/// responsible for. For Adventure / MDFC the joined oracle carries
/// both faces separated by `\n---\n` (see
/// `Card::effective_oracle_text`); the generated card implements only
/// the front face, so trigger expectations must be derived from the
/// front-face text alone. Single-face shapes return the oracle
/// unchanged.
fn front_face_oracle(multiface: bool, oracle: &str) -> String {
    if multiface {
        if let Some((front, _back)) = oracle.split_once("\n---\n") {
            return front.to_string();
        }
    }
    oracle.to_string()
}

/// The base-characteristics name the engine registers for this card,
/// which is what the layer-2 harness checks against `def.name`.
///
/// Most cards register their full printed name. Multi-face cards whose
/// *front* face is the registered base (Adventure and MDFC — the card
/// is the front-face permanent, the back/adventure half lives in an
/// `AlternateFace`) register only the front-face name. Scryfall's
/// `name` for those is the combined `"Front // Back"`, so the
/// assertion must compare against the front-face portion or it
/// false-fails on every such card.
///
/// Split cards (combined name registered via
/// `combine_split_characteristics`) are Tier-4 / out of scope and
/// never reach this harness, so they need no special case here.
fn expected_base_name(row: &DumpRow) -> String {
    // Any `"Front // Back"` name registers only the front face as the base
    // (Adventure / MDFC / Transform / Battle / transforming Saga). Split
    // cards — which register the COMBINED name — are Tier-4 / out of scope
    // and never reach this harness, so the `" // "` split is unambiguous here.
    front_face(&row.name).to_string()
}

/// `Some(Some(n))` for an integer P/T on a creature, `Some(None)`
/// for an absent P/T on a creature (rare but valid), `None` to skip
/// the assertion (non-creature, or a value that is not a number; a `*`
/// is [`star_expectation`]'s).
fn pt_expectation(is_creature: bool, raw: &Option<String>) -> Option<Option<i32>> {
    if !is_creature {
        return None;
    }
    match raw {
        None => Some(None),
        Some(s) => match s.parse::<i32>() {
            Ok(n) => Some(Some(n)),
            Err(_) => None, // "*", "1+*", "?", "3.5"
        },
    }
}

/// `Some(0)` for a printed `*` on a creature and `Some(n)` for `n+*`, which
/// is also printed `*+n`; `None` for a number and for whatever else is printed
/// (`?`, `*²`, `7-*`).
fn star_expectation(is_creature: bool, raw: &Option<String>) -> Option<i32> {
    let raw = raw.as_deref().filter(|_| is_creature)?;
    if raw == "*" {
        return Some(0);
    }
    raw.strip_suffix("+*").or_else(|| raw.strip_prefix("*+"))?.parse().ok().filter(|n| *n > 0)
}

/// Map a Scryfall keyword string to the matching `KeywordAbility`
/// unit-variant ident, or `None` if it's not an evergreen unit
/// variant (parametrised keywords like Ward/Equip carry data we
/// can't reconstruct from the manifest, so we don't assert them).
fn evergreen_variant(scryfall_kw: &str) -> Option<&'static str> {
    Some(match scryfall_kw.to_lowercase().as_str() {
        "flying" => "Flying",
        "first strike" => "FirstStrike",
        "double strike" => "DoubleStrike",
        "deathtouch" => "Deathtouch",
        "defender" => "Defender",
        "haste" => "Haste",
        "hexproof" => "Hexproof",
        "indestructible" => "Indestructible",
        "lifelink" => "Lifelink",
        "menace" => "Menace",
        "reach" => "Reach",
        "trample" => "Trample",
        "vigilance" => "Vigilance",
        "flash" => "Flash",
        "shroud" => "Shroud",
        // Pass 2 — static per-pairing evasion, fully enforced.
        "fear" => "Fear",
        "intimidate" => "Intimidate",
        "shadow" => "Shadow",
        "horsemanship" => "Horsemanship",
        "skulk" => "Skulk",
        // Pass 3.1 — damage-as-counters, fully enforced. (`Toxic` is
        // parametrised `Toxic(u8)`; like Ward its N isn't in the
        // Scryfall keyword list, so it's dropped — not asserted.)
        "wither" => "Wither",
        "infect" => "Infect",
        // Pass 3.2 — death-triggered, fully enforced. (`Afterlife` is
        // parametrised `Afterlife(u32)`; its N is in rules text, not
        // the Scryfall keyword list, so dropped like Toxic/Ward.)
        "undying" => "Undying",
        "persist" => "Persist",
        // Pass 3.3 — attack/combat-damage triggered, fully enforced.
        // (`Renown` is parametrised `Renown(u32)`; N is in rules
        // text, so dropped like Toxic/Afterlife.)
        "exalted" => "Exalted",
        "battle cry" => "BattleCry",
        "mentor" => "Mentor",
        "dethrone" => "Dethrone",
        "enlist" => "Enlist",
        // Pass 3.4 — block-time combat statics, fully enforced.
        // (`Rampage`/`Bushido` are parametrised; N is in rules text,
        // dropped like Toxic/Renown.)
        "flanking" => "Flanking",
        "provoke" => "Provoke",
        // Pass 3.5 — ETB scaling, fully enforced. (Modular/Graft/
        // Bloodthirst/Devour/Amplify are parametrised; N is in rules
        // text, dropped like Toxic/Renown/Rampage.)
        "sunburst" => "Sunburst",
        "unleash" => "Unleash",
        "riot" => "Riot",
        // Pass 3.6 — long tail, fully implemented or recognized with
        // a documented Phase-1 policy. (Fading/Vanishing are
        // parametrised; N is in rules text, dropped like Toxic.
        // Banding stays deferred — not asserted, cards quarantined.)
        "evolve" => "Evolve",
        // `soulshift` is parametrised `Soulshift(u8)` (N in rules
        // text) → dropped like Toxic/Renown, asserted by neither.
        // `scavenge` is parametrised `Scavenge(ManaCost)` (cost in
        // rules text) → dropped like Cycling/Ward, asserted by neither
        // (Pass 4.4b made it a real graveyard activated ability).
        "changeling" => "Changeling",
        // A1.5le — prowess is engine-side from the keyword alone; cascade
        // is the keyword and a `cascade_trigger_def` (layer 3 counts those).
        "prowess" => "Prowess",
        "cascade" => "Cascade",
        // Pass 3.8 — Banding recognized (choice-control; Phase-1
        // inert, documented DEBT). Asserted like any unit keyword.
        "banding" => "Banding",
        // Pass 3.7 — Warp is a deferred marker: assert it so a card
        // carrying it must emit `KeywordAbility::Warp` and the L3
        // honesty guard quarantines it (Ward/Cycling are
        // parametrised → dropped like Toxic, asserted by neither).
        "warp" => "Warp",
        _ => return None,
    })
}

/// Map a Scryfall landwalk keyword to the basic land-subtype name it
/// references. `KeywordAbility::Landwalk` carries the interned subtype
/// (`"Forest"`…), so L2 asserts that exact type. The generic
/// `"Landwalk"` umbrella Scryfall also emits is intentionally dropped
/// (returns `None`) — the specific `"<type>walk"` entry certifies it.
fn landwalk_subtype(scryfall_kw: &str) -> Option<&'static str> {
    Some(match scryfall_kw.to_lowercase().as_str() {
        "plainswalk" => "Plains",
        "islandwalk" => "Island",
        "swampwalk" => "Swamp",
        "mountainwalk" => "Mountain",
        "forestwalk" => "Forest",
        _ => return None,
    })
}

/// Strip `(reminder text)` from an oracle string. A local copy of
/// `classifier::strip_reminder_text` — keeping this module standalone
/// matters more than de-duplicating ten lines.
fn strip_reminder(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth: u32 = 0;
    for ch in s.chars() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out
}

/// The lower-cased oracle lines that introduce a triggered ability.
/// Mirrors `classifier::has_triggered_ability`'s per-line scan: MTG
/// separates ability paragraphs with `\n`, and a trigger word only
/// counts at the start of its line (so "destroy ~ when ..." riders
/// and reminder text don't false-positive).
fn trigger_lines(oracle: &str) -> Vec<String> {
    let stripped = strip_reminder(oracle);
    stripped
        .lines()
        .map(|l| l.trim_start().to_lowercase())
        .filter(|l| {
            ["when ", "whenever ", "at the beginning", "at the end"]
                .iter()
                .any(|t| l.starts_with(t))
        })
        .collect()
}

/// True when a lower-cased trigger-word paragraph on an Instant/Sorcery-only
/// spell is a spell-created delayed trigger (resolved via `Effect::*` such as
/// `NextCastThisTurn` / `EachCastThisTurn` / `DelayedAction`) rather than a
/// `CardDefinition::triggered_abilities` entry (cycle, cast, or graveyard
/// triggers).
fn is_spell_delayed_trigger_line(line: &str) -> bool {
    line.starts_with("when you next ")
        || line.starts_with("at the beginning of the next ")
        || line.starts_with("at the beginning of your next ")
        || line.starts_with("at the end of ")
        || (line.starts_with("at the beginning of") && line.contains(" this turn"))
        || (line.starts_with("whenever ") && line.contains(" this turn"))
        || (line.starts_with("when ")
            && line.contains(" this turn")
            && !line.starts_with("when you cast ")
            && !line.starts_with("when you cycle "))
}

/// Strip `"quoted ability text"` from a trigger line so triggers granted to
/// tokens or other objects (e.g. Queen Brahne's Wizard token with `"Whenever
/// you cast a noncreature spell, ..."`) don't register as expected trigger
/// kinds on the parent card itself.
fn strip_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_quotes = false;
    for ch in s.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if !in_quotes {
            out.push(ch);
        }
    }
    out
}

/// Map trigger lines to `TriggerCondition` variant idents, keeping
/// only the phrasings that pin to exactly one variant. `card_name`
/// disambiguates a *self* trigger ("When <name> enters") from a
/// filtered one ("Whenever a creature enters"), which the engine
/// models as `SelfEntersBattlefield` vs `ZoneChange` respectively.
/// Anything ambiguous (bare "attacks" — `SelfAttacks` vs
/// `CreatureAttacks`; "end step" — `StepBegins` vs `PhaseBegins`) is
/// dropped: presence is still enforced via `min_triggered_abilities`.
fn confident_trigger_kinds(lines: &[String], card_name: &str) -> Vec<&'static str> {
    let name = card_name.to_lowercase();
    let mut kinds: Vec<&'static str> = Vec::new();
    let add = |k: &'static str, kinds: &mut Vec<&'static str>| {
        if !kinds.contains(&k) {
            kinds.push(k);
        }
    };
    for raw_line in lines {
        let line = strip_quoted(raw_line);
        let self_verb = |verb: &str| {
            line.contains(&format!("{name} {verb}"))
                || line.contains(&format!("this creature {verb}"))
                || line.contains(&format!("this permanent {verb}"))
        };
        if self_verb("dies") {
            add("SelfDies", &mut kinds);
        }
        if self_verb("enters") {
            let uses_custom_entry_gate =
                line.contains("if you cast it") || line.contains("from your hand");
            add(
                if uses_custom_entry_gate {
                    "SelfEntersBattlefieldOrCustom"
                } else {
                    "SelfEntersBattlefield"
                },
                &mut kinds,
            );
        }
        if line.contains("whenever you cast")
            || line.contains("whenever an opponent casts")
            || line.contains("whenever a player casts")
        {
            add("SpellCast", &mut kinds);
        }
        if line.starts_with("at the beginning of") && line.contains("upkeep") {
            add("StepBegins", &mut kinds);
        }
    }
    kinds
}

/// Render the `#[cfg(test)]` structural-assertion module to append
/// to a candidate's source. Self-contained: uses only `arcana_core`
/// and `std`. Collects every mismatch and fails once with the full
/// list, so a `cargo test` failure names exactly what diverged.
pub fn render_harness(exp: &Expected) -> String {
    let mut a = String::new();

    // name — bind the expected string as a local so the Debug-
    // quoted literal is only substituted once (into a `let`), never
    // embedded inside another string literal.
    a.push_str(&format!(
        "        let want_name = {n:?};\n\
         \x20       match reg.interner().resolve(def.name) {{\n\
         \x20           Some(s) if s == want_name => {{}}\n\
         \x20           Some(other) => bad.push(format!(\"name: got {{other:?}}, want {{want_name:?}}\")),\n\
         \x20           None => bad.push(\"name: interner could not resolve def.name\".into()),\n\
         \x20       }}\n",
        n = exp.name,
    ));

    // mana value
    match exp.mana_value {
        Some(mv) => a.push_str(&format!(
            "        match def.base_characteristics.mana_cost.as_ref().map(|m| m.mana_value()) {{\n\
             \x20           Some({mv}) => {{}}\n\
             \x20           got => bad.push(format!(\"mana_value: got {{got:?}}, want Some({mv})\")),\n\
             \x20       }}\n",
        )),
        None => a.push_str(
            "        if def.base_characteristics.mana_cost.is_some() {\n\
             \x20           bad.push(\"mana_cost: got Some(_), want None (no mana cost)\".into());\n\
             \x20       }\n"
                .into(),
        ),
    }

    if let Some(symbols) = &exp.mana_symbols {
        a.push_str(&format!(
            "        if let Some(cost) = def.base_characteristics.mana_cost.as_ref() {{\n\
             \x20           let mut got: Vec<String> = cost.components.iter().map(|m| m.to_string()).collect();\n\
             \x20           got.sort();\n\
             \x20           let want: Vec<&str> = vec!{symbols:?};\n\
             \x20           if got != want {{ bad.push(format!(\"mana_cost: got {{got:?}}, want {{want:?}}\")); }}\n\
             \x20       }}\n",
        ));
    }

    // colors
    for (i, (col, want)) in
        ["White", "Blue", "Black", "Red", "Green"].iter().zip(exp.colors).enumerate()
    {
        let _ = i;
        a.push_str(&format!(
            "        if def.base_characteristics.colors.contains(Color::{col}) != {want} {{\n\
             \x20           bad.push(format!(\"color {col}: got {{}}, want {want}\", \
             def.base_characteristics.colors.contains(Color::{col})));\n\
             \x20       }}\n",
        ));
    }

    // type flags
    for (method, want) in [
        ("is_creature", exp.is_creature),
        ("is_instant", exp.is_instant),
        ("is_sorcery", exp.is_sorcery),
        ("is_artifact", exp.is_artifact),
        ("is_enchantment", exp.is_enchantment),
        ("is_land", exp.is_land),
        ("is_planeswalker", exp.is_planeswalker),
    ] {
        a.push_str(&format!(
            "        if def.base_characteristics.types.{method}() != {want} {{\n\
             \x20           bad.push(format!(\"{method}: got {{}}, want {want}\", \
             def.base_characteristics.types.{method}()));\n\
             \x20       }}\n",
        ));
    }

    let base = "def.base_characteristics";
    if let Some(types) = &exp.type_line {
        a.push_str(&types.assertions(base, "", 7));
    }

    // power / toughness
    a.push_str(&pt_assertion(base, "power", exp.power));
    a.push_str(&pt_assertion(base, "toughness", exp.toughness));
    a.push_str(&star_assertion(base, "power", exp.power_star));
    a.push_str(&star_assertion(base, "toughness", exp.toughness_star));

    // starting loyalty, and the defense counters a battle enters with
    a.push_str(&number_assertion(&format!("{base}.loyalty"), "loyalty", exp.loyalty));
    a.push_str(&number_assertion(
        "match def.enters_with.iter().map(|spec| match spec {\n\
         \x20               EntersWithSpec::Counters { kind: CounterKind::Defense, count } => *count as i32,\n\
         \x20               _ => 0,\n\
         \x20           }).sum::<i32>() { 0 => None, n => Some(n) }",
        "defense",
        exp.defense,
    ));

    // the other face, as far as the card registers one
    if let Some(face) = &exp.other_face {
        let mut f = String::new();
        match &face.mana_symbols {
            None => {}
            Some(None) => f.push_str(
                "        if other.mana_cost.is_some() {\n\
                 \x20           bad.push(\"other face mana_cost: got Some(_), want None\".into());\n\
                 \x20       }\n",
            ),
            Some(Some(symbols)) => f.push_str(&format!(
                "        {{\n\
                 \x20           let mut got: Vec<String> = other.mana_cost.iter()\n\
                 \x20               .flat_map(|c| c.components.iter().map(|m| m.to_string())).collect();\n\
                 \x20           got.sort();\n\
                 \x20           let want: Vec<&str> = vec!{symbols:?};\n\
                 \x20           if other.mana_cost.is_none() || got != want {{\n\
                 \x20               bad.push(format!(\"other face mana_cost: got {{:?}}, want {{want:?}}\", other.mana_cost));\n\
                 \x20           }}\n\
                 \x20       }}\n",
            )),
        }
        if let Some(colors) = face.colors {
            for (col, want) in ["White", "Blue", "Black", "Red", "Green"].iter().zip(colors) {
                f.push_str(&format!(
                    "        if other.colors.contains(Color::{col}) != {want} {{\n\
                     \x20           bad.push(\"other face color {col}: want {want}\".into());\n\
                     \x20       }}\n",
                ));
            }
        }
        f.push_str(&pt_assertion("other", "power", face.power));
        f.push_str(&pt_assertion("other", "toughness", face.toughness));
        f.push_str(&star_assertion("other", "power", face.power_star));
        f.push_str(&star_assertion("other", "toughness", face.toughness_star));
        f.push_str(&number_assertion("other.loyalty", "other face loyalty", face.loyalty));
        if let Some(types) = &face.type_line {
            f.push_str(&types.assertions("other", "other face ", 0));
        }
        if !f.is_empty() {
            a.push_str(&format!(
                "        if let Some(AlternateFace::Adventure(face) | AlternateFace::Mdfc(face)\n\
                 \x20           | AlternateFace::Split(face) | AlternateFace::Transform(face)) = &def.alternate_face {{\n\
                 \x20       let other = &face.characteristics;\n\
                 {f}\
                 \x20       }}\n",
            ));
        }
    }

    // keywords (presence only — see module docs)
    for kw in &exp.keywords {
        a.push_str(&format!(
            "        if !def.base_characteristics.keywords.iter()\n\
             \x20           .any(|k| matches!(k, KeywordAbility::{kw})) {{\n\
             \x20           bad.push(\"keyword: missing KeywordAbility::{kw}\".into());\n\
             \x20       }}\n",
        ));
    }

    // landwalk — parametrised: assert a Landwalk whose interned
    // subtype resolves back to the expected basic land-type name.
    for lt in &exp.landwalk {
        a.push_str(&format!(
            "        if !def.base_characteristics.keywords.iter()\n\
             \x20           .any(|k| matches!(k, KeywordAbility::Landwalk(s)\n\
             \x20               if reg.interner().resolve(*s) == Some({lt:?}))) {{\n\
             \x20           bad.push(\"keyword: missing KeywordAbility::Landwalk({lt})\".into());\n\
             \x20       }}\n",
        ));
    }

    // triggered abilities — presence (the trigger wasn't silently
    // dropped) plus a confident-kind check. See module docs: this is
    // structural, not a proof the trigger's effect is right.
    if exp.min_triggered_abilities > 0 {
        let m = exp.min_triggered_abilities;
        a.push_str(&format!(
            "        if def.triggered_abilities.len() < {m} {{\n\
             \x20           bad.push(format!(\"triggered abilities: got {{}}, want >= {m}\", \
             def.triggered_abilities.len()));\n\
             \x20       }}\n",
        ));
    }
    for kind in &exp.trigger_kinds {
        let pat = match *kind {
            "SelfDies" => "TriggerCondition::SelfDies",
            "SelfEntersBattlefield" => "TriggerCondition::SelfEntersBattlefield",
            // Cast-gated / hand-gated self-entry triggers (e.g. "When this
            // creature enters, if you cast it" → `self_entered_by_cast`, or
            // "from your hand" → `self_entered_from_your_hand`) use
            // `TriggerCondition::Custom`.
            "SelfEntersBattlefieldOrCustom" => {
                "TriggerCondition::SelfEntersBattlefield | TriggerCondition::Custom(_)"
            }
            // Heroic / targeting-self cast triggers ("Whenever you cast a spell
            // that targets this creature") must use `TriggerCondition::Custom`
            // because `SpellCast` has no target filter.
            // "Whenever you cast a spell from exile" is `SpellCastFromZone`.
            "SpellCast" => "TriggerCondition::SpellCast { .. } \
                 | TriggerCondition::SpellCastFromZone { .. } | TriggerCondition::Custom(_)",
            "StepBegins" => "TriggerCondition::StepBegins { .. }",
            _ => continue,
        };
        a.push_str(&format!(
            "        if !def.triggered_abilities.iter()\n\
             \x20           .any(|t| matches!(t.trigger_condition, {pat})) {{\n\
             \x20           bad.push(\"trigger: no registered ability with condition {kind}\".into());\n\
             \x20       }}\n",
        ));
    }

    format!(
        "\n\
        #[cfg(test)]\n\
        #[allow(unused_imports)]\n\
        mod __structural {{\n\
        \x20   //! Codegen'd by arcana-gen::structural — layer-2 fingerprint\n\
        \x20   //! diff against the Scryfall row this card was generated from.\n\
        \x20   use arcana_core::registry::{{AlternateFace, CardRegistry, EntersWithSpec}};\n\
        \x20   use arcana_core::types::{{Color, CounterKind, PtValue, TypeLine}};\n\
        \x20   use arcana_core::effects::KeywordAbility;\n\
        \x20   use arcana_core::triggers::TriggerCondition;\n\
        \n\
        \x20   #[test]\n\
        \x20   fn structural() {{\n\
        \x20       let mut reg = CardRegistry::new();\n\
        \x20       let id = super::register(&mut reg);\n\
        \x20       let def = reg.get(id).expect(\"register returned an unknown CardId\");\n\
        \x20       let mut bad: Vec<String> = Vec::new();\n\
        {a}\
        \x20       assert!(bad.is_empty(), \"structural mismatches:\\n  {{}}\", bad.join(\"\\n  \"));\n\
        \x20   }}\n\
        }}\n",
    )
}

/// `face` is the expression for a face's `Characteristics`.
fn pt_assertion(face: &str, field: &str, exp: Option<Option<i32>>) -> String {
    let label = if face == "other" { format!("other face {field}") } else { field.to_string() };
    match exp {
        None => String::new(), // skipped (non-creature or `*`)
        Some(Some(n)) => format!(
            "        match {face}.{field} {{\n\
             \x20           Some(PtValue::Fixed({n})) => {{}}\n\
             \x20           got => bad.push(format!(\"{label}: got {{got:?}}, want Some(Fixed({n}))\")),\n\
             \x20       }}\n",
        ),
        Some(None) => format!(
            "        if {face}.{field}.is_some() {{\n\
             \x20           bad.push(\"{label}: got Some(_), want None\".into());\n\
             \x20       }}\n",
        ),
    }
}

/// A printed `*` (`plus` 0) or `n+*`: the field is `Star` or `StarPlus(n)`.
/// A number in its place is a creature that dies as it enters.
fn star_assertion(face: &str, field: &str, plus: Option<i32>) -> String {
    let Some(plus) = plus else { return String::new() };
    let label = if face == "other" { format!("other face {field}") } else { field.to_string() };
    let want = if plus == 0 { "Star".to_string() } else { format!("StarPlus({plus})") };
    format!(
        "        match {face}.{field} {{\n\
         \x20           Some(PtValue::{want}) => {{}}\n\
         \x20           got => bad.push(format!(\"{label}: got {{got:?}}, want Some({want}), the printed `*`\")),\n\
         \x20       }}\n",
    )
}

/// `got` is an expression for an `Option<i32>`; `exp` reads as in [`pt_assertion`].
fn number_assertion(got: &str, label: &str, exp: Option<Option<i32>>) -> String {
    let Some(want) = exp else { return String::new() }; // `X`, `*`
    format!(
        "        {{\n\
         \x20           let got: Option<i32> = {got};\n\
         \x20           if got != {want:?} {{ bad.push(format!(\"{label}: got {{got:?}}, want {want:?}\")); }}\n\
         \x20       }}\n",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(configure: impl FnOnce(&mut DumpRow)) -> DumpRow {
        let mut r = DumpRow {
            idx: 0,
            slug: "x".into(),
            tier: 1,
            supported: true,
            shape: Some("VanillaCreature".into()),
            unsupported_reason: None,
            name: "Grizzly Bears".into(),
            oracle_id: "o".into(),
            set: "lea".into(),
            mana_cost: Some("{1}{G}".into()),
            cmc: 2.0,
            type_line: "Creature — Bear".into(),
            power: Some("2".into()),
            toughness: Some("2".into()),
            colors: vec!["G".into()],
            loyalty: None,
            defense: None,
            other_face: None,
            keywords: vec![],
            prompt_file: Some("prompts/000_x.txt".into()),
        };
        configure(&mut r);
        r
    }

    #[test]
    fn vanilla_creature_fingerprint() {
        let e = Expected::from_row(&row(|_| {}), "");
        assert_eq!(e.name, "Grizzly Bears");
        assert_eq!(e.mana_value, Some(2));
        assert_eq!(e.colors, [false, false, false, false, true]);
        assert!(e.is_creature);
        assert!(!e.is_instant && !e.is_land);
        assert_eq!(e.power, Some(Some(2)));
        assert_eq!(e.toughness, Some(Some(2)));
        assert!(e.keywords.is_empty());
    }

    #[test]
    fn adventure_expects_front_face_name_not_combined() {
        // Scryfall reports the combined "Front // Back" name, but the
        // engine registers the front-face creature name as the base.
        // The harness must expect the front-face portion or every
        // Adventure card false-fails its name assertion.
        let e = Expected::from_row(&row(|r| {
            r.shape = Some("AdventureCreature".into());
            r.name = "Garenbrig Carver // Shield's Might".into();
            r.type_line = "Creature — Human Warrior // Instant — Adventure".into();
            r.mana_cost = Some("{3}{G}".into());
            r.cmc = 4.0;
            r.power = Some("3".into());
            r.toughness = Some("2".into());
        }), "");
        assert_eq!(e.name, "Garenbrig Carver",
            "Adventure name assertion must target the front face");
        assert!(e.is_creature, "Adventure base face is the creature");
    }

    #[test]
    fn mdfc_expects_front_face_name_not_combined() {
        let e = Expected::from_row(&row(|r| {
            r.shape = Some("ModalDfcCreature".into());
            r.name = "Jwari Disruption // Jwari Ruins".into();
            r.type_line = "Instant // Land".into();
        }), "");
        assert_eq!(e.name, "Jwari Disruption",
            "MDFC name assertion must target the front face");
    }

    #[test]
    fn transform_expects_front_face_name_not_combined() {
        // CR 712 transform DFC: front creature is the registered base;
        // the back face is reached only by transforming. The name
        // assertion (and trigger derivation) must scope to the front.
        let e = Expected::from_row(&row(|r| {
            r.shape = Some("TransformCreature".into());
            r.name = "Mayor of Avabruck // Howlpack Alpha".into();
            r.type_line = "Creature — Human Advisor Werewolf // Creature — Werewolf".into();
            r.mana_cost = Some("{1}{G}".into());
            r.cmc = 2.0;
            r.power = Some("1".into());
            r.toughness = Some("1".into());
        }), "");
        assert_eq!(e.name, "Mayor of Avabruck",
            "Transform name assertion must target the front face");
        assert!(e.is_creature, "Transform base face is the creature");
    }

    #[test]
    fn battle_expects_front_face_name_and_drops_combined_keywords() {
        // MOM Sieges are faces-only DFCs: front is a Battle, back is a
        // creature/planeswalker. Scryfall's combined name + combined
        // keyword list both describe the pair. The front-base card
        // registers only the front Battle (front name, no keywords —
        // its keywords live on the back creature). Verify must scope
        // the name to the front and NOT assert the back's keywords.
        let e = Expected::from_row(&row(|r| {
            r.shape = Some("Battle".into());
            r.name = "Invasion of Dominaria // Serra Faithkeeper".into();
            r.type_line = "Battle — Siege // Creature — Angel".into();
            r.mana_cost = Some("{2}{W}".into());
            r.cmc = 3.0;
            r.colors = vec!["W".into()];
            r.keywords = vec!["Flying".into(), "Vigilance".into()];
            r.power = None;
            r.toughness = None;
        }), "");
        assert_eq!(e.name, "Invasion of Dominaria",
            "Battle name assertion targets the front face");
        assert!(!e.is_creature, "the front Battle is not a creature");
        assert!(e.keywords.is_empty(),
            "combined back-face keywords are NOT asserted on the front Battle");
    }

    #[test]
    fn transforming_saga_scopes_to_front_face() {
        // Kamigawa-style transforming Saga: front is an Enchantment — Saga,
        // back is a creature. Shape is "Saga" (NOT in the old front-face
        // shape list), so the combined name + combined keywords used to
        // false-quarantine the whole batch. The front-scoped logic must
        // register the front name, treat it as non-creature, and drop the
        // back creature's keywords.
        let e = Expected::from_row(&row(|r| {
            r.shape = Some("Saga".into());
            r.name = "The Legend of Kuruk // Avatar Kuruk".into();
            r.type_line =
                "Enchantment — Saga // Legendary Creature — Avatar".into();
            r.mana_cost = Some("{2}{U}{U}".into());
            r.cmc = 4.0;
            r.colors = vec!["U".into()];
            r.keywords = vec!["Transform".into(), "Flying".into()];
            r.power = None;
            r.toughness = None;
        }), "");
        assert_eq!(e.name, "The Legend of Kuruk",
            "transforming Saga name assertion targets the front face");
        assert!(!e.is_creature, "the front Saga is not a creature");
        assert!(e.is_enchantment, "the front Saga is an enchantment");
        assert!(e.keywords.is_empty(),
            "back-face creature keywords (Flying) are NOT asserted on the front Saga");
    }

    #[test]
    fn transform_with_noncreature_front_is_not_a_creature() {
        // Land/Artifact/Enchantment//Creature transforms register a
        // non-creature front. `type_part` only splits on the first " — ",
        // so without the front-face split "Artifact // Artifact Creature —
        // Golem" leaked the back creature's type into the front expectation
        // and false-failed `is_creature`. The front-scoped split fixes it.
        let e = Expected::from_row(&row(|r| {
            r.shape = Some("TransformCreature".into());
            r.name = "Hostile Hostel // Creeping Inn".into();
            r.type_line = "Land // Artifact Creature — Construct".into();
            r.mana_cost = None;
            r.cmc = 0.0;
            r.colors = vec![];
            r.power = None;
            r.toughness = None;
        }), "");
        assert_eq!(e.name, "Hostile Hostel");
        assert!(!e.is_creature, "the front Land is not a creature");
        assert!(e.is_land, "the front face is a land");
        assert_eq!(e.power, None, "non-creature front skips the P/T assertion");
    }

    #[test]
    fn single_face_name_is_unchanged() {
        // A normal card with no " // " keeps its full name even if it
        // somehow carried a multi-face shape tag.
        let e = Expected::from_row(&row(|r| {
            r.name = "Grizzly Bears".into();
        }), "");
        assert_eq!(e.name, "Grizzly Bears");
    }

    #[test]
    fn instant_has_no_pt_assertion() {
        let e = Expected::from_row(&row(|r| {
            r.name = "Lightning Bolt".into();
            r.type_line = "Instant".into();
            r.mana_cost = Some("{R}".into());
            r.cmc = 1.0;
            r.colors = vec!["R".into()];
            r.power = None;
            r.toughness = None;
        }), "");
        assert!(e.is_instant && !e.is_creature);
        assert_eq!(e.power, None, "non-creature P/T must not be asserted");
        assert_eq!(e.mana_value, Some(1));
    }

    /// A `*` landed as 0 on 28 cards, which died as they entered (A1.5fr).
    #[test]
    fn a_printed_star_is_compared() {
        let e = Expected::from_row(&row(|r| {
            r.power = Some("*".into());
            r.toughness = Some("1+*".into());
        }), "");
        assert_eq!((e.power, e.toughness), (None, None), "no number to compare");
        assert_eq!((e.power_star, e.toughness_star), (Some(0), Some(1)));
        let harness = render_harness(&e);
        assert!(harness.contains("Some(PtValue::Star) => {}"), "{harness}");
        assert!(harness.contains("Some(PtValue::StarPlus(1)) => {}"), "{harness}");
        // A number has no star, and neither has what is not a creature.
        let plain = Expected::from_row(&row(|_| {}), "");
        assert_eq!((plain.power_star, plain.toughness_star), (None, None));
        assert!(!render_harness(&plain).contains("PtValue::Star"));
        let vehicle = Expected::from_row(&row(|r| {
            r.type_line = "Artifact — Vehicle".into();
            r.power = Some("*".into());
        }), "");
        assert_eq!(vehicle.power_star, None);
        // Chimney Goyf prints its toughness the other way round.
        let goyf = Expected::from_row(&row(|r| r.toughness = Some("*+1".into())), "");
        assert_eq!((goyf.toughness, goyf.toughness_star), (None, Some(1)));
        // Printed values that are neither a number nor a plain star.
        for odd in ["?", "3.5", "*²", "7-*", "0+*", "*+0", "*+*"] {
            let e = Expected::from_row(&row(|r| r.power = Some(odd.into())), "");
            assert_eq!((e.power, e.power_star), (None, None), "{odd}");
        }
    }

    /// Equal mana value is not enough: Gilder Bairn was landed as {1}{G}{U}.
    #[test]
    fn a_cost_is_compared_symbol_by_symbol() {
        let symbols = |cost: &str| Expected::from_row(&row(|r| r.mana_cost = Some(cost.into())), "").mana_symbols;
        assert_ne!(symbols("{1}{G/U}{G/U}"), symbols("{1}{G}{U}"));
        assert_eq!(symbols("{R}{1}"), symbols("{1}{R}"));
        assert_eq!(symbols("{HW}"), None, "the engine has no half mana");
        let harness = render_harness(&Expected::from_row(&row(|r| r.mana_cost = Some("{1}{G/U}{G/U}".into())), ""));
        assert!(harness.contains(r#"vec!["{1}", "{G/U}", "{G/U}"]"#), "{harness}");
    }

    /// The model guessed these when the prompt gave it no number (A1.5fr).
    #[test]
    fn loyalty_defense_and_the_other_face_are_compared() {
        use crate::scryfall::CardFace;
        let face = |power: &str, loyalty: Option<&str>| CardFace {
            name: "Back".into(),
            mana_cost: Some(String::new()),
            type_line: None,
            oracle_text: None,
            power: Some(power.into()),
            toughness: Some("4".into()),
            loyalty: loyalty.map(Into::into),
            defense: None,
            colors: Some(vec!["W".into(), "U".into()]),
        };
        let e = Expected::from_row(&row(|r| {
            r.loyalty = Some("3".into());
            r.defense = Some("4".into());
            r.other_face = Some(face("3", Some("X")));
        }), "");
        assert_eq!((e.loyalty, e.defense), (Some(Some(3)), Some(Some(4))));
        let other = e.other_face.clone().expect("a second face");
        assert_eq!(other.mana_symbols, Some(None), "a back face has no cost of its own");
        assert_eq!(other.colors, Some([true, true, false, false, false]));
        assert_eq!((other.power, other.toughness), (Some(Some(3)), Some(Some(4))));
        assert_eq!(other.loyalty, None, "a loyalty of X is not asserted");
        let h = render_harness(&e);
        for line in [
            "let got: Option<i32> = def.base_characteristics.loyalty;",
            "if got != Some(3) {",
            "if got != Some(4) {",
            "let other = &face.characteristics;",
            "match other.power {",
            "Some(PtValue::Fixed(3)) => {}",
            "if other.colors.contains(Color::Blue) != true {",
            "other face mana_cost: got Some(_), want None",
        ] {
            assert!(h.contains(line), "{line}\n{h}");
        }
        // No number printed: none may be registered.
        let plain = Expected::from_row(&row(|_| {}), "");
        assert_eq!((plain.loyalty, plain.defense, &plain.other_face), (Some(None), Some(None), &None));
        assert!(render_harness(&plain).contains("if got != None {"));
        let star = Expected::from_row(&row(|r| r.other_face = Some(face("*", None))), "");
        let other = star.other_face.clone().unwrap();
        assert_eq!((other.power, other.power_star), (None, Some(0)), "a `*` is a star, not a number");
        assert!(render_harness(&star).contains("other face power: got {got:?}, want Some(Star)"));
    }

    /// Kindred, the supertypes and the subtypes went unchecked: 236 faces had
    /// landed without a subtype and 66 with a wrong type or supertype (A1.5fr).
    #[test]
    fn the_whole_type_line_is_compared() {
        use crate::scryfall::CardFace;
        let e = Expected::from_row(&row(|r| {
            r.type_line = "Legendary Snow Creature — Giant Wizard // Kindred Sorcery — Giant Adventure".into();
            r.other_face = Some(CardFace {
                name: "Back".into(),
                mana_cost: None,
                type_line: Some("Kindred Sorcery — Giant Adventure".into()),
                oracle_text: None,
                power: None,
                toughness: None,
                loyalty: None,
                defense: None,
                colors: None,
            });
        }), "");
        let front = e.type_line.clone().expect("a front type line");
        assert_eq!(front.words, ["Legendary", "Snow", "Creature"]);
        assert_eq!(front.subtypes, ["Giant", "Wizard"]);
        let other = e.other_face.clone().unwrap().type_line.expect("the other face's type line");
        assert_eq!((other.words, other.subtypes), (vec!["Kindred".to_string(), "Sorcery".into()],
            vec!["Adventure".to_string(), "Giant".into()]), "sorted");
        let h = render_harness(&e);
        for line in [
            "if def.base_characteristics.supertypes.is_snow() != true {",
            "if def.base_characteristics.supertypes.is_basic() != false {",
            "if def.base_characteristics.types.has(TypeLine::KINDRED) != false {",
            "let want: Vec<&str> = vec![\"Giant\", \"Wizard\"];",
            "if other.types.has(TypeLine::KINDRED) != true {",
            "if other.types.is_creature() != false {",
            "if other.supertypes.is_legendary() != false {",
            "let want: Vec<&str> = vec![\"Adventure\", \"Giant\"];",
            "other face subtypes: got {got:?}, want {want:?}",
        ] {
            assert!(h.contains(line), "{line}\n{h}");
        }
        // No subtype printed: none may be registered.
        let plain = Expected::from_row(&row(|r| r.type_line = "Instant".into()), "");
        assert!(render_harness(&plain).contains("let want: Vec<&str> = vec![];"));

        let parse = |line| ExpectedTypes::parse(line).map(|t| t.subtypes);
        assert_eq!(parse("Legendary Creature — Time Lord Doctor"), Some(vec!["Doctor".into(), "Time Lord".into()]));
        assert_eq!(parse("Enchantment Land — Urza's Saga"), Some(vec!["Saga".into(), "Urza's".into()]));
        assert_eq!(ExpectedTypes::parse("Tribal Instant — Goblin").unwrap().words, ["Kindred", "Instant"]);
        assert_eq!(parse("Hero Artifact — Equipment"), None, "no such type in the engine");
        assert_eq!(parse("Legendary Creature — Human?"), None, "not a plain word");
    }

    #[test]
    fn land_expects_no_mana_cost() {
        let e = Expected::from_row(&row(|r| {
            r.name = "Forest".into();
            r.type_line = "Basic Land — Forest".into();
            r.mana_cost = None;
            r.cmc = 0.0;
            r.colors = vec![];
            r.power = None;
            r.toughness = None;
        }), "");
        assert_eq!(e.mana_value, None);
        assert!(e.is_land && !e.is_creature);
    }

    #[test]
    fn french_vanilla_keywords_mapped() {
        let e = Expected::from_row(&row(|r| {
            r.name = "Serra Angel".into();
            r.type_line = "Creature — Angel".into();
            r.keywords = vec!["Flying".into(), "Vigilance".into(), "Ward".into()];
        }), "");
        // Flying + Vigilance map; Ward is parametrised → dropped.
        assert_eq!(e.keywords, vec!["Flying", "Vigilance"]);
    }

    #[test]
    fn prowess_and_cascade_are_asserted() {
        let e = Expected::from_row(&row(|r| {
            r.name = "Etherium-Horn Sorcerer".into();
            r.type_line = "Artifact Creature — Minotaur Wizard".into();
            r.keywords = vec!["Cascade".into(), "Prowess".into(), "Escape".into()];
        }), "");
        assert_eq!(e.keywords, vec!["Cascade", "Prowess"]);
    }

    #[test]
    fn harness_is_self_contained_and_names_fields() {
        let h = render_harness(&Expected::from_row(&row(|_| {}), ""));
        assert!(h.contains("#[cfg(test)]"));
        assert!(h.contains("mod __structural"));
        assert!(h.contains("super::register"));
        assert!(h.contains("use arcana_core::registry::{AlternateFace, CardRegistry, EntersWithSpec};"));
        // No arcana-gen / arcana-cards references — must compile
        // inside arcana-cards.
        assert!(!h.contains("arcana_gen"));
        assert!(!h.contains("arcana_cards"));
    }

    // --- trigger fingerprint --------------------------------------

    #[test]
    fn etb_trigger_fingerprint() {
        let e = Expected::from_row(
            &row(|r| {
                r.name = "Elvish Visionary".into();
                r.type_line = "Creature — Elf Shaman".into();
            }),
            "When Elvish Visionary enters, draw a card.",
        );
        assert_eq!(e.min_triggered_abilities, 1);
        assert_eq!(e.trigger_kinds, vec!["SelfEntersBattlefield"]);
    }

    #[test]
    fn dies_trigger_fingerprint() {
        let e = Expected::from_row(
            &row(|r| r.name = "Solemn Simulacrum".into()),
            "When Solemn Simulacrum dies, draw a card.",
        );
        assert_eq!(e.min_triggered_abilities, 1);
        assert_eq!(e.trigger_kinds, vec!["SelfDies"]);
    }

    #[test]
    fn cast_trigger_fingerprint() {
        let e = Expected::from_row(
            &row(|r| r.name = "Young Pyromancer".into()),
            "Whenever you cast an instant or sorcery spell, create a 1/1 red \
             Elemental creature token.",
        );
        assert_eq!(e.min_triggered_abilities, 1);
        assert_eq!(e.trigger_kinds, vec!["SpellCast"]);
    }

    #[test]
    fn upkeep_trigger_fingerprint() {
        let e = Expected::from_row(
            &row(|r| r.name = "Howling Mine".into()),
            "At the beginning of each player's upkeep, that player draws a card.",
        );
        assert_eq!(e.min_triggered_abilities, 1);
        assert_eq!(e.trigger_kinds, vec!["StepBegins"]);
    }

    #[test]
    fn ambiguous_trigger_kind_dropped_presence_kept() {
        // "attacks" maps to SelfAttacks *or* CreatureAttacks{filter} —
        // ambiguous, so no kind is asserted; presence still is.
        let e = Expected::from_row(
            &row(|r| r.name = "Rampaging Brontodon".into()),
            "Whenever Rampaging Brontodon attacks, it gets +1/+0 until end of turn.",
        );
        assert_eq!(e.min_triggered_abilities, 1);
        assert!(e.trigger_kinds.is_empty());
    }

    #[test]
    fn enters_tapped_is_not_a_trigger_line() {
        // "~ enters tapped" is a replacement effect, not a triggered
        // ability: the line doesn't start with a trigger word, so it
        // must not inflate the count or assert SelfEntersBattlefield.
        let e = Expected::from_row(
            &row(|r| r.name = "Drowned Catacomb".into()),
            "Drowned Catacomb enters tapped unless you control an Island or a Swamp.",
        );
        assert_eq!(e.min_triggered_abilities, 0);
        assert!(e.trigger_kinds.is_empty());
    }

    #[test]
    fn vanilla_card_has_no_trigger_fingerprint() {
        let e = Expected::from_row(&row(|_| {}), "");
        assert_eq!(e.min_triggered_abilities, 0);
        assert!(e.trigger_kinds.is_empty());
    }

    #[test]
    fn harness_emits_trigger_assertions_for_etb() {
        let h = render_harness(&Expected::from_row(
            &row(|r| r.name = "Elvish Visionary".into()),
            "When Elvish Visionary enters, draw a card.",
        ));
        assert!(h.contains("def.triggered_abilities.len() < 1"));
        assert!(h.contains("TriggerCondition::SelfEntersBattlefield"));
        assert!(h.contains("use arcana_core::triggers::TriggerCondition;"));
    }

    #[test]
    fn spell_delayed_trigger_skipped_while_real_spell_triggers_stay_checked() {
        // Teach by Example & Glimpse of Nature: delayed triggers created by
        // resolving the spell (`Effect::NextCastThisTurn` / `EachCastThisTurn`),
        // not permanent `triggered_abilities`.
        let tbe = Expected::from_row(
            &row(|r| {
                r.name = "Teach by Example".into();
                r.type_line = "Instant".into();
            }),
            "When you next cast an instant or sorcery spell this turn, copy that spell.",
        );
        assert_eq!(tbe.min_triggered_abilities, 0);
        assert!(tbe.trigger_kinds.is_empty());

        let glimpse = Expected::from_row(
            &row(|r| {
                r.name = "Glimpse of Nature".into();
                r.type_line = "Sorcery".into();
            }),
            "Whenever you cast a creature spell this turn, draw a card.",
        );
        assert_eq!(glimpse.min_triggered_abilities, 0);

        // Real triggered paragraphs on instants/sorceries MUST remain enforced:
        // cycle triggers (Deem Worthy), cast triggers (Empyrial Storm, Show of
        // Confidence), and graveyard triggers (Punishing Fire, Death Spark).
        for (name, ty, oracle) in [
            (
                "Deem Worthy",
                "Instant",
                "Cycling {3}{R}\nWhen you cycle this card, you may have it deal 2 damage to target creature.",
            ),
            (
                "Empyrial Storm",
                "Sorcery",
                "When you cast this spell, copy it for each time you've cast your commander from the command zone this game.",
            ),
            (
                "Show of Confidence",
                "Instant",
                "When you cast this spell, copy it for each other instant and sorcery spell you've cast this turn.",
            ),
            (
                "Punishing Fire",
                "Instant",
                "Punishing Fire deals 2 damage to any target.\nWhenever an opponent gains life, you may pay {R}. If you do, return this card from your graveyard to your hand.",
            ),
            (
                "Death Spark",
                "Instant",
                "Death Spark deals 1 damage to any target.\nAt the beginning of your upkeep, if this card is in your graveyard with a creature card directly above it, you may pay {1}. If you do, return this card to your hand.",
            ),
        ] {
            let e = Expected::from_row(
                &row(|r| {
                    r.name = name.into();
                    r.type_line = ty.into();
                }),
                oracle,
            );
            assert_eq!(
                e.min_triggered_abilities, 1,
                "{name} must keep its real trigger expectation"
            );
        }
    }

    #[test]
    fn spell_cast_trigger_harness_allows_custom_condition() {
        // Gnarlback Rhino: targeting-self spell-cast triggers use
        // `TriggerCondition::Custom`, so the generated harness must accept it.
        let h = render_harness(&Expected::from_row(
            &row(|r| {
                r.name = "Gnarlback Rhino".into();
                r.type_line = "Creature — Rhino".into();
            }),
            "Trample\nWhenever you cast a spell that targets this creature, draw a card.",
        ));
        assert!(h.contains("TriggerCondition::SpellCast { .. } \
            | TriggerCondition::SpellCastFromZone { .. } | TriggerCondition::Custom(_)"));
    }

    #[test]
    fn self_enters_trigger_harness_allows_custom_only_when_gated() {
        // Crystalline Entity / Ran and Shaw: cast-gated or hand-gated
        // self-entry triggers use `TriggerCondition::Custom(self_entered_by_cast)`
        // / `self_entered_from_your_hand`, so the harness must accept `Custom(_)`.
        let cast_h = render_harness(&Expected::from_row(
            &row(|r| {
                r.name = "Crystalline Entity".into();
                r.type_line = "Artifact Creature — Elemental".into();
            }),
            "Flying\nWhen this creature enters, if you cast it, destroy all nonartifact creatures.",
        ));
        assert!(cast_h.contains("TriggerCondition::SelfEntersBattlefield | TriggerCondition::Custom(_)"));

        let hand_h = render_harness(&Expected::from_row(
            &row(|r| {
                r.name = "Hand Entry Creature".into();
                r.type_line = "Creature — Spirit".into();
            }),
            "When this creature enters from your hand, draw a card.",
        ));
        assert!(hand_h.contains("TriggerCondition::SelfEntersBattlefield | TriggerCondition::Custom(_)"));

        // Plain ETB triggers must NOT accept arbitrary `Custom(_)` triggers.
        let plain_h = render_harness(&Expected::from_row(
            &row(|r| {
                r.name = "Elvish Visionary".into();
                r.type_line = "Creature — Elf Shaman".into();
            }),
            "When this creature enters, draw a card.",
        ));
        assert!(plain_h.contains("matches!(t.trigger_condition, TriggerCondition::SelfEntersBattlefield)"));
        assert!(!plain_h.contains("TriggerCondition::SelfEntersBattlefield | TriggerCondition::Custom(_)"));
    }

    #[test]
    fn quoted_token_trigger_does_not_demand_parent_trigger_kind() {
        // Queen Brahne creates a Wizard token with a quoted "Whenever you cast
        // a noncreature spell, ..." trigger. That text belongs to the token,
        // not Queen Brahne's own `CardDefinition::triggered_abilities`.
        let e = Expected::from_row(
            &row(|r| {
                r.name = "Queen Brahne".into();
                r.type_line = "Legendary Creature — Human Noble".into();
            }),
            "Prowess\nWhenever Queen Brahne attacks, create a 0/1 black Wizard creature token with \"Whenever you cast a noncreature spell, this token deals 1 damage to each opponent.\"",
        );
        assert_eq!(e.min_triggered_abilities, 1);
        assert!(
            !e.trigger_kinds.contains(&"SpellCast"),
            "quoted token trigger should not require SpellCast on parent: {:?}",
            e.trigger_kinds
        );
    }
}

