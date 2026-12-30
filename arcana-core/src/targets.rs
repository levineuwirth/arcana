// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Targeting system: `TargetFilter`, `TargetRequirement`, `ObjectFilter`,
//! and the validation logic that underpins CR 608.2b (target recheck at
//! resolution).
//!
//! Addendum Section 7, Phase 1 Task #9. Depends on tasks 4 (objects),
//! 6 (state), and transitively on 1 (types).
//!
//! **Design overview**
//!
//! Three interlocking concepts:
//!
//! - [`ObjectFilter`] is a structured predicate over a single [`GameObject`].
//!   Every field is an `Option<_>`; a `None` field is "don't care". All
//!   specified fields are ANDed together.
//! - [`TargetFilter`] is the kind-level shape of a targeting clause
//!   ("target creature", "target spell", "target card in any graveyard
//!   with CMC ≤ 3"). Several variants carry an `ObjectFilter` for the
//!   fine-grained characteristics.
//! - [`TargetRequirement`] bundles a filter with a `count` (`Exactly`,
//!   `UpTo`, `Any`, `X`) and an optional outer `controller` constraint.
//!   The engine holds one `TargetRequirement` per targeting clause in the
//!   card's text.
//!
//! **CR 608.2b** — when a spell or ability resolves, every target is
//! rechecked. Targets that are still legal keep their effects; targets
//! that have become illegal are ignored. If *every* target has become
//! illegal, the spell or ability doesn't resolve — it's countered by the
//! rules. [`validate_targets_on_resolution`] performs this recheck.
//!
//! Power and toughness are the computed ones, so a Bear Cub under Giant
//! Growth is a creature with power 4 or greater (CR 613; A1.5cy).

use serde::{Serialize, Deserialize};

use crate::effects::{KeywordAbility, KeywordKind};
use crate::objects::{GameObject, ObjectId};
use crate::state::GameState;
use crate::types::*;
use crate::zones::Zone;

// =============================================================================
// TargetSelection / TargetChoice — the chosen targets
// =============================================================================

/// A complete targeting selection for a spell or ability, its chosen
/// targets in clause order.
#[derive(Clone, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetSelection {
    pub targets: Vec<TargetChoice>,
    /// How many of [`Self::targets`] belong to each targeting clause, in
    /// order (A1.5aw), so a clause with several targets, or an optional
    /// clause left empty, is rechecked against its own requirement.
    /// Empty means one target per clause, the shape every selection had
    /// before. Empty lengths are neither serialized nor printed, so saved
    /// actions, transcripts and debug-formatted fingerprints of
    /// single-target selections are unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clause_lengths: Vec<u32>,
}

impl std::fmt::Debug for TargetSelection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut d = f.debug_struct("TargetSelection");
        d.field("targets", &self.targets);
        if !self.clause_lengths.is_empty() { d.field("clause_lengths", &self.clause_lengths); }
        d.finish()
    }
}

impl TargetSelection {
    pub fn new() -> Self { Self::default() }
    pub fn is_empty(&self) -> bool { self.targets.is_empty() }
    pub fn len(&self) -> usize { self.targets.len() }
}

/// A single target choice for one targeting clause.
#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum TargetChoice {
    Object(ObjectId),
    Player(PlayerId),
    /// For "target creature or player" / "any target".
    ObjectOrPlayer(ObjectOrPlayer),
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum ObjectOrPlayer {
    Object(ObjectId),
    Player(PlayerId),
}

// =============================================================================
// TargetRequirement — filter + count + outer controller constraint
// =============================================================================

/// Defines what is a legal target for a single targeting clause. A spell
/// like "destroy two target creatures you control" is one
/// `TargetRequirement` with `filter = Permanent(..creature..)`,
/// `count = Exactly(2)`, `controller = Some(You)`.
#[derive(Clone, Debug)]
pub struct TargetRequirement {
    pub filter: TargetFilter,
    pub count: TargetCount,
    /// Outer controller constraint — applies to targets produced by the
    /// filter. Useful for `TargetFilter` variants without a sub-filter
    /// (e.g. `Creature`). When using `Permanent(ObjectFilter)`, prefer
    /// setting the controller inside the inner filter.
    pub controller: Option<ControllerConstraint>,
}

impl TargetRequirement {
    /// Convenience: "target creature" with no special constraints.
    pub fn target_creature() -> Self {
        Self {
            filter: TargetFilter::Creature,
            count: TargetCount::Exactly(1),
            controller: None,
        }
    }

    /// Convenience: "target player".
    pub fn target_player() -> Self {
        Self {
            filter: TargetFilter::Player,
            count: TargetCount::Exactly(1),
            controller: None,
        }
    }

    /// Convenience: "target opponent" — a player target you can't point at
    /// yourself (CR 109.5 / the `ControllerConstraint::Opponent` gate). Use this
    /// for "target opponent discards/loses/sacrifices…" rather than
    /// [`Self::target_player`], which permits self-targeting.
    pub fn target_opponent() -> Self {
        Self {
            filter: TargetFilter::Player,
            count: TargetCount::Exactly(1),
            controller: Some(ControllerConstraint::Opponent),
        }
    }

    /// Convenience: "any target" (creature, player, or planeswalker).
    pub fn any_target() -> Self {
        Self {
            filter: TargetFilter::AnyTarget,
            count: TargetCount::Exactly(1),
            controller: None,
        }
    }

    /// "Another target …", "any other target", "a second target …" after an
    /// earlier target: see [`Other::EarlierTargets`].
    pub fn other_than_earlier_targets(mut self) -> Self {
        self.filter = self.filter.other_than_earlier_targets();
        self
    }

    /// Is every choice in `selection` legal under this requirement, and
    /// is the number of choices consistent with `count`?
    ///
    /// This is the *full* check used when validating a proposed
    /// selection (e.g. when an agent submits an `Action::CastSpell`).
    /// For the CR 608.2b resolution-time recheck, use
    /// [`validate_targets_on_resolution`] which handles the
    /// partial-legality case.
    pub fn is_satisfied(
        &self,
        selection: &TargetSelection,
        state: &GameState,
        source: ObjectId,
        source_controller: PlayerId,
        x_value: Option<u32>,
    ) -> bool {
        self.count.is_valid_count(selection.len() as u32, x_value)
            && self.legality_of(&selection.targets, state, source, source_controller)
                .iter().all(|l| *l == TargetLegality::Legal)
    }

    /// Is each of `chosen`, the targets of this one clause, legal now?
    ///
    /// Each is asked for itself, and cards that must come from a single
    /// graveyard ([`TargetFilter::SingleGraveyard`]) are asked together too:
    /// the first legal one says which graveyard, and a card in another is
    /// not legal beside it.
    pub fn legality_of(
        &self,
        chosen: &[TargetChoice],
        state: &GameState,
        source: ObjectId,
        source_controller: PlayerId,
    ) -> Vec<TargetLegality> {
        let mut shared = None;
        chosen.iter().map(|c| {
            let legal = self.matches_choice(c, state, source, source_controller)
                && (!self.filter.is_single_graveyard() || {
                    let zone = c.object_id().and_then(|id| state.objects.get(id)).map(|o| o.zone);
                    *shared.get_or_insert(zone) == zone
                });
            if legal { TargetLegality::Legal } else { TargetLegality::Illegal }
        }).collect()
    }

    /// Legality of a single choice under this requirement (filter AND
    /// outer controller). Exposed so the legal-action enumerator can
    /// build up selections one target at a time.
    pub fn matches_choice(
        &self,
        choice: &TargetChoice,
        state: &GameState,
        source: ObjectId,
        source_controller: PlayerId,
    ) -> bool {
        if !self.filter.matches(choice, state, source, source_controller) {
            return false;
        }
        if let Some(ctrl) = &self.controller {
            // The constraint applies to the target's controller. For a PLAYER
            // target the player IS that controller (so "target opponent" can't
            // pick yourself — Soldevi Steam Beast); for an object target it's the
            // object's controller.
            let target_controller = choice.player_id().or_else(|| {
                choice.object_id()
                    .and_then(|id| state.objects.get(id))
                    .map(|obj| obj.controller)
            });
            if let Some(pc) = target_controller {
                if !ctrl.matches(pc, source_controller) {
                    return false;
                }
            }
        }
        // CR 702.11b — Hexproof: can't be the target of spells or
        // abilities your opponents control. CR 702.18a — Shroud: nor of
        // its controller's.
        //
        // CR 702.21a — Ward: target legality is NOT affected. Ward is a
        // triggered ability that fires on being targeted; the caster
        // pays or the spell is countered when the Ward trigger
        // resolves. Synthesized as [`engine::WARD_TRIGGER_ID_BASE`] from
        // [`GameEvent::BecomesTarget`] events emitted by
        // [`engine::apply_cast_spell`] and
        // [`engine::apply_activate_ability`].
        if let Some(id) = choice.object_id() {
            // CR 113.6 — static abilities like Hexproof and Protection function
            // only while the object is a permanent on the battlefield (so e.g.
            // a creature spell with Protection on the stack can still be
            // targeted by Remand/Counterspell, and a graveyard creature with
            // Hexproof/Protection can still be targeted by Reanimate).
            if let Some(obj) = state.objects.get(id).filter(|o| o.zone.is_battlefield()) {
                if obj.controller != source_controller
                    && state.has_keyword(id, &crate::effects::KeywordAbility::Hexproof)
                {
                    return false;
                }
                // CR 702.18a — Shroud: can't be the target of spells or
                // abilities, its controller's included (A1.5ac). The same
                // check is made again as the spell or ability resolves, so
                // a target that gained shroud in between is illegal there
                // (CR 608.2b). An effect that chooses without targeting
                // does not come this way.
                if state.has_keyword(id, &crate::effects::KeywordAbility::Shroud) {
                    return false;
                }
                // CR 702.16e — Protection: can't be the target of a
                // spell/ability whose SOURCE matches the quality. NOT
                // controller-gated (unlike Hexproof) — protection from red
                // stops a red source whoever controls it. The `source`
                // ObjectId is the targeting spell/ability's source, so we
                // can do fine-grained color/subtype matching against its
                // characteristics (the prior Phase-1 stub only handled the
                // source-agnostic Protection::Everything shield).
                use crate::effects::{KeywordAbility, ProtectionQuality};
                if state.objects.get(source).is_some() {
                    if state.is_protected_target_of(id, source) {
                        return false;
                    }
                } else if state.effective_keywords(id).iter().any(|kw| matches!(kw,
                    KeywordAbility::Protection(ProtectionQuality::Everything)))
                {
                    // Source object unavailable (synthetic/no-source path):
                    // only the source-agnostic "everything" shield applies.
                    return false;
                }
            }
        }
        true
    }
}

#[derive(Clone, Copy, Debug)]
pub enum TargetCount {
    Exactly(u32),
    UpTo(u32),
    /// Inclusive range `[min, max]` — e.g. `Between(1, 2)` for
    /// "one or two target …" (CR 115.3 distinct targets per selection).
    Between(u32, u32),
    /// "Any number of" — including zero.
    Any,
    /// Exactly X: "X target lands". X is the stack entry's `x_value`, from
    /// an `{X}` or −X cost or from a trigger's dynamic-X resolver.
    X,
    /// Up to X: "up to that many target permanents". X as for [`Self::X`].
    UpToX,
}

impl TargetCount {
    /// Is `n` a permissible number of chosen targets for this count?
    /// For the `X` and `UpToX` variants, `x_value` must be provided.
    pub fn is_valid_count(&self, n: u32, x_value: Option<u32>) -> bool {
        match self {
            Self::Exactly(k)       => n == *k,
            Self::UpTo(k)          => n <= *k,
            Self::Between(min, max) => n >= *min && n <= *max,
            Self::Any              => true,
            Self::X                => x_value.map_or(false, |x| n == x),
            Self::UpToX            => x_value.map_or(false, |x| n <= x),
        }
    }

    /// Does this count depend on X?
    pub fn reads_x(&self) -> bool {
        matches!(self, Self::X | Self::UpToX)
    }
}

// =============================================================================
// TargetFilter — kind-level targeting shape
// =============================================================================

// TODO(serialize): `TargetFilter::Custom` carries a bare `fn` pointer.
// Migrate per Section 12 in Phase 3.
#[derive(Clone, Debug)]
pub enum TargetFilter {
    Creature,
    /// Any living player.
    Player,
    /// A living player the constraint admits, read against the
    /// controller of whatever uses the filter: "you" in "damage that
    /// would be dealt to you" is `PlayerIs(ControllerConstraint::You)`.
    PlayerIs(ControllerConstraint),
    CreatureOrPlayer,
    /// CR 115.4 "any target" — creature, player, or planeswalker.
    AnyTarget,
    Permanent(ObjectFilter),
    /// Constrain an object target's owner independently of its controller.
    /// A wrapper keeps ownership-only targeting out of general layer filters.
    OwnedBy { filter: Box<TargetFilter>, owner: ControllerConstraint },
    /// `filter` with something left out: "any other target", "another target
    /// creature". Built by [`Self::other_than_source`] and
    /// [`Self::other_than_earlier_targets`]. When the source is left out of a
    /// permanent or card filter, [`ObjectFilter::excluding_source`] says it.
    OtherThan { filter: Box<TargetFilter>, than: Other },
    Spell(ObjectFilter),
    /// "Counter target activated ability" / "target activated or
    /// triggered ability [from a noncreature source]" (Cursecatcher's
    /// ability-level kin: Rimewind Cryomancer, Emerald Dragon, Tale's
    /// End class). Ability STACK ENTRIES have no stack-zone
    /// `GameObject`, so [`Self::Spell`] can't see them — this variant
    /// matches `state.stack` entries by id instead. `activated` /
    /// `triggered` select which kinds qualify; `source_filter` (when
    /// set) is applied to the ability's SOURCE permanent ("from a
    /// noncreature source"). `Effect::Counter` already handles
    /// ability entries at resolution.
    AbilityOnStack {
        activated: bool,
        triggered: bool,
        source_filter: Option<ObjectFilter>,
    },
    /// "Target card in [zone]" — e.g. target card in a graveyard.
    ///
    /// Only the kind of zone counts, not the player in it: whose graveyard
    /// is said by the requirement's `controller` (a card there has its owner
    /// for one) or by the filter's, and a graveyard target always says it
    /// (A1.5cz).
    Card { zone: Zone, filter: ObjectFilter },
    /// "Target cards from a single graveyard": cards in any one graveyard,
    /// and all of a clause's targets in the same one (Rag Dealer, Decompose).
    /// The enumerator offers no set that mixes graveyards, and
    /// [`TargetRequirement::legality_of`] asks again on resolution. It says
    /// whose by itself, so the requirement's `controller` is `None`.
    SingleGraveyard(ObjectFilter),
    /// "Target creature blocking [this creature]" — source-relative
    /// combat pairing (Knight of Dusk, Godo's Irregulars, Flowstone
    /// Salamander). Read from [`GameState::combat`]'s blocker list
    /// against the targeting ability's SOURCE; matches nothing outside
    /// combat or when the source is unblocked.
    CreatureBlockingSource,
    /// "Target creature blocking or blocked by [this creature]"
    /// (Lesser Werewolf): the candidate blocks the source OR the
    /// source blocks the candidate.
    CreatureBlockingOrBlockedBySource,
    Custom(fn(&GameObject, &GameState) -> bool),
}

/// What "another" or "other" leaves out of a target clause, in
/// [`TargetFilter::OtherThan`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Other {
    /// The source of the ability: "it deals that much damage to any other
    /// target" (Screaming Nemesis).
    Source,
    /// Whatever the clauses before this one have chosen, objects and players
    /// alike: "target creature you control fights another target creature".
    /// Two clauses without this may choose the same target (CR 601.2c).
    ///
    /// It is a matter of the whole choice, so the enumerator of target
    /// selections asks it, and [`TargetFilter::matches`], which sees one
    /// target, does not. Nor does resolution: ids don't change once chosen.
    EarlierTargets,
}

/// Does the combat pairing for [`TargetFilter::CreatureBlockingSource`]
/// / [`TargetFilter::CreatureBlockingOrBlockedBySource`] hold between
/// `candidate` and `source`?
fn blocking_pairing(
    state: &GameState,
    candidate: ObjectId,
    source: ObjectId,
    include_blocked_by: bool,
) -> bool {
    state.combat.as_ref().is_some_and(|c|
        c.blockers.iter().any(|b|
            (b.object_id == candidate && b.blocking == source)
                || (include_blocked_by
                    && b.object_id == source && b.blocking == candidate)))
}

impl TargetFilter {
    /// "A target ... you own"; relative players use the ability's controller.
    pub fn owned_by(self, owner: ControllerConstraint) -> Self {
        Self::OwnedBy { filter: Box::new(self), owner }
    }

    /// "Any other target", other than the source: [`Other::Source`].
    pub fn other_than_source(self) -> Self {
        Self::OtherThan { filter: Box::new(self), than: Other::Source }
    }

    /// "Another target …" after an earlier target: [`Other::EarlierTargets`].
    pub fn other_than_earlier_targets(self) -> Self {
        Self::OtherThan { filter: Box::new(self), than: Other::EarlierTargets }
    }

