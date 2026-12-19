//! Combat: declare-attackers, declare-blockers, damage assignment,
//! and the damage-dealing pipeline.
//!
//! Addendum Section 10 / Phase 1 Task #16. Depends on tasks 4
//! (objects), 5 (events), 6 (state), 8 (actions), 13 (effects).
//!
//! # Model (CR 508–512)
//!
//! Combat unfolds as a fixed sequence of sub-steps inside the combat
//! phase. This module owns [`CombatState`] and the state transitions:
//!
//! ```text
//!   begin_combat                ->  PreDeclareAttackers
//!   enter_declare_attackers     ->  DeclareAttackers     (active player decides)
//!   apply_declared_attackers    ->  PostDeclareAttackers
//!   enter_declare_blockers      ->  DeclareBlockers      (defenders decide)
//!   apply_declared_blockers     ->  PostDeclareBlockers
//!   deal_combat_damage          ->  RegularDamage / EndOfCombat
//!   end_combat                  ->  (combat cleared)
//! ```
//!
//! The engine (Task #20) walks this sequence, yielding
//! [`EngineYield::PendingDecision`](crate::engine::EngineYield) at
//! DeclareAttackers and DeclareBlockers.
//!
//! # What's implemented
//!
//! - Declaration application: taps attackers (vigilance-unaware), wires
//!   `blocked_by` relationships, emits `CreatureAttacks`,
//!   `CreatureBlocks`, `CreatureBlocked` / `CreatureNotBlocked`,
//!   `AttacksDeclared`, `BlocksDeclared` events.
//! - Damage assignment: a **default distribution** that matches CR
//!   510.1c's "at least lethal damage in order" rule. An explicit
//!   [`DamageAssignment`] posted via [`GameState::set_damage_assignment`]
//!   overrides the default for that attacker.
//! - Damage dealing: unblocked → defending player (or planeswalker);
//!   blocked → distributed among blockers per assignment; blockers →
//!   attacker they block.
//! - Shared `GameState::deal_damage` primitive used by both combat
//!   and the [`crate::effects::Effect::DealDamage`] variant.
//!
//! # Deferred (keyword-dependent)
//!
//! - **First strike / double strike** (CR 702.7 / 702.4): scaffolding
//!   is in place via `deal_combat_damage(first_strike: bool)` and
//!   `CombatState.has_first_strike`, but the keyword lookup is a
//!   no-op today, so the first-strike sub-step never fires. Both
//!   sub-step methods exist for the engine to call once keywords
//!   are tracked.
//! - **Lifelink** (CR 702.15), **Deathtouch** (CR 702.2), **Trample**
//!   (CR 702.19), **Vigilance** (CR 702.20): each waits on keyword
//!   tracking. Trample in particular changes the default damage
//!   distribution (excess spills to the defender).

use serde::{Serialize, Deserialize};

use crate::actions::Action;
use crate::effects::KeywordAbility;
use crate::events::GameEvent;
use crate::objects::ObjectId;
use crate::state::GameState;
use crate::types::*;

// DamageTarget is defined canonically in events.rs. Re-export for
// convenience so callers can `use crate::combat::DamageTarget` if they
// prefer.
pub use crate::events::DamageTarget;

// =============================================================================
// CombatState
// =============================================================================

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CombatState {
    pub phase: CombatPhase,
    pub attackers: Vec<AttackerInfo>,
    pub blockers: Vec<BlockerInfo>,
    /// Explicit damage distributions, one per multi-blocked attacker
    /// whose controller has posted a choice. Missing entries fall
    /// back to [`default_damage_distribution`].
    pub damage_assignments: Vec<DamageAssignment>,
    pub has_first_strike: bool,
    pub first_strike_done: bool,
    /// CR 510.1c — set when `advance_phase` enters a damage sub-step
    /// that has at least one attacker requiring a player-chosen
    /// distribution (≥2 blockers dealing damage this pass). The engine
    /// yields a [`DecisionContext::DistributeDamage`] in that state and
    /// defers the actual damage deal until the active player responds
    /// with [`Action::AssignCombatDamage`].
    pub pending_damage_assignment: Option<PendingDamagePass>,
    /// CR 702.39a — Provoke. `(blocker, attacker)` pairs: `blocker`
    /// must block `attacker` this combat if able. Recorded when
    /// Provoke resolves; enforced in `apply_declared_blockers` by
    /// auto-injecting the forced block. Per-combat (reset by
    /// `CombatState::new`).
    pub must_block: Vec<(ObjectId, ObjectId)>,
}

/// Which damage sub-step is awaiting CR 510.1c assignment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PendingDamagePass {
    FirstStrike,
    Regular,
}

impl CombatState {
    pub fn new() -> Self {
        Self {
            phase: CombatPhase::PreDeclareAttackers,
            attackers: Vec::new(),
            blockers: Vec::new(),
            damage_assignments: Vec::new(),
            has_first_strike: false,
            first_strike_done: false,
            pending_damage_assignment: None,
            must_block: Vec::new(),
        }
    }

    /// Find the attacker record for `id`, if any.
    pub fn attacker(&self, id: ObjectId) -> Option<&AttackerInfo> {
        self.attackers.iter().find(|a| a.object_id == id)
    }

    pub fn attacker_mut(&mut self, id: ObjectId) -> Option<&mut AttackerInfo> {
        self.attackers.iter_mut().find(|a| a.object_id == id)
    }

    /// Is `id` an attacker in this combat?
    pub fn is_attacker(&self, id: ObjectId) -> bool {
        self.attacker(id).is_some()
    }

    /// Is `id` blocking something in this combat?
    pub fn is_blocker(&self, id: ObjectId) -> bool {
        self.blockers.iter().any(|b| b.object_id == id)
    }
}

impl Default for CombatState {
    fn default() -> Self { Self::new() }
}

