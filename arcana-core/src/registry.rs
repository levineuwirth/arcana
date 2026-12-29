// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! [`CardRegistry`] — the static dispatch table for card behavior.
//!
//! Addendum Section 11 / Phase 1 Task #21. Depends on tasks 4
//! (objects), 13 (effects), 15 (triggers).
//!
//! # Model
//!
//! Every card known to the engine is registered as a
//! [`CardDefinition`]. The registry returns definitions by
//! [`CardId`] (for fast lookup at resolution) and by name (for deck
//! construction and debug output). The registry is **shared, never
//! cloned** — callbacks may be plain `fn` pointers because they
//! don't need to live inside `GameState`.
//!
//! # Ability taxonomy
//!
//! - [`SpellAbilityDef`] — the effect that fires when the spell
//!   resolves. Only instant and sorcery cards need one; permanent
//!   spells' only spell-ability is "this becomes a permanent".
//! - [`ActivatedAbilityDef`] — an ability on a permanent that the
//!   controller can activate at a cost (CR 602). Mana abilities
//!   (CR 605) are marked as such and don't use the stack.
//! - [`TriggeredAbilityDef`] (re-exported from
//!   [`crate::triggers`]) — "whenever / when / at" abilities.
//! - Static abilities aren't modeled yet — Phase 1 handles them
//!   via the layer system directly (see `layers.rs`).
//!
//! # Target rechecking
//!
//! The registry's [`SpellAbilityDef::target_requirements`] and
//! [`ActivatedAbilityDef::target_requirements`] feed both the
//! legal-action enumerator (Task #19) and the CR 608.2b recheck at
//! resolution (Task #20's `resolve_top_of_stack`). A spell with
//! no target requirements has an empty vector.

use crate::collections::HashMap;

use crate::effects::Effect;
use crate::mana::ManaCost;
use crate::objects::{Characteristics, ObjectId};
use crate::stack::StackEntry;
use crate::state::GameState;
use crate::targets::{TargetRequirement, TargetSelection};
use crate::triggers::TriggeredAbilityDef;
use crate::types::{CardId, CounterKind, PlayerId, SmallString, StringInterner, SupertypeSet};

// =============================================================================
// Effect function signatures
// =============================================================================

/// Produces the effect list for a resolving spell. Called by
/// [`crate::engine::step`] between popping the stack entry and
/// finalizing it.
pub type SpellEffectFn =
    fn(&GameState, &StackEntry, &CardRegistry) -> Vec<Effect>;

/// Modal-spell dispatcher. Use as a card's `spell_ability.effect`
/// when the card is modal AND the def carries
/// [`CardDefinition::mode_effects`]. Reads `entry.modes[0].mode_indices`
/// and concatenates the chosen per-mode callbacks' effects in card
/// order (CR 700.2c — sorted ascending by `ModeChoice::new`).
///
/// If the def has no `mode_effects` (set-up bug or the card isn't
/// actually modal), this returns an empty `Vec` rather than panicking
/// — consistent with [`crate::effects::Effect::execute`]'s defensive
/// posture toward missing state.
pub fn dispatch_modal_effect(
    state: &GameState,
    entry: &StackEntry,
    registry: &CardRegistry,
) -> Vec<Effect> {
    let card_id = match &entry.kind {
        crate::stack::StackEntryKind::Spell { card_id, .. } => *card_id,
        _ => return Vec::new(),
    };
    let Some(def) = registry.get(card_id) else { return Vec::new(); };
    let Some(mode_fns) = def.mode_effects.as_ref() else { return Vec::new(); };
    let Some(choice) = entry.modes.first() else { return Vec::new(); };
    let mut out = Vec::new();
    for &idx in &choice.mode_indices {
        if let Some(f) = mode_fns.get(idx) {
            out.extend(f(state, entry, registry));
        }
    }
    out
}

/// Produces the effect list for a resolving activated ability.
/// Non-mana activated abilities go on the stack and resolve through
/// this callback; mana abilities skip the stack and the engine
/// calls their effect fn directly.
pub type ActivatedEffectFn =
    fn(&GameState, &ActivationContext, &CardRegistry) -> Vec<Effect>;

/// CR 602.5b — a pure ACTIVATION precondition: "you may activate this
/// ability only if <condition>". Receives the game state, the ability's
/// source object id, the activating player, and the registry (so a
/// condition can resolve subtype/card names — e.g.
/// [`crate::conditions::you_control_subtype`] for "only if you control a
/// Swamp / a Yanggu planeswalker", or
/// [`crate::conditions::an_opponent_graveyard_at_least`]). Returns
/// `true` to allow the ability to be offered as a legal action. Unlike a
/// cost nothing is paid; like [`ActivationCost::min_self_counters`] it
/// only gates legality, and shares the [`crate::conditions`] predicate
/// helpers an intervening-if uses (same `(state, source, controller,
/// reg)` shape as [`crate::triggers::InterveningIfFn`]).
pub type ActivationConditionFn =
    fn(&GameState, ObjectId, PlayerId, &CardRegistry) -> bool;

/// A SELF-referential dynamic reduction of an activated ability's generic
/// mana cost: "this ability costs {1} less to activate for each other
/// artifact you control" (Etherium Pteramander), "{1} less per basic land
/// type among lands you control" (Domain — Radha's Firebrand, Jodah's
/// Codex), "{1} less per quest counter on it" (Quest for the Necropolis).
/// Returns the number of generic mana to subtract;
/// the legal-action enumerator applies it via `with_generic_delta(-n)` with
/// a floor of zero on the generic component (mana abilities are exempt,
/// like the [`crate::layers`] Training-Grounds `ability_cost_delta`, but
/// that one is an EXTERNAL continuous effect another permanent emits — this
/// is intrinsic to the ability itself). Same `(state, source, controller,
/// reg)` shape as [`ActivationConditionFn`]; written with the
/// [`crate::conditions`] count helpers. The two stack additively (intrinsic
/// reduction then the external delta), matching CR 601.2f/602.5 cost
/// modification being commutative over generic mana.
pub type ActivationCostReductionFn =
    fn(&GameState, ObjectId, PlayerId, &CardRegistry) -> u32;

// =============================================================================
// ActivationContext
// =============================================================================

/// Parameters passed to an activated ability's effect function.
/// Mirrors the subset of [`crate::actions::Action::ActivateAbility`]
/// the effect cares about.
#[derive(Clone, Debug)]
pub struct ActivationContext {
    pub source: ObjectId,
    pub controller: PlayerId,
    pub ability_index: usize,
    pub targets: TargetSelection,
    pub x_value: Option<u32>,
    /// Registry key of the source card. Stable across the source
    /// object's zone-change re-id (CR 400.7), so effects that read the
    /// source's *printed* characteristics still work after a cost
    /// moved the card (Scavenge exiles its source, then needs the
    /// card's printed power at resolution).
    pub card_id: CardId,
    /// The permanents sacrificed to pay this activation's "sacrifice a
    /// [permanent]" cost, by the ids they had on the battlefield, in the
    /// order they were paid (A1.5bp). The source's own "sacrifice this"
    /// is not listed: that permanent is `source`. Read what they were
    /// with [`crate::script::power_of`], [`crate::script::toughness_of`]
    /// and [`crate::script::mana_value_of`] ("the sacrificed creature's
    /// toughness"), and [`crate::script::was`] ("if it was a Human").
    pub sacrificed: Vec<ObjectId>,
    /// The cards exiled from the graveyard to pay this activation's "exile
    /// a [card] from your graveyard" cost, by the ids they have in exile, in
    /// the order they were paid ("a copy of the exiled card").
    pub exiled: Vec<ObjectId>,
}

// =============================================================================
// CardDefinition
// =============================================================================

/// Everything the engine needs to know about a card's printed form
/// and abilities. Ownership lives in [`CardRegistry`]; game objects
/// refer to definitions by [`CardId`].
#[derive(Clone, Debug)]
pub struct CardDefinition {
    /// Interned card name (`"Lightning Bolt"`, `"Mountain"`…).
    pub name: SmallString,
    /// Base characteristics — mana cost, type line, base P/T, colors.
    /// When a permanent enters the battlefield or a spell is cast,
    /// this is cloned into the [`GameObject`] as its starting point
    /// before the layer system applies.
    pub base_characteristics: Characteristics,
    /// Resolution behavior for instants and sorceries.
    ///
    /// `None` for permanent spells (creature/artifact/enchantment/
    /// planeswalker/battle/land cards). Their resolution is
    /// "becomes a permanent", handled by the stack-finalizer.
    pub spell_ability: Option<SpellAbilityDef>,
    pub activated_abilities: Vec<ActivatedAbilityDef>,
    pub triggered_abilities: Vec<TriggeredAbilityDef>,
    /// CR 121.6a "enters with" clauses printed on the card itself
    /// (not state-installed replacements from other permanents).
    /// The engine applies these during spell resolution, before
    /// `after_enter_battlefield` runs SBA, so 0/0 creatures with
    /// "enters with X +1/+1 counters" survive.
    ///
    /// Other-source ETB replacements (Hardened Scales, Doubling
    /// Season) live on `GameState::replacement_effects` and compose
    /// through `place_counters`.
    pub enters_with: Vec<EntersWithSpec>,
    /// Multi-face relationship, if any (Adventure, Split, MDFC,
    /// Transform — Phase 2-B seeds Adventure first). `None` for the
    /// vast majority of cards. When `Some`, the secondary face data
    /// rides inline on the variant, keeping the type system's "is
    /// this card multi-face" check to a single `Option` match.
    pub alternate_face: Option<AlternateFace>,
    /// CR 711.4 — combined-characteristics view for Split cards in
    /// zones other than the stack. Populated by
    /// [`CardRegistry::register`] when it sees a [`AlternateFace::Split`]
    /// definition, with no content: left-face and right-face merged
    /// (combined name, concatenated mana cost, union of colors / types
    /// / subtypes / supertypes / keywords). `None` for every other
    /// card. See [`Self::initial_characteristics`] for the hook that
    /// routes hand / library / graveyard objects through this view.
    pub combined_characteristics: Option<Characteristics>,
    /// Sidecar map: dynamic-X resolvers per triggered-ability id.
    /// Wire via `with_trigger_dynamic_x(id, fn)`. Read via
    /// [`crate::triggers::TriggeredAbilityDef::dynamic_x_resolver`].
    /// Empty for the vast majority of triggers; this sidecar exists
    /// so card files don't need to thread a new field into every
    /// `TriggeredAbilityDef` literal (1,800+ files).
    pub dynamic_x: Vec<(crate::types::TriggerId, crate::triggers::DynamicXFn)>,
    /// Triggered abilities whose legal targets depend on the event ("with
    /// lesser mana value"). Wire via `with_trigger_targets(id, fn)`.
    pub trigger_targets: Vec<(crate::types::TriggerId, crate::triggers::TriggerTargetsFn)>,
    /// Ids of triggered abilities whose `intervening_if` is part of the
    /// trigger event and is not checked again on resolution. Wire via
    /// [`Self::with_trigger_time_condition`].
    pub trigger_time_conditions: Vec<crate::types::TriggerId>,
    /// Can a triggered ability of this card tell what set it off, other than
    /// by the targets chosen for it? If not, two of its triggers from
    /// different events are the same to the player who orders them (CR
    /// 603.3b), who is not asked about them. `true` until the catalog says
    /// otherwise ([`CardRegistry::only_these_read_their_event`]).
    pub reads_trigger_event: bool,
    /// "Choose one" clauses for registered triggers, keyed by ability id.
    /// Modes are chosen at stack placement, before their own targets.
    pub trigger_modes: Vec<(crate::types::TriggerId, Vec<crate::triggers::TriggerMode>)>,
    /// Sidecar: per-mode effect callbacks for modal spells (CR 700.2).
    /// Index by clause position in `SpellAbilityDef.modal.clauses`.
    /// `None` for non-modal cards. When `Some`, set the spell ability's
    /// `effect` field to [`dispatch_modal_effect`] — the dispatcher
    /// reads `entry.modes` and runs every chosen index's callback in
    /// concatenated card order (CR 700.2c). Sidecar to keep the
    /// SpellAbilityDef literal stable across 2,400+ card files.
    pub mode_effects: Option<Vec<SpellEffectFn>>,
    /// Sidecar: per-triggered-ability face gate (CR 712). Maps a
    /// trigger id to the `visible_face` (0 = front, 1 = back) on which
    /// that trigger is active — the triggered-ability analogue of
    /// [`ActivatedAbilityDef::face_gate`]. A back-face-only trigger on
    /// a transforming DFC (werewolf night side, flipped Battle, etc.)
    /// fires only while the object shows that face. Sidecar (not a
    /// `TriggeredAbilityDef` field) so the 1,800+ existing trigger
    /// literals stay stable. Empty = every trigger fires on any face.
    pub trigger_face_gates: Vec<(crate::types::TriggerId, u8)>,
    /// Sidecar: the triggered abilities below a Class's level bars, each with
    /// the level the Class has them from (CR 717.2a). See
    /// [`Self::with_trigger_level`].
    pub trigger_levels: Vec<(crate::types::TriggerId, u32)>,
    /// A static casting RESTRICTION this permanent imposes on its controller
    /// while on the battlefield (CR 601 permission) — e.g. Codie, Vociferous
    /// Codex's "You can't cast permanent spells." `None` for the vast majority.
    /// Enforced in `legal_actions` (the spell isn't enumerated as castable);
    /// not a layer/characteristic effect.
    pub cant_cast: Option<CastRestriction>,
    /// An alternative cost for this card's main spell face, from its
    /// caster's hand only. Normal timing and supported restrictions still
    /// apply. Defaulted so existing definitions grant no permission.
    pub free_cast_from_hand: Option<FreeCastCondition>,
    /// "You may exert this creature as it attacks" (CR 701.43d): its
    /// controller is asked as it is declared an attacker. What exerting
    /// does beyond not untapping is an ordinary triggered ability of the
    /// card on [`crate::triggers::self_exerted`].
    pub exert_as_attacks: bool,
    /// "This spell costs {1} less to cast for each …" (CR 601.2f): the
    /// card's own reduction of the generic part of its main face's cost,
    /// read as the spell is cast. `None` for almost every card. Applied by
    /// [`crate::legal_actions`] beside the continuous cost modifiers at
    /// every site that prices a cast of the main face.
    pub spell_cost_reduction: Option<SpellCostReductionFn>,
    /// Mandatory additional costs printed on this card's main spell face
    /// ("As an additional cost to cast this spell, …", CR 118.8 / 601.2f).
    /// Empty for almost every card. Multiple entries are conjunctive (all
    /// must be paid); use [`SpellAdditionalCost::Either`] for an "or"
    /// choice such as Lightning Axe ("discard a card or pay {5}"). Enforced
    /// at every site that casts the main face, including alternative-cost
    /// and free casts (CR 118.9d).
    pub spell_additional_costs: Vec<SpellAdditionalCost>,
}