    /// Must this clause's targets differ from those of earlier clauses?
    pub(crate) fn bars_earlier_targets(&self) -> bool {
        match self {
            Self::OtherThan { than: Other::EarlierTargets, .. } => true,
            Self::OtherThan { filter, .. } | Self::OwnedBy { filter, .. } => filter.bars_earlier_targets(),
            _ => false,
        }
    }

    /// Must the targets of one clause share a graveyard?
    pub(crate) fn is_single_graveyard(&self) -> bool {
        match self {
            Self::SingleGraveyard(_) => true,
            Self::OwnedBy { filter, .. } | Self::OtherThan { filter, .. } => filter.is_single_graveyard(),
            _ => false,
        }
    }

    /// Was `id` one of these when it was dealt damage? What is still where it
    /// was is asked as a target is. A permanent that has since left the
    /// battlefield, as one dealt lethal damage has by the time the damage is
    /// read, is judged as it last existed there (CR 603.10a; A1.5fe).
    pub(crate) fn matched_when_damaged(
        &self, id: ObjectId, state: &GameState, source: ObjectId, source_controller: PlayerId,
    ) -> bool {
        if state.objects.get(id).is_some() {
            return self.matches(&TargetChoice::Object(id), state, source, source_controller);
        }
        let (Some(o), Some(chars)) = (state.lki(id), state.last_known_characteristics(id))
            else { return false; };
        if !o.zone.is_battlefield() { return false; }
        let is = |t: u16| chars.types.0 & t != 0;
        match self {
            TargetFilter::OwnedBy { filter, owner } => owner.matches(o.owner, source_controller)
                && filter.matched_when_damaged(id, state, source, source_controller),
            TargetFilter::OtherThan { filter, than } => (*than != Other::Source || id != source)
                && filter.matched_when_damaged(id, state, source, source_controller),
            TargetFilter::Creature | TargetFilter::CreatureOrPlayer => is(TypeLine::CREATURE),
            TargetFilter::AnyTarget => is(TypeLine::CREATURE | TypeLine::PLANESWALKER),
            TargetFilter::Permanent(f) =>
                f.matches_in_layer(o, chars, state, source, source_controller),
            _ => false,
        }
    }

    /// Is `choice` a legal target under this filter, given current state?
    ///
    /// Pure filter check — does not consult any outer controller
    /// constraint (see [`TargetRequirement::matches_choice`] for that).
    /// `source` is the targeting spell/ability's source object — the
    /// referent of source-relative filters ("creature blocking THIS
    /// creature"); pass [`crate::objects::NULL_OBJECT_ID`] when there
    /// is no meaningful source (those filters then match nothing).
    pub fn matches(
        &self,
        choice: &TargetChoice,
        state: &GameState,
        source: ObjectId,
        source_controller: PlayerId,
    ) -> bool {
        match (self, choice) {
            (TargetFilter::OwnedBy { filter, owner }, _) => {
                choice.object_id().and_then(|id| state.objects.get(id))
                    .is_some_and(|o| owner.matches(o.owner, source_controller))
                    && filter.matches(choice, state, source, source_controller)
            }
            (TargetFilter::OtherThan { filter, than }, _) => {
                (*than != Other::Source || choice.object_id() != Some(source))
                    && filter.matches(choice, state, source, source_controller)
            }
            // --- Creature: battlefield, computed creature type (A1.5cm) ---
            (TargetFilter::Creature, TargetChoice::Object(id)) => {
                state.objects.get(*id).is_some_and(|o| o.zone.is_battlefield())
                    && state.is_creature_now(*id)
            }

            // --- Player: a live player ---
            (TargetFilter::Player, TargetChoice::Player(p)) => {
                (*p as usize) < state.players.len()
                    && state.player(*p).is_alive()
            }
            (TargetFilter::PlayerIs(who), TargetChoice::Player(p)) => {
                (*p as usize) < state.players.len()
                    && state.player(*p).is_alive()
                    && who.matches(*p, source_controller)
            }

            // --- Creature-or-player: bare Object/Player choices are
            // accepted too (the replacement pipeline and deterministic
            // agents construct those shapes directly) ---
            (TargetFilter::CreatureOrPlayer, TargetChoice::Player(p))
            | (TargetFilter::AnyTarget, TargetChoice::Player(p)) => {
                (*p as usize) < state.players.len()
                    && state.player(*p).is_alive()
            }
            (TargetFilter::CreatureOrPlayer, TargetChoice::Object(id))
            | (TargetFilter::AnyTarget, TargetChoice::Object(id)) => {
                state.objects.get(*id).is_some_and(|o| o.zone.is_battlefield())
                    && (state.is_creature_now(*id)
                        || (matches!(self, TargetFilter::AnyTarget)
                            && state.is_planeswalker_now(*id)))
            }

            // --- Creature-or-player: either branch legal ---
            (TargetFilter::CreatureOrPlayer, TargetChoice::ObjectOrPlayer(oop))
            | (TargetFilter::AnyTarget, TargetChoice::ObjectOrPlayer(oop)) => {
                match oop {
                    ObjectOrPlayer::Object(id) => {
                        state.objects.get(*id).is_some_and(|o| o.zone.is_battlefield())
                            && (state.is_creature_now(*id)
                                || (matches!(self, TargetFilter::AnyTarget)
                                    && state.is_planeswalker_now(*id)))
                    }
                    ObjectOrPlayer::Player(p) => {
                        (*p as usize) < state.players.len()
                            && state.player(*p).is_alive()
                    }
                }
            }

            // --- Permanent: battlefield + inner filter ---
            (TargetFilter::Permanent(f), TargetChoice::Object(id)) => {
                state.objects.get(*id).is_some_and(|o|
                    o.is_permanent_on_battlefield()
                        && f.matches_with_source(o, state, source, source_controller))
            }

            // --- Spell: on the stack + inner filter (CR 115.5: cannot target self) ---
            (TargetFilter::Spell(f), TargetChoice::Object(id)) => {
                *id != source
                    && state.objects.get(*id).is_some_and(|o|
                        o.zone == Zone::Stack
                            && f.matches_with_source(o, state, source, source_controller))
            }

            // --- Ability on the stack (entry id, not an object) ---
            (TargetFilter::AbilityOnStack { activated, triggered, source_filter },
             TargetChoice::Object(id)) => {
                state.stack.iter().any(|e| e.id == *id
                    && match &e.kind {
                        crate::stack::StackEntryKind::ActivatedAbility { .. } =>
                            *activated,
                        crate::stack::StackEntryKind::TriggeredAbility { .. } =>
                            *triggered,
                        crate::stack::StackEntryKind::Spell { .. } => false,
                    }
                    && source_filter.as_ref().is_none_or(|f|
                        state.objects.get(e.source).is_some_and(|o|
                            f.matches_with_source(o, state, source, source_controller))))
            }

            // --- Card in a specified zone kind ---
            (TargetFilter::Card { zone, filter }, TargetChoice::Object(id)) => {
                state.objects.get(*id).is_some_and(|o|
                    o.zone.same_kind(*zone)
                        && filter.matches_with_source(o, state, source, source_controller))
            }
            // Which graveyard is a question for the whole set of targets:
            // see [`TargetRequirement::legality_of`].
            (TargetFilter::SingleGraveyard(filter), TargetChoice::Object(id)) => {
                state.objects.get(*id).is_some_and(|o|
                    matches!(o.zone, Zone::Graveyard(_))
                        && filter.matches_with_source(o, state, source, source_controller))
            }

            // --- Source-relative combat pairings ---
            (TargetFilter::CreatureBlockingSource, TargetChoice::Object(id)) => {
                state.objects.get(*id).is_some_and(|o| o.zone.is_battlefield())
                    && state.is_creature_now(*id)
                    && blocking_pairing(state, *id, source, false)
            }
            (TargetFilter::CreatureBlockingOrBlockedBySource, TargetChoice::Object(id)) => {
                state.objects.get(*id).is_some_and(|o| o.zone.is_battlefield())
                    && state.is_creature_now(*id)
                    && blocking_pairing(state, *id, source, true)
            }

            // --- Custom closure ---
            (TargetFilter::Custom(f), TargetChoice::Object(id)) => {
                state.objects.get(*id).is_some_and(|o| f(o, state))
            }

            // --- Any other pairing is a type mismatch (e.g. picking a
            // Player for TargetFilter::Creature) ---
            _ => false,
        }
    }

    /// Enumerate every legal `TargetChoice` for this filter in the current
    /// state. Drives the legal-action enumerator.
    ///
    /// Objects come in id order ([`crate::objects::ObjectArena`]), then
    /// players in seat order.
    pub fn enumerate_legal<'a>(
        &'a self,
        state: &'a GameState,
        source: ObjectId,
        source_controller: PlayerId,
    ) -> Vec<TargetChoice> {
        let mut out = Vec::new();
        match self {
            TargetFilter::OwnedBy { filter, .. } | TargetFilter::OtherThan { filter, .. } => {
                out.extend(filter.enumerate_legal(state, source, source_controller)
                    .into_iter().filter(|choice| self.matches(choice, state, source, source_controller)));
            }
            TargetFilter::Creature => {
                for o in state.objects.objects_in_zone(Zone::Battlefield) {
                    if state.is_creature_now(o.id) {
                        out.push(TargetChoice::Object(o.id));
                    }
                }
            }
            TargetFilter::Player => {
                for p in 0..state.num_players() {
                    if state.player(p).is_alive() {
                        out.push(TargetChoice::Player(p));
                    }
                }
            }
            TargetFilter::PlayerIs(who) => {
                for p in 0..state.num_players() {
                    if state.player(p).is_alive() && who.matches(p, source_controller) {
                        out.push(TargetChoice::Player(p));
                    }
                }
            }
            TargetFilter::CreatureOrPlayer | TargetFilter::AnyTarget => {
                for o in state.objects.objects_in_zone(Zone::Battlefield) {
                    let legal = state.is_creature_now(o.id)
                        || (matches!(self, TargetFilter::AnyTarget)
                            && state.is_planeswalker_now(o.id));
                    if legal {
                        out.push(TargetChoice::ObjectOrPlayer(
                            ObjectOrPlayer::Object(o.id)));
                    }
                }
                for p in 0..state.num_players() {
                    if state.player(p).is_alive() {
                        out.push(TargetChoice::ObjectOrPlayer(
                            ObjectOrPlayer::Player(p)));
                    }
                }
            }
            TargetFilter::Permanent(f) => {
                for o in state.objects.objects_in_zone(Zone::Battlefield) {
                    if o.is_permanent_on_battlefield()
                        && f.matches_with_source(o, state, source, source_controller)
                    {
                        out.push(TargetChoice::Object(o.id));
                    }
                }
            }
            TargetFilter::Spell(f) => {
                for o in state.objects.objects_in_zone(Zone::Stack) {
                    if o.id != source && f.matches_with_source(o, state, source, source_controller) {
                        out.push(TargetChoice::Object(o.id));
                    }
                }
            }
            TargetFilter::AbilityOnStack { activated, triggered, source_filter } => {
                for e in &state.stack {
                    let kind_ok = match &e.kind {
                        crate::stack::StackEntryKind::ActivatedAbility { .. } =>
                            *activated,
                        crate::stack::StackEntryKind::TriggeredAbility { .. } =>
                            *triggered,
                        crate::stack::StackEntryKind::Spell { .. } => false,
                    };
                    let src_ok = source_filter.as_ref().is_none_or(|f|
                        state.objects.get(e.source).is_some_and(|o|
                            f.matches_with_source(o, state, source, source_controller)));
                    if kind_ok && src_ok {
                        out.push(TargetChoice::Object(e.id));
                    }
                }
            }
            TargetFilter::Card { zone, filter } => {
                for o in state.objects.objects_in_zone_kind(zone.kind()) {
                    if filter.matches_with_source(o, state, source, source_controller) {
                        out.push(TargetChoice::Object(o.id));
                    }
                }
            }
            TargetFilter::SingleGraveyard(filter) => {
                for o in state.objects.objects_in_zone_kind(Zone::Graveyard(0).kind()) {
                    if filter.matches_with_source(o, state, source, source_controller) {
                        out.push(TargetChoice::Object(o.id));
                    }
                }
            }
            TargetFilter::CreatureBlockingSource
            | TargetFilter::CreatureBlockingOrBlockedBySource => {
                let both = matches!(self,
                    TargetFilter::CreatureBlockingOrBlockedBySource);
                for o in state.objects.objects_in_zone(Zone::Battlefield) {
                    if state.is_creature_now(o.id) && blocking_pairing(state, o.id, source, both) {
                        out.push(TargetChoice::Object(o.id));
                    }
                }
            }
            TargetFilter::Custom(f) => {
                for o in state.objects.iter() {
                    if f(o, state) {
                        out.push(TargetChoice::Object(o.id));
                    }
                }
            }
        }
        out
    }
}

// =============================================================================
// ObjectFilter — structured predicate over a GameObject
// =============================================================================

/// Generic filter over game objects. Every field is a conjunct: all set
/// fields must match. A freshly-`Default`ed filter matches every object.
///
/// Subtypes are stored as `SmallString` (interner handles). Filters must
/// be built with the same interner as the objects they're applied to;
/// `SmallString` equality across interners is meaningless.
// TODO(serialize): `ObjectFilter.custom` is an `Option<fn>` pointer.
// Migrate per Section 12 in Phase 3.
#[derive(Clone, Debug, Default)]
pub struct ObjectFilter {
    /// "Other" / "another": exclude the effect or ability's own source.
    /// Use a source-aware matching entry point when setting this flag.
    pub exclude_source: bool,
    /// "This creature" / "this permanent": only the effect or ability's own
    /// source, and no other copy of its card. Inside
    /// [`crate::triggers::TriggerCondition::AttachedCreatureDoes`] the source
    /// is the host, so it reads "enchanted creature" / "equipped creature".
    /// Use a source-aware matching entry point when setting this flag.
    pub only_source: bool,
    /// Every bit in this `TypeLine` must be set on the object (AND).
    pub types: Option<TypeLine>,
    /// At least one bit in this `TypeLine` must be set on the object (OR).
    /// Use for "instant or sorcery", "creature or planeswalker", etc.,
    /// where the primary [`Self::types`] AND-mask can't express the
    /// disjunction. An empty (`0`) mask matches no object.
    pub types_any: Option<TypeLine>,
    /// No bit in this `TypeLine` may be set on the object.
    pub not_types: Option<TypeLine>,
    /// Every color in this set must be in the object's colors (AND).
    /// Use [`Self::exact_colors`] if you need strict equality instead.
    pub colors: Option<ColorSet>,
    /// No color in this set may be in the object's colors. "nonblack
    /// creature" = `not_colors: ColorSet::black()`. Colorless objects
    /// (no color bits) pass any `not_colors`.
    pub not_colors: Option<ColorSet>,
    /// Tap-state constraint: `Some(true)` = only tapped permanents,
    /// `Some(false)` = only untapped. `None` = either.
    pub tapped: Option<bool>,
    /// Every subtype here must be on the object.
    pub subtypes: Option<Vec<SmallString>>,
    /// At least one subtype here must be on the object (OR). Use for
    /// "Human or Warrior creature", "Spirit or Arcane spell" — where
    /// the AND-only [`Self::subtypes`] can't express the disjunction.
    /// An empty Vec matches no object.
    pub subtypes_any: Option<Vec<SmallString>>,
    /// No subtype here may be on the object. "non-Human creature" =
    /// one entry; Power Word Kill's "non-Angel, non-Demon, non-Devil,
    /// non-Dragon creature" pushes four.
    pub not_subtypes: Option<Vec<SmallString>>,
    /// Every supertype here must be set on the object (AND). Use the
    /// bit constants on [`SupertypeSet`]: `SupertypeSet::LEGENDARY`,
    /// `SupertypeSet::BASIC`, `SupertypeSet::SNOW`, `SupertypeSet::WORLD`.
    pub supertypes: Option<SupertypeSet>,
    /// No supertype bit here may be set on the object. "nonlegendary
    /// creature" = `not_supertypes: SupertypeSet(SupertypeSet::LEGENDARY)`.
    pub not_supertypes: Option<SupertypeSet>,
    /// Every keyword here must be on the object (AND). Layer-aware:
    /// checked via [`GameState::has_keyword`], so Layer-6 grants
    /// ("target creature gains flying") and removals ("loses all
    /// abilities") are respected. Payload keywords (`Ward`,
    /// `Landwalk`) match by full equality including the payload; to ask for
    /// one whatever its payload, use [`Self::keyword_kind`].
    pub keywords: Option<Vec<KeywordAbility>>,
    /// At least one keyword here must be on the object (OR). Use for
    /// "creature with deathtouch, hexproof, reach, or trample" — where
    /// the AND-only [`Self::keywords`] can't express the disjunction.
    /// An empty Vec matches no object.
    pub keywords_any: Option<Vec<KeywordAbility>>,
    /// No keyword here may be on the object. "creature without flying"
    /// = `not_keywords: Some(vec![KeywordAbility::Flying])`.
    pub not_keywords: Option<Vec<KeywordAbility>>,
    /// A keyword of this kind must be on the object, whatever its number or
    /// cost: "creature with toxic". Layer-aware, as [`Self::keywords`] is.
    pub keyword_kind: Option<KeywordKind>,
    /// Combat-state constraint ("target attacking creature", "each
    /// blocking creature", "creature attacking you"). Read from
    /// [`GameState::combat`]; outside combat nothing is attacking or
    /// blocking, so every variant except `NotAttacking` matches no
    /// object.
    pub combat_status: Option<CombatStatusFilter>,
    /// What must be attached to the object: "equipped creatures you
    /// control", "a creature that's enchanted or equipped". Read from
    /// [`GameObject::attachments`] each time it is asked, whoever controls
    /// the attachment.
    pub attached: Option<AttachedFilter>,
    pub controller: Option<ControllerConstraint>,
    pub cmc_condition: Option<CmcCondition>,
    pub power_condition: Option<PtCondition>,
    pub toughness_condition: Option<PtCondition>,
    /// Compare the object's own power vs its own toughness (CR 208) —
    /// e.g. "creatures with toughness greater than power".
    pub pt_compare: Option<PtCompare>,
    /// CR 712 — "a double-faced card" (a transforming DFC). Read from
    /// the object's seeded `back_face_characteristics` (set at
    /// instantiation for transform backs, preserved across re-ids), so
    /// no registry lookup is needed. `Some(true)` = transforming DFC
    /// only; `Some(false)` = single-faced only. MDFC/Adventure/Split
    /// don't carry a transform back, so they read as not double-faced.
    pub is_double_faced: Option<bool>,
    pub name: Option<SmallString>,
    /// "Not named [name]".
    pub not_name: Option<SmallString>,
    /// "Another", of an object other than the source: not this one.
    pub not_object: Option<ObjectId>,
    pub is_token: Option<bool>,
    pub has_counter: Option<CounterKind>,
    /// "Without an egg counter on it": no counter of this kind.
    pub lacks_counter: Option<CounterKind>,
    /// "With a counter on it": at least one counter of any kind
    /// (Rishkar, Peema Renegade). Contrast [`Self::has_counter`], which
    /// names one kind.
    pub any_counter: bool,
    /// `Some(true)` = only commanders (CR 903.3 designation —
    /// Background statics); `Some(false)` = only non-commanders.
    pub is_commander: Option<bool>,
    /// A "permanent card" or "permanent spell" has at least one permanent
    /// type, so it is no instant or sorcery (CR 110.4a, 110.4b; A1.5jh).
    /// Nothing is asked of an object on the battlefield: whatever is there
    /// is a permanent (CR 110.1).
    pub permanent_card: bool,
    /// A card-supplied predicate. In a continuous effect's filter it reads
    /// only what [`crate::char_cache`]'s card-function read rule allows.
    pub custom: Option<fn(&GameObject, &GameState) -> bool>,
    /// "…, or [something else]": a second filter, for a list whose parts have
    /// nothing in common ("a Knight, Aura, Equipment, or legendary artifact
    /// card"). An object matches if either whole filter does, so what holds
    /// for the full list ("you control") has to be in both.
    pub or: Option<Box<ObjectFilter>>,
}

