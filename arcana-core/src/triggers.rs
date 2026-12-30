// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Trigger system — [`TriggerCondition`] matching, [`TriggeredAbilityDef`]
//! firing, APNAP ordering, and delayed triggers.
//!
//! Addendum Section 9, Phase 1 Task #15. Depends on tasks 5 (events),
//! 6 (state), 9 (targets), 10 (priority).
//!
//! # Model
//!
//! A **triggered ability** is a (`condition`, `effect`) pair printed on
//! a card (CR 603). When a game event matches the condition and the
//! optional **intervening-if** clause is satisfied, the ability is
//! put on the stack the next time a player would get priority
//! (CR 603.3).
//!
//! This module provides the pure-data parts:
//!
//! - [`TriggerCondition::matches`] is the match predicate — does
//!   `event` satisfy this condition, for an ability sourced from
//!   `source` controlled by `source_controller`?
//! - [`TriggeredAbilityDef::should_fire`] combines the match +
//!   intervening-if + zone check into a single
//!   `Option<PendingTrigger>`.
//! - [`sort_by_apnap`] orders a batch of pending triggers per
//!   CR 603.3b: each player's own triggers appear together, with
//!   players iterated in APNAP order (active first).
//!
//! The higher-level [`check_triggers`] — walk every permanent's
//! ability list, pull the [`TriggeredAbilityDef`] from the card
//! registry, and match against the event log — needs the card
//! registry to exist first. Task #14 (legal actions) and Task #20
//! (engine) will wire it in. What's here is registry-independent so
//! tests can build their own ability defs directly.
//!
//! # Delayed triggers (CR 603.7)
//!
//! Effects like "at the beginning of the next end step, return the
//! exiled card to the battlefield" register a [`DelayedTrigger`]
//! with [`GameState::register_delayed_trigger`]. The engine checks
//! each emitted event against the active delayed triggers; matches
//! fire and are removed (one-shot by default).
//!
//! # Frequency tracking (OncePerTurn / OncePerGame)
//!
//! [`TriggerFrequency::OncePerTurn`] and
//! [`TriggerFrequency::OncePerGame`] need a "has this fired already"
//! ledger. [`GameState`] grows two `HashMap<(ObjectId, TriggerId),
//! u32>`s to track counts; [`TriggeredAbilityDef::should_fire`]
//! respects them by default.
//!
//! [`TriggerFrequency::DoOncePerTurn`] counts what the player did and not
//! the trigger (CR 603.2h), in `GameState::done_this_turn`.

use crate::collections::{HashMap, HashSet};

use crate::events::GameEvent;
use crate::objects::ObjectId;
use crate::priority::apnap_order;
use crate::state::GameState;
use crate::targets::{ObjectFilter, TargetFilter};
use crate::types::*;
use crate::zones::Zone;

// The controller constraint used by filter-style conditions is the same
// shape as the one used by target filters — reuse it rather than
// maintain a parallel enum.
pub use crate::targets::ControllerConstraint;

// =============================================================================
// TriggeredAbilityDef
// =============================================================================

/// Function pointer that builds the effect for a triggered ability.
///
/// The ability-definition callback receives the current state, the
/// [`PendingTrigger`] (carrying source / controller / the triggering
/// event), and the card registry — granting access to the interner
/// for effects that produce fresh named game objects (token
/// subtypes, for instance) at resolve time.
pub type EffectFn = fn(&GameState, &PendingTrigger, &crate::registry::CardRegistry)
    -> Vec<crate::effects::Effect>;

/// Function pointer for intervening-if clauses (CR 603.4).
/// CR 603.4 "intervening if" predicate. Receives the game state, the
/// ability's `source` object id and its `controller` — so a condition
/// can resolve "you"/"this permanent" ("if you control three or more
/// artifacts", "if you have 10 or less life", "if this creature has a
/// +1/+1 counter on it") — plus the [`crate::registry::CardRegistry`]
/// (trailing, matching [`EffectFn`]) so a condition can resolve
/// subtype/card NAMES via its interner ("if you control two or more
/// Gates", "if you control a Chandra planeswalker"). Pair with the
/// [`crate::conditions`] query helpers. Returns `true` to allow the
/// trigger to fire / stay on the stack, `false` to fizzle it.
pub type InterveningIfFn =
    fn(&GameState, ObjectId, PlayerId, &crate::registry::CardRegistry) -> bool;
/// Computes a dynamic X-value at trigger-fire time from a fired-but-not-
/// yet-on-stack [`PendingTrigger`]. The returned u32 is stamped into
/// the triggered-ability stack entry's `x_value` and consumed by any
/// `TargetCount::UpToX` ("up to that many") or `TargetCount::X` (exactly
/// X) in `target_requirements`. Use for "up to that many" / "X is the
/// damage dealt" / "X = the discarded card's mana value".
pub type DynamicXFn = fn(&PendingTrigger) -> u32;

/// Narrows a triggered ability's target requirements by the event that fired
/// it. See [`crate::registry::CardDefinition::with_trigger_targets`].
pub type TriggerTargetsFn =
    fn(&GameState, &PendingTrigger, &mut Vec<crate::targets::TargetRequirement>);

/// "Whenever a creature dies, return target creature card with lesser mana
/// value": each targeted card's or permanent's mana value is less than that of
/// the permanent that died, as it last existed.
pub fn lesser_mana_value_than_the_dying(
    state: &GameState,
    trig: &PendingTrigger,
    requirements: &mut Vec<crate::targets::TargetRequirement>,
) {
    limit_mana_value(state, trig.dying_object(), requirements);
}

/// [`lesser_mana_value_than_the_dying`] for "whenever a creature enters".
pub fn lesser_mana_value_than_the_entering(
    state: &GameState,
    trig: &PendingTrigger,
    requirements: &mut Vec<crate::targets::TargetRequirement>,
) {
    limit_mana_value(state, trig.entering_object(), requirements);
}

/// [`lesser_mana_value_than_the_dying`] for "whenever you sacrifice a creature".
pub fn lesser_mana_value_than_the_sacrificed(
    state: &GameState,
    trig: &PendingTrigger,
    requirements: &mut Vec<crate::targets::TargetRequirement>,
) {
    let sacrificed = match &trig.trigger_event {
        GameEvent::Sacrifice { object_id, .. } => Some(*object_id),
        _ => None,
    };
    limit_mana_value(state, sacrificed, requirements);
}

/// "Return *another* target creature card with lesser mana value": the card
/// that died is no target either. It could be one when it died as a copy of
/// something that costs more than it does.
pub fn another_of_lesser_mana_value_than_the_dying(
    state: &GameState,
    trig: &PendingTrigger,
    requirements: &mut Vec<crate::targets::TargetRequirement>,
) {
    lesser_mana_value_than_the_dying(state, trig, requirements);
    let Some(dying) = trig.dying_object() else { return };
    // A `Dies` event has only the id the card left behind.
    let card = state.event_log.iter().rev().find_map(|e| match e {
        GameEvent::ZoneChange { object_id, new_id, .. } if *object_id == dying => Some(*new_id),
        _ => None,
    });
    for filter in requirements.iter_mut().filter_map(object_filter_mut) {
        filter.not_object = card;
    }
}

/// Hold each target to a mana value less than `than`'s. With no such object
/// nothing qualifies.
fn limit_mana_value(
    state: &GameState,
    than: Option<ObjectId>,
    requirements: &mut [crate::targets::TargetRequirement],
) {
    let mana_value = than.and_then(|id| state.object_or_lki(id)).map_or(0, |o| state.mana_value_of(o));
    for filter in requirements.iter_mut().filter_map(object_filter_mut) {
        filter.cmc_condition = Some(crate::targets::CmcCondition::Lt(mana_value));
    }
}

/// The filter a target card or permanent must match, inside any "you own" or
/// "other than".
fn object_filter_mut(requirement: &mut crate::targets::TargetRequirement) -> Option<&mut ObjectFilter> {
    use crate::targets::TargetFilter;
    let mut target = &mut requirement.filter;
    while let TargetFilter::OwnedBy { filter, .. } | TargetFilter::OtherThan { filter, .. } = target {
        target = filter;
    }
    match target {
        TargetFilter::Card { filter, .. } | TargetFilter::SingleGraveyard(filter)
            | TargetFilter::Permanent(filter) => Some(filter),
        _ => None,
    }
}

// TODO(serialize): `TriggeredAbilityDef` carries bare `fn` pointers
// (`intervening_if`, `effect`). Migrate to `ConditionFnId` /
// `EffectFnId` (addendum Section 12) in Phase 3.
/// A triggered ability GRANTED to an object at runtime (rather than
/// printed in its registry definition) — "until end of turn, whenever
/// ~ deals combat damage, …" (Warrior's Lesson) or a permanent static
/// grant. Lives on [`crate::objects::GameObject::granted_triggered_abilities`];
/// scanned by the engine's trigger collection alongside the registry
/// abilities. `duration` drives end-of-turn cleanup.
#[derive(Clone, Debug)]
pub struct GrantedTrigger {
    pub def: TriggeredAbilityDef,
    pub duration: crate::layers::Duration,
    /// Is it the object's own, from its token's or emblem's definition,
    /// rather than granted by an effect? Then it goes with the object's
    /// printed abilities ([`crate::state::GameState::has_printed_abilities`]).
    pub printed: bool,
}

/// Trigger ids for granted abilities start here, keeping them clear of
/// the small per-card ids registry definitions use (so dispatch can
/// route a pending trigger to the object's granted list unambiguously).
pub const GRANTED_TRIGGER_ID_BASE: TriggerId = 0xF000_0000;

/// One clause of a registered "choose one" triggered ability (CR 700.2).
/// Each clause owns its targeting requirements and resolution callback.
/// Stored on CardDefinition so existing triggered-ability literals stay valid.
#[derive(Clone, Debug)]
pub struct TriggerMode {
    pub description: String,
    pub target_requirements: Vec<crate::targets::TargetRequirement>,
    pub effect: EffectFn,
}

#[derive(Clone, Debug)]
pub struct TriggeredAbilityDef {
    pub id: TriggerId,
    /// What event pattern fires this trigger.
    pub trigger_condition: TriggerCondition,
    /// Optional "intervening if" clause (CR 603.4) — checked both
    /// when the trigger is about to be put on the stack and when it
    /// resolves, so it must be the printed clause that follows the event:
    /// "At the beginning of your upkeep, IF you control an artifact, …".
    /// What the event itself says belongs elsewhere: for "your second card
    /// each turn" use [`your_nth_draw`], and for "attacks WHILE you control
    /// an artifact" see
    /// [`crate::registry::CardDefinition::with_trigger_time_condition`].
    /// By resolution the source may have left, so read it with
    /// last-known information, as the [`crate::conditions`] helpers do.
    pub intervening_if: Option<InterveningIfFn>,
    /// The effect that goes on the stack when the trigger fires.
    pub effect: EffectFn,
    /// Zones from which this ability can trigger. Most abilities
    /// only function on the battlefield; leaves-the-battlefield
    /// triggers need the battlefield zone, while graveyard/hand-based
    /// ones ("when this is drawn", "when this is discarded") list
    /// those zones.
    pub trigger_zones: Vec<Zone>,
    /// How often this can fire per turn / game.
    pub frequency: TriggerFrequency,
    /// CR 603.3d — target requirements declared as the trigger goes
    /// on the stack. Empty for non-targeted triggers (most seed
    /// cards). When non-empty, the engine's settle loop pushes a
    /// [`crate::actions::ChoiceKind::ChooseTargets`] prompt at the
    /// same moment it pushes the trigger; if no legal target exists
    /// per the combined requirements, the ability is removed and
    /// never lands on the stack ([`GameEvent::TriggerRemoved`]).
    pub target_requirements: Vec<crate::targets::TargetRequirement>,
}

/// An attachment granted this ability to `source` when the indexed event
/// matched. Keep the recipient and its controller, not the attachment:
/// either may change or leave before the next SBA/trigger sweep (A1.5br).
/// Event indices preserve the collector's order without copying the log.
#[derive(Clone, Debug)]
pub(crate) struct CapturedAttachmentTrigger {
    pub event_index: usize,
    pub source: ObjectId,
    pub controller: PlayerId,
    pub ability: TriggeredAbilityDef,
}

impl TriggeredAbilityDef {
    /// Attach an optional dynamic-X resolver to this trigger.
    ///
    /// The resolver runs as the trigger fires (between event-match and
    /// stack-add). Its return value is stamped into the resulting
    /// stack entry's `x_value`, where `TargetCount::UpToX` and
    /// `TargetCount::X` read it. Use
    /// for "up to that many target X" / "X = the discarded card's
    /// mana value" / "X = damage just dealt" — anything where the
    /// number of targets or scaling depends on the triggering event.
    ///
    /// The mechanism is a parallel map on `CardDefinition` rather than
    /// a struct field so the 1,800+ existing trigger literals don't
    /// need to thread a new field. To wire one, call
    /// `CardDefinition::with_trigger_dynamic_x(id, fn)` on the def.
    pub fn dynamic_x_resolver<'a>(
        def: &'a crate::registry::CardDefinition,
        trigger_id: TriggerId,
    ) -> Option<&'a DynamicXFn> {
        def.dynamic_x.iter().find(|(id, _)| *id == trigger_id).map(|(_, f)| f)
    }
}

impl TriggeredAbilityDef {
    /// Decide whether this ability should fire for `event` given the
    /// current state.
    ///
    /// Returns `Some(PendingTrigger)` iff:
    ///   1. The source object's zone is in [`Self::trigger_zones`]
    ///      (using [`Zone::same_kind`] so `Graveyard(_)` matches any
    ///      player's graveyard).
    ///   2. The trigger condition matches the event.
    ///   3. The intervening-if clause (if any) evaluates true.
    ///   4. The frequency budget for this (source, trigger) pair
    ///      hasn't been exhausted this turn/game.
    pub fn should_fire(
        &self,
        event: &GameEvent,
        source: ObjectId,
        source_controller: PlayerId,
        state: &GameState,
        reg: &crate::registry::CardRegistry,
    ) -> Option<PendingTrigger> {
        if !self.matches_event(event, source, source_controller, state) {
            return None;
        }
        self.after_event_match(event, source, source_controller, state, reg)
    }

    /// The zone and event predicate, separated so attachment grants can
    /// capture them at emission instead of re-reading a later host/state.
    pub(crate) fn matches_event(
        &self,
        event: &GameEvent,
        source: ObjectId,
        source_controller: PlayerId,
        state: &GameState,
    ) -> bool {
        // Zone gate. A source that has moved on is let through for what is
        // looked back on, its departure above all; an arrival or a cast is
        // not (CR 603.6a, 603.10), so there it answers for the zone it was
        // last in. A card in a hand watches nothing, its own casting included.
        // Looking back is for a source that left the battlefield: one that
        // left anywhere else answers for that zone, so a card discarded from a
        // hand does not see its own discard from the battlefield (CR 113.6,
        // A1.5dq).
        let gated = match state.objects.get(source) {
            Some(obj) => Some(obj.zone),
            None => state.lki(source).map(|o| o.zone)
                .filter(|z| event.is_arrival_or_cast() || !z.is_battlefield()),
        };
        if let Some(zone) = gated {
            if !self.trigger_zones.iter().any(|z| z.same_kind(zone)) {
                return false;
            }
        }

        // Condition predicate.
        self.trigger_condition.matches(event, source, source_controller, state)
    }

    /// Finish matching at collection, retaining the existing intervening-if
    /// and frequency gates. The source's zone and event predicate have
    /// already matched and must not be reconsidered after a later change.
    pub(crate) fn after_event_match(
        &self,
        event: &GameEvent,
        source: ObjectId,
        source_controller: PlayerId,
        state: &GameState,
        reg: &crate::registry::CardRegistry,
    ) -> Option<PendingTrigger> {
        // Intervening-if.
        if let Some(cond) = self.intervening_if {
            if !cond(state, source, source_controller, reg) { return None; }
        }

        // Frequency budget.
        if !state.trigger_budget_allows(source, self.id, source_controller, self.frequency) {
            return None;
        }

        Some(PendingTrigger {
            source,
            trigger_id: self.id,
            controller: source_controller,
            trigger_event: event.clone(),
            targets: crate::targets::TargetSelection::new(),
            effect_override: None,
            intervening_if: self.intervening_if,
            affected: None,
        })
    }
}

// =============================================================================
// TriggerCondition
// =============================================================================