/// A mandatory additional cost printed on a spell's main face
/// ("As an additional cost to cast this spell, …", CR 118.8 / 601.2f).
///
/// Unlike optional additional costs such as Kicker (CR 702.32), a mandatory
/// additional cost must be paid on every cast of the face it is printed on,
/// including alternative-cost and free casts (Flashback, Madness, Spell
/// Queller's `WithoutPayingManaCost`, resolution-time casts; CR 118.9d).
/// Paying a [`Self::PayMana`] branch adds to the total mana cost without
/// marking the spell kicked and without changing its mana value (CR 202.3).
#[derive(Clone, Debug)]
pub enum SpellAdditionalCost {
    /// Discard `count` chosen card(s) matching `filter` from your hand
    /// (excluding the card being cast itself, CR 601.2a). Use
    /// `ObjectFilter::default()` for "a card".
    Discard {
        filter: crate::targets::ObjectFilter,
        count: u32,
    },
    /// Sacrifice `count` chosen permanent(s) you control matching `filter`
    /// (CR 118.8). Controller is always restricted to the caster at
    /// enumeration time.
    Sacrifice {
        filter: crate::targets::ObjectFilter,
        count: u32,
    },
    /// Pay `amount` life (legal only when `player.life >= amount as i32` or
    /// `amount == 0`, CR 119.4).
    PayLife(u32),
    /// Pay additional mana. Concatenated onto the spell's mana cost before
    /// CR 601.2f cost modifiers and reductions apply; does NOT set
    /// `StackEntry::kicked` and does NOT change the spell's mana value.
    PayMana(ManaCost),
    /// Exile `count` chosen card(s) matching `filter` from your graveyard
    /// (excluding the card being cast itself).
    ExileFromGraveyard {
        filter: crate::targets::ObjectFilter,
        count: u32,
    },
    /// Choose one of two mandatory additional cost alternatives ("discard
    /// a card or pay {5}", Lightning Axe; "sacrifice a creature or discard
    /// a card", Bone Shards).
    Either(Box<SpellAdditionalCost>, Box<SpellAdditionalCost>),
}

impl SpellAdditionalCost {
    /// "Discard `count` card(s)" (any card in hand, excluding self).
    pub fn discard(count: u32) -> Self {
        Self::Discard { filter: crate::targets::ObjectFilter::default(), count }
    }

    /// "Discard `count` [filtered] card(s)" from hand, excluding self.
    pub fn discard_filtered(filter: crate::targets::ObjectFilter, count: u32) -> Self {
        Self::Discard { filter, count }
    }

    /// "Sacrifice `count` [filtered] permanent(s)" you control.
    pub fn sacrifice(filter: crate::targets::ObjectFilter, count: u32) -> Self {
        Self::Sacrifice { filter, count }
    }

    /// "Pay `amount` life."
    pub fn pay_life(amount: u32) -> Self {
        Self::PayLife(amount)
    }

    /// "Pay `{...}`" as an additional mana cost (not kicker).
    pub fn pay_mana(cost: ManaCost) -> Self {
        Self::PayMana(cost)
    }

    /// "Exile `count` [filtered] card(s) from your graveyard."
    pub fn exile_from_graveyard(filter: crate::targets::ObjectFilter, count: u32) -> Self {
        Self::ExileFromGraveyard { filter, count }
    }

    /// "Pay `a` or `b`" (disjunctive mandatory additional cost).
    pub fn either(a: Self, b: Self) -> Self {
        Self::Either(Box::new(a), Box::new(b))
    }
}

/// A spell's own dynamic reduction of its generic mana cost: "this spell
/// costs {1} less to cast for each attacking creature you control"
/// (Embercleave). Receives the game state, the card being cast (still in
/// the zone it is cast from), the caster and the registry, and returns the
/// generic mana to subtract; the generic part floors at zero (CR 601.2f).
/// The spell analogue of [`ActivationCostReductionFn`].
pub type SpellCostReductionFn =
    fn(&GameState, ObjectId, PlayerId, &CardRegistry) -> u32;

pub use crate::objects::CastTimingRestriction;

/// A condition for a card's own alternative cost of paying no mana cost.
/// This grants neither another casting zone nor another timing window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FreeCastCondition {
    /// The caster has not completed any spell cast in this game.
    FirstSpellOfGame,
}

impl FreeCastCondition {
    pub fn is_met(self, state: &GameState, caster: PlayerId) -> bool {
        match self {
            Self::FirstSpellOfGame => state.player(caster).spells_cast_this_game == 0,
        }
    }
}

/// A static "you can't cast …" restriction a permanent imposes on its
/// controller (CR 601.3e). Checked against the would-be spell's type line when
/// enumerating casts; see [`CardDefinition::cant_cast`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CastRestriction {
    /// "You can't cast permanent spells." (Codie, Vociferous Codex)
    Permanents,
    /// "You can't cast creature spells."
    Creatures,
    /// "You can't cast noncreature spells."
    Noncreature,
}

impl CastRestriction {
    /// Does this restriction forbid casting a spell with type line `types`?
    pub fn forbids(self, types: crate::types::TypeLine) -> bool {
        match self {
            CastRestriction::Permanents => types.is_permanent(),
            CastRestriction::Creatures => types.is_creature(),
            CastRestriction::Noncreature => !types.is_creature(),
        }
    }
}

impl CardDefinition {
    /// Minimal constructor — pure-data cards (vanilla creatures,
    /// basic lands without printed abilities).
    pub fn new(name: SmallString, characteristics: Characteristics) -> Self {
        Self {
            name,
            base_characteristics: characteristics,
            spell_ability: None,
            activated_abilities: Vec::new(),
            triggered_abilities: Vec::new(),
            enters_with: Vec::new(),
            alternate_face: None,
            combined_characteristics: None,
            dynamic_x: Vec::new(),
            trigger_targets: Vec::new(),
            trigger_time_conditions: Vec::new(),
            reads_trigger_event: true,
            trigger_modes: Vec::new(),
            mode_effects: None,
            trigger_face_gates: Vec::new(),
            trigger_levels: Vec::new(),
            cant_cast: None,
            free_cast_from_hand: None,
            exert_as_attacks: false,
            spell_cost_reduction: None,
            spell_additional_costs: Vec::new(),
        }
    }

    /// "As an additional cost to cast this spell, …" (CR 118.8 / 601.2f).
    /// Chain multiple calls for conjunctive costs; use
    /// [`SpellAdditionalCost::either`] for an "or" choice. See
    /// [`Self::spell_additional_costs`].
    pub fn with_additional_cost(mut self, cost: SpellAdditionalCost) -> Self {
        self.spell_additional_costs.push(cost);
        self
    }

    /// "This spell costs {N} less to cast for …". See
    /// [`Self::spell_cost_reduction`].
    pub fn with_spell_cost_reduction(mut self, f: SpellCostReductionFn) -> Self {
        self.spell_cost_reduction = Some(f);
        self
    }

    /// "You may exert this creature as it attacks." See
    /// [`Self::exert_as_attacks`].
    pub fn with_exert_as_it_attacks(mut self) -> Self {
        self.exert_as_attacks = true;
        self
    }

    /// Give a printed trigger distinct modes. The ability's ordinary effect
    /// is replaced by the chosen clause, and shared targets are forbidden.
    /// This bounded API supports choosing exactly one mode, not entwine or
    /// multiple/repeated modes, and does not attach modes to runtime grants.
    pub fn with_trigger_modes(
        mut self,
        id: crate::types::TriggerId,
        modes: Vec<crate::triggers::TriggerMode>,
    ) -> Self {
        let ability = self.triggered_abilities.iter().find(|a| a.id == id)
            .expect("modal trigger must be registered first");
        assert!(ability.target_requirements.is_empty(), "modal targets belong to each mode");
        assert!(!modes.is_empty(), "modal trigger needs modes");
        assert!(!self.trigger_modes.iter().any(|(other, _)| *other == id), "duplicate modal trigger");
        self.trigger_modes.push((id, modes));
        self
    }

    /// Offer the main spell face from hand without paying its mana cost
    /// when `condition` holds. X is zero; supported additional costs and
    /// taxes still apply. This is independent of resolution-time grants.
    pub fn with_free_cast_from_hand(mut self, condition: FreeCastCondition) -> Self {
        self.free_cast_from_hand = Some(condition);
        self
    }

    /// Impose a static casting restriction on the controller while this
    /// permanent is on the battlefield (e.g. Codie: `CastRestriction::Permanents`).
    pub fn with_cant_cast(mut self, restriction: CastRestriction) -> Self {
        self.cant_cast = Some(restriction);
        self
    }

    /// Restrict when other players may cast spells while this permanent is
    /// on the battlefield (Teferi, Time Raveler:
    /// `CastTimingRestriction::OpponentsSorceryTiming`). Written into the
    /// card's characteristics, so every object made from it carries it.
    pub fn with_cast_timing(mut self, restriction: CastTimingRestriction) -> Self {
        self.base_characteristics.cast_timing = Some(restriction);
        if let Some(combined) = self.combined_characteristics.as_mut() {
            combined.cast_timing = Some(restriction);
        }
        self
    }

    /// Add a printed static ability (CR 604): the continuous effects it
    /// generates while this permanent is on the battlefield, as one
    /// [`crate::layers::StaticAbilityDef`]. Build each part with
    /// [`crate::objects::NULL_OBJECT_ID`] as its source and
    /// `Duration::WhileSourceOnBattlefield`; the engine points the parts
    /// at the permanent as it enters, on every entry route, before
    /// state-based actions and priority (A1.5br). Call once per ability:
    /// the parts of one call are one ability, and stay one group across
    /// layers: the first part decides which objects all of them reach. So
    /// "this creature and [others] have …" takes a call for each of the two
    /// sets. Written into the card's characteristics, as
    /// [`Self::with_cast_timing`] is, so every object made from the card,
    /// and every copy of it, carries the definition. A printed `*` goes
    /// here (a `self_pt_*` part): the engine reads it from the definition
    /// in every zone (CR 604.3), which an effect installed by an enters
    /// trigger cannot give.
    pub fn with_static(mut self, parts: Vec<crate::layers::ContinuousEffect>) -> Self {
        let def = crate::layers::StaticAbilityDef::new(parts);
        crate::layers::push_static_ability(&mut self.base_characteristics, def.clone());
        if let Some(combined) = self.combined_characteristics.as_mut() {
            crate::layers::push_static_ability(combined, def);
        }
        self
    }

    /// Add a printed static replacement effect (CR 614 / A1.5ec): installed
    /// synchronously as the permanent enters the battlefield (before SBAs,
    /// ETB triggers, or priority — no ETB trigger needed). Build the effect
    /// with [`crate::objects::NULL_OBJECT_ID`] as its source, `id: 0`, and
    /// [`crate::replacement::ReplacementDuration::WhileSourceOnBattlefield`]
    /// (or [`crate::replacement::ReplacementDuration::WhileSourceShowsFace`]
    /// for a back-face replacement on a transforming DFC).
    /// Stored on `Characteristics::static_abilities` so copies carry it too.
    pub fn with_replacement(self, effect: crate::replacement::ReplacementEffect) -> Self {
        self.with_replacements(vec![effect])
    }

    /// Add multiple printed static replacement effects (CR 614 / A1.5ec).
    /// See [`Self::with_replacement`].
    pub fn with_replacements(mut self, effects: Vec<crate::replacement::ReplacementEffect>) -> Self {
        let def = crate::layers::StaticAbilityDef::from_replacements(effects);
        crate::layers::push_static_ability(&mut self.base_characteristics, def.clone());
        if let Some(combined) = self.combined_characteristics.as_mut() {
            crate::layers::push_static_ability(combined, def);
        }
        self
    }

    /// Gate a triggered ability to a specific face (CR 712). `face` is
    /// 0 (front) or 1 (back); the trigger fires only while the object's
    /// `visible_face` matches. Use for a transforming DFC's back-face-
    /// only (or front-face-only) triggers.
    pub fn with_trigger_face_gate(
        mut self,
        trigger_id: crate::types::TriggerId,
        face: u8,
    ) -> Self {
        self.trigger_face_gates.push((trigger_id, face));
        self
    }

    /// The face gate for `trigger_id`, if any. `None` = fires on any face.
    pub fn trigger_face_gate(&self, trigger_id: crate::types::TriggerId) -> Option<u8> {
        self.trigger_face_gates.iter()
            .find(|(id, _)| *id == trigger_id)
            .map(|(_, face)| *face)
    }

    /// "As long as this Class is level N or greater, it has \[abilities\]"
    /// (CR 717.2a): triggered ability `trigger_id` is one of those, and
    /// triggers only from that level on. "When this Class becomes level N"
    /// needs no gate: it is
    /// [`CounterAdded`](crate::triggers::TriggerCondition::CounterAdded) of
    /// the Nth [`CounterKind::Level`].
    pub fn with_trigger_level(mut self, trigger_id: crate::types::TriggerId, level: u32) -> Self {
        self.trigger_levels.push((trigger_id, level));
        self
    }

    /// The level a Class has triggered ability `trigger_id` from, if it is
    /// below a level bar.
    pub fn trigger_level(&self, trigger_id: crate::types::TriggerId) -> Option<u32> {
        self.trigger_levels.iter().find(|(id, _)| *id == trigger_id).map(|&(_, level)| level)
    }

