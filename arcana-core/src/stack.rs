// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The stack: [`StackEntry`], cast-spell procedure (CR 601.2), and the
//! resolution pipeline (CR 608) with CR 608.2b target recheck plumbed
//! in.
//!
//! Addendum Section 6, Phase 1 Task #11. Depends on tasks 4 (objects),
//! 6 (state), 8 (actions), 9 (targets), 10 (priority).
//!
//! # Stack model
//!
//! The stack is a `Vec<StackEntry>` stored on [`GameState`]. Each entry
//! represents one spell or ability in mid-flight. The top of the stack
//! is the last element (LIFO).
//!
//! # Cast-spell pipeline (CR 601.2)
//!
//! Casting unfolds in six sub-steps. This module handles the ones that
//! mutate the stack or emit events; payment, target selection, and
//! mode/X choice all happen at the [`crate::actions::Action`] layer
//! before any helper here is called.
//!
//! ```text
//!   601.2a  Announce the spell  -> announce_spell_on_stack
//!   601.2b  Choose modes, X, targets, additional costs
//!                               -> encoded in Action::CastSpell
//!   601.2c  Pay costs           -> Task #12 (mana payment solver)
//!   601.2d  Legality check      -> caller (engine)
//!   601.2e  "The spell has been cast" -> emit_spell_cast
//!   601.2f  Resolution (later)  -> resolve_top / finalize_resolved_spell
//! ```
//!
//! # Resolution pipeline (CR 608)
//!
//! At resolution time the engine:
//!
//! 1. Takes the top-of-stack entry ([`GameState::pop_stack_entry`]).
//! 2. Rechecks each target against the spell's targeting requirements
//!    ([`recheck_stack_entry_targets`], CR 608.2b). If *every* target
//!    has become illegal and the spell had at least one target, the
//!    spell is countered by the rules and skips effect application
//!    ([`counter_resolved_spell`]).
//! 3. Otherwise executes the effect (the `CardRegistry` callback — not
//!    in Task #11 scope) and then finalizes the resolved spell or
//!    ability ([`finalize_resolved_spell`] /
//!    [`finalize_resolved_ability`]).
//!
//! # A note on object identity across zones
//!
//! CR 400.7 says that a card becomes a "new object" each time it
//! changes zones. For Phase 1 we keep the same [`ObjectId`] across the
//! hand → stack → graveyard/battlefield transitions; the
//! [`GameEvent::ZoneChange`] event carries both `object_id` and
//! `new_id` so the event stream is honest about the rule even when our
//! arena reuses the id. The `new_id == object_id` equivalence will be
//! revisited when triggers that care about the distinction land.

use serde::{Serialize, Deserialize};

use crate::events::{DamageTarget, GameEvent, MoveCause};
use crate::objects::{Characteristics, ObjectId};
use crate::state::GameState;
use crate::targets::{
    TargetLegality, TargetRequirement, TargetSelection,
    validate_targets_on_resolution,
};
use crate::types::*;
use crate::zones::Zone;

// =============================================================================
// StackEntry
// =============================================================================

/// One entry on the stack — either a spell mid-resolution or an
/// activated/triggered ability.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StackEntry {
    /// [`ObjectId`] of the stack object. For spells this is the same id
    /// as the card being cast (CR 400.7 caveat — see module docs).
    pub id: ObjectId,
    /// The physical card or permanent that owns this entry. For spells
    /// this equals [`Self::id`]; for abilities it's the permanent that
    /// activated / triggered the ability.
    pub source: ObjectId,
    /// Who controls this stack object. Usually the caster / activator.
    pub controller: PlayerId,
    pub kind: StackEntryKind,
    pub targets: TargetSelection,
    /// Mode selections (one entry per modal clause); empty for
    /// non-modal spells and abilities.
    pub modes: Vec<ModeChoice>,
    /// Chosen value of `{X}` if the spell or cost had one.
    pub x_value: Option<u32>,
    /// Snapshot of [`crate::state::GameState::storm_count`] at the
    /// moment this entry was put on the stack via the *cast* path
    /// (CR 702.40a). Storm reads this directly — N copies = the
    /// snapshot value (= "spells cast before this one this turn").
    /// Copies pushed via [`crate::effects::Effect::CopySpell`] inherit
    /// the original's value but never trigger storm again because
    /// they don't go through [`GameState::announce_spell_on_stack`].
    /// Non-spell entries (activated/triggered abilities) leave this 0.
    pub storm_count_at_cast: u32,
    /// Snapshot of the spell's targeting clauses, populated by
    /// [`GameState::announce_spell_on_stack`] from the registry. Lets
    /// [`crate::effects::Effect::CopySpell`] (and storm copies) push
    /// a [`crate::actions::ChoiceKind::ChooseTargets`] without needing
    /// registry access at effect-execution time. Empty for spells with
    /// no targets and for non-spell entries.
    ///
    /// Skipped by serde: [`crate::targets::TargetRequirement`] carries
    /// fn-pointer filters and isn't serializable. A deserialized
    /// stack entry comes back with this empty — copies made of it
    /// won't push a target-choice prompt. Replay paths that copy
    /// spells across a serialize boundary need to re-derive from the
    /// registry; Phase 2 doesn't exercise that path.
    #[serde(skip)]
    pub target_requirements: Vec<crate::targets::TargetRequirement>,
    /// Cast-time alternative-cost marker. Set by
    /// [`crate::engine::apply_cast_spell`] from the `Action::CastSpell`
    /// field. Controls where the entry goes on leaving the stack —
    /// [`crate::actions::CastModifier::Flashback`] routes to
    /// [`Zone::Exile`] via both [`Self::finalize_resolved_spell`] and
    /// [`Self::counter_resolved_spell`], covering the three exit
    /// paths (resolve, counter, fizzle — fizzle routes through
    /// `counter_resolved_spell`).
    #[serde(default)]
    pub cast_modifier: crate::actions::CastModifier,
    /// Snapshot of the card's `CardDefinition::enters_with` list,
    /// populated by [`GameState::announce_spell_on_stack`] from the
    /// registry. Lets [`Self::finalize_resolved_spell`] apply CR
    /// 121.6a "enters with" clauses without threading `&CardRegistry`
    /// through the resolution pipeline.
    ///
    /// Skipped by serde for the same reason as `target_requirements`:
    /// the spec currently serializes stack entries for replay without
    /// modeling fn-pointer/registry data. A deserialized entry comes
    /// back with this empty; cards with "enters with" clauses won't
    /// replay their counter-placement across a serialize boundary.
    /// Phase 2 doesn't exercise that path.
    #[serde(skip)]
    pub enters_with: Vec<crate::registry::EntersWithSpec>,
    /// Count of cards exiled to pay the cast's delve cost. Set by
    /// [`crate::engine::apply_cast_spell`] after delve validation
    /// succeeds; zero for casts that didn't use delve (including
    /// `Some(vec![])` — delve available but not elected — which is
    /// indistinguishable from no-delve at resolution time). Read by
    /// [`crate::registry::EntersWithSpec::CountersFromDelveCount`]
    /// (Murktide Regent).
    #[serde(default)]
    pub delve_count: u32,
    /// CR 702.32 — Kicker flag. Set by
    /// [`crate::engine::apply_cast_spell`] when the cast's
    /// `additional_costs` carries
    /// [`crate::actions::AdditionalCostPayment::Kicker`]. Resolution-
    /// time effect fns read this off the stack entry to branch on the
    /// "if this spell was kicked" rider without needing registry
    /// access. False for non-kickable spells and for unkicked casts
    /// of kickable spells.
    #[serde(default)]
    pub kicked: bool,
    /// CR 715 — snapshot of the card's *creature-face* characteristics
    /// at the moment of casting. Populated only for Adventure casts
    /// (`cast_modifier == CastModifier::Adventure`), where the
    /// announced object carried the *Adventure-face* characteristics
    /// (so the stack entry reads as an instant/sorcery). On resolution
    /// or counter the routing path restores these onto the post-re-id
    /// exile object, so the subsequent adventure-creature cast sees
    /// the correct (creature) type line and mana cost.
    ///
    /// `None` for every other cast. Skipped by serde: `Characteristics`
    /// is already non-serializing around a few inner types for the
    /// same reasons `enters_with` and `target_requirements` skip —
    /// replay across a serialize boundary doesn't re-hydrate this
    /// path and Phase 2 doesn't exercise it.
    #[serde(skip)]
    pub pre_adventure_characteristics: Option<Characteristics>,
    /// CR 711.4 — combined-both-halves characteristics of a Split card
    /// snapshotted at cast time. Populated for any cast of a Split
    /// card (left via `CastModifier::None` or right via
    /// `CastModifier::SplitRight`), where the announced object carried
    /// the chosen half's characteristics while on the stack. On
    /// resolution or counter, the routing path writes these back onto
    /// the post-re-id graveyard object so the card reports its
    /// combined view in every zone other than the stack.
    ///
    /// `None` for every non-Split cast. Skipped by serde for the same
    /// reason as [`Self::pre_adventure_characteristics`].
    #[serde(skip)]
    pub pre_split_characteristics: Option<Characteristics>,
    /// CR 702.43a — set of colors of mana actually spent to cast this
    /// spell. Populated by [`crate::engine::apply_cast_spell`] from the
    /// `ManaPaymentPlan` (the colors of the drained pool units) before
    /// the pool is spent; empty for ability entries and for any cast
    /// whose payment was purely generic/colorless. Threaded onto the
    /// resulting permanent's [`crate::objects::GameObject::colors_paid`]
    /// by [`Self::finalize_resolved_spell`] so Sunburst can read the
    /// color count as the permanent enters.
    #[serde(default)]
    pub colors_spent: crate::types::ColorSet,
    /// Total mana spent to cast this spell (the payment plan's unit count;
    /// 0 for free casts / abilities). Surfaced on [`crate::events::GameEvent::
    /// SpellCast`] so "ember counters equal to mana spent" triggers
    /// (Smoldering Egg) and similar can read it via
    /// [`crate::triggers::PendingTrigger::mana_spent`].
    #[serde(default)]
    pub mana_spent: u32,
    /// The zone this spell was cast FROM (CR 601.2a) — Hand normally, but
    /// Exile (foretell / impulse / adventure), Graveyard (flashback /
    /// escape / disturb), or Command. Set by `announce_spell_on_stack`;
    /// read at SpellCast-trigger time by `TriggerCondition::SpellCastFromZone`.
    /// Defaults to Stack (the sentinel "not a cast-from-zone").
    #[serde(default = "default_cast_from_zone")]
    pub cast_from_zone: crate::zones::Zone,
    /// For a delayed trigger that acts on a moved card: the object it
    /// acts on, apart from its source (CR 603.7e; A1.5bh, A1.5az).
    /// Carried to [`crate::triggers::PendingTrigger::affected`].
    #[serde(default)]
    pub affected: Option<ObjectId>,
    /// For an activated ability: the other permanents sacrificed to pay
    /// its cost, by their battlefield ids (A1.5bp). Carried to
    /// [`crate::registry::ActivationContext::sacrificed`].
    #[serde(default)]
    pub cost_sacrificed: Vec<ObjectId>,
    /// For an activated ability: the cards exiled from the graveyard to pay
    /// its cost, by the ids they have in exile. Carried to
    /// [`crate::registry::ActivationContext::exiled`].
    #[serde(default)]
    pub cost_exiled: Vec<ObjectId>,
    /// For a ward ability: the cost it asks for. It is fixed as the ability
    /// goes on the stack, which does not depend on its source from then on
    /// (CR 113.7a).
    #[serde(default)]
    pub ward_cost: Option<crate::mana::ManaCost>,
}

