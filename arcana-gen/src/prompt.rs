// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Prompt templates for Phase-3 card generation.
//!
//! Shape: `(Card, Tier) -> Result<Prompt, Unsupported>`. The *system*
//! prompt is constant — it teaches the engine's code conventions.
//! The *user* prompt swaps few-shot examples and instructions by
//! (tier × card shape): creature vs instant/sorcery, trigger vs
//! keyword-only.
//!
//! Few-shot examples are pulled from the actual seed-card source
//! files via [`include_str!`], so prompts cannot drift from the seed
//! corpus — if the card API changes, every regenerated prompt
//! reflects the change the moment the build passes.
//!
//! # Agent-mode vs API-mode
//!
//! This module is *API-mode only*: single-shot prompts, no tool
//! access, no environment — meant for bulk completion endpoints
//! (Anthropic Messages, OpenAI chat, Ollama chat, etc.). The tier-5
//! manual-triage path (Claude Code agent sessions that read engine
//! source and iterate with compile feedback) has a materially
//! different contract and, when it lands, will live in a separate
//! module. Don't retrofit it into this one.
//!
//! # v1 scope
//!
//! In scope (returns `Ok`):
//!   * T1 — vanilla creatures.
//!   * T2 — french-vanilla creatures (keyword-only rules text),
//!     single-effect instants / sorceries.
//!   * T3 — creatures with a triggered ability (ETB, "whenever you
//!     cast", etc.).
//!
//! Out of scope (returns `Err(Unsupported)` — see variants for
//! bucketing):
//!   * Basic lands — hand-written helpers, not LLM generation.
//!   * Activated-only abilities (mana dorks, `{T}:` creatures, and
//!     non-creature permanents) — the triggered few-shot pack has no
//!     trigger to anchor on; deferred to a later pass.
//!   * T4 / T5 — structural complexity (planeswalkers, X costs,
//!     modal, multi-line, unsupported layout) needs manual routing.

use crate::classifier::Tier;
use crate::scryfall::Card;
use crate::verify::CompileError;

// =============================================================================
// public API
// =============================================================================

/// A rendered prompt. `system` and `user` are provider-channel
/// bodies — Anthropic / OpenAI / Ollama-chat all take them as
/// separate fields. Providers that want a single concatenated
/// string must apply their own chat template (ChatML / Llama3 /
/// Alpaca / etc.); naive `system + "\n\n" + user` is wrong for
/// most of them, so we don't offer it here.
#[derive(Debug, Clone)]
pub struct Prompt {
    pub system: String,
    pub user: String,
    /// The sub-route chosen for this (card, tier). Surfaced so the
    /// bake-off driver can log / bucket failures by shape.
    pub shape: PromptShape,
}

/// The sub-route within a tier. Drives which few-shot pack and
/// which user-prompt body are used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PromptShape {
    VanillaCreature,
    FrenchVanillaCreature,
    SingleEffectSpell,
    TriggeredAbilityCreature,
    /// Creature whose only printed text is one or more activated
    /// abilities (mana dorks, pingers, sac-for-value, equipment-style
    /// granters). Excludes creatures with triggered abilities (those
    /// route to [`Self::TriggeredAbilityCreature`]).
    ActivatedAbilityCreature,
    /// CR 715 — Adventurer. Creature card with an Adventure (instant
    /// or sorcery) face. Layout "adventure" in Scryfall.
    AdventureCreature,
    /// CR 712.4 — Modal double-faced card (MDFC). Both faces are
    /// first-class; either can be cast/played. Layout "modal_dfc".
    ModalDfcCreature,
    /// CR 712 — transforming double-faced card. Creature front cast
    /// normally; a transform ability flips it to the back face (a
    /// permanent — creature, land, or planeswalker). Layout
    /// "transform".
    TransformCreature,
    /// CR 715 — Saga enchantment. The card enters with a lore counter and
    /// has chapter abilities; the engine adds the counter each turn and
    /// sacrifices the Saga. Layout "saga".
    Saga,
    /// CR 717 — Class enchantment. Levels up via activated abilities;
    /// each level grants new abilities. Typeline includes "Class".
    ClassEnchantment,
    /// MOM Battles. Battle subtype permanent that enters with defense
    /// counters; attackers attack the battle's controller. Layout
    /// "battle".
    Battle,
    /// Wave-1: non-Aura, non-Saga/Class enchantment whose printed
    /// text is triggered abilities ("Whenever a player casts a
    /// spell, …", "At the beginning of your upkeep, …"). Wired
    /// exactly like a triggered creature minus the P/T.
    TriggeredEnchantment,
    /// Wave-1: non-creature, non-Equipment artifact whose text is
    /// activated abilities — mana rocks ("{T}: Add {C}"), utility
    /// activations ("{2}, {T}: …") — optionally plus a triggered
    /// ability.
    ActivatedArtifact,
    /// Wave-1: nonbasic land — mana abilities (with color choices as
    /// one mana ability per color), enters-tapped, and at most one
    /// extra simple activated ability. `mana_cost: None` by
    /// construction.
    UtilityLand,
    /// Wave-1: artifact — Equipment. `with_equip(cost)` synthesizes
    /// the CR 702.6 Equip activation; the "equipped creature gets
    /// +P/+T" static is a printed static, `.with_static` of
    /// `ContinuousEffect::attached_pt` (Bonesplitter pattern).
    Equipment,
    /// Wave-1: enchantment whose text is a single static continuous
    /// effect (anthems, "creatures you control have flying") —
    /// the Glorious Anthem `.with_static` pattern.
    StaticEnchantment,
    /// Wave-2: Aura enchantment ("Enchant creature. Enchanted creature
    /// …"). `with_enchant(filter)` carries the enchant target to the
    /// cast path; the engine attaches the Aura on resolution (CR
    /// 303.4f). The grant is a printed static, `.with_static` of an
    /// `attached_*` `ContinuousEffect` that follows
    /// `source.attached_to` — the Equipment idiom (Holy Strength /
    /// Pacifism patterns).
    Aura,
    /// Wave-2: single-faced planeswalker. `loyalty: Some(N)` printed
    /// starting loyalty + one `ActivatedAbilityDef` per loyalty ability
    /// (`add_self_counter`/`remove_self_counter` for +N/-N, empty for 0;
    /// `is_loyalty_ability: true`). CR 606 — the Chandra, Pyromaster
    /// idiom; the engine enforces sorcery-speed / once-per-turn / 0-SBA.
    Planeswalker,
    /// Wave-3: a `normal`-layout creature with 2+ ability lines — any
    /// mix of a keyword line + N triggered abilities + N activated
    /// abilities. The union of the FrenchVanilla / TriggeredAbility /
    /// ActivatedAbility creature shapes: emit a `keywords` vec plus one
    /// `with_triggered_ability`/`with_activated_ability` per ability
    /// clause. The engine already carries arbitrary N of each — pure
    /// decomposition.
    MultiAbilityCreature,
    /// Wave-4: a `normal`-layout instant or sorcery that exceeds the T2
    /// single-effect heuristic — modal spells (`ModalSpec` /
    /// `dispatch_modal_effect` / `with_mode_effects`), `{X}` spells
    /// (`entry.x_value`), multi-paragraph spells, Kicker (`entry.kicked`) /
    /// Flashback / Madness / Delve / Convoke / Storm spells, and self cost
    /// reduction spells (`with_spell_cost_reduction`).
    ComplexSpell,
    /// Wave-4: a `normal`-layout non-Aura, non-creature enchantment with
    /// activated abilities (Shrines, survival/pay-life engines) or multiple
    /// ability lines combining any mix of statics (`.with_static`),
    /// triggered abilities (`.with_triggered_ability`), and activated
    /// abilities (`.with_activated_ability`).
    MultiAbilityEnchantment,
}

impl PromptShape {
    /// Every shape, in declaration order. Nothing checks that the list
    /// is whole: a variant left out of it has a name that
    /// [`PromptShape::from_name`] cannot read back, and the layer-3 gate
    /// holds the cards of a shape it cannot read.
    pub const ALL: [PromptShape; 21] = [
        PromptShape::VanillaCreature,
        PromptShape::FrenchVanillaCreature,
        PromptShape::SingleEffectSpell,
        PromptShape::TriggeredAbilityCreature,
        PromptShape::ActivatedAbilityCreature,
        PromptShape::AdventureCreature,
        PromptShape::ModalDfcCreature,
        PromptShape::TransformCreature,
        PromptShape::Saga,
        PromptShape::ClassEnchantment,
        PromptShape::Battle,
        PromptShape::TriggeredEnchantment,
        PromptShape::ActivatedArtifact,
        PromptShape::UtilityLand,
        PromptShape::Equipment,
        PromptShape::StaticEnchantment,
        PromptShape::Aura,
        PromptShape::Planeswalker,
        PromptShape::MultiAbilityCreature,
        PromptShape::ComplexSpell,
        PromptShape::MultiAbilityEnchantment,
    ];

    /// The name a shape is written under in the bake-off's rows, and
    /// the one `--shapes` and the layer-3 gate read back.
    pub fn name(self) -> &'static str {
        match self {
            PromptShape::VanillaCreature => "VanillaCreature",
            PromptShape::FrenchVanillaCreature => "FrenchVanillaCreature",
            PromptShape::SingleEffectSpell => "SingleEffectSpell",
            PromptShape::TriggeredAbilityCreature => "TriggeredAbilityCreature",
            PromptShape::ActivatedAbilityCreature => "ActivatedAbilityCreature",
            PromptShape::AdventureCreature => "AdventureCreature",
            PromptShape::ModalDfcCreature => "ModalDfcCreature",
            PromptShape::TransformCreature => "TransformCreature",
            PromptShape::Saga => "Saga",
            PromptShape::ClassEnchantment => "ClassEnchantment",
            PromptShape::Battle => "Battle",
            PromptShape::TriggeredEnchantment => "TriggeredEnchantment",
            PromptShape::ActivatedArtifact => "ActivatedArtifact",
            PromptShape::UtilityLand => "UtilityLand",
            PromptShape::Equipment => "Equipment",
            PromptShape::StaticEnchantment => "StaticEnchantment",
            PromptShape::Aura => "Aura",
            PromptShape::Planeswalker => "Planeswalker",
            PromptShape::MultiAbilityCreature => "MultiAbilityCreature",
            PromptShape::ComplexSpell => "ComplexSpell",
            PromptShape::MultiAbilityEnchantment => "MultiAbilityEnchantment",
        }
    }

    /// The shape a row's name stands for, if it is one of ours.
    pub fn from_name(name: &str) -> Option<PromptShape> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }

    /// Whether a card routed to this shape has, by construction, rules
    /// text that must build at least one `Effect`. The layer-3 gate
    /// holds such a card as a stub when its source builds none. The
    /// match has no wildcard arm, so a new shape does not compile until
    /// someone says which side it is on.
    pub fn requires_effect(self) -> bool {
        match self {
            // No rules text, or keywords only.
            PromptShape::VanillaCreature | PromptShape::FrenchVanillaCreature => false,
            PromptShape::SingleEffectSpell
            | PromptShape::TriggeredAbilityCreature
            // A mana ability counts: `Effect::AddMana` is an effect, so
            // a mana creature, rock or land passes honestly. Statics
            // pass through `Effect::InstallContinuousEffect`.
            | PromptShape::ActivatedAbilityCreature
            // The Adventure half is a spell; a double-faced creature has
            // a second face or a way to turn into it; a Saga has
            // chapters, a Class levels, a battle its defeat.
            | PromptShape::AdventureCreature
            | PromptShape::ModalDfcCreature
            | PromptShape::TransformCreature
            | PromptShape::Saga
            | PromptShape::ClassEnchantment
            | PromptShape::Battle
            | PromptShape::TriggeredEnchantment
            | PromptShape::ActivatedArtifact
            | PromptShape::UtilityLand
            // Equipment has a `with_equip` carve-out in the gate itself.
            | PromptShape::Equipment
            | PromptShape::StaticEnchantment
            | PromptShape::Aura
            | PromptShape::Planeswalker
            | PromptShape::MultiAbilityCreature
            | PromptShape::ComplexSpell
            | PromptShape::MultiAbilityEnchantment => true,
        }
    }
}

/// Why a (card, tier) combination is not currently renderable. The
/// pipeline driver buckets rejections by variant so coverage loss
/// is structured data rather than a silent `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unsupported {
    /// T1 card that isn't a vanilla creature — i.e., a basic land.
    /// These are hand-written helpers, not LLM generation targets.
    BasicLand,
    /// (tier, card shape) has no few-shot pack in v1 scope — e.g.,
    /// T2 artifact/enchantment, T3 non-creature permanent. `detail`
    /// is a short, stable discriminator suitable for histogramming.
    NoFewShotForShape {
        tier: Tier,
        detail: &'static str,
    },
    /// Tier is structurally out of the automated pipeline. T4 needs
    /// per-card decomposition; T5 needs human routing.
    TierOutOfScope(Tier),
}

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unsupported::BasicLand => {
                write!(f, "basic land (hand-written helper, not LLM-generated)")
            }
            Unsupported::NoFewShotForShape { tier, detail } => write!(
                f,
                "T{}: no few-shot pack for shape '{detail}'",
                tier.as_number()
            ),
            Unsupported::TierOutOfScope(t) => write!(
                f,
                "T{} is out of automated scope (manual routing required)",
                t.as_number()
            ),
        }
    }
}

impl std::error::Error for Unsupported {}

/// The previous (failed) attempt for a retry prompt. Carries the
/// code the model emitted plus the compile errors `verify::check`
/// extracted from it, so the next prompt can surface exactly what
/// went wrong.
#[derive(Debug, Clone)]
pub struct PreviousAttempt<'a> {
    pub code: &'a str,
    pub errors: &'a [CompileError],
}

/// Render a prompt for `card` at `tier`. Returns [`Unsupported`]
/// when the (tier, card) combination is outside v1 scope — callers
/// should bucket / histogram the error variant to track coverage
/// loss.
pub fn render_prompt(card: &Card, tier: Tier) -> Result<Prompt, Unsupported> {
    let shape = select_shape(card, tier)?;
    let user = user_for_shape(card, shape);
    Ok(Prompt { system: SYSTEM_PROMPT.to_string(), user, shape })
}

/// Render a retry prompt. Same (card, tier) routing as the one-shot
/// path — same system prompt, same few-shots, same target spec —
/// with an appended block carrying the previous attempt's source
/// and the compile errors `verify::check` extracted from it.
///
/// Design: keeping the full original prompt context (not just "here
/// was your code, here were the errors") means the model retains
/// the API-discipline framing and the shape-specific reference
/// cards at the moment it needs them most. The retry block is
/// additive, not substitutive.
pub fn render_retry_prompt(
    card: &Card,
    tier: Tier,
    previous: &PreviousAttempt,
) -> Result<Prompt, Unsupported> {
    let shape = select_shape(card, tier)?;
    let mut user = user_for_shape(card, shape);
    user.push_str("\n\n=== PREVIOUS ATTEMPT ===\n```rust\n");
    user.push_str(previous.code);
    if !previous.code.ends_with('\n') {
        user.push('\n');
    }
    user.push_str("```\n\n=== COMPILE ERRORS ===\n");
    if previous.errors.is_empty() {
        user.push_str("(no structured errors captured — the previous attempt failed but produced no parseable diagnostics; common for syntax errors. Look for unbalanced braces, missing semicolons, or stray tokens.)\n");
    } else {
        for err in previous.errors {
            user.push_str(&format_compile_error(err));
            user.push('\n');
        }
    }
    user.push_str(
        "\nProduce a corrected version of the file. Address the specific errors above. \
        Output only the Rust source — no markdown fences, no prose, no explanation.",
    );
    Ok(Prompt { system: SYSTEM_PROMPT.to_string(), user, shape })
}

fn user_for_shape(card: &Card, shape: PromptShape) -> String {
    match shape {
        PromptShape::VanillaCreature => user_vanilla_creature(card),
        PromptShape::FrenchVanillaCreature => user_french_vanilla_creature(card),
        PromptShape::SingleEffectSpell => user_single_effect_spell(card),
        PromptShape::TriggeredAbilityCreature => user_triggered_ability_creature(card),
        PromptShape::ActivatedAbilityCreature => user_activated_ability_creature(card),
        PromptShape::AdventureCreature => user_adventure_creature(card),
        PromptShape::ModalDfcCreature => user_mdfc_creature(card),
        PromptShape::TransformCreature => user_transform_creature(card),
        PromptShape::Saga => user_saga(card),
        PromptShape::ClassEnchantment => user_class_enchantment(card),
        PromptShape::Battle => user_battle(card),
        PromptShape::TriggeredEnchantment => user_triggered_enchantment(card),
        PromptShape::ActivatedArtifact => user_activated_artifact(card),
        PromptShape::UtilityLand => user_utility_land(card),
        PromptShape::Equipment => user_equipment(card),
        PromptShape::StaticEnchantment => user_static_enchantment(card),
        PromptShape::Aura => user_aura(card),
        PromptShape::Planeswalker => user_planeswalker(card),
        PromptShape::MultiAbilityCreature => user_multi_ability_creature(card),
        PromptShape::ComplexSpell => user_complex_spell(card),
        PromptShape::MultiAbilityEnchantment => user_multi_ability_enchantment(card),
    }
}

/// One-line textual rendering of a compile error for inclusion in a
/// retry prompt. Shape: `<file>:<line>:<col> [<code>] <level>: <message>`.
/// Missing error codes render as `-` (common for syntax errors).
fn format_compile_error(err: &CompileError) -> String {
    format!(
        "{}:{}:{} [{}] {}: {}",
        err.file,
        err.line,
        err.column,
        err.code.as_deref().unwrap_or("-"),
        err.level,
        err.message,
    )
}

fn select_shape(card: &Card, tier: Tier) -> Result<PromptShape, Unsupported> {
    // Typed-card layouts take precedence over tier-based routing —
    // these cards need their own prompt regardless of how the
    // classifier scored their oracle text (they often score as
    // Tier::Four "multiple ability lines" because every chapter /
    // level / level-up clause counts as an ability line).
    if card.is_adventure_layout() && card.is_creature() {
        return Ok(PromptShape::AdventureCreature);
    }
    if card.is_mdfc_layout() && card.is_creature() {
        return Ok(PromptShape::ModalDfcCreature);
    }
    if card.is_transform_layout() && card.is_creature() {
        return Ok(PromptShape::TransformCreature);
    }
    if card.is_saga() {
        return Ok(PromptShape::Saga);
    }
    if card.is_class() {
        return Ok(PromptShape::ClassEnchantment);
    }
    if card.is_battle() {
        return Ok(PromptShape::Battle);
    }
    // Wave-2: single-faced planeswalker (loyalty abilities). Transform/
    // MDFC PW faces have a non-normal layout and stay refused.
    if card.is_planeswalker() && card.layout == "normal" {
        return Ok(PromptShape::Planeswalker);
    }
    // Wave-3 & Wave-4: `normal`-layout cards at T4/T5 route to their
    // multi-ability / complex-spell packs instead of being blanket-refused.
    // Non-normal layouts (split, meld, leveler, flip, transform/MDFC
    // non-creatures, etc.) and non-card types (Conspiracy, Stickers,
    // Dungeon) fall through to `Unsupported::TierOutOfScope`.
    if matches!(tier, Tier::Four | Tier::Five) && card.layout == "normal" {
        if card.is_creature() {
            return Ok(PromptShape::MultiAbilityCreature);
        }
        if card.is_instant() || card.is_sorcery() {
            return Ok(PromptShape::ComplexSpell);
        }
        if card.is_enchantment() && !card.is_land() {
            if card.type_line.contains("Aura") {
                return Ok(PromptShape::Aura);
            }
            return Ok(PromptShape::MultiAbilityEnchantment);
        }
        if card.is_artifact() && !card.is_land() {
            if crate::classifier::is_equipment(card) {
                return Ok(PromptShape::Equipment);
            }
            return Ok(PromptShape::ActivatedArtifact);
        }
        if card.is_land()
            && !crate::scryfall::type_part(&card.type_line).contains("Basic")
        {
            return Ok(PromptShape::UtilityLand);
        }
    }
    // Tier 4/5 are explicitly out-of-scope for anything not claimed above
    // (unsupported layouts, non-normal non-creatures, transform/MDFC PWs,
    // Conspiracy/Stickers/Dungeon).
    if matches!(tier, Tier::Four | Tier::Five) {
        return Err(Unsupported::TierOutOfScope(tier));
    }
    // ---- Wave-1 permanent-type routing (catalog breadth plan §2) ----
    // Card-TYPE dispatch comes before the per-tier creature/spell
    // routing below, so enchantments, non-creature artifacts, and
    // nonbasic lands reach their own few-shot packs instead of the
    // legacy "non-creature" refusals.
    let text = card.effective_oracle_text();
    if card.is_enchantment() && !card.is_creature() && !card.is_land() {
        // Auras (Wave-2): the engine attaches the Aura to its enchant
        // target on resolution (CR 303.4f via `with_enchant` +
        // `finalize_resolved_spell`), and the `attached_*` continuous
        // effects carry the grant. Route buff / keyword / restriction
        // Auras to their own pack.
        if card.type_line.contains("Aura") {
            return Ok(PromptShape::Aura);
        }
        if crate::classifier::has_triggered_ability(&text) {
            return Ok(PromptShape::TriggeredEnchantment);
        }
        if crate::classifier::has_activated_ability(&text) {
            return Ok(PromptShape::MultiAbilityEnchantment);
        }
        return Ok(PromptShape::StaticEnchantment);
    }
    if card.is_artifact() && !card.is_creature() && !card.is_land() {
        if crate::classifier::is_equipment(card) {
            return Ok(PromptShape::Equipment);
        }
        return Ok(PromptShape::ActivatedArtifact);
    }
    // Nonbasic lands only — basic lands classify T1 and keep the
    // hand-written-helper refusal in the Tier::One arm below.
    if card.is_land()
        && !crate::scryfall::type_part(&card.type_line).contains("Basic")
    {
        return Ok(PromptShape::UtilityLand);
    }
    match tier {
        Tier::One => {
            // Basic lands route through a hand-written helper — not
            // an LLM target. Everything else at T1 is a true vanilla
            // creature (the classifier only sends these two shapes
            // to T1).
            if card.is_vanilla_creature() {
                Ok(PromptShape::VanillaCreature)
            } else {
                Err(Unsupported::BasicLand)
            }
        }
        Tier::Two => {
            if card.is_creature() {
                Ok(PromptShape::FrenchVanillaCreature)
            } else if card.is_instant() || card.is_sorcery() {
                Ok(PromptShape::SingleEffectSpell)
            } else {
                Err(Unsupported::NoFewShotForShape {
                    tier,
                    detail: "non-creature, non-instant/sorcery",
                })
            }
        }
        Tier::Three => {
            // v1: triggered-ability creatures only. The triggered
            // few-shot pack (Elvish Visionary, Young Pyromancer) has
            // nothing to anchor on for a creature whose only ability
            // is activated/static — a mana dork, a "{T}: …" creature.
            // The classifier routes those to T3 via `has_activated_
            // ability`; they need their own pack (a later pass), so
            // defer them rather than emit a mismatched prompt.
            // Non-creature permanents likewise.
            if !card.is_creature() {
                Err(Unsupported::NoFewShotForShape {
                    tier,
                    detail: "non-creature permanent (activated/triggered)",
                })
            } else if crate::classifier::has_triggered_ability(
                &card.effective_oracle_text(),
            ) {
                Ok(PromptShape::TriggeredAbilityCreature)
            } else {
                // Tier::Three with no triggered ability — must have at
                // least one activated ability (otherwise the
                // classifier would have routed elsewhere). Route to
                // the activated-permanent prompt.
                Ok(PromptShape::ActivatedAbilityCreature)
            }
        }
        Tier::Four | Tier::Five => Err(Unsupported::TierOutOfScope(tier)),
    }
}

// =============================================================================
// system prompt
// =============================================================================

const SYSTEM_PROMPT: &str = r#"You generate Rust source files for the Arcana MTG engine's card catalog (crate `arcana-cards`). Each card is a single file: a doc comment, imports, a `pub fn register(reg: &mut CardRegistry) -> CardId`, and any supporting free functions referenced as `fn` pointers from the registry.

CRITICAL — API DISCIPLINE
Use only types, constructors, enum variants, and trait methods that appear in the reference examples attached below or are explicitly listed under ENGINE CONVENTIONS. Do not introduce helper traits, new types, speculative variants (e.g. a `KeywordAbility::Banding` that is neither shown nor listed), or imports not used in the references. If a piece of rules text cannot be expressed with the demonstrated API, still produce a best-effort file — the verify pipeline will flag the gap and a human will route it. An unambitious file that compiles is better than a feature-rich file that invents APIs.

OUTPUT FORMAT
- Emit exactly one Rust source file. No markdown fences. No prose before or after. No trailing explanation. Just the `.rs` contents.
- Start with a `//!` doc comment naming the card and summarising its rules text.
- Follow with `use` lines, then the `register` fn, then any resolver / trigger free functions.

CANONICAL IMPORT PRELUDE — use ONLY paths from this list. Most cards need a subset; do NOT improvise other paths. (Wrong paths are by far the #1 layer-1 failure class. ObjectFilter lives in `targets`, NOT `objects`. OptionalPaymentKind lives in `actions`, NOT `effects`. KeywordAbility lives in `effects`, the `keywords::KeywordAbility` re-export also works.)
```rust
use arcana_core::actions::OptionalPaymentKind;          // OptionalPayment cost shape
use arcana_core::actions::SacrificeFilter;              // OptionalPaymentKind::Sacrifice(_)
use arcana_core::effects::{Effect, KeywordAbility};     // Effect variants + KeywordAbility enum
use arcana_core::events::{DamageTarget, GameEvent};     // DamageTarget for DealDamage; rarely GameEvent
use arcana_core::layers::Duration;                      // Duration::EndOfTurn / WhileSourceOnBattlefield
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, ObjectId};   // ObjectId for intervening_if fn signatures
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;                                 // script::count_matching etc. (resolution-time amounts)
use arcana_core::conditions;                             // conditions::you_control_at_least etc. (intervening-if predicates)
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount,
    TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::{Phase, Step, DayNight};         // DayNight for Effect::SetDayNight (CR 726)
use arcana_core::types::{
    CardId, ColorSet, CounterKind, ManaColor, PlayerId, PtValue, SubtypeSet,
    SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;
```
Trim unused `use`s from your final file. Do not invent paths like `arcana_core::types::CounterType` / `arcana_core::counters::*` / `arcana_core::keywords::KeywordAbility` (those work via re-export but the canonical path above is preferred). Do NOT write `arcana_core::objects::ObjectFilter` / `arcana_core::effects::OptionalPaymentKind` — those used to fail; they now work via re-export, but `targets::` / `actions::` is canonical.

COMMON L1 ERRORS — pre-emission self-check (these caused the prior 10% L1 fail rate; if you see yourself about to write any of these, STOP and write the right form):
- `TargetChoice` has exactly THREE variants: `Object(ObjectId)`, `Player(PlayerId)`, `ObjectOrPlayer(...)`. There is no fourth, so a `match` that names all three needs no `_ =>` arm (one written after them is unreachable). When you read a target via `match` you MUST handle `ObjectOrPlayer` for any-target effects. For single-`creature` triggers it's fine to `let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else { return Vec::new(); };` and skip the rest.
- `trig.targets` is a `TargetSelection` whose `.targets` field is the `Vec<TargetChoice>`. So it's `trig.targets.targets.first()`, NOT `trig.targets.first()`.
- `Effect::Pump { target, power, toughness, duration: Duration::EndOfTurn, keywords: vec![] }` — the duration field is `duration`, NOT `until_end_of_turn`.
- `Effect::GrantKeyword { target, keyword, duration }` — same: field is `duration`.
- `Effect::CreateToken { controller, token }` has ONLY two fields. There is NO `count` / `owner` / `blueprint`. For 'create N tokens', repeat the `Effect::CreateToken` value N times in the vec.
- `Effect::AddCounters { target, kind, count }` — the counter-kind field is `kind`, NOT `counter`.
- `Effect::Sequence(Vec<Effect>)` is a tuple variant — write `Effect::Sequence(vec![Effect::A, Effect::B])`, NOT `Effect::Sequence { effects: ... }`.
- `Effect::Discard { player, count, choice: DiscardChoice::ControllerChooses }` — the `choice` field is REQUIRED; default is `DiscardChoice::ControllerChooses`. Import `DiscardChoice` from `arcana_core::effects`.
- `OptionalPaymentKind` has exactly FIVE variants: `Mana(ManaCost)`, `Life(u32)`, `Energy(u32)`, `Sacrifice(SacrificeFilter)`, `Discard(u32)`. `Sacrifice` takes one permanent of a class the payer controls, chosen by the payer: `SacrificeFilter::Permanent`, `Creature`, `Artifact`, `Enchantment`, `Land`, `CreatureOrArtifact`, `NonLand` (import `SacrificeFilter` from `arcana_core::actions`). `Discard(n)` is n cards of the payer's choice, of any kind. There is NO `ExileFromGraveyard`, no sacrifice of a class outside that list, and no typed discard ("discard a creature card"): those gates are GAP material.
- `ObjectFilter`'s controller method is `.controlled_by(ControllerConstraint::You)`, NOT `.with_controller(...)`.
- `TriggerCondition::ZoneChange { filter, from: Option<Zone>, to: Zone }` — fields are `filter`/`from`/`to`. There is NO `controller_constraint` — restrict via the `filter`'s `.controlled_by(...)`.
- `Zone` enum has NO `None`/`Any` variants. For "from any zone" pass `from: None` (the field is `Option<Zone>`).
- `reg.interner_mut().intern("…")` borrows `reg` mutably. Bind all subtype symbols in `register()` ONE AT A TIME with `let s = reg.interner_mut().intern("…");`. Don't try to chain multiple intern calls in the same expression — the second is a duplicate mutable borrow.
- `script::count_matching(state, &filter, you)` takes THREE arguments. `script::ids_matching(state, &filter, you)` is the same. Don't pass two or four.

ENGINE CONVENTIONS (match the reference examples exactly)
- Names, subtypes, and any other string identifiers are interned first: `let name = reg.interner_mut().intern("Card Name");`. Always intern before use.
- Mana costs: `ManaCost::parse("{1}{R}").expect("valid cost")`. Wrap in `Some(...)` when placed in `Characteristics.mana_cost`.
- Colors: `ColorSet::white()`, `blue()`, `black()`, `red()`, `green()` for monocolored. For multicolor, OR the constructors together: a red-green card is `ColorSet::red() | ColorSet::green()`; a W/U/B card is `ColorSet::white() | ColorSet::blue() | ColorSet::black()`. For colorless use `ColorSet::colorless()`. The color set must match the card's actual colors (the `Colors:` line in the spec) even when the mana cost uses hybrid symbols like `{R/G}`.
- Types: `TypeLine::CREATURE`, `INSTANT`, `SORCERY`, `ARTIFACT`, `ENCHANTMENT`, `LAND`, `PLANESWALKER`, `KINDRED`, `BATTLE`. Place in `Characteristics.types` via `.into()`; a face with two types ORs them, `TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE)`. Kindred is a type: `Kindred Instant — Goblin` is `TypeLine(TypeLine::KINDRED | TypeLine::INSTANT)` with the subtype Goblin.
- Subtypes: every word after the `—` in a face's type line, and no others. Instants and sorceries have them too (`Sorcery — Arcane`, `Sorcery — Lesson`, `Instant — Adventure`, `Kindred Sorcery — Elf`); `Time Lord` is one subtype. Never add a type the card only gains from an ability.
- Power / toughness: `PtValue::Fixed(n)` wrapped in `Some(...)`. Omit on non-creatures (leave as default via `..Default::default()`). A printed `*` is `Some(PtValue::Star)` and a printed `1+*` is `Some(PtValue::StarPlus(1))`, never a number in its place: a creature registered 0/0 dies as it enters. The ability that says what the `*` is goes on the definition as a printed static. Power and toughness both a count of permanents: `.with_static(vec![ContinuousEffect::self_pt_from_match(NULL_OBJECT_ID, <an ObjectFilter for what is counted>, Duration::WhileSourceOnBattlefield)])`. A `*/N`: `ContinuousEffect::self_pt_from_match_asym(NULL_OBJECT_ID, <filter>, true, N, Duration::WhileSourceOnBattlefield)` (`false` for `N/*`). A sum, for power and toughness alike (a number added to a count, two counts added, permanents that are one thing and/or another, counters on the card itself): `ContinuousEffect::self_pt_from_sum(NULL_OBJECT_ID, <the number added, or 0>, vec![<terms>], Duration::WhileSourceOnBattlefield)` with `arcana_core::layers::StarTerm`: `StarTerm::Matching(vec![<filter>, ...])` is the permanents any one of its filters matches, each once ("Spirits and/or enchantments" is one term of two filters), `StarTerm::CountersOnSource { kind, each }` is `each` times the counters of that kind on the card, and the terms are added ("Forests plus Treefolk" is two terms). Anything else (cards in a graveyard or a hand, a greatest mana value, a `1+*` that is not such a sum): `ContinuousEffect::self_pt_cda(NULL_OBJECT_ID, star_value, Duration::WhileSourceOnBattlefield)` with `fn star_value(s: &GameState, source: ObjectId) -> (i32, i32)` returning the power and toughness themselves; that fn has no registry, so it reads types, colors, zones and controllers and cannot name a subtype. A `*` on a back face uses `Duration::WhileSourceShowsFace(1)`. If that static cannot be written, keep the `*` and say which static is missing in a `// GAP:` comment; a number in its place is never right.
- Supertypes: `Characteristics.supertypes` is a `SupertypeSet`, a bitflag wrapper — NOT a set. For a Legendary card use `supertypes: SupertypeSet(SupertypeSet::LEGENDARY)`; for a Basic land `SupertypeSet(SupertypeSet::BASIC)`; `SNOW` and `WORLD` likewise, ORed together for two (`SupertypeSet(SupertypeSet::LEGENDARY | SupertypeSet::SNOW)`). Each face has its own: a back face is Legendary only if its own type line says so. Otherwise leave it to `..Default::default()`. Never call `.insert()` / `.0.insert()` on it (that idiom is for `SubtypeSet` only).
- Keywords (unit variants, fully implemented): `KeywordAbility::Flying`, `Vigilance`, `Reach`, `Trample`, `Haste`, `Lifelink`, `Deathtouch`, `FirstStrike`, `DoubleStrike`, `Menace`, `Defender`, `Hexproof`, `Shroud`, `Indestructible`, `Flash`, `Fear`, `Intimidate`, `Shadow`, `Horsemanship`, `Skulk`, `Wither`, `Infect`, `Undying`, `Persist`, `Exalted`, `BattleCry`, `Mentor`, `Dethrone`, `Enlist`, `Flanking`, `Provoke`, `Sunburst`, `Unleash`, `Riot`, `Evolve`, `Changeling`, `Banding`. Place in `Characteristics.keywords` as a `Vec<KeywordAbility>`. (Scryfall `Battle cry` → `KeywordAbility::BattleCry`.)
- Toxic (parametrized, fully implemented): for Scryfall keyword `Toxic N` (the N is in the card's rules text, e.g. "Toxic 2"), emit `KeywordAbility::Toxic(N)` where N is that integer as a `u8` — e.g. `KeywordAbility::Toxic(2)`. If no number is given treat it as `Toxic(1)`.
- Afterlife (parametrized, fully implemented): for Scryfall keyword `Afterlife N` (the N is in the card's rules text, e.g. "Afterlife 2"), emit `KeywordAbility::Afterlife(N)` where N is that integer as a `u32` — e.g. `KeywordAbility::Afterlife(2)`. If no number is given treat it as `Afterlife(1)`.
- Annihilator (parametrized, fully implemented): for Scryfall keyword `Annihilator N` (the N is in the card's rules text, e.g. "Annihilator 6"), emit `KeywordAbility::Annihilator(N)` where N is that integer as a `u32`. Multiple instances trigger separately (CR 702.86b).
- Protection (parametrized, fully implemented): emit `KeywordAbility::Protection(<ProtectionQuality>)` (import `ProtectionQuality` from `arcana_core::effects`, `Color` from `arcana_core::types`). Qualities: `ProtectionQuality::Color(Color::Red)` ("from red"), `ProtectionQuality::AnyColor` ("from each color" / "from all colors"), `ProtectionQuality::ColoredSpells` ("from spells that are one or more colors", Emrakul), `ProtectionQuality::Multicolored`, `ProtectionQuality::Monocolored`, `ProtectionQuality::CreatureType(reg.interner_mut().intern("Goblin"))`, `ProtectionQuality::Colorless`, `ProtectionQuality::CardType(TypeLine::ARTIFACT.into())` ("from artifacts"), `ProtectionQuality::ChosenColor` (only with `EntersWithSpec::ChooseColor`), `ProtectionQuality::Everything`. Enforced across targeting, damage, blocking, and attachment/SBA.
- Renown (parametrized, fully implemented): for Scryfall keyword `Renown N` (the N is in the card's rules text, e.g. "Renown 1"), emit `KeywordAbility::Renown(N)` where N is that integer as a `u32` — e.g. `KeywordAbility::Renown(1)`. If no number is given treat it as `Renown(1)`.
- Rampage / Bushido (parametrized, fully implemented): for Scryfall keyword `Rampage N` / `Bushido N` (the N is in the card's rules text, e.g. "Bushido 2"), emit `KeywordAbility::Rampage(N)` / `KeywordAbility::Bushido(N)` where N is that integer as a `u8` — e.g. `KeywordAbility::Bushido(2)`. If no number is given treat it as `(1)`.
- Modular / Graft / Bloodthirst / Amplify / Devour (parametrized, fully implemented): for Scryfall keyword `<Kw> N` (the N is in the card's rules text, e.g. "Modular 1", "Devour 2"), emit `KeywordAbility::Modular(N)` / `Graft(N)` / `Bloodthirst(N)` / `Amplify(N)` / `Devour(N)` where N is that integer as a `u8`. If no number is given treat it as `(1)`.
- Fading / Vanishing (parametrized, fully implemented): for Scryfall keyword `Fading N` / `Vanishing N` (the N is in the card's rules text, e.g. "Vanishing 3"), emit `KeywordAbility::Fading(N)` / `KeywordAbility::Vanishing(N)` where N is that integer as a `u8`. If no number is given treat it as `(1)`.
- Soulshift (parametrized, fully implemented): for Scryfall keyword `Soulshift N` (the N is in the card's rules text, e.g. "Soulshift 4"), emit `KeywordAbility::Soulshift(N)` where N is that integer as a `u8`. If no number is given treat it as `Soulshift(1)`.
- Landwalk: for a Scryfall keyword `Plainswalk`/`Islandwalk`/`Swampwalk`/`Mountainwalk`/`Forestwalk`, use `KeywordAbility::Landwalk(reg.interner_mut().intern("<Type>"))` where `<Type>` is the matching basic land subtype — `Forestwalk` → `KeywordAbility::Landwalk(reg.interner_mut().intern("Forest"))`. Intern the subtype the same way card subtypes are interned. Ignore the generic `Landwalk` umbrella keyword Scryfall also lists; only the specific `<type>walk` entry maps. (Generic/nonbasic landwalk is NOT supported — emit `keywords: vec![]` for those.)
- Ward (parametrized, fully implemented): for Scryfall keyword `Ward {cost}` with a MANA cost (e.g. "Ward {2}"), emit `KeywordAbility::Ward(ManaCost::parse("{2}").expect("valid cost"))`. If the ward cost is non-mana ("Ward—Pay 3 life", "Ward—Discard a card"), that form is NOT expressible — emit `keywords: vec![]` and note the gap.
- Cycling (parametrized, fully implemented): for Scryfall keyword `Cycling {cost}` (a mana cost in the rules text, e.g. "Cycling {2}"), emit `KeywordAbility::Cycling(ManaCost::parse("{2}").expect("valid cost"))`. The engine synthesizes the "[cost], discard this card: draw a card" activated ability from the keyword. For a cost that is not mana ("Cycling—Pay 2 life"), emit `KeywordAbility::Cycling(ManaCost::default())` AND write the ability yourself, with `activation_zone: ActivationZone::Hand` and `cycling: Some(CyclingAbility::Draw)` beside `discard_self: true` in its `ActivationCost` (import `CyclingAbility` from `arcana_core::registry`).
- Typecycling (parametrized, fully implemented): for "[Type]cycling {cost}" emit `KeywordAbility::typecycling(ManaCost::parse("{2}").expect("valid cost"), <what it finds>)` (import `CyclingFor` from `arcana_core::effects`): `Plainscycling`, `Slivercycling`, `Wizardcycling` → `CyclingFor::Subtype(reg.interner_mut().intern("Plains"))` with that type's name; `Basic landcycling` → `CyclingFor::BASIC_LAND`; `Artifact landcycling` → `CyclingFor::ARTIFACT_LAND`; other card types → `CyclingFor::Types { supertypes, types }`. List it once for each one printed ("Swampcycling {2}, mountaincycling {2}" is two). The engine synthesizes the "[cost], discard this card: search" activated ability, so do NOT write it out and do NOT emit `Cycling` for it as well. Ignore the umbrella keywords `Typecycling`, `Landcycling` and `Cycling` that Scryfall lists beside it.
- Scavenge (parametrized, fully implemented): for Scryfall keyword `Scavenge {cost}` (a mana cost in the rules text, e.g. "Scavenge {1}{B/G}"), emit `KeywordAbility::Scavenge(ManaCost::parse("{1}{B/G}").expect("valid cost"))`. The engine synthesizes the graveyard activated ability ("[cost], exile this card from your graveyard: put +1/+1 counters equal to this card's power on target creature; sorcery speed").
- Spell cast-modifier keywords (fully implemented): unit variants `KeywordAbility::Convoke`, `KeywordAbility::Delve`; parametrized mana-cost variants `KeywordAbility::Flashback(ManaCost::parse("{cost}").expect("valid cost"))`, `KeywordAbility::Kicker(ManaCost::parse("{cost}").expect("valid cost"))` (read `entry.kicked` in the resolver for "if this spell was kicked"), and `KeywordAbility::Madness(ManaCost::parse("{cost}").expect("valid cost"))`.
- Pre-wired marker keyword (recognized but rules NOT yet implemented): `Warp`. If the card's Scryfall keyword is `Warp`, DO emit it as `KeywordAbility::Warp` so the catalog records it. It will be quarantined by the verify pipeline as "rules unimplemented" (the warp cast mechanic is deferred) — that is expected and correct; still emit the marker.
- Prowess (unit variant, fully implemented): for Scryfall keyword `Prowess`, put `KeywordAbility::Prowess` in `keywords` and write nothing else for it — the engine puts the prowess trigger on the stack whenever the creature's controller casts a noncreature spell, and it resolves as +1/+1 until end of turn. List it once for each printed instance ("Prowess, prowess" is `KeywordAbility::Prowess` twice). Do NOT write it out as a `SpellCast` trigger, for the first instance or any other. A token "with prowess" takes `KeywordAbility::Prowess` in its `TokenDefinition.keywords`.
- Cascade (fully implemented): for Scryfall keyword `Cascade`, put `KeywordAbility::Cascade` in `keywords` AND chain `.with_triggered_ability(arcana_core::keywords::cascade_trigger_def(<id>))` on the `CardDefinition`, where `<id>` is a trigger id no other triggered ability of the card uses. The keyword alone does nothing; the builder is the "when you cast this spell" trigger. A card that prints cascade more than once ("Cascade, cascade") lists the keyword and chains the builder once for each instance, each with its own id. "Spells you cast have cascade" (a grant to other spells) is not expressible: GAP it.
- Storm (marker only, NOT implemented): `KeywordAbility::Storm` on its own does nothing — no engine code reads it, so the spell is NOT copied. For Scryfall keyword `Storm`, list `KeywordAbility::Storm` so the catalog records it, and note `// GAP: storm is not wired; the keyword alone does not copy the spell` in the doc comment. Do NOT chain a trigger for it and do NOT describe the copies as handled by the engine.
- The above is the COMPLETE usable keyword surface. Any other keyword (Escalate, Spree, etc.) is NOT available for this card class: emit `keywords: vec![]` and note the gap in the doc comment.
- Spell abilities: `.with_spell_ability(SpellAbilityDef { text, target_requirements, modal: None, effect: resolve })` where `resolve` is a free fn `fn(_: &GameState, entry: &StackEntry, _: &CardRegistry) -> Vec<Effect>`.
- Modal spells (Charms, "Choose one — …"): use `modal: Some(ModalSpec { min_modes: 1, max_modes: 1, clauses: vec![ModeClause { text: "…".into(), target_requirements: vec![req_for_this_mode] }, …] })`. Each clause owns its own targets (the engine concatenates chosen clauses' targets in card order). Set `effect: arcana_core::registry::dispatch_modal_effect` (a STATIC function pointer — do not invent your own dispatcher). Then attach per-mode callbacks: `.with_mode_effects(vec![mode_0_resolve, mode_1_resolve, …])`. Each `mode_N_resolve` is a free fn with the same `(&GameState, &StackEntry, &CardRegistry) -> Vec<Effect>` signature; the dispatcher calls only the chosen ones. For "Choose one OR both" use `min_modes: 1, max_modes: 2`; for "Choose two" use `min_modes: 2, max_modes: 2`. Import `ModalSpec, ModeClause, dispatch_modal_effect` from `arcana_core::registry`.
- Triggered abilities: `.with_triggered_ability(TriggeredAbilityDef { id, trigger_condition, intervening_if, effect, trigger_zones, frequency, target_requirements })`. `id` is a per-card `u32` starting at 1. `effect` is a free fn `fn(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect>`.
- INTERVENING-IF (CR 603.4) — when a trigger has an "if" clause GATING whether it happens at all ("At the beginning of your upkeep, IF you control three or more artifacts, …"; "Whenever a creature dies, IF you have 13 or less life, …"; "At the beginning of your upkeep, IF ~ has no +1/+1 counters on it, …"), set `intervening_if: Some(my_condition)` — do NOT bake the check into the effect body, and do NOT GAP it / fire unconditionally. `my_condition` is a free fn `fn(_: &GameState, source: ObjectId, you: PlayerId, _reg: &CardRegistry) -> bool` (state, the ability's source object, its controller, the card registry — the registry param is REQUIRED even when unused; name it `_reg`) that returns true to allow the trigger. Implement it with the `arcana_core::conditions` predicates (`use arcana_core::conditions;`), or `script::` for amounts. Available `conditions::` helpers: `you_control_at_least(s, you, &filter, n)` · `you_control_at_most(..)` · `you_control_a(s, you, &filter)` · `life_at_least(s, you, n)` · `life_at_most(s, you, n)` · `hand_at_least(s, you, n)` · `hand_empty(s, you)` · `graveyard_at_least(s, you, n)` · `you_control_others_at_least(s, source, you, &filter, n)` ("if you control ANOTHER …", "N or more OTHER …": the source does not count, so do NOT ask for one more instead) · `you_control_no_other(s, source, you, &filter)` · `source_has_counter(s, source, kind)` · `source_counters_at_least(s, source, kind, n)` · `source_power_at_least(s, source, n)` · `source_is_tapped(s, source)` · `source_is_untapped(s, source)`. The engine checks `intervening_if` both as the ability triggers and (per CR 603.4) again when it resolves, when the source may have left: read the source only through these helpers or `s.object_or_lki(source)`, never `s.objects.get(source)`. Import `ObjectId` from `arcana_core::objects`. Example:
```rust
fn if_control_three_artifacts(
    s: &GameState, _src: ObjectId, you: PlayerId, _reg: &CardRegistry,
) -> bool {
    conditions::you_control_at_least(
        s, you,
        &ObjectFilter { types: Some(TypeLine::ARTIFACT.into()), ..Default::default() },
        3,
    )
}
// …then on the TriggeredAbilityDef: intervening_if: Some(if_control_three_artifacts),
```
(A trigger with no "if" clause keeps `intervening_if: None`. "if able" / "may" are NOT intervening-if — those are resolution-time choices, not a gate.)
- NOT an intervening-if, though it looks like one:
  - "your second card/spell each turn" names the event. Use `trigger_condition: TriggerCondition::Custom(your_nth_draw::<2>)` / `TriggerCondition::Custom(your_nth_spell::<2>)` (import from `arcana_core::triggers`) with `intervening_if: None`. Never compare a whole-turn count with `== 2`: two cards drawn at once would count wrong.
  - "attacks WHILE you control an artifact", "whenever you attack WHILE creatures you control have total power 8 or greater", "AS LONG AS …, this has 'when this dies, …'", a state trigger ("When you have 10 or less life, …"): the condition holds as the ability triggers and is not looked at again. Set `intervening_if: Some(my_condition)` AND chain `.with_trigger_time_condition(<that trigger's id>)` on the `CardDefinition`.
  - An "if" at the END of the sentence ("put two +1/+1 counters on it if you gained life this turn", "discard a card if you don't control an Ogre"): the ability always triggers. Keep `intervening_if: None` and check it in the effect fn, returning `Vec::new()` when it is false.
- Characteristics: build via struct literal with `..Default::default()` at the end. Do not omit `..Default::default()`.
- Enters-with clauses (CR 121.6a): chain `.with_enters_with(<EntersWithSpec>)` (import `EntersWithSpec` from `arcana_core::registry`). Complete set:
  - `EntersWithSpec::Counters { kind: CounterKind::PlusOnePlusOne, count: N }` ("enters with N +1/+1 counters")
  - `EntersWithSpec::CountersFromX { kind: CounterKind::PlusOnePlusOne }` ("enters with X +1/+1 counters", e.g. Walking Ballista / Hangarback Walker / Endless One)
  - `EntersWithSpec::CountersFromDelveCount { kind: CounterKind::PlusOnePlusOne }` ("enters with a +1/+1 counter for each card exiled with delve", e.g. Murktide Regent)
  - `EntersWithSpec::Tapped` ("enters tapped")
  - `EntersWithSpec::TappedUnlessControl { filter }` (check-lands: "enters tapped unless you control a [Plains or Mountain]")
  - `EntersWithSpec::TappedUnlessControlCount { filter, min, max }` (fast-lands `min: 0, max: 2`; slow-lands `min: 2, max: u32::MAX`)
  - `EntersWithSpec::TappedUnlessAnyPlayerLifeAtMost { life: 13 }` (DSK surveil-land life threshold)
  - `EntersWithSpec::TappedUnlessPayLife { life: 2 }` (shock-lands: "you may pay 2 life; if you don't, enters tapped")
  - `EntersWithSpec::TappedUnlessReveal { filter }` (reveal-lands: "you may reveal a [filter] card from your hand; if you don't, enters tapped")
  - `EntersWithSpec::ChooseColor` ("As this creature enters, choose a color."). The permanent remembers the color. "This creature has protection from the chosen color" is `.with_static(vec![ContinuousEffect::conditional_self(NULL_OBJECT_ID, SourceCondition::Always, SelfModification::GrantKeyword(KeywordAbility::Protection(ProtectionQuality::ChosenColor)), Duration::WhileSourceOnBattlefield)])`; on an Aura, `ContinuousEffect::attached_protection(NULL_OBJECT_ID, ProtectionQuality::ChosenColor, <ProtectionExemption>, Duration::WhileSourceOnBattlefield)`. An activated ability that uses the color reads `state.object_or_lki(ctx.source).and_then(|o| o.chosen_color)`. Never an enters trigger.
- Spell self cost reduction (CR 601.2f — "This spell costs {1} less to cast for each …", e.g. Embercleave): chain `.with_spell_cost_reduction(my_reduction_fn)` on `CardDefinition`, where `fn my_reduction_fn(state: &GameState, _card: ObjectId, caster: PlayerId, _reg: &CardRegistry) -> u32` returns the generic mana to subtract (floored at 0).
- Mandatory additional spell costs (CR 118.8 / 601.2f — "As an additional cost to cast this spell, …", e.g. Lightning Axe, Thrill of Possibility, Village Rites, Bone Shards): import `SpellAdditionalCost` from `arcana_core::registry` and chain `.with_additional_cost(<SpellAdditionalCost>)` on `CardDefinition` (multiple calls are conjunctive). Constructors: `SpellAdditionalCost::discard(n)`, `SpellAdditionalCost::discard_filtered(filter, n)`, `SpellAdditionalCost::sacrifice(filter, n)` (implicitly scopes to permanents the caster controls), `SpellAdditionalCost::pay_life(n)`, `SpellAdditionalCost::pay_mana(ManaCost::parse("...").expect("valid cost"))`, `SpellAdditionalCost::exile_from_graveyard(filter, n)`, and `SpellAdditionalCost::either(a, b)` for "… or …" choices (e.g. `SpellAdditionalCost::either(SpellAdditionalCost::discard(1), SpellAdditionalCost::pay_mana(ManaCost::parse("{5}").expect("valid cost")))`). Enforced on every main-face cast including flashback/madness/free casts; a `PayMana` branch is not marked kicked and does not change mana value. (Note: `StackEntry` does not yet carry sacrificed-permanent LKI for Fling-style *spells* — GAP that spell clause. For *activated* abilities with `sacrifice_other`, `ActivationContext::sacrificed` + `script::last_known_power` / `script::last_known_toughness` ARE implemented.)
- Printed static abilities (CR 604): chain `.with_static(vec![...])` on `CardDefinition`, building each `ContinuousEffect` with `arcana_core::objects::NULL_OBJECT_ID` as its source and `Duration::WhileSourceOnBattlefield` (or `Duration::WhileControllerTurn` for "during your turn", `Duration::WhileSourceEquipped` for "as long as this creature is equipped", `Duration::WhileSourceShowsFace(face)`). Use only source-live builders (`filtered_*`, `attached_*`, `conditional_self`, `attack_tax`, `spell_cost_modifier`, `cast_as_though_flash`, `spell_cast_limit`, etc. — never `anthem`/`keyword_anthem`, which hardcode a `PlayerId`). For conditional or unconditional self-statics (Metalcraft, Threshold-like board counts, Attacking, Devotion, or always-on "~ can't be blocked" / "~ attacks each combat if able" / "~ doesn't untap during your untap step"), use `ContinuousEffect::conditional_self(NULL_OBJECT_ID, <SourceCondition>, <SelfModification>, Duration::WhileSourceOnBattlefield)` — e.g. `SourceCondition::Always` with `SelfModification::CantBeBlocked` / `SelfModification::MustAttack` / `SelfModification::DontUntap`, or `SourceCondition::ControllerControlsAtLeast { filter: ObjectFilter::permanent().with_types(TypeLine::ARTIFACT.into()), min: 3 }` with `SelfModification::GrantKeyword(KeywordAbility::Protection(ProtectionQuality::AnyColor))` (`SourceCondition`: `Always`, `ControllerControlsAtLeast`, `ControllerHandSizeAtLeast`, `Attacking`, `ControllerDevotionBelow`, `CountersAtLeast`; `SelfModification`: `ModifyPt`, `RemoveTypes`, `AddSubtypes`, `CantAttackOrBlock`, `CantBeBlocked`, `MustAttack`, `DontUntap`, `GrantKeyword`). "This creature can't block" (no condition, no "this turn") is `ContinuousEffect::filtered_cant_block(NULL_OBJECT_ID, ObjectFilter::this_object(), Duration::WhileSourceOnBattlefield)` in its own `.with_static(vec![...])`; "can't block and can't be blocked" is that part and the `SelfModification::CantBeBlocked` part in ONE call. On a two-faced card whose back face alone prints it, use `Duration::WhileSourceShowsFace(1)`. These are never a GAP, and never an enters trigger that installs the restriction: a trigger can be countered, and it stays when the permanent loses its abilities. "As long as this creature has three or more +1/+1 counters on it, it has flying and is a Knight in addition to its other types" is one `.with_static(vec![...])` of two such parts under `SourceCondition::CountersAtLeast { kind: CounterKind::PlusOnePlusOne, min: 3 }`: one with `SelfModification::GrantKeyword(KeywordAbility::Flying)`, one with `SelfModification::AddSubtypes(subtypes)`. The parts of one `.with_static` call are one printed ability and are on or off together, decided by the first part, so a second ability with its own condition ("…ten or more +1/+1 counters on it, it has indestructible") goes in its own `.with_static` call, and so does each set of permanents one ability names, because the first part decides which permanents all the parts reach: "During your turn, Yuna and enchantment creatures you control have trample" is one call for Yuna (`conditional_self`) and one for the others (`filtered_keyword` with `.excluding_source()`), both with `Duration::WhileControllerTurn`. The engine repoints the source on entry before SBAs, so printed statics need no ETB trigger (ETB `InstallContinuousEffect` also remains valid for one-shot or level-up installs).
- Printed static replacement effects (CR 614 — Hardened Scales, Doubling Season, Boon Reflection, Kismet, Rest in Peace, Worship, etc.): chain `.with_replacement(ReplacementEffect { source: NULL_OBJECT_ID, id: 0, ..., duration: ReplacementDuration::WhileSourceOnBattlefield, state_gate: None })` (or `.with_replacements(vec![...])`) directly on `CardDefinition`. "Prevent all [combat / noncombat] damage that would be dealt to this creature" is `ReplacementCondition::WouldDealDamage { source_filter: ObjectFilter::default(), target_filter: TargetFilter::Permanent(ObjectFilter::this_object()), combat: None }` (`Some(true)` for combat damage, `Some(false)` for noncombat) with `ReplacementKind::PreventAllDamage`; "to other creatures you control" takes `ObjectFilter::creature().controlled_by(ControllerConstraint::You).excluding_source()`, "by this creature" puts `ObjectFilter::this_object()` in `source_filter`, and "During your turn, prevent …" adds `state_gate: Some(arcana_core::conditions::is_your_turn)`. Never an enters trigger with `Effect::PreventDamage`. "Damage can't be prevented" is the same condition for the damage it speaks of, with `target_filter: TargetFilter::AnyTarget` and `ReplacementKind::DamageCantBePrevented` (use `ReplacementDuration::WhileSourceShowsFace(1)` for a back-face replacement on a transforming DFC). The engine repoints `source` and installs them synchronously on entry (no ETB trigger needed, active immediately, face-gated on transform, cleaned up on departure, copied onto token copies).
- Exert ("You may exert this creature as it attacks. When you do, …"): chain `.with_exert_as_it_attacks()` on `CardDefinition` and author the payoff trigger with `trigger_condition: TriggerCondition::Custom(arcana_core::triggers::self_exerted)`.
- CardDefinition chaining ends with `reg.register(CardDefinition::new(name, chars).with_...(...))`."#;

// =============================================================================
// few-shot seed sources (kept in sync with arcana-cards via include_str!)
// =============================================================================

/// A card file without the SPDX lines at its head. The prompts show the card,
/// and landing one adds the header (`scripts/spdx_headers.py`).
const fn without_license_header(mut src: &str) -> &str {
    while let [b'/', b'/', b' ', b'S', b'P', b'D', b'X', b'-', ..] = src.as_bytes() {
        let mut end = 0;
        while src.as_bytes()[end] != b'\n' { end += 1; }
        src = src.split_at(end + 1).1;
    }
    src
}

const FS_GRIZZLY_BEARS: &str =
    without_license_header(include_str!("../../arcana-cards/src/lea/grizzly_bears.rs"));
const FS_SERRA_ANGEL: &str =
    without_license_header(include_str!("../../arcana-cards/src/lea/serra_angel.rs"));
const FS_GIANT_SPIDER: &str =
    without_license_header(include_str!("../../arcana-cards/src/lea/giant_spider.rs"));
const FS_LIGHTNING_BOLT: &str =
    without_license_header(include_str!("../../arcana-cards/src/lea/lightning_bolt.rs"));
const FS_MURDER: &str =
    without_license_header(include_str!("../../arcana-cards/src/isd/murder.rs"));
const FS_COUNTERSPELL: &str =
    without_license_header(include_str!("../../arcana-cards/src/lea/counterspell.rs"));
const FS_ELVISH_VISIONARY: &str =
    without_license_header(include_str!("../../arcana-cards/src/lrw/elvish_visionary.rs"));
const FS_YOUNG_PYROMANCER: &str =
    without_license_header(include_str!("../../arcana-cards/src/m14/young_pyromancer.rs"));
const FS_WELDFAST_ENGINEER: &str =
    without_license_header(include_str!("../../arcana-cards/src/aer/weldfast_engineer.rs"));
const FS_LLANOWAR_ELVES: &str =
    without_license_header(include_str!("../../arcana-cards/src/lea/llanowar_elves.rs"));
const FS_PRODIGAL_SORCERER: &str =
    without_license_header(include_str!("../../arcana-cards/src/lea/prodigal_sorcerer.rs"));
const FS_BONECRUSHER_GIANT: &str =
    without_license_header(include_str!("../../arcana-cards/src/eld/bonecrusher_giant.rs"));
const FS_PREORDAIN: &str =
    without_license_header(include_str!("../../arcana-cards/src/m11/preordain.rs"));
const FS_SERVO_EXHIBITION: &str =
    without_license_header(include_str!("../../arcana-cards/src/aer/servo_exhibition.rs"));
// Wave-1 seed exemplars (catalog breadth plan §2).
const FS_ANGELIC_CHORUS: &str =
    without_license_header(include_str!("../../arcana-cards/src/bbd/angelic_chorus.rs"));
const FS_PHYREXIAN_TYRANNY: &str =
    without_license_header(include_str!("../../arcana-cards/src/s2x2/phyrexian_tyranny.rs"));
const FS_UNDERWORLD_DREAMS: &str =
    without_license_header(include_str!("../../arcana-cards/src/leg/underworld_dreams.rs"));
const FS_MIND_STONE: &str =
    without_license_header(include_str!("../../arcana-cards/src/wth/mind_stone.rs"));
const FS_ROGUES_PASSAGE: &str =
    without_license_header(include_str!("../../arcana-cards/src/rtr/rogue_s_passage.rs"));
const FS_DIMIR_GUILDGATE: &str =
    without_license_header(include_str!("../../arcana-cards/src/rtr/dimir_guildgate.rs"));
const FS_GLORIOUS_ANTHEM: &str =
    without_license_header(include_str!("../../arcana-cards/src/po2/glorious_anthem.rs"));
const FS_BONESPLITTER: &str =
    without_license_header(include_str!("../../arcana-cards/src/mrd/bonesplitter.rs"));
// Wave-2 Aura seed exemplars.
const FS_HOLY_STRENGTH: &str =
    without_license_header(include_str!("../../arcana-cards/src/lea/holy_strength.rs"));
const FS_PACIFISM: &str =
    without_license_header(include_str!("../../arcana-cards/src/mir/pacifism.rs"));
const FS_CHANDRA_PYROMASTER: &str =
    without_license_header(include_str!("../../arcana-cards/src/m15/chandra_pyromaster.rs"));

// =============================================================================
// shared target-card spec block
// =============================================================================

/// Render the target card's identifying fields as a compact,
/// labelled block for insertion into user prompts. Keeps every
/// per-shape template consistent on what's given to the model.
fn card_spec(card: &Card) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!("Name: {}", card.name));
    // Front-face accessors: MDFC (and other faces-only layouts) leave
    // these empty at the top level — the printed cost / P/T / colors
    // live on `card_faces[0]`. Without the fallback the spec would
    // omit the mana cost, P/T, and colors entirely and the model
    // would have to guess them (the source of systematic MDFC
    // mis-transcription).
    if let Some(cost) = card.front_mana_cost() {
        lines.push(format!("Mana cost: {cost}"));
    }
    lines.push(format!("Type line: {}", card.type_line));
    if let (Some(p), Some(t)) = (card.front_power(), card.front_toughness()) {
        lines.push(format!("Power/Toughness: {p}/{t}"));
    }
    // Without these two lines the model guessed: 122 of some 300
    // planeswalkers and 31 of 36 battles were landed with a wrong number.
    if let Some(loyalty) = card.front_loyalty() {
        lines.push(format!("Loyalty: {loyalty}"));
    }
    if let Some(defense) = card.front_defense() {
        lines.push(format!("Defense: {defense}"));
    }
    let colors = card.front_colors();
    if !colors.is_empty() {
        lines.push(format!("Colors: {}", colors.join(", ")));
    }
    // The other face's own cost, power, toughness, loyalty and colors: the
    // lines above are the front face's, and a back face copied from them was
    // wrong on some 180 double-faced cards.
    if let Some(face) = card.second_face() {
        let mut facts = vec![format!("Other face: {}", face.name)];
        if let Some(cost) = face.mana_cost.as_deref().filter(|c| !c.is_empty()) {
            facts.push(format!("mana cost {cost}"));
        }
        if let Some(type_line) = &face.type_line {
            facts.push(format!("type line {type_line}"));
        }
        if let (Some(p), Some(t)) = (&face.power, &face.toughness) {
            facts.push(format!("power/toughness {p}/{t}"));
        }
        if let Some(loyalty) = &face.loyalty {
            facts.push(format!("loyalty {loyalty}"));
        }
        if let Some(colors) = &face.colors {
            facts.push(if colors.is_empty() { "colorless".into() } else { format!("colors {}", colors.join(", ")) });
        }
        lines.push(facts.join("; "));
    }
    if !card.keywords.is_empty() {
        lines.push(format!(
            "Keywords (Scryfall-parsed): {}",
            card.keywords.join(", ")
        ));
    }
    let oracle = card.effective_oracle_text();
    let oracle_display = if oracle.trim().is_empty() {
        "(empty — vanilla)".to_string()
    } else {
        oracle
    };
    lines.push(format!("Oracle text:\n{oracle_display}"));
    lines.join("\n")
}

// =============================================================================
// shared engine-effect catalog (binding-parameterised)
// =============================================================================

/// The `Effect`-construction + card-scripting reference. Every resolver-
/// bearing shape (single-effect spells, triggered abilities, activated
/// abilities, multi-face cards, sagas, classes, battles) renders from this
/// single source of truth — only the binding that carries `.controller` /
/// `.source` / `.targets` differs (`entry: &StackEntry` for a spell,
/// `trig: &PendingTrigger` for a triggered ability, `ctx: &ActivationContext`
/// for an activated ability). The `{BINDING}` marker is resolved by
/// [`effect_catalog`].
const ENGINE_EFFECT_CATALOG: &str = r#"ENGINE EFFECT CATALOG — these `Effect` variants are part of the engine API. Construct each EXACTLY as written: use only the field names shown, never add a field (no `optional`, no `count` on `CreateToken`, no `creature_a` on `Fight`) and never rename one. For 'do this N times' / 'create N tokens', repeat the whole `Effect` value N times in the `vec!` — there is no count field. `p` means a `PlayerId` (use `{BINDING}.controller` for 'you'; for 'target player'/'target opponent' read it from the target — the `TargetChoice::Player` arm). `id` means an `ObjectId` read from `{BINDING}.targets.targets.first()` (single-target shape).

Imports (use these EXACT paths): `Effect`, `TokenDefinition`, `DiscardChoice`, `KeywordAbility`, `DelayedWhen`, `DelayedAction` from `arcana_core::effects`; `Duration` from `arcana_core::layers`; `CounterKind`, `ManaColor` from `arcana_core::types`; `Zone` from `arcana_core::zones`; `ObjectFilter`, `TargetRequirement`, `TargetFilter`, `TargetCount`, `TargetChoice`, `ControllerConstraint` from `arcana_core::targets`; `ManaUnit` from `arcana_core::mana`; `ReplacementDuration` from `arcana_core::replacement`; `script` from `arcana_core` (i.e. `use arcana_core::script;`). (`KeywordAbility` is in `arcana_core::effects`, NOT `arcana_core::types`. The registry module is `arcana_core::registry`, NOT `card_registry`.)

TYPE-LINE RULE: `TypeLine::CREATURE` / `LAND` / `ARTIFACT` / `INSTANT` / `SORCERY` / `PLANESWALKER` etc. are bitflag CONSTS, not `TypeLine` values. Anywhere a `TypeLine` is needed (an `ObjectFilter`'s `with_types` / `with_types_any` / `without_types`, a `TokenDefinition.types`) write `TypeLine::LAND.into()` for one type, or `TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE)` to combine. Never pass a bare `TypeLine::LAND`, and NEVER a bare bitwise-or `TypeLine::INSTANT | TypeLine::SORCERY` (that's a `u16`) — wrap combined consts in `TypeLine(..)`.

TARGET SPEC — an ability or spell that targets ("target creature", "deals damage to target player") declares `target_requirements: Vec<TargetRequirement>` on its def; a non-targeting ability uses `Vec::new()`. Helper constructors: `TargetRequirement::target_creature()`, `TargetRequirement::target_player()`, `TargetRequirement::any_target()`. For anything else use the struct literal with EXACTLY these THREE fields — `filter`, `count`, `controller` (omit none):
- `TargetRequirement { filter: TargetFilter::Permanent(ObjectFilter::new().with_types(TypeLine::ARTIFACT.into())), count: TargetCount::Exactly(1), controller: None }`
- `TargetFilter` — the COMPLETE set, never invent one: `TargetFilter::Creature`, `TargetFilter::Player` (any player), `TargetFilter::PlayerIs(ControllerConstraint::You)` (you, or `Opponent` for an opponent, as in 'damage that would be dealt to you'), `TargetFilter::AnyTarget`, `TargetFilter::Permanent(ObjectFilter)`, `TargetFilter::Spell(ObjectFilter)` (counter-spells — filter the spell by type), `TargetFilter::AbilityOnStack { activated: true, triggered: false, source_filter: None }` ('counter target activated ability' — abilities on the stack; `triggered: true` for 'or triggered'; `source_filter: Some(<ObjectFilter>)` for 'from a noncreature source'; resolve with `Effect::Counter`), `TargetFilter::Card { zone: Zone::Graveyard(0), filter: ObjectFilter::creature() }` (a card in a graveyard; the number means nothing, so the requirement's `controller` MUST say whose: `Some(ControllerConstraint::You)` for "from your graveyard", `Some(ControllerConstraint::Opponent)` for "an opponent's", `Some(ControllerConstraint::Any)` for "a graveyard"), `TargetFilter::SingleGraveyard(ObjectFilter::new())` ("up to two target cards from a SINGLE graveyard" — one requirement with the text's `count`, e.g. `TargetCount::UpTo(2)`, and `controller: None`; the engine offers only cards that share a graveyard, so there is nothing to GAP), and two endings for any of these, `.other_than_source()` and `.other_than_earlier_targets()` (SEVERAL targets, below).
- WHOSE target: `TargetRequirement::target_creature()`, and any filter without a side, offers EVERYONE's permanents, so use it only for a bare 'target creature'. 'target creature you control' → `TargetFilter::Permanent(ObjectFilter::creature().controlled_by(ControllerConstraint::You))`; 'an opponent controls', 'you don't control', 'defending player controls' and 'that player controls' (the player just dealt damage) → the same with `ControllerConstraint::Opponent`. The same goes for a trigger's own filter: 'whenever another creature enters' has no side, 'whenever another creature you control enters' has `You`.
- SEVERAL targets. "Two target creatures", "up to two target cards" is ONE requirement with `count: TargetCount::Exactly(2)` / `UpTo(2)`, never two requirements: one word "target" can't take the same object twice. "Target creature … ANOTHER target creature", "any OTHER target" after a first target, "a SECOND target …" is TWO requirements, and the later one ends with `.other_than_earlier_targets()`: `TargetRequirement::target_creature().other_than_earlier_targets()`, or on the filter, `TargetFilter::Permanent(<ObjectFilter>).other_than_earlier_targets()`. Two separate targets with no such word ("tap target creature. Untap target creature") may be the same one, so leave it off. "Any OTHER target" where the source itself is meant ("whenever this creature is dealt damage, it deals that much damage to any other target") → `TargetFilter::AnyTarget.other_than_source()`. The engine never offers a barred target, so write no check in the effect fn and no `// GAP:` for it.
- `TargetCount` — the COMPLETE set: `TargetCount::Exactly(1)`, `TargetCount::UpTo(n)`, `TargetCount::Between(min, max)` (e.g. `Between(1, 2)` for "one or two target …"), `TargetCount::Any`, `TargetCount::X` (EXACTLY X: "{X}, {T}: Untap X target lands" — X is the `{X}` paid), `TargetCount::UpToX` ("up to that many" — with `.with_trigger_dynamic_x`). `controller` is `Option<ControllerConstraint>` — use `None` and constrain inside the `ObjectFilter`, except for `TargetFilter::Card` in a graveyard (above), where it is always `Some`.
- "ANOTHER target …", "up to one OTHER target …", "target … OTHER THAN this creature": the source is never a legal target, so end the `ObjectFilter` with `.excluding_source()`. "Another target creature" → `TargetFilter::Permanent(ObjectFilter::creature().excluding_source())`; "another target creature you control" → `TargetFilter::Permanent(ObjectFilter::creature().controlled_by(ControllerConstraint::You).excluding_source())`. NEVER `TargetFilter::Creature` or `TargetRequirement::target_creature()` here, and never a check in the effect fn: with nothing else to target the ability must be removed (CR 603.3d), not resolve and do nothing. After a first target, "another" means that target and not the source: see SEVERAL targets.
The handler READS a chosen target from `{BINDING}.targets` — match it, never copy it (`TargetChoice` is NOT `Copy`):
    let Some(target) = {BINDING}.targets.targets.first() else { return Vec::new(); };
    let TargetChoice::Object(id) = target else { return Vec::new(); };
    // `id` is `&ObjectId`; pass it to an Effect as `target: *id`.
Use the `TargetChoice::Player(p)` arm for a player target (`p` is `&PlayerId`).

Card flow (no target — player is `{BINDING}.controller` or a target player):
- `Effect::DrawCards { player: p, count: u32 }`
- `Effect::Discard { player: p, count: u32, choice: DiscardChoice::ControllerChooses }`  (or `::OpponentChooses` / `::Random`)
- `Effect::Mill { player: p, count: u32 }`  ·  `Effect::Surveil { player: p, count: u32 }`  ·  `Effect::Scry { player: p, count: u32 }`  ·  `Effect::Shuffle { player: p }`
- `Effect::DigTopN { player: p, count: u32, filter: Option<ObjectFilter>, rest: DigRest }`  — "Look at the top N cards of your library. You may put one [card matching filter] into your hand. Put the rest [per rest]." The canonical single-pick impulse / dig. `filter: None` means any card is takeable; `rest` is `DigRest::BottomRandom` or `DigRest::Graveyard`. Import `DigRest` from `arcana_core::effects`, `ObjectFilter` from `arcana_core::targets`.
- `Effect::DigTopNTo { player: p, count: u32, filter: Option<ObjectFilter>, min: u32, max: u32, dest: DigDest, rest: DigRest }`  — generalized multi-pick / battlefield dig: "Look at the top N cards of your library. Put between `min` and `max` [matching] cards into `dest` (`DigDest::Hand`, `DigDest::Battlefield`, `DigDest::BattlefieldTapped`, or `DigDest::ExileToPlay(PlayUntil::EndOfTurn)` for "Exile one of those cards. You may play the exiled card this turn"). Put the rest [per `rest`]." (e.g. Collected Company: `count: 6, filter: Some(ObjectFilter::creature().with_max_cmc(3)), min: 0, max: 2, dest: DigDest::Battlefield, rest: DigRest::BottomRandom`; Dig Through Time: `count: 7, filter: None, min: 2, max: 2, dest: DigDest::Hand, rest: DigRest::BottomRandom`). Battlefield picks enter simultaneously (CR 613.7m). Import `DigDest`, `DigRest` from `arcana_core::effects`.
- `Effect::RevealUntil { player: p, filter: ObjectFilter, found_dest: RevealDest, rest: DigRest, max_reveal: Option<u32> }`  — "Reveal cards from the top of your library until you reveal a [filter] card. Put it [per found_dest], and the rest [per rest]." Deterministic: the FIRST matching card is taken (no choice). `found_dest` is `RevealDest::Hand` ("into your hand") `RevealDest::Battlefield` ("onto the battlefield") or `RevealDest::Graveyard` ("then puts those cards into their graveyard", with `DigRest::Graveyard`). `rest` is `DigRest::BottomRandom` or `DigRest::Graveyard`. `max_reveal: None` digs the whole library; `Some(n)` caps the depth. Import `RevealDest` and `DigRest` from `arcana_core::effects`. Use this for "reveal until you find a ~" rather than GAP-ing. (Distinct from `DigTopN`, which looks at a fixed count with an optional pick.)
- `Effect::ExileTopMayCast { player: p, otherwise: Box::new(<Effect>) }`  — "Exile the top card of your library. You may cast that card [now at normal cost]. If you don't, [otherwise]." (Chandra, Torch of Defiance).
- `Effect::ExileTopFaceDownLinked { player: p, link_to: {BINDING}.source }`  — "Exile the top card of your library face down", linked to `{BINDING}.source` (Bomat Courier).

Life and player counters:
- `Effect::GainLife { player: p, amount: u32 }`  ·  `Effect::LoseLife { player: p, amount: u32 }`
- `Effect::GainEnergy { player: p, amount: u32 }`  — "you get N {E}" (energy counters). Use instead of GAP-ing energy gain. (Spending energy as a cost is not yet a cost field — GAP the spend side if a card pays {E}.)
- `Effect::GivePlayerCounters { player: p, kind: CounterKind::Poison, count: u32 }`  — place `count` counters (`Poison` / `Energy`) on a player.
- `Effect::SetLifeTotal { player: p, amount: u32 }`

Single permanent / card target (`id` from the first target):
- `Effect::DestroyPermanent { target: id }`  ·  `Effect::ExilePermanent { target: id }`  ·  `Effect::SacrificePermanent { target: id }` (its controller sacrifices this specific permanent — bypasses indestructible/regeneration; prefer over `DestroyPermanent` when oracle says sacrifice)
- `Effect::ExileAndSchedule { target: id, source: {BINDING}.source, controller: {BINDING}.controller, when: DelayedWhen::NextEndStep, action: DelayedAction::ReturnFromExileToBattlefield }`  — delayed blink: exiles `target`, captures its new exile id (CR 400.7), and schedules `action` on that exiled card. Prefer this over separate `ExilePermanent` + `DelayedAction` for delayed-blink cards.
- `Effect::ReturnToHand { target: id }`  (bounce a permanent)
- `Effect::Tap { target: id }`  ·  `Effect::Untap { target: id }`
- `Effect::PutOnTopOfLibrary { target: id }`  ·  `Effect::PutOnBottomOfLibrary { target: id }`
- `Effect::ReturnFromGraveyardToHand { target: id }`  ·  `Effect::ReturnFromGraveyardToBattlefield { target: id }` (ONLY for a return with no rider: the card comes back untapped, under its OWNER's control, with nothing on it)  ·  `Effect::ReturnFromGraveyardWithCounters { target: id, kind: CounterKind::PlusOnePlusOne, count: u32 }` (reanimate with counters applied atomically on entry)
- `Effect::ReturnFromGraveyardAs { target: id, controller: Some(p), tapped: bool, transformed: bool, counters: vec![], becomes: vec![] }`  — "return it to the battlefield tapped / transformed / under your control / with counters on it". `controller: None` means its owner's control. A printed "tapped", "under your control" or "with a ... counter on it" on a graveyard return is NEVER dropped and NEVER left as a GAP: `tapped: true`, `controller: Some({BINDING}.controller)`, `counters: vec![(CounterKind::MinusOneMinusOne, 1)]`, also for "Return this card from your graveyard to the battlefield tapped" (`target: {BINDING}.source`) and for a card put there from an OPPONENT's graveyard. "Return ALL land cards from your graveyard to the battlefield tapped" is one `ReturnFromGraveyardAs` per id of `script::graveyard_ids_matching(..)`, read in the effect function. "Tapped and attacking" is `Effect::PutOntoBattlefieldTappedAttacking`. How the card ENTERS is said by the return, NEVER by an `Effect::Tap`, `Effect::Transform` or `Effect::ChangeControl` after it: those act once the card is back, after it entered untapped, front face up and under its owner's control. What the text says HAPPENS to the card once it is back ("It gains haste until end of turn", "Put a +1/+1 counter on it", "It has base power and toughness 4/4") is written after the return with the SAME `id`: the engine finds the permanent the card became in this resolution (CR 400.7j), e.g. `Effect::ReturnFromGraveyardToBattlefield { target: id }, Effect::GrantKeyword { target: id, keyword: KeywordAbility::Haste, duration: Duration::EndOfTurn }`. "It gains haste" with no duration is `Duration::WhileSourceOnBattlefield`. "With a +1/+1 counter on it" is the return's `counters`; "put a +1/+1 counter on it", a sentence of its own, is an `Effect::AddCounters` after the return. What the text says the returned card then IS for as long as it stays ("It's a Demon in addition to its other types", "It has flying and is an Angel in addition to its other types") goes in `becomes`, written against `NULL_OBJECT_ID` as both source and target, which the engine replaces with the new permanent: `becomes: vec![Effect::InstallContinuousEffect { effect: ContinuousEffect::add_subtypes(NULL_OBJECT_ID, NULL_OBJECT_ID, subtypes, Duration::WhileSourceOnBattlefield) }, Effect::InstallContinuousEffect { effect: ContinuousEffect::grant_keyword(NULL_OBJECT_ID, NULL_OBJECT_ID, KeywordAbility::Flying, Duration::WhileSourceOnBattlefield) }]`. For a condition on the card that died ("if it wasn't a Demon", "nontoken, non-Angel creature"), read `state.last_known_characteristics(id)` or filter the trigger with `.without_subtype_sym(sym)`.
- `Effect::ReturnFromExileToBattlefield { target: id }`  (return under its owner's control)  ·  `Effect::ReturnFromExileUnderControl { target: id, controller: p }` (return under a named player's control, 'under your control' is `{BINDING}.controller`)  ·  `Effect::ReturnFromExileAs { target: id, controller: None, tapped: bool, transformed: bool, counters: vec![(CounterKind::PlusOnePlusOne, 1)], becomes: vec![] }` (a return that says how the card enters: "return it to the battlefield tapped", "transformed", "with a +1/+1 counter on it"; the fields of `ReturnFromGraveyardAs`)  — "exile target creature, THEN RETURN it to the battlefield" (Cloudshift, Flicker of Fate, Felidar Guardian) is `Effect::ExilePermanent { target: id }` followed by the return with the SAME `id`: the engine finds the card this resolution exiled (CR 400.7j), and the card is back as the spell or ability resolves. NEVER write "then return" as a `DelayedAction` at `NextEndStep`: that is for "return it at the beginning of the next end step". For several targets, exile them all first, then return each. How the card enters ("tapped", "transformed", "under your control", "with a +1/+1 counter on it") is `ReturnFromExileAs`, never a `Tap`, `Transform` or `ChangeControl` after the return. "Return it tapped / with a counter AT THE BEGINNING OF THE NEXT END STEP" is `Effect::ExilePermanent { target: id }`, then `Effect::ScheduleDelayedEffectOn { source: {BINDING}.source, affected: id, controller: {BINDING}.controller, when: DelayedWhen::NextEndStep, effect: my_delayed_fn }` whose fn returns `ReturnFromExileAs { target: card, .. }` for `let Some(card) = t.affected`: the engine makes `affected` the card this resolution exiled. What the text then says happens to the returned permanent is written after the return with the SAME `id`: the engine finds the permanent the card became in this resolution (CR 400.7j). "It gains first strike until end of turn" is `Effect::GrantKeyword { target: id, keyword: KeywordAbility::FirstStrike, duration: Duration::EndOfTurn }`. "If it's a Spirit, put a +1/+1 counter on it" is `Effect::Conditional { condition: Condition::ObjectMatches { object: id, filter: ObjectFilter::new().with_subtype_sym(spirit), you: {BINDING}.controller }, then: Box::new(Effect::AddCounters { target: id, kind: CounterKind::PlusOnePlusOne, count: 1 }), otherwise: None }` (`Condition` is in `arcana_core::effects`; look the subtype up with `reg.interner().lookup("Spirit")`). A token that left does not come back, and nothing is found for it.
- `Effect::ChangeControl { target: id, new_controller: {BINDING}.controller }`  (a resolving spell or ability that says 'gain control of target …' with no duration — Agent of Treachery). NOT for 'You control enchanted creature' (Mind Control): that is a static ability, `ContinuousEffect::attached_control`.
- `Effect::ChangeControlEot { target: id, new_controller: {BINDING}.controller }`  (Threaten / Act of Treason — gain control until end of turn; the engine schedules an automatic revert at the next end step). Pair with `Effect::Untap { target: id }` and `Effect::GrantKeyword { target: id, keyword: KeywordAbility::Haste, duration: Duration::EndOfTurn }` for the full Threaten suite.
- `Effect::ExileFromGraveyard { target: id }`
- `Effect::AddCounters { target: id, kind: CounterKind::PlusOnePlusOne, count: u32 }`  ·  `Effect::RemoveCounters { .. }`  ·  `Effect::MoveCounter { from: id1, to: id2, kind: CounterKind::PlusOnePlusOne, count: u32 }`. Valid `CounterKind` variants: `PlusOnePlusOne`, `MinusOneMinusOne`, `Loyalty`, `Charge`, `Time`, `Fade`, `Quest`, `Study`, `Poison`, `Energy`, `Shield`, `Stun` (CR 122.1d enforced by the engine — replaces untapping a tapped permanent with removing one stun counter), `Lore`, `Defense`, `Level`, and `Named(SmallString)` for any other named counter (intern the name). Use the matching variant — e.g. "stun counter" → `CounterKind::Stun`, "charge counter" → `CounterKind::Charge` — and only fall back to `Named` for a counter with no dedicated variant.
- `Effect::Pump { target: id, power: i32, toughness: i32, duration: Duration::EndOfTurn, keywords: vec![] }`  ('+X/+X until end of turn'; granted evergreen `KeywordAbility` values go in `keywords`)
- `Effect::SetBasePT { target: id, power: i32, toughness: i32, duration: Duration::EndOfTurn }`
- `Effect::GrantKeyword { target: id, keyword: KeywordAbility::Trample, duration: Duration::EndOfTurn }`
- `Effect::CantBeBlocked { target: id, duration: Duration::EndOfTurn }`  — "target creature can't be blocked this turn"; with `target: {BINDING}.source`, "this creature can't be blocked this turn" (also beside a pump: "gets +1/+0 until end of turn and can't be blocked this turn"). For a creature's own printed static "~ can't be blocked", prefer `.with_static(vec![ContinuousEffect::conditional_self(NULL_OBJECT_ID, SourceCondition::Always, SelfModification::CantBeBlocked, Duration::WhileSourceOnBattlefield)])` on `CardDefinition` (no ETB trigger). Use this instead of GAP-ing "can't be blocked".
- `Effect::ForbidBlocking { target: id, duration: Duration::EndOfTurn }`  — "target creature can't block this turn". This is the effect for "can't block"; `Effect::ForbidAttacking` forbids the attack and is wrong here. "Can't attack or block this turn" takes both, on the same object. "Creatures [filter] can't block this turn" from a spell or an ability is a rule for the turn, so it also holds a creature that arrives later (CR 611.2c): `Effect::InstallContinuousEffect { effect: ContinuousEffect::filtered_cant_block({BINDING}.source, filter, Duration::EndOfTurn) }`, with `ControllerConstraint::Opponent` for "your opponents control" and `ControllerConstraint::Player(p)` for "target player controls". Never one `ForbidBlocking` for each creature there: that fixes the set. "Creatures [filter] can't attack this turn" is `ContinuousEffect::filtered_cant_attack` the same way. Never GAP "can't be blocked this turn" or "can't block this turn": the verifier fails a card that prints either and leaves it out. What stays a GAP is a restriction that names the other side: "can't be blocked by creatures with power 2 or less", "can't be blocked except by …", "can't block this creature", "must be blocked if able".
- `Effect::LoseAllAbilities { target: id, duration: Duration::EndOfTurn }`  — "target creature loses all abilities" (strips keyword abilities; pair with `Effect::SetBasePT` for "becomes a 1/1 with no abilities"). Use instead of GAP-ing "loses all abilities".
- `Effect::AddType { target: id, types: TypeLine::ARTIFACT.into(), duration: Duration::EndOfTurn }`  — "target becomes an artifact / is also a creature [in addition to its other types]". Additive (keeps existing types). For permanent animation of a noncreature, combine with `Effect::SetBasePT`. Use instead of GAP-ing type changes.
- `Effect::SetColor { target: id, colors: ColorSet::black(), duration: Duration::EndOfTurn }`  — "target becomes black" (replaces the color set; for two colors use `ColorSet::black() | ColorSet::green()`). Import `ColorSet` from `arcana_core::types`.
- `Effect::InstallContinuousEffect { effect: ContinuousEffect::set_creature_types({BINDING}.source, id, subs, Duration::EndOfTurn) }`  — "target creature becomes a Frog" with NO "in addition": SETS its creature types (CR 205.1a: the ones it had are replaced, its other subtypes stay). `subs` is a `SubtypeSet` holding `reg.interner().lookup("Frog")` (a creature type is always interned). With "in addition to its other types" use `ContinuousEffect::add_subtypes` with the same arguments, which adds.
- `Effect::InstallContinuousEffect { effect: ContinuousEffect::set_card_types(id, id, TypeLine::CREATURE.into(), Duration::EndOfTurn) }`  — "target … becomes a green Elk creature" when the object LOSES its other card types: the reminder says so ("It loses all other card types …"), or the text names the card type with no "in addition", no "It's still a …" and not the phrase "artifact creature". SETS the card types (CR 205.1a): the supertypes stay, and the subtypes of a card type it loses go with it. The effect's source is the permanent it changes (`id`), as `Effect::AddType` has it. Pair with `set_creature_types(id, id, subs, …)` for the creature type. "In addition", "It's still a land" and "becomes an artifact creature" RETAIN the other types (CR 205.1b): use `Effect::AddType` for those.
- `Effect::InstallContinuousEffect { effect: ContinuousEffect::set_land_types({BINDING}.source, id, subs, Duration::EndOfTurn) }`  — "target land becomes an Island" with NO "in addition": SETS its land types (CR 305.7: the ones it had are replaced; it taps for the new type's mana). `subs` holds `reg.interner().lookup("Island")` (a land type is always interned). With "in addition to its other land types" use `ContinuousEffect::add_subtypes`. DURATION: a text that names no end ("target land becomes a Forest.") takes `Duration::Permanent`; "until this creature leaves the battlefield" takes `Duration::WhileSourceOnBattlefield` with that permanent as the source ({BINDING}.source).
- `Effect::Regenerate { target: id }`  ·  `Effect::Transform { target: id }`

Two-object / combat:
- `Effect::Fight { a: id1, b: id2 }`
- `Effect::PutOntoBattlefieldTappedAttacking { target: id, controller: p }`  — move a known card onto the battlefield tapped and attacking (outside combat it enters tapped, not attacking).

Tokens:
- `Effect::CreateToken { controller: p, token: TokenDefinition { name, colors, types, subtypes, power, toughness, keywords: vec![], abilities: vec![] } }`  (repeat the `Effect::CreateToken` for 'create N'). `TokenDefinition` has NO `Default` — write ALL EIGHT fields every time: `name` is an interned `SmallString` (intern the token name in `register` and pass it via a module-level helper or rebuild via `reg.interner()` lookup in the resolver), `types` is a `TypeLine` value (`TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE)`), `keywords`/`abilities` are usually `vec![]`. A token's own triggered ability goes in `abilities` as a `TriggeredAbilityDef`; there "this creature" / "this token" is the token, so "whenever this token deals damage …" → `source_filter: ObjectFilter::this_object()` (never a filter on the token's name: every such token would answer one token's damage). A token's printed static ('create a 1/1 black Rat creature token with "This token can't block."') goes on the definition, one call for each printed ability: `TokenDefinition { /* eight fields */ }.with_static(vec![ContinuousEffect::filtered_cant_block(NULL_OBJECT_ID, ObjectFilter::this_object(), Duration::WhileSourceOnBattlefield)])` (import `NULL_OBJECT_ID` from `arcana_core::objects`, `ContinuousEffect` from `arcana_core::layers`); for "This token can't be blocked." the part is `ContinuousEffect::conditional_self(NULL_OBJECT_ID, SourceCondition::Always, SelfModification::CantBeBlocked, Duration::WhileSourceOnBattlefield)`. Never make the token without it.
- `Effect::CreateTokenTapped { controller: p, token: TokenDefinition { /* same eight fields */ .. } }`  — create a token tapped (without attacking, and without firing "becomes tapped" triggers).
- `Effect::CreateTokenAndAttach { controller: p, token: TokenDefinition { /* same eight fields */ .. }, attachment: {BINDING}.source }`  — create a token (honoring token multipliers) and attach `attachment` (e.g. a Job Select / Living Weapon / For Mirrodin! Equipment) to the first created token if `attachment` is still on the battlefield.
- `Effect::CreateTokenSacEot { controller: p, token: TokenDefinition { /* same eight fields */ .. } }`  — `CreateToken` plus a one-shot delayed destroy at the beginning of the next end step (token-faithful 'create N tokens, sacrifice them at the beginning of the next end step' — Thatcher Revolt / Lithobraking / Goblin Sleigh-Ride class). Use this instead of plain `CreateToken` + `DelayedAction`: the resolver cannot reference the new token id so plain `CreateToken` + `DelayedAction` will NOT compose. Repeat for 'create N'.
- `Effect::CreateTokenTappedAttacking { controller: p, token: TokenDefinition { /* same eight fields */ .. } }`  — create a creature token tapped and attacking (CR 508.3a; outside combat enters tapped).
- `Effect::CreateTokenTappedAttackingExileEoc { source: {BINDING}.source, controller: p, token: TokenDefinition { /* same eight fields */ .. }, supertypes: SupertypeSet::default() }`  — create a token tapped and attacking and exile it at end of combat (Kari Zev's Ragavan; pass `SupertypeSet(SupertypeSet::LEGENDARY)` for a legendary token).
- `Effect::CreateTokenAttackingSacEoc { source: {BINDING}.source, controller: p, token: TokenDefinition { /* same eight fields */ .. }, tapped: true }`  — create a token that's attacking and SACRIFICE it at end of combat ('create a 2/1 Construct token that's tapped and attacking. Sacrifice that token at end of combat'); `tapped: false` for a token that's 'attacking' with no 'tapped'. The delayed sacrifice is this card's and its controller's. Use this, not `CreateTokenTappedAttacking` (never sacrificed) or `CreateTokenSacEot` (not attacking, and the end step).
- `Effect::CreateCommodityToken { controller: p, kind: CommodityToken::Treasure, count: N }`  — mints N artifact tokens of a canonical commodity (Treasure / Clue / Food / Powerstone / Incubator). The engine wires their printed activated ability automatically: Clue and Food resolve faithfully; Treasure and Powerstone work with a FIDELITY GAP (current placeholder adds colorless mana — the color choice and Powerstone's "can't be spent on nonartifact spells" rider are future work); Incubator mints the bare token only (its {2}: Transform is still engine debt). Blood (`{1}, {T}, Sacrifice, Discard a card: Draw a card`) and Map (`{1}, {T}, Sacrifice: target creature you control explores`, sorcery-speed) are also wired. PREFER this over hand-rolling a `TokenDefinition` for these commodities — that's how the activations get wired. Import `CommodityToken` from `arcana_core::effects`. Variants: `Treasure`, `Clue`, `Food`, `Powerstone`, `Incubator`, `Blood`, `Map`.

Common token recipes — build via plain `Effect::CreateToken`. Pre-intern the subtype string at REGISTRATION time via `reg.interner_mut().intern("Treasure")`; at resolve time read it via `reg.interner().lookup("Treasure")`. The token's `name` field is the interner id of its NAME: ALL its subtypes joined by single spaces in the order printed (CR 111.4). A 'Human Soldier creature token' has the two subtypes `Human` and `Soldier` (intern each, insert BOTH into the `SubtypeSet`) and the name `Human Soldier`: also intern the full string at registration (`let _ = reg.interner_mut().intern("Human Soldier");`) and set `name: reg.interner().lookup("Human Soldier").expect(..)`. NEVER name a token after only one of its subtypes, and never leave a printed subtype out. A token with one subtype is named by that subtype's id. A token the card names ('… creature token named Festering Goblin') takes that name instead: intern and look up `"Festering Goblin"`.
- Treasure / Clue / Food / Powerstone / Incubator → use `Effect::CreateCommodityToken` (see above). Do NOT hand-roll TokenDefinitions for these; the bespoke variant is the only path that gets the activations wired.
- 1/1 creature tokens (Servo, Thopter, Soldier, Spirit, Saproling, Zombie, Cat, Bird, Snake, Squirrel, Goblin, Elemental, …): `colors` per oracle, `TypeLine::CREATURE.into()` for non-artifact, `TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE)` for Servo / Thopter / Construct artifact creatures, subtype string interned + inserted into a `SubtypeSet`, `power/toughness: Some(PtValue::Fixed(N))`. Include `keywords` only for keywords printed on the token (Flying for Thopter/Spirit/Drake/Bird, Deathtouch for Snake, Lifelink for some Vampire/Cat tokens — read the oracle, do not invent).

Mana and turns / phases:
- `Effect::AddMana { player: p, mana: vec![ManaUnit::plain(ManaColor::Red, {BINDING}.source); 3] }`  (one `ManaUnit::plain(color, source)` per pip; `source` is `{BINDING}.source`). For "Until end of turn, you don't lose this mana as steps and phases end", chain `.keep_until_end_of_turn()` on each `ManaUnit`. For "This mana lasts until end of combat" (FIREBENDING N is the trigger "Whenever this creature attacks, add N {R}. This mana lasts until end of combat", a `SelfAttacks` trigger), chain `.keep_until_end_of_combat()`.
- `Effect::ExtraTurn { player: p }`  ·  `Effect::AdditionalCombatPhase`  ·  `Effect::SkipNextPhase { player: p, phase: Phase::Combat }`  ·  `Effect::PlayExtraLand { player: p, amount: u32 }`  ·  `Effect::EmptyManaPool { player: p }`

Damage / prevention:
- `Effect::DealDamage { target: DamageTarget::Object(id), amount: u32, source: {BINDING}.source }`  (`DamageTarget::Player(p)` for a player; import `DamageTarget` from `arcana_core::events`)
- `Effect::DealDamageDivided { source: {BINDING}.source, targets: vec![DamageTarget::Object(id1), DamageTarget::Object(id2)], total: 3 }`  — "deals N damage divided as you choose among …". Declare the matching `TargetRequirement` with `count: TargetCount::UpTo(k)` (or `TargetCount::Any` for "any number of targets"), then in the resolver map EVERY chosen target into the `targets` vec: `let targets = {BINDING}.targets.targets.iter().filter_map(|t| match t { TargetChoice::Object(id) => Some(DamageTarget::Object(*id)), TargetChoice::Player(p) => Some(DamageTarget::Player(*p)), _ => None }).collect();` then `vec![Effect::DealDamageDivided { source: {BINDING}.source, targets, total: N }]`. The engine spreads `total` across the chosen targets (even split, earliest absorb the remainder — the player's exact division is a documented fidelity gap). Use this instead of GAP-ing "divided damage" or emitting 1 damage to the first target.
- `Effect::PreventDamage { target: DamageTarget::Object(id), amount: Some(3), duration: ReplacementDuration::EndOfTurn }`  (`amount: None` prevents ALL damage to that one target, any source)
- `Effect::RedirectDamage { from: DamageTarget::Object(id), to: DamageTarget::Player({BINDING}.controller), duration: ReplacementDuration::EndOfTurn }`  — CR 614.9 "the next time a source would deal damage to `from`, it's dealt to `to` instead" (Palisade Giant / "redirect damage to you"). Use instead of GAP-ing damage redirection.
- `Effect::PreventDamageFrom { source_filter: ObjectFilter::creature(), target_filter: TargetFilter::Player, amount: None, duration: ReplacementDuration::EndOfTurn }`  — source/target-FILTERED prevention: "prevent all damage that would be dealt by [source_filter] to [target_filter]" (Fog Bank-style board-wide, "prevent all damage from flying creatures to you"). `amount: Some(n)` for "up to n". Filter both ends; for "prevent all damage to you (any source)" use a broad `source_filter` (`ObjectFilter::permanent()`) + `TargetFilter::PlayerIs(ControllerConstraint::You)`; `TargetFilter::Player` would prevent it to every player. Use instead of GAP-ing board-wide / source-filtered prevention.

Stack:
- `Effect::Counter { target: id }`  (counter target spell or ability on the stack — `id` is the stack-entry id; see Counterspell)
- `Effect::CounterTo { target: id, destination: CounterDestination::Hand }`  (counter target spell and replace its destination: `CounterDestination::Hand` for Remand, `::Exile` for Dissipate, `::TopOfLibrary` for Memory Lapse, `::BottomOfLibrary` for Hinder, `::Graveyard` for standard. Respects `cant_be_countered` and Flashback's exile override. Import `CounterDestination` from `arcana_core::effects`.)
- `Effect::CounterUnlessPays { target: id, cost: ManaCost::parse("{2}").expect("valid cost") }`  (soft counter — "counter target spell unless its controller pays {N}"; Spell Pierce / Mana Leak / Miscast. The engine finds the spell's controller and prompts them; you supply only the spell id and the tax cost.)
- `Effect::ExileSpell { target: id, link_to: None }`  (exile target spell on the stack; unlike `Counter`, works on spells that can't be countered; pass `link_to: Some({BINDING}.source)` for Spell Queller-style linked exile).

Sacrifice:
- `Effect::Sacrifice { player: p, filter: ObjectFilter::creature(), count: u32 }`  ("that player sacrifices N matching permanents" — for sacrificing a specific known permanent id, use `Effect::SacrificePermanent { target: id }` above)

Search the library (shuffle is automatic):
- `Effect::TutorToHand { player: p, filter: ObjectFilter::creature(), reveal: true }`
- `Effect::TutorToBattlefield { player: p, filter: ObjectFilter::creature(), tapped: false }`
- `Effect::TutorToGraveyard { player: p, filter: ObjectFilter::creature(), reveal: false }` — Entomb / Buried Alive: 'search your library for a card, put it into your graveyard, then shuffle' (single card; combine with a type/name filter). Use this for 'search → graveyard' instead of GAP-ing.
- `Effect::SearchLibrary { player: p, find: vec![SearchFor::up_to(2, filter, SearchTo::Battlefield { tapped: true })], different_names: false }` — ONE search for several cards: 'search your library for up to two basic land cards, put them onto the battlefield tapped, then shuffle'. NEVER write it as two `TutorTo*` effects: that is two searches and two shuffles. `SearchTo` is `Hand { reveal }`, `Battlefield { tapped }`, `Graveyard` or `Exile`. 'Put one onto the battlefield tapped and the other into your hand' is `SearchFor { filter, to: vec![SearchTo::Battlefield { tapped: true }, SearchTo::Hand { reveal: true }] }`. 'A basic land card and a Shrine card' is two `SearchFor` entries. 'With different names' is `different_names: true`. 'Any number' is a count of the cards in that library. A BASIC land card needs `.with_supertypes(SupertypeSet(SupertypeSet::BASIC))` on the land filter. 'A basic land card or a Gate card' ('and/or Desert cards') is ONE filter with a `custom` fn: `const GATE: SmallString = listed_subtype("Gate");` (from `arcana_core::types`; a build error for a name the rules do not list) and `fn basic_or_gate(o: &GameObject, _s: &GameState) -> bool { let c = &o.characteristics; (c.types.is_land() && c.supertypes.is_basic()) || c.subtypes.contains(GATE) }`, used as `ObjectFilter { custom: Some(basic_or_gate), ..Default::default() }`.
- SEARCH BY EXACT CARD NAME ("search your library for a card named Llanowar Sentinel") IS expressible: `ObjectFilter` has a `name: Option<SmallString>` field, and the effect fn's `reg` gives a read-only handle lookup. Guard the `Option` — `name: None` means *no name filter* (matches every card), NOT "matches nothing": `let Some(nm) = reg.interner().lookup("Llanowar Sentinel") else { return Vec::new(); }; vec![Effect::TutorToHand { player: p, filter: ObjectFilter { name: Some(nm), ..ObjectFilter::default() }, reveal: true }]`. Combine with a type filter if the text restricts it ("a creature card named ~"). Use this instead of GAP-ing "tutor by name not expressible".
- `Effect::Reanimate { player: p, filter: ObjectFilter::creature(), from_zone: Zone::Graveyard(p) }`  — non-targeted "return a creature from a graveyard"; for the targeted form prefer `ReturnFromGraveyardToBattlefield { target: id }` (above).
- `Effect::PutFromHandOntoBattlefield { player: p, filter: ObjectFilter::creature(), tapped: false }`  — "put a [filter] card from your hand onto the battlefield" (Elvish Piper / Quicksilver Amulet class). Posts a pick over the player's OWN hand; no-op if nothing matches. Use this instead of GAP-ing hand→battlefield puts.
- `Effect::PutFromHandOntoBattlefieldTappedAttacking { player: p, filter: ObjectFilter::creature() }`  — "… tapped and attacking" (Kaalia class).
- `Effect::ChoosePlayerThen { chooser: p, opponents_only: false, then: Box::new(<Effect>) }`  — "choose a player; that player [draws/loses life/discards/sacrifices…]": the engine posts the player pick and substitutes the chosen player into `then`'s player field (placeholder ignored).
- `Effect::ExileUntilSourceLeaves { source: {BINDING}.source, target: id }`  — O-ring templating: "exile target [permanent] until ~ leaves the battlefield" (Oblivion Ring, Banishing Light, Journey to Nowhere, Fiend Hunter). The engine links the exiled card to the jailer and returns it to the battlefield under its owner's control the moment the jailer leaves — do NOT hand-roll the return trigger, and never GAP "until leaves linkage".
- `Effect::ChooseAnyNumberFromZone { chooser: {BINDING}.controller, zone: Zone::Battlefield, filter: <ObjectFilter>, action: PickAction::ReturnToHand }`  — the PLAYER-CHOSEN VARIABLE-COUNT selection: "you may return/discard/sacrifice/exile ANY NUMBER of [filter]". The engine posts a min-0 / max-all pick over the matching cards, then applies `action`. Import `use arcana_core::effects::PickAction;`. `zone` ∈ `Zone::Battlefield` / `Zone::Hand({BINDING}.controller)` / `Zone::Graveyard({BINDING}.controller)`. `action` ∈ `PickAction::ReturnToHand` ("return any number of Swamps you control to your hand" — Sweep) / `PickAction::Discard` ("discard any number of cards") / `PickAction::Sacrifice` ("sacrifice any number of …") / `PickAction::Exile` / `PickAction::Destroy`. Build `filter` as usual (`ObjectFilter::creature().controlled_by(ControllerConstraint::You)`, `script::subtype_filter(reg, "Swamp")`, etc.). Use this instead of GAP-ing "any number of" / variable-count player choices.
- `Effect::ChooseNFromZone { chooser: p, zone: Zone::Battlefield, filter: <ObjectFilter>, min: 1, max: 1, action: PickAction::Destroy }`  — exact-count sibling: "destroy/sacrifice/exile a [filter] of THAT PLAYER's choice" (the chooser may be any player; `min` is clamped to available candidates).

Mechanics — named MTG primitives the engine implements. Use the named variant instead of trying to assemble the effect from primitives:
- `Effect::Proliferate`  — "Proliferate." Adds another counter of an already-present kind to every permanent / player that has at least one counter.
- `Effect::Manifest { player: p }`  — "Manifest the top card of your library." Face-down 2/2 creature, may be flipped face up by paying its mana cost.
- `Effect::Goad { target: id, goader: {BINDING}.controller, duration: Duration::UntilYourNextTurn({BINDING}.controller) }`  — "Goad target creature." Until the goader's NEXT TURN (CR 701.15a), never `Duration::EndOfTurn`: the goaded creature attacks each combat if able, and attacks a player other than `goader` if able (the goader when no one else can be attacked). 'Enchanted/equipped creature is goaded' is not this: see `attached_goad`.
- `Effect::InstallContinuousEffect { effect: ContinuousEffect::assigns_toughness({BINDING}.source, id, Duration::EndOfTurn) }`  — "Until end of turn, target creature assigns combat damage equal to its toughness rather than its power" (Bill the Pony). Its power stays what it is. Import `use arcana_core::layers::ContinuousEffect;`. Printed as a static ability, "Each creature you control assigns combat damage equal to its toughness rather than its power" is `.with_static(vec![ContinuousEffect::filtered_assigns_toughness(NULL_OBJECT_ID, <filter>, Duration::WhileSourceOnBattlefield)])`: `ObjectFilter::this_object()` for "this creature", `.with_pt_compare(PtCompare::ToughnessGreater)` for "with toughness greater than its power", `Duration::WhileControllerTurn` for "during your turn".
- `Effect::ForbidAttacking { target: id, duration: Duration::EndOfTurn }`  — "Target creature can't attack this turn" (counterpart to `Goad`). Only for "can't attack": "can't block" is `Effect::ForbidBlocking`.
- `Effect::Cascade { source: {BINDING}.source, controller: {BINDING}.controller }`  — the body of a cascade trigger. For a printed Cascade do not write the trigger by hand: chain `arcana_core::keywords::cascade_trigger_def(<id>)` (see Keywords).
- `Effect::CopySpell { target: id }`  — "Copy target spell" (`id` is the spell's stack-object id). Creates a copy on the stack controlled and owned by the resolving spell or ability's controller (CR 707.10 / 112.2) — works for copying both your own and an opponent's spells (Twincast, Narset's Reversal, Dualcaster Mage). If the copied spell has targets and legal targets exist for the copy's controller, the engine automatically prompts them to choose new targets (excluding the copy itself per CR 115.5).
- `Effect::CopySpellFor { target: id, copier: p }`  — "The controller of target spell copies it" / "that player copies it" (e.g. Meletis Charlatan): creates the copy under `copier` (`copier: script::target_controller(state, id, {BINDING}.controller)`) and sends any new-target choice to `copier`. Do NOT use bare `Effect::CopySpell` when a different player is the one who copies the spell.
- `Effect::CopyPermanent { target: id }`  — "Create a token that's a copy of target permanent/creature." The resolving spell or ability's controller creates, owns and controls the token (CR 111.2), also when the permanent copied is an opponent's; when the text says "that creature's controller creates a token that's a copy of it" (e.g. Bramble Sovereign), use `Effect::CopyPermanentFor { target: id, controller: p }`. This MINTS A NEW TOKEN copy (it does not transform an existing object), so it IS the answer for any "create a token that's a copy of …" line — use it instead of GAP-ing "no token-copy effect". For "copy of target X", read `id` from `{BINDING}.targets.targets.first()` (the `TargetChoice::Object(id)` arm). For "create a token that's a copy of EACH creature you control" (or "of it"/"of this creature"), either wrap per-id `CopyPermanent` effects in `Effect::Sequence(ids.into_iter().map(|id| Effect::CopyPermanent { target: id }).collect())` or use `Effect::ForEach { targets: ids, effect: Box::new(Effect::CopyPermanent { target: arcana_core::objects::NULL_OBJECT_ID }) }` (`Effect::ForEach` retargets `NULL_OBJECT_ID` per id).
- `Effect::CopyPermanentAs { target: id, types: TypeLine::ARTIFACT.into() }`  — "Create a token that's a copy of [it], except it's an artifact in addition to its other types." `id` can be a card that isn't on the battlefield: "a copy of the exiled card", when a card exiled from the graveyard pays for the ability, is `ctx.exiled.first()`.
- `Effect::Attach { equipment_or_aura: {BINDING}.source, target: id }`  — Equip / attach an Aura. For an ETB-Aura ("enchant target creature" — Auramancer's-class), pass `{BINDING}.source` as the Aura and `id` as the chosen target.
- `Effect::BecomeRenowned { target: id }`  — "Target permanent becomes renowned" (CR 702.111).
- `Effect::Explore { player: {BINDING}.controller, target: id }`  — "[creature] explores" (CR 701.40). Reveals top of `player`'s library; lands go to hand, nonlands put a +1/+1 counter on `target` and prompt the controller for the may-mill. For "this creature explores", pass `target: {BINDING}.source` (on an ETB trigger, `PendingTrigger::entering_object` also resolves the entering permanent). For "target creature explores", read `target` from `{BINDING}.targets.targets.first()` via the `TargetChoice::Object(id)` match.
- `Effect::Discover { player: {BINDING}.controller, mana_value: N }`  — "Discover N" (CR 701.49). Exile cards off the top of `player`'s library until a nonland card with mv ≤ N is exiled; the controller is prompted to cast it for free or put it into hand; the rest go to the bottom in random order. Match the N in the rules text exactly ("Discover 3" → `mana_value: 3`).
- `Effect::Amass { controller: {BINDING}.controller, count: N, army_subtype, race_subtype }`  — "Amass N" / "Amass <Race> N" (CR 701.46). Grows an Army you control (or mints a 0/0 black Army token) by N +1/+1 counters. `army_subtype` / `race_subtype` are interned subtype handles — get them in the effect fn via the read-only lookup: `let army_subtype = reg.interner().lookup("Army").unwrap_or_default(); let race_subtype = reg.interner().lookup("Zombie").unwrap_or_default();` (plain "Amass N" uses race "Zombie"; "Amass Goblins N" uses "Goblin", "Amass Orcs N" → "Orc", etc. — intern the named race). Then `vec![Effect::Amass { controller: {BINDING}.controller, count: N, army_subtype, race_subtype }]`. The create-or-grow + counters happen atomically. Use this instead of GAP-ing Amass.
- `Effect::NameCardAndExile { chooser: {BINDING}.controller, target: <player> }`  — "name a card, then [target] reveals their hand and you exile all cards with that name from their hand, graveyard, and library; they shuffle" (Lost Legacy, Necromentia, Memoricide, Cranial Extraction, Slaughter Games). `target` is whose deck is stripped — for "target opponent" read it from the `TargetChoice::Player` arm, or `script::opponents(state, {BINDING}.controller)[0]` for "target opponent" with no explicit target. The engine picks the named card deterministically (most-copied → highest mana value) — a documented fidelity gap. Use this for "name a card" deck-disruption instead of GAP-ing it.
- `Effect::ExileTopMayPlay { player: {BINDING}.controller, count: N, until: PlayUntil::EndOfTurn }`  — "Exile the top N cards of your library. You may PLAY them this turn." Spells are cast for their costs and a land is played for a land play. `until` ∈ `PlayUntil::EndOfTurn` ("this turn", "until end of turn") / `PlayUntil::EndOfYourNextTurn` ("until the end of your next turn": Reckless Impulse, Wrenn's Resolve) / `PlayUntil::YourNextEndStep` ("until your next end step") / `PlayUntil::YourNextUpkeep` ("until the beginning of your next upkeep"). Import `use arcana_core::objects::PlayUntil;`. Do NOT use `DigTopN` (that goes to hand). Match N exactly.
- `Effect::ExileTopChooseOneToPlay { player: {BINDING}.controller, count: N, until: PlayUntil::EndOfTurn }`  — "Exile the top N cards of your library. Choose one of them. You may play that card this turn." The player chooses as it resolves and the others can't be played; `until` as above.
- `Effect::ExileTopMayPlayOneOf { player: {BINDING}.controller, count: N, until: PlayUntil::EndOfTurn }`  — "Exile the top N cards of your library. You may play ONE OF those cards this turn." Nothing is chosen as it resolves: any of them can be played until one is; `until` as above.
- `Effect::ImpulseExile { player: {BINDING}.controller, count: N }`  — the same for "you may CAST them this turn": spells only, never a land.
- `script::gain_your_choice({BINDING}.controller, &[id], &[("Vigilance", KeywordAbility::Vigilance), ("Lifelink", KeywordAbility::Lifelink), …])`  — an Effect: "[creature] gains YOUR CHOICE of vigilance, lifelink, or hexproof until end of turn." Give every id that gains it: both of two creatures, or `&ids_matching(…)` for "choose first strike or vigilance. Creatures you control gain that ability".
- `Effect::ChooseOne { chooser: {BINDING}.controller, options: vec![("First strike".to_string(), <Effect>), …] }`  — the same choice between effects of any other kind ("loses your choice of flying, first strike, or trample"). One option is picked as it resolves and only that one happens; each has the words the player sees. Not for "Choose one —", whose mode is chosen as the spell or ability goes on the stack.
- `Effect::ChooseColor { chooser: {BINDING}.controller, follow_up: Box::new(ChoiceFollowUp::GrantProtectionFromChosenColor { target: id, duration: Duration::EndOfTurn }) }`  — "[creature] gains protection from the color of your choice until end of turn." The color is chosen as it resolves. Import `use arcana_core::actions::ChoiceFollowUp;`. For "creatures you control gain protection from the chosen color", the follow-up is `ChoiceFollowUp::GrantProtectionFromChosenColorToEach { targets: script::ids_matching(state, &filter, {BINDING}.controller), duration: Duration::EndOfTurn }`. "From colorless or from the color of your choice" and "from artifacts or from the color of your choice" are one `Effect::ChooseOne` of six options, each an `Effect::GrantKeyword`.
- `Effect::Venture { player: {BINDING}.controller }`  — "Venture into the dungeon" (CR 309). Enters the dungeon's first room (or advances one room if already in a dungeon) and fires that room's effect; completing a dungeon clears the position. Use this for any "venture into the dungeon" payoff instead of GAP-ing it. (Phase-1: a single dungeon — Lost Mine of Phandelver — is modeled; dungeon choice and branch choice are deterministic.)
- `Effect::Incubate { controller: {BINDING}.controller, n: N }`  — "Incubate N" (CR 701.51). Mints a colorless artifact Incubator token with N +1/+1 counters. The printed "{2}: Transform this token" activation is deferred engine work (same posture as Treasure / Clue tokens — emit the token cleanly, do not try to author the activated ability). Match N exactly ("Incubate 3" → `n: 3`).
- `Effect::Suspect { target: id }`  — "Suspect target creature" (CR 702.176). Flips the creature's `suspected` flag — the engine then grants menace and disallows blocking while the flag is set. For "suspect this creature": `target: {BINDING}.source`. For "suspect target creature": read from `{BINDING}.targets.targets.first()` via `TargetChoice::Object(id)`.
- `Effect::GrantTriggeredAbility { target: id, ability: Box::new(<TriggeredAbilityDef>), duration: Duration::EndOfTurn }`  — grant a creature an ARBITRARY triggered ability ("until end of turn, whenever ~ deals combat damage to a player, draw a card" — Warrior's Lesson). Build the `TriggeredAbilityDef` exactly like a printed one (a fresh free `fn` for its `effect`), BUT its `id` MUST be in the granted range: `id: arcana_core::triggers::GRANTED_TRIGGER_ID_BASE + 1` (so the engine routes it). Import `use arcana_core::triggers::{TriggeredAbilityDef, TriggerCondition, TriggerFrequency, GRANTED_TRIGGER_ID_BASE};`. `duration` ∈ `Duration::EndOfTurn` (most "until end of turn" grants — auto-removed at cleanup) / `Duration::WhileSourceOnBattlefield` (static "has '<triggered ability>'"). Other `Duration` values for ContinuousEffects: `Duration::Permanent` (no stated duration), `Duration::UntilYourNextTurn(p)` ('until your next turn'), `Duration::UntilNextUpkeepOf(p)` ('until your next upkeep' — Halfdane/Erhnam class). For "target creature gains …" read `id` from `{BINDING}.targets.targets.first()`; for "~ gains …" use `{BINDING}.source`. In a granted ability "this creature" is the creature that HAS it: "gains 'whenever this creature deals combat damage to a player, …'" → `source_filter: ObjectFilter::this_object()` (never `ObjectFilter::new()` / `ObjectFilter::creature()`, which fire for every creature's damage). Use this instead of GAP-ing "grant a triggered ability".
- NOT IMPLEMENTED: `Conjure` (Alchemy / Arena-only — creating a card by name). There is NO `Effect::Conjure` variant. If the oracle says "conjure a card named X", emit `Vec::new()` with `// GAP: Conjure not modeled (Arena-only mechanic; would need registry-by-name lookup in Effect::execute)`. Do NOT invent the variant.

Composites (wrap the above):
- `Effect::ForEach { targets: vec![/* ObjectIds */], effect: Box::new(Effect::DestroyPermanent { target: arcana_core::objects::NULL_OBJECT_ID }) }`  — 'affect EACH/ALL matching': enumerate ids from `state` (see CARD SCRIPTING) and apply the inner effect once per id.
- `Effect::Conditional { condition, then: Box::new(..), otherwise: Some(Box::new(..)) }`  ·  `Effect::Sequence(vec![..])`  — "if it's a [type]", "if that creature is a Bird, Frog, Otter, or Rat", asked of ONE object as the effect resolves, is `condition: Condition::ObjectMatches { object: id, filter: ObjectFilter, you: {BINDING}.controller }`; after a return in the same resolution the same `id` is read as the permanent the card became.
- `Effect::FlipCoin { player: p, win: Box::new(<effect>), lose: Some(Box::new(<effect>)) }`  — "Flip a coin. If you win the flip, [win]. If you lose, [lose]." Fair, deterministic, replayable. For "if you win the flip, X" with no downside use `lose: None`; for "flip a coin, if you LOSE [bad]" put the punishment in `lose` and pass `win: Box::new(Effect::Sequence(vec![]))`. Wrap multi-step branches in `Effect::Sequence`. Use this instead of GAP-ing coin flips.
- `Effect::RollDie { player: p, sides: 20, outcomes: vec![RollOutcome { min: 1, max: 9, effect: Box::new(<a>) }, RollOutcome { min: 10, max: 19, effect: Box::new(<b>) }, RollOutcome { min: 20, max: 20, effect: Box::new(<c>) }] }`  — "Roll a d20" (AFR-style outcome table). `sides` = die faces (6, 20, …); each `RollOutcome` is an inclusive `[min, max]` result range → its effect; the FIRST matching range fires (order them, ranges are disjoint). Fair/deterministic/replayable. Wrap multi-step outcomes in `Effect::Sequence`. Use instead of GAP-ing dice rolls.
- CAST WITHOUT PAYING — `Effect::CastFromHandFree { player: p, target: id }` / `Effect::CastFromGraveyard { player: p, target: id }` / `Effect::CastFromExileFree { player: p, target: id }` (mandatory free cast; lands skipped; no-op if not in the named zone) and `Effect::OfferCastWithoutPaying { object: id }` (mid-resolution optional free cast from exile for the card's owner, CR 118.9 / 608.2g, checking legal targets first). Use instead of GAP-ing free casts.
- GRANT FLASHBACK — `Effect::GrantFlashback { target: id }` ("target instant or sorcery card in your graveyard gains flashback until end of turn; its flashback cost equals its mana cost", Recoup-class; pair with a graveyard `TargetRequirement`) or `Effect::GrantFlashbackToInstantOrSorceryInGraveyard { source: {BINDING}.source, controller: {BINDING}.controller, duration: Duration::EndOfTurn }` (Snapcaster-style non-targeted pick).
- "This spell can't be countered." — NOT an Effect: set `cant_be_countered: true` in the spell's own `Characteristics` block (defaults false). The flag rides onto the stack entry and counter effects no-op against it. Use instead of GAP-ing "can't be countered" on a spell.
- `Effect::DelayedAction { source: id, controller: {BINDING}.controller, when: DelayedWhen::NextEndStep, action: DelayedAction::Sacrifice }`  — schedule a one-shot on a KNOWN id: `source` is the object the action is done to, THIS permanent or ANOTHER object (a target you already have, 'that creature'). Either way the delayed ability is this spell's, or this ability's source's: the engine takes that from what is resolving (CR 603.7d, 603.7e). when ∈ `NextEndStep` / `NextUpkeep` / `NextEndOfCombat` / `ThisDies`; action ∈ `Sacrifice` ('sacrifice it': the ability's controller does, and nothing happens if another player controls it by then) / `ItsControllerSacrifices` ('its controller sacrifices it') / `Destroy` ('destroy it' — never write a destroy as `Sacrifice`) / `Exile` / `ReturnToHand` / `ReturnFromExileToBattlefield` / `ControllerDrawsCard`. Use for delayed blink ('exile target creature, return it to the battlefield/hand at the beginning of the next end step' — prefer `Effect::ExileAndSchedule { target: id, source: {BINDING}.source, controller: {BINDING}.controller, when: DelayedWhen::NextEndStep, action: DelayedAction::ReturnFromExileToBattlefield }` for a Flickerwisp/Ghostway-class delayed blink, or `action: DelayedAction::ReturnToHand` for 'to its owner's hand') and dies-on-target riders. NOT for 'create a token then sacrifice it' (the token id isn't available to the resolver — use `Effect::CreateTokenSacEot` instead).
- `Effect::ScheduleDelayedEffect { source: {BINDING}.source, controller: {BINDING}.controller, when: DelayedWhen::NextUpkeep, effect: my_delayed_fn }`  — schedule an ARBITRARY one-shot delayed effect (`my_delayed_fn` is a module-level `fn(&GameState, &PendingTrigger, &CardRegistry) -> Vec<Effect>`; runs even if `source` has left play).
- `Effect::ScheduleDelayedEffectOn { source: {BINDING}.source, affected: id, controller: {BINDING}.controller, when: DelayedWhen::NextEndOfCombat, effect: my_delayed_fn }`  — an ARBITRARY delayed effect of THIS card about ANOTHER object: `source` is the card whose ability makes it and `controller` that ability's controller (CR 603.7e), `affected` is the object. `my_delayed_fn` reads the object as `t.affected` (an `Option<ObjectId>`; `t` is that fn's `&PendingTrigger`) and this card as `t.source`. For 'it deals 1 damage to that creature at end of combat', 'gain control of that creature at end of combat', 'return that creature and this Aura to their owners' hands at end of combat'. Act only on an object that is still there: `script::still_on_battlefield(state, id)`.
- AT END OF COMBAT — '…, [do X] at end of combat' ('When ~ attacks or blocks, sacrifice it at end of combat'; 'return that creature to its owner's hand at end of combat'; 'remove a +1/+1 counter from it at end of combat') is a DELAYED ability for the beginning of the next end of combat step: `when: DelayedWhen::NextEndOfCombat`. NEVER `DelayedWhen::NextEndStep` (the end step comes after the second main phase), and NEVER do X in the attack or block trigger's own effect (the creature has yet to deal its combat damage). Sacrifice / destroy / return / exile of THIS permanent: `Effect::DelayedAction { source: {BINDING}.source, controller: {BINDING}.controller, when: DelayedWhen::NextEndOfCombat, action: DelayedAction::Sacrifice }` (or `Destroy` / `ReturnToHand` / `Exile`). Of ANOTHER object ('that creature', a target): the same with `source: id` — the delayed ability is still THIS card's. Anything else (a counter put on or removed, damage, transform or convert, a coin flip, 'put it on top of its owner's library'): `Effect::ScheduleDelayedEffect { source: {BINDING}.source, controller: {BINDING}.controller, when: DelayedWhen::NextEndOfCombat, effect: my_delayed_fn }`, where `my_delayed_fn` acts on ITS trigger's `source` (a creature that left the battlefield and came back is a new object and is not touched); for 'sacrifice it' inside such a fn use `script::sacrifice_it(state, t.source, t.controller)` (`t` is that fn's `&PendingTrigger`), a `Vec<Effect>` that is empty when that player no longer controls it. 'When ~ attacks or blocks' is TWO triggered abilities (`TriggerCondition::SelfAttacks` and `TriggerCondition::SelfBlocks`) sharing one effect fn. A token 'that's tapped and attacking … exile that token at end of combat' is `Effect::CreateTokenTappedAttackingExileEoc`; '… sacrifice that token at end of combat' is `Effect::CreateTokenAttackingSacEoc`. 'AT end of combat, if this creature attacked or blocked this combat, …' is not delayed: it is a `TriggerCondition::StepBegins { step: Step::EndCombat, whose: ControllerConstraint::Any }` trigger with `intervening_if: Some(my_condition)` calling `conditions::source_attacked_or_blocked_this_combat(s, src)` — 'this combat', so NOT `conditions::source_attacked_this_turn`; 'if ~ and at least two other creatures attacked this combat' is `conditions::source_attacked_this_combat(s, src) && conditions::others_attacked_this_combat(s, src) >= 2`.
- `Effect::ScheduleFloatingTrigger { source: {BINDING}.source, controller: {BINDING}.controller, condition: <TriggerCondition>, effect: my_fn, until: FloatingUntil::YourNextTurn }`  — repeating floating window ("until end of turn / until your next turn, whenever [condition], [effect]"; `until` ∈ `FloatingUntil::EndOfTurn` / `FloatingUntil::YourNextTurn`; import `FloatingUntil` from `arcana_core::effects`).
- `Effect::NextCastThisTurn { controller: p, kind: NextCastKind::Creature, rider: NextCastRider::GainsHaste }` ("when you next cast a [kind] spell this turn, [rider]"; `NextCastKind` ∈ `Creature`/`InstantOrSorcery`/`InstantOrSorceryMaxCmc(n)`/`Noncreature`/`Any`/`AnyMinCmc(n)`; `NextCastRider` ∈ `GainsHaste`/`EntersWithPlusOneCounter`/`Copy`/`CopyTwice`/`Cascade` ("the next [kind] spell you cast this turn has cascade")) and `Effect::EachCastThisTurn { controller: p, kind: NextCastKind::Any, rider: EachCastRider::PlusOneCounterOnYourCreature }` (repeating sibling; `EachCastRider` ∈ `PlusOneCounterOnYourCreature`/`DrawTwoDiscardOne`/`CopyANonSagaTokenYouControl`). Import `NextCastKind`, `NextCastRider`, `EachCastRider` from `arcana_core::effects`.
- `Effect::OptionalPayment { chooser: {BINDING}.controller, cost: OptionalPaymentKind::Mana(ManaCost::parse("{1}").expect("valid cost")), then: Box::new(Effect::DrawCards { player: {BINDING}.controller, count: 1 }), else_effect: None }` — "You may pay X. If you do, Y. (Otherwise, Z.)" Use this for ANY "you may pay N" / "unless you pay N" / "unless they pay N life" gate. Import: `use arcana_core::actions::OptionalPaymentKind;`. `cost` ∈ `OptionalPaymentKind::Mana(ManaCost::parse("{B}")…)` for mana payments, `OptionalPaymentKind::Life(2)` for life, `OptionalPaymentKind::Energy(2)` for {E}{E}, `OptionalPaymentKind::Sacrifice(SacrificeFilter::Creature)` for "sacrifice a creature", or `OptionalPaymentKind::Discard(1)` for "discard a card". The "you may pay X. If you do, Y" shape uses `then: Box::new(<the Y effect>)`, `else_effect: None`. The "Z unless you pay X" shape (Sangrophage, Plague Fiend) inverts the polarity — the engine still prompts on `chooser`, but the punishment goes in `else_effect` and `then` is `Box::new(Effect::Sequence(vec![]))` (no-op on pay). `chooser` is whoever is paying — typically `{BINDING}.controller` ('you'), but for 'unless its controller pays' / 'unless that player pays' read it off the relevant target/event (e.g. `script::target_controller(state, id, {BINDING}.controller)`).
- `Effect::May { player: {BINDING}.controller, then: Box::new(Effect::DrawCards { player: {BINDING}.controller, count: 1 }), otherwise: None }` — CR 608.2d costless optional action: "you may draw a card", "you may destroy target artifact or enchantment", "you may draw a card. If you do, discard a card" (`then: Box::new(Effect::Sequence(vec![Effect::DrawCards { .. }, Effect::Discard { .. }]))`), "you may [X]. If you don't, [Y]" (`otherwise: Some(Box::new(<Y>))`). Pushes a `YesNo` resolution choice to `player` and parks multi-step / choice-posting branches cleanly between steps. Use `Effect::May` for costless "you may …" clauses (never silently force a "you may draw" / "you may destroy" / "you may return" / "you may loot"); use `Effect::OptionalPayment` when the optional clause asks to pay mana or life; use `TargetCount::UpTo(1)` only when the card literally says "up to one target".

CARD SCRIPTING — when an amount or a board-wide set is computed at resolution ('equal to its power', 'for each creature you control', 'destroy all Goblins'), the handler's FIRST parameter is the live `&GameState` (name it `state`, not `_state`) and you may call ONLY these total, panic-free helpers from `arcana_core::script` (add `use arcana_core::script;`). Each returns a plain value — bind it to a `let`, then put it in an ordinary literal-amount `Effect`:
- `script::count_matching(state, &filter, {BINDING}.controller) -> u32`  — battlefield permanents matching an `ObjectFilter`.
- `script::ids_matching(state, &filter, {BINDING}.controller) -> Vec<ObjectId>`  — the matching ids; feed into `Effect::ForEach { targets: <this>, effect: Box::new(..) }`.
- WHOSE permanents: the last argument does NOT narrow the match. It only says who `You` and `Opponent` in the filter are read from, and a filter with no `.controlled_by(..)` matches EVERY player's. 'for each Goblin you control' / 'if you control a Goblin' → `script::subtype_filter(reg, "Goblin").controlled_by(ControllerConstraint::You)` with `{BINDING}.controller`. 'creatures target player controls' / 'lands defending player controls' / 'each player … they control' → the same `ControllerConstraint::You`, with THAT player (`*p`) as the last argument, never `Opponent` read from yourself. Leave the side out only where the text does ('all Goblins', 'each creature').
- `script::subtype_filter(reg, "Goblin")`  — an `ObjectFilter` for a named creature subtype (resolver's 3rd param — name it `reg`, not `_reg`).
- PERMANENT CARDS: asked of a card in a graveyard, hand, library or exile, or of a spell, `ObjectFilter::permanent()` means "permanent card" / "permanent spell" and leaves out instants and sorceries. For plain "card" / "spell" use `ObjectFilter::new()`. "A Rebel permanent card" is `script::subtype_filter(reg, "Rebel").permanent_card()`; without it a kindred instant matches.
- `ObjectFilter` refinements (chain onto `creature()` / `permanent()` / `subtype_filter(..)`): `.controlled_by(ControllerConstraint::You|Opponent)`, `.with_colors(ColorSet::black())`, `.without_colors(..)`, `.with_types_any(TypeLine(TypeLine::INSTANT | TypeLine::SORCERY))` (TYPE OR, for 'instant or sorcery' / 'creature or planeswalker' / 'artifact, creature, or enchantment' — e.g. Star of Extinction-class wipes: `ObjectFilter::permanent().with_types_any(TypeLine(TypeLine::CREATURE | TypeLine::PLANESWALKER))`; `.with_types(TypeLine(A | B))` and the `types` field require EVERY type, which is right only for 'artifact creature' / 'enchantment creature' and matches nothing for INSTANT | SORCERY), `.without_types(TypeLine::ARTIFACT.into())` (repeated type and color calls add up: 'noncreature, nonland' is `.without_types(TypeLine(TypeLine::CREATURE | TypeLine::LAND))` or two calls), `.with_max_cmc(n)` / `.with_min_cmc(n)` / `.with_exact_cmc(n)`, `.with_min_power(n)` / `.with_max_power(n)` / `.with_max_toughness(n)`, `.tokens_only()` / `.nontoken()`, `.tapped_only()` / `.untapped_only()`, `.attacking_only()` / `.blocking_only()` / `.attacking_or_blocking_only()` / `.attacking_you_only()` (you or your planeswalkers) / `.attacking_player(ControllerConstraint::You)` (a player, never a planeswalker) / `.nonattacking_only()` / `.blocked_only()` (COMBAT STATUS, for 'each attacking creature' / 'target blocking creature' / 'creatures attacking you' / 'target blocked creature' — use these instead of GAP-ing combat-restricted filters), `.equipped()` / `.enchanted()` / `.enchanted_or_equipped()` (what is attached to it now, or was as it left: 'equipped creatures you control', 'whenever an equipped creature you control dies'), `.excluding_source()` ('another' / 'other': not the source itself), `.with_supertypes(SupertypeSet::new().with(SupertypeSet::LEGENDARY))` ('Legendary'/'Basic'/'Snow' — `SupertypeSet::SNOW` and `BASIC` exist), `.without_supertypes(SupertypeSet::new().with(SupertypeSet::LEGENDARY))` ('nonlegendary creature'), `.with_subtypes_any(vec![reg.interner_mut().intern("Human"), reg.interner_mut().intern("Warrior")])` (SUBTYPE OR — author this in `register` since it needs the interner; pass the resulting filter into the resolver via a closure). For a single subtype prefer `script::subtype_filter(reg, "Spirit")`. These same builders compose inside `TargetFilter::Permanent(..)` — use them so 'target Vampire creature' / 'target nonlegendary creature' is the actual target requirement (build the subtyped filter in `register` and reference it), NOT a bare `TargetFilter::Creature`. Do NOT GAP subtype/supertype filters — they are fully supported.
- `script::power_of(state, id) -> i32` · `script::toughness_of(state, id) -> i32` · `script::last_known_power(state, id) -> Option<i32>` · `script::last_known_toughness(state, id) -> Option<i32>` (all four read a permanent that has left as it last existed, CR 608.2h; `power_of`/`toughness_of` give 0 where the `last_known_*` pair give `None`. Use the pair for abilities that sacrifice their source (`{BINDING}.source`) or another permanent (`ctx.sacrificed`) and read "its power"/"the sacrificed creature's power/toughness", e.g. Greater Good). `script::mana_value_of(state, id) -> u32` and `script::was(state, id, &<filter>, you) -> bool` ("if the sacrificed creature was a Human") read a permanent that has left the same way.
- `script::source_counter_count(state, {BINDING}.source, CounterKind::Lore) -> u32`  — number of counters of a kind on the ability's OWN source ("for each [counter] on this", "X is the number of [counter] counters on ~"). The amount for counter-ACCUMULATION enchantments: "put a counter on this each upkeep, then [do X for each counter]" (Assemble the Legion: muster → that many 1/1 Soldiers; Descent into Avernus: descent → that many Treasures + that much damage; Mind Unbound: lore → draw that many). `CounterKind` ∈ `PlusOnePlusOne`/`Lore`/`Charge`/`Named(reg.interner_mut().intern("muster"))`/… Build the payoff by reading the count and baking it into the effect (`Effect::DrawCards{count: n}`; for "that many tokens"/"that many damage" emit one effect per count or per target). SAME-RESOLUTION ADD: when the SAME ability both adds the counter AND reads "for each counter on this" (the count includes the just-added one), this reads the count BEFORE the ability's own `AddCounters` applies — so add the printed increment, which a source that has left does not get: `let n = script::source_counter_count(state, {BINDING}.source, kind) + script::on_battlefield(state, {BINDING}.source, 2); vec![Effect::AddCounters{..count:2}, /* …use n… */]`. Use this instead of GAP-ing "for each [counter] on this".
- `script::devotion(state, {BINDING}.controller, colors) -> u32`  — CR 700.5 devotion: colored mana symbols of `colors` among the mana costs of permanents you control ("X is your devotion to green" / "...to white and black"). `colors` is a `ColorSet`: `ColorSet::green()` for one color, `ColorSet::white() | ColorSet::black()` for two (import `use arcana_core::types::ColorSet;`). Hybrid/Phyrexian pips count for each of their colors. Use for any "devotion to ~" amount instead of GAP-ing.
- `script::hand_size(state, p) -> u32` · `script::graveyard_size(state, p) -> u32` · `script::library_size(state, p) -> u32` · `script::life(state, p) -> i32`.
- `script::graveyard_matching(state, &filter, player, {BINDING}.controller) -> u32`.
- `script::all_players(state) -> Vec<PlayerId>` · `script::opponents(state, {BINDING}.controller) -> Vec<PlayerId>`  — for 'each player' / 'each opponent': build one inner `Effect` per player, wrap in `Effect::Sequence`. e.g. 'each player discards a card': `Effect::Sequence(script::all_players(state).into_iter().map(|p| Effect::Discard { player: p, count: 1, choice: DiscardChoice::ControllerChooses }).collect())`. Same pattern for each-opponent loses-life / mills / draws.
- Per-turn event counters (use for "[N] died this turn" / "spells cast this turn" / "drew this turn" / "discarded this turn" — the turn slice resets on each new turn):
  · `script::creatures_of_subtype_died_this_turn(state, reg, "Zubera") -> u32`  ('for each Zubera that died this turn' — Silent-Chant Zubera class; ANY controller)
  · `script::creatures_of_subtype_died_this_turn_controlled_by(state, reg, "Phyrexian", {BINDING}.controller) -> u32`  (only those THAT player controlled — 'if a Phyrexian died under your control this turn'; in an intervening-if pass its `you`)
  · `script::spells_cast_this_turn(state, &filter, {BINDING}.controller) -> u32`  (only the spells THAT player cast — 'spells you've cast this turn'; for 'each spell cast this turn' by anyone use `script::spells_cast_this_turn_by_any_player` with the same arguments; e.g. instant-or-sorcery spells cast this turn → use `ObjectFilter::new().with_types_any(TypeLine(TypeLine::INSTANT | TypeLine::SORCERY))`)
  · `script::cards_drawn_this_turn(state, p) -> u32`  ·  `script::cards_discarded_this_turn(state, p) -> u32`  ·  `script::cards_cycled_this_turn(state, p) -> u32`
  · `script::creatures_died_this_turn(state) -> u32`  (ANY creature, all players — 'for each creature that died this turn')
  · `script::creatures_died_this_turn_controlled_by(state, p) -> u32`  (controller-scoped — 'for each creature YOU CONTROL that died this turn', Fresh Meat class; do NOT use the all-player count for 'your' deaths — it over-counts)
  · `script::life_lost_this_turn(state, p) -> u32`  ·  `script::life_gained_this_turn(state, p) -> u32`  ('the life you lost/gained this turn'; also the closest proxy for 'damage dealt to you this turn')
- `script::max_cmc_of(state, &filter, {BINDING}.controller) -> u32` · `script::max_power_of(state, &filter, {BINDING}.controller) -> i32`  — greatest mana value / power among permanents matching `filter` (0 if none); for 'equal to the greatest mana value/power among ~'.
- `script::distinct_card_types_in_graveyard(state, p) -> u32`  (delirium — 'four or more card types', 'for each card type among cards in your graveyard') · `script::distinct_mana_values(state, &filter, {BINDING}.controller) -> u32`  (different mana values among BATTLEFIELD permanents — 'for each different mana value among permanents you control') · `script::distinct_mana_values_in_graveyard(state, &filter, p, {BINDING}.controller) -> u32`  (the GRAVEYARD-scoped sibling — 'among cards in your graveyard'). Pick the one whose ZONE matches the oracle; do NOT use the battlefield one for a graveyard count.
- `script::name_of(state, id) -> Option<SmallString>`  (the name HANDLE, for 'a creature with the same name' — compare two handles for equality; no string compare) · `script::graveyard_ids_matching(state, &filter, p, {BINDING}.controller) -> Vec<ObjectId>`  (the IDs, not the count — feed `Effect::ForEach` for 'return ALL X from your graveyard').
- COMMODITY tokens: `script::subtype_filter(reg, "Treasure")` (also "Clue"/"Food"/"Powerstone"/"Incubator"/"Blood"/"Map") now MATCHES the minted token — use it for 'sacrifice a Treasure' / 'for each Food you control'. Do NOT GAP these.
- `script::target_controller(state, id, {BINDING}.controller) -> PlayerId`  — for 'target's controller' / 'its owner' / 'create a token under that player's control': use this as the `controller`/`player` field instead of `{BINDING}.controller` (falls back to your controller if the target is gone). e.g. 'destroy target creature; its controller creates a 3/3 Beast token' → `vec![Effect::DestroyPermanent { target: id }, Effect::CreateToken { controller: script::target_controller(state, id, {BINDING}.controller), token: TokenDefinition { .. } }]`.
MANDATORY: if the oracle says 'for each', 'for every', 'equal to the number of', 'equal to its power/toughness', 'X is the number of', 'Converge', or 'Domain', the amount is DYNAMIC — compute it with a `script::*` helper (or `Effect::ForEach` over `script::ids_matching`). Do NOT hardcode a literal and do NOT `// GAP` the scaling while emitting a fixed-size effect: a literal where the text is dynamic is a materially WRONG card, auto-quarantined by verify. If you genuinely cannot compute it, GAP the WHOLE effect (`Vec::new()`).

No other `state` access is permitted (no field access, no other methods) — anything else is a GAP. Amount fields are `u32`; a possibly-negative `i32` (a power, a life total) becomes an amount via `.max(0) as u32`. `i32` Pump fields take `script::power_of(..)` directly."#;

/// [`ENGINE_EFFECT_CATALOG`] with the `{BINDING}` marker resolved to the
/// shape's actual binding identifier (`entry` / `trig`).
fn effect_catalog(binding: &str) -> String {
    ENGINE_EFFECT_CATALOG.replace("{BINDING}", binding)
}

/// The `TriggerCondition` reference for the triggered-creature shape.
/// The two few-shots only show `SelfEntersBattlefield` and `SpellCast`;
/// this enumerates the rest so the model picks an existing variant
/// instead of inventing one (the dominant T3 layer-1 failure).
const TRIGGER_CONDITION_CATALOG: &str = r#"TRIGGER CONDITION CATALOG — `TriggeredAbilityDef.trigger_condition` is a `TriggerCondition`. Pick the ONE variant matching the oracle's trigger clause; these are the COMPLETE set. Import `TriggerCondition` (and `TriggerSelf` if used) from `arcana_core::triggers`, `Step` / `Phase` from `arcana_core::turn`, `ControllerConstraint` from `arcana_core::targets`. `ControllerConstraint` ∈ `You` / `Opponent` / `Any`.

Self — the creature itself:
- `TriggerCondition::SelfEntersBattlefield` (unit) — "When ~ enters [the battlefield]". (Elvish Visionary reference.)
- `TriggerCondition::SelfDies` (unit) — "When ~ dies". A CREATURE or PLANESWALKER only: the engine announces a death for those two types, so on an artifact, enchantment, land or Aura this NEVER fires.
- `TriggerCondition::SelfPutIntoGraveyardFromBattlefield` (unit) — "When ~ is put into a graveyard from the battlefield", whatever the permanent's types (Ichor Wellspring, Flagstones of Trokair, Hatching Plans, Rancor; "When this Vehicle dies"). Not exile, not a return to hand. `trigger_zones: vec![Zone::Battlefield]`. "…return it to its owner's hand" → `Effect::ReturnFromGraveyardToHand { target: trig.source }`: `trig.source` is the id it had on the battlefield, the engine finds the card in the graveyard, and nothing returns once it has left. "When ~ enters or is put into a graveyard from the battlefield" → TWO abilities, `SelfEntersBattlefield` and this one, sharing the effect fn. Never `SelfLeavesBattlefield` for this sentence (it also fires on exile and bounce), and never a GAP.
- `TriggerCondition::SelfAttacks` (unit) — "Whenever ~ attacks".
- `TriggerCondition::SelfBecomesBlocked` (unit) — "When ~ becomes blocked".
- `TriggerCondition::SelfBlocks` (unit) — "Whenever ~ blocks" / "Whenever ~ blocks a creature".
- `TriggerCondition::SelfBlocksOrBecomesBlocked` (unit) — "Whenever ~ blocks or becomes blocked [by a creature]" (Aisling Leprechaun, Tangle Asp, Sawtooth Ogre, Corrosive Ooze class). Picks BOTH sides of a block in a single trigger. Use `trig.other_combatant()` to read the OTHER creature ("that creature").
- `TriggerCondition::SelfBlocksOrBecomesBlockedBy { filter: ObjectFilter }` / `TriggerCondition::SelfBecomesBlockedBy { filter: ObjectFilter }` — the same with a printed kind of creature: "Whenever ~ blocks or becomes blocked by a non-Wall creature" (Cockatrice, Thicket Basilisk), "by a nonblack creature" (Deathgazer) → `filter: ObjectFilter::creature().without_colors(ColorSet::black())`; "Whenever ~ becomes blocked by a Wall" → `SelfBecomesBlockedBy { filter: script::subtype_filter(reg, "Wall") }`. Do NOT GAP the kind and use the unit condition. In the effect fn read the creatures with `script::other_combatants(state, trig, &filter)` and the SAME filter.
- `TriggerCondition::SelfBecomesTapped` (unit) — "Whenever ~ becomes tapped".
- `TriggerCondition::BecomesTapped { filter: ObjectFilter }` — "Whenever a [filter] becomes tapped" (any permanent, not just this one): "Whenever an Island becomes tapped" → `filter: script::subtype_filter(reg, "Island")`; "a creature an opponent controls" → `ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent)`.
- `TriggerCondition::SelfSpecializes` (unit) — "When this creature specializes" (CR 711, Bloomburrow). Use this for the trigger; the specialize action itself (the colored-back transform) emits `Effect::Specialize { target }` and is a documented partial (the event fires the trigger; the face swap is unmodeled).
- `TriggerCondition::SelfAttacksUnblocked` (unit) — "Whenever ~ attacks and isn't blocked".
- `TriggerCondition::SelfAttacksAlone` (unit) — "Whenever ~ attacks alone" (it was the only declared attacker).
- `TriggerCondition::AttacksAlone { filter: ObjectFilter }` — "Whenever a [filter] creature you control attacks alone" (the watcher isn't the attacker): `filter: ObjectFilter::creature().controlled_by(ControllerConstraint::You)` (+ subtype). Read the sole attacker via `trig.lone_attacker() -> Option<ObjectId>`.
- `TriggerCondition::SelfTransforms { to_face: Option<u8> }` — "When this creature transforms [into <back-face name>]": `to_face: Some(1)` = into the back face, `Some(0)` = back to front, `None` = either direction.
- `TriggerCondition::SelfIsDealtDamage { combat_only: bool }` — "Whenever ~ is dealt damage" → `combat_only: false`; "Whenever ~ is dealt combat damage" → `combat_only: true`.
- `TriggerCondition::SelfBecomesTarget { caster: ControllerConstraint }` — CR 702.21a "Whenever ~ becomes the target of a spell or ability [an opponent controls]". `caster` ∈ `You`/`Opponent`/`Any`. (Matches spells + activated abilities only; triggered-ability targets are chosen mid-resolution and don't emit the event.)
- `TriggerCondition::Custom(arcana_core::triggers::self_entered_by_cast)` — "When this creature enters, if you cast it" (a token, a copy or a card put onto the battlefield does not trigger).
- `TriggerCondition::Custom(arcana_core::triggers::self_entered_from_your_hand)` — "When this creature enters from your hand" (put onto the battlefield from hand, not cast).
- `TriggerCondition::Custom(arcana_core::triggers::self_exerted)` — "When you exert this creature" (pair with `.with_exert_as_it_attacks()` on `CardDefinition`).

Spell cast:
- `TriggerCondition::SpellCast { filter: Option<ObjectFilter>, caster: ControllerConstraint }` — "Whenever you cast a spell" → `caster: ControllerConstraint::You, filter: None`. "an opponent casts" → `caster: ControllerConstraint::Opponent`. "your second spell each turn" → `TriggerCondition::Custom(your_nth_spell::<2>)`. Filtered ("an instant or sorcery") → `filter: Some(ObjectFilter::new().with_types_any(TypeLine(TypeLine::INSTANT | TypeLine::SORCERY)))`. (Young Pyromancer reference.) "When you cast THIS spell" is the spell's own ability, not a watcher: use `trigger_condition: TriggerCondition::Custom(script::is_own_cast)` with `trigger_zones: vec![Zone::Stack]` instead: `trig.source` is the spell on the stack, targets go in `target_requirements`, and "if it was kicked" is an `intervening_if` that returns `state.spell_was_kicked(source)`, the record made at the cast — never `state.stack`, since the spell may have been countered before the trigger resolves (Scourge of the Skyclaves reference). NEVER `SelfEntersBattlefield` for it — a countered spell still gets this trigger, and a permanent put onto the battlefield without being cast gets none — and never `SpellCast`, which also fires for the next spell cast while this one is on the stack.

Turn structure:
- `TriggerCondition::StepBegins { step: Step, whose: ControllerConstraint }` — "At the beginning of your upkeep" → `step: Step::Upkeep, whose: ControllerConstraint::You`; "each upkeep" → `whose: Any`. `Step` ∈ `Untap` `Upkeep` `Draw` `Main` `BeginCombat` `DeclareAttackers` `DeclareBlockers` `EndCombat` `End` `Cleanup` (end step = `Step::End`).
- `TriggerCondition::PhaseBegins { phase: Phase, whose: ControllerConstraint }` — "At the beginning of combat on your turn" → `phase: Phase::Combat, whose: You`. `Phase` ∈ `Beginning` `PreCombatMain` `Combat` `PostCombatMain` `Ending`.

Other permanents / events:
- `TriggerCondition::ZoneChange { filter: ObjectFilter, from: Option<Zone>, to: Zone }` — "Whenever a creature enters under your control" → `filter: ObjectFilter::creature().controlled_by(ControllerConstraint::You), from: None, to: Zone::Battlefield`; "whenever a creature dies" → `from: Some(Zone::Battlefield), to: Zone::Graveyard(0)`. "Whenever ANOTHER … enters / dies / leaves the battlefield" / "one or more OTHER … enter" → end the filter with `.excluding_source()`; "whenever ~ or another … enters / dies" counts itself, so leave it off.
- `TriggerCondition::CreatureAttacks { filter: ObjectFilter }` — "Whenever a creature you control attacks". "Whenever ANOTHER creature you control attacks" → end the filter with `.excluding_source()`. It triggers once for EACH attacker, so never use it for "whenever you attack" or "whenever one or more … attack":
- `TriggerCondition::you_attack()` — "Whenever you attack": once, however many creatures attack. `TriggerCondition::you_attack_with(with: ObjectFilter, at_least: u32)` — "Whenever you attack with three or more creatures" → `you_attack_with(ObjectFilter::creature(), 3)`; "Whenever you attack with one or more Rats" and "Whenever one or more Rats you control attack" → `you_attack_with(script::subtype_filter(reg, "Rat"), 1)`. For "that many", see `trig.declared_attackers`.
- `TriggerCondition::PlayerAttacks { player: ControllerConstraint, with: ObjectFilter, at_least: u32 }` — the same for another player: "Whenever an opponent attacks you" → `player: ControllerConstraint::Opponent, with: ObjectFilter::creature().attacking_player(ControllerConstraint::You), at_least: 1`; "Whenever one or more creatures attack" → `player: ControllerConstraint::Any, with: ObjectFilter::creature(), at_least: 1`.
- `TriggerCondition::PlayerIsAttacked { by: ObjectFilter, or_planeswalker: bool }` — "Whenever one or more creatures you control attack A PLAYER" → `by: ObjectFilter::creature().controlled_by(ControllerConstraint::You), or_planeswalker: false`: once for each player attacked, and `trig.defending_player()` is that player.
- `TriggerCondition::DamageDealt { source_filter: ObjectFilter, target_filter: TargetFilter, combat_only: bool }` — `source_filter` is matched against WHATEVER dealt the damage, so it must say who. "Whenever ~ / this creature deals combat damage to a player" → `source_filter: ObjectFilter::this_object(), target_filter: TargetFilter::Player, combat_only: true` (`this_object()` is this permanent alone — never `ObjectFilter::new()`, never "a creature you control", never a filter on the card's own name). "Whenever a creature you control deals combat damage to a player" → `source_filter: ObjectFilter::creature().controlled_by(ControllerConstraint::You)`. Only "whenever a source deals damage to you" / "whenever an opponent is dealt damage" (no dealer named) takes `ObjectFilter::new()`. `target_filter` says WHO is dealt the damage: "to a player" → `TargetFilter::Player`; "deals damage to an opponent" / "to one of your opponents" / "an opponent is dealt damage" → `TargetFilter::PlayerIs(ControllerConstraint::Opponent)`; "deals damage to you" / "damage is dealt to you" → `TargetFilter::PlayerIs(ControllerConstraint::You)` (never `TargetFilter::Player` for those — it fires for the other player's damage too). "Whenever an instant or sorcery spell you control deals damage" → `source_filter: ObjectFilter::new().with_types_any(TypeLine(TypeLine::INSTANT | TypeLine::SORCERY)).controlled_by(ControllerConstraint::You)`. "Whenever enchanted / equipped creature deals combat damage to a player" → wrap it: `TriggerCondition::AttachedCreatureDoes { condition: Box::new(TriggerCondition::DamageDealt { source_filter: ObjectFilter::this_object(), target_filter: TargetFilter::Player, combat_only: true }) }` (inside the wrapper `this_object()` is the creature this is attached to).
- `TriggerCondition::LifeGained { player: ControllerConstraint }` · `TriggerCondition::CardDrawn { player: ControllerConstraint }` ("your second card each turn" → `TriggerCondition::Custom(your_nth_draw::<2>)`) · `TriggerCondition::CardDiscarded { player: ControllerConstraint }` ("whenever you discard a card", "whenever you cycle or discard a card") · `TriggerCondition::Custom(arcana_core::triggers::you_cycled)` ("whenever you cycle a card", "… another card") and `Custom(arcana_core::triggers::a_player_cycled)` ("whenever a player cycles a card") · `TriggerCondition::Custom(arcana_core::triggers::self_cycled)` with `trigger_zones: vec![Zone::Hand(0)]` ("when you cycle this card") · `TriggerCondition::DiceRolled { player: ControllerConstraint }` ("whenever you roll one or more dice" — dice-matters; pairs with `Effect::RollDie`).
- `TriggerCondition::Sacrificed { filter: ObjectFilter }` — "Whenever you sacrifice a permanent". "Whenever you sacrifice ANOTHER permanent" → end the filter with `.excluding_source()`.
- `TriggerCondition::CounterAdded { on: TriggerSelf, kind: Option<CounterKind>, chapter: Option<u32> }` — "Whenever a +1/+1 counter is put on ~" → `on: TriggerSelf::Source, kind: Some(CounterKind::PlusOnePlusOne), chapter: None`. For Saga chapter dispatch ("II — do X") use `kind: Some(CounterKind::Lore), chapter: Some(2)` — the trigger fires when the source had fewer than 2 counters of that kind and now has 2 or more (CR 122.7, 715.2b). "When the Nth [kind] counter is put on ~" is the same condition with that kind and `chapter: Some(N)`.

`TriggeredAbilityDef` always: `id` is a per-card `u32` from 1; `intervening_if: None` (or `Some(my_condition)` when the oracle has an intervening-if clause — see INTERVENING-IF in the system prompt); `trigger_zones: vec![Zone::Battlefield]`; `frequency: TriggerFrequency::EachTime`, or `OncePerTurn` for "This ability triggers only once each turn", or `DoOncePerTurn` for "You may … Do this only once each turn" (it triggers until the player says yes, so the action goes inside `Effect::May` or `Effect::OptionalPayment`); `target_requirements: Vec::new()` unless the trigger targets. The effect fn does NOT need to inspect `trig.trigger_event` for the common cases — read `trig.controller` and `trig.source`. If the oracle's trigger truly matches no variant above, pick the closest, add `// GAP: trigger — <describe>`, and do NOT invent a variant or a `GameEvent` arm."#;

/// Worked triggered-ability effect fn — shows the `&PendingTrigger`
/// binding and the script-prelude pattern for a computed amount.
const WORKED_TRIGGER_FN: &str = r#"fn on_trigger(state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    // "draw a card for each creature you control"
    let n = script::count_matching(
        state,
        &ObjectFilter::creature().controlled_by(ControllerConstraint::You),
        trig.controller);
    vec![Effect::DrawCards { player: trig.controller, count: n }]
}"#;

/// Typed `PendingTrigger` accessors — what the trigger fn can pull
/// out of `trig` without pattern-matching `trig.trigger_event` (which
/// is a footgun: invented `GameEvent` variants are a recurring L1
/// fail). T3-only — spell resolvers receive a `&StackEntry` that
/// doesn't have these.
const TRIGGER_PENDING_ACCESSORS: &str = r#"PENDING-TRIGGER ACCESSORS — beyond `trig.controller` / `trig.source` / `trig.targets`, your effect fn can call typed accessors on `trig` that extract event-specific data without pattern-matching `trig.trigger_event` (DO NOT match on `GameEvent` directly — inventing variants is the #1 L1 fail). Each returns `Option<...>` keyed on the event the trigger fired on:
- `trig.dying_object() -> Option<ObjectId>` — pairs with `SelfDies` and graveyard-bound `ZoneChange`. For "deals damage equal to its power" / dies-rider effects: `let n = script::power_of(state, trig.dying_object().unwrap_or(trig.source)).max(0) as u32;`.
- `trig.damage_amount() -> Option<u32>` — pairs with `SelfIsDealtDamage` / `DamageDealt`. For "draw that many cards" / "deals X damage where X = damage taken": `let n = trig.damage_amount().unwrap_or(0);`.
- `trig.damaged_player() -> Option<PlayerId>` — pairs with `DamageDealt`. For "that player discards" / "deals damage to a player → that player loses life": `let Some(p) = trig.damaged_player() else { return Vec::new(); };`.
- `trig.defending_player() -> Option<PlayerId>` — pairs with `SelfAttacks` / `CreatureAttacks` / `PlayerIsAttacked` / `SelfAttacksUnblocked`. For "the defending player loses 1 life": `let Some(p) = trig.defending_player() else { return Vec::new(); };`.
- `trig.triggering_caster() -> Option<PlayerId>` — pairs with `SpellCast`. For "that player draws a card" / "that player loses life".
- `trig.entering_object() -> Option<ObjectId>` — pairs with `SelfEntersBattlefield` and battlefield-bound `ZoneChange`. For "put X +1/+1 counters where X = power of the entering creature": `let id = trig.entering_object().unwrap_or(trig.source); let n = script::power_of(state, id).max(0) as u32;`.
- `trig.other_combatant() -> Option<ObjectId>` — pairs with `SelfBlocks` / `SelfBecomesBlocked` / `SelfBlocksOrBecomesBlocked`. The OTHER creature in this block — the attacker if we're blocking, the (first) blocker if we became blocked. For "that creature becomes green" / "destroy that creature": `let Some(id) = trig.other_combatant() else { return Vec::new(); };`.
- `script::other_combatants(state, trig, &filter) -> Vec<ObjectId>` — EVERY creature on the other side of this block that matches `filter`: the attacker if we're blocking, each blocker if we became blocked (a creature that has left since is matched as it last was). For 'destroy that creature at end of combat' make one delayed ability for each: `script::other_combatants(state, trig, &ObjectFilter::creature()).into_iter().map(|creature| Effect::DelayedAction { source: creature, controller: trig.controller, when: DelayedWhen::NextEndOfCombat, action: DelayedAction::Destroy }).collect()`. 'Whenever ~ deals [combat] damage to a creature, destroy that creature at end of combat' reads the creature from the event instead: `let GameEvent::DamageDealt { target: DamageTarget::Object(creature), .. } = &trig.trigger_event else { return Vec::new(); };`.
- `trig.lone_attacker() -> Option<ObjectId>` — pairs with `AttacksAlone { filter }` / `SelfAttacksAlone`: THE sole declared attacker ("it gets +2/+0", "put a counter on it").
- `trig.declared_attackers(state, &filter) -> Vec<ObjectId>` — pairs with `you_attack()` / `you_attack_with(..)` / `PlayerAttacks`: the attackers that match `filter`, also one that has left since. "Draw that many cards": `let n = trig.declared_attackers(state, &script::subtype_filter(reg, "Zombie")).len() as u32;`.
- `trig.attacking_creature() -> Option<ObjectId>` — pairs with `CreatureAttacks { filter }` / `SelfAttacks`. THE attacking creature ("whenever a creature attacks, [tap it / it gets +1/+0 / its controller sacrifices…]"): `let Some(id) = trig.attacking_creature() else { return Vec::new(); };`.
- "THAT PLAYER" = the entering permanent's CONTROLLER ("whenever a land enters the battlefield under an opponent's control, that player …"): combine `trig.entering_object()` with a state lookup — `let Some(them) = trig.entering_object().and_then(|id| state.object_or_lki(id)).map(|o| o.controller) else { return Vec::new(); };`. The same with `trig.dying_object()` for "its controller" of a creature that died.
- "THAT PLAYER" for step/phase triggers ("at the beginning of each player's upkeep, that player…"): NOT an accessor — steps always belong to the active player and an upkeep trigger resolves during that same upkeep, so read `let them = state.active_player();` in the effect fn. (For "each OPPONENT's upkeep" use `whose: ControllerConstraint::Opponent` on the condition; `state.active_player()` is still the upkeep owner.)
- COUNTER COUNTS ("for each charge counter on ~" / "remove a verse counter"): read `state.object_or_lki(id).map_or(0, |o| o.count_counters(CounterKind::Charge))` (ALWAYS `object_or_lki`, never `objects.get`: "when this dies, … for each counter on it" and "Sacrifice this: … for each counter on it" ask about a permanent that has left). Set-specific kinds not in the enum: intern the name ONCE in `register` (`let verse = reg.interner_mut().intern("verse");`) and use `CounterKind::Named(verse)` in declarative specs; inside an effect fn (only `&CardRegistry`) recover it with `reg.interner().lookup("verse").map(CounterKind::Named)`. Every named counter is supported — never GAP "X counter not in CounterKind".

DYNAMIC-X (up-to-that-many targets, where the max comes from the trigger event):
- For "return up to that many target permanents" / "exile up to N target cards where N = X" — the NUMBER OF TARGETS depends on the event — declare `count: TargetCount::UpToX` on the relevant `TargetRequirement` (`TargetCount::X` is EXACTLY X — never use it for "up to"), then attach a `dynamic_x` resolver to the CardDefinition at registration: `.with_trigger_dynamic_x(<TRIGGER_ID>, |trig: &PendingTrigger| -> u32 { trig.damage_amount().unwrap_or(0) })`. The engine evaluates the closure as the trigger fires and stamps the result into the stack entry's `x_value`; the player is then offered every choice of up to N targets. NOT for "deals X damage to any target, where X is …": that has ONE target (`TargetCount::Exactly(1)`) and X is the AMOUNT — read it in the effect fn from the trigger accessor (`trig.damage_amount()`), with no `dynamic_x` resolver.
- "When this creature DIES, return another target card from your graveyard": the card has a new id in the graveyard (CR 400.7), so `.excluding_source()` misses it. Attach `.with_trigger_targets(<TRIGGER_ID>, another)` with a module-level `fn another(state: &GameState, trig: &PendingTrigger, requirements: &mut Vec<TargetRequirement>)` that finds the card with `state.event_log.iter().rev().find_map(|e| match e { GameEvent::ZoneChange { object_id, new_id, .. } if *object_id == trig.source => Some(*new_id), _ => None })` and sets each `TargetFilter::Card { filter, .. }`'s `filter.not_object` to it (`GameEvent` is in `arcana_core::events`).
- For "return target [creature] card with lesser mana value" in a "whenever … dies" trigger, attach `.with_trigger_targets(<TRIGGER_ID>, arcana_core::triggers::lesser_mana_value_than_the_dying)`: each targeted card's or permanent's mana value is then less than that of the permanent that died. For "return *another* target … card with lesser mana value" use `another_of_lesser_mana_value_than_the_dying`; in a "whenever … enters" trigger use `lesser_mana_value_than_the_entering`, and in a "whenever you sacrifice …" trigger `lesser_mana_value_than_the_sacrificed` (same module). The target's filter must be `TargetFilter::Card { .. }` or `TargetFilter::Permanent(..)`.
- Recipe for Cephalid Constable ("deals combat damage to a player → return up to that many target permanents that player controls"): trigger `DamageDealt { source_filter: ObjectFilter::this_object(), target_filter: TargetFilter::Player, combat_only: true }`, `target_requirements: vec![TargetRequirement { filter: TargetFilter::Permanent(ObjectFilter::permanent().controlled_by(ControllerConstraint::Opponent)), count: TargetCount::UpToX, controller: None }]` ("that player controls" → the opponent constraint) PLUS `.with_trigger_dynamic_x(1, |trig| trig.damage_amount().unwrap_or(0))`.
No imports beyond what's already in scope. These accessors are stable engine API — never pattern-match `trig.trigger_event` instead."#;

// =============================================================================
// per-shape user prompts
// =============================================================================

fn user_vanilla_creature(card: &Card) -> String {
    format!(
        "Generate a VANILLA CREATURE (no rules text — just stats, cost, types).

REFERENCE — Grizzly Bears ({{1}}{{G}} 2/2 Bear, vanilla):
```rust
{FS_GRIZZLY_BEARS}
```

=== TARGET CARD ===
{spec}

Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
    )
}

fn user_french_vanilla_creature(card: &Card) -> String {
    format!(
        "Generate a FRENCH-VANILLA CREATURE — a creature whose only rules text is keyword abilities (possibly with Scryfall reminder text in parens).

REFERENCE — Serra Angel ({{3}}{{W}}{{W}} 4/4 Angel with Flying + Vigilance):
```rust
{FS_SERRA_ANGEL}
```

REFERENCE — Giant Spider ({{3}}{{G}} 2/4 Spider with Reach):
```rust
{FS_GIANT_SPIDER}
```

=== TARGET CARD ===
{spec}

Use only `KeywordAbility` variants whose names correspond to the keywords Scryfall parsed out (shown in the spec above). Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
    )
}

fn user_single_effect_spell(card: &Card) -> String {
    format!(
        "Generate a SINGLE-EFFECT INSTANT OR SORCERY — one `SpellAbilityDef` plus a `resolve` fn that returns a `Vec<Effect>`.

REFERENCE — Lightning Bolt ({{R}} instant, 'deals 3 damage to any target'):
```rust
{FS_LIGHTNING_BOLT}
```

REFERENCE — Murder ({{1}}{{B}}{{B}} instant, 'destroy target creature'):
```rust
{FS_MURDER}
```

REFERENCE — Counterspell ({{U}}{{U}} instant, 'counter target spell'):
```rust
{FS_COUNTERSPELL}
```

REFERENCE — Preordain ({{U}} sorcery, 'Scry 2, then draw a card' — shows a no-target resolver returning a multi-effect `vec![Effect::A, Effect::B]`):
```rust
{FS_PREORDAIN}
```

REFERENCE — Servo Exhibition ({{1}}{{W}} sorcery, 'Create two 1/1 colorless Servo artifact creature tokens' — shows `Effect::CreateToken` with a `TokenDefinition` built from an interned subtype name):
```rust
{FS_SERVO_EXHIBITION}
```

{cat}

Worked resolver:
```rust
fn resolve(state: &GameState, entry: &StackEntry, _reg: &CardRegistry) -> Vec<Effect> {{
    let n = script::count_matching(
        state,
        &ObjectFilter::creature().controlled_by(ControllerConstraint::You),
        entry.controller);
    vec![Effect::DrawCards {{ player: entry.controller, count: n }}]
}}
```

=== TARGET CARD ===
{spec}

BONES ARE AUTHORITATIVE AND COME ONLY FROM THE TARGET CARD SPEC ABOVE — NOT from the reference cards (those are for code structure only). Transcribe verbatim, do not infer or recall from the card's name:
- `mana_cost`: pass the spec's `Mana cost` string EXACTLY into `ManaCost::parse(\"…\")` (same pips, same generic number). If the spec has no `Mana cost` line, omit `mana_cost`.
- `colors`: exactly the colors of the mana cost's colored pips (W→white, U→blue, B→black, R→red, G→green; colorless/no pips → `ColorSet::new()`); combine with `|`. Never add a color the cost doesn't have.
- `types`: exactly the spec's `Type line` (Instant → `TypeLine::INSTANT.into()`, Sorcery → `TypeLine::SORCERY.into()`).
- power/toughness/supertypes: exactly as in the spec (instants/sorceries have none).

Then the resolver returns the `Effect`s implementing the rules text, using the references AND the ENGINE EFFECT CATALOG above. Only if the effect genuinely cannot be expressed with any catalog variant, return `Vec::new()` AND add a `// GAP: <what is missing>` comment naming the specific capability — never invent an `Effect` variant or a field not shown. Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
        cat = effect_catalog("entry"),
    )
}

fn user_triggered_ability_creature(card: &Card) -> String {
    format!(
        "Generate a CREATURE WITH A TRIGGERED ABILITY — a `CardDefinition` carrying one `TriggeredAbilityDef`, plus a free `effect` fn (referenced as a fn pointer) that returns `Vec<Effect>`.

REFERENCE — Elvish Visionary ({{1}}{{G}} 1/1 Elf Shaman, 'When ~ enters the battlefield, draw a card' — the `TriggeredAbilityDef` shape and a no-target effect fn):
```rust
{FS_ELVISH_VISIONARY}
```

REFERENCE — Young Pyromancer ({{1}}{{R}} 2/1 Human Shaman, 'Whenever you cast an instant or sorcery spell, create a 1/1 red Elemental creature token' — a filtered `SpellCast` condition and an effect fn that interns a token subtype via the `reg` param):
```rust
{FS_YOUNG_PYROMANCER}
```

REFERENCE — Weldfast Engineer ({{1}}{{B}}{{R}} 3/3 Human Artificer, 'At the beginning of combat on your turn, target artifact creature you control gets +2/+0 until end of turn' — a `PhaseBegins{{Combat, You}}` condition AND a targeted trigger: `target_requirements` declares the legal targets up front, and the effect fn reads the chosen object from `trig.targets.targets.first()` via a `TargetChoice::Object(id)` match. Adopt this exact target-read pattern for any 'target X' trigger):
```rust
{FS_WELDFAST_ENGINEER}
```

{trigcat}

{paccess}

BINDING — your effect fn's signature is `fn(_: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect>` (see the references). The EFFECT CATALOG and CARD SCRIPTING sections below are shared with the spell generator; YOUR binding is `trig` — it carries `trig.controller` (the ability's controller — use for 'you'), `trig.source` (this creature's `ObjectId`), `trig.targets` (declared targets), and the typed accessors listed just above. The catalog text already says `trig.<field>` — use exactly that.

{cat}

WORKED EFFECT FN — the trigger effect fn combining the catalog and the script prelude:
```rust
{worked}
```

=== TARGET CARD ===
{spec}

BONES ARE AUTHORITATIVE AND COME ONLY FROM THE TARGET CARD SPEC ABOVE — not from the reference cards (those are for code structure only). Transcribe verbatim, never infer from the card's name:
- `mana_cost`: the spec's `Mana cost` string EXACTLY into `ManaCost::parse(\"…\")`.
- `colors`: exactly the colored pips of that cost (combine with `|`); never add a color the cost lacks.
- `types`: exactly the spec's `Type line` (Creature → `TypeLine::CREATURE.into()`; an Enchantment Creature → `TypeLine(TypeLine::ENCHANTMENT | TypeLine::CREATURE)`).
- power/toughness: exactly the spec's `Power/Toughness`, as `Some(PtValue::Fixed(n))`; a printed `*` is `Some(PtValue::Star)` (`1+*` is `Some(PtValue::StarPlus(1))`), never a number in its place.

Then build the ONE `TriggeredAbilityDef` whose `trigger_condition` matches the oracle's trigger clause and whose `effect` fn returns the `Effect`s for what follows it. If the effect genuinely cannot be expressed with any catalog variant, the effect fn returns `Vec::new()` with a `// GAP: <what is missing>` comment — never invent an `Effect` / `TriggerCondition` / `GameEvent` variant or a field not shown. Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
        trigcat = TRIGGER_CONDITION_CATALOG,
        paccess = TRIGGER_PENDING_ACCESSORS,
        cat = effect_catalog("trig"),
        worked = WORKED_TRIGGER_FN,
        FS_ELVISH_VISIONARY = FS_ELVISH_VISIONARY,
        FS_YOUNG_PYROMANCER = FS_YOUNG_PYROMANCER,
        FS_WELDFAST_ENGINEER = FS_WELDFAST_ENGINEER,
    )
}

/// Per-card prompt block for ActivatedAbilityCreature — a creature
/// whose only printed text is one or more activated abilities. Common
/// archetypes: mana dorks (`{T}: Add {C}`), pingers (`{T}: deals 1
/// damage`), sac-for-value (`Sacrifice ~: do X`), pump activations
/// (`{2}{R}: ~ gets +X/+X until end of turn`), counter-tap-untap loops.
fn user_activated_ability_creature(card: &Card) -> String {
    format!(
        "Generate a CREATURE WITH ONE OR MORE ACTIVATED ABILITIES — a `CardDefinition` carrying one or more `ActivatedAbilityDef` values plus a free `effect` fn (referenced as a fn pointer) for each ability.

REFERENCE — Llanowar Elves ({{G}} 1/1 Elf Druid, '{{T}}: Add {{G}}' — the mana-dork archetype: `ActivationCost::tap_only()` + `is_mana_ability: true` + an `Effect::AddMana` resolver):
```rust
{FS_LLANOWAR_ELVES}
```

REFERENCE — Prodigal Sorcerer ({{2}}{{U}} 1/1 Human Wizard Sorcerer, '{{T}}: this creature deals 1 damage to any target' — the pinger archetype: tap-cost + `TargetRequirement::any_target()` + a `TargetChoice` match that handles all three variants `Object` / `Player` / `ObjectOrPlayer` and yields a `DamageTarget`):
```rust
{FS_PRODIGAL_SORCERER}
```

REFERENCE — Walking Ballista (the counter-removal-as-cost archetype with TWO activated abilities on one card: `{{4}}` + 'put a +1/+1 counter on it' AND 'remove a +1/+1 counter: deal 1 damage to any target'). The same source has multiple `.with_activated_ability(...)` chained on the `CardDefinition`. Read the canonical version at `arcana-cards/src/aer/walking_ballista.rs` if you need a non-tap cost + counter manipulation pattern.

{actcost}

ACTIVATED EFFECT FN BINDING — your effect fn's signature is `fn(_: &GameState, ctx: &ActivationContext, reg: &CardRegistry) -> Vec<Effect>`. `ctx` carries `ctx.controller` (the activator), `ctx.source` (this creature's `ObjectId`), `ctx.targets` (the declared targets, same `TargetSelection` shape as triggered abilities — read via `ctx.targets.targets.first()` + a `TargetChoice` match), `ctx.x_value: Option<u32>` (for X-cost activations), `ctx.card_id` (the printed-form id), and `ctx.sacrificed: Vec<ObjectId>` (the permanents sacrificed to pay `sacrifice_other`, read via `script::power_of` / `toughness_of` / `mana_value_of(state, id)` and `script::was(state, id, &<filter>, ctx.controller)`). Targets are read EXACTLY the same way as the spell program.

{cat}

=== TARGET CARD ===
{spec}

BONES ARE AUTHORITATIVE AND COME ONLY FROM THE TARGET CARD SPEC ABOVE — not from the reference cards (those are for code structure only). Transcribe verbatim:
- `mana_cost`: exactly the spec's `Mana cost` string into `ManaCost::parse(\"…\")`.
- `colors`: exactly the colored pips of that cost; never add a color the cost lacks.
- `types`: exactly the spec's `Type line` (Creature → `TypeLine::CREATURE.into()`).
- power/toughness: exactly as in the spec; a printed `*` is `Some(PtValue::Star)` (`1+*` is `Some(PtValue::StarPlus(1))`), never a number in its place.

Then build ONE `ActivatedAbilityDef` per activated clause in the oracle text. The ability's `cost` field is built from the oracle's cost (e.g. `{{T}}: …` → `ActivationCost::tap_only()`; `{{2}}{{R}}: …` → `ActivationCost {{ mana_cost: ManaCost::parse(\"{{2}}{{R}}\").unwrap(), ..ActivationCost::default() }}`; `{{1}}, {{T}}: …` → `ActivationCost {{ mana_cost: ManaCost::parse(\"{{1}}\").unwrap(), tap: true, ..ActivationCost::default() }}`; `Sacrifice ~: …` → `ActivationCost {{ sacrifice: true, ..ActivationCost::default() }}`; `Pay 2 life: …` → `ActivationCost {{ life: 2, ..ActivationCost::default() }}`). If the effect genuinely cannot be expressed with any catalog variant, the effect fn returns `Vec::new()` with a `// GAP: <what is missing>` comment — never invent an `Effect` / `ActivationCost` field. Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
        actcost = ACTIVATION_COST_CATALOG,
        cat = effect_catalog("ctx"),
        FS_LLANOWAR_ELVES = FS_LLANOWAR_ELVES,
        FS_PRODIGAL_SORCERER = FS_PRODIGAL_SORCERER,
    )
}

/// Canonical catalog of `ActivationCost` shapes for the
/// ActivatedAbilityCreature prompt. Mirrors the trigger / target
/// catalogs in style — each line is a copy-pasteable construction
/// keyed to a recognisable oracle phrasing.
const ACTIVATION_COST_CATALOG: &str = r#"ACTIVATION COST CATALOG — `ActivatedAbilityDef.cost` is a `struct ActivationCost { mana_cost, tap, sacrifice, life, remove_self_counter, remove_loyalty_x, add_self_counter, discard_self, exile_self, min_self_counters, activation_condition, once_per_turn, sacrifice_other, sacrifice_other_count, tap_other, tap_other_count, crew, discard_other, discard_other_count, discard_hand, discard_random, exile_graveyard_other, exile_graveyard_count, cost_reduction }`. Build via struct literal with `..ActivationCost::default()` for unused fields. Map oracle costs to fields as follows:
- `{T}: …` (tap alone) → `ActivationCost::tap_only()`.
- `{N}: …` or `{R}: …` (mana only, no tap) → `ActivationCost { mana_cost: ManaCost::parse("{N}").unwrap(), ..ActivationCost::default() }`.
- `{N}, {T}: …` (mana + tap) → `ActivationCost { mana_cost: ManaCost::parse("{N}").unwrap(), tap: true, ..ActivationCost::default() }`.
- `Sacrifice ~: …` (sacrifice-self only) → `ActivationCost { sacrifice: true, ..ActivationCost::default() }`. The engine routes the sacrifice automatically as part of activation cost payment; read the sacrificed source's power/toughness with `script::last_known_power(state, ctx.source)` / `script::last_known_toughness(state, ctx.source)`.
- `{N}, Sacrifice ~: …` → mana_cost + sacrifice: true.
- `Sacrifice a creature: …` / `Sacrifice another creature: …` / `Sacrifice an artifact: …` / `Sacrifice two lands: …` (the sacrificed permanent is CHOSEN) → `sacrifice_other: Some(<filter>)`, with `sacrifice_other_count: N` for "Sacrifice N …". Do NOT use the bare `sacrifice: true` field for this — that one always sacrifices THIS card — and do not leave the cost out. Import `ObjectFilter` from `arcana_core::targets`. The filter says exactly what the cost's words say:
  - "a creature" → `ObjectFilter::creature()`; "an artifact"/"a land"/"an enchantment" → `ObjectFilter::permanent().with_types(TypeLine::ARTIFACT.into())` etc.; "a permanent" → `ObjectFilter::permanent()`; "a nonland permanent" → `ObjectFilter::permanent().without_types(TypeLine::LAND.into())`.
  - "a creature or artifact" → `ObjectFilter::permanent().with_types_any(TypeLine(TypeLine::CREATURE | TypeLine::ARTIFACT))`. (`types` asks for ALL of its bits: an artifact creature.)
  - "a Goblin"/"a Food"/"a Swamp" → `ObjectFilter::new().with_subtype_sym(goblin)` with `goblin` from `reg.interner_mut().intern("Goblin")`, and no CREATURE; "a Goblin creature" → `ObjectFilter::creature().with_subtype_sym(goblin)`; "an Orc or Goblin" → `.with_subtypes_any(vec![orc, goblin])`; "an Eldrazi Scion" → both subtypes.
  - "a green creature" → `.with_colors(ColorSet::green())`; "a token" → `.tokens_only()`; "a nontoken creature" → `.nontoken()`; "a legendary creature" → `.with_supertypes(SupertypeSet(SupertypeSet::LEGENDARY))`.
  - What no field joins ("a black or artifact creature", "a creature or Vehicle") → `ObjectFilter { custom: Some(black_or_artifact), ..ObjectFilter::creature() }` with a plain `fn black_or_artifact(o: &GameObject, state: &GameState) -> bool` that reads `state.compute_characteristics(o.id)`; it has no registry, so name a subtype with `arcana_core::types::seeded_subtype("Vehicle")`.
  - "ANOTHER creature"/"two OTHER creatures" → end the filter with `.excluding_source()`. "A creature" may pay with THIS card when it matches, so leave it off there.
  - "Sacrifice this creature and another creature: …" → `sacrifice: true` together with `sacrifice_other`.
  Not expressible, so GAP the whole ability, never a cheaper cost: "Sacrifice X …"/"any number of"/"up to"/"all", "with mana value X", permanents of two different descriptions in one cost ("a Swamp and a Forest").
  The engine offers one activation per choice of permanents you control and records their ids in `ctx.sacrificed: Vec<ObjectId>`, in the order paid. An effect that speaks of "the sacrificed creature" reads it there, as it last existed: `script::power_of(state, id)`, `script::toughness_of(state, id)`, `script::mana_value_of(state, id)`, and "if the sacrificed creature was a Human"/"was black"/"was legendary" → `script::was(state, id, &<filter>, ctx.controller)` (`&script::subtype_filter(reg, "Human")` for a subtype). `ctx.source` is never the sacrificed permanent here. Return `Vec::new()` when `ctx.sacrificed.first()` is `None`.
- `Tap an untapped [type] you control: …` (Springleaf Drum, "tap two untapped Wizards you control") → `ActivationCost { tap_other: Some(ObjectFilter { types: Some(TypeLine::CREATURE.into()), ..ObjectFilter::default() }), ..ActivationCost::default() }` (add `tap_other_count: 2` for "two"). The engine enumerates one activation per matching UNTAPPED permanent you control and taps it as the cost (THIS card can be the one unless the cost also has {T}; "tap ANOTHER untapped …" → `.excluding_source()` on the filter) — do NOT model this as an effect or GAP it.
- `Discard a card: …` / `Discard a [type] card: …` (a chosen card from your hand, NOT this card) → `ActivationCost { discard_other: Some(ObjectFilter::default()), ..ActivationCost::default() }`. Use `ObjectFilter::default()` for "a card"; add a `types`/`subtypes` filter for "a creature card" etc. The engine enumerates one activation per matching hand card.
- `Discard two cards: …` / `Discard N cards: …` → same as above plus `discard_other_count: 2` (or N): `ActivationCost { discard_other: Some(ObjectFilter::default()), discard_other_count: 2, ..ActivationCost::default() }`. The engine enumerates one activation per N-card combination; the ability is unactivatable with fewer than N matching cards in hand.
- `Discard your hand: …` (discard ALL cards in hand) → `ActivationCost { discard_hand: true, ..ActivationCost::default() }`. Deterministic — every card is discarded (an empty hand still pays the cost).
- `Pay N life: …` → `ActivationCost { life: N, ..ActivationCost::default() }`.
- `Remove a +1/+1 counter from ~: …` (Walking-Ballista-style) → `ActivationCost { remove_self_counter: Some((CounterKind::PlusOnePlusOne, 1)), ..ActivationCost::default() }`. For other counter kinds use the matching `CounterKind` variant.
- `Put a +1/+1 counter on ~ : …` (rare; mainly planeswalker loyalty +N) → `ActivationCost { add_self_counter: Some((CounterKind::PlusOnePlusOne, 1)), ..ActivationCost::default() }`. For planeswalkers use `CounterKind::Loyalty`.
- `{N}, Discard ~: …` (Channel / cycling from hand) → `ActivationCost { mana_cost: ..., discard_self: true, ..ActivationCost::default() }` PLUS `activation_zone: ActivationZone::Hand`.
- `cost_reduction: Option<ActivationCostReductionFn>` — intrinsic generic-mana reduction on this ability ("This ability costs {1} less to activate for each legendary creature you control" / Domain — e.g. Sokenzan's Channel, Etherium Pteramander): set `cost_reduction: Some(my_reduction_fn)` where `fn my_reduction_fn(state: &GameState, _source: ObjectId, controller: PlayerId, reg: &CardRegistry) -> u32` returns the generic mana to subtract (floored at 0; use `script::count_matching` / `script::domain`).
- `min_self_counters: Option<(CounterKind, u32)>` — PURE PRECONDITION (not a cost — counters are not removed; only legality is gated). The source must currently have at least `count` counters of `kind`. For a Class's "Level N" use `class_level: Some(N - 1)` instead, which asks for exactly that level. Do NOT use this for "remove N counters" oracle text (that is `remove_self_counter`, which both gates legality and consumes counters). Leave at `None` for activations with no counter precondition.

OTHER FIELDS on `ActivatedAbilityDef`:
- `text: String` — the oracle text of THIS ability only, e.g. `"{T}: Add {G}.".into()`.
- `target_requirements: Vec<TargetRequirement>` — empty for non-targeted; `vec![TargetRequirement::target_creature()]` for "target creature", `vec![TargetRequirement::any_target()]` for "any target" (creature OR player OR planeswalker — read via the THREE-arm match including the `TargetChoice::ObjectOrPlayer(ObjectOrPlayer::{Object,Player})` shape).
- `is_mana_ability: true` ONLY when the cost has no target AND the effect's ONLY result is `Effect::AddMana` (CR 605). Mana abilities skip the stack. For everything else (pingers, sac creatures, pump activations), `is_mana_ability: false`.
- `is_loyalty_ability: false` for creatures (loyalty is planeswalker-only).
- `activation_zone: ActivationZone::Battlefield` — the default for creature activated abilities. Use `ActivationZone::Hand` for cycling / channel / "you may activate from hand" specials. Use `ActivationZone::Graveyard` for graveyard-activated abilities ("{cost}: … Activate only from your graveyard." — unearth, embalm-style, or "{cost}, Exile ~ from your graveyard: …" patterns). All three variants exist; pick the zone the oracle says the ability is activated from.
- A CARD'S OWN ABILITY IN THE GRAVEYARD — "{cost}: Return this card from your graveyard to your hand." / "… to the battlefield tapped." is an ability the card has WHILE IT IS IN THE GRAVEYARD: `activation_zone: ActivationZone::Graveyard`, NEVER `Battlefield` or `Hand` (on the battlefield the card has nothing to activate), and the zone is never a GAP. The effect names the card itself: `Effect::ReturnFromGraveyardToHand { target: ctx.source }`, `Effect::ReturnFromGraveyardToBattlefield { target: ctx.source }`, or `Effect::ReturnFromGraveyardAs { target: ctx.source, .. }` for "tapped", "with a … counter on it" and "transformed" (`transformed: true`); NEVER `Effect::Reanimate` with a name filter, which offers every card of that name in every graveyard. What is paid from another zone is a cost field: "Discard two cards" → `discard_other` + `discard_other_count: 2`; "Exile an artifact card from your graveyard" → `exile_graveyard_other: Some(ObjectFilter::new().with_types(TypeLine::ARTIFACT.into()))`, "an instant or sorcery card" → `.with_types_any(TypeLine(TypeLine::INSTANT | TypeLine::SORCERY))`, "three artifact cards" → the same with `exile_graveyard_count: 3`; "Sacrifice two lands" → `sacrifice_other` + `sacrifice_other_count: 2`. Timing: "Activate only as a sorcery" → `is_instant_speed: false`. Every OTHER "Activate only …" keeps `is_instant_speed: true` and is `activation_condition: Some(my_condition)` in the cost, with `fn my_condition(state: &GameState, _source: ObjectId, you: PlayerId, reg: &CardRegistry) -> bool`: "only during your upkeep" → `state.active_player() == you && state.turn.step == Step::Upkeep` (`use arcana_core::turn::Step;` — sorcery timing is WRONG here, the upkeep is not a main phase); "only during your turn" → `state.active_player() == you`; "only if you attacked this turn" → `conditions::you_attacked_this_turn(state, you)`; Delirium → `conditions::delirium(state, you)`; "only if an opponent has three or more poison counters" → `conditions::an_opponent_has_poison(state, you, 3)`; "only if you control a Swamp" → `conditions::you_control_subtype(state, reg, you, "Swamp")`; "only if there are eight or more permanent cards in your graveyard" → `conditions::graveyard_matching_at_least(state, you, &ObjectFilter::permanent(), 8)`. A condition AND "only as a sorcery" → both. GAP the whole ability, never a looser one, when the cost or the condition has no field: "Exile ANOTHER creature card from your graveyard" (the exile cost cannot leave this card out), "Mill four cards" as a cost, "Sacrifice a Swamp and a Forest", "attached to target creature", "You skip your next turn".
- `is_instant_speed: true` for every non-mana activated ability whose text sets no timing restriction: its controller may activate it whenever they have priority (CR 602.2), in response and on any player's turn. Use `false` ONLY when the ability says "Activate only as a sorcery" (or "any time you could cast a sorcery") or is a sorcery-speed keyword (equip, fortify, level up, outlast, reconfigure, scavenge, embalm, eternalize, unearth, encore, craft, transmute, saddle, station, a Class level); keep that clause in `text`. Mana abilities are never gated whatever this flag says; loyalty abilities are always sorcery-speed and keep `false`. An ability with another timing restriction ("Activate only during your upkeep", "only during combat") keeps `false` and notes the gap in a comment.
- `face_gate: None` — single-face cards. (`Some(n)` is for MDFC back-face abilities.)
- `effect: <your_resolver_fn>` — the `ActivatedEffectFn` you author below.

CHAINING multiple activated abilities — chain `.with_activated_ability(...)` per ability:
```
reg.register(
    CardDefinition::new(name, chars)
        .with_activated_ability(ActivatedAbilityDef { /* first ability */ })
        .with_activated_ability(ActivatedAbilityDef { /* second ability */ })
)
```

Import the activated-ability primitives from `arcana_core::registry`:
```rust
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
```"#;

/// Per-card prompt block for AdventureCreature (CR 715). The card has
/// a creature main face AND an Adventure (instant/sorcery) face with
/// its own name + mana cost + text. Engine wiring already complete via
/// `.with_adventure(CardFace)`.
fn user_adventure_creature(card: &Card) -> String {
    format!(
        "Generate an ADVENTURE CARD (CR 715 — Adventurer): a creature card with a printed Adventure face (instant or sorcery). Engine wires via `.with_adventure(CardFace {{ name, characteristics, spell_ability: Some(...) }})` on the CardDefinition; the cast pipeline routes Adventure casts to the face's spell ability and exiles the card on resolution (CR 715.4); the owner may later cast it as a creature from exile.

REFERENCE — Bonecrusher Giant // Stomp ({{2}}{{R}} Giant 4/3 creature face + 'Stomp' {{1}}{{R}} instant face dealing 2 damage to any target). Shows the full `with_adventure` wiring with separate name/chars/spell_ability for the Adventure face:
```rust
{FS_BONECRUSHER_GIANT}
```

{cat}

=== TARGET CARD ===
{spec}

BONES — both faces:
- Creature face: `mana_cost`/`colors`/`types`/subtypes/power/toughness from the main type-line entry (the creature half).
- Adventure face: separate `name` (Scryfall lists the face name e.g. 'Stomp'), separate `mana_cost`, `types` (Instant or Sorcery), the subtype printed on the spec's `Other face` type line (`Adventure`, or `Omen`), and a `SpellAbilityDef` with the Adventure's effect.

Build via:
```rust
let main_chars = Characteristics {{ name, mana_cost: ..., colors: ..., types: TypeLine::CREATURE.into(), subtypes, power, toughness, ..Default::default() }};
let adv_chars = Characteristics {{ name: adv_name, mana_cost: ..., colors: ..., types: TypeLine::INSTANT.into() /* or SORCERY */, subtypes: SubtypeSet::from_names(reg.interner_mut(), [\"Adventure\"]), ..Default::default() }};
let adv_ability = SpellAbilityDef {{ text: \"…\".into(), target_requirements: vec![...], modal: None, effect: adv_resolve }};
let adventure = CardFace {{ name: adv_name, characteristics: adv_chars, spell_ability: Some(adv_ability) }};
reg.register(CardDefinition::new(name, main_chars).with_adventure(adventure))
```
If the Adventure's effect can't be expressed with any catalog variant, the spell-ability `effect` fn returns `Vec::new()` with `// GAP: <missing>` — never invent a variant. Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
        cat = effect_catalog("entry"),
        FS_BONECRUSHER_GIANT = FS_BONECRUSHER_GIANT,
    )
}

/// Per-card prompt block for ModalDfcCreature (CR 712.4). Two
/// first-class faces — either may be cast. Engine wiring exists via
/// `AlternateFace::Mdfc(CardFace)` and `with_mdfc_back`.
fn user_mdfc_creature(card: &Card) -> String {
    format!(
        "Generate a MODAL DOUBLE-FACED CARD (CR 712.4 / 717): two first-class faces, either castable for its own printed mana cost. Engine wires via `.with_mdfc_back(CardFace {{ name, characteristics, spell_ability }})` on CardDefinition.

For MVP: build the front (main) face fully — name, mana_cost, colors, types, subtypes, P/T, abilities — exactly as you'd build a normal creature/spell. Attach a back face via `with_mdfc_back`. If the back face is a land or a permanent type other than instant/sorcery, set `spell_ability: None`. If the back face is instant/sorcery, give it a SpellAbilityDef like a normal spell.

ENGINE STATUS — back-face resolution now works:
- A back face that is a PERMANENT (creature / land / planeswalker) resolves onto the battlefield with the BACK face's full characteristics (P/T, type line, colors, keywords; planeswalker backs enter with their printed `loyalty: Some(N)` as loyalty counters). Author the back `characteristics` completely, with the cost, colors, P/T and loyalty of the spec's `Other face` line. Land backs are played via the land drop (`PlayLand {{ mdfc_back: true }}`), non-land permanent backs are cast via `CastModifier::MdfcBack`.
- A back face that is an instant/sorcery resolves its `spell_ability` then goes to the graveyard, like a normal spell.
- The back face's own ACTIVATED abilities work via `face_gate: Some(1)` on each ActivatedAbilityDef (front-face activated abilities take `face_gate: Some(0)` or `None`).
- Back-face TRIGGERED abilities: put them on the one CardDefinition and gate each to the back face with `.with_trigger_face_gate(trigger_id, 1)` (an MDFC back resolves as a permanent showing face 1). Front-face triggers take `with_trigger_face_gate(id, 0)` or no gate if shared. Build both faces' static characteristics regardless.

{cat}

=== TARGET CARD ===
{spec}

Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
        cat = effect_catalog("entry"),
    )
}

/// Per-card prompt block for TransformCreature (CR 712). A
/// transforming DFC: cast the front face; a transform ability flips
/// it to the back face (a permanent). Engine wires the swap via
/// `with_transform_back(CardFace)` + `Effect::Transform`.
fn user_transform_creature(card: &Card) -> String {
    format!(
        "Generate a TRANSFORMING DOUBLE-FACED CARD (CR 712, layout \"transform\"). Unlike an MDFC you NEVER cast the back face — the card is cast as its FRONT face, and a transform ability later flips it to the BACK face (a permanent: usually a bigger creature, sometimes a planeswalker or land). Werewolves, Innistrad flip-walkers, etc.

ENGINE STATUS — transform primitives are in place:
- Build the FRONT face fully on the CardDefinition (name, mana_cost, colors, types, subtypes, P/T, abilities) exactly as a normal creature. The front-face name is the registered base name (Scryfall's combined \"Front // Back\" is split — register the FRONT name only).
- Declare the BACK face with `.with_transform_back(CardFace {{ name, characteristics, spell_ability: None }})`. The back `characteristics` is the full back-face sheet: name, type line (`TypeLine::CREATURE`/`PLANESWALKER`/etc.), colors, P/T (or, for a planeswalker back, `loyalty: Some(N)`), and any keywords — each exactly as the spec's `Other face` line gives it, never copied from the front face. `spell_ability` is always `None` (the back is a permanent face, never cast).
- TRANSFORM the permanent with `Effect::Transform {{ target }}`. This swaps the live characteristics to the back face (and, for a planeswalker back, seeds starting loyalty automatically). Calling it again swaps back to the front — so a werewolf's two triggers (front->back, back->front) both use `Effect::Transform`.
- FACE-GATE the directional triggers/abilities: an ability that should only be active on a particular face takes `face_gate: Some(0)` (front) or `Some(1)` (back) on its ActivatedAbilityDef. Triggered abilities that only exist on one face: author them and note the face in a comment.

DEFERRED engine debt (document as GAPs where they apply):
- FACE-GATED TRIGGERS: a transforming DFC's triggered abilities live on the one CardDefinition (shared across faces). Put BOTH faces' triggers on the def, and gate each to the face it belongs to with `.with_trigger_face_gate(trigger_id, face)` (face 0 = front, 1 = back). A front-only trigger → `with_trigger_face_gate(id, 0)`; a back-only trigger → `with_trigger_face_gate(id, 1)`. The engine fires a gated trigger only while the object shows that face. (Shared/both-face triggers need no gate.) Activated abilities use the per-ability `face_gate: Some(0|1)` field the same way.
- WEREWOLF / day-night transform conditions are now expressible via `intervening_if` (see the intervening-if section): \"if no spells were cast last turn, transform\" → on the front→back transform trigger set `intervening_if: Some(if_no_spells_last_turn)` where `fn if_no_spells_last_turn(s,_,_,_) -> bool {{ conditions::no_spells_cast_last_turn(s) }}`; \"if a player cast two or more spells last turn\" → `conditions::a_player_cast_two_or_more_last_turn(s)`. For day/night cards, `conditions::it_is_day` / `it_is_night`; introduce day/night with `Effect::SetDayNight {{ value: DayNight::Day }}`. Meld remains unmodeled (GAP it).

BUILD PATTERN:
```rust
let chars = Characteristics {{
    name, // FRONT name only
    mana_cost: ..., colors: ..., types: TypeLine::CREATURE.into(),
    power: Some(PtValue::Fixed(..)), toughness: Some(PtValue::Fixed(..)),
    ..Default::default()
}};
let back_name = reg.interner_mut().intern(\"Back Face Name\");
let back = CardFace {{
    name: back_name,
    characteristics: Characteristics {{
        name: back_name,
        colors: ...,
        types: TypeLine::CREATURE.into(), // or PLANESWALKER, with loyalty: Some(N)
        power: Some(PtValue::Fixed(..)), toughness: Some(PtValue::Fixed(..)),
        ..Default::default()
    }},
    spell_ability: None,
}};
reg.register(
    CardDefinition::new(name, chars)
        .with_transform_back(back)
        // transform trigger / activated ability whose effect emits Effect::Transform {{ target: ctx.source }}
)
```

{cat}

=== TARGET CARD ===
{spec}

Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
        cat = effect_catalog("ctx"),
    )
}

/// Per-card prompt block for Saga (CR 715). The card says that it enters
/// with a lore counter and what each chapter does. The counter each turn and
/// the sacrifice are the engine's.
fn user_saga(card: &Card) -> String {
    format!(
        "Generate a SAGA ENCHANTMENT (CR 715). A Saga is an Enchantment — Saga that enters with one lore counter (CR 715.3a) and gets another as its controller's precombat main phase begins (CR 715.3c). Chapter abilities I, II, III ... trigger as the N-th lore counter is reached (CR 715.2b), and the Saga is sacrificed once its last chapter ability has left the stack (CR 715.4).

WHAT THE CARD SAYS:
- `EntersWithSpec::Counters {{ kind: CounterKind::Lore, count: 1 }}` for the counter it enters with.
- One `TriggeredAbilityDef` per chapter with `TriggerCondition::CounterAdded {{ on: TriggerSelf::Source, kind: Some(CounterKind::Lore), chapter: Some(N) }}`, where N is the chapter number (1 for I, 2 for II, etc.). \"I, II — X\" is two of them with the same effect fn, chapters 1 and 2.
- The subtype `Saga`. Without it the engine does not treat the card as a Saga.

WHAT THE ENGINE DOES — author NEITHER of these:
- THE LORE COUNTER EACH TURN. It is a turn-based action, not a triggered ability (CR 505.4): the engine puts it on every Saga the active player controls. A trigger that adds one would tell the story twice as fast.
- THE SACRIFICE. The engine reads the final chapter number from your chapter triggers and sacrifices the Saga by a state-based action. An effect that sacrifices it would be a second one. If the last chapter turns the Saga into something else, it is not sacrificed.

BUILD PATTERN (rough sketch — fill in details from the card spec):
```rust
let saga_sub = reg.interner_mut().intern(\"Saga\");
let mut subtypes = SubtypeSet::default();
subtypes.0.insert(saga_sub);
let chars = Characteristics {{
    name, mana_cost: ..., colors: ...,
    types: TypeLine::ENCHANTMENT.into(),
    subtypes,
    ..Default::default()
}};
reg.register(
    CardDefinition::new(name, chars)
        .with_enters_with(EntersWithSpec::Counters {{
            kind: CounterKind::Lore, count: 1,
        }})
        .with_triggered_ability(TriggeredAbilityDef {{
            id: 1,
            trigger_condition: TriggerCondition::CounterAdded {{
                on: TriggerSelf::Source,
                kind: Some(CounterKind::Lore),
                chapter: Some(1),
            }},
            intervening_if: None,
            effect: chapter_i,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }})
        // ... one .with_triggered_ability per chapter, ids 2, 3, ...
)
```

{cat}

=== TARGET CARD ===
{spec}

Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
        cat = effect_catalog("trig"),
    )
}

/// Per-card prompt block for ClassEnchantment (CR 717). Enchantment
/// subtype Class; starts at level 1 (CR 717.3); level-up activations
/// add Level counters; per-level granted abilities are continuous
/// effects gated on the counter count.
fn user_class_enchantment(card: &Card) -> String {
    format!(
        "Generate a CLASS ENCHANTMENT (CR 717). A Class is an Enchantment — [type] Class that starts at level 1 (one Level counter on ETB), levels up via activated abilities '{{cost}}: Level N' (sorcery speed; requires you've already reached level N-1), and grants additional abilities at each level.

ENGINE STATUS — Class dispatch primitives:
- `CounterKind::Level` is in the engine.
- `EntersWithSpec::Counters {{ kind: CounterKind::Level, count: 1 }}` gives the starting level (CR 717.3).
- Each level-up is a SORCERY-SPEED activated ability: `ActivatedAbilityDef`'s `is_instant_speed: false` (Class levels are sorcery-speed by rule; an activated ability with no timing restriction is `true`). The activation cost is the printed mana cost; the resolver's effect is `Effect::AddCounters {{ target: ctx.source, kind: CounterKind::Level, count: 1 }}`.
- LEVEL GATE (CR 717.2a, \"Activate only if this Class is level N-1\"): set `cost.class_level = Some(N - 1)` on the Level-N activation. The engine offers it only while the Class is exactly that level. It changes nothing by itself (your effect does the +1 via `Effect::AddCounters`).
- PER-LEVEL STATIC ABILITIES are now expressible via install-on-level-up. A Class level never decreases, so a static that is true \"while at level N or above\" is equivalent to installing a continuous effect WHEN the Level-N activation resolves, with `Duration::WhileSourceOnBattlefield`. Give the Level-N activation its own effect fn (e.g. `level_up_to_2`) that returns BOTH the `Effect::AddCounters` (Level +1) AND an `Effect::InstallContinuousEffect {{ effect: <builder> }}`. Builders available:
  - \"Creatures you control get +P/+T\": `ContinuousEffect::anthem(ctx.source, ctx.controller, P, T, Duration::WhileSourceOnBattlefield)`.
  - \"Creatures you control have [keyword]\" (menace, trample, …): `ContinuousEffect::keyword_anthem(ctx.source, ctx.controller, KeywordAbility::Menace, Duration::WhileSourceOnBattlefield)`.
  A level-1 (base) static instead installs from an ETB trigger (the static is on as soon as the Class enters).
- PER-LEVEL TRIGGERED ABILITIES (\"Whenever …\" / \"At the beginning of …\" printed below a level bar): an ordinary `TriggeredAbilityDef`, followed by `.with_trigger_level(trigger_id, N)`. The Class has it from level N on; without the gate it would trigger from level 1. \"When this Class becomes level N, …\" is a trigger too, on `TriggerCondition::CounterAdded {{ on: TriggerSelf::Source, kind: Some(CounterKind::Level), chapter: Some(N) }}`, with its targets in its own `target_requirements` and no gate; do NOT put its effect or its targets on the Level-N activation.
- STILL DEFERRED engine debt: per-level abilities that are NEITHER triggered NOR a P/T or keyword anthem (e.g. \"you may play lands from your graveyard\", \"spells you cast cost less\", replacement effects). Document those as `// GAP: per-level granted ability deferred (continuous-effect engine subsystem)` in the doc comment.

BUILD PATTERN:
```rust
let class_sub = reg.interner_mut().intern(\"Class\");
let mut subtypes = SubtypeSet::default();
subtypes.0.insert(class_sub);
// Add any class type subtype (e.g. \"Wizard\") similarly.
let chars = Characteristics {{
    name, mana_cost: ..., colors: ...,
    types: TypeLine::ENCHANTMENT.into(),
    subtypes,
    ..Default::default()
}};
reg.register(
    CardDefinition::new(name, chars)
        .with_enters_with(EntersWithSpec::Counters {{
            kind: CounterKind::Level, count: 1,
        }})
        .with_activated_ability(ActivatedAbilityDef {{
            text: \"{{2}}{{R}}: Level 2.\".into(),
            cost: ActivationCost {{
                mana_cost: ManaCost::parse(\"{{2}}{{R}}\").unwrap(),
                // CR 717.2a — Level 2 is gained from level 1.
                class_level: Some(1),
                ..ActivationCost::default()
            }},
            target_requirements: vec![],
            is_mana_ability: false,
            is_loyalty_ability: false,
            activation_zone: ActivationZone::Battlefield,
            is_instant_speed: false,
            face_gate: None,
            effect: level_up_to_2,
        }})
        .with_activated_ability(ActivatedAbilityDef {{
            text: \"{{4}}{{R}}: Level 3.\".into(),
            cost: ActivationCost {{
                mana_cost: ManaCost::parse(\"{{4}}{{R}}\").unwrap(),
                // Level 3 is gained from level 2.
                class_level: Some(2),
                ..ActivationCost::default()
            }},
            target_requirements: vec![],
            is_mana_ability: false,
            is_loyalty_ability: false,
            activation_zone: ActivationZone::Battlefield,
            is_instant_speed: false,
            face_gate: None,
            effect: level_up_to_3,
        }})
        // ... one .with_activated_ability per printed level-up.
        // Apply `class_level: Some(N - 1)` for the Level-N activation.
)

// Level-2 effect fn: bump the counter AND install the level-2 static.
// Example for \"Level 2 — Creatures you control have menace\":
fn level_up_to_2(_s: &GameState, ctx: &ActivationContext, _r: &CardRegistry) -> Vec<Effect> {{
    vec![
        Effect::AddCounters {{ target: ctx.source, kind: CounterKind::Level, count: 1 }},
        Effect::InstallContinuousEffect {{
            effect: ContinuousEffect::keyword_anthem(
                ctx.source, ctx.controller,
                KeywordAbility::Menace, Duration::WhileSourceOnBattlefield),
        }},
    ]
}}
```

Per-level statics that are a P/T anthem or keyword anthem are modeled via install-on-level-up (above). Other per-level abilities remain continuous-effect engine debt; document those as GAP comments. The activation cost AND the level precondition are always modeled faithfully.

{cat}

=== TARGET CARD ===
{spec}

Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
        cat = effect_catalog("ctx"),
    )
}

/// Per-card prompt block for Battle (MOM mechanic). Battle is a
/// permanent type; battles enter with defense counters and are
/// "attacked" by their owner's opponents (planeswalker-style).
/// Defeat transforms the battle into its back face.
fn user_battle(card: &Card) -> String {
    format!(
        "Generate a BATTLE PERMANENT (MOM mechanic, CR 309). A Battle is a non-creature permanent with the Battle type (and typically a subtype like Siege) that enters with defense counters; opponents may attack it as a planeswalker-style defender; when its defense counters reach zero it transforms into a creature face the controller controls.

ENGINE STATUS — Battle combat now works:
- `TypeLine::BATTLE` is a permanent type; `CounterKind::Defense` exists.
- `EntersWithSpec::Counters {{ kind: CounterKind::Defense, count: N }}` gives the starting defense counters.
- A battle is ATTACKABLE: legal_actions offers it as a planeswalker-style defender (an opponent's battle can be attacked). Combat damage to a battle removes that many defense counters (CR 310.8) — not creature-style marked damage.
- DEFEAT is a state-based action (CR 704.5t): when a battle reaches 0 defense counters it is put into the graveyard automatically. You do NOT author a self-sacrifice for this.
- ETB / attack / 'when defeated' triggers are authored as usual with `TriggeredAbilityDef`.

DEFERRED engine debt (document as GAPs):
- 'When defeated, exile and cast the back face transformed' (CR 310.11) is NOT modeled — the battle just goes to the graveyard. If the card has a meaningful back face, author it via `.with_transform_back(CardFace {{ ... }})` (the transform machinery exists) and emit `// GAP: defeat→cast-back-face not auto-wired` for the on-defeat cast.
- The Siege protector-designation rule (choose an opponent to protect it) is simplified: any opponent's battle is attackable.

BUILD PATTERN:
```rust
let siege_sub = reg.interner_mut().intern(\"Siege\");
let mut subtypes = SubtypeSet::default();
subtypes.0.insert(siege_sub);
let chars = Characteristics {{
    name, mana_cost: ..., colors: ...,
    types: TypeLine::BATTLE.into(),
    subtypes,
    ..Default::default()
}};
reg.register(
    CardDefinition::new(name, chars)
        .with_enters_with(EntersWithSpec::Counters {{
            kind: CounterKind::Defense, count: N, // the spec's `Defense` value
        }})
        // Any printed ETB or other triggers authored as usual.
)
```

{cat}

=== TARGET CARD ===
{spec}

Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
        cat = effect_catalog("entry"),
    )
}

/// Per-card prompt block for TriggeredEnchantment (Wave 1). A
/// non-Aura enchantment whose printed text is triggered abilities —
/// structurally identical to a triggered creature minus the P/T.
fn user_triggered_enchantment(card: &Card) -> String {
    format!(
        "Generate an ENCHANTMENT WITH TRIGGERED ABILITIES — a non-Aura enchantment `CardDefinition` carrying one `TriggeredAbilityDef` per trigger clause, plus a free `effect` fn (referenced as a fn pointer) for each. An enchantment's triggered ability is wired EXACTLY like a creature's (same `TriggeredAbilityDef`, same effect-fn signature) — only the characteristics differ: `types: TypeLine::ENCHANTMENT.into()` and NO power/toughness.

REFERENCE — Underworld Dreams ({{B}}{{B}}{{B}} enchantment, 'Whenever an opponent draws a card, ~ deals 1 damage to them' — the enchantment bones + a `CardDrawn` trigger. NOTE: this hand-written seed reads the drawing player off `trig.trigger_event`; in YOUR file prefer the typed `trig.*` accessors and NEVER invent a `GameEvent` variant — if no accessor fits, for 'that player' on an opponent-constrained trigger use `script::opponents(state, trig.controller).first().copied()` as the documented 2-player read):
```rust
{FS_UNDERWORLD_DREAMS}
```

REFERENCE — Glorious Anthem ({{1}}{{W}}{{W}} enchantment, 'Creatures you control get +1/+1' — shows the `.with_static(vec![ContinuousEffect::filtered_pump(NULL_OBJECT_ID, ...)])` idiom. Use it ONLY when one line of the target's text is a printed static alongside the trigger; a pure-trigger enchantment doesn't need it):
```rust
{FS_GLORIOUS_ANTHEM}
```

REFERENCE — Angelic Chorus ({{3}}{{W}}{{W}} enchantment, 'Whenever a creature you control enters, you gain life equal to its toughness' — a FILTERED `ZoneChange` trigger over OTHER objects entering, plus a dynamic amount read at resolution via `trig.entering_object()` + `script::toughness_of`. Adopt this pattern for any 'whenever a [filtered permanent] enters/dies/...' enchantment trigger):
```rust
{FS_ANGELIC_CHORUS}
```

REFERENCE — Phyrexian Tyranny ({{U}}{{B}}{{R}} enchantment, 'Whenever a player draws a card, that player loses 2 life unless they pay {{2}}' — an any-player `CardDrawn` trigger where 'that player' is read off the firing `GameEvent::DrawCard`, wrapped in `Effect::OptionalPayment` with the unless-pays polarity. Adopt this for 'whenever a player/each player does X, that player...' triggers):
```rust
{FS_PHYREXIAN_TYRANNY}
```

{trigcat}

{paccess}

BINDING — your effect fn's signature is `fn(_: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect>` (see the references). The EFFECT CATALOG and CARD SCRIPTING sections below are shared with the other generators; YOUR binding is `trig` — it carries `trig.controller` (the enchantment's controller — use for 'you'), `trig.source` (this enchantment's `ObjectId`), `trig.targets` (declared targets), and the typed accessors listed just above.

{cat}

WORKED EFFECT FN — the trigger effect fn combining the catalog and the script prelude:
```rust
{worked}
```

=== TARGET CARD ===
{spec}

BONES ARE AUTHORITATIVE AND COME ONLY FROM THE TARGET CARD SPEC ABOVE — not from the reference cards (those are for code structure only). Transcribe verbatim, never infer from the card's name:
- `mana_cost`: the spec's `Mana cost` string EXACTLY into `ManaCost::parse(\"…\")`.
- `colors`: exactly the colored pips of that cost (combine with `|`); never add a color the cost lacks.
- `types`: exactly the spec's `Type line` (Enchantment → `TypeLine::ENCHANTMENT.into()`). Enchantments have NO power/toughness — leave both to `..Default::default()`.
- subtypes: any words after the `—` in the type line are interned subtypes (`let s = reg.interner_mut().intern(\"…\");` then insert into a `SubtypeSet`). Most plain enchantments have none.

Then build ONE `TriggeredAbilityDef` per trigger clause (ids 1, 2, … in printed order) whose `trigger_condition` matches the oracle's trigger and whose `effect` fn returns the `Effect`s for what follows it. If an effect genuinely cannot be expressed with any catalog variant, the effect fn returns `Vec::new()` with a `// GAP: <what is missing>` comment — never invent an `Effect` / `TriggerCondition` / `GameEvent` variant or a field not shown. Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
        trigcat = TRIGGER_CONDITION_CATALOG,
        paccess = TRIGGER_PENDING_ACCESSORS,
        cat = effect_catalog("trig"),
        worked = WORKED_TRIGGER_FN,
        FS_UNDERWORLD_DREAMS = FS_UNDERWORLD_DREAMS,
        FS_ANGELIC_CHORUS = FS_ANGELIC_CHORUS,
        FS_PHYREXIAN_TYRANNY = FS_PHYREXIAN_TYRANNY,
        FS_GLORIOUS_ANTHEM = FS_GLORIOUS_ANTHEM,
    )
}

/// Per-card prompt block for ActivatedArtifact (Wave 1). A
/// non-creature, non-Equipment artifact whose text is activated
/// abilities (mana rocks, utility activations), optionally plus a
/// triggered ability.
fn user_activated_artifact(card: &Card) -> String {
    format!(
        "Generate a NON-CREATURE ARTIFACT — a `CardDefinition` carrying any combination of activated abilities (`.with_activated_ability`), triggered abilities (`.with_triggered_ability`), and printed static abilities (`.with_static(vec![...])`). An artifact's abilities are wired EXACTLY like a creature's — only the characteristics differ: `types: TypeLine::ARTIFACT.into()`, usually `colors: ColorSet::new()` (colorless), and NO power/toughness.

REFERENCE — Mind Stone ({{2}} artifact, '{{T}}: Add {{C}}.' + '{{1}}, {{T}}, Sacrifice Mind Stone: Draw a card.' — the mana-rock archetype: a tap-only `is_mana_ability: true` colorless-mana ability CHAINED with a second utility activation whose cost combines mana + tap + sacrifice on one `ActivationCost`):
```rust
{FS_MIND_STONE}
```

{actcost}

ACTIVATED EFFECT FN BINDING — your effect fn's signature is `fn(_: &GameState, ctx: &ActivationContext, reg: &CardRegistry) -> Vec<Effect>`. `ctx` carries `ctx.controller` (the activator), `ctx.source` (this artifact's `ObjectId`), `ctx.targets` (the declared targets — read via `ctx.targets.targets.first()` + a `TargetChoice` match), `ctx.x_value: Option<u32>` (for X-cost activations), `ctx.card_id`, and `ctx.sacrificed: Vec<ObjectId>` (permanents sacrificed to pay `sacrifice_other`, read via `script::last_known_power` / `script::last_known_toughness`). Targets are read EXACTLY the same way as the spell program.

MANA ROCKS — '{{T}}: Add {{C}}' / 'Add {{G}}' etc. is a mana ability: `cost: ActivationCost::tap_only()`, `is_mana_ability: true`, effect `Effect::AddMana {{ player: ctx.controller, mana: vec![ManaUnit::plain(ManaColor::Colorless, ctx.source)] }}` (one `ManaUnit::plain(color, ctx.source)` per pip — `{{C}}{{C}}` is two units). For 'Add one mana of any color' or 'Add {{U}} or {{B}}': author ONE mana ability PER color, each `{{T}}: Add {{X}}.` — choosing which ability to activate IS the color choice (for any-color, five abilities, one per WUBRG color).

IF THE TEXT ALSO HAS A TRIGGERED ABILITY (\"Whenever …\", \"At the beginning of …\"), add a `TriggeredAbilityDef` exactly as the trigger catalog below describes — its effect fn binding is `trig: &PendingTrigger` (NOT `ctx`); chain `.with_triggered_ability(…)` alongside the `.with_activated_ability(…)` calls.

IF THE TEXT HAS A PRINTED STATIC ABILITY (cost modifier, flash grant, spell-cast limit, untap restriction, anthem/pump, max hand size, play from top of library): chain `.with_static(vec![...])` using `arcana_core::objects::NULL_OBJECT_ID` as the source and `Duration::WhileSourceOnBattlefield` with source-live `ContinuousEffect` builders (`filtered_pump`, `filtered_keyword`, `filtered_dont_untap`, `untap_cap`, `spell_cost_modifier`, `ability_cost_modifier`, `cast_as_though_flash`, `spell_cast_limit`, `max_hand_size`, `play_from_top_of_library`, `attack_tax`, etc. — never fixed-player `anthem`/`keyword_anthem`). For printed replacement statics (counter doubling, opponents enter tapped, etc.), chain `.with_replacement(ReplacementEffect {{ source: NULL_OBJECT_ID, id: 0, ..., duration: ReplacementDuration::WhileSourceOnBattlefield, state_gate: None }})` (or `.with_replacements(vec![...])`) directly on `CardDefinition`.

{trigcat}

{cat}

=== TARGET CARD ===
{spec}

BONES ARE AUTHORITATIVE AND COME ONLY FROM THE TARGET CARD SPEC ABOVE — not from the reference cards (those are for code structure only). Transcribe verbatim:
- `mana_cost`: exactly the spec's `Mana cost` string into `ManaCost::parse(\"…\")`.
- `colors`: exactly the colored pips of that cost — most artifacts have none → `ColorSet::new()`; never add a color the cost lacks.
- `types`: exactly the spec's `Type line` (Artifact → `TypeLine::ARTIFACT.into()`). NO power/toughness — leave both to `..Default::default()`.
- subtypes: any words after the `—` are interned subtypes inserted into a `SubtypeSet`.

Then build ONE `ActivatedAbilityDef` per activated clause (cost per the ACTIVATION COST CATALOG; `is_mana_ability: true` ONLY for pure add-mana abilities) and, if present, the triggered ability. If an effect genuinely cannot be expressed with any catalog variant, the effect fn returns `Vec::new()` with a `// GAP: <what is missing>` comment — never invent an `Effect` / `ActivationCost` field. Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
        actcost = ACTIVATION_COST_CATALOG,
        trigcat = TRIGGER_CONDITION_CATALOG,
        cat = effect_catalog("ctx"),
        FS_MIND_STONE = FS_MIND_STONE,
    )
}

/// Per-card prompt block for UtilityLand (Wave 1). A nonbasic land:
/// mana abilities (color choices = one ability per color),
/// enters-tapped, at most one extra simple activated ability.
fn user_utility_land(card: &Card) -> String {
    format!(
        "Generate a NONBASIC LAND — a `CardDefinition` whose characteristics have `mana_cost: None`, `colors: ColorSet::new()`, `types: TypeLine::LAND.into()`, and whose abilities are `ActivatedAbilityDef`s exactly like a creature's. Lands are PLAYED, not cast — there is NO `SpellAbilityDef` and NO mana cost; the engine's land-drop path keys purely on the LAND type.

REFERENCE — Rogue's Passage (land, '{{T}}: Add {{C}}.' + '{{4}}, {{T}}: Target creature can't be blocked this turn.' — the utility-land archetype: a colorless mana ability chained with one targeted utility activation):
```rust
{FS_ROGUES_PASSAGE}
```

REFERENCE — Dimir Guildgate (land — Gate, 'enters tapped' + '{{T}}: Add {{U}} or {{B}}.' — the tapland archetype: `EntersWithSpec::Tapped` plus a two-color mana CHOICE modeled as TWO separate mana abilities, one per color):
```rust
{FS_DIMIR_GUILDGATE}
```

LAND RULES — apply these exactly:
- '[This land] enters the battlefield tapped.' / 'enters tapped.' → chain `.with_enters_with(EntersWithSpec::Tapped)` (import `EntersWithSpec` from `arcana_core::registry`). Do NOT author a trigger for it.
- Conditional enters-tapped lands (all supported via `.with_enters_with(...)` — do NOT GAP these):
  - Check-lands ('enters tapped unless you control a [Plains or Mountain]'): `EntersWithSpec::TappedUnlessControl {{ filter: ObjectFilter::permanent().with_subtypes_any(vec![plains, mountain]) }}` (intern subtypes in `register()`).
  - Fast-lands ('unless you control two or fewer other lands') / slow-lands ('two or more other lands'): `EntersWithSpec::TappedUnlessControlCount {{ filter: ObjectFilter::permanent().with_types(TypeLine::LAND.into()), min: 0, max: 2 }}` (or `min: 2, max: u32::MAX` for slow-lands).
  - Shock-lands ('you may pay 2 life; if you don't, enters tapped'): `EntersWithSpec::TappedUnlessPayLife {{ life: 2 }}`.
  - Reveal-lands ('you may reveal a [filter] card from your hand; if you don't, enters tapped'): `EntersWithSpec::TappedUnlessReveal {{ filter }}`.
  - Life-threshold lands ('unless a player has 13 or less life'): `EntersWithSpec::TappedUnlessAnyPlayerLifeAtMost {{ life: 13 }}`.
- '{{T}}: Add {{G}}.' → one mana ability (`ActivationCost::tap_only()`, `is_mana_ability: true`, `Effect::AddMana` with `ManaUnit::plain(ManaColor::Green, ctx.source)`).
- '{{T}}: Add {{U}} or {{B}}.' → TWO mana abilities, '{{T}}: Add {{U}}.' and '{{T}}: Add {{B}}.' — choosing which to activate IS the color choice (the Dimir Guildgate reference). 'Add one mana of any color' → FIVE mana abilities, one per WUBRG color.
- '{{T}}: Add {{C}}{{C}}.' → ONE ability whose effect has two `ManaUnit::plain(ManaColor::Colorless, ctx.source)` entries in the `mana` vec.
- Conditional / restricted mana ('Spend this mana only to cast creature spells', '~ doesn't untap', 'Add {{B}} for each Swamp') — spend restrictions are NOT expressible: emit the plain mana ability and add `// GAP: <restriction>`.
- One or more utility activations (the Rogue's Passage shape) are wired per the ACTIVATION COST CATALOG below, `is_mana_ability: false`.
- Triggered abilities on lands (e.g. 'When ~ enters, scry 1 / surveil 1 / exile target player's graveyard'): chain `.with_triggered_ability(TriggeredAbilityDef {{ id: 1, trigger_condition: TriggerCondition::SelfEntersBattlefield, intervening_if: None, effect: etb_fn, trigger_zones: vec![Zone::Battlefield], frequency: TriggerFrequency::EachTime, target_requirements: vec![] }})` where `etb_fn` takes `trig: &PendingTrigger` (NOT `ctx`).
- Printed static abilities on lands (e.g. Urborg, Tomb of Yawgmoth): chain `.with_static(vec![ContinuousEffect::filtered_add_subtypes(arcana_core::objects::NULL_OBJECT_ID, ...)])`.

{actcost}

ACTIVATED EFFECT FN BINDING — your effect fn's signature is `fn(_: &GameState, ctx: &ActivationContext, reg: &CardRegistry) -> Vec<Effect>`. `ctx` carries `ctx.controller`, `ctx.source` (this land's `ObjectId`), `ctx.targets` (read via `ctx.targets.targets.first()` + a `TargetChoice` match), `ctx.x_value`, and `ctx.sacrificed: Vec<ObjectId>` (permanents sacrificed to pay `sacrifice_other`, read via `script::last_known_power` / `script::last_known_toughness`).

{cat}

=== TARGET CARD ===
{spec}

BONES ARE AUTHORITATIVE AND COME ONLY FROM THE TARGET CARD SPEC ABOVE — not from the reference cards (those are for code structure only). Transcribe verbatim:
- LANDS HAVE NO MANA COST: the spec has no `Mana cost` line — set `mana_cost: None` and `colors: ColorSet::new()`. (A land is colorless regardless of what colors of mana it produces.)
- `types`: exactly the spec's `Type line` (`TypeLine::LAND.into()`; a 'Legendary Land' adds `supertypes: SupertypeSet(SupertypeSet::LEGENDARY)`). NO power/toughness.
- subtypes: words after the `—` (Gate, Desert, Cave, Lair, …) are interned and inserted into a `SubtypeSet`. Basic-land TYPE words (Plains/Island/Swamp/Mountain/Forest) on a nonbasic land are subtypes too — intern them the same way.

Then wire each printed line per the LAND RULES above. If an effect genuinely cannot be expressed with any catalog variant, the effect fn returns `Vec::new()` with a `// GAP: <what is missing>` comment — never invent an `Effect` / `ActivationCost` field / `EntersWithSpec` variant. Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
        actcost = ACTIVATION_COST_CATALOG,
        cat = effect_catalog("ctx"),
        FS_ROGUES_PASSAGE = FS_ROGUES_PASSAGE,
        FS_DIMIR_GUILDGATE = FS_DIMIR_GUILDGATE,
    )
}

/// Per-card prompt block for Equipment (Wave 1). `with_equip(cost)`
/// + `.with_static(vec![ContinuousEffect::attached_* ...])`.
fn user_equipment(card: &Card) -> String {
    format!(
        "Generate an EQUIPMENT ARTIFACT (CR 702.6) — an artifact — Equipment `CardDefinition` built from two pieces:
1. `.with_equip(ManaCost::parse(\"{{N}}\").expect(\"valid cost\"))` — synthesizes the canonical 'Equip {{N}}' activated ability (sorcery speed, target creature you control, attach on resolution). NEVER author the Equip activation by hand; the builder is the only path that wires attachment correctly.
2. The 'Equipped creature gets +P/+T / has ...' static: chain `.with_static(vec![ContinuousEffect::attached_pt(arcana_core::objects::NULL_OBJECT_ID, P, T, Duration::WhileSourceOnBattlefield), ...])` directly on `CardDefinition`. The engine repoints `NULL_OBJECT_ID` to the Equipment on entry before SBAs (no ETB trigger needed, active immediately on entry), and the layer system dereferences `attached_to` dynamically so every grant follows re-equips and expires when the Equipment leaves.

REFERENCE — Bonesplitter ({{1}} artifact — Equipment, 'Equipped creature gets +2/+0. Equip {{1}}' — the COMPLETE `.with_equip(...)` + `.with_static(vec![...])` pattern; mirror it with only the numbers / builders / cost changed):
```rust
{FS_BONESPLITTER}
```

EXPRESSIBLE vs GAP — pass `arcana_core::objects::NULL_OBJECT_ID` as the source and `Duration::WhileSourceOnBattlefield` inside `.with_static(vec![...])` (import `NULL_OBJECT_ID` from `arcana_core::objects`, `ContinuousEffect, Duration` from `arcana_core::layers`):
- 'Equipped creature gets +P/+T.' → `ContinuousEffect::attached_pt(NULL_OBJECT_ID, P, T, Duration::WhileSourceOnBattlefield)`. Negative values are fine ('gets -1/-0' → `attached_pt(NULL_OBJECT_ID, -1, 0, …)`).
- 'Equipped creature is a [subtype] in addition to its other types.' → `ContinuousEffect::attached_subtypes(NULL_OBJECT_ID, subs, Duration::WhileSourceOnBattlefield)` where `subs` is built in `register()` via `SubtypeSet::from_names(reg.interner_mut(), [\"Bird\"])`.
- '… and is [color] in addition to its other colors.' → `ContinuousEffect::attached_colors(NULL_OBJECT_ID, ColorSet::white(), Duration::WhileSourceOnBattlefield)`.
- With NO 'in addition' ('Equipped creature is a black Zombie') the creature types and the color are SET, not added (CR 205.1a, 105.3) → `ContinuousEffect::attached_set_creature_types(NULL_OBJECT_ID, subs, Duration::WhileSourceOnBattlefield)` and `ContinuousEffect::attached_set_colors(NULL_OBJECT_ID, ColorSet::black(), Duration::WhileSourceOnBattlefield)`.
- 'Equipped creature is an artifact in addition to its other types.' → `ContinuousEffect::attached_types(NULL_OBJECT_ID, TypeLine::ARTIFACT.into(), Duration::WhileSourceOnBattlefield)`.
- 'Equipped creature is every creature type.' → `ContinuousEffect::attached_every_creature_type(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield)` (changeling templating — tribal filters see it).
- One-shot targeted builders (for resolved triggered/activated effects via `Effect::InstallContinuousEffect`, not printed statics): 'Target permanent becomes legendary in addition to its other supertypes.' → `ContinuousEffect::add_supertypes(0, target_id, SupertypeSet::new().with(SupertypeSet::LEGENDARY), <Duration>)`; 'Target creature becomes a [subtype] in addition to its other types.' → `ContinuousEffect::add_subtypes(0, target_id, subs, <Duration>)` (build `subs` via `reg.interner().lookup(...)`); 'Target creature becomes a [creature type]' with NO 'in addition' (Omnibian's Frog) SETS its creature types (CR 205.1a) → `ContinuousEffect::set_creature_types(0, target_id, subs, <Duration>)`.
- 'Equipped creature loses [keyword].' → `ContinuousEffect::attached_loses_keyword(NULL_OBJECT_ID, KeywordAbility::Flying, Duration::WhileSourceOnBattlefield)`.
- 'Equipped creature gets +1/+1 for each [thing].' → `ContinuousEffect::attached_pt_dynamic(NULL_OBJECT_ID, compute_fn, Duration::WhileSourceOnBattlefield)` where `compute_fn` is a module-level `fn(&GameState, ObjectId) -> (i32, i32)` receiving the EQUIPMENT's live id (read its controller via `state.objects.get(source)`, count whatever the card names, return the `(power, toughness)` delta — re-evaluated automatically as the board changes). For filterable board counts prefer `ContinuousEffect::attached_pt_per_match(NULL_OBJECT_ID, <ObjectFilter>, per_p, per_t, Duration::WhileSourceOnBattlefield)`.
- 'Equipped creature gets +P/+T and has [keyword].' → put ALL matching builders in the same `.with_static(vec![...])` call: `ContinuousEffect::attached_pt(NULL_OBJECT_ID, P, T, Duration::WhileSourceOnBattlefield)` and `ContinuousEffect::attached_keyword(NULL_OBJECT_ID, KeywordAbility::Flying, Duration::WhileSourceOnBattlefield)` (one per keyword for 'has flying and vigilance'). `attached_keyword` follows the attachment dynamically exactly like `attached_pt` — also use it alone when the Equipment grants only a keyword with no P/T. Do NOT use `ContinuousEffect::grant_keyword` (fixed target id). Only `KeywordAbility` variants demonstrated in this prompt are valid.
- 'Equipped creature has \"[triggered ability]\".' → `ContinuousEffect::attached_grant_triggered(NULL_OBJECT_ID, <TriggeredAbilityDef with id in GRANTED_TRIGGER_ID_BASE range>, Duration::WhileSourceOnBattlefield)`.
- 'Equipped creature has \"[cost]: [effect]\".' → `ContinuousEffect::attached_activated(NULL_OBJECT_ID, <ActivatedAbilityDef>, Duration::WhileSourceOnBattlefield)`.
- Triggered riders ('When ~ enters, create a [token], then attach this Equipment to it' — Job Select / Living Weapon / For Mirrodin! → `Effect::CreateTokenAndAttach {{ controller: trig.controller, token: ..., attachment: trig.source }}`; 'When ~ enters, attach it to target creature you control', 'Whenever equipped creature deals combat damage …') → chain `.with_triggered_ability(...)` normally if its condition exists in the engine; otherwise GAP it. 'Whenever equipped creature deals combat damage to a player' exists: `trigger_condition: TriggerCondition::AttachedCreatureDoes {{ condition: Box::new(TriggerCondition::DamageDealt {{ source_filter: ObjectFilter::this_object(), target_filter: TargetFilter::Player, combat_only: true }}) }}` (inside the wrapper `this_object()` is the equipped creature).
- Equip cost: exactly the printed 'Equip {{N}}' mana cost. ('Equip — Sacrifice a creature' and other non-mana equip costs are NOT expressible — GAP the whole equip line and do not call `with_equip`.)

IMPORTS — `ContinuousEffect, Duration` from `arcana_core::layers`; `Characteristics, NULL_OBJECT_ID` from `arcana_core::objects`; `CardDefinition, CardRegistry` from `arcana_core::registry`.

=== TARGET CARD ===
{spec}

BONES ARE AUTHORITATIVE AND COME ONLY FROM THE TARGET CARD SPEC ABOVE — not from the reference card. Transcribe verbatim:
- `mana_cost`: exactly the spec's `Mana cost` string into `ManaCost::parse(\"…\")`.
- `colors`: exactly the colored pips of that cost — most Equipment is colorless → `ColorSet::new()`.
- `types`: `TypeLine::ARTIFACT.into()`; subtypes: intern \"Equipment\" (plus any other listed subtype) into a `SubtypeSet`. NO power/toughness.

Then chain `.with_equip(<printed equip cost>)` + `.with_static(vec![...])` per the rules above (no ETB trigger for printed statics). If the static genuinely cannot be expressed, omit `.with_static` and document `// GAP: <what is missing>` — never invent a `ContinuousEffect` builder or an `Effect` variant. Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
        FS_BONESPLITTER = FS_BONESPLITTER,
    )
}

/// Per-card prompt block for StaticEnchantment (Wave 1). Uses
/// `.with_static(vec![...])` and `.with_replacement(...)` /
/// `.with_replacements(vec![...])` with `NULL_OBJECT_ID` for printed static
/// continuous and replacement effects.
fn user_static_enchantment(card: &Card) -> String {
    format!(
        "Generate a STATIC ENCHANTMENT — an enchantment whose single line of text is a static continuous ability ('Creatures you control get +1/+1', 'Creatures you control have flying', 'Each land is a Swamp in addition to its other land types') or a static replacement effect ('If you would gain life, you gain twice that much instead').
- For PRINTED STATIC CONTINUOUS EFFECTS (all `ContinuousEffect::*` builders below): chain `.with_static(vec![...])` directly on `CardDefinition`, passing `arcana_core::objects::NULL_OBJECT_ID` as the source and `Duration::WhileSourceOnBattlefield`. The engine repoints the source on entry before SBAs and reads the source's *current* controller live — so there is NO ETB trigger on the stack and control changes work correctly. NEVER use an ETB `InstallContinuousEffect` trigger for a printed static, and NEVER use `ContinuousEffect::anthem` / `ContinuousEffect::keyword_anthem` (those hardcode a fixed `PlayerId`).
- For PRINTED REPLACEMENT STATICS (`ReplacementEffect` — counter/token/mana/life doubling, damage doubling/prevention, opponents enter tapped): chain `.with_replacement(ReplacementEffect {{ source: NULL_OBJECT_ID, id: 0, ..., duration: ReplacementDuration::WhileSourceOnBattlefield, state_gate: None }})` (or `.with_replacements(vec![...])`) directly on `CardDefinition` — installed synchronously on entry with NO ETB trigger.

REFERENCE — Glorious Anthem ({{1}}{{W}}{{W}} enchantment, 'Creatures you control get +1/+1' — the COMPLETE `.with_static(vec![...])` pattern; mirror it with only the builder/filter swapped):
```rust
{FS_GLORIOUS_ANTHEM}
```

CONTINUOUS-EFFECT BUILDERS — pass `arcana_core::objects::NULL_OBJECT_ID` as the source inside `.with_static(vec![...])` (import `NULL_OBJECT_ID` from `arcana_core::objects`, `ContinuousEffect, Duration` from `arcana_core::layers`, `ControllerConstraint, ObjectFilter` from `arcana_core::targets`). Every builder below reads the enchantment's controller live from its source:
- 'Creatures you control get +P/+T.' → `ContinuousEffect::filtered_pump(NULL_OBJECT_ID, ObjectFilter::creature().controlled_by(ControllerConstraint::You), P, T, Duration::WhileSourceOnBattlefield)`. (Never use `ContinuousEffect::anthem`.)
- 'Creatures you control have [keyword].' → `ContinuousEffect::filtered_keyword(NULL_OBJECT_ID, ObjectFilter::creature().controlled_by(ControllerConstraint::You), KeywordAbility::Flying, Duration::WhileSourceOnBattlefield)` — any `KeywordAbility` unit variant from the system-prompt list. For 'have [kw1] and [kw2]' put TWO builders in `.with_static(vec![...])`. (Never use `ContinuousEffect::keyword_anthem`.)
- 'Creatures you control get +P/+T and have [keyword].' → put BOTH `filtered_pump` and `filtered_keyword` in `.with_static(vec![...])`.
- FILTERED statics ('Goblins you control get +1/+1', 'White creatures get -1/-0', 'Creatures your opponents control get -1/-0', 'Creatures with flying get +1/+1', 'all Zombies have menace') → `ContinuousEffect::filtered_pump(NULL_OBJECT_ID, <ObjectFilter>, P, T, Duration::WhileSourceOnBattlefield)` / `ContinuousEffect::filtered_keyword(NULL_OBJECT_ID, <ObjectFilter>, KeywordAbility::Menace, Duration::WhileSourceOnBattlefield)`. Dynamic / per-match siblings: `ContinuousEffect::filtered_pump_dynamic(NULL_OBJECT_ID, <ObjectFilter>, compute_fn, Duration::WhileSourceOnBattlefield)` (`compute_fn: fn(&GameState, ObjectId) -> (i32, i32)`) and `ContinuousEffect::filtered_pump_per_match(NULL_OBJECT_ID, <ObjectFilter>, <count_filter>, per_p, per_t, Duration::WhileSourceOnBattlefield)` (e.g. '+0/+1 for each Gate you control'). Build filters in `register()` with `ObjectFilter::creature().controlled_by(ControllerConstraint::You)` (+ `.with_subtype_sym(goblin)` for tribal lords, `.with_colors(ColorSet::white())`, `.with_keyword(KeywordAbility::Flying)`, `.with_max_power(2)`). Opponent-scoped statics use `.controlled_by(ControllerConstraint::Opponent)`; unscoped ('all creatures') omit the controller builder.
- '[filter] creatures can't attack.' → `ContinuousEffect::filtered_cant_attack(NULL_OBJECT_ID, <ObjectFilter>, Duration::WhileSourceOnBattlefield)`; '…can't block.' → `filtered_cant_block`; 'This creature can't block.' → `filtered_cant_block` with `ObjectFilter::this_object()`; 'This creature can't attack.' → `filtered_cant_attack` with `ObjectFilter::this_object()`; 'can't attack or block' → BOTH; '…attack each combat if able.' → `ContinuousEffect::filtered_must_attack(NULL_OBJECT_ID, <ObjectFilter>, Duration::WhileSourceOnBattlefield)`; '[filter] permanents lose all abilities.' → `ContinuousEffect::filtered_lose_abilities(NULL_OBJECT_ID, <ObjectFilter>, Duration::WhileSourceOnBattlefield)`.
- '[filter] permanents have \"[cost]: [effect]\"' (Rishkar, Peema Renegade) → `ContinuousEffect::filtered_grant_activated(NULL_OBJECT_ID, <ObjectFilter>, <ActivatedAbilityDef>, Duration::WhileSourceOnBattlefield)`.
- '[filter] permanents are [subtypes] in addition to their other types' (Urborg, Tomb of Yawgmoth: 'Each land is a Swamp in addition to its other land types') → `ContinuousEffect::filtered_add_subtypes(NULL_OBJECT_ID, <ObjectFilter>, <SubtypeSet>, Duration::WhileSourceOnBattlefield)` (additive Layer 4; granting basic land subtypes like Swamp automatically grants the matching mana ability per CR 305.6; *replacing* land types like Blood Moon remains a GAP).
- 'Creatures can't attack you [or planeswalkers you control] unless their controller pays {{N}} for each attacking creature.' (Ghostly Prison / Propaganda) → `ContinuousEffect::attack_tax(NULL_OBJECT_ID, N, Duration::WhileSourceOnBattlefield)`.
- BACKGROUNDS / commander grants ('Commander creatures you own have <triggered ability>'): `ContinuousEffect::filtered_grant_triggered(NULL_OBJECT_ID, ObjectFilter::creature().commander_only().controlled_by(ControllerConstraint::You), <TriggeredAbilityDef>, Duration::WhileSourceOnBattlefield)` inside `.with_static(vec![...])`. Build the granted `TriggeredAbilityDef` exactly like a printed one (module-level `fn` for its effect) BUT its `id` MUST be `arcana_core::triggers::GRANTED_TRIGGER_ID_BASE + 1`. 'you own' is approximated by controlled_by(You) (note it). Backgrounds' bones: Legendary supertype + an interned 'Background' subtype. The designation is inert outside commander games — that is the faithful reading, wire it anyway. Granted KEYWORD/P-T forms ('Commander creatures you own get +2/+2 / have ward {{1}}') use `filtered_pump` / `filtered_keyword` with the same commander filter.
- 'Untap [these] during each other player's untap step' (Seedborn Muse, Drumbellower, Bender's Waterskin) → `ContinuousEffect::untap_in_others_untap_step(NULL_OBJECT_ID, <filter>, Duration::WhileSourceOnBattlefield)`, with `.controlled_by(ControllerConstraint::You)` for 'you control' and `ObjectFilter::this_object()` for 'this'. It is part of the untap step, NEVER a triggered ability.
- UNTAP restrictions: '[filter] don't untap during their controllers' untap steps' (Crackdown, Choke, Winter Orb) → `ContinuousEffect::filtered_dont_untap(NULL_OBJECT_ID, <ObjectFilter>, Duration::WhileSourceOnBattlefield)`; 'players can't untap more than N [filter] during their untap steps' (Damping Field, Smoke) → `ContinuousEffect::untap_cap(NULL_OBJECT_ID, <ObjectFilter>, N, Duration::WhileSourceOnBattlefield)`. (For a one-shot resolved effect via `Effect::InstallContinuousEffect` on a single permanent: '~ doesn't untap during its controller's untap step' → `ContinuousEffect::dont_untap(trig.source, target_id, <Duration>)` — for 'during its controller's NEXT untap step' one-shots use `Duration::UntilNextUpkeepOf(p)` because upkeep follows untap, so the window covers exactly one untap step; `UntilYourNextTurn` expires BEFORE the untap step — wrong.)
- TOKEN-scoped statics: `ObjectFilter` HAS a token predicate — `.tokens_only()` / `.nontoken()` ('Creature tokens you control get +1/+1 and have vigilance' → `filtered_pump(NULL_OBJECT_ID, ObjectFilter::creature().tokens_only().controlled_by(ControllerConstraint::You), 1, 1, ...)` + `filtered_keyword(...)`; Illness in the Ranks / Virulent Plague = opponent/unscoped token debuffs). Never GAP 'no token filter'.
- BLOCK CAPS ('each creature you control can't be blocked by more than one creature' — Familiar Ground) → `ContinuousEffect::filtered_max_blockers(NULL_OBJECT_ID, ObjectFilter::creature().controlled_by(ControllerConstraint::You), 1, Duration::WhileSourceOnBattlefield)`.
- GLOBAL keyword REMOVAL ('all creatures lose flying' — Gravity Sphere; Mystic Decree) → `ContinuousEffect::filtered_remove_keyword(NULL_OBJECT_ID, ObjectFilter::creature(), KeywordAbility::Flying, Duration::WhileSourceOnBattlefield)` — one entry per removed keyword. (Landwalk loss and block-as-though-landwalk stay GAP'd; 'block an additional creature' multi-block is NOT expressible — GAP it.)
- COST MODIFIERS ('[filter] spells cost {{N}} more/less to cast' — Chill, Sphere of Resistance, Arcane Melee, Thalia-class) → `ContinuousEffect::spell_cost_modifier(NULL_OBJECT_ID, <spell ObjectFilter — types/colors only, e.g. ObjectFilter::new().with_colors(ColorSet::red())>, <ControllerConstraint — Any / You / Opponent for 'spells your opponents cast'>, N_or_negative_N, Duration::WhileSourceOnBattlefield)`. Adjusts the GENERIC component only (floor 0; colored pips never change — 'cost {{W}} more' stays GAP'd). 'Activated abilities of [filter] cost {{N}} less' (Training Grounds) → `ContinuousEffect::ability_cost_modifier(NULL_OBJECT_ID, <source-permanent ObjectFilter>, -N, ...)`, which reaches permanents only; 'abilities you activate' / 'activated abilities' (cards in a hand or graveyard too) → `ability_cost_modifier_for(NULL_OBJECT_ID, AbilityScope::AnyZone, <ObjectFilter>, -N, ...)`, and 'cycling abilities you activate' → the same with `AbilityScope::Cycling` (import `AbilityScope` from `arcana_core::layers`).
- MAXIMUM HAND SIZE ('You have no maximum hand size' — Reliquary Tower / Thought Vessel / Spellbook; 'Your maximum hand size is N'; '+N maximum hand size') → `ContinuousEffect::max_hand_size(NULL_OBJECT_ID, <mod>, Duration::WhileSourceOnBattlefield)` where `<mod>` is `MaxHandSizeMod::NoMaximum` / `MaxHandSizeMod::SetTo(N)` / `MaxHandSizeMod::Delta(N)` (import `MaxHandSizeMod` from `arcana_core::layers`). Scoped to the source's controller ('you'); opponent-/all-player hand-size statics stay GAP'd.
- FLASH TIMING ('You may cast spells as though they had flash' — Vedalken Orrery / Leyline of Anticipation; 'You may cast creature spells as though they had flash') → `ContinuousEffect::cast_as_though_flash(NULL_OBJECT_ID, <spell ObjectFilter>, Duration::WhileSourceOnBattlefield)`. Use `ObjectFilter::default()` for ALL spells, or a type filter (`ObjectFilter::creature()`, types-only — matched against printed characteristics) to narrow. Scoped to the source's controller. (For a resolved ability's player-scoped flash grant that outlasts its source, `ContinuousEffect::cast_as_though_flash_for(source, player, <spell ObjectFilter>, <Duration>)` exists.)
- SPELL-CAST LIMIT ('Each player can't cast more than one spell each turn' — Rule of Law / Eidolon of Rhetoric / Arcane Laboratory; 'more than one noncreature spell' — Deafening Silence; 'more than one artifact spell' — Ethersworn Canonist) → `ContinuousEffect::spell_cast_limit(NULL_OBJECT_ID, <spell ObjectFilter>, <ControllerConstraint — Any for 'each player', You/Opponent for one-sided>, N, Duration::WhileSourceOnBattlefield)`. The `<spell ObjectFilter>` narrows WHICH spells count: any spell = `ObjectFilter::default()`; NONCREATURE (Deafening Silence) = `ObjectFilter::new().without_types(TypeLine::CREATURE.into())`; a card type = `ObjectFilter::new().with_types_any(TypeLine::ARTIFACT.into())` (Ethersworn Canonist). Do NOT approximate 'noncreature' as 'any spell' — `without_types` expresses it exactly.
- PLAY FROM TOP OF LIBRARY ('You may play the top card of your library' — Future Sight; 'You may play lands from the top of your library' — Oracle of Mul Daya) → `ContinuousEffect::play_from_top_of_library(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield)`. Grants the source's controller play access to their library-top card. The 'play with the top card revealed' info clause (Field of Dreams) is a view-only nicety and need not be separately modeled — if a card is ONLY reveal (no play), GAP the reveal.
- ANIMATE (board-wide 'are N/N creatures' — Nature's Revolt / Living Plane 'all lands are N/N creatures'): put BOTH `ContinuousEffect::filtered_add_type(NULL_OBJECT_ID, <filter>, TypeLine::CREATURE.into(), Duration::WhileSourceOnBattlefield)` (L4) AND `ContinuousEffect::filtered_set_base_pt(NULL_OBJECT_ID, <filter>, P, T, Duration::WhileSourceOnBattlefield)` (L7b) in `.with_static(vec![...])` with the SAME `<filter>` (build subtype filters like 'all Forests' in `register()` via `ObjectFilter::permanent().with_subtype_sym(forest)` — do NOT widen 'Forests' to 'all lands'). Fixed P/T only — dynamic P/T bodies GAP the P/T half.
- Counter-gated filters: `ObjectFilter` has `has_counter: Option<CounterKind>` ('each creature with a level counter' → `ObjectFilter {{ has_counter: Some(CounterKind::Level), ..ObjectFilter::creature() }}`).

REPLACEMENT STATICS — chain `.with_replacement(ReplacementEffect {{ source: NULL_OBJECT_ID, id: 0, condition: ..., kind: ..., is_self_replacement: false, duration: ReplacementDuration::WhileSourceOnBattlefield, state_gate: None }})` (or `.with_replacements(vec![...])`) directly on `CardDefinition` with NO ETB trigger (import `NULL_OBJECT_ID` from `arcana_core::objects`; `ReplacementCondition, ReplacementEffect, ReplacementKind, ReplacementDuration` from `arcana_core::replacement`; every `ReplacementEffect` literal includes `state_gate: None` unless conditional):
- 'If you would gain life, you gain twice that much instead.' (Boon Reflection) → `condition: ReplacementCondition::WouldGainLife {{ player: ControllerConstraint::You }}, kind: ReplacementKind::MultiplyLifeGain(2), is_self_replacement: false, duration: ReplacementDuration::WhileSourceOnBattlefield, state_gate: None`.
- '[Permanents] your opponents control enter the battlefield tapped.' (Kismet / Frozen Aether) → `condition: ReplacementCondition::WouldEnterBattlefield {{ object_filter: <filter incl. .controlled_by(ControllerConstraint::Opponent)> }}, kind: ReplacementKind::EtbTapped`.
- 'If a [filter] would deal damage to a creature or player, it deals double that damage instead.' (Gratuitous Violence / Furnace of Rath) → `condition: ReplacementCondition::WouldDealDamage {{ source_filter: <ObjectFilter>, target_filter: TargetFilter::AnyTarget, combat: None }}, kind: ReplacementKind::DoubleDamage`.
- DAMAGE-PREVENTION statics: 'Prevent all [combat / noncombat] damage that would be dealt to [filter/you]' → `condition: ReplacementCondition::WouldDealDamage {{ source_filter: <ObjectFilter>, target_filter: <TargetFilter>, combat: None|Some(true)|Some(false) }}, kind: ReplacementKind::PreventAllDamage`; 'to you' → `target_filter: TargetFilter::PlayerIs(ControllerConstraint::You)`, which keeps the source filter and follows a change of control. 'If a source would deal N or more damage…, it deals N instead' → `kind: ReplacementKind::CapDamageAt(N)`. Worship → `kind: ReplacementKind::DamageLifeFloor {{ floor: 1 }}` + `state_gate: Some(arcana_core::conditions::controls_a_creature)`. 'During your turn, …' → `state_gate: Some(arcana_core::conditions::is_your_turn)`.
- TOKEN DOUBLING (Parallel Lives, Anointed Procession) → `condition: ReplacementCondition::WouldCreateToken {{ token_filter: ObjectFilter::default().controlled_by(ControllerConstraint::You) }}, kind: ReplacementKind::MultiplyTokens(2)`. (Token-identity replacement like Divine Visitation is a GAP.)
- COUNTER DOUBLING / EXTRA COUNTERS (Doubling Season, Hardened Scales) → `condition: ReplacementCondition::WouldPlaceCounters {{ object_filter: <filter>, kinds: CounterKindFilter::Only(CounterKind::PlusOnePlusOne) }}` (or `CounterKindFilter::Any`), `kind: ReplacementKind::MultiplyCounters(2)` or `ReplacementKind::AddAdditionalCounters(1)`.
- MANA-PRODUCTION DOUBLING (Mana Reflection = ×2, Nyxbloom Ascendancy = ×3) → `condition: ReplacementCondition::WouldProduceMana {{ producer_filter: ObjectFilter::default(), player: ControllerConstraint::You }}, kind: ReplacementKind::MultiplyMana(2)`.

- Any other static ('Players can't gain life', Blood Moon-style type-replacing 'nonbasic lands are Mountains', targeting restrictions, alternative-cost statics) is still NOT expressible — emit the bones faithfully with no `.with_static(...)` and add `// GAP: <which static is missing>` in a comment.

=== TARGET CARD ===
{spec}

BONES ARE AUTHORITATIVE AND COME ONLY FROM THE TARGET CARD SPEC ABOVE — not from the reference card. Transcribe verbatim, never infer from the card's name:
- `mana_cost`: exactly the spec's `Mana cost` string into `ManaCost::parse(\"…\")`.
- `colors`: exactly the colored pips of that cost (combine with `|`); never add a color the cost lacks.
- `types`: exactly the spec's `Type line` (Enchantment → `TypeLine::ENCHANTMENT.into()`). NO power/toughness.
- subtypes: any words after the `—` are interned subtypes in a `SubtypeSet`; most plain enchantments have none.

Wire printed continuous statics with `.with_static(vec![...])` and printed replacement statics with `.with_replacement(...)` / `.with_replacements(vec![...])`, both using `NULL_OBJECT_ID` (never ETB `InstallContinuousEffect` / `InstallReplacementEffect` for printed statics, never `anthem`/`keyword_anthem`). Never invent a `ContinuousEffect` builder, an `Effect` variant, or a filter parameter that the lists above don't show. Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
        FS_GLORIOUS_ANTHEM = FS_GLORIOUS_ANTHEM,
    )
}

/// Per-card prompt block for Aura (Wave 2). An Aura enchants a
/// permanent on resolution and grants it `.with_static(vec![attached_*])`
/// with `NULL_OBJECT_ID`.
fn user_aura(card: &Card) -> String {
    format!(
        "Generate an AURA — an enchantment that attaches to a permanent and modifies it ('Enchant creature. Enchanted creature gets +1/+2.', 'Enchant creature. Enchanted creature can't attack or block.'). The engine handles attachment for you: `CardDefinition::with_enchant(<TargetFilter>)` installs the spell's enchant target requirement, and on resolution the engine attaches the Aura to the chosen target (CR 303.4f) — you NEVER write an `Effect::Attach`.
For the Aura's printed static grant(s), chain `.with_static(vec![ContinuousEffect::attached_*(arcana_core::objects::NULL_OBJECT_ID, ..., Duration::WhileSourceOnBattlefield)])` directly on `CardDefinition`! The engine repoints `NULL_OBJECT_ID` to the Aura on entry before SBAs, so the grant applies immediately (essential for Flash Auras cast mid-combat — zero ETB trigger window!), follows `source.attached_to`, and auto-expires when the Aura leaves the battlefield. NEVER use an ETB `InstallContinuousEffect` trigger for an Aura's printed static grant.

REFERENCE 1 — Holy Strength ({{W}} Aura, 'Enchant creature. Enchanted creature gets +1/+2.' — the COMPLETE `.with_enchant(...)` + `.with_static(vec![...])` buff pattern; mirror it with only the numbers / builder swapped):
```rust
{FS_HOLY_STRENGTH}
```

REFERENCE 2 — Pacifism ({{1}}{{W}} Aura, 'Enchant creature. Enchanted creature can't attack or block.' — the COMPLETE multi-static restriction pattern):
```rust
{FS_PACIFISM}
```

ENCHANT TARGET — `with_enchant(<TargetFilter>)` (import `TargetFilter` from `arcana_core::targets`):
- 'Enchant creature' → `TargetFilter::Creature` (the overwhelming majority).
- 'Enchant land' / 'Enchant artifact' / 'Enchant permanent' → `TargetFilter::Permanent(ObjectFilter::permanent().with_types(TypeLine::LAND.into()))` / `Permanent(ObjectFilter::permanent().with_types(TypeLine::ARTIFACT.into()))` / `Permanent(ObjectFilter::permanent())`. `ObjectFilter` has ONLY `creature()` and `permanent()` constructors — there is NO `ObjectFilter::land()` / `artifact()` / `enchantment()`; build those by `permanent().with_types(<TypeLine>)`. 'Enchant artifact or creature' → `TargetFilter::Permanent(ObjectFilter::permanent().with_types_any(TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE)))`.
- 'Enchant creature you control' / '… an opponent controls': use `TargetFilter::Permanent(ObjectFilter::creature().controlled_by(ControllerConstraint::You))` / `ControllerConstraint::Opponent` (exact target restriction).
- 'Enchant PLAYER' (Curses) is NOT supported — the engine attaches to objects only. Emit the bones without `with_enchant` and add `// GAP: enchant player (Curse) — no player attachment`.

ATTACHED-GRANT BUILDERS — pass `arcana_core::objects::NULL_OBJECT_ID` as the source inside `.with_static(vec![...])`. Import `NULL_OBJECT_ID` from `arcana_core::objects`, `ContinuousEffect, Duration` from `arcana_core::layers`. ALWAYS `Duration::WhileSourceOnBattlefield`.
- 'Enchanted creature gets +P/+T.' (incl. negative, e.g. -2/-0) → `ContinuousEffect::attached_pt(NULL_OBJECT_ID, P, T, Duration::WhileSourceOnBattlefield)`.
- 'Enchanted creature gets +X/+Y, where X is [a board count].' → `ContinuousEffect::attached_pt_dynamic(NULL_OBJECT_ID, <fn(&GameState, ObjectId) -> (i32, i32)>, Duration::WhileSourceOnBattlefield)` — a module-level fn that receives the Aura's live id, like Empyrial Armor ('+1/+1 for each card in your hand'). For a NAMED-SUBTYPE or any filterable board count ('+1/+1 for each Forest you control' — Blanchwood Armor; '+1/+0 for each Mountain'; '+1/+1 for each creature/artifact you control') use `ContinuousEffect::attached_pt_per_match(NULL_OBJECT_ID, <ObjectFilter>, per_power, per_toughness, Duration::WhileSourceOnBattlefield)` — intern the subtype in `register()` and build `ObjectFilter::permanent().with_subtype_sym(forest).controlled_by(ControllerConstraint::You)` (or `.with_types(TypeLine::LAND.into())`, `ObjectFilter::creature().controlled_by(You)`, etc.); the engine counts matches from the host-controller's perspective and multiplies. Use `attached_pt_dynamic` only for counts a filter can't express (cards in hand).
- 'Enchanted creature has [keyword].' → `ContinuousEffect::attached_keyword(NULL_OBJECT_ID, KeywordAbility::Flying, Duration::WhileSourceOnBattlefield)` — any `KeywordAbility` unit variant from the system-prompt list. 'has [kw1] and [kw2]' → put both in `.with_static(vec![...])`.
- 'Enchanted creature has PROTECTION from [X].' (Spirit Mantle, Holy Mantle, the Ward cycle, Spectra Ward) → use `ContinuousEffect::attached_protection(NULL_OBJECT_ID, <ProtectionQuality>, <ProtectionExemption>, Duration::WhileSourceOnBattlefield)` (import `ProtectionQuality` from `arcana_core::effects`, `ProtectionExemption` from `arcana_core::layers`, `Color` from `arcana_core::types`) — or `attached_keyword(..., KeywordAbility::Protection(...))` ONLY when there is no exemption clause. Qualities: 'from red' → `ProtectionQuality::Color(Color::Red)`; 'from all colors' / 'from each color' / 'from everything colored' → `ProtectionQuality::AnyColor`; 'from spells that are one or more colors' → `ProtectionQuality::ColoredSpells`; 'from [creature type]' → `ProtectionQuality::CreatureType(reg.interner_mut().intern(\"Goblin\"))`; 'from everything' → `ProtectionQuality::Everything`. Exemptions (REQUIRED whenever the text says 'This effect doesn't remove …' — without one, CR 702.16c detaches a same-color Aura on SBA!): 'doesn't remove this Aura' (White/Blue/Black/Red/Green Ward) → `ProtectionExemption::SourceAura`; 'doesn't remove Auras' (Spectra Ward) → `ProtectionExemption::AllAuras`; no exemption clause → `ProtectionExemption::None`. For 'choose a color' protection Auras using `ChoiceFollowUp::AttachProtectionFromChosenColor`, pass `exemption: ChosenColorProtectionExemption::SourceAura` (Cho-Manno's Blessing, Ward of Lights) or `ChosenColorProtectionExemption::AlreadyAttachedControlled` (Benevolent Blessing). Protection is fully enforced (targeting, damage, blocking, attachment/SBA) — NOT a GAP. 'from two colors' → two `attached_protection` entries.
- 'Enchanted creature loses [keyword]' / 'can't have its abilities … ' (keyword removal) → `ContinuousEffect::attached_loses_keyword(NULL_OBJECT_ID, KeywordAbility::Flying, Duration::WhileSourceOnBattlefield)`.
- 'Enchanted creature can't attack.' → `ContinuousEffect::attached_cant_attack(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield)`; '… can't block.' → `attached_cant_block`; 'can't attack OR block' → BOTH.
- 'Enchanted creature is goaded.' / 'Equipped creature is goaded.' → `ContinuousEffect::attached_goad(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield)`. The goading player is the Aura's or Equipment's controller, for as long as it is attached; no `Effect::Goad`, no trigger.
- 'Enchanted creature can't be blocked.' → `ContinuousEffect::attached_cant_be_blocked(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield)`. (Conditional 'can't be blocked except by [X]' / 'by more than one' stays GAP.)
- 'Enchanted creature doesn't untap during its controller's untap step.' → `ContinuousEffect::attached_dont_untap(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield)`.
- 'Enchanted creature has base power and toughness X/Y' / 'is a 0/1' / '~becomes an X/Y creature' (Zendikon animations, Lignify, Ensoul Artifact) → `ContinuousEffect::attached_set_pt(NULL_OBJECT_ID, X, Y, Duration::WhileSourceOnBattlefield)` — SETS base P/T (vs additive `attached_pt`). For an animation that also changes types/subtypes/color/keywords (e.g. Zendikon 'is a 4/2 red Elemental creature with haste. It's still a land.'), put `attached_set_pt` + `attached_types` (ADDS the Creature card type, so it is still a land) + `attached_set_creature_types` + `attached_set_colors` + `attached_keyword` together in `.with_static(vec![...])`: with no 'in addition' the creature types and the color are SET (see the next two lines).
- 'Enchanted creature is [color] in addition to its other colors.' → `ContinuousEffect::attached_colors(NULL_OBJECT_ID, ColorSet::blue(), Duration::WhileSourceOnBattlefield)` (ADDITIVE). With NO 'in addition' ('is a black Skeleton', 'is a colorless Noggle') the color is SET and replaces the colors it had (CR 105.3) → `ContinuousEffect::attached_set_colors(NULL_OBJECT_ID, ColorSet::black(), Duration::WhileSourceOnBattlefield)` (`ColorSet::colorless()` for colorless).
- 'Enchanted creature is a(n) [subtype] in addition to its other types.' → `ContinuousEffect::attached_subtypes(NULL_OBJECT_ID, SubtypeSet::from_names(reg.interner_mut(), [\"Angel\"]), Duration::WhileSourceOnBattlefield)` (ADDITIVE). With NO 'in addition' ('is a blue Fish', 'becomes a Frog') the creature types are SET: the ones it had are replaced and its other subtypes stay (CR 205.1a) → `ContinuousEffect::attached_set_creature_types(NULL_OBJECT_ID, SubtypeSet::from_names(reg.interner_mut(), [\"Fish\"]), Duration::WhileSourceOnBattlefield)`. Never use the additive builder for a text that has no 'in addition'. Adding a card TYPE ('is also an artifact') → `attached_types(NULL_OBJECT_ID, TypeLine::ARTIFACT.into(), Duration::WhileSourceOnBattlefield)`.
- 'Enchanted creature … is a blue Frog creature. (It loses all other card types and creature types.)' → the card types are SET too: add `ContinuousEffect::attached_set_card_types(NULL_OBJECT_ID, TypeLine::CREATURE.into(), Duration::WhileSourceOnBattlefield)` beside `attached_set_creature_types` (for 'is an Insect artifact creature … loses all other card types' pass `TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE)`). Use `attached_types`, which ADDS, only when the text retains: 'in addition', 'It's still a land', or a bare 'becomes an artifact creature' (CR 205.1b).
- 'Enchanted land is an Island.' (NO 'in addition') → the land types are SET (CR 305.7) → `ContinuousEffect::attached_set_land_types(NULL_OBJECT_ID, subs, Duration::WhileSourceOnBattlefield)`; `attached_subtypes` is for 'is a Swamp in addition to its other land types'.
- 'Enchanted creature gets +P/+T AND has [keyword]' (and any combination) → put ALL matching builders in one `.with_static(vec![...])`.

CONTROL-CHANGE Auras ('You control enchanted creature' — Control Magic, Mind Control): a static ability like the others → `.with_static(vec![ContinuousEffect::attached_control(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield)])`. The engine changes control as the Aura is attached and gives it back as the Aura leaves, so write NO enters or leaves trigger for it and never `Effect::ChangeControl`. Another static line on the card gets its own `.with_static` call; a printed 'When this Aura enters, untap enchanted creature' stays a trigger that does only that.

NOT EXPRESSIBLE — emit faithful bones (name/cost/colors/types + Aura subtype + `with_enchant`) and `// GAP: <reason>` for conditional 'as long as' clauses or unmodeled grants.

HOST-TRIGGER and HOST-ACTIVATED grants (NOW SUPPORTED — these are NOT GAPs):
- 'When/Whenever enchanted creature <does X>' (host trigger — 'When enchanted creature dies, …', 'Whenever enchanted creature attacks, …', 'Whenever enchanted creature becomes tapped, …', 'Whenever enchanted creature is dealt damage, …'): chain `.with_triggered_ability(TriggeredAbilityDef {{ id: 1, trigger_condition: TriggerCondition::AttachedCreatureDoes {{ condition: Box::new(TriggerCondition::SelfDies) }}, intervening_if: None, effect: <fn>, trigger_zones: vec![Zone::Battlefield], frequency: TriggerFrequency::EachTime, target_requirements: Vec::new() }})` — wrap the matching `Self*` inner condition: `SelfDies` / `SelfAttacks` / `SelfBecomesTapped` / `SelfBecomesBlocked` / `SelfBlocks` / `SelfIsDealtDamage {{ combat_only: false }}` / `SelfBecomesTarget {{ caster: ControllerConstraint::Opponent }}`. 'When enchanted ARTIFACT (or land) is put into a graveyard' wraps `SelfPutIntoGraveyardFromBattlefield`, not `SelfDies`: an artifact does not die (Viridian Harvest). The effect runs with `trig.source` = the AURA; reach the host via `trig.dying_object()` / `trig.attacking_creature()` etc. `Self*` conditions wrap as written. 'Whenever enchanted creature deals (combat) damage …' wraps `TriggerCondition::DamageDealt {{ source_filter: ObjectFilter::this_object(), target_filter: TargetFilter::Player, combat_only: true }}` — inside the wrapper `this_object()` is the HOST; without the wrapper, or with any other source filter, it fires for creatures this is not attached to. `AttachedCreatureDoes` ALSO keys controller-relative inner conditions on the HOST'S controller (`StepBegins`, `PhaseBegins`, `SpellCast`).
- 'Enchanted creature has \"[triggered ability]\"' (Curious Obsession — the ability belongs to the host permanent, not the Aura): put `ContinuousEffect::attached_grant_triggered(NULL_OBJECT_ID, <TriggeredAbilityDef with id in GRANTED_TRIGGER_ID_BASE range>, Duration::WhileSourceOnBattlefield)` in `.with_static(vec![...])`.
- 'Enchanted creature has \"[cost]: [effect]\"' (host activated ability — Oblivion Crown's 'Discard a card: This creature gets +1/+1 until end of turn', Squirrel Nest's '{{T}}: create a Squirrel'): put `ContinuousEffect::attached_activated(NULL_OBJECT_ID, <ActivatedAbilityDef>, Duration::WhileSourceOnBattlefield)` in `.with_static(vec![...])`. Build the `ActivatedAbilityDef` per the ACTIVATION COST CATALOG below (its cost and `ctx.source` run against the HOST permanent).

{actcost}

=== TARGET CARD ===
{spec}

BONES ARE AUTHORITATIVE AND COME ONLY FROM THE TARGET CARD SPEC ABOVE — not from the reference cards. Transcribe verbatim:
- `mana_cost`: exactly the spec's `Mana cost` into `ManaCost::parse(\"…\")`.
- `colors`: exactly the colored pips of that cost; never add a color the cost lacks.
- `types`: `TypeLine::ENCHANTMENT.into()` (NO power/toughness). Intern an `Aura` subtype into the `SubtypeSet`. Include `KeywordAbility::Flash` etc. if printed.
- Put printed static `attached_*` grants directly in `.with_static(vec![...])` with `NULL_OBJECT_ID` (zero ETB trigger).

Never invent a `ContinuousEffect` builder, an `Effect` variant, or a filter the lists above don't show. Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
        actcost = ACTIVATION_COST_CATALOG,
        FS_HOLY_STRENGTH = FS_HOLY_STRENGTH,
        FS_PACIFISM = FS_PACIFISM,
    )
}

/// Per-card prompt block for Planeswalker (Wave 2). A PW with printed
/// starting loyalty and a set of CR 606 loyalty abilities.
fn user_planeswalker(card: &Card) -> String {
    format!(
        "Generate a PLANESWALKER — a permanent with printed starting loyalty and one or more loyalty abilities ('+1: …', '0: …', '−7: …'). The engine models each loyalty ability as an `ActivatedAbilityDef` with `is_loyalty_ability: true`; the cost is adding/removing Loyalty counters (CR 606.2). The engine ENFORCES the loyalty rules for you — sorcery-speed only, stack empty, controller-only, once per turn per planeswalker (CR 606.3), and the 0-loyalty state-based sacrifice (CR 704.5i). You only declare the abilities.

REFERENCE — Chandra, Pyromaster ({{2}}{{R}}{{R}} legendary planeswalker, starting loyalty 4; the COMPLETE loyalty-ability pattern — mirror its structure):
```rust
{FS_CHANDRA_PYROMASTER}
```

BONES:
- `mana_cost`: exactly the spec's `Mana cost` into `ManaCost::parse(\"…\")`. `colors`: exactly its colored pips.
- `types: TypeLine::PLANESWALKER.into()`. NO power/toughness.
- `loyalty: Some(N)` — the spec's `Loyalty` value (printed starting loyalty). `after_enter_battlefield` places the counters (CR 113.3c).
- subtypes: the planeswalker's name-word is its subtype (Chandra → intern \"Chandra\"; Jace → \"Jace\"). Put it in a `SubtypeSet`.

LOYALTY ABILITIES — one `ActivatedAbilityDef` per printed loyalty line. ALL share: `is_loyalty_ability: true`, `activation_zone: arcana_core::registry::ActivationZone::Battlefield`, `is_instant_speed: false`, `face_gate: None`, and a free `effect` fn. The COST encodes the loyalty symbol:
- '+N: …' → `cost: ActivationCost {{ add_self_counter: Some((CounterKind::Loyalty, N)), ..ActivationCost::default() }}`.
- '−N: …' → `cost: ActivationCost {{ remove_self_counter: Some((CounterKind::Loyalty, N)), ..ActivationCost::default() }}` (the engine filters the ability out unless loyalty ≥ N, so ultimates are gated automatically).
- '0: …' → `cost: ActivationCost::default()` (no counter change).
The effect fn has the activated-ability signature `fn(&GameState, &ActivationContext, &CardRegistry) -> Vec<Effect>` — reach targets via `ctx.targets.targets.first()`, the source via `ctx.source` (exactly like Chandra). Use the full `Effect` catalog from the system prompt (DealDamage, DrawCards, CreateToken, DestroyPermanent, ExilePermanent, GainLife, AddCounters on a target, etc.) and `TargetRequirement` for any 'target …' clause.

GOTCHAS:
- `TypeLine::LAND` / `TypeLine::PLANESWALKER` / etc. are `u16` constants, NOT `TypeLine` values. In ANY `ObjectFilter` builder they need `.into()`: `ObjectFilter::permanent().without_types(TypeLine::LAND.into())`, `.with_types(TypeLine::PLANESWALKER.into())`. The bare constant is the #1 compile error.
- `−X` loyalty ('−X: …' where X = the loyalty paid) IS expressible: `cost: ActivationCost {{ remove_loyalty_x: true, ..ActivationCost::default() }}` (do NOT also set remove_self_counter). The engine fans out one activation per X in 1..=current loyalty and threads the chosen X to the effect — read it with `ctx.x_value.unwrap_or(0)` and use it as the amount (e.g. `Effect::GainLife {{ player: ctx.controller, amount: ctx.x_value.unwrap_or(0) }}`, or reanimate creatures of mana value X, etc.).
- 'Target card in your graveyard' is `TargetRequirement {{ filter: TargetFilter::Card {{ zone: Zone::Graveyard(0), filter: ObjectFilter::new() }}, count: TargetCount::Exactly(1), controller: Some(ControllerConstraint::You) }}`; `Opponent` for 'an opponent\'s graveyard', `Any` for 'a graveyard'. Always say which. 'Up to two target cards from a single graveyard' is `TargetRequirement {{ filter: TargetFilter::SingleGraveyard(ObjectFilter::new()), count: TargetCount::UpTo(2), controller: None }}`.

PLANESWALKER ANIMATION (NOW SUPPORTED — 'this planeswalker becomes an N/N creature … it's still a planeswalker'): in the loyalty ability's effect fn return BOTH `Effect::AddType {{ target: ctx.source, types: TypeLine::CREATURE.into(), duration: Duration::EndOfTurn }}` and `Effect::SetBasePT {{ target: ctx.source, power: N, toughness: N, duration: Duration::EndOfTurn }}` (import `Duration` from arcana_core::layers). AddType is ADDITIVE so the planeswalker types are kept; the engine lets an object be creature+planeswalker at once. Add subtype/keyword grants the same way if the text names them.

EMBLEMS (NOW SUPPORTED — 'You get an emblem with \"…\"'): `Effect::CreateEmblem {{ controller: ctx.controller, emblem: EmblemDefinition {{ name: <interned emblem name>, statics: vec![…], abilities: vec![…] }} }}` (import `EmblemDefinition` from `arcana_core::effects`). Fill ONE of:
- STATIC emblem ('Creatures you control get +2/+2' — Elspeth, Gideon; 'have flying/trample') → `statics: vec![ContinuousEffect::anthem(arcana_core::objects::NULL_OBJECT_ID, ctx.controller, P, T, Duration::Permanent)]` (or `keyword_anthem(NULL_OBJECT_ID, ctx.controller, KeywordAbility::Flying, Duration::Permanent)` / `filtered_pump`/`filtered_keyword` for a filtered set). Use `NULL_OBJECT_ID` as the source placeholder — the engine repoints it at the emblem. `abilities: vec![]`.
- TRIGGERED emblem ('At the beginning of your end step, …' — Chandra Torch) → `abilities: vec![TriggeredAbilityDef {{ id: 1, trigger_condition: <e.g. TriggerCondition::StepBegins {{ step: Step::End, whose: ControllerConstraint::You }}>, intervening_if: None, effect: <fn>, trigger_zones: vec![Zone::Command], frequency: TriggerFrequency::EachTime, target_requirements: Vec::new() }}]`, `statics: vec![]`. (The engine remaps the id and forces the Command zone; write `trigger_zones: vec![Zone::Command]` to be safe.)
Intern the emblem name in `register()` (e.g. `reg.interner_mut().intern(\"<PW name> emblem\")`) and capture it. An emblem whose grant is a static the anthem/keyword/filtered builders can't express (rule-altering 'players can't…', 'spells cost less') still GAPs.

NOT EXPRESSIBLE — for a loyalty ability whose effect can't be built from the demonstrated `Effect` surface, still declare the ability with its correct loyalty COST but make its effect fn return `Vec::new()` with a `// GAP: <reason>` comment. Common GAPs: 'cast from exile / play this turn' riders, static/continuous abilities (no loyalty cost — those aren't loyalty abilities at all; if the PW's only text is a static, GAP the whole card), ultimates with bespoke one-shot effects, dynamic-X costs/effects. Declaring the ability shell (correct +/−/cost) is still valuable even when the effect is GAP'd. Emit AT LEAST the abilities you CAN express.

=== TARGET CARD ===
{spec}

Transcribe bones verbatim from the spec above, never from Chandra. Build each loyalty ability with the correct counter cost. Never invent an `Effect` variant, a cost field, or a builder the reference / system prompt doesn't show. Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
        FS_CHANDRA_PYROMASTER = FS_CHANDRA_PYROMASTER,
    )
}

/// Per-card prompt block for MultiAbilityCreature (Wave 3) — a
/// `normal`-layout creature with 2+ ability lines. The union of the
/// FrenchVanilla + TriggeredAbility + ActivatedAbility creature shapes.
fn user_multi_ability_creature(card: &Card) -> String {
    format!(
        "Generate a CREATURE WITH MULTIPLE ABILITIES — a `CardDefinition` carrying, in any combination: a `keywords` vec for the keyword line, one `TriggeredAbilityDef` per 'When/Whenever/At …' clause, and one `ActivatedAbilityDef` per '\\[cost\\]: …' clause. Each ability is wired EXACTLY as in the single-ability references below; you are composing them. The engine already carries arbitrarily many of each on one card — this is pure DECOMPOSITION, not new machinery.

DECOMPOSE the oracle text into independent abilities, in printed order:
1. A leading line of comma-separated keywords (e.g. 'Flying, vigilance') → put those `KeywordAbility` variants in `characteristics.keywords` (see Serra Angel). Keyword reminder text in parens is ignored. Only use `KeywordAbility` variants Scryfall parsed for THIS card (shown in the spec's `Keywords`).
2. Each line starting 'When', 'Whenever', or 'At' → one `with_triggered_ability(TriggeredAbilityDef {{ … }})` (Elvish Visionary / Young Pyromancer / Weldfast Engineer pattern). Give each a distinct `id` (1, 2, 3…).
3. Each line of the form '\\[cost\\]: \\[effect\\]' (e.g. '{{T}}: …', '{{2}}{{R}}: …', 'Sacrifice ~: …') → one `with_activated_ability(ActivatedAbilityDef {{ … }})` (Llanowar Elves / Prodigal Sorcerer pattern).
A static continuous ability (no trigger word, no cost — 'Other Goblins you control get +1/+1') is NOT a triggered/activated ability; if a line is a pure static you can't express, `// GAP: <the static>` it and still emit the abilities you CAN. A card whose ONLY non-keyword text is one such static would have routed elsewhere — emit what you can.

REFERENCE — Serra Angel (keyword line → `keywords: vec![KeywordAbility::Flying, KeywordAbility::Vigilance]`):
```rust
{FS_SERRA_ANGEL}
```
REFERENCE — Elvish Visionary (a `TriggeredAbilityDef` + no-target effect fn, `fn(_, trig, reg)`):
```rust
{FS_ELVISH_VISIONARY}
```
REFERENCE — Weldfast Engineer (a TARGETED trigger: `target_requirements` + reading `trig.targets.targets.first()`):
```rust
{FS_WELDFAST_ENGINEER}
```
REFERENCE — Prodigal Sorcerer (an `ActivatedAbilityDef`: tap cost + `any_target()` + the `TargetChoice` match, effect fn `fn(_, ctx, reg)`):
```rust
{FS_PRODIGAL_SORCERER}
```
A card with N abilities simply chains `.with_triggered_ability(...)` / `.with_activated_ability(...)` N times on the `CardDefinition` (Walking Ballista chains two activated; the same applies across kinds).

{trigcat}

{paccess}

{actcost}

EFFECT FN BINDINGS — a triggered ability's effect fn is `fn(_: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect>`; an activated ability's is `fn(_: &GameState, ctx: &ActivationContext, reg: &CardRegistry) -> Vec<Effect>`. BOTH expose `.controller` (the ability's controller — use for 'you'), `.source` (this creature's `ObjectId`), and `.targets` (declared targets, read via `.targets.targets.first()` + a `TargetChoice` match). The shared catalog below writes `trig.<field>`; in an activated fn use `ctx.<field>` identically. `ctx` additionally has `ctx.x_value: Option<u32>` and `ctx.sacrificed: Vec<ObjectId>` (permanents sacrificed to pay `sacrifice_other`, read via `script::last_known_power` / `script::last_known_toughness`).

{cat}

WORKED TRIGGER EFFECT FN:
```rust
{worked}
```

=== TARGET CARD ===
{spec}

BONES ARE AUTHORITATIVE AND COME ONLY FROM THE TARGET CARD SPEC ABOVE — transcribe verbatim: `mana_cost` exactly into `ManaCost::parse(\"…\")`; `colors` exactly the colored pips; `types` exactly (`Creature` → `TypeLine::CREATURE.into()`; `Enchantment Creature` → `TypeLine(TypeLine::ENCHANTMENT | TypeLine::CREATURE)`; `Artifact Creature` similarly); power/toughness exactly as `Some(PtValue::Fixed(n))`, and a printed `*` as `Some(PtValue::Star)` (`1+*` as `Some(PtValue::StarPlus(1))`) with the `.with_static` that defines it, as the system prompt's Power / toughness line says, never a number in its place. Build the `keywords` vec from the keyword line, then one ability def per remaining clause. Per-ability GAP (effect fn returns `Vec::new()` + `// GAP: …`) when a single ability's effect is unexpressible — never invent an `Effect` / `TriggerCondition` / `ActivationCost` variant or field. Emit AT LEAST the abilities you CAN express. Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
        trigcat = TRIGGER_CONDITION_CATALOG,
        paccess = TRIGGER_PENDING_ACCESSORS,
        actcost = ACTIVATION_COST_CATALOG,
        cat = effect_catalog("trig"),
        worked = WORKED_TRIGGER_FN,
        FS_SERRA_ANGEL = FS_SERRA_ANGEL,
        FS_ELVISH_VISIONARY = FS_ELVISH_VISIONARY,
        FS_WELDFAST_ENGINEER = FS_WELDFAST_ENGINEER,
        FS_PRODIGAL_SORCERER = FS_PRODIGAL_SORCERER,
    )
}

/// Per-card prompt block for ComplexSpell (Wave 4) — a `normal`-layout
/// instant or sorcery exceeding the T2 single-effect heuristic: modal
/// spells, `{X}` spells, multi-paragraph spells, Kicker/Flashback/Madness/
/// Delve/Convoke/Storm spells, and self-cost-reduction spells.
fn user_complex_spell(card: &Card) -> String {
    format!(
        "Generate a COMPLEX INSTANT OR SORCERY — a `CardDefinition` with a `SpellAbilityDef` (plus `with_mode_effects`, `with_spell_cost_reduction`, or spell keywords as the oracle text requires).

REFERENCE — Lightning Bolt ({{R}} instant, targeted damage resolver):
```rust
{FS_LIGHTNING_BOLT}
```

REFERENCE — Counterspell ({{U}}{{U}} instant, counter target spell):
```rust
{FS_COUNTERSPELL}
```

REFERENCE — Preordain ({{U}} sorcery, multi-effect `vec![Effect::A, Effect::B]`):
```rust
{FS_PREORDAIN}
```

COMPLEX SPELL IDIOMS — use these exact engine APIs (never invent fields or variants):
1. MODAL SPELLS (CR 700.2 — 'Choose one —', 'Choose two —', 'Choose one or both —'):
   - Import `ModalSpec, ModeClause, dispatch_modal_effect` from `arcana_core::registry`.
   - Set `target_requirements: vec![]` on `SpellAbilityDef` (each `ModeClause` owns its own `target_requirements`), `modal: Some(ModalSpec {{ min_modes, max_modes, clauses }})`, and `effect: dispatch_modal_effect`.
   - Chain `.with_mode_effects(vec![mode_0, mode_1, ...])` on `CardDefinition` (one `fn(&GameState, &StackEntry, &CardRegistry) -> Vec<Effect>` per clause, in card order).
   - For 'Choose one' (`min_modes: 1, max_modes: 1`), `entry.targets.targets.first()` is the chosen mode's target.
   - For multi-mode ('Choose two' / 'Choose one or both', `max_modes >= 2`), `entry.targets.targets` holds chosen clauses' targets concatenated in ascending mode index order (`entry.modes.first()` has `.mode_indices: Vec<usize>`); count how many earlier chosen indices had a target to compute a mode's slice offset.
   - Cost-contingent mode expansion (Escalate / Spree / Entwine with variable extra costs per mode) is NOT yet modeled — emit the base `ModalSpec` or GAP the extra-cost clause honestly.
   Worked modal spell shape:
```rust
let spell = SpellAbilityDef {{
    text: \"Choose one — Destroy target creature; or draw two cards.\".into(),
    target_requirements: vec![],
    modal: Some(ModalSpec {{
        min_modes: 1,
        max_modes: 1,
        clauses: vec![
            ModeClause {{
                text: \"Destroy target creature.\".into(),
                target_requirements: vec![TargetRequirement::target_creature()],
            }},
            ModeClause {{
                text: \"Draw two cards.\".into(),
                target_requirements: vec![],
            }},
        ],
    }}),
    effect: dispatch_modal_effect,
}};
reg.register(
    CardDefinition::new(name, chars)
        .with_spell_ability(spell)
        .with_mode_effects(vec![mode_destroy, mode_draw]),
)
```
2. `{{X}}` SPELLS: parse `{{X}}` verbatim in `ManaCost::parse(\"{{X}}{{R}}\").expect(\"valid cost\")` and read the chosen X at resolution via `let x = entry.x_value.unwrap_or(0);` (`entry.x_value` is `Option<u32>`).
3. KICKER / FLASHBACK / MADNESS / DELVE / CONVOKE / STORM:
   - Put `KeywordAbility::Kicker(ManaCost::parse(\"...\").expect(\"valid cost\"))` in `chars.keywords`, and branch on `if entry.kicked {{ ... }}` in `resolve`.
   - Put `KeywordAbility::Flashback(cost)`, `KeywordAbility::Madness(cost)`, `KeywordAbility::Delve`, or `KeywordAbility::Convoke` in `chars.keywords` — the engine handles the casting automatically. `KeywordAbility::Storm` is a marker only: the engine does NOT copy the spell, so list it and note `// GAP: storm is not wired; the keyword alone does not copy the spell`.
4. SELF COST REDUCTION ('This spell costs {{1}} less to cast for each ...'): chain `.with_spell_cost_reduction(my_reduction_fn)` where `fn my_reduction_fn(state: &GameState, _card: ObjectId, caster: PlayerId, _reg: &CardRegistry) -> u32`.
5. MANDATORY ADDITIONAL COSTS ('As an additional cost to cast this spell, ...'): import `SpellAdditionalCost` from `arcana_core::registry` and chain `.with_additional_cost(...)` (`SpellAdditionalCost::discard(n)`, `SpellAdditionalCost::discard_filtered(filter, n)`, `SpellAdditionalCost::sacrifice(filter, n)`, `SpellAdditionalCost::pay_life(n)`, `SpellAdditionalCost::pay_mana(cost)`, `SpellAdditionalCost::exile_from_graveyard(filter, n)`, or `SpellAdditionalCost::either(a, b)` for '... or ...' choices like Lightning Axe / Bone Shards). If the spell's *effect* reads the sacrificed permanent's power/toughness (e.g. Fling), GAP that effect clause — `StackEntry` does not yet carry sacrificed-permanent LKI.
6. MULTI-PARAGRAPH SPELLS: emit every expressible step in printed order in the returned `Vec<Effect>`. If a clause requires an unmodeled mechanic (e.g., reading a sacrificed permanent's LKI on a spell, or Escalate/Spree/Entwine variable mode costs), implement the expressible clauses or return `Vec::new()` with a `// GAP: <missing>` comment.

{cat}

=== TARGET CARD ===
{spec}

BONES ARE AUTHORITATIVE AND COME ONLY FROM THE TARGET CARD SPEC ABOVE — transcribe verbatim: `mana_cost` into `ManaCost::parse(\"…\")` (including `{{X}}` if present); `colors` = exact colored pips (or `ColorSet::new()` if colorless); `types` = `TypeLine::INSTANT.into()` or `TypeLine::SORCERY.into()` (for Kindred/Tribal spells combine with `TypeLine::KINDRED`, e.g. `TypeLine(TypeLine::KINDRED | TypeLine::SORCERY)`); intern any subtypes after `—` (e.g. `Arcane`, `Lesson`, `Trap`, creature types on Kindred spells) into `SubtypeSet`; Legendary → `supertypes: SupertypeSet(SupertypeSet::LEGENDARY)` (note `// GAP: CR 205.4e legendary sorcery casting restriction` on Legendary Sorceries); no power/toughness. Never invent an `Effect` variant, keyword, or field not shown. Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
        cat = effect_catalog("entry"),
        FS_LIGHTNING_BOLT = FS_LIGHTNING_BOLT,
        FS_COUNTERSPELL = FS_COUNTERSPELL,
        FS_PREORDAIN = FS_PREORDAIN,
    )
}

/// Per-card prompt block for MultiAbilityEnchantment (Wave 4) — a
/// `normal`-layout non-Aura, non-creature enchantment with activated
/// abilities or multiple ability lines combining any mix of statics,
/// triggered abilities, and activated abilities.
fn user_multi_ability_enchantment(card: &Card) -> String {
    format!(
        "Generate an ENCHANTMENT WITH ACTIVATED AND/OR MULTIPLE ABILITIES — a non-Aura enchantment `CardDefinition` carrying any combination of printed static abilities (`.with_static(vec![...])`), triggered abilities (`.with_triggered_ability(...)`), and activated abilities (`.with_activated_ability(...)`).

REFERENCE — Underworld Dreams (enchantment bones + `TriggeredAbilityDef`, effect fn takes `trig: &PendingTrigger`):
```rust
{FS_UNDERWORLD_DREAMS}
```

REFERENCE — Glorious Anthem (enchantment static continuous effect):
```rust
{FS_GLORIOUS_ANTHEM}
```

REFERENCE — Mind Stone (activated-ability chaining with `ActivatedAbilityDef`, effect fn takes `ctx: &ActivationContext`):
```rust
{FS_MIND_STONE}
```

DECOMPOSE the oracle text into independent abilities in printed order:
1. Printed static continuous abilities (no trigger word, no cost — 'Creatures you control get +1/+1', 'Goblins have haste', 'Spells cost {{1}} more', 'You may cast spells as though they had flash', 'Each player can't cast more than one spell each turn', 'Each land is a Swamp in addition to its other land types') → chain `.with_static(vec![...])` using `arcana_core::objects::NULL_OBJECT_ID` as the source and `Duration::WhileSourceOnBattlefield` (or `Duration::WhileControllerTurn`). Common `ContinuousEffect` builders that read their source live (import `ContinuousEffect, Duration` from `arcana_core::layers`): `filtered_pump` (use with `ObjectFilter::creature().controlled_by(ControllerConstraint::You)` for anthems — do NOT pass `anthem`/`keyword_anthem` to `.with_static`, since those hardcode a `PlayerId`), `filtered_pump_dynamic`, `filtered_pump_per_match`, `filtered_keyword`, `filtered_remove_keyword`, `filtered_cant_attack`, `filtered_cant_block`, `filtered_must_attack`, `filtered_lose_abilities`, `filtered_add_type`, `filtered_add_subtypes`, `filtered_set_base_pt`, `filtered_grant_triggered`, `filtered_grant_activated`, `filtered_dont_untap`, `untap_cap`, `filtered_max_blockers`, `attack_tax`, `spell_cost_modifier`, `ability_cost_modifier`, `max_hand_size`, `cast_as_though_flash`, `spell_cast_limit`, `play_from_top_of_library`. (For printed replacement statics — counter doubling, opponents enter tapped, damage prevention/doubling — chain `.with_replacement(ReplacementEffect {{ source: NULL_OBJECT_ID, id: 0, ..., duration: ReplacementDuration::WhileSourceOnBattlefield, state_gate: None }})` or `.with_replacements(vec![...])` directly on `CardDefinition`.)
2. Each 'When' / 'Whenever' / 'At' clause → `.with_triggered_ability(TriggeredAbilityDef {{ ... }})` with distinct `id` (1, 2, ...), effect fn `fn(state: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect>`.
3. Each '[cost]: [effect]' clause → `.with_activated_ability(ActivatedAbilityDef {{ ... }})` with `cost` from the ACTIVATION COST CATALOG and effect fn `fn(state: &GameState, ctx: &ActivationContext, reg: &CardRegistry) -> Vec<Effect>`.

{trigcat}

{paccess}

{actcost}

EFFECT FN BINDINGS — triggered effect fns receive `trig: &PendingTrigger`; activated effect fns receive `ctx: &ActivationContext` (which also carries `ctx.x_value: Option<u32>` and `ctx.sacrificed: Vec<ObjectId>` for `sacrifice_other` LKI via `script::last_known_power` / `script::last_known_toughness`). The shared catalog below writes `trig.<field>`; inside an activated fn use `ctx.<field>` identically.

{cat}

=== TARGET CARD ===
{spec}

BONES ARE AUTHORITATIVE AND COME ONLY FROM THE TARGET CARD SPEC ABOVE — transcribe verbatim: `mana_cost` into `ManaCost::parse(\"…\")`; `colors` = exact colored pips; `types` = exact `Type line` (`TypeLine::ENCHANTMENT.into()`, or `TypeLine(TypeLine::ARTIFACT | TypeLine::ENCHANTMENT)` for Artifact Enchantments like Bident of Thassa; no power/toughness); intern any subtypes after `—` (e.g. `Shrine`, `Background`, `Curse`); Legendary → `supertypes: SupertypeSet(SupertypeSet::LEGENDARY)`. Per-ability GAP (return `Vec::new()` + `// GAP: …`) when one ability is unexpressible, while still emitting every ability you CAN express. Never invent an `Effect` / `TriggerCondition` / `ActivationCost` / `ContinuousEffect` variant or field. Generate the Rust source. Output only the file contents.",
        spec = card_spec(card),
        trigcat = TRIGGER_CONDITION_CATALOG,
        paccess = TRIGGER_PENDING_ACCESSORS,
        actcost = ACTIVATION_COST_CATALOG,
        cat = effect_catalog("trig"),
        FS_UNDERWORLD_DREAMS = FS_UNDERWORLD_DREAMS,
        FS_GLORIOUS_ANTHEM = FS_GLORIOUS_ANTHEM,
        FS_MIND_STONE = FS_MIND_STONE,
    )
}

// =============================================================================
// tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    /// A shape's name is how a row carries it between the program that
    /// writes prompts and the one that checks cards, so each name is
    /// one shape's and reads back as that shape.
    #[test]
    fn every_shape_reads_back_from_its_name() {
        for shape in PromptShape::ALL {
            assert_eq!(PromptShape::from_name(shape.name()), Some(shape));
            assert_eq!(shape.name(), format!("{shape:?}"), "the name is the variant's");
        }
        assert_eq!(PromptShape::from_name("NoSuchShape"), None);
    }

    /// The line of the system prompt that says what variants `name` has,
    /// up to the end of its first sentence.
    fn variants_said_of(name: &str) -> &'static str {
        let line = SYSTEM_PROMPT
            .lines()
            .find(|l| l.starts_with(&format!("- `{name}` has exactly")))
            .unwrap_or_else(|| panic!("the prompt says what variants `{name}` has"));
        &line[..line.find(". ").unwrap_or(line.len())]
    }

    /// The prompt goes out with every card and told the model of a
    /// fourth `TargetChoice` variant, `ChosenColor(_)`, that the enum
    /// never had (roadmap A1.5hr). The match below has no wildcard arm,
    /// so a variant added to the engine stops this test compiling until
    /// the prompt and the list here are brought up to date together.
    #[test]
    fn the_system_prompt_names_the_variants_target_choice_has() {
        use arcana_core::targets::TargetChoice;
        fn variant(t: &TargetChoice) -> &'static str {
            match t {
                TargetChoice::Object(_) => "`Object(",
                TargetChoice::Player(_) => "`Player(",
                TargetChoice::ObjectOrPlayer(_) => "`ObjectOrPlayer(",
            }
        }
        let _ = variant;
        let said = variants_said_of("TargetChoice");
        for name in ["`Object(", "`Player(", "`ObjectOrPlayer("] {
            assert!(said.contains(name), "the prompt names {name}..)`: {said}");
        }
        assert_eq!(said.matches("(").count(), 3, "three variants and no more: {said}");
        assert!(said.contains("THREE"), "{said}");
        assert!(!SYSTEM_PROMPT.contains("ChosenColor(_)"), "a variant the enum does not have");
    }

    /// The same line for `OptionalPaymentKind` said the enum had only
    /// `Mana` and `Life` and that a sacrifice or a discard was a gap,
    /// months after the engine gained both and energy; 70 landed cards
    /// use them. Exhaustive like the test above.
    #[test]
    fn the_system_prompt_names_the_variants_optional_payment_kind_has() {
        use arcana_core::actions::{OptionalPaymentKind, SacrificeFilter};
        fn variant(k: &OptionalPaymentKind) -> &'static str {
            match k {
                OptionalPaymentKind::Mana(_) => "`Mana(",
                OptionalPaymentKind::Life(_) => "`Life(",
                OptionalPaymentKind::Energy(_) => "`Energy(",
                OptionalPaymentKind::Sacrifice(_) => "`Sacrifice(",
                OptionalPaymentKind::Discard(_) => "`Discard(",
            }
        }
        fn class(f: SacrificeFilter) -> &'static str {
            match f {
                SacrificeFilter::Permanent => "`SacrificeFilter::Permanent`",
                SacrificeFilter::Creature => "`Creature`",
                SacrificeFilter::Artifact => "`Artifact`",
                SacrificeFilter::Enchantment => "`Enchantment`",
                SacrificeFilter::Land => "`Land`",
                SacrificeFilter::CreatureOrArtifact => "`CreatureOrArtifact`",
                SacrificeFilter::NonLand => "`NonLand`",
            }
        }
        let _ = variant;
        let said = variants_said_of("OptionalPaymentKind");
        for name in ["`Mana(", "`Life(", "`Energy(", "`Sacrifice(", "`Discard("] {
            assert!(said.contains(name), "the prompt names {name}..)`: {said}");
        }
        assert_eq!(said.matches("(").count(), 5, "five variants and no more: {said}");
        assert!(said.contains("FIVE"), "{said}");
        let line = SYSTEM_PROMPT.lines().find(|l| l.starts_with(said)).unwrap();
        for f in [
            SacrificeFilter::Permanent, SacrificeFilter::Creature, SacrificeFilter::Artifact,
            SacrificeFilter::Enchantment, SacrificeFilter::Land,
            SacrificeFilter::CreatureOrArtifact, SacrificeFilter::NonLand,
        ] {
            assert!(line.contains(class(f)), "the prompt names {}: {line}", class(f));
        }
        // A card may import only what the canonical prelude lists.
        assert!(SYSTEM_PROMPT.contains("use arcana_core::actions::SacrificeFilter;"));
    }

    /// The few-shot card is its file from the first line of its description:
    /// the license header is not shown, and nothing else is taken off.
    #[test]
    fn few_shot_cards_come_without_the_license_header() {
        let file = include_str!("../../arcana-cards/src/lea/grizzly_bears.rs");
        assert!(file.starts_with("// SPDX-FileCopyrightText: "));
        assert_eq!(FS_GRIZZLY_BEARS, file.splitn(3, '\n').nth(2).unwrap());
        assert_eq!(without_license_header("//! A card.\n"), "//! A card.\n");
        assert!(FS_CHANDRA_PYROMASTER.starts_with("//! "));
    }

    use std::collections::HashMap;

    fn mk_card(configure: impl FnOnce(&mut Card)) -> Card {
        let mut c = Card {
            id: "test-id".into(),
            oracle_id: "test-oracle".into(),
            name: "Test Card".into(),
            mana_cost: Some("{1}".into()),
            cmc: 1.0,
            type_line: "Instant".into(),
            oracle_text: Some(String::new()),
            power: None,
            toughness: None,
            loyalty: None,
            defense: None,
            colors: vec![],
            color_identity: vec![],
            keywords: vec![],
            produced_mana: None,
            legalities: {
                let mut m = HashMap::new();
                m.insert("standard".into(), "legal".into());
                m
            },
            rarity: "common".into(),
            set: "tst".into(),
            layout: "normal".into(),
            card_faces: None,
        };
        configure(&mut c);
        c
    }

    // --- shape selection ------------------------------------------------

    #[test]
    fn t1_vanilla_creature_routes_to_vanilla_shape() {
        let c = mk_card(|c| {
            c.name = "Nyxborn Brute".into();
            c.type_line = "Enchantment Creature — Minotaur".into();
            c.oracle_text = Some(String::new());
            c.power = Some("5".into());
            c.toughness = Some("4".into());
        });
        let p = render_prompt(&c, Tier::One).expect("T1 vanilla yields a prompt");
        assert_eq!(p.shape, PromptShape::VanillaCreature);
    }

    #[test]
    fn t1_basic_land_returns_unsupported_basic_land() {
        // Basic lands hit T1 via is_basic_land, but aren't bake-off
        // targets. `is_vanilla_creature` is false, so select_shape
        // returns the BasicLand variant for pipeline bucketing.
        let c = mk_card(|c| {
            c.name = "Mountain".into();
            c.type_line = "Basic Land — Mountain".into();
            c.oracle_text = Some("({T}: Add {R}.)".into());
            c.mana_cost = None;
        });
        assert_eq!(
            render_prompt(&c, Tier::One).unwrap_err(),
            Unsupported::BasicLand
        );
    }

    #[test]
    fn t2_french_vanilla_creature_routes_to_french_vanilla() {
        let c = mk_card(|c| {
            c.name = "Wind Drake".into();
            c.type_line = "Creature — Drake".into();
            c.oracle_text = Some("Flying".into());
            c.keywords = vec!["Flying".into()];
            c.power = Some("2".into());
            c.toughness = Some("2".into());
        });
        let p = render_prompt(&c, Tier::Two).expect("T2 creature yields a prompt");
        assert_eq!(p.shape, PromptShape::FrenchVanillaCreature);
    }

    #[test]
    fn t2_instant_routes_to_single_effect_spell() {
        let c = mk_card(|c| {
            c.name = "Shock".into();
            c.type_line = "Instant".into();
            c.oracle_text = Some("Shock deals 2 damage to any target.".into());
        });
        let p = render_prompt(&c, Tier::Two).expect("T2 spell yields a prompt");
        assert_eq!(p.shape, PromptShape::SingleEffectSpell);
    }

    #[test]
    fn t2_artifact_routes_to_activated_artifact() {
        // Wave 1: non-creature artifacts route to the
        // ActivatedArtifact pack instead of the legacy refusal.
        let c = mk_card(|c| {
            c.name = "Mystery Artifact".into();
            c.type_line = "Artifact".into();
            c.oracle_text = Some("Some static ability.".into());
        });
        let p = render_prompt(&c, Tier::Two).expect("artifact now renders");
        assert_eq!(p.shape, PromptShape::ActivatedArtifact);
    }

    #[test]
    fn t3_creature_routes_to_triggered() {
        let c = mk_card(|c| {
            c.name = "Phantom Helper".into();
            c.type_line = "Creature — Spirit".into();
            c.oracle_text = Some("When Phantom Helper enters, draw a card.".into());
            c.power = Some("2".into());
            c.toughness = Some("2".into());
        });
        let p = render_prompt(&c, Tier::Three).expect("T3 creature yields a prompt");
        assert_eq!(p.shape, PromptShape::TriggeredAbilityCreature);
    }

    #[test]
    fn t3_activated_artifact_routes_to_activated_artifact() {
        // Wave 1: was NoFewShotForShape("non-creature permanent").
        let c = mk_card(|c| {
            c.name = "Icy Manipulator".into();
            c.type_line = "Artifact".into();
            c.oracle_text = Some("{1}, {T}: Tap target permanent.".into());
        });
        let p = render_prompt(&c, Tier::Three).expect("artifact now renders");
        assert_eq!(p.shape, PromptShape::ActivatedArtifact);
        assert!(p.user.contains("Mind Stone"), "Mind Stone few-shot");
        assert!(p.user.contains("ACTIVATION COST CATALOG"));
        assert!(p.user.contains("TRIGGER CONDITION CATALOG"));
        assert!(!p.user.contains("{BINDING}"), "BINDING marker substituted");
    }

    #[test]
    fn t3_activated_only_creature_routes_to_activated() {
        // A creature whose sole ability is activated (a mana dork)
        // routes to the ActivatedAbilityCreature few-shot pack
        // (Pass 2 — previously this was deferred as NoFewShotForShape).
        let c = mk_card(|c| {
            c.name = "Llanowar Elves".into();
            c.type_line = "Creature — Elf Druid".into();
            c.oracle_text = Some("{T}: Add {G}.".into());
            c.power = Some("1".into());
            c.toughness = Some("1".into());
        });
        let p = render_prompt(&c, Tier::Three)
            .expect("activated-only T3 creature now renders");
        assert_eq!(p.shape, PromptShape::ActivatedAbilityCreature);
        // The activated few-shots (Llanowar Elves, Prodigal Sorcerer)
        // must be embedded in the user prompt.
        assert!(p.user.contains("Llanowar Elves"));
        assert!(p.user.contains("Prodigal Sorcerer"));
        assert!(p.user.contains("ACTIVATION COST CATALOG"));
    }

    #[test]
    fn t4_and_t5_return_tier_out_of_scope() {
        // Non-normal layouts (e.g. split, meld) and non-card types stay
        // out of automated scope at T4/T5; normal-layout non-creatures
        // now route to Wave-4 packs.
        let c = mk_card(|c| {
            c.layout = "meld".into();
            c.oracle_text = Some("Anything".into());
        });
        assert_eq!(
            render_prompt(&c, Tier::Four).unwrap_err(),
            Unsupported::TierOutOfScope(Tier::Four)
        );
        assert_eq!(
            render_prompt(&c, Tier::Five).unwrap_err(),
            Unsupported::TierOutOfScope(Tier::Five)
        );
    }

    #[test]
    fn unsupported_display_is_human_readable() {
        assert!(Unsupported::BasicLand.to_string().contains("basic land"));
        assert!(Unsupported::TierOutOfScope(Tier::Four)
            .to_string()
            .contains("T4"));
        let s = Unsupported::NoFewShotForShape {
            tier: Tier::Three,
            detail: "non-creature permanent",
        }
        .to_string();
        assert!(s.contains("T3"));
        assert!(s.contains("non-creature permanent"));
    }

    // --- rendered prompt content ----------------------------------------

    #[test]
    fn rendered_prompt_has_system_and_user_bodies() {
        let c = mk_card(|c| {
            c.name = "Shock".into();
            c.type_line = "Instant".into();
            c.oracle_text = Some("Shock deals 2 damage to any target.".into());
        });
        let p = render_prompt(&c, Tier::Two).expect("ok");
        assert!(!p.system.is_empty(), "system prompt must not be empty");
        assert!(!p.user.is_empty(), "user prompt must not be empty");
        // System prompt must name the output shape so the model
        // understands what file to produce.
        assert!(p.system.contains("fn register"), "system must mention register fn");
        assert!(p.system.contains("CardRegistry"), "system must mention CardRegistry");
    }

    #[test]
    fn user_prompt_includes_target_card_fields() {
        let c = mk_card(|c| {
            c.name = "Shock".into();
            c.mana_cost = Some("{R}".into());
            c.type_line = "Instant".into();
            c.oracle_text = Some("Shock deals 2 damage to any target.".into());
            c.colors = vec!["R".into()];
        });
        let p = render_prompt(&c, Tier::Two).expect("ok");
        assert!(p.user.contains("Shock"), "target name must appear in user prompt");
        assert!(p.user.contains("{R}"), "target cost must appear in user prompt");
        assert!(p.user.contains("Instant"), "type line must appear");
        assert!(p.user.contains("deals 2 damage"), "oracle text must appear");
    }

    #[test]
    fn vanilla_prompt_embeds_grizzly_bears_source() {
        let c = mk_card(|c| {
            c.name = "Some Vanilla Bear".into();
            c.type_line = "Creature — Bear".into();
            c.oracle_text = Some(String::new());
            c.power = Some("3".into());
            c.toughness = Some("3".into());
        });
        let p = render_prompt(&c, Tier::One).expect("ok");
        assert!(p.user.contains("Grizzly Bears"), "few-shot must include Grizzly Bears");
        assert!(
            p.user.contains("fn register(reg: &mut CardRegistry)"),
            "few-shot must include the register signature"
        );
    }

    #[test]
    fn french_vanilla_prompt_embeds_both_references() {
        let c = mk_card(|c| {
            c.name = "Hardy Drake".into();
            c.type_line = "Creature — Drake".into();
            c.oracle_text = Some("Flying, vigilance".into());
            c.keywords = vec!["Flying".into(), "Vigilance".into()];
            c.power = Some("3".into());
            c.toughness = Some("3".into());
        });
        let p = render_prompt(&c, Tier::Two).expect("ok");
        assert!(p.user.contains("Serra Angel"), "Serra Angel few-shot");
        assert!(p.user.contains("Giant Spider"), "Giant Spider few-shot");
        assert!(
            p.user.contains("Keywords (Scryfall-parsed): Flying, Vigilance"),
            "keyword list must appear in spec"
        );
    }

    #[test]
    fn spell_prompt_embeds_all_references_and_effect_catalog() {
        let c = mk_card(|c| {
            c.name = "Disenchant".into();
            c.type_line = "Instant".into();
            c.oracle_text = Some("Destroy target artifact or enchantment.".into());
        });
        let p = render_prompt(&c, Tier::Two).expect("ok");
        assert!(p.user.contains("Lightning Bolt"));
        assert!(p.user.contains("Murder"));
        assert!(p.user.contains("Counterspell"));
        assert!(p.user.contains("Preordain"));
        assert!(p.user.contains("Servo Exhibition"));
        // The engine-derived allowlist must be present with the
        // high-frequency variants the diagnostic flagged.
        assert!(p.user.contains("ENGINE EFFECT CATALOG"));
        for v in ["Effect::CreateToken", "Effect::Pump",
                  "Effect::ExilePermanent", "Effect::Discard",
                  "Effect::ReturnFromGraveyardToBattlefield",
                  "Effect::ForEach", "Effect::Fight"] {
            assert!(p.user.contains(v), "catalog must list {v}");
        }
        // Tier-1 card-scripting prelude must be exposed for
        // resolution-time computed amounts / filtered board sets.
        assert!(p.user.contains("CARD SCRIPTING"));
        for h in ["script::count_matching", "script::ids_matching",
                  "script::power_of", "script::hand_size",
                  "script::subtype_filter", ".with_max_cmc(",
                  "use arcana_core::script;"] {
            assert!(p.user.contains(h), "scripting block must list {h}");
        }
    }

    #[test]
    fn triggered_prompt_embeds_both_references() {
        let c = mk_card(|c| {
            c.name = "Phantom Helper".into();
            c.type_line = "Creature — Spirit".into();
            c.oracle_text = Some("When Phantom Helper enters, draw a card.".into());
            c.power = Some("2".into());
            c.toughness = Some("2".into());
        });
        let p = render_prompt(&c, Tier::Three).expect("ok");
        assert!(p.user.contains("Elvish Visionary"));
        assert!(p.user.contains("Young Pyromancer"));
    }

    #[test]
    fn triggered_prompt_embeds_trigger_and_effect_catalogs() {
        let c = mk_card(|c| {
            c.name = "Phantom Helper".into();
            c.type_line = "Creature — Spirit".into();
            c.oracle_text = Some("When Phantom Helper dies, draw a card.".into());
            c.power = Some("2".into());
            c.toughness = Some("2".into());
        });
        let p = render_prompt(&c, Tier::Three).expect("ok");
        // Trigger-condition catalog — so the model picks an existing
        // variant instead of inventing one (the dominant T3 L1 failure).
        assert!(p.user.contains("TRIGGER CONDITION CATALOG"));
        for v in ["TriggerCondition::SelfDies", "TriggerCondition::SelfPutIntoGraveyardFromBattlefield",
                  "TriggerCondition::StepBegins",
                  "TriggerCondition::ZoneChange", "TriggerCondition::DamageDealt"] {
            assert!(p.user.contains(v), "trigger catalog must list {v}");
        }
        // Shared effect catalog + script prelude, binding-resolved to `trig`.
        assert!(p.user.contains("ENGINE EFFECT CATALOG"));
        assert!(p.user.contains("CARD SCRIPTING"));
        assert!(p.user.contains("Effect::CreateToken"));
        assert!(p.user.contains("script::count_matching"));
        assert!(p.user.contains("trig.controller"), "binding resolved to trig");
        // The {BINDING} marker must be fully substituted — no leak.
        assert!(!p.user.contains("{BINDING}"), "BINDING marker not substituted");
    }

    // --- retry prompt ---------------------------------------------------

    fn mk_error(file: &str, line: u32, col: u32, code: Option<&str>, level: &str, msg: &str) -> CompileError {
        CompileError {
            file: file.to_string(),
            line,
            column: col,
            level: level.to_string(),
            code: code.map(String::from),
            message: msg.to_string(),
        }
    }

    #[test]
    fn retry_prompt_embeds_previous_code_and_errors() {
        let c = mk_card(|c| {
            c.name = "Shock".into();
            c.type_line = "Instant".into();
            c.oracle_text = Some("Shock deals 2 damage to any target.".into());
        });
        let previous_code = "pub fn register() { /* broken */ }";
        let errors = [mk_error(
            "src/generated/_scratch/candidate.rs",
            3, 17,
            Some("E0425"),
            "error",
            "cannot find function `missing_fn` in this scope",
        )];
        let prev = PreviousAttempt { code: previous_code, errors: &errors };
        let p = render_retry_prompt(&c, Tier::Two, &prev).expect("ok");

        // Keeps original few-shot context.
        assert!(p.user.contains("Lightning Bolt"), "retry keeps original few-shots");
        assert!(p.user.contains("Shock"), "retry keeps target card");

        // Appends the retry block.
        assert!(p.user.contains("PREVIOUS ATTEMPT"));
        assert!(p.user.contains(previous_code));
        assert!(p.user.contains("COMPILE ERRORS"));
        assert!(p.user.contains("E0425"));
        assert!(p.user.contains("cannot find function `missing_fn`"));
        assert!(p.user.contains("Output only the Rust source"));
    }

    #[test]
    fn retry_prompt_handles_empty_error_list() {
        // Some failures (particularly syntax errors) surface zero
        // structured CompileError rows — verify returns FailedInCandidate
        // with an empty error vec is unlikely but possible. The retry
        // prompt should degrade gracefully, not panic or produce an
        // empty error block.
        let c = mk_card(|c| {
            c.name = "Shock".into();
            c.type_line = "Instant".into();
            c.oracle_text = Some("Shock deals 2 damage to any target.".into());
        });
        let prev = PreviousAttempt {
            code: "this is not valid rust }",
            errors: &[],
        };
        let p = render_retry_prompt(&c, Tier::Two, &prev).expect("ok");
        assert!(p.user.contains("no structured errors captured"));
        assert!(p.user.contains("unbalanced braces"));
    }

    #[test]
    fn retry_prompt_respects_unsupported_shapes() {
        // A retry for an out-of-scope card (Tier::Four/Five) is still
        // Unsupported. Use a TRANSFORM-layout planeswalker: single-faced
        // PWs now route to the Planeswalker shape, but transform/MDFC PW
        // faces stay refused (and Battle/Saga/Class are layout-dispatched
        // before the tier guard, so they'd route regardless of tier).
        let c = mk_card(|c| {
            c.name = "Some Planeswalker".into();
            c.type_line = "Legendary Planeswalker — Test".into();
            c.layout = "transform".into();
            c.loyalty = Some("4".into());
            c.oracle_text = Some(
                "+1: Do a thing.\n-2: Do another thing.".into());
        });
        let prev = PreviousAttempt { code: "", errors: &[] };
        assert!(render_retry_prompt(&c, Tier::Four, &prev).is_err());
    }

    #[test]
    fn format_compile_error_is_single_line() {
        let err = mk_error(
            "src/generated/_scratch/candidate.rs",
            14, 5,
            Some("E0308"),
            "error",
            "mismatched types",
        );
        let s = format_compile_error(&err);
        assert!(!s.contains('\n'), "formatter must produce exactly one line");
        assert!(s.contains("E0308"));
        assert!(s.contains("mismatched types"));
        assert!(s.contains("14:5"));
    }

    #[test]
    fn format_compile_error_handles_missing_code() {
        // Syntax errors often have no rustc error code. The formatter
        // should substitute a `-` sentinel, not panic.
        let err = mk_error(
            "src/generated/_scratch/candidate.rs",
            10, 1,
            None,
            "error",
            "expected `}`, found `fn`",
        );
        let s = format_compile_error(&err);
        assert!(s.contains("[-]"), "missing code should render as `-`; got: {s}");
    }

    #[test]
    fn prompt_respects_multi_face_oracle_text() {
        // Adventure / split cards have per-face oracle text. The
        // prompt's spec block should surface `effective_oracle_text`,
        // not the frequently-None top-level field.
        use crate::scryfall::CardFace;
        let c = mk_card(|c| {
            c.name = "Cleaver Titan // Smash".into();
            c.type_line = "Creature — Giant".into();
            c.oracle_text = None;
            c.layout = "adventure".into();
            c.power = Some("4".into());
            c.toughness = Some("3".into());
            c.card_faces = Some(vec![
                CardFace {
                    name: "Cleaver Titan".into(),
                    mana_cost: Some("{2}{R}".into()),
                    type_line: Some("Creature — Giant".into()),
                    oracle_text: Some("When Cleaver Titan enters, draw a card.".into()),
                    power: Some("4".into()),
                    toughness: Some("3".into()),
                    loyalty: None,
                    defense: None,
                    colors: Some(vec!["R".into()]),
                },
                CardFace {
                    name: "Smash".into(),
                    mana_cost: Some("{1}{R}".into()),
                    type_line: Some("Instant — Adventure".into()),
                    oracle_text: Some("Smash deals 2 damage to any target.".into()),
                    power: None,
                    toughness: None,
                    loyalty: None,
                    defense: None,
                    colors: Some(vec!["R".into()]),
                },
            ]);
        });
        // Manually force shape to triggered — this test is about
        // oracle-text surfacing, not classifier routing.
        let p = render_prompt(&c, Tier::Three).expect("ok");
        assert!(
            p.user.contains("When Cleaver Titan enters"),
            "front-face text must surface in the prompt"
        );
    }

    /// The spec gives every number the model must transcribe (A1.5fr).
    #[test]
    fn spec_gives_loyalty_defense_and_the_other_face() {
        use crate::scryfall::CardFace;
        let face = |name: &str| CardFace {
            name: name.into(),
            mana_cost: None,
            type_line: Some("Creature — Werewolf".into()),
            oracle_text: None,
            power: Some("3".into()),
            toughness: Some("3".into()),
            loyalty: None,
            defense: None,
            colors: Some(vec!["R".into()]),
        };
        let walker = card_spec(&mk_card(|c| c.loyalty = Some("3".into())));
        assert!(walker.contains("\nLoyalty: 3\n"), "{walker}");
        // A battle's defense is on its front face.
        let battle = card_spec(&mk_card(|c| {
            c.layout = "transform".into();
            c.card_faces = Some(vec![CardFace { defense: Some("4".into()), ..face("Invasion") }, face("Back")]);
        }));
        assert!(battle.contains("\nDefense: 4\n"), "{battle}");
        let werewolf = card_spec(&mk_card(|c| {
            c.power = Some("2".into());
            c.toughness = Some("2".into());
            c.card_faces = Some(vec![face("Kruin Outlaw"), face("Terror of Kruin Pass")]);
        }));
        assert!(werewolf.contains("Power/Toughness: 2/2\n"), "{werewolf}");
        assert!(werewolf.contains(
            "\nOther face: Terror of Kruin Pass; type line Creature — Werewolf; power/toughness 3/3; colors R\n"
        ), "{werewolf}");
        let plain = card_spec(&mk_card(|_| {}));
        assert!(!plain.contains("Loyalty") && !plain.contains("Defense") && !plain.contains("Other face"), "{plain}");
    }

    // --- Wave-1 shapes ----------------------------------------------

    #[test]
    fn triggered_enchantment_routes_and_renders() {
        let c = mk_card(|c| {
            c.name = "Nightmare Visions".into();
            c.mana_cost = Some("{2}{B}".into());
            c.type_line = "Enchantment".into();
            c.oracle_text = Some(
                "At the beginning of your upkeep, each opponent loses 1 life.".into(),
            );
            c.colors = vec!["B".into()];
        });
        let p = render_prompt(&c, Tier::Three).expect("triggered enchantment renders");
        assert_eq!(p.shape, PromptShape::TriggeredEnchantment);
        assert!(p.user.contains("Underworld Dreams"), "seed few-shot embedded");
        assert!(p.user.contains("Glorious Anthem"), "anthem reference embedded");
        assert!(p.user.contains("TRIGGER CONDITION CATALOG"));
        assert!(p.user.contains("ENGINE EFFECT CATALOG"));
        assert!(p.user.contains("Nightmare Visions"), "target card in spec");
        assert!(p.user.contains("each opponent loses 1 life"), "oracle in spec");
        assert!(!p.user.contains("{BINDING}"), "BINDING marker substituted");
    }

    #[test]
    fn activated_artifact_routes_and_renders() {
        let c = mk_card(|c| {
            c.name = "Hedron Battery".into();
            c.mana_cost = Some("{2}".into());
            c.type_line = "Artifact".into();
            c.oracle_text = Some(
                "{T}: Add {C}.\n{3}, {T}, Sacrifice Hedron Battery: Draw two cards.".into(),
            );
        });
        // The two-line mana-rock carve-out classifies this T3.
        assert_eq!(
            crate::classifier::classify(&c).tier,
            Tier::Three,
            "mana rock classifies T3 via the Wave-1 carve-out"
        );
        let p = render_prompt(&c, Tier::Three).expect("mana rock renders");
        assert_eq!(p.shape, PromptShape::ActivatedArtifact);
        assert!(p.user.contains("Mind Stone"));
        assert!(p.user.contains("ACTIVATION COST CATALOG"));
        assert!(p.user.contains("Hedron Battery"));
        assert!(!p.user.contains("{BINDING}"));
    }

    #[test]
    fn utility_land_routes_and_renders() {
        let c = mk_card(|c| {
            c.name = "Shadowy Backstreet".into();
            c.mana_cost = None;
            c.type_line = "Land — Gate".into();
            c.oracle_text = Some(
                "Shadowy Backstreet enters tapped.\n{T}: Add {U} or {B}.".into(),
            );
        });
        assert_eq!(
            crate::classifier::classify(&c).tier,
            Tier::Three,
            "tapland classifies T3 via the Wave-1 carve-out"
        );
        let p = render_prompt(&c, Tier::Three).expect("land renders");
        assert_eq!(p.shape, PromptShape::UtilityLand);
        assert!(p.user.contains("Rogue's Passage"), "utility-land seed");
        assert!(p.user.contains("Dimir Guildgate"), "tapland seed");
        assert!(p.user.contains("EntersWithSpec::Tapped"));
        assert!(p.user.contains("mana_cost: None"), "land bones taught");
        assert!(p.user.contains("Shadowy Backstreet"));
        assert!(!p.user.contains("{BINDING}"));
    }

    #[test]
    fn equipment_routes_and_renders() {
        let c = mk_card(|c| {
            c.name = "Spiked Cleaver".into();
            c.mana_cost = Some("{1}".into());
            c.type_line = "Artifact — Equipment".into();
            c.oracle_text =
                Some("Equipped creature gets +2/+0.\nEquip {1}".into());
            c.keywords = vec!["Equip".into()];
        });
        assert_eq!(
            crate::classifier::classify(&c).tier,
            Tier::Three,
            "Equipment classifies T3 via the Wave-1 carve-out"
        );
        let p = render_prompt(&c, Tier::Three).expect("equipment renders");
        assert_eq!(p.shape, PromptShape::Equipment);
        assert!(p.user.contains("Bonesplitter"), "Bonesplitter few-shot");
        assert!(p.user.contains("with_equip"));
        assert!(p.user.contains("attached_pt"));
        assert!(p.user.contains("Spiked Cleaver"));
    }

    #[test]
    fn static_enchantment_routes_and_renders() {
        let c = mk_card(|c| {
            c.name = "Banner of Valor".into();
            c.mana_cost = Some("{1}{W}".into());
            c.type_line = "Enchantment".into();
            c.oracle_text = Some("Creatures you control get +1/+1.".into());
            c.colors = vec!["W".into()];
        });
        assert_eq!(
            crate::classifier::classify(&c).tier,
            Tier::Two,
            "single-line static enchantment classifies T2"
        );
        let p = render_prompt(&c, Tier::Two).expect("static enchantment renders");
        assert_eq!(p.shape, PromptShape::StaticEnchantment);
        assert!(p.user.contains("Glorious Anthem"));
        assert!(p.user.contains(".with_static("));
        assert!(p.user.contains("NULL_OBJECT_ID"));
        assert!(p.user.contains("filtered_pump"));
        assert!(p.user.contains("filtered_keyword"));
        assert!(p.user.contains("Banner of Valor"));
    }

    #[test]
    fn multi_ability_creature_routes_to_multi_shape() {
        let c = mk_card(|c| {
            c.name = "Two-Trick Pony".into();
            c.mana_cost = Some("{2}{G}".into());
            c.type_line = "Creature — Beast".into();
            c.power = Some("3".into());
            c.toughness = Some("3".into());
            c.colors = vec!["G".into()];
            c.oracle_text = Some(
                "Trample\nWhen Two-Trick Pony enters the battlefield, draw a card.\n\
                 {1}{G}: Two-Trick Pony gets +1/+1 until end of turn.".into());
        });
        let p = render_prompt(&c, Tier::Four).expect("multi-ability creature yields a prompt");
        assert_eq!(p.shape, PromptShape::MultiAbilityCreature);
        assert!(p.user.contains("with_triggered_ability")
            && p.user.contains("with_activated_ability")
            && p.user.contains("keywords"),
            "pack teaches keyword + triggered + activated composition");
    }

    #[test]
    fn planeswalker_routes_to_pw_shape() {
        let c = mk_card(|c| {
            c.name = "Jaya, Fiery Negotiator".into();
            c.mana_cost = Some("{2}{R}".into());
            c.type_line = "Legendary Planeswalker — Jaya".into();
            c.loyalty = Some("4".into());
            c.colors = vec!["R".into()];
            c.oracle_text = Some(
                "+1: Add {R}{R}{R}.\n+1: Jaya deals 2 damage to target creature.\n\
                 -8: You get an emblem.".into());
        });
        let p = render_prompt(&c, Tier::Three).expect("PW yields a prompt");
        assert_eq!(p.shape, PromptShape::Planeswalker);
        assert!(p.user.contains("is_loyalty_ability")
            && p.user.contains("add_self_counter"),
            "PW pack teaches the loyalty-ability idiom");
    }

    #[test]
    fn aura_routes_to_aura_shape() {
        // Wave-2: resolution-time attach landed, so Auras route to the
        // dedicated Aura pack instead of being refused.
        let c = mk_card(|c| {
            c.name = "Arcane Binding".into();
            c.mana_cost = Some("{1}{W}".into());
            c.type_line = "Enchantment — Aura".into();
            c.oracle_text =
                Some("Enchant creature. Enchanted creature gets +2/+2.".into());
        });
        let p = render_prompt(&c, Tier::Two).expect("Aura yields a prompt");
        assert_eq!(p.shape, PromptShape::Aura);
        assert!(p.user.contains("with_enchant"),
            "Aura pack teaches the with_enchant idiom");
    }

    #[test]
    fn activated_and_t4_enchantments_route_to_multi_ability_enchantment() {
        // Wave-4: activated enchantments (Shrines, Necropotence, etc.) and
        // T4 multi-line enchantments now route to MultiAbilityEnchantment.
        let activated = mk_card(|c| {
            c.name = "Strange Shrine".into();
            c.type_line = "Enchantment — Shrine".into();
            c.oracle_text =
                Some("{2}, Sacrifice Strange Shrine: Draw a card.".into());
        });
        let p = render_prompt(&activated, Tier::Three)
            .expect("activated enchantment renders");
        assert_eq!(p.shape, PromptShape::MultiAbilityEnchantment);
        assert!(p.user.contains("ACTIVATION COST CATALOG"));
        assert!(p.user.contains("TRIGGER CONDITION CATALOG"));
        assert!(p.user.contains("ENGINE EFFECT CATALOG"));
        assert!(p.user.contains(".with_static("));
        assert!(!p.user.contains("{BINDING}"));

        let multi = mk_card(|c| {
            c.name = "Hybrid Engine".into();
            c.type_line = "Enchantment".into();
            c.oracle_text = Some(
                "Creatures you control get +1/+1.\n\
                 Whenever a creature you control dies, draw a card.\n\
                 {1}{B}, Pay 2 life: Create a 1/1 black Skeleton creature token."
                    .into(),
            );
        });
        let p4 = render_prompt(&multi, Tier::Four)
            .expect("T4 multi-ability enchantment renders");
        assert_eq!(p4.shape, PromptShape::MultiAbilityEnchantment);
    }

    #[test]
    fn modal_x_and_multiline_spells_route_to_complex_spell() {
        let modal = mk_card(|c| {
            c.name = "Azorius Charm".into();
            c.mana_cost = Some("{W}{U}".into());
            c.type_line = "Instant".into();
            c.colors = vec!["W".into(), "U".into()];
            c.oracle_text = Some(
                "Choose one —\n\
                 • Creatures you control gain lifelink until end of turn.\n\
                 • Draw a card.\n\
                 • Put target attacking or blocking creature on top of its owner's library."
                    .into(),
            );
        });
        assert_eq!(crate::classifier::classify(&modal).tier, Tier::Four);
        let p = render_prompt(&modal, Tier::Four).expect("modal spell renders");
        assert_eq!(p.shape, PromptShape::ComplexSpell);
        assert!(p.user.contains(&effect_catalog("entry")));
        for expected in [
            "ModalSpec",
            "ModeClause",
            "dispatch_modal_effect",
            "with_mode_effects",
            "entry.x_value",
            "entry.kicked",
            "KeywordAbility::Flashback",
            "with_spell_cost_reduction",
            "with_additional_cost",
            "SpellAdditionalCost::either",
        ] {
            assert!(p.user.contains(expected), "ComplexSpell missing {expected}");
        }
        assert!(!p.user.contains("{BINDING}"));
        assert!(!p.user.contains("trig.source"));

        // {X} spell at T4 and non-heuristic normal instant at T5 both route to ComplexSpell.
        let fireball = mk_card(|c| {
            c.name = "Fireball".into();
            c.mana_cost = Some("{X}{R}".into());
            c.type_line = "Sorcery".into();
            c.oracle_text = Some("Fireball deals X damage to any target.".into());
        });
        assert_eq!(crate::classifier::classify(&fireball).tier, Tier::Four);
        assert_eq!(
            render_prompt(&fireball, Tier::Four).unwrap().shape,
            PromptShape::ComplexSpell
        );

        let t5_spell = mk_card(|c| {
            c.name = "Goading Wave".into();
            c.type_line = "Instant".into();
            c.oracle_text = Some("Goad target creature.".into());
        });
        assert_eq!(
            render_prompt(&t5_spell, Tier::Five).unwrap().shape,
            PromptShape::ComplexSpell
        );
    }

    #[test]
    fn t4_normal_permanents_route_to_their_packs() {
        let land = mk_card(|c| {
            c.name = "Surveil Dual".into();
            c.mana_cost = None;
            c.type_line = "Land — Island Swamp".into();
            c.oracle_text = Some(
                "Surveil Dual enters tapped.\n\
                 When Surveil Dual enters, surveil 1.\n\
                 {T}: Add {U} or {B}."
                    .into(),
            );
        });
        let lp = render_prompt(&land, Tier::Four).expect("T4 land renders");
        assert_eq!(lp.shape, PromptShape::UtilityLand);
        assert!(lp.user.contains("with_triggered_ability"));

        let artifact = mk_card(|c| {
            c.name = "Complex Rock".into();
            c.type_line = "Artifact".into();
            c.oracle_text = Some(
                "Line one.\nLine two.\n{T}: Add {C}.".into(),
            );
        });
        assert_eq!(
            render_prompt(&artifact, Tier::Four).unwrap().shape,
            PromptShape::ActivatedArtifact
        );

        let equip = mk_card(|c| {
            c.name = "Embercleave".into();
            c.type_line = "Legendary Artifact — Equipment".into();
            c.oracle_text = Some(
                "Flash\nThis spell costs {1} less to cast for each attacking creature you control.\nEquip {3}".into(),
            );
        });
        assert_eq!(
            render_prompt(&equip, Tier::Four).unwrap().shape,
            PromptShape::Equipment
        );

        let aura = mk_card(|c| {
            c.name = "Complex Aura".into();
            c.type_line = "Enchantment — Aura".into();
            c.oracle_text = Some(
                "Enchant creature\nEnchanted creature gets +1/+1.\nWhen enchanted creature dies, draw a card.".into(),
            );
        });
        assert_eq!(
            render_prompt(&aura, Tier::Four).unwrap().shape,
            PromptShape::Aura
        );
    }

    #[test]
    fn non_normal_and_non_card_types_stay_unsupported_at_t4_t5() {
        let split = mk_card(|c| {
            c.name = "Fire // Ice".into();
            c.layout = "split".into();
            c.type_line = "Instant // Instant".into();
            c.oracle_text = Some("Fire deals 2 damage.\n---\nTap target permanent.".into());
        });
        assert_eq!(
            render_prompt(&split, Tier::Four).unwrap_err(),
            Unsupported::TierOutOfScope(Tier::Four)
        );

        let conspiracy = mk_card(|c| {
            c.name = "Power Play".into();
            c.type_line = "Conspiracy".into();
            c.oracle_text = Some("You are the starting player.".into());
        });
        assert_eq!(
            render_prompt(&conspiracy, Tier::Five).unwrap_err(),
            Unsupported::TierOutOfScope(Tier::Five)
        );
    }

    #[test]
    fn basic_land_still_refused_not_utility_land() {
        // The UtilityLand route must not swallow basic lands — they
        // stay hand-written helpers.
        let c = mk_card(|c| {
            c.name = "Island".into();
            c.type_line = "Basic Land — Island".into();
            c.oracle_text = Some("({T}: Add {U}.)".into());
            c.mana_cost = None;
        });
        assert_eq!(
            render_prompt(&c, Tier::One).unwrap_err(),
            Unsupported::BasicLand
        );
    }

    #[test]
    fn saga_layout_still_beats_wave1_enchantment_routing() {
        // Saga/Class dispatch on layout BEFORE the Wave-1 type
        // routing; an enchantment — Saga must not become a
        // TriggeredEnchantment.
        let c = mk_card(|c| {
            c.name = "Epic Tale".into();
            c.type_line = "Enchantment — Saga".into();
            c.layout = "saga".into();
            c.oracle_text = Some(
                "I — Draw a card.\nII — Draw a card.\nIII — Discard your hand.".into(),
            );
        });
        let p = render_prompt(&c, Tier::Three).expect("saga renders");
        assert_eq!(p.shape, PromptShape::Saga);
        // The counter each turn is the engine's (CR 505.4, 715.3c). The
        // prompt used to ask for a trigger that adds one (A1.5lf).
        let saga = &p.user[..p.user.find("=== TARGET CARD ===").unwrap()];
        assert!(!saga.contains("add_lore_counter") && !saga.contains("phase: Phase::PreCombatMain"));
        assert!(saga.contains("author NEITHER") && saga.contains("chapter: Some(1)"));
    }

    /// Shape census over the live (cached) Scryfall oracle pool —
    /// prints how many cards route to each PromptShape and each
    /// Unsupported bucket. Ignored by default (needs the pool cache);
    /// run with `cargo test -p arcana-gen --lib -- --ignored
    /// --nocapture shape_census`.
    #[test]
    #[ignore]
    fn shape_census_live_pool() {
        use crate::scryfall::ScryfallPool;
        use std::collections::BTreeMap;
        let pool = ScryfallPool::load_default().expect("cached pool");
        let mut shapes: BTreeMap<String, usize> = BTreeMap::new();
        let mut refused: BTreeMap<String, usize> = BTreeMap::new();
        for card in pool.iter() {
            let tier = crate::classifier::classify(card).tier;
            match select_shape(card, tier) {
                Ok(s) => *shapes.entry(format!("{s:?}")).or_default() += 1,
                Err(e) => *refused.entry(e.to_string()).or_default() += 1,
            }
        }
        eprintln!("== shapes ==");
        for (s, n) in &shapes {
            eprintln!("  {s}: {n}");
        }
        eprintln!("== refused ==");
        for (s, n) in &refused {
            eprintln!("  {s}: {n}");
        }
    }

    /// Dump one rendered prompt per Wave-1 shape for human
    /// inspection. Ignored by default (writes outside the target
    /// dir); run explicitly with:
    /// `cargo test -p arcana-gen --lib -- --ignored dump_wave1`
    #[test]
    #[ignore]
    fn dump_wave1_sample_prompts() {
        let dir = std::path::Path::new("/tmp/wave1_prompts");
        std::fs::create_dir_all(dir).expect("mkdir");
        let cases: Vec<(&str, Card, Tier)> = vec![
            (
                "triggered_enchantment",
                mk_card(|c| {
                    c.name = "Underworld Dreams".into();
                    c.mana_cost = Some("{B}{B}{B}".into());
                    c.type_line = "Enchantment".into();
                    c.oracle_text = Some(
                        "Whenever an opponent draws a card, Underworld Dreams deals 1 damage to them.".into());
                    c.colors = vec!["B".into()];
                }),
                Tier::Three,
            ),
            (
                "activated_artifact",
                mk_card(|c| {
                    c.name = "Mind Stone".into();
                    c.mana_cost = Some("{1}".into());
                    c.type_line = "Artifact".into();
                    c.oracle_text = Some(
                        "{T}: Add {C}.\n{1}, {T}, Sacrifice Mind Stone: Draw a card.".into());
                }),
                Tier::Three,
            ),
            (
                "utility_land",
                mk_card(|c| {
                    c.name = "Rogue's Passage".into();
                    c.mana_cost = None;
                    c.type_line = "Land".into();
                    c.oracle_text = Some(
                        "{T}: Add {C}.\n{4}, {T}: Target creature can't be blocked this turn.".into());
                }),
                Tier::Three,
            ),
            (
                "equipment",
                mk_card(|c| {
                    c.name = "Bonesplitter".into();
                    c.mana_cost = Some("{1}".into());
                    c.type_line = "Artifact — Equipment".into();
                    c.oracle_text =
                        Some("Equipped creature gets +2/+0.\nEquip {1}".into());
                    c.keywords = vec!["Equip".into()];
                }),
                Tier::Three,
            ),
            (
                "static_enchantment",
                mk_card(|c| {
                    c.name = "Glorious Anthem".into();
                    c.mana_cost = Some("{1}{W}".into());
                    c.type_line = "Enchantment".into();
                    c.oracle_text =
                        Some("Creatures you control get +1/+1.".into());
                    c.colors = vec!["W".into()];
                }),
                Tier::Two,
            ),
        ];
        for (slug, card, tier) in cases {
            let p = render_prompt(&card, tier).expect("renders");
            let body = format!(
                "=== SHAPE: {:?} ===\n\n=== SYSTEM ===\n{}\n\n=== USER ===\n{}\n",
                p.shape, p.system, p.user,
            );
            std::fs::write(dir.join(format!("{slug}.txt")), body).expect("write");
        }
    }

    // --- PR A regressions: A1.5am, A1.5an, A1.5au, P2, P7, raw-brace guard ---

    #[test]
    fn prompts_never_reference_nonexistent_effect_set_pt() {
        // Regression test for A1.5am: the engine variant is `Effect::SetBasePT`,
        // never `Effect::SetPt`.
        assert!(!SYSTEM_PROMPT.contains("Effect::SetPt"));
        assert!(!ENGINE_EFFECT_CATALOG.contains("Effect::SetPt"));
        assert!(!ENGINE_EFFECT_CATALOG.contains("with SetPt"));
        assert!(ENGINE_EFFECT_CATALOG.contains("Effect::SetBasePT"));

        let spell = mk_card(|c| {
            c.name = "Ovinize".into();
            c.type_line = "Instant".into();
            c.oracle_text = Some("Target creature loses all abilities and has base power and toughness 0/1 until end of turn.".into());
        });
        let p = render_prompt(&spell, Tier::Two).expect("spell renders");
        assert!(!p.user.contains("Effect::SetPt"));
        assert!(!p.user.contains("with SetPt"));
        assert!(p.user.contains("Effect::SetBasePT"));
    }

    #[test]
    fn the_catalog_names_a_token_for_all_its_subtypes() {
        // A1.5ei: "its primary subtype" had some two hundred cards make a
        // "Soldier" where the card prints a Human Soldier.
        assert!(!ENGINE_EFFECT_CATALOG.contains("primary subtype"));
        assert!(ENGINE_EFFECT_CATALOG.contains("intern(\"Human Soldier\")"));
        assert!(ENGINE_EFFECT_CATALOG.contains("lookup(\"Festering Goblin\")")
            || ENGINE_EFFECT_CATALOG.contains("`\"Festering Goblin\"`"));
    }

    #[test]
    fn single_effect_spell_uses_shared_engine_effect_catalog() {
        // Regression test for A1.5an: `user_single_effect_spell` must render
        // from the single `ENGINE_EFFECT_CATALOG` source of truth via
        // `effect_catalog("entry")` rather than carrying a forked inline copy.
        let spell = mk_card(|c| {
            c.name = "Spell Pierce".into();
            c.type_line = "Instant".into();
            c.oracle_text = Some("Counter target noncreature spell unless its controller pays {2}.".into());
        });
        let p = render_prompt(&spell, Tier::Two).expect("spell renders");
        assert!(
            p.user.contains(&effect_catalog("entry")),
            "SingleEffectSpell prompt must embed effect_catalog(\"entry\") verbatim"
        );
        assert!(!p.user.contains("{BINDING}"), "BINDING marker leaked");
        assert!(!p.user.contains("trig.source"), "spell prompt must bind entry, not trig");
        for expected in [
            "Effect::Counter { target: id }",
            "Effect::CounterUnlessPays",
            "Effect::ExileSpell",
            "Effect::SacrificePermanent",
            "TargetFilter::AbilityOnStack",
            "TargetFilter::SingleGraveyard",
            "Effect::ChooseNFromZone",
            "Effect::ScheduleDelayedEffect",
            "Effect::ScheduleDelayedEffectOn",
            "Effect::CreateTokenAttackingSacEoc",
            "Effect::ScheduleFloatingTrigger",
            "script::graveyard_matching",
            "keep_until_end_of_turn",
            "keep_until_end_of_combat",
            "Effect::SearchLibrary",
            "NEVER write it as two `TutorTo*` effects",
            "TargetFilter::Permanent(..)",
            "Do NOT GAP subtype/supertype filters",
            "SupertypeSet::SNOW",
            "TypeLine::CREATURE | TypeLine::PLANESWALKER",
            "plain `CreateToken` + `DelayedAction` will NOT compose",
            "NOT for 'create a token then sacrifice it'",
            "Flickerwisp/Ghostway-class delayed blink",
            "NEVER write \"then return\" as a `DelayedAction` at `NextEndStep`",
            "Effect::ReturnFromExileAs { target: id, controller: None",
            "AT THE BEGINNING OF THE NEXT END STEP",
            "is written after the return with the SAME `id`",
            "Condition::ObjectMatches { object: id, filter: ObjectFilter::new().with_subtype_sym(spirit)",
            "NEVER by an `Effect::Tap`, `Effect::Transform` or `Effect::ChangeControl` after it",
            "on a graveyard return is NEVER dropped and NEVER left as a GAP",
            "(ONLY for a return with no rider",
            "script::all_players(state).into_iter().map",
            "script::target_controller(state, id, entry.controller)",
        ] {
            assert!(
                p.user.contains(expected),
                "shared effect catalog missing {expected}"
            );
        }
    }

    #[test]
    fn raw_catalogs_contain_no_escaped_format_braces() {
        // Raw string catalogs not passed through `format!`: literal `{{` / `}}`
        // would emit invalid Rust syntax into prompts.
        for (name, text) in [
            ("ENGINE_EFFECT_CATALOG", ENGINE_EFFECT_CATALOG),
            ("TRIGGER_CONDITION_CATALOG", TRIGGER_CONDITION_CATALOG),
            ("ACTIVATION_COST_CATALOG", ACTIVATION_COST_CATALOG),
        ] {
            assert!(!text.contains("{{"), "stray double-open brace in {name}");
            assert!(!text.contains("}}"), "stray double-close brace in {name}");
        }
    }

    #[test]
    fn test_drive_1_prompt_contradictions_and_apis_fixed() {
        // 1. TRIGGER_CONDITION_CATALOG no longer contradicts SYSTEM_PROMPT on intervening_if.
        assert!(!TRIGGER_CONDITION_CATALOG.contains("unless the oracle has an \"if\" clause — then `// GAP:`"));
        assert!(TRIGGER_CONDITION_CATALOG.contains("Some(my_condition)"));

        // 2. ENGINE_EFFECT_CATALOG no longer claims ForEach fails to substitute per-id
        //    or that ObjectFilter { name: None } matches nothing; documents CR 707.10 CopySpell controller.
        assert!(!ENGINE_EFFECT_CATALOG.contains("does NOT substitute per-id"));
        assert!(!ENGINE_EFFECT_CATALOG.contains("yields `None` and matches nothing"));
        assert!(!ENGINE_EFFECT_CATALOG.contains("currently preserves the copied spell's original controller"));
        assert!(ENGINE_EFFECT_CATALOG.contains("CR 707.10"));
        assert!(ENGINE_EFFECT_CATALOG.contains("Effect::CopySpellFor"));
        assert!(ENGINE_EFFECT_CATALOG.contains("Effect::CopyPermanentFor"));
        assert!(ENGINE_EFFECT_CATALOG.contains("script::last_known_power"));
        assert!(ENGINE_EFFECT_CATALOG.contains("script::last_known_toughness"));

        // 2b. All four static few-shot reference files use .with_static + NULL_OBJECT_ID (zero ETB installs).
        for (name, src) in [
            ("FS_GLORIOUS_ANTHEM", FS_GLORIOUS_ANTHEM),
            ("FS_HOLY_STRENGTH", FS_HOLY_STRENGTH),
            ("FS_PACIFISM", FS_PACIFISM),
            ("FS_BONESPLITTER", FS_BONESPLITTER),
        ] {
            assert!(src.contains(".with_static("), "{name} must use .with_static");
            assert!(src.contains("NULL_OBJECT_ID"), "{name} must use NULL_OBJECT_ID");
            assert!(
                !src.contains("InstallContinuousEffect"),
                "{name} must not use ETB InstallContinuousEffect"
            );
            assert!(
                !src.contains("SelfEntersBattlefield"),
                "{name} must not have an ETB trigger"
            );
            assert!(
                !src.contains("ContinuousEffect::anthem("),
                "{name} must not use fixed-player anthem"
            );
        }

        // 3. ACTIVATION_COST_CATALOG teaches cost_reduction and ctx.sacrificed.
        assert!(ACTIVATION_COST_CATALOG.contains("cost_reduction"));
        assert!(ACTIVATION_COST_CATALOG.contains("ctx.sacrificed"));
        assert!(ACTIVATION_COST_CATALOG.contains("script::was(state, id"));
        // A1.5ov: the card's own ability in the graveyard, its zone and its timing.
        assert!(ACTIVATION_COST_CATALOG.contains("WHILE IT IS IN THE GRAVEYARD: `activation_zone: ActivationZone::Graveyard`"));
        assert!(ACTIVATION_COST_CATALOG.contains("state.active_player() == you && state.turn.step == Step::Upkeep"));
        assert!(ACTIVATION_COST_CATALOG.contains("exile_graveyard_other: Some(ObjectFilter::new().with_types(TypeLine::ARTIFACT.into()))"));

        // 4. StaticEnchantment, Aura, and Equipment packs teach .with_static + NULL_OBJECT_ID
        //    instead of ETB InstallContinuousEffect / fixed-player anthem.
        let ench = mk_card(|c| {
            c.name = "Power Boost".into();
            c.mana_cost = Some("{2}{R}".into());
            c.type_line = "Enchantment".into();
            c.oracle_text = Some("Creatures you control get +1/+0.".into());
            c.colors = vec!["R".into()];
        });
        let ep = render_prompt(&ench, Tier::Two).expect("static ench");
        assert!(ep.user.contains(".with_static(vec!["));
        assert!(ep.user.contains("NULL_OBJECT_ID"));
        assert!(ep.user.contains("Never use `ContinuousEffect::anthem`"));
        assert!(ep.user.contains("ContinuousEffect::dont_untap(trig.source"));
        assert!(ep.user.contains("Duration::UntilNextUpkeepOf(p)"));

        let aura = mk_card(|c| {
            c.name = "Oblivion Crown".into();
            c.mana_cost = Some("{1}{B}".into());
            c.type_line = "Enchantment — Aura".into();
            c.oracle_text = Some(
                "Flash\nEnchant creature\nEnchanted creature has \"Discard a card: This creature gets +1/+1 until end of turn.\""
                    .into(),
            );
            c.colors = vec!["B".into()];
        });
        let ap = render_prompt(&aura, Tier::Three).expect("aura");
        assert!(ap.user.contains(".with_static(vec!["));
        assert!(ap.user.contains("NULL_OBJECT_ID"));
        assert!(ap.user.contains("ACTIVATION COST CATALOG"));
        assert!(ap.user.contains("discard_other"));

        let equip = mk_card(|c| {
            c.name = "Short Sword".into();
            c.mana_cost = Some("{1}".into());
            c.type_line = "Artifact — Equipment".into();
            c.oracle_text = Some("Equipped creature gets +1/+1.\nEquip {1}".into());
            c.keywords = vec!["Equip".into()];
        });
        let qp = render_prompt(&equip, Tier::Three).expect("equip");
        assert!(qp.user.contains(".with_static(vec!["));
        assert!(qp.user.contains("NULL_OBJECT_ID"));
        assert!(
            !qp.user.contains("install BOTH statics from the same ETB effect fn"),
            "Equipment pack must not instruct ETB InstallContinuousEffect for printed statics"
        );
        assert!(
            !qp.user.contains("the ETB install trigger per the rules above"),
            "Equipment pack footer must not instruct an ETB install trigger"
        );
        assert!(qp.user.contains("ContinuousEffect::add_supertypes"));
        assert!(qp.user.contains("ContinuousEffect::add_subtypes"));
        // A1.5ir: "becomes a Frog" without "in addition" sets.
        assert!(qp.user.contains("ContinuousEffect::set_creature_types"));
        for sym in ["ContinuousEffect::attached_set_creature_types", "ContinuousEffect::attached_set_colors"] {
            assert!(qp.user.contains(sym), "Equipment pack missing {sym}");
        }

        // 5. Heat Stroke ("At end of combat, ...") routes to TriggeredEnchantment, not StaticEnchantment.
        let hs = mk_card(|c| {
            c.name = "Heat Stroke".into();
            c.mana_cost = Some("{2}{R}".into());
            c.type_line = "Enchantment".into();
            c.oracle_text = Some(
                "At end of combat, destroy each creature that blocked or was blocked this turn."
                    .into(),
            );
            c.colors = vec!["R".into()];
        });
        let tier = crate::classifier::classify(&hs).tier;
        assert_eq!(tier, Tier::Three);
        assert_eq!(
            render_prompt(&hs, tier).expect("heat stroke").shape,
            PromptShape::TriggeredEnchantment
        );
    }

    #[test]
    fn prompts_expose_landed_engine_primitives() {
        // A1.5au + EntersWithSpec sync, P2 self cost reduction, with_static, Exert.
        for sym in [
            "EntersWithSpec::CountersFromX",
            "EntersWithSpec::CountersFromDelveCount",
            "EntersWithSpec::TappedUnlessControl",
            "EntersWithSpec::TappedUnlessControlCount",
            "EntersWithSpec::TappedUnlessAnyPlayerLifeAtMost",
            "EntersWithSpec::TappedUnlessPayLife",
            "EntersWithSpec::TappedUnlessReveal",
            "EntersWithSpec::ChooseColor",
            "ProtectionQuality::ChosenColor",
            "with_spell_cost_reduction",
            "with_additional_cost",
            "SpellAdditionalCost",
            "with_static",
            "with_replacement",
            "with_replacements",
            "with_exert_as_it_attacks",
            "KeywordAbility::Annihilator",
            "ProtectionQuality::ColoredSpells",
            "SourceCondition::Always",
            "SourceCondition::ControllerControlsAtLeast",
            "SelfModification::CantBeBlocked",
            "SelfModification::MustAttack",
            "SelfModification::DontUntap",
            "SelfModification::GrantKeyword",
            "SourceCondition::CountersAtLeast",
            "SelfModification::AddSubtypes",
        ] {
            assert!(
                SYSTEM_PROMPT.contains(sym),
                "SYSTEM_PROMPT missing landed primitive {sym}"
            );
        }
        // Plain "can't block" statics, on a card and on a token (A1.5mq).
        assert!(SYSTEM_PROMPT.contains("filtered_cant_block(NULL_OBJECT_ID, ObjectFilter::this_object(), Duration::WhileSourceOnBattlefield)"));
        assert!(ENGINE_EFFECT_CATALOG.contains("}.with_static(vec![ContinuousEffect::filtered_cant_block("));
        // "Whenever you attack" is once for the attack, not for each attacker (A1.5or).
        let hero = mk_card(|c| {
            c.name = "Attack Test".into();
            c.type_line = "Creature — Zombie".into();
            c.oracle_text = Some("Whenever you attack with one or more Zombies, draw that many cards.".into());
        });
        let attack = render_prompt(&hero, Tier::Three).expect("an attack trigger renders").user;
        for sym in ["TriggerCondition::you_attack()", "you_attack_with(ObjectFilter::creature(), 3)", "TriggerCondition::PlayerAttacks {",
            "TriggerCondition::PlayerIsAttacked {", "trig.declared_attackers(state, &"] {
            assert!(attack.contains(sym), "an attack trigger's prompt is missing {sym}");
        }
        assert!(!SYSTEM_PROMPT.contains("you attack WITH three or more"), "that is a condition now, not a gate");
        // "Another target": the source is left out of the target itself (A1.5kt).
        assert!(ENGINE_EFFECT_CATALOG.contains("ObjectFilter::creature().excluding_source()"));
        assert!(TRIGGER_PENDING_ACCESSORS.contains("filter.not_object"));
        // "You control enchanted creature" is a static ability (A1.5jm).
        let mind_control = mk_card(|c| {
            c.name = "Mind Control".into();
            c.mana_cost = Some("{3}{U}{U}".into());
            c.type_line = "Enchantment — Aura".into();
            c.oracle_text = Some("Enchant creature\nYou control enchanted creature.".into());
            c.colors = vec!["U".into()];
        });
        let aura = user_aura(&mind_control);
        assert!(aura.contains(
            "ContinuousEffect::attached_control(NULL_OBJECT_ID, Duration::WhileSourceOnBattlefield)"
        ));
        assert!(!aura.contains("SelfLeavesBattlefield"), "no trigger gives control back");
        let spell_cat = effect_catalog("entry");
        for sym in [
            "Effect::DigTopNTo",
            "DigDest::Battlefield",
            "Effect::CounterTo",
            "CounterDestination::Hand",
            "Effect::CreateTokenTapped",
            "Effect::CreateTokenAndAttach",
            "TargetCount::Between",
            ".other_than_earlier_targets()",
            ".other_than_source()",
        ] {
            assert!(
                spell_cat.contains(sym),
                "ENGINE_EFFECT_CATALOG missing landed primitive {sym}"
            );
        }

        // UtilityLand prompt exposes conditional tap-land variants.
        let land = mk_card(|c| {
            c.name = "Glacial Fortress".into();
            c.mana_cost = None;
            c.type_line = "Land".into();
            c.oracle_text = Some("Glacial Fortress enters tapped unless you control a Plains or an Island.\n{T}: Add {W} or {U}.".into());
        });
        let lp = render_prompt(&land, Tier::Three).expect("land renders");
        for sym in [
            "EntersWithSpec::TappedUnlessControl",
            "EntersWithSpec::TappedUnlessControlCount",
            "EntersWithSpec::TappedUnlessPayLife",
            "EntersWithSpec::TappedUnlessReveal",
        ] {
            assert!(lp.user.contains(sym), "UtilityLand prompt missing {sym}");
        }

        // StaticEnchantment prompt exposes P7 filtered_add_subtypes and newer filtered builders.
        let ench = mk_card(|c| {
            c.name = "Urborg Test".into();
            c.mana_cost = Some("{2}{B}".into());
            c.type_line = "Enchantment".into();
            c.oracle_text = Some("Each land is a Swamp in addition to its other land types.".into());
            c.colors = vec!["B".into()];
        });
        let ep = render_prompt(&ench, Tier::Two).expect("static enchantment renders");
        for sym in [
            "ContinuousEffect::filtered_add_subtypes",
            "ContinuousEffect::filtered_grant_activated",
            "ContinuousEffect::filtered_pump_dynamic",
            "ContinuousEffect::filtered_pump_per_match",
            "ContinuousEffect::filtered_lose_abilities",
            "ContinuousEffect::filtered_must_attack",
            "ContinuousEffect::cast_as_though_flash_for",
            ".with_replacement(",
            ".with_replacements(",
        ] {
            assert!(ep.user.contains(sym), "StaticEnchantment prompt missing {sym}");
        }
        assert!(
            !ep.user.contains("use an ETB trigger ONLY for `ReplacementEffect`"),
            "StaticEnchantment prompt still carries stale ETB replacement guidance"
        );

        // Aura prompt exposes attached_protection and ProtectionExemption for "doesn't remove" clauses.
        let aura = mk_card(|c| {
            c.name = "White Ward Test".into();
            c.mana_cost = Some("{W}".into());
            c.type_line = "Enchantment — Aura".into();
            c.oracle_text = Some("Enchant creature\nEnchanted creature has protection from white. This effect doesn't remove this Aura.".into());
            c.colors = vec!["W".into()];
        });
        let ap = render_prompt(&aura, Tier::Two).expect("aura renders");
        for sym in [
            "ContinuousEffect::attached_protection",
            "ProtectionExemption::SourceAura",
            "ProtectionExemption::AllAuras",
            "ChosenColorProtectionExemption::AlreadyAttachedControlled",
        ] {
            assert!(ap.user.contains(sym), "Aura prompt missing {sym}");
        }
        // A1.5ir: "is a black Skeleton" with no "in addition" sets the
        // creature types and the color, and the prompt says which is which.
        for sym in [
            "ContinuousEffect::attached_set_creature_types",
            "ContinuousEffect::attached_set_colors",
            "Never use the additive builder for a text that has no 'in addition'",
        ] {
            assert!(ap.user.contains(sym), "Aura prompt missing {sym}");
        }
        assert!(!ap.user.contains("[in addition]"), "the additive builders are not offered for a text that sets");
        // A1.5iu: card types and land types are set by their own builders.
        for sym in ["ContinuousEffect::attached_set_card_types", "ContinuousEffect::attached_set_land_types"] {
            assert!(ap.user.contains(sym), "Aura prompt missing {sym}");
        }
        assert!(
            !ap.user.contains("`attached_subtypes` + `attached_colors`"),
            "the animation line must not pair the additive builders with a text that sets"
        );

        // Shared ENGINE_EFFECT_CATALOG teaches Effect::May for costless "you may …" clauses.
        let cat = effect_catalog("trig");
        // A1.5ir: the shared catalog teaches the setting builder for "becomes a Frog".
        assert!(
            cat.contains("ContinuousEffect::set_creature_types(trig.source, id, subs"),
            "shared effect catalog missing set_creature_types"
        );
        for sym in ["ContinuousEffect::set_card_types(id, id, TypeLine::CREATURE.into()",
            "ContinuousEffect::set_land_types(trig.source, id, subs"]
        {
            assert!(cat.contains(sym), "shared effect catalog missing {sym}");
        }
        // A1.5iw: how long a land stays the type it was made.
        for sym in ["takes `Duration::Permanent`",
            "takes `Duration::WhileSourceOnBattlefield` with that permanent as the source (trig.source)"]
        {
            assert!(cat.contains(sym), "shared effect catalog missing {sym}");
        }
        // A1.5ji: what a returned card then is goes with the return.
        for sym in ["counters: vec![], becomes: vec![] }",
            "becomes: vec![Effect::InstallContinuousEffect { effect: ContinuousEffect::add_subtypes(NULL_OBJECT_ID, NULL_OBJECT_ID, subtypes, Duration::WhileSourceOnBattlefield) }"]
        {
            assert!(cat.contains(sym), "shared effect catalog missing {sym}");
        }
        assert!(
            cat.contains("Effect::May { player: trig.controller"),
            "shared effect catalog missing Effect::May guidance"
        );
    }

}