    /// Narrow the `target_requirements` of triggered ability `trigger_id` by
    /// the event that fired it, as it goes on the stack (CR 603.3d).
    pub fn with_trigger_targets(
        mut self,
        trigger_id: crate::types::TriggerId,
        narrow: crate::triggers::TriggerTargetsFn,
    ) -> Self {
        self.trigger_targets.push((trigger_id, narrow));
        self
    }

    /// Attach a dynamic-X resolver to a triggered-ability id on this
    /// definition. The resolver fires as the trigger goes on the
    /// stack; its return is stamped into the entry's `x_value` and
    /// consumed by `TargetCount::UpToX` or `TargetCount::X` in
    /// `target_requirements`.
    pub fn with_trigger_dynamic_x(
        mut self,
        trigger_id: crate::types::TriggerId,
        resolver: crate::triggers::DynamicXFn,
    ) -> Self {
        self.dynamic_x.push((trigger_id, resolver));
        self
    }

    /// Check the `intervening_if` of triggered ability `trigger_id` only as it
    /// triggers. For a condition that says which event triggers the ability
    /// and is not an intervening "if" clause: "whenever this attacks WHILE
    /// you control an artifact", "whenever you attack WITH THREE OR MORE
    /// creatures", a state trigger, or an ability the card has only "as long
    /// as" something holds. Once triggered, such an ability resolves whatever
    /// has changed since (CR 603.4 is about "if" alone).
    pub fn with_trigger_time_condition(mut self, trigger_id: crate::types::TriggerId) -> Self {
        self.trigger_time_conditions.push(trigger_id);
        self
    }

    /// Attach per-mode effect callbacks for a modal spell. `mode_fns[i]`
    /// runs when clause `i` was chosen at cast. Set the spell ability's
    /// `effect` to [`dispatch_modal_effect`] so the dispatcher reads
    /// `entry.modes` and concatenates each chosen index's effects in
    /// card order (CR 700.2c).
    pub fn with_mode_effects(mut self, mode_fns: Vec<SpellEffectFn>) -> Self {
        self.mode_effects = Some(mode_fns);
        self
    }

    /// Characteristics an off-stack game object for this card starts
    /// with. For Split cards (CR 711.4) this returns the combined
    /// both-halves view synthesized at registration time; for every
    /// other card it returns [`Self::base_characteristics`].
    pub fn initial_characteristics(&self) -> &Characteristics {
        self.combined_characteristics.as_ref()
            .unwrap_or(&self.base_characteristics)
    }

    pub fn with_spell_ability(mut self, ability: SpellAbilityDef) -> Self {
        self.spell_ability = Some(ability);
        self
    }

    pub fn with_activated_ability(mut self, ability: ActivatedAbilityDef) -> Self {
        self.activated_abilities.push(ability);
        self
    }

    pub fn with_triggered_ability(mut self, ability: TriggeredAbilityDef) -> Self {
        self.triggered_abilities.push(ability);
        self
    }

    pub fn with_enters_with(mut self, spec: EntersWithSpec) -> Self {
        self.enters_with.push(spec);
        self
    }

    /// CR 702.29a — Cycling. Adds [`KeywordAbility::Cycling(cost)`] to
    /// the card's base characteristics (if not already present). A card
    /// that wrote the ability by hand without the keyword would not be a
    /// card "with cycling" ([`crate::effects::KeywordKind::Cycling`]).
    pub fn with_cycling(mut self, cost: crate::mana::ManaCost) -> Self {
        use crate::effects::KeywordAbility;
        let already_has = self.base_characteristics.keywords.iter().any(|kw|
            matches!(kw, KeywordAbility::Cycling(_)));
        if !already_has {
            self.base_characteristics.keywords.push(
                KeywordAbility::Cycling(cost));
        }
        // The activated ability itself is synthesized from the keyword
        // by [`CardRegistry::register`] (single source of truth — see
        // `synthesize_keyword_abilities`), mirroring how
        // [`Self::with_madness`] only stamps the keyword. Catalog cards
        // that set `KeywordAbility::Cycling(cost)` directly in their
        // characteristics get the ability the same way without calling
        // this builder.
        self
    }

    /// CR 702.6 — Equip. Adds [`KeywordAbility::Equip(cost)`] to the
    /// card's base characteristics (if not already present) and
    /// appends the canonical Equip activated ability: pay the equip
    /// cost at sorcery speed to attach this Equipment to target
    /// creature you control. The Equipment must be on the
    /// battlefield. Re-equipping moves the attachment to the new
    /// target, discarding the old (CR 702.6a, handled by the shared
    /// [`crate::effects::attach`] helper).
    ///
    /// The static "equipped creature gets …" bonus is *not* installed
    /// by this helper — each Equipment's printed pump/grant lives on
    /// its own ETB-trigger or continuous-effect install. Seed cards
    /// using `with_equip` should pair it with an ETB trigger that
    /// installs the relevant [`crate::layers::ContinuousEffect`] (e.g.
    /// [`ContinuousEffect::attached_pt`](crate::layers::ContinuousEffect::attached_pt)).
    pub fn with_equip(mut self, cost: crate::mana::ManaCost) -> Self {
        use crate::effects::KeywordAbility;
        let already_has = self.base_characteristics.keywords.iter().any(|kw|
            matches!(kw, KeywordAbility::Equip(_)));
        if !already_has {
            self.base_characteristics.keywords.push(
                KeywordAbility::Equip(cost.clone()));
        }
        self.activated_abilities.push(ActivatedAbilityDef {
            text: format!("Equip {cost}"),
            cost: ActivationCost {
                mana_cost: cost,
                ..ActivationCost::default()
            },
            target_requirements: vec![TargetRequirement {
                filter: crate::targets::TargetFilter::Creature,
                count: crate::targets::TargetCount::Exactly(1),
                controller: Some(crate::targets::ControllerConstraint::You),
            }],
            is_mana_ability: false,
            is_loyalty_ability: false,
            activation_zone: ActivationZone::Battlefield,
            is_instant_speed: false,
            face_gate: None,
            effect: equip_attach,
        });
        self
    }

    /// Face-gated [`Self::with_equip`] (CR 712 / 702.6) — for a transforming
    /// DFC whose EQUIPMENT side is the back face (Toralf's Hammer, Harvest
    /// Hand // Scrounged Scythe). The equip activated ability is gated to
    /// `face` so it's only offered while that face is shown, and the Equip
    /// keyword is recorded on that face's characteristics (the back face for
    /// `face == 1`, when an `AlternateFace::Transform` is present). Call AFTER
    /// `with_transform_back`.
    pub fn with_equip_face_gated(mut self, cost: crate::mana::ManaCost, face: u8) -> Self {
        use crate::effects::KeywordAbility;
        let kw = KeywordAbility::Equip(cost.clone());
        // Record the Equip keyword on the relevant face's characteristics.
        let chars = if face == 1 {
            match self.alternate_face.as_mut() {
                Some(AlternateFace::Transform(f))
                | Some(AlternateFace::Mdfc(f)) => &mut f.characteristics,
                _ => &mut self.base_characteristics,
            }
        } else {
            &mut self.base_characteristics
        };
        if !chars.keywords.iter().any(|k| matches!(k, KeywordAbility::Equip(_))) {
            chars.keywords.push(kw);
        }
        self.activated_abilities.push(ActivatedAbilityDef {
            text: format!("Equip {cost}"),
            cost: ActivationCost { mana_cost: cost, ..ActivationCost::default() },
            target_requirements: vec![TargetRequirement {
                filter: crate::targets::TargetFilter::Creature,
                count: crate::targets::TargetCount::Exactly(1),
                controller: Some(crate::targets::ControllerConstraint::You),
            }],
            is_mana_ability: false,
            is_loyalty_ability: false,
            activation_zone: ActivationZone::Battlefield,
            is_instant_speed: false,
            face_gate: Some(face),
            effect: equip_attach,
        });
        self
    }

    /// Declare this enchantment as an Aura that enchants a permanent
    /// matching `filter`. CR 303.4 — an Aura is cast targeting the
    /// permanent it will enchant; the target is chosen as the spell is
    /// put on the stack, rechecked at resolution (CR 608.2b — an Aura
    /// whose only target is illegal is countered), and the Aura enters
    /// the battlefield already attached to it (CR 303.4f, performed by
    /// [`crate::state::GameState::finalize_resolved_spell`]).
    ///
    /// This installs a `spell_ability` whose sole job is to carry the
    /// enchant target requirement to the cast path; its resolution
    /// effect is empty because the engine performs the attach. Pair it
    /// with the static/triggered abilities the Aura grants while
    /// attached (Layer-6 `ContinuousEffect::attached_*`, ETB triggers,
    /// etc.) the same way Equipment does. The filter says whose as well:
    /// "enchant creature you control" is `TargetFilter::Permanent` with
    /// `ObjectFilter::creature().controlled_by(ControllerConstraint::You)`,
    /// where `TargetFilter::Creature` would take anyone's (A1.5kq).
    ///
    /// The filter is asked again for as long as the Aura is attached (CR
    /// 704.5m), through [`Characteristics::enchant`]. One stricter than the
    /// printed words takes the Aura off what it may stay on.
    pub fn with_enchant(mut self, filter: crate::targets::TargetFilter) -> Self {
        self.spell_ability = Some(SpellAbilityDef {
            text: "Enchant".into(),
            target_requirements: vec![TargetRequirement {
                filter,
                count: crate::targets::TargetCount::Exactly(1),
                controller: None,
            }],
            modal: None,
            effect: aura_no_resolution_effect,
        });
        self
    }

    /// CR 715 — Adventure. Declares the card's Adventure half (the
    /// instant/sorcery side, with its own name, mana cost, and
    /// rules text). The creature side lives on
    /// [`Self::base_characteristics`] and [`Self::spell_ability`] as
    /// usual; this helper attaches the Adventure face alongside.
    ///
    /// Cast flow (summarized, per
    /// [`crate::actions::CastModifier::Adventure`] +
    /// [`crate::actions::CastModifier::AdventureCreature`]):
    /// * From hand with `CastModifier::Adventure`: the cast uses the
    ///   face's mana cost and spell ability; on resolution (or
    ///   counter) the card goes to exile flagged with
    ///   [`crate::objects::GameObject::adventure_exile_pending`].
    /// * From that flagged exile, the owner may cast the creature
    ///   half with `CastModifier::AdventureCreature` for its normal
    ///   (printed) mana cost; resolution enters the battlefield
    ///   normally and the flag does not travel across the re-id.
    pub fn with_adventure(mut self, face: CardFace) -> Self {
        self.alternate_face = Some(AlternateFace::Adventure(face));
        self
    }

    /// CR 712.4 — Modal double-faced card. Declares the card's back
    /// face (second full face sheet with its own name, mana cost,
    /// type line, and rules text). The front face lives on
    /// [`Self::base_characteristics`] and [`Self::spell_ability`]
    /// the way any other card does; this helper attaches the back
    /// face alongside.
    ///
    /// Cast / play flow (per
    /// [`crate::actions::CastModifier::MdfcBack`] and the
    /// `mdfc_back` flag on [`crate::actions::Action::PlayLand`]):
    /// * Back face is a spell (creature, instant, sorcery, etc.):
    ///   castable from hand with `CastModifier::MdfcBack` for the
    ///   back face's printed mana cost. Resolution uses the back
    ///   face's spell ability and type — a back-face creature
    ///   resolves to the battlefield as that creature, a back-face
    ///   instant resolves its effect and goes to graveyard.
    /// * Back face is a land: playable as the turn's land drop via
    ///   `Action::PlayLand { mdfc_back: true }`. The battlefield
    ///   object carries the back-face (land) characteristics; its
    ///   printed mana abilities are the back face's.
    ///
    /// CR 712.2b — in zones other than stack and battlefield the
    /// card's characteristics revert to the front face. This
    /// engine's Phase 2 implementation does **not** perform that
    /// revert: a back-face creature that dies carries back-face
    /// characteristics into its owner's graveyard. No current seed
    /// test or gameplay flow exercises the revert; it returns to
    /// the backlog when reanimator and graveyard-matters effects
    /// land.
    pub fn with_mdfc_back(mut self, face: CardFace) -> Self {
        self.alternate_face = Some(AlternateFace::Mdfc(face));
        self
    }

    /// CR 711 — Split card. Declares the card's right half (an
    /// instant or sorcery with its own name, mana cost, type line,
    /// and rules text). The left half lives on
    /// [`Self::base_characteristics`] / [`Self::spell_ability`] as
    /// usual; either half is castable from hand via its own cost.
    /// The engine enumerates a [`crate::actions::CastModifier::SplitRight`]
    /// cast path alongside the normal (left-half) hand cast.
    ///
    /// Fuse (CR 702.102, Dragon's Maze) — the variant where a split
    /// card may be cast for the combined cost of both halves — is
    /// deferred. When it returns, a `fuse_cost: Option<ManaCost>`
    /// field pairs with this helper.
    /// CR 712 — transforming double-faced card (layout "transform").
    /// Declares the card's back face (a permanent: creature, land, or
    /// planeswalker, with its own name, type line, P/T, keywords, and
    /// — for planeswalker backs — `loyalty`). The card is cast as its
    /// front (`base_characteristics`); a transform ability later swaps
    /// the live characteristics to this back face via
    /// [`crate::effects::Effect::Transform`]. The engine seeds each
    /// fresh object's `back_face_characteristics` from this face at
    /// instantiation (see [`crate::engine::new_game`]).
    ///
    /// Scope: the swap covers the printed characteristics (name, type
    /// line, P/T, colors, keywords) and planeswalker starting loyalty.
    /// Face-specific *triggered/activated abilities* on the back are
    /// not yet swapped in (they live on the `CardDefinition`, not the
    /// face) — abilities are gated by `face_gate` instead.
    pub fn with_transform_back(mut self, face: CardFace) -> Self {
        self.alternate_face = Some(AlternateFace::Transform(face));
        self
    }

    pub fn with_split_right(mut self, face: CardFace) -> Self {
        self.alternate_face = Some(AlternateFace::Split(face));
        self
    }