impl ObjectFilter {
    pub fn new() -> Self { Self::default() }

    /// Does this filter say nothing about the object: is every constraint
    /// unset? `exclude_source` is left out, since it compares the object
    /// with an ability's source and says nothing of what the object is;
    /// `only_source` is kept, since it names the one object that matches.
    /// `permanent_card` is left out: it says nothing of a permanent.
    /// Every field is named, so a new one cannot be forgotten here (A1.5hh).
    pub fn is_unconstrained(&self) -> bool {
        let Self {
            exclude_source: _, permanent_card: _, only_source,
            types, types_any, not_types, colors, not_colors, tapped,
            subtypes, subtypes_any, not_subtypes, supertypes, not_supertypes,
            keywords, keywords_any, not_keywords, keyword_kind, combat_status, attached, controller,
            cmc_condition, power_condition, toughness_condition, pt_compare,
            is_double_faced, name, not_name, not_object, is_token, has_counter, lacks_counter,
            any_counter, is_commander, custom, or: _,
        } = self;
        types.is_none() && types_any.is_none() && not_types.is_none()
            && colors.is_none() && not_colors.is_none() && tapped.is_none()
            && subtypes.is_none() && subtypes_any.is_none() && not_subtypes.is_none()
            && supertypes.is_none() && not_supertypes.is_none()
            && keywords.is_none() && keywords_any.is_none() && not_keywords.is_none()
            && keyword_kind.is_none()
            && combat_status.is_none() && attached.is_none() && controller.is_none()
            && cmc_condition.is_none() && power_condition.is_none()
            && toughness_condition.is_none() && pt_compare.is_none()
            && is_double_faced.is_none() && name.is_none() && not_name.is_none()
            && not_object.is_none() && is_token.is_none() && has_counter.is_none() && lacks_counter.is_none()
            && !*any_counter && is_commander.is_none()
            && custom.is_none() && !*only_source
    }

    /// "This creature" / "this permanent": the ability's own source and
    /// nothing else (A1.5is). `ObjectFilter::new()` as the source of a
    /// "whenever this creature deals damage" trigger matches every source.
    pub fn this_object() -> Self {
        Self { only_source: true, ..Self::default() }
    }

    /// Shorthand: "a creature". The spec-preferred builder entry point.
    pub fn creature() -> Self {
        Self { types: Some(TypeLine::CREATURE.into()), ..Self::default() }
    }

    /// Shorthand: "a permanent of any type". Of a card or a spell, "a
    /// permanent card" or "a permanent spell"; for any card, use
    /// [`Self::new`].
    pub fn permanent() -> Self { Self::default().permanent_card() }

    /// Builder: outside the battlefield, only a card or spell that is a
    /// permanent one: "a Rebel permanent card".
    pub fn permanent_card(mut self) -> Self {
        self.permanent_card = true;
        self
    }

    /// Builder: exclude only the source object, not other copies of its card.
    pub fn excluding_source(mut self) -> Self {
        self.exclude_source = true;
        self
    }

    /// Builder: "with a counter on it", whatever the counter's kind.
    pub fn with_any_counter(mut self) -> Self {
        self.any_counter = true;
        self
    }

    // The builders for types, supertypes and colors add up: each call keeps
    // what the calls before it said.

    /// Builder: require type bits, and those already required. "Artifact
    /// creature" = `creature().with_types(TypeLine::ARTIFACT.into())`.
    pub fn with_types(mut self, tl: TypeLine) -> Self {
        self.types = Some(self.types.unwrap_or_default() | tl);
        self
    }

    /// Builder: require at least one of the given type bits (OR).
    /// E.g. `with_types_any(INSTANT | SORCERY)` for Young Pyromancer-
    /// style "instant or sorcery" triggers. A second call widens the choice.
    pub fn with_types_any(mut self, tl: TypeLine) -> Self {
        self.types_any = Some(self.types_any.unwrap_or_default() | tl);
        self
    }

    /// Builder: exclude type bits, and those already excluded.
    pub fn without_types(mut self, tl: TypeLine) -> Self {
        self.not_types = Some(self.not_types.unwrap_or_default() | tl);
        self
    }

    /// Builder: require a controller constraint.
    pub fn controlled_by(mut self, c: ControllerConstraint) -> Self {
        self.controller = Some(c);
        self
    }

    /// Builder: require a color mask (all listed colors must be present).
    pub fn with_colors(mut self, colors: ColorSet) -> Self {
        self.colors = Some(self.colors.unwrap_or_default() | colors);
        self
    }

    // --- interner-free numeric / boolean refinements (Tier 1.2) -----
    // These let a generated resolver narrow a board-wide set without
    // touching the string interner, e.g. "destroy each creature with
    // mana value 3 or less", "each token", "each colorless creature".

    /// Builder: mana value ≤ `n`.
    pub fn with_max_cmc(mut self, n: u32) -> Self {
        self.cmc_condition = Some(CmcCondition::Le(n).and_earlier(self.cmc_condition));
        self
    }
    /// Builder: mana value ≥ `n`.
    pub fn with_min_cmc(mut self, n: u32) -> Self {
        self.cmc_condition = Some(CmcCondition::Ge(n).and_earlier(self.cmc_condition));
        self
    }
    /// Builder: mana value exactly `n`.
    pub fn with_exact_cmc(mut self, n: u32) -> Self {
        self.cmc_condition = Some(CmcCondition::Eq(n).and_earlier(self.cmc_condition));
        self
    }
    /// Builder: power ≥ `n`.
    pub fn with_min_power(mut self, n: i32) -> Self {
        self.power_condition = Some(PtCondition::Ge(n).and_earlier(self.power_condition));
        self
    }
    /// Builder: power ≤ `n`.
    pub fn with_max_power(mut self, n: i32) -> Self {
        self.power_condition = Some(PtCondition::Le(n).and_earlier(self.power_condition));
        self
    }
    /// Builder: compare the object's own power vs toughness (CR 208) —
    /// e.g. `with_pt_compare(PtCompare::ToughnessGreater)` for "toughness
    /// greater than power".
    pub fn with_pt_compare(mut self, cmp: PtCompare) -> Self {
        self.pt_compare = Some(cmp);
        self
    }
    /// Builder: only transforming double-faced cards (CR 712).
    pub fn double_faced(mut self) -> Self {
        self.is_double_faced = Some(true);
        self
    }
    /// Builder: toughness ≤ `n`.
    pub fn with_max_toughness(mut self, n: i32) -> Self {
        self.toughness_condition = Some(PtCondition::Le(n).and_earlier(self.toughness_condition));
        self
    }
    /// Builder: only tokens.
    pub fn tokens_only(mut self) -> Self {
        self.is_token = Some(true);
        self
    }
    /// Builder: only nontoken (card) permanents.
    pub fn nontoken(mut self) -> Self {
        self.is_token = Some(false);
        self
    }
    /// Builder: require an already-interned subtype symbol. Prefer
    /// [`crate::script::subtype_filter`] from a generated resolver —
    /// it resolves the symbol totally without interner access.
    pub fn with_subtype_sym(mut self, sym: SmallString) -> Self {
        self.subtypes.get_or_insert_with(Vec::new).push(sym);
        self
    }
    /// Builder: accept any of the given subtypes (OR). For
    /// "Human or Warrior creature" pass `vec![human_sym, warrior_sym]`.
    /// "Commander creatures" (CR 903.3 designation — Background
    /// statics). Inert in non-commander games (nothing carries the
    /// designation), which is the faithful reading.
    pub fn commander_only(mut self) -> Self {
        self.is_commander = Some(true);
        self
    }

    pub fn with_subtypes_any(mut self, syms: Vec<SmallString>) -> Self {
        self.subtypes_any = Some(syms);
        self
    }
    /// Builder: exclude a subtype (AND if called repeatedly).
    /// "non-Human creature" = `creature().without_subtype_sym(human)`;
    /// chain for "non-Angel, non-Demon, non-Devil, non-Dragon".
    pub fn without_subtype_sym(mut self, sym: SmallString) -> Self {
        self.not_subtypes.get_or_insert_with(Vec::new).push(sym);
        self
    }
    /// Builder: require supertype bits (AND). "Legendary creature" =
    /// `creature().with_supertypes(SupertypeSet(SupertypeSet::LEGENDARY))`.
    pub fn with_supertypes(mut self, st: SupertypeSet) -> Self {
        self.supertypes = Some(SupertypeSet(self.supertypes.unwrap_or_default().0 | st.0));
        self
    }
    /// Builder: forbid supertype bits. "nonlegendary creature" =
    /// `creature().without_supertypes(SupertypeSet(SupertypeSet::LEGENDARY))`.
    pub fn without_supertypes(mut self, st: SupertypeSet) -> Self {
        self.not_supertypes = Some(SupertypeSet(self.not_supertypes.unwrap_or_default().0 | st.0));
        self
    }
    /// Builder: exclude a color ("nonblack creature" =
    /// `creature().without_colors(ColorSet::black())`).
    pub fn without_colors(mut self, colors: ColorSet) -> Self {
        self.not_colors = Some(self.not_colors.unwrap_or_default() | colors);
        self
    }
    /// Builder: require a keyword (AND if called repeatedly). "creature
    /// with flying" = `creature().with_keyword(KeywordAbility::Flying)`.
    /// Layer-aware — granted keywords count, removed ones don't.
    pub fn with_keyword(mut self, kw: KeywordAbility) -> Self {
        self.keywords.get_or_insert_with(Vec::new).push(kw);
        self
    }
    /// Builder: accept any of the given keywords (OR). For "creature
    /// with deathtouch, hexproof, reach, or trample" pass all four.
    pub fn with_keywords_any(mut self, kws: Vec<KeywordAbility>) -> Self {
        self.keywords_any = Some(kws);
        self
    }
    /// Builder: exclude a keyword ("creature without flying" =
    /// `creature().without_keyword(KeywordAbility::Flying)`).
    pub fn without_keyword(mut self, kw: KeywordAbility) -> Self {
        self.not_keywords.get_or_insert_with(Vec::new).push(kw);
        self
    }
    /// Builder: require a keyword whatever its number or cost. "Creature
    /// with toxic" = `creature().with_keyword_kind(KeywordKind::Toxic)`.
    pub fn with_keyword_kind(mut self, kind: KeywordKind) -> Self {
        self.keyword_kind = Some(kind);
        self
    }
    /// What the filter asks that an effect of layer 4 or 6 can change.
    pub(crate) fn asks(&self) -> crate::layers::Traits {
        crate::layers::Traits {
            types: [self.types, self.types_any, self.not_types].iter().flatten().fold(0, |all, t| all | t.0),
            subtypes: self.subtypes.is_some() || self.subtypes_any.is_some() || self.not_subtypes.is_some(),
            supertypes: self.supertypes.is_some() || self.not_supertypes.is_some(),
            keywords: self.keywords.is_some() || self.keywords_any.is_some()
                || self.not_keywords.is_some() || self.keyword_kind.is_some(),
        }
    }
    /// Builder: only attacking creatures ("target attacking creature").
    pub fn attacking_only(mut self) -> Self {
        self.combat_status = Some(CombatStatusFilter::Attacking);
        self
    }
    /// Builder: only blocking creatures ("target blocking creature").
    pub fn blocking_only(mut self) -> Self {
        self.combat_status = Some(CombatStatusFilter::Blocking);
        self
    }
    /// Builder: attacking or blocking ("target attacking or blocking
    /// creature").
    pub fn attacking_or_blocking_only(mut self) -> Self {
        self.combat_status = Some(CombatStatusFilter::AttackingOrBlocking);
        self
    }
    /// Builder: attacking the filter's source controller ("creature
    /// attacking you").
    pub fn attacking_you_only(mut self) -> Self {
        self.combat_status = Some(CombatStatusFilter::AttackingYou);
        self
    }
    /// Builder: attacking a player, not a planeswalker or a battle:
    /// `You` for "creatures attack you", `Any` for "attack a player".
    pub fn attacking_player(mut self, who: ControllerConstraint) -> Self {
        self.combat_status = Some(CombatStatusFilter::AttackingPlayer(who));
        self
    }
    /// Builder: not attacking ("nonattacking creature").
    pub fn nonattacking_only(mut self) -> Self {
        self.combat_status = Some(CombatStatusFilter::NotAttacking);
        self
    }
    /// Builder: only *blocked* attackers ("target blocked creature").
    pub fn blocked_only(mut self) -> Self {
        self.combat_status = Some(CombatStatusFilter::Blocked);
        self
    }
    /// Builder: only what an Equipment is attached to ("equipped creatures
    /// you control" = `creature().equipped().controlled_by(You)`).
    pub fn equipped(mut self) -> Self {
        self.attached = Some(AttachedFilter::Equipment);
        self
    }
    /// Builder: only what an Aura is attached to ("enchanted creatures").
    pub fn enchanted(mut self) -> Self {
        self.attached = Some(AttachedFilter::Aura);
        self
    }
    /// Builder: "that's enchanted or equipped".
    pub fn enchanted_or_equipped(mut self) -> Self {
        self.attached = Some(AttachedFilter::AuraOrEquipment);
        self
    }
    /// Builder: a permanent of the commodity's artifact type ("sacrifice a
    /// Treasure", "Food you control"): the engine's own tokens, and any
    /// other permanent with the subtype, such as a Food card.
    pub fn commodity_kind(self, kind: crate::effects::CommodityToken) -> Self {
        self.with_subtype_sym(kind.subtype())
    }
    /// Builder: only tapped permanents.
    pub fn tapped_only(mut self) -> Self {
        self.tapped = Some(true);
        self
    }
    /// Builder: only untapped permanents.
    pub fn untapped_only(mut self) -> Self {
        self.tapped = Some(false);
        self
    }

    /// Does `obj` match this filter?
    ///
    /// `source_controller` disambiguates [`ControllerConstraint::You`] and
    /// [`ControllerConstraint::Opponent`]: "you" means
    /// `obj.controller == source_controller`.
    /// Source-relative filters require [`Self::matches_with_source`];
    /// omitting the source debug-asserts (and fails closed in release).
    pub fn matches(
        &self,
        obj: &GameObject,
        state: &GameState,
        source_controller: PlayerId,
    ) -> bool {
        self.matches_inner(obj, state, source_controller, false, None, crate::objects::NULL_OBJECT_ID)
    }