fn default_cast_from_zone() -> crate::zones::Zone { crate::zones::Zone::Stack }

impl StackEntry {
    /// Construct a new spell stack entry.
    pub fn new_spell(
        id: ObjectId,
        controller: PlayerId,
        card_id: CardId,
        characteristics: Characteristics,
        targets: TargetSelection,
        modes: Vec<ModeChoice>,
        x_value: Option<u32>,
    ) -> Self {
        Self {
            id,
            source: id,
            controller,
            kind: StackEntryKind::Spell { card_id, characteristics },
            targets,
            modes,
            x_value,
            // Caller (announce_spell_on_stack) overwrites with the
            // pre-cast snapshot of state.storm_count.
            storm_count_at_cast: 0,
            // Caller (announce_spell_on_stack) populates from registry.
            target_requirements: Vec::new(),
            // Caller (apply_cast_spell) stamps any alt-cost marker.
            cast_modifier: crate::actions::CastModifier::None,
            // Caller (announce_spell_on_stack) populates from registry.
            enters_with: Vec::new(),
            // Caller (apply_cast_spell) stamps after delve validation.
            delve_count: 0,
            // Caller (apply_cast_spell) stamps from AdditionalCostPayment::Kicker.
            kicked: false,
            // Caller (apply_cast_spell) populates only for Adventure casts.
            pre_adventure_characteristics: None,
            pre_split_characteristics: None,
            // Caller (apply_cast_spell) stamps from the spent pool units.
            colors_spent: crate::types::ColorSet::new(),
            mana_spent: 0,
            cast_from_zone: crate::zones::Zone::Stack,
            affected: None,
            cost_sacrificed: Vec::new(),
            cost_exiled: Vec::new(),
            ward_cost: None,
        }
    }

    /// Construct a new activated-ability stack entry. `card_id` is the
    /// registry key for the source card; stored on the entry so
    /// resolution-time effect dispatch survives the source object
    /// re-id'ing (CR 400.7) when a cost like sacrifice-self or
    /// discard-self moves the card before the ability resolves.
    pub fn new_activated_ability(
        id: ObjectId,
        source: ObjectId,
        controller: PlayerId,
        card_id: CardId,
        ability_id: AbilityId,
        text: String,
        targets: TargetSelection,
        modes: Vec<ModeChoice>,
        x_value: Option<u32>,
    ) -> Self {
        Self {
            id,
            source,
            controller,
            kind: StackEntryKind::ActivatedAbility {
                card_id, ability_id, text, resolved_effect: None,
            },
            targets,
            modes,
            x_value,
            storm_count_at_cast: 0,
            target_requirements: Vec::new(),
            cast_modifier: crate::actions::CastModifier::None,
            enters_with: Vec::new(),
            delve_count: 0,
            kicked: false,
            pre_adventure_characteristics: None,
            pre_split_characteristics: None,
            colors_spent: crate::types::ColorSet::new(),
            mana_spent: 0,
            cast_from_zone: crate::zones::Zone::Stack,
            affected: None,
            cost_sacrificed: Vec::new(),
            cost_exiled: Vec::new(),
            ward_cost: None,
        }
    }

    /// Variant of [`Self::new_activated_ability`] that snapshots the
    /// ability's effect fn so the resolver can dispatch it without a
    /// `registry.get(card_id)` lookup. Required for commodity-token
    /// intrinsic activations (Treasure / Clue / Food / Powerstone /
    /// Incubator) because token `card_id` is `0` and the source token
    /// is often sacrificed as part of its activation cost before the
    /// ability resolves.
    pub fn new_activated_ability_with_effect(
        id: ObjectId,
        source: ObjectId,
        controller: PlayerId,
        card_id: CardId,
        ability_id: AbilityId,
        effect: crate::registry::ActivatedEffectFn,
        text: String,
        targets: TargetSelection,
        modes: Vec<ModeChoice>,
        x_value: Option<u32>,
    ) -> Self {
        let mut entry = Self::new_activated_ability(
            id, source, controller, card_id, ability_id,
            text, targets, modes, x_value,
        );
        if let StackEntryKind::ActivatedAbility { resolved_effect, .. } =
            &mut entry.kind
        {
            *resolved_effect = Some(effect);
        }
        entry
    }

    /// Construct a new triggered-ability stack entry.
    pub fn new_triggered_ability(
        id: ObjectId,
        source: ObjectId,
        controller: PlayerId,
        trigger_id: TriggerId,
        trigger_event: GameEvent,
        text: String,
        targets: TargetSelection,
        modes: Vec<ModeChoice>,
    ) -> Self {
        Self {
            id,
            source,
            controller,
            kind: StackEntryKind::TriggeredAbility {
                trigger_id,
                trigger_event,
                text,
                resolved_effect: None,
                intervening_if: None,
                do_once: false,
            },
            targets,
            modes,
            x_value: None,
            storm_count_at_cast: 0,
            target_requirements: Vec::new(),
            cast_modifier: crate::actions::CastModifier::None,
            enters_with: Vec::new(),
            delve_count: 0,
            kicked: false,
            pre_adventure_characteristics: None,
            pre_split_characteristics: None,
            colors_spent: crate::types::ColorSet::new(),
            mana_spent: 0,
            cast_from_zone: crate::zones::Zone::Stack,
            affected: None,
            cost_sacrificed: Vec::new(),
            cost_exiled: Vec::new(),
            ward_cost: None,
        }
    }

    pub fn is_spell(&self) -> bool {
        matches!(self.kind, StackEntryKind::Spell { .. })
    }

    pub fn is_ability(&self) -> bool { !self.is_spell() }

    pub fn is_activated(&self) -> bool {
        matches!(self.kind, StackEntryKind::ActivatedAbility { .. })
    }

    pub fn is_triggered(&self) -> bool {
        matches!(self.kind, StackEntryKind::TriggeredAbility { .. })
    }

    /// The card id of a spell entry. `None` for abilities.
    pub fn card_id(&self) -> Option<CardId> {
        match &self.kind {
            StackEntryKind::Spell { card_id, .. } => Some(*card_id),
            _ => None,
        }
    }

    /// The characteristics of the stack-spell — post-replacement,
    /// post-layer copy taken when the spell was cast. `None` for
    /// abilities.
    pub fn characteristics(&self) -> Option<&Characteristics> {
        match &self.kind {
            StackEntryKind::Spell { characteristics, .. } => Some(characteristics),
            _ => None,
        }
    }

    /// True when this entry had at least one target chosen. Used by
    /// CR 608.2b: the "all targets illegal ⇒ countered" rule only
    /// applies when at least one target was chosen.
    pub fn has_targets(&self) -> bool { !self.targets.targets.is_empty() }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum StackEntryKind {
    Spell {
        card_id: CardId,
        /// Snapshot of the spell's characteristics at cast time. The
        /// snapshot is what CR 112.2a's "characteristics of a spell
        /// while on the stack" refers to; effects that would modify
        /// the card mid-resolution operate on this copy.
        characteristics: Characteristics,
    },
    ActivatedAbility {
        /// The source card's registry id. Preserved on the stack
        /// entry so resolution can look up the ability definition
        /// even if the source object has moved zones (sacrifice-
        /// self, discard-self) and been re-id'd per CR 400.7.
        card_id: CardId,
        ability_id: AbilityId,
        /// Oracle-text snippet for logging / debug; the actual effect
        /// dispatch goes through `CardRegistry`.
        text: String,
        /// Snapshot of the ability's effect fn taken at the moment the
        /// stack entry was pushed. Required for commodity-token
        /// intrinsic activations (which aren't keyed off `card_id`)
        /// because their source token is typically sacrificed as part
        /// of the cost before resolution. For registry-backed
        /// activations this is `Some` too (snapshot is harmless), but
        /// the resolver falls back to a registry lookup if the field
        /// is `None` — keeping older test constructors working.
        #[serde(skip)]
        resolved_effect: Option<crate::registry::ActivatedEffectFn>,
    },
    TriggeredAbility {
        trigger_id: TriggerId,
        /// The event that caused this trigger to enter the stack. Kept
        /// around so the trigger's effect fn has the context it needs.
        trigger_event: GameEvent,
        text: String,
        /// For DELAYED triggers (trigger_id 0, no registry def):
        /// the scheduled effect fn, snapshotted from
        /// [`crate::triggers::DelayedTrigger::effect`] when the entry
        /// was pushed. Resolution dispatches through this when set.
        /// Serde-skipped like the activated-ability snapshot — a
        /// deserialized delayed entry loses its effect (same
        /// TODO(serialize) plan as the rest of the fn-pointer sites).
        #[serde(skip)]
        resolved_effect: Option<crate::triggers::EffectFn>,
        /// The intervening-if clause to check again on resolution (CR
        /// 603.4), from [`crate::triggers::PendingTrigger::intervening_if`].
        /// Serde-skipped like the effect.
        #[serde(skip)]
        intervening_if: Option<crate::triggers::InterveningIfFn>,
        /// It says "Do this only once each turn"
        /// ([`crate::triggers::TriggerFrequency::DoOncePerTurn`]).
        #[serde(default)]
        do_once: bool,
    },
}

// =============================================================================
// ModeChoice
// =============================================================================

/// A single modal-choice payload. For a spell like "Choose two —",
/// this is the indices of the chosen modes within the card's modal
/// clause list.
///
/// Invariant: `mode_indices` is kept **sorted ascending** with no
/// duplicates. CR 700.2c says modes resolve in the order listed on
/// the card, regardless of the order the player picked them —
/// normalizing on construction means downstream code (target
/// enumeration, per-clause dispatch) can rely on card order without
/// re-sorting.
#[derive(Clone, Debug, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeChoice {
    pub mode_indices: Vec<usize>,
}

impl ModeChoice {
    /// Normalizes to the card-order invariant: sorted ascending,
    /// deduplicated. The engine's modal validation additionally
    /// bounds-checks indices against the card's clause count.
    pub fn new(mut mode_indices: Vec<usize>) -> Self {
        mode_indices.sort_unstable();
        mode_indices.dedup();
        Self { mode_indices }
    }
    pub fn empty() -> Self { Self::default() }
    pub fn is_empty(&self) -> bool { self.mode_indices.is_empty() }
    pub fn len(&self) -> usize { self.mode_indices.len() }
}

// =============================================================================
// ResolutionOutcome — what happened when a stack entry resolved
// =============================================================================

/// Reports what happened as a stack entry resolved. Returned by
/// [`GameState::recheck_and_classify_resolution`], which encapsulates
/// the CR 608.2b target recheck.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolutionOutcome {
    /// The spell or ability resolves normally. For multi-target
    /// effects, the vector records per-target legality so the effect
    /// application can skip individual illegal targets (CR 608.2b).
    Resolve { target_legality: Vec<TargetLegality> },
    /// Every chosen target has become illegal — per CR 608.2b the
    /// spell or ability is countered by the rules and no effect
    /// applies. The caller should route the spell card (if any) to
    /// the graveyard via [`GameState::counter_resolved_spell`].
    CounteredIllegalTargets,
}