    /// CR 702.34 — Madness. Adds [`KeywordAbility::Madness(cost)`] to
    /// the card's base characteristics. Unlike cycling, there's no
    /// synthesized activated ability — Madness is consulted by the
    /// engine's discard path (CR 702.34a replacement routes the
    /// discard to exile instead of graveyard) and by
    /// [`crate::legal_actions`] (emits a
    /// [`crate::actions::CastModifier::Madness`] cast path for
    /// flagged exile objects). The keyword presence is what ties
    /// both sides together; adding it via this helper keeps the
    /// card definition terse.
    pub fn with_madness(mut self, cost: crate::mana::ManaCost) -> Self {
        use crate::effects::KeywordAbility;
        let already_has = self.base_characteristics.keywords.iter().any(|kw|
            matches!(kw, KeywordAbility::Madness(_)));
        if !already_has {
            self.base_characteristics.keywords.push(
                KeywordAbility::Madness(cost));
        }
        self
    }
}

/// Append the activated abilities implied by a card's keywords, once,
/// at registration. Idempotent: skips a keyword whose canonical
/// ability is already present (fn-pointer identity on the effect), so
/// a card that also hand-rolled the ability isn't double-listed.
fn synthesize_keyword_abilities(def: &mut CardDefinition) {
    use crate::effects::KeywordAbility as KA;
    let has_effect = |def: &CardDefinition, f: ActivatedEffectFn| {
        def.activated_abilities.iter()
            .any(|a| a.effect as usize == f as usize)
    };
    // Collect first — we mutate `def.activated_abilities` below and
    // can't hold a borrow of `def.base_characteristics.keywords`.
    // A card can have two typecycling abilities (Igneous Pouncer).
    let cycling: Vec<(crate::mana::ManaCost, CyclingAbility)> =
        def.base_characteristics.keywords.iter().filter_map(|kw| match kw {
            KA::Cycling(cost) => Some((cost.clone(), CyclingAbility::Draw)),
            KA::Typecycling(t) => Some((t.cost.clone(), CyclingAbility::Find(t.find))),
            _ => None,
        }).collect();
    for (cost, does) in cycling {
        if !def.activated_abilities.iter().any(|a| a.cost.cycling == Some(does)) {
            def.activated_abilities.push(cycling_ability(cost, does));
        }
    }
    let scavenge: Option<crate::mana::ManaCost> =
        def.base_characteristics.keywords.iter().find_map(|kw| match kw {
            KA::Scavenge(c) => Some(c.clone()),
            _ => None,
        });
    if let Some(cost) = scavenge {
        if !has_effect(def, scavenge_pump) {
            def.activated_abilities.push(scavenge_ability(cost));
        }
    }
}

/// Build the canonical cycling activated ability: "[cost], Discard this card:
/// Draw a card" (CR 702.29a), or the search of typecycling (CR 702.29e).
/// Activatable only from hand, at instant speed. Synthesized from the
/// [`crate::effects::KeywordAbility::Cycling`] and `Typecycling` keywords by
/// [`CardRegistry::register`].
pub(crate) fn cycling_ability(cost: crate::mana::ManaCost, does: CyclingAbility)
    -> ActivatedAbilityDef
{
    let (text, effect): (_, ActivatedEffectFn) = match does {
        CyclingAbility::Draw =>
            (format!("Cycling {cost}: Discard this card: Draw a card."), cycling_draw_one),
        CyclingAbility::Find(_) => (
            format!("Typecycling {cost}: Discard this card: Search your library for a card of \
                     that type, reveal it, and put it into your hand. Then shuffle."),
            cycling_search,
        ),
    };
    ActivatedAbilityDef {
        text,
        cost: ActivationCost {
            mana_cost: cost,
            discard_self: true,
            cycling: Some(does),
            ..ActivationCost::default()
        },
        target_requirements: Vec::new(),
        is_mana_ability: false,
        is_loyalty_ability: false,
        activation_zone: ActivationZone::Hand,
        is_instant_speed: true,
        face_gate: None,
        effect,
    }
}

/// Build the canonical Scavenge activated ability (CR 702.41a):
/// "[cost], Exile this card from your graveyard: Put a number of
/// +1/+1 counters equal to this card's power on target creature.
/// Activate only as a sorcery." Synthesized from the
/// [`crate::effects::KeywordAbility::Scavenge`] keyword by
/// [`CardRegistry::register`].
pub(crate) fn scavenge_ability(cost: crate::mana::ManaCost)
    -> ActivatedAbilityDef
{
    ActivatedAbilityDef {
        text: format!(
            "Scavenge {cost} ({cost}, Exile this card from your \
             graveyard: Put a number of +1/+1 counters equal to this \
             card's power on target creature. Activate only as a \
             sorcery.)"),
        cost: ActivationCost {
            mana_cost: cost,
            exile_self: true,
            ..ActivationCost::default()
        },
        target_requirements: vec![TargetRequirement {
            filter: crate::targets::TargetFilter::Creature,
            count: crate::targets::TargetCount::Exactly(1),
            controller: None,
        }],
        is_mana_ability: false,
        is_loyalty_ability: false,
        activation_zone: ActivationZone::Graveyard,
        is_instant_speed: false,
        face_gate: None,
        effect: scavenge_pump,
    }
}