    /// BASE-characteristics variant of [`Self::matches`]: subtype /
    /// color / keyword / P/T predicates read the object's printed
    /// characteristics instead of the layer-computed ones. Use this for
    /// legacy base-only counts. Applicability inside the layer pipeline
    /// uses `matches_in_layer` with the values already computed there.
    /// Source-relative filters require [`Self::matches_base_with_source`].
    pub fn matches_base(
        &self,
        obj: &GameObject,
        state: &GameState,
        source_controller: PlayerId,
    ) -> bool {
        self.matches_inner(obj, state, source_controller, true, None, crate::objects::NULL_OBJECT_ID)
    }

    /// Match a target with its actual source, including after the source leaves.
    pub fn matches_with_source(
        &self, obj: &GameObject, state: &GameState,
        source: ObjectId, source_controller: PlayerId,
    ) -> bool {
        self.matches_inner(obj, state, source_controller, false, None, source)
    }

    /// Source-aware BASE-characteristics match for legacy counts and
    /// static consumers. Built-in predicates never re-enter the layers.
    pub fn matches_base_with_source(
        &self, obj: &GameObject, state: &GameState,
        source: ObjectId, source_controller: PlayerId,
    ) -> bool {
        self.matches_inner(obj, state, source_controller, true, None, source)
    }

    /// Match `id` as it is, or, if it has left, as it last existed with every
    /// effect then on it (CR 608.2h). `None` if nothing is known of it.
    pub(crate) fn matches_or_last_known(
        &self, id: ObjectId, state: &GameState,
        source: ObjectId, source_controller: PlayerId,
    ) -> Option<bool> {
        if let Some(o) = state.objects.get(id) {
            return Some(self.matches_with_source(o, state, source, source_controller));
        }
        let o = state.lki(id)?;
        let chars = state.last_known_characteristics(id).unwrap_or(&o.characteristics);
        Some(self.matches_in_layer(o, chars, state, source, source_controller))
    }

    /// Match the characteristics already computed at this point in a layer.
    /// Built-in predicates never re-enter the layer pipeline. The legacy
    /// `custom` callback retains its existing base/state-only contract.
    pub fn matches_in_layer(
        &self, obj: &GameObject, chars: &crate::objects::Characteristics,
        state: &GameState, source: ObjectId, source_controller: PlayerId,
    ) -> bool {
        self.matches_inner(obj, state, source_controller, true, Some(chars), source)
    }

    fn matches_inner(
        &self,
        obj: &GameObject,
        state: &GameState,
        source_controller: PlayerId,
        base_only: bool,
        in_flight: Option<&crate::objects::Characteristics>,
        source: ObjectId,
    ) -> bool {
        debug_assert!(!(self.exclude_source || self.only_source)
                || source != crate::objects::NULL_OBJECT_ID,
            "source-relative filter requires a source");
        if self.or.as_ref().is_some_and(|other|
            other.matches_inner(obj, state, source_controller, base_only, in_flight, source)) {
            return true;
        }
        if self.exclude_source && (source == crate::objects::NULL_OBJECT_ID || obj.id == source) {
            return false;
        }
        // A source that has left is known by the id it left with, as is its
        // snapshot, so the comparison holds for both.
        if self.only_source && (source == crate::objects::NULL_OBJECT_ID || obj.id != source) {
            return false;
        }
        let chars = in_flight.unwrap_or(&obj.characteristics);
        if self.permanent_card && !obj.zone.is_battlefield() && !chars.types.is_permanent() {
            return false;
        }
        // --- type bits: layer-aware when `!base_only` and a copy/type-changing
        // effect is in play (crewed Vehicles, animated lands — A1.5cm); base
        // characteristics (or LKI departure snapshot) otherwise. ---
        if self.types.is_some() || self.types_any.is_some() || self.not_types.is_some() {
            let types = if !base_only && state.may_change_types() {
                state.characteristics_view_through_l6(obj.id).map(|c| c.types)
            } else {
                None
            }.unwrap_or(chars.types);
            if let Some(required) = self.types {
                if (types.0 & required.0) != required.0 {
                    return false;
                }
            }
            if let Some(any) = self.types_any {
                if types.0 & any.0 == 0 {
                    return false;
                }
            }
            if let Some(forbidden) = self.not_types {
                if types.0 & forbidden.0 != 0 {
                    return false;
                }
            }
        }

        // --- colors: layer-aware when the object is in the state
        // (Layer-5 SetColor / AttachedCreatureAddColors count); base
        // characteristics otherwise. ---
        if self.colors.is_some() || self.not_colors.is_some() {
            let colors = if base_only { None } else {
                state.characteristics_view_through_l6(obj.id).map(|c| c.colors)
            }.unwrap_or(chars.colors);
            // All colors in the filter must be in the object.
            if let Some(required) = self.colors {
                if (colors.0 & required.0) != required.0 {
                    return false;
                }
            }
            // Color exclusion: none of these colors may be present.
            if let Some(excluded) = self.not_colors {
                if colors.0 & excluded.0 != 0 {
                    return false;
                }
            }
        }
        // --- tap state ---
        if let Some(want_tapped) = self.tapped {
            if obj.is_tapped() != want_tapped {
                return false;
            }
        }
        // --- commander designation (CR 903.3) — object-level flag,
        // not a layer property, so it reads the same in base mode ---
        if let Some(want_cmd) = self.is_commander {
            if obj.is_commander != want_cmd {
                return false;
            }
        }

        // --- subtypes: layer-aware when the object is in the state
        // (Layer-4 grants like AttachedCreatureAddSubtypes count for
        // tribal filters); base characteristics otherwise. Computed
        // once for all three predicate shapes. ---
        if self.subtypes.is_some() || self.subtypes_any.is_some()
            || self.not_subtypes.is_some()
        {
            let computed = if base_only { None } else {
                state.characteristics_view_through_l6(obj.id)
            };
            // CR 702.73a, 205.3: an object that is every creature type has
            // each creature type and no other subtype. It is no Forest,
            // Aura or Lesson unless it says so.
            let every = computed.as_ref()
                .map(|c| c.every_creature_type)
                .unwrap_or(chars.every_creature_type);
            let subtypes = computed.as_ref().map(|c| &c.subtypes)
                .unwrap_or(&chars.subtypes);
            let has = |s: SmallString| subtypes.contains(s)
                || (every && crate::types::is_rules_creature_type(s));
            // All required subtypes must be present.
            if self.subtypes.as_ref().is_some_and(|subs| !subs.iter().all(|s| has(*s))) {
                return false;
            }
            // subtypes_any: at least one must be present (OR). Empty
            // Vec matches no object (consistent with types_any=0).
            if self.subtypes_any.as_ref().is_some_and(|any| !any.iter().any(|s| has(*s))) {
                return false;
            }
            // Subtype exclusion: none of these may be present.
            if self.not_subtypes.as_ref().is_some_and(|no| no.iter().any(|s| has(*s))) {
                return false;
            }
        }
        // --- supertypes: layer-aware when `!base_only` and a Layer 1/4 effect
        // is in play (e.g. `ContinuousEffect::add_supertypes`). ---
        if self.supertypes.is_some() || self.not_supertypes.is_some() {
            let supertypes = if !base_only && state.may_change_types() {
                state.characteristics_view_through_l6(obj.id).map(|c| c.supertypes)
            } else {
                None
            }.unwrap_or(chars.supertypes);
            if let Some(required) = self.supertypes {
                if (supertypes.0 & required.0) != required.0 {
                    return false;
                }
            }
            if let Some(forbidden) = self.not_supertypes {
                if supertypes.0 & forbidden.0 != 0 {
                    return false;
                }
            }
        }

        // --- keywords: layer-aware via the state when the object is
        // registered there (grants and removals respected); base
        // characteristics otherwise (e.g. a hypothetical object not
        // yet in the state's object table). ---
        if self.keywords.is_some() || self.keywords_any.is_some() || self.not_keywords.is_some()
            || self.keyword_kind.is_some()
        {
            let computed = !base_only && state.objects.get(obj.id).is_some();
            let has = |kw: &KeywordAbility| -> bool {
                if computed { state.has_keyword(obj.id, kw) } else { chars.keywords.contains(kw) }
            };
            if let Some(kind) = self.keyword_kind {
                let has = if computed {
                    state.has_keyword_kind(obj.id, kind)
                } else {
                    chars.keywords.iter().any(|k| kind.includes(k))
                };
                if !has { return false; }
            }
            if let Some(kws) = &self.keywords {
                if !kws.iter().all(&has) {
                    return false;
                }
            }
            // Empty Vec matches no object (consistent with subtypes_any).
            if let Some(any) = &self.keywords_any {
                if !any.iter().any(&has) {
                    return false;
                }
            }
            if let Some(excluded) = &self.not_keywords {
                if excluded.iter().any(&has) {
                    return false;
                }
            }
        }

        // --- combat status (CR 506.2: attacking/blocking only have
        // meaning during combat; state.combat is None otherwise) ---
        if let Some(cs) = self.combat_status {
            let combat = state.combat.as_ref();
            let attacking = combat.is_some_and(|c| c.is_attacker(obj.id));
            let ok = match cs {
                CombatStatusFilter::Attacking => attacking,
                CombatStatusFilter::Blocking =>
                    combat.is_some_and(|c| c.is_blocker(obj.id)),
                CombatStatusFilter::AttackingOrBlocking =>
                    attacking || combat.is_some_and(|c| c.is_blocker(obj.id)),
                CombatStatusFilter::AttackingYou => combat
                    .and_then(|c| c.attacker(obj.id))
                    .is_some_and(|a| a.defending_player == source_controller),
                CombatStatusFilter::AttackingPlayer(who) => combat
                    .and_then(|c| c.attacker(obj.id))
                    .is_some_and(|a| a.defending_planeswalker.is_none()
                        && who.matches(a.defending_player, source_controller)),
                CombatStatusFilter::NotAttacking => !attacking,
                CombatStatusFilter::Blocked => combat
                    .and_then(|c| c.attacker(obj.id))
                    .is_some_and(|a| a.is_blocked),
            };
            if !ok {
                return false;
            }
        }

        // --- what is attached to it ---
        if self.attached.is_some_and(|what| !what.is_on(obj, state)) {
            return false;
        }

        // --- controller ---
        if let Some(ctrl) = &self.controller {
            if !ctrl.matches(obj.controller, source_controller) {
                return false;
            }
        }

        // --- CMC ---
        if let Some(cond) = &self.cmc_condition {
            // CR 202.3e: a spell's chosen X counts (A1.5q).
            if !cond.matches(state.mana_value_of(obj)) {
                return false;
            }
        }

        // --- P/T: layer-aware (A1.5cy). Computed and in-flight values
        // include their counters already; only the printed fallback, for a
        // base match or an object the state does not know, adds them. ---
        let checks_pt = self.power_condition.is_some() || self.toughness_condition.is_some()
            || self.pt_compare.is_some();
        let computed = if checks_pt && !base_only { state.pt_view(obj.id) } else { None };
        let fixed = |pt| match pt {
            Some(crate::types::PtValue::Fixed(n)) => Some(n),
            _ => None,
        };
        let power = || match in_flight.or(computed.as_deref()) {
            Some(c) => fixed(c.power),
            None => obj.raw_power_with_counters(None),
        };
        let toughness = || match in_flight.or(computed.as_deref()) {
            Some(c) => fixed(c.toughness),
            None => obj.raw_toughness_with_counters(None),
        };
        if let Some(cond) = &self.power_condition {
            match power() {
                Some(p) if cond.matches(p) => {}
                _ => return false,
            }
        }
        if let Some(cond) = &self.toughness_condition {
            match toughness() {
                Some(t) if cond.matches(t) => {}
                _ => return false,
            }
        }
        // --- power vs toughness (same-object compare; CR 208) ---
        if let Some(cmp) = &self.pt_compare {
            match (power(), toughness()) {
                (Some(p), Some(t)) if cmp.matches(p, t) => {}
                _ => return false,
            }
        }

        // --- name ---
        if self.not_name == Some(chars.name) { return false; }
        if self.not_object == Some(obj.id) { return false; }
        if let Some(name) = self.name {
            if chars.name != name {
                return false;
            }
        }

        // --- is_token: CR 111 — "nontoken creature" and "target
        // token" filters read the object's token flag. Set by
        // `Effect::CreateToken` / `Effect::CopyPermanent`.
        if let Some(required) = self.is_token {
            if obj.is_token != required {
                return false;
            }
        }

        // --- is_double_faced: CR 712 — a transforming DFC, marked by a
        // seeded back face (no registry lookup needed).
        if let Some(required) = self.is_double_faced {
            if obj.back_face_characteristics.is_some() != required {
                return false;
            }
        }

        if self.lacks_counter.is_some_and(|kind| obj.has_counter(kind)) { return false; }

        // --- has_counter ---
        if let Some(kind) = &self.has_counter {
            if !obj.has_counter(kind.clone()) {
                return false;
            }
        }
        if self.any_counter && !obj.has_any_counter() {
            return false;
        }

        // --- custom escape hatch ---
        if let Some(f) = self.custom {
            if !f(obj, state) {
                return false;
            }
        }

        true
    }
}

// =============================================================================
// Combat-state constraint
// =============================================================================

/// Combat-state filter for [`ObjectFilter::combat_status`]. One enum
/// (not separate bools) because "attacking or blocking" is a
/// disjunction the AND-only field set can't express.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CombatStatusFilter {
    /// Declared as an attacker in the current combat.
    Attacking,
    /// Declared as a blocker in the current combat.
    Blocking,
    /// Either of the above ("target attacking or blocking creature").
    AttackingOrBlocking,
    /// Attacking the filter's source controller (or a planeswalker /
    /// battle they control — CR 508.1: the defending player is who
    /// the attack was declared against). "creature attacking you".
    AttackingYou,
    /// Attacking a player, not a planeswalker or a battle: one this
    /// constraint allows, seen from the filter's source controller.
    /// "creatures attack you", "one or more of your opponents are attacked".
    AttackingPlayer(ControllerConstraint),
    /// NOT declared as an attacker ("nonattacking creature"). Matches
    /// everything outside combat.
    NotAttacking,
    /// A *blocked* attacker — declared as an attacker AND assigned at
    /// least one blocker (CR 509.1h). "target blocked creature" /
    /// "whenever a creature you control becomes blocked" effects that
    /// read state. Distinct from `Blocking`, which is the blocker side.
    Blocked,
}

// =============================================================================
// Attachments
// =============================================================================

/// What is attached to an object, for [`ObjectFilter::attached`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachedFilter {
    /// "Equipped" (CR 301.5).
    Equipment,
    /// "Enchanted" (CR 303.4).
    Aura,
    /// "Enchanted or equipped".
    AuraOrEquipment,
}

impl AttachedFilter {
    /// Is such an attachment on `obj` now? For an object that has left, on it
    /// as it left, whether or not the attachment has left too. What an
    /// attachment is comes from its own characteristics, as it does for the
    /// state-based actions, and never from the layers, so a continuous
    /// effect's filter may ask.
    pub(crate) fn is_on(self, obj: &GameObject, state: &GameState) -> bool {
        obj.attachments.iter().filter_map(|&id| state.object_or_lki(id)).any(|a| {
            let (equipment, aura) = (crate::sba::is_equipment(a), a.characteristics.is_aura);
            match self {
                Self::Equipment => equipment,
                Self::Aura => aura,
                Self::AuraOrEquipment => equipment || aura,
            }
        })
    }
}

// =============================================================================
// Controller / numeric constraints
// =============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControllerConstraint {
    You,
    Opponent,
    Any,
    Player(PlayerId),
}