// TODO(serialize): `TriggerCondition::Custom` carries a bare `fn`
// pointer. Migrate per Section 12 in Phase 3.
#[derive(Clone, Debug)]
pub enum TriggerCondition {
    /// "When ~ enters the battlefield".
    SelfEntersBattlefield,
    /// "When ~ enters the battlefield UNTAPPED" — the ELD check-land
    /// cycle (Dwarven Mine: deals 1 damage; Idyllic Grange: gain 1 life;
    /// Gingerbread Cabin: create a Food). Distinct from an intervening-if
    /// "if untapped": the untapped state is captured at the EntersBattlefield
    /// event (after the enters-tapped clause applies), so the trigger fires
    /// or not based on how it entered and then resolves regardless of any
    /// later tap (e.g. the land being tapped for mana in response).
    SelfEntersBattlefieldUntapped,
    /// "When ~ dies": a creature or planeswalker put into a graveyard from
    /// the battlefield. The engine announces a death for those two types
    /// only, so on an artifact, enchantment or land this never matches; the
    /// sentence such a card prints is
    /// [`Self::SelfPutIntoGraveyardFromBattlefield`].
    SelfDies,
    /// "When ~ is put into a graveyard from the battlefield", whatever the
    /// permanent's types when it goes (A1.5mm): Ichor Wellspring, Flagstones
    /// of Trokair, and the Auras that return to their owner's hand. Matches
    /// the permanent's own move, so not a move to exile, a hand or a library,
    /// and once for an artifact that was a creature when it died. The source
    /// is found under its old id; an effect that returns or exiles
    /// `trig.source` acts on the card in the graveyard, if it is still there.
    SelfPutIntoGraveyardFromBattlefield,
    /// "When ~ leaves the battlefield" (broader than SelfDies — fires
    /// on a move to ANY zone: graveyard, exile, hand, library). Fires
    /// from LKI for the pre-move id. The canonical consumer is a
    /// control-change Aura reverting its host's controller when the
    /// Aura leaves (Control Magic), plus "when ~ leaves, …" payoffs.
    SelfLeavesBattlefield,
    /// "When ~ attacks".
    SelfAttacks,
    /// Aura/Equipment host trigger — "When/Whenever ENCHANTED (or
    /// equipped) creature <does X>". Wraps an inner condition and
    /// evaluates it as though the source were `source.attached_to`
    /// (the host), so `AttachedCreatureDoes(Box::new(SelfDies))` fires
    /// when the enchanted creature dies, `…(SelfAttacks)` when it
    /// attacks, etc. Inert while the Aura is unattached. The triggered
    /// ability's effect still runs with `trig.source` = the Aura
    /// (use the `PendingTrigger` accessors — `dying_object`,
    /// `attacking_creature` — to reach the host). `source_controller`
    /// stays the Aura's controller (a faithful approximation for the
    /// rare host trigger that reads it).
    AttachedCreatureDoes { condition: Box<TriggerCondition> },
    /// CR 702.21a — "Whenever ~ becomes the target of a spell or
    /// ability an opponent controls." Matches [`GameEvent::BecomesTarget`]
    /// where `target == source` and the targeting player passes
    /// `caster`. Phase 2-B scope: spells + activated abilities only
    /// (triggered-ability targets are still chosen mid-resolution and
    /// don't emit the event).
    SelfBecomesTarget { caster: ControllerConstraint },
    /// "When ~ becomes blocked" (CR 509). Matches
    /// [`GameEvent::CreatureBlocked`] whose attacker is this source.
    SelfBecomesBlocked,
    /// "Whenever ~ blocks" / "Whenever ~ blocks a creature".
    /// Matches [`GameEvent::CreatureBlocks`] whose blocker is this
    /// source.
    SelfBlocks,
    /// "Whenever ~ blocks or becomes blocked by a creature."
    /// Matches either side of a block — [`GameEvent::CreatureBlocks`]
    /// where source is the blocker, OR [`GameEvent::CreatureBlocked`]
    /// where source is the attacker. The OTHER creature in the
    /// combat event is reachable from [`PendingTrigger::other_combatant`].
    SelfBlocksOrBecomesBlocked,
    /// "Whenever ~ becomes blocked by [a creature matching filter]" —
    /// the FILTERED form (Tel-Jilad Wolf "by an artifact creature",
    /// Phyrexian Reaper "by a green creature"). Fires when at least
    /// one declared blocker matches; the full blocker set is
    /// recoverable in the effect via [`crate::script::blockers_of`].
    SelfBecomesBlockedBy { filter: ObjectFilter },
    /// "Whenever ~ blocks or becomes blocked by [filter]" — the
    /// filtered form of [`Self::SelfBlocksOrBecomesBlocked`] (Dwarven
    /// Soldier "one or more Orcs", Serra Inquisitors "black
    /// creatures", Arrogant Bloodlord "power 1 or less"). The paired
    /// creature(s) on the other side must include a filter match.
    SelfBlocksOrBecomesBlockedBy { filter: ObjectFilter },
    /// "Whenever ~ becomes tapped". Matches [`GameEvent::Tapped`]
    /// on this source.
    SelfBecomesTapped,
    /// "Whenever [filter] becomes tapped" — the filtered sibling of
    /// [`Self::SelfBecomesTapped`] (Fatigue "a creature an opponent
    /// controls", Quicksilver Fountain "an Island", Manabarbs-kin
    /// watching lands). Matches [`GameEvent::Tapped`] whose object
    /// satisfies the filter; read the tapped object in the effect via
    /// the trigger event.
    BecomesTapped { filter: ObjectFilter },
    /// CR 711 / 716 — "When this creature specializes". Matches
    /// [`GameEvent::Specialized`] on this source (emitted by
    /// [`crate::effects::Effect::Specialize`]).
    SelfSpecializes,
    /// CR 712 — "When this creature transforms [into <back-face
    /// name>]" (Avacynian Missionaries / Lunarch Inquisitors,
    /// werewolf flip riders). Matches [`GameEvent::Transformed`] on
    /// this source; `to_face: Some(1)` = only when it flips INTO the
    /// back face, `Some(0)` = back→front, `None` = either direction.
    /// The face check reads `visible_face` from live state, which is
    /// already flipped when the event fires.
    SelfTransforms { to_face: Option<u8> },
    /// "Whenever ~ is dealt damage". `combat_only: true` restricts
    /// to CR 510.1c combat damage; `false` accepts any damage source.
    SelfIsDealtDamage { combat_only: bool },
    /// "Whenever ~ attacks and isn't blocked". Matches
    /// [`GameEvent::CreatureNotBlocked`] whose attacker is this
    /// source. The unblocked classification is settled by combat in
    /// the DeclareBlockers step.
    SelfAttacksUnblocked,
    /// "Whenever ~ attacks alone" (CR 506.5 sole attacker — Yuan
    /// Shao's Infantry, Tempered in Solitude, the non-keyword exalted
    /// kin). Matches the batch [`GameEvent::AttacksDeclared`] whose
    /// declaration list is exactly this source — the per-creature
    /// `CreatureAttacks` event can't carry the alone-ness (it fires
    /// before the full attacker set is recorded), but the batch event
    /// is self-contained.
    SelfAttacksAlone,
    /// "Whenever a [filter] creature you control attacks alone" — the
    /// filtered sibling of [`Self::SelfAttacksAlone`] for watchers
    /// that aren't the attacker (Tempered in Solitude, the NEO
    /// Samurai cluster, Thoughtweft Imbuer). Matches the batch
    /// [`GameEvent::AttacksDeclared`] whose declaration list is
    /// exactly ONE creature satisfying the filter. Read the sole
    /// attacker in the effect via
    /// [`PendingTrigger::lone_attacker`].
    AttacksAlone { filter: ObjectFilter },
    /// "Whenever a creature enters the battlefield under your control".
    ZoneChange { filter: ObjectFilter, from: Option<Zone>, to: Zone },
    /// "Whenever you cast a spell" (optionally filtered). The filter asks
    /// about the spell as it is on the stack, its keywords too: "a spell that
    /// has convoke" is [`ObjectFilter::with_keyword`].
    SpellCast { filter: Option<ObjectFilter>, caster: ControllerConstraint },
    /// "Whenever you cast a spell from [zone]" (CR 601.2a) — flashback /
    /// foretell / impulse / escape / Disturb / commander payoffs. Reads the
    /// cast spell's `StackEntry::cast_from_zone`. New variant (not a field on
    /// `SpellCast`) so the 100+ existing SpellCast triggers stay stable.
    SpellCastFromZone {
        filter: Option<ObjectFilter>,
        caster: ControllerConstraint,
        from_zone: Zone,
    },
    /// "Whenever a creature deals combat damage to a player". The source
    /// filter is matched against whatever dealt the damage: "whenever this
    /// creature deals damage" is `ObjectFilter::this_object()`, and an empty
    /// filter is "whenever a source deals damage" (A1.5is).
    DamageDealt {
        source_filter: ObjectFilter,
        target_filter: TargetFilter,
        combat_only: bool,
    },
    /// "At the beginning of your upkeep".
    StepBegins { step: crate::turn::Step, whose: ControllerConstraint },
    /// "At the beginning of each end step".
    PhaseBegins { phase: crate::turn::Phase, whose: ControllerConstraint },
    /// "Whenever you gain life".
    LifeGained { player: ControllerConstraint },
    /// "Whenever a counter is put on ~." With `chapter: Some(n)`, only when
    /// the object had fewer than `n` counters of the kind and now has at
    /// least `n`: a Saga's chapter N (CR 715.2b), and "when the Nth counter
    /// is put on ~", a Class becoming level N among them (CR 122.7). Two
    /// counters at once can reach two chapters, and a counter put back after
    /// a removal reaches its chapter again. For "whenever a +1/+1 counter is
    /// put on ~", set `chapter: None`.
    CounterAdded {
        on: TriggerSelf,
        kind: Option<CounterKind>,
        chapter: Option<u32>,
    },
    /// "Whenever you draw a card".
    CardDrawn { player: ControllerConstraint },
    /// "Whenever an opponent discards a card".
    CardDiscarded { player: ControllerConstraint },
    /// CR 706 — "Whenever you roll one or more dice" ("dice matters").
    /// Matches [`GameEvent::DieRolled`] whose roller passes `player`.
    /// Phase 1: one event per die, so a single multi-die roll fires this
    /// per die (the "one or more" wording reads naturally for the common
    /// single-die case; a true once-per-roll-batch is a follow-up). The
    /// rolled result is reachable in the effect via the trigger event.
    DiceRolled { player: ControllerConstraint },
    /// "Whenever a creature you control attacks": once for each. "Whenever
    /// you attack" is [`Self::PlayerAttacks`].
    CreatureAttacks { filter: ObjectFilter },
    /// "Whenever [a player] attacks": they declare one or more attackers, so
    /// it triggers once, however many attack (CR 508.3d), and again in the
    /// next combat. [`Self::you_attack`] is the plain "whenever you attack".
    /// `with` and `at_least` narrow it: "with one or more Lizards", or "with
    /// three or more creatures". They ask about the declared attackers only,
    /// not about a creature put onto the battlefield attacking. "While ..."
    /// after it is an `intervening_if` with
    /// [`crate::registry::CardDefinition::with_trigger_time_condition`].
    PlayerAttacks { player: ControllerConstraint, with: ObjectFilter, at_least: u32 },
    /// "Whenever one or more [by] attack a player": once for each player
    /// attacked, however many attack them (CR 508.3e), and
    /// [`PendingTrigger::defending_player`] is that player. With
    /// `or_planeswalker`, "a player or planeswalker": once for each of those
    /// attacked. "Attack one or more players" is one trigger for all of them:
    /// [`Self::PlayerAttacks`] with [`ObjectFilter::attacking_player`].
    PlayerIsAttacked { by: ObjectFilter, or_planeswalker: bool },
    /// "Whenever you sacrifice a permanent".
    Sacrificed { filter: ObjectFilter },
    /// Catch-all for complex triggers.
    Custom(fn(&GameEvent, &GameState, ObjectId) -> bool),
    /// Not a trigger: the carrier of a token's printed STATIC ability
    /// (A1.5br). `TokenDefinition` is written as a complete struct literal
    /// in about 1,580 generated card files, so it cannot take a field; its
    /// `abilities` list is the only place a static can ride. Built only by
    /// `TokenDefinition::with_static`, read only where the token's
    /// characteristics are made, and never matched by any event.
    PrintedStatic(crate::layers::StaticAbilityDef),
}

/// "When you do" for "you may exert this creature as it attacks": matches
/// the source's own exert (CR 701.43d, 603.12). For
/// [`TriggerCondition::Custom`], beside a card's
/// [`crate::registry::CardDefinition::with_exert_as_it_attacks`].
pub fn self_exerted(event: &GameEvent, _state: &GameState, source: ObjectId) -> bool {
    matches!(event, GameEvent::Exerted { object_id, .. } if *object_id == source)
}

/// "Whenever you cycle a card" (CR 702.29c), typecycling included. "Another
/// card" is the same on a permanent, since the card cycled is in a hand. For
/// "whenever you cycle or discard a card" use
/// [`TriggerCondition::CardDiscarded`]: a card is cycled by discarding it, and
/// the ability triggers once (CR 702.29d). For [`TriggerCondition::Custom`].
pub fn you_cycled(event: &GameEvent, state: &GameState, source: ObjectId) -> bool {
    matches!(event, GameEvent::Cycled { player, .. }
        if state.object_or_lki(source).is_some_and(|o| o.controller == *player))
}

/// "Whenever a player cycles a card". See [`you_cycled`].
pub fn a_player_cycled(event: &GameEvent, _state: &GameState, _source: ObjectId) -> bool {
    matches!(event, GameEvent::Cycled { .. })
}

/// "When you cycle this card" (CR 702.29c). The card was in the hand, so the
/// ability needs `trigger_zones: vec![Zone::Hand(0)]`; it triggers wherever
/// the card went from there. For [`TriggerCondition::Custom`].
pub fn self_cycled(event: &GameEvent, _state: &GameState, source: ObjectId) -> bool {
    matches!(event, GameEvent::Cycled { object_id, .. } if *object_id == source)
}

/// "When this creature enters, if you cast it": matches the source's own entry
/// as a spell that was cast. A token, a copy of a spell, or a card put onto the
/// battlefield was not cast, and does not trigger (CR 603.4). For
/// [`TriggerCondition::Custom`].
pub fn self_entered_by_cast(event: &GameEvent, _state: &GameState, source: ObjectId) -> bool {
    matches!(event, GameEvent::EntersBattlefield { object_id, was_cast: true, .. }
        if *object_id == source)
}

/// "When this creature enters from your hand": matches the source's own entry
/// straight from its controller's hand; a spell that was cast enters from the
/// stack. For [`TriggerCondition::Custom`].
pub fn self_entered_from_your_hand(event: &GameEvent, state: &GameState, source: ObjectId) -> bool {
    matches!(event, GameEvent::EntersBattlefield { object_id, from_zone: Zone::Hand(p), .. }
        if *object_id == source && state.object_or_lki(source).is_some_and(|o| o.controller == *p))
}

/// "Whenever one or more other creatures you control enter, if they entered or
/// were cast from a graveyard": matches each such creature. A spell keeps its
/// origin in the zone change that put it on the stack; a token has none. For
/// [`TriggerCondition::Custom`].
pub fn another_creature_of_yours_entered_from_a_graveyard(
    event: &GameEvent, state: &GameState, source: ObjectId,
) -> bool {
    let &GameEvent::ZoneChange { object_id, from, to: Zone::Battlefield, new_id, .. } = event
        else { return false };
    let origin = if from != Zone::Stack { Some(from) } else {
        state.event_log.iter().rev().find_map(|e| match e {
            GameEvent::ZoneChange { from, to: Zone::Stack, new_id, .. } if *new_id == object_id => Some(*from),
            _ => None,
        })
    };
    matches!(origin, Some(Zone::Graveyard(_)))
        && state.object_or_lki(source).is_some_and(|s| match_filter_from(state, new_id,
            &ObjectFilter::creature().controlled_by(crate::targets::ControllerConstraint::You).excluding_source(),
            source, s.controller))
}

/// "Whenever one or more [filter] attack a player": is `event` the first
/// attack of this declaration by one of [filter] on that player? The ability
/// then triggers once for each player attacked, however many attack them, and
/// [`PendingTrigger::defending_player`] is that player. For a
/// [`TriggerCondition::Custom`].
pub fn first_of_them_to_attack_a_player(
    event: &GameEvent, state: &GameState, source: ObjectId, filter: &ObjectFilter,
) -> bool {
    state.object_or_lki(source).is_some_and(|o|
        first_of_them_to_attack(event, state, source, o.controller, filter, false))
}