// =============================================================================
// Stack manipulation on GameState
// =============================================================================

impl GameState {
    // --- basic stack queries ------------------------------------------------

    pub fn stack_size(&self) -> usize { self.stack.len() }

    pub fn stack_is_empty(&self) -> bool { self.stack.is_empty() }

    /// Top-of-stack — the entry that would resolve next.
    pub fn top_of_stack(&self) -> Option<&StackEntry> {
        self.stack.last()
    }

    pub fn top_of_stack_mut(&mut self) -> Option<&mut StackEntry> {
        self.stack.last_mut()
    }

    /// All stack entries, bottom to top.
    pub fn stack_entries(&self) -> &[StackEntry] { &self.stack }

    /// Look up a stack entry by id (not position — the stack may
    /// contain abilities whose ids are freshly allocated).
    pub fn find_stack_entry(&self, id: ObjectId) -> Option<&StackEntry> {
        self.stack.iter().find(|e| e.id == id)
    }

    pub fn find_stack_entry_mut(&mut self, id: ObjectId) -> Option<&mut StackEntry> {
        self.stack.iter_mut().find(|e| e.id == id)
    }

    /// Position of a stack entry by id; 0 = bottom, `stack_size() - 1`
    /// = top.
    pub fn stack_position_of(&self, id: ObjectId) -> Option<usize> {
        self.stack.iter().position(|e| e.id == id)
    }

    // --- push / pop ---------------------------------------------------------

    /// Push a pre-built stack entry onto the stack. Does not emit any
    /// events — callers using the higher-level [`announce_spell_on_stack`]
    /// or the ability-activation helpers (Task #14) handle events
    /// themselves. Exposed for tests and for low-level engine code.
    ///
    /// [`announce_spell_on_stack`]: Self::announce_spell_on_stack
    pub fn push_stack_entry(&mut self, entry: StackEntry) {
        self.stack.push(entry);
    }

    /// Pop the top of stack. The caller is expected to either finalize
    /// the resolved spell/ability ([`Self::finalize_resolved_spell`] /
    /// [`Self::finalize_resolved_ability`]) or counter it
    /// ([`Self::counter_resolved_spell`]).
    pub fn pop_stack_entry(&mut self) -> Option<StackEntry> {
        self.stack.pop()
    }

    // --- CR 601.2a: announce spell on stack --------------------------------

    /// CR 601.2a — move `object_id` from its current zone onto the
    /// stack and allocate a [`StackEntry`]. Emits
    /// [`GameEvent::ZoneChange`] with cause [`MoveCause::Cast`].
    ///
    /// Does **not** emit [`GameEvent::SpellCast`] — that fires at
    /// CR 601.2e via [`Self::emit_spell_cast`] once costs and choices
    /// are all settled.
    ///
    /// Returns the id of the stack entry created (equal to
    /// `object_id` for Phase 1 — see module doc on CR 400.7).
    ///
    /// # Panics
    /// If `object_id` does not exist in the arena, or its
    /// characteristics don't represent a castable spell (no mana cost
    /// is fine; a token or emblem is not). Programmer bug.
    pub fn announce_spell_on_stack(
        &mut self,
        object_id: ObjectId,
        controller: PlayerId,
        targets: TargetSelection,
        modes: Vec<ModeChoice>,
        x_value: Option<u32>,
        target_requirements: Vec<crate::targets::TargetRequirement>,
    ) -> ObjectId {
        if !self.objects.contains(object_id) {
            panic!("announce_spell_on_stack: object {object_id} not in arena");
        }
        let (new_id, from) = self.swap_to_zone_reid(object_id, Zone::Stack)
            .expect("announce_spell_on_stack: swap_to_zone_reid returned None");

        // Caster controls the spell while it's on the stack.
        let (card_id, characteristics) = {
            let obj = self.objects.get_mut(new_id).unwrap();
            obj.controller = controller;
            (obj.card_id, obj.characteristics.clone())
        };

        let mut entry = StackEntry::new_spell(
            new_id, controller, card_id, characteristics,
            targets, modes, x_value,
        );
        // CR 601.2a — record the zone the spell was cast from (Hand / Exile /
        // Graveyard / Command) for "whenever you cast a spell from ~" triggers.
        entry.cast_from_zone = from;
        // CR 702.40a: snapshot BEFORE incrementing — N copies for storm
        // = "spells cast before this one this turn".
        entry.storm_count_at_cast = self.storm_count;
        self.storm_count = self.storm_count.saturating_add(1);
        // Snapshot of the spell's targeting clauses so copies (storm,
        // CopySpell) can push ChooseTargets without registry access.
        entry.target_requirements = target_requirements;
        self.stack.push(entry);

        self.emit(GameEvent::ZoneChange {
            object_id,
            from,
            to: Zone::Stack,
            new_id,
            cause: MoveCause::Cast,
        });

        new_id
    }

    /// CR 601.2e — the spell has been cast. Emits
    /// [`GameEvent::SpellCast`]. Call this once the cast procedure
    /// completes (costs paid, all choices made). Trigger matching
    /// picks it up from the event log.
    pub fn emit_spell_cast(&mut self, stack_entry_id: ObjectId) {
        let (card_id, controller, targets, mana_spent) = {
            let entry = self.find_stack_entry(stack_entry_id).unwrap_or_else(||
                panic!("emit_spell_cast: no stack entry {stack_entry_id}"));
            let card_id = entry.card_id().unwrap_or_else(||
                panic!("emit_spell_cast: stack entry {stack_entry_id} is not a spell"));
            (card_id, entry.controller, entry.targets.clone(), entry.mana_spent)
        };
        self.record_cast(stack_entry_id);
        let player = self.player_mut(controller);
        player.spells_cast_this_game = player.spells_cast_this_game.saturating_add(1);
        self.emit(GameEvent::SpellCast {
            object_id: stack_entry_id,
            card_id,
            controller,
            targets,
            mana_spent,
        });
    }

    /// Enter the spell in [`crate::state::TurnHistory::casts`] as it stands now.
    fn record_cast(&mut self, stack_entry_id: ObjectId) {
        let x_value = self.find_stack_entry(stack_entry_id).and_then(|e| e.x_value);
        let Some(spell) = self.computed_object(stack_entry_id) else { return };
        self.turn_history.casts.insert(stack_entry_id, crate::state::CastSpell { spell, x_value });
    }

    // --- CR 608.2b: target recheck -----------------------------------------

    /// CR 608.2b — recheck every target on the stack entry against the
    /// supplied `requirements`. One requirement per targeting clause
    /// in the card text, in the same order as the `targets` vector
    /// was laid down at cast time.
    ///
    /// Returns [`ResolutionOutcome::CounteredIllegalTargets`] iff the
    /// entry had at least one chosen target and *every* target is
    /// illegal — this is the "countered by the rules" case.
    /// Otherwise returns [`ResolutionOutcome::Resolve`] with a
    /// per-target legality vector the effect dispatcher can use to
    /// skip individual illegal targets.
    ///
    /// `source_controller` disambiguates "you" / "opponent" in the
    /// target filter; it's the stack entry's controller.
    ///
    /// When the number of chosen targets differs from the number of
    /// requirements (a malformed selection), this treats every
    /// "extra" target as illegal so the caller is forced to notice.
    pub fn recheck_and_classify_resolution(
        &self,
        entry: &StackEntry,
        requirements: &[TargetRequirement],
    ) -> ResolutionOutcome {
        let chosen = &entry.targets.targets;

        // No-target spell/ability always resolves normally.
        if chosen.is_empty() {
            return ResolutionOutcome::Resolve { target_legality: Vec::new() };
        }

        // Recheck each chosen target against the requirement of the
        // clause it belongs to (A1.5aw): the selection's clause lengths
        // say how many targets each clause took, and none means one each,
        // the older shape. Targets beyond the clauses are illegal.
        let lengths: Vec<usize> = if entry.targets.clause_lengths.is_empty() {
            vec![1; chosen.len()]
        } else {
            entry.targets.clause_lengths.iter().map(|&n| n as usize).collect()
        };
        let mut legality = Vec::with_capacity(chosen.len());
        let mut i = 0;
        for (req, &n) in requirements.iter().zip(&lengths) {
            let clause = &chosen[i..chosen.len().min(i + n)];
            legality.extend(crate::layers::with_ability_targeting(entry.is_ability(), || {
                req.legality_of(clause, self, entry.source, entry.controller)
            }));
            i += clause.len();
        }
        while legality.len() < chosen.len() { legality.push(TargetLegality::Illegal); }

        if legality.iter().all(|l| *l == TargetLegality::Illegal) {
            ResolutionOutcome::CounteredIllegalTargets
        } else {
            ResolutionOutcome::Resolve { target_legality: legality }
        }
    }

    // --- CR 608.2d: finalize a resolved spell ------------------------------

    /// Finalize a spell whose effect has been applied. Instants and
    /// sorceries move to their owner's graveyard; permanent-type
    /// spells enter the battlefield. Emits the appropriate zone-change
    /// events and [`GameEvent::SpellResolved`].
    ///
    /// Per CR 400.7 the object is re-id'd on the stack-to-destination
    /// transition: LKI is snapshotted under the old id, a fresh id is
    /// allocated, and the arriving-side events
    /// (`EntersBattlefield::object_id`, `SpellResolved::object_id`,
    /// `PutIntoGraveyard::object_id`, `ZoneChange::new_id`) carry the
    /// new id. `ZoneChange::object_id` still carries the old (stack)
    /// id for symmetry with the leaving side.
    ///
    /// Takes the stack entry by value — the caller is expected to have
    /// already popped it via [`Self::pop_stack_entry`].
    ///
    /// CR 121.6a "enters with" clauses are read from
    /// [`StackEntry::enters_with`], populated by
    /// [`Self::announce_spell_on_stack`] from the card definition.
    /// They're applied before [`Self::after_enter_battlefield`] so
    /// that 0/0 creatures with "enters with X +1/+1 counters" don't
    /// die to SBA between entering and getting their counters.
    pub fn finalize_resolved_spell(&mut self, entry: StackEntry) {
        let StackEntry { id, controller, x_value, colors_spent, .. } = entry;
        let chars = entry.characteristics().cloned().unwrap_or_else(||
            panic!("finalize_resolved_spell: entry {id} is not a spell"));
        // CR 608.2m — a resolving instant/sorcery is put into its owner's
        // graveyard (and a permanent spell onto the battlefield) only as
        // the cleanup step, and only if it's still on the stack. An effect
        // during resolution may have already moved the spell's own object
        // elsewhere — e.g. a spell that returns ITSELF to hand ("How to
        // Keep an Izzet Mage Busy") re-ids it into the hand zone (CR
        // 400.7), so `entry.id` no longer resolves. In that case the spell
        // has already left; there is nothing to finalize. (Found by the
        // random-game harness.)
        let Some(obj) = self.objects.get(id) else { return; };
        let owner = obj.owner;
        // CR 702.33b — a flashback spell leaving the stack goes to
        // exile, not the graveyard (and not the battlefield, since a
        // permanent spell cast via flashback is already a degenerate
        // case — Phase 1 doesn't register any such cards).
        //
        // CR 715 — an Adventure spell likewise routes to exile, but
        // with the `adventure_exile_pending` flag set and the
        // creature-face characteristics restored (Adventure faces
        // are instant/sorcery, so `chars.is_permanent()` is false
        // above and the normal graveyard route would fire — the
        // Adventure branch overrides that).
        let is_adventure = entry.cast_modifier.face() == crate::actions::CastFace::Adventure;
        let destination = if matches!(entry.cast_modifier,
            crate::actions::CastModifier::Flashback)
            || is_adventure
        {
            Zone::Exile
        } else if chars.is_permanent() {
            Zone::Battlefield
        } else {
            Zone::Graveyard(owner)
        };

        let is_spell_copy = self.objects.get(id).is_some_and(|o| o.is_spell_copy);
        if destination == Zone::Battlefield {
            if is_spell_copy {
                // CR 707.10f — a copy of a permanent spell enters the
                // battlefield as a token.
                if let Some(obj) = self.objects.get_mut(id) {
                    obj.is_spell_copy = false;
                    obj.is_token = true;
                }
            }
            let mut request = crate::entry::BattlefieldEntry::new(id, controller, MoveCause::SpellResolution);
            request.clauses = Some(entry.enters_with.clone());
            request.x_value = x_value;
            request.delve_count = entry.delve_count;
            request.colors_spent = Some(colors_spent);
            // CR 400.7d — the permanent's abilities can ask what costs were
            // paid for the spell it was. A copy of a kicked spell is kicked.
            request.kicked = entry.kicked;
            // CR 707.10 — a copy of a spell was not cast.
            request.was_cast = !is_spell_copy;
            request.resolved_spell = Some(id);
            if self.objects.get(id).is_some_and(|o| o.characteristics.is_aura) {
                request.attached_to = entry.targets.targets.first().and_then(|t| t.object_id());
            }
            self.enter_battlefield(request);
            return;
        }
        if is_spell_copy {
            // CR 707.10a / CR 704.5e — a resolved non-permanent spell copy
            // ceases to exist rather than becoming a card in graveyard/exile.
            self.cease_spell_copy(id);
            self.emit(GameEvent::SpellResolved { object_id: id });
            return;
        }
        let new_id = self.relocate_spell(&entry, destination);
        // The exiled card may be cast as its creature face from there.
        if is_adventure {
            if let Some(obj) = self.objects.get_mut(new_id) {
                obj.adventure_exile_pending = true;
            }
        }

        // `SpellResolved` references the stack-entry id so consumers
        // can correlate it with the preceding `SpellCast` event.
        self.emit(GameEvent::SpellResolved { object_id: id });
    }
}