impl ControllerConstraint {
    /// Is `obj_controller` permitted by this constraint, given that the
    /// source of the filter is controlled by `source_controller`?
    pub fn matches(&self, obj_controller: PlayerId, source_controller: PlayerId) -> bool {
        match self {
            Self::You        => obj_controller == source_controller,
            Self::Opponent   => obj_controller != source_controller,
            Self::Any        => true,
            Self::Player(p)  => obj_controller == *p,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmcCondition {
    Eq(u32), Le(u32), Ge(u32), Lt(u32), Gt(u32),
    /// From the first to the second, both included: "mana value 2 or 3".
    Between(u32, u32),
}

impl CmcCondition {
    pub fn matches(&self, cmc: u32) -> bool {
        match *self {
            Self::Eq(n) => cmc == n,
            Self::Le(n) => cmc <= n,
            Self::Ge(n) => cmc >= n,
            Self::Lt(n) => cmc <  n,
            Self::Gt(n) => cmc >  n,
            Self::Between(least, greatest) => (least..=greatest).contains(&cmc),
        }
    }

    /// The least and the greatest mana values that match; none do if the first
    /// is the greater.
    fn range(self) -> (u32, u32) {
        const NONE: (u32, u32) = (1, 0);
        match self {
            Self::Eq(n) => (n, n),
            Self::Le(n) => (u32::MIN, n),
            Self::Ge(n) => (n, u32::MAX),
            Self::Lt(n) => n.checked_sub(1).map_or(NONE, |n| (u32::MIN, n)),
            Self::Gt(n) => n.checked_add(1).map_or(NONE, |n| (n, u32::MAX)),
            Self::Between(least, greatest) => (least, greatest),
        }
    }

    /// Both conditions: what `earlier` asks, if anything, and this one.
    fn and_earlier(self, earlier: Option<Self>) -> Self {
        let Some(earlier) = earlier else { return self };
        let ((a, b), (c, d)) = (earlier.range(), self.range());
        Self::Between(a.max(c), b.min(d))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PtCondition {
    Eq(i32), Le(i32), Ge(i32), Lt(i32), Gt(i32),
    /// From the first to the second, both included.
    Between(i32, i32),
}

/// Compare a creature's OWN power against its OWN toughness (CR 208/107) —
/// "creatures with toughness greater than power", "power greater than
/// toughness", etc. Uses the same raw-power/raw-toughness-with-counters
/// read as [`PtCondition`] (the layer-aware upgrade will replace both at
/// once). Non-creatures (no power/toughness) never match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PtCompare {
    /// power > toughness
    PowerGreater,
    /// toughness > power
    ToughnessGreater,
    /// power == toughness
    Equal,
}

impl PtCompare {
    pub fn matches(&self, power: i32, toughness: i32) -> bool {
        match self {
            Self::PowerGreater => power > toughness,
            Self::ToughnessGreater => toughness > power,
            Self::Equal => power == toughness,
        }
    }
}

impl PtCondition {
    pub fn matches(&self, pt: i32) -> bool {
        match *self {
            Self::Eq(n) => pt == n,
            Self::Le(n) => pt <= n,
            Self::Ge(n) => pt >= n,
            Self::Lt(n) => pt <  n,
            Self::Gt(n) => pt >  n,
            Self::Between(least, greatest) => (least..=greatest).contains(&pt),
        }
    }

    /// The least and the greatest values that match; none do if the first
    /// is the greater.
    fn range(self) -> (i32, i32) {
        const NONE: (i32, i32) = (1, 0);
        match self {
            Self::Eq(n) => (n, n),
            Self::Le(n) => (i32::MIN, n),
            Self::Ge(n) => (n, i32::MAX),
            Self::Lt(n) => n.checked_sub(1).map_or(NONE, |n| (i32::MIN, n)),
            Self::Gt(n) => n.checked_add(1).map_or(NONE, |n| (n, i32::MAX)),
            Self::Between(least, greatest) => (least, greatest),
        }
    }

    /// Both conditions: what `earlier` asks, if anything, and this one.
    fn and_earlier(self, earlier: Option<Self>) -> Self {
        let Some(earlier) = earlier else { return self };
        let ((a, b), (c, d)) = (earlier.range(), self.range());
        Self::Between(a.max(c), b.min(d))
    }
}

// =============================================================================
// CR 608.2b — target recheck at resolution
// =============================================================================

/// Outcome of rechecking a single target at resolution time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetLegality {
    /// Still a legal target — apply effects normally.
    Legal,
    /// No longer legal (moved zone, gained hexproof, lost creature type,
    /// etc.). Per CR 608.2b, the effect is not applied to this target.
    Illegal,
}

/// Per CR 608.2b: when a spell or ability begins to resolve, recheck
/// each target. Returns one [`TargetLegality`] per entry in `selection`,
/// in the same order.
///
/// The caller (resolution pipeline in stack.rs, Task #11) uses this to:
/// - Apply each effect only to targets still marked `Legal`.
/// - If *every* target is `Illegal` *and* the spell or ability had at
///   least one target, the spell/ability fails to resolve and is
///   countered by the rules (CR 608.2b, last sentence).
///
/// `x_value` is required when the spell had an `X` in its targeting
/// count; it's ignored otherwise. The count itself is *not* rechecked
/// here — CR 608.2b concerns individual target legality.
pub fn validate_targets_on_resolution(
    requirement: &TargetRequirement,
    selection: &TargetSelection,
    state: &GameState,
    source: ObjectId,
    source_controller: PlayerId,
) -> Vec<TargetLegality> {
    requirement.legality_of(&selection.targets, state, source, source_controller)
}

/// Convenience: `true` if *all* chosen targets are still legal.
pub fn all_targets_still_legal(
    requirement: &TargetRequirement,
    selection: &TargetSelection,
    state: &GameState,
    source: ObjectId,
    source_controller: PlayerId,
) -> bool {
    validate_targets_on_resolution(requirement, selection, state, source, source_controller)
        .iter()
        .all(|l| *l == TargetLegality::Legal)
}

/// Convenience: `true` if the spell/ability should be countered by CR
/// 608.2b — i.e. it had at least one chosen target and none remain
/// legal. A clause with zero chosen targets (some "up to" clauses) is
/// not counter-worthy.
pub fn should_counter_due_to_illegal_targets(
    requirement: &TargetRequirement,
    selection: &TargetSelection,
    state: &GameState,
    source: ObjectId,
    source_controller: PlayerId,
) -> bool {
    if selection.is_empty() {
        return false;
    }
    validate_targets_on_resolution(requirement, selection, state, source, source_controller)
        .iter()
        .all(|l| *l == TargetLegality::Illegal)
}

// =============================================================================
// TargetChoice utility
// =============================================================================

impl TargetChoice {
    /// The `ObjectId` this choice refers to, if any. Player-only choices
    /// return `None`.
    pub fn object_id(&self) -> Option<ObjectId> {
        match self {
            Self::Object(id) => Some(*id),
            Self::ObjectOrPlayer(ObjectOrPlayer::Object(id)) => Some(*id),
            Self::Player(_)
            | Self::ObjectOrPlayer(ObjectOrPlayer::Player(_)) => None,
        }
    }

    /// Do both name the same object or the same player? A creature chosen
    /// for "target creature" and for "any target" is one target, written
    /// two ways.
    pub fn is_same_target(&self, other: &Self) -> bool {
        self.object_id() == other.object_id() && self.player_id() == other.player_id()
    }

    /// The `PlayerId` this choice refers to, if any.
    pub fn player_id(&self) -> Option<PlayerId> {
        match self {
            Self::Player(p) => Some(*p),
            Self::ObjectOrPlayer(ObjectOrPlayer::Player(p)) => Some(*p),
            Self::Object(_)
            | Self::ObjectOrPlayer(ObjectOrPlayer::Object(_)) => None,
        }
    }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    /// A1.5aw: a single-target selection prints and serializes exactly as
    /// before clause lengths existed, so transcripts, saved actions and the
    /// debug-formatted fingerprint of A2.2's recorded game are unchanged.
    #[test]
    fn single_target_selections_keep_their_printed_and_serialized_shape() {
        let legacy = TargetSelection { targets: vec![TargetChoice::Object(7)], clause_lengths: Vec::new() };
        assert_eq!(format!("{legacy:?}"), "TargetSelection { targets: [Object(7)] }");
        assert_eq!(serde_json::to_string(&legacy).unwrap(), r#"{"targets":[{"Object":7}]}"#);
        let back: TargetSelection = serde_json::from_str(r#"{"targets":[{"Object":7}]}"#).unwrap();
        assert_eq!(back, legacy, "an older saved selection loads");
        let multi = TargetSelection { targets: vec![TargetChoice::Object(7), TargetChoice::Object(8)], clause_lengths: vec![2] };
        assert_eq!(format!("{multi:?}"), "TargetSelection { targets: [Object(7), Object(8)], clause_lengths: [2] }");
        assert_eq!(serde_json::from_str::<TargetSelection>(&serde_json::to_string(&multi).unwrap()).unwrap(), multi);
    }

    use super::*;
    use crate::mana::ManaCost;
    use crate::objects::{Characteristics, GameObject};
    use crate::state::GameState;

    fn creature_chars(p: i32, t: i32) -> Characteristics {
        Characteristics {
            mana_cost: Some(ManaCost::parse("{1}{G}").unwrap()),
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(p)),
            toughness: Some(PtValue::Fixed(t)),
            ..Default::default()
        }
    }

    fn put_creature(
        state: &mut GameState,
        owner: PlayerId,
        controller: PlayerId,
        zone: Zone,
        p: i32,
        t: i32,
    ) -> ObjectId {
        let id = state.allocate_object_id();
        let mut obj = GameObject::new(id, owner, zone, /*card_id=*/ 1, creature_chars(p, t));
        obj.controller = controller;
        state.objects.insert(obj);
        id
    }

    /// "target opponent" (e.g. Soldevi Steam Beast) must reject targeting
    /// yourself — the outer controller constraint applies to PLAYER targets, not
    /// just object targets.
    #[test]
    fn player_target_honors_opponent_controller_constraint() {
        let s = GameState::new(2, 0);
        let req = TargetRequirement {
            filter: TargetFilter::Player,
            count: TargetCount::Exactly(1),
            controller: Some(ControllerConstraint::Opponent),
        };
        let src = crate::objects::NULL_OBJECT_ID;
        assert!(!req.matches_choice(&TargetChoice::Player(0), &s, src, 0),
            "opponent-only must reject targeting yourself");
        assert!(req.matches_choice(&TargetChoice::Player(1), &s, src, 0),
            "opponent-only must accept an opponent");
    }

    /// The `target_opponent()` convenience carries the opponent constraint, so
    /// "target opponent" cards (Hostile Investigator) can't point at their own
    /// controller — unlike `target_player()`.
    #[test]
    fn target_opponent_convenience_excludes_self() {
        let s = GameState::new(2, 0);
        let src = crate::objects::NULL_OBJECT_ID;
        let opp = TargetRequirement::target_opponent();
        assert!(!opp.matches_choice(&TargetChoice::Player(0), &s, src, 0),
            "target_opponent() rejects yourself");
        assert!(opp.matches_choice(&TargetChoice::Player(1), &s, src, 0),
            "target_opponent() accepts an opponent");
        // The plain player target still permits self-targeting.
        let any = TargetRequirement::target_player();
        assert!(any.matches_choice(&TargetChoice::Player(0), &s, src, 0),
            "target_player() still allows yourself");
    }

    fn put_sorcery(state: &mut GameState, owner: PlayerId, zone: Zone) -> ObjectId {
        let id = state.allocate_object_id();
        let chars = Characteristics {
            mana_cost: Some(ManaCost::parse("{2}{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::SORCERY.into(),
            ..Default::default()
        };
        state.objects.insert(GameObject::new(id, owner, zone, /*card_id=*/ 2, chars));
        id
    }

    fn put_planeswalker(state: &mut GameState, controller: PlayerId) -> ObjectId {
        let id = state.allocate_object_id();
        let chars = Characteristics {
            types: TypeLine::PLANESWALKER.into(),
            loyalty: Some(3),
            ..Default::default()
        };
        let mut obj = GameObject::new(id, controller, Zone::Battlefield, 3, chars);
        obj.controller = controller;
        state.objects.insert(obj);
        // Direct arena insert bypasses after_enter_battlefield, so
        // place the PW's loyalty counters here to match the post-ETB
        // state the real pipeline would produce.
        state.objects.get_mut(id).unwrap()
            .add_counters(crate::types::CounterKind::Loyalty, 3);
        id
    }

    // --- CmcCondition / PtCondition ------------------------------------------

    #[test]
    fn ability_on_stack_targets_ability_entries_only() {
        let mut s = GameState::new(2, 0);
        // A creature source on the battlefield + its activated ability
        // on the stack (entry id distinct from any object).
        let src = put_creature(&mut s, 1, 1, Zone::Battlefield, 2, 2);
        let entry_id = s.allocate_object_id();
        s.stack.push(crate::stack::StackEntry::new_activated_ability(
            entry_id, src, 1, /*card_id=*/ 0, /*ability_id=*/ 0,
            "test ability".into(), TargetSelection::new(), Vec::new(), None,
        ));

        let activated_only = TargetFilter::AbilityOnStack {
            activated: true, triggered: false, source_filter: None,
        };
        let choice = TargetChoice::Object(entry_id);
        assert!(activated_only.matches(&choice, &s, crate::objects::NULL_OBJECT_ID, 0));
        // Triggered-only filter rejects an activated entry.
        let triggered_only = TargetFilter::AbilityOnStack {
            activated: false, triggered: true, source_filter: None,
        };
        assert!(!triggered_only.matches(&choice, &s, crate::objects::NULL_OBJECT_ID, 0));
        // Source filter: "from a noncreature source" rejects it.
        let noncreature_src = TargetFilter::AbilityOnStack {
            activated: true, triggered: false,
            source_filter: Some(ObjectFilter::new()
                .without_types(TypeLine::CREATURE.into())),
        };
        assert!(!noncreature_src.matches(&choice, &s, crate::objects::NULL_OBJECT_ID, 0));
        // Candidate enumeration finds the entry id.
        let cands = activated_only.enumerate_legal(&s, crate::objects::NULL_OBJECT_ID, 0);
        assert_eq!(cands, vec![TargetChoice::Object(entry_id)]);
    }

    #[test]
    fn cmc_condition_matches_each_variant() {
        assert!(CmcCondition::Eq(3).matches(3));
        assert!(!CmcCondition::Eq(3).matches(4));
        assert!(CmcCondition::Le(3).matches(3));
        assert!(CmcCondition::Le(3).matches(0));
        assert!(!CmcCondition::Le(3).matches(4));
        assert!(CmcCondition::Ge(3).matches(3));
        assert!(!CmcCondition::Ge(3).matches(2));
        assert!(CmcCondition::Lt(3).matches(2));
        assert!(!CmcCondition::Lt(3).matches(3));
        assert!(CmcCondition::Gt(3).matches(4));
        assert!(!CmcCondition::Gt(3).matches(3));
    }

    #[test]
    fn pt_condition_handles_negative() {
        assert!(PtCondition::Le(0).matches(-1));
        assert!(PtCondition::Le(0).matches(0));
        assert!(!PtCondition::Le(0).matches(1));
        assert!(PtCondition::Gt(-1).matches(0));
    }

    // --- ControllerConstraint ------------------------------------------------

    #[test]
    fn controller_you_and_opponent() {
        assert!(ControllerConstraint::You.matches(0, 0));
        assert!(!ControllerConstraint::You.matches(1, 0));
        assert!(ControllerConstraint::Opponent.matches(1, 0));
        assert!(!ControllerConstraint::Opponent.matches(0, 0));
    }

    #[test]
    fn controller_any_and_specific_player() {
        assert!(ControllerConstraint::Any.matches(0, 0));
        assert!(ControllerConstraint::Any.matches(1, 0));
        assert!(ControllerConstraint::Player(2).matches(2, 0));
        assert!(!ControllerConstraint::Player(2).matches(1, 0));
    }

    // --- TargetCount ---------------------------------------------------------

    #[test]
    fn target_count_exactly_and_up_to() {
        assert!(TargetCount::Exactly(2).is_valid_count(2, None));
        assert!(!TargetCount::Exactly(2).is_valid_count(1, None));
        assert!(TargetCount::UpTo(3).is_valid_count(0, None));
        assert!(TargetCount::UpTo(3).is_valid_count(3, None));
        assert!(!TargetCount::UpTo(3).is_valid_count(4, None));
        assert!(TargetCount::Any.is_valid_count(99, None));
    }

    #[test]
    fn target_count_x_requires_x_value() {
        assert!(!TargetCount::X.is_valid_count(3, None));
        assert!(TargetCount::X.is_valid_count(3, Some(3)));
        assert!(!TargetCount::X.is_valid_count(3, Some(2)));
        assert!(!TargetCount::UpToX.is_valid_count(0, None));
        assert!(TargetCount::UpToX.is_valid_count(0, Some(3)));
        assert!(TargetCount::UpToX.is_valid_count(3, Some(3)));
        assert!(!TargetCount::UpToX.is_valid_count(4, Some(3)));
    }

    // --- ObjectFilter.matches ------------------------------------------------

    #[test]
    fn object_filter_default_matches_everything() {
        let mut s = GameState::new(2, 0);
        let id = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        let obj = s.objects.get(id).unwrap();
        let f = ObjectFilter::new();
        assert!(f.matches(obj, &s, 0));
    }

    #[test]
    fn object_filter_types_required_bits() {
        let mut s = GameState::new(2, 0);
        let c_id = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        let p_id = put_planeswalker(&mut s, 0);

        let creature_only = ObjectFilter::creature();
        assert!(creature_only.matches(s.objects.get(c_id).unwrap(), &s, 0));
        assert!(!creature_only.matches(s.objects.get(p_id).unwrap(), &s, 0));
    }

    #[test]
    fn object_filter_not_types_excludes() {
        let mut s = GameState::new(2, 0);
        let c_id = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);

        // "noncreature" — exclude CREATURE bit
        let f = ObjectFilter::new().without_types(TypeLine::CREATURE.into());
        assert!(!f.matches(s.objects.get(c_id).unwrap(), &s, 0));
    }

    /// A second call of a type, supertype or color builder keeps the first.
    #[test]
    fn object_filter_builders_add_up() {
        let [a, c, l] = [TypeLine::ARTIFACT, TypeLine::CREATURE, TypeLine::LAND].map(TypeLine);
        let (w, u) = (ColorSet::white(), ColorSet::blue());
        let [basic, legendary] = [SupertypeSet::BASIC, SupertypeSet::LEGENDARY].map(SupertypeSet);
        let f = ObjectFilter::creature().with_types(a)
            .with_types_any(a).with_types_any(l)
            .without_types(l).without_types(c)
            .with_colors(w).with_colors(u)
            .without_colors(u).without_colors(w)
            .with_supertypes(basic).with_supertypes(legendary)
            .without_supertypes(legendary).without_supertypes(basic);
        assert_eq!((f.types, f.types_any, f.not_types), (Some(a | c), Some(a | l), Some(l | c)));
        assert_eq!((f.colors, f.not_colors), (Some(w | u), Some(w | u)));
        let both = Some(SupertypeSet(SupertypeSet::BASIC | SupertypeSet::LEGENDARY));
        assert_eq!((f.supertypes, f.not_supertypes), (both, both));
    }

    #[test]
    fn object_filter_colors_requires_all() {
        let mut s = GameState::new(2, 0);
        let id = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        // creature is green
        let green = ObjectFilter::new().with_colors(ColorSet::green());
        let red   = ObjectFilter::new().with_colors(ColorSet::red());
        assert!( green.matches(s.objects.get(id).unwrap(), &s, 0));
        assert!(!red.matches(s.objects.get(id).unwrap(), &s, 0));
    }

    #[test]
    fn object_filter_controller_you_vs_opponent() {
        let mut s = GameState::new(2, 0);
        let mine   = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        let theirs = put_creature(&mut s, 1, 1, Zone::Battlefield, 2, 2);

        let you = ObjectFilter::new().controlled_by(ControllerConstraint::You);
        let opp = ObjectFilter::new().controlled_by(ControllerConstraint::Opponent);

        assert!( you.matches(s.objects.get(mine).unwrap(),   &s, 0));
        assert!(!you.matches(s.objects.get(theirs).unwrap(), &s, 0));
        assert!(!opp.matches(s.objects.get(mine).unwrap(),   &s, 0));
        assert!( opp.matches(s.objects.get(theirs).unwrap(), &s, 0));
    }

    /// "Mana value 2 or 3", "1/1": a second bound on a number keeps the
    /// first, whichever is said first.
    #[test]
    fn object_filter_bounds_add_up() {
        let (f, cmc) = (ObjectFilter::new, |f: ObjectFilter| (0..=5).filter(|&n| f.cmc_condition.unwrap().matches(n)).collect::<Vec<_>>());
        assert_eq!(cmc(f().with_min_cmc(2).with_max_cmc(3)), [2, 3]);
        assert_eq!(cmc(f().with_max_cmc(3).with_min_cmc(2)), [2, 3]);
        assert_eq!(cmc(f().with_max_cmc(1).with_max_cmc(3)), [0, 1]);
        assert_eq!(cmc(f().with_max_cmc(3).with_exact_cmc(2)), [2]);
        assert!(cmc(f().with_max_cmc(1).with_min_cmc(2)).is_empty());
        let filter = f().with_min_power(-1).with_max_power(1).with_max_toughness(4).with_max_toughness(2);
        let (power, toughness) = (filter.power_condition.unwrap(), filter.toughness_condition.unwrap());
        assert_eq!((-3..=5).filter(|&n| power.matches(n)).collect::<Vec<_>>(), [-1, 0, 1]);
        assert_eq!((0..=5).filter(|&n| toughness.matches(n)).collect::<Vec<_>>(), [0, 1, 2]);
        // One bound stays as it is said.
        assert_eq!(f().with_max_cmc(3).cmc_condition, Some(CmcCondition::Le(3)));
        // What lies beyond the last number is nothing.
        for (never, any) in [(CmcCondition::Lt(0), CmcCondition::Ge(0)), (CmcCondition::Gt(u32::MAX), CmcCondition::Ge(0))] {
            assert!([0, 1, u32::MAX].iter().all(|&n| !never.and_earlier(Some(any)).matches(n) && !any.and_earlier(Some(never)).matches(n)));
        }
        for never in [PtCondition::Lt(i32::MIN), PtCondition::Gt(i32::MAX)] {
            assert!([i32::MIN, 0, 1, i32::MAX].iter().all(|&n| !never.and_earlier(Some(PtCondition::Ge(i32::MIN))).matches(n)));
        }
    }

    #[test]
    fn object_filter_cmc_condition() {
        let mut s = GameState::new(2, 0);
        let id = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        // creature has CMC 2 from {1}{G}

        let le2 = ObjectFilter { cmc_condition: Some(CmcCondition::Le(2)), ..Default::default() };
        let eq3 = ObjectFilter { cmc_condition: Some(CmcCondition::Eq(3)), ..Default::default() };
        assert!( le2.matches(s.objects.get(id).unwrap(), &s, 0));
        assert!(!eq3.matches(s.objects.get(id).unwrap(), &s, 0));
    }

    #[test]
    fn object_filter_power_toughness_conditions() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 0, Zone::Battlefield, 3, 4);

        let p_ge3 = ObjectFilter {
            power_condition: Some(PtCondition::Ge(3)),
            ..Default::default()
        };
        let t_lt3 = ObjectFilter {
            toughness_condition: Some(PtCondition::Lt(3)),
            ..Default::default()
        };
        assert!( p_ge3.matches(s.objects.get(c).unwrap(), &s, 0));
        assert!(!t_lt3.matches(s.objects.get(c).unwrap(), &s, 0));
    }

    #[test]
    fn object_filter_pt_compare_power_vs_toughness() {
        let mut s = GameState::new(2, 0);
        let wide = put_creature(&mut s, 0, 0, Zone::Battlefield, 4, 2); // power > toughness
        let tall = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 5); // toughness > power
        let sq = put_creature(&mut s, 0, 0, Zone::Battlefield, 3, 3);   // equal
        let sorc = put_sorcery(&mut s, 0, Zone::Hand(0));               // no P/T

        let tough = ObjectFilter::default().with_pt_compare(PtCompare::ToughnessGreater);
        let pow = ObjectFilter::default().with_pt_compare(PtCompare::PowerGreater);
        let eq = ObjectFilter::default().with_pt_compare(PtCompare::Equal);

        assert!( tough.matches(s.objects.get(tall).unwrap(), &s, 0));
        assert!(!tough.matches(s.objects.get(wide).unwrap(), &s, 0));
        assert!(!tough.matches(s.objects.get(sq).unwrap(), &s, 0));
        assert!( pow.matches(s.objects.get(wide).unwrap(), &s, 0));
        assert!( eq.matches(s.objects.get(sq).unwrap(), &s, 0));
        // Non-creatures (no power/toughness) never match a pt compare.
        assert!(!tough.matches(s.objects.get(sorc).unwrap(), &s, 0));
    }

    #[test]
    fn object_filter_double_faced() {
        let mut s = GameState::new(2, 0);
        let dfc = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        s.objects.get_mut(dfc).unwrap().back_face_characteristics =
            Some(Characteristics::default());
        let plain = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);

        let f = ObjectFilter::creature().double_faced();
        assert!( f.matches(s.objects.get(dfc).unwrap(), &s, 0));
        assert!(!f.matches(s.objects.get(plain).unwrap(), &s, 0));
        // Some(false) = single-faced only.
        let single = ObjectFilter { is_double_faced: Some(false), ..Default::default() };
        assert!(!single.matches(s.objects.get(dfc).unwrap(), &s, 0));
        assert!( single.matches(s.objects.get(plain).unwrap(), &s, 0));
    }

    #[test]
    fn object_filter_pt_fails_on_non_creature() {
        // A sorcery has no power; a power condition should reject it.
        let mut s = GameState::new(2, 0);
        let id = put_sorcery(&mut s, 0, Zone::Hand(0));

        let f = ObjectFilter {
            power_condition: Some(PtCondition::Ge(0)),
            ..Default::default()
        };
        assert!(!f.matches(s.objects.get(id).unwrap(), &s, 0));
    }

    #[test]
    fn attached_filters_ask_what_is_attached_now() {
        use crate::layers::{ContinuousEffect, Duration};
        let mut s = GameState::new(2, 0);
        let put = |s: &mut GameState, types: u16, is_aura: bool| {
            let id = s.allocate_object_id();
            let chars = Characteristics {
                types: TypeLine(types), is_aura,
                power: Some(crate::types::PtValue::Fixed(1)), toughness: Some(crate::types::PtValue::Fixed(1)),
                ..Default::default()
            };
            s.objects.insert(GameObject::new(id, 0, Zone::Battlefield, 0, chars));
            id
        };
        let [host, other] = [0, 1].map(|_| put(&mut s, TypeLine::CREATURE, false));
        let equipment = put(&mut s, TypeLine::ARTIFACT, false);
        let aura = put(&mut s, TypeLine::ENCHANTMENT, true);
        s.add_continuous_effect(ContinuousEffect::pump(host, host, 1, 0, Duration::WhileSourceEquipped));
        let on = |s: &mut GameState, attachment: ObjectId, to: Option<ObjectId>| {
            for id in [host, other] { s.objects.get_mut(id).unwrap().attachments.retain(|&a| a != attachment); }
            s.objects.get_mut(attachment).unwrap().attached_to = to;
            if let Some(id) = to { s.objects.get_mut(id).unwrap().attachments.push(attachment); }
        };
        // Equipped, enchanted, either; and the pump that lasts while it is equipped.
        let asks = |s: &GameState, id: ObjectId| {
            let is = |f: ObjectFilter| f.matches(s.objects.get(id).unwrap(), s, 0);
            (is(ObjectFilter::creature().equipped()), is(ObjectFilter::creature().enchanted()),
                is(ObjectFilter::creature().enchanted_or_equipped()), s.computed_power(id))
        };
        assert_eq!(asks(&s, host), (false, false, false, Some(1)));
        on(&mut s, aura, Some(host));
        assert_eq!(asks(&s, host), (false, true, true, Some(1)));
        on(&mut s, equipment, Some(host));
        assert_eq!(asks(&s, host), (true, true, true, Some(2)));
        on(&mut s, equipment, Some(other));
        assert_eq!(asks(&s, host), (false, true, true, Some(1)));
        assert_eq!(asks(&s, other), (true, false, true, Some(1)));
        on(&mut s, equipment, None);
        assert_eq!(asks(&s, other), (false, false, false, Some(1)));
        assert!(!ObjectFilter::default().equipped().is_unconstrained());
    }

    #[test]
    fn object_filter_has_counter() {
        let mut s = GameState::new(2, 0);
        let id = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        s.objects.get_mut(id).unwrap()
            .add_counters(CounterKind::PlusOnePlusOne, 1);

        let with = ObjectFilter {
            has_counter: Some(CounterKind::PlusOnePlusOne),
            ..Default::default()
        };
        let with_other = ObjectFilter {
            has_counter: Some(CounterKind::Loyalty),
            ..Default::default()
        };
        assert!( with.matches(s.objects.get(id).unwrap(), &s, 0));
        assert!(!with_other.matches(s.objects.get(id).unwrap(), &s, 0));
    }

    #[test]
    fn object_filter_types_any_or_mask() {
        // "instant or sorcery" — a type-OR the primary types mask
        // (AND) can't express. Young Pyromancer's trigger filter
        // rides on this field.
        let mut s = GameState::new(2, 0);
        let sorc = put_sorcery(&mut s, 0, Zone::Stack);
        let creature = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        let instant_id = {
            let id = s.allocate_object_id();
            let chars = Characteristics {
                mana_cost: Some(ManaCost::parse("{R}").unwrap()),
                colors: ColorSet::red(),
                types: TypeLine::INSTANT.into(),
                ..Default::default()
            };
            s.objects.insert(GameObject::new(id, 0, Zone::Stack, 3, chars));
            id
        };

        let instant_or_sorcery = ObjectFilter::new()
            .with_types_any(TypeLine(TypeLine::INSTANT | TypeLine::SORCERY));
        assert!( instant_or_sorcery.matches(s.objects.get(sorc).unwrap(), &s, 0));
        assert!( instant_or_sorcery.matches(s.objects.get(instant_id).unwrap(), &s, 0));
        assert!(!instant_or_sorcery.matches(s.objects.get(creature).unwrap(), &s, 0),
            "creature has neither instant nor sorcery bit");
    }

    #[test]
    fn object_filter_types_any_composes_with_types_and_not_types() {
        // AND + OR + NOT all compose: require CREATURE, at least one
        // of CREATURE|ARTIFACT, exclude LAND. A plain creature passes
        // all three conjuncts.
        let mut s = GameState::new(2, 0);
        let creature = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        let sorc = put_sorcery(&mut s, 0, Zone::Stack);

        let f = ObjectFilter::new()
            .with_types(TypeLine::CREATURE.into())
            .with_types_any(TypeLine(TypeLine::CREATURE | TypeLine::ARTIFACT))
            .without_types(TypeLine::LAND.into());
        assert!(f.matches(s.objects.get(creature).unwrap(), &s, 0));
        // Sorcery fails the CREATURE AND-mask first; separately it
        // would also fail the types_any OR-mask.
        assert!(!f.matches(s.objects.get(sorc).unwrap(), &s, 0));
    }

    #[test]
    fn object_filter_types_any_empty_mask_matches_nothing() {
        // types_any of 0 bits has no way to succeed — matches no
        // object. Regression guard: the check uses `& mask != 0`, not
        // `& mask == mask`.
        let mut s = GameState::new(2, 0);
        let creature = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);

        let f = ObjectFilter { types_any: Some(TypeLine(0)), ..Default::default() };
        assert!(!f.matches(s.objects.get(creature).unwrap(), &s, 0));
    }