/// [`TriggerCondition::PlayerIsAttacked`]: is `event` the first attack of this
/// declaration by one of `by` on that player (or planeswalker)?
fn first_of_them_to_attack(
    event: &GameEvent, state: &GameState, source: ObjectId, you: PlayerId, by: &ObjectFilter, or_planeswalker: bool,
) -> bool {
    use crate::combat::DefendingEntity::{Planeswalker, Player};
    fn attacked<'e>(
        e: &'e GameEvent, or_planeswalker: bool, is_one: impl Fn(ObjectId) -> bool,
    ) -> Option<&'e crate::combat::DefendingEntity> {
        match e {
            GameEvent::CreatureAttacks { attacker, defending } if (matches!(defending, Player(_))
                || or_planeswalker && matches!(defending, Planeswalker(_))) && is_one(*attacker) => Some(defending),
            _ => None,
        }
    }
    let is_one = |id| match_filter_from(state, id, by, source, you);
    let Some(whom) = attacked(event, or_planeswalker, is_one) else { return false };
    let step = state.event_log.iter().rposition(|e| matches!(e, GameEvent::StepBegins { .. })).unwrap_or(0);
    state.event_log[step..].iter().find(|e| attacked(e, or_planeswalker, is_one) == Some(whom)) == Some(event)
}

/// "Whenever one or more creatures you control deal combat damage to one or
/// more players": matches the first such damage of a combat damage step, so
/// the ability triggers once for all of it. For [`TriggerCondition::Custom`].
pub fn creatures_of_yours_dealt_combat_damage_to_players(
    event: &GameEvent, state: &GameState, source: ObjectId,
) -> bool {
    let Some(you) = state.object_or_lki(source).map(|o| o.controller) else { return false };
    let yours = ObjectFilter::creature().controlled_by(crate::targets::ControllerConstraint::You);
    let counts = |e: &GameEvent| matches!(e, GameEvent::DamageDealt {
        source: dealer, target: crate::events::DamageTarget::Player(_), amount: 1.., is_combat: true,
    } if match_filter_from(state, *dealer, &yours, source, you));
    if !counts(event) { return false; }
    let step = state.event_log.iter().rposition(|e| matches!(e, GameEvent::StepBegins { .. })).unwrap_or(0);
    state.event_log[step..].iter().find(|e| counts(e)) == Some(event)
}

/// "Whenever you draw your second card each turn" is
/// `TriggerCondition::Custom(your_nth_draw::<2>)`. It matches the Nth draw
/// itself, so drawing three cards at once triggers it once, and a later draw
/// does not undo it (A1.5ea).
pub fn your_nth_draw<const N: u32>(event: &GameEvent, state: &GameState, source: ObjectId) -> bool {
    crate::script::draw_ordinal(state, event).is_some_and(|(player, n)|
        n == N && state.object_or_lki(source).is_some_and(|o| o.controller == player))
}

/// "Whenever you cast your second spell each turn" is
/// `TriggerCondition::Custom(your_nth_spell::<2>)`. See [`your_nth_draw`].
pub fn your_nth_spell<const N: u32>(event: &GameEvent, state: &GameState, source: ObjectId) -> bool {
    crate::script::spell_ordinal(state, event, &ObjectFilter::default()).is_some_and(|(player, n)|
        n == N && state.object_or_lki(source).is_some_and(|o| o.controller == player))
}

impl TriggerCondition {
    /// "Whenever you attack".
    pub fn you_attack() -> Self {
        Self::PlayerAttacks { player: ControllerConstraint::You, with: ObjectFilter::creature(), at_least: 1 }
    }

    /// "Whenever you attack with [`at_least`] or more [`with`]", and "whenever
    /// one or more [`with`] you control attack".
    pub fn you_attack_with(with: ObjectFilter, at_least: u32) -> Self {
        Self::PlayerAttacks { player: ControllerConstraint::You, with, at_least }
    }

    /// Does `event` match this condition?
    ///
    /// `source` is the triggered-ability's source object (used by the
    /// `Self*` variants and by `TriggerSelf::Source`).
    /// `source_controller` is used to resolve `You`/`Opponent` in the
    /// controller constraint.
    pub fn matches(
        &self,
        event: &GameEvent,
        source: ObjectId,
        source_controller: PlayerId,
        state: &GameState,
    ) -> bool {
        use TriggerCondition::*;
        match self {
            SelfEntersBattlefield => matches!(event,
                GameEvent::EntersBattlefield { object_id, .. } if *object_id == source),

            SelfEntersBattlefieldUntapped => matches!(event,
                GameEvent::EntersBattlefield { object_id, .. }
                    if *object_id == source
                        && state.objects.get(source).is_some_and(|o| !o.is_tapped())),

            SelfDies => matches!(event,
                GameEvent::Dies { object_id } if *object_id == source),

            SelfPutIntoGraveyardFromBattlefield => matches!(event,
                GameEvent::ZoneChange {
                    object_id, from: Zone::Battlefield, to: Zone::Graveyard(_), ..
                } if *object_id == source),

            SelfLeavesBattlefield => matches!(event,
                GameEvent::LeavesBattlefield { object_id, .. } if *object_id == source),

            SelfAttacks => matches!(event,
                GameEvent::CreatureAttacks { attacker, .. } if *attacker == source),

            SelfBecomesTarget { caster } => {
                let GameEvent::BecomesTarget { target, controller, .. } = event
                    else { return false; };
                *target == source
                    && caster.matches(*controller, source_controller)
            }

            SelfBecomesBlocked => matches!(event,
                GameEvent::CreatureBlocked { attacker, .. } if *attacker == source),

            SelfBlocks => matches!(event,
                GameEvent::CreatureBlocks { blocker, .. } if *blocker == source),

            SelfBlocksOrBecomesBlocked => match event {
                GameEvent::CreatureBlocks { blocker, .. } => *blocker == source,
                GameEvent::CreatureBlocked { attacker, .. } => *attacker == source,
                _ => false,
            },

            SelfBecomesBlockedBy { filter } => matches!(event,
                GameEvent::CreatureBlocked { attacker, blockers }
                    if *attacker == source && blockers.iter().any(|b|
                        match_filter_from(state, *b, filter, source, source_controller))),

            SelfBlocksOrBecomesBlockedBy { filter } => match event {
                GameEvent::CreatureBlocks { blocker, attacker } =>
                    *blocker == source
                        && match_filter_from(state, *attacker, filter, source, source_controller),
                GameEvent::CreatureBlocked { attacker, blockers } =>
                    *attacker == source && blockers.iter().any(|b|
                        match_filter_from(state, *b, filter, source, source_controller)),
                _ => false,
            },

            SelfBecomesTapped => matches!(event,
                GameEvent::Tapped { object_id } if *object_id == source),

            BecomesTapped { filter } => {
                let GameEvent::Tapped { object_id } = event
                    else { return false; };
                match_filter_from(state, *object_id, filter, source, source_controller)
            }

            SelfSpecializes => matches!(event,
                GameEvent::Specialized { object_id } if *object_id == source),

            SelfTransforms { to_face } => {
                let GameEvent::Transformed { object_id } = event
                    else { return false; };
                *object_id == source
                    && to_face.is_none_or(|f|
                        state.objects.get(source)
                            .is_some_and(|o| o.visible_face == f))
            }

            PlayerAttacks { player, with, at_least } => {
                let GameEvent::AttacksDeclared { attackers } = event
                    else { return false; };
                let theirs = attackers.iter().filter(|a|
                    state.object_or_lki(a.attacker).is_some_and(|o| player.matches(o.controller, source_controller))
                        && match_filter_from(state, a.attacker, with, source, source_controller)).count();
                theirs >= (*at_least).max(1) as usize
            }

            PlayerIsAttacked { by, or_planeswalker } =>
                first_of_them_to_attack(event, state, source, source_controller, by, *or_planeswalker),

            SelfAttacksAlone => matches!(event,
                GameEvent::AttacksDeclared { attackers }
                    if attackers.len() == 1
                        && attackers[0].attacker == source),

            AttacksAlone { filter } => {
                let GameEvent::AttacksDeclared { attackers } = event
                    else { return false; };
                attackers.len() == 1
                    && match_filter_from(
                        state, attackers[0].attacker, filter,
                        source, source_controller)
            }

            SelfIsDealtDamage { combat_only } => {
                let GameEvent::DamageDealt { target, is_combat, .. } = event
                    else { return false; };
                if *combat_only && !is_combat { return false; }
                matches!(target,
                    crate::events::DamageTarget::Object(id) if *id == source)
            }

            SelfAttacksUnblocked => matches!(event,
                GameEvent::CreatureNotBlocked { attacker } if *attacker == source),

            ZoneChange { filter, from, to } => match event {
                GameEvent::ZoneChange { object_id, from: evf, to: evt, new_id, .. } => {
                    if !evt.same_kind(*to) { return false; }
                    if let Some(f) = from {
                        if !evf.same_kind(*f) { return false; }
                    }
                    // "Whenever another ... enters": an ability that watches
                    // arrivals has its source under the id it arrived with;
                    // the scan drops the one it left with. Compare it here,
                    // or a permanent's own entry counts as another's
                    // (A1.5bp, Mausoleum Wanderer).
                    if filter.exclude_source && *new_id == source { return false; }
                    // CR 603.6a: enters-the-battlefield triggers check the
                    // permanent as it exists on the battlefield (`new_id`, with
                    // its battlefield controller and entered state — A1.5cp).
                    // Non-ETB zone changes (including LTB / dies, CR 603.10a)
                    // inspect the pre-move object (`object_id`).
                    // "This card", seen from the zone it arrives in, is
                    // likewise the source under the id it arrived with.
                    let own_arrival = filter.only_source && *new_id == source;
                    let check_id = if evt.is_battlefield() || own_arrival { *new_id } else { *object_id };
                    match_filter_from(state, check_id, filter, source, source_controller)
                }
                // CR 603.6a — a created token enters the battlefield. It
                // came from no zone, so only a condition that names none
                // sees it; tokens emit no zone change (A1.5bf).
                GameEvent::TokenCreated { object_id, .. }
                    if from.is_none() && to.same_kind(Zone::Battlefield) =>
                    match_filter_from(state, *object_id, filter, source, source_controller),
                _ => false,
            },

            SpellCast { filter, caster } => {
                let GameEvent::SpellCast { object_id, controller, .. } = event
                    else { return false; };
                if !caster.matches(*controller, source_controller) { return false; }
                match filter {
                    None => true,
                    Some(f) => match_filter_from(state, *object_id, f, source, source_controller),
                }
            }

            SpellCastFromZone { filter, caster, from_zone } => {
                let GameEvent::SpellCast { object_id, controller, .. } = event
                    else { return false; };
                if !caster.matches(*controller, source_controller) { return false; }
                // The spell is still on the stack when SpellCast fires; read the
                // zone it was cast from off its entry.
                match state.find_stack_entry(*object_id).map(|e| e.cast_from_zone) {
                    Some(z) if z.same_kind(*from_zone) => {}
                    _ => return false,
                }
                match filter {
                    None => true,
                    Some(f) => match_filter_from(state, *object_id, f, source, source_controller),
                }
            }

            DamageDealt { source_filter, target_filter, combat_only } => {
                let GameEvent::DamageDealt { source: dmg_src, target, is_combat, .. } = event
                    else { return false; };
                if *combat_only && !is_combat { return false; }
                if !source_filter.matches_or_last_known(
                    *dmg_src, state, source, source_controller).unwrap_or(false)
                {
                    return false;
                }
                match target {
                    // What was dealt lethal damage has left by the time the
                    // event is read; it was damaged as what it then was
                    // (A1.5fe).
                    crate::events::DamageTarget::Object(id) => target_filter
                        .matched_when_damaged(*id, state, source, source_controller),
                    crate::events::DamageTarget::Player(p) => target_filter.matches(
                        &crate::targets::TargetChoice::Player(*p),
                        state, source, source_controller),
                }
            }

            StepBegins { step, whose } => {
                let GameEvent::StepBegins { step: ev_step } = event
                    else { return false; };
                if ev_step != step { return false; }
                whose.matches(state.active_player(), source_controller)
            }

            PhaseBegins { phase, whose } => {
                let GameEvent::PhaseBegins { phase: ev_phase } = event
                    else { return false; };
                if ev_phase != phase { return false; }
                whose.matches(state.active_player(), source_controller)
            }

            LifeGained { player } => {
                let GameEvent::LifeGained { player: p, .. } = event
                    else { return false; };
                player.matches(*p, source_controller)
            }

            CounterAdded { on, kind, chapter } => {
                let GameEvent::CounterAdded { object_id, kind: k, before, count } = event
                    else { return false; };
                if let Some(want) = kind {
                    if k != want { return false; }
                }
                if let Some(n) = chapter {
                    if before >= n || before + count < *n { return false; }
                }
                on.matches(*object_id, source, source_controller, state)
            }

            CardDrawn { player } => {
                let GameEvent::DrawCard { player: p, .. } = event
                    else { return false; };
                player.matches(*p, source_controller)
            }

            CardDiscarded { player } => {
                let GameEvent::Discarded { player: p, .. } = event
                    else { return false; };
                player.matches(*p, source_controller)
            }

            DiceRolled { player } => {
                let GameEvent::DieRolled { player: p, .. } = event
                    else { return false; };
                player.matches(*p, source_controller)
            }

            CreatureAttacks { filter } => {
                let GameEvent::CreatureAttacks { attacker, .. } = event
                    else { return false; };
                match_filter_from(state, *attacker, filter, source, source_controller)
            }

            Sacrificed { filter } => {
                let GameEvent::Sacrifice { object_id, .. } = event
                    else { return false; };
                match_filter_from(state, *object_id, filter, source, source_controller)
            }

            AttachedCreatureDoes { condition } => {
                // Re-evaluate the inner condition with the host
                // substituted for the source AND the host's controller
                // substituted for source_controller. CR 303.4: the
                // Aura's ability watches events on the enchanted
                // permanent — so `Self*` object conditions key on the
                // host, and controller-relative conditions ("your
                // upkeep", StepBegins{whose: You}) key on the enchanted
                // creature's controller (host-controller-upkeep triggers
                // like Underworld Dreams-on-a-creature, Sky Swallower).
                //
                // Whichever of the two has left, the link is read as it was
                // (CR 603.10a): a move clears it on the permanent that stays.
                state.hosts_of(source).any(|host| {
                    let host_ctrl = state.object_or_lki(host)
                        .map(|o| o.controller).unwrap_or(source_controller);
                    condition.matches(event, host, host_ctrl, state)
                })
            }

            Custom(f) => f(event, state, source),

            PrintedStatic(_) => false,
        }
    }
}

/// Resolve a `TriggerSelf` against a specific event object.
#[derive(Clone, Debug)]
pub enum TriggerSelf {
    /// The event must be about the triggered ability's own source.
    Source,
    /// Any object matching the filter counts.
    AnyMatching(ObjectFilter),
    /// Any object matching the filter EXCEPT the triggered ability's own
    /// source — MTG's "another" (e.g. "whenever another creature you
    /// control ..."). Excluding the source is not just fidelity: for
    /// triggers whose effect re-creates the watched event on the source
    /// itself (Wildwood Scourge: counter added → add a counter to self),
    /// `AnyMatching` would re-fire forever. `AnotherMatching` breaks that
    /// loop (random-game harness seed 295).
    AnotherMatching(ObjectFilter),
}

impl TriggerSelf {
    pub fn matches(
        &self,
        event_object: ObjectId,
        source: ObjectId,
        source_controller: PlayerId,
        state: &GameState,
    ) -> bool {
        match self {
            TriggerSelf::Source => event_object == source,
            TriggerSelf::AnyMatching(f) =>
                match_filter_from(state, event_object, f, source, source_controller),
            TriggerSelf::AnotherMatching(f) =>
                event_object != source
                    && match_filter_from(state, event_object, f, source, source_controller),
        }
    }
}

/// How often the same `(source, trigger)` can fire per turn / game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerFrequency {
    EachTime,
    /// "This ability triggers only once each turn." It is used up as it
    /// triggers, whatever becomes of it.
    OncePerTurn,
    OncePerGame,
    /// "You may … Do this only once each turn." It triggers every time until
    /// its controller has said yes to the [`crate::effects::Effect::May`] or
    /// [`crate::effects::Effect::OptionalPayment`] in it; one still waiting
    /// then does nothing (CR 603.2h). For an ability the object has itself:
    /// one that another permanent gives it is not counted, and no card
    /// prints one.
    DoOncePerTurn,
}