/// Canonical Scavenge effect (CR 702.41a): place a number of +1/+1
/// counters equal to the scavenged card's *printed* power on the
/// target creature. The card has already been exiled as a cost (and
/// re-id'd), so the power is read from the registry definition via
/// the stable [`ActivationContext::card_id`], not the live object.
/// Zero or negative printed power places no counters.
fn scavenge_pump(
    _state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<crate::effects::Effect> {
    let Some(target) = ctx.targets.targets.first()
        .and_then(|t| t.object_id()) else { return Vec::new(); };
    let power = reg.get(ctx.card_id)
        .and_then(|d| d.base_characteristics.power)
        .and_then(|p| p.resolve(None))
        .unwrap_or(0);
    if power <= 0 { return Vec::new(); }
    vec![crate::effects::Effect::AddCounters {
        target,
        kind: crate::types::CounterKind::PlusOnePlusOne,
        count: power as u32,
    }]
}

/// Canonical cycling effect: the activator draws a card (CR 702.29a).
/// Shared across every cycling card — the only variation between
/// printings is the cycling cost, handled by [`cycling_ability`].
fn cycling_draw_one(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<crate::effects::Effect> {
    vec![crate::effects::Effect::DrawCards {
        player: ctx.controller,
        count: 1,
    }]
}

/// Canonical typecycling effect (CR 702.29e). The search asks for a card with
/// a quality, so it may find nothing (CR 701.23b). Which of the card's
/// abilities this is says what to look for.
fn cycling_search(
    _state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<crate::effects::Effect> {
    let ability = reg.get(ctx.card_id).and_then(|d| d.activated_abilities.get(ctx.ability_index));
    let Some(CyclingAbility::Find(find)) = ability.and_then(|a| a.cost.cycling) else {
        return Vec::new();
    };
    vec![crate::effects::Effect::TutorToHand {
        player: ctx.controller, filter: find.filter(), reveal: true,
    }]
}

/// Canonical Equip effect: attach the source Equipment to the chosen
/// target creature (CR 702.6). Target legality (creature, controlled
/// by activator) is enforced by the ability's target requirement at
/// activation time; resolution re-check lives in the stack pipeline.
fn equip_attach(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<crate::effects::Effect> {
    let Some(target) = ctx.targets.targets.first()
        .and_then(|t| t.object_id()) else { return Vec::new(); };
    vec![crate::effects::Effect::Attach {
        equipment_or_aura: ctx.source,
        target,
    }]
}

/// Resolution effect for an Aura installed via
/// [`CardDefinition::with_enchant`]: none. An Aura attaches to its
/// enchanted permanent in `finalize_resolved_spell` (CR 303.4f), not
/// through a stack effect, so its spell ability produces no effects.
/// The `spell_ability` exists only to carry the enchant target
/// requirement to the cast path.
fn aura_no_resolution_effect(
    _state: &GameState,
    _entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<crate::effects::Effect> {
    Vec::new()
}

// =============================================================================
// EntersWithSpec
// =============================================================================

/// CR 121.6a "this permanent enters the battlefield with …" clauses
/// printed on the card's face. Processed during resolution of the
/// spell that creates the permanent.
#[derive(Clone, Debug)]
pub enum EntersWithSpec {
    /// "CARDNAME enters with N [kind] counters on it." `count` is
    /// known at registration time (Primordial Hydra would not use
    /// this — it reads X). Routed through `place_counters`, so
    /// Hardened Scales-style modifiers compose.
    Counters { kind: CounterKind, count: u32 },
    /// "CARDNAME enters with X [kind] counters on it." Reads the
    /// cast's `x_value`; zero `x_value` (e.g. spells cast without
    /// X, or cast-from-free paths that didn't announce X) places
    /// zero counters. Walking Ballista, Hangarback Walker,
    /// Endless One.
    CountersFromX { kind: CounterKind },
    /// "CARDNAME enters with a [kind] counter for each card exiled
    /// with it." Reads the cast's `delve_count` (number of cards
    /// exiled to pay the delve cost). Murktide Regent is the
    /// canonical consumer; degrades to zero counters when the
    /// caster didn't delve.
    CountersFromDelveCount { kind: CounterKind },
    /// "CARDNAME enters the battlefield tapped." Tap-lands,
    /// Cultivator Colossus, etc. Applies after any counters but
    /// before summoning sickness is stamped.
    Tapped,
    /// "CARDNAME enters the battlefield tapped UNLESS you control a
    /// [filter]" — the check-land cycle (Glacial Fortress, Clifftop
    /// Retreat: "unless you control a Plains or a Mountain") and the
    /// fast-land "unless you control two or fewer other lands" shape.
    /// As the permanent enters, it taps iff its controller does NOT
    /// control any OTHER permanent matching `filter`. The entering
    /// permanent itself is excluded from the check (CR 614.12 — the
    /// land sees the rest of the battlefield as it enters), and only
    /// permanents the controller controls count. Pre-build `filter`
    /// with the interned subtype symbols (e.g.
    /// `ObjectFilter::permanent().with_subtypes_any(vec![mountain,
    /// plains])`); no registry lookup happens at resolution.
    TappedUnlessControl { filter: crate::targets::ObjectFilter },
    /// "Enters tapped UNLESS you control [min..=max] OTHER permanents
    /// matching `filter`" — the count-threshold land cycles. The entering
    /// permanent enters UNTAPPED iff the number of OTHER permanents its
    /// controller controls matching `filter` is in `min..=max` (inclusive);
    /// otherwise tapped. Self is excluded; only you-controlled permanents
    /// count. Use `u32::MAX` for an open upper bound.
    ///
    /// * Fast-land ("unless you control two or fewer OTHER lands"):
    ///   `filter = land`, `min = 0`, `max = 2`.
    /// * Slow-land ("unless you control two or more other lands"):
    ///   `filter = land`, `min = 2`, `max = u32::MAX`.
    /// * "unless you control three or more other Forests":
    ///   `filter = Forest subtype`, `min = 3`, `max = u32::MAX`.
    TappedUnlessControlCount {
        filter: crate::targets::ObjectFilter,
        min: u32,
        max: u32,
    },
    /// "Enters tapped UNLESS a player has `life` or less life" — the DSK
    /// surveil-land cycle. Enters UNTAPPED iff ANY player's life total is
    /// `<= life`; otherwise tapped. A pure life-total check, no board state.
    TappedUnlessAnyPlayerLifeAtMost { life: i32 },
    /// "As CARDNAME enters, you may pay `life` life. If you don't, it enters
    /// tapped." The entry continuation offers payment (including at exactly
    /// `life` life) or decline before the permanent moves. Paying only avoids
    /// this clause's tap; independent enters-tapped requirements still apply.
    TappedUnlessPayLife { life: u32 },
    /// "As CARDNAME enters, you may reveal a [filter] card from your hand.
    /// If you don't, it enters tapped." — the reveal lands (Port Town,
    /// Game Trail). The entry continuation asks before the permanent moves:
    /// its controller reveals one card in hand that matches `filter`, read
    /// from the card's characteristics there (a Hallowed Fountain is a
    /// Plains card), or declines. Revealing is offered only when a card
    /// matches. The revealed card becomes known to every player. Revealing
    /// only avoids this clause's tap; independent enters-tapped
    /// requirements still apply. Build `filter` with the subtype symbols
    /// interned at registration, as [`Self::TappedUnlessControl`] does.
    TappedUnlessReveal { filter: crate::targets::ObjectFilter },
    /// "As CARDNAME enters, choose a color." The entry continuation asks its
    /// controller before the permanent moves (CR 614.12), and the answer is
    /// the permanent's [`crate::objects::GameObject::chosen_color`]. A token
    /// that is a copy does not ask: tokens don't run any of these clauses.
    ChooseColor,
}

// =============================================================================
// Multi-face cards (CR 715 Adventurer; CR 711 Split; CR 712 Transform;
// CR 717 MDFC — Phase 2-B lands Adventure first)
// =============================================================================

/// A secondary face on a multi-face card. Holds the printed data the
/// engine needs to execute that face: name, mana cost, type line, and
/// — for instant/sorcery faces — a [`SpellAbilityDef`]. The creature
/// (or "main") face lives on [`CardDefinition`] as usual.
///
/// Today only the Adventure half populates this (always an instant or
/// sorcery side whose own mana cost and spell ability the engine
/// dispatches on via [`crate::actions::CastModifier::Adventure`]). The
/// struct is deliberately minimal: Split/MDFC/Transform will push
/// activated/triggered abilities and `enters_with` into this struct as
/// they land.
#[derive(Clone, Debug)]
pub struct CardFace {
    /// Interned face name ("Petty Theft", "Stomp", etc.). The stack
    /// entry that dispatches this face carries this name via its
    /// spell entry characteristics so logs and debug output read
    /// correctly.
    pub name: SmallString,
    /// Full characteristics for the face — mana cost, type line,
    /// color, and (for multi-face permanent sides later) P/T. For
    /// today's Adventure half this is always an instant or sorcery
    /// sheet; the name here is the face's own name, separate from
    /// the main card's name.
    pub characteristics: Characteristics,
    /// Spell ability that fires when this face resolves. Required for
    /// instant/sorcery faces (today's Adventure). `None` is reserved
    /// for permanent alternate faces (MDFC creature back, Transform
    /// flip) that will land later.
    pub spell_ability: Option<SpellAbilityDef>,
}

/// The shape of the relationship between a [`CardDefinition`] and its
/// [`CardFace`]. Each variant carries its own face data; the variant
/// tag is what drives engine dispatch (Adventure routes differently
/// from Split differently from MDFC).
///
/// Adventure lands first (Phase 2-B). Split, MDFC, and Transform are
/// reserved variants that will populate as those mechanics return.
#[derive(Clone, Debug)]
pub enum AlternateFace {
    /// CR 715 — Adventurer. The card has a creature main face (on
    /// [`CardDefinition::base_characteristics`]) and an Adventure
    /// instant-or-sorcery face (this payload). See
    /// [`CardDefinition::with_adventure`] for the full cast flow.
    Adventure(CardFace),
    /// CR 712.4 — Modal double-faced card (MDFC). Both halves are
    /// first-class: a player may cast the front face (on
    /// [`CardDefinition::base_characteristics`]) using its printed
    /// mana cost, or cast the back face (this payload) using *its*
    /// printed mana cost. When the back face is a land, it's played
    /// as the turn's land drop rather than cast. See
    /// [`CardDefinition::with_mdfc_back`] for the engine wiring.
    Mdfc(CardFace),
    /// CR 711 — Split card. The card has two instant-or-sorcery
    /// halves side by side; the caster chooses one half at cast
    /// time. The left half rides on
    /// [`CardDefinition::base_characteristics`] /
    /// [`CardDefinition::spell_ability`]; the right half is this
    /// payload. Unlike MDFC there is no land half and no
    /// permanent-on-battlefield residue — both halves resolve to
    /// graveyard as normal instants/sorceries.
    ///
    /// CR 711.4 — in zones other than the stack, a split card has
    /// the combined characteristics of both halves. That view is
    /// synthesized by [`CardRegistry::register`] onto
    /// [`CardDefinition::combined_characteristics`] and installed on
    /// fresh objects via [`CardDefinition::initial_characteristics`];
    /// [`crate::engine::apply_cast_spell`] swaps to the chosen half's
    /// chars on cast and the stack-leave paths restore the combined
    /// view on the graveyard / exile object.
    Split(CardFace),
    /// CR 712 — transforming double-faced card (layout "transform").
    /// Unlike MDFC, you never *cast* the back face — the card is cast
    /// as its front (on [`CardDefinition::base_characteristics`]) and
    /// later *transforms* into this back face via
    /// [`crate::effects::Effect::Transform`] (werewolf day/night,
    /// Innistrad flip-walkers, etc.). This payload's
    /// `characteristics` is the back-face sheet (P/T, type line,
    /// keywords, and — for planeswalker backs — `loyalty`); the engine
    /// copies it onto fresh objects' `back_face_characteristics` at
    /// instantiation so the swap needs no registry lookup at
    /// resolution time. `spell_ability` is unused (the back is a
    /// permanent face, not a spell).
    Transform(CardFace),
}

impl AlternateFace {
    /// The other face, whichever relationship this is.
    pub fn face_mut(&mut self) -> &mut CardFace {
        match self {
            AlternateFace::Adventure(face)
            | AlternateFace::Mdfc(face)
            | AlternateFace::Split(face)
            | AlternateFace::Transform(face) => face,
        }
    }

    /// Unwrap the Adventure face, if this relationship is Adventure.
    /// Returns `None` for MDFC / Split / Transform / Adventure-less
    /// registrations.
    pub fn as_adventure(&self) -> Option<&CardFace> {
        match self {
            AlternateFace::Adventure(face) => Some(face),
            _ => None,
        }
    }

    /// Unwrap the MDFC back face, if this relationship is MDFC. Returns
    /// `None` for Adventure / Split / Transform / non-MDFC
    /// registrations.
    pub fn as_mdfc(&self) -> Option<&CardFace> {
        match self {
            AlternateFace::Mdfc(face) => Some(face),
            _ => None,
        }
    }

    /// Unwrap the Split right half, if this relationship is Split.
    /// Returns `None` for the other variants.
    pub fn as_split(&self) -> Option<&CardFace> {
        match self {
            AlternateFace::Split(face) => Some(face),
            _ => None,
        }
    }

    /// Unwrap the Transform back face, if this relationship is
    /// Transform. Returns `None` for the other variants.
    pub fn as_transform(&self) -> Option<&CardFace> {
        match self {
            AlternateFace::Transform(face) => Some(face),
            _ => None,
        }
    }
}

// =============================================================================
// SpellAbilityDef
// =============================================================================

/// The effect a spell produces when it resolves. One per card (most
/// spells have a single block of rules text; split cards and modal
/// spells encode their branches inside the effect function).
#[derive(Clone, Debug)]
pub struct SpellAbilityDef {
    /// Oracle-style rules text. Used for debug output and testing.
    pub text: String,
    /// Per-clause target requirements for **non-modal** spells. For
    /// modal spells this stays empty; the effective target list is
    /// derived from the chosen modes via [`effective_target_requirements`].
    pub target_requirements: Vec<TargetRequirement>,
    /// CR 700.2 — declaration side of modal spells. `None` for the
    /// common non-modal case. When `Some`, the spell requires the
    /// caster to pick `[min_modes, max_modes]` clauses at cast time;
    /// each clause carries its own targets, and the effective targets
    /// for the cast are the concatenation of chosen clauses' targets
    /// **in card order** (CR 700.2c), not selection order.
    ///
    /// Cost-contingent mode expansion (entwine, escalate) will need
    /// to be resolved at announce time from the base `ModalSpec` plus
    /// `additional_costs`. Phase 2-A treats this as a static spec;
    /// the name stays `modal` rather than `base_modal` until the
    /// first cost-contingent card lands and forces the distinction.
    pub modal: Option<ModalSpec>,
    /// Function that produces the effect list at resolution.
    pub effect: SpellEffectFn,
}

/// CR 700.2 — modal-spell declaration. Lives on [`SpellAbilityDef`].
///
/// The `min_modes` / `max_modes` shape supports "Choose one" (1/1),
/// "Choose two" (2/2), "Choose one or both" (1/2), and "Choose any
/// number" (0/N). Entwine / escalate are deferred — they need a
/// cost-contingent resolution of `max_modes` at cast time, which
/// Phase 2-A doesn't wire.
#[derive(Clone, Debug)]
pub struct ModalSpec {
    pub min_modes: usize,
    pub max_modes: usize,
    pub clauses: Vec<ModeClause>,
}

/// A single clause of a modal spell's "choose one — ; or ; or"
/// block. Targets declared on the clause apply only when that clause
/// is chosen.
#[derive(Clone, Debug)]
pub struct ModeClause {
    pub text: String,
    pub target_requirements: Vec<TargetRequirement>,
}

/// Effective target requirements for a spell given its chosen modes.
/// Non-modal spells ignore `modes` and return the flat list. Modal
/// spells concatenate the chosen clauses' requirements **in card
/// order** (CR 700.2c) — `ModeChoice::mode_indices` is kept sorted
/// ascending, so iterating it gives the canonical order directly.
///
/// Returns an owned `Vec` rather than a borrow so callers don't have
/// to juggle lifetimes across the modal / non-modal branch. The cost
/// is small — `TargetRequirement` is a handful of words. If this
/// ever shows up in a profile, revisit with a `Cow`.
///
/// DEBT: target enumeration across `C(N, k)` mode subsets × per-clause
/// targets is a Cartesian product that can blow up on many-target
/// modals (e.g. Aminatou's Augury, Kolaghan's Command). The dedup-by-
/// characteristic-equivalence helper used for delve applies here too
/// and should be reused when that regime is reached.
pub fn effective_target_requirements(
    ability: &SpellAbilityDef,
    modes: &[crate::stack::ModeChoice],
) -> Vec<TargetRequirement> {
    let Some(modal) = ability.modal.as_ref() else {
        return ability.target_requirements.clone();
    };
    let Some(choice) = modes.first() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for idx in &choice.mode_indices {
        if let Some(clause) = modal.clauses.get(*idx) {
            out.extend(clause.target_requirements.iter().cloned());
        }
    }
    out
}

// =============================================================================
// ActivatedAbilityDef
// =============================================================================

/// An ability of the form `cost: effect` on a permanent (CR 602).
/// Mana abilities (CR 605) set [`Self::is_mana_ability`] true — they
/// bypass the stack and resolve immediately during activation.
#[derive(Clone, Debug)]
pub struct ActivatedAbilityDef {
    pub text: String,
    pub cost: ActivationCost,
    pub target_requirements: Vec<TargetRequirement>,
    /// CR 605: mana ability iff (a) costs don't include targets,
    /// (b) effect produces mana, (c) not a loyalty ability. The
    /// engine trusts this flag rather than re-deriving it.
    pub is_mana_ability: bool,
    /// CR 606 — loyalty ability. Only the PW's controller may activate,
    /// only at sorcery speed with the stack empty, and only one per
    /// planeswalker per turn (tracked via
    /// [`crate::state::GameState::loyalty_activated_this_turn`]). The
    /// engine trusts this flag rather than re-deriving from the cost
    /// shape.
    pub is_loyalty_ability: bool,
    /// Zone the card must be in for this ability to be activatable
    /// (CR 113.6). Most activated abilities are of permanents
    /// (Battlefield); cycling and channel activate from Hand, and
    /// dredge/flashback-style activations from Graveyard. Defaults
    /// to Battlefield via [`ActivationZone::default`].
    pub activation_zone: ActivationZone,
    /// CR 602.2: true for an ability its controller may activate
    /// whenever they have priority, which is every activated ability
    /// whose text sets no timing restriction. False only for an
    /// ability restricted to sorcery timing ("Activate only as a
    /// sorcery", or a keyword such as equip, level up or
    /// reconfigure), which the gate in [`crate::legal_actions`] then
    /// holds to its controller's main phase with an empty stack.
    /// Mana abilities are never gated, whatever this says, and
    /// loyalty abilities always are (CR 606.3). Other timing
    /// restrictions ("only during your upkeep") are not modeled by
    /// this flag; such abilities keep `false` (A1.5v).
    pub is_instant_speed: bool,
    /// CR 712 — multi-face gating. When `Some(n)`, the ability is
    /// only activatable while the object's `visible_face == n` (see
    /// [`crate::objects::GameObject::visible_face`]). Used by MDFC
    /// back-face activated abilities (e.g. a land back's mana
    /// ability) so the front face (creature / spell) does not
    /// inherit them. `None` means "activatable on any face" — the
    /// common case for single-face cards.
    pub face_gate: Option<u8>,
    pub effect: ActivatedEffectFn,
}

/// Where the card must be for an activated ability to be legal. Kept
/// player-agnostic so `ActivatedAbilityDef` can live in the static
/// `CardRegistry` without baking in a specific player id — the
/// runtime resolves against the object's actual owner/zone via
/// [`Self::matches`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ActivationZone {
    /// The card is a permanent on the battlefield (CR 602.1, default).
    #[default]
    Battlefield,
    /// The card is in the activator's hand (cycling, channel).
    Hand,
    /// The card is in the activator's graveyard (dredge, unearth —
    /// reserved for future keywords; no seed card uses it yet).
    Graveyard,
}

impl ActivationZone {
    /// True if an object in `obj_zone` owned by `owner` matches this
    /// activation zone. [`Hand`](Self::Hand) and
    /// [`Graveyard`](Self::Graveyard) match only the owner's
    /// zone — a card in an opponent's hand can't be cycled by the
    /// owner.
    pub fn matches(
        &self,
        obj_zone: crate::zones::Zone,
        owner: crate::types::PlayerId,
    ) -> bool {
        use crate::zones::Zone;
        match self {
            Self::Battlefield => obj_zone == Zone::Battlefield,
            Self::Hand => obj_zone == Zone::Hand(owner),
            Self::Graveyard => obj_zone == Zone::Graveyard(owner),
        }
    }
}

/// Non-target, non-mana costs for activating an ability.
#[derive(Clone, Debug, Default)]
pub struct ActivationCost {
    pub mana_cost: ManaCost,
    /// CR 602.1b — `{T}` tap cost.
    pub tap: bool,
    /// CR 118.12 — "as an additional cost, sacrifice ~".
    pub sacrifice: bool,
    /// Life cost; 0 for no life payment.
    pub life: u32,
    /// "Remove N [kind] counters from ~: …" — the counter always
    /// comes off the ability's own source. Walking Ballista's
    /// remove-a-+1/+1-to-ping and planeswalker minus-loyalty costs
    /// both fit this shape. Legal-action enumeration filters the
    /// ability out when the source doesn't have enough counters.
    pub remove_self_counter: Option<(CounterKind, u32)>,
    /// CR 606.5 — a planeswalker "−X" loyalty ability where X is chosen
    /// at activation and equals the loyalty removed (Sorin, Vengeful
    /// Bloodlord; Jace, the Mind Sculptor's −X… well, fixed; Ugin's
    /// X-scaled ultimates). When `true`, legal-action enumeration fans
    /// out one activation per X in `1..=current_loyalty` (each removing
    /// X Loyalty counters), and the chosen X is threaded onto the stack
    /// entry's `x_value` so the effect reads it via
    /// `ActivationContext::x_value`. Mutually exclusive with
    /// `remove_self_counter` (don't set both). Default `false`.
    pub remove_loyalty_x: bool,
    /// "Put N [kind] counters on ~: …" — the mirror of
    /// [`Self::remove_self_counter`]. Planeswalker plus-loyalty
    /// costs are the canonical consumer (CR 606.2). Routed through
    /// [`GameState::place_counters`] so Hardened Scales / Doubling
    /// Season compose for `+1` activations just like they do for
    /// ETB counters.
    pub add_self_counter: Option<(CounterKind, u32)>,
    /// CR 702.29a (Cycling) — discard the ability's source as part
    /// of the cost. Legal-action enumeration emits
    /// [`crate::actions::AdditionalCostPayment::Discard`] with the
    /// source id; the shared cost-payment path then moves the card
    /// to its owner's graveyard and emits `Discarded`.
    pub discard_self: bool,
    /// This is a cycling ability, and what it does (CR 702.29a, 702.29e).
    /// Paying the cost is cycling the card ([`crate::events::GameEvent::Cycled`]),
    /// and effects that change the cost of cycling ask for it. Set on the
    /// abilities made from [`crate::effects::KeywordAbility::Cycling`] and
    /// `Typecycling`; a card file sets it only on a cycling ability it has to
    /// write itself. Goes with [`Self::discard_self`].
    pub cycling: Option<CyclingAbility>,
    /// CR 702.41a (Scavenge) — exile the ability's source from the
    /// graveyard as part of the cost. Legal-action enumeration emits
    /// [`crate::actions::AdditionalCostPayment::ExileFromGraveyard`]
    /// with the source id; the shared cost-payment path moves it to
    /// exile. Distinct from [`Self::sacrifice`] (battlefield→graveyard)
    /// and [`Self::discard_self`] (hand→graveyard).
    pub exile_self: bool,
    /// Pure precondition (NOT a cost — nothing is removed or paid):
    /// the source must have at least `count` counters of the given
    /// `kind` for the ability to be legal. Walks like a cost in the
    /// legality filter, but the counters stay on the object when the
    /// ability resolves.
    ///
    /// The level bars of a Class ask for one level exactly:
    /// [`Self::class_level`].
    ///
    /// Distinct from [`Self::remove_self_counter`] (cost that consumes
    /// counters) and [`Self::add_self_counter`] (cost that places
    /// counters). This field changes nothing on resolution — it only
    /// gates whether the ability is offered as legal at all.
    pub min_self_counters: Option<(CounterKind, u32)>,
    /// "Activate only if this Class is level N-1", which is part of
    /// "\[Cost\]: Level N" (CR 717.2a): `Some(1)` for Level 2, `Some(2)` for
    /// Level 3. Exactly that level, so none is gained twice. The effect
    /// raises the level with [`crate::effects::Effect::AddCounters`] of
    /// [`CounterKind::Level`].
    pub class_level: Option<u32>,
    /// CR 602.5b — a general "you may activate this ability only if
    /// <condition>" precondition, as a predicate over game state. Like
    /// [`Self::min_self_counters`] this is a pure legality gate (nothing
    /// is paid), but it can express board/zone/player conditions that
    /// don't reduce to a counter count: "only if you control a Swamp",
    /// "only if an opponent has eight or more cards in their graveyard",
    /// "only if you control a Yanggu planeswalker", "only if a player
    /// has one or fewer cards in hand". The legal-action enumerator
    /// filters the ability out when the predicate is false. See
    /// [`ActivationConditionFn`]; write it with the [`crate::conditions`]
    /// helpers.
    pub activation_condition: Option<ActivationConditionFn>,
    /// CR 602.5d — "Activate only once each turn" (Boast and friends).
    /// A pure legality gate like [`Self::activation_condition`]: the
    /// legal-action enumerator filters the ability out once it has
    /// been activated this turn (tracked per (object, ability index)
    /// in `GameState::abilities_activated_this_turn`, cleared at the
    /// turn boundary; a zone change re-ids the object per CR 400.7,
    /// so leaving and re-entering resets the allowance — same
    /// semantics as the loyalty ledger).
    pub once_per_turn: bool,
    /// "Sacrifice a [filtered permanent]: …" where the sacrificed
    /// permanent is CHOSEN, unlike [`Self::sacrifice`], which always
    /// sacrifices the source (CR 118.3 — an additional cost the
    /// activator pays by sacrificing one permanent they control
    /// matching this filter). Legal-action enumeration emits one
    /// activation per matching permanent the activator controls, each
    /// carrying an [`crate::actions::AdditionalCostPayment::Sacrifice`]
    /// for that choice. The controller is the activator's at
    /// enumeration time, so a bare type/subtype filter ("a creature",
    /// "an artifact") is all the caller supplies. Despite the field's
    /// name the source is one of the candidates when it matches
    /// (Skirk Prospector can sacrifice itself); "sacrifice ANOTHER
    /// creature" ends the filter with
    /// [`crate::targets::ObjectFilter::excluding_source`]. With
    /// [`Self::sacrifice`] also set the source is not a candidate.
    pub sacrifice_other: Option<crate::targets::ObjectFilter>,
    /// "Tap an untapped [filtered permanent] you control: …" — tap one
    /// (or `tap_other_count`) chosen untapped permanent(s) as an
    /// additional cost (CR 118.3; Springleaf Drum, Holdout
    /// Settlement). Same enumeration/exclusion conventions as
    /// [`Self::sacrifice_other`]: one activation per matching untapped
    /// permanent the activator controls, the source among them unless
    /// the filter says "another" or the cost already taps ({T}) or
    /// sacrifices it; payment rides as
    /// [`crate::actions::AdditionalCostPayment::TapCreatures`].
    pub tap_other: Option<crate::targets::ObjectFilter>,
    /// How many permanents [`Self::tap_other`] taps (default 0 means 1
    /// when `tap_other` is set — same convention as
    /// `sacrifice_other_count`).
    pub tap_other_count: u32,
    /// CR 702.122 — "Crew N": this Vehicle becomes an artifact creature until
    /// end of turn by tapping any number of untapped creatures the activator
    /// controls whose total power is `N` or greater (the Vehicle itself is
    /// excluded — it isn't a creature until crewed). Enumerated as a canonical
    /// tap payment in [`crate::legal_actions`] and applied as an
    /// [`crate::actions::AdditionalCostPayment::TapCreatures`]. `None` = not a
    /// crew cost.
    pub crew: Option<u32>,
    /// "Discard a [filtered card]: …" — discard one chosen card from
    /// the activator's hand as an additional cost (CR 118.3). Distinct
    /// from [`Self::discard_self`] (cycling, which discards the source
    /// card itself from hand). Legal-action enumeration emits one
    /// activation per matching card in hand, each carrying an
    /// [`crate::actions::AdditionalCostPayment::Discard`]. A
    /// `Default` filter means "any card"; a typed filter expresses
    /// "discard a creature card", etc. The number of cards to discard
    /// is [`Self::discard_other_count`] (0 or 1 → a single card).
    pub discard_other: Option<crate::targets::ObjectFilter>,
    /// Number of cards to discard for the [`Self::discard_other`] cost.
    /// `0` or `1` means a single card (back-compat default); `N > 1`
    /// expresses "discard N cards" — legal-action enumeration emits one
    /// activation per N-card combination of matching hand cards
    /// (excluding the source), each baking N
    /// [`crate::actions::AdditionalCostPayment::Discard`] payments.
    /// Ignored when `discard_other` is `None`.
    pub discard_other_count: u32,
    /// "Discard your hand: …" (CR 701.8h-style total discard). When
    /// `true`, the activation cost discards every card in the
    /// activator's hand (deterministic — no choice). Independent of
    /// [`Self::discard_other`]; an empty hand still pays the cost
    /// (discarding zero cards).
    pub discard_hand: bool,
    /// Number of permanents to sacrifice for the [`Self::sacrifice_other`]
    /// cost. `0` or `1` means one permanent (back-compat default); `N > 1`
    /// expresses "sacrifice N [filtered]" — legal-action enumeration emits
    /// one activation per N-permanent combination of matching controlled
    /// permanents. Ignored when `sacrifice_other`
    /// is `None`. Mirrors [`Self::discard_other_count`].
    pub sacrifice_other_count: u32,
    /// "Discard N cards at random: …" (CR 701.8d). Unlike
    /// [`Self::discard_other`] (a CHOSEN discard, enumerated one action
    /// per candidate), the discarded cards are selected by the engine RNG
    /// at activation time — the player has no choice. So legal-action
    /// enumeration offers a SINGLE activation, gated on the hand holding
    /// at least `N` cards, and the random selection + discard happens in
    /// `apply_activate_ability` (like the tap / sacrifice-self / life
    /// costs, not via an `AdditionalCostPayment`). `0` = no such cost.
    pub discard_random: u32,
    /// "Exile [filtered] card(s) from your graveyard: …" as an activation
    /// cost (Skullclamp-style delve-adjacent, escape-on-an-ability,
    /// Egon's "exile a creature card from your graveyard: draw"). Legal-
    /// action enumeration offers one activation per
    /// [`Self::exile_graveyard_count`]-card combination of matching cards
    /// in the activator's graveyard, baking an
    /// [`crate::actions::AdditionalCostPayment::ExileFromGraveyard`]
    /// payment. Distinct from [`Self::exile_self`] (which exiles the
    /// source). `None` = no such cost.
    pub exile_graveyard_other: Option<crate::targets::ObjectFilter>,
    /// Number of graveyard cards to exile for [`Self::exile_graveyard_other`];
    /// `0`/`1` → one card. Ignored when `exile_graveyard_other` is `None`.
    pub exile_graveyard_count: u32,
    /// CR 602.5 — a SELF-referential dynamic reduction of the generic
    /// component of [`Self::mana_cost`]: "costs {1} less per other artifact
    /// you control" (Etherium Pteramander), "{1} less per basic land type
    /// among lands you control" (Domain). The legal-action enumerator
    /// subtracts the
    /// returned amount from the generic component (floor 0) when offering
    /// the activation, stacking additively with the external
    /// [`crate::layers`] `ability_cost_delta` (Training Grounds class).
    /// `None` = no intrinsic reduction. See [`ActivationCostReductionFn`].
    pub cost_reduction: Option<ActivationCostReductionFn>,
}

/// What a cycling ability does once the card is discarded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CyclingAbility {
    /// "Draw a card."
    Draw,
    /// "Search your library for a [type] card, reveal it, and put it into
    /// your hand. Then shuffle."
    Find(crate::effects::CyclingFor),
}

impl ActivationCost {
    /// "{T}: …" — the bare tap cost common to basic lands' mana
    /// abilities.
    pub fn tap_only() -> Self {
        Self { tap: true, ..Self::default() }
    }

    /// "cost is free" — used for intrinsic abilities.
    pub fn free() -> Self { Self::default() }
}

// =============================================================================
// CardRegistry
// =============================================================================

/// Static dispatch table mapping [`CardId`] → [`CardDefinition`],
/// with a reverse index by interned name. Shared across all games —
/// never cloned.
///
/// Build the registry once at engine start, register every card
/// definition, then thread `&CardRegistry` through [`crate::engine::step`]
/// and [`crate::engine::new_game`]. Registration is not thread-safe;
/// populate the registry single-threaded before spawning game
/// workers.
#[derive(Debug, Default)]
pub struct CardRegistry {
    /// Monotonic allocator for fresh ids. `0` is reserved as an
    /// "unregistered" sentinel for test objects that don't go
    /// through the registry.
    next_card_id: CardId,
    definitions: HashMap<CardId, CardDefinition>,
    by_name: HashMap<SmallString, CardId>,
    /// Interner for card names, subtypes, and anywhere else the
    /// engine uses [`SmallString`]. Shared so inserting "Human" once
    /// in registration pays off for every Human card thereafter.
    interner: StringInterner,
}

impl CardRegistry {
    /// Build an empty registry with a fresh interner. `next_card_id`
    /// starts at 1 so `0` remains available as the unregistered
    /// sentinel.
    pub fn new() -> Self {
        let mut interner = StringInterner::new();
        // Pre-intern subtype names the engine queries without card
        // context. CR 704.5n (illegal Aura SBA) and CR 704.5r
        // (illegal Fortification SBA) use the "Aura" / "Fortification"
        // SmallStrings to synthesize [`Characteristics::is_aura`] /
        // [`Characteristics::is_fortification`] at [`Self::register`]
        // time.
        interner.intern("Aura");
        interner.intern("Fortification");
        Self {
            next_card_id: 1,
            definitions: HashMap::default(),
            by_name: HashMap::default(),
            interner,
        }
    }

    /// Immutable access to the interner — e.g. for resolving a
    /// [`SmallString`] on a characteristic during debug formatting.
    pub fn interner(&self) -> &StringInterner { &self.interner }

    /// Mutable access, for registration code that needs to intern
    /// subtypes ("Mountain", "Bear") while building a card definition.
    pub fn interner_mut(&mut self) -> &mut StringInterner { &mut self.interner }

    /// Register a card. Returns the freshly assigned [`CardId`]. The
    /// card's name must be unique — a duplicate registration panics,
    /// which is the correct behavior for a programming bug.
    pub fn register(&mut self, mut definition: CardDefinition) -> CardId {
        let id = self.next_card_id;
        self.next_card_id = self.next_card_id.checked_add(1)
            .expect("CardRegistry: CardId counter overflow");
        let name = definition.name;
        if self.by_name.insert(name, id).is_some() {
            panic!("CardRegistry::register: duplicate name for CardId {id}");
        }
        // CR 704.5n / 704.5r — synthesize the Aura / Fortification
        // flags from the card's subtypes. Layer-effect subtype grants
        // don't feed this yet (no Phase 2 card does); on-battlefield
        // subtype changes would need to flip the flags as well.
        //
        // Every face gets them, not the front alone: the sheet of a
        // back face is installed on the object as it is when the card
        // transforms or is cast as that face, and a back face that is an
        // Aura with no flag was never put into the graveyard when what
        // it enchanted left.
        let aura_sym = self.interner.lookup("Aura")
            .expect("CardRegistry::new interns \"Aura\"");
        let fort_sym = self.interner.lookup("Fortification")
            .expect("CardRegistry::new interns \"Fortification\"");
        // Interned by the card itself, if it is one.
        let class_sym = self.interner.lookup("Class");
        let flag = |c: &mut Characteristics| {
            if c.subtypes.contains(aura_sym) {
                c.is_aura = true;
            }
            if c.subtypes.contains(fort_sym) {
                c.is_fortification = true;
            }
            if class_sym.is_some_and(|class| c.subtypes.contains(class)) {
                c.is_class = true;
            }
        };
        flag(&mut definition.base_characteristics);
        if let Some(other) = definition.alternate_face.as_mut() {
            flag(&mut other.face_mut().characteristics);
        }
        // CR 702.5a — the enchant ability goes onto the sheet of each face
        // that is an Aura, where the check of CR 704.5m reads it.
        let enchant = |c: &mut Characteristics, spell: &Option<SpellAbilityDef>| {
            if c.is_aura {
                c.enchant = spell.as_ref().and_then(|s| s.target_requirements.first())
                    .map(|r| std::sync::Arc::new(r.clone()));
            }
        };
        enchant(&mut definition.base_characteristics, &definition.spell_ability);
        if let Some(other) = definition.alternate_face.as_mut() {
            let face = other.face_mut();
            enchant(&mut face.characteristics, &face.spell_ability);
        }
        // CR 715.2d — a face that is a Saga gets its final chapter number.
        if let Some(saga) = self.interner.lookup("Saga") {
            if definition.base_characteristics.subtypes.contains(saga) {
                definition.base_characteristics.saga_final_chapter =
                    final_chapter(&definition, 0);
            }
            let back = final_chapter(&definition, 1);
            if let Some(other) = definition.alternate_face.as_mut() {
                let chars = &mut other.face_mut().characteristics;
                if chars.subtypes.contains(saga) { chars.saga_final_chapter = back; }
            }
        }
        // CR 711.4 — a Split card's off-stack characteristics combine
        // both halves. Synthesize and stash now, while the interner is
        // available to intern the combined name.
        if definition.combined_characteristics.is_none() {
            if let Some(AlternateFace::Split(right)) =
                definition.alternate_face.as_ref()
            {
                let combined = combine_split_characteristics(
                    &definition.base_characteristics,
                    &right.characteristics,
                    &mut self.interner);
                definition.combined_characteristics = Some(combined);
            }
        }
        // Synthesize keyword-derived activated abilities (Cycling,
        // Scavenge) from the card's keywords so a catalog card only
        // has to declare the keyword — the canonical ability is the
        // engine's, not hand-rolled per card.
        synthesize_keyword_abilities(&mut definition);
        self.definitions.insert(id, definition);
        id
    }

    /// The id the next card registered will get.
    pub fn next_id(&self) -> CardId { self.next_card_id }

    /// Of the cards registered since `first`, only `readers` have a triggered
    /// ability that can tell what set it off
    /// ([`CardDefinition::reads_trigger_event`]). They are given in the order
    /// they were registered. The catalog's generated registration says so,
    /// from a scan of the card files.
    pub fn only_these_read_their_event(&mut self, first: CardId, readers: &[CardId]) {
        debug_assert!(readers.is_sorted());
        for id in first..self.next_card_id {
            if let Some(def) = self.definitions.get_mut(&id) {
                def.reads_trigger_event = readers.binary_search(&id).is_ok();
            }
        }
    }

    /// Does this registry know about `card_id`? `CardId::0` (the
    /// unregistered sentinel) always returns `false`.
    pub fn contains(&self, card_id: CardId) -> bool {
        self.definitions.contains_key(&card_id)
    }

    pub fn get(&self, card_id: CardId) -> Option<&CardDefinition> {
        self.definitions.get(&card_id)
    }

    /// Look up a card by its already-interned name.
    pub fn get_by_name(&self, name: SmallString) -> Option<&CardDefinition> {
        self.by_name.get(&name)
            .and_then(|id| self.definitions.get(id))
    }

    /// Look up a card by its raw `&str` name. Returns `None` if the
    /// name isn't registered. Prefer [`Self::card_id_by_name`] +
    /// [`Self::get`] when building a deck so the id can be cached.
    pub fn get_by_str(&self, name: &str) -> Option<&CardDefinition> {
        let interned = self.interner.lookup(name)?;
        self.get_by_name(interned)
    }

    /// Look up the [`CardId`] for a card by its raw `&str` name.
    pub fn card_id_by_name(&self, name: &str) -> Option<CardId> {
        let interned = self.interner.lookup(name)?;
        self.by_name.get(&interned).copied()
    }

    /// Iterate every registered definition with its id. Useful for
    /// debug dumps and deck validation.
    pub fn iter(&self)
        -> impl Iterator<Item = (CardId, &CardDefinition)> + '_
    {
        self.definitions.iter().map(|(id, def)| (*id, def))
    }

    pub fn len(&self) -> usize { self.definitions.len() }
    pub fn is_empty(&self) -> bool { self.definitions.is_empty() }
}

/// CR 715.2d — the greatest chapter number among the chapter abilities the
/// Saga on `face` has: its triggers on the Nth lore counter that no gate
/// keeps to the other face. The Nth counter of another kind is no chapter.
fn final_chapter(definition: &CardDefinition, face: u8) -> Option<u32> {
    use crate::triggers::TriggerCondition;
    definition.triggered_abilities.iter()
        .filter(|t| definition.trigger_face_gate(t.id).is_none_or(|only| only == face))
        .filter_map(|t| match t.trigger_condition {
            TriggerCondition::CounterAdded { kind: Some(CounterKind::Lore), chapter, .. } => chapter,
            _ => None,
        })
        .max()
}

/// CR 711.4 — merge the characteristics of a split card's two halves
/// into the view an object reports while in zones other than the
/// stack. Name becomes `"{left} // {right}"` (newly interned); mana
/// cost is the concatenation of both halves' components (so mana
/// value is the sum of both halves); colors, types, subtypes,
/// supertypes, keywords are unioned. Abilities text lists concatenate.
/// Power / toughness / loyalty are always `None` — split halves are
/// instants or sorceries, never permanents.
fn combine_split_characteristics(
    left: &Characteristics,
    right: &Characteristics,
    interner: &mut StringInterner,
) -> Characteristics {
    let left_name = interner.resolve(left.name).unwrap_or("").to_string();
    let right_name = interner.resolve(right.name).unwrap_or("").to_string();
    let combined_name = interner.intern(&format!("{left_name} // {right_name}"));
    let combined_cost = match (
        left.mana_cost.as_ref(), right.mana_cost.as_ref())
    {
        (Some(l), Some(r)) => {
            let mut components = l.components.clone();
            components.extend(r.components.iter().copied());
            Some(crate::mana::ManaCost { components })
        }
        (Some(l), None) => Some(l.clone()),
        (None, Some(r)) => Some(r.clone()),
        (None, None) => None,
    };
    let mut subtypes = left.subtypes.clone();
    for s in right.subtypes.iter() { subtypes.insert(s); }
    let mut keywords = left.keywords.clone();
    for kw in &right.keywords {
        if !keywords.contains(kw) { keywords.push(kw.clone()); }
    }
    let mut abilities_text = left.abilities_text.clone();
    abilities_text.extend(right.abilities_text.iter().copied());
    Characteristics {
        name: combined_name,
        mana_cost: combined_cost,
        colors: left.colors | right.colors,
        types: left.types | right.types,
        subtypes,
        supertypes: SupertypeSet(left.supertypes.0 | right.supertypes.0),
        power: None,
        toughness: None,
        loyalty: None,
        abilities_text,
        keywords,
        is_aura: left.is_aura || right.is_aura,
        is_fortification: left.is_fortification || right.is_fortification,
        is_class: left.is_class || right.is_class,
        // Split cards aren't Sagas — neither half can be one, since
        // Sagas are a layout in their own right.
        saga_final_chapter: None,
        every_creature_type: left.every_creature_type
            || right.every_creature_type,
        lost_printed_abilities: false,
        cant_be_countered: left.cant_be_countered || right.cant_be_countered,
        cast_timing: left.cast_timing.or(right.cast_timing),
        // A split card's halves are instants and sorceries; statics added
        // through `with_static` reach this block from the builder itself.
        static_abilities: None,
        enchant: None,
    }
}

// =============================================================================
// Deck construction helpers
// =============================================================================

/// Build a list of [`CardId`]s from a shorthand deck list of
/// `(name, count)` pairs. Panics if any name is missing from the
/// registry — the caller is expected to have registered the full
/// card pool first.
///
/// The returned ids come in deck-list order; [`crate::engine::new_game`]
/// shuffles them deterministically.
pub fn build_deck(entries: &[(&str, u32)], registry: &CardRegistry) -> Vec<CardId> {
    let mut deck = Vec::new();
    for (name, count) in entries {
        let id = registry.card_id_by_name(name).unwrap_or_else(||
            panic!("build_deck: card {name:?} not registered"));
        for _ in 0..*count {
            deck.push(id);
        }
    }
    deck
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::targets::TargetRequirement;
    use crate::types::{ColorSet, PtValue, TypeLine};
    use crate::events::DamageTarget;
    use crate::targets::TargetChoice;

    #[test]
    fn with_equip_face_gated_gates_ability_and_marks_back_face() {
        use crate::effects::KeywordAbility;
        let mut reg = CardRegistry::new();
        let name = reg.interner_mut().intern("Toralf, God of Fury");
        let back_name = reg.interner_mut().intern("Toralf's Hammer");
        let front = Characteristics {
            name, types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(5)), toughness: Some(PtValue::Fixed(4)),
            ..Default::default()
        };
        let back = CardFace {
            name: back_name,
            characteristics: Characteristics {
                name: back_name, types: TypeLine::ARTIFACT.into(), ..Default::default()
            },
            spell_ability: None,
        };
        let def = CardDefinition::new(name, front)
            .with_transform_back(back)
            .with_equip_face_gated(ManaCost::parse("{1}{R}").unwrap(), 1);
        // The equip ability is gated to the back face.
        let eq = def.activated_abilities.iter()
            .find(|a| a.text.starts_with("Equip")).expect("equip ability present");
        assert_eq!(eq.face_gate, Some(1));
        // The Equip keyword is on the BACK face, not the front.
        let back_has_equip = match def.alternate_face.as_ref() {
            Some(AlternateFace::Transform(f)) =>
                f.characteristics.keywords.iter().any(|k| matches!(k, KeywordAbility::Equip(_))),
            _ => false,
        };
        assert!(back_has_equip, "back face carries the Equip keyword");
        assert!(!def.base_characteristics.keywords.iter()
            .any(|k| matches!(k, KeywordAbility::Equip(_))), "front face does NOT");
    }

    fn vanilla(name: &str, registry: &mut CardRegistry, p: i32, t: i32) -> CardId {
        let interned = registry.interner_mut().intern(name);
        registry.register(CardDefinition::new(interned, Characteristics {
            mana_cost: Some(ManaCost::parse("{1}{G}").unwrap()),
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(p)),
            toughness: Some(PtValue::Fixed(t)),
            ..Default::default()
        }))
    }

    fn bolt_effect(
        _state: &GameState,
        entry: &StackEntry,
        _reg: &CardRegistry,
    ) -> Vec<Effect> {
        let target = entry.targets.targets.first().expect("Bolt has a target");
        let dt = match target {
            TargetChoice::Object(id) => DamageTarget::Object(*id),
            TargetChoice::Player(p) => DamageTarget::Player(*p),
            TargetChoice::ObjectOrPlayer(o) => match o {
                crate::targets::ObjectOrPlayer::Object(id) => DamageTarget::Object(*id),
                crate::targets::ObjectOrPlayer::Player(p) => DamageTarget::Player(*p),
            },
        };
        vec![Effect::DealDamage { source: entry.source, target: dt, amount: 3 }]
    }

    #[test]
    fn new_registry_allocates_ids_monotonically() {
        let mut r = CardRegistry::new();
        let a = vanilla("A", &mut r, 1, 1);
        let b = vanilla("B", &mut r, 2, 2);
        assert_eq!(a, 1);
        assert_eq!(b, 2);
        assert_eq!(r.len(), 2);
    }

    #[test]
    #[should_panic(expected = "duplicate name")]
    fn duplicate_registration_panics() {
        let mut r = CardRegistry::new();
        let _ = vanilla("DuplicateBear", &mut r, 1, 1);
        let _ = vanilla("DuplicateBear", &mut r, 2, 2);
    }

    #[test]
    fn lookup_by_str_roundtrips() {
        let mut r = CardRegistry::new();
        let a = vanilla("Grizzly Bears", &mut r, 2, 2);
        assert_eq!(r.card_id_by_name("Grizzly Bears"), Some(a));
        let def = r.get_by_str("Grizzly Bears").unwrap();
        assert_eq!(def.base_characteristics.power, Some(PtValue::Fixed(2)));
        assert!(r.get_by_str("Nonexistent").is_none());
    }

    #[test]
    fn unregistered_sentinel_is_zero() {
        let r = CardRegistry::new();
        assert!(!r.contains(0));
    }

    #[test]
    fn with_spell_ability_records_target_requirements() {
        let mut r = CardRegistry::new();
        let name = r.interner_mut().intern("Bolt");
        let def = CardDefinition::new(name, Characteristics {
            mana_cost: Some(ManaCost::parse("{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        }).with_spell_ability(SpellAbilityDef {
            text: "Bolt deals 3 to any target".into(),
            target_requirements: vec![TargetRequirement::any_target()],
            modal: None,
            effect: bolt_effect,
        });
        let id = r.register(def);
        let looked_up = r.get(id).unwrap();
        assert_eq!(
            looked_up.spell_ability.as_ref().unwrap().target_requirements.len(),
            1,
        );
    }

    #[test]
    fn build_deck_honors_counts_and_ordering() {
        let mut r = CardRegistry::new();
        let _a = vanilla("BearA", &mut r, 2, 2);
        let _b = vanilla("BearB", &mut r, 3, 3);
        let deck = build_deck(&[("BearA", 3), ("BearB", 2)], &r);
        assert_eq!(deck.len(), 5);
        assert_eq!(deck[0], deck[1]);
        assert_eq!(deck[0], deck[2]);
        assert_ne!(deck[2], deck[3]);
    }

    #[test]
    #[should_panic(expected = "not registered")]
    fn build_deck_panics_on_missing_card() {
        let r = CardRegistry::new();
        let _ = build_deck(&[("Nowhere", 1)], &r);
    }

    #[test]
    fn activation_cost_helpers() {
        let tap = ActivationCost::tap_only();
        assert!(tap.tap);
        assert_eq!(tap.life, 0);
        assert!(!tap.sacrifice);

        let free = ActivationCost::free();
        assert!(!free.tap);
    }

    /// The flags are on every face. A creature that transforms into an
    /// Aura, or a card cast as its Aura back, had none (roadmap A1.5hb).
    #[test]
    fn an_aura_or_fortification_on_the_other_face_is_flagged_too() {
        use crate::types::SubtypeSet;
        let mut r = CardRegistry::new();
        let other_face = |r: &mut CardRegistry, name: &str, subtype: &str| {
            let name = r.interner_mut().intern(name);
            let subtypes = SubtypeSet::from_names(r.interner_mut(), [subtype]);
            CardFace {
                name,
                characteristics: Characteristics {
                    name, types: TypeLine::ENCHANTMENT.into(), subtypes, ..Default::default()
                },
                spell_ability: None,
            }
        };
        let front = |r: &mut CardRegistry, name: &str| {
            let name = r.interner_mut().intern(name);
            CardDefinition::new(name, Characteristics {
                name, types: TypeLine::CREATURE.into(), ..Default::default()
            })
        };

        let back = other_face(&mut r, "Ancestor's Embrace", "Aura");
        let def = front(&mut r, "Kindly Ancestor").with_transform_back(back);
        let id = r.register(def);
        let def = r.get(id).unwrap();
        assert!(!def.base_characteristics.is_aura, "the front is a creature");
        assert!(def.alternate_face.as_ref().unwrap().as_transform().unwrap().characteristics.is_aura,
            "the back it transforms into is an Aura");

        let back = other_face(&mut r, "Back Aura", "Aura");
        let def = front(&mut r, "Front Creature").with_mdfc_back(back);
        let id = r.register(def);
        assert!(r.get(id).unwrap().alternate_face.as_ref().unwrap().as_mdfc().unwrap()
            .characteristics.is_aura, "and so is a back it is cast as");

        let back = other_face(&mut r, "Back Fortification", "Fortification");
        let def = front(&mut r, "Other Front").with_transform_back(back);
        let id = r.register(def);
        let back = &r.get(id).unwrap().alternate_face.as_ref().unwrap().as_transform().unwrap().characteristics;
        assert!(back.is_fortification && !back.is_aura);
    }

    /// CR 704.5n — registering a card with "Aura" in its subtypes
    /// flips [`Characteristics::is_aura`] on. The SBA loop reads
    /// this flag without needing registry access.
    #[test]
    fn aura_subtype_registration_flips_is_aura_flag() {
        use crate::types::SubtypeSet;
        let mut r = CardRegistry::new();
        // Aura card
        let pacifism_name = r.interner_mut().intern("Pacifism");
        let subtypes = SubtypeSet::from_names(
            r.interner_mut(), ["Aura"]);
        let pacifism_id = r.register(CardDefinition::new(pacifism_name, Characteristics {
            name: pacifism_name,
            mana_cost: Some(ManaCost::parse("{1}{W}").unwrap()),
            colors: ColorSet::white(),
            types: TypeLine::ENCHANTMENT.into(),
            subtypes,
            ..Default::default()
        }));
        assert!(r.get(pacifism_id).unwrap().base_characteristics.is_aura,
            "Aura subtype synthesizes is_aura = true");
        // Non-Aura enchantment
        let anthem_name = r.interner_mut().intern("Glorious Anthem");
        let anthem_id = r.register(CardDefinition::new(anthem_name, Characteristics {
            name: anthem_name,
            mana_cost: Some(ManaCost::parse("{1}{W}{W}").unwrap()),
            colors: ColorSet::white(),
            types: TypeLine::ENCHANTMENT.into(),
            ..Default::default()
        }));
        assert!(!r.get(anthem_id).unwrap().base_characteristics.is_aura,
            "non-Aura enchantment has is_aura = false");
    }

    /// CR 704.5r — registering an artifact with "Fortification" in
    /// its subtypes flips [`Characteristics::is_fortification`] on.
    /// Mirrors the is_aura path so the SBA loop can tell a
    /// Fortification apart from a generic attached artifact
    /// (Equipment) without walking the interner.
    #[test]
    fn fortification_subtype_registration_flips_is_fortification_flag() {
        use crate::types::SubtypeSet;
        let mut r = CardRegistry::new();
        // Fortification card (Darksteel Garrison-shaped)
        let fort_name = r.interner_mut().intern("Darksteel Garrison");
        let subtypes = SubtypeSet::from_names(
            r.interner_mut(), ["Fortification"]);
        let fort_id = r.register(CardDefinition::new(fort_name, Characteristics {
            name: fort_name,
            mana_cost: Some(ManaCost::parse("{4}").unwrap()),
            types: TypeLine::ARTIFACT.into(),
            subtypes,
            ..Default::default()
        }));
        assert!(r.get(fort_id).unwrap().base_characteristics.is_fortification,
            "Fortification subtype synthesizes is_fortification = true");
        assert!(!r.get(fort_id).unwrap().base_characteristics.is_aura,
            "Fortification doesn't flip is_aura");
        // Equipment card — distinct subtype, flag stays false.
        let equip_name = r.interner_mut().intern("Bonesplitter");
        let equip_subtypes = SubtypeSet::from_names(
            r.interner_mut(), ["Equipment"]);
        let equip_id = r.register(CardDefinition::new(equip_name, Characteristics {
            name: equip_name,
            mana_cost: Some(ManaCost::parse("{1}").unwrap()),
            types: TypeLine::ARTIFACT.into(),
            subtypes: equip_subtypes,
            ..Default::default()
        }));
        assert!(!r.get(equip_id).unwrap().base_characteristics.is_fortification,
            "Equipment is not a Fortification");
    }

    /// CR 711.4 — registering a split card synthesizes a combined-
    /// characteristics view merging both halves' name, cost, colors,
    /// and types. [`CardDefinition::initial_characteristics`] returns
    /// that view for off-stack zones.
    #[test]
    fn split_card_registration_synthesizes_combined_characteristics() {
        let mut r = CardRegistry::new();
        let left_name = r.interner_mut().intern("Fire");
        let left_chars = Characteristics {
            name: left_name,
            mana_cost: Some(ManaCost::parse("{1}{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        };
        let right_name = r.interner_mut().intern("Ice");
        let right_chars = Characteristics {
            name: right_name,
            mana_cost: Some(ManaCost::parse("{1}{U}").unwrap()),
            colors: ColorSet::blue(),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        };
        let id = r.register(
            CardDefinition::new(left_name, left_chars)
                .with_split_right(CardFace {
                    name: right_name,
                    characteristics: right_chars,
                    spell_ability: None,
                }));
        let def = r.get(id).expect("registered");
        let combined = def.combined_characteristics.as_ref()
            .expect("combined chars synthesized at registration");
        let name_str = r.interner().resolve(combined.name).unwrap();
        assert_eq!(name_str, "Fire // Ice");
        assert_eq!(combined.mana_cost.as_ref().unwrap().mana_value(), 4,
            "combined CMC = left + right = 2 + 2");
        assert_eq!(combined.colors, ColorSet::red() | ColorSet::blue(),
            "combined colors union both halves");
        assert!(combined.types.is_instant(),
            "Instant | Instant is still Instant");
        // initial_characteristics routes to the combined view.
        assert_eq!(
            def.initial_characteristics().mana_cost.as_ref().unwrap().mana_value(),
            4);
        // Non-split cards fall through to base_characteristics.
        let bolt_name = r.interner_mut().intern("Bolt-solo");
        let bolt_id = r.register(CardDefinition::new(bolt_name, Characteristics {
            name: bolt_name,
            mana_cost: Some(ManaCost::parse("{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        }));
        let bolt_def = r.get(bolt_id).unwrap();
        assert!(bolt_def.combined_characteristics.is_none());
        assert_eq!(
            bolt_def.initial_characteristics().mana_cost.as_ref().unwrap()
                .mana_value(),
            1);
    }

    #[test]
    fn dispatch_modal_effect_runs_chosen_modes_in_card_order() {
        // Phase B: a modal spell with two clauses; the dispatcher
        // reads entry.modes and concatenates per-mode effects.
        use crate::events::DamageTarget;
        use crate::stack::{ModeChoice, StackEntry};
        use crate::targets::TargetSelection;

        fn mode_a(_: &GameState, _: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
            vec![Effect::GainLife { player: 0, amount: 3 }]
        }
        fn mode_b(_: &GameState, _: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
            vec![Effect::DealDamage {
                source: 1,
                target: DamageTarget::Player(1),
                amount: 2,
            }]
        }

        let mut r = CardRegistry::new();
        let name = r.interner_mut().intern("Charm-ish");
        let chars = Characteristics {
            name,
            mana_cost: Some(ManaCost::parse("{1}{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        };
        let card_id = r.register(
            CardDefinition::new(name, chars)
                .with_spell_ability(SpellAbilityDef {
                    text: "Choose one — Gain 3 life; or Deal 2".into(),
                    target_requirements: Vec::new(),
                    modal: Some(ModalSpec {
                        min_modes: 1,
                        max_modes: 1,
                        clauses: vec![
                            ModeClause {
                                text: "Gain 3 life".into(),
                                target_requirements: vec![],
                            },
                            ModeClause {
                                text: "Deal 2".into(),
                                target_requirements: vec![],
                            },
                        ],
                    }),
                    effect: dispatch_modal_effect,
                })
                .with_mode_effects(vec![mode_a, mode_b]));

        // Materialize a fake stack entry that picked mode 1 (deal 2).
        let entry = StackEntry::new_spell(
            999, /*controller*/ 0, card_id, Characteristics::default(),
            TargetSelection::new(),
            vec![ModeChoice::new(vec![1])],
            None);
        let s = GameState::new(2, 0);
        let effects = dispatch_modal_effect(&s, &entry, &r);
        assert_eq!(effects.len(), 1);
        assert!(matches!(effects[0],
            Effect::DealDamage { amount: 2, .. }));

        // Mode 0 only.
        let entry0 = StackEntry::new_spell(
            999, 0, card_id, Characteristics::default(),
            TargetSelection::new(),
            vec![ModeChoice::new(vec![0])],
            None);
        let effects = dispatch_modal_effect(&s, &entry0, &r);
        assert_eq!(effects.len(), 1);
        assert!(matches!(effects[0],
            Effect::GainLife { player: 0, amount: 3 }));

        // Both modes — concatenated in ascending index order
        // (ModeChoice::new sorts; CR 700.2c).
        let entry_both = StackEntry::new_spell(
            999, 0, card_id, Characteristics::default(),
            TargetSelection::new(),
            vec![ModeChoice::new(vec![1, 0])],
            None);
        let effects = dispatch_modal_effect(&s, &entry_both, &r);
        assert_eq!(effects.len(), 2);
        assert!(matches!(effects[0], Effect::GainLife { .. }));
        assert!(matches!(effects[1], Effect::DealDamage { .. }));
    }

    #[test]
    fn dispatch_modal_effect_safe_with_missing_mode_effects() {
        // If mode_effects is None (set-up bug), dispatcher returns
        // empty Vec rather than panicking — same defensive posture
        // as Effect::execute on missing state.
        use crate::stack::{ModeChoice, StackEntry};
        use crate::targets::TargetSelection;
        let mut r = CardRegistry::new();
        let name = r.interner_mut().intern("Modal-bad");
        let chars = Characteristics {
            name,
            mana_cost: Some(ManaCost::parse("{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        };
        let card_id = r.register(
            CardDefinition::new(name, chars)
                .with_spell_ability(SpellAbilityDef {
                    text: "Choose one — ...".into(),
                    target_requirements: Vec::new(),
                    modal: Some(ModalSpec {
                        min_modes: 1, max_modes: 1,
                        clauses: vec![ModeClause {
                            text: "x".into(), target_requirements: vec![] }],
                    }),
                    effect: dispatch_modal_effect,
                }));
        let entry = StackEntry::new_spell(
            1, 0, card_id, Characteristics::default(),
            TargetSelection::new(),
            vec![ModeChoice::new(vec![0])], None);
        let s = GameState::new(2, 0);
        assert!(dispatch_modal_effect(&s, &entry, &r).is_empty());
    }

    #[test]
    fn with_trigger_dynamic_x_attaches_resolver() {
        // Phase A #5: the sidecar `dynamic_x` map on CardDefinition
        // pairs a trigger id with a `DynamicXFn`. The engine calls
        // `dynamic_x_resolver` at trigger-fire time and stamps the
        // result into `entry.x_value`.
        use crate::triggers::{
            DynamicXFn, PendingTrigger, TriggeredAbilityDef,
        };
        fn from_damage(pt: &PendingTrigger) -> u32 {
            pt.damage_amount().unwrap_or(0)
        }
        let resolver: DynamicXFn = from_damage;

        let mut r = CardRegistry::new();
        let name = r.interner_mut().intern("CephTest");
        let chars = Characteristics {
            name,
            mana_cost: Some(ManaCost::parse("{2}{U}").unwrap()),
            colors: ColorSet::blue(),
            types: TypeLine::CREATURE.into(),
            power: Some(crate::types::PtValue::Fixed(2)),
            toughness: Some(crate::types::PtValue::Fixed(2)),
            ..Default::default()
        };
        let def = CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: crate::triggers::TriggerCondition::SelfDies,
                intervening_if: None,
                effect: |_, _, _| Vec::new(),
                trigger_zones: vec![crate::zones::Zone::Battlefield],
                frequency: crate::triggers::TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_trigger_dynamic_x(1, resolver);
        let id = r.register(def);
        let stored = r.get(id).unwrap();

        let found = TriggeredAbilityDef::dynamic_x_resolver(stored, 1);
        assert!(found.is_some(), "resolver attached under id 1");
        // Resolver round-trips: feed a synthesized PendingTrigger and
        // check the closure reads damage_amount.
        let pt = PendingTrigger {
            source: 7, trigger_id: 1, controller: 0,
            trigger_event: crate::events::GameEvent::DamageDealt {
                source: 7, target: crate::events::DamageTarget::Player(1),
                amount: 5, is_combat: true,
            },
            targets: crate::targets::TargetSelection::new(),
            effect_override: None,
            intervening_if: None,
            affected: None,
        };
        assert_eq!(found.unwrap()(&pt), 5);

        // Unregistered trigger id returns None.
        assert!(TriggeredAbilityDef::dynamic_x_resolver(stored, 99).is_none());
    }
}