    #[test]
    fn object_filter_subtypes_any_disjunction() {
        // "Human or Warrior creature" — neither subtype alone is a
        // requirement; the object must have AT LEAST one.
        let mut s = GameState::new(2, 0);
        let mut reg = crate::registry::CardRegistry::new();
        let human   = reg.interner_mut().intern("Human");
        let warrior = reg.interner_mut().intern("Warrior");
        let elf     = reg.interner_mut().intern("Elf");

        let mk = |subs: &[SmallString], state: &mut GameState| -> ObjectId {
            let id = state.allocate_object_id();
            let mut subtypes = crate::types::SubtypeSet::default();
            for s in subs { subtypes.0.insert(*s); }
            let chars = Characteristics {
                types: TypeLine::CREATURE.into(),
                subtypes,
                power: Some(crate::types::PtValue::Fixed(1)),
                toughness: Some(crate::types::PtValue::Fixed(1)),
                ..Default::default()
            };
            state.objects.insert(GameObject::new(id, 0, Zone::Battlefield, 1, chars));
            id
        };
        let h_only = mk(&[human], &mut s);
        let w_only = mk(&[warrior], &mut s);
        let e_only = mk(&[elf], &mut s);

        let f = ObjectFilter::creature()
            .with_subtypes_any(vec![human, warrior]);
        assert!( f.matches(s.objects.get(h_only).unwrap(), &s, 0));
        assert!( f.matches(s.objects.get(w_only).unwrap(), &s, 0));
        assert!(!f.matches(s.objects.get(e_only).unwrap(), &s, 0),
            "elf has neither subtype in the disjunction");
    }

    #[test]
    fn object_filter_supertypes_legendary_and_excluded() {
        let mut s = GameState::new(2, 0);
        let mk = |state: &mut GameState, legendary: bool| -> ObjectId {
            let id = state.allocate_object_id();
            let mut sts = SupertypeSet::default();
            if legendary { sts = SupertypeSet::new().with(SupertypeSet::LEGENDARY); }
            let chars = Characteristics {
                types: TypeLine::CREATURE.into(),
                supertypes: sts,
                power: Some(crate::types::PtValue::Fixed(1)),
                toughness: Some(crate::types::PtValue::Fixed(1)),
                ..Default::default()
            };
            state.objects.insert(GameObject::new(id, 0, Zone::Battlefield, 1, chars));
            id
        };
        let legendary_id = mk(&mut s, true);
        let mundane_id   = mk(&mut s, false);

        let legendary_only = ObjectFilter::creature()
            .with_supertypes(SupertypeSet::new().with(SupertypeSet::LEGENDARY));
        assert!( legendary_only.matches(s.objects.get(legendary_id).unwrap(), &s, 0));
        assert!(!legendary_only.matches(s.objects.get(mundane_id).unwrap(), &s, 0));

        let nonlegendary_only = ObjectFilter::creature()
            .without_supertypes(SupertypeSet::new().with(SupertypeSet::LEGENDARY));
        assert!(!nonlegendary_only.matches(s.objects.get(legendary_id).unwrap(), &s, 0));
        assert!( nonlegendary_only.matches(s.objects.get(mundane_id).unwrap(), &s, 0));
    }

    #[test]
    fn object_filter_subtype_exclusion() {
        let mut s = GameState::new(2, 0);
        // SmallString ids are arbitrary in a bare test state; 7 = "Human",
        // 9 = "Wizard" by fiat.
        let human: SmallString = 7;
        let wizard: SmallString = 9;
        let mk = |state: &mut GameState, subs: &[SmallString]| -> ObjectId {
            let id = state.allocate_object_id();
            let mut st = SubtypeSet::default();
            for s in subs { st.0.insert(*s); }
            let chars = Characteristics {
                types: TypeLine::CREATURE.into(),
                subtypes: st,
                ..Default::default()
            };
            state.objects.insert(GameObject::new(id, 0, Zone::Battlefield, 1, chars));
            id
        };
        let human_wizard = mk(&mut s, &[human, wizard]);
        let plain_wizard = mk(&mut s, &[wizard]);
        let untyped      = mk(&mut s, &[]);

        let non_human = ObjectFilter::creature().without_subtype_sym(human);
        assert!(!non_human.matches(s.objects.get(human_wizard).unwrap(), &s, 0));
        assert!( non_human.matches(s.objects.get(plain_wizard).unwrap(), &s, 0));
        assert!( non_human.matches(s.objects.get(untyped).unwrap(),      &s, 0));

        // Chained exclusions AND together (Power Word Kill shape).
        let neither = ObjectFilter::creature()
            .without_subtype_sym(human)
            .without_subtype_sym(wizard);
        assert!(!neither.matches(s.objects.get(plain_wizard).unwrap(), &s, 0));
        assert!( neither.matches(s.objects.get(untyped).unwrap(),      &s, 0));

        // Composes with a positive subtype requirement: "non-Human Wizard".
        let nonhuman_wizard = ObjectFilter::creature()
            .with_subtype_sym(wizard)
            .without_subtype_sym(human);
        assert!(!nonhuman_wizard.matches(s.objects.get(human_wizard).unwrap(), &s, 0));
        assert!( nonhuman_wizard.matches(s.objects.get(plain_wizard).unwrap(), &s, 0));
        assert!(!nonhuman_wizard.matches(s.objects.get(untyped).unwrap(),      &s, 0));
    }