impl TriggerFrequency {
    /// Can it trigger only so many times, however it turns out?
    pub fn limits_triggering(self) -> bool {
        matches!(self, Self::OncePerTurn | Self::OncePerGame)
    }
}

/// Does the object with `id` pass `filter` for an ability of `source`? One
/// that has left the battlefield is judged as it last existed there, with
/// every effect then on it (CR 603.10a): a creature that had been given
/// flying died with flying, and one that had lost it died without (A1.5fi).
/// A filter that says "another" ([`ObjectFilter::excluding_source`]) rejects
/// the source itself.
fn match_filter_from(
    state: &GameState,
    id: ObjectId,
    filter: &ObjectFilter,
    source: ObjectId,
    source_controller: PlayerId,
) -> bool {
    filter.matches_or_last_known(id, state, source, source_controller).unwrap_or(false)
}

// =============================================================================
// PendingTrigger
// =============================================================================

/// A trigger that has matched an event and is waiting to be put on
/// the stack by the engine (CR 603.3).
#[derive(Clone, Debug)]
pub struct PendingTrigger {
    pub source: ObjectId,
    pub trigger_id: TriggerId,
    pub controller: PlayerId,
    pub trigger_event: GameEvent,
    /// Targets declared as the trigger went on the stack (CR 603.3b).
    /// Empty for non-targeted triggers and for enqueued targeted
    /// triggers that haven't been prompted yet; populated from
    /// [`crate::stack::StackEntry::targets`] at resolution time so
    /// the effect callback can read the chosen targets.
    pub targets: crate::targets::TargetSelection,
    /// For DELAYED triggers: the scheduled effect fn, carried from
    /// [`DelayedTrigger::effect`] through the stack entry to
    /// resolution. Delayed triggers have no registry-backed
    /// `TriggeredAbilityDef` (their `trigger_id` is 0), so without
    /// this snapshot the resolution dispatch found nothing and the
    /// effect SILENTLY VANISHED — every "sacrifice it at end of
    /// turn" / control-revert / next-cast rider no-op'd at
    /// resolution. `None` for registry-backed triggers.
    pub effect_override: Option<EffectFn>,
    /// The ability's intervening-if clause, carried to the stack entry to be
    /// checked again as the ability resolves (CR 603.4; A1.5ea). It was true
    /// when the ability triggered.
    pub intervening_if: Option<InterveningIfFn>,
    /// For a DELAYED trigger scheduled by an ability that found a moved
    /// card (CR 400.7e): the object it acts on, carried apart from
    /// [`Self::source`], which stays the creating ability's source
    /// (CR 603.7e; A1.5bh, A1.5az). `None` otherwise: the delayed
    /// action acts on its source.
    pub affected: Option<crate::objects::ObjectId>,
}

impl PendingTrigger {
    // --- typed event accessors ------------------------------------------
    //
    // These pull structured fields out of `trigger_event` so an effect
    // fn never has to pattern-match `GameEvent` directly. They are the
    // engine-side surface card-gen prompts advertise to model authors
    // (see `arcana-gen::prompt::TRIGGER_PENDING_ACCESSORS`). Each
    // returns `Option<…>` keyed on whether the originating event
    // carries the requested datum.

    /// The `ObjectId` of the creature that just died, if this trigger
    /// fired on [`GameEvent::Dies`] or a [`GameEvent::ZoneChange`]
    /// into any graveyard. For a `SelfDies` trigger this equals
    /// [`Self::source`]; for graveyard-bound `ZoneChange` triggers
    /// (e.g. "whenever a creature dies") it's the moved object.
    pub fn dying_object(&self) -> Option<ObjectId> {
        match &self.trigger_event {
            GameEvent::Dies { object_id } => Some(*object_id),
            GameEvent::ZoneChange { object_id, to: Zone::Graveyard(_), .. } =>
                Some(*object_id),
            _ => None,
        }
    }

    /// Damage amount, if this trigger fired on
    /// [`GameEvent::DamageDealt`].
    pub fn damage_amount(&self) -> Option<u32> {
        match &self.trigger_event {
            GameEvent::DamageDealt { amount, .. } => Some(*amount),
            _ => None,
        }
    }

    /// The total mana spent to cast the spell, if this trigger fired on a
    /// [`GameEvent::SpellCast`] (CR 107.3 — Smoldering Egg's ember counters).
    /// 0 for free casts.
    pub fn mana_spent(&self) -> Option<u32> {
        match &self.trigger_event {
            GameEvent::SpellCast { mana_spent, .. } => Some(*mana_spent),
            _ => None,
        }
    }

    /// The player who was dealt damage, if this trigger fired on a
    /// [`GameEvent::DamageDealt`] whose target is a player.
    pub fn damaged_player(&self) -> Option<PlayerId> {
        match &self.trigger_event {
            GameEvent::DamageDealt {
                target: crate::events::DamageTarget::Player(p), ..
            } => Some(*p),
            _ => None,
        }
    }

    /// The defending player of an attack, if this trigger fired on a
    /// [`GameEvent::CreatureAttacks`] whose defender is a player (not
    /// a planeswalker or battle).
    pub fn defending_player(&self) -> Option<PlayerId> {
        match &self.trigger_event {
            GameEvent::CreatureAttacks {
                defending: crate::combat::DefendingEntity::Player(p), ..
            } => Some(*p),
            _ => None,
        }
    }

    /// The controller of the spell that triggered this ability, if
    /// this trigger fired on [`GameEvent::SpellCast`].
    pub fn triggering_caster(&self) -> Option<PlayerId> {
        match &self.trigger_event {
            GameEvent::SpellCast { controller, .. } => Some(*controller),
            _ => None,
        }
    }

    /// The `ObjectId` of the object that just entered the battlefield,
    /// if this trigger fired on [`GameEvent::EntersBattlefield`] or a
    /// battlefield-bound [`GameEvent::ZoneChange`]. For a
    /// `SelfEntersBattlefield` trigger this equals [`Self::source`];
    /// for filtered ETB `ZoneChange` triggers it's the entering
    /// creature.
    pub fn entering_object(&self) -> Option<ObjectId> {
        match &self.trigger_event {
            GameEvent::EntersBattlefield { object_id, .. } => Some(*object_id),
            // CR 400.7 — the object is re-ided when it changes zones; the entered
            // permanent lives at `new_id`, so effects that act on it (pump,
            // counters, tap…) must use that, NOT the stale pre-move `object_id`.
            GameEvent::ZoneChange { new_id, to: Zone::Battlefield, .. } =>
                Some(*new_id),
            // A created token enters under its own id (A1.5bf).
            GameEvent::TokenCreated { object_id, .. } => Some(*object_id),
            _ => None,
        }
    }

    /// The zone the object entered the battlefield FROM, if this trigger fired
    /// on [`GameEvent::EntersBattlefield`] (or a battlefield-bound
    /// [`GameEvent::ZoneChange`]). Lets "enters from your graveyard" cards
    /// (Archfiend's Vessel) gate their effect: a normally-cast permanent enters
    /// from the STACK, a reanimated one from a graveyard. (Note: a spell CAST
    /// from a graveyard still enters from the stack — distinguishing that needs
    /// the cast-from-zone, not this.)
    pub fn entered_from_zone(&self) -> Option<Zone> {
        match &self.trigger_event {
            GameEvent::EntersBattlefield { from_zone, .. } => Some(*from_zone),
            GameEvent::ZoneChange { from, to: Zone::Battlefield, .. } => Some(*from),
            _ => None,
        }
    }

    /// The attacking creature, if this trigger fired on
    /// [`GameEvent::CreatureAttacks`] — "whenever a creature attacks,
    /// [do something to/with that creature]" (Hissing Iguanar's kin,
    /// attack-tax punishers, pump-the-attacker enchantments). For a
    /// `SelfAttacks` trigger this equals [`Self::source`]; for
    /// filtered `CreatureAttacks { filter }` triggers it's the
    /// creature that satisfied the filter.
    ///
    /// Note "that player" for step/phase triggers ("at the beginning
    /// of each player's upkeep, that player…") is NOT an accessor:
    /// [`GameEvent::StepBegins`] carries no player because steps
    /// always belong to the active player, and an upkeep trigger
    /// resolves during that same upkeep — read
    /// `state.active_player()` in the effect fn.
    pub fn attacking_creature(&self) -> Option<ObjectId> {
        match &self.trigger_event {
            GameEvent::CreatureAttacks { attacker, .. } => Some(*attacker),
            _ => None,
        }
    }

    /// The attackers that match `filter` in the declaration this ability
    /// triggered on ([`TriggerCondition::PlayerAttacks`]): "draw that many
    /// cards", "their total power". One that has left the battlefield still
    /// counts, as it last was there; one that entered attacking does not.
    pub fn declared_attackers(&self, state: &GameState, filter: &ObjectFilter) -> Vec<ObjectId> {
        let GameEvent::AttacksDeclared { attackers } = &self.trigger_event else { return Vec::new() };
        attackers.iter().map(|a| a.attacker)
            .filter(|&id| match_filter_from(state, id, filter, self.source, self.controller)).collect()
    }

    /// The sole declared attacker, if this trigger fired on a
    /// single-attacker [`GameEvent::AttacksDeclared`] — pairs with
    /// [`TriggerCondition::AttacksAlone`] ("whenever a creature you
    /// control attacks alone, [it gets +2/+0 / put a counter on
    /// it]"). For `SelfAttacksAlone` this equals [`Self::source`].
    pub fn lone_attacker(&self) -> Option<ObjectId> {
        match &self.trigger_event {
            GameEvent::AttacksDeclared { attackers }
                if attackers.len() == 1 => Some(attackers[0].attacker),
            _ => None,
        }
    }

    /// The OTHER creature in a block event. For
    /// [`GameEvent::CreatureBlocks`] (this source is the blocker), the
    /// attacker. For [`GameEvent::CreatureBlocked`] (this source is the
    /// attacker), the first declared blocker — multi-blocker phrasings
    /// like "destroy all creatures blocking this" should iterate the
    /// full `blockers` vec instead, but cards saying "that creature"
    /// (Aisling Leprechaun, Tangle Asp, Rock Basilisk) refer to a
    /// single antecedent, so first-blocker is the standard rendering.
    /// Pairs with [`TriggerCondition::SelfBlocksOrBecomesBlocked`].
    pub fn other_combatant(&self) -> Option<ObjectId> {
        match &self.trigger_event {
            GameEvent::CreatureBlocks { attacker, .. } => Some(*attacker),
            GameEvent::CreatureBlocked { blockers, .. } =>
                blockers.first().copied(),
            _ => None,
        }
    }
}

/// Sort `triggers` in-place by APNAP order of their `controller` —
/// active player's triggers first, then each subsequent opponent in
/// turn order (CR 603.3b). Stable within a player's own triggers, so
/// input order is preserved per-player; the player then chooses among
/// them as they go on the stack ([`crate::trigger_order`], which also
/// says why there is no second round for abilities that trigger on
/// another ability triggering).
pub fn sort_by_apnap(
    triggers: &mut [PendingTrigger],
    active_player: PlayerId,
    num_players: u8,
) {
    let order: Vec<PlayerId> = apnap_order(active_player, num_players).collect();
    triggers.sort_by_key(|t|
        order.iter().position(|&p| p == t.controller).unwrap_or(usize::MAX));
}

/// Convenience wrapper: collect fires from a batch of
/// `(source, controller, ability_def)` tuples for a single event.
/// Returns pending triggers already APNAP-sorted.
///
/// This is the registry-independent slice of `check_triggers` — a
/// full engine loop consults the registry for each permanent's
/// abilities and calls this helper.
pub fn collect_triggers_for_event<'a>(
    abilities: impl IntoIterator<Item = (ObjectId, PlayerId, &'a TriggeredAbilityDef)>,
    event: &GameEvent,
    state: &GameState,
    reg: &crate::registry::CardRegistry,
) -> Vec<PendingTrigger> {
    let mut out: Vec<PendingTrigger> = abilities.into_iter()
        .filter_map(|(source, ctrl, def)|
            def.should_fire(event, source, ctrl, state, reg))
        .collect();
    sort_by_apnap(&mut out, state.active_player(), state.num_players());
    out
}

// =============================================================================
// Delayed triggers (CR 603.7)
// =============================================================================

/// A trigger scheduled by a resolving spell or ability — "at the
/// beginning of the next end step, return the exiled card to its
/// owner's hand". When an event matching [`Self::condition`] fires,
/// the trigger is put on the stack like a normal triggered ability
/// and (by default) is removed from `GameState.delayed_triggers`.
///
/// Fields mirror [`TriggeredAbilityDef`] minus the zone/frequency
/// bookkeeping, which doesn't apply to delayed triggers — they
/// disappear after firing.
///
/// **TODO(serialize)**: `effect` and `intervening_if` are bare `fn`
/// pointers, so this struct can't derive serde yet. Same migration
/// plan as `TriggeredAbilityDef`.
#[derive(Clone, Debug)]
pub struct DelayedTrigger {
    pub source: ObjectId,
    pub controller: PlayerId,
    pub condition: TriggerCondition,
    pub intervening_if: Option<InterveningIfFn>,
    pub effect: EffectFn,
    /// Fire once and remove. Rare triggers ("at the beginning of each
    /// end step for the rest of the game") set this `false`.
    pub fire_once: bool,
    /// "…this turn" duration: the trigger lapses (is removed without
    /// firing) at the turn boundary if it hasn't fired. The engine's
    /// turn-start hook retains only non-expiring delayed triggers.
    pub expires_end_of_turn: bool,
    /// "Until your next turn, whenever …" floating windows: the
    /// trigger lapses when this player's turn BEGINS (engine
    /// turn-start hook). Pair with `fire_once: false` for the
    /// repeating form (Don't Move, Tamiyo Meets the Story Circle).
    pub expires_at_turn_of: Option<PlayerId>,
    /// The object the delayed action acts on when it is not its source:
    /// a card the creating ability found after it moved (CR 400.7e),
    /// while [`Self::source`] stays that ability's source (CR 603.7e;
    /// A1.5bh, A1.5az). Copied to [`PendingTrigger::affected`] when it fires.
    pub affected: Option<ObjectId>,
}

impl DelayedTrigger {
    /// A standard one-shot delayed trigger.
    pub fn one_shot(
        source: ObjectId,
        controller: PlayerId,
        condition: TriggerCondition,
        effect: EffectFn,
    ) -> Self {
        Self {
            source, controller, condition, effect,
            intervening_if: None,
            fire_once: true,
            expires_end_of_turn: false,
            expires_at_turn_of: None,
            affected: None,
        }
    }

    /// A REPEATING floating trigger window — "until [player]'s next
    /// turn, whenever [condition], [effect]". Fires every match until
    /// that player's turn begins.
    pub fn repeating_until_turn_of(
        source: ObjectId,
        controller: PlayerId,
        condition: TriggerCondition,
        effect: EffectFn,
        player: PlayerId,
    ) -> Self {
        Self {
            fire_once: false,
            expires_at_turn_of: Some(player),
            ..Self::one_shot(source, controller, condition, effect)
        }
    }

    /// A REPEATING floating window that lapses at end of turn —
    /// "until end of turn, whenever [condition], [effect]".
    pub fn repeating_this_turn(
        source: ObjectId,
        controller: PlayerId,
        condition: TriggerCondition,
        effect: EffectFn,
    ) -> Self {
        Self {
            fire_once: false,
            expires_end_of_turn: true,
            ..Self::one_shot(source, controller, condition, effect)
        }
    }

    /// A one-shot delayed trigger that lapses at end of turn — "when
    /// you next cast a creature spell THIS TURN, …" (CR 603.7e).
    pub fn one_shot_this_turn(
        source: ObjectId,
        controller: PlayerId,
        condition: TriggerCondition,
        effect: EffectFn,
    ) -> Self {
        Self {
            expires_end_of_turn: true,
            ..Self::one_shot(source, controller, condition, effect)
        }
    }
}

// =============================================================================
// GameState integration
// =============================================================================

impl GameState {
    /// Register a delayed trigger. It remains on the state until it
    /// either fires (see [`Self::take_matching_delayed_triggers`]) or
    /// is removed explicitly.
    pub fn register_delayed_trigger(&mut self, trigger: DelayedTrigger) {
        self.delayed_triggers.push(trigger);
    }