// =============================================================================
// Info records, declarations, phases
// =============================================================================

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AttackerInfo {
    pub object_id: ObjectId,
    pub defending_player: PlayerId,
    /// Set iff this attacker chose a planeswalker or battle instead
    /// of the player as its defender.
    pub defending_planeswalker: Option<ObjectId>,
    /// IDs of blockers assigned to this attacker, in declared order.
    pub blocked_by: Vec<ObjectId>,
    pub is_blocked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BlockerInfo {
    pub object_id: ObjectId,
    /// The attacker being blocked.
    pub blocking: ObjectId,
}

/// Which damage pass is running: the first-strike sub-step or the
/// regular combat-damage step. Drives [`GameState::deal_damage_pass`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DamagePass {
    FirstStrike,
    Regular { first_strike_already_ran: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CombatPhase {
    PreDeclareAttackers,
    DeclareAttackers,
    PostDeclareAttackers,  // triggers, priority
    DeclareBlockers,
    /// CR 509.2 — the active player chooses the damage-assignment
    /// order for each attacker blocked by two or more creatures. The
    /// engine yields a [`DecisionContext::OrderBlockers`] to the
    /// active player; the answering [`Action::OrderBlockers`]
    /// rewrites each attacker's `blocked_by` vector in the chosen
    /// order. Entered only when at least one attacker is multi-blocked;
    /// otherwise [`apply_declared_blockers`] routes straight to
    /// [`CombatPhase::PostDeclareBlockers`].
    OrderBlockers,
    PostDeclareBlockers,   // triggers, priority
    FirstStrikeDamage,
    RegularDamage,
    EndOfCombat,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttackerDeclaration {
    pub attacker: ObjectId,
    pub defending: DefendingEntity,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum DefendingEntity {
    Player(PlayerId),
    Planeswalker(ObjectId),
    Battle(ObjectId),
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockerDeclaration {
    pub blocker: ObjectId,
    pub blocking: ObjectId,
}

// =============================================================================
// Incremental-combat helpers (for interactive frontends)
// =============================================================================
//
// The engine offers combat as whole `DeclareAttackers` / `DeclareBlockers`
// declarations (the enumerated legal combinations). Listing them is fine for a
// bot but unusable for a human, who wants to build a declaration piece by piece.
// These pure helpers derive the per-creature option set from the legal list,
// and match a built declaration back to a legal one — so a frontend (CLI or
// GUI) can offer "toggle each attacker / assign each blocker" and submit only a
// legal action. All operate on `&[Action]` (the `legal` from a combat decision).

/// Candidate attackers and, per attacker, the defenders it may attack, derived
/// from the legal `DeclareAttackers` list. Insertion order is stable for display.
pub fn attacker_options(legal: &[Action]) -> Vec<(ObjectId, Vec<DefendingEntity>)> {
    let mut out: Vec<(ObjectId, Vec<DefendingEntity>)> = Vec::new();
    for a in legal {
        if let Action::DeclareAttackers { attackers } = a {
            for d in attackers {
                let entry = match out.iter_mut().find(|(id, _)| *id == d.attacker) {
                    Some(e) => e,
                    None => { out.push((d.attacker, Vec::new())); out.last_mut().unwrap() }
                };
                if !entry.1.contains(&d.defending) { entry.1.push(d.defending); }
            }
        }
    }
    out
}

/// Candidate blockers and, per blocker, the attackers it may block, derived
/// from the legal `DeclareBlockers` list. Insertion order is stable for display.
pub fn blocker_options(legal: &[Action]) -> Vec<(ObjectId, Vec<ObjectId>)> {
    let mut out: Vec<(ObjectId, Vec<ObjectId>)> = Vec::new();
    for a in legal {
        if let Action::DeclareBlockers { blockers } = a {
            for b in blockers {
                let entry = match out.iter_mut().find(|(id, _)| *id == b.blocker) {
                    Some(e) => e,
                    None => { out.push((b.blocker, Vec::new())); out.last_mut().unwrap() }
                };
                if !entry.1.contains(&b.blocking) { entry.1.push(b.blocking); }
            }
        }
    }
    out
}

/// Find the legal `DeclareAttackers` whose attacker/defender set equals
/// `chosen` (order-independent). `None` if no legal declaration matches — the
/// built combination is illegal (must-attack, etc.) or was beyond the
/// enumeration cap, and the frontend should re-prompt.
pub fn match_attack(legal: &[Action], chosen: &[AttackerDeclaration]) -> Option<Action> {
    use crate::collections::HashSet;
    let want: HashSet<(ObjectId, DefendingEntity)> =
        chosen.iter().map(|d| (d.attacker, d.defending)).collect();
    legal.iter().find(|a| match a {
        Action::DeclareAttackers { attackers } =>
            attackers.len() == want.len()
                && attackers.iter().all(|d| want.contains(&(d.attacker, d.defending))),
        _ => false,
    }).cloned()
}

/// Find the legal `DeclareBlockers` whose blocker/attacker set equals `chosen`
/// (order-independent). `None` if the combination is illegal / beyond the cap.
pub fn match_block(legal: &[Action], chosen: &[BlockerDeclaration]) -> Option<Action> {
    use crate::collections::HashSet;
    let want: HashSet<(ObjectId, ObjectId)> =
        chosen.iter().map(|b| (b.blocker, b.blocking)).collect();
    legal.iter().find(|a| match a {
        Action::DeclareBlockers { blockers } =>
            blockers.len() == want.len()
                && blockers.iter().all(|b| want.contains(&(b.blocker, b.blocking))),
        _ => false,
    }).cloned()
}

/// Validate a player-submitted block DIRECTLY against game state, rather than
/// by membership in the legal-action enumeration. The enumeration emits one
/// `DeclareBlockers` per SINGLE attacker (and is capped at `MAX_COMBAT_ENUM`),
/// so [`match_block`] can't confirm a declaration that blocks two or more
/// DIFFERENT attackers at once — exactly the common case of blocking several
/// attackers with several creatures. This checks each pairing's legality
/// (controller, untapped creature on the battlefield, not suspected, the
/// target is an attacker, per-pair evasion via [`GameState::blocker_eligible`]),
/// that no creature blocks twice, and that every blocked attacker's blocker
/// count satisfies its constraints (menace minimum, max-blockers). Returns the
/// canonical `DeclareBlockers` action or `None`.
///
/// The chosen pairings are exactly what [`GameState::apply_declared_blockers`]
/// will apply (it re-filters per-pair), so a `Some` here applies faithfully.
pub fn legal_block_declaration(
    state: &GameState,
    defender: PlayerId,
    chosen: &[BlockerDeclaration],
) -> Option<Action> {
    use crate::collections::{HashMap, HashSet};
    let combat = state.combat.as_ref()?;
    let mut seen: HashSet<ObjectId> = HashSet::default();
    let mut per_attacker: HashMap<ObjectId, u32> = HashMap::default();
    for d in chosen {
        let blk = state.objects.get(d.blocker)?;
        // Mirror can_block (legal_actions) + apply_declared_blockers' gate.
        if blk.controller != defender
            || !state.is_creature_now(d.blocker)
            || !blk.zone.is_battlefield()
            || blk.is_tapped()
            || blk.status.suspected
        {
            return None;
        }
        if !combat.is_attacker(d.blocking) {
            return None;
        }
        if !state.blocker_eligible(d.blocker, d.blocking) {
            return None;
        }
        // CR 509.1a — a creature blocks only one attacker (no multi-block
        // grants modeled yet).
        if !seen.insert(d.blocker) {
            return None;
        }
        *per_attacker.entry(d.blocking).or_insert(0) += 1;
    }
    // Menace / max-blockers: each blocked attacker's blocker count must be
    // within its constraints (unblocked attackers — count 0 — are always ok).
    for (atk, count) in &per_attacker {
        if !state.block_constraints(*atk).allows_block_count(*count) {
            return None;
        }
    }
    Some(Action::DeclareBlockers { blockers: chosen.to_vec() })
}

/// CR 509.2 — multi-blocked attackers needing a damage-assignment ORDER, each
/// paired with its blockers (one legal permutation, the canonical list the
/// attacking player reorders). Taken from the first legal `OrderBlockers`.
pub fn ordering_targets(legal: &[Action]) -> Vec<(ObjectId, Vec<ObjectId>)> {
    legal.iter().find_map(|a| match a {
        Action::OrderBlockers { orderings } => Some(orderings.clone()),
        _ => None,
    }).unwrap_or_default()
}

/// Find the legal `OrderBlockers` whose per-attacker orderings equal `chosen`
/// (order WITHIN each attacker's list is the chosen damage order and matters;
/// the order of attackers between entries does not). `None` if not offered.
pub fn match_ordering(legal: &[Action], chosen: &[(ObjectId, Vec<ObjectId>)]) -> Option<Action> {
    use crate::collections::HashMap;
    let want: HashMap<ObjectId, &Vec<ObjectId>> =
        chosen.iter().map(|(atk, ord)| (*atk, ord)).collect();
    legal.iter().find(|a| match a {
        Action::OrderBlockers { orderings } =>
            orderings.len() == want.len()
                && orderings.iter().all(|(atk, ord)| want.get(atk) == Some(&ord)),
        _ => false,
    }).cloned()
}

/// CR 510.1c — attackers needing a combat-damage DISTRIBUTION, each paired with
/// its live blockers in damage-assignment ORDER (taken from the longest legal
/// distribution, since each legal one is a prefix of the same order). The
/// frontend assigns amounts to these in order; [`match_damage`] validates.
pub fn damage_targets(legal: &[Action]) -> Vec<(ObjectId, Vec<ObjectId>)> {
    let mut out: Vec<(ObjectId, Vec<ObjectId>)> = Vec::new();
    for a in legal {
        if let Action::AssignCombatDamage { distributions } = a {
            for d in distributions {
                let blockers: Vec<ObjectId> = d.distribution.iter().map(|(b, _)| *b).collect();
                match out.iter_mut().find(|(id, _)| *id == d.attacker) {
                    Some(e) => if blockers.len() > e.1.len() { e.1 = blockers; },
                    None => out.push((d.attacker, blockers)),
                }
            }
        }
    }
    out
}

/// Find the legal `AssignCombatDamage` whose per-attacker distributions equal
/// `chosen` (the (blocker, amount) sequence, in order). `None` if the built
/// distribution isn't legal (lethal-first / sum / trample rules) or wasn't
/// enumerated — the frontend re-prompts.
pub fn match_damage(legal: &[Action], chosen: &[DamageAssignment]) -> Option<Action> {
    use crate::collections::HashMap;
    let want: HashMap<ObjectId, &Vec<(ObjectId, u32)>> =
        chosen.iter().map(|d| (d.attacker, &d.distribution)).collect();
    legal.iter().find(|a| match a {
        Action::AssignCombatDamage { distributions } =>
            distributions.len() == want.len()
                && distributions.iter().all(|d| want.get(&d.attacker) == Some(&&d.distribution)),
        _ => false,
    }).cloned()
}

/// CR-derived aggregate count constraints on how many blockers may be
/// declared against a single attacker. Computed per attacker by
/// [`GameState::block_constraints`] from the attacker's current
/// characteristics (via layer-aware keyword lookup).
///
/// Two axes factor cleanly from per-blocker eligibility (Flying/Reach,
/// Protection, Skulk-style power filters, etc.):
///
/// * `min_blockers` — the minimum number of blockers required **when
///   the attacker is blocked at all**. Zero blockers (no block) is
///   always legal at the aggregate level; the minimum only constrains
///   non-empty block sets. CR 702.110 Menace raises this to 2;
///   "can't be blocked except by three or more" variants raise it
///   higher. Default 1 (the ordinary "any single blocker is legal"
///   case).
/// * `max_blockers` — the maximum number of blockers allowed, or
///   `None` for unbounded. `Some(0)` expresses "can't be blocked"
///   (a.k.a. unblockable) at the constraint layer — the enumerator
///   emits only the empty block, and the apply-side drops any
///   declared blockers. `Some(1)` expresses "can't be blocked by
///   more than one" effects. Default `None`.
///
/// The layer-aware derivation runs every time combat legality is
/// checked, so Menace granted by a layer-6 effect (Goblin War Drums,
/// Kazuul's Fury mid-game) composes naturally.
///
/// DEBT: at high eligible-blocker counts with multi-Menace (or any
/// min >= 2 constraint on multiple attackers in the same combat),
/// subset enumeration can blow up — C(10,2) = 45 per attacker, three
/// attackers × 45² ≈ 90k declarations. Apply
/// characteristic-equivalence dedup (grouping blockers by computed
/// characteristics the same way delve-subset dedup groups graveyard
/// cards) when the first AI-training profile surfaces the pressure.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct AttackerBlockConstraints {
    pub min_blockers: u32,
    pub max_blockers: Option<u32>,
}

impl AttackerBlockConstraints {
    /// Default constraints — any single eligible blocker is legal,
    /// no upper bound. Matches the ordinary "creature without a
    /// combat-count-restriction keyword" case.
    pub fn default_unrestricted() -> Self {
        Self { min_blockers: 1, max_blockers: None }
    }

    /// Is `count` an allowed non-empty block size under these
    /// constraints? Zero is always legal at the aggregate level (no
    /// block at all); this check gates non-empty counts.
    pub fn allows_block_count(&self, count: u32) -> bool {
        if count == 0 { return true; }
        if count < self.min_blockers { return false; }
        match self.max_blockers {
            Some(max) if count > max => false,
            _ => true,
        }
    }
}

/// How an attacker distributes its damage among its blockers.
/// `distribution` is a `(blocker_id, amount)` list whose sum must
/// equal the attacker's combat-damage-dealt amount and whose order
/// follows CR 510.1c — each entry before the last must be at least
/// the blocker's remaining lethal.
#[derive(Clone, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct DamageAssignment {
    pub attacker: ObjectId,
    pub distribution: Vec<(ObjectId, u32)>,
}

// =============================================================================
// GameState integration
// =============================================================================

impl GameState {
    /// Remove `id` from combat, if it is attacking or blocking: it leaves
    /// the attackers and blockers and every attacker's blocker list, and an
    /// attacker it blocked stays blocked (CR 506.4, 701.25c).
    pub fn remove_from_combat(&mut self, id: ObjectId) {
        if let Some(combat) = self.combat.as_mut() {
            combat.attackers.retain(|a| a.object_id != id);
            combat.blockers.retain(|b| b.object_id != id);
            for atk in combat.attackers.iter_mut() {
                atk.blocked_by.retain(|b| *b != id);
            }
        }
    }

    // --- Shared damage primitive ------------------------------------------

    /// Apply `amount` damage from `source` to `target`. Used by both
    /// combat and the effects pipeline.
    ///
    /// For object targets: marks damage on the object and emits
    /// [`GameEvent::DamageDealt`].
    /// For player targets: emits `DamageDealt`, then applies life
    /// loss (CR 120.3c), which itself emits [`GameEvent::LifeLost`].
    pub fn deal_damage(
        &mut self,
        source: ObjectId,
        target: DamageTarget,
        amount: u32,
        is_combat: bool,
    ) {
        // An illegal target cannot perform damage (CR 608.2b). Check
        // the resolution sentinel, not arena membership: ordinary damage
        // sources may have left play and still deal damage using LKI.
        if source == crate::objects::ILLEGAL_TARGET_ID || amount == 0 { return; }
        // CR 702.16d — Protection: all damage from a qualifying source
        // is prevented. Check before the replacement pipeline so the
        // DamageDealt event never fires for fully-protected targets.
        if let DamageTarget::Object(target_id) = target {
            let source_is_spell = self.object_or_lki(source)
                .is_some_and(|o| o.zone == crate::zones::Zone::Stack);
            if let Some(src_chars) = self.characteristics_view(source) {
                if self.is_protected_from_source(target_id, &src_chars, source_is_spell) {
                    return;
                }
            }
        }
        // CR 614: route through the replacement-effect pipeline first.
        // May fully prevent the damage (returns None) or modify source,
        // target, amount.
        let (source, target, amount) =
            match self.replace_damage(source, target, amount, is_combat) {
                Some(tuple) => tuple,
                None => return,
            };
        if amount == 0 { return; }
        // CR 702.90/702.91/702.180 — wither / infect / toxic reshape
        // how this source's damage lands. Read from the source's
        // post-layer keywords so granted wither/infect counts too.
        let (deals_minus_counters, player_poison_not_life, toxic_n) = {
            let (mut wither_like, mut infect, mut toxic) = (false, false, 0u32);
            for k in self.effective_keywords(source) {
                match k {
                    KeywordAbility::Wither => wither_like = true,
                    KeywordAbility::Infect => { wither_like = true; infect = true; }
                    KeywordAbility::Toxic(n) => toxic += n as u32,
                    _ => {}
                }
            }
            (wither_like, infect, toxic)
        };
        match target {
            DamageTarget::Object(id) => {
                // CR 702.2b — Deathtouch damage flags the target for
                // the SBA regardless of how much damage is marked.
                let source_has_dt = self.has_keyword(source, &KeywordAbility::Deathtouch);
                // The recipient's current types, through the layers: a
                // permanent that has become, or stopped being, a
                // planeswalker, battle or creature takes damage as what it
                // is now (A1.5bc).
                let types = self.characteristics_view(id).map(|c| c.types);
                let is_creature = self.is_creature_now(id);
                let is_planeswalker = types.is_some_and(|t| t.is_planeswalker());
                let is_battle = types.is_some_and(|t| t.is_battle());
                let Some(obj) = self.objects.get_mut(id) else { return; };
                // CR 310.8 — damage dealt to a battle causes that many
                // defense counters to be removed (it is not marked as
                // creature-style damage). The 0-defense SBA handles
                // defeat. Wither/infect/deathtouch don't apply.
                if is_battle {
                    let removed = obj.remove_counters(CounterKind::Defense, amount);
                    self.emit(GameEvent::DamageDealt {
                        source, target, amount, is_combat,
                    });
                    if removed > 0 {
                        self.emit(GameEvent::CounterRemoved {
                            object_id: id,
                            kind: CounterKind::Defense,
                            count: removed,
                        });
                    }
                    return;
                }
                // CR 120.3c — damage dealt to a planeswalker removes that
                // many loyalty counters; the loyalty SBA (704.5i) handles
                // the rest. A planeswalker that is also a creature takes
                // the creature's result as well (CR 120.3d-e); a
                // noncreature planeswalker has no damage marked, and
                // wither and infect, which concern creatures, don't
                // reshape what it takes (A1.5bc).
                let loyalty_removed = if is_planeswalker {
                    obj.remove_counters(CounterKind::Loyalty, amount)
                } else {
                    0
                };
                let creature_result = is_creature || !is_planeswalker;
                if creature_result {
                    if deals_minus_counters {
                        // CR 702.90b/702.91b — dealt as −1/−1 counters
                        // instead of marked damage (still "damage dealt").
                        obj.add_counters(CounterKind::MinusOneMinusOne, amount);
                    } else {
                        obj.mark_damage(amount);
                    }
                    if source_has_dt {
                        obj.has_deathtouch_damage = true;
                    }
                }
                self.emit(GameEvent::DamageDealt {
                    source, target, amount, is_combat,
                });
                if loyalty_removed > 0 {
                    self.emit(GameEvent::CounterRemoved {
                        object_id: id,
                        kind: CounterKind::Loyalty,
                        count: loyalty_removed,
                    });
                }
                if creature_result && deals_minus_counters {
                    self.emit(GameEvent::CounterAdded {
                        object_id: id,
                        kind: CounterKind::MinusOneMinusOne,
                        count: amount,
                    });
                }
            }
            DamageTarget::Player(p) => {
                if (p as usize) >= self.players.len() { return; }
                self.emit(GameEvent::DamageDealt {
                    source, target, amount, is_combat,
                });
                // CR 702.54a — Bloodthirst watches "an opponent was
                // dealt damage this turn" (any damage, any source).
                self.player_mut(p).damaged_this_turn = true;
                if player_poison_not_life {
                    // CR 702.91c — Infect: poison counters, not life.
                    self.player_mut(p).poison_counters += amount;
                } else {
                    self.player_mut(p).life -= amount as i32;
                    self.emit(GameEvent::LifeLost { player: p, amount });
                }
                // CR 702.180c — Toxic N: extra poison on *combat*
                // damage to a player, in addition to the above.
                if is_combat && toxic_n > 0 {
                    self.player_mut(p).poison_counters += toxic_n;
                }
            }
        }

        // CR 702.15b — Lifelink: damage dealt by a source with
        // lifelink also causes its controller to gain that much life.
        // Reads the current controller of the source; if the source
        // has left the battlefield, its controller is still recorded
        // on the departed object (arena survives past the zone).
        if self.has_keyword(source, &KeywordAbility::Lifelink) {
            if let Some(controller) = self.objects.get(source).map(|o| o.controller) {
                // Routed through the life-gain choke point so
                // doubling replacements apply to lifelink too.
                self.gain_life(controller, amount);
            }
        }
    }

    // --- Combat phase transitions ----------------------------------------

    /// CR 508: begin combat. Initializes `self.combat`.
    pub fn begin_combat(&mut self) {
        self.combat = Some(CombatState::new());
    }

    /// Move into the DeclareAttackers sub-step.
    pub fn enter_declare_attackers(&mut self) {
        if self.combat.is_none() { self.combat = Some(CombatState::new()); }
        self.combat.as_mut().unwrap().phase = CombatPhase::DeclareAttackers;
    }

    /// CR 509: apply the active player's declared attackers.
    ///
    /// - Taps each attacker (skipped for Vigilance, CR 702.20a).
    /// - Records [`AttackerInfo`] for each.
    /// - Emits `CreatureAttacks` per attacker and `AttacksDeclared`
    ///   for the batch.
    /// - Advances the combat phase to `PostDeclareAttackers`.
    ///
    /// Invalid entries (missing object, not a creature, already
    /// tapped, or summoning-sick) are silently skipped — the
    /// legal-action enumerator is the canonical gate.
    pub fn apply_declared_attackers(&mut self, decls: Vec<AttackerDeclaration>) {
        // Ensure combat state exists.
        if self.combat.is_none() { self.combat = Some(CombatState::new()); }

        // Validate and build AttackerInfos.
        let mut infos: Vec<AttackerInfo> = Vec::with_capacity(decls.len());
        let mut events: Vec<GameEvent> = Vec::new();
        let mut tap_ids: Vec<ObjectId> = Vec::new();

        for d in &decls {
            let Some(obj) = self.objects.get(d.attacker) else { continue; };
            // Every gate here must match `legal_actions::can_attack` so a
            // malicious or buggy agent can't smuggle an illegal attacker
            // past the apply path:
            //
            // * summoning sickness (CR 302.1), overridden by Haste (CR 702.10b)
            // * Defender (CR 702.3b)
            // * Pacifism-style "can't attack" continuous effects
            //
            // All three go through the layer-aware `has_keyword` /
            // `cant_attack` dispatch so granted variants (e.g. an
            // opponent's Lure-adjacent effect granting Defender, or a
            // Pacifism enchantment installing `CantAttack`) compose
            // the same as printed ones. Keyword-query layer audit:
            // clean as of 2026-04-20.
            let sick_and_no_haste = obj.status.summoning_sick
                && !self.has_keyword(d.attacker, &KeywordAbility::Haste);
            let has_defender = self.has_keyword(
                d.attacker, &KeywordAbility::Defender);
            let restricted = self.cant_attack(d.attacker);
            let attacker_controller = obj.controller;
            if !self.is_creature_now(d.attacker)
                || !obj.zone.is_battlefield()
                || obj.is_tapped()
                || sick_and_no_haste
                || has_defender
                || restricted
            {
                continue;
            }
            // Ghostly Prison / Propaganda (CR 508.1e): attacking a
            // taxed player costs {N} per attacker, paid HERE from the
            // attacker's FLOATED pool once every other gate has
            // passed — no float, no attack. Since pools empty as each
            // step ends (CR 500.5) nothing is floating at the
            // declaration, which offers no mana ability beside it
            // (CR 508.1i), so a taxed player cannot be attacked until
            // it does (A1.5cf).
            if let DefendingEntity::Player(p) = &d.defending {
                let tax = self.attack_tax_total(*p) as usize;
                if tax > 0
                    && !self.player_mut(attacker_controller)
                        .mana_pool.remove_any(tax)
                {
                    continue;
                }
            }
            // Determine the defending player from the declaration.
            let (defending_player, defending_pw) = match d.defending {
                DefendingEntity::Player(p) => (p, None),
                DefendingEntity::Planeswalker(pw_id) => {
                    let pw_ctrl = self.objects.get(pw_id).map(|o| o.controller);
                    (pw_ctrl.unwrap_or(0), Some(pw_id))
                }
                DefendingEntity::Battle(b_id) => {
                    let b_ctrl = self.objects.get(b_id).map(|o| o.controller);
                    (b_ctrl.unwrap_or(0), Some(b_id))
                }
            };
            infos.push(AttackerInfo {
                object_id: d.attacker,
                defending_player,
                defending_planeswalker: defending_pw,
                blocked_by: Vec::new(),
                is_blocked: false,
            });
            // CR 702.20a — Vigilance: attacking doesn't cause the
            // creature to tap.
            if !self.has_keyword(d.attacker, &KeywordAbility::Vigilance) {
                tap_ids.push(d.attacker);
            }
            events.push(GameEvent::CreatureAttacks {
                attacker: d.attacker,
                defending: d.defending.clone(),
            });
        }

        // Apply taps.
        for id in tap_ids {
            if self.objects.tap(id) {
                self.emit(GameEvent::Tapped { object_id: id });
            }
        }

        // Emit CreatureAttacks events.
        for ev in events { self.emit(ev); }

        // Emit the batch AttacksDeclared event.
        self.emit(GameEvent::AttacksDeclared { attackers: decls.clone() });

        // Record.
        let combat = self.combat.as_mut().unwrap();
        combat.attackers = infos;
        combat.phase = CombatPhase::PostDeclareAttackers;
    }

    /// CR 509.1b — is `blocker` a legal blocker for `attacker` on the
    /// per-pairing evasion axis (Flying/Reach, Protection, Fear,
    /// Intimidate, Shadow, Horsemanship, Skulk)? Aggregate count
    /// restrictions (Menace, Landwalk-unblockable) live on
    /// [`Self::block_constraints`], not here. Single source of truth:
    /// both the legal-action enumerator and the apply-side blocker
    /// filter call this, so the two never drift.
    pub fn blocker_eligible(&self, blocker: ObjectId, attacker: ObjectId)
        -> bool
    {
        use crate::effects::KeywordAbility as K;
        use crate::types::Color;

        // "Can't block" continuous effect (Layer 6 marker). Self-
        // restriction on the blocker, like Unleash below.
        if self.cant_block(blocker) { return false; }

        // CR 702.96a — Unleash: a creature with a +1/+1 counter on it
        // can't block (Pass 4.1e). Self-restriction on the blocker.
        if self.has_keyword(blocker, &K::Unleash)
            && self.objects.get(blocker).is_some_and(|o|
                o.count_counters(crate::types::CounterKind::PlusOnePlusOne) > 0)
        { return false; }

        // CR 702.9a — Flying: blockable only by flying and/or reach.
        if self.has_keyword(attacker, &K::Flying)
            && !self.has_keyword(blocker, &K::Flying)
            && !self.has_keyword(blocker, &K::Reach)
        { return false; }

        let atk = self.characteristics_view(attacker);
        let blk = self.characteristics_view(blocker);

        // CR 702.16b — Protection, both directions.
        if let Some(bc) = &blk {
            if self.is_protected_from(attacker, bc) { return false; }
        }
        if let Some(ac) = &atk {
            if self.is_protected_from(blocker, ac) { return false; }
        }

        // CR 702.36b — Fear: only artifact and/or black creatures.
        if self.has_keyword(attacker, &K::Fear)
            && !blk.as_ref().is_some_and(|c|
                c.types.is_artifact() || c.colors.contains(Color::Black))
        { return false; }

        // CR 702.13b — Intimidate: only artifact creatures and/or
        // creatures that share a color with it.
        if self.has_keyword(attacker, &K::Intimidate) {
            let ok = match (&atk, &blk) {
                (Some(a), Some(b)) => b.types.is_artifact()
                    || Color::all().iter()
                        .any(|&c| a.colors.contains(c) && b.colors.contains(c)),
                _ => false,
            };
            if !ok { return false; }
        }

        // CR 702.28b/c — Shadow: shadow and non-shadow creatures can't
        // block each other (mutual segregation).
        if self.has_keyword(attacker, &K::Shadow)
            != self.has_keyword(blocker, &K::Shadow)
        { return false; }

        // CR 702.31b — Horsemanship: only horsemanship can block.
        if self.has_keyword(attacker, &K::Horsemanship)
            && !self.has_keyword(blocker, &K::Horsemanship)
        { return false; }

        // CR 702.72b — Skulk: no blocker of greater power. Unknown
        // (`*`) powers don't restrict.
        if self.has_keyword(attacker, &K::Skulk) {
            let ap = atk.as_ref()
                .and_then(|c| c.power.as_ref().and_then(|p| p.resolve(None)));
            let bp = blk.as_ref()
                .and_then(|c| c.power.as_ref().and_then(|p| p.resolve(None)));
            if let (Some(ap), Some(bp)) = (ap, bp) {
                if bp > ap { return false; }
            }
        }

        true
    }

    /// CR 509/702 — combat block-count constraints for `attacker`.
    /// Factors count restrictions (Menace, can't-be-blocked, etc.)
    /// away from per-blocker eligibility (Flying/Reach/Protection),
    /// so combat-restriction keywords slot into this single
    /// dispatch without per-keyword enumeration branches. See
    /// [`AttackerBlockConstraints`] for the rationale.
    ///
    /// Layer-aware via [`Self::has_keyword`] — granted Menace
    /// composes the same as printed Menace.
    pub fn block_constraints(&self, attacker: ObjectId)
        -> AttackerBlockConstraints
    {
        let mut c = AttackerBlockConstraints::default_unrestricted();
        // CR 702.110a — Menace: can't be blocked except by two or
        // more creatures. Expressed as min=2.
        // CR 702.176 — Suspected: menace + can't block. The "can't
        // block" half lives in legal_actions::can_block; the menace
        // half is granted here so suspected creatures always need at
        // least 2 blockers, even without printed menace.
        // Familiar Ground class: "[filter] can't be blocked by more
        // than N creatures" — clamp max_blockers for matching
        // attackers (base-characteristics filter, source-controller
        // perspective; live check honors face-gated durations).
        for e in self.continuous_effects.iter() {
            let crate::layers::ContinuousEffectKind::FilteredMaxBlockers {
                filter, max,
            } = &e.kind else { continue; };
            if !e.is_live(self) { continue; }
            let Some(src_ctrl) = self.objects.get(e.source)
                .map(|s| s.controller) else { continue; };
            let matches = self.objects.get(attacker).is_some_and(|o|
                filter.matches_base_with_source(o, self, e.source, src_ctrl));
            if matches {
                c.max_blockers = Some(c.max_blockers
                    .map_or(*max, |m| m.min(*max)));
            }
        }
        let suspected = self.objects.get(attacker)
            .map(|o| o.status.suspected).unwrap_or(false);
        if suspected || self.has_keyword(attacker, &KeywordAbility::Menace) {
            c.min_blockers = c.min_blockers.max(2);
        }
        // CR 702.14b — Landwalk. If the defending player controls a
        // land with the named subtype, this attacker can't be blocked.
        // Expressed as max=0; the existing violator path drops any
        // declared blockers and the enumerator emits only the empty
        // block. Layer-aware on both ends: the attacker's keywords and
        // each candidate land's subtypes go through the layer system.
        let landwalk_types: Vec<crate::types::SmallString> = self
            .effective_keywords(attacker)
            .into_iter()
            .filter_map(|k| match k {
                KeywordAbility::Landwalk(ss) => Some(ss),
                _ => None,
            })
            .collect();
        if !landwalk_types.is_empty() {
            if let Some(dp) = self.combat.as_ref()
                .and_then(|cb| cb.attackers.iter()
                    .find(|a| a.object_id == attacker)
                    .map(|a| a.defending_player))
            {
                let land_ids: Vec<ObjectId> = self.objects
                    .objects_controlled_by(dp)
                    .filter(|o| o.zone.is_battlefield() && o.is_land())
                    .map(|o| o.id)
                    .collect();
                let walked = land_ids.iter().any(|&lid| {
                    self.characteristics_view(lid)
                        .is_some_and(|ch| landwalk_types.iter()
                            .any(|t| ch.subtypes.contains(*t)))
                });
                if walked {
                    c.max_blockers = Some(0);
                }
            }
        }
        // "~ can't be blocked [this turn]" — installed as a
        // `ContinuousEffectKind::CantBeBlocked` (Duration::EndOfTurn
        // for the common one-turn form). Caps blockers at 0, the same
        // shape landwalk uses.
        if self.cant_be_blocked(attacker) {
            c.max_blockers = Some(0);
        }
        // Future constraint-keyword hooks slot here:
        //   - "Can't be blocked except by three or more" → raise min.
        //   - "Can't be blocked by more than one creature" → cap max.
        c
    }

    /// Move into the DeclareBlockers sub-step.
    pub fn enter_declare_blockers(&mut self) {
        if let Some(c) = self.combat.as_mut() {
            c.phase = CombatPhase::DeclareBlockers;
        }
    }

    /// CR 510: apply defenders' declared blockers.
    ///
    /// - Records [`BlockerInfo`] for each valid pairing.
    /// - Wires each blocker into its attacker's `blocked_by` list
    ///   (in declared order).
    /// - Marks multi-blocker attackers as `is_blocked`.
    /// - Emits `CreatureBlocks` per pairing, `CreatureBlocked` /
    ///   `CreatureNotBlocked` per attacker, and `BlocksDeclared` for
    ///   the batch.
    /// - Advances the phase to `PostDeclareBlockers`.
    ///
    /// Invalid entries are silently skipped (see
    /// [`Self::apply_declared_attackers`]).
    pub fn apply_declared_blockers(&mut self, decls: Vec<BlockerDeclaration>) {
        // Ensure combat exists — otherwise declarations are meaningless.
        if self.combat.is_none() { return; }

        // First pass: validate against current state + combat.attackers.
        let mut valid: Vec<BlockerDeclaration> = Vec::with_capacity(decls.len());
        for d in &decls {
            let Some(blk) = self.objects.get(d.blocker) else { continue; };
            if !self.is_creature_now(d.blocker)
                || !blk.zone.is_battlefield()
                || blk.is_tapped()
            { continue; }
            let combat = self.combat.as_ref().unwrap();
            if !combat.is_attacker(d.blocking) { continue; }
            // A creature can only block once; skip duplicates.
            if valid.iter().any(|v| v.blocker == d.blocker) { continue; }
            // CR 509.1b — per-pairing evasion (Flying/Reach,
            // Protection, Fear, Intimidate, Shadow, Horsemanship,
            // Skulk). Shared with the legal-action enumerator.
            if !self.blocker_eligible(d.blocker, d.blocking) { continue; }
            valid.push(d.clone());
        }

        // CR 702.39a — Provoke: a creature under a must-block
        // requirement blocks the named attacker this combat *if
        // able*. Phase-1 enforces by auto-injecting the forced block
        // (apply_declared_blockers filters rather than rejects, so we
        // add rather than reject-and-reprompt). "Able" = the same
        // gate as a player-declared block; a creature already
        // blocking something keeps that choice (not double-forced).
        let forced: Vec<(ObjectId, ObjectId)> = self.combat.as_ref()
            .map(|c| c.must_block.clone()).unwrap_or_default();
        for (b, a) in forced {
            let already = valid.iter().any(|v| v.blocker == b);
            if already { continue; }
            let able = self.is_creature_now(b)
                && self.objects.get(b).is_some_and(|o| o.zone.is_battlefield() && !o.is_tapped())
                && self.combat.as_ref().is_some_and(|c| c.is_attacker(a))
                && self.blocker_eligible(b, a);
            if able {
                valid.push(BlockerDeclaration { blocker: b, blocking: a });
            }
        }

        // Aggregate block-count enforcement (CR 702.110 Menace and
        // future variants). Per-attacker: count declared blockers,
        // compare against the attacker's
        // [`AttackerBlockConstraints`]. Violators (counts below
        // `min_blockers` or above `max_blockers`) drop all their
        // blocker declarations — same shape as the previous
        // Menace-specific check, but now factored to handle every
        // constraint keyword through a single path.
        let constraint_violators: Vec<ObjectId> = {
            let mut violators = Vec::new();
            let mut seen: crate::collections::HashSet<ObjectId>
                = crate::collections::HashSet::default();
            for d in &valid {
                if !seen.insert(d.blocking) { continue; }
                let constraints = self.block_constraints(d.blocking);
                let count = valid.iter()
                    .filter(|v| v.blocking == d.blocking).count() as u32;
                if !constraints.allows_block_count(count) {
                    violators.push(d.blocking);
                }
            }
            violators
        };
        if !constraint_violators.is_empty() {
            valid.retain(|d| !constraint_violators.contains(&d.blocking));
        }

        // Second pass: update combat state + emit per-pairing events.
        let mut blocker_infos: Vec<BlockerInfo> = Vec::with_capacity(valid.len());
        for d in &valid {
            blocker_infos.push(BlockerInfo {
                object_id: d.blocker,
                blocking: d.blocking,
            });
            self.emit(GameEvent::CreatureBlocks {
                blocker: d.blocker,
                attacker: d.blocking,
            });
        }

        // Fold blockers into their attackers' blocked_by lists.
        let combat = self.combat.as_mut().unwrap();
        combat.blockers = blocker_infos;
        for info in &combat.blockers {
            if let Some(atk) = combat.attackers.iter_mut()
                .find(|a| a.object_id == info.blocking)
            {
                atk.blocked_by.push(info.object_id);
                atk.is_blocked = true;
            }
        }

        // Per-attacker block-summary events.
        let attackers_snapshot: Vec<(ObjectId, Vec<ObjectId>, bool)> = combat.attackers.iter()
            .map(|a| (a.object_id, a.blocked_by.clone(), a.is_blocked))
            .collect();
        for (atk, blockers, blocked) in attackers_snapshot {
            if blocked {
                self.emit(GameEvent::CreatureBlocked { attacker: atk, blockers });
            } else {
                self.emit(GameEvent::CreatureNotBlocked { attacker: atk });
            }
        }

        // Batch event.
        self.emit(GameEvent::BlocksDeclared { blockers: valid });

        // Flag first-strike for the engine to gate the FS sub-step.
        // Recompute every declare-blockers — blockers may grant reach
        // to attackers, FS to blockers, etc.
        let has_fs = self.any_combatant_has_first_strike();
        let combat = self.combat.as_mut().unwrap();
        combat.has_first_strike = has_fs;
        // CR 509.2 — if any attacker is blocked by multiple creatures,
        // pause in OrderBlockers for the active player to choose the
        // damage-assignment order. Otherwise skip the substep.
        let needs_ordering = combat.attackers.iter()
            .any(|a| a.blocked_by.len() >= 2);
        combat.phase = if needs_ordering {
            CombatPhase::OrderBlockers
        } else {
            CombatPhase::PostDeclareBlockers
        };
    }

    /// CR 509.2 — apply the active player's damage-assignment ordering.
    ///
    /// Each ordering is `(attacker, ordered_blockers)`. For every
    /// multi-blocked attacker, the ordering must be a permutation of
    /// that attacker's current `blocked_by` set; otherwise the entry
    /// is rejected. Attackers with 0 or 1 blocker don't need an
    /// ordering and may be omitted; including one is a no-op.
    ///
    /// Returns `true` if every multi-blocked attacker received a valid
    /// ordering and the phase advanced to [`CombatPhase::PostDeclareBlockers`].
    /// Returns `false` (phase unchanged) if any multi-blocked attacker
    /// is missing a valid ordering — lets the caller re-prompt.
    pub fn apply_blocker_ordering(
        &mut self,
        orderings: Vec<(ObjectId, Vec<ObjectId>)>,
    ) -> bool {
        let Some(combat) = self.combat.as_mut() else { return false; };
        if combat.phase != CombatPhase::OrderBlockers { return false; }

        use crate::collections::HashSet;
        // Validate + apply each ordering.
        for (atk_id, new_order) in &orderings {
            let Some(atk) = combat.attackers.iter_mut()
                .find(|a| a.object_id == *atk_id) else { continue; };
            if new_order.len() != atk.blocked_by.len() { continue; }
            let current: HashSet<ObjectId> = atk.blocked_by.iter().copied().collect();
            let proposed: HashSet<ObjectId> = new_order.iter().copied().collect();
            if current != proposed { continue; }
            atk.blocked_by = new_order.clone();
        }

        // Verify every multi-blocked attacker now has an accepted
        // ordering. Simplest check: every multi-blocked attacker must
        // appear in `orderings` with a valid permutation — which, since
        // invalid entries are skipped above, means the attacker's
        // `blocked_by` now matches the corresponding `new_order`.
        let all_ordered = combat.attackers.iter()
            .filter(|a| a.blocked_by.len() >= 2)
            .all(|a| {
                orderings.iter().any(|(id, order)|
                    *id == a.object_id && *order == a.blocked_by)
            });
        if !all_ordered { return false; }

        combat.phase = CombatPhase::PostDeclareBlockers;
        true
    }

    /// Does any attacker or blocker have First Strike or Double Strike?
    fn any_combatant_has_first_strike(&self) -> bool {
        let Some(combat) = self.combat.as_ref() else { return false; };
        let ids = combat.attackers.iter().map(|a| a.object_id)
            .chain(combat.blockers.iter().map(|b| b.object_id));
        for id in ids {
            if self.has_keyword(id, &KeywordAbility::FirstStrike)
                || self.has_keyword(id, &KeywordAbility::DoubleStrike)
            {
                return true;
            }
        }
        false
    }

    /// Post an explicit damage distribution for a multi-blocker
    /// attacker. Overrides the default for that attacker when
    /// `deal_combat_damage` runs.
    ///
    /// Rejects distributions that violate CR 510.1c (order mismatch,
    /// sub-lethal to an earlier blocker, wrong total). Returns `true`
    /// on acceptance. Subsequent accepted calls for the same attacker
    /// replace the prior assignment.
    pub fn set_damage_assignment(&mut self, assignment: DamageAssignment) -> bool {
        if !self.is_legal_damage_assignment(
            assignment.attacker, &assignment.distribution)
        {
            return false;
        }
        let Some(combat) = self.combat.as_mut() else { return false; };
        combat.damage_assignments.retain(|a| a.attacker != assignment.attacker);
        combat.damage_assignments.push(assignment);
        true
    }

    /// CR 510.1c legality predicate for a proposed assignment.
    ///
    /// Rules enforced:
    /// 1. Each `(blocker, amount)` entry appears in `blocked_by` order
    ///    (distribution is a prefix of the ordered blocker list).
    /// 2. Every entry **except possibly the last** assigns ≥ the
    ///    blocker's lethal damage (toughness − marked damage, or 1 if
    ///    the attacker has deathtouch per CR 702.2c).
    /// 3. Sum rule:
    ///    - non-trample: sum == attacker's computed power.
    ///    - trample (CR 702.19b): sum ≤ computed power; any shortfall
    ///      (overflow to defender) requires every blocker to have
    ///      received ≥ lethal.
    pub fn is_legal_damage_assignment(
        &self,
        attacker: ObjectId,
        distribution: &[(ObjectId, u32)],
    ) -> bool {
        let Some(combat) = self.combat.as_ref() else { return false; };
        let Some(_atk) = combat.attackers.iter().find(|a| a.object_id == attacker)
            else { return false; };
        // CR 510.1c — damage is assigned to the original ordered
        // blockers "as though creatures dealt lethal damage weren't
        // there". Filter the declared order to surviving blockers
        // before checking prefix/lethal/sum rules.
        let live_blocked_by = self.live_blockers_of(attacker);

        // Rule 1a — length ≤ live_blocked_by length.
        if distribution.len() > live_blocked_by.len() { return false; }
        // Rule 1b — order matches prefix of live_blocked_by.
        for (i, (id, _)) in distribution.iter().enumerate() {
            if live_blocked_by[i] != *id { return false; }
        }

        let has_dt = self.has_keyword(attacker, &KeywordAbility::Deathtouch);
        let has_trample = self.has_keyword(attacker, &KeywordAbility::Trample);
        let lethal_of = |blk: ObjectId| -> u32 {
            if has_dt { 1 } else { remaining_lethal(self, blk) }
        };

        // Rule 2 — earlier entries must have ≥ lethal.
        for i in 0..distribution.len().saturating_sub(1) {
            let (blk, amt) = distribution[i];
            if amt < lethal_of(blk) { return false; }
        }

        // Rule 3 — sum constraint.
        let atk_power = self.computed_power(attacker).unwrap_or(0);
        if atk_power <= 0 {
            return distribution.iter().all(|(_, a)| *a == 0);
        }
        let atk_power = atk_power as u32;
        let total: u32 = distribution.iter().map(|(_, a)| *a).sum();

        if has_trample {
            if total > atk_power { return false; }
            if total < atk_power {
                // Overflow to defender — every live blocker must have
                // received ≥ lethal.
                if distribution.len() < live_blocked_by.len() { return false; }
                for (blk, amt) in distribution {
                    if *amt < lethal_of(*blk) { return false; }
                }
            }
            true
        } else {
            total == atk_power
        }
    }

    /// CR 511: assign and deal combat damage (regular strike).
    ///
    /// Each attacker:
    /// - If unblocked: full damage → defending player (or planeswalker).
    /// - If blocked: distribute per [`DamageAssignment`] if one was
    ///   posted for this attacker; otherwise use
    ///   [`default_damage_distribution`].
    /// Each blocker deals its power to the attacker it blocks.
    ///
    /// Creatures with First Strike (and without Double Strike) that
    /// already dealt damage in the first-strike sub-step are skipped —
    /// they've already hit. Creatures that died during first-strike
    /// (marked damage ≥ toughness) are also skipped, matching the
    /// CR 510.2 intent without relying on the SBA to remove them
    /// mid-combat. Double Strike deals damage in both passes.
    ///
    /// Advances combat phase to `EndOfCombat`. Damage events carry
    /// `is_combat = true`.
    pub fn deal_combat_damage(&mut self) {
        let Some(combat) = self.combat.clone() else { return; };
        let first_strike_already_ran = combat.first_strike_done;
        self.deal_damage_pass(&combat, DamagePass::Regular { first_strike_already_ran });
        if let Some(c) = self.combat.as_mut() {
            c.phase = CombatPhase::EndOfCombat;
        }
    }

    /// CR 510.2-510.5 — first-strike damage sub-step.
    ///
    /// Runs the damage pass filtered to creatures that have First Strike
    /// or Double Strike. Creatures without either keyword deal no damage
    /// in this pass. Called by the engine when
    /// [`CombatState::has_first_strike`] is set.
    pub fn deal_first_strike_damage(&mut self) {
        let Some(combat) = self.combat.clone() else { return; };
        self.deal_damage_pass(&combat, DamagePass::FirstStrike);
        if let Some(c) = self.combat.as_mut() {
            c.first_strike_done = true;
            c.phase = CombatPhase::RegularDamage;
        }
    }

    /// Shared damage-pass implementation used by both the first-strike
    /// sub-step and regular combat damage.
    fn deal_damage_pass(&mut self, combat: &CombatState, pass: DamagePass) {
        // CR 510.1 — damage within a single pass is assigned
        // simultaneously, so snapshot which combatants are dead going
        // INTO this pass. Mid-pass deaths don't prevent their damage.
        let dead_at_start: crate::collections::HashSet<ObjectId> = combat.attackers.iter()
            .map(|a| a.object_id)
            .chain(combat.blockers.iter().map(|b| b.object_id))
            .filter(|id| self.is_dead_in_combat(*id))
            .collect();

        for atk in &combat.attackers {
            if dead_at_start.contains(&atk.object_id) { continue; }
            if !self.should_deal_damage_this_pass(atk.object_id, pass) { continue; }
            let atk_power = self.computed_power(atk.object_id).unwrap_or(0);
            if atk_power <= 0 { continue; }

            let has_trample = self.has_keyword(atk.object_id, &KeywordAbility::Trample);
            let has_dt = self.has_keyword(atk.object_id, &KeywordAbility::Deathtouch);

            // --- Attacker → defender / blockers ---
            if !atk.is_blocked {
                let target = match atk.defending_planeswalker {
                    Some(pw) => DamageTarget::Object(pw),
                    None => DamageTarget::Player(atk.defending_player),
                };
                self.deal_damage(atk.object_id, target, atk_power as u32, true);
            } else {
                let live_blockers: Vec<ObjectId> = atk.blocked_by.iter()
                    .copied()
                    .filter(|id| !dead_at_start.contains(id))
                    .collect();
                if live_blockers.is_empty() {
                    // CR 702.19d — a blocked creature with Trample
                    // dumps all its damage onto the defender when its
                    // blockers are already dead. Non-trample attackers
                    // simply drop the damage (CR 510.1c-d).
                    if has_trample {
                        let target = match atk.defending_planeswalker {
                            Some(pw) => DamageTarget::Object(pw),
                            None => DamageTarget::Player(atk.defending_player),
                        };
                        self.deal_damage(
                            atk.object_id, target, atk_power as u32, true);
                    }
                    continue;
                }
                // Decide the distribution. Trample is only consulted
                // for the default path — an explicit
                // [`DamageAssignment`] is trusted verbatim (agent's
                // responsibility to be legal). For a trample attacker,
                // any shortfall between sum(distribution) and power
                // overflows to the defender per CR 702.19b.
                let explicit = combat.damage_assignments.iter()
                    .find(|a| a.attacker == atk.object_id);
                let (dist, overflow_to_defender) = match explicit {
                    Some(a) => {
                        let overflow = if has_trample {
                            let sum: u32 = a.distribution.iter()
                                .map(|(_, x)| *x).sum();
                            (atk_power as u32).saturating_sub(sum)
                        } else { 0 };
                        (a.distribution.clone(), overflow)
                    }
                    None if has_trample => trample_damage_distribution(
                        self, &live_blockers, atk_power as u32, has_dt),
                    None => (
                        default_damage_distribution(
                            self, atk.object_id, &live_blockers,
                            atk_power as u32),
                        0u32,
                    ),
                };
                for (blk, amt) in dist {
                    self.deal_damage(
                        atk.object_id,
                        DamageTarget::Object(blk),
                        amt, true);
                }
                if overflow_to_defender > 0 {
                    let target = match atk.defending_planeswalker {
                        Some(pw) => DamageTarget::Object(pw),
                        None => DamageTarget::Player(atk.defending_player),
                    };
                    self.deal_damage(
                        atk.object_id, target,
                        overflow_to_defender, true);
                }
            }
        }

        // --- Blockers → their attacker ---
        for blk in &combat.blockers {
            if dead_at_start.contains(&blk.object_id) { continue; }
            if !self.should_deal_damage_this_pass(blk.object_id, pass) { continue; }
            let blk_power = self.computed_power(blk.object_id).unwrap_or(0);
            if blk_power <= 0 { continue; }
            self.deal_damage(
                blk.object_id,
                DamageTarget::Object(blk.blocking),
                blk_power as u32, true);
        }
    }

    /// CR 510.1c — does `pass` have any attacker requiring a player-
    /// chosen damage distribution (blocked by ≥2 live creatures and
    /// dealing damage this pass)? When false, the engine can call the
    /// damage-deal function directly; when true, it yields a
    /// [`DecisionContext::DistributeDamage`] and waits for
    /// [`Action::AssignCombatDamage`].
    pub fn needs_damage_assignment(&self, pass: PendingDamagePass) -> bool {
        !self.attackers_needing_damage_assignment(pass).is_empty()
    }

    /// Ordered list (by `combat.attackers` order) of attackers that
    /// require a CR 510.1c distribution in `pass`.
    pub fn attackers_needing_damage_assignment(
        &self,
        pass: PendingDamagePass,
    ) -> Vec<ObjectId> {
        let Some(combat) = self.combat.as_ref() else { return Vec::new(); };
        use crate::collections::HashSet;
        let dead: HashSet<ObjectId> = combat.attackers.iter()
            .map(|a| a.object_id)
            .chain(combat.blockers.iter().map(|b| b.object_id))
            .filter(|id| self.is_dead_in_combat(*id))
            .collect();
        let internal_pass = match pass {
            PendingDamagePass::FirstStrike => DamagePass::FirstStrike,
            PendingDamagePass::Regular => DamagePass::Regular {
                first_strike_already_ran: combat.first_strike_done,
            },
        };
        combat.attackers.iter()
            .filter(|a| {
                if dead.contains(&a.object_id) { return false; }
                if !self.should_deal_damage_this_pass(a.object_id, internal_pass) {
                    return false;
                }
                let live: Vec<ObjectId> = a.blocked_by.iter()
                    .copied()
                    .filter(|id| !dead.contains(id))
                    .collect();
                if live.len() >= 2 { return true; }
                // CR 702.19b — trample with a single live blocker still
                // needs a choice when the attacker's power exceeds the
                // blocker's remaining lethal: the controller picks how
                // much of the excess spills to the defender.
                if live.len() == 1
                    && self.has_keyword(a.object_id, &KeywordAbility::Trample)
                {
                    let power = self.computed_power(a.object_id).unwrap_or(0);
                    if power <= 0 { return false; }
                    let has_dt = self.has_keyword(
                        a.object_id, &KeywordAbility::Deathtouch);
                    let lethal = if has_dt { 1 } else {
                        remaining_lethal(self, live[0])
                    };
                    return (power as u32) > lethal;
                }
                false
            })
            .map(|a| a.object_id)
            .collect()
    }

    /// Is this creature eligible to deal damage in the given pass?
    fn should_deal_damage_this_pass(&self, id: ObjectId, pass: DamagePass) -> bool {
        let has_fs = self.has_keyword(id, &KeywordAbility::FirstStrike);
        let has_ds = self.has_keyword(id, &KeywordAbility::DoubleStrike);
        match pass {
            DamagePass::FirstStrike => has_fs || has_ds,
            DamagePass::Regular { first_strike_already_ran } => {
                if !first_strike_already_ran { return true; }
                // FS pass already ran: FS-only creatures skip this pass.
                // DoubleStrike hits both passes.
                has_ds || !has_fs
            }
        }
    }

    /// Has this creature accumulated lethal damage? Used to skip
    /// combatants that died during the first-strike pass so they don't
    /// strike in the regular pass. Mirrors CR 704.5g (lethal damage)
    /// and CR 702.2b (deathtouch lethality) without involving the SBA
    /// loop.
    pub(crate) fn is_dead_in_combat(&self, id: ObjectId) -> bool {
        let Some(obj) = self.objects.get(id) else { return true; };
        let Some(t) = self.computed_toughness(id) else { return false; };
        if t <= 0 { return true; }
        if (obj.damage_marked as i32) >= t { return true; }
        if obj.damage_marked > 0 && obj.has_deathtouch_damage { return true; }
        false
    }

    /// CR 510.1c — blockers of `attacker` the attacking player still
    /// has to consider when assigning damage. Blockers that have
    /// accumulated lethal damage (or deathtouch damage, per CR 702.2c)
    /// are treated "as though they weren't there", so they don't
    /// appear in this list.
    ///
    /// Damage-assignment enumeration
    /// ([`crate::legal_actions`]) and legality
    /// ([`Self::is_legal_damage_assignment`]) both ride on this
    /// filtered view — the raw
    /// [`crate::combat::AttackerAssignment::blocked_by`] is only the
    /// declared-order list from declare-blockers and doesn't self-
    /// update when the first-strike pass kills a blocker.
    /// CR 702.22 — who assigns the combat damage for the
    /// `DistributeDamage` decision over `attackers`. Default is the
    /// active (attacking) player. Banding: if any of those attackers
    /// is blocked by a creature with banding, the *defending* player
    /// (the banding blocker's controller) assigns instead.
    ///
    /// Phase-1 simplification (DEBT): the engine yields one combined
    /// distribution decision, so if banding affects *any* attacker in
    /// the batch the whole decision goes to that attacker's defending
    /// player. Exact for the common single-attacker case and for
    /// all-banding / no-banding batches; a mixed batch is the only
    /// imprecise case (rare — no agent builds bands). The attacking-
    /// side of banding (a band choosing how blockers assign to it) is
    /// not modeled: the engine has no band grouping and each blocker
    /// deals all its damage to its one attacker, so there is no such
    /// choice to redirect.
    pub fn damage_assignment_chooser(&self, attackers: &[ObjectId]) -> PlayerId {
        let active = self.active_player();
        let Some(combat) = self.combat.as_ref() else { return active; };
        for &atk in attackers {
            let Some(info) = combat.attacker(atk) else { continue; };
            let banded = info.blocked_by.iter().any(|&b|
                self.has_keyword(b, &crate::effects::KeywordAbility::Banding));
            if banded {
                return info.defending_player;
            }
        }
        active
    }

    pub fn live_blockers_of(&self, attacker: ObjectId) -> Vec<ObjectId> {
        let Some(combat) = self.combat.as_ref() else { return Vec::new(); };
        let Some(atk) = combat.attacker(attacker) else { return Vec::new(); };
        atk.blocked_by.iter()
            .copied()
            .filter(|id| !self.is_dead_in_combat(*id))
            .collect()
    }

    /// End the combat phase. Clears combat state; the engine follows
    /// up by transitioning the turn to the post-combat main phase.
    pub fn end_combat(&mut self) {
        self.combat = None;
    }
}

// =============================================================================
// Default damage distribution (CR 510.1c)
// =============================================================================

/// Distribute `amount` across `blockers` in their declared order,
/// assigning at least lethal to each before moving on.
///
/// "Lethal" means enough to bring the blocker from its current marked
/// damage to its toughness — so a 2/2 blocker that already has 1
/// damage requires only 1 more to die.
///
/// If the attacker can't meet the lethal threshold for the next
/// blocker in order, remaining damage piles on the last blocker it
/// could damage — which matches CR 510.1c's "assigns the rest of its
/// damage to the next blocker" wording in edge cases.
///
/// Returns a list of `(blocker_id, amount)` entries. Blockers that
/// receive 0 damage are omitted.
pub fn default_damage_distribution(
    state: &GameState,
    _attacker: ObjectId,
    blockers: &[ObjectId],
    amount: u32,
) -> Vec<(ObjectId, u32)> {
    if amount == 0 || blockers.is_empty() { return Vec::new(); }
    if blockers.len() == 1 {
        return vec![(blockers[0], amount)];
    }

    let mut out: Vec<(ObjectId, u32)> = Vec::new();
    let mut remaining = amount;
    for (i, &blk) in blockers.iter().enumerate() {
        let last = i == blockers.len() - 1;
        let lethal = remaining_lethal(state, blk);
        let assign = if last {
            remaining
        } else {
            // Assign min(remaining, lethal) to this blocker, then
            // move on. If we can't meet lethal, the blocker takes
            // whatever's left — but we *must* meet lethal before
            // moving to the next; the "can't meet" case collapses
            // to assigning the full remainder here.
            if remaining < lethal { remaining } else { lethal }
        };
        if assign > 0 { out.push((blk, assign)); }
        remaining -= assign;
        if remaining == 0 { break; }
    }
    out
}

fn remaining_lethal(state: &GameState, id: ObjectId) -> u32 {
    let Some(obj) = state.objects.get(id) else { return 0; };
    let Some(toughness) = obj.raw_toughness_with_counters(None) else { return 0; };
    if toughness <= 0 { return 0; }
    (toughness as u32).saturating_sub(obj.damage_marked)
}

/// CR 702.19b — Trample damage distribution. Assigns the per-blocker
/// lethal threshold to each blocker in declared order and spills the
/// remainder to the defender (returned as the second component).
///
/// With Deathtouch (CR 702.2c) the lethal threshold drops to 1 per
/// blocker — a tramping deathtouch creature pushes nearly all its
/// damage through.
///
/// If the attacker doesn't have enough damage to meet the sum of
/// lethal thresholds, CR 702.19b forbids spilling to the defender;
/// the available damage is distributed as [`default_damage_distribution`]
/// would.
pub fn trample_damage_distribution(
    state: &GameState,
    blockers: &[ObjectId],
    amount: u32,
    has_deathtouch: bool,
) -> (Vec<(ObjectId, u32)>, u32) {
    if blockers.is_empty() || amount == 0 {
        return (Vec::new(), amount);
    }

    let per_blocker_lethal = |id: ObjectId| -> u32 {
        if has_deathtouch { 1 } else { remaining_lethal(state, id) }
    };
    let total_lethal: u32 = blockers.iter()
        .map(|&id| per_blocker_lethal(id))
        .sum();

    if amount < total_lethal {
        // Not enough to trample — fall back to the default per-order
        // distribution. No overflow.
        return (
            default_damage_distribution(state, 0, blockers, amount),
            0,
        );
    }

    // Enough damage for at-least-lethal to every blocker; remainder
    // overflows to the defender.
    let mut out: Vec<(ObjectId, u32)> = Vec::new();
    let mut remaining = amount;
    for &blk in blockers {
        let lethal = per_blocker_lethal(blk);
        if lethal > 0 { out.push((blk, lethal)); }
        remaining -= lethal;
    }
    (out, remaining)
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mana::ManaCost;
    use crate::objects::{Characteristics, GameObject};
    use crate::zones::Zone;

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

    fn planeswalker_chars(loyalty: i32) -> Characteristics {
        Characteristics {
            types: TypeLine::PLANESWALKER.into(),
            loyalty: Some(loyalty),
            ..Default::default()
        }
    }

    fn put_creature(s: &mut GameState, owner: PlayerId, p: i32, t: i32) -> ObjectId {
        let id = s.allocate_object_id();
        let mut obj = GameObject::new(id, owner, Zone::Battlefield, 1, creature_chars(p, t));
        obj.controller = owner;
        s.objects.insert(obj);
        id
    }

    fn ready(id: ObjectId, s: &mut GameState) {
        let obj = s.objects.get_mut(id).unwrap();
        obj.status.summoning_sick = false;
    }

    // --- CombatState basics -------------------------------------------------

    #[test]
    fn new_combat_state_is_predeclare() {
        let c = CombatState::new();
        assert_eq!(c.phase, CombatPhase::PreDeclareAttackers);
        assert!(c.attackers.is_empty());
    }

    // --- begin_combat / phase transitions -----------------------------------

    #[test]
    fn begin_combat_sets_state() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        assert!(s.combat.is_some());
    }

    #[test]
    fn enter_declare_attackers_transitions_phase() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        s.enter_declare_attackers();
        assert_eq!(s.combat.as_ref().unwrap().phase, CombatPhase::DeclareAttackers);
    }

    // --- apply_declared_attackers ------------------------------------------

    #[test]
    fn declare_attackers_taps_and_records() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 3, 3);
        ready(atk, &mut s);

        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk,
            defending: DefendingEntity::Player(1),
        }]);

        assert!(s.objects.get(atk).unwrap().is_tapped());
        let combat = s.combat.as_ref().unwrap();
        assert_eq!(combat.phase, CombatPhase::PostDeclareAttackers);
        assert_eq!(combat.attackers.len(), 1);
        assert_eq!(combat.attackers[0].object_id, atk);
        assert_eq!(combat.attackers[0].defending_player, 1);
    }

    #[test]
    fn declare_attackers_emits_events() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 2, 2);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk,
            defending: DefendingEntity::Player(1),
        }]);
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::CreatureAttacks { attacker, .. } if *attacker == atk)));
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::AttacksDeclared { .. })));
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::Tapped { object_id } if *object_id == atk)));
    }

    #[test]
    fn declare_attackers_filters_invalid() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        // Summoning-sick → invalid attacker.
        let sick = put_creature(&mut s, 0, 2, 2);
        s.objects.get_mut(sick).unwrap().status.summoning_sick = true;
        // Already tapped → invalid.
        let tapped = put_creature(&mut s, 0, 2, 2);
        s.objects.get_mut(tapped).unwrap().tap();

        s.apply_declared_attackers(vec![
            AttackerDeclaration { attacker: sick, defending: DefendingEntity::Player(1) },
            AttackerDeclaration { attacker: tapped, defending: DefendingEntity::Player(1) },
        ]);
        assert!(s.combat.as_ref().unwrap().attackers.is_empty());
    }

    /// CR 702.3b — a creature with Defender can't attack. The apply
    /// path must silently drop a Defender declaration even though the
    /// creature is otherwise eligible; otherwise an agent feeding raw
    /// declarations could bypass `legal_actions::can_attack`.
    #[test]
    fn declare_attackers_drops_defender_keyword() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let wall = put_creature(&mut s, 0, 0, 4);
        ready(wall, &mut s);
        s.objects.get_mut(wall).unwrap().characteristics.keywords
            .push(KeywordAbility::Defender);

        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: wall,
            defending: DefendingEntity::Player(1),
        }]);

        assert!(s.combat.as_ref().unwrap().attackers.is_empty(),
            "Defender creature must not be recorded as attacker");
        assert!(!s.objects.get(wall).unwrap().is_tapped(),
            "dropped attacker must not be tapped");
        assert!(!s.event_log.iter().any(|e|
            matches!(e, GameEvent::CreatureAttacks { attacker, .. }
                if *attacker == wall)),
            "no CreatureAttacks event for a dropped Defender attacker");
    }

    /// CR 509.1a — a Pacifism-style "can't attack" continuous effect
    /// blocks attack declaration. Apply-path re-check mirrors
    /// `legal_actions::can_attack`.
    #[test]
    fn declare_attackers_drops_cant_attack_restriction() {
        use crate::effects::Effect;
        use crate::layers::Duration;
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 2, 2);
        ready(atk, &mut s);
        Effect::ForbidAttacking {
            target: atk,
            duration: Duration::EndOfTurn,
        }.execute(&mut s);
        assert!(s.cant_attack(atk), "test precondition");

        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk,
            defending: DefendingEntity::Player(1),
        }]);

        assert!(s.combat.as_ref().unwrap().attackers.is_empty(),
            "cant_attack creature must not be recorded as attacker");
        assert!(!s.objects.get(atk).unwrap().is_tapped(),
            "dropped attacker must not be tapped");
    }

    #[test]
    fn vigilance_attacker_does_not_tap() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 3, 3);
        ready(atk, &mut s);
        // Give the attacker Vigilance as a base characteristic.
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::Vigilance);

        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk,
            defending: DefendingEntity::Player(1),
        }]);

        // Recorded as an attacker but not tapped.
        assert!(!s.objects.get(atk).unwrap().is_tapped());
        assert_eq!(s.combat.as_ref().unwrap().attackers.len(), 1);
        // No Tapped event emitted for this attacker.
        assert!(!s.event_log.iter().any(|e|
            matches!(e, GameEvent::Tapped { object_id } if *object_id == atk)));
    }

    #[test]
    fn declare_attackers_against_planeswalker_sets_defender_from_controller() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 3, 3);
        ready(atk, &mut s);
        let pw_id = s.allocate_object_id();
        let mut pw = GameObject::new(pw_id, 1, Zone::Battlefield, 2, planeswalker_chars(4));
        pw.controller = 1;
        s.objects.insert(pw);

        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk,
            defending: DefendingEntity::Planeswalker(pw_id),
        }]);
        let combat = s.combat.as_ref().unwrap();
        assert_eq!(combat.attackers[0].defending_player, 1);
        assert_eq!(combat.attackers[0].defending_planeswalker, Some(pw_id));
    }

    // --- apply_declared_blockers -------------------------------------------

    #[test]
    fn declare_blockers_records_pairings() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 3, 3);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();

        let blk = put_creature(&mut s, 1, 2, 2);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: blk, blocking: atk,
        }]);

        let combat = s.combat.as_ref().unwrap();
        assert_eq!(combat.phase, CombatPhase::PostDeclareBlockers);
        assert_eq!(combat.blockers.len(), 1);
        let a = combat.attacker(atk).unwrap();
        assert!(a.is_blocked);
        assert_eq!(a.blocked_by, vec![blk]);
    }

    #[test]
    fn legal_block_declaration_accepts_multi_attacker_block() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        // P0 attacks with two creatures.
        let atk1 = put_creature(&mut s, 0, 2, 2); ready(atk1, &mut s);
        let atk2 = put_creature(&mut s, 0, 2, 2); ready(atk2, &mut s);
        s.apply_declared_attackers(vec![
            AttackerDeclaration { attacker: atk1, defending: DefendingEntity::Player(1) },
            AttackerDeclaration { attacker: atk2, defending: DefendingEntity::Player(1) },
        ]);
        s.enter_declare_blockers();
        // P1 has two blockers.
        let blk1 = put_creature(&mut s, 1, 1, 1); ready(blk1, &mut s);
        let blk2 = put_creature(&mut s, 1, 1, 1); ready(blk2, &mut s);

        // Block each attacker with a DIFFERENT blocker — the case the
        // single-attacker enumeration + match_block rejected.
        let ok = vec![
            BlockerDeclaration { blocker: blk1, blocking: atk1 },
            BlockerDeclaration { blocker: blk2, blocking: atk2 },
        ];
        assert!(legal_block_declaration(&s, 1, &ok).is_some(),
            "blocking two different attackers with two creatures is legal");

        // Can't block with the attacking player's creature.
        let foreign = vec![BlockerDeclaration { blocker: atk1, blocking: atk2 }];
        assert!(legal_block_declaration(&s, 1, &foreign).is_none(),
            "a creature you don't control can't block");

        // One creature can't block two attackers.
        let dup = vec![
            BlockerDeclaration { blocker: blk1, blocking: atk1 },
            BlockerDeclaration { blocker: blk1, blocking: atk2 },
        ];
        assert!(legal_block_declaration(&s, 1, &dup).is_none(),
            "one creature can't block two attackers");

        // Blocking a non-attacker is illegal.
        let nonatk = vec![BlockerDeclaration { blocker: blk1, blocking: blk2 }];
        assert!(legal_block_declaration(&s, 1, &nonatk).is_none(),
            "the blocked object must be an attacker");

        // The empty declaration (block nothing) is always legal.
        assert!(legal_block_declaration(&s, 1, &[]).is_some());
    }

    #[test]
    fn declare_blockers_filters_tapped_or_missing() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 3, 3);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();

        let tapped_blk = put_creature(&mut s, 1, 2, 2);
        s.objects.get_mut(tapped_blk).unwrap().tap();

        s.apply_declared_blockers(vec![
            BlockerDeclaration { blocker: tapped_blk, blocking: atk },
            BlockerDeclaration { blocker: 999, blocking: atk }, // missing
        ]);
        assert!(s.combat.as_ref().unwrap().blockers.is_empty());
    }

    #[test]
    fn declare_blockers_ignores_duplicate_blocker_entries() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 3, 3);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();

        let blk = put_creature(&mut s, 1, 2, 2);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![
            BlockerDeclaration { blocker: blk, blocking: atk },
            BlockerDeclaration { blocker: blk, blocking: atk }, // dup
        ]);
        assert_eq!(s.combat.as_ref().unwrap().blockers.len(), 1);
    }

    #[test]
    fn flying_attacker_is_not_blocked_by_non_flying_non_reach() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 3, 3);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::Flying);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();

        let ground = put_creature(&mut s, 1, 2, 2);
        ready(ground, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: ground, blocking: atk,
        }]);

        // Ground blocker was rejected — attacker remains unblocked.
        let combat = s.combat.as_ref().unwrap();
        assert!(combat.blockers.is_empty());
        assert!(!combat.attacker(atk).unwrap().is_blocked);
    }

    #[test]
    fn reach_creature_can_block_flying() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 3, 3);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::Flying);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();

        let reach = put_creature(&mut s, 1, 2, 3);
        s.objects.get_mut(reach).unwrap().characteristics.keywords
            .push(KeywordAbility::Reach);
        ready(reach, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: reach, blocking: atk,
        }]);

        assert_eq!(s.combat.as_ref().unwrap().blockers.len(), 1);
    }

    #[test]
    fn menace_attacker_cannot_be_single_blocked() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 3, 3);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::Menace);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();

        let blk = put_creature(&mut s, 1, 2, 2);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: blk, blocking: atk,
        }]);
        // Menace: single blocker dropped.
        assert!(s.combat.as_ref().unwrap().blockers.is_empty());
    }

    // --- CR 702.14 Landwalk ------------------------------------------------

    // SmallString is a u32 handle; tests use a literal id for the
    // "Forest" subtype on both the keyword payload and the land's
    // subtype set, so equality is exact without an interner.
    const FOREST: crate::types::SmallString = 7;
    const MOUNTAIN: crate::types::SmallString = 9;

    fn put_land(s: &mut GameState, owner: PlayerId, subtype: crate::types::SmallString)
        -> ObjectId
    {
        let id = s.allocate_object_id();
        let mut subtypes = crate::types::SubtypeSet::new();
        subtypes.insert(subtype);
        let chars = Characteristics {
            types: TypeLine::LAND.into(),
            subtypes,
            ..Default::default()
        };
        let mut obj = GameObject::new(id, owner, Zone::Battlefield, 1, chars);
        obj.controller = owner;
        s.objects.insert(obj);
        id
    }

    fn forestwalker_attacking_p1(s: &mut GameState) -> ObjectId {
        let atk = put_creature(s, 0, 3, 3);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::Landwalk(FOREST));
        ready(atk, s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        atk
    }

    #[test]
    fn landwalk_unblockable_when_defender_controls_matching_land() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = forestwalker_attacking_p1(&mut s);
        put_land(&mut s, 1, FOREST); // defender controls a Forest

        assert_eq!(s.block_constraints(atk).max_blockers, Some(0));

        let blk = put_creature(&mut s, 1, 2, 2);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: blk, blocking: atk,
        }]);
        // Landwalk: the declared blocker is dropped.
        assert!(s.combat.as_ref().unwrap().blockers.is_empty());
        assert!(!s.combat.as_ref().unwrap().attacker(atk).unwrap().is_blocked);
    }

    #[test]
    fn landwalk_blockable_when_defender_has_no_matching_land() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = forestwalker_attacking_p1(&mut s);
        put_land(&mut s, 1, MOUNTAIN); // wrong land type
        put_land(&mut s, 0, FOREST);   // a Forest, but the attacker controls it

        assert_eq!(s.block_constraints(atk).max_blockers, None);

        let blk = put_creature(&mut s, 1, 2, 2);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: blk, blocking: atk,
        }]);
        // No matching land on the defender — the block stands.
        assert_eq!(s.combat.as_ref().unwrap().blockers.len(), 1);
    }

    #[test]
    fn landwalk_irrelevant_to_attacker_without_the_keyword() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 3, 3);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        put_land(&mut s, 1, FOREST);
        // No landwalk keyword → defender's Forest is irrelevant.
        assert_eq!(s.block_constraints(atk).max_blockers, None);
    }

    // --- Pass 2 static evasion (blocker_eligible) --------------------------

    fn elig(s: &GameState, blk: ObjectId, atk: ObjectId) -> bool {
        s.blocker_eligible(blk, atk)
    }
    fn kw(s: &mut GameState, id: ObjectId, k: KeywordAbility) {
        s.objects.get_mut(id).unwrap().characteristics.keywords.push(k);
    }

    #[test]
    fn fear_only_artifact_or_black_creatures_block() {
        let mut s = GameState::new(2, 0);
        let atk = put_creature(&mut s, 0, 2, 2);
        kw(&mut s, atk, KeywordAbility::Fear);
        let green = put_creature(&mut s, 1, 2, 2); // default green
        let black = put_creature(&mut s, 1, 2, 2);
        s.objects.get_mut(black).unwrap().characteristics.colors = ColorSet::black();
        let artifact = put_creature(&mut s, 1, 2, 2);
        let a = s.objects.get_mut(artifact).unwrap();
        a.characteristics.colors = ColorSet::colorless();
        a.characteristics.types = (TypeLine::ARTIFACT | TypeLine::CREATURE).into();

        assert!(!elig(&s, green, atk));
        assert!(elig(&s, black, atk));
        assert!(elig(&s, artifact, atk));
    }

    #[test]
    fn intimidate_only_artifact_or_shared_color() {
        let mut s = GameState::new(2, 0);
        let atk = put_creature(&mut s, 0, 2, 2); // green
        kw(&mut s, atk, KeywordAbility::Intimidate);
        let green = put_creature(&mut s, 1, 2, 2); // shares green
        let red = put_creature(&mut s, 1, 2, 2);
        s.objects.get_mut(red).unwrap().characteristics.colors = ColorSet::red();
        let artifact = put_creature(&mut s, 1, 2, 2);
        let a = s.objects.get_mut(artifact).unwrap();
        a.characteristics.colors = ColorSet::colorless();
        a.characteristics.types = (TypeLine::ARTIFACT | TypeLine::CREATURE).into();

        assert!(elig(&s, green, atk));
        assert!(!elig(&s, red, atk));
        assert!(elig(&s, artifact, atk));
    }

    #[test]
    fn shadow_segregates_both_directions() {
        let mut s = GameState::new(2, 0);
        let shadow_atk = put_creature(&mut s, 0, 2, 2);
        kw(&mut s, shadow_atk, KeywordAbility::Shadow);
        let normal_blk = put_creature(&mut s, 1, 2, 2);
        let shadow_blk = put_creature(&mut s, 1, 2, 2);
        kw(&mut s, shadow_blk, KeywordAbility::Shadow);

        assert!(!elig(&s, normal_blk, shadow_atk)); // non-shadow can't block shadow
        assert!(elig(&s, shadow_blk, shadow_atk));   // shadow blocks shadow
        // And a shadow creature can't block a normal attacker.
        let normal_atk = put_creature(&mut s, 0, 2, 2);
        assert!(!elig(&s, shadow_blk, normal_atk));
    }

    #[test]
    fn horsemanship_only_horsemanship_blocks() {
        let mut s = GameState::new(2, 0);
        let atk = put_creature(&mut s, 0, 2, 2);
        kw(&mut s, atk, KeywordAbility::Horsemanship);
        let normal = put_creature(&mut s, 1, 2, 2);
        let horse = put_creature(&mut s, 1, 2, 2);
        kw(&mut s, horse, KeywordAbility::Horsemanship);

        assert!(!elig(&s, normal, atk));
        assert!(elig(&s, horse, atk));
    }

    #[test]
    fn skulk_blocks_only_no_greater_power() {
        let mut s = GameState::new(2, 0);
        let atk = put_creature(&mut s, 0, 2, 2);
        kw(&mut s, atk, KeywordAbility::Skulk);
        let bigger = put_creature(&mut s, 1, 3, 3);
        let equal = put_creature(&mut s, 1, 2, 2);
        let smaller = put_creature(&mut s, 1, 1, 1);

        assert!(!elig(&s, bigger, atk));
        assert!(elig(&s, equal, atk));
        assert!(elig(&s, smaller, atk));
    }

    #[test]
    fn fear_enforced_end_to_end_through_apply() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 2, 2);
        kw(&mut s, atk, KeywordAbility::Fear);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let green = put_creature(&mut s, 1, 2, 2);
        ready(green, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: green, blocking: atk,
        }]);
        // Non-artifact non-black blocker rejected by the shared filter.
        assert!(s.combat.as_ref().unwrap().blockers.is_empty());
    }

    #[test]
    fn menace_attacker_can_be_double_blocked() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 3, 3);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::Menace);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();

        let b1 = put_creature(&mut s, 1, 1, 1);
        let b2 = put_creature(&mut s, 1, 1, 1);
        ready(b1, &mut s);
        ready(b2, &mut s);
        s.apply_declared_blockers(vec![
            BlockerDeclaration { blocker: b1, blocking: atk },
            BlockerDeclaration { blocker: b2, blocking: atk },
        ]);
        assert_eq!(s.combat.as_ref().unwrap().blockers.len(), 2);
    }

    #[test]
    fn declare_blockers_emits_blocked_and_not_blocked() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let blocked_atk = put_creature(&mut s, 0, 3, 3);
        let unblocked_atk = put_creature(&mut s, 0, 1, 1);
        ready(blocked_atk, &mut s);
        ready(unblocked_atk, &mut s);
        s.apply_declared_attackers(vec![
            AttackerDeclaration { attacker: blocked_atk, defending: DefendingEntity::Player(1) },
            AttackerDeclaration { attacker: unblocked_atk, defending: DefendingEntity::Player(1) },
        ]);
        s.enter_declare_blockers();

        let blk = put_creature(&mut s, 1, 2, 2);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: blk, blocking: blocked_atk,
        }]);

        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::CreatureBlocked { attacker, .. } if *attacker == blocked_atk)));
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::CreatureNotBlocked { attacker } if *attacker == unblocked_atk)));
    }

    // --- First strike / Double strike -------------------------------------

    #[test]
    fn first_strike_attacker_kills_non_fs_blocker_without_taking_damage() {
        // 2/2 First Strike vs 2/2 vanilla blocker.
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 2, 2);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::FirstStrike);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let blk = put_creature(&mut s, 1, 2, 2);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: blk, blocking: atk,
        }]);
        assert!(s.combat.as_ref().unwrap().has_first_strike);

        s.deal_first_strike_damage();
        // Blocker took 2 (lethal). Attacker has no damage yet.
        assert_eq!(s.objects.get(blk).unwrap().damage_marked, 2);
        assert_eq!(s.objects.get(atk).unwrap().damage_marked, 0);

        s.deal_combat_damage();
        // Regular pass: blocker is dead, doesn't strike back.
        assert_eq!(s.objects.get(atk).unwrap().damage_marked, 0);
    }

    #[test]
    fn double_strike_hits_both_passes() {
        // 2/2 Double Strike vs 4/4 vanilla blocker.
        // FS pass: attacker strikes for 2, blocker doesn't (no FS/DS).
        // Regular pass: attacker strikes again for 2 AND blocker
        // strikes back for 4 (CR 510.1 simultaneous — blocker wasn't
        // dead at pass start, so it swings). Blocker ends at 4/4 lethal;
        // attacker ends at 4 damage, lethal.
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 2, 2);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::DoubleStrike);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let blk = put_creature(&mut s, 1, 4, 4);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: blk, blocking: atk,
        }]);

        s.deal_first_strike_damage();
        s.deal_combat_damage();
        assert_eq!(s.objects.get(blk).unwrap().damage_marked, 4);
        assert_eq!(s.objects.get(atk).unwrap().damage_marked, 4);
    }

    #[test]
    fn double_strike_kills_smaller_blocker_in_fs_pass_without_taking_damage() {
        // 2/2 Double Strike vs 2/2 vanilla blocker.
        // FS pass: DS attacker deals 2 → blocker dies. Blocker never strikes.
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 2, 2);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::DoubleStrike);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let blk = put_creature(&mut s, 1, 2, 2);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: blk, blocking: atk,
        }]);

        s.deal_first_strike_damage();
        s.deal_combat_damage();
        assert_eq!(s.objects.get(blk).unwrap().damage_marked, 2);
        assert_eq!(s.objects.get(atk).unwrap().damage_marked, 0);
    }

    #[test]
    fn regular_strike_only_deals_no_first_strike_damage() {
        // Plain 2/2 attacker vs plain 2/2 blocker, no FS involved.
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 2, 2);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let blk = put_creature(&mut s, 1, 2, 2);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: blk, blocking: atk,
        }]);
        assert!(!s.combat.as_ref().unwrap().has_first_strike);

        s.deal_first_strike_damage();
        // No FS or DS present → no damage.
        assert_eq!(s.objects.get(blk).unwrap().damage_marked, 0);
        assert_eq!(s.objects.get(atk).unwrap().damage_marked, 0);

        s.deal_combat_damage();
        // Regular pass: mutual 2 damage.
        assert_eq!(s.objects.get(blk).unwrap().damage_marked, 2);
        assert_eq!(s.objects.get(atk).unwrap().damage_marked, 2);
    }

    #[test]
    fn first_strike_and_double_strike_trade_correctly() {
        // 3/3 First Strike attacker vs 2/2 Double Strike blocker.
        // FS pass: both deal damage (FS attacker 3, DS blocker 2).
        // Attacker now has 2 marked (not lethal, toughness 3).
        // Blocker dies (2 marked ≥ 2 toughness).
        // Regular pass: only DS deals again — but blocker is dead, so 0.
        // Net: attacker survives with 2 damage, blocker dies.
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 3, 3);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::FirstStrike);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let blk = put_creature(&mut s, 1, 2, 2);
        s.objects.get_mut(blk).unwrap().characteristics.keywords
            .push(KeywordAbility::DoubleStrike);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: blk, blocking: atk,
        }]);

        s.deal_first_strike_damage();
        s.deal_combat_damage();
        assert_eq!(s.objects.get(blk).unwrap().damage_marked, 3);
        assert_eq!(s.objects.get(atk).unwrap().damage_marked, 2);
    }

    // --- deal_combat_damage ------------------------------------------------

    #[test]
    fn unblocked_attacker_damages_defending_player() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 3, 3);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        s.apply_declared_blockers(vec![]);
        s.deal_combat_damage();

        assert_eq!(s.player(1).life, 20 - 3);
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::DamageDealt {
                target: DamageTarget::Player(1), amount: 3, is_combat: true, ..
            })));
    }

    #[test]
    fn unblocked_attacker_damages_planeswalker() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 3, 3);
        ready(atk, &mut s);
        let pw_id = s.allocate_object_id();
        let mut pw = GameObject::new(pw_id, 1, Zone::Battlefield, 2, planeswalker_chars(4));
        pw.controller = 1;
        pw.add_counters(CounterKind::Loyalty, 4);
        s.objects.insert(pw);

        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk,
            defending: DefendingEntity::Planeswalker(pw_id),
        }]);
        s.enter_declare_blockers();
        s.apply_declared_blockers(vec![]);
        s.deal_combat_damage();

        // CR 120.3c — the damage removes loyalty; nothing is marked on
        // a noncreature planeswalker (A1.5bc). This test asserted
        // marked damage before, which encoded the defect.
        let pw = s.objects.get(pw_id).unwrap();
        assert_eq!(pw.count_counters(CounterKind::Loyalty), 1);
        assert_eq!(pw.damage_marked, 0);
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::CounterRemoved { object_id, kind: CounterKind::Loyalty, count: 3 }
                if *object_id == pw_id)));
        // Defending player took no life loss.
        assert_eq!(s.player(1).life, 20);
    }

    /// A planeswalker that is also a creature takes both results of
    /// damage (CR 120.3c and 120.3e), and a source with infect still
    /// removes loyalty from a noncreature planeswalker rather than
    /// putting −1/−1 counters on it (A1.5bc).
    #[test]
    fn damage_to_a_planeswalker_creature_and_from_infect() {
        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, 3, 3);
        let both = s.allocate_object_id();
        let mut chars = planeswalker_chars(4);
        chars.types = TypeLine(TypeLine::PLANESWALKER | TypeLine::CREATURE);
        chars.power = Some(PtValue::Fixed(5));
        chars.toughness = Some(PtValue::Fixed(5));
        let mut obj = GameObject::new(both, 1, Zone::Battlefield, 2, chars);
        obj.controller = 1;
        obj.add_counters(CounterKind::Loyalty, 4);
        s.objects.insert(obj);
        s.deal_damage(src, DamageTarget::Object(both), 3, false);
        let o = s.objects.get(both).unwrap();
        assert_eq!((o.count_counters(CounterKind::Loyalty), o.damage_marked), (1, 3));

        let walker = s.allocate_object_id();
        let mut obj = GameObject::new(walker, 1, Zone::Battlefield, 2, planeswalker_chars(4));
        obj.controller = 1;
        obj.add_counters(CounterKind::Loyalty, 4);
        s.objects.insert(obj);
        s.objects.get_mut(src).unwrap().characteristics.keywords.push(KeywordAbility::Infect);
        s.deal_damage(src, DamageTarget::Object(walker), 2, false);
        let o = s.objects.get(walker).unwrap();
        assert_eq!(o.count_counters(CounterKind::Loyalty), 2);
        assert_eq!(o.count_counters(CounterKind::MinusOneMinusOne), 0);
        assert_eq!(o.damage_marked, 0);
    }

    /// Damage reads the recipient's computed types (A1.5bc): a planeswalker
    /// that a layer-4 effect has made only a creature takes creature damage
    /// and keeps its loyalty, and a creature that gains the planeswalker
    /// type loses loyalty as well as taking the damage.
    #[test]
    fn damage_reads_a_changed_planeswalker_type() {
        use crate::layers::{ContinuousEffect, ContinuousEffectKind, Duration, Layer};
        fn only_a_creature(_: ObjectId, chars: &mut Characteristics, _: &GameState) {
            if chars.types.is_planeswalker() {
                chars.types = TypeLine(TypeLine::CREATURE);
                chars.power = Some(PtValue::Fixed(4));
                chars.toughness = Some(PtValue::Fixed(4));
            }
        }
        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, 2, 2);
        let walker = s.allocate_object_id();
        let mut obj = GameObject::new(walker, 1, Zone::Battlefield, 2, planeswalker_chars(4));
        obj.controller = 1;
        obj.add_counters(CounterKind::Loyalty, 4);
        s.objects.insert(obj);
        s.add_continuous_effect(ContinuousEffect {
            source: walker, layer: Layer::L4Type, timestamp: 0,
            duration: Duration::Permanent, dependency: None, printed: None,
            kind: ContinuousEffectKind::Custom(only_a_creature),
        });
        s.deal_damage(src, DamageTarget::Object(walker), 2, false);
        let o = s.objects.get(walker).unwrap();
        assert_eq!((o.count_counters(CounterKind::Loyalty), o.damage_marked), (4, 2),
            "no longer a planeswalker: creature damage, loyalty kept");

        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, 2, 2);
        let bear = put_creature(&mut s, 1, 4, 4);
        s.objects.get_mut(bear).unwrap().add_counters(CounterKind::Loyalty, 4);
        s.add_continuous_effect(ContinuousEffect::add_type(
            bear, bear, TypeLine(TypeLine::PLANESWALKER), Duration::Permanent));
        s.deal_damage(src, DamageTarget::Object(bear), 2, false);
        let o = s.objects.get(bear).unwrap();
        assert_eq!((o.count_counters(CounterKind::Loyalty), o.damage_marked), (2, 2),
            "now also a planeswalker: both results");
    }

    fn battle_chars(defense: u32) -> Characteristics {
        let _ = defense; // counters placed by the caller
        Characteristics {
            types: TypeLine::BATTLE.into(),
            ..Default::default()
        }
    }

    #[test]
    fn unblocked_attacker_removes_battle_defense_counters() {
        // CR 310.8 — combat damage to a battle removes that many
        // defense counters (not marked as creature damage).
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 3, 3);
        ready(atk, &mut s);
        let b_id = s.allocate_object_id();
        let mut b = GameObject::new(b_id, 1, Zone::Battlefield, 2, battle_chars(5));
        b.controller = 1;
        b.add_counters(CounterKind::Defense, 5);
        s.objects.insert(b);

        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk,
            defending: DefendingEntity::Battle(b_id),
        }]);
        s.enter_declare_blockers();
        s.apply_declared_blockers(vec![]);
        s.deal_combat_damage();

        let b = s.objects.get(b_id).unwrap();
        assert_eq!(b.count_counters(CounterKind::Defense), 2,
            "3 damage removes 3 of 5 defense counters");
        assert_eq!(b.damage_marked, 0, "battles don't take marked damage");
        assert_eq!(s.player(1).life, 20, "battle's controller takes no life loss");
    }

    #[test]
    fn battle_at_zero_defense_is_defeated_by_sba() {
        let mut s = GameState::new(2, 0);
        let b_id = s.allocate_object_id();
        let mut b = GameObject::new(b_id, 1, Zone::Battlefield, 2, battle_chars(1));
        b.controller = 1;
        b.add_counters(CounterKind::Defense, 1);
        s.objects.insert(b);

        // One defense counter → still on the battlefield.
        crate::sba::apply_state_based_actions(&mut s);
        assert!(s.objects.get(b_id).is_some_and(|o| o.zone.is_battlefield()));

        // Remove the last counter → SBA puts it into the graveyard.
        s.objects.get_mut(b_id).unwrap().remove_counters(CounterKind::Defense, 1);
        crate::sba::apply_state_based_actions(&mut s);
        let count_on_bf = s.objects.objects_in_zone(Zone::Battlefield)
            .filter(|o| o.characteristics.types.is_battle()).count();
        assert_eq!(count_on_bf, 0, "0-defense battle is defeated (CR 704.5t)");
    }

    #[test]
    fn blocked_single_blocker_trades_damage_both_ways() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 3, 3);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let blk = put_creature(&mut s, 1, 2, 2);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: blk, blocking: atk,
        }]);
        s.deal_combat_damage();

        // Blocker takes 3 damage; attacker takes 2.
        assert_eq!(s.objects.get(blk).unwrap().damage_marked, 3);
        assert_eq!(s.objects.get(atk).unwrap().damage_marked, 2);
        // Defending player takes 0 (all damage to blocker).
        assert_eq!(s.player(1).life, 20);
    }

    #[test]
    fn blocked_attacker_with_multiple_blockers_default_distribution() {
        // 4-power attacker, blockers 2/2 and 3/3. Default assigns
        // lethal to first (2) then remaining (2) to second.
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 4, 4);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let blk1 = put_creature(&mut s, 1, 1, 2);
        let blk2 = put_creature(&mut s, 1, 2, 3);
        ready(blk1, &mut s);
        ready(blk2, &mut s);
        s.apply_declared_blockers(vec![
            BlockerDeclaration { blocker: blk1, blocking: atk },
            BlockerDeclaration { blocker: blk2, blocking: atk },
        ]);
        s.deal_combat_damage();

        assert_eq!(s.objects.get(blk1).unwrap().damage_marked, 2);
        assert_eq!(s.objects.get(blk2).unwrap().damage_marked, 2);
        // Each blocker returns its power (1 + 2 = 3) to the attacker.
        assert_eq!(s.objects.get(atk).unwrap().damage_marked, 3);
    }

    #[test]
    fn explicit_damage_assignment_overrides_default() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 4, 4);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let blk1 = put_creature(&mut s, 1, 1, 2);
        let blk2 = put_creature(&mut s, 1, 2, 3);
        ready(blk1, &mut s);
        ready(blk2, &mut s);
        s.apply_declared_blockers(vec![
            BlockerDeclaration { blocker: blk1, blocking: atk },
            BlockerDeclaration { blocker: blk2, blocking: atk },
        ]);

        // Attacker's controller chooses: 3 to blk1, 1 to blk2. Legal
        // per CR 510.1c — blk1's lethal is 2, and 3 ≥ 2, so assigning
        // more than lethal to an earlier blocker and spilling the
        // remainder to the next is a valid choice.
        let accepted = s.set_damage_assignment(DamageAssignment {
            attacker: atk,
            distribution: vec![(blk1, 3), (blk2, 1)],
        });
        assert!(accepted, "distribution satisfies CR 510.1c");
        s.deal_combat_damage();
        assert_eq!(s.objects.get(blk1).unwrap().damage_marked, 3);
        assert_eq!(s.objects.get(blk2).unwrap().damage_marked, 1);
    }

    // --- CR 509.2 blocker ordering -----------------------------------------

    fn put_multi_block_scenario(s: &mut GameState)
        -> (ObjectId, ObjectId, ObjectId)
    {
        s.begin_combat();
        let atk = put_creature(s, 0, 5, 5);
        ready(atk, s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let b1 = put_creature(s, 1, 2, 2);
        let b2 = put_creature(s, 1, 1, 4);
        ready(b1, s);
        ready(b2, s);
        s.apply_declared_blockers(vec![
            BlockerDeclaration { blocker: b1, blocking: atk },
            BlockerDeclaration { blocker: b2, blocking: atk },
        ]);
        (atk, b1, b2)
    }

    #[test]
    fn apply_declared_blockers_multi_block_enters_order_phase() {
        let mut s = GameState::new(2, 0);
        let _ = put_multi_block_scenario(&mut s);
        assert_eq!(s.combat.as_ref().unwrap().phase,
            CombatPhase::OrderBlockers,
            "multi-block must pause in OrderBlockers for CR 509.2");
    }

    #[test]
    fn apply_declared_blockers_single_block_skips_order_phase() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 3, 3);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let blk = put_creature(&mut s, 1, 2, 2);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![
            BlockerDeclaration { blocker: blk, blocking: atk },
        ]);
        assert_eq!(s.combat.as_ref().unwrap().phase,
            CombatPhase::PostDeclareBlockers,
            "single-blocker combat skips the ordering substep");
    }

    #[test]
    fn apply_blocker_ordering_reorders_blocked_by() {
        let mut s = GameState::new(2, 0);
        let (atk, b1, b2) = put_multi_block_scenario(&mut s);
        // Declared order was (b1, b2); active player reorders to (b2, b1).
        let applied = s.apply_blocker_ordering(vec![(atk, vec![b2, b1])]);
        assert!(applied, "valid permutation must be accepted");
        assert_eq!(s.combat.as_ref().unwrap()
            .attacker(atk).unwrap().blocked_by, vec![b2, b1]);
        assert_eq!(s.combat.as_ref().unwrap().phase,
            CombatPhase::PostDeclareBlockers);
    }

    #[test]
    fn apply_blocker_ordering_rejects_non_permutation() {
        let mut s = GameState::new(2, 0);
        let (atk, b1, _b2) = put_multi_block_scenario(&mut s);
        // Missing b2 — not a permutation.
        let applied = s.apply_blocker_ordering(vec![(atk, vec![b1])]);
        assert!(!applied, "non-permutation must be rejected");
        assert_eq!(s.combat.as_ref().unwrap().phase,
            CombatPhase::OrderBlockers, "phase stays for re-prompt");
    }

    #[test]
    fn apply_blocker_ordering_affects_default_damage_distribution() {
        // Declared order (b1=2/2, b2=1/4) would default to 2 damage
        // to b1 (lethal) and 3 to b2 (not lethal). After reordering to
        // (b2 first, b1 second), b2's lethal is 4, so 4 go to b2 and
        // 1 to b1.
        let mut s = GameState::new(2, 0);
        let (atk, b1, b2) = put_multi_block_scenario(&mut s);
        assert!(s.apply_blocker_ordering(vec![(atk, vec![b2, b1])]));
        s.deal_combat_damage();
        assert_eq!(s.objects.get(b2).unwrap().damage_marked, 4,
            "reordered first blocker takes its lethal first");
        assert_eq!(s.objects.get(b1).unwrap().damage_marked, 1,
            "remaining damage piles on the second blocker");
    }

    // --- CR 510.1c legality -----------------------------------------------

    /// Set up a 5/5 attacker with two blockers in declared order
    /// (b1=2/2, b2=1/4). Returns `(atk, b1, b2)`.
    fn legality_scenario(s: &mut GameState) -> (ObjectId, ObjectId, ObjectId) {
        let (atk, b1, b2) = put_multi_block_scenario(s);
        // Put the ordering into PostDeclareBlockers so the validator's
        // `combat.attackers[].blocked_by` reflects the declared order.
        s.apply_blocker_ordering(vec![(atk, vec![b1, b2])]);
        (atk, b1, b2)
    }

    #[test]
    fn legality_accepts_exactly_lethal_in_order() {
        let mut s = GameState::new(2, 0);
        let (atk, b1, b2) = legality_scenario(&mut s);
        // atk power = 5. Lethal to b1 (t=2) is 2; rest = 3 to b2.
        assert!(s.is_legal_damage_assignment(
            atk, &[(b1, 2), (b2, 3)]));
    }

    #[test]
    fn legality_accepts_overkill_to_earlier_blocker() {
        let mut s = GameState::new(2, 0);
        let (atk, b1, b2) = legality_scenario(&mut s);
        assert!(s.is_legal_damage_assignment(
            atk, &[(b1, 3), (b2, 2)]));
    }

    #[test]
    fn legality_accepts_all_damage_to_first_blocker() {
        let mut s = GameState::new(2, 0);
        let (atk, b1, _b2) = legality_scenario(&mut s);
        // Prefix distribution — b2 implicitly gets 0.
        assert!(s.is_legal_damage_assignment(atk, &[(b1, 5)]));
    }

    #[test]
    fn legality_rejects_sub_lethal_to_earlier_blocker() {
        let mut s = GameState::new(2, 0);
        let (atk, b1, b2) = legality_scenario(&mut s);
        // b1 gets 1 (< lethal 2), b2 gets 4. Illegal.
        assert!(!s.is_legal_damage_assignment(
            atk, &[(b1, 1), (b2, 4)]));
    }

    #[test]
    fn legality_rejects_order_mismatch() {
        let mut s = GameState::new(2, 0);
        let (atk, b1, b2) = legality_scenario(&mut s);
        // Distribution swaps b1/b2; blocked_by order is [b1, b2].
        assert!(!s.is_legal_damage_assignment(
            atk, &[(b2, 4), (b1, 1)]));
    }

    #[test]
    fn legality_rejects_sum_mismatch() {
        let mut s = GameState::new(2, 0);
        let (atk, b1, b2) = legality_scenario(&mut s);
        // Sum 4 ≠ atk_power 5.
        assert!(!s.is_legal_damage_assignment(
            atk, &[(b1, 2), (b2, 2)]));
    }

    #[test]
    fn legality_trample_allows_overflow_when_all_lethal() {
        let mut s = GameState::new(2, 0);
        let (atk, b1, b2) = legality_scenario(&mut s);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::Trample);
        // b1 lethal=2, b2 lethal=4. Assign [2, 4] = 6, but atk_power=5,
        // so sum > power → reject. Use [2, 3]: sum 5, b2 needs 4 lethal
        // but got 3. It's the last entry, so legal for non-trample.
        // For trample with sum == power, no overflow, same legality
        // check as non-trample (last entry free).
        assert!(s.is_legal_damage_assignment(
            atk, &[(b1, 2), (b2, 3)]));
    }

    #[test]
    fn legality_trample_rejects_overflow_without_lethal_to_all() {
        let mut s = GameState::new(2, 0);
        let (atk, b1, b2) = legality_scenario(&mut s);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::Trample);
        // Set atk_power higher to make overflow possible.
        s.objects.get_mut(atk).unwrap().characteristics.power
            = Some(PtValue::Fixed(10));
        // b1 lethal=2, b2 lethal=4. Assign [2, 3] (b2 sub-lethal) sum=5,
        // overflow=5. Illegal — overflow requires all blockers lethal.
        assert!(!s.is_legal_damage_assignment(
            atk, &[(b1, 2), (b2, 3)]));
        // Valid: [2, 4] sum=6, overflow=4, all blockers lethal. OK.
        assert!(s.is_legal_damage_assignment(
            atk, &[(b1, 2), (b2, 4)]));
    }

    #[test]
    fn set_damage_assignment_rejects_illegal() {
        let mut s = GameState::new(2, 0);
        let (atk, b1, b2) = legality_scenario(&mut s);
        let accepted = s.set_damage_assignment(DamageAssignment {
            attacker: atk,
            distribution: vec![(b1, 0), (b2, 5)],
        });
        assert!(!accepted, "sub-lethal to earlier blocker must be rejected");
        assert!(s.combat.as_ref().unwrap().damage_assignments.is_empty(),
            "rejected assignment must not be stored");
    }

    // --- default_damage_distribution ---------------------------------------

    #[test]
    fn default_distribution_single_blocker_gets_all() {
        let mut s = GameState::new(2, 0);
        let b = put_creature(&mut s, 1, 2, 2);
        let dist = default_damage_distribution(&s, 1, &[b], 5);
        assert_eq!(dist, vec![(b, 5)]);
    }

    #[test]
    fn default_distribution_assigns_lethal_in_order() {
        let mut s = GameState::new(2, 0);
        let b1 = put_creature(&mut s, 1, 1, 2);
        let b2 = put_creature(&mut s, 1, 1, 3);
        let dist = default_damage_distribution(&s, 1, &[b1, b2], 4);
        assert_eq!(dist, vec![(b1, 2), (b2, 2)]);
    }

    #[test]
    fn default_distribution_insufficient_damage_piles_on_first() {
        let mut s = GameState::new(2, 0);
        let b1 = put_creature(&mut s, 1, 1, 5); // needs 5 for lethal
        let b2 = put_creature(&mut s, 1, 1, 3);
        // Only 3 damage, can't meet lethal on b1 — pile on b1 anyway.
        let dist = default_damage_distribution(&s, 1, &[b1, b2], 3);
        assert_eq!(dist, vec![(b1, 3)]);
    }

    #[test]
    fn default_distribution_respects_existing_damage() {
        let mut s = GameState::new(2, 0);
        let b1 = put_creature(&mut s, 1, 1, 2);
        s.objects.get_mut(b1).unwrap().mark_damage(1); // lethal now 1
        let b2 = put_creature(&mut s, 1, 1, 3);
        let dist = default_damage_distribution(&s, 1, &[b1, b2], 4);
        assert_eq!(dist, vec![(b1, 1), (b2, 3)]);
    }

    // --- end_combat --------------------------------------------------------

    #[test]
    fn end_combat_clears_state() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        s.end_combat();
        assert!(s.combat.is_none());
    }

    // --- deal_damage primitive ---------------------------------------------

    #[test]
    fn deal_damage_to_player_loses_life() {
        let mut s = GameState::new(2, 0);
        s.deal_damage(42, DamageTarget::Player(1), 3, false);
        assert_eq!(s.player(1).life, 17);
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::LifeLost { player: 1, amount: 3 })));
    }

    // --- Pass 3.1: Wither / Infect / Toxic --------------------------------

    fn with_kw(s: &mut GameState, id: ObjectId, kw: KeywordAbility) {
        s.objects.get_mut(id).unwrap().characteristics.keywords.push(kw);
    }

    #[test]
    fn wither_damages_creature_as_minus_counters() {
        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, 2, 2);
        with_kw(&mut s, src, KeywordAbility::Wither);
        let victim = put_creature(&mut s, 1, 3, 3);
        s.deal_damage(src, DamageTarget::Object(victim), 2, true);
        let v = s.objects.get(victim).unwrap();
        assert_eq!(v.damage_marked, 0, "wither must not mark damage");
        assert_eq!(v.count_counters(CounterKind::MinusOneMinusOne), 2);
    }

    #[test]
    fn infect_creature_minus_counters_player_poison() {
        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, 2, 2);
        with_kw(&mut s, src, KeywordAbility::Infect);
        let victim = put_creature(&mut s, 1, 3, 3);
        s.deal_damage(src, DamageTarget::Object(victim), 1, true);
        assert_eq!(
            s.objects.get(victim).unwrap()
                .count_counters(CounterKind::MinusOneMinusOne),
            1
        );
        s.deal_damage(src, DamageTarget::Player(1), 4, true);
        assert_eq!(s.player(1).poison_counters, 4);
        assert_eq!(s.player(1).life, 20, "infect deals poison, not life");
    }

    #[test]
    fn toxic_adds_poison_only_on_combat_damage_to_player() {
        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, 2, 2);
        with_kw(&mut s, src, KeywordAbility::Toxic(2));
        // Combat damage: life loss AND +2 poison (toxic is in addition).
        s.deal_damage(src, DamageTarget::Player(1), 3, true);
        assert_eq!(s.player(1).life, 17);
        assert_eq!(s.player(1).poison_counters, 2);
        // Non-combat damage from the same source: no toxic poison.
        s.deal_damage(src, DamageTarget::Player(1), 1, false);
        assert_eq!(s.player(1).life, 16);
        assert_eq!(s.player(1).poison_counters, 2);
    }

    // --- Trample ----------------------------------------------------------

    #[test]
    fn trample_overflow_damages_defender() {
        // 5/5 Trample vs 2/2 blocker. 2 lethal to blocker, 3 to player.
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 5, 5);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::Trample);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let blk = put_creature(&mut s, 1, 2, 2);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: blk, blocking: atk,
        }]);
        s.deal_combat_damage();
        assert_eq!(s.objects.get(blk).unwrap().damage_marked, 2);
        assert_eq!(s.player(1).life, 20 - 3);
    }

    #[test]
    fn trample_without_overflow_all_on_blocker() {
        // 3/3 Trample vs 4/4 blocker. Can't meet lethal (4 > 3), so
        // all 3 go to blocker; no damage to player.
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 3, 3);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::Trample);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let blk = put_creature(&mut s, 1, 4, 4);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: blk, blocking: atk,
        }]);
        s.deal_combat_damage();
        assert_eq!(s.objects.get(blk).unwrap().damage_marked, 3);
        assert_eq!(s.player(1).life, 20);
    }

    #[test]
    fn trample_with_deathtouch_pushes_through() {
        // 3/3 Trample + Deathtouch vs 5/5 blocker. DT makes 1 lethal.
        // 1 to blocker, 2 to player.
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 3, 3);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::Trample);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::Deathtouch);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let blk = put_creature(&mut s, 1, 5, 5);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: blk, blocking: atk,
        }]);
        s.deal_combat_damage();
        assert_eq!(s.objects.get(blk).unwrap().damage_marked, 1);
        assert_eq!(s.player(1).life, 20 - 2);
    }

    #[test]
    fn trample_with_dead_blocker_damages_defender_fully() {
        // FS attacker with Trample kills blocker first, then regular
        // pass trample-dumps all 4 onto the player.
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 4, 4);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::FirstStrike);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::Trample);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let blk = put_creature(&mut s, 1, 2, 2);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: blk, blocking: atk,
        }]);
        s.deal_first_strike_damage();
        // FS pass: 2 to blocker (lethal) + 2 trample to defender.
        assert_eq!(s.objects.get(blk).unwrap().damage_marked, 2);
        assert_eq!(s.player(1).life, 20 - 2);
        s.deal_combat_damage();
        // Regular pass: attacker has FS only (no DS), so doesn't strike
        // again. Player life unchanged.
        assert_eq!(s.player(1).life, 20 - 2);
    }

    #[test]
    fn needs_damage_assignment_includes_trample_single_blocker_with_overflow() {
        // CR 702.19b — 5/5 Trample vs 2/2 blocker. Overflow is possible
        // (power 5 > lethal 2), so the controller must be asked how to
        // split damage between blocker and defender.
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 5, 5);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::Trample);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let blk = put_creature(&mut s, 1, 2, 2);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: blk, blocking: atk,
        }]);
        assert_eq!(
            s.attackers_needing_damage_assignment(PendingDamagePass::Regular),
            vec![atk]);
    }

    #[test]
    fn needs_damage_assignment_skips_trample_single_blocker_without_overflow() {
        // 3/3 Trample vs 4/4 blocker. Power 3 ≤ lethal 4 — no overflow
        // is legal, so no choice to make.
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 3, 3);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::Trample);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let blk = put_creature(&mut s, 1, 4, 4);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: blk, blocking: atk,
        }]);
        assert!(
            s.attackers_needing_damage_assignment(PendingDamagePass::Regular)
                .is_empty());
    }

    #[test]
    fn needs_damage_assignment_skips_non_trample_single_blocker() {
        // 5/5 (no trample) vs 2/2 blocker. Single-blocker non-trample
        // has only one legal distribution (all damage to the blocker),
        // so no choice.
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 5, 5);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let blk = put_creature(&mut s, 1, 2, 2);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: blk, blocking: atk,
        }]);
        assert!(
            s.attackers_needing_damage_assignment(PendingDamagePass::Regular)
                .is_empty());
    }

    #[test]
    fn trample_single_blocker_explicit_assignment_controls_overflow() {
        // 5/5 Trample vs 2/2 blocker. Controller picks [(blk, 3)] —
        // 3 damage to blocker (which still kills it), 2 overflow to
        // defender, rather than the auto distribution of 2+3.
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 5, 5);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::Trample);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let blk = put_creature(&mut s, 1, 2, 2);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: blk, blocking: atk,
        }]);
        let accepted = s.set_damage_assignment(DamageAssignment {
            attacker: atk,
            distribution: vec![(blk, 3)],
        });
        assert!(accepted, "3-to-blocker leaves 2 overflow — legal under trample");
        s.deal_combat_damage();
        assert_eq!(s.objects.get(blk).unwrap().damage_marked, 3);
        assert_eq!(s.player(1).life, 20 - 2);
    }

    // --- Deathtouch -------------------------------------------------------

    #[test]
    fn deathtouch_marks_flag_on_damaged_creature() {
        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, 1, 1);
        s.objects.get_mut(src).unwrap().characteristics.keywords
            .push(KeywordAbility::Deathtouch);
        let tgt = put_creature(&mut s, 1, 5, 5);

        s.deal_damage(src, DamageTarget::Object(tgt), 1, true);
        assert!(s.objects.get(tgt).unwrap().has_deathtouch_damage);
    }

    #[test]
    fn deathtouch_kills_larger_creature_via_sba() {
        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, 1, 1);
        s.objects.get_mut(src).unwrap().characteristics.keywords
            .push(KeywordAbility::Deathtouch);
        let tgt = put_creature(&mut s, 1, 5, 5);

        // 1 damage from deathtouch source; 1 < 5 toughness but lethal.
        s.deal_damage(src, DamageTarget::Object(tgt), 1, true);
        crate::sba::apply_state_based_actions(&mut s);
        assert_eq!(s.zone_count(crate::zones::Zone::Graveyard(1)), 1);
        assert!(s.event_log.iter().any(|e| matches!(e,
            crate::events::GameEvent::Dies { object_id } if *object_id == tgt)));
    }

    #[test]
    fn clear_damage_also_clears_deathtouch_flag() {
        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, 1, 1);
        s.objects.get_mut(src).unwrap().characteristics.keywords
            .push(KeywordAbility::Deathtouch);
        let tgt = put_creature(&mut s, 1, 5, 5);
        s.deal_damage(src, DamageTarget::Object(tgt), 1, true);
        s.objects.get_mut(tgt).unwrap().clear_damage();
        assert!(!s.objects.get(tgt).unwrap().has_deathtouch_damage);
    }

    #[test]
    fn lifelink_source_gains_life_equal_to_damage_dealt_to_player() {
        let mut s = GameState::new(2, 0);
        // Non-combat lifelink bolt (effects-pipeline style): put a
        // creature as the damage source with Lifelink. Controller is 0.
        let src = put_creature(&mut s, 0, 3, 3);
        s.objects.get_mut(src).unwrap().characteristics.keywords
            .push(KeywordAbility::Lifelink);

        let start = s.player(0).life;
        s.deal_damage(src, DamageTarget::Player(1), 3, /*combat=*/ false);
        assert_eq!(s.player(0).life, start + 3);
        assert_eq!(s.player(1).life, 20 - 3);
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::LifeGained { player: 0, amount: 3 })));
    }

    #[test]
    fn lifelink_combat_damage_gains_life() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 4, 4);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::Lifelink);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let blk = put_creature(&mut s, 1, 2, 2);
        ready(blk, &mut s);
        s.apply_declared_blockers(vec![BlockerDeclaration {
            blocker: blk, blocking: atk,
        }]);
        let before = s.player(0).life;
        s.deal_combat_damage();
        // Attacker dealt 4 to blocker → +4 life.
        assert_eq!(s.player(0).life, before + 4);
    }

    #[test]
    fn lifelink_zero_damage_does_not_trigger_gain() {
        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, 0, 1);
        s.objects.get_mut(src).unwrap().characteristics.keywords
            .push(KeywordAbility::Lifelink);
        let before = s.player(0).life;
        s.deal_damage(src, DamageTarget::Player(1), 0, true);
        assert_eq!(s.player(0).life, before);
    }

    #[test]
    fn deal_damage_zero_is_noop() {
        let mut s = GameState::new(2, 0);
        s.deal_damage(0, DamageTarget::Player(0), 0, true);
        assert!(s.event_log.is_empty());
    }

    // --- Dead-blocker edge in first-strike pass (CR 510.1c) ----------------

    #[test]
    fn live_blockers_of_excludes_lethally_damaged() {
        // A 4-power attacker blocked by B1 (1/1), B2 (2/2), B3 (3/3).
        // After marking lethal damage on B1 and B2, only B3 remains in
        // the live-blockers view — matching the CR 510.1c semantics
        // that damage-assignment "skips" dead blockers.
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 4, 4);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let b1 = put_creature(&mut s, 1, 1, 1);
        let b2 = put_creature(&mut s, 1, 2, 2);
        let b3 = put_creature(&mut s, 1, 3, 3);
        ready(b1, &mut s); ready(b2, &mut s); ready(b3, &mut s);
        s.apply_declared_blockers(vec![
            BlockerDeclaration { blocker: b1, blocking: atk },
            BlockerDeclaration { blocker: b2, blocking: atk },
            BlockerDeclaration { blocker: b3, blocking: atk },
        ]);
        s.apply_blocker_ordering(vec![(atk, vec![b1, b2, b3])]);

        assert_eq!(s.live_blockers_of(atk), vec![b1, b2, b3],
            "all three alive before any damage marks");

        // Simulate first-strike deaths of B1 and B2.
        s.objects.get_mut(b1).unwrap().damage_marked = 1;
        s.objects.get_mut(b2).unwrap().damage_marked = 2;

        assert_eq!(s.live_blockers_of(atk), vec![b3],
            "dead blockers drop out of the live view");
    }

    #[test]
    fn is_legal_damage_assignment_rejects_distribution_over_dead_blocker() {
        // Distributions must start at the first LIVE blocker and run
        // forward from there. A distribution that assigns damage to a
        // lethally-damaged blocker (or skips a live one in favor of a
        // dead one) is illegal under CR 510.1c.
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 4, 4);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let b1 = put_creature(&mut s, 1, 1, 1);
        let b2 = put_creature(&mut s, 1, 2, 2);
        let b3 = put_creature(&mut s, 1, 3, 3);
        ready(b1, &mut s); ready(b2, &mut s); ready(b3, &mut s);
        s.apply_declared_blockers(vec![
            BlockerDeclaration { blocker: b1, blocking: atk },
            BlockerDeclaration { blocker: b2, blocking: atk },
            BlockerDeclaration { blocker: b3, blocking: atk },
        ]);
        s.apply_blocker_ordering(vec![(atk, vec![b1, b2, b3])]);
        // Kill B1 and B2.
        s.objects.get_mut(b1).unwrap().damage_marked = 1;
        s.objects.get_mut(b2).unwrap().damage_marked = 2;

        // Illegal: dumps all damage onto the dead B1.
        assert!(!s.is_legal_damage_assignment(atk, &[(b1, 4)]),
            "distribution that targets a dead blocker is illegal");
        // Illegal: references a dead blocker as prefix.
        assert!(!s.is_legal_damage_assignment(atk, &[(b1, 1), (b3, 3)]),
            "prefix that starts with a dead blocker is illegal");
        // Legal: all damage to the sole live blocker.
        assert!(s.is_legal_damage_assignment(atk, &[(b3, 4)]),
            "distribution over the live blocker is legal");
    }

    #[test]
    fn is_legal_damage_assignment_trample_overflow_counts_live_blockers() {
        // CR 702.19b overflow needs ≥ lethal assigned to every LIVE
        // blocker, not every declared blocker. A trample attacker
        // whose first-strike damage already killed earlier blockers
        // must only satisfy lethal against those still standing.
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 5, 5);
        s.objects.get_mut(atk).unwrap().characteristics.keywords
            .push(KeywordAbility::Trample);
        ready(atk, &mut s);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        let b1 = put_creature(&mut s, 1, 1, 1);
        let b2 = put_creature(&mut s, 1, 2, 2);
        ready(b1, &mut s); ready(b2, &mut s);
        s.apply_declared_blockers(vec![
            BlockerDeclaration { blocker: b1, blocking: atk },
            BlockerDeclaration { blocker: b2, blocking: atk },
        ]);
        s.apply_blocker_ordering(vec![(atk, vec![b1, b2])]);
        // Kill B1 before the regular pass.
        s.objects.get_mut(b1).unwrap().damage_marked = 1;

        // Lethal for B2 alone = 2. Assigning (B2, 2) lets the other 3
        // overflow to the defender — legal now that B1 drops out.
        assert!(s.is_legal_damage_assignment(atk, &[(b2, 2)]),
            "trample overflow after lethal to only live blocker is legal");
        // Sub-lethal to B2 with overflow is still illegal.
        assert!(!s.is_legal_damage_assignment(atk, &[(b2, 1)]),
            "sub-lethal to a live blocker forbids overflow");
    }

    // --- Full combat integration -------------------------------------------

    #[test]
    fn combat_integration_bear_vs_bolt() {
        // Full cycle: begin → declare atk → declare blk → damage → end.
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 2, 2);
        ready(atk, &mut s);
        s.enter_declare_attackers();
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        s.apply_declared_blockers(vec![]); // no blocks
        s.deal_combat_damage();
        s.end_combat();

        assert_eq!(s.player(1).life, 18);
        assert!(s.combat.is_none());
    }

    // --- Pass 4.2b: Banding chooser-swap (CR 702.22) ----------------------

    fn multiblock(s: &mut GameState, atk: ObjectId, b1: ObjectId, b2: ObjectId) {
        s.enter_declare_attackers();
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.enter_declare_blockers();
        s.apply_declared_blockers(vec![
            BlockerDeclaration { blocker: b1, blocking: atk },
            BlockerDeclaration { blocker: b2, blocking: atk },
        ]);
    }

    #[test]
    fn damage_assignment_chooser_defaults_to_active_player() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 5, 5); ready(atk, &mut s);
        let b1 = put_creature(&mut s, 1, 2, 2);
        let b2 = put_creature(&mut s, 1, 1, 4);
        multiblock(&mut s, atk, b1, b2);
        assert_eq!(s.damage_assignment_chooser(&[atk]), 0,
            "no banding ⇒ the attacking player assigns (CR 510.1c)");
    }

    #[test]
    fn banding_blocker_moves_assignment_to_defender() {
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 5, 5); ready(atk, &mut s);
        let b1 = put_creature(&mut s, 1, 2, 2);
        let b2 = put_creature(&mut s, 1, 1, 4);
        with_kw(&mut s, b1, KeywordAbility::Banding);
        multiblock(&mut s, atk, b1, b2);
        assert_eq!(s.damage_assignment_chooser(&[atk]), 1,
            "a banding blocker ⇒ the defending player assigns the \
             attacker's combat damage (CR 702.22)");
    }

    // --- can't-be-blocked (CantBeBlocked continuous effect) -------------

    #[test]
    fn cant_be_blocked_caps_max_blockers_at_zero() {
        use crate::layers::{ContinuousEffect, Duration};
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 2, 2); ready(atk, &mut s);
        // Baseline: an ordinary attacker has no blocker cap.
        assert_eq!(s.block_constraints(atk).max_blockers, None);
        // Install "can't be blocked this turn".
        s.add_continuous_effect(
            ContinuousEffect::cant_be_blocked(atk, atk, Duration::EndOfTurn));
        assert_eq!(s.block_constraints(atk).max_blockers, Some(0),
            "a can't-be-blocked attacker accepts zero blockers");
        assert!(s.cant_be_blocked(atk));
    }

    #[test]
    fn cant_be_blocked_effect_installs_the_continuous_effect() {
        use crate::effects::Effect;
        use crate::layers::Duration;
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 2, 2); ready(atk, &mut s);
        Effect::CantBeBlocked { target: atk, duration: Duration::EndOfTurn }
            .execute(&mut s);
        assert!(s.cant_be_blocked(atk),
            "Effect::CantBeBlocked installs the CantBeBlocked continuous effect");
        assert_eq!(s.block_constraints(atk).max_blockers, Some(0));
    }

    #[test]
    fn cant_be_blocked_rejects_a_declared_blocker() {
        use crate::layers::{ContinuousEffect, Duration};
        let mut s = GameState::new(2, 0);
        s.begin_combat();
        let atk = put_creature(&mut s, 0, 2, 2); ready(atk, &mut s);
        let blk = put_creature(&mut s, 1, 2, 2);
        s.apply_declared_attackers(vec![AttackerDeclaration {
            attacker: atk, defending: DefendingEntity::Player(1),
        }]);
        s.add_continuous_effect(
            ContinuousEffect::cant_be_blocked(atk, atk, Duration::EndOfTurn));
        s.enter_declare_blockers();
        s.apply_declared_blockers(vec![
            BlockerDeclaration { blocker: blk, blocking: atk },
        ]);
        // The block must not stick — the attacker stays unblocked.
        let combat = s.combat.as_ref().unwrap();
        let atk_info = combat.attackers.iter().find(|a| a.object_id == atk).unwrap();
        assert!(atk_info.blocked_by.is_empty(),
            "a can't-be-blocked attacker takes no blockers");
    }

    // --- incremental-combat helpers ----------------------------------------

    #[test]
    fn attacker_options_and_match() {
        let opp = DefendingEntity::Player(1);
        let ad = |id| AttackerDeclaration { attacker: id, defending: opp };
        let legal = vec![
            Action::DeclareAttackers { attackers: vec![] },
            Action::DeclareAttackers { attackers: vec![ad(1)] },
            Action::DeclareAttackers { attackers: vec![ad(2)] },
            Action::DeclareAttackers { attackers: vec![ad(2), ad(1)] }, // note: 2 then 1
        ];
        let opts = attacker_options(&legal);
        assert_eq!(opts.len(), 2, "two candidate attackers");
        assert!(opts.iter().all(|(_, defs)| defs == &vec![opp]));

        // Order-independent match: we built {1,2}, legal lists it as {2,1}.
        assert!(match_attack(&legal, &[ad(1), ad(2)]).is_some());
        // Empty declaration is offered + matches.
        assert!(match_attack(&legal, &[]).is_some());
        // A combination never offered → no match (illegal build).
        let bogus = AttackerDeclaration { attacker: 1, defending: DefendingEntity::Planeswalker(99) };
        assert!(match_attack(&legal, &[bogus]).is_none());
    }

    #[test]
    fn blocker_options_and_match() {
        let bd = |blk, atk| BlockerDeclaration { blocker: blk, blocking: atk };
        let legal = vec![
            Action::DeclareBlockers { blockers: vec![] },
            Action::DeclareBlockers { blockers: vec![bd(10, 1)] },
            Action::DeclareBlockers { blockers: vec![bd(10, 2)] },
        ];
        let opts = blocker_options(&legal);
        assert_eq!(opts.len(), 1);
        assert_eq!(opts[0].0, 10);
        assert_eq!(opts[0].1.len(), 2, "blocker 10 can block attacker 1 or 2");
        assert!(match_block(&legal, &[bd(10, 2)]).is_some());
        assert!(match_block(&legal, &[]).is_some());
        assert!(match_block(&legal, &[bd(10, 99)]).is_none());
    }

    #[test]
    fn ordering_targets_and_match() {
        // Attacker 1 blocked by [10, 11]; legal orderings are the two perms.
        let legal = vec![
            Action::OrderBlockers { orderings: vec![(1, vec![10, 11])] },
            Action::OrderBlockers { orderings: vec![(1, vec![11, 10])] },
        ];
        let targets = ordering_targets(&legal);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].0, 1);
        assert_eq!(targets[0].1.len(), 2);
        // Order within the attacker's list matters (it's the damage order).
        assert!(match_ordering(&legal, &[(1, vec![11, 10])]).is_some());
        assert!(match_ordering(&legal, &[(1, vec![10, 11])]).is_some());
        // A non-permutation / un-offered order → None.
        assert!(match_ordering(&legal, &[(1, vec![10, 99])]).is_none());
    }

    #[test]
    fn damage_targets_and_match() {
        let da = |atk, dist: Vec<(ObjectId, u32)>| DamageAssignment { attacker: atk, distribution: dist };
        // Attacker 1 (power 3) over blockers [10 (2 tough), 11]: lethal-first or all-on-first.
        let legal = vec![
            Action::AssignCombatDamage { distributions: vec![da(1, vec![(10, 2), (11, 1)])] },
            Action::AssignCombatDamage { distributions: vec![da(1, vec![(10, 3)])] },
        ];
        let targets = damage_targets(&legal);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].0, 1);
        // Longest distribution's order = [10, 11].
        assert_eq!(targets[0].1, vec![10, 11]);
        assert!(match_damage(&legal, &[da(1, vec![(10, 2), (11, 1)])]).is_some());
        assert!(match_damage(&legal, &[da(1, vec![(10, 3)])]).is_some());
        // Amounts that weren't enumerated (illegal split) → None.
        assert!(match_damage(&legal, &[da(1, vec![(10, 1), (11, 2)])]).is_none());
    }
}