    #[test]
    fn object_filter_keywords_layer_aware_and_excluded() {
        use crate::effects::KeywordAbility;
        let mut s = GameState::new(2, 0);
        let flyer    = put_creature(&mut s, 0, 0, Zone::Battlefield, 1, 1);
        let grounded = put_creature(&mut s, 0, 0, Zone::Battlefield, 1, 1);
        s.objects.get_mut(flyer).unwrap()
            .characteristics.keywords.push(KeywordAbility::Flying);

        let with_flying = ObjectFilter::creature().with_keyword(KeywordAbility::Flying);
        assert!( with_flying.matches(s.objects.get(flyer).unwrap(),    &s, 0));
        assert!(!with_flying.matches(s.objects.get(grounded).unwrap(), &s, 0));

        // "without flying" — the exclusion mirror.
        let without_flying = ObjectFilter::creature().without_keyword(KeywordAbility::Flying);
        assert!(!without_flying.matches(s.objects.get(flyer).unwrap(),    &s, 0));
        assert!( without_flying.matches(s.objects.get(grounded).unwrap(), &s, 0));

        // Layer-aware: a Layer-6 grant makes the grounded creature match.
        s.add_continuous_effect(crate::layers::ContinuousEffect::grant_keyword(
            0, grounded, KeywordAbility::Flying, crate::layers::Duration::EndOfTurn,
        ));
        assert!( with_flying.matches(s.objects.get(grounded).unwrap(),    &s, 0));
        assert!(!without_flying.matches(s.objects.get(grounded).unwrap(), &s, 0));
    }

    #[test]
    fn object_filter_keywords_any_disjunction() {
        use crate::effects::KeywordAbility;
        let mut s = GameState::new(2, 0);
        let trampler = put_creature(&mut s, 0, 0, Zone::Battlefield, 1, 1);
        let vanilla  = put_creature(&mut s, 0, 0, Zone::Battlefield, 1, 1);
        s.objects.get_mut(trampler).unwrap()
            .characteristics.keywords.push(KeywordAbility::Trample);

        // Mwonvuli Beast Tracker — "deathtouch, hexproof, reach, or trample".
        let f = ObjectFilter::creature().with_keywords_any(vec![
            KeywordAbility::Deathtouch, KeywordAbility::Hexproof,
            KeywordAbility::Reach, KeywordAbility::Trample,
        ]);
        assert!( f.matches(s.objects.get(trampler).unwrap(), &s, 0));
        assert!(!f.matches(s.objects.get(vanilla).unwrap(),  &s, 0));

        // Empty disjunction matches nothing (consistent with subtypes_any).
        let empty = ObjectFilter::creature().with_keywords_any(vec![]);
        assert!(!empty.matches(s.objects.get(trampler).unwrap(), &s, 0));
    }

    /// A1.5nb: "with toxic" is any toxic. Granted ones count and lost ones
    /// don't, and a creature that has left is known by what it last had.
    #[test]
    fn object_filter_keyword_kind_ignores_the_value() {
        use crate::effects::{KeywordAbility, KeywordKind};
        use crate::layers::{ContinuousEffect, Duration};
        let cost = |c: &str| crate::mana::ManaCost::parse(c).unwrap();
        let kinds = [
            (KeywordKind::Toxic, [KeywordAbility::Toxic(1), KeywordAbility::Toxic(3)]),
            (KeywordKind::Modular, [KeywordAbility::Modular(1), KeywordAbility::Modular(6)]),
            (KeywordKind::Cycling, [KeywordAbility::Cycling(cost("{2}")),
                KeywordAbility::typecycling(cost("{U}"), crate::effects::CyclingFor::BASIC_LAND)]),
            (KeywordKind::Flashback, [KeywordAbility::Flashback(cost("{2}{U}")), KeywordAbility::Flashback(cost("{1}{B}"))]),
        ];
        for (kind, own) in &kinds {
            let f = ObjectFilter::creature().with_keyword_kind(*kind);
            assert!(!f.is_unconstrained());
            for (_, keywords) in &kinds {
                for keyword in keywords {
                    let mut s = GameState::new(2, 0);
                    let printed = put_creature(&mut s, 0, 0, Zone::Battlefield, 1, 1);
                    s.objects.get_mut(printed).unwrap().characteristics.keywords.push(keyword.clone());
                    let granted = put_creature(&mut s, 0, 0, Zone::Battlefield, 1, 1);
                    let matches = |s: &GameState, id| f.matches(s.objects.get(id).unwrap(), s, 0);
                    let expected = own.contains(keyword);
                    assert_eq!(matches(&s, printed), expected, "{kind:?}: {keyword:?}");
                    assert!(!matches(&s, granted), "{kind:?}");

                    let turn = Duration::EndOfTurn;
                    s.add_continuous_effect(ContinuousEffect::grant_keyword(0, granted, keyword.clone(), turn));
                    assert_eq!(matches(&s, granted), expected, "{kind:?}: granted {keyword:?}");
                    s.add_continuous_effect(ContinuousEffect::lose_all_abilities(0, printed, turn));
                    assert!(!matches(&s, printed), "{kind:?}: lost {keyword:?}");

                    s.move_object_to_zone(granted, Zone::Graveyard(0), crate::events::MoveCause::StateBasedAction);
                    assert!(s.objects.get(granted).is_none());
                    assert_eq!(f.matches_or_last_known(granted, &s, crate::objects::NULL_OBJECT_ID, 0),
                        Some(expected), "{kind:?}: {keyword:?}, as it left");
                }
            }
        }
    }

    #[test]
    fn target_filter_blocking_pairing_variants() {
        use crate::combat::{AttackerInfo, BlockerInfo, CombatState};
        let mut s = GameState::new(2, 0);
        // P0's `knight` attacks; P1 blocks with `blocker_a`. P1's
        // `other_atk` attacks separately, blocked by P0's `mine`.
        let knight    = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        let blocker_a = put_creature(&mut s, 1, 1, Zone::Battlefield, 2, 2);
        let other_atk = put_creature(&mut s, 1, 1, Zone::Battlefield, 2, 2);
        let mine      = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        let bystander = put_creature(&mut s, 1, 1, Zone::Battlefield, 2, 2);

        let blocking = TargetFilter::CreatureBlockingSource;
        let either   = TargetFilter::CreatureBlockingOrBlockedBySource;

        // Outside combat: nothing pairs.
        assert!(!blocking.matches(&TargetChoice::Object(blocker_a), &s, knight, 0));

        let mut combat = CombatState::new();
        combat.attackers.push(AttackerInfo {
            object_id: knight, defending_player: 1,
            defending_planeswalker: None,
            blocked_by: vec![blocker_a], is_blocked: true,
        });
        combat.attackers.push(AttackerInfo {
            object_id: other_atk, defending_player: 0,
            defending_planeswalker: None,
            blocked_by: vec![mine], is_blocked: true,
        });
        combat.blockers.push(BlockerInfo { object_id: blocker_a, blocking: knight });
        combat.blockers.push(BlockerInfo { object_id: mine, blocking: other_atk });
        s.combat = Some(combat);

        // "Target creature blocking [knight]": only its own blocker.
        assert!( blocking.matches(&TargetChoice::Object(blocker_a), &s, knight, 0));
        assert!(!blocking.matches(&TargetChoice::Object(mine),      &s, knight, 0));
        assert!(!blocking.matches(&TargetChoice::Object(bystander), &s, knight, 0));

        // "Blocking or blocked by [mine]" (Lesser Werewolf on a blocker):
        // the attacker it blocks qualifies; unrelated combatants don't.
        assert!( either.matches(&TargetChoice::Object(other_atk), &s, mine, 0));
        assert!(!either.matches(&TargetChoice::Object(knight),    &s, mine, 0));
        assert!(!either.matches(&TargetChoice::Object(blocker_a), &s, mine, 0));

        // enumerate_legal agrees with matches.
        let found = blocking.enumerate_legal(&s, knight, 0);
        assert_eq!(found, vec![TargetChoice::Object(blocker_a)]);

        // Script accessors expose the same pairing.
        assert_eq!(crate::script::blockers_of(&s, knight), vec![blocker_a]);
        assert_eq!(crate::script::attackers_blocked_by(&s, mine), vec![other_atk]);
    }

    #[test]
    fn object_filter_combat_status_variants() {
        use crate::combat::{AttackerInfo, BlockerInfo, CombatState};
        let mut s = GameState::new(2, 0);
        // P0 attacks P1 with two creatures; P1 blocks one and keeps
        // one home.
        let atk_vs_p1  = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        let atk_vs_p0_ = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        let blocker    = put_creature(&mut s, 1, 1, Zone::Battlefield, 2, 2);
        let bystander  = put_creature(&mut s, 1, 1, Zone::Battlefield, 2, 2);

        let attacking    = ObjectFilter::creature().attacking_only();
        let blocking     = ObjectFilter::creature().blocking_only();
        let in_combat    = ObjectFilter::creature().attacking_or_blocking_only();
        let attacking_me = ObjectFilter::creature().attacking_you_only();
        let nonattacking = ObjectFilter::creature().nonattacking_only();
        let blocked      = ObjectFilter::creature().blocked_only();

        // Outside combat: nothing attacks/blocks; NotAttacking matches all.
        assert!(!attacking.matches(s.objects.get(atk_vs_p1).unwrap(), &s, 1));
        assert!(!in_combat.matches(s.objects.get(blocker).unwrap(), &s, 1));
        assert!(nonattacking.matches(s.objects.get(atk_vs_p1).unwrap(), &s, 1));

        let mut combat = CombatState::new();
        combat.attackers.push(AttackerInfo {
            object_id: atk_vs_p1, defending_player: 1,
            defending_planeswalker: None,
            blocked_by: vec![blocker], is_blocked: true,
        });
        combat.attackers.push(AttackerInfo {
            object_id: atk_vs_p0_, defending_player: 1,
            defending_planeswalker: None,
            blocked_by: Vec::new(), is_blocked: false,
        });
        combat.blockers.push(BlockerInfo { object_id: blocker, blocking: atk_vs_p1 });
        s.combat = Some(combat);

        assert!( attacking.matches(s.objects.get(atk_vs_p1).unwrap(), &s, 1));
        assert!(!attacking.matches(s.objects.get(blocker).unwrap(),   &s, 1));
        assert!(!attacking.matches(s.objects.get(bystander).unwrap(), &s, 1));

        assert!( blocking.matches(s.objects.get(blocker).unwrap(),   &s, 1));
        assert!(!blocking.matches(s.objects.get(atk_vs_p1).unwrap(), &s, 1));

        assert!( in_combat.matches(s.objects.get(atk_vs_p1).unwrap(), &s, 1));
        assert!( in_combat.matches(s.objects.get(blocker).unwrap(),   &s, 1));
        assert!(!in_combat.matches(s.objects.get(bystander).unwrap(), &s, 1));

        // "attacking you": true for P1 (the defender), false for P0.
        assert!( attacking_me.matches(s.objects.get(atk_vs_p1).unwrap(), &s, 1));
        assert!(!attacking_me.matches(s.objects.get(atk_vs_p1).unwrap(), &s, 0));

        // "attack a player": whose is seen from the source's controller, and
        // a planeswalker is no player.
        let at = |s: &GameState, who, you| ObjectFilter::creature().attacking_player(who)
            .matches(s.objects.get(atk_vs_p1).unwrap(), s, you);
        use ControllerConstraint::{Any, Opponent, You};
        assert_eq!([You, Opponent, Any].map(|who| at(&s, who, 1)), [true, false, true]);
        assert_eq!([You, Opponent, Any].map(|who| at(&s, who, 0)), [false, true, true]);
        assert!(!ObjectFilter::creature().attacking_player(Any).matches(s.objects.get(blocker).unwrap(), &s, 1));
        let mut walker = s.clone();
        walker.combat.as_mut().unwrap().attackers[0].defending_planeswalker = Some(bystander);
        assert_eq!([You, Opponent, Any].map(|who| at(&walker, who, 1)), [false; 3]);
        assert!(attacking_me.matches(walker.objects.get(atk_vs_p1).unwrap(), &walker, 1));

        assert!(!nonattacking.matches(s.objects.get(atk_vs_p1).unwrap(), &s, 1));
        assert!( nonattacking.matches(s.objects.get(bystander).unwrap(), &s, 1));

        // "blocked": true only for the attacker that has a blocker assigned.
        assert!( blocked.matches(s.objects.get(atk_vs_p1).unwrap(),  &s, 1),
            "atk_vs_p1 is blocked by `blocker`");
        assert!(!blocked.matches(s.objects.get(atk_vs_p0_).unwrap(), &s, 1),
            "atk_vs_p0_ attacks unblocked");
        assert!(!blocked.matches(s.objects.get(blocker).unwrap(),    &s, 1),
            "the blocker itself is not a *blocked* creature");
    }

    #[test]
    fn object_filter_custom_predicate() {
        fn is_even_id(o: &GameObject, _: &GameState) -> bool { o.id % 2 == 0 }
        let mut s = GameState::new(2, 0);
        let odd_id  = put_creature(&mut s, 0, 0, Zone::Battlefield, 1, 1);
        // force an even id
        let even_id = put_creature(&mut s, 0, 0, Zone::Battlefield, 1, 1);
        assert!(odd_id % 2 == 1 && even_id % 2 == 0,
            "test setup expects ids 1 and 2");

        let f = ObjectFilter { custom: Some(is_even_id), ..Default::default() };
        assert!(!f.matches(s.objects.get(odd_id).unwrap(),  &s, 0));
        assert!( f.matches(s.objects.get(even_id).unwrap(), &s, 0));
    }

    // --- TargetFilter.matches ------------------------------------------------

    #[test]
    fn target_filter_creature_only_legal_for_battlefield_creatures() {
        let mut s = GameState::new(2, 0);
        let on_bf = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        let in_gy = put_creature(&mut s, 0, 0, Zone::Graveyard(0), 2, 2);

        let f = TargetFilter::Creature;
        assert!( f.matches(&TargetChoice::Object(on_bf), &s, crate::objects::NULL_OBJECT_ID, 0));
        assert!(!f.matches(&TargetChoice::Object(in_gy), &s, crate::objects::NULL_OBJECT_ID, 0));
    }

    #[test]
    fn target_filter_creature_rejects_player_choice() {
        let s = GameState::new(2, 0);
        let f = TargetFilter::Creature;
        assert!(!f.matches(&TargetChoice::Player(0), &s, crate::objects::NULL_OBJECT_ID, 0));
    }

    #[test]
    fn target_filter_player_rejects_out_of_range_or_dead() {
        let mut s = GameState::new(2, 0);
        assert!(TargetFilter::Player.matches(&TargetChoice::Player(0), &s, crate::objects::NULL_OBJECT_ID, 0));

        s.player_mut(1).has_lost = true;
        assert!(!TargetFilter::Player.matches(&TargetChoice::Player(1), &s, crate::objects::NULL_OBJECT_ID, 0));
        // Out-of-range
        assert!(!TargetFilter::Player.matches(&TargetChoice::Player(9), &s, crate::objects::NULL_OBJECT_ID, 0));
    }

    /// "You" and "an opponent" are read against the controller passed in;
    /// a player who has lost is neither.
    #[test]
    fn target_filter_player_is_reads_the_controller() {
        use crate::objects::NULL_OBJECT_ID as NONE;
        let mut s = GameState::new(3, 0);
        let you = TargetFilter::PlayerIs(ControllerConstraint::You);
        let foe = TargetFilter::PlayerIs(ControllerConstraint::Opponent);
        let players = |f: &TargetFilter, s: &GameState, c| (0..3)
            .filter(|p| f.matches(&TargetChoice::Player(*p), s, NONE, c)).collect::<Vec<_>>();
        let listed = |f: &TargetFilter, s: &GameState, c| f.enumerate_legal(s, NONE, c);
        assert_eq!(players(&you, &s, 1), vec![1]);
        assert_eq!(players(&foe, &s, 1), vec![0, 2]);
        assert_eq!(listed(&foe, &s, 1), vec![TargetChoice::Player(0), TargetChoice::Player(2)]);
        s.player_mut(2).has_lost = true;
        assert_eq!(players(&foe, &s, 1), vec![0]);
        assert_eq!(listed(&foe, &s, 1), vec![TargetChoice::Player(0)]);
        assert!(players(&you, &s, 2).is_empty());
        assert!(!you.matches(&TargetChoice::Object(1), &s, NONE, 1));
    }