    /// Indices of delayed triggers whose condition matches `event`,
    /// in registration (FIFO) order.
    pub fn match_delayed_triggers(
        &self,
        event: &GameEvent,
        reg: &crate::registry::CardRegistry,
    ) -> Vec<usize> {
        self.delayed_triggers.iter().enumerate()
            .filter_map(|(i, t)| {
                if t.condition.matches(event, t.source, t.controller, self) {
                    // Intervening-if runs at both stack-add and resolve;
                    // check it here as the stack-add check.
                    if let Some(f) = t.intervening_if {
                        if !f(self, t.source, t.controller, reg) { return None; }
                    }
                    Some(i)
                } else { None }
            })
            .collect()
    }

    /// Collect delayed triggers matching `event` into `PendingTrigger`s
    /// and remove the ones marked `fire_once` from
    /// `self.delayed_triggers`. Returned triggers are APNAP-sorted.
    pub fn take_matching_delayed_triggers(
        &mut self,
        event: &GameEvent,
        reg: &crate::registry::CardRegistry,
    ) -> Vec<PendingTrigger> {
        let indices = self.match_delayed_triggers(event, reg);
        self.take_matched_delayed_triggers(event, indices)
    }

    /// The second half of [`Self::take_matching_delayed_triggers`], for a
    /// match already made on this state: build the pending triggers of
    /// `indices` (as [`Self::match_delayed_triggers`] returned them for
    /// `event`), APNAP-sort them, and remove the one-shots among them. The
    /// segmented collection (A1.5bx) matches inside a read-only segment and
    /// consumes here, so each delayed trigger's predicates run once, as in
    /// the tag.
    pub fn take_matched_delayed_triggers(
        &mut self,
        event: &GameEvent,
        indices: Vec<usize>,
    ) -> Vec<PendingTrigger> {
        // Build pending triggers first (needs indexed access).
        let mut out: Vec<PendingTrigger> = indices.iter().map(|&i| {
            let t = &self.delayed_triggers[i];
            PendingTrigger {
                source: t.source,
                trigger_id: 0, // delayed triggers have no persistent id
                controller: t.controller,
                trigger_event: event.clone(),
                targets: crate::targets::TargetSelection::new(),
                // Delayed triggers have no registry def to dispatch
                // from at resolution — the fn rides the trigger.
                effect_override: Some(t.effect),
                intervening_if: t.intervening_if,
                affected: t.affected,
            }
        }).collect();
        sort_by_apnap(&mut out, self.active_player(), self.num_players());
        // Remove one-shot ones in reverse so earlier indices stay valid.
        let mut to_remove: Vec<usize> = indices.into_iter()
            .filter(|&i| self.delayed_triggers[i].fire_once)
            .collect();
        to_remove.sort_unstable();
        for i in to_remove.into_iter().rev() {
            self.delayed_triggers.remove(i);
        }
        out
    }

    // --- Frequency bookkeeping -----------------------------------------

    /// Has (`source`, `trigger_id`) still got fires left under
    /// `frequency`? Does not record a fire — use
    /// [`Self::record_trigger_fired`] once the engine takes the trigger
    /// off its queue.
    pub fn trigger_budget_allows(
        &self,
        source: ObjectId,
        trigger_id: TriggerId,
        controller: PlayerId,
        frequency: TriggerFrequency,
    ) -> bool {
        match frequency {
            TriggerFrequency::EachTime => true,
            TriggerFrequency::OncePerTurn => {
                self.triggers_fired_this_turn.get(&(source, trigger_id))
                    .copied().unwrap_or(0) == 0
            }
            TriggerFrequency::OncePerGame => {
                self.triggers_fired_this_game.get(&(source, trigger_id))
                    .copied().unwrap_or(0) == 0
            }
            TriggerFrequency::DoOncePerTurn =>
                !self.done_this_turn.contains(&(source, trigger_id, controller)),
        }
    }

    /// Record that (`source`, `trigger_id`) fired, for frequency
    /// bookkeeping. Called by the engine after pushing the trigger
    /// onto the stack, or removing it for want of a target: either way
    /// it has triggered (CR 603.3d).
    pub fn record_trigger_fired(&mut self, source: ObjectId, trigger_id: TriggerId) {
        *self.triggers_fired_this_turn.entry((source, trigger_id)).or_insert(0) += 1;
        *self.triggers_fired_this_game.entry((source, trigger_id)).or_insert(0) += 1;
    }

    /// Clear the per-turn trigger ledgers. Called by the engine at the
    /// start of each new turn.
    pub fn clear_per_turn_trigger_ledger(&mut self) {
        self.triggers_fired_this_turn.clear();
        self.done_this_turn.clear();
    }
}