/// Apply a card's [`crate::registry::EntersWithSpec`] list to a
/// freshly-entered permanent. Counter clauses go through
/// [`GameState::place_counters`] so state-installed modifiers
/// (Hardened Scales, Doubling Season) still compose. `x_value` is
/// the X the spell was cast with; clauses keyed on X read zero when
/// `x_value` is `None` and treat that as a no-op.
pub(crate) fn apply_enters_with_clauses(
    state: &mut GameState,
    object_id: ObjectId,
    clauses: &[crate::registry::EntersWithSpec],
    x_value: Option<u32>,
    delve_count: u32,
) {
    use crate::registry::EntersWithSpec;
    use crate::replacement::CounterTarget;
    for spec in clauses {
        match spec {
            EntersWithSpec::Counters { kind, count } => {
                if *count > 0 {
                    state.place_counters(
                        CounterTarget::Object(object_id), *kind, *count);
                }
            }
            EntersWithSpec::CountersFromX { kind } => {
                let x = x_value.unwrap_or(0);
                if x > 0 {
                    state.place_counters(
                        CounterTarget::Object(object_id), *kind, x);
                }
            }
            EntersWithSpec::CountersFromDelveCount { kind } => {
                if delve_count > 0 {
                    state.place_counters(
                        CounterTarget::Object(object_id), *kind, delve_count);
                }
            }
            EntersWithSpec::Tapped => {
                if let Some(obj) = state.objects.get_mut(object_id) {
                    obj.tap();
                }
            }
            EntersWithSpec::TappedUnlessControl { filter } => {
                // Check-land: tap unless the controller controls another
                // permanent matching `filter`. Read-only scan first
                // (immutable borrow), then tap if needed.
                let controller = state.objects.get(object_id).map(|o| o.controller);
                if let Some(ctrl) = controller {
                    let controls_match = state.objects
                        .objects_in_zone(crate::zones::Zone::Battlefield)
                        .any(|o| o.id != object_id
                            && o.controller == ctrl
                            && filter.matches(o, state, ctrl));
                    if !controls_match {
                        if let Some(obj) = state.objects.get_mut(object_id) {
                            obj.tap();
                        }
                    }
                }
            }
            EntersWithSpec::TappedUnlessControlCount { filter, min, max } => {
                // Fast/slow land: tap unless the count of OTHER matching
                // permanents the controller controls is within [min, max].
                let controller = state.objects.get(object_id).map(|o| o.controller);
                if let Some(ctrl) = controller {
                    let count = state.objects
                        .objects_in_zone(crate::zones::Zone::Battlefield)
                        .filter(|o| o.id != object_id
                            && o.controller == ctrl
                            && filter.matches(o, state, ctrl))
                        .count() as u32;
                    let enters_untapped = count >= *min && count <= *max;
                    if !enters_untapped {
                        if let Some(obj) = state.objects.get_mut(object_id) {
                            obj.tap();
                        }
                    }
                }
            }
            EntersWithSpec::TappedUnlessAnyPlayerLifeAtMost { life } => {
                // DSK surveil-land: tap unless some player is at `life` or
                // less life.
                let any_low = (0..state.num_players())
                    .any(|p| state.player(p).life <= *life);
                if !any_low {
                    if let Some(obj) = state.objects.get_mut(object_id) {
                        obj.tap();
                    }
                }
            }
            // Already answered by the entry continuation, before the move.
            EntersWithSpec::TappedUnlessPayLife { .. }
            | EntersWithSpec::TappedUnlessReveal { .. }
            | EntersWithSpec::ChooseColor => {}
        }
    }
}

impl GameState {
    /// Finalize a resolved activated or triggered ability. Abilities
    /// don't have a card to route anywhere — they just emit
    /// [`GameEvent::AbilityResolved`] and disappear.
    pub fn finalize_resolved_ability(&mut self, entry: StackEntry) {
        assert!(entry.is_ability(),
            "finalize_resolved_ability called on a spell entry");
        self.emit(GameEvent::AbilityResolved { object_id: entry.id });
    }

    // --- Countering --------------------------------------------------------

    /// Counter a resolving spell per CR 608.2b — move the card to its
    /// owner's graveyard and emit [`GameEvent::SpellCountered`].
    ///
    /// Use this when [`Self::recheck_and_classify_resolution`]
    /// returned [`ResolutionOutcome::CounteredIllegalTargets`], or
    /// when a Counterspell-type effect resolves against this entry.
    ///
    /// Applies the CR 400.7 re-id on the stack-to-graveyard move: LKI
    /// is snapshotted under the old stack id, a fresh id is allocated
    /// for the graveyard object, and the events carry ids accordingly
    /// (see [`Self::finalize_resolved_spell`] for the pattern).
    pub fn counter_resolved_spell(&mut self, entry: StackEntry) {
        self.counter_resolved_spell_to(entry, crate::effects::CounterDestination::Graveyard);
    }

    /// Counter a spell entry and move it to `destination` instead of its
    /// owner's graveyard (CR 701.5a + replacement destinations such as
    /// Remand's hand, Dissipate's exile, or Memory Lapse's top of library).
    /// CR 702.34a: Flashback's exile replacement overrides any alternate
    /// destination ("exile it instead of putting it anywhere else").
    pub fn counter_resolved_spell_to(
        &mut self,
        entry: StackEntry,
        destination: crate::effects::CounterDestination,
    ) {
        use crate::effects::CounterDestination;
        assert!(entry.is_spell(), "counter_resolved_spell_to requires a spell entry");
        let id = entry.id;
        if self.objects.get(id).is_some_and(|o| o.is_spell_copy) {
            // CR 707.10a / CR 704.5e — a countered copy of a spell ceases to
            // exist regardless of replacement destination (Remand to hand,
            // Memory Lapse to library, Dissipate to exile, or graveyard).
            self.cease_spell_copy(id);
            self.emit(GameEvent::SpellCountered { object_id: id });
            return;
        }
        let owner = self.objects.get(id)
            .unwrap_or_else(|| panic!(
                "counter_resolved_spell_to: object {id} vanished from arena"))
            .owner;
        let is_flashback = matches!(entry.cast_modifier,
            crate::actions::CastModifier::Flashback);
        let is_adventure = entry.cast_modifier.face() == crate::actions::CastFace::Adventure;
        let adventure_to_exile = is_adventure
            && destination == CounterDestination::Graveyard;
        let (zone, put_on_top) = if is_flashback || adventure_to_exile {
            (Zone::Exile, false)
        } else {
            match destination {
                CounterDestination::Graveyard => (Zone::Graveyard(owner), false),
                CounterDestination::Hand => (Zone::Hand(owner), false),
                CounterDestination::Exile => (Zone::Exile, false),
                CounterDestination::TopOfLibrary => (Zone::Library(owner), true),
                CounterDestination::BottomOfLibrary => (Zone::Library(owner), false),
            }
        };
        let new_id = self.relocate_spell(&entry, zone);
        if put_on_top {
            let lib = &mut self.player_mut(owner).library_top_to_bottom;
            if let Some(pos) = lib.iter().rposition(|&x| x == new_id) {
                lib.remove(pos);
            }
            lib.insert(0, new_id);
        }
        if adventure_to_exile {
            if let Some(obj) = self.objects.get_mut(new_id) {
                obj.adventure_exile_pending = true;
            }
        }
        self.emit(GameEvent::SpellCountered { object_id: id });
    }

    /// Move a spell `entry`, already removed from the stack, to
    /// `destination` without resolving or countering it (Spell Queller's
    /// exile; a bounce through [`Self::move_object_to_zone`]). Returns the
    /// card's new id. Not a counter: no `SpellCountered` event, and no
    /// flashback or Adventure routing.
    pub fn move_spell_off_stack(&mut self, entry: StackEntry, destination: Zone) -> ObjectId {
        assert!(entry.is_spell(), "move_spell_off_stack requires a spell entry");
        if destination != Zone::Stack
            && !destination.is_battlefield()
            && self.objects.get(entry.id).is_some_and(|o| o.is_spell_copy)
        {
            self.cease_spell_copy(entry.id);
            return entry.id;
        }
        self.relocate_spell(&entry, destination)
    }

    /// The move shared by resolving, countering and moving a spell off the
    /// stack: the CR 400.7 re-id (LKI is snapshotted under the old stack id,
    /// a fresh id is allocated, and the events carry ids accordingly; see
    /// [`Self::finalize_resolved_spell`] for the pattern), the card's full
    /// characteristics restored, and the zone events.
    fn relocate_spell(&mut self, entry: &StackEntry, destination: Zone) -> ObjectId {
        let id = entry.id;
        let (new_id, from) = self.swap_to_zone_reid(id, destination)
            .expect("relocate_spell: swap_to_zone_reid returned None");

        // CR 715 / 711.4 — an Adventure or split spell leaves the stack as
        // the whole card, not the face it was cast as.
        if let Some(obj) = self.objects.get_mut(new_id) {
            if let Some(pre) = entry.pre_adventure_characteristics.as_ref() {
                obj.characteristics = pre.clone();
            }
            if let Some(pre_split) = entry.pre_split_characteristics.as_ref() {
                obj.characteristics = pre_split.clone();
                obj.visible_face = 0;
            }
        }

        self.emit(GameEvent::ZoneChange {
            object_id: id,
            from,
            to: destination,
            new_id,
            cause: MoveCause::SpellResolution,
        });
        // Only emit PutIntoGraveyard if that's actually where it went.
        if matches!(destination, Zone::Graveyard(_)) {
            self.emit(GameEvent::PutIntoGraveyard { object_id: new_id, from });
        } else if destination.is_exile() {
            self.emit(GameEvent::Exiled { object_id: new_id, from });
        }
        new_id
    }