    #[test]
    fn target_filter_creature_or_player_accepts_either() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        let f = TargetFilter::CreatureOrPlayer;

        assert!(f.matches(&TargetChoice::ObjectOrPlayer(
            ObjectOrPlayer::Object(c)), &s, crate::objects::NULL_OBJECT_ID, 0));
        assert!(f.matches(&TargetChoice::ObjectOrPlayer(
            ObjectOrPlayer::Player(1)), &s, crate::objects::NULL_OBJECT_ID, 0));
    }

    #[test]
    fn target_filter_any_target_includes_planeswalkers() {
        let mut s = GameState::new(2, 0);
        let pw = put_planeswalker(&mut s, 0);

        assert!(TargetFilter::AnyTarget.matches(
            &TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(pw)), &s,
            crate::objects::NULL_OBJECT_ID, 0));
        // Creature-or-player rejects the bare planeswalker
        assert!(!TargetFilter::CreatureOrPlayer.matches(
            &TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(pw)), &s,
            crate::objects::NULL_OBJECT_ID, 0));
    }

    /// "Any other target": everything any target is, but not the source,
    /// however the choice is written.
    #[test]
    fn any_other_target_leaves_out_the_source() {
        let mut s = GameState::new(2, 0);
        let mut bear = || put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        let (me, other) = (bear(), bear());
        let f = TargetFilter::AnyTarget.other_than_source();
        let object = |id| TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id));
        let listed = f.enumerate_legal(&s, me, 0);
        assert_eq!(listed.len(), 3);
        assert!(listed.contains(&object(other)) && !listed.contains(&object(me)));
        for id in [me, other] {
            for choice in [object(id), TargetChoice::Object(id)] {
                assert_eq!(f.matches(&choice, &s, me, 0), id == other);
            }
        }
        // It says nothing of earlier targets, and the other form nothing of the source.
        let earlier = TargetFilter::AnyTarget.other_than_earlier_targets();
        assert!(!f.bars_earlier_targets() && earlier.clone().other_than_source().bars_earlier_targets());
        assert_eq!(earlier.enumerate_legal(&s, me, 0).len(), 4);
    }

    #[test]
    fn target_filter_spell_requires_stack_zone() {
        let mut s = GameState::new(2, 0);
        let in_hand  = put_sorcery(&mut s, 0, Zone::Hand(0));
        let on_stack = put_sorcery(&mut s, 0, Zone::Stack);

        let f = TargetFilter::Spell(ObjectFilter::new());
        assert!(!f.matches(&TargetChoice::Object(in_hand),  &s, crate::objects::NULL_OBJECT_ID, 0));
        assert!( f.matches(&TargetChoice::Object(on_stack), &s, crate::objects::NULL_OBJECT_ID, 0));
    }

    #[test]
    fn a_permanent_off_the_battlefield_is_a_card_or_spell_of_a_permanent_type() {
        let mut s = GameState::new(2, 0);
        let mut check = |zone, types: u16| {
            let id = s.allocate_object_id();
            let chars = Characteristics { types: TypeLine(types), ..Default::default() };
            s.objects.insert(GameObject::new(id, 0, zone, 1, chars));
            ObjectFilter::permanent().matches(s.objects.get(id).unwrap(), &s, 0)
        };
        for zone in [Zone::Graveyard(0), Zone::Hand(0), Zone::Library(0), Zone::Exile, Zone::Stack] {
            for t in [TypeLine::CREATURE, TypeLine::LAND, TypeLine::ARTIFACT, TypeLine::ENCHANTMENT,
                TypeLine::PLANESWALKER, TypeLine::BATTLE]
            {
                assert!(check(zone, t), "{zone:?} {t}");
            }
            assert!(!check(zone, TypeLine::INSTANT) && !check(zone, TypeLine::SORCERY), "{zone:?}");
        }
        // On the battlefield it asks nothing, as before.
        assert!(check(Zone::Battlefield, 0));
        assert!(ObjectFilter::permanent().is_unconstrained());
    }

    #[test]
    fn target_filter_card_in_graveyard_any_owner() {
        let mut s = GameState::new(2, 0);
        let mine   = put_creature(&mut s, 0, 0, Zone::Graveyard(0), 2, 2);
        let theirs = put_creature(&mut s, 1, 1, Zone::Graveyard(1), 2, 2);
        let on_bf  = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);

        // "target creature card in a graveyard"
        let f = TargetFilter::Card {
            zone: Zone::Graveyard(0), // any owner thanks to same_kind
            filter: ObjectFilter::creature(),
        };
        assert!( f.matches(&TargetChoice::Object(mine),   &s, crate::objects::NULL_OBJECT_ID, 0));
        assert!( f.matches(&TargetChoice::Object(theirs), &s, crate::objects::NULL_OBJECT_ID, 0));
        assert!(!f.matches(&TargetChoice::Object(on_bf),  &s, crate::objects::NULL_OBJECT_ID, 0));
    }

    // --- TargetFilter.enumerate_legal ---------------------------------------

    #[test]
    fn enumerate_legal_creature_battlefield_only() {
        let mut s = GameState::new(2, 0);
        put_creature(&mut s, 0, 0, Zone::Battlefield, 1, 1);
        put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        put_creature(&mut s, 0, 0, Zone::Graveyard(0), 3, 3);

        let legals = TargetFilter::Creature.enumerate_legal(&s, crate::objects::NULL_OBJECT_ID, 0);
        assert_eq!(legals.len(), 2);
    }

    #[test]
    fn enumerate_legal_players_excludes_dead() {
        let mut s = GameState::new(3, 0);
        s.player_mut(1).has_lost = true;
        let legals = TargetFilter::Player.enumerate_legal(&s, crate::objects::NULL_OBJECT_ID, 0);
        let ids: Vec<_> = legals.iter().filter_map(|c| c.player_id()).collect();
        assert_eq!(ids, vec![0, 2]);
    }

    // --- TargetRequirement --------------------------------------------------

    /// Ward does NOT affect target legality (CR 702.21a makes it a
    /// triggered ability). The Ward trigger synthesizes from the
    /// [`GameEvent::BecomesTarget`] event emitted at cast/activate
    /// time and resolves as its own stack object. End-to-end
    /// pay-vs-decline tests live in
    /// `engine::resolution_choice_framework_tests::ward_*`.
    #[test]
    fn ward_does_not_block_targeting() {
        use crate::effects::KeywordAbility;
        use crate::mana::ManaCost;
        let mut s = GameState::new(2, 0);
        let theirs = put_creature(&mut s, 1, 1, Zone::Battlefield, 2, 2);
        s.objects.get_mut(theirs).unwrap().characteristics.keywords
            .push(KeywordAbility::Ward(ManaCost::parse("{2}").unwrap()));

        let req = TargetRequirement::target_creature();
        assert!(req.matches_choice(&TargetChoice::Object(theirs), &s, crate::objects::NULL_OBJECT_ID, 0),
            "Ward must not short-circuit targeting — spell can be cast, \
             Ward fires at resolution");
        assert!(req.matches_choice(&TargetChoice::Object(theirs), &s, crate::objects::NULL_OBJECT_ID, 1));
    }

    #[test]
    fn hexproof_blocks_opponent_targeting() {
        use crate::effects::KeywordAbility;
        let mut s = GameState::new(2, 0);
        let theirs = put_creature(&mut s, 1, 1, Zone::Battlefield, 2, 2);
        s.objects.get_mut(theirs).unwrap().characteristics.keywords
            .push(KeywordAbility::Hexproof);

        let req = TargetRequirement::target_creature();
        // From player 0's spell (opponent): rejected.
        assert!(!req.matches_choice(&TargetChoice::Object(theirs), &s, crate::objects::NULL_OBJECT_ID, 0));
        // From the creature's own controller (player 1): still OK.
        assert!(req.matches_choice(&TargetChoice::Object(theirs), &s, crate::objects::NULL_OBJECT_ID, 1));
    }

    /// CR 702.18a: shroud stops every player's spells and abilities, the
    /// controller's too; CR 113.6: only while it is a permanent.
    #[test]
    fn shroud_blocks_targeting_by_either_player_on_the_battlefield_only() {
        use crate::effects::KeywordAbility;
        let mut s = GameState::new(2, 0);
        let theirs = put_creature(&mut s, 1, 1, Zone::Battlefield, 2, 2);
        let spell = put_creature(&mut s, 1, 1, Zone::Stack, 2, 2);
        for id in [theirs, spell] {
            s.objects.get_mut(id).unwrap().characteristics.keywords.push(KeywordAbility::Shroud);
        }
        let req = TargetRequirement::target_creature();
        for p in 0..2 {
            assert!(!req.matches_choice(&TargetChoice::Object(theirs), &s, crate::objects::NULL_OBJECT_ID, p),
                "player {p} cannot target the shrouded permanent");
        }
        let counter = TargetRequirement {
            filter: TargetFilter::Spell(ObjectFilter::default()),
            ..TargetRequirement::target_creature()
        };
        assert!(counter.matches_choice(&TargetChoice::Object(spell), &s, crate::objects::NULL_OBJECT_ID, 0),
            "a creature spell with shroud can be targeted on the stack");
    }

    #[test]
    fn protection_blocks_matching_source_targeting_uncontroller_gated() {
        use crate::effects::{KeywordAbility, ProtectionQuality};
        use crate::types::{Color, ColorSet};
        let mut s = GameState::new(2, 0);
        // A creature with protection from red.
        let pro = put_creature(&mut s, 1, 1, Zone::Battlefield, 2, 2);
        s.objects.get_mut(pro).unwrap().characteristics.keywords
            .push(KeywordAbility::Protection(ProtectionQuality::Color(Color::Red)));
        // A red and a green source object (stand-ins for spells on the stack).
        let red_src = put_creature(&mut s, 0, 0, Zone::Stack, 1, 1);
        s.objects.get_mut(red_src).unwrap().characteristics.colors = ColorSet::red();
        let green_src = put_creature(&mut s, 0, 0, Zone::Stack, 1, 1);
        s.objects.get_mut(green_src).unwrap().characteristics.colors = ColorSet::green();

        let req = TargetRequirement::target_creature();
        // Red source → rejected (fine-grained color match, was a TODO).
        assert!(!req.matches_choice(&TargetChoice::Object(pro), &s, red_src, 0));
        // Green source → allowed (protection from red doesn't match green).
        assert!(req.matches_choice(&TargetChoice::Object(pro), &s, green_src, 0));
        // NOT controller-gated: the protected creature's OWN controller's
        // red source is rejected too (CR 702.16e, unlike Hexproof).
        assert!(!req.matches_choice(&TargetChoice::Object(pro), &s, red_src, 1));
    }

    #[test]
    fn target_requirement_outer_controller_overrides() {
        // "target creature you control" using the outer controller field.
        let mut s = GameState::new(2, 0);
        let mine   = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        let theirs = put_creature(&mut s, 1, 1, Zone::Battlefield, 2, 2);

        let req = TargetRequirement {
            filter: TargetFilter::Creature,
            count: TargetCount::Exactly(1),
            controller: Some(ControllerConstraint::You),
        };
        assert!( req.matches_choice(&TargetChoice::Object(mine),   &s, crate::objects::NULL_OBJECT_ID, 0));
        assert!(!req.matches_choice(&TargetChoice::Object(theirs), &s, crate::objects::NULL_OBJECT_ID, 0));
    }

    #[test]
    fn target_requirement_is_satisfied_count_and_filter() {
        let mut s = GameState::new(2, 0);
        let a = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        let b = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);

        let req = TargetRequirement::target_creature();
        let ok = TargetSelection { targets: vec![TargetChoice::Object(a)], clause_lengths: Vec::new() };
        let wrong_count = TargetSelection {
            targets: vec![TargetChoice::Object(a), TargetChoice::Object(b)], clause_lengths: Vec::new(),
        };

        assert!(req.is_satisfied(&ok, &s, crate::objects::NULL_OBJECT_ID, 0, None));
        assert!(!req.is_satisfied(&wrong_count, &s, crate::objects::NULL_OBJECT_ID, 0, None));
    }

    #[test]
    fn target_requirement_x_count_matches_x_value() {
        let mut s = GameState::new(2, 0);
        let a = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        let b = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);

        // "X target creatures" with X=2
        let req = TargetRequirement {
            filter: TargetFilter::Creature,
            count: TargetCount::X,
            controller: None,
        };
        let sel = TargetSelection {
            targets: vec![TargetChoice::Object(a), TargetChoice::Object(b)], clause_lengths: Vec::new(),
        };
        assert!(req.is_satisfied(&sel, &s, crate::objects::NULL_OBJECT_ID, 0, Some(2)));
        assert!(!req.is_satisfied(&sel, &s, crate::objects::NULL_OBJECT_ID, 0, Some(1)));
    }

    // --- CR 608.2b: target recheck at resolution ----------------------------

    #[test]
    fn resolution_recheck_all_legal_returns_all_legal() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        let req = TargetRequirement::target_creature();
        let sel = TargetSelection { targets: vec![TargetChoice::Object(c)], clause_lengths: Vec::new() };

        let legals = validate_targets_on_resolution(&req, &sel, &s, crate::objects::NULL_OBJECT_ID, 0);
        assert_eq!(legals, vec![TargetLegality::Legal]);
        assert!(all_targets_still_legal(&req, &sel, &s, crate::objects::NULL_OBJECT_ID, 0));
        assert!(!should_counter_due_to_illegal_targets(&req, &sel, &s, crate::objects::NULL_OBJECT_ID, 0));
    }

    #[test]
    fn resolution_recheck_target_leaves_battlefield() {
        // Classic scenario: Lightning Bolt the creature, it gets blinked
        // with Ephemerate in response. By resolution time the target is
        // a different object at a different zone — illegal.
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        let req = TargetRequirement::target_creature();
        let sel = TargetSelection { targets: vec![TargetChoice::Object(c)], clause_lengths: Vec::new() };

        // Move it to exile mid-resolution.
        s.objects.set_zone(c, Zone::Exile);

        let legals = validate_targets_on_resolution(&req, &sel, &s, crate::objects::NULL_OBJECT_ID, 0);
        assert_eq!(legals, vec![TargetLegality::Illegal]);
        assert!(should_counter_due_to_illegal_targets(&req, &sel, &s, crate::objects::NULL_OBJECT_ID, 0));
    }

    #[test]
    fn resolution_recheck_mixed_legal_and_illegal() {
        // A multi-target spell where some targets are still legal.
        let mut s = GameState::new(2, 0);
        let a = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);
        let b = put_creature(&mut s, 0, 0, Zone::Battlefield, 2, 2);

        let req = TargetRequirement {
            filter: TargetFilter::Creature,
            count: TargetCount::Exactly(2),
            controller: None,
        };
        let sel = TargetSelection {
            targets: vec![TargetChoice::Object(a), TargetChoice::Object(b)], clause_lengths: Vec::new(),
        };

        // Only `b` becomes illegal.
        s.objects.set_zone(b, Zone::Graveyard(0));
        let legals = validate_targets_on_resolution(&req, &sel, &s, crate::objects::NULL_OBJECT_ID, 0);
        assert_eq!(legals, vec![TargetLegality::Legal, TargetLegality::Illegal]);

        // With at least one legal target remaining, the spell resolves
        // (it only skips the illegal ones).
        assert!(!all_targets_still_legal(&req, &sel, &s, crate::objects::NULL_OBJECT_ID, 0));
        assert!(!should_counter_due_to_illegal_targets(&req, &sel, &s, crate::objects::NULL_OBJECT_ID, 0));
    }

    #[test]
    fn resolution_recheck_empty_selection_is_not_counter() {
        // "Up to N" clauses with zero chosen targets — CR 608.2b counter
        // rule applies only when there was at least one target chosen.
        let s = GameState::new(2, 0);
        let req = TargetRequirement {
            filter: TargetFilter::Creature,
            count: TargetCount::UpTo(3),
            controller: None,
        };
        let empty = TargetSelection::new();
        assert!(!should_counter_due_to_illegal_targets(&req, &empty, &s, crate::objects::NULL_OBJECT_ID, 0));
    }

    // --- TargetChoice utility -----------------------------------------------

    #[test]
    fn target_choice_object_and_player_accessors() {
        assert_eq!(TargetChoice::Object(7).object_id(), Some(7));
        assert_eq!(TargetChoice::Object(7).player_id(), None);
        assert_eq!(TargetChoice::Player(1).object_id(), None);
        assert_eq!(TargetChoice::Player(1).player_id(), Some(1));

        let oop = TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(4));
        assert_eq!(oop.object_id(), Some(4));
        assert_eq!(oop.player_id(), None);

        let oop = TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(2));
        assert_eq!(oop.object_id(), None);
        assert_eq!(oop.player_id(), Some(2));
    }

    // --- Serde roundtrip for the serializable types -------------------------

    #[test]
    fn target_selection_roundtrip() {
        let sel = TargetSelection {
            targets: vec![
                TargetChoice::Object(1),
                TargetChoice::Player(0),
                TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(3)),
                TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(1)),
            ], clause_lengths: Vec::new(),
        };
        let json = serde_json::to_string(&sel).unwrap();
        let back: TargetSelection = serde_json::from_str(&json).unwrap();
        assert_eq!(sel, back);
    }
}