// New state fields needed by frequency tracking.
//
// The `GameState` struct itself lives in `state.rs`; the two
// HashMaps are added there. We expose their aliases here so the
// struct field types read naturally in state.rs.
pub type TriggerLedger = HashMap<(ObjectId, TriggerId), u32>;
/// Who has done what a [`TriggerFrequency::DoOncePerTurn`] ability offers.
/// By player: under a new controller the source has not been used (CR 603.2h).
pub type DoneLedger = HashSet<(ObjectId, TriggerId, PlayerId)>;

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::Effect;
    use crate::events::{DamageTarget, MoveCause};
    use crate::objects::{Characteristics, GameObject};
    use crate::turn::{Phase, Step};

    fn creature_chars() -> Characteristics {
        Characteristics {
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(2)),
            toughness: Some(PtValue::Fixed(2)),
            ..Default::default()
        }
    }

    fn put_creature(state: &mut GameState, owner: PlayerId, zone: Zone) -> ObjectId {
        let id = state.allocate_object_id();
        let mut obj = GameObject::new(id, owner, zone, 1, creature_chars());
        obj.controller = owner;
        state.objects.insert(obj);
        id
    }

    /// The limit reaches a card filter inside "you own" wrappers, and leaves a
    /// target that is no card alone.
    #[test]
    fn a_lesser_mana_value_reaches_the_wrapped_card_filter() {
        use crate::targets::{CmcCondition, ControllerConstraint, TargetCount, TargetFilter, TargetRequirement};
        let mut s = GameState::new(2, 0);
        let dying = put_creature(&mut s, 0, Zone::Battlefield);
        s.objects.get_mut(dying).unwrap().characteristics.mana_cost =
            Some(crate::mana::ManaCost::parse("{2}{W}").unwrap());
        let trig = PendingTrigger {
            source: 999, trigger_id: 1, controller: 0, trigger_event: GameEvent::Dies { object_id: dying },
            targets: Default::default(), effect_override: None, intervening_if: None, affected: None,
        };
        let card = || TargetFilter::Card { zone: Zone::Graveyard(0), filter: ObjectFilter::creature() };
        let owned = |f: TargetFilter| f.owned_by(ControllerConstraint::You);
        let mut requirements: Vec<_> = [card(), owned(card()), owned(card().other_than_earlier_targets()), TargetFilter::Creature]
            .map(|filter| TargetRequirement { filter, count: TargetCount::Exactly(1), controller: None }).into();
        lesser_mana_value_than_the_dying(&s, &trig, &mut requirements);
        let limits: Vec<_> = requirements.iter().map(|r| {
            let mut filter = &r.filter;
            while let TargetFilter::OwnedBy { filter: inner, .. }
                | TargetFilter::OtherThan { filter: inner, .. } = filter { filter = inner; }
            match filter { TargetFilter::Card { filter, .. } => filter.cmc_condition, _ => None }
        }).collect();
        assert_eq!(limits, [Some(CmcCondition::Lt(3)), Some(CmcCondition::Lt(3)), Some(CmcCondition::Lt(3)), None]);

        // Each event names its own permanent, and a target permanent is limited too.
        let entered = dying;
        let moved = s.move_object_to_zone(dying, Zone::Graveyard(0), crate::events::MoveCause::StateBasedAction);
        let narrowed = |event: GameEvent, narrow: TriggerTargetsFn| {
            let trig = PendingTrigger { trigger_event: event, ..trig.clone() };
            let mut requirements = vec![TargetRequirement {
                filter: TargetFilter::Permanent(ObjectFilter::creature()), count: TargetCount::Exactly(1), controller: None }];
            narrow(&s, &trig, &mut requirements);
            let TargetFilter::Permanent(f) = &requirements[0].filter else { unreachable!() };
            (f.cmc_condition, f.not_object)
        };
        let (dies, sacrifice, enters) = (|| GameEvent::Dies { object_id: dying },
            || GameEvent::Sacrifice { player: 0, object_id: dying },
            || GameEvent::TokenCreated { object_id: entered, controller: 0 });
        let (three, none) = (Some(CmcCondition::Lt(3)), Some(CmcCondition::Lt(0)));
        assert_eq!(narrowed(dies(), lesser_mana_value_than_the_dying), (three, None));
        assert_eq!(narrowed(dies(), another_of_lesser_mana_value_than_the_dying), (three, moved));
        assert_eq!(narrowed(sacrifice(), lesser_mana_value_than_the_sacrificed), (three, None));
        assert_eq!(narrowed(enters(), lesser_mana_value_than_the_entering), (three, None));
        // An event of another kind names nothing, so nothing qualifies.
        assert_eq!(narrowed(enters(), lesser_mana_value_than_the_dying), (none, None));
    }

    fn no_effect(_: &GameState, _: &PendingTrigger, _: &crate::registry::CardRegistry) -> Vec<Effect> {
        Vec::new()
    }

    fn draw_card_effect(_: &GameState, t: &PendingTrigger, _: &crate::registry::CardRegistry) -> Vec<Effect> {
        vec![Effect::DrawCards { player: t.controller, count: 1 }]
    }

    // --- TriggerCondition::matches ------------------------------------------

    #[test]
    fn filtered_becomes_blocked_conditions_check_the_paired_creature() {
        let mut s = GameState::new(2, 0);
        let me = put_creature(&mut s, 0, Zone::Battlefield);
        // An artifact-creature blocker and a plain-creature blocker.
        let artifact_blocker = {
            let id = s.allocate_object_id();
            let mut chars = creature_chars();
            chars.types = crate::types::TypeLine(
                crate::types::TypeLine::CREATURE | crate::types::TypeLine::ARTIFACT).into();
            let mut obj = GameObject::new(id, 1, Zone::Battlefield, 1, chars);
            obj.controller = 1;
            s.objects.insert(obj);
            id
        };
        let plain_blocker = put_creature(&mut s, 1, Zone::Battlefield);

        let by_artifact = TriggerCondition::SelfBecomesBlockedBy {
            filter: ObjectFilter::new().with_types(
                crate::types::TypeLine::ARTIFACT.into()),
        };
        // Blocked by the plain creature only: no match.
        let ev = GameEvent::CreatureBlocked {
            attacker: me, blockers: vec![plain_blocker] };
        assert!(!by_artifact.matches(&ev, me, 0, &s));
        // Blocked by both — at least one matches: fires.
        let ev = GameEvent::CreatureBlocked {
            attacker: me, blockers: vec![plain_blocker, artifact_blocker] };
        assert!(by_artifact.matches(&ev, me, 0, &s));
        // Someone ELSE blocked by an artifact: not this source.
        let ev = GameEvent::CreatureBlocked {
            attacker: plain_blocker, blockers: vec![artifact_blocker] };
        assert!(!by_artifact.matches(&ev, me, 0, &s));

        // Either-direction form: as a blocker, the ATTACKER is checked.
        let either = TriggerCondition::SelfBlocksOrBecomesBlockedBy {
            filter: ObjectFilter::new().with_types(
                crate::types::TypeLine::ARTIFACT.into()),
        };
        let ev = GameEvent::CreatureBlocks {
            blocker: me, attacker: artifact_blocker };
        assert!(either.matches(&ev, me, 0, &s));
        let ev = GameEvent::CreatureBlocks {
            blocker: me, attacker: plain_blocker };
        assert!(!either.matches(&ev, me, 0, &s));
    }

    #[test]
    fn self_enters_battlefield_matches_on_own_etb() {
        let s = GameState::new(2, 0);
        let src = 42;
        let event = GameEvent::EntersBattlefield {
            object_id: src,
            from_zone: Zone::Hand(0),
            was_cast: true,
        };
        assert!(TriggerCondition::SelfEntersBattlefield.matches(&event, src, 0, &s));
    }

    #[test]
    fn self_enters_battlefield_ignores_other_etb() {
        let s = GameState::new(2, 0);
        let event = GameEvent::EntersBattlefield {
            object_id: 99,
            from_zone: Zone::Hand(0),
            was_cast: false,
        };
        assert!(!TriggerCondition::SelfEntersBattlefield.matches(&event, 42, 0, &s));
    }

    #[test]
    fn self_enters_untapped_matches_only_when_untapped() {
        use crate::objects::{Characteristics, GameObject};
        let mut s = GameState::new(2, 0);
        let chars = Characteristics {
            types: crate::types::TypeLine::LAND.into(),
            ..Default::default()
        };
        let id = s.allocate_object_id();
        s.objects.insert(GameObject::new(id, 0, Zone::Battlefield, 1, chars));
        let event = GameEvent::EntersBattlefield {
            object_id: id, from_zone: Zone::Stack, was_cast: true,
        };
        // Entered untapped → the trigger fires.
        assert!(TriggerCondition::SelfEntersBattlefieldUntapped
            .matches(&event, id, 0, &s),
            "untapped entry fires the trigger");
        // Tap it (as the enters-tapped clause would) → it does not fire.
        s.objects.get_mut(id).unwrap().tap();
        assert!(!TriggerCondition::SelfEntersBattlefieldUntapped
            .matches(&event, id, 0, &s),
            "a tapped entry does not fire the trigger");
    }

    #[test]
    fn self_dies_matches() {
        let s = GameState::new(2, 0);
        let event = GameEvent::Dies { object_id: 1 };
        assert!(TriggerCondition::SelfDies.matches(&event, 1, 0, &s));
        assert!(!TriggerCondition::SelfDies.matches(&event, 2, 0, &s));
    }

    #[test]
    fn attached_creature_does_substitutes_host() {
        // An Aura (id=aura) attached to a creature (id=host). Its
        // AttachedCreatureDoes(SelfDies) fires when the HOST dies, not
        // when the Aura itself dies, and not while unattached.
        let mut s = GameState::new(2, 0);
        let host = put_creature(&mut s, 0, Zone::Battlefield);
        let aura = put_creature(&mut s, 0, Zone::Battlefield); // stand-in object
        let cond = TriggerCondition::AttachedCreatureDoes {
            condition: Box::new(TriggerCondition::SelfDies),
        };

        // Unattached: inert.
        let host_dies = GameEvent::Dies { object_id: host };
        assert!(!cond.matches(&host_dies, aura, 0, &s));

        // Attach the Aura to the host.
        s.objects.get_mut(aura).unwrap().attached_to = Some(host);

        // Host dies → the Aura's trigger fires.
        assert!(cond.matches(&host_dies, aura, 0, &s));
        // The Aura itself dying does NOT fire this trigger.
        let aura_dies = GameEvent::Dies { object_id: aura };
        assert!(!cond.matches(&aura_dies, aura, 0, &s));
    }

    #[test]
    fn self_leaves_battlefield_matches_any_destination() {
        let s = GameState::new(2, 0);
        for dest in [Zone::Graveyard(0), Zone::Exile, Zone::Hand(0)] {
            let ev = GameEvent::LeavesBattlefield { object_id: 7, destination: dest };
            assert!(TriggerCondition::SelfLeavesBattlefield.matches(&ev, 7, 0, &s));
            assert!(!TriggerCondition::SelfLeavesBattlefield.matches(&ev, 8, 0, &s));
        }
        // Does NOT fire on a plain Dies-only consumer's event shape.
        let dies = GameEvent::Dies { object_id: 7 };
        assert!(!TriggerCondition::SelfLeavesBattlefield.matches(&dies, 7, 0, &s));
    }

    #[test]
    fn self_put_into_graveyard_from_battlefield_matches_that_move_only() {
        use crate::events::MoveCause;
        let s = GameState::new(2, 0);
        let cond = TriggerCondition::SelfPutIntoGraveyardFromBattlefield;
        let moved = |from, to| GameEvent::ZoneChange {
            object_id: 7, from, to, new_id: 9, cause: MoveCause::StateBasedAction,
        };
        for owner in 0..2 {
            let ev = moved(Zone::Battlefield, Zone::Graveyard(owner));
            assert!(cond.matches(&ev, 7, 0, &s));
            assert!(!cond.matches(&ev, 8, 0, &s), "another permanent's move");
            assert!(!cond.matches(&ev, 9, 0, &s), "the card it became watches nothing");
        }
        for to in [Zone::Exile, Zone::Hand(0), Zone::Library(0)] {
            assert!(!cond.matches(&moved(Zone::Battlefield, to), 7, 0, &s), "{to:?}");
        }
        for from in [Zone::Hand(0), Zone::Library(0), Zone::Stack] {
            assert!(!cond.matches(&moved(from, Zone::Graveyard(0)), 7, 0, &s), "{from:?}");
        }
        // The same move's other events: a death and a departure are announced
        // beside it, and the ability triggers once.
        assert!(!cond.matches(&GameEvent::Dies { object_id: 7 }, 7, 0, &s));
        assert!(!cond.matches(&GameEvent::LeavesBattlefield {
            object_id: 7, destination: Zone::Graveyard(0) }, 7, 0, &s));
        assert!(!cond.matches(&GameEvent::PutIntoGraveyard { object_id: 7, from: Zone::Battlefield }, 7, 0, &s));
        // On an Aura it is the enchanted permanent's move.
        let host = TriggerCondition::AttachedCreatureDoes { condition: Box::new(cond) };
        assert!(!host.matches(&moved(Zone::Battlefield, Zone::Graveyard(0)), 7, 0, &s), "attached to nothing");
    }

    #[test]
    fn attached_creature_does_keys_step_on_host_controller() {
        // "At the beginning of enchanted creature's controller's upkeep"
        // — AttachedCreatureDoes(StepBegins{Upkeep, You}) must fire on
        // the HOST's controller's upkeep, not the aura controller's.
        use crate::turn::Step;
        use crate::targets::ControllerConstraint;
        let mut s = GameState::new(2, 0);
        let host = put_creature(&mut s, 1, Zone::Battlefield); // controlled by player 1
        let aura = put_creature(&mut s, 0, Zone::Battlefield);  // aura controlled by player 0
        s.objects.get_mut(aura).unwrap().attached_to = Some(host);
        let cond = TriggerCondition::AttachedCreatureDoes {
            condition: Box::new(TriggerCondition::StepBegins {
                step: Step::Upkeep, whose: ControllerConstraint::You,
            }),
        };
        let ev = GameEvent::StepBegins { step: Step::Upkeep };

        // Host's controller (1) is the active player → fires.
        s.turn.active_player = 1;
        assert!(cond.matches(&ev, aura, 0, &s), "fires on enchanted creature's controller's upkeep");
        // Aura controller (0) is active → does NOT fire.
        s.turn.active_player = 0;
        assert!(!cond.matches(&ev, aura, 0, &s), "not on the aura controller's upkeep");
    }

    #[test]
    fn self_becomes_blocked_matches() {
        let s = GameState::new(2, 0);
        let ev = GameEvent::CreatureBlocked { attacker: 7, blockers: vec![8, 9] };
        assert!(TriggerCondition::SelfBecomesBlocked.matches(&ev, 7, 0, &s));
        assert!(!TriggerCondition::SelfBecomesBlocked.matches(&ev, 8, 0, &s));
    }

    #[test]
    fn self_blocks_matches() {
        let s = GameState::new(2, 0);
        let ev = GameEvent::CreatureBlocks { blocker: 8, attacker: 7 };
        assert!(TriggerCondition::SelfBlocks.matches(&ev, 8, 0, &s));
        // Source is the attacker, not the blocker — doesn't fire.
        assert!(!TriggerCondition::SelfBlocks.matches(&ev, 7, 0, &s));
    }

    #[test]
    fn self_blocks_or_becomes_blocked_matches_either_side() {
        let s = GameState::new(2, 0);
        // We are blocking — source is the blocker.
        let ev = GameEvent::CreatureBlocks { blocker: 8, attacker: 7 };
        assert!(TriggerCondition::SelfBlocksOrBecomesBlocked
            .matches(&ev, 8, 0, &s));
        // We are blocked — source is the attacker.
        let ev = GameEvent::CreatureBlocked { attacker: 7, blockers: vec![8] };
        assert!(TriggerCondition::SelfBlocksOrBecomesBlocked
            .matches(&ev, 7, 0, &s));
        // We are not in the event at all.
        assert!(!TriggerCondition::SelfBlocksOrBecomesBlocked
            .matches(&ev, 99, 0, &s));
    }

    #[test]
    fn other_combatant_accessor_returns_partner() {
        // Blocking side: partner is the attacker.
        let trig = PendingTrigger {
            source: 8, trigger_id: 0, controller: 0,
            trigger_event: GameEvent::CreatureBlocks {
                blocker: 8, attacker: 7,
            },
            targets: crate::targets::TargetSelection::new(),
            effect_override: None,
            intervening_if: None,
            affected: None,
        };
        assert_eq!(trig.other_combatant(), Some(7));

        // Blocked side: partner is the first blocker.
        let trig = PendingTrigger {
            source: 7, trigger_id: 0, controller: 0,
            trigger_event: GameEvent::CreatureBlocked {
                attacker: 7, blockers: vec![8, 9, 10],
            },
            targets: crate::targets::TargetSelection::new(),
            effect_override: None,
            intervening_if: None,
            affected: None,
        };
        assert_eq!(trig.other_combatant(), Some(8));

        // Non-block event: None.
        let trig = PendingTrigger {
            source: 1, trigger_id: 0, controller: 0,
            trigger_event: GameEvent::Dies { object_id: 1 },
            targets: crate::targets::TargetSelection::new(),
            effect_override: None,
            intervening_if: None,
            affected: None,
        };
        assert_eq!(trig.other_combatant(), None);
    }

    #[test]
    fn attacking_creature_accessor_returns_attacker() {
        let trig = PendingTrigger {
            source: 3, trigger_id: 0, controller: 0,
            trigger_event: GameEvent::CreatureAttacks {
                attacker: 7,
                defending: crate::combat::DefendingEntity::Player(1),
            },
            targets: crate::targets::TargetSelection::new(),
            effect_override: None,
            intervening_if: None,
            affected: None,
        };
        assert_eq!(trig.attacking_creature(), Some(7));

        // Non-attack event: None.
        let trig = PendingTrigger {
            source: 3, trigger_id: 0, controller: 0,
            trigger_event: GameEvent::Dies { object_id: 7 },
            targets: crate::targets::TargetSelection::new(),
            effect_override: None,
            intervening_if: None,
            affected: None,
        };
        assert_eq!(trig.attacking_creature(), None);
    }

    #[test]
    fn self_becomes_tapped_matches() {
        let s = GameState::new(2, 0);
        let ev = GameEvent::Tapped { object_id: 42 };
        assert!(TriggerCondition::SelfBecomesTapped.matches(&ev, 42, 0, &s));
        assert!(!TriggerCondition::SelfBecomesTapped.matches(&ev, 7, 0, &s));
    }

    #[test]
    fn self_transforms_face_gate_reads_live_state() {
        let mut s = GameState::new(2, 0);
        let wolf = put_creature(&mut s, 0, Zone::Battlefield);
        // Object just transformed and is now showing the back face.
        s.objects.get_mut(wolf).unwrap().visible_face = 1;
        let ev = GameEvent::Transformed { object_id: wolf };

        let any_dir = TriggerCondition::SelfTransforms { to_face: None };
        assert!( any_dir.matches(&ev, wolf, 0, &s));
        assert!(!any_dir.matches(&ev, 999, 0, &s));
        let into_back = TriggerCondition::SelfTransforms { to_face: Some(1) };
        assert!(into_back.matches(&ev, wolf, 0, &s));
        let into_front = TriggerCondition::SelfTransforms { to_face: Some(0) };
        assert!(!into_front.matches(&ev, wolf, 0, &s));
    }

    #[test]
    fn filtered_attacks_alone_checks_the_sole_attacker() {
        use crate::combat::{AttackerDeclaration, DefendingEntity};
        let mut s = GameState::new(2, 0);
        let mine = put_creature(&mut s, 0, Zone::Battlefield);
        let theirs = put_creature(&mut s, 1, Zone::Battlefield);
        let cond = TriggerCondition::AttacksAlone {
            filter: ObjectFilter::creature()
                .controlled_by(ControllerConstraint::You),
        };
        // My creature attacks alone: fires (source 99 is a watcher).
        let ev = GameEvent::AttacksDeclared { attackers: vec![
            AttackerDeclaration { attacker: mine, defending: DefendingEntity::Player(1) },
        ]};
        assert!(cond.matches(&ev, 99, 0, &s));
        // Accessor reads the sole attacker.
        let trig = PendingTrigger {
            source: 99, trigger_id: 0, controller: 0,
            trigger_event: ev, targets: crate::targets::TargetSelection::new(),
            effect_override: None,
            intervening_if: None,
            affected: None,
        };
        assert_eq!(trig.lone_attacker(), Some(mine));
        // Opponent's creature attacking alone: filter rejects.
        let ev = GameEvent::AttacksDeclared { attackers: vec![
            AttackerDeclaration { attacker: theirs, defending: DefendingEntity::Player(0) },
        ]};
        assert!(!cond.matches(&ev, 99, 0, &s));
        // Two attackers: not alone.
        let ev = GameEvent::AttacksDeclared { attackers: vec![
            AttackerDeclaration { attacker: mine, defending: DefendingEntity::Player(1) },
            AttackerDeclaration { attacker: theirs, defending: DefendingEntity::Player(1) },
        ]};
        assert!(!cond.matches(&ev, 99, 0, &s));
    }

    /// CR 508.3d: one match for the whole declaration, by who attacks, how
    /// many match and what they are.
    #[test]
    fn player_attacks_counts_the_declared_attackers() {
        use crate::combat::{AttackerDeclaration, DefendingEntity};
        let mut s = GameState::new(2, 0);
        let mine = [0, 1].map(|_| put_creature(&mut s, 0, Zone::Battlefield));
        let theirs = put_creature(&mut s, 1, Zone::Battlefield);
        let declared = |ids: &[ObjectId]| GameEvent::AttacksDeclared { attackers: ids.iter()
            .map(|&attacker| AttackerDeclaration { attacker, defending: DefendingEntity::Player(1) }).collect() };
        let attacks = |player, at_least| TriggerCondition::PlayerAttacks { player, with: ObjectFilter::creature(), at_least };
        // Source 99 watches for player 0.
        for (cond, one, two, enemy) in [
            (TriggerCondition::you_attack(), true, true, false),
            (attacks(ControllerConstraint::You, 2), false, true, false),
            (attacks(ControllerConstraint::Opponent, 1), false, false, true),
            (attacks(ControllerConstraint::Any, 1), true, true, true),
            (TriggerCondition::PlayerAttacks { player: ControllerConstraint::You,
                with: ObjectFilter { not_object: Some(mine[0]), ..ObjectFilter::creature() }, at_least: 1 }, false, true, false),
        ] {
            for (ids, expected) in [(&mine[..1], one), (&mine[..], two), (&[theirs][..], enemy), (&[][..], false)] {
                assert_eq!(cond.matches(&declared(ids), 99, 0, &s), expected, "{cond:?} of {ids:?}");
            }
        }
        // Not the events of the single attackers, which come with it.
        let one = GameEvent::CreatureAttacks { attacker: mine[0], defending: DefendingEntity::Player(1) };
        assert!(!TriggerCondition::you_attack().matches(&one, 99, 0, &s));
    }

    /// CR 508.3e: once for each player attacked, by the first of the creatures
    /// asked for that attacks them; planeswalkers only where the card says so.
    #[test]
    fn player_is_attacked_matches_the_first_attack_on_each() {
        use crate::combat::DefendingEntity::{self, Battle, Planeswalker, Player};
        let mut s = GameState::new(3, 0);
        let mine = [0; 3].map(|_| put_creature(&mut s, 0, Zone::Battlefield));
        let attack = |attacker, defending: DefendingEntity| GameEvent::CreatureAttacks { attacker, defending };
        let not_the_first = ObjectFilter { not_object: Some(mine[0]), ..ObjectFilter::creature() };
        let theirs = ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent);
        // An attack in the last combat says nothing about this one.
        s.event_log.push(attack(mine[1], Player(1)));
        s.event_log.push(GameEvent::StepBegins { step: Step::DeclareAttackers });
        for (whom, any, others, or_planeswalker) in [
            ([Player(1), Player(1), Player(2)], [true, false, true], [false, true, true], [true, false, true]),
            ([Player(1), Planeswalker(50), Player(1)], [true, false, false], [false, false, true], [true, true, false]),
            ([Planeswalker(50), Planeswalker(50), Planeswalker(51)], [false; 3], [false; 3], [true, false, true]),
            ([Battle(60), Player(2), Player(2)], [false, true, false], [false, true, false], [false, true, false]),
        ] {
            let mut s = s.clone();
            let events: Vec<_> = mine.into_iter().zip(whom.clone()).map(|(id, w)| attack(id, w)).collect();
            for e in &events { s.event_log.push(e.clone()); }
            for (by, pw, expected) in [(ObjectFilter::creature(), false, any), (not_the_first.clone(), false, others),
                (ObjectFilter::creature(), true, or_planeswalker), (theirs.clone(), true, [false; 3])] {
                let cond = TriggerCondition::PlayerIsAttacked { by, or_planeswalker: pw };
                let matched: Vec<_> = events.iter().map(|e| cond.matches(e, 99, 0, &s)).collect();
                assert_eq!(matched, expected, "{whom:?}, {pw}");
            }
        }
    }

    #[test]
    fn self_attacks_alone_requires_a_sole_attacker() {
        use crate::combat::{AttackerDeclaration, DefendingEntity};
        let s = GameState::new(2, 0);
        let solo = GameEvent::AttacksDeclared { attackers: vec![
            AttackerDeclaration { attacker: 7, defending: DefendingEntity::Player(1) },
        ]};
        assert!( TriggerCondition::SelfAttacksAlone.matches(&solo, 7, 0, &s));
        assert!(!TriggerCondition::SelfAttacksAlone.matches(&solo, 8, 0, &s));
        let pair = GameEvent::AttacksDeclared { attackers: vec![
            AttackerDeclaration { attacker: 7, defending: DefendingEntity::Player(1) },
            AttackerDeclaration { attacker: 8, defending: DefendingEntity::Player(1) },
        ]};
        assert!(!TriggerCondition::SelfAttacksAlone.matches(&pair, 7, 0, &s));
    }

    #[test]
    fn becomes_tapped_filter_checks_the_tapped_object() {
        let mut s = GameState::new(2, 0);
        let my_creature = put_creature(&mut s, 0, Zone::Battlefield);
        let opp_creature = put_creature(&mut s, 1, Zone::Battlefield);

        // "Whenever a creature an opponent controls becomes tapped"
        // (source controlled by player 0).
        let cond = TriggerCondition::BecomesTapped {
            filter: ObjectFilter::creature()
                .controlled_by(ControllerConstraint::Opponent),
        };
        let ev = GameEvent::Tapped { object_id: opp_creature };
        assert!(cond.matches(&ev, 99, 0, &s));
        let ev = GameEvent::Tapped { object_id: my_creature };
        assert!(!cond.matches(&ev, 99, 0, &s));
        // Non-tap event: no match.
        let ev = GameEvent::Dies { object_id: opp_creature };
        assert!(!cond.matches(&ev, 99, 0, &s));
    }

    #[test]
    fn self_is_dealt_damage_combat_only_flag() {
        let s = GameState::new(2, 0);
        let combat = GameEvent::DamageDealt {
            source: 1,
            target: crate::events::DamageTarget::Object(42),
            amount: 3,
            is_combat: true,
        };
        let noncombat = GameEvent::DamageDealt {
            source: 1,
            target: crate::events::DamageTarget::Object(42),
            amount: 3,
            is_combat: false,
        };
        // combat_only=false accepts both.
        let any = TriggerCondition::SelfIsDealtDamage { combat_only: false };
        assert!(any.matches(&combat, 42, 0, &s));
        assert!(any.matches(&noncombat, 42, 0, &s));
        // combat_only=true accepts only combat damage.
        let only = TriggerCondition::SelfIsDealtDamage { combat_only: true };
        assert!(only.matches(&combat, 42, 0, &s));
        assert!(!only.matches(&noncombat, 42, 0, &s));
        // Damage to a different object isn't us.
        assert!(!any.matches(&combat, 7, 0, &s));
        // Damage to a player isn't us.
        let to_player = GameEvent::DamageDealt {
            source: 1,
            target: crate::events::DamageTarget::Player(0),
            amount: 3,
            is_combat: true,
        };
        assert!(!any.matches(&to_player, 42, 0, &s));
    }

    #[test]
    fn self_attacks_unblocked_matches() {
        let s = GameState::new(2, 0);
        let ev = GameEvent::CreatureNotBlocked { attacker: 7 };
        assert!(TriggerCondition::SelfAttacksUnblocked.matches(&ev, 7, 0, &s));
        assert!(!TriggerCondition::SelfAttacksUnblocked.matches(&ev, 8, 0, &s));
        // A BLOCKED-creature event must NOT match unblocked.
        let blocked = GameEvent::CreatureBlocked { attacker: 7, blockers: vec![8] };
        assert!(!TriggerCondition::SelfAttacksUnblocked.matches(&blocked, 7, 0, &s));
    }

    #[test]
    fn zone_change_from_to_filter() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Graveyard(0));
        let event = GameEvent::ZoneChange {
            object_id: c,
            from: Zone::Battlefield,
            to: Zone::Graveyard(0),
            new_id: c,
            cause: MoveCause::StateBasedAction,
        };
        let cond = TriggerCondition::ZoneChange {
            filter: ObjectFilter::creature(),
            from: Some(Zone::Battlefield),
            to: Zone::Graveyard(0),
        };
        assert!(cond.matches(&event, 999, 0, &s));

        // Wrong `to`.
        let cond = TriggerCondition::ZoneChange {
            filter: ObjectFilter::creature(),
            from: Some(Zone::Battlefield),
            to: Zone::Exile,
        };
        assert!(!cond.matches(&event, 999, 0, &s));
    }

    /// A created token enters the battlefield: a condition that names no
    /// `from` zone sees it, one that names a zone doesn't, and the
    /// trigger's entering object is the token (A1.5bf).
    #[test]
    fn zone_change_to_battlefield_sees_a_created_token() {
        let mut s = GameState::new(2, 0);
        let t = put_creature(&mut s, 0, Zone::Battlefield);
        let event = GameEvent::TokenCreated { object_id: t, controller: 0 };
        let enters = TriggerCondition::ZoneChange {
            filter: ObjectFilter::creature(),
            from: None,
            to: Zone::Battlefield,
        };
        assert!(enters.matches(&event, 999, 0, &s));
        let from_graveyard = TriggerCondition::ZoneChange {
            filter: ObjectFilter::creature(),
            from: Some(Zone::Graveyard(0)),
            to: Zone::Battlefield,
        };
        assert!(!from_graveyard.matches(&event, 999, 0, &s));
        let dies = TriggerCondition::ZoneChange {
            filter: ObjectFilter::creature(),
            from: None,
            to: Zone::Graveyard(0),
        };
        assert!(!dies.matches(&event, 999, 0, &s));
        let pending = PendingTrigger {
            source: 999,
            trigger_id: 1,
            controller: 0,
            trigger_event: event,
            targets: Default::default(),
            effect_override: None,
            intervening_if: None,
            affected: None,
        };
        assert_eq!(pending.entering_object(), Some(t));
    }

    #[test]
    fn zone_change_graveyard_to_any_owner() {
        // Filter "into any graveyard" → `to: Graveyard(arbitrary)` uses
        // `same_kind` semantics.
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 1, Zone::Graveyard(1));
        let event = GameEvent::ZoneChange {
            object_id: c,
            from: Zone::Battlefield,
            to: Zone::Graveyard(1),
            new_id: c,
            cause: MoveCause::StateBasedAction,
        };
        let cond = TriggerCondition::ZoneChange {
            filter: ObjectFilter::creature(),
            from: None,
            to: Zone::Graveyard(0),   // player id doesn't matter post same_kind
        };
        assert!(cond.matches(&event, 999, 0, &s));
    }

    #[test]
    fn spell_cast_from_zone_matches_origin() {
        use crate::targets::ControllerConstraint;
        let mut s = GameState::new(2, 0);
        // A spell on the stack, cast from exile (foretell / impulse).
        let mut entry = crate::stack::StackEntry::new_spell(
            5, 0, 0, crate::objects::Characteristics::default(),
            crate::targets::TargetSelection::new(), vec![], None);
        entry.cast_from_zone = Zone::Exile;
        s.push_stack_entry(entry);
        let event = GameEvent::SpellCast {
            object_id: 5, card_id: 0, controller: 0,
            targets: crate::targets::TargetSelection::new(), mana_spent: 0 };

        let from_exile = TriggerCondition::SpellCastFromZone {
            filter: None, caster: ControllerConstraint::You, from_zone: Zone::Exile };
        let from_gy = TriggerCondition::SpellCastFromZone {
            filter: None, caster: ControllerConstraint::You,
            from_zone: Zone::Graveyard(0) };
        // source_controller 0 = "you"; the spell's controller is 0.
        assert!( from_exile.matches(&event, 999, 0, &s), "cast from exile matches");
        assert!(!from_gy.matches(&event, 999, 0, &s), "exile != graveyard");
        // Opponent-cast: caster constraint You fails for source_controller 1.
        assert!(!from_exile.matches(&event, 999, 1, &s), "opponent's cast, You-gated");
    }

    #[test]
    fn spell_cast_caster_constraint() {
        let s = GameState::new(2, 0);
        let event = GameEvent::SpellCast {
            object_id: 5,
            card_id: 10,
            controller: 1,
            targets: crate::targets::TargetSelection::new(),
            mana_spent: 0,
        };
        // "Whenever your opponent casts a spell" — source_controller = 0
        let cond = TriggerCondition::SpellCast {
            filter: None,
            caster: ControllerConstraint::Opponent,
        };
        assert!(cond.matches(&event, 999, /*src_ctrl=*/ 0, &s));
        assert!(!cond.matches(&event, 999, /*src_ctrl=*/ 1, &s));
    }

    #[test]
    fn damage_dealt_combat_only() {
        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, Zone::Battlefield);
        let combat_event = GameEvent::DamageDealt {
            source: src, target: DamageTarget::Player(1), amount: 3, is_combat: true,
        };
        let non_combat_event = GameEvent::DamageDealt {
            source: src, target: DamageTarget::Player(1), amount: 3, is_combat: false,
        };
        let cond = TriggerCondition::DamageDealt {
            source_filter: ObjectFilter::default(),
            target_filter: TargetFilter::Player,
            combat_only: true,
        };
        assert!(cond.matches(&combat_event, 0, 0, &s));
        assert!(!cond.matches(&non_combat_event, 0, 0, &s));
    }

    /// "Whenever this creature deals damage" is the damage of the ability's
    /// own permanent: not another creature's, not another copy's, and still
    /// its own once it has left (A1.5is).
    #[test]
    fn this_object_is_the_source_of_the_ability_and_no_other() {
        let mut s = GameState::new(2, 0);
        let me = put_creature(&mut s, 0, Zone::Battlefield);
        let twin = put_creature(&mut s, 0, Zone::Battlefield); // same card, same controller
        let dealt_by = |source| GameEvent::DamageDealt {
            source, target: DamageTarget::Player(1), amount: 2, is_combat: true,
        };
        let cond = TriggerCondition::DamageDealt {
            source_filter: ObjectFilter::this_object(),
            target_filter: TargetFilter::Player,
            combat_only: true,
        };
        assert!(cond.matches(&dealt_by(me), me, 0, &s));
        assert!(!cond.matches(&dealt_by(twin), me, 0, &s), "another copy dealt it");
        assert!(cond.matches(&dealt_by(twin), twin, 0, &s));
        // An empty filter is "a source", which is what the cards had.
        let any = TriggerCondition::DamageDealt {
            source_filter: ObjectFilter::default(),
            target_filter: TargetFilter::Player,
            combat_only: true,
        };
        assert!(any.matches(&dealt_by(twin), me, 0, &s));

        // It dealt the damage and died with it: the event and the ability
        // both know it by the id it had.
        let event = dealt_by(me);
        s.move_object_to_zone(me, Zone::Graveyard(0), crate::events::MoveCause::StateBasedAction);
        assert!(s.objects.get(me).is_none() && s.lki(me).is_some());
        assert!(cond.matches(&event, me, 0, &s), "its own damage, after it left");
        assert!(!cond.matches(&event, twin, 0, &s));
    }

    /// Under the attached-creature wrapper the source is the host, so the
    /// same filter reads "equipped creature" (A1.5is).
    #[test]
    fn this_object_under_the_attachment_wrapper_is_the_host() {
        let mut s = GameState::new(2, 0);
        let host = put_creature(&mut s, 0, Zone::Battlefield);
        let other = put_creature(&mut s, 0, Zone::Battlefield);
        let equipment = put_creature(&mut s, 0, Zone::Battlefield); // stand-in object
        s.objects.get_mut(equipment).unwrap().attached_to = Some(host);
        let dealt_by = |source| GameEvent::DamageDealt {
            source, target: DamageTarget::Player(1), amount: 2, is_combat: true,
        };
        let cond = TriggerCondition::AttachedCreatureDoes {
            condition: Box::new(TriggerCondition::DamageDealt {
                source_filter: ObjectFilter::this_object(),
                target_filter: TargetFilter::Player,
                combat_only: true,
            }),
        };
        assert!(cond.matches(&dealt_by(host), equipment, 0, &s));
        assert!(!cond.matches(&dealt_by(other), equipment, 0, &s), "not the equipped creature");
        assert!(!cond.matches(&dealt_by(equipment), equipment, 0, &s));
    }

    /// A card that watches for its own arrival from the zone it arrives in
    /// is the source under the id it arrived with.
    #[test]
    fn this_object_sees_its_own_arrival_off_the_battlefield() {
        let mut s = GameState::new(2, 0);
        let card = put_creature(&mut s, 0, Zone::Graveyard(0));
        let other = put_creature(&mut s, 0, Zone::Graveyard(0));
        let cond = TriggerCondition::ZoneChange {
            filter: ObjectFilter::this_object(), from: None, to: Zone::Graveyard(0),
        };
        let arrived = |new_id| GameEvent::ZoneChange {
            object_id: 9_000, from: Zone::Library(0), to: Zone::Graveyard(0), new_id,
            cause: crate::events::MoveCause::SpellResolution,
        };
        assert!(cond.matches(&arrived(card), card, 0, &s));
        assert!(!cond.matches(&arrived(other), card, 0, &s));
    }

    #[test]
    fn step_begins_with_whose_constraint() {
        let s = GameState::new(2, 0);
        let event = GameEvent::StepBegins { step: Step::Upkeep };
        // "At the beginning of your upkeep" when I control the source
        // and the active player is me.
        let cond = TriggerCondition::StepBegins {
            step: Step::Upkeep,
            whose: ControllerConstraint::You,
        };
        assert!(cond.matches(&event, 0, /*my id=*/ 0, &s));
        assert!(!cond.matches(&event, 0, /*I'm not active=*/ 1, &s));
    }

    #[test]
    fn phase_begins_matches() {
        let s = GameState::new(2, 0);
        let event = GameEvent::PhaseBegins { phase: Phase::Ending };
        let cond = TriggerCondition::PhaseBegins {
            phase: Phase::Ending,
            whose: ControllerConstraint::Any,
        };
        assert!(cond.matches(&event, 0, 0, &s));
    }

    #[test]
    fn life_gained_whose_constraint() {
        let s = GameState::new(2, 0);
        let event = GameEvent::LifeGained { player: 0, amount: 2 };
        let cond = TriggerCondition::LifeGained {
            player: ControllerConstraint::You,
        };
        assert!(cond.matches(&event, 0, 0, &s));
        assert!(!cond.matches(&event, 0, 1, &s));
    }

    #[test]
    fn dice_rolled_whose_constraint() {
        let s = GameState::new(2, 0);
        let event = GameEvent::DieRolled { player: 0, sides: 20, result: 17 };
        let yours = TriggerCondition::DiceRolled { player: ControllerConstraint::You };
        // Fires for the roller, not for the other player's perspective.
        assert!(yours.matches(&event, 0, 0, &s));
        assert!(!yours.matches(&event, 0, 1, &s));
        // Any-roller form fires regardless of whose controller.
        let any = TriggerCondition::DiceRolled { player: ControllerConstraint::Any };
        assert!(any.matches(&event, 0, 1, &s));
        // A non-DieRolled event never matches.
        let other = GameEvent::CoinFlipped { player: 0, won: true };
        assert!(!yours.matches(&other, 0, 0, &s));
    }

    #[test]
    fn counter_added_on_source() {
        let s = GameState::new(2, 0);
        let event = GameEvent::CounterAdded {
            object_id: 42, kind: CounterKind::PlusOnePlusOne, before: 0, count: 1,
        };
        let cond = TriggerCondition::CounterAdded {
            on: TriggerSelf::Source,
            kind: Some(CounterKind::PlusOnePlusOne),
            chapter: None,
        };
        assert!(cond.matches(&event, 42, 0, &s));
        assert!(!cond.matches(&event, 99, 0, &s));
    }

    #[test]
    fn counter_added_kind_filter() {
        let s = GameState::new(2, 0);
        let event = GameEvent::CounterAdded {
            object_id: 42, kind: CounterKind::Loyalty, before: 0, count: 1,
        };
        let cond = TriggerCondition::CounterAdded {
            on: TriggerSelf::Source,
            kind: Some(CounterKind::PlusOnePlusOne),
            chapter: None,
        };
        assert!(!cond.matches(&event, 42, 0, &s));
    }

    /// CR 715.2b: chapter N triggers when lore counters take the Saga from
    /// fewer than N to at least N. Real counters are put on a real object
    /// here: an event made up with a count of N was matched by a check for
    /// `count == N`, and no counter put on a Saga in play ever was (A1.5lf).
    #[test]
    fn a_chapter_triggers_as_its_counter_is_reached() {
        let mut s = GameState::new(2, 0);
        let saga = s.allocate_object_id();
        s.objects.insert(crate::objects::GameObject::new(
            saga, 0, Zone::Battlefield, 0, Default::default()));
        let mut put = |kind: CounterKind, count: u32, remove: u32| -> Vec<u32> {
            s.objects.get_mut(saga).unwrap().remove_counters(kind, remove);
            s.place_counters(crate::replacement::CounterTarget::Object(saga), kind, count);
            let event = s.event_log.last().unwrap();
            (1..=5).filter(|n| TriggerCondition::CounterAdded {
                on: TriggerSelf::Source, kind: Some(CounterKind::Lore), chapter: Some(*n),
            }.matches(event, saga, 0, &s)).collect()
        };
        assert_eq!(put(CounterKind::Lore, 1, 0), [1]);
        assert_eq!(put(CounterKind::Lore, 1, 0), [2]);
        assert_eq!(put(CounterKind::Charge, 3, 0), [0; 0], "another kind of counter");
        assert_eq!(put(CounterKind::Lore, 2, 0), [3, 4], "two counters at once");
        assert_eq!(put(CounterKind::Lore, 1, 1), [4], "one removed and put back");
        assert_eq!(put(CounterKind::Lore, 3, 4), [1, 2, 3], "from none to three");
    }

    #[test]
    fn card_drawn_your_trigger() {
        let s = GameState::new(2, 0);
        let event = GameEvent::DrawCard { player: 0, object_id: 1 };
        let cond = TriggerCondition::CardDrawn { player: ControllerConstraint::You };
        assert!(cond.matches(&event, 0, 0, &s));
        assert!(!cond.matches(&event, 0, 1, &s));
    }

    #[test]
    fn custom_matcher_is_invoked() {
        let s = GameState::new(2, 0);
        fn only_on_source_7(_: &GameEvent, _: &GameState, src: ObjectId) -> bool {
            src == 7
        }
        let event = GameEvent::TurnEnds { player: 0 };
        assert!(TriggerCondition::Custom(only_on_source_7).matches(&event, 7, 0, &s));
        assert!(!TriggerCondition::Custom(only_on_source_7).matches(&event, 8, 0, &s));
    }

    // --- TriggeredAbilityDef::should_fire ----------------------------------

    #[test]
    fn should_fire_respects_zones() {
        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, Zone::Hand(0));
        let def = TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfDies,
            intervening_if: None,
            effect: no_effect,
            // Ability only functions on the battlefield.
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        };
        let event = GameEvent::Dies { object_id: src };
        assert!(def.should_fire(&event, src, 0, &s, &crate::registry::CardRegistry::new()).is_none());

        // Move to battlefield; now the zone gate passes.
        s.objects.set_zone(src, Zone::Battlefield);
        assert!(def.should_fire(&event, src, 0, &s, &crate::registry::CardRegistry::new()).is_some());
    }

    #[test]
    fn should_fire_respects_intervening_if() {
        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, Zone::Battlefield);
        fn always_false(_: &GameState, _: ObjectId, _: PlayerId, _: &crate::registry::CardRegistry) -> bool { false }
        let def = TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfEntersBattlefield,
            intervening_if: Some(always_false),
            effect: no_effect,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        };
        let event = GameEvent::EntersBattlefield {
            object_id: src, from_zone: Zone::Hand(0), was_cast: true,
        };
        assert!(def.should_fire(&event, src, 0, &s, &crate::registry::CardRegistry::new()).is_none());
    }

    #[test]
    fn should_fire_respects_frequency_once_per_turn() {
        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, Zone::Battlefield);
        let def = TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfEntersBattlefield,
            intervening_if: None,
            effect: no_effect,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::OncePerTurn,
            target_requirements: Vec::new(),
        };
        let event = GameEvent::EntersBattlefield {
            object_id: src, from_zone: Zone::Hand(0), was_cast: true,
        };
        assert!(def.should_fire(&event, src, 0, &s, &crate::registry::CardRegistry::new()).is_some());
        // Simulate firing.
        s.record_trigger_fired(src, 1);
        assert!(def.should_fire(&event, src, 0, &s, &crate::registry::CardRegistry::new()).is_none());
        // New turn resets.
        s.clear_per_turn_trigger_ledger();
        assert!(def.should_fire(&event, src, 0, &s, &crate::registry::CardRegistry::new()).is_some());
    }

    /// "Do this only once each turn" (CR 603.2h): triggering uses nothing up,
    /// doing it does, for the player who did it and until the turn ends.
    #[test]
    fn should_fire_until_the_action_is_taken() {
        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, Zone::Battlefield);
        let def = TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfEntersBattlefield,
            intervening_if: None,
            effect: no_effect,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::DoOncePerTurn,
            target_requirements: Vec::new(),
        };
        let event = GameEvent::EntersBattlefield {
            object_id: src, from_zone: Zone::Hand(0), was_cast: true,
        };
        let fires = |s: &GameState, p| def.should_fire(&event, src, p, s, &crate::registry::CardRegistry::new()).is_some();
        s.record_trigger_fired(src, 1);
        assert!(fires(&s, 0));
        s.done_this_turn.insert((src, 1, 0));
        assert!(!fires(&s, 0));
        assert!(fires(&s, 1), "a new controller has not done it");
        s.clear_per_turn_trigger_ledger();
        assert!(fires(&s, 0));
    }

    #[test]
    fn should_fire_respects_frequency_once_per_game() {
        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, Zone::Battlefield);
        let def = TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfEntersBattlefield,
            intervening_if: None,
            effect: no_effect,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::OncePerGame,
            target_requirements: Vec::new(),
        };
        let event = GameEvent::EntersBattlefield {
            object_id: src, from_zone: Zone::Hand(0), was_cast: true,
        };
        assert!(def.should_fire(&event, src, 0, &s, &crate::registry::CardRegistry::new()).is_some());
        s.record_trigger_fired(src, 1);
        assert!(def.should_fire(&event, src, 0, &s, &crate::registry::CardRegistry::new()).is_none());
        s.clear_per_turn_trigger_ledger();
        // Still exhausted for the game.
        assert!(def.should_fire(&event, src, 0, &s, &crate::registry::CardRegistry::new()).is_none());
    }

    // --- APNAP sort --------------------------------------------------------

    #[test]
    fn sort_by_apnap_active_first() {
        let empty = crate::targets::TargetSelection::new();
        let mut triggers = vec![
            PendingTrigger { source: 1, trigger_id: 1, controller: 1,
                trigger_event: GameEvent::TurnEnds { player: 0 }, targets: empty.clone(),
                effect_override: None, intervening_if: None, affected: None },
            PendingTrigger { source: 2, trigger_id: 2, controller: 0,
                trigger_event: GameEvent::TurnEnds { player: 0 }, targets: empty.clone(),
                effect_override: None, intervening_if: None, affected: None },
            PendingTrigger { source: 3, trigger_id: 3, controller: 1,
                trigger_event: GameEvent::TurnEnds { player: 0 }, targets: empty.clone(),
                effect_override: None, intervening_if: None, affected: None },
        ];
        sort_by_apnap(&mut triggers, /*active=*/ 0, /*N=*/ 2);
        let controllers: Vec<_> = triggers.iter().map(|t| t.controller).collect();
        assert_eq!(controllers, vec![0, 1, 1]);
        // Stable: the two P1 triggers stay in their original order.
        let ids: Vec<_> = triggers.iter().map(|t| t.source).collect();
        assert_eq!(ids, vec![2, 1, 3]);
    }

    #[test]
    fn sort_by_apnap_three_players() {
        let empty = crate::targets::TargetSelection::new();
        let mut triggers = vec![
            PendingTrigger { source: 1, trigger_id: 1, controller: 0,
                trigger_event: GameEvent::TurnEnds { player: 0 }, targets: empty.clone(),
                effect_override: None, intervening_if: None, affected: None },
            PendingTrigger { source: 2, trigger_id: 2, controller: 2,
                trigger_event: GameEvent::TurnEnds { player: 0 }, targets: empty.clone(),
                effect_override: None, intervening_if: None, affected: None },
            PendingTrigger { source: 3, trigger_id: 3, controller: 1,
                trigger_event: GameEvent::TurnEnds { player: 0 }, targets: empty.clone(),
                effect_override: None, intervening_if: None, affected: None },
        ];
        // Active = 1, so APNAP order is 1, 2, 0.
        sort_by_apnap(&mut triggers, 1, 3);
        let controllers: Vec<_> = triggers.iter().map(|t| t.controller).collect();
        assert_eq!(controllers, vec![1, 2, 0]);
    }

    // --- collect_triggers_for_event ----------------------------------------

    #[test]
    fn collect_triggers_combines_match_and_sort() {
        let mut s = GameState::new(2, 0);
        let a = put_creature(&mut s, 0, Zone::Battlefield);
        let b = put_creature(&mut s, 1, Zone::Battlefield);
        let def = TriggeredAbilityDef {
            id: 7,
            trigger_condition: TriggerCondition::StepBegins {
                step: Step::Upkeep,
                whose: ControllerConstraint::Any,
            },
            intervening_if: None,
            effect: draw_card_effect,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        };
        let event = GameEvent::StepBegins { step: Step::Upkeep };
        // Two copies of the ability, one controlled by each player.
        let triggers = collect_triggers_for_event(
            [(a, 0, &def), (b, 1, &def)],
            &event, &s, &crate::registry::CardRegistry::new(),
        );
        assert_eq!(triggers.len(), 2);
        // APNAP order with active=0 → controller 0 first.
        assert_eq!(triggers[0].controller, 0);
        assert_eq!(triggers[1].controller, 1);
    }

    // --- Delayed triggers ---------------------------------------------------

    #[test]
    fn register_and_match_delayed_trigger() {
        let mut s = GameState::new(2, 0);
        s.register_delayed_trigger(DelayedTrigger::one_shot(
            /*source=*/ 1,
            /*controller=*/ 0,
            TriggerCondition::StepBegins {
                step: Step::End,
                whose: ControllerConstraint::Any,
            },
            no_effect,
        ));
        let event = GameEvent::StepBegins { step: Step::End };
        let reg = crate::registry::CardRegistry::new();
        let matches = s.match_delayed_triggers(&event, &reg);
        assert_eq!(matches, vec![0]);

        // Non-matching event: draw step.
        let event2 = GameEvent::StepBegins { step: Step::Draw };
        assert!(s.match_delayed_triggers(&event2, &reg).is_empty());
    }

    #[test]
    fn take_matching_delayed_triggers_removes_one_shot() {
        let mut s = GameState::new(2, 0);
        s.register_delayed_trigger(DelayedTrigger::one_shot(
            1, 0,
            TriggerCondition::StepBegins {
                step: Step::End,
                whose: ControllerConstraint::Any,
            },
            no_effect,
        ));
        let event = GameEvent::StepBegins { step: Step::End };
        let reg = crate::registry::CardRegistry::new();
        let fired = s.take_matching_delayed_triggers(&event, &reg);
        assert_eq!(fired.len(), 1);
        assert!(s.delayed_triggers.is_empty());

        // Firing again matches nothing.
        let fired_again = s.take_matching_delayed_triggers(&event, &reg);
        assert!(fired_again.is_empty());
    }

    #[test]
    fn non_one_shot_delayed_trigger_persists() {
        let mut s = GameState::new(2, 0);
        let mut t = DelayedTrigger::one_shot(
            1, 0,
            TriggerCondition::StepBegins {
                step: Step::End,
                whose: ControllerConstraint::Any,
            },
            no_effect,
        );
        t.fire_once = false;
        s.register_delayed_trigger(t);

        let event = GameEvent::StepBegins { step: Step::End };
        let reg = crate::registry::CardRegistry::new();
        s.take_matching_delayed_triggers(&event, &reg);
        s.take_matching_delayed_triggers(&event, &reg);
        assert_eq!(s.delayed_triggers.len(), 1);
    }

    // --- TriggerSelf -------------------------------------------------------

    #[test]
    fn trigger_self_source_and_any_matching() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield);
        assert!(TriggerSelf::Source.matches(c, c, 0, &s));
        assert!(!TriggerSelf::Source.matches(c, 999, 0, &s));

        let ts = TriggerSelf::AnyMatching(ObjectFilter::creature());
        assert!(ts.matches(c, 0, 0, &s));
    }

    #[test]
    fn trigger_self_another_matching_excludes_source() {
        // Regression (random-game harness seed 295): Wildwood Scourge watches
        // "+1/+1 counter put on ANOTHER creature you control" and its effect
        // adds a counter to itself. AnyMatching would re-fire on the source's
        // own counter forever; AnotherMatching must exclude the source.
        let mut s = GameState::new(2, 0);
        let a = put_creature(&mut s, 0, Zone::Battlefield);
        let b = put_creature(&mut s, 0, Zone::Battlefield);
        let ts = TriggerSelf::AnotherMatching(ObjectFilter::creature());
        // Event on a DIFFERENT creature (b) with source=a → fires.
        assert!(ts.matches(b, a, 0, &s));
        // Event on the SOURCE itself (a) with source=a → must NOT fire
        // (this is the loop-breaker).
        assert!(!ts.matches(a, a, 0, &s));
    }

    // --- PendingTrigger accessors ------------------------------------------

    fn pending(event: GameEvent) -> PendingTrigger {
        PendingTrigger {
            source: 42,
            trigger_id: 1,
            controller: 0,
            trigger_event: event,
            targets: crate::targets::TargetSelection::new(),
            effect_override: None,
            intervening_if: None,
            affected: None,
        }
    }

    #[test]
    fn pending_trigger_reads_mana_spent() {
        let pt = pending(GameEvent::SpellCast {
            object_id: 1, card_id: 0, controller: 0,
            targets: crate::targets::TargetSelection::new(), mana_spent: 5 });
        assert_eq!(pt.mana_spent(), Some(5));
        // Non-SpellCast event → None.
        assert_eq!(pending(GameEvent::Dies { object_id: 1 }).mana_spent(), None);
    }

    #[test]
    fn pending_dying_object_from_dies_or_zone_change() {
        let t = pending(GameEvent::Dies { object_id: 7 });
        assert_eq!(t.dying_object(), Some(7));
        let t = pending(GameEvent::ZoneChange {
            object_id: 9, from: Zone::Battlefield, to: Zone::Graveyard(0),
            new_id: 9, cause: crate::events::MoveCause::StateBasedAction,
        });
        assert_eq!(t.dying_object(), Some(9));
        // ZoneChange to exile is not "dying".
        let t = pending(GameEvent::ZoneChange {
            object_id: 9, from: Zone::Battlefield, to: Zone::Exile,
            new_id: 9, cause: crate::events::MoveCause::StateBasedAction,
        });
        assert_eq!(t.dying_object(), None);
        // Non-zone event with no death — None.
        let t = pending(GameEvent::TurnEnds { player: 0 });
        assert_eq!(t.dying_object(), None);
    }

    #[test]
    fn pending_damage_amount_and_damaged_player() {
        let t = pending(GameEvent::DamageDealt {
            source: 1,
            target: crate::events::DamageTarget::Player(2),
            amount: 5,
            is_combat: true,
        });
        assert_eq!(t.damage_amount(), Some(5));
        assert_eq!(t.damaged_player(), Some(2));
        // Damage to an object: amount present, damaged_player None.
        let t = pending(GameEvent::DamageDealt {
            source: 1,
            target: crate::events::DamageTarget::Object(99),
            amount: 3,
            is_combat: false,
        });
        assert_eq!(t.damage_amount(), Some(3));
        assert_eq!(t.damaged_player(), None);
        // Not a damage event: both None.
        let t = pending(GameEvent::Dies { object_id: 1 });
        assert_eq!(t.damage_amount(), None);
        assert_eq!(t.damaged_player(), None);
    }

    #[test]
    fn pending_defending_player_from_attack() {
        let t = pending(GameEvent::CreatureAttacks {
            attacker: 5,
            defending: crate::combat::DefendingEntity::Player(1),
        });
        assert_eq!(t.defending_player(), Some(1));
        // Planeswalker / battle defender: None.
        let t = pending(GameEvent::CreatureAttacks {
            attacker: 5,
            defending: crate::combat::DefendingEntity::Planeswalker(99),
        });
        assert_eq!(t.defending_player(), None);
    }

    #[test]
    fn pending_triggering_caster_from_spell_cast() {
        let t = pending(GameEvent::SpellCast {
            object_id: 5,
            card_id: 10,
            controller: 1,
            targets: crate::targets::TargetSelection::new(),
            mana_spent: 0,
        });
        assert_eq!(t.triggering_caster(), Some(1));
        let t = pending(GameEvent::Dies { object_id: 1 });
        assert_eq!(t.triggering_caster(), None);
    }

    #[test]
    fn pending_entering_object() {
        let t = pending(GameEvent::EntersBattlefield {
            object_id: 7, from_zone: Zone::Hand(0), was_cast: true,
        });
        assert_eq!(t.entering_object(), Some(7));
        let t = pending(GameEvent::ZoneChange {
            object_id: 9, from: Zone::Hand(0), to: Zone::Battlefield,
            new_id: 9, cause: crate::events::MoveCause::StateBasedAction,
        });
        assert_eq!(t.entering_object(), Some(9));
        // ZoneChange to graveyard is not "entering" the battlefield.
        let t = pending(GameEvent::ZoneChange {
            object_id: 9, from: Zone::Battlefield, to: Zone::Graveyard(0),
            new_id: 9, cause: crate::events::MoveCause::StateBasedAction,
        });
        assert_eq!(t.entering_object(), None);
    }

    #[test]
    fn zone_change_enter_uses_post_move_id() {
        // Ardoz, Cobbler of War: a creature you control enters -> pump IT +2/+0.
        // A real move re-ids the object (CR 400.7); entering_object() must return
        // the ON-BATTLEFIELD id (new_id), or a Pump lands on the stale pre-move id
        // and silently no-ops.
        let mut s = GameState::new(2, 0);
        let old = put_creature(&mut s, 0, Zone::Hand(0));
        let new_id = s
            .move_object_to_zone(old, Zone::Battlefield, MoveCause::StateBasedAction)
            .expect("moved to battlefield");
        assert_ne!(old, new_id, "entering re-ids the object");
        assert!(s.objects.get(new_id).map_or(false, |o| o.zone.is_battlefield()),
            "the entered creature lives at new_id");

        let ev = GameEvent::ZoneChange {
            object_id: old, from: Zone::Hand(0), to: Zone::Battlefield,
            new_id, cause: MoveCause::StateBasedAction,
        };
        let cond = TriggerCondition::ZoneChange {
            filter: crate::targets::ObjectFilter::creature()
                .controlled_by(crate::targets::ControllerConstraint::You),
            from: None,
            to: Zone::Battlefield,
        };
        assert!(cond.matches(&ev, 999, 0, &s),
            "'a creature you control enters' must fire");

        let t = PendingTrigger {
            source: 999,
            trigger_id: 1,
            controller: 0,
            trigger_event: ev,
            targets: Default::default(),
            effect_override: None,
            intervening_if: None,
            affected: None,
        };
        assert_eq!(t.entering_object(), Some(new_id),
            "entering_object must be the on-battlefield id, not the stale pre-move id");
    }
}