    /// Counter an ability — remove it from the stack, emit
    /// [`GameEvent::SpellCountered`] using the ability's id. Abilities
    /// have no card to route anywhere.
    ///
    /// Pass the entry removed via [`Self::remove_stack_entry_by_id`].
    pub fn counter_resolved_ability(&mut self, entry: StackEntry) {
        assert!(entry.is_ability(),
            "counter_resolved_ability requires an ability entry");
        self.emit(GameEvent::SpellCountered { object_id: entry.id });
    }

    /// Remove a stack entry by id without finalizing it. Used by
    /// Counterspell-type effects that target a mid-flight spell
    /// (which may not be at the top of the stack).
    pub fn remove_stack_entry_by_id(&mut self, id: ObjectId) -> Option<StackEntry> {
        let pos = self.stack_position_of(id)?;
        Some(self.stack.remove(pos))
    }
}

// =============================================================================
// Free-function helpers
// =============================================================================

/// Convenience: recheck a stack entry's targets without classifying
/// into a [`ResolutionOutcome`]. Returns one [`TargetLegality`] per
/// chosen target, delegating to [`validate_targets_on_resolution`] for
/// each (requirement, choice) pair.
///
/// Extra chosen targets beyond the requirement count are reported as
/// [`TargetLegality::Illegal`].
pub fn recheck_stack_entry_targets(
    entry: &StackEntry,
    requirements: &[TargetRequirement],
    state: &GameState,
) -> Vec<TargetLegality> {
    // Walk requirements in lockstep with choices, slicing each choice
    // into a single-element TargetSelection so we can reuse the
    // library helper.
    entry.targets.targets.iter().enumerate().map(|(i, choice)| {
        let req = match requirements.get(i) {
            Some(r) => r,
            None => return TargetLegality::Illegal,
        };
        let single = TargetSelection { targets: vec![choice.clone()], clause_lengths: Vec::new() };
        let legalities = crate::layers::with_ability_targeting(entry.is_ability(), || {
            validate_targets_on_resolution(
                req, &single, state, entry.source, entry.controller)
        });
        legalities.into_iter().next().unwrap_or(TargetLegality::Illegal)
    }).collect()
}

/// Convenience: would this entry's targets cause it to be countered
/// by CR 608.2b at resolution time? `true` iff the entry had at least
/// one target and none are still legal.
pub fn would_be_countered_for_targets(
    entry: &StackEntry,
    requirements: &[TargetRequirement],
    state: &GameState,
) -> bool {
    if !entry.has_targets() {
        return false;
    }
    // Use the per-choice recheck so a nonzero-length mismatch still
    // triggers "all illegal".
    let legs = recheck_stack_entry_targets(entry, requirements, state);
    !legs.is_empty() && legs.iter().all(|l| *l == TargetLegality::Illegal)
}

/// Not part of Task #11 scope, but handy: "would the spell countered
/// by the rules" matches the [`should_counter_due_to_illegal_targets`]
/// single-requirement helper. This re-export makes the link explicit.
pub use crate::targets::should_counter_due_to_illegal_targets as single_req_should_counter;

// =============================================================================
// A non-mutating "damage the stack entry pointed to by id" shortcut
// =============================================================================
//
// Kept tiny so tests and future code don't reinvent it. The
// stack entry's id is the target for Counter spells, Copy spells, and
// a few others; `DamageTarget` refers only to objects/players and is
// orthogonal. Exposed here so callers can ask "is this DamageTarget
// pointing at a stack entry?" without reaching into GameState.

pub fn damage_target_is_stack_entry(target: DamageTarget, state: &GameState) -> bool {
    match target {
        DamageTarget::Object(id) => state.find_stack_entry(id).is_some(),
        DamageTarget::Player(_) => false,
    }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mana::ManaCost;
    use crate::objects::GameObject;
    use crate::targets::{
        ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    };

    // --- helpers -------------------------------------------------------------

    fn instant_chars() -> Characteristics {
        Characteristics {
            mana_cost: Some(ManaCost::parse("{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        }
    }

    fn creature_chars(p: i32, t: i32) -> Characteristics {
        Characteristics {
            mana_cost: Some(ManaCost::parse("{G}").unwrap()),
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(p)),
            toughness: Some(PtValue::Fixed(t)),
            ..Default::default()
        }
    }

    fn put_object(
        state: &mut GameState,
        owner: PlayerId,
        zone: Zone,
        chars: Characteristics,
    ) -> ObjectId {
        let id = state.allocate_object_id();
        state.objects.insert(GameObject::new(id, owner, zone, /*card_id=*/ 1, chars));
        id
    }

    fn one_creature_target(c: ObjectId) -> TargetSelection {
        TargetSelection { targets: vec![TargetChoice::Object(c)], clause_lengths: Vec::new() }
    }

    fn target_creature() -> TargetRequirement { TargetRequirement::target_creature() }

    // --- StackEntry helpers -------------------------------------------------

    #[test]
    fn stack_entry_kind_predicates() {
        let spell = StackEntry::new_spell(
            1, 0, /*card=*/ 1, instant_chars(),
            TargetSelection::new(), vec![], None,
        );
        let act = StackEntry::new_activated_ability(
            2, 10, 0, /*card=*/ 1, /*ability=*/ 1, "T: deal 1".into(),
            TargetSelection::new(), vec![], None,
        );
        let trg = StackEntry::new_triggered_ability(
            3, 10, 0, /*trigger=*/ 1,
            GameEvent::TurnBegins { player: 0, turn_number: 1 },
            "at upkeep...".into(),
            TargetSelection::new(), vec![],
        );

        assert!(spell.is_spell());
        assert!(!spell.is_ability());
        assert!(act.is_ability() && act.is_activated() && !act.is_triggered());
        assert!(trg.is_ability() && trg.is_triggered() && !trg.is_activated());

        assert_eq!(spell.card_id(), Some(1));
        assert!(act.card_id().is_none());
        assert!(trg.card_id().is_none());

        assert!(spell.characteristics().is_some());
        assert!(act.characteristics().is_none());
    }

    #[test]
    fn finalize_spell_whose_object_already_left_is_a_noop() {
        // Regression (random-game harness, stack.rs:697). A spell that
        // returns ITSELF to hand during resolution ("How to Keep an Izzet
        // Mage Busy") re-ids its object into the hand zone, so by cleanup
        // time `entry.id` no longer resolves. CR 608.2m only moves the
        // spell to the graveyard if it's still on the stack — finalize
        // must be a no-op here, not panic on the missing object.
        let mut s = GameState::new(2, 0);
        // Note: deliberately do NOT insert an object for `id` — it has
        // already left the arena under a new id.
        let entry = StackEntry::new_spell(
            999, 0, 1, instant_chars(), TargetSelection::new(), vec![], None);
        // Must not panic and must not fabricate a graveyard object.
        s.finalize_resolved_spell(entry);
        assert_eq!(s.objects.count_in_zone(Zone::Graveyard(0)), 0);
    }

    #[test]
    fn stack_entry_has_targets_empty_or_not() {
        let no_targets = StackEntry::new_spell(
            1, 0, 1, instant_chars(), TargetSelection::new(), vec![], None);
        assert!(!no_targets.has_targets());

        let with = StackEntry::new_spell(
            1, 0, 1, instant_chars(),
            TargetSelection { targets: vec![TargetChoice::Player(0)], clause_lengths: Vec::new() },
            vec![], None);
        assert!(with.has_targets());
    }

    // --- push / pop / peek --------------------------------------------------

    #[test]
    fn push_and_pop_lifo() {
        let mut s = GameState::new(2, 0);
        assert!(s.stack_is_empty());

        s.push_stack_entry(StackEntry::new_spell(
            1, 0, 1, instant_chars(), TargetSelection::new(), vec![], None));
        s.push_stack_entry(StackEntry::new_spell(
            2, 0, 1, instant_chars(), TargetSelection::new(), vec![], None));
        assert_eq!(s.stack_size(), 2);

        assert_eq!(s.top_of_stack().map(|e| e.id), Some(2));
        let popped = s.pop_stack_entry().unwrap();
        assert_eq!(popped.id, 2);
        assert_eq!(s.top_of_stack().map(|e| e.id), Some(1));

        assert!(s.pop_stack_entry().is_some());
        assert!(s.stack_is_empty());
        assert!(s.pop_stack_entry().is_none());
    }

    #[test]
    fn find_and_position_by_id() {
        let mut s = GameState::new(2, 0);
        s.push_stack_entry(StackEntry::new_spell(
            10, 0, 1, instant_chars(), TargetSelection::new(), vec![], None));
        s.push_stack_entry(StackEntry::new_spell(
            20, 0, 1, instant_chars(), TargetSelection::new(), vec![], None));
        s.push_stack_entry(StackEntry::new_spell(
            30, 0, 1, instant_chars(), TargetSelection::new(), vec![], None));

        assert!(s.find_stack_entry(10).is_some());
        assert!(s.find_stack_entry(99).is_none());
        assert_eq!(s.stack_position_of(10), Some(0));
        assert_eq!(s.stack_position_of(30), Some(2));
        assert_eq!(s.stack_position_of(99), None);
    }

    // --- CR 601.2a: announce ------------------------------------------------

    #[test]
    fn announce_moves_card_to_stack_and_emits_zone_change() {
        let mut s = GameState::new(2, 0);
        let card = put_object(&mut s, 0, Zone::Hand(0), instant_chars());
        assert_eq!(s.objects.get(card).unwrap().zone, Zone::Hand(0));

        let id = s.announce_spell_on_stack(
            card, /*controller=*/ 0,
            TargetSelection::new(), vec![], None, vec![]);
        // CR 400.7: the card becomes a new object on the stack.
        assert_ne!(id, card);
        assert!(s.objects.get(card).is_none(), "old id must be gone from arena");
        assert_eq!(s.objects.get(id).unwrap().zone, Zone::Stack);
        assert_eq!(s.top_of_stack().map(|e| e.id), Some(id));

        let zone_change_emitted = s.event_log.iter().any(|ev| matches!(
            ev,
            GameEvent::ZoneChange { object_id, from: Zone::Hand(0), to: Zone::Stack, new_id, cause: MoveCause::Cast }
                if *object_id == card && *new_id == id
        ));
        assert!(zone_change_emitted, "announce should emit Hand→Stack ZoneChange(Cast) with old→new id");
    }

    #[test]
    fn announce_sets_controller_on_arena_object() {
        let mut s = GameState::new(2, 0);
        let card = put_object(&mut s, 0, Zone::Hand(0), instant_chars());
        // Pretend someone else (player 1) is casting — Yesterlock / control-steal.
        let id = s.announce_spell_on_stack(
            card, 1, TargetSelection::new(), vec![], None, vec![]);
        assert_eq!(s.objects.get(id).unwrap().controller, 1);
        assert_eq!(s.top_of_stack().unwrap().controller, 1);
    }

    #[test]
    #[should_panic(expected = "not in arena")]
    fn announce_missing_object_panics() {
        let mut s = GameState::new(2, 0);
        s.announce_spell_on_stack(999, 0, TargetSelection::new(), vec![], None, vec![]);
    }

    // --- CR 601.2e: SpellCast event ----------------------------------------

    #[test]
    fn emit_spell_cast_writes_event() {
        let mut s = GameState::new(2, 0);
        let card = put_object(&mut s, 0, Zone::Hand(0), instant_chars());
        let stack_id = s.announce_spell_on_stack(
            card, 0, TargetSelection::new(), vec![], None, vec![]);
        // Stamp the mana paid (apply_cast_spell does this from the plan).
        s.find_stack_entry_mut(stack_id).unwrap().mana_spent = 4;

        let before = s.event_log.len();
        s.emit_spell_cast(stack_id);
        assert_eq!(s.event_log.len(), before + 1);
        assert!(matches!(
            s.event_log.last().unwrap(),
            GameEvent::SpellCast { object_id, mana_spent, .. }
                if *object_id == stack_id && *mana_spent == 4
        ));
    }

    #[test]
    #[should_panic(expected = "is not a spell")]
    fn emit_spell_cast_panics_on_ability_entry() {
        let mut s = GameState::new(2, 0);
        s.push_stack_entry(StackEntry::new_activated_ability(
            7, 10, 0, /*card=*/ 1, /*ability=*/ 1, "".into(),
            TargetSelection::new(), vec![], None));
        s.emit_spell_cast(7);
    }

    // --- CR 608.2b recheck --------------------------------------------------

    #[test]
    fn recheck_classifies_all_legal_as_resolve() {
        let mut s = GameState::new(2, 0);
        let c = put_object(&mut s, 0, Zone::Battlefield, creature_chars(2, 2));
        let spell = put_object(&mut s, 0, Zone::Hand(0), instant_chars());
        s.announce_spell_on_stack(
            spell, 0, one_creature_target(c), vec![], None, vec![]);

        let entry = s.top_of_stack().unwrap().clone();
        let out = s.recheck_and_classify_resolution(&entry, &[target_creature()]);
        match out {
            ResolutionOutcome::Resolve { target_legality } => {
                assert_eq!(target_legality, vec![TargetLegality::Legal]);
            }
            _ => panic!("expected Resolve"),
        }
    }

    #[test]
    fn recheck_classifies_all_illegal_as_countered() {
        // Bolt a creature, creature leaves battlefield → countered.
        let mut s = GameState::new(2, 0);
        let c = put_object(&mut s, 0, Zone::Battlefield, creature_chars(2, 2));
        let spell = put_object(&mut s, 0, Zone::Hand(0), instant_chars());
        s.announce_spell_on_stack(
            spell, 0, one_creature_target(c), vec![], None, vec![]);

        // Creature leaves the battlefield mid-stack.
        s.objects.set_zone(c, Zone::Exile);

        let entry = s.top_of_stack().unwrap().clone();
        let out = s.recheck_and_classify_resolution(&entry, &[target_creature()]);
        assert!(matches!(out, ResolutionOutcome::CounteredIllegalTargets));
    }

    #[test]
    fn recheck_no_targets_is_resolve() {
        let mut s = GameState::new(2, 0);
        s.push_stack_entry(StackEntry::new_spell(
            1, 0, 1, instant_chars(), TargetSelection::new(), vec![], None));
        let entry = s.top_of_stack().unwrap().clone();
        let out = s.recheck_and_classify_resolution(&entry, &[]);
        match out {
            ResolutionOutcome::Resolve { target_legality } => {
                assert!(target_legality.is_empty());
            }
            _ => panic!("expected Resolve"),
        }
    }

    #[test]
    fn recheck_mixed_reports_per_target() {
        let mut s = GameState::new(2, 0);
        let a = put_object(&mut s, 0, Zone::Battlefield, creature_chars(2, 2));
        let b = put_object(&mut s, 0, Zone::Battlefield, creature_chars(2, 2));
        s.push_stack_entry(StackEntry::new_spell(
            99, 0, 1, instant_chars(),
            TargetSelection { targets: vec![TargetChoice::Object(a), TargetChoice::Object(b)], clause_lengths: Vec::new() },
            vec![], None,
        ));
        // Only b leaves.
        s.objects.set_zone(b, Zone::Graveyard(0));
        let entry = s.top_of_stack().unwrap().clone();
        let out = s.recheck_and_classify_resolution(
            &entry, &[target_creature(), target_creature()]);
        match out {
            ResolutionOutcome::Resolve { target_legality } => {
                assert_eq!(
                    target_legality,
                    vec![TargetLegality::Legal, TargetLegality::Illegal],
                );
            }
            _ => panic!("expected Resolve"),
        }
    }

    #[test]
    fn recheck_more_choices_than_requirements_is_illegal_tail() {
        let mut s = GameState::new(2, 0);
        let c = put_object(&mut s, 0, Zone::Battlefield, creature_chars(2, 2));
        s.push_stack_entry(StackEntry::new_spell(
            99, 0, 1, instant_chars(),
            TargetSelection { targets: vec![TargetChoice::Object(c), TargetChoice::Object(c)], clause_lengths: Vec::new() },
            vec![], None,
        ));
        let entry = s.top_of_stack().unwrap().clone();
        let out = s.recheck_and_classify_resolution(&entry, &[target_creature()]);
        // Second choice has no requirement -> illegal. First is legal.
        match out {
            ResolutionOutcome::Resolve { target_legality } => {
                assert_eq!(
                    target_legality,
                    vec![TargetLegality::Legal, TargetLegality::Illegal],
                );
            }
            _ => panic!("expected Resolve"),
        }
    }

    /// Cards that must come from a single graveyard are rechecked as a set:
    /// the first that is still legal says which graveyard.
    #[test]
    fn recheck_holds_a_clause_to_a_single_graveyard() {
        use crate::targets::TargetCount;
        use TargetLegality::{Illegal, Legal};
        let mut s = GameState::new(2, 0);
        let [a, c] = [0; 2].map(|_| put_object(&mut s, 0, Zone::Graveyard(0), instant_chars()));
        let b = put_object(&mut s, 1, Zone::Graveyard(1), instant_chars());
        let req = TargetRequirement {
            filter: TargetFilter::SingleGraveyard(ObjectFilter::new()), count: TargetCount::UpTo(3), controller: None };
        let recheck = |s: &GameState, chosen: &[ObjectId], lengths: &[u32]| {
            let targets = TargetSelection {
                targets: chosen.iter().map(|&i| TargetChoice::Object(i)).collect(), clause_lengths: lengths.to_vec() };
            let entry = StackEntry::new_spell(99, 0, 1, instant_chars(), targets, vec![], None);
            match s.recheck_and_classify_resolution(&entry, &vec![req.clone(); lengths.len()]) {
                ResolutionOutcome::Resolve { target_legality } => target_legality,
                ResolutionOutcome::CounteredIllegalTargets => vec![Illegal; chosen.len()],
            }
        };
        assert_eq!(recheck(&s, &[a, c], &[2]), [Legal, Legal]);
        assert_eq!(recheck(&s, &[a, b, c], &[3]), [Legal, Illegal, Legal]);
        assert_eq!(recheck(&s, &[a, c, b], &[2, 1]), [Legal; 3], "each clause has its own graveyard");
        // The first left: the next one still there says which.
        s.objects.set_zone(a, Zone::Exile);
        assert_eq!(recheck(&s, &[a, c], &[2]), [Illegal, Legal]);
        assert_eq!(recheck(&s, &[a, b, c], &[3]), [Illegal, Legal, Illegal]);

        // The full check of a proposed selection asks the same.
        let set = |ids: &[ObjectId]| TargetSelection {
            targets: ids.iter().map(|&i| TargetChoice::Object(i)).collect(), clause_lengths: vec![ids.len() as u32] };
        let d = put_object(&mut s, 0, Zone::Graveyard(0), instant_chars());
        assert!(req.is_satisfied(&set(&[c, d]), &s, 99, 0, None));
        assert!(!req.is_satisfied(&set(&[c, b]), &s, 99, 0, None));
    }

    #[test]
    fn recheck_free_function_matches_method() {
        let mut s = GameState::new(2, 0);
        let c = put_object(&mut s, 0, Zone::Battlefield, creature_chars(2, 2));
        s.push_stack_entry(StackEntry::new_spell(
            99, 0, 1, instant_chars(), one_creature_target(c), vec![], None));
        let entry = s.top_of_stack().unwrap().clone();
        let reqs = [target_creature()];

        let legs = recheck_stack_entry_targets(&entry, &reqs, &s);
        assert_eq!(legs, vec![TargetLegality::Legal]);
        assert!(!would_be_countered_for_targets(&entry, &reqs, &s));

        s.objects.set_zone(c, Zone::Exile);
        let legs = recheck_stack_entry_targets(&entry, &reqs, &s);
        assert_eq!(legs, vec![TargetLegality::Illegal]);
        assert!(would_be_countered_for_targets(&entry, &reqs, &s));
    }

    // --- Finalize resolved spell -------------------------------------------

    #[test]
    fn finalize_instant_goes_to_owner_graveyard() {
        let mut s = GameState::new(2, 0);
        let card = put_object(&mut s, 0, Zone::Hand(0), instant_chars());
        let stack_id = s.announce_spell_on_stack(
            card, 0, TargetSelection::new(), vec![], None, vec![]);
        let entry = s.pop_stack_entry().unwrap();

        s.finalize_resolved_spell(entry);
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1);
        assert!(s.event_log.iter().any(|ev|
            matches!(ev, GameEvent::SpellResolved { object_id } if *object_id == stack_id)));
    }

    #[test]
    fn finalize_creature_enters_battlefield_with_summoning_sickness() {
        let mut s = GameState::new(2, 0);
        let card = put_object(&mut s, 0, Zone::Hand(0), creature_chars(2, 2));
        let stack_id = s.announce_spell_on_stack(
            card, 0, TargetSelection::new(), vec![], None, vec![]);
        let entry = s.pop_stack_entry().unwrap();

        s.finalize_resolved_spell(entry);
        let obj = s.objects.objects_in_zone(Zone::Battlefield).next().unwrap();
        assert!(obj.status.summoning_sick);

        let etb = s.event_log.iter().any(|ev|
            matches!(ev, GameEvent::EntersBattlefield { was_cast: true, .. })
        );
        assert!(etb, "expected EntersBattlefield event");
        // The stack-side id becomes LKI; its zone was Stack at that point.
        assert_eq!(s.lki(stack_id).unwrap().zone, Zone::Stack);
    }

    #[test]
    fn finalize_spell_emits_zone_change_stack_to_graveyard() {
        let mut s = GameState::new(2, 0);
        let card = put_object(&mut s, 0, Zone::Hand(0), instant_chars());
        let stack_id = s.announce_spell_on_stack(
            card, 0, TargetSelection::new(), vec![], None, vec![]);
        let entry = s.pop_stack_entry().unwrap();

        s.finalize_resolved_spell(entry);

        let found = s.event_log.iter().any(|ev| matches!(
            ev,
            GameEvent::ZoneChange {
                object_id, from: Zone::Stack, to: Zone::Graveyard(0),
                cause: MoveCause::SpellResolution, ..
            } if *object_id == stack_id
        ));
        assert!(found, "expected Stack→Graveyard ZoneChange(SpellResolution)");
    }

    // --- Countering --------------------------------------------------------

    #[test]
    fn counter_resolved_spell_moves_to_graveyard_and_emits_event() {
        let mut s = GameState::new(2, 0);
        let card = put_object(&mut s, 0, Zone::Hand(0), instant_chars());
        let stack_id = s.announce_spell_on_stack(
            card, 0, TargetSelection::new(), vec![], None, vec![]);
        let entry = s.pop_stack_entry().unwrap();

        s.counter_resolved_spell(entry);
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1);
        assert!(s.event_log.iter().any(|ev|
            matches!(ev, GameEvent::SpellCountered { object_id } if *object_id == stack_id)));
    }

    #[test]
    fn counter_ability_emits_countered_event_no_zone_change() {
        let mut s = GameState::new(2, 0);
        s.push_stack_entry(StackEntry::new_activated_ability(
            42, 10, 0, /*card=*/ 1, /*ability=*/ 1, "T: deal 1".into(),
            TargetSelection::new(), vec![], None));
        let before = s.event_log.len();
        let entry = s.pop_stack_entry().unwrap();
        s.counter_resolved_ability(entry);
        assert_eq!(s.event_log.len(), before + 1);
        assert!(matches!(
            s.event_log.last().unwrap(),
            GameEvent::SpellCountered { object_id: 42 }
        ));
    }

    // --- remove_stack_entry_by_id ------------------------------------------

    #[test]
    fn remove_stack_entry_by_id_removes_middle() {
        let mut s = GameState::new(2, 0);
        for id in [1, 2, 3] {
            s.push_stack_entry(StackEntry::new_spell(
                id, 0, 1, instant_chars(),
                TargetSelection::new(), vec![], None));
        }
        let removed = s.remove_stack_entry_by_id(2).unwrap();
        assert_eq!(removed.id, 2);
        let ids: Vec<_> = s.stack_entries().iter().map(|e| e.id).collect();
        assert_eq!(ids, vec![1, 3]);
    }

    // --- damage_target_is_stack_entry --------------------------------------

    #[test]
    fn damage_target_stack_entry_check() {
        let mut s = GameState::new(2, 0);
        let card = put_object(&mut s, 0, Zone::Hand(0), instant_chars());
        let stack_id = s.announce_spell_on_stack(
            card, 0, TargetSelection::new(), vec![], None, vec![]);
        assert!(damage_target_is_stack_entry(DamageTarget::Object(stack_id), &s));
        assert!(!damage_target_is_stack_entry(DamageTarget::Object(card), &s));
        assert!(!damage_target_is_stack_entry(DamageTarget::Object(999), &s));
        assert!(!damage_target_is_stack_entry(DamageTarget::Player(0), &s));
    }

    // --- Full CR 601 + 608 round-trip --------------------------------------

    #[test]
    fn full_cast_and_resolve_targeted_spell() {
        // Integration sketch: cast Lightning-Bolt-like spell targeting
        // a creature, resolve it normally.
        let mut s = GameState::new(2, 0);
        let creature = put_object(&mut s, 1, Zone::Battlefield, creature_chars(2, 2));
        // Make it opponent-controlled.
        s.objects.get_mut(creature).unwrap().controller = 1;
        let spell = put_object(&mut s, 0, Zone::Hand(0), instant_chars());

        let stack_id = s.announce_spell_on_stack(
            spell, 0, one_creature_target(creature), vec![], None, vec![]);
        s.emit_spell_cast(stack_id);

        let entry = s.pop_stack_entry().unwrap();
        let req = TargetRequirement {
            filter: TargetFilter::Permanent(ObjectFilter::creature()),
            count: TargetCount::Exactly(1),
            controller: None,
        };
        match s.recheck_and_classify_resolution(&entry, std::slice::from_ref(&req)) {
            ResolutionOutcome::Resolve { target_legality } => {
                assert_eq!(target_legality, vec![TargetLegality::Legal]);
            }
            _ => panic!("unexpected counter"),
        }
        s.finalize_resolved_spell(entry);

        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1);
        assert!(s.stack_is_empty());
    }

    #[test]
    fn full_cast_then_countered_by_rules_when_target_vanishes() {
        let mut s = GameState::new(2, 0);
        let creature = put_object(&mut s, 1, Zone::Battlefield, creature_chars(2, 2));
        let spell = put_object(&mut s, 0, Zone::Hand(0), instant_chars());

        let stack_id = s.announce_spell_on_stack(
            spell, 0, one_creature_target(creature), vec![], None, vec![]);
        s.emit_spell_cast(stack_id);

        // In between casting and resolution, target dies.
        s.objects.set_zone(creature, Zone::Graveyard(1));

        let entry = s.pop_stack_entry().unwrap();
        let req = target_creature();
        match s.recheck_and_classify_resolution(&entry, std::slice::from_ref(&req)) {
            ResolutionOutcome::CounteredIllegalTargets => {}
            _ => panic!("expected CounteredIllegalTargets"),
        }
        s.counter_resolved_spell(entry);
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1);
        assert!(s.event_log.iter().any(|ev|
            matches!(ev, GameEvent::SpellCountered { object_id } if *object_id == stack_id)));
    }

    /// CR 303.4f — an Aura permanent spell, on resolution, enters the
    /// battlefield already attached to the object its spell targeted.
    /// `finalize_resolved_spell` performs the attach via `Effect::Attach`.
    #[test]
    fn aura_spell_attaches_to_target_on_resolution() {
        let mut s = GameState::new(2, 0);
        let creature = put_object(&mut s, 1, Zone::Battlefield, creature_chars(2, 2));
        s.objects.get_mut(creature).unwrap().controller = 1;

        let mut aura_chars = Characteristics {
            mana_cost: Some(ManaCost::parse("{W}").unwrap()),
            colors: ColorSet::white(),
            types: TypeLine::ENCHANTMENT.into(),
            ..Default::default()
        };
        aura_chars.is_aura = true;
        let aura = put_object(&mut s, 0, Zone::Hand(0), aura_chars);

        let stack_id = s.announce_spell_on_stack(
            aura, 0, one_creature_target(creature), vec![], None, vec![]);
        s.emit_spell_cast(stack_id);

        let entry = s.pop_stack_entry().unwrap();
        s.finalize_resolved_spell(entry);

        // The Aura is on the battlefield (re-id'd off the stack) and wired
        // bidirectionally to the creature it enchanted.
        let aura_bf = s.objects.iter()
            .find(|o| o.characteristics.is_aura && o.zone.is_battlefield())
            .map(|o| o.id)
            .expect("Aura should be on the battlefield");
        assert_eq!(s.objects.get(aura_bf).unwrap().attached_to, Some(creature));
        assert_eq!(s.objects.get(creature).unwrap().attachments, vec![aura_bf]);
    }

    /// An Aura whose only target became illegal before resolution is
    /// countered by CR 608.2b — it never enters the battlefield (so the
    /// auto-attach never fires on a dangling target).
    #[test]
    fn aura_spell_countered_when_target_vanishes() {
        let mut s = GameState::new(2, 0);
        let creature = put_object(&mut s, 1, Zone::Battlefield, creature_chars(2, 2));
        let mut aura_chars = Characteristics {
            types: TypeLine::ENCHANTMENT.into(),
            ..Default::default()
        };
        aura_chars.is_aura = true;
        let aura = put_object(&mut s, 0, Zone::Hand(0), aura_chars);

        let stack_id = s.announce_spell_on_stack(
            aura, 0, one_creature_target(creature), vec![], None, vec![]);
        s.emit_spell_cast(stack_id);
        // Enchanted creature leaves before the Aura resolves.
        s.objects.set_zone(creature, Zone::Graveyard(1));

        let entry = s.pop_stack_entry().unwrap();
        let req = target_creature();
        match s.recheck_and_classify_resolution(&entry, std::slice::from_ref(&req)) {
            ResolutionOutcome::CounteredIllegalTargets => {}
            _ => panic!("expected CounteredIllegalTargets"),
        }
        s.counter_resolved_spell(entry);
        assert!(!s.objects.iter()
            .any(|o| o.characteristics.is_aura && o.zone.is_battlefield()),
            "countered Aura must not reach the battlefield");
    }

    // --- serde roundtrip of a StackEntry (spell) ---------------------------

    #[test]
    fn stack_entry_spell_roundtrip() {
        let entry = StackEntry::new_spell(
            1, 0, 42, instant_chars(),
            TargetSelection { targets: vec![TargetChoice::Player(1)], clause_lengths: Vec::new() },
            vec![ModeChoice::new(vec![0, 1])], Some(3),
        );
        let json = serde_json::to_string(&entry).unwrap();
        let back: StackEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(back.id, 1);
        assert!(back.is_spell());
        assert_eq!(back.x_value, Some(3));
    }

    // --- enters_with clause resolution -------------------------------------

    /// Find the single permanent currently on the battlefield after
    /// a resolution. Test helper for `enters_with` assertions — the
    /// post-`finalize_resolved_spell` battlefield id differs from
    /// the stack id by CR 400.7 re-identification.
    fn only_battlefield_permanent(s: &GameState) -> crate::objects::ObjectId {
        let ids = s.objects.ids_in_zone_sorted(Zone::Battlefield);
        assert_eq!(ids.len(), 1, "expected exactly one permanent on battlefield");
        ids[0]
    }

    #[test]
    fn enters_with_fixed_counters_places_counters_before_sba() {
        use crate::registry::EntersWithSpec;
        let mut s = GameState::new(2, 0);
        // 0/0 creature on the stack; must survive SBA after entering
        // because enters_with places +1/+1 counters first.
        let obj = put_object(&mut s, 0, Zone::Stack, creature_chars(0, 0));
        let mut entry = StackEntry::new_spell(
            obj, 0, 1, creature_chars(0, 0),
            TargetSelection::new(), vec![], None,
        );
        entry.enters_with = vec![EntersWithSpec::Counters {
            kind: CounterKind::PlusOnePlusOne,
            count: 2,
        }];
        s.finalize_resolved_spell(entry);
        let new_id = only_battlefield_permanent(&s);
        let o = s.objects.get(new_id).unwrap();
        assert_eq!(o.count_counters(CounterKind::PlusOnePlusOne), 2);
    }

    #[test]
    fn enters_with_counters_from_x_reads_entry_x_value() {
        use crate::registry::EntersWithSpec;
        let mut s = GameState::new(2, 0);
        let obj = put_object(&mut s, 0, Zone::Stack, creature_chars(0, 0));
        let mut entry = StackEntry::new_spell(
            obj, 0, 1, creature_chars(0, 0),
            TargetSelection::new(), vec![], Some(5),
        );
        entry.enters_with = vec![EntersWithSpec::CountersFromX {
            kind: CounterKind::PlusOnePlusOne,
        }];
        s.finalize_resolved_spell(entry);
        let new_id = only_battlefield_permanent(&s);
        assert_eq!(
            s.objects.get(new_id).unwrap()
                .count_counters(CounterKind::PlusOnePlusOne),
            5,
        );
    }

    #[test]
    fn enters_with_counters_from_x_with_no_x_is_zero_counters() {
        use crate::registry::EntersWithSpec;
        let mut s = GameState::new(2, 0);
        let obj = put_object(&mut s, 0, Zone::Stack, creature_chars(2, 2));
        let mut entry = StackEntry::new_spell(
            obj, 0, 1, creature_chars(2, 2),
            TargetSelection::new(), vec![], None, // no X announced
        );
        entry.enters_with = vec![EntersWithSpec::CountersFromX {
            kind: CounterKind::PlusOnePlusOne,
        }];
        s.finalize_resolved_spell(entry);
        let new_id = only_battlefield_permanent(&s);
        assert_eq!(
            s.objects.get(new_id).unwrap()
                .count_counters(CounterKind::PlusOnePlusOne),
            0,
        );
    }

    #[test]
    fn enters_with_counters_from_delve_count_reads_entry_delve_count() {
        use crate::registry::EntersWithSpec;
        let mut s = GameState::new(2, 0);
        let obj = put_object(&mut s, 0, Zone::Stack, creature_chars(3, 3));
        let mut entry = StackEntry::new_spell(
            obj, 0, 1, creature_chars(3, 3),
            TargetSelection::new(), vec![], None,
        );
        entry.delve_count = 4;
        entry.enters_with = vec![EntersWithSpec::CountersFromDelveCount {
            kind: CounterKind::PlusOnePlusOne,
        }];
        s.finalize_resolved_spell(entry);
        let new_id = only_battlefield_permanent(&s);
        assert_eq!(
            s.objects.get(new_id).unwrap()
                .count_counters(CounterKind::PlusOnePlusOne),
            4,
            "delve_count=4 → 4 +1/+1 counters",
        );
    }

    #[test]
    fn enters_with_counters_from_delve_count_zero_when_not_delved() {
        use crate::registry::EntersWithSpec;
        let mut s = GameState::new(2, 0);
        let obj = put_object(&mut s, 0, Zone::Stack, creature_chars(3, 3));
        let mut entry = StackEntry::new_spell(
            obj, 0, 1, creature_chars(3, 3),
            TargetSelection::new(), vec![], None,
        );
        // delve_count left at 0 — caster didn't delve.
        entry.enters_with = vec![EntersWithSpec::CountersFromDelveCount {
            kind: CounterKind::PlusOnePlusOne,
        }];
        s.finalize_resolved_spell(entry);
        let new_id = only_battlefield_permanent(&s);
        assert_eq!(
            s.objects.get(new_id).unwrap()
                .count_counters(CounterKind::PlusOnePlusOne),
            0,
        );
    }

    #[test]
    fn enters_with_tapped_taps_the_permanent() {
        use crate::registry::EntersWithSpec;
        let mut s = GameState::new(2, 0);
        let obj = put_object(&mut s, 0, Zone::Stack, creature_chars(2, 2));
        let mut entry = StackEntry::new_spell(
            obj, 0, 1, creature_chars(2, 2),
            TargetSelection::new(), vec![], None,
        );
        entry.enters_with = vec![EntersWithSpec::Tapped];
        s.finalize_resolved_spell(entry);
        let new_id = only_battlefield_permanent(&s);
        assert!(s.objects.get(new_id).unwrap().is_tapped());
    }

    #[test]
    fn enters_tapped_unless_control_matching_checkland() {
        use crate::registry::{CardRegistry, EntersWithSpec};
        use crate::targets::ObjectFilter;
        use crate::types::SubtypeSet;
        let mut reg = CardRegistry::new();
        let mountain = reg.interner_mut().intern("Mountain");
        let filter = ObjectFilter::permanent().with_subtypes_any(vec![mountain]);

        // No Mountain controlled → the check-land enters TAPPED.
        {
            let mut s = GameState::new(2, 0);
            let obj = put_object(&mut s, 0, Zone::Stack, creature_chars(2, 2));
            let mut entry = StackEntry::new_spell(
                obj, 0, 1, creature_chars(2, 2),
                TargetSelection::new(), vec![], None,
            );
            entry.enters_with = vec![EntersWithSpec::TappedUnlessControl {
                filter: filter.clone(),
            }];
            s.finalize_resolved_spell(entry);
            let new_id = only_battlefield_permanent(&s);
            assert!(s.objects.get(new_id).unwrap().is_tapped(),
                "no Mountain controlled → check-land enters tapped");
        }

        // Control a Mountain → the check-land enters UNTAPPED.
        {
            let mut s = GameState::new(2, 0);
            let mut mtn = creature_chars(0, 0);
            mtn.subtypes = SubtypeSet::from_names(reg.interner_mut(), ["Mountain"]);
            put_object(&mut s, 0, Zone::Battlefield, mtn);
            let obj = put_object(&mut s, 0, Zone::Stack, creature_chars(2, 2));
            let mut entry = StackEntry::new_spell(
                obj, 0, 1, creature_chars(2, 2),
                TargetSelection::new(), vec![], None,
            );
            entry.enters_with = vec![EntersWithSpec::TappedUnlessControl {
                filter: filter.clone(),
            }];
            s.finalize_resolved_spell(entry);
            let entering = s.objects
                .objects_in_zone(Zone::Battlefield)
                .find(|o| !o.characteristics.subtypes.contains(mountain))
                .expect("the entering check-land");
            assert!(!entering.is_tapped(),
                "controlling a Mountain → check-land enters untapped");
        }

        // An OPPONENT's Mountain does NOT count (only you-control matches).
        {
            let mut s = GameState::new(2, 0);
            let mut mtn = creature_chars(0, 0);
            mtn.subtypes = SubtypeSet::from_names(reg.interner_mut(), ["Mountain"]);
            put_object(&mut s, 1, Zone::Battlefield, mtn); // opponent controls it
            let obj = put_object(&mut s, 0, Zone::Stack, creature_chars(2, 2));
            let mut entry = StackEntry::new_spell(
                obj, 0, 1, creature_chars(2, 2),
                TargetSelection::new(), vec![], None,
            );
            entry.enters_with = vec![EntersWithSpec::TappedUnlessControl {
                filter: filter.clone(),
            }];
            s.finalize_resolved_spell(entry);
            let entering = s.objects
                .objects_in_zone(Zone::Battlefield)
                .find(|o| !o.characteristics.subtypes.contains(mountain))
                .expect("the entering check-land");
            assert!(entering.is_tapped(),
                "an opponent's Mountain does not satisfy 'you control' → tapped");
        }
    }

    #[test]
    fn enters_tapped_unless_control_count_fast_and_slow_lands() {
        use crate::registry::EntersWithSpec;
        use crate::targets::ObjectFilter;
        use crate::types::TypeLine;

        let land_chars = || crate::objects::Characteristics {
            types: TypeLine::LAND.into(), ..Default::default() };

        // Helper: resolve a land with `spec` while the controller already
        // controls `other_lands` plain lands; return whether it entered tapped.
        let entered_tapped = |spec: EntersWithSpec, other_lands: usize| -> bool {
            let mut s = GameState::new(2, 0);
            for _ in 0..other_lands {
                put_object(&mut s, 0, Zone::Battlefield, land_chars());
            }
            let obj = put_object(&mut s, 0, Zone::Stack, land_chars());
            let mut entry = StackEntry::new_spell(
                obj, 0, 1, land_chars(), TargetSelection::new(), vec![], None);
            entry.enters_with = vec![spec];
            s.finalize_resolved_spell(entry);
            // The entrant is the most recently created battlefield land.
            let id = s.objects.objects_in_zone(Zone::Battlefield)
                .map(|o| o.id).max().expect("a battlefield land");
            s.objects.get(id).unwrap().is_tapped()
        };

        // land_chars() is a LAND, so the seeded permanents match a land filter.
        let land = || ObjectFilter::permanent().with_types(TypeLine::LAND.into());

        // Fast-land: untapped with ≤2 OTHER lands, tapped with ≥3.
        let fast = || EntersWithSpec::TappedUnlessControlCount {
            filter: land(), min: 0, max: 2 };
        assert!(!entered_tapped(fast(), 0), "fast-land: 0 others → untapped");
        assert!(!entered_tapped(fast(), 2), "fast-land: 2 others → untapped");
        assert!(entered_tapped(fast(), 3), "fast-land: 3 others → tapped");

        // Slow-land: tapped with <2 OTHER lands, untapped with ≥2.
        let slow = || EntersWithSpec::TappedUnlessControlCount {
            filter: land(), min: 2, max: u32::MAX };
        assert!(entered_tapped(slow(), 1), "slow-land: 1 other → tapped");
        assert!(!entered_tapped(slow(), 2), "slow-land: 2 others → untapped");
    }

    #[test]
    fn enters_tapped_unless_any_player_life_at_most() {
        use crate::registry::EntersWithSpec;
        use crate::types::TypeLine;
        let land_chars = || crate::objects::Characteristics {
            types: TypeLine::LAND.into(), ..Default::default() };
        let resolve = |life0: i32| -> bool {
            let mut s = GameState::new(2, 0);
            s.player_mut(0).life = life0; // controller's life
            // opponent stays at default (20) — "a player" = any player.
            let obj = put_object(&mut s, 0, Zone::Stack, land_chars());
            let mut entry = StackEntry::new_spell(
                obj, 0, 1, land_chars(), TargetSelection::new(), vec![], None);
            entry.enters_with =
                vec![EntersWithSpec::TappedUnlessAnyPlayerLifeAtMost { life: 13 }];
            s.finalize_resolved_spell(entry);
            let id = only_battlefield_permanent(&s);
            s.objects.get(id).unwrap().is_tapped()
        };
        assert!(resolve(20), "both players >13 life → enters tapped");
        assert!(!resolve(13), "a player at exactly 13 life → enters untapped");
        assert!(!resolve(5), "a player ≤13 life → enters untapped");
    }

    #[test]
    fn enters_tapped_unless_pay_life_shockland() {
        use crate::registry::EntersWithSpec;
        use crate::types::TypeLine;
        let land_chars = || crate::objects::Characteristics {
            types: TypeLine::LAND.into(), ..Default::default() };
        // Returns (tapped?, controller life after).
        let resolve = |life0: i32, pay: bool| -> (bool, i32) {
            let mut s = GameState::new(2, 0);
            s.player_mut(0).life = life0;
            let obj = put_object(&mut s, 0, Zone::Stack, land_chars());
            let mut entry = StackEntry::new_spell(
                obj, 0, 1, land_chars(), TargetSelection::new(), vec![], None);
            entry.enters_with = vec![EntersWithSpec::TappedUnlessPayLife { life: 2 }];
            s.finalize_resolved_spell(entry);
            assert_eq!(s.objects.get(obj).unwrap().zone, Zone::Stack);
            assert!(s.pending_choice.take().is_some());
            s.answer_entry_payment(obj, pay);
            let id = only_battlefield_permanent(&s);
            (s.objects.get(id).unwrap().is_tapped(), s.player(0).life)
        };
        // Comfortable life → pay 2, enter untapped.
        assert_eq!(resolve(20, true), (false, 18));
        assert_eq!(resolve(20, false), (true, 20));
        // Paying exactly the remaining life is legal; SBAs happen later.
        assert_eq!(resolve(2, true), (false, 0));
        // Can't afford → tapped, life unchanged.
        assert_eq!(resolve(1, false), (true, 1));
    }
}
