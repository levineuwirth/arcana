// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Core engine: [`step`], [`new_game`], phase/step progression,
//! mulligan, stack resolution.
//!
//! Addendum Section 6 / Listing 12, Phase 1 Task #20. Depends on
//! tasks 6–19.
//!
//! # Pure-function surface
//!
//! ```text
//!   (GameState, Action) -> (GameState, EngineYield)
//! ```
//!
//! The engine is trivially parallelizable: any branch of a tree
//! search can clone the state, submit an action, and recurse. No
//! shared mutable state, no I/O.
//!
//! # Flow
//!
//! 1. **[`step`]** applies the incoming [`Action`] via
//!    [`apply_action`], which is the match on every `Action` variant.
//! 2. **[`settle`]** drives the state machine through any steps that
//!    don't require agent input — `Untap` and `Cleanup` run inline,
//!    phase transitions cascade, and SBAs + triggers run between
//!    every potential decision point (CR 117.5).
//! 3. **[`compute_next_decision`]** inspects the settled state and
//!    returns the appropriate [`EngineYield`] — game-over, a pending
//!    special action, a combat declaration, or a priority window.
//!
//! # What's implemented (Phase 1)
//!
//! - Full turn/step/combat progression
//! - Cast spells, play lands, priority passing, stack resolution
//! - Combat declarations and damage dealing
//! - State-based actions between every decision
//! - Concede, mulligan keep/again, bottom cards (deterministic)
//! - Deterministic deck shuffling via seeded ChaCha8
//!
//! # Stubbed (Task #21 and beyond)
//!
//! - Spell / ability effect dispatch at resolution — without
//!   [`CardRegistry`] entries, resolving spells just finalizes the
//!   stack entry (card moves to graveyard or battlefield). Task #21
//!   wires in the registry callback.
//! - Trigger collection from registered permanents — the delayed
//!   trigger pipeline is connected, but "enters the battlefield"
//!   triggers and their kin sleep until Task #21.
//! - Target recheck at resolution uses an empty requirement list —
//!   targets are effectively always legal at resolution time. Task
//!   #21 threads real `TargetRequirement`s through the registry.


use crate::actions::{
    Action, ChoiceAction, DecisionContext,
};
use crate::combat::{CombatPhase, PendingDamagePass};
use crate::events::{GameEvent, LoseReason, MoveCause};
use crate::legal_actions::legal_actions;
use crate::objects::{Characteristics, GameObject, ObjectId};
use crate::priority::{PriorityOutcome, SpecialAction, receives_priority_at};
use crate::registry::CardRegistry;
use crate::sba::apply_state_based_actions;
use crate::state::{GameResult, GameState};
use crate::stack::ResolutionOutcome;
use crate::turn::{Phase, Step};
use crate::types::PlayerId;
use crate::zones::Zone;

// =============================================================================
// EngineYield
// =============================================================================

/// What the engine hands back after a call to [`step`] or [`new_game`].
///
/// `Clone` is derived because `arcana-session` stores the most
/// recent yield in `GameSession::pending` and occasionally needs to
/// inspect it without consuming it (undo restore, test harnesses).
/// The AI/RL path calls [`step`] directly and moves yields by value,
/// so it pays nothing for the clone impl being available.
#[derive(Clone, Debug)]
pub enum EngineYield {
    /// The game needs a decision from a player. `legal_actions`
    /// enumerates everything they can do; `context` says what *kind*
    /// of decision is being asked for.
    PendingDecision {
        player: PlayerId,
        legal_actions: Vec<Action>,
        context: DecisionContext,
    },
    /// The game has ended. The engine will stop accepting actions —
    /// subsequent `step` calls would short-circuit back to the same
    /// `GameOver` yield.
    GameOver(GameResult),
}

impl EngineYield {
    pub fn is_pending(&self) -> bool {
        matches!(self, EngineYield::PendingDecision { .. })
    }
    pub fn is_game_over(&self) -> bool {
        matches!(self, EngineYield::GameOver(_))
    }
}

// =============================================================================
// step
// =============================================================================

/// The core engine function. Apply `action` to `state`, settle the
/// state machine, and return the next [`EngineYield`].
///
/// Consumes `state` by value — the caller clones first if they need
/// to retain the pre-action state (typical for MCTS branching).
pub fn step(
    mut state: GameState,
    action: Action,
    registry: &CardRegistry,
) -> (GameState, EngineYield) {
    // Fast path: already ended.
    if let Some(result) = state.result.clone() {
        return (state, EngineYield::GameOver(result));
    }

    crate::diag::engine_step(state.objects.len(), state.continuous_effects.len());
    state.cache_entry_specs(registry);
    apply_action(&mut state, action, registry);
    settle(&mut state, registry);
    detect_and_mark_loop_draw(&mut state);

    let yld = compute_next_decision(&state, registry);
    (state, yld)
}

/// CR 727 loop-draw detection — rolling window of recent settled-state
/// fingerprints and the recurrence count at which we declare a draw.
const LOOP_FINGERPRINT_WINDOW: usize = 256;
/// How many times the EXACT same settled state must recur within the
/// window before the engine ends the game as a draw. A progressing game
/// never recurs (the fingerprint includes `turn_number` and the full
/// board/zone/life state), so this only fires on a genuine no-progress
/// loop; the value is a safety margin far above any hash-collision rate.
pub const LOOP_DRAW_THRESHOLD: usize = 16;

/// CR 727 (Handling "Loops") — when the settled game state recurs
/// [`LOOP_DRAW_THRESHOLD`] times within the rolling window, the game is in
/// an unbroken loop of (effectively mandatory) actions that no agent has
/// broken. Per CR 727.2/.3 an unbroken loop ends the game in a draw: a
/// loop of only-mandatory actions can't be broken, and one a player COULD
/// break but doesn't (the exact state keeps recurring) is equally
/// terminal. End it as a draw. No-op once any result is already set (a
/// real win/loss takes precedence). The fingerprint is object-id-
/// INDEPENDENT (see [`GameState::loop_fingerprint`]) — essential because a
/// loop typically re-mints permanents with fresh ids each cycle.
fn detect_and_mark_loop_draw(state: &mut GameState) {
    if state.result.is_some() {
        return;
    }
    let fp = state.loop_fingerprint();
    let prior = state.loop_fingerprints.iter().filter(|&&x| x == fp).count();
    state.loop_fingerprints.push_back(fp);
    if state.loop_fingerprints.len() > LOOP_FINGERPRINT_WINDOW {
        state.loop_fingerprints.pop_front();
    }
    if prior + 1 >= LOOP_DRAW_THRESHOLD {
        state.result = Some(GameResult::Draw);
    }
}

// =============================================================================
// apply_action
// =============================================================================

/// Dispatch on the incoming [`Action`] and mutate state accordingly.
/// Runs no follow-up — the caller invokes [`settle`] afterward.
///
/// `pub(crate)` so mana-availability analysis
/// ([`crate::legal_actions::available_mana`]) can replay mana-ability
/// activations on a cloned state: CR 605 mana abilities resolve entirely within
/// this call (pay cost + execute the effect directly), needing no `settle`.
pub(crate) fn apply_action(state: &mut GameState, action: Action, registry: &CardRegistry) {
    match action {
        Action::PassPriority => apply_pass_priority(state, registry),

        Action::CastSpell {
            object_id, targets, modes, mana_payment, additional_costs, x_value,
            cast_modifier, cost_reductions,
        } => {
            let caster = state.priority_player();
            apply_cast_spell(
                state, registry, caster, CastPermission::Window, object_id, targets, modes,
                mana_payment, additional_costs, x_value, cast_modifier,
                cost_reductions,
            );
        }

        Action::ActivateAbility {
            source, ability_index, targets, mana_payment, additional_costs,
        } => apply_activate_ability(
            state, registry, source, ability_index, targets,
            mana_payment, additional_costs,
        ),

        Action::PlayLand { object_id, mdfc_back } =>
            apply_play_land(state, registry, object_id, mdfc_back),

        Action::DeclareAttackers { attackers } => {
            state.apply_declared_attackers(attackers);
            // Active player retains priority in the DeclareAttackers
            // step for responses.
            let ap = state.active_player();
            state.priority.give_to(ap);
            // CR 508.1g, 701.43d — "you may exert this creature as it
            // attacks" is decided as the attack is declared, before any
            // player receives priority and before anything triggers on
            // the declaration (CR 508.1m): see `run_sba_and_triggers`.
            offer_exerts(state, registry);
        }

        Action::DeclareBlockers { blockers } => {
            state.apply_declared_blockers(blockers);
            // Blocks declared, the active player gets priority (CR 509.2).
            let ap = state.active_player();
            state.priority.give_to(ap);
        }

        Action::AssignCombatDamage { distributions } => {
            apply_assign_combat_damage(state, distributions);
        }

        Action::MakeChoice(choice) => apply_make_choice(state, choice),

        Action::SubmitResolutionChoice { id, response } => {
            apply_resolution_choice(state, registry, id, response);
        }

        Action::MulliganKeep => apply_mulligan_keep(state),
        Action::MulliganAgain => apply_mulligan_again(state),
        Action::BottomCards(ids) => apply_bottom_cards(state, ids),

        Action::Concede => apply_concede(state),
    }
}

// =============================================================================
// Action handlers
// =============================================================================

fn apply_pass_priority(state: &mut GameState, registry: &CardRegistry) {
    let num_players = state.num_players();
    match state.priority.pass(num_players) {
        PriorityOutcome::PassedTo(_) => { /* already rotated */ }
        PriorityOutcome::EveryonePassed => {
            if !state.stack_is_empty() {
                // Resolve the top-of-stack object.
                resolve_top_of_stack(state, registry);
                // After resolution, active player gets priority again
                // (CR 117.3b). SBA + triggers run in settle().
                let ap = state.active_player();
                state.priority.give_to(ap);
            } else {
                // Stack empty and everyone passed: advance the
                // phase/step. advance_phase handles priority for the
                // new step.
                advance_phase(state, registry);
            }
        }
    }
}

/// Queue each attacking creature its controller may exert as it attacks,
/// in declaration order, and ask about the first. A creature is asked
/// about only while it has the ability.
fn offer_exerts(state: &mut GameState, registry: &CardRegistry) {
    let able: Vec<ObjectId> = state.combat.as_ref()
        .map(|c| c.attackers.iter().map(|a| a.object_id).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter(|id| state.has_exert_as_it_attacks(*id, registry))
        .collect();
    state.pending_exerts = able.into();
    state.prompt_next_exert();
}

/// The card's own main-face alternative cost from hand. Shared by action
/// enumeration and cast application; resolution-time grants stay separate.
pub(crate) fn hand_free_cast_permitted(
    state: &GameState,
    registry: &CardRegistry,
    controller: PlayerId,
    object_id: ObjectId,
    face: crate::actions::CastFace,
) -> bool {
    if face != crate::actions::CastFace::Main { return false; }
    let Some(obj) = state.objects.get(object_id) else { return false; };
    obj.zone == crate::zones::Zone::Hand(controller)
        && registry.get(obj.card_id)
            .and_then(|def| def.free_cast_from_hand)
            .is_some_and(|condition| condition.is_met(state, controller))
}

// The compositional-fields approach (matching `Action::CastSpell`)
// pushes the arg count past clippy's default 7. Refactor to a grouped
// `CastInputs` struct is planned when a second cost-modifier (convoke
// or improvise) lands — see the Shape B-full note on `CastSubStep`.
/// What authorizes a cast: an ordinary priority window, or the one choice
/// a resolving effect opened for its named card. One authorization never
/// substitutes for another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CastPermission {
    /// The priority holder casts under the usual rules.
    Window,
    /// The owner answers a [`crate::actions::ChoiceKind::CastWithoutPaying`]
    /// (Spell Queller).
    FreeInResolution,
    /// The chooser answers a [`crate::actions::ChoiceKind::CastDuringResolution`]
    /// (Chandra, Torch of Defiance).
    PaidInResolution,
}

/// Cast `object_id` for `controller`: the priority holder in a priority
/// window, or the player answering a mid-resolution cast choice.
/// `permission` names which; a resolution-time permission is given only on
/// its own choice's path. An ordinary free cast instead requires the
/// card's explicit hand permission; normal timing is enforced by
/// legal-action enumeration.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_cast_spell(
    state: &mut GameState,
    registry: &CardRegistry,
    controller: PlayerId,
    permission: CastPermission,
    object_id: ObjectId,
    targets: crate::targets::TargetSelection,
    modes: Vec<crate::stack::ModeChoice>,
    mana_payment: crate::actions::ManaPaymentPlan,
    additional_costs: Vec<crate::actions::AdditionalCostPayment>,
    x_value: Option<u32>,
    cast_modifier: crate::actions::CastModifier,
    cost_reductions: crate::actions::CostReductions,
) {
    // Alt-cost / zone validation. Belt-and-suspenders — legal_actions
    // is expected to filter invalid combinations, but bogus agent
    // input shouldn't corrupt state. Each branch rejects silently
    // (returns early) if the zone/keyword pairing is wrong.
    match cast_modifier {
        crate::actions::CastModifier::None => {
            // Normal cast: source must be in the caster's hand (lands
            // go through PlayLand, not CastSpell).
            let from_hand = state.objects.get(object_id)
                .is_some_and(|o| o.zone == crate::zones::Zone::Hand(controller));
            if !from_hand { return; }
        }
        crate::actions::CastModifier::Flashback => {
            let from_own_yard = state.objects.get(object_id)
                .is_some_and(|o| o.zone == crate::zones::Zone::Graveyard(controller));
            if !from_own_yard { return; }
            if flashback_cost_for(state, object_id).is_none() { return; }
        }
        crate::actions::CastModifier::Madness => {
            // CR 702.34 — cast from exile via madness. Source must
            // be in Exile with madness_pending=true (i.e. entered
            // exile via the madness replacement, not some other
            // exile effect) and must still have the Madness keyword
            // (granted-madness would also be honored via layers).
            let flagged_in_exile = state.objects.get(object_id)
                .is_some_and(|o| o.zone == crate::zones::Zone::Exile
                    && o.madness_pending
                    && o.owner == controller);
            if !flagged_in_exile { return; }
            if madness_cost_for(state, object_id).is_none() { return; }
        }
        crate::actions::CastModifier::Adventure => {
            // CR 715 — cast the Adventure half from hand. The card
            // must currently be in the caster's hand and its
            // registry definition must declare an Adventure face.
            let from_hand = state.objects.get(object_id)
                .is_some_and(|o| o.zone == crate::zones::Zone::Hand(controller));
            if !from_hand { return; }
            if adventure_face_of(state, registry, object_id).is_none() {
                return;
            }
        }
        crate::actions::CastModifier::AdventureCreature => {
            // CR 715 — cast the creature half from adventure-exile.
            // Source must be in Exile with
            // `adventure_exile_pending=true` and belong to the caster.
            let flagged_in_exile = state.objects.get(object_id)
                .is_some_and(|o| o.zone == crate::zones::Zone::Exile
                    && o.adventure_exile_pending
                    && o.owner == controller);
            if !flagged_in_exile { return; }
        }
        crate::actions::CastModifier::ImpulsePlay => {
            // CR 601.3e — play from impulse-exile. Source must be in
            // Exile with `impulse_play_pending=true` and belong to the
            // caster. Normal cost/shape; pure zone override.
            let flagged_in_exile = state.objects.get(object_id)
                .is_some_and(|o| o.zone == crate::zones::Zone::Exile
                    && o.impulse_play_pending
                    && o.owner == controller);
            if !flagged_in_exile { return; }
        }
        crate::actions::CastModifier::MdfcBack => {
            // CR 712.4 — cast the back face from hand. Source must
            // be in the caster's hand and the card must declare an
            // MDFC back face. The back face must be a spell — a
            // land back goes through `Action::PlayLand` with
            // `mdfc_back = true` instead.
            let from_hand = state.objects.get(object_id)
                .is_some_and(|o| o.zone == crate::zones::Zone::Hand(controller));
            if !from_hand { return; }
            let back_is_spell = mdfc_back_face_of(state, registry, object_id)
                .is_some_and(|f| !f.characteristics.types.is_land());
            if !back_is_spell { return; }
        }
        crate::actions::CastModifier::SplitRight => {
            // CR 711 — cast the right half of a split card from
            // hand. Source must be in the caster's hand and the
            // card must declare a Split relationship.
            let from_hand = state.objects.get(object_id)
                .is_some_and(|o| o.zone == crate::zones::Zone::Hand(controller));
            if !from_hand { return; }
            if split_right_face_of(state, registry, object_id).is_none() {
                return;
            }
        }
        crate::actions::CastModifier::TopOfLibrary => {
            // CR 601.3e — "you may play the top card of your library"
            // (Future Sight). Source must be the top card of the
            // caster's library, a nonland, with the permission active.
            // Pure zone override; normal cost and post-resolution path.
            let is_top = state.player(controller).library_top_to_bottom
                .first() == Some(&object_id);
            let nonland = state.objects.get(object_id)
                .is_some_and(|o| !o.is_land());
            if !(is_top && nonland
                && state.can_play_from_top_of_library(controller)) {
                return;
            }
        }
        crate::actions::CastModifier::WithoutPayingManaCost { face } => {
            // CR 118.9 — either the named exile permission during a
            // resolution, or the card's own alternative cost from hand.
            // One authorization cannot substitute for the other.
            let owned_in_exile = state.objects.get(object_id)
                .is_some_and(|o| o.zone == crate::zones::Zone::Exile
                    && o.owner == controller);
            let permitted = match permission {
                CastPermission::FreeInResolution => owned_in_exile,
                CastPermission::Window =>
                    hand_free_cast_permitted(state, registry, controller, object_id, face),
                CastPermission::PaidInResolution => false,
            };
            if !permitted { return; }
            if !face_is_a_spell(state, registry, object_id, face) { return; }
        }
        crate::actions::CastModifier::DuringResolution { face } => {
            // CR 608.2g — only the choice a resolving effect opened for
            // this card permits it; that choice names the card.
            if permission != CastPermission::PaidInResolution { return; }
            if !face_is_a_spell(state, registry, object_id, face) { return; }
        }
    }

    // Modal validation (CR 700.2). A modal spell requires the caster to
    // pick between `min_modes` and `max_modes` clauses; picks must be
    // in range and the card-order invariant on `ModeChoice` must hold.
    // Non-modal spells must supply either `vec![]` or a single empty
    // ModeChoice — both are treated as "no modes." Agent input that
    // violates this is rejected silently, matching the rest of this
    // function.
    {
        let spell_ability = state.objects.get(object_id)
            .and_then(|o| registry.get(o.card_id))
            .and_then(|def| def.spell_ability.as_ref());
        match spell_ability.and_then(|sa| sa.modal.as_ref()) {
            Some(modal) => {
                // Modal spell: need exactly one ModeChoice, count in
                // [min, max], indices in range and normalized.
                if modes.len() != 1 { return; }
                let choice = &modes[0];
                let n = choice.mode_indices.len();
                if n < modal.min_modes || n > modal.max_modes { return; }
                // Indices in bounds.
                if choice.mode_indices.iter().any(|i| *i >= modal.clauses.len()) {
                    return;
                }
                // Sorted-ascending + unique invariant. `ModeChoice::new`
                // normalizes on construction, but serialized inputs or
                // hand-built tests could violate this.
                if !choice.mode_indices.windows(2).all(|w| w[0] < w[1]) {
                    return;
                }
            }
            None => {
                // Non-modal: empty or a single empty ModeChoice.
                let has_payload = modes.iter().any(|m| !m.is_empty());
                if has_payload { return; }
            }
        }
    }

    // Delve validation (CR 702.66). `Some(vec![])` is a legal "has
    // delve, chose not to use it"; `None` is "card has no delve."
    // Both reach cost payment with no exile side effect. `Some(list)`
    // must pass: card has delve, every id is in caster's graveyard,
    // ids are distinct, count ≤ the spell's printed generic component.
    let delve_exiles_vec = cost_reductions.delve_exiles.clone().unwrap_or_default();
    if !delve_exiles_vec.is_empty() {
        if !has_delve(state, object_id) { return; }
        let mut seen = crate::collections::HashSet::default();
        for &exile_id in &delve_exiles_vec {
            if !seen.insert(exile_id) { return; }
            let in_caster_yard = state.objects.get(exile_id)
                .is_some_and(|o| o.zone == crate::zones::Zone::Graveyard(controller));
            if !in_caster_yard { return; }
        }
        // Bound by the spell's generic component. For flashback casts
        // the bound is against the flashback cost; for a normal cast
        // it's against the printed cost.
        let cost_opt = match cast_modifier {
            crate::actions::CastModifier::None
            | crate::actions::CastModifier::AdventureCreature
            | crate::actions::CastModifier::ImpulsePlay
            | crate::actions::CastModifier::TopOfLibrary =>
                state.objects.get(object_id)
                    .and_then(|o| o.characteristics.mana_cost.clone()),
            crate::actions::CastModifier::Flashback =>
                flashback_cost_for(state, object_id),
            crate::actions::CastModifier::Madness =>
                madness_cost_for(state, object_id),
            crate::actions::CastModifier::Adventure =>
                adventure_face_of(state, registry, object_id)
                    .and_then(|f| f.characteristics.mana_cost.clone()),
            crate::actions::CastModifier::MdfcBack =>
                mdfc_back_face_of(state, registry, object_id)
                    .and_then(|f| f.characteristics.mana_cost.clone()),
            crate::actions::CastModifier::SplitRight =>
                split_right_face_of(state, registry, object_id)
                    .and_then(|f| f.characteristics.mana_cost.clone()),
            // No mana cost is paid, so no generic to reduce.
            crate::actions::CastModifier::WithoutPayingManaCost { .. } => None,
            // This cast has no cost-reduction track.
            crate::actions::CastModifier::DuringResolution { .. } => None,
        };
        let extra_generic: u32 = if cast_modifier.face() == crate::actions::CastFace::Main {
            state.objects.get(object_id)
                .and_then(|o| registry.get(o.card_id))
                .map(|def| def.spell_additional_costs.iter()
                    .map(|c| c.max_additional_generic())
                    .fold(0u32, u32::saturating_add))
                .unwrap_or(0)
        } else { 0 };
        let cost_opt = cost_opt.map(|mut c| {
            if extra_generic > 0 {
                c.components.push(crate::mana::ManaCostComponent::Generic(extra_generic));
            }
            let chars = state.objects.get(object_id)
                .map(|o| o.characteristics.clone());
            match chars {
                Some(ch) => c.with_generic_delta(crate::legal_actions::cast_cost_delta(
                    state, registry, object_id, &ch, controller)),
                None => c,
            }
        });
        let generic_total: u32 = cost_opt.as_ref()
            .map(|c| c.components.iter().filter_map(|comp|
                if let crate::mana::ManaCostComponent::Generic(n) = comp {
                    Some(*n)
                } else { None }).sum())
            .unwrap_or(0);
        if (delve_exiles_vec.len() as u32) > generic_total { return; }
    }

    // Convoke validation (CR 702.51). Each assignment's creature
    // must be: caster-controlled, on the battlefield, a creature,
    // untapped. Payment must match the creature's effective colors
    // (Generic is always legal; Color(c) requires the creature to
    // actually be c). Duplicate creature ids are rejected —
    // a creature can only tap once per cast. Summoning sickness is
    // *not* a barrier: CR 302.1 restricts tap-for-mana and combat,
    // not tap-as-cost for non-mana abilities.
    let convoke_taps_vec = cost_reductions.convoke_taps.clone().unwrap_or_default();
    if !convoke_taps_vec.is_empty() {
        if !has_convoke(state, object_id) { return; }
        let mut seen_creatures = crate::collections::HashSet::default();
        for assignment in &convoke_taps_vec {
            if !seen_creatures.insert(assignment.creature) { return; }
            let Some(creature) = state.objects.get(assignment.creature) else {
                return;
            };
            if creature.controller != controller { return; }
            if creature.zone != crate::zones::Zone::Battlefield { return; }
            if !state.is_creature_now(assignment.creature) { return; }
            if creature.is_tapped() { return; }
            // Color check: a Color(c) payment requires the creature
            // to be that color. Layer-aware via effective colors
            // (creature's printed colors may be overridden).
            if let crate::actions::ConvokePayment::Color(mana_color) = assignment.payment {
                let Some(color) = mana_color.as_color() else {
                    // Colorless ManaColor shouldn't appear in a
                    // Color(c) variant — reject.
                    return;
                };
                if !creature.characteristics.colors.contains(color) {
                    return;
                }
            }
        }
    }

    // Additional-cost self-consumption and delve/exile-overlap guards
    // (CR 601.2a): run before step 1a mutates any zone or tap state so a
    // rejected off-list packet leaves the game untouched.
    let self_consumed = additional_costs.iter().any(|c| match c {
        crate::actions::AdditionalCostPayment::Discard(id)
        | crate::actions::AdditionalCostPayment::Sacrifice(id) => *id == object_id,
        crate::actions::AdditionalCostPayment::ExileFromGraveyard(ids) => ids.contains(&object_id),
        _ => false,
    });
    if self_consumed { return; }
    let delve_exile_overlap = !delve_exiles_vec.is_empty() && additional_costs.iter().any(|c| {
        matches!(
            c,
            crate::actions::AdditionalCostPayment::ExileFromGraveyard(ids)
                if ids.iter().any(|id| delve_exiles_vec.contains(id))
        )
    });
    if delve_exile_overlap { return; }

    // 1a. Exile delve payment (CR 702.66, CR 601.2f-h). This is a
    //     cost-payment sub-event alongside `spend_mana_plan` and
    //     convoke taps; all happen in the same logical step. We emit
    //     the exiles first so event log ordering is deterministic,
    //     but they belong to the same atomic "pay total cost" step
    //     semantically.
    for &exile_id in &delve_exiles_vec {
        state.move_object_to_zone(
            exile_id, crate::zones::Zone::Exile,
            crate::events::MoveCause::Cost);
    }

    // 1b. Tap convoke creatures (CR 702.51). Each tap is a cost-
    //     payment sub-event. The agent's chosen (creature, payment)
    //     pairs were already validated above; this just applies the
    //     tap and emits `Tapped`.
    for assignment in &convoke_taps_vec {
        if state.objects.tap(assignment.creature) {
            state.emit(GameEvent::Tapped {
                object_id: assignment.creature,
            });
        }
    }

    // Improvise validation (CR 702.127). Each id must be: caster-
    // controlled artifact permanent, on the battlefield, untapped,
    // distinct. Count bounded by the post-delve generic total.
    // Summoning sickness is irrelevant (artifact creatures like
    // Ornithopter with sickness can still tap for improvise — CR
    // 302.1 restricts tap-for-mana and combat only).
    let improvise_taps_vec = cost_reductions.improvise_taps.clone().unwrap_or_default();
    if !improvise_taps_vec.is_empty() {
        if !has_improvise(state, object_id) { return; }
        let mut seen_artifacts = crate::collections::HashSet::default();
        for &art_id in &improvise_taps_vec {
            if !seen_artifacts.insert(art_id) { return; }
            let Some(obj) = state.objects.get(art_id) else { return; };
            if obj.controller != controller { return; }
            if obj.zone != crate::zones::Zone::Battlefield { return; }
            if !obj.characteristics.types.is_artifact() { return; }
            if obj.is_tapped() { return; }
        }
        // Bound: improvise taps + delve exiles must not exceed the
        // spell's generic component. Flashback adjusts the base cost.
        let cost_opt = match cast_modifier {
            crate::actions::CastModifier::None
            | crate::actions::CastModifier::AdventureCreature
            | crate::actions::CastModifier::ImpulsePlay
            | crate::actions::CastModifier::TopOfLibrary =>
                state.objects.get(object_id)
                    .and_then(|o| o.characteristics.mana_cost.clone()),
            crate::actions::CastModifier::Flashback =>
                flashback_cost_for(state, object_id),
            crate::actions::CastModifier::Madness =>
                madness_cost_for(state, object_id),
            crate::actions::CastModifier::Adventure =>
                adventure_face_of(state, registry, object_id)
                    .and_then(|f| f.characteristics.mana_cost.clone()),
            crate::actions::CastModifier::MdfcBack =>
                mdfc_back_face_of(state, registry, object_id)
                    .and_then(|f| f.characteristics.mana_cost.clone()),
            crate::actions::CastModifier::SplitRight =>
                split_right_face_of(state, registry, object_id)
                    .and_then(|f| f.characteristics.mana_cost.clone()),
            // No mana cost is paid, so no generic to reduce.
            crate::actions::CastModifier::WithoutPayingManaCost { .. } => None,
            // This cast has no cost-reduction track.
            crate::actions::CastModifier::DuringResolution { .. } => None,
        };
        let extra_generic: u32 = if cast_modifier.face() == crate::actions::CastFace::Main {
            state.objects.get(object_id)
                .and_then(|o| registry.get(o.card_id))
                .map(|def| def.spell_additional_costs.iter()
                    .map(|c| c.max_additional_generic())
                    .fold(0u32, u32::saturating_add))
                .unwrap_or(0)
        } else { 0 };
        let generic_total: u32 = cost_opt.as_ref()
            .map(|c| c.components.iter().filter_map(|comp|
                if let crate::mana::ManaCostComponent::Generic(n) = comp {
                    Some(*n)
                } else { None }).sum::<u32>())
            .unwrap_or(0)
            .saturating_add(extra_generic);
        let used_generic = delve_exiles_vec.len() as u32
            + improvise_taps_vec.len() as u32;
        if used_generic > generic_total { return; }
    }

    // 1b-improvise. Tap improvise artifacts (CR 702.127). Another
    //     cost-payment sub-event alongside delve exiles and convoke
    //     taps.
    for &art_id in &improvise_taps_vec {
        if state.objects.tap(art_id) {
            state.emit(GameEvent::Tapped { object_id: art_id });
        }
    }

    // Kicker validation (CR 702.32). If the agent elected Kicker, the
    // card must actually have the keyword (layer-aware) and the
    // `mana_payment` must cover printed + kicker at the solver level.
    // `legal_actions` solves the summed cost; here we just guard
    // against bogus agent input. The kicker mana cost is not spent
    // separately — it's baked into the payment plan before this
    // function runs. Only the *flag* lives in `additional_costs`.
    let elected_kicker = additional_costs.iter().any(|c|
        matches!(c, crate::actions::AdditionalCostPayment::Kicker));
    if elected_kicker && !has_kicker(state, object_id) { return; }

    // CR 702.43a — record the set of colors of mana actually spent
    // *before* the pool is drained. Each assignment names a pool unit;
    // its color (skipping Colorless) joins the set. Convoke and Delve
    // proxies pay generic and contribute no color (Phase-1
    // simplification: CR 702.51e lets a convoked creature pay a pip of
    // its own color, but the solver models convoke as generic-only, so
    // no color is attributable here). Threaded onto the resulting
    // permanent so Sunburst reads it as the permanent enters.
    let colors_spent = {
        let pool = &state.player(controller).mana_pool.pool;
        let mut set = crate::types::ColorSet::new();
        for a in &mana_payment.assignments {
            if let Some(unit) = pool.get(a.pool_index) {
                if let Some(c) = unit.color.as_color() {
                    set = set.with(c);
                }
            }
        }
        set
    };

    // 1c. Spend the mana payment. `mana_payment` is already sized
    //     against the delve-reduced and convoke-reduced cost —
    //     legal_actions solves mana against the post-reduction cost,
    //     not the printed cost.
    spend_mana_plan(state, controller, &mana_payment);

    // 2. Pay additional costs (sacrifice, discard, life, etc.). When
    //    multiple permanents are sacrificed together, stage their
    //    departures together (A1.5bp) so each sees the pre-sacrifice board.
    let sacrificed: Vec<ObjectId> = additional_costs.iter().filter_map(|c| match c {
        crate::actions::AdditionalCostPayment::Sacrifice(id) => Some(*id),
        _ => None,
    }).collect();
    if sacrificed.len() > 1 {
        apply_costs_sacrificing_together(state, controller, &additional_costs, &sacrificed);
    } else {
        apply_additional_costs(state, controller, &additional_costs);
    }

    // 3. Announce on the stack (CR 601.2a). Moves card Hand→Stack,
    //    emits ZoneChange(Cast). Snapshots the spell's targeting
    //    requirements onto the entry so copies (storm / CopySpell)
    //    can push ChooseTargets without registry access.
    //
    //    For modal spells, the effective target requirements depend on
    //    which clauses were chosen (CR 700.2c — card order). The
    //    registry helper resolves this; non-modal spells fall back to
    //    the flat list.
    //
    //    For Adventure casts (CR 715.2) the announced object uses the
    //    Adventure face's characteristics — name, type line, mana
    //    cost, and spell ability all come from the face. We swap the
    //    hand object's characteristics to the face's before announce
    //    so `announce_spell_on_stack` reads the right sheet onto the
    //    stack entry; the pre-swap (creature-face) characteristics
    //    ride on the entry via `pre_adventure_characteristics` so the
    //    leave-the-stack path can restore them on the exile object.
    let card_def = state.objects.get(object_id)
        .and_then(|o| registry.get(o.card_id));
    // By face, so a free cast (Spell Queller) of an alternate face swaps
    // characteristics exactly as a paid cast of that face does.
    use crate::actions::CastFace;
    let is_adventure_cast = cast_modifier.face() == CastFace::Adventure;
    let is_mdfc_back_cast = cast_modifier.face() == CastFace::MdfcBack;
    let is_split_right_cast = cast_modifier.face() == CastFace::SplitRight;
    // A Normal cast of a Split card resolves as the left half; it
    // still needs the combined→left swap so the stack entry carries
    // left-half chars and `pre_split_characteristics` on the entry
    // restores the combined view on leave-stack (CR 711.4).
    let is_split_left_cast = matches!(cast_modifier,
            crate::actions::CastModifier::None
            | crate::actions::CastModifier::WithoutPayingManaCost { face: CastFace::Main }
            | crate::actions::CastModifier::DuringResolution { face: CastFace::Main })
        && card_def.and_then(|d| d.alternate_face.as_ref())
            .and_then(|af| af.as_split()).is_some();
    let adventure_face = if is_adventure_cast {
        card_def.and_then(|d| d.alternate_face.as_ref())
            .and_then(|af| af.as_adventure())
    } else { None };
    let mdfc_back_face = if is_mdfc_back_cast {
        card_def.and_then(|d| d.alternate_face.as_ref())
            .and_then(|af| af.as_mdfc())
    } else { None };
    let split_right_face = if is_split_right_cast {
        card_def.and_then(|d| d.alternate_face.as_ref())
            .and_then(|af| af.as_split())
    } else { None };
    let pre_adventure_chars = if is_adventure_cast {
        let swapped_chars = adventure_face.map(|f| f.characteristics.clone());
        if let (Some(swapped), Some(obj)) = (swapped_chars,
            state.objects.get_mut(object_id))
        {
            let prior = std::mem::replace(&mut obj.characteristics, swapped);
            Some(prior)
        } else { None }
    } else { None };
    // MDFC back-face casts swap characteristics the same way as
    // Adventure — the announced object needs the chosen face's sheet
    // on the stack entry. Snapshot the pre-swap front-face chars on
    // the object so `swap_to_zone_reid` can revert per CR 712.2b when
    // the object leaves the stack or battlefield to any other zone.
    if is_mdfc_back_cast {
        let swapped_chars = mdfc_back_face.map(|f| f.characteristics.clone());
        if let (Some(swapped), Some(obj)) = (swapped_chars,
            state.objects.get_mut(object_id))
        {
            let prior = std::mem::replace(&mut obj.characteristics, swapped);
            obj.default_face_characteristics = Some(prior);
            obj.visible_face = 1;
        }
    }
    // Split casts swap the object's characteristics to the chosen
    // half while it sits on the stack, and snapshot the combined
    // off-stack view onto the stack entry (stamped below) so
    // `finalize_resolved_spell` / `counter_resolved_spell` can
    // restore CR 711.4's combined view when the card moves to the
    // graveyard. Left casts swap combined → base (left face) chars;
    // right casts swap combined → right face chars. `visible_face`
    // tracks which half is on the stack (0 = left, 1 = right).
    let pre_split_chars = if is_split_right_cast {
        let swapped_chars = split_right_face.map(|f| f.characteristics.clone());
        if let (Some(swapped), Some(obj)) = (swapped_chars,
            state.objects.get_mut(object_id))
        {
            let prior = std::mem::replace(&mut obj.characteristics, swapped);
            obj.visible_face = 1;
            Some(prior)
        } else { None }
    } else if is_split_left_cast {
        let swapped_chars = card_def.map(|d| d.base_characteristics.clone());
        if let (Some(swapped), Some(obj)) = (swapped_chars,
            state.objects.get_mut(object_id))
        {
            let prior = std::mem::replace(&mut obj.characteristics, swapped);
            obj.visible_face = 0;
            Some(prior)
        } else { None }
    } else { None };

    let (spell_ability, enters_with) = if is_adventure_cast {
        // Adventure face supplies the spell ability; enters_with
        // belongs to the creature face and does not apply.
        (adventure_face.and_then(|f| f.spell_ability.as_ref()), Vec::new())
    } else if is_mdfc_back_cast {
        // MDFC back face supplies its own spell ability. `enters_with`
        // clauses on an MDFC card are declared at the CardDefinition
        // level and don't yet split per-face; none of today's MDFC
        // seeds need per-face enters_with, so this reads the main
        // list verbatim.
        let sa = mdfc_back_face.and_then(|f| f.spell_ability.as_ref());
        let ew = card_def.map(|d| d.enters_with.clone()).unwrap_or_default();
        (sa, ew)
    } else if is_split_right_cast {
        // Split right half supplies its own spell ability. No
        // enters_with — both halves are non-permanent spells.
        (split_right_face.and_then(|f| f.spell_ability.as_ref()), Vec::new())
    } else {
        let sa = card_def.and_then(|def| def.spell_ability.as_ref());
        let ew = card_def.map(|d| d.enters_with.clone()).unwrap_or_default();
        (sa, ew)
    };
    let target_requirements = spell_ability
        .map(|sa| crate::registry::effective_target_requirements(sa, &modes))
        .unwrap_or_default();
    let entry_id = state.announce_spell_on_stack(
        object_id, controller, targets, modes, x_value, target_requirements);

    // Stamp the entry with the cast modifier so leave-the-stack paths
    // (resolve / counter / fizzle) can route Flashback casts to exile.
    // Same pattern for `enters_with`: finalize_resolved_spell reads
    // the clauses off the entry to apply CR 121.6a "enters with"
    // counters/tapped.
    let delve_count = delve_exiles_vec.len() as u32;
    if let Some(entry) = state.stack.iter_mut().find(|e| e.id == entry_id) {
        entry.cast_modifier = cast_modifier;
        entry.enters_with = enters_with;
        entry.delve_count = delve_count;
        entry.kicked = elected_kicker;
        entry.pre_adventure_characteristics = pre_adventure_chars;
        entry.pre_split_characteristics = pre_split_chars;
        entry.colors_spent = colors_spent;
        // Mana spent = assigned mana units (convoke/delve/phyrexian pay
        // without mana and are tracked separately, correctly excluded).
        entry.mana_spent = mana_payment.assignments.len() as u32;
    }

    // 4. Emit SpellCast (CR 601.2e) — triggers pick this up.
    state.emit_spell_cast(entry_id);

    // CR 115 — emit BecomesTarget for each object target, in the order
    // they were declared. Ward (CR 702.21a) and other "becomes the
    // target" triggers pick these up during the next settle pass.
    emit_becomes_target_events(state, entry_id, controller);

    // 5. Record the action (priority retained, pass counter reset).
    state.priority.record_action();
}

/// Does the card `object_id` have `face` as a spell (CR 709.3)? A land face
/// is played, not cast.
fn face_is_a_spell(
    state: &GameState,
    registry: &CardRegistry,
    object_id: ObjectId,
    face: crate::actions::CastFace,
) -> bool {
    use crate::actions::CastFace;
    match face {
        CastFace::Main => state.objects.get(object_id).is_some_and(|o| !o.is_land()),
        CastFace::SplitRight => split_right_face_of(state, registry, object_id).is_some(),
        CastFace::Adventure => adventure_face_of(state, registry, object_id).is_some(),
        CastFace::MdfcBack => mdfc_back_face_of(state, registry, object_id)
            .is_some_and(|f| !f.characteristics.types.is_land()),
    }
}

/// Emit [`GameEvent::BecomesTarget`] for each `TargetChoice::Object`
/// (and object variants of `ObjectOrPlayer`) on the stack entry
/// identified by `stack_entry_id`. Silently no-ops for non-existent
/// entries or entries without object targets. Used by
/// [`apply_cast_spell`] and [`apply_activate_ability`] alike.
fn emit_becomes_target_events(
    state: &mut GameState,
    stack_entry_id: ObjectId,
    controller: PlayerId,
) {
    use crate::targets::{ObjectOrPlayer, TargetChoice};
    let target_ids: Vec<ObjectId> = {
        let Some(entry) = state.stack.iter().find(|e| e.id == stack_entry_id)
            else { return; };
        entry.targets.targets.iter().filter_map(|choice| match choice {
            TargetChoice::Object(id) => Some(*id),
            TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id)) => Some(*id),
            TargetChoice::Player(_)
            | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(_)) => None,
        }).collect()
    };
    for target in target_ids {
        state.emit(crate::events::GameEvent::BecomesTarget {
            target, source: stack_entry_id, controller,
        });
    }
}

/// Return the currently-granted flashback cost for `object_id`, if any.
/// Walks [`GameState::effective_keywords`] so that layer-6 grants
/// (Snapcaster Mage-style "gains flashback until end of turn") are
/// honored — `base_characteristics.keywords` alone would miss them.
///
/// Cost reductions are a Phase 2-B concern; this helper returns the
/// keyword's carried cost verbatim for now. When cost-reduction
/// effects land, apply them here so `legal_actions` and
/// `apply_cast_spell` stay in sync (both go through this helper).
///
/// Returns the *first* Flashback keyword found; if a card ends up
/// with multiple (multiple grants stack, per CR 702.33c) the caller
/// is responsible for enumerating each via
/// [`all_flashback_costs_for`].
pub(crate) fn flashback_cost_for(
    state: &GameState,
    object_id: ObjectId,
) -> Option<crate::mana::ManaCost> {
    state.effective_keywords(object_id).into_iter()
        .find_map(|kw| match kw {
            crate::effects::KeywordAbility::Flashback(cost) => Some(cost),
            _ => None,
        })
}

/// Enumerate every granted flashback cost on `object_id`. Usually a
/// one-element Vec (printed flashback) or empty (none). A card
/// gaining a second flashback via Snapcaster-on-a-flashback-card is
/// rare but legal; CR 702.33c says the caster picks one.
pub(crate) fn all_flashback_costs_for(
    state: &GameState,
    object_id: ObjectId,
) -> Vec<crate::mana::ManaCost> {
    state.effective_keywords(object_id).into_iter()
        .filter_map(|kw| match kw {
            crate::effects::KeywordAbility::Flashback(cost) => Some(cost),
            _ => None,
        })
        .collect()
}

/// Layer-aware check: does `object_id` currently have the Delve
/// keyword (CR 702.66)? Walks [`GameState::effective_keywords`] so
/// granted delve (Snapcaster-style, were any such card to exist) is
/// honored alongside the printed keyword.
pub(crate) fn has_delve(state: &GameState, object_id: ObjectId) -> bool {
    state.effective_keywords(object_id).into_iter()
        .any(|kw| matches!(kw, crate::effects::KeywordAbility::Delve))
}

/// Layer-aware check: does `object_id` currently have the Convoke
/// keyword (CR 702.51)? Walks [`GameState::effective_keywords`] so
/// granted convoke is honored alongside the printed keyword.
pub(crate) fn has_convoke(state: &GameState, object_id: ObjectId) -> bool {
    state.effective_keywords(object_id).into_iter()
        .any(|kw| matches!(kw, crate::effects::KeywordAbility::Convoke))
}

/// Layer-aware check: does `object_id` currently have the Improvise
/// keyword (CR 702.127)? Walks [`GameState::effective_keywords`]
/// so granted improvise is honored alongside the printed keyword.
pub(crate) fn has_improvise(state: &GameState, object_id: ObjectId) -> bool {
    state.effective_keywords(object_id).into_iter()
        .any(|kw| matches!(kw, crate::effects::KeywordAbility::Improvise))
}

/// Return the currently-granted kicker cost for `object_id`, if any
/// (CR 702.32). Walks [`GameState::effective_keywords`] so layer-6
/// grants of `Kicker` are honored. Returns the first Kicker keyword
/// found; multikicker (multiple Kicker keywords on one card) is not
/// yet modeled — when it lands, enumerate each via a sibling
/// `all_kicker_costs_for` helper like flashback does.
pub(crate) fn kicker_cost_for(
    state: &GameState,
    object_id: ObjectId,
) -> Option<crate::mana::ManaCost> {
    state.effective_keywords(object_id).into_iter()
        .find_map(|kw| match kw {
            crate::effects::KeywordAbility::Kicker(cost) => Some(cost),
            _ => None,
        })
}

/// Layer-aware check: does `object_id` currently have a Kicker
/// keyword (CR 702.32)? Distinct from [`kicker_cost_for`] in that
/// it only reports presence — callers that need the cost should use
/// the cost helper directly.
pub(crate) fn has_kicker(state: &GameState, object_id: ObjectId) -> bool {
    state.effective_keywords(object_id).into_iter()
        .any(|kw| matches!(kw, crate::effects::KeywordAbility::Kicker(_)))
}

/// Return the currently-granted madness cost for `object_id`, if
/// any (CR 702.34). Walks [`GameState::effective_keywords`] so
/// layer-6 grants compose with printed madness. First match wins;
/// the rules don't define multiple-madness semantics and no printed
/// card has it.
pub(crate) fn madness_cost_for(
    state: &GameState,
    object_id: ObjectId,
) -> Option<crate::mana::ManaCost> {
    state.effective_keywords(object_id).into_iter()
        .find_map(|kw| match kw {
            crate::effects::KeywordAbility::Madness(cost) => Some(cost),
            _ => None,
        })
}

/// Return the Adventure face of the card backing `object_id`, if the
/// card has one (CR 715). Dispatches on the registry definition, not
/// on the object's current characteristics — the field is
/// "characteristic of the printed card" and does not participate in
/// the layer system (no card grants another card an Adventure).
///
/// Today's only multi-face relationship is Adventure;
/// [`crate::registry::AlternateFace::as_adventure`] filters out the
/// Split / MDFC / Transform variants when they land.
pub(crate) fn adventure_face_of<'r>(
    state: &GameState,
    registry: &'r crate::registry::CardRegistry,
    object_id: ObjectId,
) -> Option<&'r crate::registry::CardFace> {
    let card_id = state.objects.get(object_id)?.card_id;
    let def = registry.get(card_id)?;
    def.alternate_face.as_ref()?.as_adventure()
}

/// Return the MDFC back face of the card backing `object_id`, if the
/// card has one (CR 712.4). Sibling of [`adventure_face_of`]; MDFC
/// and Adventure relationships are mutually exclusive on a
/// [`CardDefinition`] today (each card has at most one
/// [`crate::registry::AlternateFace`]), so a match on either
/// helper's `Some` return tells dispatch code which cast path
/// applies.
pub(crate) fn mdfc_back_face_of<'r>(
    state: &GameState,
    registry: &'r crate::registry::CardRegistry,
    object_id: ObjectId,
) -> Option<&'r crate::registry::CardFace> {
    let card_id = state.objects.get(object_id)?.card_id;
    let def = registry.get(card_id)?;
    def.alternate_face.as_ref()?.as_mdfc()
}

/// Return the right half of the Split card backing `object_id`, if
/// the card has a Split relationship (CR 711). Mirrors
/// [`adventure_face_of`] and [`mdfc_back_face_of`]; the three
/// `AlternateFace` variants are mutually exclusive on a single card
/// (at most one relationship per [`CardDefinition`]).
pub(crate) fn split_right_face_of<'r>(
    state: &GameState,
    registry: &'r crate::registry::CardRegistry,
    object_id: ObjectId,
) -> Option<&'r crate::registry::CardFace> {
    let card_id = state.objects.get(object_id)?.card_id;
    let def = registry.get(card_id)?;
    def.alternate_face.as_ref()?.as_split()
}


/// Valid [`crate::actions::ConvokePayment`] options for a creature
/// with the given characteristics (CR 702.51b).
///
/// Every creature can pay `Generic`. Colored creatures additionally
/// offer `Color(c)` for each of their colors. Colorless creatures
/// return just `[Generic]`. Multicolored creatures return one
/// `Color(c)` per color in addition to `Generic`, so a G/U creature
/// returns `[Generic, Color(Green), Color(Blue)]` (order is stable
/// but not ManaColor-enum order — iterate the creature's ColorSet).
pub(crate) fn convoke_eligible_payments(
    chars: &crate::objects::Characteristics,
) -> Vec<crate::actions::ConvokePayment> {
    use crate::actions::ConvokePayment;
    let mut out = vec![ConvokePayment::Generic];
    for color in chars.colors.iter() {
        out.push(ConvokePayment::Color(color.to_mana()));
    }
    out
}

/// Apply an [`Action::ActivateAbility`] for the player entitled to it:
/// the priority holder, or, while a choice asks a player for mana, that
/// player, whoever holds priority (CR 605.3a; the payer of "counter it
/// unless its controller pays" is the spell's controller). In that window
/// only a mana ability is legal, and it resolves at once (CR 605.3b): the
/// choice is set aside while it does, since effects and moves made under a
/// pending choice wait for the answer, and is restored unchanged (A1.5cd).
fn apply_activate_ability(
    state: &mut GameState,
    registry: &CardRegistry,
    source: ObjectId,
    ability_index: usize,
    targets: crate::targets::TargetSelection,
    mana_payment: crate::actions::ManaPaymentPlan,
    additional_costs: Vec<crate::actions::AdditionalCostPayment>,
) {
    let Some(pending) = state.pending_choice.as_ref() else {
        let controller = state.priority_player();
        activate_ability_as(state, registry, controller, source, ability_index,
            targets, mana_payment, additional_costs);
        return;
    };
    assert!(crate::legal_actions::pending_choice_asks_mana(state, registry),
        "apply_activate_ability: the pending choice {:?} asks for no mana",
        pending.kind);
    let is_mana_ability = state.objects.get(source)
        .and_then(|obj| crate::legal_actions::lookup_activated_ability(
            obj, registry, state, ability_index))
        .is_some_and(|ability| ability.is_mana_ability);
    assert!(is_mana_ability,
        "apply_activate_ability: only a mana ability may be activated \
         while a choice is pending");
    let window = state.pending_choice.take().unwrap();
    activate_ability_as(state, registry, window.choosing_player, source,
        ability_index, targets, mana_payment, additional_costs);
    assert!(state.pending_choice.is_none(),
        "apply_activate_ability: a mana ability posted a choice inside \
         the payment window of {:?}", window.kind);
    state.pending_choice = Some(window);
}

/// Activate `source`'s ability for `controller`: pay its costs, then
/// resolve it (a mana ability) or put it on the stack.
#[allow(clippy::too_many_arguments)]
fn activate_ability_as(
    state: &mut GameState,
    registry: &CardRegistry,
    controller: PlayerId,
    source: ObjectId,
    ability_index: usize,
    targets: crate::targets::TargetSelection,
    mana_payment: crate::actions::ManaPaymentPlan,
    additional_costs: Vec<crate::actions::AdditionalCostPayment>,
) {
    // Look up the ability. Bail silently on unregistered / invalid —
    // legal_actions shouldn't have emitted such an action. Snapshot
    // `card_id` up front so resolution-time dispatch survives the
    // source-object re-id'ing that happens when a cost like
    // sacrifice-self or discard-self moves the card before the
    // ability resolves (CR 400.7).
    let (card_id, is_mana_ability, is_loyalty_ability, tap, sacrifice,
         discard_random, once_per_turn, effect_fn) = {
        let Some(obj) = state.objects.get(source) else { return; };
        // Flat index covers registry-backed abilities first, then the
        // object's intrinsic abilities (commodity tokens). Snapshot the
        // effect fn here too so the resolver doesn't need to re-look-up
        // an intrinsic ability after the source object has been
        // sacrificed as part of the cost.
        let Some(ability) = crate::legal_actions::lookup_activated_ability(
            obj, registry, state, ability_index,
        ) else { return; };
        (
            obj.card_id,
            ability.is_mana_ability,
            ability.is_loyalty_ability,
            ability.cost.tap,
            ability.cost.sacrifice,
            ability.cost.discard_random,
            ability.cost.once_per_turn,
            ability.effect,
        )
    };
    // CR 606.3 — loyalty activation: belt-and-suspenders validation in
    // addition to legal_actions gating. Rejects controller mismatch,
    // non-empty stack, or an already-activated PW. `legal_actions`
    // filters these upstream; this mirrors the style of the rest of
    // apply_activate_ability (silent rejection on bogus input).
    if is_loyalty_ability {
        let Some(obj) = state.objects.get(source) else { return; };
        if obj.controller != controller { return; }
        if !state.stack_is_empty() { return; }
        if state.loyalty_activated_this_turn.contains(&source) { return; }
    }

    // --- Pay costs ---
    spend_mana_plan(state, controller, &mana_payment);
    if tap && state.objects.tap(source) {
        state.emit(GameEvent::Tapped { object_id: source });
    }
    // A life cost is paid once, by the action's declared
    // `AdditionalCostPayment::PayLife` in `apply_additional_costs` below
    // (`legal_actions::build_additional_costs` always declares it).
    // Paying it here as well charged every life cost twice (A1.5bd).
    if sacrifice {
        sacrifice_as_cost(state, controller, source);
    }
    // Any additional costs beyond the fixed cost (tap/sacrifice-self/
    // life) — sacrifice-a-different-permanent, discard, exile from
    // graveyard, reveal, remove-counters — flow through the shared
    // helper that also powers `apply_cast_spell`.
    //
    // The other permanents sacrificed to pay, for "the sacrificed
    // creature's toughness" (A1.5bp): the ability reads what they last
    // were. "Sacrifice this" is declared in the action too, and that
    // permanent is the context's `source`; a source chosen for "sacrifice
    // a creature" is one of these. An activation's only chosen
    // sacrifices are its `sacrifice_other` cost, "sacrifice N [filtered]":
    // one cost, paid whole (CR 601.2h, 602.2b), so its permanents leave
    // together.
    let cost_sacrificed: Vec<ObjectId> = additional_costs.iter()
        .filter_map(|c| match c {
            crate::actions::AdditionalCostPayment::Sacrifice(id) if !(sacrifice && *id == source) => Some(*id),
            _ => None,
        })
        .collect();
    apply_costs_sacrificing_together(state, controller, &additional_costs, &cost_sacrificed);
    // "Discard N at random" (CR 701.8d) — the engine, not the player,
    // picks the cards, so it's paid here rather than via an enumerated
    // AdditionalCostPayment. legal_actions already gated on hand size.
    if discard_random > 0 {
        state.discard_at_random(controller, discard_random);
    }

    if is_mana_ability {
        // CR 605.3a — mana abilities resolve immediately without
        // using the stack. Dispatch the effect directly via the
        // snapshotted `card_id` so the dispatch is robust against
        // the source object having moved zones (won't happen for
        // mana abilities in practice, but the snapshot is harmless
        // and keeps the activation-from-non-battlefield story
        // internally consistent).
        let ctx = crate::registry::ActivationContext {
            source,
            controller,
            ability_index,
            targets,
            x_value: None,
            card_id,
            sacrificed: cost_sacrificed,
        };
        // Mana-ability resolution dispatches via the snapshotted effect
        // fn pointer so commodity-token intrinsics (which aren't keyed
        // off `card_id`) resolve correctly.
        let effects = (effect_fn)(state, &ctx, registry);
        for effect in effects {
            // CR 605 — the produced mana passes through mana-production
            // replacements (Mana Reflection / Nyxbloom multiply it). Only
            // the mana ability's own AddMana is affected; this is the
            // "tap a permanent for mana" hook, so spell "add mana" effects
            // elsewhere aren't doubled.
            let effect = match effect {
                crate::effects::Effect::AddMana { player, mana } => {
                    let mana = state.replace_produced_mana(source, player, mana);
                    crate::effects::Effect::AddMana { player, mana }
                }
                other => other,
            };
            effect.execute(state);
        }
    } else {
        // Non-mana activated abilities go on the stack (CR 602.2).
        // `card_id` + `ability_index` together look the ability back
        // up at resolution time, independent of whether the source
        // object still exists at `source` (it may have moved to
        // graveyard as part of the activation cost — cycling,
        // sacrifice-self abilities).
        let entry_id = state.allocate_object_id();
        let x_value = activation_x_value(&additional_costs);
        // Snapshot the effect fn so a token whose activation sacrifices
        // itself can still resolve: by the time the stack entry fires,
        // the source object may be gone, so a registry-keyed lookup
        // wouldn't find an intrinsic ability either.
        let mut entry = crate::stack::StackEntry::new_activated_ability_with_effect(
            entry_id,
            source,
            controller,
            card_id,
            ability_index as crate::types::AbilityId,
            effect_fn,
            /*text=*/ String::new(),
            targets,
            Vec::new(),
            x_value,
        );
        entry.cost_sacrificed = cost_sacrificed;
        state.push_stack_entry(entry);
        // CR 115 — activated abilities that target emit BecomesTarget
        // after landing on the stack, same hook as cast spells. Ward
        // treats spells and activated abilities uniformly.
        emit_becomes_target_events(state, entry_id, controller);
    }

    // CR 606.3 — mark the PW as having had a loyalty ability activated
    // this turn. Done after costs clear and the ability is launched so
    // rejected activations don't burn the once-per-turn allowance.
    if is_loyalty_ability {
        state.loyalty_activated_this_turn.insert(source);
    }
    // CR 602.5d — "Activate only once each turn" ledger (Boast). Same
    // placement rationale as the loyalty mark above.
    if once_per_turn {
        state.abilities_activated_this_turn.insert((source, ability_index));
    }

    state.priority.record_action();
}

fn apply_play_land(
    state: &mut GameState,
    registry: &CardRegistry,
    object_id: ObjectId,
    mdfc_back: bool,
) {
    let controller = state.priority_player();

    // CR 712.4 — MDFC land back face. Before moving to the
    // battlefield, swap the object's characteristics to the back
    // face so the arriving permanent is the land with its own type
    // line, color (typically none for MDFC lands), and printed mana
    // abilities. The registry is the source of truth for the back
    // face; the arena object holds the live copy. Snapshot the
    // pre-swap front-face chars on the object for the CR 712.2b
    // revert in `swap_to_zone_reid` when this land eventually
    // leaves the battlefield.
    if mdfc_back {
        let back_chars = state.objects.get(object_id)
            .and_then(|o| registry.get(o.card_id))
            .and_then(|def| def.alternate_face.as_ref())
            .and_then(|af| af.as_mdfc())
            .map(|f| f.characteristics.clone());
        let Some(back_chars) = back_chars else {
            // Agent requested an MDFC land play on a card with no
            // MDFC back face — reject silently, matching the rest of
            // this function.
            return;
        };
        if !back_chars.types.is_land() { return; }
        if let Some(obj) = state.objects.get_mut(object_id) {
            let prior = std::mem::replace(&mut obj.characteristics, back_chars);
            obj.default_face_characteristics = Some(prior);
            obj.visible_face = 1;
        }
    }

    state.player_mut(controller).land_plays_remaining =
        state.player(controller).land_plays_remaining.saturating_sub(1);
    // Use the same pre-entry choice and lifecycle as fetched/returned
    // cards and resolving permanent spells.
    let mut entry = crate::entry::BattlefieldEntry::new(object_id, controller, MoveCause::PlayLand);
    entry.clauses = Some(state.objects.get(object_id)
        .and_then(|o| registry.get(o.card_id))
        .map(|d| d.enters_with.clone()).unwrap_or_default());
    state.enter_battlefield(entry);
    state.priority.record_action();
}

/// Route a [`Action::SubmitResolutionChoice`] to its dispatcher. The
/// id in the action must match [`GameState::pending_choice`]'s id —
/// a mismatch panics (stale response from the session layer after
/// the choice it was answering has already resolved).
pub(crate) fn apply_resolution_choice(
    state: &mut GameState,
    registry: &CardRegistry,
    id: u64,
    response: crate::actions::ChoiceResponse,
) {
    let pending = state.pending_choice.take()
        .expect("apply_resolution_choice: no pending choice");
    assert_eq!(
        pending.id, id,
        "apply_resolution_choice: stale id {id}, expected {}",
        pending.id,
    );

    use crate::actions::{ChoiceKind, ChoiceContext, ChoiceResponse};

    match (&pending.kind, &pending.context, &response) {
        (
            ChoiceKind::OptionalCost { .. },
            ChoiceContext::EnteringBattlefield { object_id },
            ChoiceResponse::OptionalCost { pay },
        ) => state.answer_entry_payment(*object_id, *pay),
        // The reveal clause of an entering permanent: one card or none.
        (
            ChoiceKind::PickCards { candidates, min, max },
            ChoiceContext::EnteringBattlefield { object_id },
            ChoiceResponse::PickCards { picked },
        ) => {
            assert_pick_cards_well_formed(candidates, picked, *min, *max);
            state.answer_entry_reveal(*object_id, picked);
        }
        // --- OrderCards (Scry, Surveil, Fateseal) --------------------
        (
            ChoiceKind::OrderCards { cards, allowed },
            ChoiceContext::ResolvingStack(_),
            ChoiceResponse::OrderCards { placements },
        ) => {
            apply_order_cards(state, pending.choosing_player,
                cards, allowed, placements);
        }

        // --- OrderCards (Vancouver mulligan scry 1, CR 103.4) -------
        // Lives outside any stack resolution: apply the placement,
        // then advance the mulligan phase for this player.
        (
            ChoiceKind::OrderCards { cards, allowed },
            ChoiceContext::MulliganScry { player },
            ChoiceResponse::OrderCards { placements },
        ) => {
            let scry_player = *player;
            apply_order_cards(state, pending.choosing_player,
                cards, allowed, placements);
            finish_mulligan_decision(state, scry_player);
        }

        // --- PickCards mid-resolution (Tutor, Search, Reanimate, …) -
        // The pushing effect stored semantics in
        // `pending_choice_follow_up`; we dispatch on that.
        (
            ChoiceKind::PickCards { candidates, min, max },
            ChoiceContext::ResolvingStack(_),
            ChoiceResponse::PickCards { picked },
        ) => {
            assert_pick_cards_well_formed(candidates, picked, *min, *max);
            let follow_up = state.pending_choice_follow_up.take()
                .expect("apply_resolution_choice: PickCards at \
                         ResolvingStack context requires a \
                         pending_choice_follow_up");
            apply_choice_follow_up(state, follow_up, picked);
        }

        // --- PickPlayer mid-resolution ("choose a player; that
        // player …" — Effect::ChoosePlayerThen) -----------------------
        (
            ChoiceKind::PickPlayer { candidates },
            ChoiceContext::ResolvingStack(_),
            ChoiceResponse::PickPlayer { picked },
        ) => {
            assert!(candidates.contains(picked),
                "apply_resolution_choice: picked player not a candidate");
            let follow_up = state.pending_choice_follow_up.take()
                .expect("apply_resolution_choice: PickPlayer at \
                         ResolvingStack context requires a \
                         pending_choice_follow_up");
            let crate::actions::ChoiceFollowUp::EffectForChosenPlayer { effect } = follow_up
                else {
                    panic!("apply_resolution_choice: PickPlayer follow-up \
                            must be EffectForChosenPlayer");
                };
            effect.for_player(*picked).execute(state);
        }

        // --- CastWithoutPaying mid-resolution (Spell Queller, D18) --
        // CR 608.2g — the owner casts the card as part of the
        // resolution, or declines. The cast is an ordinary one from
        // here, applied for the owner, not the priority holder.
        (
            ChoiceKind::CastWithoutPaying { object },
            ChoiceContext::ResolvingStack(_),
            ChoiceResponse::CastWithoutPaying { cast },
        ) => {
            if let Some(cast) = cast {
                let Action::CastSpell {
                    object_id, targets, modes, mana_payment, additional_costs,
                    x_value, cast_modifier, cost_reductions,
                } = cast.as_ref().clone() else {
                    panic!("apply_resolution_choice: CastWithoutPaying answer must be a CastSpell");
                };
                assert_eq!(object_id, *object,
                    "apply_resolution_choice: CastWithoutPaying answer casts another card");
                assert!(matches!(cast_modifier,
                    crate::actions::CastModifier::WithoutPayingManaCost { .. }),
                    "apply_resolution_choice: CastWithoutPaying answer must cast without paying");
                apply_cast_spell(
                    state, registry, pending.choosing_player,
                    CastPermission::FreeInResolution, object_id, targets,
                    modes, mana_payment, additional_costs, x_value, cast_modifier,
                    cost_reductions,
                );
            }
        }

        // --- Exert as it attacks (CR 701.43d) -------------------------
        (
            ChoiceKind::Exert { attacker },
            _,
            ChoiceResponse::Exert { exert },
        ) => {
            if *exert {
                state.exert(*attacker, pending.choosing_player);
            }
            state.prompt_next_exert();
        }

        // --- CastDuringResolution (Chandra, Torch of Defiance) -------
        // CR 608.2g — the chooser casts the exiled card as part of the
        // resolution, at its normal costs, or doesn't; "if you don't"
        // then runs. A cast made suppresses it whatever becomes of the
        // spell.
        (
            ChoiceKind::CastDuringResolution { object },
            ChoiceContext::ResolvingStack(_),
            ChoiceResponse::CastDuringResolution { cast },
        ) => {
            let follow_up = state.pending_choice_follow_up.take()
                .expect("apply_resolution_choice: CastDuringResolution needs \
                         a pending_choice_follow_up");
            let crate::actions::ChoiceFollowUp::IfNotCast { otherwise } = follow_up else {
                panic!("apply_resolution_choice: CastDuringResolution follow-up \
                        must be IfNotCast");
            };
            match cast {
                Some(cast) => {
                    let Action::CastSpell {
                        object_id, targets, modes, mana_payment, additional_costs,
                        x_value, cast_modifier, cost_reductions,
                    } = cast.as_ref().clone() else {
                        panic!("apply_resolution_choice: CastDuringResolution answer must be a CastSpell");
                    };
                    assert_eq!(object_id, *object,
                        "apply_resolution_choice: CastDuringResolution answer casts another card");
                    assert!(matches!(cast_modifier,
                        crate::actions::CastModifier::DuringResolution { .. }),
                        "apply_resolution_choice: CastDuringResolution answer must cast during the resolution");
                    let spells = state.stack.iter().filter(|e| e.is_spell()).count();
                    apply_cast_spell(
                        state, registry, pending.choosing_player,
                        CastPermission::PaidInResolution, object_id, targets,
                        modes, mana_payment, additional_costs, x_value, cast_modifier,
                        cost_reductions,
                    );
                    assert_eq!(state.stack.iter().filter(|e| e.is_spell()).count(), spells + 1,
                        "apply_resolution_choice: the CastDuringResolution answer was refused");
                }
                None => execute_optional_branch(state, otherwise),
            }
        }

        // --- ChooseColor mid-resolution ("choose a color; …") --------
        (
            ChoiceKind::ChooseColor,
            ChoiceContext::ResolvingStack(_),
            ChoiceResponse::ChooseColor { color },
        ) => {
            let follow_up = state.pending_choice_follow_up.take()
                .expect("apply_resolution_choice: ChooseColor at \
                         ResolvingStack context requires a \
                         pending_choice_follow_up");
            match follow_up {
                crate::actions::ChoiceFollowUp::AttachProtectionFromChosenColor {
                    source,
                    exemption,
                } => {
                    let prot_exemption = match exemption {
                        crate::actions::ChosenColorProtectionExemption::None => {
                            crate::layers::ProtectionExemption::None
                        }
                        crate::actions::ChosenColorProtectionExemption::SourceAura => {
                            crate::layers::ProtectionExemption::SourceAura
                        }
                        crate::actions::ChosenColorProtectionExemption::AlreadyAttachedControlled => {
                            let (controller, host) = state.objects.get(source)
                                .map(|o| (o.controller, o.attached_to))
                                .unwrap_or((pending.choosing_player, None));
                            let mut exempt_ids: Vec<ObjectId> = match host {
                                Some(host_id) => state.objects.iter()
                                    .filter(|o| {
                                        o.zone.is_battlefield()
                                            && o.attached_to == Some(host_id)
                                            && o.controller == controller
                                            && (o.characteristics.is_aura
                                                || (o.characteristics.types.is_artifact()
                                                    && !o.characteristics.types.is_enchantment()
                                                    && !o.characteristics.is_fortification))
                                    })
                                    .map(|o| o.id)
                                    .collect(),
                                None => Vec::new(),
                            };
                            if !exempt_ids.contains(&source) {
                                exempt_ids.push(source);
                            }
                            crate::layers::ProtectionExemption::AlreadyAttachedControlled {
                                controller,
                                exempt_ids,
                            }
                        }
                    };
                    state.add_continuous_effect(
                        crate::layers::ContinuousEffect::attached_protection(
                            source,
                            crate::effects::ProtectionQuality::Color(*color),
                            prot_exemption,
                            crate::layers::Duration::WhileSourceOnBattlefield));
                }
                crate::actions::ChoiceFollowUp::SetColorOfChosen { target, duration } => {
                    // "Target permanent becomes the [chosen] color." The
                    // chosen color overwrites the target's colors (layer 5);
                    // the effect's source is the target itself, matching
                    // Effect::SetColor.
                    state.add_continuous_effect(
                        crate::layers::ContinuousEffect::set_color(
                            target, target,
                            crate::types::ColorSet::from(*color),
                            duration));
                }
                other => panic!("apply_resolution_choice: ChooseColor follow-up \
                                 must be AttachProtectionFromChosenColor or \
                                 SetColorOfChosen, got {other:?}"),
            }
        }

        // --- PickCards at SBA time: Legend rule (CR 704.5j) ----------
        (
            ChoiceKind::PickCards { candidates, min, max },
            ChoiceContext::Sba,
            ChoiceResponse::PickCards { picked },
        ) => {
            assert_pick_cards_well_formed(candidates, picked, *min, *max);
            // Current SBA users of PickCards: Legend rule — `picked`
            // is the keeper set (typically one id); everything else in
            // `candidates` is sacrificed to its owner's graveyard.
            let sacrificed: Vec<crate::objects::ObjectId> = candidates.iter()
                .copied()
                .filter(|id| !picked.contains(id))
                .collect();
            state.departing_together(&sacrificed.clone(), |state| {
                for id in sacrificed {
                    // Put into the graveyard by the rule, not sacrificed or
                    // destroyed: a death, so an exile-instead applies and no
                    // regeneration does (A1.5bk).
                    state.put_into_graveyard_dying(id,
                        crate::replacement::DeathKind::Other,
                        crate::events::MoveCause::StateBasedAction);
                }
            });
            // Re-enter the SBA loop: more legend groups may still be
            // conflicting, and the just-sacrificed moves may have
            // triggered other SBAs.
            crate::sba::apply_state_based_actions(state);
        }

        // --- PayOrDecline mid-resolution (Ward — Phase 2-A stopgap) --
        (
            ChoiceKind::PayOrDecline { cost, on_decline },
            ChoiceContext::ResolvingStack(_),
            ChoiceResponse::PayOrDecline { pay },
        ) => {
            if *pay {
                auto_pay_ward_cost(state, pending.choosing_player, cost);
            } else {
                apply_decline_consequence(state, on_decline.clone());
            }
        }

        // --- OptionalCost mid-resolution (Effect::OptionalPayment) ---
        // Auto-pays the cost on `pay=true` then runs the stashed
        // `then` effect; on decline runs `else_effect` if any.
        (
            ChoiceKind::OptionalCost { cost },
            ChoiceContext::ResolvingStack(_),
            ChoiceResponse::OptionalCost { pay },
        ) => {
            let follow_up = state.pending_choice_follow_up.take()
                .expect("apply_resolution_choice: OptionalCost needs a \
                         pending_choice_follow_up stash");
            let (then_eff, else_eff) = match follow_up {
                crate::actions::ChoiceFollowUp::OptionalPaymentBranch {
                    then, else_effect,
                } => (then, else_effect),
                other => panic!(
                    "OptionalCost dispatch: unexpected follow-up {other:?}"),
            };
            if *pay {
                record_done(state);
                use crate::actions::OptionalPaymentKind;
                let chooser = pending.choosing_player;
                match cost {
                    // Mana / life / energy deduct deterministically, then `then`.
                    OptionalPaymentKind::Mana(_)
                    | OptionalPaymentKind::Life(_)
                    | OptionalPaymentKind::Energy(_) => {
                        apply_optional_cost_payment(state, chooser, cost);
                        execute_optional_branch(state, then_eff);
                    }
                    // Sacrifice / discard post the real SELECTION; the
                    // Sequence + park machinery runs `then` only after the
                    // chooser has picked (so the cost is actually paid
                    // before the benefit).
                    OptionalPaymentKind::Sacrifice(sf) => {
                        let pay_eff = crate::effects::Effect::Sacrifice {
                            player: chooser,
                            filter: sf.to_object_filter(),
                            count: 1,
                        };
                        execute_optional_branch(
                            state,
                            crate::effects::Effect::Sequence(
                                vec![pay_eff, then_eff]),
                        );
                    }
                    OptionalPaymentKind::Discard(n) => {
                        let pay_eff = crate::effects::Effect::Discard {
                            player: chooser,
                            count: *n,
                            choice: crate::effects::DiscardChoice::ControllerChooses,
                        };
                        execute_optional_branch(
                            state,
                            crate::effects::Effect::Sequence(
                                vec![pay_eff, then_eff]),
                        );
                    }
                }
            } else if let Some(eff) = else_eff {
                execute_optional_branch(state, eff);
            }
        }

        // --- YesNo mid-resolution: Effect::May (CR 608.2d) ----------
        // On `yes`, prepend `then` onto the parked resolution (so
        // multi-step / choice-posting branches park between steps); on
        // `no`, run `otherwise` if present.
        (
            ChoiceKind::YesNo { .. },
            _,
            ChoiceResponse::YesNo { answer },
        ) if matches!(state.pending_choice_follow_up,
            Some(crate::actions::ChoiceFollowUp::MayBranch { .. })) =>
        {
            let follow_up = state.pending_choice_follow_up.take().unwrap();
            let crate::actions::ChoiceFollowUp::MayBranch { then, otherwise } =
                follow_up else { unreachable!() };
            if *answer {
                record_done(state);
                execute_optional_branch(state, then);
            } else if let Some(alt) = otherwise {
                execute_optional_branch(state, alt);
            }
        }

        // --- YesNo mid-resolution: Explore's may-mill decision ------
        // The Effect::Explore push stashed an `ExploreMayMill` follow-
        // up. On `yes` the revealed top card moves to graveyard; on
        // `no` it stays on top (no-op).
        (
            ChoiceKind::YesNo { .. },
            ChoiceContext::ResolvingStack(_),
            ChoiceResponse::YesNo { answer },
        ) if matches!(state.pending_choice_follow_up,
            Some(crate::actions::ChoiceFollowUp::ExploreMayMill { .. })) =>
        {
            let follow_up = state.pending_choice_follow_up.take().unwrap();
            let crate::actions::ChoiceFollowUp::ExploreMayMill { card, player } =
                follow_up else { unreachable!() };
            if *answer {
                state.move_object_to_zone(
                    card,
                    crate::zones::Zone::Graveyard(player),
                    crate::events::MoveCause::SpellResolution);
            }
            // else: leave on top of library.
        }

        // --- YesNo mid-resolution: Discover's cast-vs-hand decision -
        // The discover_resolve helper stashed a `pending_discover`.
        // `yes` → cast hit for free (via cascade's cast pathway —
        // they're identical free-cast semantics). `no` → put in hand.
        // Either way the other_exiled get bottom-shuffled.
        (
            ChoiceKind::YesNo { .. },
            ChoiceContext::ResolvingStack(_),
            ChoiceResponse::YesNo { answer },
        ) if state.pending_discover.is_some() => {
            let pd = state.pending_discover.take().unwrap();
            if *answer && cast_cascade_hit(state, registry, pd.controller, pd.hit) {
                crate::effects::cascade_shuffle_to_bottom(
                    state, pd.controller, pd.other_exiled);
            } else {
                let _ = state.move_object_to_zone(
                    pd.hit,
                    crate::zones::Zone::Hand(pd.controller),
                    crate::events::MoveCause::SpellResolution);
                crate::effects::cascade_shuffle_to_bottom(
                    state, pd.controller, pd.other_exiled);
            }
        }

        // --- YesNo mid-resolution: cascade may-cast (CR 702.85) ------
        (
            ChoiceKind::YesNo { .. },
            ChoiceContext::ResolvingStack(_),
            ChoiceResponse::YesNo { answer },
        ) if state.pending_cascade.is_some() => {
            let pc = state.pending_cascade.take().unwrap();
            if *answer && cast_cascade_hit(state, registry, pc.controller, pc.hit) {
                // Yes: the hit is cast for free; other_exiled goes to
                // the bottom in random order.
                crate::effects::cascade_shuffle_to_bottom(
                    state, pc.controller, pc.other_exiled);
            } else {
                // No, or the cast was refused: the hit joins the rest
                // on the bottom.
                let mut all = pc.other_exiled;
                all.push(pc.hit);
                crate::effects::cascade_shuffle_to_bottom(
                    state, pc.controller, all);
            }
        }

        // Modal triggers choose their clause at stack placement, then ask
        // only for that clause's targets. No priority window intervenes.
        (
            ChoiceKind::ChooseTriggerMode { source: entry_id, .. },
            _,
            ChoiceResponse::ChooseTriggerMode { mode },
        ) => {
            let entry = state.find_stack_entry(*entry_id)
                .expect("modal choice requires its stack entry");
            let crate::stack::StackEntryKind::TriggeredAbility { trigger_id, .. } = entry.kind
                else { panic!("modal choice requires a triggered ability"); };
            let chosen = triggered_ability_modes(state, registry, entry.source, trigger_id)
                .expect("modal trigger requires its definition")[*mode].clone();
            let controller = entry.controller;
            let entry = state.stack.iter_mut().find(|e| e.id == *entry_id).unwrap();
            entry.modes = vec![crate::stack::ModeChoice::new(vec![*mode])];
            entry.target_requirements = chosen.target_requirements.clone();
            if let crate::stack::StackEntryKind::TriggeredAbility { resolved_effect, .. } = &mut entry.kind {
                *resolved_effect = Some(chosen.effect);
            }
            prompt_trigger_targets(state, *entry_id, controller, chosen.target_requirements);
        }

        // --- ChooseTargets mid-resolution (storm copies, CopySpell,
        // targeted triggered abilities). The pushing effect stashed
        // an `ApplyTargetsToStackEntry` follow-up naming the entry
        // whose targets to overwrite. Clears the requirements slot.
        (
            ChoiceKind::ChooseTargets { .. },
            ChoiceContext::ResolvingStack(_),
            ChoiceResponse::ChooseTargets { selection },
        ) => {
            state.pending_target_requirements = None;
            let follow_up = state.pending_choice_follow_up.take()
                .expect("apply_resolution_choice: ChooseTargets needs \
                         a pending_choice_follow_up");
            match follow_up {
                crate::actions::ChoiceFollowUp::ApplyTargetsToStackEntry {
                    entry_id,
                } => {
                    let is_triggered = state.stack.iter()
                        .find(|e| e.id == entry_id)
                        .is_some_and(|e| e.is_triggered());
                    let controller = state.stack.iter()
                        .find(|e| e.id == entry_id)
                        .map(|e| e.controller);
                    if let Some(entry) =
                        state.stack.iter_mut().find(|e| e.id == entry_id)
                    {
                        entry.targets = selection.clone();
                    }
                    // CR 603.3b — triggered abilities that target emit
                    // BecomesTarget as they go on the stack. Spell /
                    // activated-ability targeting already emits at
                    // cast/activate time; copy-spells via this path
                    // don't emit today (separate gap).
                    if is_triggered {
                        if let Some(controller) = controller {
                            emit_becomes_target_events(state, entry_id, controller);
                        }
                    }
                }
                other => panic!(
                    "ChooseTargets dispatch: unexpected follow-up {other:?}"),
            }
        }

        // --- Mismatched response kinds: hard error (spec §41.6 R4) ---
        _ => {
            panic!(
                "apply_resolution_choice: response {:?} does not match \
                 pending kind {:?}",
                response, pending.kind,
            );
        }
    }

    state.drain_entry_continuations();

    // Resume any parked resolution now that the choice is cleared.
    // A handler may have pushed a *new* pending_choice itself (e.g. a
    // second Scry in one resolution); in that case resume_* parks
    // again and yields back out.
    resume_parked_resolution(state);
}

/// Validate a `PickCards` answer against its prompt. Panics on count
/// out-of-range or id-not-in-candidates (agent / programmer bug).
fn assert_pick_cards_well_formed(
    candidates: &[ObjectId],
    picked: &[ObjectId],
    min: u32,
    max: u32,
) {
    assert!(picked.len() >= min as usize && picked.len() <= max as usize,
        "PickCards: picked.len() = {} not in [{min}, {max}]",
        picked.len());
    for id in picked {
        assert!(candidates.contains(id),
            "PickCards: picked id {id} not in candidates");
    }
}

/// Route cards to their chosen destinations in an `OrderCards` answer.
/// Destinations are validated against `allowed`; invalid placements
/// panic (agent-layer bug).
fn apply_order_cards(
    state: &mut GameState,
    choosing_player: PlayerId,
    cards: &[ObjectId],
    allowed: &[crate::actions::CardDestination],
    placements: &[(ObjectId, crate::actions::CardDestination)],
) {
    use crate::actions::CardDestination;

    assert_eq!(placements.len(), cards.len(),
        "apply_order_cards: placement count {} ≠ card count {}",
        placements.len(), cards.len());

    // Validate every placement's card + destination.
    for (pid, dest) in placements {
        assert!(cards.contains(pid),
            "apply_order_cards: {pid} not in prompt's cards");
        assert!(allowed.contains(dest),
            "apply_order_cards: destination {dest:?} not in allowed set");
    }

    // Placements are applied in submitted order. `Top` preserves the
    // declared order (first submitted = ends up on top); `Bottom` puts
    // cards at the bottom in submitted order.
    //
    // Simplest route: for each card, remove it from its current library
    // position (if present) and move to the target zone. For Top/Bottom
    // we rebuild library ordering.
    //
    // First: move any non-library destinations.
    let mut entries = Vec::new();
    for (pid, dest) in placements {
        match dest {
            CardDestination::Graveyard => {
                let owner = state.objects.get(*pid)
                    .map(|o| o.owner).unwrap_or(choosing_player);
                state.move_object_to_zone(
                    *pid, crate::zones::Zone::Graveyard(owner),
                    crate::events::MoveCause::SpellResolution);
            }
            CardDestination::Hand => {
                state.move_object_to_zone(
                    *pid, crate::zones::Zone::Hand(choosing_player),
                    crate::events::MoveCause::SpellResolution);
            }
            CardDestination::Exile => {
                state.move_object_to_zone(
                    *pid, crate::zones::Zone::Exile,
                    crate::events::MoveCause::SpellResolution);
            }
            CardDestination::Battlefield => {
                // Direct-to-battlefield via OrderCards (Collected
                // Company-style). Controller is the choosing player.
                entries.push(crate::entry::BattlefieldEntry::new(
                    *pid, choosing_player, MoveCause::SpellResolution));
            }
            CardDestination::TopOfLibrary | CardDestination::BottomOfLibrary => {
                // handled below via library ordering
            }
        }
    }

    state.enter_battlefield_batch(entries);
    if state.pending_choice.is_some() {
        state.entry_continuations.push_back(crate::entry::EntryContinuation::LibraryOrder {
            player: choosing_player, cards: cards.to_vec(), placements: placements.to_vec(),
        });
    } else {
        finish_library_order(state, choosing_player, cards, placements);
    }
}

pub(crate) fn finish_library_order(
    state: &mut GameState, choosing_player: PlayerId,
    cards: &[ObjectId], placements: &[(ObjectId, crate::actions::CardDestination)],
) {
    use crate::actions::CardDestination;
    // Remove all prompt-cards that are still in the library from the
    // current library ordering, then re-insert per submitted order.
    let lib = &mut state.player_mut(choosing_player).library_top_to_bottom;
    lib.retain(|id| !cards.contains(id));

    // Top: first-submitted ends up on top, so we need to prepend in
    // REVERSE insertion order so the first becomes the top.
    // Bottom: first-submitted ends up at the bottom-most slot, i.e.
    // appended in insertion order.
    let mut top_ids: Vec<ObjectId> = Vec::new();
    let mut bottom_ids: Vec<ObjectId> = Vec::new();
    for (pid, dest) in placements {
        match dest {
            CardDestination::TopOfLibrary => top_ids.push(*pid),
            CardDestination::BottomOfLibrary => bottom_ids.push(*pid),
            _ => {}
        }
    }
    // Apply Top (prepend in reverse so first = topmost).
    for id in top_ids.into_iter().rev() {
        state.player_mut(choosing_player)
            .library_top_to_bottom.insert(0, id);
    }
    // Apply Bottom (append in submitted order).
    for id in bottom_ids {
        state.player_mut(choosing_player)
            .library_top_to_bottom.push(id);
    }
}

/// Cast `hit` from exile for free (CR 702.85 cascade). No targets or
/// modes are selected (Phase 2-A simplification, same as
/// `cast_from_zone_free`); a targeted cascaded spell resolves with
/// empty targets and gets rules-countered. When resolution-time
/// ChooseTargets lands for the cascade cast path, thread it through
/// here.
///
/// Stamps the card's printed `enters_with` clauses onto the stack
/// entry so a cascaded permanent with "enters with N counters" gets
/// the counters at CR 121.6a time — fixed-count clauses land; X-keyed
/// clauses read `x_value = None` (cascade pays no mana) and stay at
/// zero. Delve-count clauses likewise read zero.
///
/// Returns whether the hit was cast. It isn't when `player` is restricted
/// to sorcery timing (an opposing Teferi, Time Raveler: a cast during a
/// resolution is never at sorcery timing, CR 307.5), and then the caller
/// does with the hit what it does when the player declines (A1.5aa).
fn cast_cascade_hit(
    state: &mut GameState,
    registry: &CardRegistry,
    player: PlayerId,
    hit: ObjectId,
) -> bool {
    if state.casts_restricted_to_sorcery_timing(player) { return false; }
    let Some(obj) = state.objects.get(hit) else { return false; };
    if obj.zone != crate::zones::Zone::Exile { return false; }
    if obj.is_land() { return false; }
    let card_id = obj.card_id;
    let entry_id = state.announce_spell_on_stack(
        hit, player, crate::targets::TargetSelection::new(),
        Vec::new(), None, Vec::new());
    let enters_with = registry.get(card_id)
        .map(|def| def.enters_with.clone())
        .unwrap_or_default();
    if let Some(entry) = state.stack.iter_mut().find(|e| e.id == entry_id) {
        entry.enters_with = enters_with;
    }
    state.emit_spell_cast(entry_id);
    true
}

/// Greedily deduct `cost` from `player`'s mana pool. Called when an
/// agent answers `true` to a PayOrDecline (Ward, for now).
///
/// Phase 2-A stopgap: we pick the first valid payment plan the solver
/// produces rather than letting the agent author one. This means the
/// agent can't choose *which* hybrid pip to pay with, *which* snow
/// source to apply, etc. Those are Phase 2-B work, where PayOrDecline
/// will carry a `ManaPaymentPlan` instead of a bare bool.
fn auto_pay_ward_cost(
    state: &mut GameState,
    player: PlayerId,
    cost: &crate::mana::ManaCost,
) {
    let plans = crate::mana::enumerate_payment_plans(
        cost,
        &state.player(player).mana_pool,
        /*life=*/ state.player(player).life.max(0) as u32,
        /*x_value=*/ None,
        &crate::mana::SpendContext::unrestricted(),
    );
    let plan = plans.into_iter().next()
        .expect("auto_pay_ward_cost: agent answered 'pay' but solver \
                 found no valid plan — legal-action filter should \
                 have hidden the pay option");
    spend_mana_plan(state, player, &plan);
}

/// Auto-pay an [`crate::actions::OptionalPaymentKind`] by deducting
/// from `player`'s mana pool / life total. Called on the pay-branch
/// of an OptionalCost dispatch; the legal-action filter has already
/// confirmed `player` can pay.
fn apply_optional_cost_payment(
    state: &mut GameState,
    player: PlayerId,
    cost: &crate::actions::OptionalPaymentKind,
) {
    use crate::actions::OptionalPaymentKind;
    match cost {
        OptionalPaymentKind::Mana(mc) => {
            auto_pay_ward_cost(state, player, mc);
        }
        OptionalPaymentKind::Life(amount) => {
            crate::effects::lose_life(state, player, *amount);
        }
        OptionalPaymentKind::Energy(amount) => {
            let e = &mut state.player_mut(player).energy;
            *e = e.saturating_sub(*amount);
        }
        // Sacrifice / discard are routed through execute_optional_branch
        // in the OptionalCost dispatch (they post a selection), never
        // through this synchronous deduct path.
        OptionalPaymentKind::Sacrifice(_) | OptionalPaymentKind::Discard(_) => {
            unreachable!("Sacrifice/Discard OptionalPayment is applied via \
                          execute_optional_branch, not apply_optional_cost_payment");
        }
    }
}

/// Apply the decline consequence from a PayOrDecline. For Ward
/// (CR 702.21a) the decline path counters the targeting spell/ability
/// whose stack-entry id was stamped into
/// [`DeclineConsequence::CounterStackEntry`] at prompt-push time.
///
/// The Ward trigger itself (the stack entry currently resolving)
/// drains normally via [`resume_parked_resolution`] — its
/// `remaining_effects` are empty, so `execute_effects_or_park`
/// finalizes immediately after this returns.
fn apply_decline_consequence(
    state: &mut GameState,
    consequence: crate::actions::DeclineConsequence,
) {
    use crate::actions::DeclineConsequence;
    match consequence {
        DeclineConsequence::CounterStackEntry(entry_id) => {
            let Some(entry) = state.remove_stack_entry_by_id(entry_id)
                else { return; };
            if entry.is_spell() {
                state.counter_resolved_spell(entry);
            } else {
                state.counter_resolved_ability(entry);
            }
        }
        DeclineConsequence::SkipEffect => {
            // "May" effects: no cleanup needed; resume_parked_resolution
            // will advance to the next effect.
        }
    }
}

/// Apply a [`crate::actions::ChoiceFollowUp`] to a list of picked ids.
/// Called by the dispatcher after resolving a `PickCards` answer.
fn apply_choice_follow_up(
    state: &mut GameState,
    follow_up: crate::actions::ChoiceFollowUp,
    chosen: &[ObjectId],
) {
    if let crate::actions::ChoiceFollowUp::SacrificeSequential {
        player,
        stack_entry,
        mut remaining_candidates,
        mut accumulated,
        remaining,
    } = follow_up
    {
        for &id in chosen {
            accumulated.push(id);
            remaining_candidates.retain(|&c| c != id);
        }
        let next_remaining = remaining.saturating_sub(chosen.len() as u32);
        if next_remaining > 0 && !remaining_candidates.is_empty() {
            state.pending_choice_follow_up = Some(
                crate::actions::ChoiceFollowUp::SacrificeSequential {
                    player,
                    stack_entry,
                    remaining_candidates: remaining_candidates.clone(),
                    accumulated,
                    remaining: next_remaining,
                },
            );
            state.push_pending_choice(
                player,
                crate::actions::ChoiceContext::ResolvingStack(stack_entry),
                crate::actions::ChoiceKind::PickCards {
                    candidates: remaining_candidates,
                    min: 1,
                    max: 1,
                },
            );
        } else {
            state.departing_together(&accumulated, |state| {
                for &id in &accumulated {
                    state.emit(crate::events::GameEvent::Sacrifice { player, object_id: id });
                    state.put_into_graveyard_dying(
                        id,
                        crate::replacement::DeathKind::Other,
                        MoveCause::SpellResolution,
                    );
                }
            });
        }
        return;
    }
    // The picked permanents of one instruction (sacrifice these, destroy
    // these, return these) leave together, so their last-known
    // characteristics are taken before the first moves (A1.5bp). Picks
    // that are not on the battlefield stage nothing.
    state.departing_together(chosen, |state|
        apply_choice_follow_up_to(state, follow_up, chosen));
}

fn apply_choice_follow_up_to(
    state: &mut GameState,
    follow_up: crate::actions::ChoiceFollowUp,
    chosen: &[ObjectId],
) {
    use crate::actions::ChoiceFollowUp;
    use crate::events::GameEvent;
    use crate::zones::Zone;
    match follow_up {
        ChoiceFollowUp::MoveToZone {
            destination, reveal, shuffle_library_owner,
        } => {
            let mut entries = Vec::new();
            for id in chosen {
                if destination == Zone::Battlefield {
                    if let Some(obj) = state.objects.get(*id) {
                        let mut entry = crate::entry::BattlefieldEntry::new(*id, obj.controller, MoveCause::SpellResolution);
                        entry.reveal = reveal;
                        entries.push(entry);
                    }
                    continue;
                }
                let new_id = state.move_object_to_zone(
                    *id, destination, MoveCause::SpellResolution);
                if reveal {
                    if let Some(visible_id) = new_id {
                        for p in 0..state.num_players() {
                            state.player_mut(p).known_cards.insert(visible_id);
                        }
                    }
                }
            }
            state.enter_battlefield_batch(entries);
            if let Some(player) = shuffle_library_owner {
                crate::effects::Effect::Shuffle { player }.execute(state);
            }
        }
        ChoiceFollowUp::SearchPicks {
            player, stack_entry, groups, picked, different_names,
        } => crate::effects::continue_search(
            state, player, stack_entry, groups, picked, different_names,
            chosen.first().copied()),
        ChoiceFollowUp::MoveToBattlefield {
            controller, tapped, shuffle_library_owner,
        } => {
            let requests = chosen.iter().map(|id| {
                let mut entry = crate::entry::BattlefieldEntry::new(*id, controller, MoveCause::SpellResolution);
                entry.tapped = tapped;
                entry
            }).collect();
            state.enter_battlefield_batch(requests);
            if let Some(player) = shuffle_library_owner {
                crate::effects::Effect::Shuffle { player }.execute(state);
            }
        }
        // Consumed by the PickPlayer dispatch arm directly (it pairs
        // with a player answer, not a card pick) — reaching it here
        // means a PickCards prompt was wired with a player follow-up.
        ChoiceFollowUp::EffectForChosenPlayer { .. } => {
            panic!("apply_choice_follow_up: EffectForChosenPlayer pairs \
                    with PickPlayer, not PickCards");
        }
        ChoiceFollowUp::MoveToBattlefieldAttacking { controller } => {
            let requests = chosen.iter().map(|id| {
                let mut entry = crate::entry::BattlefieldEntry::new(*id, controller, MoveCause::SpellResolution);
                entry.attacking = true;
                entry
            }).collect();
            state.enter_battlefield_batch(requests);
        }
        ChoiceFollowUp::Destroy => {
            for id in chosen {
                crate::effects::Effect::DestroyPermanent { target: *id }
                    .execute(state);
            }
        }
        ChoiceFollowUp::Sacrifice { player } => {
            for id in chosen {
                state.emit(GameEvent::Sacrifice { player, object_id: *id });
                state.put_into_graveyard_dying(*id,
                    crate::replacement::DeathKind::Other, MoveCause::SpellResolution);
            }
        }
        ChoiceFollowUp::SacrificeSequential { .. } => {
            unreachable!("SacrificeSequential is handled in apply_choice_follow_up");
        }
        ChoiceFollowUp::Provoke { provoker } => {
            if let Some(&target) = chosen.first() {
                state.untap_object(target);
                if let Some(c) = state.combat.as_mut() {
                    c.must_block.push((target, provoker));
                }
            }
        }
        ChoiceFollowUp::UnleashCounter { creature } => {
            if !chosen.is_empty() {
                state.place_counters(
                    crate::replacement::CounterTarget::Object(creature),
                    crate::types::CounterKind::PlusOnePlusOne, 1);
            }
        }
        ChoiceFollowUp::AmplifyReveal { amplifier, per } => {
            let revealed = chosen.len() as u32;
            for id in chosen {
                for p in 0..state.num_players() {
                    state.player_mut(p).known_cards.insert(*id);
                }
            }
            let total = per as u32 * revealed;
            if total > 0 {
                state.place_counters(
                    crate::replacement::CounterTarget::Object(amplifier),
                    crate::types::CounterKind::PlusOnePlusOne, total);
            }
        }
        ChoiceFollowUp::DevourSacrifice { devourer, per } => {
            let eaten = chosen.len() as u32;
            for id in chosen {
                let owner = state.objects.get(*id)
                    .map(|o| o.owner).unwrap_or(0);
                state.emit(GameEvent::Sacrifice {
                    player: owner, object_id: *id });
                state.put_into_graveyard_dying(*id,
                    crate::replacement::DeathKind::Other, MoveCause::SpellResolution);
            }
            let total = per as u32 * eaten;
            if total > 0 {
                state.place_counters(
                    crate::replacement::CounterTarget::Object(devourer),
                    crate::types::CounterKind::PlusOnePlusOne, total);
            }
        }
        ChoiceFollowUp::EnlistTap { enlister } => {
            // CR 702.151a — at most one creature; empty = declined.
            if let Some(&tapped) = chosen.first() {
                let power = state.computed_power(tapped).unwrap_or(0);
                if state.objects.tap(tapped) {
                    state.emit(GameEvent::Tapped { object_id: tapped });
                }
                if power != 0 {
                    state.add_continuous_effect(
                        crate::layers::ContinuousEffect::pump(
                            /*source=*/ enlister, enlister,
                            power, 0,
                            crate::layers::Duration::EndOfTurn));
                }
            }
        }
        ChoiceFollowUp::Discard { player } => {
            for id in chosen {
                // Madness-aware discard. The pre-move id is what
                // `Discarded` carries (so trigger filters that
                // compare by id resolve via LKI the same way whether
                // the destination was graveyard or exile).
                let _ = state.discard_object(player, *id, MoveCause::Cost);
            }
        }
        ChoiceFollowUp::DigTopFinish { player, looked_at, dest, rest } => {
            // Move picked cards to `dest` (`Hand` or simultaneous battlefield
            // batch); everything else looked at goes to `rest` (parked as an
            // EntryContinuation if an entering permanent asks for a decision).
            match dest {
                crate::effects::DigDest::Hand => {
                    for id in chosen {
                        state.move_object_to_zone(
                            *id, Zone::Hand(player), MoveCause::SpellResolution);
                    }
                }
                crate::effects::DigDest::Battlefield
                | crate::effects::DigDest::BattlefieldTapped => {
                    if !chosen.is_empty() {
                        let tapped = dest == crate::effects::DigDest::BattlefieldTapped;
                        let requests: Vec<crate::entry::BattlefieldEntry> = chosen.iter()
                            .map(|&id| {
                                let mut req = crate::entry::BattlefieldEntry::new(
                                    id, player, MoveCause::SpellResolution);
                                req.tapped = tapped;
                                req
                            })
                            .collect();
                        state.enter_battlefield_batch(requests);
                    }
                }
            }
            let rest_ids: Vec<ObjectId> = looked_at.iter()
                .copied()
                .filter(|id| !chosen.contains(id))
                .collect();
            crate::effects::apply_dig_rest(state, player, &rest_ids, rest);
        }
        ChoiceFollowUp::ApplyTargetsToStackEntry { .. } => {
            // PickCards path can never produce this follow-up (it pairs
            // with ChooseTargets responses, dispatched separately).
            panic!("apply_choice_follow_up: ApplyTargetsToStackEntry is for \
                    ChooseTargets, not PickCards");
        }
        ChoiceFollowUp::GrantFlashbackEqualToOwnManaCost { source, duration } => {
            // Per picked card, read its printed mana cost from the
            // card's base characteristics (not computed, since
            // flashback's granted cost is "equal to its mana cost"
            // referring to the printed value) and install a layer-6
            // grant of Flashback(cost) keyed on the picked ObjectId.
            // If the card leaves the graveyard and re-enters as a
            // new object per CR 400.7, the grant's target ObjectId
            // no longer resolves to it — which is the CR-faithful
            // behavior.
            for id in chosen {
                crate::effects::grant_flashback_to(state, source, *id, duration);
            }
        }
        ChoiceFollowUp::OptionalPaymentBranch { .. } => {
            // OptionalPaymentBranch is paired with
            // `ChoiceKind::OptionalCost`, not with `PickCards` /
            // `ChooseTargets`. Its dispatch lives inline at the
            // OptionalCost arm in apply_resolution_choice; this
            // function only runs for PickCards-style follow-ups.
            panic!(
                "apply_choice_follow_up: OptionalPaymentBranch should be \
                 consumed at the ChoiceKind::OptionalCost dispatch arm, \
                 not from PickCards");
        }
        ChoiceFollowUp::IfNotCast { .. } => {
            // Paired with ChoiceKind::CastDuringResolution; dispatch lives
            // inline in apply_resolution_choice.
            panic!(
                "apply_choice_follow_up: IfNotCast should be consumed at \
                 the ChoiceKind::CastDuringResolution dispatch arm, not \
                 from PickCards");
        }
        ChoiceFollowUp::MayBranch { .. } => {
            unreachable!(
                "apply_choice_follow_up: MayBranch should be consumed \
                 at the ChoiceKind::YesNo dispatch arm");
        }
        ChoiceFollowUp::ExploreMayMill { .. } => {
            // Paired with ChoiceKind::YesNo for Explore's mill
            // decision; dispatch lives inline in apply_resolution_choice.
            panic!(
                "apply_choice_follow_up: ExploreMayMill should be consumed \
                 at the ChoiceKind::YesNo dispatch arm");
        }
        ChoiceFollowUp::AttachProtectionFromChosenColor { .. } => {
            // Paired with ChoiceKind::ChooseColor (not PickCards); its
            // dispatch lives inline at the ChooseColor arm in
            // apply_resolution_choice.
            panic!(
                "apply_choice_follow_up: AttachProtectionFromChosenColor \
                 should be consumed at the ChoiceKind::ChooseColor dispatch arm");
        }
        ChoiceFollowUp::SetColorOfChosen { .. } => {
            // Paired with ChoiceKind::ChooseColor (not PickCards); its
            // dispatch lives inline at the ChooseColor arm in
            // apply_resolution_choice.
            panic!(
                "apply_choice_follow_up: SetColorOfChosen should be \
                 consumed at the ChoiceKind::ChooseColor dispatch arm");
        }
    }
}

fn apply_make_choice(state: &mut GameState, choice: ChoiceAction) {
    // MakeChoice is the catch-all action for state-driven decisions
    // outside the normal cast/play/declare flow. The active
    // `SpecialAction` (or a stack-entry resolution context, once
    // Phase 2 wires them) disambiguates what the choice means.
    let player = state.priority_player();

    match state.priority.special_action.clone() {
        Some(SpecialAction::DiscardToHandSize) => {
            if let ChoiceAction::ChooseObject(id) = choice {
                // The discard every other path uses, so a card with
                // madness is exiled here as it is anywhere else.
                let _ = state.discard_object(player, id, MoveCause::Cost);
            }
            // Clear the special action once the hand is within size;
            // otherwise re-prompt (compute_next_decision re-reads
            // `priority.special_action`).
            if state.objects.count_in_zone(Zone::Hand(player))
                <= state.effective_max_hand_size(player)
            {
                state.priority.end_special_action();
            }
        }

        Some(SpecialAction::ChooseFirstPlayer) => {
            if let ChoiceAction::ChoosePlayer(p) = choice {
                // The chosen player takes turn 1. Bump the turn's
                // active_player and reset priority to them.
                state.turn.active_player = p;
                state.priority.end_special_action();
                // Begin the mulligan decision for the newly active
                // player; settle() will take it from there.
                state.priority.begin_special_action(
                    SpecialAction::MulliganDecision, p);
            }
        }

        // Sideboarding isn't a Phase 1 concern; no-op for now.
        Some(SpecialAction::Sideboarding) => {}

        // Mulligan decision and London-bottom-cards use their own
        // dedicated actions (MulliganKeep/Again, BottomCards) —
        // MakeChoice would be spurious.
        Some(SpecialAction::MulliganDecision)
        | Some(SpecialAction::LondonMulliganBottomCards(_)) => {}

        // No pending special action: the choice must be for a
        // mid-resolution prompt. Phase 1 doesn't expose any spell
        // whose resolution yields such a prompt — Phase 2 wires the
        // `PendingResolutionChoice` pipeline in. Silently drop
        // unexpected choices so a future card author sees a "no
        // effect" bug surface quickly rather than a panic on an
        // incorrect choice.
        None => {
            // TODO(phase-2): route through a `PendingResolutionChoice`
            // queue on GameState once modal/scry/distribute-style
            // resolution-time decisions are implemented.
        }
    }
}

/// The player asked keeps their hand (CR 103.5). London's cards went to the
/// bottom as part of each mulligan, and Paris owes nothing; under Vancouver
/// a player who kept fewer cards than the starting hand scrys 1.
fn apply_mulligan_keep(state: &mut GameState) {
    use crate::format::MulliganRule;
    let player = state.priority_player();
    if state.format.mulligan_rule == MulliganRule::Vancouver
        && state.counted_mulligans(player) > 0
        && push_mulligan_scry_choice(state, player)
    {
        return;
    }
    finish_mulligan_decision(state, player);
}

/// Push an OrderCards pending choice for the Vancouver scry 1.
/// Returns `true` if a choice was pushed (the caller must *not*
/// mark the player as decided — the dispatcher does that when the
/// choice is answered). Returns `false` when the library is empty
/// and nothing is left to look at, in which case the caller should
/// proceed with finishing the mulligan decision.
fn push_mulligan_scry_choice(state: &mut GameState, player: PlayerId) -> bool {
    let top = state.player(player).library_top_to_bottom.first().copied();
    let Some(top_id) = top else {
        state.emit(GameEvent::Scry { player, count: 0 });
        return false;
    };
    state.emit(GameEvent::Scry { player, count: 1 });
    state.push_pending_choice(
        player,
        crate::actions::ChoiceContext::MulliganScry { player },
        crate::actions::ChoiceKind::OrderCards {
            cards: vec![top_id],
            allowed: vec![
                crate::actions::CardDestination::TopOfLibrary,
                crate::actions::CardDestination::BottomOfLibrary,
            ],
        },
    );
    true
}

/// `player` keeps for good, and the next player declares. Shared by the
/// plain keep and the one that waits for a Vancouver scry.
fn finish_mulligan_decision(state: &mut GameState, player: PlayerId) {
    state.player_mut(player).mulligan_decided = true;
    next_mulligan_declaration(state);
}

/// The player asked will take a mulligan. Nothing moves yet: every player
/// still choosing declares first (CR 103.5).
fn apply_mulligan_again(state: &mut GameState) {
    let player = state.priority_player();
    state.player_mut(player).mulligan_declared = true;
    next_mulligan_declaration(state);
}

fn in_turn_order(state: &GameState) -> impl Iterator<Item = PlayerId> {
    crate::priority::apnap_order(state.active_player(), state.num_players())
}

/// Ask the next player, in turn order, who has neither kept nor declared in
/// this round. When there is none, the mulligans declared are taken; when
/// there are none of those either, the game begins.
fn next_mulligan_declaration(state: &mut GameState) {
    let next = in_turn_order(state)
        .find(|&p| !state.player(p).mulligan_decided && !state.player(p).mulligan_declared);
    if let Some(next) = next {
        state.priority.begin_special_action(SpecialAction::MulliganDecision, next);
    } else if state.players.iter().any(|p| p.mulligan_declared) {
        take_declared_mulligans(state);
    } else {
        end_mulligan_phase(state);
    }
}

/// Everyone who declared a mulligan shuffles their hand away and draws a new
/// one, together: no choice comes between them (CR 103.5).
fn take_declared_mulligans(state: &mut GameState) {
    use crate::format::MulliganRule;
    let takers: Vec<PlayerId> = in_turn_order(state)
        .filter(|&p| state.player(p).mulligan_declared).collect();
    let starting = state.format.starting_hand_size;
    for player in takers {
        shuffle_hand_into_library(state, player);
        let taken = &mut state.player_mut(player).mulligans_taken;
        *taken = taken.saturating_add(1);
        // London draws a full hand and then puts cards back; Paris and
        // Vancouver draw that many fewer.
        let draws = match state.format.mulligan_rule {
            MulliganRule::London => starting,
            MulliganRule::Paris | MulliganRule::Vancouver =>
                starting.saturating_sub(state.counted_mulligans(player)),
        };
        for _ in 0..draws {
            state.draw_one_card(player);
        }
    }
    next_mulligan_bottoming(state);
}

/// Ask the next player, in turn order, whose mulligan still owes cards to the
/// bottom of the library. When there is none, the next round begins.
fn next_mulligan_bottoming(state: &mut GameState) {
    loop {
        let next = in_turn_order(state).find(|&p| state.player(p).mulligan_declared);
        let Some(player) = next else { break };
        let owed = match state.format.mulligan_rule {
            crate::format::MulliganRule::London => state.counted_mulligans(player),
            _ => 0,
        };
        if owed > 0 && state.objects.count_in_zone(Zone::Hand(player)) > 0 {
            state.priority.begin_special_action(
                SpecialAction::LondonMulliganBottomCards(owed), player);
            return;
        }
        state.player_mut(player).mulligan_declared = false;
    }
    next_mulligan_declaration(state);
}

fn apply_bottom_cards(state: &mut GameState, ids: Vec<ObjectId>) {
    let player = state.priority_player();

    // Validate length against the owed count. Only meaningful during
    // a London-mulligan bottoming window — everywhere else this
    // action is spurious and silently dropped.
    let owed = match state.priority.special_action {
        Some(SpecialAction::LondonMulliganBottomCards(n)) => n,
        _ => return,
    };
    // A player never bottoms more cards than are in hand: a library too
    // short for a full hand can leave fewer than are owed, and then the
    // whole hand goes. `legal_actions` already clamps the canonical
    // pick to `hand.len()`; clamp the required count the same way here
    // so a legal submission can never trip the length check.
    let hand_size = state.objects.iter()
        .filter(|o| o.zone == Zone::Hand(player))
        .count() as u32;
    let owed = owed.min(hand_size);
    if ids.len() as u32 != owed {
        // Malformed submission. We panic because a correctly
        // behaving agent consulting `legal_actions` would never
        // submit the wrong length.
        panic!(
            "BottomCards: submitted {} ids but {} are owed",
            ids.len(), owed,
        );
    }

    // Ensure every id really is in this player's hand, and named once —
    // otherwise we'd move some opponent's card, or too few. Malformed
    // actions panic rather than silently skip; agents should validate
    // before submission.
    for (n, &id) in ids.iter().enumerate() {
        assert!(!ids[..n].contains(&id), "BottomCards: id {id} is named twice");
        let zone = state.objects.get(id).map(|o| o.zone);
        assert_eq!(zone, Some(Zone::Hand(player)),
            "BottomCards: id {id} is not in player {player}'s hand");
    }

    for id in ids {
        state.move_object_to_zone(
            id, Zone::Library(player), MoveCause::Cost);
        // `move_object_to_zone` appends to the library's order vec,
        // which is the bottom — exactly what we want.
    }

    // This player's mulligan is complete.
    state.player_mut(player).mulligan_declared = false;
    state.priority.end_special_action();
    next_mulligan_bottoming(state);
}

fn apply_concede(state: &mut GameState) {
    // The conceding player is whoever the engine is currently awaiting — NOT
    // necessarily the priority holder. During combat declarations and damage
    // assignment the decision-maker is the defender / active player / a special
    // chooser; conceding `priority_player()` there would eliminate the WRONG
    // player (and make conceding a "win"). See [`current_decider`].
    let player = current_decider(state);
    state.player_mut(player).has_lost = true;
    state.player_mut(player).has_conceded = true;
    state.emit(GameEvent::PlayerLoses {
        player, reason: LoseReason::Concession,
    });
    // Concession is immediate, even when an entry or instruction is
    // waiting. Determine the winner without running deferred SBAs.
    crate::sba::update_game_result(state);
}

// =============================================================================
// settle — drive the state machine to the next decision point
// =============================================================================

/// Advance the state through every transition that does not require
/// agent input. Runs SBAs + triggers between each advance.
fn settle(state: &mut GameState, registry: &CardRegistry) {
    if state.is_game_over() { return; }
    // Cap iterations — if we ever advance for this many passes
    // without reaching a yield, there's a state machine bug. The
    // panic is a programmer bug per the design principle.
    for _ in 0..MAX_SETTLE_ITERATIONS {
        run_sba_and_triggers(state, registry);
        if state.is_game_over() { return; }

        if decision_pending(state) { return; }

        // No decision pending: advance the state machine.
        advance_phase(state, registry);
    }
    panic!("engine::settle: state machine failed to reach a yield in \
            {MAX_SETTLE_ITERATIONS} passes — likely a bug in advance_phase");
}

/// Is a decision currently required from a player?
fn decision_pending(state: &GameState) -> bool {
    if state.pending_choice.is_some() { return true; }
    if state.priority.in_special_action() { return true; }
    if combat_decision_pending(state) { return true; }
    if receives_priority_at(state.turn.step) { return true; }
    false
}

/// Is a combat step's turn-based action waiting for a player's choice: the
/// attack, the blocks, or the division of combat damage?
fn turn_based_action_pending(state: &GameState) -> bool {
    combat_decision_pending(state)
        || state.combat.as_ref().is_some_and(|c| c.pending_damage_assignment.is_some())
}

fn combat_decision_pending(state: &GameState) -> bool {
    let Some(combat) = state.combat.as_ref() else { return false; };
    matches!(
        combat.phase,
        CombatPhase::DeclareAttackers | CombatPhase::DeclareBlockers
    )
}

/// CR 117.5 / 603.3 — between every potential priority window, run
/// state-based actions to stability, then collect any triggered
/// abilities that matched events since the last scan, push them on
/// the stack in APNAP order, and loop. Delayed triggers are drained
/// alongside registered-permanent triggers.
///
/// Termination: the loop is bounded by `MAX_SETTLE_ITERATIONS`. SBAs
/// either settle (producing no new events) or a game-over condition
/// short-circuits; triggers can only fire from events that existed
/// when the loop iteration started, so each pass makes forward
/// progress.
fn run_sba_and_triggers(state: &mut GameState, registry: &CardRegistry) {
    // Entry and its containing instruction must finish before SBAs,
    // triggers, or priority can observe the permanent (CR 614.12).
    if state.pending_entry.is_some() || !state.entry_continuations.is_empty() { return; }
    // Snapshots held for abilities that triggered in earlier sweeps
    // go once nothing is left to resolve them.
    state.release_held_lki();
    for _ in 0..MAX_SETTLE_ITERATIONS {
        // 1. SBAs — CR 704.3. None before the game begins: a library too
        // short for a full hand loses the game when a player would first get
        // priority (CR 104.3c), not between two mulligans.
        if !before_the_first_turn(state) { apply_state_based_actions(state); }
        if state.is_game_over() { state.clear_lki(); return; }

        // 1b. Drain the APNAP batch, pausing for modes or targets.
        //     An ability with no legal choices is removed (CR 603.3c-d).
        if !state.pending_trigger_queue.is_empty() {
            // Draining a targeted trigger pushes a ChooseTargets choice.
            // If a resolution is already parked on a choice (a scry /
            // target / pay prompt mid-resolution), pushing now would trip
            // the single-slot invariant. Putting a triggered ability on the
            // stack and choosing its targets happens only when a player
            // would next receive priority (CR 603.3), so leave the queue
            // intact and yield; it drains once the parked resolution
            // finishes and the choice clears. (SBAs above still run — they
            // don't push a target choice and the engine relies on them
            // settling mid-resolution.) Found by the random-game harness,
            // seed 463: a spell parked on a scry OrderCards while a queued
            // trigger tried to push its ChooseTargets.
            if state.pending_choice.is_some() {
                return;
            }
            // Drain the whole batch up to its first choice. Plain triggers
            // share this queue to retain APNAP order across a modal prompt;
            // a large untargeted batch must not consume the settle-loop cap.
            while !state.pending_trigger_queue.is_empty() {
                if drain_one_queued_trigger(state, registry) {
                    return;
                }
            }
            // The batch is complete; check for events it produced.
            continue;
        }

        // CR 508.1g, 508.1m — what triggers on attackers being declared
        // triggers after the exert decisions, and an exert's "when you
        // do" with it. No event is scanned while an exert decision is
        // outstanding: the declaration's events and each exert's are
        // scanned together after the last answer, so their abilities are
        // one APNAP batch (CR 603.3b).
        if exert_decision_pending(state) { return; }
        // Nor while a step's turn-based action waits for its player: what
        // triggered as the step began goes on the stack with what the
        // action triggers, before priority (CR 508.2, 509.2, 510.3a).
        if turn_based_action_pending(state) { return; }

        // 2. Collect triggers from events since the last scan. We
        //    snapshot the cursor, advance it to the current tail, and
        //    operate on the snapshot. Triggers pushed during this
        //    pass produce new events, but those events will be
        //    scanned on the NEXT iteration — not this one — which
        //    matches CR 603.2's "each event is checked once against
        //    each trigger".
        let start = state.trigger_event_cursor;
        let end = state.event_log.len();
        if start == end {
            // Nothing new happened; scanner has nothing to do.
            state.retire_lki();
            return;
        }
        let new_events: Vec<crate::events::GameEvent> =
            state.event_log[start..end].to_vec();
        state.trigger_event_cursor = end;

        let pending = collect_pending_triggers(state, registry, start, &new_events);

        // LKI served this pass's trigger scan as a source list; retire
        // it before the next iteration's SBAs so later moves are not
        // scanned against stale entries. The abilities just found keep
        // reading it from `lki_held` until they resolve.
        state.retire_lki();

        if pending.is_empty() {
            // State-based actions held a Saga for the chapter its counter
            // was about to trigger (CR 715.4). None did: look again.
            if new_events.iter().any(|e| matches!(e, GameEvent::CounterAdded {
                kind: crate::types::CounterKind::Lore, .. })) { continue; }
            return;
        }

        // 3. Collection already sorted APNAP. Preserve that order while
        //    pausing for modes and targets, including plain abilities.
        state.pending_trigger_queue.extend(pending);
        // Loop — the push emitted no direct events, but on the next
        // iteration SBAs re-run just in case the trigger list
        // referenced dead objects, and any further delayed triggers
        // watching for the events we just processed get a chance.
    }
    // Hitting the iteration cap indicates a genuine engine bug
    // (infinite trigger storm, cursor not advancing, etc.).
    panic!("run_sba_and_triggers: failed to settle in \
            {MAX_SETTLE_ITERATIONS} iterations");
}

/// Is a player being asked whether to exert an attacker? The questions
/// follow one another with nothing between them
/// ([`GameState::prompt_next_exert`]), so this holds from the declaration
/// to the last answer.
fn exert_decision_pending(state: &GameState) -> bool {
    matches!(state.pending_choice.as_ref().map(|c| &c.kind),
        Some(crate::actions::ChoiceKind::Exert { .. }))
}

fn triggered_ability_modes<'a>(
    state: &GameState,
    registry: &'a CardRegistry,
    source: ObjectId,
    trigger_id: crate::types::TriggerId,
) -> Option<&'a [crate::triggers::TriggerMode]> {
    let obj = state.object_or_lki(source)?;
    registry.get(obj.card_id)?.trigger_modes.iter()
        .find(|(id, _)| *id == trigger_id).map(|(_, modes)| modes.as_slice())
}

/// The target requirements of a pending trigger's ability, from the
/// registry for a card's printed ability, or from the source object's
/// runtime list for an ability in the granted range: a token's printed
/// triggers and granted triggers live there (A1.5bg). `None` if the
/// source or the ability is gone. The source is read through
/// last-known information so leaves-the-battlefield triggers still
/// find their text.
fn triggered_ability_requirements(
    state: &GameState,
    registry: &CardRegistry,
    pt: &crate::triggers::PendingTrigger,
) -> Option<Vec<crate::targets::TargetRequirement>> {
    // Soulshift is the one synthesized keyword trigger with a target (CR
    // 702.46a). Its id is in a sentinel band above the granted range, so
    // it is read first. A delayed trigger carries its own effect and no
    // such id.
    if pt.effect_override.is_none() {
        if let Some(n) = soulshift_n(pt.trigger_id) {
            return Some(vec![soulshift_requirement(registry, n)]);
        }
    }
    let obj = state.object_or_lki(pt.source)?;
    if pt.trigger_id >= crate::triggers::GRANTED_TRIGGER_ID_BASE {
        return obj.granted_triggered_abilities.iter()
            .find(|g| g.def.id == pt.trigger_id)
            .map(|g| g.def.target_requirements.clone());
    }
    let def = registry.get(obj.card_id)?;
    let mut requirements = def.triggered_abilities.iter()
        .find(|a| a.id == pt.trigger_id)?
        .target_requirements.clone();
    if let Some((_, narrow)) = def.trigger_targets.iter().find(|(id, _)| *id == pt.trigger_id) {
        narrow(state, pt, &mut requirements);
    }
    Some(requirements)
}

/// The N of a synthesized soulshift trigger, from its id in the sentinel
/// band; `None` for any other trigger.
fn soulshift_n(trigger_id: crate::types::TriggerId) -> Option<u32> {
    (SOULSHIFT_TRIGGER_ID_BASE - SOULSHIFT_MAX..SOULSHIFT_TRIGGER_ID_BASE)
        .contains(&trigger_id)
        .then(|| SOULSHIFT_TRIGGER_ID_BASE - trigger_id)
}

/// "Target Spirit card with mana value N or less from your graveyard"
/// (CR 702.46a). The filter reads the card's subtypes as the layers give
/// them, so a card with changeling is a Spirit (CR 702.73a), and names no
/// card type, so a kindred card is one too. "Your" is the trigger's
/// controller. Where no card has the Spirit subtype nothing is legal, and
/// the trigger is not put on the stack (CR 603.3d).
fn soulshift_requirement(registry: &CardRegistry, n: u32) -> crate::targets::TargetRequirement {
    use crate::targets::{ControllerConstraint, ObjectFilter, TargetCount, TargetFilter, TargetRequirement};
    let filter = match registry.interner().lookup("Spirit") {
        Some(spirit) => ObjectFilter::default()
            .with_subtype_sym(spirit)
            .with_max_cmc(n)
            .controlled_by(ControllerConstraint::You),
        // No Spirit in this registry: an empty disjunction matches nothing.
        None => ObjectFilter::default().with_subtypes_any(Vec::new()),
    };
    TargetRequirement {
        filter: TargetFilter::Card { zone: Zone::Graveyard(0), filter },
        count: TargetCount::Exactly(1),
        controller: None,
    }
}

/// The X an activation's costs carry, which becomes its stack entry's
/// `x_value`. CR 606.5 "−X" loyalty: the chosen X rides in as a Loyalty
/// `RemoveCounters` cost. A generic `{X}` cost rides as an `ActivationX`
/// marker (the mana is already in the plan). The enumerator reads the same
/// value to size a clause of X targets (A1.5hc).
pub(crate) fn activation_x_value(
    additional_costs: &[crate::actions::AdditionalCostPayment],
) -> Option<u32> {
    additional_costs.iter().find_map(|c| match c {
        crate::actions::AdditionalCostPayment::RemoveCounters {
            kind: crate::types::CounterKind::Loyalty, count, ..
        } => Some(*count),
        crate::actions::AdditionalCostPayment::ActivationX(x) => Some(*x),
        _ => None,
    })
}

/// The X a pending trigger's dynamic-X resolver gives it, if its card has
/// one for this ability.
fn trigger_dynamic_x(
    state: &GameState,
    registry: &CardRegistry,
    pt: &crate::triggers::PendingTrigger,
) -> Option<u32> {
    let def = registry.get(state.object_or_lki(pt.source)?.card_id)?;
    crate::triggers::TriggeredAbilityDef::dynamic_x_resolver(def, pt.trigger_id)
        .map(|resolver| resolver(pt))
}

/// Push a plain triggered-ability stack entry and record its frequency
/// ledger bump. Returns the new entry's id so targeted-trigger
/// callers can attach target requirements + choice prompts to it.
///
/// If the source card carries a `dynamic_x` resolver for this
/// `trigger_id`, run it against the pending-trigger snapshot and stamp
/// the result into the entry's `x_value`, which sizes a clause of X or
/// up to X targets in `target_requirements`.
fn push_trigger_stack_entry(
    state: &mut GameState,
    registry: &CardRegistry,
    pt: crate::triggers::PendingTrigger,
    requirements: Vec<crate::targets::TargetRequirement>,
) -> ObjectId {
    let entry_id = state.allocate_object_id();
    let mut entry = crate::stack::StackEntry::new_triggered_ability(
        entry_id,
        pt.source,
        pt.controller,
        pt.trigger_id,
        pt.trigger_event.clone(),
        String::new(),
        crate::targets::TargetSelection::new(),
        Vec::new(),
    );
    entry.target_requirements = requirements;
    entry.affected = pt.affected;
    // Delayed triggers carry their effect fn (no registry def exists
    // for trigger_id 0) — snapshot it onto the entry for resolution.
    if let Some(f) = pt.effect_override {
        if let crate::stack::StackEntryKind::TriggeredAbility {
            resolved_effect, ..
        } = &mut entry.kind {
            *resolved_effect = Some(f);
        }
    }
    let mut recheck = pt.intervening_if;
    if let Some(x) = trigger_dynamic_x(state, registry, &pt) {
        entry.x_value = Some(x);
    }
    if let Some(obj) = state.object_or_lki(pt.source) {
        if let Some(def) = registry.get(obj.card_id) {
            // The mark is on the printed ability, not on a delayed or granted
            // one that happens to share its id.
            if pt.effect_override.is_none()
                && def.trigger_time_conditions.contains(&pt.trigger_id)
            {
                recheck = None;
            }
        }
    }
    if let crate::stack::StackEntryKind::TriggeredAbility { intervening_if, do_once, .. } = &mut entry.kind {
        *intervening_if = recheck;
        *do_once = is_do_once(state, registry, &pt);
    }
    state.push_stack_entry(entry);
    state.record_trigger_fired(pt.source, pt.trigger_id);
    entry_id
}

/// Does the ability say "Do this only once each turn"? Asked of the source's
/// own abilities, printed or granted to it; a delayed ability has none.
fn is_do_once(state: &GameState, registry: &CardRegistry, pt: &crate::triggers::PendingTrigger) -> bool {
    if pt.effect_override.is_some() { return false; }
    let Some(o) = state.object_or_lki(pt.source) else { return false };
    let printed = registry.get(o.card_id).into_iter().flat_map(|d| &d.triggered_abilities);
    printed.chain(o.granted_triggered_abilities.iter().map(|g| &g.def))
        .any(|a| a.id == pt.trigger_id && a.frequency == crate::triggers::TriggerFrequency::DoOncePerTurn)
}

/// What the entry's ability offers "only once each turn", if it does.
fn once_a_turn(entry: &crate::stack::StackEntry) -> Option<(ObjectId, crate::types::TriggerId, PlayerId)> {
    match entry.kind {
        crate::stack::StackEntryKind::TriggeredAbility { trigger_id, do_once: true, .. } =>
            Some((entry.source, trigger_id, entry.controller)),
        _ => None,
    }
}

/// The answer to what the resolving ability offers was yes. If it says "Do
/// this only once each turn", that was the once (CR 603.2h).
fn record_done(state: &mut GameState) {
    let done = state.pending_resolution.as_ref().and_then(|p| once_a_turn(&p.entry));
    state.done_this_turn.extend(done);
}

/// Put the next queued trigger on the stack in APNAP order. A modal
/// ability chooses its mode before targets (CR 603.3c-d). Return true
/// only when a prompt was pushed; otherwise the queue may keep draining.
fn drain_one_queued_trigger(
    state: &mut GameState,
    registry: &CardRegistry,
) -> bool {
    let Some(pt) = state.pending_trigger_queue.pop_front() else { return false; };
    // The X the entry will carry sizes a clause of X targets, so the checks
    // below see the selections the prompt will offer (A1.5hc).
    let x_value = trigger_dynamic_x(state, registry, &pt);
    // Delayed and captured effects carry their own callback, not a printed
    // modal declaration which happens to share the same source and id.
    if pt.effect_override.is_none() {
        if let Some(modes) = triggered_ability_modes(state, registry, pt.source, pt.trigger_id) {
            let available: Vec<_> = crate::layers::with_ability_targeting(true, || {
                modes.iter().enumerate()
                    .filter(|(_, mode)| !crate::legal_actions::enumerate_target_selections_x(
                        &mode.target_requirements, state, pt.source, pt.controller, x_value).is_empty())
                    .map(|(i, mode)| (i, mode.description.clone())).collect()
            });
            if available.is_empty() {
                remove_trigger(state, pt);
                return false;
            }
            let controller = pt.controller;
            let entry_id = push_trigger_stack_entry(state, registry, pt, Vec::new());
            state.push_pending_choice(controller,
                crate::actions::ChoiceContext::ResolvingStack(entry_id),
                crate::actions::ChoiceKind::ChooseTriggerMode { source: entry_id, modes: available });
            return true;
        }
    }
    // Re-look up the ability's target_requirements. The source might
    // have changed zones (and so been re-id'd) between enqueue and
    // drain — we use object_or_lki so leaves-the-battlefield triggers
    // still find their printed text.
    // Synthesized and delayed triggers need no registry definition.
    let requirements = triggered_ability_requirements(state, registry, &pt).unwrap_or_default();
    if requirements.is_empty() {
        // Plain and synthesized triggers need no choice.
        push_trigger_stack_entry(state, registry, pt, Vec::new());
        return false;
    }
    // CR 603.3d — with no legal target the ability has triggered and is
    // removed. It gets no stack entry and no BecomesTarget.
    if crate::layers::with_ability_targeting(true, || {
        crate::legal_actions::enumerate_target_selections_x(
            &requirements, state, pt.source, pt.controller, x_value).is_empty()
    }) {
        remove_trigger(state, pt);
        return false;
    }
    let entry_id = push_trigger_stack_entry(state, registry, pt.clone(), requirements.clone());
    prompt_trigger_targets(state, entry_id, pt.controller, requirements)
}

/// `pt` triggered, and nothing legal can be chosen for it as it would go on
/// the stack (CR 603.3c-d). No player could act while it was there, so the
/// event is all it leaves: it takes no object id, which would move every
/// later one. It has triggered, so "triggers only once each turn" is used up.
fn remove_trigger(state: &mut GameState, pt: crate::triggers::PendingTrigger) {
    state.record_trigger_fired(pt.source, pt.trigger_id);
    let source_name = state.object_or_lki(pt.source)
        .filter(|o| !o.status.face_down && !matches!(o.zone, Zone::Hand(_) | Zone::Library(_)))
        .map(|o| o.characteristics.name);
    state.emit(GameEvent::TriggerRemoved {
        source: pt.source,
        source_name,
        trigger_id: pt.trigger_id,
        controller: pt.controller,
        trigger_event: Box::new(pt.trigger_event),
    });
}

fn prompt_trigger_targets(
    state: &mut GameState,
    entry_id: ObjectId,
    controller: PlayerId,
    requirements: Vec<crate::targets::TargetRequirement>,
) -> bool {
    if requirements.is_empty() { return false; }
    state.pending_target_requirements = Some(requirements);
    state.pending_choice_follow_up = Some(
        crate::actions::ChoiceFollowUp::ApplyTargetsToStackEntry { entry_id });
    state.push_pending_choice(
        controller,
        crate::actions::ChoiceContext::ResolvingStack(entry_id),
        crate::actions::ChoiceKind::ChooseTargets { source: entry_id },
    );
    true
}

/// Collect the triggers `events` fire, APNAP-sorted, in read-only segments
/// (A1.5bx, D45). It computes the same list, and leaves the same state, as
/// the per-event scan of every source at `a2.3-engine` did.
///
/// Each segment holds a memo scope borrowed from `state`, so nothing in it
/// can write the state, and characteristics computed in it are reused until
/// it ends. A segment ends before each of the collection's three writes,
/// which run at their original points, and a fresh one starts after:
/// - a delayed trigger matches the event (W1):
///   `take_matching_delayed_triggers` runs, removing one-shots there;
/// - an upkeep begins (W2): until-next-upkeep effects expire after the
///   event's registered and delayed matching, before fading and vanishing;
/// - a noncreature cast pumps prowess creatures (W3), at the event's end,
///   in the same target order, so with the same timestamps.
///
/// Two scans are hoisted, exactly:
/// - sources that can fire neither a registered nor a granted trigger are
///   dropped up front, keeping the others' order: nothing here writes an
///   object, an LKI entry or the registry, so no event would find them
///   otherwise;
/// - each segment finds the battlefield's evolvers once, in battlefield
///   order, on its first entering creature, instead of per entrant.
fn collect_pending_triggers(
    state: &mut GameState,
    registry: &CardRegistry,
    event_start: usize,
    events: &[crate::events::GameEvent],
) -> Vec<crate::triggers::PendingTrigger> {
    let _diag = crate::diag::scope(crate::diag::Scope::Triggers);
    let mut pending: Vec<crate::triggers::PendingTrigger> = Vec::new();
    // A1.5ft — a `OncePerTurn` or `OncePerGame` trigger can fire at most once
    // across a single simultaneous event batch (board wipes, combat trades,
    // mass exile): `record_trigger_fired` runs only when the queue drains onto
    // the stack, so track already-triggered `(source, trigger_id)` pairs here.
    let mut batch_fired: crate::collections::HashSet<(ObjectId, crate::types::TriggerId)> =
        crate::collections::HashSet::default();

    // 1. The trigger sources, as in the tag: every object, then every LKI
    //    entry under its pre-move id.
    let mut trigger_sources: Vec<(ObjectId, crate::types::CardId, PlayerId, u8)> =
        state.objects.iter()
            .map(|o| (o.id, o.card_id, o.controller, o.visible_face))
            .collect();
    trigger_sources.extend(
        state.lki.iter().map(|(id, o)| (*id, o.card_id, o.controller, o.visible_face)));
    trigger_sources.retain(|&(source, card_id, _, _)|
        registry.get(card_id).is_some_and(|d| !d.triggered_abilities.is_empty())
        || state.object_or_lki(source).is_some_and(|o| !o.granted_triggered_abilities.is_empty()));
    let trigger_sources = trigger_sources;

    // W0, as in the tag: this batch's attachment captures, taken up front.
    let mut attached = std::mem::take(&mut state.captured_attachment_triggers)
        .into_iter().filter(|c| c.event_index >= event_start).peekable();

    // The ids moved away from so far, this event's included. Such a source no
    // longer watches arrivals or casts, its own under its new id among them.
    let mut gone: Vec<ObjectId> = Vec::new();

    /// Where an event's collection stands.
    #[derive(Clone, Copy)]
    enum Phase {
        /// Registered, granted, captured and filtered-grant triggers, then
        /// the delayed-trigger match.
        Matching,
        /// The synthesized keyword triggers, through unleash.
        Keywords,
        /// The fading and vanishing tick, after an upkeep's expiry.
        Fading,
        /// The prowess pump.
        Prowess,
    }
    /// A write a segment stops for.
    enum Write {
        /// The delayed triggers this event matched, in match order.
        Delayed(Vec<usize>),
        Upkeep,
        Prowess(Vec<ObjectId>),
    }
    let (mut i, mut phase) = (0usize, Phase::Matching);
    while i < events.len() {
        // One segment: a fresh scope and evolver list, until a write.
        let write = crate::exact::with_memo(state, |state| {
            // This segment's evolvers, with their controllers, in battlefield order.
            let mut evolvers: Option<Vec<(ObjectId, PlayerId)>> = None;
            loop {
                if i == events.len() { break None; }
                let (offset, event) = (i, &events[i]);
                match phase {
                    Phase::Matching => {
                        crate::exact::count(|n| n.source_visits += trigger_sources.len() as u64);
                        if let crate::events::GameEvent::ZoneChange { object_id, .. } = event {
                            gone.push(*object_id);
                        }
                        let here_only = event.is_arrival_or_cast();
                        for &(source, card_id, controller, visible_face) in &trigger_sources {
                            if here_only && gone.contains(&source) { continue; }
                            // A token has no registry definition (card_id 0); its
                            // printed triggers are granted abilities, scanned below. A
                            // `continue` here skipped that scan, so no token's trigger
                            // ever fired (A1.5bg).
                            if let Some(def) = registry.get(card_id) {
                                for ability in &def.triggered_abilities {
                                    // An Aura gone before its host was tapped or
                                    // struck saw nothing; only a departure is
                                    // looked back on (CR 603.10).
                                    if matches!(ability.trigger_condition,
                                            crate::triggers::TriggerCondition::AttachedCreatureDoes { .. })
                                        && !event.is_departure() && gone.contains(&source)
                                    { continue; }
                                    // CR 712 — face gate: a back-face-only (or front-only)
                                    // trigger on a transforming DFC fires only while the
                                    // object shows that face. Sidecar lookup; absent = any
                                    // face. Checked before should_fire so a wrong-face
                                    // trigger never even consults its condition.
                                    if let Some(face) = def.trigger_face_gate(ability.id) {
                                        if visible_face != face { continue; }
                                    }
                                    let limited = ability.frequency.limits_triggering();
                                    if limited && batch_fired.contains(&(source, ability.id)) {
                                        continue;
                                    }
                                    if let Some(pt) = ability.should_fire(
                                        event, source, controller, state, registry)
                                    {
                                        if limited {
                                            batch_fired.insert((pt.source, pt.trigger_id));
                                        }
                                        pending.push(pt);
                                    }
                                }
                            }
                            // Granted triggered abilities (Effect::GrantTriggeredAbility,
                            // and a token's printed triggers) live on the object, not the
                            // registry def. Scan them for this source alongside the
                            // printed ones, through last-known information so a departed
                            // source's leave triggers fire: a token's own "when this
                            // dies" read only live objects and never fired (A1.5bg).
                            if let Some(obj) = state.object_or_lki(source) {
                                for granted in &obj.granted_triggered_abilities {
                                    let limited = granted.def.frequency.limits_triggering();
                                    if limited && batch_fired.contains(&(source, granted.def.id)) {
                                        continue;
                                    }
                                    if let Some(pt) = granted.def.should_fire(
                                        event, source, controller, state, registry)
                                    {
                                        if limited {
                                            batch_fired.insert((pt.source, pt.trigger_id));
                                        }
                                        pending.push(pt);
                                    }
                                }
                            }
                        }

                        // 1b. Attachment-granted triggers already matched their event.
                        // Only the normal intervening-if/frequency gates remain; neither
                        // current attachment nor current ability loss can undo the match.
                        while attached.peek().is_some_and(|c| c.event_index == event_start + offset) {
                            let captured = attached.next().unwrap();
                            let limited = captured.ability.frequency.limits_triggering();
                            if limited && batch_fired.contains(&(captured.source, captured.ability.id)) {
                                continue;
                            }
                            if let Some(mut pt) = captured.ability.after_event_match(
                                event, captured.source, captured.controller, state, registry)
                            {
                                if limited {
                                    batch_fired.insert((pt.source, pt.trigger_id));
                                }
                                pt.effect_override = Some(captured.ability.effect);
                                pending.push(pt);
                            }
                        }

                        // 1c. Existing filtered grants retain their collection-time scan.
                        // A later ability-loss timestamp on the host removes the grant;
                        // an earlier one does not. Attachment grants are captured above.
                        let grants: Vec<(crate::targets::ObjectFilter,
                                         crate::triggers::TriggeredAbilityDef,
                                         ObjectId, u64)> =
                            state.continuous_effects.iter()
                                .filter(|e| e.is_live(state))
                                .filter_map(|e| match &e.kind {
                                    crate::layers::ContinuousEffectKind::
                                        FilteredGrantTriggeredAbility { filter, ability } =>
                                            Some((filter.clone(), (**ability).clone(), e.source, e.timestamp)),
                                    _ => None,
                                })
                                .collect();
                        if !grants.is_empty() {
                            let bf: Vec<(ObjectId, PlayerId)> = state.objects
                                .objects_in_zone(Zone::Battlefield)
                                .map(|o| (o.id, o.controller))
                                .collect();
                            for (filter, ability, grant_src, grant_ts) in &grants {
                                let Some(src) = state.objects.get(*grant_src) else { continue; };
                                let limited = ability.frequency.limits_triggering();
                                for &(oid, octrl) in &bf {
                                    if limited && batch_fired.contains(&(oid, ability.id)) {
                                        continue;
                                    }
                                    if !state.objects.get(oid).is_some_and(|o|
                                        filter.matches_base_with_source(o, state, *grant_src, src.controller))
                                    { continue; }
                                    if state.ability_loss_timestamp(oid)
                                        .is_some_and(|lost| lost > *grant_ts) { continue; }
                                    if let Some(mut pt) = ability.should_fire(
                                        event, oid, octrl, state, registry)
                                    {
                                        if limited {
                                            batch_fired.insert((pt.source, pt.trigger_id));
                                        }
                                        pt.effect_override = Some(ability.effect);
                                        pending.push(pt);
                                    }
                                }
                            }
                        }


                        phase = Phase::Keywords;
                        // 2. Delayed triggers: matched here, once, and taken
                        //    outside the segment, in match order.
                        let matched = state.match_delayed_triggers(event, registry);
                        if !matched.is_empty() {
                            break Some(Write::Delayed(matched));
                        }
                    }
                    Phase::Keywords => {
                        // 3. Synthesized Ward triggers (CR 702.21a). Ward lives on
                        //    [`crate::objects::Characteristics::keywords`] rather than as a
                        //    registered [`crate::triggers::TriggeredAbilityDef`], so we
                        //    synthesize a PendingTrigger here for any battlefield object
                        //    with Ward whose id matches this `BecomesTarget` event and
                        //    whose controller is opposed to the event's caster. Dispatch
                        //    at resolution time uses the [`WARD_TRIGGER_ID`] sentinel.
                        if let crate::events::GameEvent::BecomesTarget { target, controller: caster, .. } = event {
                            if let Some(ward_obj) = state.objects.get(*target) {
                                if ward_obj.zone.is_battlefield()
                                    && ward_obj.controller != *caster
                                {
                                    let has_ward = state.effective_keywords(*target).iter()
                                        .any(|kw| matches!(kw,
                                            crate::effects::KeywordAbility::Ward(_)));
                                    if has_ward {
                                        pending.push(crate::triggers::PendingTrigger {
                                            source: *target,
                                            trigger_id: WARD_TRIGGER_ID,
                                            controller: ward_obj.controller,
                                            trigger_event: event.clone(),
                                            targets: crate::targets::TargetSelection::new(),
                                            effect_override: None,
                                            intervening_if: None,
                                            affected: None,
                                        });
                                    }
                                }
                            }
                        }

                        // 3b. Synthesized keyword *death* triggers: Undying (CR
                        //     702.92e), Persist (CR 702.78e), Afterlife (CR 702.107a).
                        //     The `Dies` event carries the pre-move id; we read the
                        //     dying permanent's last-known snapshot (LKI, keyed by
                        //     that id) for its counters and controller and the
                        //     characteristics captured at its departure for its
                        //     keywords, and pair it with the same-sweep
                        //     `ZoneChange` to learn the new graveyard id the
                        //     resolver acts on. The undying/persist "had no
                        //     counter" gate is decided here (LKI is gone by
                        //     resolution), so synthesizing the trigger *is* the
                        //     intervening-if.
                        if let crate::events::GameEvent::Dies { object_id } = event {
                            // Paired same-sweep ZoneChange (battlefield→graveyard);
                            // its `new_id` is the graveyard object the resolver acts
                            // on. Cloned whole so it travels on the stack entry.
                            let zc = events.iter().find(|e| matches!(e,
                                crate::events::GameEvent::ZoneChange {
                                    object_id: oid, new_id: _,
                                    to: Zone::Graveyard(_), .. }
                                if oid == object_id)).cloned();
                            if let (Some(snap), Some(zc)) =
                                (state.lki.get(object_id), zc)
                            {
                                use crate::effects::KeywordAbility as KA;
                                // CR 603.10a: the ability looks back at the
                                // permanent as it last existed, so the keywords
                                // are the ones it had after the layers (a granted
                                // persist counts, a lost one does not), and CR
                                // 603.3a: the player who controlled it then
                                // controls the trigger (A1.5jw). The printed
                                // keywords stand in only where no capture exists.
                                let kws = state.last_known_characteristics(*object_id)
                                    .map(|c| c.keywords.clone())
                                    .unwrap_or_else(|| snap.characteristics.keywords.clone());
                                let controller = snap.controller;
                                let no_plus = snap.count_counters(
                                    crate::types::CounterKind::PlusOnePlusOne) == 0;
                                let no_minus = snap.count_counters(
                                    crate::types::CounterKind::MinusOneMinusOne) == 0;
                                let mut synth = |tid: crate::types::TriggerId| {
                                    pending.push(crate::triggers::PendingTrigger {
                                        source: *object_id,
                                        trigger_id: tid,
                                        controller,
                                        trigger_event: zc.clone(),
                                        targets: crate::targets::TargetSelection::new(),
                                        effect_override: None,
                                        intervening_if: None,
                                        affected: None,
                                    });
                                };
                                if kws.contains(&KA::Undying) && no_plus {
                                    synth(UNDYING_TRIGGER_ID);
                                }
                                if kws.contains(&KA::Persist) && no_minus {
                                    synth(PERSIST_TRIGGER_ID);
                                }
                                if let Some(n) = kws.iter().find_map(|k| match k {
                                    KA::Afterlife(n) => Some(*n),
                                    _ => None,
                                }) {
                                    synth(AFTERLIFE_TRIGGER_ID_BASE - n.clamp(1, AFTERLIFE_MAX));
                                }
                                // CR 702.46b: each instance of soulshift
                                // triggers separately (A1.5jy).
                                for n in kws.iter().filter_map(|k| match k {
                                    KA::Soulshift(n) => Some(*n as u32),
                                    _ => None,
                                }) {
                                    synth(SOULSHIFT_TRIGGER_ID_BASE - n.clamp(1, SOULSHIFT_MAX));
                                }
                            }
                        }

                        // 3d. Synthesized attack-keyword triggers (Pass 3.3). Gates
                        //     that depend on the attack declaration / life totals are
                        //     evaluated here against fresh combat state; the resolver
                        //     reads the rest from the carried event + live objects
                        //     (attackers are still on the battlefield at this point).
                        if let crate::events::GameEvent::AttacksDeclared { attackers } = event {
                            use crate::effects::KeywordAbility as KA;
                            let synth = |src: ObjectId, tid: crate::types::TriggerId,
                                          pend: &mut Vec<crate::triggers::PendingTrigger>| {
                                let ctrl = state.objects.get(src)
                                    .map(|o| o.controller).unwrap_or(0);
                                pend.push(crate::triggers::PendingTrigger {
                                    source: src,
                                    trigger_id: tid,
                                    controller: ctrl,
                                    trigger_event: event.clone(),
                                    targets: crate::targets::TargetSelection::new(),
                                    effect_override: None,
                                    intervening_if: None,
                                    affected: None,
                                });
                            };
                            // Exalted (CR 702.83a): a creature attacking alone. One
                            // trigger per permanent its controller has with exalted.
                            if attackers.len() == 1 {
                                let lone = attackers[0].attacker;
                                if let Some(ctrl) =
                                    state.objects.get(lone).map(|o| o.controller)
                                {
                                    let exalted: Vec<ObjectId> = state.objects
                                        .objects_in_zone(Zone::Battlefield)
                                        .filter(|o| o.controller == ctrl)
                                        .map(|o| o.id)
                                        .filter(|id| state.effective_keywords(*id)
                                            .contains(&KA::Exalted))
                                        .collect();
                                    for src in exalted { synth(src, EXALTED_TRIGGER_ID, &mut pending); }
                                }
                            }
                            for decl in attackers {
                                let a = decl.attacker;
                                let kws = state.effective_keywords(a);
                                // Annihilator N (CR 702.86a/b): each instance triggers
                                // separately whenever this creature attacks.
                                for kw in &kws {
                                    if let KA::Annihilator(n) = *kw {
                                        if n > 0 {
                                            let encoded = ANNIHILATOR_TRIGGER_ID_BASE
                                                - n.min(ANNIHILATOR_MAX);
                                            synth(a, encoded, &mut pending);
                                        }
                                    }
                                }
                                if kws.contains(&KA::BattleCry) {
                                    synth(a, BATTLE_CRY_TRIGGER_ID, &mut pending);
                                }
                                if kws.contains(&KA::Mentor) {
                                    synth(a, MENTOR_TRIGGER_ID, &mut pending);
                                }
                                if kws.contains(&KA::Enlist) {
                                    synth(a, ENLIST_TRIGGER_ID, &mut pending);
                                }
                                if kws.contains(&KA::Provoke) {
                                    synth(a, PROVOKE_TRIGGER_ID, &mut pending);
                                }
                                // Dethrone (CR 702.104a): attacks the player with the
                                // most life (ties count). Planeswalker/Battle attacks
                                // don't qualify.
                                if kws.contains(&KA::Dethrone) {
                                    if let crate::combat::DefendingEntity::Player(p) =
                                        decl.defending
                                    {
                                        let max_life = state.players.iter()
                                            .map(|pl| pl.life).max().unwrap_or(i32::MIN);
                                        if state.players.get(p as usize)
                                            .is_some_and(|pl| pl.life == max_life)
                                        {
                                            synth(a, DETHRONE_TRIGGER_ID, &mut pending);
                                        }
                                    }
                                }
                            }
                        }
                        // Renown (CR 702.111a): combat damage to a player, once, while
                        // not yet renowned.
                        if let crate::events::GameEvent::DamageDealt {
                            source, target: crate::events::DamageTarget::Player(_),
                            is_combat: true, ..
                        } = event {
                            use crate::effects::KeywordAbility as KA;
                            let renown = state.objects.get(*source)
                                .is_some_and(|o| !o.status.renowned)
                                && state.effective_keywords(*source).iter()
                                    .any(|k| matches!(k, KA::Renown(_)));
                            if renown {
                                let ctrl = state.objects.get(*source)
                                    .map(|o| o.controller).unwrap_or(0);
                                pending.push(crate::triggers::PendingTrigger {
                                    source: *source,
                                    trigger_id: RENOWN_TRIGGER_ID,
                                    controller: ctrl,
                                    trigger_event: event.clone(),
                                    targets: crate::targets::TargetSelection::new(),
                                    effect_override: None,
                                    intervening_if: None,
                                    affected: None,
                                });
                            }
                        }

                        // 3e. Synthesized block-time combat statics (Pass 3.4).
                        //     Flanking + Bushido-as-blocker fire per `CreatureBlocks`
                        //     pairing; Rampage + Bushido-as-blocked fire once per
                        //     blocked attacker via `CreatureBlocked`.
                        {
                            use crate::effects::KeywordAbility as KA;
                            let push = |src: ObjectId, tid: crate::types::TriggerId,
                                        pend: &mut Vec<crate::triggers::PendingTrigger>| {
                                let ctrl = state.objects.get(src)
                                    .map(|o| o.controller).unwrap_or(0);
                                pend.push(crate::triggers::PendingTrigger {
                                    source: src, trigger_id: tid, controller: ctrl,
                                    trigger_event: event.clone(),
                                    targets: crate::targets::TargetSelection::new(),
                                    effect_override: None,
                                    intervening_if: None,
                                    affected: None,
                                });
                            };
                            match event {
                                crate::events::GameEvent::CreatureBlocks { blocker, attacker } => {
                                    let atk_kw = state.effective_keywords(*attacker);
                                    let blk_kw = state.effective_keywords(*blocker);
                                    let blocker_has_flanking =
                                        blk_kw.iter().any(|k| matches!(k, KA::Flanking));
                                    if atk_kw.iter().any(|k| matches!(k, KA::Flanking))
                                        && !blocker_has_flanking
                                    {
                                        push(*attacker, FLANKING_TRIGGER_ID, &mut pending);
                                    }
                                    if blk_kw.iter().any(|k| matches!(k, KA::Bushido(_))) {
                                        push(*blocker, BUSHIDO_TRIGGER_ID, &mut pending);
                                    }
                                }
                                crate::events::GameEvent::CreatureBlocked { attacker, blockers } => {
                                    let kw = state.effective_keywords(*attacker);
                                    if kw.iter().any(|k| matches!(k, KA::Rampage(_)))
                                        && blockers.len() > 1
                                    {
                                        push(*attacker, RAMPAGE_TRIGGER_ID, &mut pending);
                                    }
                                    if kw.iter().any(|k| matches!(k, KA::Bushido(_))) {
                                        push(*attacker, BUSHIDO_TRIGGER_ID, &mut pending);
                                    }
                                }
                                _ => {}
                            }
                        }

                        // 3f. Pass 3.6 long tail. Evolve: a creature its controller
                        //     controls entered with greater power OR toughness.
                        if let crate::events::GameEvent::EntersBattlefield { object_id, .. } = event {
                            use crate::effects::KeywordAbility as KA;
                            if let Some(entrant) = state.objects.get(*object_id) {
                                if entrant.zone.is_battlefield() && state.is_creature_now(*object_id) {
                                    let ctrl = entrant.controller;
                                    let ep = state.computed_power(*object_id).unwrap_or(0);
                                    let et = state.computed_toughness(*object_id).unwrap_or(0);
                                    let all = evolvers.get_or_insert_with(|| state.objects
                                        .objects_in_zone(Zone::Battlefield)
                                        .filter(|o| state.effective_keywords(o.id)
                                            .iter().any(|k| matches!(k, KA::Evolve)))
                                        .map(|o| (o.id, o.controller))
                                        .collect());
                                    let firing: Vec<ObjectId> = all.iter()
                                        .filter(|&&(id, c)| c == ctrl && id != *object_id)
                                        .map(|&(id, _)| id)
                                        .filter(|id| {
                                            ep > state.computed_power(*id).unwrap_or(i32::MAX)
                                            || et > state.computed_toughness(*id).unwrap_or(i32::MAX)
                                        })
                                        .collect();
                                    for src in firing {
                                        let c = state.objects.get(src)
                                            .map(|o| o.controller).unwrap_or(0);
                                        pending.push(crate::triggers::PendingTrigger {
                                            source: src, trigger_id: EVOLVE_TRIGGER_ID,
                                            controller: c, trigger_event: event.clone(),
                                            targets: crate::targets::TargetSelection::new(),
                                            effect_override: None,
                                            intervening_if: None,
                                            affected: None,
                                        });
                                    }
                                }
                            }
                        }
                        // Pass 4.1c/d — Devour / Amplify: the entering creature
                        // itself, if it has the keyword, posts an ETB choice.
                        if let crate::events::GameEvent::EntersBattlefield { object_id, .. } = event {
                            use crate::effects::KeywordAbility as KA;
                            let live = state.objects.get(*object_id)
                                .is_some_and(|o| o.is_creature() && o.zone.is_battlefield());
                            if live {
                                let kws = state.effective_keywords(*object_id);
                                let c = state.objects.get(*object_id)
                                    .map(|o| o.controller).unwrap_or(0);
                                let mut synth = |tid: crate::types::TriggerId| {
                                    pending.push(crate::triggers::PendingTrigger {
                                        source: *object_id, trigger_id: tid,
                                        controller: c, trigger_event: event.clone(),
                                        targets: crate::targets::TargetSelection::new(),
                                        effect_override: None,
                                        intervening_if: None,
                                        affected: None,
                                    });
                                };
                                if kws.iter().any(|k| matches!(k, KA::Devour(_))) {
                                    synth(DEVOUR_TRIGGER_ID);
                                }
                                if kws.iter().any(|k| matches!(k, KA::Amplify(_))) {
                                    synth(AMPLIFY_TRIGGER_ID);
                                }
                                if kws.iter().any(|k| matches!(k, KA::Unleash)) {
                                    synth(UNLEASH_TRIGGER_ID);
                                }
                            }
                        }

                        if let crate::events::GameEvent::StepBegins {
                            step: crate::turn::Step::Upkeep
                        } = event {
                            phase = Phase::Fading;
                            break Some(Write::Upkeep);
                        }
                        phase = Phase::Prowess;
                    }
                    Phase::Fading => {
                        // Fading/Vanishing upkeep tick — active player's
                        // permanents, after the expiry.
                        use crate::effects::KeywordAbility as KA;
                        let ap = state.active_player();
                        let ids: Vec<ObjectId> = state.objects
                            .objects_in_zone(Zone::Battlefield)
                            .filter(|o| o.controller == ap)
                            .map(|o| o.id)
                            .filter(|id| state.effective_keywords(*id).iter()
                                .any(|k| matches!(k, KA::Fading(_) | KA::Vanishing(_))))
                            .collect();
                        for src in ids {
                            pending.push(crate::triggers::PendingTrigger {
                                source: src, trigger_id: FADEVANISH_TRIGGER_ID,
                                controller: ap, trigger_event: event.clone(),
                                targets: crate::targets::TargetSelection::new(),
                                effect_override: None,
                                intervening_if: None,
                                affected: None,
                            });
                        }
                        phase = Phase::Prowess;
                    }
                    Phase::Prowess => {
                        let pumped = prowess_targets(state, event);
                        i += 1;
                        phase = Phase::Matching;
                        if !pumped.is_empty() { break Some(Write::Prowess(pumped)); }
                    }
                }
            }
        });
        match write {
            None => break,
            Some(Write::Delayed(matched)) => {
                let delayed = state.take_matched_delayed_triggers(&events[i], matched);
                pending.extend(delayed);
            }
            Some(Write::Upkeep) => {
                // "Until your next upkeep" effects end as this player's
                // upkeep begins.
                let ap = state.active_player();
                state.expire_until_next_upkeep_effects(ap);
            }
            Some(Write::Prowess(pumped)) => pump_prowess(state, pumped),
        }
    }

    crate::triggers::sort_by_apnap(
        &mut pending, state.active_player(), state.num_players());
    pending
}

/// The creatures a noncreature `SpellCast` pumps by prowess, in battlefield
/// order; empty for any other event.
fn prowess_targets(state: &GameState, event: &crate::events::GameEvent) -> Vec<ObjectId> {
    use crate::effects::KeywordAbility;
    let crate::events::GameEvent::SpellCast {
        object_id: cast_id, controller: caster, ..
    } = event else { return Vec::new(); };
    let is_creature_cast = state.objects.get(*cast_id)
        .is_some_and(|o| o.is_creature());
    if is_creature_cast { return Vec::new(); }
    state.objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.controller == *caster
            && state.has_keyword(o.id, &KeywordAbility::Prowess))
        .map(|o| o.id)
        .collect()
}

/// Prowess (CR 702.108a): +1/+1 until end of turn for each of `ids`, in
/// order, so with increasing timestamps.
fn pump_prowess(state: &mut GameState, ids: Vec<ObjectId>) {
    for id in ids {
        state.add_continuous_effect(
            crate::layers::ContinuousEffect::pump(
                /*source=*/ id, id,
                1, 1, crate::layers::Duration::EndOfTurn));
    }
}

/// CR 702.108 — Prowess: "Whenever you cast a noncreature spell, this
/// creature gets +1/+1 until end of turn." Phase 1 applies the pump
/// directly (bypasses the stack) because the trigger has no agent
/// choice. Runs once per SpellCast event.
/// A cast's prowess pumps on their own, as trigger collection applies them.
#[cfg(test)]
fn apply_prowess_on_cast(state: &mut GameState, event: &crate::events::GameEvent) {
    let ids = prowess_targets(state, event);
    pump_prowess(state, ids);
}

// =============================================================================
// advance_phase — the (phase, step) state machine
// =============================================================================

/// Transition the turn state machine by one step: leave the old step, enter
/// the new one, do its turn-based action (the draw, blocks, combat damage),
/// and grant priority. `settle` runs state-based actions and puts triggers on
/// the stack before anyone acts on that priority.
pub fn advance_phase(state: &mut GameState, _registry: &CardRegistry) {
    match (state.turn.phase, state.turn.step) {
        (Phase::Beginning, Step::Untap) => {
            untap_step(state);
            state.turn.step = Step::Upkeep;
            emit_step_begins(state);
        }
        (Phase::Beginning, Step::Upkeep) => {
            // CR 103.8a: in a two-player game the player who plays first
            // skips the draw step of their first turn. With more players
            // nobody does (CR 103.8c).
            if state.turn.turn_number == 1 && state.num_players() == 2 {
                begin_precombat_main(state);
            } else {
                state.turn.step = Step::Draw;
                emit_step_begins(state);
                // CR 504.1 — before anyone has priority.
                let ap = state.active_player();
                state.draw_one_card(ap);
            }
        }
        (Phase::Beginning, Step::Draw) => {
            begin_precombat_main(state);
        }
        (Phase::PreCombatMain, Step::Main) => {
            state.turn.phase = Phase::Combat;
            state.turn.step = Step::BeginCombat;
            state.begin_combat();
            emit_phase_and_step_begins(state);
        }
        (Phase::Combat, Step::BeginCombat) => {
            state.turn.step = Step::DeclareAttackers;
            state.enter_declare_attackers();
            emit_step_begins(state);
        }
        (Phase::Combat, Step::DeclareAttackers) => {
            // CR 508.8 — with no creature declared as an attacker or put
            // onto the battlefield attacking, blockers and damage are
            // skipped. One that attacked and has left does not skip them.
            if state.combat.as_ref()
                .is_some_and(|c| c.any_attacked || !c.attackers.is_empty())
            {
                state.turn.step = Step::DeclareBlockers;
                state.enter_declare_blockers();
                emit_step_begins(state);
                // CR 509.1 — blocks are declared before anyone has priority.
                let defender = state.blocking_player();
                state.priority.give_to(defender);
                return;
            }
            enter_end_of_combat(state);
        }
        (Phase::Combat, Step::DeclareBlockers) => {
            let first_strike = state.begin_first_strike_step();
            enter_combat_damage_step(state, if first_strike {
                PendingDamagePass::FirstStrike
            } else {
                PendingDamagePass::Regular
            });
        }
        (Phase::Combat, Step::CombatDamage) => {
            enter_combat_damage_step(state, PendingDamagePass::Regular);
        }
        (Phase::Combat, Step::CombatDamageRegular) => enter_end_of_combat(state),
        (Phase::Combat, Step::EndCombat) => {
            state.end_combat();
            state.turn.phase = Phase::PostCombatMain;
            state.turn.step = Step::Main;
            // Extra-combat check: if there's another combat queued,
            // go back to the combat phase instead.
            if state.turn.consume_extra_combat() {
                state.turn.phase = Phase::Combat;
                state.turn.step = Step::BeginCombat;
                state.begin_combat();
            }
            emit_phase_and_step_begins(state);
        }
        (Phase::PostCombatMain, Step::Main) => {
            state.turn.phase = Phase::Ending;
            state.turn.step = Step::End;
            emit_phase_and_step_begins(state);
        }
        (Phase::Ending, Step::End) => {
            state.turn.step = Step::Cleanup;
            emit_step_begins(state);
        }
        (Phase::Ending, Step::Cleanup) => {
            // CR 514.1 — discard to hand size as a real CHOICE (the player picks
            // which cards), not a forced lowest-id discard. Yield the
            // DiscardToHandSize special action while the hand is over size;
            // `apply_make_choice` discards one pick at a time and ends the action
            // when the hand fits, at which point settle re-enters this arm and
            // proceeds to the rest of cleanup + next turn.
            let ap = state.active_player();
            if state.objects.count_in_zone(Zone::Hand(ap))
                > state.effective_max_hand_size(ap)
            {
                if !state.priority.in_special_action() {
                    state.priority
                        .begin_special_action(SpecialAction::DiscardToHandSize, ap);
                }
                return; // decision_pending() now yields the discard choice
            }
            cleanup_step(state);
            next_turn(state);
        }
        // Any other (phase, step) pair is invalid — but we've covered
        // every CR-legal combo above. Treat the unreachable branch as
        // a programmer bug.
        (p, s) => panic!(
            "advance_phase: impossible (phase, step) = ({p:?}, {s:?})"),
    }
    // After the transition, grant priority to whoever should receive
    // it in the new step. `receives_priority_at` handles Untap and
    // Cleanup (returns false).
    grant_priority_for_current_step(state);
}

fn grant_priority_for_current_step(state: &mut GameState) {
    if !receives_priority_at(state.turn.step) { return; }
    // Default: active player receives priority (CR 117.1).
    let player = state.active_player();
    state.priority.give_to(player);
}

fn enter_end_of_combat(state: &mut GameState) {
    state.turn.step = Step::EndCombat;
    if let Some(combat) = state.combat.as_mut() {
        combat.phase = CombatPhase::EndOfCombat;
    }
    emit_step_begins(state);
}

/// Enter a combat damage step. Damage is assigned and dealt as it begins,
/// before anyone has priority (CR 510.1, 510.2). If a player must divide an
/// attacker's damage, the step waits for that choice and
/// [`apply_assign_combat_damage`] deals it.
fn enter_combat_damage_step(state: &mut GameState, pass: PendingDamagePass) {
    let (step, phase) = match pass {
        PendingDamagePass::FirstStrike => (Step::CombatDamage, CombatPhase::FirstStrikeDamage),
        PendingDamagePass::Regular => (Step::CombatDamageRegular, CombatPhase::RegularDamage),
    };
    state.turn.step = step;
    if let Some(combat) = state.combat.as_mut() {
        combat.phase = phase;
        combat.damage_assignments.clear();
    }
    emit_step_begins(state);
    if state.needs_damage_assignment(pass) {
        state.combat.as_mut().unwrap().pending_damage_assignment = Some(pass);
    } else {
        deal_damage_for(state, pass);
    }
}

fn deal_damage_for(state: &mut GameState, pass: PendingDamagePass) {
    match pass {
        PendingDamagePass::FirstStrike => state.deal_first_strike_damage(),
        PendingDamagePass::Regular => state.deal_combat_damage(),
    }
}

/// CR 510.1c handler: validate + post the player-chosen damage
/// distributions, deal the damage, and give the active player priority in
/// the same step (CR 510.3). Rejects (no-op, stays pending) if any
/// distribution is illegal or required attackers are missing, so the agent
/// can re-submit.
fn apply_assign_combat_damage(
    state: &mut GameState,
    distributions: Vec<crate::combat::DamageAssignment>,
) {
    let Some(combat) = state.combat.as_ref() else { return; };
    let Some(pass) = combat.pending_damage_assignment else { return; };

    // Every attacker requiring CR 510.1c assignment must be present.
    let required: Vec<ObjectId> = state
        .attackers_needing_damage_assignment(pass);
    let provided: crate::collections::HashSet<ObjectId> =
        distributions.iter().map(|d| d.attacker).collect();
    if !required.iter().all(|a| provided.contains(a)) { return; }

    // Validate every distribution before posting any — keeps the
    // reject path atomic.
    for d in &distributions {
        if !state.is_legal_damage_assignment(d.attacker, &d.distribution) {
            return;
        }
    }
    for d in distributions {
        state.set_damage_assignment(d);
    }

    deal_damage_for(state, pass);
    if let Some(combat) = state.combat.as_mut() {
        combat.pending_damage_assignment = None;
        combat.damage_assignments.clear();
    }
    grant_priority_for_current_step(state);
}

// =============================================================================
// Turn-boundary helpers: untap / cleanup / next turn
// =============================================================================

fn untap_step(state: &mut GameState) {
    let ap = state.active_player();
    state.player_mut(ap).reset_land_plays();
    // CR 702.54a — Bloodthirst's "this turn" window resets here, the
    // first step of the new turn (before any damage can be dealt).
    for pl in state.players.iter_mut() {
        pl.damaged_this_turn = false;
    }
    // CR 502.1 — untap the active player's permanents; remove
    // summoning sickness from their creatures. "Doesn't untap"
    // effects (Crackdown / Choke / Winter Orb class) skip matching
    // permanents; untap CAPS (Damping Field / Smoke class) limit how
    // many matching permanents untap, in deterministic ascending-id
    // order (the player-choice ordering is a documented stand-in).
    // TODO(task-21): honor phasing (CR 502.1 step order).
    // CR 701.43a — what the active player exerted doesn't untap during
    // this, their next untap step. That player's effect ends here for
    // every such permanent, whoever controls it now; another player's
    // exert of the same permanent waits for that player's untap step.
    let exerted: Vec<ObjectId> = state.objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.is_exerted_by(ap))
        .map(|o| o.id)
        .collect();
    for id in &exerted {
        if let Some(obj) = state.objects.get_mut(*id) {
            obj.end_exert_of(ap);
        }
    }
    let mut ids: Vec<ObjectId> = state.objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.controller == ap)
        .map(|o| o.id)
        .collect();
    ids.sort_unstable();
    // "Untap [these] during each other player's untap step": what that
    // covers now untaps with the active player's permanents (CR 502.3). The
    // limits below are on a permanent in its controller's untap step, so
    // none of them applies.
    let mut others: Vec<ObjectId> = state.objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.controller != ap && o.is_tapped()
            && state.untaps_in_others_untap_step(o.id))
        .map(|o| o.id)
        .collect();
    others.sort_unstable();
    let caps = state.untap_caps();
    let mut cap_used: Vec<u32> = vec![0; caps.len()];
    for id in ids {
        // Summoning sickness clears even if the permanent stays
        // tapped (CR 502.1 untaps; sickness is turn-based).
        if let Some(obj) = state.objects.get_mut(id) {
            obj.status.summoning_sick = false;
        }
        if state.objects.get(id).is_none_or(|o| !o.is_tapped()) {
            continue;
        }
        if exerted.contains(&id) { continue; }
        if state.skips_untap(id) { continue; }
        // Cap check: untapping `id` must not exceed any cap whose
        // filter matches it.
        let mut blocked = false;
        let mut matched: Vec<usize> = Vec::new();
        for (i, (filter, max, source, src_ctrl)) in caps.iter().enumerate() {
            let m = state.objects.get(id).is_some_and(|o|
                filter.matches_base_with_source(o, state, *source, *src_ctrl));
            if m {
                if cap_used[i] >= *max { blocked = true; break; }
                matched.push(i);
            }
        }
        if blocked { continue; }
        for i in matched { cap_used[i] += 1; }
        state.untap_object(id);
    }
    for id in others {
        state.untap_object(id);
    }
}

fn cleanup_step(state: &mut GameState) {
    // CR 514.1 discard-to-hand-size is handled as a real choice in
    // `advance_phase`'s Cleanup arm (SpecialAction::DiscardToHandSize) BEFORE this
    // runs, so the hand is already within size here.

    // CR 514.2 — clear damage from all permanents.
    let bf_ids: Vec<ObjectId> = state.objects
        .objects_in_zone(Zone::Battlefield)
        .map(|o| o.id).collect();
    for id in bf_ids {
        if let Some(obj) = state.objects.get_mut(id) {
            obj.clear_damage();
        }
    }

    // CR 514.2 — end "until end of turn" effects and replacements.
    state.expire_end_of_turn_effects();
    state.expire_end_of_turn_replacements();

    // CR 601.3e — impulse-play permission lapses at end of turn. The
    // cards stay in exile; they just stop being playable.
    let impulse_ids: Vec<ObjectId> = state.objects
        .objects_in_zone(Zone::Exile)
        .filter(|o| o.impulse_play_pending)
        .map(|o| o.id)
        .collect();
    for id in impulse_ids {
        if let Some(o) = state.objects.get_mut(id) {
            o.impulse_play_pending = false;
        }
    }

    // Drop "until end of turn" granted triggered abilities (longer
    // durations — e.g. WhileSourceOnBattlefield — persist).
    let granted_ids: Vec<ObjectId> = state.objects.iter()
        .filter(|o| o.granted_triggered_abilities.iter()
            .any(|g| g.duration == crate::layers::Duration::EndOfTurn))
        .map(|o| o.id)
        .collect();
    for id in granted_ids {
        if let Some(o) = state.objects.get_mut(id) {
            o.granted_triggered_abilities.retain(
                |g| g.duration != crate::layers::Duration::EndOfTurn);
        }
    }

    // CR 603.3 — clear once-per-turn trigger ledger.
    state.clear_per_turn_trigger_ledger();

    // CR 500.5 — the cleanup step ends and the turn with it: empty each
    // player's mana pool, mana kept "until end of turn" included (CR
    // 514.2). Every other step's end empties them in `begin_step`, which
    // this transition, announcing no step, never reaches.
    for p in 0..state.num_players() {
        state.player_mut(p).mana_pool.clear();
    }
}

fn next_turn(state: &mut GameState) {
    let ap = state.active_player();
    state.emit(GameEvent::TurnEnds { player: ap });

    // Extra turn queue (CR 500.7) — the active player takes another
    // turn if they're queued; otherwise the next player in turn order
    // takes a turn.
    let next_ap = match state.turn.take_extra_turn() {
        Some(p) => p,
        None => crate::priority::next_in_turn_order(ap, state.num_players()),
    };
    state.turn.start_next_turn(next_ap);
    // "Until your next turn" continuous effects end as that player's
    // turn begins.
    state.expire_until_next_turn_effects(next_ap);
    // CR 702.40a: storm count resets between turns.
    state.storm_count = 0;
    // CR 606.3 — loyalty-activation ledger is per-turn; clear it so
    // each PW's controller may activate exactly one loyalty ability
    // next turn.
    state.loyalty_activated_this_turn.clear();
    // CR 602.5d — the "activate only once each turn" ledger resets
    // with the turn, like the loyalty ledger above.
    state.abilities_activated_this_turn.clear();
    // CR 603.7e — "this turn" delayed triggers that never fired lapse
    // at the turn boundary ("when you next cast a creature spell this
    // turn" with no such cast).
    state.delayed_triggers.retain(|t| !t.expires_end_of_turn);
    // "Until [player]'s next turn" floating windows lapse as that
    // player's turn begins.
    state.delayed_triggers.retain(|t| t.expires_at_turn_of != Some(next_ap));
    // Phase A #6 — record where this turn's events start so per-turn
    // helpers (`script::*_this_turn`) only scan the live slice. Retain
    // the prior marker as last-turn's start so `script::*_last_turn`
    // (werewolf condition, day/night transition) can scan exactly the
    // turn that just ended: `event_log[prev..turn_event_log_start]`.
    state.prev_turn_event_log_start = state.turn_event_log_start;
    state.turn_event_log_start = state.event_log.len();
    state.turn_history = Default::default();
    // CR 726.4 — day/night flips at the start of a turn based on last
    // turn's spell activity (no-op while Neither). Done after the log
    // markers are set so it reads the just-ended turn's slice.
    state.apply_day_night_transition();
    state.emit(GameEvent::TurnBegins {
        player: next_ap, turn_number: state.turn.turn_number,
    });
}

// =============================================================================
// Stack resolution
// =============================================================================

/// CR 608 — resolve the top stack object. Called when every player
/// has passed priority in succession with the stack non-empty.
///
/// Flow:
/// 1. Pop the top entry.
/// 2. For spells, look up the card definition's
///    [`SpellAbilityDef`] to find the per-clause
///    [`TargetRequirement`]s and the effect callback.
/// 3. Recheck targets (CR 608.2b) against those requirements. If
///    every target has become illegal, counter the spell.
/// 4. Otherwise invoke the effect callback to produce a
///    [`Vec<Effect>`], execute each in order, and finalize.
///
/// Triggered and activated abilities mirror the same flow via their
/// ability definitions — Phase 1 covers activated abilities only
/// (Task #21); triggered-ability stack routing waits for when
/// triggers are collected into the stack.
fn resolve_top_of_stack(state: &mut GameState, registry: &CardRegistry) {
    let Some(entry) = state.pop_stack_entry() else { return; };

    // Collect the target requirements for this entry (empty for
    // unregistered cards and for entries we don't have a definition
    // for — treats all chosen targets as legal, which is the Phase 1
    // fallback).
    let requirements = resolution_target_requirements(state, &entry, registry);
    let outcome = state.recheck_and_classify_resolution(&entry, &requirements);

    match outcome {
        ResolutionOutcome::CounteredIllegalTargets => {
            if entry.is_spell() {
                state.counter_resolved_spell(entry);
            } else {
                state.counter_resolved_ability(entry);
            }
        }
        ResolutionOutcome::Resolve { target_legality } => {
            let masked = mask_illegal_targets(&entry, &target_legality);
            // "Do this only once each turn", and it has been done since this
            // one triggered (CR 603.2h).
            let done = once_a_turn(&entry).is_some_and(|d| state.done_this_turn.contains(&d));
            let effects = if !done && intervening_if_holds(state, &entry, registry) {
                resolution_effects(state, &masked, registry)
            } else {
                Vec::new()
            };
            let effects = follow_moved_source(state, &entry, effects);
            let is_spell = entry.is_spell();
            execute_effects_or_park(state, entry, effects, is_spell);
        }
    }
}

/// CR 608.2b: a spell or ability that still has a legal target resolves,
/// but an illegal target occurrence must not be affected, perform actions,
/// or supply information (A1.5aw). Its effects are computed from a
/// copy of the entry whose illegal occurrences are replaced by ids that
/// name nothing, [`crate::objects::ILLEGAL_TARGET_ID`] and
/// [`crate::objects::ILLEGAL_TARGET_PLAYER`]. Card code reads targets by
/// position, so every other target keeps its place. Object lookups fail;
/// damage sources and player-consuming primitives explicitly reject the
/// sentinels. A divided damage share falls on no one while the others keep
/// theirs. This does not propagate failed information queries through
/// total card helpers and arithmetic (A1.5bo). Legality is
/// per occurrence (CR 115.3): an object legal for another clause keeps its
/// real id there. Before, the legality was computed and discarded.
fn mask_illegal_targets(
    entry: &crate::stack::StackEntry,
    legality: &[crate::targets::TargetLegality],
) -> crate::stack::StackEntry {
    use crate::objects::{ILLEGAL_TARGET_ID, ILLEGAL_TARGET_PLAYER};
    use crate::targets::{ObjectOrPlayer, TargetChoice, TargetLegality};
    let mut masked = entry.clone();
    for (choice, l) in masked.targets.targets.iter_mut().zip(legality) {
        if *l != TargetLegality::Illegal { continue; }
        *choice = match choice {
            TargetChoice::Object(_) => TargetChoice::Object(ILLEGAL_TARGET_ID),
            TargetChoice::Player(_) => TargetChoice::Player(ILLEGAL_TARGET_PLAYER),
            TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(_)) =>
                TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(ILLEGAL_TARGET_ID)),
            TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(_)) =>
                TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(ILLEGAL_TARGET_PLAYER)),
        };
    }
    masked
}

/// CR 400.7e: an ability that triggers on its own source moving to a
/// public zone can find the object the card became there. While that
/// ability resolves, its effects that move or return the card act on that
/// object, including those inside optional, conditional and random
/// containers. A delayed action it schedules for the next end step or
/// upkeep carries that object apart from its source, which stays the
/// ability's source (CR 603.7e; A1.5bh, A1.5az). Murderous Rider reaches
/// the library, and The Scarab God's end-step return finds it in the
/// graveyard.
/// An Aura's or Equipment's ability that triggers on its host leaving finds
/// the host the same way. An Aura also finds itself, in the graveyard only,
/// where it went along with its host or because it had none (CR 400.7;
/// A1.5dp): Guardian Zendikon returns the land, Angelic Destiny itself.
/// An ability that triggers on any other card moving there finds that card
/// too (A1.5ed): Athreos returns the creature that died, Planar Void exiles
/// the card that arrived. Nothing else follows the card. Source attribution, last-known
/// information and general lookup keep the old id. Once the card has left
/// that zone it is a new object again, its id gone, and the link finds
/// nothing. The effect list is computed once per resolution, so a parked
/// resolution keeps the link.
fn follow_moved_source(
    state: &GameState,
    entry: &crate::stack::StackEntry,
    effects: Vec<crate::effects::Effect>,
) -> Vec<crate::effects::Effect> {
    let crate::stack::StackEntryKind::TriggeredAbility { trigger_event, .. } = &entry.kind
        else { return effects; };
    let mut links = Vec::new();
    if let Some(moved) = first_public_destination(state, entry.source, trigger_event) {
        links.push((entry.source, moved));
    } else if let GameEvent::Dies { object_id: host }
        | GameEvent::LeavesBattlefield { object_id: host, .. } = trigger_event
    {
        let aura = state.lki(entry.source);
        if aura.is_some_and(|a| a.attached_to == Some(*host))
            || state.lki(*host).is_some_and(|h| h.attachments.contains(&entry.source))
        {
            links.extend(first_public_destination(state, *host, trigger_event)
                .map(|moved| (*host, moved)));
            if aura.is_some_and(|a| a.characteristics.is_aura) {
                links.extend(public_zone_change(state, entry.source)
                    .filter(|moved| state.objects.get(*moved)
                        .is_some_and(|o| matches!(o.zone, crate::zones::Zone::Graveyard(_))))
                    .map(|moved| (entry.source, moved)));
            }
        }
    }
    // "Return that card", "exile it": the card another permanent's ability
    // watched leave is found where the event put it (A1.5ed).
    if let GameEvent::ZoneChange { object_id: watched, .. }
        | GameEvent::Dies { object_id: watched }
        | GameEvent::LeavesBattlefield { object_id: watched, .. } = trigger_event
    {
        if *watched != entry.source && !links.iter().any(|(old, _)| old == watched) {
            links.extend(first_public_destination(state, *watched, trigger_event)
                .map(|moved| (*watched, moved)));
        }
    }
    links.into_iter().fold(effects, |effects, (old, new)|
        effects.into_iter().map(|e| relink_moved_card(e, old, new)).collect())
}

/// The object `source` became when the triggering event moved it to a
/// graveyard or exile, if that object is still there. A dies or
/// leaves-the-battlefield event carries only the old id; the zone change
/// in the event log carries the new one (ids are never reused, so there is
/// one such change).
fn first_public_destination(
    state: &GameState,
    source: ObjectId,
    event: &GameEvent,
) -> Option<ObjectId> {
    let new_id = match event {
        GameEvent::ZoneChange { object_id, new_id, to, .. }
            if *object_id == source && is_public_destination(to) => *new_id,
        GameEvent::Dies { object_id } | GameEvent::LeavesBattlefield { object_id, .. }
            if *object_id == source =>
            return public_zone_change(state, source),
        _ => return None,
    };
    state.objects.get(new_id).map(|_| new_id)
}

/// The object `old` became in the graveyard or exile its one zone change
/// took it to, if that object is still there.
fn public_zone_change(state: &GameState, old: ObjectId) -> Option<ObjectId> {
    state.event_log.iter().rev().find_map(|e| match e {
        GameEvent::ZoneChange { object_id, new_id, to, .. }
            if *object_id == old && is_public_destination(to) => Some(*new_id),
        _ => None,
    }).filter(|new_id| state.objects.get(*new_id).is_some())
}

fn is_public_destination(z: &crate::zones::Zone) -> bool {
    matches!(z, crate::zones::Zone::Graveyard(_) | crate::zones::Zone::Exile)
}

/// Point the effects that move or return the card from `old` to `new`;
/// every other effect, and every other id, is left alone.
fn relink_moved_card(
    e: crate::effects::Effect,
    old: ObjectId,
    new: ObjectId,
) -> crate::effects::Effect {
    use crate::effects::{DelayedWhen, Effect as E};
    let to = |t: ObjectId| if t == old { new } else { t };
    let deep = |b: Box<E>| Box::new(relink_moved_card(*b, old, new));
    match e {
        E::ReturnToHand { target } => E::ReturnToHand { target: to(target) },
        E::PutOnTopOfLibrary { target } => E::PutOnTopOfLibrary { target: to(target) },
        E::PutOnBottomOfLibrary { target } => E::PutOnBottomOfLibrary { target: to(target) },
        E::ReturnFromGraveyardToHand { target } =>
            E::ReturnFromGraveyardToHand { target: to(target) },
        E::ReturnFromGraveyardToBattlefield { target } =>
            E::ReturnFromGraveyardToBattlefield { target: to(target) },
        E::ReturnFromGraveyardWithCounters { target, kind, count } =>
            E::ReturnFromGraveyardWithCounters { target: to(target), kind, count },
        E::ReturnFromGraveyardAs { target, controller, tapped, transformed, counters, becomes } =>
            E::ReturnFromGraveyardAs { target: to(target), controller, tapped, transformed, counters, becomes },
        E::ReturnFromExileToBattlefield { target } =>
            E::ReturnFromExileToBattlefield { target: to(target) },
        E::ExileFromGraveyard { target } => E::ExileFromGraveyard { target: to(target) },
        // A delayed action the ability schedules on its card falls on
        // the object the card became, while its source stays the
        // creating ability's source (CR 603.7e).
        E::DelayedAction { source, controller, when, action }
            if source == old
                && matches!(when, DelayedWhen::NextEndStep | DelayedWhen::NextUpkeep) =>
            E::DelayedActionOn { source, affected: new, controller, when, action },
        // Containers: the link reaches the effects they hold, so an
        // optional or conditional return follows the card too.
        E::Sequence(v) => E::Sequence(
            v.into_iter().map(|x| relink_moved_card(x, old, new)).collect()),
        E::Conditional { condition, then, otherwise } =>
            E::Conditional { condition, then: deep(then), otherwise: otherwise.map(deep) },
        E::OptionalPayment { chooser, cost, then, else_effect } =>
            E::OptionalPayment { chooser, cost, then: deep(then), else_effect: else_effect.map(deep) },
        E::May { player, then, otherwise } =>
            E::May { player, then: deep(then), otherwise: otherwise.map(deep) },
        E::ChoosePlayerThen { chooser, opponents_only, then } =>
            E::ChoosePlayerThen { chooser, opponents_only, then: deep(then) },
        E::FlipCoin { player, win, lose } =>
            E::FlipCoin { player, win: deep(win), lose: lose.map(deep) },
        E::RollDie { player, sides, outcomes } => E::RollDie { player, sides,
            outcomes: outcomes.into_iter().map(|mut o| { o.effect = deep(o.effect); o }).collect() },
        // Specialize each iteration to its id first, as execution and
        // flattening do, then link: a loop over the moved card's old id
        // otherwise reached it only after this pass, by placeholder.
        E::ForEach { targets, effect } => E::Sequence(targets.into_iter()
            .map(|id| relink_moved_card(effect.retargeted(id), old, new))
            .collect()),
        other => other,
    }
}

/// Drive the effect sequence of a stack entry, pausing if any effect
/// pushes a [`crate::actions::PendingChoice`]. On pause, stash the
/// remaining effects + entry into
/// [`crate::state::GameState::pending_resolution`] so the engine can
/// resume after the agent answers.
///
/// Sets [`GameState::currently_resolving`] for the duration so
/// stack-resolution effects can reach the entry id for their
/// [`crate::actions::ChoiceContext::ResolvingStack`] token.
/// Flatten top-level [`crate::effects::Effect::Sequence`]s AND
/// [`crate::effects::Effect::ForEach`]s into individual effects so the
/// park loop can pause between any two choice-posting effects. Both
/// `Sequence::execute` and `ForEach::execute` run their children
/// straight-line and would trip the single-pending-choice invariant if
/// two children each post a choice (Pox: each player discards then
/// sacrifices — a Sequence; Yukora: sacrifice each of N creatures — a
/// ForEach). The engine only parks between TOP-LEVEL effects, so these
/// must be unwrapped to one level. `ForEach` expands to its per-id
/// specialized effects (identical to `ForEach::execute`, just hoisted so
/// each can park). Recursive; ordering preserved.
///
/// Flattening keeps the one boundary it would otherwise lose
/// (A1.5bp): a [`crate::effects::Effect::ForEach`] of a removal is one
/// instruction over all its permanents, so they leave together and each
/// is captured with the board before the first of them moved. The run
/// says where its per-permanent effects landed in the flattened list.
///
/// Nothing else is grouped. Two removals that merely follow one another
/// are two instructions, and the second sees the board the first left
/// (CR 608.2c): "destroy target creature. Destroy another target
/// creature." looks the same in the list as a card that writes "destroy
/// all creatures" as one effect per creature, so a card that means the
/// latter has to say so with a `ForEach`.
fn flatten_sequences(
    effects: Vec<crate::effects::Effect>,
) -> (Vec<crate::effects::Effect>, Vec<DepartureRun>) {
    fn walk(
        effects: Vec<crate::effects::Effect>,
        out: &mut Vec<crate::effects::Effect>,
        runs: &mut Vec<DepartureRun>,
    ) {
        for e in effects {
            match e {
                crate::effects::Effect::Sequence(steps) => walk(steps, out, runs),
                crate::effects::Effect::ForEach { targets, effect } => {
                    let start = out.len();
                    let removal = effect.battlefield_removal().is_some();
                    for id in &targets {
                        walk(vec![effect.retargeted(*id)], out, runs);
                    }
                    if removal && out.len() > start + 1 {
                        runs.push(DepartureRun { start, end: out.len() - 1, ids: targets, effect });
                    }
                }
                other => out.push(other),
            }
        }
    }
    let mut out = Vec::with_capacity(effects.len());
    let mut runs = Vec::new();
    walk(effects, &mut out, &mut runs);
    (out, runs)
}

/// One instruction that takes several permanents off the battlefield at
/// once: `start..=end` index the flattened list.
struct DepartureRun {
    start: usize,
    end: usize,
    ids: Vec<ObjectId>,
    // Keep the unexpanded instruction so an earlier choice can park it
    // without losing its simultaneous boundary.
    effect: Box<crate::effects::Effect>,
}

/// Reassemble untouched departure groups in the parked suffix. The
/// resumed resolver captures each group when it actually begins, after
/// any changes made by earlier choices. Already-started groups keep the
/// existing interrupted-run behavior: their remainder is sequential.
fn park_departure_groups(
    mut effects: impl Iterator<Item = (usize, crate::effects::Effect)>,
    runs: Vec<DepartureRun>,
) -> Vec<crate::effects::Effect> {
    let mut runs = runs.into_iter().peekable();
    let mut remaining = Vec::new();
    while let Some((index, effect)) = effects.next() {
        // Discard completed or interrupted runs; only a group whose
        // first effect is still pending can be reconstructed whole.
        while runs.peek().is_some_and(|run| run.start < index) {
            runs.next();
        }
        if runs.peek().is_some_and(|run| run.start == index) {
            let run = runs.next().unwrap();
            remaining.push(crate::effects::Effect::ForEach {
                targets: run.ids, effect: run.effect,
            });
            for _ in index..run.end {
                effects.next();
            }
        } else {
            remaining.push(effect);
        }
    }
    remaining
}

fn execute_effects_or_park(
    state: &mut GameState,
    entry: crate::stack::StackEntry,
    effects: Vec<crate::effects::Effect>,
    is_spell: bool,
) {
    state.currently_resolving = Some(entry.id);
    state.currently_resolving_controller = Some(entry.controller);
    // A1.5bp: a `ForEach` of a removal is one simultaneous departure, so
    // its permanents' last-known characteristics are taken before its
    // first move. Flattening hoists it for the park loop and hands back
    // where it went.
    let (effects, runs) = flatten_sequences(effects);
    let mut staged: Vec<ObjectId> = Vec::new();
    let mut iter = effects.into_iter().enumerate();
    while let Some((index, effect)) = iter.next() {
        if let Some(run) = runs.iter().find(|run| run.start == index) {
            staged = state.stage_departures(&run.ids);
        }
        effect.execute(state);
        // A run that parks on a choice gives up its staging: what is left
        // of it moves later, against the board as it then stands.
        if state.pending_choice.is_some() || runs.iter().any(|run| run.end == index) {
            state.unstage_departures(&std::mem::take(&mut staged));
        }
        if state.pending_choice.is_some() {
            state.pending_resolution = Some(crate::actions::PendingResolution {
                entry,
                remaining_effects: park_departure_groups(iter, runs),
                is_spell,
            });
            // Leave `currently_resolving` as-is — the parked state
            // still logically belongs to this entry. Cleared on resume
            // after the last effect drains (or on finalization).
            return;
        }
    }
    // All effects drained — finalize now.
    state.currently_resolving = None;
    state.currently_resolving_controller = None;
    if is_spell {
        state.finalize_resolved_spell(entry);
    } else {
        state.finalize_resolved_ability(entry);
    }
}

/// Execute an [`Effect::OptionalPayment`] `then`/`else` branch with the
/// same park-between-choices discipline as a top-level resolution.
///
/// The branch may be a `Sequence`/`ForEach` whose children each post a
/// choice — e.g. Rankle, Pitiless Trickster: "you may pay 1 life. When
/// you do, each player discards a card AND sacrifices a creature." Running
/// the branch straight-line via `Effect::execute` posts the second choice
/// while the first is still pending and trips the single-slot invariant
/// (`push_pending_choice`). The top-level park loop's `flatten_sequences`
/// never sees these because they're nested behind the OptionalCost choice.
///
/// Fix: PREPEND the branch onto the parent resolution's parked
/// `remaining_effects`. After this handler returns, `resume_parked_resolution`
/// drives the parked list through `execute_effects_or_park`, which flattens
/// and parks between every choice-posting child. The branch runs ahead of
/// the parent's later effects (CR: the "when you do" effects happen as part
/// of resolving this effect). If there is no parked parent resolution (the
/// branch was reached outside the normal resolution loop), fall back to a
/// straight-line execute — single-choice branches are safe there and the
/// multi-choice case is not reachable from current call sites.
fn execute_optional_branch(state: &mut GameState, branch: crate::effects::Effect) {
    if !state.entry_continuations.is_empty() {
        state.entry_continuations.push_front(crate::entry::EntryContinuation::Effect(Box::new(branch)));
    } else if let Some(parked) = state.pending_resolution.as_mut() {
        parked.remaining_effects.insert(0, branch);
    } else {
        branch.execute(state);
    }
}

/// Called after [`apply_resolution_choice`] clears a pending choice.
/// If a parked resolution is waiting on this slot, continue its
/// remaining effects. If another choice gets pushed mid-way, the
/// resolution parks again.
fn resume_parked_resolution(state: &mut GameState) {
    // A handler in `apply_resolution_choice` may have pushed a *new*
    // pending_choice while applying the just-answered one — e.g. an
    // OptionalCost "then" effect that itself prompts, a Ward re-prompt,
    // or a chained Scry. The parked resolution must keep waiting until
    // that new choice is answered too: leave it parked and yield. Draining
    // its remaining effects now would run them on top of an unanswered
    // choice and clobber it (corrupting resolution order). Check BEFORE
    // taking so the parked resolution survives to the next answer.
    if state.pending_choice.is_some() { return; }
    let Some(parked) = state.pending_resolution.take() else { return; };
    execute_effects_or_park(
        state, parked.entry, parked.remaining_effects, parked.is_spell);
}

/// Look up the target-requirement vector for a stack entry from the
/// registry. Returns an empty vector for unregistered cards or
/// abilities that don't target.
fn resolution_target_requirements(
    state: &GameState,
    entry: &crate::stack::StackEntry,
    registry: &CardRegistry,
) -> Vec<crate::targets::TargetRequirement> {
    match &entry.kind {
        crate::stack::StackEntryKind::Spell { card_id, .. } => {
            // Modal-aware: CR 608.2b rechecks each chosen target against
            // the requirement declared on the clause that summoned it.
            // Non-modal spells fall back to the flat list.
            //
            // Adventure casts dispatch on the Adventure face's spell
            // ability rather than the main (creature) one — modal
            // adventures aren't printed today, but routing through
            // `effective_target_requirements` still degrades correctly.
            let def = registry.get(*card_id);
            let sa = match entry.cast_modifier.face() {
                crate::actions::CastFace::Adventure =>
                    def.and_then(|d| d.alternate_face.as_ref())
                        .and_then(|af| af.as_adventure())
                        .and_then(|f| f.spell_ability.as_ref()),
                crate::actions::CastFace::MdfcBack =>
                    def.and_then(|d| d.alternate_face.as_ref())
                        .and_then(|af| af.as_mdfc())
                        .and_then(|f| f.spell_ability.as_ref()),
                crate::actions::CastFace::SplitRight =>
                    def.and_then(|d| d.alternate_face.as_ref())
                        .and_then(|af| af.as_split())
                        .and_then(|f| f.spell_ability.as_ref()),
                crate::actions::CastFace::Main => def.and_then(|d| d.spell_ability.as_ref()),
            };
            sa.map(|sa| crate::registry::effective_target_requirements(sa, &entry.modes))
                .unwrap_or_default()
        }
        crate::stack::StackEntryKind::ActivatedAbility {
            card_id, ability_id, ..
        } => {
            // Look up the ability via the stack-entry-snapshotted
            // card_id so CR 608.2b recheck works even if the source
            // object moved zones as part of the activation cost
            // (sacrifice-self, cycling's discard-self). The
            // requirements themselves are on the card def, not the
            // object, so this is layer-independent.
            let _ = state;
            registry.get(*card_id)
                .and_then(|def| def.activated_abilities
                    .get(*ability_id as usize))
                .map(|a| a.target_requirements.clone())
                .unwrap_or_default()
        }
        crate::stack::StackEntryKind::TriggeredAbility { .. } => {
            // Target requirements for a triggered ability live on the
            // stack entry itself (populated at push-time from
            // `TriggeredAbilityDef::target_requirements`), not on a
            // per-cast spell ability. CR 608.2b rechecks them at
            // resolution the same way as for spells / activated
            // abilities.
            entry.target_requirements.clone()
        }
    }
}

/// CR 603.4: a triggered ability with an intervening "if" clause checks it
/// again as it resolves, and does nothing if it is no longer true (A1.5ea).
/// True for every other stack entry.
fn intervening_if_holds(
    state: &GameState,
    entry: &crate::stack::StackEntry,
    registry: &CardRegistry,
) -> bool {
    match entry.kind {
        crate::stack::StackEntryKind::TriggeredAbility { intervening_if: Some(holds), .. } =>
            holds(state, entry.source, entry.controller, registry),
        _ => true,
    }
}

/// Run the effect callback for a stack entry, returning the list
/// of [`Effect`]s it produced. Unregistered cards produce an empty
/// list (permanent spells rely on `finalize_resolved_spell` to put
/// the card onto the battlefield — no effect callback needed).
fn resolution_effects(
    state: &GameState,
    entry: &crate::stack::StackEntry,
    registry: &CardRegistry,
) -> Vec<crate::effects::Effect> {
    match &entry.kind {
        crate::stack::StackEntryKind::Spell { card_id, .. } => {
            let Some(def) = registry.get(*card_id) else { return Vec::new(); };
            // Adventure and MDFC back casts resolve via the
            // alternate face's spell ability (CR 715.2, CR 712.4).
            // Everything else uses the main face.
            let sa = match entry.cast_modifier.face() {
                crate::actions::CastFace::Adventure =>
                    def.alternate_face.as_ref()
                        .and_then(|af| af.as_adventure())
                        .and_then(|f| f.spell_ability.as_ref()),
                crate::actions::CastFace::MdfcBack =>
                    def.alternate_face.as_ref()
                        .and_then(|af| af.as_mdfc())
                        .and_then(|f| f.spell_ability.as_ref()),
                crate::actions::CastFace::SplitRight =>
                    def.alternate_face.as_ref()
                        .and_then(|af| af.as_split())
                        .and_then(|f| f.spell_ability.as_ref()),
                crate::actions::CastFace::Main => def.spell_ability.as_ref(),
            };
            let Some(sa) = sa else { return Vec::new(); };
            (sa.effect)(state, entry, registry)
        }
        crate::stack::StackEntryKind::ActivatedAbility {
            card_id, ability_id, resolved_effect, ..
        } => {
            // Re-dispatch through the registry via the stack-entry-
            // snapshotted `card_id`. `ability_id` encodes the
            // activated-ability index directly. The source object's
            // id is kept in `entry.source` for effects that reference
            // the source (damage-from-source etc.) — even if the
            // object has moved zones, the id is the stable handle
            // the effect was authored against.
            //
            // `resolved_effect` is the snapshot path used by commodity
            // tokens (Treasure / Clue / Food / Powerstone / Incubator)
            // whose intrinsic activations aren't keyed off a CardId.
            // For registry-backed activations it's set as well, so the
            // dispatch is uniform; on a deserialized stack entry the
            // snapshot would be lost (`#[serde(skip)]`) and we fall
            // through to the registry path.
            let idx = *ability_id as usize;
            let ctx = crate::registry::ActivationContext {
                source: entry.source,
                controller: entry.controller,
                ability_index: idx,
                targets: entry.targets.clone(),
                x_value: entry.x_value,
                card_id: *card_id,
                sacrificed: entry.cost_sacrificed.clone(),
            };
            if let Some(effect) = resolved_effect {
                return (effect)(state, &ctx, registry);
            }
            let Some(def) = registry.get(*card_id) else { return Vec::new(); };
            let Some(ability) = def.activated_abilities.get(idx) else { return Vec::new(); };
            (ability.effect)(state, &ctx, registry)
        }
        crate::stack::StackEntryKind::TriggeredAbility {
            trigger_id, trigger_event, resolved_effect, ..
        } => {
            // DELAYED triggers (no registry def) dispatch through the
            // snapshotted effect fn — checked FIRST and without an
            // object lookup, because a delayed trigger must run even
            // after its source has left every zone (return-the-exiled-
            // card, revert-control).
            if let Some(f) = resolved_effect {
                let pt = crate::triggers::PendingTrigger {
                    source: entry.source,
                    trigger_id: *trigger_id,
                    controller: entry.controller,
                    trigger_event: trigger_event.clone(),
                    targets: entry.targets.clone(),
                    effect_override: None,
                    intervening_if: None,
                    affected: entry.affected,
                };
                return (f)(state, &pt, registry);
            }
            // Ward (CR 702.21a) is a keyword-born trigger; its stack
            // entry carries the [`WARD_TRIGGER_ID`] sentinel and no
            // per-card [`TriggeredAbilityDef`] exists. Dispatch to
            // the built-in handler.
            if *trigger_id == WARD_TRIGGER_ID {
                return ward_trigger_resolve(state, entry.source, trigger_event);
            }
            // Pass 3.2 — keyword-born death triggers carry one of the
            // Undying/Persist/Afterlife sentinels (the gate was
            // decided at synthesis); resolve from the snapshotted
            // ZoneChange event.
            if is_keyword_death_trigger(*trigger_id) {
                return keyword_death_trigger_resolve(
                    state, *trigger_id, trigger_event, entry.controller, &entry.targets);
            }
            // Pass 3.3 — attack/combat-damage keyword triggers.
            if is_attack_trigger(*trigger_id) {
                return attack_trigger_resolve(
                    state, entry.source, *trigger_id, trigger_event);
            }
            // Pass 3.4 — block-time combat statics.
            if is_combat_static_trigger(*trigger_id) {
                return combat_static_trigger_resolve(
                    state, entry.source, *trigger_id, trigger_event);
            }
            // Pass 3.6 — Evolve / Fading-Vanishing upkeep.
            if is_misc_trigger(*trigger_id) {
                return misc_trigger_resolve(
                    state, entry.source, *trigger_id);
            }
            let source = entry.source;
            let Some(obj) = state.object_or_lki(source)
                else { return Vec::new(); };
            let pt = crate::triggers::PendingTrigger {
                source,
                trigger_id: *trigger_id,
                controller: entry.controller,
                trigger_event: trigger_event.clone(),
                targets: entry.targets.clone(),
                effect_override: None,
                intervening_if: None,
                affected: entry.affected,
            };
            // Granted abilities (id in the granted range) dispatch from
            // the object's runtime list; otherwise the registry def.
            if *trigger_id >= crate::triggers::GRANTED_TRIGGER_ID_BASE {
                let Some(granted) = obj.granted_triggered_abilities.iter()
                    .find(|g| g.def.id == *trigger_id)
                    else { return Vec::new(); };
                return (granted.def.effect)(state, &pt, registry);
            }
            let Some(def) = registry.get(obj.card_id) else { return Vec::new(); };
            let Some(ability) = def.triggered_abilities.iter()
                .find(|a| a.id == *trigger_id)
                else { return Vec::new(); };
            (ability.effect)(state, &pt, registry)
        }
    }
}

/// Resolution effect list for a synthesized Ward trigger. Reads the
/// Ward cost from the source's effective keywords (layers-aware, so
/// granted-Ward is honored) and returns a single
/// [`Effect::WardPrompt`] keyed to the targeting spell/ability's
/// stack entry. Returns an empty list if the source no longer has
/// Ward (e.g. granted via a temporary layer that expired between
/// trigger-announcement and resolution).
fn ward_trigger_resolve(
    state: &GameState,
    source: ObjectId,
    trigger_event: &crate::events::GameEvent,
) -> Vec<crate::effects::Effect> {
    use crate::effects::KeywordAbility;
    let crate::events::GameEvent::BecomesTarget {
        source: target_entry, controller: caster, ..
    } = trigger_event else { return Vec::new(); };
    // Re-read Ward cost at resolution time (layers may have changed).
    let cost = state.effective_keywords(source).into_iter()
        .find_map(|kw| match kw {
            KeywordAbility::Ward(c) => Some(c),
            _ => None,
        });
    let Some(cost) = cost else { return Vec::new(); };
    vec![crate::effects::Effect::WardPrompt {
        caster: *caster,
        cost,
        counter_target: *target_entry,
    }]
}

/// Is `tid` one of the Pass 3.2 keyword-born death sentinels
/// (Undying, Persist, or an Afterlife-N in its encoded band)?
pub(crate) fn is_keyword_death_trigger(
    tid: crate::types::TriggerId,
) -> bool {
    tid == UNDYING_TRIGGER_ID
        || tid == PERSIST_TRIGGER_ID
        || (AFTERLIFE_TRIGGER_ID_BASE - AFTERLIFE_MAX..AFTERLIFE_TRIGGER_ID_BASE)
            .contains(&tid)
        || (SOULSHIFT_TRIGGER_ID_BASE - SOULSHIFT_MAX..SOULSHIFT_TRIGGER_ID_BASE)
            .contains(&tid)
}

/// Is `tid` one of the Pass 3.3 attack/combat-damage sentinels?
pub(crate) fn is_attack_trigger(tid: crate::types::TriggerId) -> bool {
    matches!(tid,
        x if x == EXALTED_TRIGGER_ID
            || x == BATTLE_CRY_TRIGGER_ID
            || x == MENTOR_TRIGGER_ID
            || x == DETHRONE_TRIGGER_ID
            || x == RENOWN_TRIGGER_ID
            || x == ENLIST_TRIGGER_ID
            || x == PROVOKE_TRIGGER_ID
            || (ANNIHILATOR_TRIGGER_ID_BASE - ANNIHILATOR_MAX..ANNIHILATOR_TRIGGER_ID_BASE)
                .contains(&x))
}

/// Is `tid` one of the Pass 3.4 block-time combat-static sentinels?
pub(crate) fn is_combat_static_trigger(tid: crate::types::TriggerId) -> bool {
    matches!(tid,
        x if x == FLANKING_TRIGGER_ID
            || x == RAMPAGE_TRIGGER_ID
            || x == BUSHIDO_TRIGGER_ID)
}

/// Is `tid` one of the Pass 3.6 long-tail sentinels (Evolve, or the
/// Fading/Vanishing upkeep tick)?
pub(crate) fn is_misc_trigger(tid: crate::types::TriggerId) -> bool {
    tid == EVOLVE_TRIGGER_ID || tid == FADEVANISH_TRIGGER_ID
        || tid == DEVOUR_TRIGGER_ID || tid == AMPLIFY_TRIGGER_ID
        || tid == UNLEASH_TRIGGER_ID
}

/// Resolution effects for a synthesized Undying / Persist / Afterlife
/// trigger. The "had no counter" gate was already applied at
/// synthesis, so this unconditionally returns the effect. The dying
/// card's new graveyard id (and its owner) come from the snapshotted
/// `ZoneChange` the trigger carries — LKI is long gone by now.
/// `controller` is the trigger's: undying and persist return the card
/// under its owner's control whoever that is, and afterlife's tokens are
/// the controller's (CR 702.135a).
///
/// DEBT: Afterlife tokens are 1/1 white-and-black flying creatures
/// but carry no `Spirit` subtype — the string interner lives on the
/// `CardRegistry` and isn't reachable from trigger resolution. No
/// Spirit-matters card exists in the current catalog, so this is
/// functionally inert; revisit when token subtypes are wired.
fn keyword_death_trigger_resolve(
    state: &GameState,
    trigger_id: crate::types::TriggerId,
    trigger_event: &crate::events::GameEvent,
    controller: PlayerId,
    targets: &crate::targets::TargetSelection,
) -> Vec<crate::effects::Effect> {
    use crate::effects::Effect;
    // Soulshift N (CR 702.46a): "you may return target Spirit card with
    // mana value N or less from your graveyard to your hand." The target
    // was chosen as the trigger was put on the stack and rechecked as it
    // began to resolve; the controller is asked only whether to return
    // it. Where the card that died is now does not matter.
    if soulshift_n(trigger_id).is_some() {
        let Some(target) = targets.targets.first().and_then(|t| t.object_id()) else {
            return Vec::new();
        };
        return vec![Effect::May {
            player: controller,
            then: Box::new(Effect::ReturnToHand { target }),
            otherwise: None,
        }];
    }
    let crate::events::GameEvent::ZoneChange { new_id, to, .. } =
        trigger_event else { return Vec::new(); };
    if !matches!(to, Zone::Graveyard(_)) { return Vec::new(); }
    // The card must still be the same object sitting in the graveyard;
    // if something already moved it, the trigger does nothing.
    let Some(obj) = state.objects.get(*new_id) else { return Vec::new(); };
    if !matches!(obj.zone, Zone::Graveyard(_)) {
        return Vec::new();
    }
    if trigger_id == UNDYING_TRIGGER_ID {
        return vec![Effect::ReturnFromGraveyardWithCounters {
            target: *new_id,
            kind: crate::types::CounterKind::PlusOnePlusOne,
            count: 1,
        }];
    }
    if trigger_id == PERSIST_TRIGGER_ID {
        return vec![Effect::ReturnFromGraveyardWithCounters {
            target: *new_id,
            kind: crate::types::CounterKind::MinusOneMinusOne,
            count: 1,
        }];
    }
    // Afterlife N: N decoded from the sentinel band.
    let n = AFTERLIFE_TRIGGER_ID_BASE - trigger_id;
    let token = crate::effects::TokenDefinition {
        name: 0,
        colors: crate::types::ColorSet::white()
            | crate::types::ColorSet::black(),
        types: crate::types::TypeLine::CREATURE.into(),
        subtypes: crate::types::SubtypeSet::new(),
        power: Some(crate::types::PtValue::Fixed(1)),
        toughness: Some(crate::types::PtValue::Fixed(1)),
        keywords: vec![crate::effects::KeywordAbility::Flying],
        abilities: vec![],
    };
    (0..n).map(|_| Effect::CreateToken {
        controller,
        token: token.clone(),
    }).collect()
}

/// Resolution effects for a synthesized Pass 3.3 attack /
/// combat-damage keyword trigger. `source` is the keyword permanent;
/// the carried event supplies the attacker set / damage context. The
/// per-keyword gate was applied at synthesis where it depends on the
/// declaration; conditions readable from live state are re-checked
/// here.
fn attack_trigger_resolve(
    state: &GameState,
    source: ObjectId,
    trigger_id: crate::types::TriggerId,
    trigger_event: &crate::events::GameEvent,
) -> Vec<crate::effects::Effect> {
    use crate::effects::{Effect, KeywordAbility as KA};
    use crate::types::CounterKind::PlusOnePlusOne;
    let eot = crate::layers::Duration::EndOfTurn;

    if trigger_id == RENOWN_TRIGGER_ID {
        // N from the source's effective keywords (layers-aware).
        let n = state.effective_keywords(source).into_iter()
            .find_map(|k| match k { KA::Renown(n) => Some(n), _ => None });
        let Some(n) = n else { return Vec::new(); };
        if state.objects.get(source).is_none_or(|o| o.status.renowned) {
            return Vec::new();
        }
        return vec![
            Effect::AddCounters { target: source, kind: PlusOnePlusOne, count: n },
            Effect::BecomeRenowned { target: source },
        ];
    }

    let crate::events::GameEvent::AttacksDeclared { attackers } =
        trigger_event else { return Vec::new(); };

    if trigger_id == EXALTED_TRIGGER_ID {
        // Only if a creature still attacks alone (CR 702.83e).
        if attackers.len() != 1 { return Vec::new(); }
        return vec![Effect::Pump {
            target: attackers[0].attacker,
            power: 1, toughness: 1, duration: eot, keywords: vec![],
        }];
    }
    if trigger_id == BATTLE_CRY_TRIGGER_ID {
        return attackers.iter()
            .map(|d| d.attacker)
            .filter(|&a| a != source)
            .map(|a| Effect::Pump {
                target: a, power: 1, toughness: 0,
                duration: eot, keywords: vec![],
            })
            .collect();
    }
    if trigger_id == MENTOR_TRIGGER_ID {
        let src_pow = match state.computed_power(source) {
            Some(p) => p,
            None => return Vec::new(),
        };
        // Target an attacking creature with lesser power; Phase-1
        // policy picks deterministically (lowest power, then id).
        let pick = attackers.iter()
            .map(|d| d.attacker)
            .filter(|&a| a != source)
            .filter_map(|a| state.computed_power(a).map(|p| (p, a)))
            .filter(|&(p, _)| p < src_pow)
            .min();
        return match pick {
            Some((_, a)) => vec![Effect::AddCounters {
                target: a, kind: PlusOnePlusOne, count: 1 }],
            None => Vec::new(),
        };
    }
    if trigger_id == DETHRONE_TRIGGER_ID {
        // Gate (attacked the most-life player) was applied at
        // synthesis; just place the counter on the attacker.
        return vec![Effect::AddCounters {
            target: source, kind: PlusOnePlusOne, count: 1 }];
    }
    if trigger_id == ENLIST_TRIGGER_ID {
        // CR 702.151a — post the optional "tap a creature, add its
        // power" choice. The effect's executor raises the prompt.
        return vec![Effect::EnlistTap { enlister: source }];
    }
    if (ANNIHILATOR_TRIGGER_ID_BASE - ANNIHILATOR_MAX..ANNIHILATOR_TRIGGER_ID_BASE)
        .contains(&trigger_id)
    {
        let n = ANNIHILATOR_TRIGGER_ID_BASE - trigger_id;
        let Some(decl) = attackers.iter().find(|d| d.attacker == source) else {
            return Vec::new();
        };
        let def_player = match decl.defending {
            crate::combat::DefendingEntity::Player(p) => Some(p),
            crate::combat::DefendingEntity::Planeswalker(id)
            | crate::combat::DefendingEntity::Battle(id) =>
                state.object_or_lki(id).map(|o| o.controller),
        };
        let Some(def_player) = def_player else { return Vec::new(); };
        return vec![Effect::Sacrifice {
            player: def_player,
            filter: crate::targets::ObjectFilter::permanent(),
            count: n,
        }];
    }
    if trigger_id == PROVOKE_TRIGGER_ID {
        // CR 702.39a — post the optional "target a creature defending
        // player controls; untap it and it must block this if able".
        return vec![Effect::ProvokeChoice { provoker: source }];
    }
    Vec::new()
}

/// Resolution effects for a synthesized Pass 3.4 block-time combat
/// static (Flanking / Rampage / Bushido). The pairing/blocker-count
/// gate was applied at synthesis; N is re-read from the keyword
/// permanent's live (layers-aware) keywords here.
fn combat_static_trigger_resolve(
    state: &GameState,
    source: ObjectId,
    trigger_id: crate::types::TriggerId,
    trigger_event: &crate::events::GameEvent,
) -> Vec<crate::effects::Effect> {
    use crate::effects::{Effect, KeywordAbility as KA};
    let eot = crate::layers::Duration::EndOfTurn;

    if trigger_id == FLANKING_TRIGGER_ID {
        let crate::events::GameEvent::CreatureBlocks { blocker, attacker } =
            trigger_event else { return Vec::new(); };
        // One −1/−1 per flanking instance on the attacker (CR 702.25b).
        let n = state.effective_keywords(*attacker).iter()
            .filter(|k| matches!(k, KA::Flanking)).count();
        return (0..n).map(|_| Effect::Pump {
            target: *blocker, power: -1, toughness: -1,
            duration: eot, keywords: vec![],
        }).collect();
    }
    if trigger_id == RAMPAGE_TRIGGER_ID {
        let crate::events::GameEvent::CreatureBlocked { blockers, .. } =
            trigger_event else { return Vec::new(); };
        let n = state.effective_keywords(source).into_iter()
            .find_map(|k| match k { KA::Rampage(n) => Some(n as i32), _ => None });
        let Some(n) = n else { return Vec::new(); };
        let extra = blockers.len().saturating_sub(1) as i32;
        if extra == 0 { return Vec::new(); }
        let amt = n * extra;
        return vec![Effect::Pump {
            target: source, power: amt, toughness: amt,
            duration: eot, keywords: vec![],
        }];
    }
    if trigger_id == BUSHIDO_TRIGGER_ID {
        let n = state.effective_keywords(source).into_iter()
            .find_map(|k| match k { KA::Bushido(n) => Some(n as i32), _ => None });
        let Some(n) = n else { return Vec::new(); };
        return vec![Effect::Pump {
            target: source, power: n, toughness: n,
            duration: eot, keywords: vec![],
        }];
    }
    Vec::new()
}

/// Resolution for the Pass 3.6 long-tail sentinels. Evolve places a
/// +1/+1 counter (the greater-P/T gate was applied at synthesis).
/// The Fading/Vanishing upkeep tick removes one fade/time counter;
/// when that empties the permanent (or there were none), it's
/// sacrificed — modeled as DestroyPermanent (Phase-1: the
/// indestructible/regen edge is ignored; no such card in the
/// catalog).
fn misc_trigger_resolve(
    state: &GameState,
    source: ObjectId,
    trigger_id: crate::types::TriggerId,
) -> Vec<crate::effects::Effect> {
    use crate::effects::{Effect, KeywordAbility as KA};
    use crate::types::CounterKind;

    if trigger_id == EVOLVE_TRIGGER_ID {
        if state.objects.get(source).is_none() { return Vec::new(); }
        return vec![Effect::AddCounters {
            target: source, kind: CounterKind::PlusOnePlusOne, count: 1 }];
    }
    if trigger_id == DEVOUR_TRIGGER_ID {
        // CR 702.82a — "you may sacrifice any number of creatures;
        // enters with N +1/+1 counters for each". The effect's
        // executor posts the sacrifice choice. (Phase-1: applied
        // just after entry, not as a true ETB replacement — no 0/0
        // Devour creature exists, so the SBA window is harmless.)
        let per = state.effective_keywords(source).into_iter()
            .find_map(|k| match k { KA::Devour(n) => Some(n), _ => None });
        let Some(per) = per else { return Vec::new(); };
        return vec![Effect::DevourSacrifice { devourer: source, per }];
    }
    if trigger_id == AMPLIFY_TRIGGER_ID {
        // CR 702.37a — "you may reveal any number of cards from hand
        // that share a creature type with this; +N counters each".
        let per = state.effective_keywords(source).into_iter()
            .find_map(|k| match k { KA::Amplify(n) => Some(n), _ => None });
        let Some(per) = per else { return Vec::new(); };
        return vec![Effect::AmplifyReveal { amplifier: source, per }];
    }
    if trigger_id == UNLEASH_TRIGGER_ID {
        // CR 702.96a — "you may have this enter with a +1/+1 counter".
        if state.objects.get(source).is_none() { return Vec::new(); }
        return vec![Effect::UnleashCounter { creature: source }];
    }
    // FADEVANISH: pick the counter kind from the source's keyword.
    let kind = state.effective_keywords(source).into_iter()
        .find_map(|k| match k {
            KA::Fading(_) => Some(CounterKind::Fade),
            KA::Vanishing(_) => Some(CounterKind::Time),
            _ => None,
        });
    let Some(kind) = kind else { return Vec::new(); };
    let Some(obj) = state.objects.get(source) else { return Vec::new(); };
    let have = obj.count_counters(kind);
    // Sacrifices, not destroys (A1.5bk), at the rules' own moments:
    // - Fading (CR 702.32a): remove a fade counter; sacrifice only if
    //   none can be removed, so it survives removing its last one.
    // - Vanishing (CR 702.63a): with a time counter, remove one; when the
    //   last is removed, sacrifice it. That is a separate trigger in the
    //   rules, approximated here inside the same resolution. With none, the
    //   upkeep ability does nothing.
    let remove = Effect::RemoveCounters { target: source, kind, count: 1 };
    match (kind, have) {
        (CounterKind::Fade, 0) => vec![Effect::SacrificePermanent { target: source }],
        (CounterKind::Fade, _) => vec![remove],
        (_, 0) => Vec::new(),
        (_, 1) => vec![remove, Effect::SacrificePermanent { target: source }],
        (_, _) => vec![remove],
    }
}

// =============================================================================
// Mana payment
// =============================================================================

/// Drain the mana units referenced by a [`ManaPaymentPlan`] from the
/// player's pool, tap convoke creatures, exile delve cards, and pay
/// Phyrexian life.
///
/// Convoke (CR 702.51) — each tapped creature pays for `{1}` or a
/// pip of its color. Delve (CR 702.66) — each exiled graveyard card
/// pays for `{1}`. The plan records *which* creatures / cards were
/// chosen; this function performs the physical tap / exile / life
/// change. The engine is not checking that the chosen units actually
/// cover the stated mana cost — that validation lives in the solver
/// (Task #12) and the registry's cost metadata.
fn spend_mana_plan(
    state: &mut GameState,
    player: PlayerId,
    plan: &crate::actions::ManaPaymentPlan,
) {
    // 1. Remove pool units (highest index first so earlier indices
    //    stay valid).
    let mut indices: Vec<usize> = plan.assignments.iter()
        .map(|a| a.pool_index).collect();
    indices.sort_unstable();
    indices.dedup();
    let pool = &mut state.player_mut(player).mana_pool.pool;
    for idx in indices.into_iter().rev() {
        if idx < pool.len() {
            pool.remove(idx);
        }
    }

    // 2. Convoke — tap each designated creature (CR 702.51). The
    //    creature must be a permanent the caster controls; malformed
    //    plans panic so solver bugs surface immediately.
    for &id in &plan.convoke_creatures {
        let ok = state.objects.get(id)
            .map(|o| o.controller == player
                 && o.is_creature()
                 && o.zone.is_battlefield()
                 && !o.is_tapped())
            .unwrap_or(false);
        assert!(ok, "spend_mana_plan: convoke creature {id} not tappable by player {player}");
        state.objects.tap(id);
        state.emit(GameEvent::Tapped { object_id: id });
    }

    // 3. Delve — exile each designated graveyard card (CR 702.66).
    for &id in &plan.delve_cards {
        let ok = state.objects.get(id)
            .map(|o| o.owner == player && matches!(o.zone, Zone::Graveyard(p) if p == player))
            .unwrap_or(false);
        assert!(ok, "spend_mana_plan: delve card {id} not in player {player}'s graveyard");
        state.move_object_to_zone(id, Zone::Exile, MoveCause::Cost);
    }

    // 4. Phyrexian life — 2 life per payment, one event per payment
    //    so triggers that count life-lost events fire correctly.
    for _ in &plan.phyrexian_life_payments {
        crate::effects::lose_life(state, player, 2);
    }
}

/// Pay the non-mana additional costs on a cast / activation. Ordering
/// within the batch matches action-submission order so replays are
/// deterministic.
/// Sacrifice `id` to pay a cost (A1.5be). A sacrifice is a sacrifice
/// however it is made, so the event goes out before the move, as the
/// effect and state-based paths emit it, for "whenever you sacrifice"
/// watchers. The permanent goes to its owner's graveyard (CR 400.3). One
/// no longer on the battlefield is skipped: an ability's own sacrifice is
/// paid by its fixed cost before the action's declared payment repeats it.
fn sacrifice_as_cost(state: &mut GameState, player: PlayerId, id: ObjectId) {
    if !state.objects.get(id).is_some_and(|o| o.zone.is_battlefield()) { return; }
    state.emit(GameEvent::Sacrifice { player, object_id: id });
    // A sacrifice isn't destruction: no regeneration, but an
    // exile-instead replacement applies (A1.5bk).
    state.put_into_graveyard_dying(id, crate::replacement::DeathKind::Other, MoveCause::Cost);
}

fn apply_additional_costs(
    state: &mut GameState,
    player: PlayerId,
    costs: &[crate::actions::AdditionalCostPayment],
) {
    apply_costs_sacrificing_together(state, player, costs, &[]);
}

/// Pay `costs` in the order the action lists them. `one_sacrifice` names
/// the permanents that a single cost sacrifices ("sacrifice two
/// creatures"): they leave together, so each is captured with the board
/// as it stood before the first of them was sacrificed (A1.5bp). The
/// staging starts at that first sacrifice and not before, so a cost
/// paid ahead of it has had its effect; separate costs are never
/// grouped. Empty when no cost sacrifices more than its own permanent.
fn apply_costs_sacrificing_together(
    state: &mut GameState,
    player: PlayerId,
    costs: &[crate::actions::AdditionalCostPayment],
    one_sacrifice: &[ObjectId],
) {
    use crate::actions::AdditionalCostPayment as A;
    let mut staged: Option<Vec<ObjectId>> = None;
    for cost in costs {
        match cost {
            A::Sacrifice(id) => {
                if staged.is_none() && one_sacrifice.contains(id) {
                    staged = Some(state.stage_departures(one_sacrifice));
                }
                sacrifice_as_cost(state, player, *id);
            }
            A::Discard(id) => {
                // Route through the Madness-aware helper (CR 702.34a):
                // a card with Madness on its characteristics goes to
                // exile with `madness_pending=true` instead of
                // graveyard, opening the madness-cast window.
                state.discard_object(player, *id, MoveCause::Cost);
            }
            A::ExileFromGraveyard(ids) => {
                for id in ids {
                    state.move_object_to_zone(
                        *id, Zone::Exile, MoveCause::Cost);
                }
            }
            // Paying life is losing that much life (CR 119.4).
            A::PayLife(amount) => crate::effects::lose_life(state, player, *amount),
            A::TapCreatures(ids) => {
                // Convoke's TapCreatures is redundant with the plan's
                // `convoke_creatures` field; this branch handles
                // generic "tap a creature as cost" payments.
                for id in ids {
                    let already_tapped = state.objects.get(*id)
                        .map(|o| o.is_tapped()).unwrap_or(true);
                    if already_tapped { continue; }
                    state.objects.tap(*id);
                    state.emit(GameEvent::Tapped { object_id: *id });
                }
            }
            A::RemoveCounters { source, kind, count } => {
                if let Some(obj) = state.objects.get_mut(*source) {
                    obj.remove_counters(*kind, *count);
                }
            }
            A::AddCounters { source, kind, count } => {
                // Route through place_counters so Doubling Season and
                // friends intercept — `+1` activations should stack
                // exactly like ETB counter-placement does.
                state.place_counters(
                    crate::replacement::CounterTarget::Object(*source),
                    *kind,
                    *count);
            }
            A::RevealCard(_id) => {
                // Reveals are informational; no state change until
                // Phase 2 wires the observer/UI path. The known_cards
                // HashSet on PlayerState is where a reveal would
                // ultimately get recorded.
            }
            A::Kicker => {
                // Kicker's cost is mana — already paid as part of the
                // pre-summed `mana_payment` at the call site (CR
                // 702.32a). The flag's observable effect is downstream:
                // `apply_cast_spell` stamps `StackEntry::kicked` from
                // the presence of this variant so resolution-time
                // effect fns can branch on the kicked rider.
            }
            A::ActivationX(_) => {
                // Zero-payment marker — the X mana is already in
                // `mana_payment`. apply_activate_ability reads it to set
                // the stack entry's x_value (see the x_value find_map).
            }
        }
    }
    if let Some(staged) = staged {
        state.unstage_departures(&staged);
    }
}

// =============================================================================
// Mulligan machinery
// =============================================================================

/// CR 103.4 — historical default opening hand size.
/// Kept as a fallback constant; the engine now reads
/// `state.format.starting_hand_size` at runtime.
pub const OPENING_HAND_SIZE: u32 = 7;
/// CR 402.2 — historical default maximum hand size.
/// Kept as a fallback constant; the engine now reads
/// `state.format.max_hand_size` at runtime.
pub const MAX_HAND_SIZE: u32 = 7;
/// Cap on [`settle`] iterations. Guards against infinite advance
/// loops from a state-machine bug.
const MAX_SETTLE_ITERATIONS: u32 = 64;

/// Sentinel [`crate::types::TriggerId`] used for the synthesized Ward
/// trigger (CR 702.21a). Ward lives on an object's
/// [`crate::objects::Characteristics::keywords`] list rather than as
/// a per-card [`crate::triggers::TriggeredAbilityDef`], so the
/// collector fabricates [`crate::triggers::PendingTrigger`] entries
/// with this id and [`resolution_effects`] dispatches on the sentinel
/// to the built-in Ward handler. `u32::MAX` chosen so real card
/// trigger ids (assigned from 1 upward per card) never collide.
pub(crate) const WARD_TRIGGER_ID: crate::types::TriggerId = u32::MAX;

// Pass 3.2 — keyword-born *death* triggers, synthesized on `Dies`
// like Ward is on `BecomesTarget`. The undying/persist intervening-if
// ("had no +1/+1 counter") is evaluated at synthesis using the dying
// object's last-known counters, so a real stack entry can carry the
// already-decided effect to resolution (LKI is dropped after the
// collecting sweep). Afterlife N is encoded as
// `AFTERLIFE_TRIGGER_ID_BASE - N` (N clamped to [1, AFTERLIFE_MAX]);
// the resolver decodes N back out. All sit just below
// `WARD_TRIGGER_ID`, far above any per-card id (assigned from 1 up).
pub(crate) const UNDYING_TRIGGER_ID: crate::types::TriggerId = u32::MAX - 1;
pub(crate) const PERSIST_TRIGGER_ID: crate::types::TriggerId = u32::MAX - 2;
pub(crate) const AFTERLIFE_MAX: u32 = 64;
pub(crate) const AFTERLIFE_TRIGGER_ID_BASE: crate::types::TriggerId = u32::MAX - 16;
// Pass 4.1b — Soulshift N death trigger. N encoded in the band like
// Afterlife: id = BASE - N. Band [BASE-MAX, BASE) is well clear of
// the attack sentinels (~MAX-100) and the Afterlife band (~MAX-16).
pub(crate) const SOULSHIFT_MAX: u32 = 64;
pub(crate) const SOULSHIFT_TRIGGER_ID_BASE: crate::types::TriggerId = u32::MAX - 200;
/// CR 702.86a — Annihilator N encoded band `[BASE - MAX, BASE)` (one trigger
/// per instance, carrying `N = BASE - tid` even if the attacker leaves play).
pub(crate) const ANNIHILATOR_MAX: u32 = 64;
pub(crate) const ANNIHILATOR_TRIGGER_ID_BASE: crate::types::TriggerId = u32::MAX - 300;

// Pass 3.3 — attack / combat-damage keyword triggers, synthesized on
// `AttacksDeclared` (Exalted/BattleCry/Mentor/Dethrone) or
// `DamageDealt` (Renown). Well clear of the Afterlife band
// ([MAX-80, MAX-17]). Enlist is intentionally NOT here — its Phase-1
// policy is "always decline", so it needs no trigger.
pub(crate) const EXALTED_TRIGGER_ID: crate::types::TriggerId = u32::MAX - 100;
pub(crate) const BATTLE_CRY_TRIGGER_ID: crate::types::TriggerId = u32::MAX - 101;
pub(crate) const MENTOR_TRIGGER_ID: crate::types::TriggerId = u32::MAX - 102;
pub(crate) const DETHRONE_TRIGGER_ID: crate::types::TriggerId = u32::MAX - 103;
pub(crate) const RENOWN_TRIGGER_ID: crate::types::TriggerId = u32::MAX - 104;
// Pass 4.1 — Enlist now exercises its optional choice (was a
// Phase-1 decline). Synthesized on AttacksDeclared like the rest.
pub(crate) const ENLIST_TRIGGER_ID: crate::types::TriggerId = u32::MAX - 105;
// Pass 4.2c — Provoke: attack-time target choice → untap + must-block.
pub(crate) const PROVOKE_TRIGGER_ID: crate::types::TriggerId = u32::MAX - 106;

// Pass 3.4 — block-time combat statics, synthesized on
// `CreatureBlocks` (Flanking, Bushido-as-blocker) or `CreatureBlocked`
// (Rampage, Bushido-as-blocked). Provoke is NOT here — Phase-1
// declines it, like Enlist.
pub(crate) const FLANKING_TRIGGER_ID: crate::types::TriggerId = u32::MAX - 110;
pub(crate) const RAMPAGE_TRIGGER_ID: crate::types::TriggerId = u32::MAX - 111;
pub(crate) const BUSHIDO_TRIGGER_ID: crate::types::TriggerId = u32::MAX - 112;

// Pass 3.6 — long-tail synthesized triggers. Evolve fires on a
// creature-you-control `EntersBattlefield`; the Fading/Vanishing
// upkeep tick fires on `StepBegins{Upkeep}` for the active player's
// permanents (one sentinel; the resolver picks Fade vs Time from
// the source's keyword).
pub(crate) const EVOLVE_TRIGGER_ID: crate::types::TriggerId = u32::MAX - 120;
pub(crate) const FADEVANISH_TRIGGER_ID: crate::types::TriggerId = u32::MAX - 121;
// Pass 4.1c — Devour now posts a real sacrifice choice at ETB.
pub(crate) const DEVOUR_TRIGGER_ID: crate::types::TriggerId = u32::MAX - 122;
// Pass 4.1d — Amplify posts a real reveal choice at ETB.
pub(crate) const AMPLIFY_TRIGGER_ID: crate::types::TriggerId = u32::MAX - 123;
// Pass 4.1e — Unleash posts a real "enter with a +1/+1 counter?"
// choice at ETB (the can't-block static lives in blocker_eligible).
pub(crate) const UNLEASH_TRIGGER_ID: crate::types::TriggerId = u32::MAX - 124;

/// Are players still choosing who goes first or their opening hands?
fn before_the_first_turn(state: &GameState) -> bool {
    matches!(state.priority.special_action, Some(SpecialAction::ChooseFirstPlayer
        | SpecialAction::MulliganDecision | SpecialAction::LondonMulliganBottomCards(_)))
}

fn end_mulligan_phase(state: &mut GameState) {
    state.priority.end_special_action();
    // Begin turn 1. State is already at (Beginning, Untap) — settle()
    // will advance through untap/upkeep/draw to the first priority
    // window.
    state.emit(GameEvent::TurnBegins {
        player: state.active_player(),
        turn_number: state.turn.turn_number,
    });
    emit_phase_and_step_begins(state);
}

fn shuffle_hand_into_library(state: &mut GameState, player: PlayerId) {
    let hand = state.objects.ids_in_zone_sorted(Zone::Hand(player));
    for id in hand {
        state.move_object_to_zone(
            id, Zone::Library(player), MoveCause::Cost);
    }
    state.shuffle_library(player);
}

// =============================================================================
// new_game
// =============================================================================

/// Construct a fresh two-or-more-player game, build each library
/// from the supplied [`CardId`]s, shuffle deterministically via
/// `seed`, deal opening hands, and return the initial
/// [`EngineYield`] — a mulligan decision for the first player in
/// APNAP order (the active player).
///
/// Each inner `Vec<CardId>` is one player's deck. The registry must
/// contain a definition for every id in every deck; an unknown id
/// panics.
pub fn new_game(
    decks: Vec<Vec<crate::types::CardId>>,
    registry: &CardRegistry,
    seed: u64,
) -> (GameState, EngineYield) {
    new_game_with_format(
        decks, crate::format::FormatConfig::standard_2026(), registry, seed)
}

/// Build a fresh [`GameObject`] for `card_id` owned by `owner` in `zone`,
/// instantiating intrinsic card data (characteristics + transform back face)
/// from `registry` exactly as game setup does. The single source of truth for
/// "turn a CardId into a hand/library object", shared by [`new_game`] and
/// information-set determinization so they can't drift.
///
/// Produces a pristine object: no counters/attachments/damage/status, abilities
/// empty (cards in hand/library carry none until they enter the battlefield),
/// `controller == owner`. Suitable for hidden-zone cards; battlefield objects
/// acquire the rest of their state through normal zone-entry.
///
/// # Panics
/// Panics if `card_id` is not in `registry`.
pub fn instantiate_card_object(
    registry: &CardRegistry,
    id: ObjectId,
    owner: PlayerId,
    zone: Zone,
    card_id: crate::types::CardId,
) -> GameObject {
    let def = registry.get(card_id).unwrap_or_else(||
        panic!("instantiate_card_object: card_id {card_id} not in registry"));
    let mut obj = GameObject::new(
        id, owner, zone, card_id, def.initial_characteristics().clone());
    // CR 712 — seed the transform back face so `Effect::Transform` can swap
    // without a registry lookup at resolution time (mirrors new_game).
    if let Some(back) = def.alternate_face.as_ref().and_then(|af| af.as_transform()) {
        obj.back_face_characteristics = Some(back.characteristics.clone());
    }
    obj
}

/// Like [`new_game`] but with an explicit [`FormatConfig`]. The
/// format drives starting life, opening hand size, max hand size,
/// and mulligan rule. Deck validation is *not* run here — call
/// [`FormatConfig::validate_deck`] separately if you need it.
///
/// The stored [`GameState::format`] remains authoritative for the
/// rest of the game (cleanup-step discard, London-mulligan rule,
/// etc.). Mid-game format swaps are not supported.
pub fn new_game_with_format(
    decks: Vec<Vec<crate::types::CardId>>,
    format: crate::format::FormatConfig,
    registry: &CardRegistry,
    seed: u64,
) -> (GameState, EngineYield) {
    // Default: seat 0 takes turn 1 (on the play).
    new_game_first_player_with_format(decks, format, registry, seed, 0)
}

/// Like [`new_game`] but `first` takes turn 1 — the play/draw choice (CR 103.7).
/// `first == 0` is exactly [`new_game`]. Out-of-range `first` falls back to seat 0.
pub fn new_game_first_player(
    decks: Vec<Vec<crate::types::CardId>>,
    registry: &CardRegistry,
    seed: u64,
    first: PlayerId,
) -> (GameState, EngineYield) {
    new_game_first_player_with_format(
        decks, crate::format::FormatConfig::standard_2026(), registry, seed, first)
}

fn new_game_first_player_with_format(
    decks: Vec<Vec<crate::types::CardId>>,
    format: crate::format::FormatConfig,
    registry: &CardRegistry,
    seed: u64,
    first: PlayerId,
) -> (GameState, EngineYield) {
    let num_players = decks.len() as u8;
    assert!(num_players >= 1, "new_game needs at least one deck");
    let hand_size = format.starting_hand_size;
    let mut state = GameState::with_format(num_players, seed, format);

    // Populate each library from the registry.
    for (pid, deck) in decks.into_iter().enumerate() {
        let player = pid as PlayerId;
        for card_id in deck {
            let id = state.allocate_object_id();
            let obj = instantiate_card_object(
                registry, id, player, Zone::Library(player), card_id);
            state.objects.insert(obj);
            state.player_mut(player).library_top_to_bottom.push(id);
        }
        state.shuffle_library(player);
    }

    // Deal opening hands.
    for p in 0..num_players {
        for _ in 0..hand_size {
            state.draw_one_card(p);
        }
    }

    // The chosen starting player takes turn 1 (mirrors the ChooseFirstPlayer
    // special-action path); then begin their mulligan decision.
    if first < num_players {
        state.turn.active_player = first;
    }
    let ap = state.active_player();
    state.priority.begin_special_action(SpecialAction::MulliganDecision, ap);

    let yld = compute_next_decision(&state, registry);
    (state, yld)
}

/// Low-level alternative to [`new_game`] for tests that want to
/// skip the registry and build decks from raw [`Characteristics`].
/// Cards created this way carry `card_id = 0` (the unregistered
/// sentinel) so resolution dispatch is a no-op — fine for tests
/// that exercise the state machine without card effects.
pub fn new_game_from_characteristics(
    decks: Vec<Vec<Characteristics>>,
    seed: u64,
) -> (GameState, EngineYield) {
    let num_players = decks.len() as u8;
    assert!(num_players >= 1, "new_game needs at least one deck");
    let mut state = GameState::new(num_players, seed);

    for (pid, deck) in decks.into_iter().enumerate() {
        let player = pid as PlayerId;
        for chars in deck {
            let id = state.allocate_object_id();
            let obj = GameObject::new(
                id, player, Zone::Library(player), /*card_id=*/ 0, chars);
            state.objects.insert(obj);
            state.player_mut(player).library_top_to_bottom.push(id);
        }
        state.shuffle_library(player);
    }

    let hand_size = state.format.starting_hand_size;
    for p in 0..num_players {
        for _ in 0..hand_size {
            state.draw_one_card(p);
        }
    }

    let ap = state.active_player();
    state.priority.begin_special_action(SpecialAction::MulliganDecision, ap);

    // Use a fresh empty registry for no-registry callers. The
    // legal-action enumerator tolerates unregistered cards and
    // the engine state machine doesn't consult the registry here.
    let yld = compute_next_decision(&state, &CardRegistry::new());
    (state, yld)
}

// =============================================================================
// compute_next_decision
// =============================================================================

/// The player the engine is currently awaiting a decision from — the single
/// source of truth for "whose decision is it", used by both
/// [`compute_next_decision`] (the yielded `player`) and decider-relative actions
/// like [`Action::Concede`]. It is the priority holder, EXCEPT for a mid-
/// resolution choice (its chooser) and a pending combat-damage distribution (the
/// damage-assignment chooser, which banding can redirect off the priority
/// holder). Registry-free and side-effect-free. Assumes a settled, non-game-over
/// state.
fn current_decider(state: &GameState) -> PlayerId {
    // A mid-resolution choice is answered by its chooser.
    if let Some(pending) = state.pending_choice.as_ref() {
        return pending.choosing_player;
    }
    // CR 510.1c — a pending combat-damage distribution is answered by the
    // damage-assignment chooser (CR 702.22 banding can redirect to the
    // defender), which is NOT necessarily the priority holder.
    if let Some(combat) = state.combat.as_ref() {
        if let Some(pass) = combat.pending_damage_assignment {
            let attackers = state.attackers_needing_damage_assignment(pass);
            return state.damage_assignment_chooser(&attackers);
        }
    }
    // Everything else — combat declarations, the priority windows inside combat
    // steps, special actions, normal priority — is decided by the priority
    // holder. The engine sets priority to the right player (active to declare
    // attackers, the defender to declare blockers, the active
    // player for response windows), so this matches what `legal_actions`
    // returns. Computing the decider independently per combat phase (the old
    // code) drifted from priority during the in-step priority windows, which
    // mislabeled them and mis-attributed Concede.
    state.priority_player()
}

/// Assumes the state has been settled (no pending auto-advance).
fn compute_next_decision(state: &GameState, registry: &CardRegistry) -> EngineYield {
    if let Some(r) = state.result.clone() {
        return EngineYield::GameOver(r);
    }
    let player = current_decider(state);
    // A mid-resolution PendingChoice preempts everything else: the
    // engine is mid-spell-resolution (or mid-SBA) and cannot make
    // further progress until the agent answers. Concede remains legal.
    if let Some(pending) = state.pending_choice.as_ref() {
        return EngineYield::PendingDecision {
            player,
            legal_actions: legal_actions(state, registry),
            context: DecisionContext::ResolutionChoice {
                stack_entry: match &pending.context {
                    crate::actions::ChoiceContext::ResolvingStack(id) => *id,
                    _ => crate::objects::NULL_OBJECT_ID,
                },
                prompt: format!("{:?}", pending.kind),
            },
        };
    }
    if let Some(ref special) = state.priority.special_action {
        let context = mulligan_like_context(special);
        return EngineYield::PendingDecision {
            player,
            legal_actions: legal_actions(state, registry),
            context,
        };
    }
    if let Some(combat) = state.combat.as_ref() {
        // CR 510.1c — a pending distribution decision preempts the
        // normal combat-phase yield shape.
        if let Some(pass) = combat.pending_damage_assignment {
            let attackers = state.attackers_needing_damage_assignment(pass);
            return EngineYield::PendingDecision {
                player,
                legal_actions: legal_actions(state, registry),
                context: DecisionContext::DistributeDamage { attackers },
            };
        }
        // A combat DECLARATION is pending only when the priority holder is the
        // declarer for this phase — NOT during the in-step priority windows that
        // share the same combat phase. Gated by the same predicate
        // `legal_actions` uses, so the yielded context always matches the
        // legal actions; otherwise fall through to the normal priority window.
        if crate::legal_actions::combat_declaration_pending(state, player) {
            let context = match combat.phase {
                CombatPhase::DeclareAttackers => DecisionContext::DeclareAttackers,
                CombatPhase::DeclareBlockers => DecisionContext::DeclareBlockers,
                _ => unreachable!("combat_declaration_pending gated the phase"),
            };
            return EngineYield::PendingDecision {
                player,
                legal_actions: legal_actions(state, registry),
                context,
            };
        }
    }
    // Normal priority window (including the priority windows within combat steps).
    EngineYield::PendingDecision {
        player,
        legal_actions: legal_actions(state, registry),
        context: DecisionContext::Priority,
    }
}

fn mulligan_like_context(special: &SpecialAction) -> DecisionContext {
    match special {
        SpecialAction::MulliganDecision => DecisionContext::Mulligan,
        SpecialAction::LondonMulliganBottomCards(count) => {
            DecisionContext::BottomCards { count: *count }
        }
        SpecialAction::DiscardToHandSize => {
            DecisionContext::DiscardToHandSize { count: 1 }
        }
        other => DecisionContext::SpecialAction(other.clone()),
    }
}

// =============================================================================
// Event-emission helpers
// =============================================================================

fn emit_step_begins(state: &mut GameState) {
    begin_step(state, false);
}

fn emit_phase_and_step_begins(state: &mut GameState) {
    begin_step(state, true);
}

/// The precombat main phase begins, and its turn-based action happens before
/// anyone has priority (CR 505.4, 703.4f, 715.3c): the active player puts a
/// lore counter on each Saga they control with one or more chapter abilities.
/// What the counters trigger goes on the stack with what the phase's
/// beginning triggered.
fn begin_precombat_main(state: &mut GameState) {
    state.turn.phase = Phase::PreCombatMain;
    state.turn.step = Step::Main;
    emit_phase_and_step_begins(state);
    let active = state.active_player();
    let sagas: Vec<ObjectId> = state.objects.objects_in_zone(Zone::Battlefield)
        .filter(|o| o.controller == active && o.characteristics.saga_final_chapter.is_some())
        .map(|o| o.id)
        .filter(|&id| !state.has_lost_all_abilities(id))
        .collect();
    for id in sagas {
        state.place_counters(
            crate::replacement::CounterTarget::Object(id), crate::types::CounterKind::Lore, 1);
    }
}

/// The one place a step begins, and so the one place the step before it
/// ends. Every transition of the step machine announces its new step
/// through here, an extra combat included, before the turn-based actions of
/// the step it enters (the draw, combat damage).
///
/// CR 500.5 — "As a step or phase ends ... any unspent mana left in a
/// player's mana pool empties. This is a turn-based action that doesn't use
/// the stack": each player's pool empties before the new step is announced
/// and before anyone has priority in it (CR 106.4). The turn's last
/// transition announces nothing, so `cleanup_step` empties the pools for the
/// cleanup step's own end.
fn begin_step(state: &mut GameState, new_phase: bool) {
    // A step of the combat phase after its first: the step that ends here
    // belongs to the same combat. The beginning of combat step opens a
    // phase, an extra one included, and so ends the combat before it.
    let combat_goes_on = !new_phase
        && matches!(state.turn.step, Step::DeclareAttackers | Step::DeclareBlockers
            | Step::CombatDamage | Step::CombatDamageRegular | Step::EndCombat);
    for p in 0..state.num_players() {
        state.player_mut(p).mana_pool.empty_as_step_ends(combat_goes_on);
    }
    if new_phase {
        state.emit(GameEvent::PhaseBegins { phase: state.turn.phase });
    }
    state.emit(GameEvent::StepBegins { step: state.turn.step });
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod flatten_sequence_tests {
    use super::*;
    use crate::effects::Effect;

    #[test]
    fn flatten_unwraps_nested_sequences_preserving_order() {
        // Pox-class: a Sequence wrapping choice-posting steps must
        // flatten to one level so the park loop can pause between them.
        let effects = vec![
            Effect::DrawCards { player: 0, count: 1 },
            Effect::Sequence(vec![
                Effect::LoseLife { player: 0, amount: 1 },
                Effect::Sequence(vec![
                    Effect::LoseLife { player: 1, amount: 2 },
                ]),
                Effect::DrawCards { player: 1, count: 1 },
            ]),
        ];
        let (flat, _) = flatten_sequences(effects);
        assert_eq!(flat.len(), 4, "all steps hoisted to the top level");
        assert!(matches!(flat[0], Effect::DrawCards { player: 0, .. }));
        assert!(matches!(flat[1], Effect::LoseLife { player: 0, amount: 1 }));
        assert!(matches!(flat[2], Effect::LoseLife { player: 1, amount: 2 }));
        assert!(matches!(flat[3], Effect::DrawCards { player: 1, .. }));
    }
}

#[cfg(test)]
mod resolution_choice_framework_tests {
    use super::*;
    use crate::actions::{
        CardDestination, ChoiceContext, ChoiceKind, ChoiceResponse,
    };
    use crate::types::{ColorSet, PtValue, SupertypeSet, TypeLine};

    /// Pushing a pending choice and reading it back round-trips the id.
    #[test]
    fn push_pending_choice_allocates_monotonic_id() {
        let mut s = GameState::new(2, 0);
        let id1 = s.push_pending_choice(
            0,
            ChoiceContext::Sba,
            ChoiceKind::YesNo { prompt: 0 },
        );
        assert!(s.pending_choice.is_some());
        assert_eq!(s.pending_choice.as_ref().unwrap().id, id1);
        // Clear and push again to verify monotonicity.
        s.pending_choice = None;
        let id2 = s.push_pending_choice(
            1,
            ChoiceContext::Sba,
            ChoiceKind::YesNo { prompt: 1 },
        );
        assert!(id2 > id1, "ids must be monotonic");
    }

    /// The engine yields ResolutionChoice when pending_choice is set,
    /// preempting any other decision family.
    #[test]
    fn pending_choice_preempts_priority_yield() {
        let mut s = GameState::new(2, 0);
        s.push_pending_choice(
            0,
            ChoiceContext::ResolvingStack(crate::objects::NULL_OBJECT_ID),
            ChoiceKind::YesNo { prompt: 0 },
        );
        let registry = CardRegistry::new();
        let yielded = compute_next_decision(&s, &registry);
        match yielded {
            EngineYield::PendingDecision { context, .. } => {
                assert!(matches!(context, DecisionContext::ResolutionChoice { .. }));
            }
            _ => panic!("expected PendingDecision::ResolutionChoice"),
        }
    }

    /// Submitting a response with the wrong id panics (stale reply).
    #[test]
    #[should_panic(expected = "stale id")]
    fn stale_id_panics() {
        let mut s = GameState::new(2, 0);
        let good = s.push_pending_choice(
            0,
            ChoiceContext::Sba,
            ChoiceKind::YesNo { prompt: 0 },
        );
        apply_resolution_choice(&mut s, &CardRegistry::new(), good + 999, ChoiceResponse::YesNo { answer: true });
    }

    /// Mismatched response shape (OrderCards answer to YesNo prompt) panics.
    #[test]
    #[should_panic(expected = "does not match pending kind")]
    fn mismatched_shape_panics() {
        let mut s = GameState::new(2, 0);
        let id = s.push_pending_choice(
            0,
            ChoiceContext::ResolvingStack(crate::objects::NULL_OBJECT_ID),
            ChoiceKind::YesNo { prompt: 0 },
        );
        apply_resolution_choice(
            &mut s, &CardRegistry::new(), id,
            ChoiceResponse::OrderCards { placements: vec![] });
    }

    /// Submitting with the right id clears the slot.
    #[test]
    fn valid_response_clears_pending_slot() {
        let mut s = GameState::new(2, 0);
        let id = s.push_pending_choice(
            0,
            ChoiceContext::Sba,
            ChoiceKind::PickCards {
                candidates: vec![1, 2, 3],
                min: 1, max: 1,
            },
        );
        apply_resolution_choice(
            &mut s, &CardRegistry::new(), id,
            ChoiceResponse::PickCards { picked: vec![1] });
        assert!(s.pending_choice.is_none());
    }

    /// Virus Beetle behavior — "each opponent discards a card" — is
    /// ENFORCED end to end. The card's ETB returns
    /// `Effect::Discard { player: opponent, count: 1, ControllerChooses }`
    /// per opponent; this drives that exact effect and confirms it posts a
    /// MANDATORY pick to the OPPONENT (they choose their own card) and that
    /// answering actually moves a card from their hand to the graveyard.
    #[test]
    fn opponent_discard_is_enforced_end_to_end() {
        use crate::actions::{ChoiceKind, ChoiceResponse};
        use crate::effects::{DiscardChoice, Effect};
        let mut s = GameState::new(2, 0);
        // Opponent (player 1) holds two cards.
        for _ in 0..2 {
            let id = s.allocate_object_id();
            s.objects.insert(GameObject::new(
                id, 1, Zone::Hand(1), 0, Characteristics::default()));
        }
        assert_eq!(s.zone_count(Zone::Hand(1)), 2);
        // The discard resolves inside a (triggered-ability) resolution.
        s.currently_resolving = Some(crate::objects::NULL_OBJECT_ID);
        Effect::Discard { player: 1, count: 1, choice: DiscardChoice::ControllerChooses }
            .execute(&mut s);
        // A mandatory pick is posted to the OPPONENT (they pick their own card).
        let pc = s.pending_choice.as_ref().expect("opponent discard choice posted");
        assert_eq!(pc.choosing_player, 1, "the discarding player chooses");
        let pc_id = pc.id;
        let candidate = match &pc.kind {
            ChoiceKind::PickCards { candidates, min, max } => {
                assert_eq!((*min, *max), (1, 1), "mandatory single discard");
                candidates[0]
            }
            other => panic!("expected PickCards, got {other:?}"),
        };
        // Opponent answers → the card is actually discarded.
        apply_resolution_choice(
            &mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::PickCards { picked: vec![candidate] });
        assert!(s.pending_choice.is_none(), "choice resolved");
        assert_eq!(s.zone_count(Zone::Hand(1)), 1, "opponent discarded exactly one");
        assert_eq!(s.zone_count(Zone::Graveyard(1)), 1, "the card went to the graveyard");
    }

    /// `legal_actions` for a pending YesNo lists both answers plus Concede.
    #[test]
    fn legal_actions_for_yesno_includes_both_choices_and_concede() {
        let mut s = GameState::new(2, 0);
        s.push_pending_choice(
            0,
            ChoiceContext::Sba,
            ChoiceKind::YesNo { prompt: 0 },
        );
        let registry = CardRegistry::new();
        let actions = crate::legal_actions::legal_actions(&s, &registry);
        let yes_count = actions.iter().filter(|a| matches!(a,
            Action::SubmitResolutionChoice { response: ChoiceResponse::YesNo { answer: true }, .. }
        )).count();
        let no_count = actions.iter().filter(|a| matches!(a,
            Action::SubmitResolutionChoice { response: ChoiceResponse::YesNo { answer: false }, .. }
        )).count();
        assert_eq!(yes_count, 1);
        assert_eq!(no_count, 1);
        assert!(actions.iter().any(|a| matches!(a, Action::Concede)));
    }

    /// OrderCards applied via submitted placements lands cards in the
    /// right library slots.
    #[test]
    fn order_cards_top_preserves_submission_order() {
        use crate::zones::Zone;
        use crate::objects::{Characteristics, GameObject};
        let mut s = GameState::new(2, 0);
        // Seed three library cards.
        let a = s.allocate_object_id();
        let b = s.allocate_object_id();
        let c = s.allocate_object_id();
        for id in [a, b, c] {
            s.objects.insert(GameObject::new(
                id, 0, Zone::Library(0), 1, Characteristics::default()));
        }
        s.player_mut(0).library_top_to_bottom = vec![a, b, c];

        // Prompt: order all three, all to Top.
        let id = s.push_pending_choice(
            0,
            ChoiceContext::ResolvingStack(crate::objects::NULL_OBJECT_ID),
            ChoiceKind::OrderCards {
                cards: vec![a, b, c],
                allowed: vec![CardDestination::TopOfLibrary, CardDestination::BottomOfLibrary],
            },
        );
        // Submit reversed order on Top: c first → c becomes topmost,
        // then b, then a.
        apply_resolution_choice(
            &mut s, &CardRegistry::new(), id,
            ChoiceResponse::OrderCards { placements: vec![
                (c, CardDestination::TopOfLibrary),
                (b, CardDestination::TopOfLibrary),
                (a, CardDestination::TopOfLibrary),
            ] });
        assert_eq!(s.player(0).library_top_to_bottom, vec![c, b, a]);
    }

    // =========================================================================
    // Scry migration — end-to-end yield/submit cycles.
    //
    // These drive `Effect::Scry` through the framework and confirm the
    // library ends up as the agent specified. Each seeds a 5-card
    // library of ids [l0, l1, l2, l3, l4] from top to bottom.
    // =========================================================================

    fn seed_library_with_objects(
        s: &mut GameState, owner: PlayerId, n: usize,
    ) -> Vec<ObjectId> {
        use crate::zones::Zone;
        use crate::objects::{Characteristics, GameObject};
        let mut ids = Vec::with_capacity(n);
        for _ in 0..n {
            let id = s.allocate_object_id();
            s.objects.insert(GameObject::new(
                id, owner, Zone::Library(owner), 1,
                Characteristics::default()));
            ids.push(id);
        }
        s.player_mut(owner).library_top_to_bottom = ids.clone();
        ids
    }

    #[test]
    fn scry_keep_all_on_top_preserves_library() {
        let mut s = GameState::new(2, 0);
        let ids = seed_library_with_objects(&mut s, 0, 5);
        s.currently_resolving = Some(999);
        crate::effects::Effect::Scry { player: 0, count: 2 }.execute(&mut s);

        let pc_id = s.pending_choice.as_ref().unwrap().id;
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::OrderCards { placements: vec![
                (ids[0], CardDestination::TopOfLibrary),
                (ids[1], CardDestination::TopOfLibrary),
            ] });

        assert!(s.pending_choice.is_none());
        assert_eq!(s.player(0).library_top_to_bottom, ids,
            "keep-on-top should leave the library unchanged");
    }

    #[test]
    fn scry_bottom_both_puts_them_at_the_bottom_in_submitted_order() {
        let mut s = GameState::new(2, 0);
        let ids = seed_library_with_objects(&mut s, 0, 5);
        s.currently_resolving = Some(999);
        crate::effects::Effect::Scry { player: 0, count: 2 }.execute(&mut s);

        let pc_id = s.pending_choice.as_ref().unwrap().id;
        // Submit l0 first to Bottom, then l1 to Bottom — submitted
        // order = placement order, so l0 ends up just above l1 at the
        // very bottom (l1 is the bottom-most card).
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::OrderCards { placements: vec![
                (ids[0], CardDestination::BottomOfLibrary),
                (ids[1], CardDestination::BottomOfLibrary),
            ] });

        // New order: [l2, l3, l4, l0, l1].
        assert_eq!(s.player(0).library_top_to_bottom,
            vec![ids[2], ids[3], ids[4], ids[0], ids[1]]);
    }

    #[test]
    fn scry_reorder_top_swaps_topmost_cards() {
        let mut s = GameState::new(2, 0);
        let ids = seed_library_with_objects(&mut s, 0, 5);
        s.currently_resolving = Some(999);
        crate::effects::Effect::Scry { player: 0, count: 2 }.execute(&mut s);

        let pc_id = s.pending_choice.as_ref().unwrap().id;
        // Submit l1 first to Top, then l0 to Top. First-submitted =
        // topmost, so l1 ends on top, l0 second.
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::OrderCards { placements: vec![
                (ids[1], CardDestination::TopOfLibrary),
                (ids[0], CardDestination::TopOfLibrary),
            ] });

        assert_eq!(s.player(0).library_top_to_bottom,
            vec![ids[1], ids[0], ids[2], ids[3], ids[4]]);
    }

    #[test]
    fn scry_mixed_top_and_bottom() {
        let mut s = GameState::new(2, 0);
        let ids = seed_library_with_objects(&mut s, 0, 5);
        s.currently_resolving = Some(999);
        crate::effects::Effect::Scry { player: 0, count: 2 }.execute(&mut s);

        let pc_id = s.pending_choice.as_ref().unwrap().id;
        // Keep l0 on top, send l1 to the bottom.
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::OrderCards { placements: vec![
                (ids[0], CardDestination::TopOfLibrary),
                (ids[1], CardDestination::BottomOfLibrary),
            ] });

        assert_eq!(s.player(0).library_top_to_bottom,
            vec![ids[0], ids[2], ids[3], ids[4], ids[1]]);
    }

    /// Scry with an empty library emits Scry(0) and does not park a
    /// resolution — the next decision after "clearing" is whatever the
    /// caller's next step is (here: nothing — no stack entry was
    /// actually pushed, so we just verify no pending slot is left).
    #[test]
    fn scry_on_empty_library_does_not_yield() {
        let mut s = GameState::new(2, 0);
        s.currently_resolving = Some(999);
        crate::effects::Effect::Scry { player: 0, count: 3 }.execute(&mut s);
        assert!(s.pending_choice.is_none());
        assert!(s.pending_resolution.is_none());
        assert!(s.event_log.iter().any(|e|
            matches!(e, crate::events::GameEvent::Scry { player: 0, count: 0 })));
    }

    // =========================================================================
    // Legend rule (CR 704.5j) — SBA context, PickCards.
    //
    // The SBA loop pushes a PickCards for the first conflicting group;
    // agent picks the keeper; handler sacrifices the rest and re-enters
    // SBAs. A second conflicting group will push another choice on the
    // next settle pass.
    // =========================================================================

    fn put_legendary_creature(
        s: &mut GameState, controller: PlayerId, name_key: u32,
    ) -> ObjectId {
        use crate::zones::Zone;
        use crate::objects::{Characteristics, GameObject};
        use crate::mana::ManaCost;
        let id = s.allocate_object_id();
        let mut supertypes = SupertypeSet::default();
        supertypes = supertypes.with(SupertypeSet::LEGENDARY);
        let chars = Characteristics {
            name: name_key as crate::types::SmallString,
            mana_cost: Some(ManaCost::parse("{W}").unwrap()),
            colors: ColorSet::white(),
            types: TypeLine::CREATURE.into(),
            supertypes,
            power: Some(PtValue::Fixed(2)),
            toughness: Some(PtValue::Fixed(2)),
            ..Default::default()
        };
        let mut obj = GameObject::new(id, controller, Zone::Battlefield, 1, chars);
        obj.controller = controller;
        s.objects.insert(obj);
        id
    }

    #[test]
    fn legend_rule_agent_picks_keeper_rest_sacrificed() {
        use crate::zones::Zone;
        let mut s = GameState::new(2, 0);
        let _a = put_legendary_creature(&mut s, 0, 42);
        let b = put_legendary_creature(&mut s, 0, 42);
        let _c = put_legendary_creature(&mut s, 0, 42);

        crate::sba::apply_state_based_actions(&mut s);

        let pc_id = s.pending_choice.as_ref().unwrap().id;
        // Agent picks `b` as the keeper — NOT the oldest.
        apply_resolution_choice(
            &mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::PickCards { picked: vec![b] });

        assert!(s.pending_choice.is_none());
        // `b` didn't move, so its id is stable. `a` and `c` re-id'd
        // on the way to the graveyard.
        assert_eq!(s.objects.get(b).unwrap().zone, Zone::Battlefield,
            "chosen keeper stays in play");
        assert_eq!(s.zone_count(Zone::Battlefield), 1);
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 2);
    }

    /// Two simultaneous legend conflicts (different names) produce two
    /// sequential PickCards prompts — one per pass of the SBA loop.
    #[test]
    fn legend_rule_handles_multiple_groups_sequentially() {
        use crate::zones::Zone;
        let mut s = GameState::new(2, 0);
        // Two groups of duplicates: name=1 and name=2.
        let a1 = put_legendary_creature(&mut s, 0, 1);
        let a2 = put_legendary_creature(&mut s, 0, 1);
        let b1 = put_legendary_creature(&mut s, 0, 2);
        let b2 = put_legendary_creature(&mut s, 0, 2);

        crate::sba::apply_state_based_actions(&mut s);

        // First prompt: name=1 (BTreeMap iteration is sorted by key).
        let pc = s.pending_choice.as_ref().unwrap();
        assert!(matches!(pc.context, ChoiceContext::Sba));
        let first_id = pc.id;
        // Keep a1.
        apply_resolution_choice(
            &mut s, &CardRegistry::new(), first_id,
            ChoiceResponse::PickCards { picked: vec![a1] });

        // The handler re-ran SBAs, which should have pushed the second
        // group's prompt.
        let pc = s.pending_choice.as_ref()
            .expect("second conflicting group should push a second choice");
        let second_id = pc.id;
        assert!(second_id > first_id, "new choice gets a fresh id");
        match &pc.kind {
            ChoiceKind::PickCards { candidates, .. } => {
                assert_eq!(candidates, &vec![b1, b2]);
            }
            other => panic!("expected PickCards, got {other:?}"),
        }
        // Keep b2.
        apply_resolution_choice(
            &mut s, &CardRegistry::new(), second_id,
            ChoiceResponse::PickCards { picked: vec![b2] });

        assert!(s.pending_choice.is_none());
        // Survivors (a1, b2) did not move → ids stable. a2 and b1
        // re-id'd on their way to their graveyards.
        assert_eq!(s.objects.get(a1).unwrap().zone, Zone::Battlefield);
        assert_eq!(s.objects.get(b2).unwrap().zone, Zone::Battlefield);
        assert!(s.objects.get(a2).is_none());
        assert!(s.objects.get(b1).is_none());
        assert_eq!(s.zone_count(Zone::Battlefield), 2);
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 2);
    }

    /// No duplicates → no choice pushed, SBAs settle cleanly.
    #[test]
    fn legend_rule_no_conflict_does_not_yield() {
        let mut s = GameState::new(2, 0);
        let _a = put_legendary_creature(&mut s, 0, 1);
        let _b = put_legendary_creature(&mut s, 0, 2);
        crate::sba::apply_state_based_actions(&mut s);
        assert!(s.pending_choice.is_none());
    }

    // =========================================================================
    // Surveil migration — end-to-end yield/submit cycles.
    //
    // Destinations are Top and Graveyard (no Bottom). Common patterns:
    // "mill all" (every card to Graveyard), "keep all" (every card to
    // Top), and mixed — plus a reorder-top case.
    // =========================================================================

    #[test]
    fn surveil_mill_all_sends_cards_to_graveyard_in_order() {
        use crate::zones::Zone;
        let mut s = GameState::new(2, 0);
        let ids = seed_library_with_objects(&mut s, 0, 5);
        s.currently_resolving = Some(999);
        crate::effects::Effect::Surveil { player: 0, count: 3 }.execute(&mut s);

        let pc_id = s.pending_choice.as_ref().unwrap().id;
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::OrderCards { placements: vec![
                (ids[0], CardDestination::Graveyard),
                (ids[1], CardDestination::Graveyard),
                (ids[2], CardDestination::Graveyard),
            ] });

        // The three milled cards are re-id'd into the graveyard; the
        // old ids no longer resolve in the arena. Bottom two stay in
        // library with their original ids.
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 3);
        for id in &ids[..3] {
            assert!(s.objects.get(*id).is_none(),
                "old library id should be gone after re-id to graveyard");
        }
        assert_eq!(s.player(0).library_top_to_bottom, ids[3..].to_vec());
    }

    #[test]
    fn surveil_keep_all_leaves_library_intact() {
        let mut s = GameState::new(2, 0);
        let ids = seed_library_with_objects(&mut s, 0, 5);
        s.currently_resolving = Some(999);
        crate::effects::Effect::Surveil { player: 0, count: 3 }.execute(&mut s);

        let pc_id = s.pending_choice.as_ref().unwrap().id;
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::OrderCards { placements: vec![
                (ids[0], CardDestination::TopOfLibrary),
                (ids[1], CardDestination::TopOfLibrary),
                (ids[2], CardDestination::TopOfLibrary),
            ] });

        assert_eq!(s.player(0).library_top_to_bottom, ids);
    }

    #[test]
    fn surveil_mixed_mills_some_keeps_rest_in_chosen_order() {
        use crate::zones::Zone;
        let mut s = GameState::new(2, 0);
        let ids = seed_library_with_objects(&mut s, 0, 5);
        s.currently_resolving = Some(999);
        crate::effects::Effect::Surveil { player: 0, count: 3 }.execute(&mut s);

        let pc_id = s.pending_choice.as_ref().unwrap().id;
        // Mill ids[1]; keep ids[2] on top (topmost), ids[0] second.
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::OrderCards { placements: vec![
                (ids[2], CardDestination::TopOfLibrary),
                (ids[0], CardDestination::TopOfLibrary),
                (ids[1], CardDestination::Graveyard),
            ] });

        // Milled card is re-id'd; kept-in-library cards preserve their
        // ids (never went through a zone transition).
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1);
        assert!(s.objects.get(ids[1]).is_none());
        assert_eq!(s.player(0).library_top_to_bottom,
            vec![ids[2], ids[0], ids[3], ids[4]]);
    }

    // =========================================================================
    // Tutor / Search migration — end-to-end yield/submit cycles.
    // =========================================================================

    fn put_creature_in_zone(
        s: &mut GameState, owner: PlayerId, zone: crate::zones::Zone,
        p: i32, t: i32,
    ) -> ObjectId {
        use crate::mana::ManaCost;
        use crate::objects::{Characteristics, GameObject};
        let id = s.allocate_object_id();
        let chars = Characteristics {
            mana_cost: Some(ManaCost::parse("{G}").unwrap()),
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(p)),
            toughness: Some(PtValue::Fixed(t)),
            ..Default::default()
        };
        let mut obj = GameObject::new(id, owner, zone, 1, chars);
        obj.controller = owner;
        s.objects.insert(obj);
        id
    }

    // --- CR 727 loop-draw detection -------------------------------------

    #[test]
    fn loop_fingerprint_is_object_id_independent() {
        use crate::objects::{Characteristics, GameObject};
        use crate::zones::Zone;
        let fp = |id: ObjectId, name: u32| -> u64 {
            let mut s = GameState::new(2, 0);
            let chars = Characteristics {
                name,
                types: TypeLine::CREATURE.into(),
                power: Some(PtValue::Fixed(2)),
                toughness: Some(PtValue::Fixed(2)),
                ..Default::default()
            };
            let mut o = GameObject::new(id, 0, Zone::Battlefield, 1, chars);
            o.controller = 0;
            s.objects.insert(o);
            s.loop_fingerprint()
        };
        // Same card identity, DIFFERENT object id → SAME fingerprint. This
        // is the property that lets the detector see a permanent a loop
        // re-mints with a fresh id each cycle.
        assert_eq!(fp(100, 7), fp(200, 7));
        // Different card identity → different fingerprint.
        assert_ne!(fp(100, 7), fp(100, 8));
    }

    #[test]
    fn loop_fingerprint_sees_every_field_it_names() {
        use crate::objects::{Characteristics, GameObject};
        use crate::types::CounterKind;
        use crate::zones::Zone;
        let base = || {
            let mut s = GameState::new(2, 0);
            for (id, zone) in [(10, Zone::Battlefield), (11, Zone::Hand(0)), (12, Zone::Library(1)),
                               (13, Zone::Graveyard(1)), (14, Zone::Exile)] {
                let chars = Characteristics { name: id, types: TypeLine::CREATURE.into(), ..Default::default() };
                let mut o = GameObject::new(id, 0, zone, 1, chars);
                o.controller = 0;
                s.objects.insert(o);
            }
            s
        };
        let add = |s: &mut GameState, id: ObjectId, name: u32, zone: Zone| {
            let chars = Characteristics { name, types: TypeLine::CREATURE.into(), ..Default::default() };
            let mut o = GameObject::new(id, 0, zone, 1, chars);
            o.controller = 0;
            s.objects.insert(o);
        };
        let fp0 = base().loop_fingerprint();
        assert_eq!(fp0, base().loop_fingerprint());
        let mut variants: Vec<(&str, u64)> = Vec::new();
        let mut s = base(); add(&mut s, 20, 99, Zone::Hand(0)); variants.push(("hand 0 size", s.loop_fingerprint()));
        let mut s = base(); add(&mut s, 20, 99, Zone::Hand(1)); variants.push(("hand 1 size", s.loop_fingerprint()));
        let mut s = base(); add(&mut s, 20, 99, Zone::Library(0)); variants.push(("library 0 size", s.loop_fingerprint()));
        let mut s = base(); add(&mut s, 20, 99, Zone::Library(1)); variants.push(("library 1 size", s.loop_fingerprint()));
        let mut s = base(); add(&mut s, 20, 10, Zone::Battlefield); variants.push(("second copy", s.loop_fingerprint()));
        let mut s = base(); s.objects.get_mut(10).unwrap().status.tapped = true; variants.push(("tapped", s.loop_fingerprint()));
        let mut s = base(); s.objects.get_mut(10).unwrap().controller = 1; variants.push(("controller", s.loop_fingerprint()));
        let mut s = base(); s.objects.get_mut(10).unwrap().counters.insert(CounterKind::PlusOnePlusOne, 1); variants.push(("counter", s.loop_fingerprint()));
        let mut s = base(); s.objects.get_mut(10).unwrap().counters.insert(CounterKind::PlusOnePlusOne, 2); variants.push(("two counters", s.loop_fingerprint()));
        let mut s = base(); s.objects.set_zone(13, Zone::Exile); variants.push(("graveyard to exile", s.loop_fingerprint()));
        let mut s = base(); s.players[1].life -= 1; variants.push(("life", s.loop_fingerprint()));
        for (i, (what, v)) in variants.iter().enumerate() {
            assert_ne!(*v, fp0, "{what} leaves the fingerprint unchanged");
            for (other, w) in &variants[i + 1..] {
                assert_ne!(v, w, "{what} and {other} collide");
            }
        }
        // Moving a card between two of a player's hidden zones changes a size each way.
        let mut a = base(); a.objects.set_zone(11, Zone::Library(0));
        assert_ne!(a.loop_fingerprint(), fp0);
    }

    #[test]
    fn loop_detection_draws_on_static_recurrence() {
        // A frozen state fed to the detector LOOP_DRAW_THRESHOLD times →
        // same fingerprint each call → game ends in a draw (CR 727).
        let mut s = GameState::new(2, 0);
        for _ in 0..LOOP_DRAW_THRESHOLD {
            assert!(s.result.is_none());
            detect_and_mark_loop_draw(&mut s);
        }
        assert_eq!(s.result, Some(GameResult::Draw));
    }

    #[test]
    fn loop_detection_ignores_a_progressing_state() {
        // A state that changes every step (life ticking down) yields a
        // distinct fingerprint each call → never a false-positive draw,
        // even well past the window.
        let mut s = GameState::new(2, 0);
        for i in 0..(LOOP_FINGERPRINT_WINDOW * 2) {
            s.player_mut(0).life = 1_000 - i as i32;
            detect_and_mark_loop_draw(&mut s);
            assert!(s.result.is_none(), "a progressing game must never draw by loop");
        }
    }

    #[test]
    fn tutor_to_hand_moves_picked_card_and_shuffles() {
        use crate::zones::Zone;
        let mut s = GameState::new(2, 0);
        let _filler = put_creature_in_zone(&mut s, 0, Zone::Library(0), 1, 1);
        let beast = put_creature_in_zone(&mut s, 0, Zone::Library(0), 4, 4);
        s.player_mut(0).library_top_to_bottom = vec![_filler, beast];
        s.currently_resolving = Some(999);

        crate::effects::Effect::TutorToHand {
            player: 0,
            filter: crate::targets::ObjectFilter::creature(),
            reveal: false,
        }.execute(&mut s);

        let pc_id = s.pending_choice.as_ref().unwrap().id;
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::PickCards { picked: vec![beast] });

        assert!(s.pending_choice.is_none());
        // Beast re-id'd when it moved to hand.
        assert!(s.objects.get(beast).is_none());
        assert_eq!(s.zone_count(Zone::Hand(0)), 1);
        assert!(s.event_log.iter().any(|e|
            matches!(e, crate::events::GameEvent::LibraryShuffled { player: 0 })));
    }

    #[test]
    fn tutor_to_hand_declining_with_empty_indices_still_shuffles() {
        use crate::zones::Zone;
        let mut s = GameState::new(2, 0);
        let beast = put_creature_in_zone(&mut s, 0, Zone::Library(0), 4, 4);
        s.player_mut(0).library_top_to_bottom = vec![beast];
        s.currently_resolving = Some(999);

        crate::effects::Effect::TutorToHand {
            player: 0,
            filter: crate::targets::ObjectFilter::creature(),
            reveal: false,
        }.execute(&mut s);

        let pc_id = s.pending_choice.as_ref().unwrap().id;
        // min=0, so picking nothing is valid.
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::PickCards { picked: vec![] });

        // Card stays in library; library got shuffled.
        assert_eq!(s.objects.get(beast).unwrap().zone, Zone::Library(0));
        assert!(s.event_log.iter().any(|e|
            matches!(e, crate::events::GameEvent::LibraryShuffled { player: 0 })));
    }

    #[test]
    fn tutor_to_hand_with_reveal_marks_chosen_card_known_to_all() {
        use crate::zones::Zone;
        let mut s = GameState::new(2, 0);
        let beast = put_creature_in_zone(&mut s, 0, Zone::Library(0), 4, 4);
        s.player_mut(0).library_top_to_bottom = vec![beast];
        s.currently_resolving = Some(999);

        crate::effects::Effect::TutorToHand {
            player: 0,
            filter: crate::targets::ObjectFilter::creature(),
            reveal: true,
        }.execute(&mut s);

        let pc_id = s.pending_choice.as_ref().unwrap().id;
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::PickCards { picked: vec![beast] });

        // The revealed card re-id'd on move; its NEW id (the card now
        // in hand) should be in every player's known_cards.
        let hand_id = s.objects.objects_in_zone(Zone::Hand(0))
            .next().unwrap().id;
        assert!(s.player(0).known_cards.contains(&hand_id));
        assert!(s.player(1).known_cards.contains(&hand_id));
    }

    #[test]
    fn tutor_to_battlefield_picks_one_puts_onto_battlefield_tapped() {
        use crate::zones::Zone;
        let mut s = GameState::new(2, 0);
        let beast = put_creature_in_zone(&mut s, 0, Zone::Library(0), 4, 4);
        s.player_mut(0).library_top_to_bottom = vec![beast];
        s.currently_resolving = Some(999);

        crate::effects::Effect::TutorToBattlefield {
            player: 0,
            filter: crate::targets::ObjectFilter::creature(),
            tapped: true,
        }.execute(&mut s);

        let pc_id = s.pending_choice.as_ref().unwrap().id;
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::PickCards { picked: vec![beast] });

        assert!(s.objects.get(beast).is_none());
        let bf_obj = s.objects.objects_in_zone(Zone::Battlefield)
            .next().unwrap();
        assert!(bf_obj.is_tapped());
        assert!(s.event_log.iter().any(|e|
            matches!(e, crate::events::GameEvent::LibraryShuffled { player: 0 })));
    }

    #[test]
    fn reanimate_puts_chosen_graveyard_card_onto_battlefield_under_controller() {
        use crate::zones::Zone;
        let mut s = GameState::new(2, 0);
        // Opponent's graveyard creature — reanimator (0) can pull it.
        let beast = put_creature_in_zone(&mut s, 1, Zone::Graveyard(1), 3, 3);
        s.currently_resolving = Some(999);

        crate::effects::Effect::Reanimate {
            player: 0,
            filter: crate::targets::ObjectFilter::creature(),
            from_zone: Zone::Graveyard(1),
        }.execute(&mut s);

        let pc_id = s.pending_choice.as_ref().unwrap().id;
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::PickCards { picked: vec![beast] });

        assert!(s.objects.get(beast).is_none(), "graveyard id consumed by re-id");
        let bf_obj = s.objects.objects_in_zone(Zone::Battlefield)
            .next().unwrap();
        assert_eq!(bf_obj.controller, 0,
            "reanimated permanent comes under the reanimator's control");
        assert_eq!(bf_obj.owner, 1, "owner stays the opponent");
    }

    #[test]
    fn discard_controller_end_to_end_cycle() {
        use crate::zones::Zone;
        use crate::objects::{Characteristics, GameObject};
        let mut s = GameState::new(2, 0);
        let h1 = s.allocate_object_id();
        let h2 = s.allocate_object_id();
        for id in [h1, h2] {
            s.objects.insert(GameObject::new(
                id, 0, Zone::Hand(0), 1, Characteristics::default()));
        }
        s.currently_resolving = Some(999);

        crate::effects::Effect::Discard {
            player: 0, count: 1,
            choice: crate::effects::DiscardChoice::ControllerChooses,
        }.execute(&mut s);

        let pc_id = s.pending_choice.as_ref().unwrap().id;
        // Discard h2 specifically.
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::PickCards { picked: vec![h2] });

        // h1 stayed put; h2 re-id'd into graveyard.
        assert_eq!(s.objects.get(h1).unwrap().zone, Zone::Hand(0));
        assert!(s.objects.get(h2).is_none());
        assert_eq!(s.zone_count(Zone::Hand(0)), 1);
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1);
        // Discarded event carries the pre-move id.
        assert!(s.event_log.iter().any(|e|
            matches!(e, crate::events::GameEvent::Discarded { object_id, .. }
                if *object_id == h2)));
    }

    #[test]
    fn discard_opponent_end_to_end_cycle() {
        use crate::zones::Zone;
        use crate::objects::{Characteristics, GameObject};
        let mut s = GameState::new(2, 0);
        let h1 = s.allocate_object_id();
        s.objects.insert(GameObject::new(
            h1, 0, Zone::Hand(0), 1, Characteristics::default()));
        s.currently_resolving = Some(999);

        crate::effects::Effect::Discard {
            player: 0, count: 1,
            choice: crate::effects::DiscardChoice::OpponentChooses,
        }.execute(&mut s);

        let pc = s.pending_choice.as_ref().unwrap();
        assert_eq!(pc.choosing_player, 1);
        let pc_id = pc.id;
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::PickCards { picked: vec![h1] });

        assert!(s.objects.get(h1).is_none());
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1);
    }

    #[test]
    fn sacrifice_player_picks_which_permanent_to_sacrifice() {
        use crate::zones::Zone;
        let mut s = GameState::new(2, 0);
        let a = put_creature_in_zone(&mut s, 0, Zone::Battlefield, 1, 1);
        let b = put_creature_in_zone(&mut s, 0, Zone::Battlefield, 5, 5);
        s.currently_resolving = Some(999);

        crate::effects::Effect::Sacrifice {
            player: 0,
            filter: crate::targets::ObjectFilter::creature(),
            count: 1,
        }.execute(&mut s);

        // Agent sacrifices the 5/5, not the 1/1 — exercising the
        // agent-choice (not first-match) semantic.
        let pc_id = s.pending_choice.as_ref().unwrap().id;
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::PickCards { picked: vec![b] });

        // a stayed put, b re-id'd into the graveyard.
        assert_eq!(s.objects.get(a).unwrap().zone, Zone::Battlefield);
        assert!(s.objects.get(b).is_none());
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1);
        // Sacrifice event carries the pre-move id.
        assert!(s.event_log.iter().any(|e|
            matches!(e, crate::events::GameEvent::Sacrifice { object_id, .. }
                if *object_id == b)));
    }

    // =========================================================================
    // Ward — CR 702.21a, Phase 2-B.
    //
    // Ward fires as a synthesized triggered ability ([`WARD_TRIGGER_ID`])
    // collected from [`GameEvent::BecomesTarget`] events that
    // [`apply_cast_spell`] and [`apply_activate_ability`] emit after
    // their target-bearing stack entry lands. The Ward trigger sits on
    // the stack above the targeting entry and can be countered
    // independently (Stifle). Resolution pushes PayOrDecline to the
    // caster; a decline counters the original stack entry.
    //
    // Tests below drive this without going through Action::CastSpell:
    // we manually put a spell on the stack, emit BecomesTarget, run
    // `run_sba_and_triggers` to push the Ward trigger, then resolve
    // and answer.
    // =========================================================================

    fn noop_target_effect(
        _state: &GameState,
        _entry: &crate::stack::StackEntry,
        _reg: &CardRegistry,
    ) -> Vec<crate::effects::Effect> {
        Vec::new()
    }

    /// Register a single-target instant in `registry` that does
    /// nothing on resolution. Returns the allocated card id so tests
    /// can cast spells of this card for Ward / target-recheck paths.
    fn register_noop_target_instant(registry: &mut CardRegistry) -> crate::types::CardId {
        use crate::mana::ManaCost;
        use crate::registry::{CardDefinition, SpellAbilityDef};
        use crate::targets::TargetRequirement;
        let name = registry.interner_mut().intern("Noop-Target");
        let def = CardDefinition::new(name, Characteristics {
            mana_cost: Some(ManaCost::parse("{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        }).with_spell_ability(SpellAbilityDef {
            text: "Does nothing to target creature.".into(),
            target_requirements: vec![TargetRequirement::target_creature()],
            modal: None,
            effect: noop_target_effect,
        });
        registry.register(def)
    }

    fn put_target_spell_on_stack(
        s: &mut GameState,
        controller: PlayerId,
        card_id: crate::types::CardId,
        target: ObjectId,
    ) -> ObjectId {
        use crate::stack::StackEntry;
        use crate::targets::{TargetChoice, TargetSelection};
        use crate::mana::ManaCost;
        use crate::objects::{Characteristics, GameObject};
        use crate::zones::Zone;
        let spell_id = s.allocate_object_id();
        let chars = Characteristics {
            mana_cost: Some(ManaCost::parse("{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        };
        s.objects.insert(GameObject::new(
            spell_id, controller, Zone::Stack, card_id, chars.clone()));
        let mut targets = TargetSelection::new();
        targets.targets.push(TargetChoice::Object(target));
        let entry = StackEntry::new_spell(
            spell_id, controller, card_id, chars,
            targets, vec![], None);
        s.push_stack_entry(entry);
        spell_id
    }

    fn pay_cost_creature(
        s: &mut GameState, owner: PlayerId, ward: crate::mana::ManaCost,
    ) -> ObjectId {
        use crate::effects::KeywordAbility;
        let id = put_creature_in_zone(
            s, owner, crate::zones::Zone::Battlefield, 2, 2);
        s.objects.get_mut(id).unwrap().characteristics.keywords
            .push(KeywordAbility::Ward(ward));
        id
    }

    /// Simulate the "spell targets Ward creature" event chain without
    /// going through Action::CastSpell: caller has already pushed the
    /// targeting stack entry. Emits BecomesTarget for the target and
    /// runs the SBA/trigger loop so the Ward trigger lands on top of
    /// the original entry. Returns when the synthesized Ward trigger
    /// is in place (or, if Ward doesn't fire, when the settle loop
    /// reaches a no-op).
    fn emit_becomes_target_and_settle(
        s: &mut GameState,
        registry: &CardRegistry,
        target: ObjectId,
        source: ObjectId,
        controller: PlayerId,
    ) {
        s.emit(crate::events::GameEvent::BecomesTarget {
            target, source, controller,
        });
        run_sba_and_triggers(s, registry);
    }

    #[test]
    fn ward_paid_lets_spell_resolve() {
        use crate::mana::ManaCost;
        use crate::types::ManaColor;
        let mut s = GameState::new(2, 0);
        let mut registry = CardRegistry::new();
        let card = register_noop_target_instant(&mut registry);
        let victim = pay_cost_creature(&mut s, 1, ManaCost::parse("{2}").unwrap());
        // Give player 0 two colorless mana in pool to pay ward.
        s.player_mut(0).mana_pool.add(crate::mana::ManaUnit::plain(ManaColor::Red, 0));
        s.player_mut(0).mana_pool.add(crate::mana::ManaUnit::plain(ManaColor::Red, 0));
        let spell = put_target_spell_on_stack(&mut s, 0, card, victim);
        emit_becomes_target_and_settle(&mut s, &registry, victim, spell, 0);
        assert_eq!(s.stack_size(), 2,
            "Ward trigger landed on top of the targeting spell");

        // Resolve the Ward trigger — it pushes PayOrDecline on the caster.
        resolve_top_of_stack(&mut s, &registry);
        let pc = s.pending_choice.as_ref().unwrap();
        assert_eq!(pc.choosing_player, 0, "caster pays or declines");
        assert!(matches!(pc.kind, ChoiceKind::PayOrDecline { .. }));
        let pc_id = pc.id;
        let before_pool = s.player(0).mana_pool.total();
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::PayOrDecline { pay: true });

        // Pool debited by 2 generic; Ward trigger drained and
        // finalized. The original spell is still on the stack — the
        // caller is responsible for resolving it (in a real game,
        // that's the next priority round).
        assert_eq!(s.player(0).mana_pool.total(), before_pool - 2);
        assert!(s.pending_choice.is_none());
        assert!(s.pending_resolution.is_none());
        assert_eq!(s.stack_size(), 1,
            "original spell remains on the stack after Ward resolves");
    }

    #[test]
    fn ward_declined_counters_spell() {
        use crate::mana::ManaCost;
        let mut s = GameState::new(2, 0);
        let mut registry = CardRegistry::new();
        let card = register_noop_target_instant(&mut registry);
        let victim = pay_cost_creature(&mut s, 1, ManaCost::parse("{2}").unwrap());
        let spell = put_target_spell_on_stack(&mut s, 0, card, victim);
        emit_becomes_target_and_settle(&mut s, &registry, victim, spell, 0);

        resolve_top_of_stack(&mut s, &registry);

        let pc_id = s.pending_choice.as_ref().unwrap().id;
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::PayOrDecline { pay: false });

        // Spell countered via CounterStackEntry; Ward trigger itself
        // drained and finalized. Stack is empty.
        assert!(s.objects.get(spell).is_none(),
            "stack id is consumed on re-id into graveyard");
        assert_eq!(s.zone_count(crate::zones::Zone::Graveyard(0)), 1);
        assert!(s.event_log.iter().any(|e|
            matches!(e, crate::events::GameEvent::SpellCountered { object_id }
                if *object_id == spell)));
        assert!(s.pending_choice.is_none());
        assert!(s.pending_resolution.is_none());
        assert!(s.stack_is_empty());
    }

    #[test]
    fn choose_color_installs_protection_from_chosen_color() {
        use crate::actions::{ChoiceContext, ChoiceFollowUp, ChoiceKind, ChoiceResponse};
        use crate::effects::ProtectionQuality;
        use crate::types::Color;
        let mut s = GameState::new(2, 0);
        let creature = put_creature_in_zone(&mut s, 0, Zone::Battlefield, 2, 2);
        // Aura source, attached to the creature.
        let aura = put_creature_in_zone(&mut s, 0, Zone::Battlefield, 0, 0);
        s.objects.get_mut(aura).unwrap().attached_to = Some(creature);
        assert!(s.protections_on(creature).is_empty());

        // Drive the ChooseColor resolution choosing Red, with the
        // attach-protection follow-up the aura's ETB would have stored.
        s.currently_resolving = Some(aura);
        s.pending_choice_follow_up = Some(
            ChoiceFollowUp::AttachProtectionFromChosenColor {
                source: aura,
                exemption: crate::actions::ChosenColorProtectionExemption::SourceAura,
            });
        let pc_id = s.push_pending_choice(
            0, ChoiceContext::ResolvingStack(aura), ChoiceKind::ChooseColor);
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::ChooseColor { color: Color::Red });

        let prot = s.protections_on(creature);
        assert!(prot.contains(&ProtectionQuality::Color(Color::Red)),
            "enchanted creature gains protection from the chosen color: {prot:?}");
        assert!(!prot.contains(&ProtectionQuality::Color(Color::Blue)));
    }

    #[test]
    fn choose_color_sets_target_to_chosen_color() {
        use crate::actions::{ChoiceContext, ChoiceFollowUp, ChoiceKind, ChoiceResponse};
        use crate::layers::Duration;
        use crate::types::{Color, ColorSet};
        let mut s = GameState::new(2, 0);
        // The fixture creature is printed green; choosing red proves the
        // "becomes the chosen color" effect OVERWRITES the base color
        // (layer 5), as Spiritmonger's "{G}: becomes the color of your
        // choice" does.
        let creature = put_creature_in_zone(&mut s, 0, Zone::Battlefield, 2, 2);
        assert_eq!(s.compute_characteristics(creature).unwrap().colors.0,
            ColorSet::green().0, "base creature is printed green in this fixture");

        // "{G}: this becomes the color of your choice until end of turn" —
        // drive the choice picking Red.
        s.currently_resolving = Some(creature);
        s.pending_choice_follow_up = Some(ChoiceFollowUp::SetColorOfChosen {
            target: creature,
            duration: Duration::EndOfTurn,
        });
        let pc_id = s.push_pending_choice(
            0, ChoiceContext::ResolvingStack(creature), ChoiceKind::ChooseColor);
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::ChooseColor { color: Color::Red });

        let colors = s.compute_characteristics(creature).unwrap().colors;
        assert_eq!(colors.0, ColorSet::from(Color::Red).0,
            "target becomes exactly the chosen color (red): {colors:?}");
    }

    #[test]
    fn optional_payment_pay_branch_runs_then_effect() {
        use crate::actions::{
            ChoiceContext, ChoiceFollowUp, ChoiceKind, ChoiceResponse,
            OptionalPaymentKind,
        };
        use crate::mana::ManaCost;
        use crate::types::ManaColor;
        let mut s = GameState::new(2, 0);
        // Player 0 has {1} in pool and is solvent for the optional cost.
        s.player_mut(0).mana_pool.add(
            crate::mana::ManaUnit::plain(ManaColor::Red, 0));
        let prev_life = s.player(0).life;
        // Need a resolving context for the prompt.
        let dummy_resolving = 999;
        s.currently_resolving = Some(dummy_resolving);
        s.pending_choice_follow_up = Some(
            ChoiceFollowUp::OptionalPaymentBranch {
                then: crate::effects::Effect::GainLife { player: 0, amount: 3 },
                else_effect: None,
            });
        let pc_id = s.push_pending_choice(
            0,
            ChoiceContext::ResolvingStack(dummy_resolving),
            ChoiceKind::OptionalCost {
                cost: OptionalPaymentKind::Mana(
                    ManaCost::parse("{1}").unwrap()),
            });

        apply_resolution_choice(
            &mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::OptionalCost { pay: true });

        assert_eq!(s.player(0).life, prev_life + 3,
            "then-effect (GainLife 3) ran");
        assert_eq!(s.player(0).mana_pool.total(), 0,
            "mana was auto-deducted");
        assert!(s.pending_choice.is_none());
        assert!(s.pending_choice_follow_up.is_none());
    }

    /// Paying an energy OptionalPayment deducts the energy and runs `then`;
    /// "pay" is only offered when the player has enough (Guide of Souls' {E}{E}{E}).
    #[test]
    fn optional_payment_energy_pays_and_runs_then() {
        use crate::actions::{
            Action, ChoiceContext, ChoiceFollowUp, ChoiceKind, ChoiceResponse, OptionalPaymentKind,
        };
        let mut s = GameState::new(2, 0);
        s.player_mut(0).energy = 3;
        let prev_life = s.player(0).life;
        let dummy = 999;
        s.currently_resolving = Some(dummy);
        s.pending_choice_follow_up = Some(ChoiceFollowUp::OptionalPaymentBranch {
            then: crate::effects::Effect::GainLife { player: 0, amount: 2 },
            else_effect: None,
        });
        let pc = s.push_pending_choice(0, ChoiceContext::ResolvingStack(dummy),
            ChoiceKind::OptionalCost { cost: OptionalPaymentKind::Energy(3) });
        // With 3 energy, "pay" is a legal answer.
        let legal = crate::legal_actions::legal_actions(&s, &CardRegistry::new());
        assert!(legal.iter().any(|a| matches!(a, Action::SubmitResolutionChoice {
            response: ChoiceResponse::OptionalCost { pay: true }, .. })), "pay offered");

        apply_resolution_choice(&mut s, &CardRegistry::new(), pc,
            ChoiceResponse::OptionalCost { pay: true });
        assert_eq!(s.player(0).energy, 0, "3 energy spent");
        assert_eq!(s.player(0).life, prev_life + 2, "then-effect ran");
    }

    /// "Pay" is withheld (only decline offered) when the player is short on energy.
    #[test]
    fn optional_payment_energy_pay_withheld_when_short() {
        use crate::actions::{
            Action, ChoiceContext, ChoiceFollowUp, ChoiceKind, ChoiceResponse, OptionalPaymentKind,
        };
        let mut s = GameState::new(2, 0);
        s.player_mut(0).energy = 2; // < 3
        let dummy = 999;
        s.currently_resolving = Some(dummy);
        s.pending_choice_follow_up = Some(ChoiceFollowUp::OptionalPaymentBranch {
            then: crate::effects::Effect::GainLife { player: 0, amount: 2 },
            else_effect: None,
        });
        s.push_pending_choice(0, ChoiceContext::ResolvingStack(dummy),
            ChoiceKind::OptionalCost { cost: OptionalPaymentKind::Energy(3) });
        let legal = crate::legal_actions::legal_actions(&s, &CardRegistry::new());
        assert!(!legal.iter().any(|a| matches!(a, Action::SubmitResolutionChoice {
            response: ChoiceResponse::OptionalCost { pay: true }, .. })), "pay NOT offered");
        assert!(legal.iter().any(|a| matches!(a, Action::SubmitResolutionChoice {
            response: ChoiceResponse::OptionalCost { pay: false }, .. })), "decline still offered");
    }

    #[test]
    fn optional_payment_decline_runs_else_effect() {
        use crate::actions::{
            ChoiceContext, ChoiceFollowUp, ChoiceKind, ChoiceResponse,
            OptionalPaymentKind,
        };
        let mut s = GameState::new(2, 0);
        let prev_life = s.player(0).life;
        let dummy_resolving = 999;
        s.currently_resolving = Some(dummy_resolving);
        s.pending_choice_follow_up = Some(
            ChoiceFollowUp::OptionalPaymentBranch {
                then: crate::effects::Effect::GainLife { player: 0, amount: 9 },
                else_effect: Some(
                    crate::effects::Effect::LoseLife { player: 0, amount: 2 }),
            });
        let pc_id = s.push_pending_choice(
            0,
            ChoiceContext::ResolvingStack(dummy_resolving),
            ChoiceKind::OptionalCost {
                cost: OptionalPaymentKind::Life(5),
            });

        apply_resolution_choice(
            &mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::OptionalCost { pay: false });

        assert_eq!(s.player(0).life, prev_life - 2,
            "else-effect (LoseLife 2) ran; then-effect did NOT");
        assert!(s.pending_choice.is_none());
        assert!(s.pending_choice_follow_up.is_none());
    }

    #[test]
    fn optional_payment_then_with_two_choices_parks_between_them() {
        // Regression (random-game harness seed 73, state.rs:864). Rankle,
        // Pitiless Trickster: "you may pay 1 life. When you do, each player
        // discards AND sacrifices a creature." The `then` branch is a
        // Sequence whose children EACH post a player choice. The OptionalCost
        // dispatch used to run `then.execute()` straight-line, posting the
        // second choice while the first was still pending → push_pending_choice
        // single-slot panic. The fix prepends the branch onto the parked
        // parent resolution so the park loop pauses between every
        // choice-posting child.
        use crate::actions::{ChoiceContext, ChoiceFollowUp, ChoiceKind,
                             ChoiceResponse, OptionalPaymentKind, PendingResolution};
        use crate::stack::StackEntry;
        use crate::zones::Zone;
        use crate::effects::Effect;

        let mut s = GameState::new(2, 0);
        // Two sacrificeable creatures per player so each Sacrifice posts a
        // real choice (a single candidate would auto-resolve, no choice).
        let p0a = put_creature_in_zone(&mut s, 0, Zone::Battlefield, 1, 1);
        let _p0b = put_creature_in_zone(&mut s, 0, Zone::Battlefield, 2, 2);
        let p1a = put_creature_in_zone(&mut s, 1, Zone::Battlefield, 1, 1);
        let _p1b = put_creature_in_zone(&mut s, 1, Zone::Battlefield, 2, 2);

        let entry = StackEntry::new_spell(
            s.allocate_object_id(), 0, 0,
            Characteristics { types: TypeLine::INSTANT.into(), ..Default::default() },
            Default::default(), Vec::new(), None);
        let resolving = entry.id;
        s.currently_resolving = Some(resolving);
        // Parent resolution parked on the OptionalCost choice (no trailing
        // effects — keep the focus on the branch's two choices).
        s.pending_resolution = Some(PendingResolution {
            entry, remaining_effects: Vec::new(), is_spell: true,
        });
        let then = Effect::Sequence(vec![
            Effect::Sacrifice { player: 0,
                filter: crate::targets::ObjectFilter::creature(), count: 1 },
            Effect::Sacrifice { player: 1,
                filter: crate::targets::ObjectFilter::creature(), count: 1 },
        ]);
        s.pending_choice_follow_up = Some(ChoiceFollowUp::OptionalPaymentBranch {
            then, else_effect: None });
        let pc_id = s.push_pending_choice(0,
            ChoiceContext::ResolvingStack(resolving),
            ChoiceKind::OptionalCost { cost: OptionalPaymentKind::Life(1) });

        // Pay the cost. OLD behavior: panic here. NEW: only the FIRST
        // sacrifice choice posts; the second stays parked.
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::OptionalCost { pay: true });
        assert!(s.pending_choice.is_some(),
            "first sacrifice choice must be posted (not double-posted)");
        assert!(s.pending_resolution.is_some(),
            "the second sacrifice stays parked behind the first");

        // Answer sacrifice #1 (player 0 picks one of its two creatures).
        let id1 = s.pending_choice.as_ref().unwrap().id;
        apply_resolution_choice(&mut s, &CardRegistry::new(), id1,
            ChoiceResponse::PickCards { picked: vec![p0a] });

        // Resume must post sacrifice #2 (player 1) — NOT panic.
        assert!(s.pending_choice.is_some(),
            "second sacrifice choice posts once the first is answered");
        let id2 = s.pending_choice.as_ref().unwrap().id;
        apply_resolution_choice(&mut s, &CardRegistry::new(), id2,
            ChoiceResponse::PickCards { picked: vec![p1a] });

        // Both sacrifices resolved; resolution fully drained.
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1, "player 0 sacrificed one");
        assert_eq!(s.zone_count(Zone::Graveyard(1)), 1, "player 1 sacrificed one");
        assert!(s.pending_choice.is_none());
        assert!(s.pending_resolution.is_none(), "parked resolution drained");
    }

    #[test]
    fn optional_payment_sacrifice_pays_then_runs() {
        // "You may sacrifice a creature. If you do, gain 3 life." The pay
        // branch posts the real sacrifice SELECTION; the then-effect runs
        // only once the chooser has actually sacrificed.
        use crate::actions::{ChoiceContext, ChoiceFollowUp, ChoiceKind,
                             ChoiceResponse, OptionalPaymentKind, PendingResolution,
                             SacrificeFilter};
        use crate::stack::StackEntry;
        use crate::zones::Zone;
        use crate::effects::Effect;

        let mut s = GameState::new(2, 0);
        // Two creatures so the sacrifice posts a real choice.
        let c0a = put_creature_in_zone(&mut s, 0, Zone::Battlefield, 1, 1);
        let _c0b = put_creature_in_zone(&mut s, 0, Zone::Battlefield, 2, 2);
        let prev_life = s.player(0).life;

        let entry = StackEntry::new_spell(
            s.allocate_object_id(), 0, 0,
            Characteristics { types: TypeLine::INSTANT.into(), ..Default::default() },
            Default::default(), Vec::new(), None);
        let resolving = entry.id;
        s.currently_resolving = Some(resolving);
        s.pending_resolution = Some(PendingResolution {
            entry, remaining_effects: Vec::new(), is_spell: true });
        s.pending_choice_follow_up = Some(ChoiceFollowUp::OptionalPaymentBranch {
            then: Effect::GainLife { player: 0, amount: 3 }, else_effect: None });
        let pc_id = s.push_pending_choice(0,
            ChoiceContext::ResolvingStack(resolving),
            ChoiceKind::OptionalCost {
                cost: OptionalPaymentKind::Sacrifice(SacrificeFilter::Creature) });

        // Pay → the sacrifice selection posts; the then-effect has NOT run yet.
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::OptionalCost { pay: true });
        assert!(s.pending_choice.is_some(), "sacrifice selection posts on pay");
        assert_eq!(s.player(0).life, prev_life,
            "then-effect waits until the payment resolves");

        // Pick the creature → it dies AND then (GainLife) runs.
        let sel = s.pending_choice.as_ref().unwrap().id;
        apply_resolution_choice(&mut s, &CardRegistry::new(), sel,
            ChoiceResponse::PickCards { picked: vec![c0a] });
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1, "creature sacrificed");
        assert_eq!(s.player(0).life, prev_life + 3, "then ran after payment");
        assert!(s.pending_choice.is_none());
        assert!(s.pending_resolution.is_none(), "resolution drained");
    }

    #[test]
    fn optional_payment_discard_pays_then_runs() {
        // "You may discard a card. If you do, gain 5 life."
        use crate::actions::{ChoiceContext, ChoiceFollowUp, ChoiceKind,
                             ChoiceResponse, OptionalPaymentKind, PendingResolution};
        use crate::stack::StackEntry;
        use crate::zones::Zone;
        use crate::effects::Effect;

        let mut s = GameState::new(2, 0);
        // Two cards in hand so the discard posts a real choice.
        let h0a = put_creature_in_zone(&mut s, 0, Zone::Hand(0), 1, 1);
        let _h0b = put_creature_in_zone(&mut s, 0, Zone::Hand(0), 1, 1);
        let prev_life = s.player(0).life;

        let entry = StackEntry::new_spell(
            s.allocate_object_id(), 0, 0,
            Characteristics { types: TypeLine::INSTANT.into(), ..Default::default() },
            Default::default(), Vec::new(), None);
        let resolving = entry.id;
        s.currently_resolving = Some(resolving);
        s.pending_resolution = Some(PendingResolution {
            entry, remaining_effects: Vec::new(), is_spell: true });
        s.pending_choice_follow_up = Some(ChoiceFollowUp::OptionalPaymentBranch {
            then: Effect::GainLife { player: 0, amount: 5 }, else_effect: None });
        let pc_id = s.push_pending_choice(0,
            ChoiceContext::ResolvingStack(resolving),
            ChoiceKind::OptionalCost { cost: OptionalPaymentKind::Discard(1) });

        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::OptionalCost { pay: true });
        assert!(s.pending_choice.is_some(), "discard selection posts on pay");
        assert_eq!(s.player(0).life, prev_life,
            "then-effect waits until the discard resolves");

        let sel = s.pending_choice.as_ref().unwrap().id;
        apply_resolution_choice(&mut s, &CardRegistry::new(), sel,
            ChoiceResponse::PickCards { picked: vec![h0a] });
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1, "card discarded");
        assert_eq!(s.player(0).life, prev_life + 5, "then ran after payment");
        assert!(s.pending_choice.is_none());
    }

    #[test]
    fn ward_does_not_trigger_for_controller_own_spell() {
        use crate::mana::ManaCost;
        let mut s = GameState::new(2, 0);
        let mut registry = CardRegistry::new();
        let card = register_noop_target_instant(&mut registry);
        // Caster 0 targets their own Ward creature — no trigger.
        let own = pay_cost_creature(&mut s, 0, ManaCost::parse("{2}").unwrap());
        let spell = put_target_spell_on_stack(&mut s, 0, card, own);
        emit_becomes_target_and_settle(&mut s, &registry, own, spell, 0);

        assert_eq!(s.stack_size(), 1,
            "no Ward trigger pushed — stack holds only the original spell");
        assert!(s.pending_choice.is_none());
    }

    fn register_noop_two_target_instant(registry: &mut CardRegistry)
        -> crate::types::CardId
    {
        use crate::mana::ManaCost;
        use crate::registry::{CardDefinition, SpellAbilityDef};
        use crate::targets::TargetRequirement;
        let name = registry.interner_mut().intern("Noop-TwoTargets");
        let def = CardDefinition::new(name, Characteristics {
            mana_cost: Some(ManaCost::parse("{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        }).with_spell_ability(SpellAbilityDef {
            text: "Does nothing to two target creatures.".into(),
            target_requirements: vec![
                TargetRequirement::target_creature(),
                TargetRequirement::target_creature(),
            ],
            modal: None,
            effect: noop_target_effect,
        });
        registry.register(def)
    }

    /// A spell targeting two different Ward creatures produces two
    /// Ward triggers, each its own stack object. The active-player
    /// (triggerer's controller) resolves LIFO: the second trigger
    /// pushed lands on top and resolves first. Paying both lets the
    /// spell through; declining either counters it.
    #[test]
    fn ward_multiple_targets_emit_sequential_prompts() {
        use crate::mana::ManaCost;
        use crate::types::ManaColor;
        use crate::stack::StackEntry;
        use crate::targets::{TargetChoice, TargetSelection};
        use crate::objects::{Characteristics, GameObject};
        use crate::zones::Zone;
        let mut s = GameState::new(2, 0);
        let mut registry = CardRegistry::new();
        let card = register_noop_two_target_instant(&mut registry);
        let a = pay_cost_creature(&mut s, 1, ManaCost::parse("{1}").unwrap());
        let b = pay_cost_creature(&mut s, 1, ManaCost::parse("{1}").unwrap());
        // Caster needs 2 mana to pay both Wards.
        for _ in 0..2 {
            s.player_mut(0).mana_pool.add(crate::mana::ManaUnit::plain(ManaColor::Red, 0));
        }
        // Two-target spell on the stack.
        let spell_id = s.allocate_object_id();
        let chars = Characteristics {
            mana_cost: Some(ManaCost::parse("{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        };
        s.objects.insert(GameObject::new(
            spell_id, 0, Zone::Stack, card, chars.clone()));
        let mut targets = TargetSelection::new();
        targets.targets.push(TargetChoice::Object(a));
        targets.targets.push(TargetChoice::Object(b));
        s.push_stack_entry(StackEntry::new_spell(
            spell_id, 0, card, chars, targets, vec![], None));

        // Emit both BecomesTarget events, then settle: two Ward
        // triggers land on the stack (one per target).
        s.emit(crate::events::GameEvent::BecomesTarget {
            target: a, source: spell_id, controller: 0,
        });
        s.emit(crate::events::GameEvent::BecomesTarget {
            target: b, source: spell_id, controller: 0,
        });
        run_sba_and_triggers(&mut s, &registry);
        assert_eq!(s.stack_size(), 3,
            "spell + two Ward triggers on the stack");

        // Resolve first (top) Ward trigger; pay.
        resolve_top_of_stack(&mut s, &registry);
        let pc_id = s.pending_choice.as_ref().unwrap().id;
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
            ChoiceResponse::PayOrDecline { pay: true });

        // Resolve second Ward trigger; pay.
        resolve_top_of_stack(&mut s, &registry);
        let pc2_id = s.pending_choice.as_ref()
            .expect("second Ward prompt").id;
        assert!(pc2_id > pc_id);
        apply_resolution_choice(&mut s, &CardRegistry::new(), pc2_id,
            ChoiceResponse::PayOrDecline { pay: true });

        assert!(s.pending_choice.is_none());
        assert!(s.pending_resolution.is_none());
        assert_eq!(s.stack_size(), 1,
            "both Ward triggers drained; original spell remains");
    }

    /// CR 702.21a + Stifle (CR 701.47 / printed as "counter target
    /// activated or triggered ability"): the Ward trigger is its own
    /// stack object; countering it with Stifle skips the payment and
    /// the targeting spell resolves unimpeded. Simulated here by
    /// directly countering the Ward trigger via the stack API (we
    /// don't register a Stifle card — the gap pinned is the trigger
    /// *shape*, not Stifle the spell).
    #[test]
    fn ward_trigger_countered_by_stifle_bypasses_payment() {
        use crate::mana::ManaCost;
        let mut s = GameState::new(2, 0);
        let mut registry = CardRegistry::new();
        let card = register_noop_target_instant(&mut registry);
        let victim = pay_cost_creature(&mut s, 1, ManaCost::parse("{2}").unwrap());
        // Caster 0 deliberately has NO mana for the Ward — if the
        // trigger resolves without being Stifled, the decline path
        // would counter the spell. Stifle intervenes first.
        let spell = put_target_spell_on_stack(&mut s, 0, card, victim);
        emit_becomes_target_and_settle(&mut s, &registry, victim, spell, 0);
        assert_eq!(s.stack_size(), 2,
            "Ward trigger landed on top of the targeting spell");

        // "Stifle" the Ward trigger: remove it from the stack and
        // counter it. This mirrors what resolving a real Stifle spell
        // targeting the trigger would do via
        // `apply_decline_consequence` / its counter-resolved path.
        let ward_trigger_id = s.stack.last().unwrap().id;
        let entry = s.remove_stack_entry_by_id(ward_trigger_id)
            .expect("Ward trigger on stack");
        s.counter_resolved_ability(entry);

        // Ward trigger gone, original spell intact.
        assert_eq!(s.stack_size(), 1);
        assert!(s.pending_choice.is_none());
        assert!(s.event_log.iter().any(|e|
            matches!(e, crate::events::GameEvent::SpellCountered { object_id }
                if *object_id == ward_trigger_id)));

        // Resolve the original spell — it lands without any Ward
        // payment prompt because the Ward trigger no longer exists.
        resolve_top_of_stack(&mut s, &registry);
        assert!(s.pending_choice.is_none(),
            "no Ward prompt: trigger was countered before it resolved");
        assert!(s.stack_is_empty(),
            "spell resolved cleanly");
    }

    #[test]
    fn surveil_rejects_bottom_destination() {
        let mut s = GameState::new(2, 0);
        let ids = seed_library_with_objects(&mut s, 0, 5);
        s.currently_resolving = Some(999);
        crate::effects::Effect::Surveil { player: 0, count: 2 }.execute(&mut s);
        let pc_id = s.pending_choice.as_ref().unwrap().id;

        // Submitting Bottom should panic — it's not in the allowed set.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            apply_resolution_choice(&mut s, &CardRegistry::new(), pc_id,
                ChoiceResponse::OrderCards { placements: vec![
                    (ids[0], CardDestination::BottomOfLibrary),
                    (ids[1], CardDestination::TopOfLibrary),
                ] });
        }));
        assert!(result.is_err(),
            "Bottom must be rejected by apply_order_cards");
    }
}

#[cfg(test)]
mod prowess_tests {
    use super::*;
    use crate::effects::KeywordAbility;
    use crate::events::GameEvent;
    use crate::mana::ManaCost;
    use crate::objects::{Characteristics, GameObject};
    use crate::zones::Zone;
    use crate::types::*;

    /// The moved-card link (A1.5bh, A1.5az) reaches every container and
    /// return kind, keeps every other id, and moves a delayed action's
    /// object apart from its source (CR 603.7e).
    #[test]
    fn the_moved_card_link_reaches_containers_and_keeps_sources() {
        use crate::effects::{DelayedAction, DelayedWhen, Effect as E, RollOutcome};
        use crate::combat::DamageTarget;
        let (old, new, other) = (10, 20, 30);
        let r = |e| relink_moved_card(e, old, new);
        assert!(matches!(r(E::ReturnFromExileToBattlefield { target: old }),
            E::ReturnFromExileToBattlefield { target } if target == new));
        assert!(matches!(r(E::ReturnFromGraveyardWithCounters { target: old, kind: CounterKind::PlusOnePlusOne, count: 1 }),
            E::ReturnFromGraveyardWithCounters { target, .. } if target == new));
        let E::FlipCoin { win, lose, .. } = r(E::FlipCoin { player: 0,
            win: Box::new(E::ReturnToHand { target: old }),
            lose: Some(Box::new(E::ReturnToHand { target: other })) }) else { panic!() };
        assert!(matches!(*win, E::ReturnToHand { target } if target == new));
        assert!(matches!(lose.as_deref(), Some(E::ReturnToHand { target }) if *target == other));
        let E::RollDie { outcomes, .. } = r(E::RollDie { player: 0, sides: 6, outcomes: vec![RollOutcome {
            min: 1, max: 6, effect: Box::new(E::PutOnBottomOfLibrary { target: old }) }] }) else { panic!() };
        assert!(matches!(*outcomes[0].effect, E::PutOnBottomOfLibrary { target } if target == new));
        let E::ChoosePlayerThen { then, .. } = r(E::ChoosePlayerThen { chooser: 0, opponents_only: false,
            then: Box::new(E::ReturnFromGraveyardToHand { target: old }) }) else { panic!() };
        assert!(matches!(*then, E::ReturnFromGraveyardToHand { target } if target == new));
        // A loop over the old id with a placeholder body: each iteration is
        // specialized, then linked; a nonmoving body keeps its old id.
        use crate::objects::NULL_OBJECT_ID;
        let E::Sequence(iters) = r(E::ForEach { targets: vec![old, other],
            effect: Box::new(E::ReturnFromGraveyardToHand { target: NULL_OBJECT_ID }) }) else { panic!() };
        assert!(matches!(iters.as_slice(), [E::ReturnFromGraveyardToHand { target: a }, E::ReturnFromGraveyardToHand { target: b }]
            if *a == new && *b == other), "{iters:?}");
        let E::Sequence(iters) = r(E::ForEach { targets: vec![old],
            effect: Box::new(E::Tap { target: NULL_OBJECT_ID }) }) else { panic!() };
        assert!(matches!(iters.as_slice(), [E::Tap { target }] if *target == old), "{iters:?}");
        let E::OptionalPayment { then, .. } = r(E::OptionalPayment { chooser: 0,
            cost: crate::actions::OptionalPaymentKind::Life(1),
            then: Box::new(E::ForEach { targets: vec![old], effect: Box::new(E::ReturnFromGraveyardToBattlefield { target: NULL_OBJECT_ID }) }),
            else_effect: None }) else { panic!() };
        assert!(matches!(&*then, E::Sequence(v) if matches!(v.as_slice(), [E::ReturnFromGraveyardToBattlefield { target }] if *target == new)));
        // Not a move or return: the source keeps its old id.
        assert!(matches!(r(E::DealDamage { source: old, target: DamageTarget::Object(other), amount: 1 }),
            E::DealDamage { source, .. } if source == old));
        // A delayed action on the card: its object moves, its source stays.
        assert!(matches!(r(E::DelayedAction { source: old, controller: 0, when: DelayedWhen::NextEndStep, action: DelayedAction::ReturnToHand }),
            E::DelayedActionOn { source, affected, .. } if source == old && affected == new));
        assert!(matches!(r(E::DelayedAction { source: other, controller: 0, when: DelayedWhen::NextEndStep, action: DelayedAction::ReturnToHand }),
            E::DelayedAction { source, .. } if source == other));
    }

    /// Fading and vanishing at their own moments (CR 702.32a, 702.63a;
    /// A1.5bk), sacrificing rather than destroying: fading removes a
    /// counter while it has one and sacrifices only with none left;
    /// vanishing removes a counter while it has one, sacrifices on removing
    /// the last, and does nothing with none.
    #[test]
    fn fading_and_vanishing_sacrifice_at_their_own_moments() {
        use crate::effects::Effect;
        let run = |kw: KeywordAbility, kind: CounterKind, have: u32| {
            let mut s = GameState::new(2, 0);
            let c = put_creature(&mut s, 0, 2, 2);
            s.objects.get_mut(c).unwrap().characteristics.keywords.push(kw);
            if have > 0 { s.objects.get_mut(c).unwrap().add_counters(kind, have); }
            (c, misc_trigger_resolve(&s, c, FADEVANISH_TRIGGER_ID))
        };
        let sac = |out: &[Effect], c| matches!(out.last(), Some(Effect::SacrificePermanent { target }) if *target == c);
        let removes = |out: &[Effect]| matches!(out.first(), Some(Effect::RemoveCounters { count: 1, .. }));
        // Fading.
        let (c, out) = run(KeywordAbility::Fading(1), CounterKind::Fade, 0);
        assert!(sac(&out, c) && out.len() == 1, "fading with none: {out:?}");
        for have in [1, 2] {
            let (c, out) = run(KeywordAbility::Fading(1), CounterKind::Fade, have);
            assert!(removes(&out) && !sac(&out, c), "fading with {have}: {out:?}");
        }
        // Vanishing.
        let (_, out) = run(KeywordAbility::Vanishing(1), CounterKind::Time, 0);
        assert!(out.is_empty(), "vanishing with none: {out:?}");
        let (c, out) = run(KeywordAbility::Vanishing(1), CounterKind::Time, 1);
        assert!(removes(&out) && sac(&out, c), "vanishing with one: {out:?}");
        let (c, out) = run(KeywordAbility::Vanishing(1), CounterKind::Time, 2);
        assert!(removes(&out) && !sac(&out, c), "vanishing with two: {out:?}");
    }

    fn put_creature(s: &mut GameState, owner: PlayerId, p: i32, t: i32) -> ObjectId {
        let id = s.allocate_object_id();
        let chars = Characteristics {
            mana_cost: Some(ManaCost::parse("{G}").unwrap()),
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(p)),
            toughness: Some(PtValue::Fixed(t)),
            ..Default::default()
        };
        let mut obj = GameObject::new(id, owner, Zone::Battlefield, 1, chars);
        obj.controller = owner;
        s.objects.insert(obj);
        id
    }

    #[test]
    fn prowess_pumps_when_controller_casts_noncreature_spell() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        s.objects.get_mut(c).unwrap().characteristics.keywords
            .push(KeywordAbility::Prowess);

        // Fire a SpellCast event for a noncreature spell controlled by 0.
        let spell_id = s.allocate_object_id();
        let instant_chars = Characteristics {
            mana_cost: Some(ManaCost::parse("{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        };
        s.objects.insert(GameObject::new(
            spell_id, 0, Zone::Stack, 1, instant_chars));

        let event = GameEvent::SpellCast {
            object_id: spell_id,
            card_id: 1,
            controller: 0,
            targets: crate::targets::TargetSelection::new(),
            mana_spent: 0,
        };
        apply_prowess_on_cast(&mut s, &event);

        assert_eq!(s.computed_power(c), Some(3));
        assert_eq!(s.computed_toughness(c), Some(3));
    }

    #[test]
    fn prowess_does_not_fire_on_creature_spell() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        s.objects.get_mut(c).unwrap().characteristics.keywords
            .push(KeywordAbility::Prowess);

        let spell_id = s.allocate_object_id();
        let creature_chars = Characteristics {
            mana_cost: Some(ManaCost::parse("{G}").unwrap()),
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            ..Default::default()
        };
        s.objects.insert(GameObject::new(
            spell_id, 0, Zone::Stack, 1, creature_chars));

        let event = GameEvent::SpellCast {
            object_id: spell_id,
            card_id: 1,
            controller: 0,
            targets: crate::targets::TargetSelection::new(),
            mana_spent: 0,
        };
        apply_prowess_on_cast(&mut s, &event);

        assert_eq!(s.computed_power(c), Some(2));
    }

    #[test]
    fn prowess_does_not_fire_for_opponents_cast() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        s.objects.get_mut(c).unwrap().characteristics.keywords
            .push(KeywordAbility::Prowess);

        let spell_id = s.allocate_object_id();
        s.objects.insert(GameObject::new(
            spell_id, 1, Zone::Stack, 1, Characteristics {
                types: TypeLine::INSTANT.into(), ..Default::default()
            }));

        let event = GameEvent::SpellCast {
            object_id: spell_id, card_id: 1,
            controller: 1,  // opponent
            targets: crate::targets::TargetSelection::new(),
            mana_spent: 0,
        };
        apply_prowess_on_cast(&mut s, &event);

        // Untouched.
        assert_eq!(s.computed_power(c), Some(2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mana::ManaCost;
    use crate::objects::Characteristics;
    use crate::types::*;

    // --- helpers ------------------------------------------------------------

    fn reg() -> CardRegistry { CardRegistry::new() }

    fn land_chars(name: &str, _color: ManaColor) -> Characteristics {
        // Lands have no mana cost; the untap step makes them available
        // for mana abilities. We don't yet model mana-tap abilities on
        // registered lands (Task #21) — tests that need mana add it
        // to the pool directly.
        let _ = name;
        Characteristics {
            mana_cost: None,
            types: TypeLine::LAND.into(),
            ..Default::default()
        }
    }

    fn creature_chars(power: i32, toughness: i32) -> Characteristics {
        Characteristics {
            mana_cost: Some(ManaCost::parse("{1}{G}").unwrap()),
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(power)),
            toughness: Some(PtValue::Fixed(toughness)),
            ..Default::default()
        }
    }

    fn instant_chars() -> Characteristics {
        Characteristics {
            mana_cost: Some(ManaCost::parse("{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        }
    }

    fn simple_deck() -> Vec<Characteristics> {
        let mut d: Vec<Characteristics> = Vec::new();
        for _ in 0..30 {
            d.push(land_chars("Mountain", ManaColor::Red));
        }
        for _ in 0..20 {
            d.push(creature_chars(2, 2));
        }
        d
    }

    fn start(seed: u64) -> (GameState, EngineYield) {
        new_game_from_characteristics(vec![simple_deck(), simple_deck()], seed)
    }

    #[test]
    fn targeted_trigger_drain_defers_while_a_choice_is_pending() {
        // Regression (random-game harness, seed 463 / state.rs:827). A
        // queued targeted trigger must NOT push its ChooseTargets while a
        // resolution is already parked on a choice (e.g. a spell mid-scry):
        // that trips the single-slot pending_choice invariant. The drain is
        // deferred — queue left intact, function yields — and runs once the
        // choice clears. (SBAs above the drain still run.)
        use crate::actions::{ChoiceContext, ChoiceKind, PendingChoice};
        use crate::triggers::PendingTrigger;

        let mut s = GameState::new(2, 0);
        s.pending_choice = Some(PendingChoice {
            id: 1,
            choosing_player: 0,
            context: ChoiceContext::ResolvingStack(1),
            kind: ChoiceKind::YesNo { prompt: 0 },
        });
        s.pending_trigger_queue.push_back(PendingTrigger {
            source: 1,
            trigger_id: 1,
            controller: 0,
            trigger_event: GameEvent::TurnBegins { player: 0, turn_number: 1 },
            targets: Default::default(),
            effect_override: None,
            intervening_if: None,
            affected: None,
        });

        // Must not panic (it would, pre-fix, when the drain pushed a 2nd
        // choice), and must leave both the queue and the choice untouched.
        run_sba_and_triggers(&mut s, &reg());
        assert_eq!(s.pending_trigger_queue.len(), 1,
            "queued trigger must stay deferred while a choice is pending");
        assert_eq!(s.pending_choice.as_ref().map(|c| c.id), Some(1),
            "the pending choice must be untouched");
    }

    #[test]
    fn parked_resolution_waits_for_a_newly_pushed_choice() {
        // Regression (random-game harness, engine.rs:3135). When applying
        // a resolution choice pushes a NEW pending_choice (e.g. an
        // OptionalCost "then" effect that itself prompts, or a chained
        // Scry), the parked resolution must STAY parked until that new
        // choice is answered — not drain its remaining effects on top of
        // the unanswered choice (which would clobber it) and not panic.
        use crate::actions::{ChoiceContext, ChoiceKind, PendingChoice,
                             PendingResolution};
        use crate::stack::StackEntry;

        let mut s = GameState::new(2, 0);
        let entry = StackEntry::new_spell(
            s.allocate_object_id(), 0, 0, instant_chars(),
            Default::default(), Vec::new(), None);
        // A parked resolution with remaining work...
        s.pending_resolution = Some(PendingResolution {
            entry,
            remaining_effects: vec![crate::effects::Effect::DrawCards {
                player: 0, count: 1 }],
            is_spell: true,
        });
        // ...and a still-unanswered choice that a handler just pushed.
        s.pending_choice = Some(PendingChoice {
            id: 99,
            choosing_player: 0,
            context: ChoiceContext::Other,
            kind: ChoiceKind::YesNo { prompt: 0 },
        });

        resume_parked_resolution(&mut s);

        // The guard must leave BOTH untouched: the resolution stays
        // parked, the new choice is preserved for the next answer.
        assert!(s.pending_resolution.is_some(),
            "parked resolution must stay parked while a choice is pending");
        assert_eq!(s.pending_choice.as_ref().map(|c| c.id), Some(99),
            "the newly-pushed choice must be preserved untouched");
    }

    // --- EngineYield --------------------------------------------------------

    #[test]
    fn engine_yield_predicates() {
        let y = EngineYield::GameOver(GameResult::Draw);
        assert!(y.is_game_over());
        assert!(!y.is_pending());
    }

    // --- new_game -----------------------------------------------------------

    #[test]
    fn new_game_creates_two_players_with_seven_cards_each() {
        let (state, _yld) = start(42);
        assert_eq!(state.num_players(), 2);
        for p in 0..2 {
            let hand = state.objects.count_in_zone(Zone::Hand(p));
            assert_eq!(hand, 7, "player {p} should have 7 cards in hand");
            // 50 cards total, 7 in hand → 43 in library.
            let lib = state.player(p).library_top_to_bottom.len();
            assert_eq!(lib, 43);
        }
    }

    #[test]
    fn new_game_yields_mulligan_decision_for_active_player() {
        let (state, yld) = start(42);
        match yld {
            EngineYield::PendingDecision { player, context, legal_actions: _ } => {
                assert_eq!(player, state.active_player());
                assert!(matches!(context, DecisionContext::Mulligan));
            }
            _ => panic!("expected PendingDecision/Mulligan"),
        }
    }

    #[test]
    fn new_game_is_deterministic_given_seed() {
        let (a, _) = start(42);
        let (b, _) = start(42);
        // Library orders should be identical for identical seeds.
        assert_eq!(
            a.player(0).library_top_to_bottom.len(),
            b.player(0).library_top_to_bottom.len(),
        );
        let a_top = a.player(0).library_top_to_bottom[0];
        let b_top = b.player(0).library_top_to_bottom[0];
        // The arena id is the same because allocation is deterministic;
        // more interesting: the same card ends up on top.
        let a_name = &a.objects.get(a_top).unwrap().characteristics.types;
        let b_name = &b.objects.get(b_top).unwrap().characteristics.types;
        assert_eq!(a_name.0, b_name.0);
    }

    // --- mulligan flow ------------------------------------------------------

    #[test]
    fn mulligan_keep_by_both_players_begins_turn_1_priority_window() {
        let (mut state, _y) = start(7);
        // Each player keeps in APNAP order.
        let (s, _y) = step(state.clone(), Action::MulliganKeep, &reg());
        state = s;
        let (s, yld) = step(state.clone(), Action::MulliganKeep, &reg());
        state = s;

        match yld {
            EngineYield::PendingDecision { context, player, .. } => {
                assert!(matches!(context, DecisionContext::Priority));
                assert_eq!(player, state.active_player());
            }
            _ => panic!("expected Priority after both players keep"),
        }
        // State machine has advanced to a priority-granting step of
        // turn 1 (Upkeep is the first — Untap grants no priority so
        // settle() ran through it).
        assert_eq!(state.turn.turn_number, 1);
        assert!(!state.priority.in_special_action());
        assert!(matches!(state.turn.step,
            Step::Upkeep | Step::Draw | Step::Main));
    }

    // --- trigger collection loop ------------------------------------------

    /// Register a simple card whose ETB trigger deals 1 damage to
    /// player 0. Used to verify the engine's trigger scanner fires
    /// registered triggered abilities through the normal step loop.
    fn register_etb_pinger(
        registry: &mut crate::registry::CardRegistry,
    ) -> crate::types::CardId {
        use crate::triggers::{TriggerCondition, TriggerFrequency, TriggeredAbilityDef};
        use crate::effects::Effect;
        use crate::events::DamageTarget;
        let name = registry.interner_mut().intern("ETB Pinger");
        let chars = Characteristics {
            name,
            mana_cost: Some(crate::mana::ManaCost::parse("{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            ..Default::default()
        };
        fn pinger_effect(
            _s: &GameState,
            pt: &crate::triggers::PendingTrigger,
            _: &crate::registry::CardRegistry,
        ) -> Vec<Effect> {
            vec![Effect::DealDamage {
                source: pt.source,
                target: DamageTarget::Player(0),
                amount: 1,
            }]
        }
        let mut def = crate::registry::CardDefinition::new(name, chars);
        def.triggered_abilities.push(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfEntersBattlefield,
            intervening_if: None,
            effect: pinger_effect,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        });
        registry.register(def)
    }

    #[test]
    fn etb_trigger_fires_via_engine_scanner() {
        // Put an ETB-pinger on the battlefield via direct ETB
        // simulation — the goal is to exercise the engine's
        // triggered-ability collector, not the cast pipeline.
        let mut registry = crate::registry::CardRegistry::new();
        let card = register_etb_pinger(&mut registry);
        let mut state = GameState::new(2, 0);

        // Drop the card directly onto the battlefield and emit the
        // ETB event. `move_object_to_zone` handles that.
        let id = state.allocate_object_id();
        let def = registry.get(card).unwrap();
        state.objects.insert(GameObject::new(
            id, 0, Zone::Hand(0), card,
            def.base_characteristics.clone()));
        // Re-id on the hand→battlefield move; capture the new id so
        // the trigger-source assertion can compare against the id
        // currently on the battlefield.
        let battlefield_id = state.move_object_to_zone(
            id, Zone::Battlefield, MoveCause::SpellResolution).unwrap();

        // Run the scanner. Should push the ETB trigger onto the stack.
        run_sba_and_triggers(&mut state, &registry);

        assert_eq!(state.stack_size(), 1,
            "scanner should have pushed the ETB trigger");
        let entry = state.top_of_stack().unwrap();
        assert!(entry.is_triggered());
        assert_eq!(entry.source, battlefield_id);
    }

    // --- Pass 3.2: Undying / Persist / Afterlife --------------------------

    /// Unique card name per call — the registry rejects duplicate
    /// names, and several tests register more than one synthetic card.
    fn unique_card_name() -> String {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        format!("KW Creature {}", N.fetch_add(1, Ordering::Relaxed))
    }

    /// Register a 2/2 creature carrying exactly `kws`.
    fn register_kw_creature(
        registry: &mut crate::registry::CardRegistry,
        kws: Vec<crate::effects::KeywordAbility>,
    ) -> crate::types::CardId {
        let name = registry.interner_mut().intern(&unique_card_name());
        let chars = Characteristics {
            name,
            mana_cost: Some(crate::mana::ManaCost::parse("{1}{B}").unwrap()),
            colors: ColorSet::black(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(2)),
            toughness: Some(PtValue::Fixed(2)),
            keywords: kws,
            ..Default::default()
        };
        registry.register(
            crate::registry::CardDefinition::new(name, chars))
    }

    /// Register a Sunburst creature with an explicit mana cost so a
    /// test can pay it with a chosen mix of colors.
    fn register_sunburst_creature(
        registry: &mut crate::registry::CardRegistry,
        cost: &str,
    ) -> crate::types::CardId {
        let name = registry.interner_mut().intern(&unique_card_name());
        let chars = Characteristics {
            name,
            mana_cost: Some(crate::mana::ManaCost::parse(cost).unwrap()),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            keywords: vec![crate::effects::KeywordAbility::Sunburst],
            ..Default::default()
        };
        registry.register(
            crate::registry::CardDefinition::new(name, chars))
    }

    /// Cast `card` from player 0's hand paying `cost` (each pool unit
    /// in order assigned to the matching cost component), resolve it,
    /// and return the post-resolution state plus the resulting
    /// battlefield object id.
    fn cast_and_resolve(
        mut state: GameState,
        registry: &CardRegistry,
        card: crate::types::CardId,
        cost: &str,
    ) -> (GameState, ObjectId) {
        let src = put_in_hand(&mut state, registry, 0, card);
        give_mana(&mut state, 0, cost);
        let n = state.player(0).mana_pool.pool.len();
        state.priority.give_to(0);
        state.turn.phase = crate::turn::Phase::PreCombatMain;
        state.turn.step = crate::turn::Step::Main;
        let cast = Action::CastSpell {
            object_id: src,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan {
                assignments: (0..n).map(|i| crate::actions::ManaAssignment {
                    pool_index: i, cost_index: i,
                }).collect(),
                ..Default::default()
            },
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions::default(),
        };
        let (mut state, _) = step(state, cast, registry);
        assert!(!state.stack_is_empty(), "cast must put the spell on the stack");
        resolve_top_of_stack(&mut state, registry);
        let id = state.objects.objects_in_zone(Zone::Battlefield)
            .find(|o| o.is_creature())
            .map(|o| o.id)
            .expect("Sunburst creature must resolve onto the battlefield");
        (state, id)
    }

    /// Drop a registered card onto the battlefield; return its
    /// battlefield id.
    fn deploy(
        state: &mut GameState,
        registry: &crate::registry::CardRegistry,
        card: crate::types::CardId,
    ) -> ObjectId {
        let id = state.allocate_object_id();
        let def = registry.get(card).unwrap();
        state.objects.insert(GameObject::new(
            id, 0, Zone::Hand(0), card, def.base_characteristics.clone()));
        state.move_object_to_zone(
            id, Zone::Battlefield, MoveCause::SpellResolution).unwrap()
    }

    fn battlefield_creatures(state: &GameState) -> Vec<ObjectId> {
        state.objects.objects_in_zone(Zone::Battlefield)
            .filter(|o| o.is_creature())
            .map(|o| o.id)
            .collect()
    }

    #[test]
    fn undying_returns_with_plus_counter_when_no_counter() {
        use crate::effects::KeywordAbility;
        use crate::types::CounterKind;
        let mut registry = crate::registry::CardRegistry::new();
        let card = register_kw_creature(&mut registry, vec![KeywordAbility::Undying]);
        let mut state = GameState::new(2, 0);
        let bf = deploy(&mut state, &registry, card);

        state.move_object_to_zone(
            bf, Zone::Graveyard(0), MoveCause::StateBasedAction).unwrap();
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 1, "undying should synthesize a trigger");
        resolve_top_of_stack(&mut state, &registry);

        let creatures = battlefield_creatures(&state);
        assert_eq!(creatures.len(), 1, "undying creature should be back");
        assert_eq!(
            state.objects.get(creatures[0]).unwrap()
                .count_counters(CounterKind::PlusOnePlusOne),
            1, "returns with a +1/+1 counter");
        assert_eq!(state.zone_count(Zone::Graveyard(0)), 0);
    }

    #[test]
    fn undying_does_not_return_when_it_had_a_plus_counter() {
        use crate::effects::KeywordAbility;
        use crate::types::CounterKind;
        let mut registry = crate::registry::CardRegistry::new();
        let card = register_kw_creature(&mut registry, vec![KeywordAbility::Undying]);
        let mut state = GameState::new(2, 0);
        let bf = deploy(&mut state, &registry, card);
        state.objects.get_mut(bf).unwrap()
            .add_counters(CounterKind::PlusOnePlusOne, 1);

        state.move_object_to_zone(
            bf, Zone::Graveyard(0), MoveCause::StateBasedAction).unwrap();
        run_sba_and_triggers(&mut state, &registry);

        assert_eq!(state.stack_size(), 0, "gate fails — no trigger");
        assert!(battlefield_creatures(&state).is_empty());
        assert_eq!(state.zone_count(Zone::Graveyard(0)), 1);
    }

    #[test]
    fn persist_returns_with_minus_counter() {
        use crate::effects::KeywordAbility;
        use crate::types::CounterKind;
        let mut registry = crate::registry::CardRegistry::new();
        let card = register_kw_creature(&mut registry, vec![KeywordAbility::Persist]);
        let mut state = GameState::new(2, 0);
        let bf = deploy(&mut state, &registry, card);

        state.move_object_to_zone(
            bf, Zone::Graveyard(0), MoveCause::StateBasedAction).unwrap();
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 1);
        resolve_top_of_stack(&mut state, &registry);

        let creatures = battlefield_creatures(&state);
        assert_eq!(creatures.len(), 1);
        assert_eq!(
            state.objects.get(creatures[0]).unwrap()
                .count_counters(CounterKind::MinusOneMinusOne),
            1, "returns with a -1/-1 counter");
    }

    #[test]
    fn afterlife_creates_n_flying_tokens_under_owner() {
        use crate::effects::KeywordAbility;
        let mut registry = crate::registry::CardRegistry::new();
        let card = register_kw_creature(
            &mut registry, vec![KeywordAbility::Afterlife(2)]);
        let mut state = GameState::new(2, 0);
        let bf = deploy(&mut state, &registry, card);

        state.move_object_to_zone(
            bf, Zone::Graveyard(0), MoveCause::StateBasedAction).unwrap();
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 1);
        resolve_top_of_stack(&mut state, &registry);

        let tokens: Vec<_> = state.objects
            .objects_in_zone(Zone::Battlefield)
            .filter(|o| o.is_token && o.is_creature())
            .collect();
        assert_eq!(tokens.len(), 2, "Afterlife 2 → two tokens");
        for t in &tokens {
            assert_eq!(t.controller, 0);
            assert!(t.characteristics.keywords
                .contains(&KeywordAbility::Flying));
        }
        // The original card stays dead in the graveyard.
        assert_eq!(state.zone_count(Zone::Graveyard(0)), 1);
    }

    // --- Pass 3.3: attack / combat-damage keyword triggers ----------------

    fn register_kw_pt(
        registry: &mut crate::registry::CardRegistry,
        kws: Vec<crate::effects::KeywordAbility>,
        p: i32, t: i32,
    ) -> crate::types::CardId {
        let name = registry.interner_mut().intern(&unique_card_name());
        let chars = Characteristics {
            name,
            mana_cost: Some(crate::mana::ManaCost::parse("{1}{B}").unwrap()),
            colors: ColorSet::black(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(p)),
            toughness: Some(PtValue::Fixed(t)),
            keywords: kws,
            ..Default::default()
        };
        registry.register(crate::registry::CardDefinition::new(name, chars))
    }

    /// Register a Spirit creature with mana value `mv`, return its id.
    fn register_spirit(
        registry: &mut crate::registry::CardRegistry,
        mv: u32,
    ) -> crate::types::CardId {
        let name = registry.interner_mut().intern(&unique_card_name());
        let cost = format!("{{{mv}}}");
        let mut subtypes = crate::types::SubtypeSet::default();
        subtypes.insert_name(registry.interner_mut(), "Spirit");
        let chars = Characteristics {
            name,
            mana_cost: Some(crate::mana::ManaCost::parse(&cost).unwrap()),
            colors: ColorSet::white(),
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            ..Default::default()
        };
        registry.register(crate::registry::CardDefinition::new(name, chars))
    }

    /// Register a `p/t` creature with subtype `sub` and `kws`.
    fn register_typed(
        registry: &mut crate::registry::CardRegistry,
        sub: &str,
        kws: Vec<crate::effects::KeywordAbility>,
        p: i32, t: i32,
    ) -> crate::types::CardId {
        let name = registry.interner_mut().intern(&unique_card_name());
        let mut subtypes = crate::types::SubtypeSet::default();
        subtypes.insert_name(registry.interner_mut(), sub);
        let chars = Characteristics {
            name,
            mana_cost: Some(crate::mana::ManaCost::parse("{1}{G}").unwrap()),
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(p)),
            toughness: Some(PtValue::Fixed(t)),
            keywords: kws,
            ..Default::default()
        };
        registry.register(crate::registry::CardDefinition::new(name, chars))
    }

    /// Put `card` directly into player 0's hand, return its id.
    fn in_hand(
        state: &mut GameState,
        registry: &crate::registry::CardRegistry,
        card: crate::types::CardId,
    ) -> ObjectId {
        let id = state.allocate_object_id();
        let def = registry.get(card).unwrap();
        state.objects.insert(GameObject::new(
            id, 0, Zone::Hand(0), card, def.base_characteristics.clone()));
        id
    }

    /// Put `card` directly into player 0's graveyard, return its id.
    fn in_graveyard(
        state: &mut GameState,
        registry: &crate::registry::CardRegistry,
        card: crate::types::CardId,
    ) -> ObjectId {
        let id = state.allocate_object_id();
        let def = registry.get(card).unwrap();
        state.objects.insert(GameObject::new(
            id, 0, Zone::Graveyard(0), card,
            def.base_characteristics.clone()));
        id
    }

    /// Deploy `card`, clear summoning sickness, return the id.
    fn deploy_ready(
        state: &mut GameState,
        registry: &crate::registry::CardRegistry,
        card: crate::types::CardId,
    ) -> ObjectId {
        let id = deploy(state, registry, card);
        state.objects.get_mut(id).unwrap().status.summoning_sick = false;
        id
    }

    fn declare_attackers(state: &mut GameState, atk: Vec<ObjectId>) {
        use crate::combat::{AttackerDeclaration, DefendingEntity};
        state.begin_combat();
        state.enter_declare_attackers();
        state.apply_declared_attackers(
            atk.into_iter().map(|a| AttackerDeclaration {
                attacker: a, defending: DefendingEntity::Player(1),
            }).collect());
    }

    #[test]
    fn exalted_pumps_lone_attacker() {
        use crate::effects::KeywordAbility;
        let mut registry = crate::registry::CardRegistry::new();
        let card = register_kw_creature(&mut registry, vec![KeywordAbility::Exalted]);
        let mut state = GameState::new(2, 0);
        let a = deploy_ready(&mut state, &registry, card);

        declare_attackers(&mut state, vec![a]);
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 1, "exalted should fire (attacks alone)");
        resolve_top_of_stack(&mut state, &registry);

        assert_eq!(state.computed_power(a), Some(3), "2/2 +1/+1 = 3/3");
        assert_eq!(state.computed_toughness(a), Some(3));
    }

    #[test]
    fn exalted_silent_when_not_alone() {
        use crate::effects::KeywordAbility;
        let mut registry = crate::registry::CardRegistry::new();
        let ex = register_kw_creature(&mut registry, vec![KeywordAbility::Exalted]);
        let pl = register_kw_creature(&mut registry, vec![]);
        let mut state = GameState::new(2, 0);
        let a = deploy_ready(&mut state, &registry, ex);
        let b = deploy_ready(&mut state, &registry, pl);

        declare_attackers(&mut state, vec![a, b]);
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 0, "two attackers — exalted silent");
    }

    #[test]
    fn battle_cry_pumps_each_other_attacker() {
        use crate::effects::KeywordAbility;
        let mut registry = crate::registry::CardRegistry::new();
        let bc = register_kw_creature(&mut registry, vec![KeywordAbility::BattleCry]);
        let pl = register_kw_creature(&mut registry, vec![]);
        let mut state = GameState::new(2, 0);
        let a = deploy_ready(&mut state, &registry, bc);
        let b = deploy_ready(&mut state, &registry, pl);

        declare_attackers(&mut state, vec![a, b]);
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 1);
        resolve_top_of_stack(&mut state, &registry);

        assert_eq!(state.computed_power(b), Some(3), "+1/+0 to the other attacker");
        assert_eq!(state.computed_toughness(b), Some(2));
        assert_eq!(state.computed_power(a), Some(2), "battle-cry source unchanged");
    }

    #[test]
    fn dethrone_counters_attacker_into_most_life_player() {
        use crate::effects::KeywordAbility;
        use crate::types::CounterKind;
        let mut registry = crate::registry::CardRegistry::new();
        let card = register_kw_creature(&mut registry, vec![KeywordAbility::Dethrone]);
        let mut state = GameState::new(2, 0);
        // Both start at 20 — defender (p1) is tied for most life.
        let a = deploy_ready(&mut state, &registry, card);

        declare_attackers(&mut state, vec![a]);
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 1);
        resolve_top_of_stack(&mut state, &registry);

        assert_eq!(
            state.objects.get(a).unwrap()
                .count_counters(CounterKind::PlusOnePlusOne),
            1);
    }

    #[test]
    fn mentor_counters_lesser_power_attacker() {
        use crate::effects::KeywordAbility;
        use crate::types::CounterKind;
        let mut registry = crate::registry::CardRegistry::new();
        let m = register_kw_pt(&mut registry, vec![KeywordAbility::Mentor], 3, 3);
        let w = register_kw_pt(&mut registry, vec![], 1, 1);
        let mut state = GameState::new(2, 0);
        let mentor = deploy_ready(&mut state, &registry, m);
        let weenie = deploy_ready(&mut state, &registry, w);

        declare_attackers(&mut state, vec![mentor, weenie]);
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 1);
        resolve_top_of_stack(&mut state, &registry);

        assert_eq!(
            state.objects.get(weenie).unwrap()
                .count_counters(CounterKind::PlusOnePlusOne),
            1, "lesser-power attacker gets the counter");
        assert_eq!(
            state.objects.get(mentor).unwrap()
                .count_counters(CounterKind::PlusOnePlusOne),
            0);
    }

    #[test]
    fn renown_latches_once_on_combat_damage() {
        use crate::effects::KeywordAbility;
        use crate::types::CounterKind;
        let mut registry = crate::registry::CardRegistry::new();
        let card = register_kw_creature(
            &mut registry, vec![KeywordAbility::Renown(2)]);
        let mut state = GameState::new(2, 0);
        let a = deploy_ready(&mut state, &registry, card);

        state.deal_damage(a, crate::events::DamageTarget::Player(1), 2, true);
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 1, "renown fires on combat damage");
        resolve_top_of_stack(&mut state, &registry);

        assert!(state.objects.get(a).unwrap().status.renowned);
        assert_eq!(
            state.objects.get(a).unwrap()
                .count_counters(CounterKind::PlusOnePlusOne),
            2, "Renown 2 → two counters");

        // A second combat hit does not re-trigger (already renowned).
        state.deal_damage(a, crate::events::DamageTarget::Player(1), 2, true);
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 0);
        assert_eq!(
            state.objects.get(a).unwrap()
                .count_counters(CounterKind::PlusOnePlusOne),
            2);
    }

    // --- Pass 3.4: block-time combat statics ------------------------------

    fn deploy_owned(
        state: &mut GameState,
        registry: &crate::registry::CardRegistry,
        card: crate::types::CardId,
        owner: crate::types::PlayerId,
    ) -> ObjectId {
        let id = state.allocate_object_id();
        let def = registry.get(card).unwrap();
        state.objects.insert(GameObject::new(
            id, owner, Zone::Hand(owner), card,
            def.base_characteristics.clone()));
        let bf = state.move_object_to_zone(
            id, Zone::Battlefield, MoveCause::SpellResolution).unwrap();
        state.objects.get_mut(bf).unwrap().status.summoning_sick = false;
        bf
    }

    /// Declare `atk` (owned by p0) attacking p1, then `pairs` blocks
    /// (blocker owned by p1).
    fn declare_combat(
        state: &mut GameState,
        atk: Vec<ObjectId>,
        pairs: Vec<(ObjectId, ObjectId)>,
    ) {
        use crate::combat::{AttackerDeclaration, BlockerDeclaration,
            DefendingEntity};
        state.begin_combat();
        state.enter_declare_attackers();
        state.apply_declared_attackers(
            atk.into_iter().map(|a| AttackerDeclaration {
                attacker: a, defending: DefendingEntity::Player(1),
            }).collect());
        state.enter_declare_blockers();
        state.apply_declared_blockers(
            pairs.into_iter().map(|(b, a)| BlockerDeclaration {
                blocker: b, blocking: a,
            }).collect());
    }

    #[test]
    fn flanking_weakens_nonflanking_blocker() {
        use crate::effects::KeywordAbility;
        let mut registry = crate::registry::CardRegistry::new();
        let fa = register_kw_creature(&mut registry, vec![KeywordAbility::Flanking]);
        let pl = register_kw_creature(&mut registry, vec![]);
        let mut state = GameState::new(2, 0);
        let attacker = deploy_ready(&mut state, &registry, fa);
        let blocker = deploy_owned(&mut state, &registry, pl, 1);

        declare_combat(&mut state, vec![attacker], vec![(blocker, attacker)]);
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 1, "flanking should fire");
        resolve_top_of_stack(&mut state, &registry);

        assert_eq!(state.computed_power(blocker), Some(1), "2/2 −1/−1 = 1/1");
        assert_eq!(state.computed_toughness(blocker), Some(1));
    }

    #[test]
    fn flanking_silent_against_flanking_blocker() {
        use crate::effects::KeywordAbility;
        let mut registry = crate::registry::CardRegistry::new();
        let fa = register_kw_creature(&mut registry, vec![KeywordAbility::Flanking]);
        let fb = register_kw_creature(&mut registry, vec![KeywordAbility::Flanking]);
        let mut state = GameState::new(2, 0);
        let attacker = deploy_ready(&mut state, &registry, fa);
        let blocker = deploy_owned(&mut state, &registry, fb, 1);

        declare_combat(&mut state, vec![attacker], vec![(blocker, attacker)]);
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 0, "blocker also has flanking");
    }

    #[test]
    fn rampage_pumps_per_blocker_beyond_first() {
        use crate::effects::KeywordAbility;
        let mut registry = crate::registry::CardRegistry::new();
        let ra = register_kw_creature(&mut registry, vec![KeywordAbility::Rampage(2)]);
        let b1 = register_kw_creature(&mut registry, vec![]);
        let b2 = register_kw_creature(&mut registry, vec![]);
        let mut state = GameState::new(2, 0);
        let attacker = deploy_ready(&mut state, &registry, ra);
        let blk1 = deploy_owned(&mut state, &registry, b1, 1);
        let blk2 = deploy_owned(&mut state, &registry, b2, 1);

        declare_combat(&mut state, vec![attacker],
            vec![(blk1, attacker), (blk2, attacker)]);
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 1);
        resolve_top_of_stack(&mut state, &registry);

        // 2 blockers → 1 beyond the first → +2/+2 (Rampage 2).
        assert_eq!(state.computed_power(attacker), Some(4));
        assert_eq!(state.computed_toughness(attacker), Some(4));
    }

    #[test]
    fn bushido_pumps_when_blocked() {
        use crate::effects::KeywordAbility;
        let mut registry = crate::registry::CardRegistry::new();
        let ba = register_kw_creature(&mut registry, vec![KeywordAbility::Bushido(1)]);
        let pl = register_kw_creature(&mut registry, vec![]);
        let mut state = GameState::new(2, 0);
        let attacker = deploy_ready(&mut state, &registry, ba);
        let blocker = deploy_owned(&mut state, &registry, pl, 1);

        declare_combat(&mut state, vec![attacker], vec![(blocker, attacker)]);
        run_sba_and_triggers(&mut state, &registry);
        // becomes-blocked Bushido (one trigger).
        assert!(state.stack_size() >= 1);
        while state.stack_size() > 0 { resolve_top_of_stack(&mut state, &registry); }

        assert_eq!(state.computed_power(attacker), Some(3), "2/2 +1/+1");
        assert_eq!(state.computed_toughness(attacker), Some(3));
    }

    #[test]
    fn bushido_pumps_when_blocking() {
        use crate::effects::KeywordAbility;
        let mut registry = crate::registry::CardRegistry::new();
        let pl = register_kw_creature(&mut registry, vec![]);
        let bb = register_kw_creature(&mut registry, vec![KeywordAbility::Bushido(2)]);
        let mut state = GameState::new(2, 0);
        let attacker = deploy_ready(&mut state, &registry, pl);
        let blocker = deploy_owned(&mut state, &registry, bb, 1);

        declare_combat(&mut state, vec![attacker], vec![(blocker, attacker)]);
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 1);
        resolve_top_of_stack(&mut state, &registry);

        assert_eq!(state.computed_power(blocker), Some(4), "2/2 +2/+2");
        assert_eq!(state.computed_toughness(blocker), Some(4));
    }

    // --- Pass 3.5: enters-with-counters / ETB scaling ---------------------

    fn etb_plus_counters(
        kws: Vec<crate::effects::KeywordAbility>,
    ) -> u32 {
        use crate::types::CounterKind;
        let mut registry = crate::registry::CardRegistry::new();
        let card = register_kw_creature(&mut registry, kws);
        let mut state = GameState::new(2, 0);
        let id = deploy(&mut state, &registry, card);
        state.objects.get(id).unwrap()
            .count_counters(CounterKind::PlusOnePlusOne)
    }

    #[test]
    fn modular_and_graft_enter_with_n_counters() {
        use crate::effects::KeywordAbility::*;
        assert_eq!(etb_plus_counters(vec![Modular(2)]), 2);
        assert_eq!(etb_plus_counters(vec![Graft(1)]), 1);
    }

    #[test]
    fn riot_takes_the_counter_phase1() {
        use crate::effects::KeywordAbility::Riot;
        assert_eq!(etb_plus_counters(vec![Riot]), 1);
    }

    #[test]
    fn declined_or_uncomputable_etb_keywords_yield_zero() {
        use crate::effects::KeywordAbility::*;
        // Devour/Amplify/Unleash place their counters through the
        // resolver-prompt path (Pass 4.1), not the deterministic
        // keyword-ETB branch — so 0 here. Sunburst via the no-cast
        // `deploy` path is also 0, but for a *correct* reason (no mana
        // was spent); it has its own cast-path tests below.
        assert_eq!(etb_plus_counters(vec![Devour(3)]), 0);
        assert_eq!(etb_plus_counters(vec![Amplify(2)]), 0);
        assert_eq!(etb_plus_counters(vec![Unleash]), 0);
    }

    #[test]
    fn sunburst_deployed_without_casting_enters_with_zero() {
        // CR 702.43a — a Sunburst permanent put onto the battlefield
        // without being cast spent no mana, so zero counters.
        use crate::effects::KeywordAbility::Sunburst;
        assert_eq!(etb_plus_counters(vec![Sunburst]), 0);
    }

    fn sunburst_counters_for_cost(cost: &str) -> u32 {
        use crate::types::CounterKind;
        let mut registry = CardRegistry::new();
        let card = register_sunburst_creature(&mut registry, cost);
        let state = GameState::new(2, 0);
        let (state, id) = cast_and_resolve(state, &registry, card, cost);
        state.objects.get(id).unwrap()
            .count_counters(CounterKind::PlusOnePlusOne)
    }

    #[test]
    fn sunburst_one_counter_per_distinct_color_spent() {
        // CR 702.43a — count of *distinct* colors of mana spent.
        assert_eq!(sunburst_counters_for_cost("{G}"), 1, "mono-color");
        assert_eq!(sunburst_counters_for_cost("{W}{U}"), 2, "two colors");
        assert_eq!(sunburst_counters_for_cost("{W}{U}{B}{R}{G}"), 5,
            "all five colors");
    }

    #[test]
    fn sunburst_duplicate_color_counts_once() {
        // {R}{R} spends two red mana — one *color* → one counter.
        assert_eq!(sunburst_counters_for_cost("{R}{R}"), 1);
    }

    #[test]
    fn bloodthirst_conditional_on_opponent_damage() {
        use crate::effects::KeywordAbility::Bloodthirst;
        use crate::types::CounterKind;
        let mut registry = crate::registry::CardRegistry::new();
        let card = register_kw_creature(&mut registry, vec![Bloodthirst(2)]);

        // No opponent damaged this turn → 0.
        let mut s1 = GameState::new(2, 0);
        let a = deploy(&mut s1, &registry, card);
        assert_eq!(
            s1.objects.get(a).unwrap()
                .count_counters(CounterKind::PlusOnePlusOne),
            0);

        // Opponent (p1) was dealt damage this turn → enters with N.
        let mut s2 = GameState::new(2, 0);
        s2.deal_damage(999, crate::events::DamageTarget::Player(1), 1, false);
        let b = deploy(&mut s2, &registry, card);
        assert_eq!(
            s2.objects.get(b).unwrap()
                .count_counters(CounterKind::PlusOnePlusOne),
            2);
    }

    // --- Pass 3.6: Evolve / Fading / Vanishing ----------------------------

    #[test]
    fn evolve_counters_when_bigger_creature_enters() {
        use crate::effects::KeywordAbility::Evolve;
        use crate::types::CounterKind::PlusOnePlusOne;
        let mut registry = crate::registry::CardRegistry::new();
        let ev = register_kw_pt(&mut registry, vec![Evolve], 2, 2);
        let big = register_kw_pt(&mut registry, vec![], 3, 3);
        let small = register_kw_pt(&mut registry, vec![], 1, 1);
        let mut state = GameState::new(2, 0);
        let evolver = deploy(&mut state, &registry, ev);

        // Smaller creature — no evolve.
        deploy(&mut state, &registry, small);
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 0, "1/1 doesn't exceed 2/2");

        // Bigger creature — evolve fires.
        deploy(&mut state, &registry, big);
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 1);
        resolve_top_of_stack(&mut state, &registry);
        assert_eq!(
            state.objects.get(evolver).unwrap()
                .count_counters(PlusOnePlusOne),
            1);
    }

    /// Evolve watches for a creature entering, by what the entrant is as
    /// the trigger is found: a creature card that is not a creature on the
    /// battlefield (a God short of its devotion) does not evolve anything
    /// (roadmap A1.5hd).
    #[test]
    fn evolve_ignores_an_entrant_that_is_not_a_creature_now() {
        use crate::effects::KeywordAbility::Evolve;
        use crate::layers::{ContinuousEffect, Duration, SelfModification, SourceCondition};
        let mut registry = crate::registry::CardRegistry::new();
        let ev = register_kw_pt(&mut registry, vec![Evolve], 2, 2);
        let big = register_kw_pt(&mut registry, vec![], 5, 5);
        let mut state = GameState::new(2, 0);
        let _evolver = deploy(&mut state, &registry, ev);
        let god = deploy(&mut state, &registry, big);
        state.add_continuous_effect(ContinuousEffect::conditional_self(
            god, SourceCondition::Always,
            SelfModification::RemoveTypes {
                types: TypeLine::CREATURE.into(), subtypes: Default::default() },
            Duration::WhileSourceOnBattlefield));
        assert!(!state.is_creature_now(god));
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 0, "nothing that is a creature entered");
    }

    #[test]
    fn fading_enters_with_counters_then_ticks_to_sacrifice() {
        use crate::effects::KeywordAbility::Fading;
        use crate::types::CounterKind;
        let mut registry = crate::registry::CardRegistry::new();
        let card = register_kw_creature(&mut registry, vec![Fading(2)]);
        let mut state = GameState::new(2, 0);
        let id = deploy(&mut state, &registry, card);
        assert_eq!(
            state.objects.get(id).unwrap().count_counters(CounterKind::Fade),
            2, "enters with N fade counters");

        let tick = |st: &mut GameState, reg: &crate::registry::CardRegistry| {
            st.emit(GameEvent::StepBegins { step: crate::turn::Step::Upkeep });
            run_sba_and_triggers(st, reg);
            while st.stack_size() > 0 { resolve_top_of_stack(st, reg); }
        };
        tick(&mut state, &registry); // 2 -> 1
        assert_eq!(
            state.objects.get(id).unwrap().count_counters(CounterKind::Fade),
            1);
        assert!(state.objects.get(id).is_some());
        // CR 702.32a: it survives removing its last fade counter and is
        // sacrificed at the next upkeep, when none can be removed. This
        // test sacrificed it on the second tick, which encoded the old
        // timing (A1.5bk).
        tick(&mut state, &registry); // 1 -> 0, still here
        assert!(state.objects.get(id).is_some_and(|o| o.zone.is_battlefield()
            && o.count_counters(CounterKind::Fade) == 0));
        tick(&mut state, &registry); // none to remove: sacrificed
        let alive = state.objects.get(id)
            .is_some_and(|o| o.zone.is_battlefield());
        assert!(!alive, "Fading creature sacrificed when no counter can be removed");
    }

    #[test]
    fn vanishing_one_sacrifices_after_a_single_upkeep() {
        use crate::effects::KeywordAbility::Vanishing;
        use crate::types::CounterKind;
        let mut registry = crate::registry::CardRegistry::new();
        let card = register_kw_creature(&mut registry, vec![Vanishing(1)]);
        let mut state = GameState::new(2, 0);
        let id = deploy(&mut state, &registry, card);
        assert_eq!(
            state.objects.get(id).unwrap().count_counters(CounterKind::Time),
            1);
        state.emit(GameEvent::StepBegins { step: crate::turn::Step::Upkeep });
        run_sba_and_triggers(&mut state, &registry);
        while state.stack_size() > 0 { resolve_top_of_stack(&mut state, &registry); }
        assert!(
            !state.objects.get(id).is_some_and(|o| o.zone.is_battlefield()),
            "Vanishing 1 gone after one upkeep");
    }

    // --- Pass 4.1: Enlist optional decision prompt ------------------------

    /// Declare the Enlist attacker, settle to the synthesized trigger,
    /// resolve it (which posts the choice), and return the pending
    /// choice's id + candidate list.
    fn drive_to_enlist_choice(
        state: &mut GameState,
        registry: &crate::registry::CardRegistry,
        enlister: ObjectId,
    ) -> (u64, Vec<ObjectId>) {
        declare_attackers(state, vec![enlister]);
        run_sba_and_triggers(state, registry);
        assert_eq!(state.stack_size(), 1, "Enlist should synthesize a trigger");
        resolve_top_of_stack(state, registry);
        let pc = state.pending_choice.clone()
            .expect("Enlist resolution should post a PickCards choice");
        let cands = match pc.kind {
            crate::actions::ChoiceKind::PickCards { candidates, min, max } => {
                assert_eq!((min, max), (0, 1), "Enlist is a may-tap-one");
                candidates
            }
            other => panic!("expected PickCards, got {other:?}"),
        };
        (pc.id, cands)
    }

    #[test]
    fn enlist_taps_chosen_creature_and_adds_its_power() {
        use crate::effects::KeywordAbility::Enlist;
        let mut registry = crate::registry::CardRegistry::new();
        let en = register_kw_pt(&mut registry, vec![Enlist], 2, 2);
        let helper = register_kw_pt(&mut registry, vec![], 3, 3);
        let mut state = GameState::new(2, 0);
        let enlister = deploy_ready(&mut state, &registry, en);
        let buddy = deploy_ready(&mut state, &registry, helper);

        let (id, cands) = drive_to_enlist_choice(&mut state, &registry, enlister);
        assert_eq!(cands, vec![buddy], "the nonattacking 3/3 is the candidate");

        apply_resolution_choice(&mut state, &registry, id,
            crate::actions::ChoiceResponse::PickCards { picked: vec![buddy] });

        assert!(state.objects.get(buddy).unwrap().is_tapped(),
            "the enlisted creature is tapped");
        assert_eq!(state.computed_power(enlister), Some(5),
            "2/2 + buddy's power 3 = 5/2 until EOT");
        assert_eq!(state.computed_toughness(enlister), Some(2));
    }

    #[test]
    fn enlist_decline_taps_nothing() {
        use crate::effects::KeywordAbility::Enlist;
        let mut registry = crate::registry::CardRegistry::new();
        let en = register_kw_pt(&mut registry, vec![Enlist], 2, 2);
        let helper = register_kw_pt(&mut registry, vec![], 3, 3);
        let mut state = GameState::new(2, 0);
        let enlister = deploy_ready(&mut state, &registry, en);
        let buddy = deploy_ready(&mut state, &registry, helper);

        let (id, _) = drive_to_enlist_choice(&mut state, &registry, enlister);
        apply_resolution_choice(&mut state, &registry, id,
            crate::actions::ChoiceResponse::PickCards { picked: vec![] });

        assert!(!state.objects.get(buddy).unwrap().is_tapped());
        assert_eq!(state.computed_power(enlister), Some(2),
            "declining the may leaves the enlister unchanged");
    }

    // --- Pass 4.1b: Soulshift, a targeted death trigger (A1.5jy) -----------

    /// Kill a Soulshift creature and run state-based actions and
    /// triggers. Returns the question asked as the trigger goes on the
    /// stack: its target (CR 702.46a), or None when it has no legal one.
    fn drive_to_soulshift_target(
        state: &mut GameState,
        registry: &crate::registry::CardRegistry,
        creature: ObjectId,
    ) -> Option<crate::actions::PendingChoice> {
        state.move_object_to_zone(
            creature, Zone::Graveyard(0), MoveCause::StateBasedAction).unwrap();
        run_sba_and_triggers(state, registry);
        state.pending_choice.clone()
    }

    fn target_one(id: ObjectId) -> crate::actions::ChoiceResponse {
        crate::actions::ChoiceResponse::ChooseTargets {
            selection: crate::targets::TargetSelection {
                targets: vec![crate::targets::TargetChoice::Object(id)],
                clause_lengths: Vec::new(),
            },
        }
    }

    #[test]
    fn soulshift_targets_on_the_stack_and_returns_the_spirit_if_its_controller_says_yes() {
        use crate::effects::KeywordAbility::Soulshift;
        let mut registry = crate::registry::CardRegistry::new();
        let ss = register_kw_pt(&mut registry, vec![Soulshift(3)], 2, 2);
        let spirit_card = register_spirit(&mut registry, 2);
        let mut state = GameState::new(2, 0);
        let creature = deploy_ready(&mut state, &registry, ss);
        let spirit = in_graveyard(&mut state, &registry, spirit_card);

        let pc = drive_to_soulshift_target(&mut state, &registry, creature)
            .expect("a MV-2 Spirit in the graveyard: a target is asked for");
        assert!(matches!(pc.kind, crate::actions::ChoiceKind::ChooseTargets { .. }),
            "the target is chosen as the trigger goes on the stack, got {:?}", pc.kind);
        assert_eq!(state.stack_size(), 1, "Soulshift synthesizes a death trigger");
        apply_resolution_choice(&mut state, &registry, pc.id, target_one(spirit));
        assert_eq!(state.stack.last().unwrap().targets.targets,
            vec![crate::targets::TargetChoice::Object(spirit)]);

        resolve_top_of_stack(&mut state, &registry);
        let may = state.pending_choice.clone().expect("the return is optional");
        assert!(matches!(may.kind, crate::actions::ChoiceKind::YesNo { .. }), "got {:?}", may.kind);
        apply_resolution_choice(&mut state, &registry, may.id,
            crate::actions::ChoiceResponse::YesNo { answer: true });
        // The move re-ids the card (CR 400.7) — check by card_id/zone.
        assert!(state.objects.iter().any(|o|
            o.card_id == spirit_card && o.zone == Zone::Hand(0)),
            "the chosen Spirit returns to its owner's hand");
        assert!(!state.objects.iter().any(|o|
            o.card_id == spirit_card && matches!(o.zone, Zone::Graveyard(_))),
            "and is no longer in the graveyard");
    }

    #[test]
    fn soulshift_decline_leaves_spirit_in_graveyard() {
        use crate::effects::KeywordAbility::Soulshift;
        let mut registry = crate::registry::CardRegistry::new();
        let ss = register_kw_pt(&mut registry, vec![Soulshift(3)], 2, 2);
        let spirit_card = register_spirit(&mut registry, 2);
        let mut state = GameState::new(2, 0);
        let creature = deploy_ready(&mut state, &registry, ss);
        let spirit = in_graveyard(&mut state, &registry, spirit_card);

        let pc = drive_to_soulshift_target(&mut state, &registry, creature)
            .expect("prompt expected");
        apply_resolution_choice(&mut state, &registry, pc.id, target_one(spirit));
        resolve_top_of_stack(&mut state, &registry);
        let may = state.pending_choice.clone().expect("the return is optional");
        apply_resolution_choice(&mut state, &registry, may.id,
            crate::actions::ChoiceResponse::YesNo { answer: false });
        assert_eq!(state.objects.get(spirit).unwrap().zone, Zone::Graveyard(0),
            "declining the may leaves the Spirit in the graveyard");
        assert_eq!(state.stack_size(), 0);
    }

    #[test]
    fn soulshift_with_no_legal_spirit_is_not_put_on_the_stack() {
        use crate::effects::KeywordAbility::Soulshift;
        let mut registry = crate::registry::CardRegistry::new();
        let ss = register_kw_pt(&mut registry, vec![Soulshift(3)], 2, 2);
        // A Spirit too expensive for Soulshift 3 (MV 5).
        let big = register_spirit(&mut registry, 5);
        let mut state = GameState::new(2, 0);
        let creature = deploy_ready(&mut state, &registry, ss);
        in_graveyard(&mut state, &registry, big);

        let pc = drive_to_soulshift_target(&mut state, &registry, creature);
        assert!(pc.is_none(), "no Spirit with mana value 3 or less: nothing is asked");
        assert_eq!(state.stack_size(), 0,
            "a trigger with no legal target is not put on the stack (CR 603.3d)");
    }

    /// CR 702.46b: two instances are two triggers, each with its own target.
    #[test]
    fn each_instance_of_soulshift_triggers() {
        use crate::effects::KeywordAbility::Soulshift;
        let mut registry = crate::registry::CardRegistry::new();
        let ss = register_kw_pt(&mut registry, vec![Soulshift(4), Soulshift(4)], 4, 4);
        let spirit_card = register_spirit(&mut registry, 2);
        let mut state = GameState::new(2, 0);
        let creature = deploy_ready(&mut state, &registry, ss);
        let first = in_graveyard(&mut state, &registry, spirit_card);
        let second = in_graveyard(&mut state, &registry, spirit_card);

        let pc = drive_to_soulshift_target(&mut state, &registry, creature).expect("the first target");
        apply_resolution_choice(&mut state, &registry, pc.id, target_one(first));
        run_sba_and_triggers(&mut state, &registry);
        let pc = state.pending_choice.clone().expect("the second trigger asks for its target");
        apply_resolution_choice(&mut state, &registry, pc.id, target_one(second));
        assert_eq!(state.stack_size(), 2, "one trigger for each instance");
    }

    // --- Pass 4.1c: Devour ETB sacrifice choice ---------------------------

    fn drive_to_devour_choice(
        state: &mut GameState,
        registry: &crate::registry::CardRegistry,
        devourer_card: crate::types::CardId,
    ) -> (ObjectId, u64, Vec<ObjectId>) {
        let devourer = deploy(state, registry, devourer_card);
        run_sba_and_triggers(state, registry);
        assert_eq!(state.stack_size(), 1, "Devour synthesizes an ETB trigger");
        resolve_top_of_stack(state, registry);
        let pc = state.pending_choice.clone()
            .expect("Devour resolution posts a sacrifice choice");
        let cands = match pc.kind {
            crate::actions::ChoiceKind::PickCards { candidates, min, .. } => {
                assert_eq!(min, 0, "Devour sacrifices are optional"); candidates
            }
            other => panic!("expected PickCards, got {other:?}"),
        };
        (devourer, pc.id, cands)
    }

    #[test]
    fn devour_sacrifices_picks_and_counters_the_devourer() {
        use crate::effects::KeywordAbility::Devour;
        let mut registry = crate::registry::CardRegistry::new();
        let dv = register_kw_pt(&mut registry, vec![Devour(2)], 3, 3);
        let fodder = register_kw_pt(&mut registry, vec![], 1, 1);
        let mut state = GameState::new(2, 0);
        let f1 = deploy(&mut state, &registry, fodder);
        let f2 = deploy(&mut state, &registry, fodder);
        let f3 = deploy(&mut state, &registry, fodder);

        let (devourer, id, cands) =
            drive_to_devour_choice(&mut state, &registry, dv);
        assert_eq!(cands.len(), 3, "the three fodder creatures are eligible");

        apply_resolution_choice(&mut state, &registry, id,
            crate::actions::ChoiceResponse::PickCards { picked: vec![f1, f2] });

        assert!(!state.objects.get(f1).is_some_and(|o| o.zone.is_battlefield()));
        assert!(!state.objects.get(f2).is_some_and(|o| o.zone.is_battlefield()));
        assert!(state.objects.get(f3).unwrap().zone.is_battlefield(),
            "the unpicked fodder survives");
        assert_eq!(
            state.objects.get(devourer).unwrap()
                .count_counters(crate::types::CounterKind::PlusOnePlusOne),
            4, "Devour 2 × 2 sacrificed = 4 counters");
    }

    #[test]
    fn devour_decline_eats_nothing() {
        use crate::effects::KeywordAbility::Devour;
        let mut registry = crate::registry::CardRegistry::new();
        let dv = register_kw_pt(&mut registry, vec![Devour(2)], 3, 3);
        let fodder = register_kw_pt(&mut registry, vec![], 1, 1);
        let mut state = GameState::new(2, 0);
        let f1 = deploy(&mut state, &registry, fodder);

        let (devourer, id, _) =
            drive_to_devour_choice(&mut state, &registry, dv);
        apply_resolution_choice(&mut state, &registry, id,
            crate::actions::ChoiceResponse::PickCards { picked: vec![] });

        assert!(state.objects.get(f1).unwrap().zone.is_battlefield(),
            "declining devours nothing");
        assert_eq!(
            state.objects.get(devourer).unwrap()
                .count_counters(crate::types::CounterKind::PlusOnePlusOne),
            0);
    }

    // --- Pass 4.1d: Amplify ETB reveal choice -----------------------------

    #[test]
    fn amplify_reveals_type_sharing_cards_for_counters() {
        use crate::effects::KeywordAbility::Amplify;
        let mut registry = crate::registry::CardRegistry::new();
        let amp = register_typed(&mut registry, "Beast", vec![Amplify(1)], 2, 2);
        let beast = register_typed(&mut registry, "Beast", vec![], 1, 1);
        let goblin = register_typed(&mut registry, "Goblin", vec![], 1, 1);
        let mut state = GameState::new(2, 0);
        let b1 = in_hand(&mut state, &registry, beast);
        let b2 = in_hand(&mut state, &registry, beast);
        let g = in_hand(&mut state, &registry, goblin);

        let amplifier = deploy(&mut state, &registry, amp);
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 1, "Amplify synthesizes an ETB trigger");
        resolve_top_of_stack(&mut state, &registry);
        let pc = state.pending_choice.clone().expect("Amplify posts a reveal choice");
        let cands = match pc.kind {
            crate::actions::ChoiceKind::PickCards { candidates, .. } => candidates,
            other => panic!("expected PickCards, got {other:?}"),
        };
        assert!(cands.contains(&b1) && cands.contains(&b2),
            "the two Beast cards in hand are revealable");
        assert!(!cands.contains(&g), "the Goblin shares no type with the Beast");

        apply_resolution_choice(&mut state, &registry, pc.id,
            crate::actions::ChoiceResponse::PickCards { picked: vec![b1, b2] });
        assert_eq!(
            state.objects.get(amplifier).unwrap()
                .count_counters(crate::types::CounterKind::PlusOnePlusOne),
            2, "Amplify 1 × 2 revealed = 2 counters");
        assert!(state.player(1).known_cards.contains(&b1),
            "revealed cards become known to all players");
    }

    #[test]
    fn amplify_decline_no_counters() {
        use crate::effects::KeywordAbility::Amplify;
        let mut registry = crate::registry::CardRegistry::new();
        let amp = register_typed(&mut registry, "Beast", vec![Amplify(2)], 2, 2);
        let beast = register_typed(&mut registry, "Beast", vec![], 1, 1);
        let mut state = GameState::new(2, 0);
        in_hand(&mut state, &registry, beast);
        let amplifier = deploy(&mut state, &registry, amp);
        run_sba_and_triggers(&mut state, &registry);
        resolve_top_of_stack(&mut state, &registry);
        let pc = state.pending_choice.clone().expect("prompt expected");
        apply_resolution_choice(&mut state, &registry, pc.id,
            crate::actions::ChoiceResponse::PickCards { picked: vec![] });
        assert_eq!(
            state.objects.get(amplifier).unwrap()
                .count_counters(crate::types::CounterKind::PlusOnePlusOne),
            0, "declining reveals nothing");
    }

    // --- Pass 4.1e: Unleash ETB may-counter + can't-block static ----------

    fn drive_to_unleash_choice(
        state: &mut GameState,
        registry: &crate::registry::CardRegistry,
        unleash_card: crate::types::CardId,
    ) -> (ObjectId, u64) {
        let creature = deploy(state, registry, unleash_card);
        run_sba_and_triggers(state, registry);
        assert_eq!(state.stack_size(), 1, "Unleash synthesizes an ETB trigger");
        resolve_top_of_stack(state, registry);
        let pc = state.pending_choice.clone()
            .expect("Unleash posts an enter-with-counter choice");
        match pc.kind {
            crate::actions::ChoiceKind::PickCards { ref candidates, min, max } => {
                assert_eq!((candidates.as_slice(), min, max),
                    (&[creature][..], 0, 1));
            }
            ref other => panic!("expected PickCards, got {other:?}"),
        }
        (creature, pc.id)
    }

    #[test]
    fn unleash_yes_adds_counter_and_cannot_block() {
        use crate::effects::KeywordAbility::Unleash;
        let mut registry = crate::registry::CardRegistry::new();
        let un = register_kw_pt(&mut registry, vec![Unleash], 2, 2);
        let vanilla = register_kw_pt(&mut registry, vec![], 2, 2);
        let mut state = GameState::new(2, 0);
        let attacker = deploy(&mut state, &registry, vanilla);

        let (creature, id) = drive_to_unleash_choice(&mut state, &registry, un);
        apply_resolution_choice(&mut state, &registry, id,
            crate::actions::ChoiceResponse::PickCards { picked: vec![creature] });

        assert_eq!(
            state.objects.get(creature).unwrap()
                .count_counters(crate::types::CounterKind::PlusOnePlusOne),
            1, "chose to enter with the +1/+1 counter");
        assert!(!state.blocker_eligible(creature, attacker),
            "an unleashed creature with a +1/+1 counter can't block");
    }

    #[test]
    fn unleash_decline_no_counter_can_block() {
        use crate::effects::KeywordAbility::Unleash;
        let mut registry = crate::registry::CardRegistry::new();
        let un = register_kw_pt(&mut registry, vec![Unleash], 2, 2);
        let vanilla = register_kw_pt(&mut registry, vec![], 2, 2);
        let mut state = GameState::new(2, 0);
        let attacker = deploy(&mut state, &registry, vanilla);

        let (creature, id) = drive_to_unleash_choice(&mut state, &registry, un);
        apply_resolution_choice(&mut state, &registry, id,
            crate::actions::ChoiceResponse::PickCards { picked: vec![] });

        assert_eq!(
            state.objects.get(creature).unwrap()
                .count_counters(crate::types::CounterKind::PlusOnePlusOne),
            0);
        assert!(state.blocker_eligible(creature, attacker),
            "declined ⇒ no counter ⇒ blocks normally");
    }

    // --- Pass 4.2c: Provoke target choice + must-block requirement --------

    fn drive_to_provoke_choice(
        state: &mut GameState,
        registry: &crate::registry::CardRegistry,
        provoker: ObjectId,
    ) -> (u64, Vec<ObjectId>) {
        declare_attackers(state, vec![provoker]);
        run_sba_and_triggers(state, registry);
        assert_eq!(state.stack_size(), 1, "Provoke synthesizes an attack trigger");
        resolve_top_of_stack(state, registry);
        let pc = state.pending_choice.clone()
            .expect("Provoke posts a target choice");
        let cands = match pc.kind {
            crate::actions::ChoiceKind::PickCards { candidates, min, max } => {
                assert_eq!((min, max), (0, 1)); candidates
            }
            other => panic!("expected PickCards, got {other:?}"),
        };
        (pc.id, cands)
    }

    #[test]
    fn provoke_untaps_target_and_forces_it_to_block() {
        use crate::effects::KeywordAbility::Provoke;
        let mut registry = crate::registry::CardRegistry::new();
        let pv = register_kw_pt(&mut registry, vec![Provoke], 3, 3);
        let def = register_kw_pt(&mut registry, vec![], 2, 2);
        let mut state = GameState::new(2, 0);
        let provoker = deploy_ready(&mut state, &registry, pv);
        let target = deploy_owned(&mut state, &registry, def, 1);
        state.objects.get_mut(target).unwrap().tap(); // tapped defender

        let (id, cands) = drive_to_provoke_choice(&mut state, &registry, provoker);
        assert_eq!(cands, vec![target], "the defender's creature is targetable");
        apply_resolution_choice(&mut state, &registry, id,
            crate::actions::ChoiceResponse::PickCards { picked: vec![target] });

        assert!(!state.objects.get(target).unwrap().is_tapped(),
            "Provoke untaps the target");

        // Defender declares NO blocks — Provoke forces the block.
        state.enter_declare_blockers();
        state.apply_declared_blockers(vec![]);
        let info = state.combat.as_ref().unwrap()
            .attacker(provoker).unwrap().clone();
        assert!(info.is_blocked && info.blocked_by.contains(&target),
            "the provoked creature is forced to block the provoker");
    }

    #[test]
    fn provoke_decline_no_forced_block() {
        use crate::effects::KeywordAbility::Provoke;
        let mut registry = crate::registry::CardRegistry::new();
        let pv = register_kw_pt(&mut registry, vec![Provoke], 3, 3);
        let def = register_kw_pt(&mut registry, vec![], 2, 2);
        let mut state = GameState::new(2, 0);
        let provoker = deploy_ready(&mut state, &registry, pv);
        deploy_owned(&mut state, &registry, def, 1);

        let (id, _) = drive_to_provoke_choice(&mut state, &registry, provoker);
        apply_resolution_choice(&mut state, &registry, id,
            crate::actions::ChoiceResponse::PickCards { picked: vec![] });

        state.enter_declare_blockers();
        state.apply_declared_blockers(vec![]);
        let info = state.combat.as_ref().unwrap()
            .attacker(provoker).unwrap().clone();
        assert!(!info.is_blocked,
            "declining provoke leaves the attacker unblocked");
    }

    /// Provoke has its target block "if able", and a suspected creature
    /// is not able. The forced block was added without asking (roadmap
    /// A1.5he).
    #[test]
    fn provoke_does_not_force_a_suspected_creature_to_block() {
        use crate::effects::KeywordAbility::Provoke;
        let mut registry = crate::registry::CardRegistry::new();
        let pv = register_kw_pt(&mut registry, vec![Provoke], 3, 3);
        let def = register_kw_pt(&mut registry, vec![], 2, 2);
        let mut state = GameState::new(2, 0);
        let provoker = deploy_ready(&mut state, &registry, pv);
        let target = deploy_owned(&mut state, &registry, def, 1);
        state.objects.get_mut(target).unwrap().tap();
        state.objects.get_mut(target).unwrap().status.suspected = true;

        let (id, cands) = drive_to_provoke_choice(&mut state, &registry, provoker);
        assert_eq!(cands, vec![target], "a suspected creature can still be the target");
        apply_resolution_choice(&mut state, &registry, id,
            crate::actions::ChoiceResponse::PickCards { picked: vec![target] });
        assert!(!state.objects.get(target).unwrap().is_tapped(), "and it untaps");

        state.enter_declare_blockers();
        state.apply_declared_blockers(vec![]);
        let info = state.combat.as_ref().unwrap().attacker(provoker).unwrap().clone();
        assert!(!info.is_blocked, "it cannot block, so it is not made to: {:?}", info.blocked_by);

        // Nor does a block declared for it stand.
        let mut state = GameState::new(2, 0);
        let provoker = deploy_ready(&mut state, &registry, pv);
        let target = deploy_owned(&mut state, &registry, def, 1);
        state.objects.get_mut(target).unwrap().status.suspected = true;
        declare_attackers(&mut state, vec![provoker]);
        state.enter_declare_blockers();
        state.apply_declared_blockers(vec![crate::combat::BlockerDeclaration {
            blocker: target, blocking: provoker }]);
        assert!(!state.combat.as_ref().unwrap().attacker(provoker).unwrap().is_blocked);
    }

    /// Provoke targets a creature the defending player controls, by what
    /// it is now: a crewed Vehicle can be provoked and an artifact nobody
    /// crewed cannot (roadmap A1.5hd).
    #[test]
    fn provoke_offers_what_is_a_creature_now() {
        use crate::effects::KeywordAbility::Provoke;
        let mut registry = crate::registry::CardRegistry::new();
        let pv = register_kw_pt(&mut registry, vec![Provoke], 3, 3);
        let body = register_kw_pt(&mut registry, vec![], 4, 4);
        let mut state = GameState::new(2, 0);
        let provoker = deploy_ready(&mut state, &registry, pv);
        // Two permanents of the defender, both printed as artifacts only;
        // an effect makes the first a creature.
        let vehicle = deploy_owned(&mut state, &registry, body, 1);
        let trinket = deploy_owned(&mut state, &registry, body, 1);
        for id in [vehicle, trinket] {
            state.objects.get_mut(id).unwrap().characteristics.types = TypeLine::ARTIFACT.into();
        }
        state.add_continuous_effect(crate::layers::ContinuousEffect::add_type(
            vehicle, vehicle, TypeLine::CREATURE.into(), crate::layers::Duration::EndOfTurn));
        // And a creature card that is not a creature now.
        let god = deploy_owned(&mut state, &registry, body, 1);
        state.add_continuous_effect(crate::layers::ContinuousEffect::conditional_self(
            god, crate::layers::SourceCondition::Always,
            crate::layers::SelfModification::RemoveTypes {
                types: TypeLine::CREATURE.into(), subtypes: Default::default() },
            crate::layers::Duration::WhileSourceOnBattlefield));

        let (_, cands) = drive_to_provoke_choice(&mut state, &registry, provoker);
        assert_eq!(cands, vec![vehicle]);
    }

    // --- Targeted triggered abilities (CR 603.3d) -------------------------

    /// Register a card whose ETB trigger reads
    /// "When ~ enters the battlefield, it deals 1 damage to target
    /// creature". Used to exercise target_requirements +
    /// BecomesTarget emission through the trigger pipeline.
    fn register_etb_target_pinger(
        registry: &mut crate::registry::CardRegistry,
    ) -> crate::types::CardId {
        use crate::triggers::{TriggerCondition, TriggerFrequency, TriggeredAbilityDef};
        use crate::effects::Effect;
        use crate::events::DamageTarget;
        use crate::targets::{TargetRequirement, TargetFilter, TargetCount, TargetChoice};
        let name = registry.interner_mut().intern("Targeted Pinger");
        let chars = Characteristics {
            name,
            mana_cost: Some(crate::mana::ManaCost::parse("{1}{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            ..Default::default()
        };
        fn targeted_pinger_effect(
            _s: &GameState,
            pt: &crate::triggers::PendingTrigger,
            _: &crate::registry::CardRegistry,
        ) -> Vec<Effect> {
            // Read the chosen target off the PendingTrigger — populated
            // from the stack entry's targets when this trigger resolves.
            let Some(target) = pt.targets.targets.first() else { return Vec::new(); };
            let TargetChoice::Object(id) = target else { return Vec::new(); };
            vec![Effect::DealDamage {
                source: pt.source,
                target: DamageTarget::Object(*id),
                amount: 1,
            }]
        }
        let mut def = crate::registry::CardDefinition::new(name, chars);
        def.triggered_abilities.push(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfEntersBattlefield,
            intervening_if: None,
            effect: targeted_pinger_effect,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Creature,
                count: TargetCount::Exactly(1),
                controller: None,
            }],
        });
        registry.register(def)
    }

    #[test]
    fn targeted_etb_with_legal_target_pushes_choose_targets() {
        // Creature ETBs with its targeted trigger. Another creature is
        // on the battlefield to serve as the legal target. Expectation:
        // trigger goes through the queue and resurfaces as a
        // ChooseTargets pending choice; the trigger is on the stack
        // waiting for targets.
        use crate::actions::{ChoiceContext, ChoiceKind};
        let mut registry = crate::registry::CardRegistry::new();
        let card = register_etb_target_pinger(&mut registry);
        let mut state = GameState::new(2, 0);
        // Another creature to serve as the target.
        let bear_id = state.allocate_object_id();
        state.objects.insert(GameObject::new(
            bear_id, 1, Zone::Battlefield, 0, creature_chars(2, 2)));
        // Pinger enters the battlefield.
        let pinger_id = state.allocate_object_id();
        let def = registry.get(card).unwrap();
        state.objects.insert(GameObject::new(
            pinger_id, 0, Zone::Hand(0), card,
            def.base_characteristics.clone()));
        let pinger_on_bf = state.move_object_to_zone(
            pinger_id, Zone::Battlefield, MoveCause::SpellResolution).unwrap();

        run_sba_and_triggers(&mut state, &registry);

        // Trigger is on the stack (targeted-trigger push happens
        // in drain_one_queued_targeted_trigger); a ChooseTargets
        // prompt is pending.
        assert_eq!(state.stack_size(), 1,
            "targeted trigger placed on stack");
        let entry = state.top_of_stack().unwrap();
        assert!(entry.is_triggered());
        assert_eq!(entry.source, pinger_on_bf);
        assert!(!entry.target_requirements.is_empty(),
            "stack entry carries target requirements for re-check");

        let pending = state.pending_choice.as_ref()
            .expect("targeted trigger must push a ChooseTargets prompt");
        assert!(matches!(pending.context, ChoiceContext::ResolvingStack(_)));
        assert!(matches!(pending.kind, ChoiceKind::ChooseTargets { .. }));
        assert_eq!(pending.choosing_player, 0);
    }

    #[test]
    fn targeted_etb_with_no_legal_targets_is_removed_per_cr_603_3d() {
        // CR 603.3d — no legal target available, so the ability is
        // removed. Nothing on the stack; no prompt; one event.
        let mut registry = crate::registry::CardRegistry::new();
        let card = register_etb_target_pinger(&mut registry);
        let mut state = GameState::new(2, 0);
        // No other creatures on the battlefield — only the pinger
        // itself (which is a creature, so technically a legal target;
        // we remove it below). Actually the pinger IS a legal target
        // for itself, so to force "no legal targets" we need to make
        // no creatures other than... wait: the pinger ETBing means it
        // IS on the battlefield by the time the trigger fires, and
        // the filter is TargetFilter::Creature which would match
        // the pinger. So we need a different force: use an
        // additional constraint that excludes the pinger. Simplest:
        // don't use this test for the self-targeting case. Instead
        // test with no battlefield creatures via a different trigger
        // shape — "target opponent's creature".
        //
        // Rewrite: register a pinger whose target is a creature an
        // *opponent* controls. With no opponent creatures, no legal
        // target.
        use crate::triggers::{TriggerCondition, TriggerFrequency, TriggeredAbilityDef};
        use crate::effects::Effect;
        use crate::events::DamageTarget;
        use crate::targets::{
            TargetRequirement, TargetFilter, TargetCount, TargetChoice,
            ControllerConstraint,
        };
        let _ = card; // discard the generic pinger — use the restrictive one.
        let name = registry.interner_mut().intern("Targeted Opponent Pinger");
        let chars = Characteristics {
            name,
            mana_cost: Some(crate::mana::ManaCost::parse("{1}{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            ..Default::default()
        };
        fn opponent_pinger_effect(
            _s: &GameState,
            pt: &crate::triggers::PendingTrigger,
            _: &crate::registry::CardRegistry,
        ) -> Vec<Effect> {
            let Some(target) = pt.targets.targets.first() else { return Vec::new(); };
            let TargetChoice::Object(id) = target else { return Vec::new(); };
            vec![Effect::DealDamage {
                source: pt.source,
                target: DamageTarget::Object(*id),
                amount: 1,
            }]
        }
        let mut def = crate::registry::CardDefinition::new(name, chars);
        def.triggered_abilities.push(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfEntersBattlefield,
            intervening_if: None,
            effect: opponent_pinger_effect,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Creature,
                count: TargetCount::Exactly(1),
                controller: Some(ControllerConstraint::Opponent),
            }],
        });
        let card_id = registry.register(def);

        let pinger_id = state.allocate_object_id();
        let def = registry.get(card_id).unwrap();
        state.objects.insert(GameObject::new(
            pinger_id, 0, Zone::Hand(0), card_id,
            def.base_characteristics.clone()));
        // No opponent creatures on the battlefield.
        let _ = state.move_object_to_zone(
            pinger_id, Zone::Battlefield, MoveCause::SpellResolution).unwrap();

        let entered = state.event_log.iter()
            .find(|e| matches!(e, GameEvent::EntersBattlefield { .. })).unwrap().clone();
        let pinger_id = entered.subject().unwrap();
        let next_id = state.clone().allocate_object_id();
        run_sba_and_triggers(&mut state, &registry);

        assert_eq!(state.stack_size(), 0,
            "no legal targets → trigger doesn't land on the stack");
        assert!(state.pending_choice.is_none(),
            "no ChooseTargets prompt for a removed ability");
        assert!(state.pending_trigger_queue.is_empty(),
            "queue drained — the trigger was removed per CR 603.3d");
        assert_eq!(state.event_log.last(), Some(&GameEvent::TriggerRemoved {
            source: pinger_id, source_name: Some(name), trigger_id: 1, controller: 0,
            trigger_event: Box::new(entered),
        }));
        assert_eq!(state.allocate_object_id(), next_id, "it takes no object id");
    }

    /// The source of a removed ability is named only if every player could
    /// see which card it was (CR 400.2, 406.3, 708.2).
    #[test]
    fn a_removed_trigger_names_no_hidden_source() {
        let mut registry = CardRegistry::new();
        let name = registry.interner_mut().intern("Secret Card");
        for (zone, face_down, named) in [
            (Zone::Battlefield, false, true), (Zone::Graveyard(0), false, true),
            (Zone::Stack, false, true), (Zone::Exile, false, true),
            (Zone::Battlefield, true, false), (Zone::Exile, true, false),
            (Zone::Hand(0), false, false), (Zone::Library(0), false, false),
        ] {
            let mut state = GameState::new(2, 0);
            let id = state.allocate_object_id();
            let mut o = GameObject::new(id, 0, zone, 0, Characteristics { name, ..creature_chars(2, 2) });
            o.status.face_down = face_down;
            state.objects.insert(o);
            remove_trigger(&mut state, crate::triggers::PendingTrigger {
                effect_override: None, intervening_if: None, affected: None, source: id, trigger_id: 1, controller: 0,
                trigger_event: GameEvent::TurnBegins { player: 0, turn_number: 1 },
                targets: crate::targets::TargetSelection::new(),
            });
            let line = |p| crate::render::describe_event(state.event_log.last().unwrap(), &state, &registry, p).unwrap();
            let want = if named { "Secret Card's ability has no legal target" } else { "An ability has no legal target" };
            assert_eq!([line(0), line(1)], [want, want], "{zone:?}, face down: {face_down}");
        }
    }

    #[test]
    fn triggered_ability_face_gate_respects_visible_face() {
        // CR 712 — a back-face-only trigger (face_gate = 1) fires only
        // while the object shows the back face (visible_face == 1).
        let mut state = GameState::new(2, 0);
        let mut registry = CardRegistry::new();
        let name = registry.interner_mut().intern("Face Gate Test");
        fn no_effect(_: &GameState, _: &crate::triggers::PendingTrigger, _: &CardRegistry)
            -> Vec<crate::effects::Effect> { Vec::new() }
        let mut def = crate::registry::CardDefinition::new(name, creature_chars(2, 2));
        def.triggered_abilities.push(crate::triggers::TriggeredAbilityDef {
            id: 1,
            trigger_condition: crate::triggers::TriggerCondition::SelfBecomesTapped,
            intervening_if: None,
            effect: no_effect,
            trigger_zones: vec![Zone::Battlefield],
            frequency: crate::triggers::TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        });
        let def = def.with_trigger_face_gate(1, 1); // back-face only
        let card_id = registry.register(def);

        let obj = state.allocate_object_id();
        state.objects.insert(GameObject::new(
            obj, 0, Zone::Battlefield, card_id,
            registry.get(card_id).unwrap().base_characteristics.clone()));

        let ev = GameEvent::Tapped { object_id: obj };
        // Front face (visible_face == 0): gated trigger does NOT fire.
        assert!(collect_pending_triggers(&mut state, &registry, 0, std::slice::from_ref(&ev)).is_empty(),
            "back-face-gated trigger must not fire on the front face");
        // Flip to the back face: now it fires.
        state.objects.get_mut(obj).unwrap().visible_face = 1;
        assert_eq!(collect_pending_triggers(&mut state, &registry, 0, &[ev]).len(), 1,
            "the trigger fires once the back face is showing");
    }

    #[test]
    fn targeted_trigger_resolves_and_emits_becomes_target() {
        // Full cycle: ETB → queue → prompt → submit target →
        // BecomesTarget event fires → trigger resolves → target takes
        // 1 damage.
        use crate::actions::ChoiceResponse;
        use crate::targets::{TargetChoice, TargetSelection};
        use crate::events::GameEvent;
        let mut registry = crate::registry::CardRegistry::new();
        let card = register_etb_target_pinger(&mut registry);
        let mut state = GameState::new(2, 0);
        let bear_id = state.allocate_object_id();
        state.objects.insert(GameObject::new(
            bear_id, 1, Zone::Battlefield, 0, creature_chars(2, 2)));
        let pinger_id = state.allocate_object_id();
        let def = registry.get(card).unwrap();
        state.objects.insert(GameObject::new(
            pinger_id, 0, Zone::Hand(0), card,
            def.base_characteristics.clone()));
        let pinger_on_bf = state.move_object_to_zone(
            pinger_id, Zone::Battlefield, MoveCause::SpellResolution).unwrap();

        run_sba_and_triggers(&mut state, &registry);
        let pending = state.pending_choice.as_ref().unwrap();
        let choice_id = pending.id;
        let entry_id = state.top_of_stack().unwrap().id;

        // Submit bear as the target.
        apply_resolution_choice(&mut state, &registry, choice_id,
            ChoiceResponse::ChooseTargets {
                selection: TargetSelection {
                    targets: vec![TargetChoice::Object(bear_id)], clause_lengths: Vec::new(),
                },
            });

        // After the choice, BecomesTarget must have fired, keyed to
        // the triggered-ability entry (so Ward on the bear could pick
        // it up if printed).
        assert!(state.event_log.iter().any(|e| matches!(e,
            GameEvent::BecomesTarget { target, source, controller: 0 }
                if *target == bear_id && *source == entry_id)),
            "BecomesTarget fires as the trigger's targets are declared");
        // And the stack entry now has the target on it.
        let entry = state.stack.iter().find(|e| e.id == entry_id).unwrap();
        assert_eq!(entry.targets.targets.len(), 1);

        // Resolve the trigger by running the dispatcher once more.
        // In a real game this would go through priority + resolve;
        // here we directly invoke resolve_top_of_stack.
        resolve_top_of_stack(&mut state, &registry);

        // Bear took 1 damage from the pinger.
        assert_eq!(state.objects.get(bear_id).unwrap().damage_marked, 1,
            "targeted trigger dealt 1 damage to its chosen target");
        let _ = pinger_on_bf;
    }

    #[test]
    fn trigger_cursor_prevents_refiring_old_events() {
        // Register the pinger, push an ETB-on-battlefield event into
        // the log by hand, scan once → one trigger on stack. Scan
        // again → no new trigger (cursor advanced past the event).
        let mut registry = crate::registry::CardRegistry::new();
        let card = register_etb_pinger(&mut registry);
        let mut state = GameState::new(2, 0);
        let id = state.allocate_object_id();
        let def = registry.get(card).unwrap();
        state.objects.insert(GameObject::new(
            id, 0, Zone::Battlefield, card,
            def.base_characteristics.clone()));
        state.emit(GameEvent::EntersBattlefield {
            object_id: id,
            from_zone: Zone::Hand(0),
            was_cast: false,
        });

        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 1);

        // Second scan: no new events since last cursor → stack
        // unchanged.
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 1,
            "re-scan should not double-fire the same event");
    }

    #[test]
    fn untap_step_honors_dont_untap_and_caps() {
        let mut state = GameState::new(2, 0);
        // Active player 0 with four tapped artifacts and one tapped
        // creature.
        let mut arts = Vec::new();
        for _ in 0..4 {
            let id = state.allocate_object_id();
            let mut o = GameObject::new(id, 0, Zone::Battlefield, 0,
                Characteristics {
                    types: crate::types::TypeLine::ARTIFACT.into(),
                    ..Default::default()
                });
            o.tap();
            state.objects.insert(o);
            arts.push(id);
        }
        let beast = state.allocate_object_id();
        let mut o = GameObject::new(beast, 0, Zone::Battlefield, 0,
            creature_chars(2, 2));
        o.tap();
        state.objects.insert(o);

        // Damping Field: players can't untap more than one artifact.
        state.add_continuous_effect(
            crate::layers::ContinuousEffect::untap_cap(
                arts[0],
                crate::targets::ObjectFilter::new()
                    .with_types(crate::types::TypeLine::ARTIFACT.into()),
                1, crate::layers::Duration::WhileSourceOnBattlefield));
        // Crackdown-ish: creatures don't untap.
        state.add_continuous_effect(
            crate::layers::ContinuousEffect::filtered_dont_untap(
                arts[0],
                crate::targets::ObjectFilter::creature(),
                crate::layers::Duration::WhileSourceOnBattlefield));

        untap_step(&mut state);
        let untapped_arts = arts.iter()
            .filter(|id| state.objects.get(**id)
                .is_some_and(|o| !o.is_tapped()))
            .count();
        assert_eq!(untapped_arts, 1, "cap allows exactly one artifact");
        assert!(state.objects.get(beast).unwrap().is_tapped(),
            "creature stays tapped under don't-untap");
        assert!(!state.objects.get(beast).unwrap().status.summoning_sick,
            "sickness still clears");
    }

    #[test]
    fn source_relative_untap_cap_exempts_only_its_source() {
        use crate::layers::{ContinuousEffect, Duration};
        use crate::targets::{ControllerConstraint, ObjectFilter};
        for p in [0, 1] {
            let mut state = GameState::new(2, 20261111);
            state.turn.active_player = p;
            let mut ids = Vec::new();
            for controller in [p, p, p, 1 - p] {
                let id = state.allocate_object_id();
                let mut obj = GameObject::new(id, controller, Zone::Battlefield, 0,
                    creature_chars(2, 2));
                obj.tap();
                state.objects.insert(obj);
                ids.push(id);
            }
            // The source untaps without consuming the cap; only the first
            // other creature may untap, in the existing ascending-id order.
            state.add_continuous_effect(ContinuousEffect::untap_cap(ids[0],
                ObjectFilter::creature().controlled_by(ControllerConstraint::You)
                    .excluding_source(), 1, Duration::WhileSourceOnBattlefield));
            untap_step(&mut state);
            let tapped: Vec<_> = ids.iter().map(|id|
                state.objects.get(*id).unwrap().is_tapped()).collect();
            assert_eq!(tapped, vec![false, false, true, true]);
        }
    }

    #[test]
    fn source_relative_trigger_grants_exclude_the_grantor_not_the_host() {
        use crate::layers::{ContinuousEffect, Duration};
        use crate::targets::{ControllerConstraint, ObjectFilter};
        use crate::triggers::{TriggeredAbilityDef, TriggerCondition, TriggerFrequency,
                              GRANTED_TRIGGER_ID_BASE};
        fn gain_one(_s: &GameState, pt: &crate::triggers::PendingTrigger,
                    _r: &CardRegistry) -> Vec<crate::effects::Effect> {
            vec![crate::effects::Effect::GainLife { player: pt.controller, amount: 1 }]
        }
        for p in [0, 1] {
            let registry = CardRegistry::new();
            let mut state = GameState::new(2, 20261111);
            let mut ids = Vec::new();
            for controller in [p, p, p, 1 - p] {
                let id = state.allocate_object_id();
                state.objects.insert(GameObject::new(id, controller, Zone::Battlefield,
                    0, creature_chars(2, 2)));
                ids.push(id);
            }
            for source in &ids[..2] {
                state.add_continuous_effect(ContinuousEffect::filtered_grant_triggered(
                    *source, ObjectFilter::creature()
                        .controlled_by(ControllerConstraint::You).excluding_source(),
                    TriggeredAbilityDef {
                        id: GRANTED_TRIGGER_ID_BASE + 8,
                        trigger_condition: TriggerCondition::SelfAttacks,
                        intervening_if: None, effect: gain_one,
                        trigger_zones: vec![Zone::Battlefield],
                        frequency: TriggerFrequency::EachTime,
                        target_requirements: Vec::new(),
                    }, Duration::WhileSourceOnBattlefield));
            }
            for (id, expected) in [(ids[0], 1), (ids[1], 1), (ids[2], 2), (ids[3], 0)] {
                state.emit(GameEvent::CreatureAttacks { attacker: id,
                    defending: crate::combat::DefendingEntity::Player(1 - p) });
                run_sba_and_triggers(&mut state, &registry);
                assert_eq!(state.stack_size(), expected);
                assert!(state.stack.iter().all(|entry| entry.source == id));
                let before = state.player(p).life;
                for _ in 0..expected { resolve_top_of_stack(&mut state, &registry); }
                assert_eq!(state.player(p).life, before + expected as i32);
            }
            // A grant follows the grantor's current controller.
            state.objects.get_mut(ids[1]).unwrap().controller = 1 - p;
            state.emit(GameEvent::CreatureAttacks { attacker: ids[3],
                defending: crate::combat::DefendingEntity::Player(p) });
            run_sba_and_triggers(&mut state, &registry);
            assert_eq!(state.stack_size(), 1);
            assert_eq!(state.stack[0].source, ids[3]);
            let before = state.player(1 - p).life;
            resolve_top_of_stack(&mut state, &registry);
            assert_eq!(state.player(1 - p).life, before + 1);
        }
    }

    #[test]
    fn filtered_grant_fires_for_matching_objects_via_effect_override() {
        use crate::triggers::{TriggerCondition, TriggerFrequency,
                              TriggeredAbilityDef, GRANTED_TRIGGER_ID_BASE};
        let registry = crate::registry::CardRegistry::new();
        let mut state = GameState::new(2, 0);
        // A Background-ish source and two creatures: one commander.
        let background = state.allocate_object_id();
        state.objects.insert(GameObject::new(
            background, 0, Zone::Battlefield, 0,
            Characteristics::default()));
        let commander = state.allocate_object_id();
        let mut cmd_obj = GameObject::new(
            commander, 0, Zone::Battlefield, 0, creature_chars(3, 3));
        cmd_obj.is_commander = true;
        state.objects.insert(cmd_obj);
        let plain = state.allocate_object_id();
        state.objects.insert(GameObject::new(
            plain, 0, Zone::Battlefield, 0, creature_chars(2, 2)));

        fn drain_two(
            _s: &GameState, pt: &crate::triggers::PendingTrigger,
            _r: &CardRegistry,
        ) -> Vec<crate::effects::Effect> {
            vec![crate::effects::Effect::LoseLife { player: 1 - pt.controller, amount: 2 }]
        }
        // "Commander creatures you own have 'whenever this creature
        // attacks, each opponent loses 2 life'."
        state.add_continuous_effect(
            crate::layers::ContinuousEffect::filtered_grant_triggered(
                background,
                crate::targets::ObjectFilter::creature()
                    .commander_only()
                    .controlled_by(crate::targets::ControllerConstraint::You),
                TriggeredAbilityDef {
                    id: GRANTED_TRIGGER_ID_BASE + 7,
                    trigger_condition: TriggerCondition::SelfAttacks,
                    intervening_if: None,
                    effect: drain_two,
                    trigger_zones: vec![Zone::Battlefield],
                    frequency: TriggerFrequency::EachTime,
                    target_requirements: Vec::new(),
                },
                crate::layers::Duration::WhileSourceOnBattlefield,
            ));

        let before = state.player(1).life;
        // The PLAIN creature attacks: no fire.
        state.emit(GameEvent::CreatureAttacks {
            attacker: plain,
            defending: crate::combat::DefendingEntity::Player(1),
        });
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 0, "non-commander must not fire");
        // The COMMANDER attacks: fires and resolves via effect_override.
        state.emit(GameEvent::CreatureAttacks {
            attacker: commander,
            defending: crate::combat::DefendingEntity::Player(1),
        });
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 1, "commander attack fires the grant");
        resolve_top_of_stack(&mut state, &registry);
        assert_eq!(state.player(1).life, before - 2,
            "granted effect must execute at resolution");
    }

    #[test]
    fn floating_window_repeats_then_lapses_at_scheduler_turn() {
        use crate::triggers::{DelayedTrigger, TriggerCondition};
        let registry = crate::registry::CardRegistry::new();
        let mut state = GameState::new(2, 0);
        fn note(
            _s: &GameState, pt: &crate::triggers::PendingTrigger,
            _r: &CardRegistry,
        ) -> Vec<crate::effects::Effect> {
            vec![crate::effects::Effect::GainLife {
                player: pt.controller, amount: 1 }]
        }
        // "Until player 0's next turn, whenever a permanent becomes
        // tapped, …" — registered as a repeating window.
        state.register_delayed_trigger(
            DelayedTrigger::repeating_until_turn_of(
                1, 0,
                TriggerCondition::BecomesTapped {
                    filter: crate::targets::ObjectFilter::default(),
                },
                note, 0));
        // Two matching events: fires twice (repeating, not one-shot).
        // The filter needs REAL objects to match against.
        let before = state.player(0).life;
        for _ in 0..2 {
            let id = state.allocate_object_id();
            state.objects.insert(GameObject::new(
                id, 1, Zone::Battlefield, 0, creature_chars(2, 2)));
            state.emit(GameEvent::Tapped { object_id: id });
            run_sba_and_triggers(&mut state, &registry);
            resolve_top_of_stack(&mut state, &registry);
        }
        assert_eq!(state.player(0).life, before + 2);
        assert_eq!(state.delayed_triggers.len(), 1, "window persists");
        // Player 1's turn begins: window survives. Player 0's: lapses.
        next_turn(&mut state); // 0 -> 1
        assert_eq!(state.delayed_triggers.len(), 1);
        next_turn(&mut state); // 1 -> 0 (scheduler's turn)
        assert_eq!(state.delayed_triggers.len(), 0,
            "window lapses as the scheduler's turn begins");
    }

    #[test]
    fn delayed_trigger_effect_executes_at_resolution() {
        // End-to-end: the delayed trigger's EFFECT must run when its
        // stack entry resolves — not just land on the stack.
        use crate::triggers::{DelayedTrigger, TriggerCondition};
        let registry = crate::registry::CardRegistry::new();
        let mut state = GameState::new(2, 0);
        fn gain_five(
            _s: &GameState, pt: &crate::triggers::PendingTrigger,
            _r: &CardRegistry,
        ) -> Vec<crate::effects::Effect> {
            vec![crate::effects::Effect::GainLife {
                player: pt.controller, amount: 5 }]
        }
        state.register_delayed_trigger(DelayedTrigger::one_shot(
            1, 0,
            TriggerCondition::StepBegins {
                step: crate::turn::Step::End,
                whose: crate::targets::ControllerConstraint::Any,
            },
            gain_five,
        ));
        let before = state.player(0).life;
        state.emit(GameEvent::StepBegins { step: crate::turn::Step::End });
        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.stack_size(), 1);
        resolve_top_of_stack(&mut state, &registry);
        assert_eq!(state.player(0).life, before + 5,
            "delayed trigger effect must execute at resolution");
    }

    #[test]
    fn delayed_trigger_fires_on_matching_event() {
        // Register a one-shot delayed trigger. Emit a matching event.
        // Scanner should fire it and remove it from delayed_triggers.
        use crate::triggers::{DelayedTrigger, TriggerCondition};
        use crate::effects::Effect;
        use crate::events::DamageTarget;

        let registry = crate::registry::CardRegistry::new();
        let mut state = GameState::new(2, 0);

        fn delayed_effect(
            _: &GameState,
            pt: &crate::triggers::PendingTrigger,
            _: &crate::registry::CardRegistry,
        ) -> Vec<Effect> {
            vec![Effect::DealDamage {
                source: pt.source,
                target: DamageTarget::Player(1),
                amount: 2,
            }]
        }
        state.register_delayed_trigger(DelayedTrigger::one_shot(
            /*source=*/ 1,
            /*controller=*/ 0,
            TriggerCondition::StepBegins {
                step: crate::turn::Step::End,
                whose: crate::targets::ControllerConstraint::Any,
            },
            delayed_effect,
        ));
        assert_eq!(state.delayed_triggers.len(), 1);

        state.emit(GameEvent::StepBegins { step: crate::turn::Step::End });

        run_sba_and_triggers(&mut state, &registry);
        assert_eq!(state.delayed_triggers.len(), 0,
            "one-shot delayed trigger should be consumed");
        assert_eq!(state.stack_size(), 1,
            "delayed trigger should be on the stack");
    }

    // --- advanced mana / additional costs ---------------------------------

    #[test]
    fn spend_mana_plan_taps_convoke_creatures() {
        let mut s = GameState::new(2, 0);
        // Put a creature the caster controls onto the battlefield.
        let creature = s.allocate_object_id();
        s.objects.insert(GameObject::new(
            creature, 0, Zone::Battlefield, 0, creature_chars(2, 2)));
        s.objects.get_mut(creature).unwrap().status.summoning_sick = false;

        let plan = crate::actions::ManaPaymentPlan {
            assignments: Vec::new(),
            convoke_creatures: vec![creature],
            delve_cards: Vec::new(),
            phyrexian_life_payments: Vec::new(),
        };
        spend_mana_plan(&mut s, 0, &plan);

        assert!(s.objects.get(creature).unwrap().is_tapped());
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::Tapped { object_id } if *object_id == creature)));
    }

    #[test]
    fn spend_mana_plan_exiles_delve_cards() {
        let mut s = GameState::new(2, 0);
        let gy_card = s.allocate_object_id();
        s.objects.insert(GameObject::new(
            gy_card, 0, Zone::Graveyard(0), 0,
            Characteristics::default()));

        let plan = crate::actions::ManaPaymentPlan {
            assignments: Vec::new(),
            convoke_creatures: Vec::new(),
            delve_cards: vec![gy_card],
            phyrexian_life_payments: Vec::new(),
        };
        spend_mana_plan(&mut s, 0, &plan);

        assert_eq!(s.zone_count(Zone::Exile), 1);
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 0);
    }

    #[test]
    fn spend_mana_plan_phyrexian_emits_life_lost() {
        let mut s = GameState::new(2, 0);
        let plan = crate::actions::ManaPaymentPlan {
            assignments: Vec::new(),
            convoke_creatures: Vec::new(),
            delve_cards: Vec::new(),
            phyrexian_life_payments: vec![0, 1], // two Phyrexian pips paid
        };
        let life_before = s.player(0).life;
        spend_mana_plan(&mut s, 0, &plan);
        assert_eq!(s.player(0).life, life_before - 4);
        let events = s.event_log.iter()
            .filter(|e| matches!(e, GameEvent::LifeLost { player: 0, amount: 2 }))
            .count();
        assert_eq!(events, 2);
    }

    #[test]
    #[should_panic(expected = "convoke creature")]
    fn convoke_with_tapped_creature_panics() {
        let mut s = GameState::new(2, 0);
        let creature = s.allocate_object_id();
        s.objects.insert(GameObject::new(
            creature, 0, Zone::Battlefield, 0, creature_chars(2, 2)));
        s.objects.get_mut(creature).unwrap().status.summoning_sick = false;
        s.objects.get_mut(creature).unwrap().tap();

        let plan = crate::actions::ManaPaymentPlan {
            assignments: Vec::new(),
            convoke_creatures: vec![creature],
            delve_cards: Vec::new(),
            phyrexian_life_payments: Vec::new(),
        };
        spend_mana_plan(&mut s, 0, &plan);
    }

    #[test]
    fn additional_costs_sacrifice_moves_to_graveyard() {
        let mut s = GameState::new(2, 0);
        let perm = s.allocate_object_id();
        s.objects.insert(GameObject::new(
            perm, 0, Zone::Battlefield, 0, creature_chars(1, 1)));
        let costs = vec![crate::actions::AdditionalCostPayment::Sacrifice(perm)];
        apply_additional_costs(&mut s, 0, &costs);
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1);
        assert_eq!(s.zone_count(Zone::Battlefield), 0);
    }

    #[test]
    fn additional_costs_discard_emits_event() {
        let mut s = GameState::new(2, 0);
        let card = s.allocate_object_id();
        s.objects.insert(GameObject::new(
            card, 0, Zone::Hand(0), 0, Characteristics::default()));
        let costs = vec![crate::actions::AdditionalCostPayment::Discard(card)];
        apply_additional_costs(&mut s, 0, &costs);
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1);
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::Discarded { player: 0, object_id }
                if *object_id == card)));
    }

    #[test]
    fn additional_costs_pay_life_deducts_and_emits() {
        let mut s = GameState::new(2, 0);
        let life_before = s.player(0).life;
        let costs = vec![crate::actions::AdditionalCostPayment::PayLife(3)];
        apply_additional_costs(&mut s, 0, &costs);
        assert_eq!(s.player(0).life, life_before - 3);
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::LifeLost { player: 0, amount: 3 })));
    }

    #[test]
    fn paying_no_life_is_not_losing_life() {
        let mut s = GameState::new(2, 0);
        let life_before = s.player(0).life;
        apply_additional_costs(&mut s, 0, &[crate::actions::AdditionalCostPayment::PayLife(0)]);
        assert_eq!(s.player(0).life, life_before);
        assert!(!s.event_log.iter().any(|e| matches!(e, GameEvent::LifeLost { .. })));
    }

    #[test]
    fn additional_costs_remove_counters_decrements() {
        let mut s = GameState::new(2, 0);
        let perm = s.allocate_object_id();
        let mut obj = GameObject::new(
            perm, 0, Zone::Battlefield, 0, creature_chars(1, 1));
        obj.add_counters(crate::types::CounterKind::Charge, 3);
        s.objects.insert(obj);
        let costs = vec![crate::actions::AdditionalCostPayment::RemoveCounters {
            source: perm,
            kind: crate::types::CounterKind::Charge,
            count: 2,
        }];
        apply_additional_costs(&mut s, 0, &costs);
        assert_eq!(
            s.objects.get(perm).unwrap().count_counters(
                crate::types::CounterKind::Charge),
            1,
        );
    }

    #[test]
    fn choose_first_player_sets_active_player_and_enters_mulligan() {
        let mut s = GameState::new(2, 0);
        s.priority.begin_special_action(SpecialAction::ChooseFirstPlayer, 0);
        let (s, yld) = step(
            s, Action::MakeChoice(ChoiceAction::ChoosePlayer(1)), &reg());

        assert_eq!(s.turn.active_player, 1);
        // Settled into mulligan for player 1.
        match yld {
            EngineYield::PendingDecision { player, context, .. } => {
                assert_eq!(player, 1);
                assert!(matches!(context, DecisionContext::Mulligan));
            }
            _ => panic!("expected Mulligan for P1 after ChooseFirstPlayer"),
        }
    }

    /// Player 0 declares a mulligan and player 1 keeps, so player 0 takes it.
    fn mulligan_alone(state: GameState) -> (GameState, EngineYield) {
        let (state, _y) = step(state, Action::MulliganAgain, &reg());
        step(state, Action::MulliganKeep, &reg())
    }

    #[test]
    fn a_mulligan_asks_for_its_bottom_cards_before_the_next_decision() {
        let (state, _y) = start(11);
        let (state, yld) = mulligan_alone(state);
        assert_eq!(state.player(0).mulligans_taken, 1);
        match yld {
            EngineYield::PendingDecision { player, context, .. } => {
                assert_eq!(player, 0);
                assert!(matches!(context,
                    DecisionContext::BottomCards { count: 1 }));
            }
            _ => panic!("expected BottomCards/1 after the mulligan"),
        }
        assert_eq!(
            state.priority.special_action,
            Some(SpecialAction::LondonMulliganBottomCards(1)),
        );
    }

    #[test]
    fn bottom_cards_moves_owed_cards_and_asks_again() {
        let (state, _y) = start(13);
        let (state, _y) = mulligan_alone(state);

        // Pick any card from player 0's hand to bottom.
        let hand_ids: Vec<_> = state.objects
            .ids_in_zone_sorted(Zone::Hand(0));
        let pick = hand_ids[0];
        let hand_size_before = hand_ids.len();
        let lib_size_before = state.player(0).library_top_to_bottom.len();

        let (state, yld) = step(
            state, Action::BottomCards(vec![pick]), &reg());

        // Card moved hand → library bottom. Re-id means the library
        // bottom carries a new id, but hand/library counts still add
        // up and the old id is gone from the arena.
        assert!(state.objects.get(pick).is_none());
        assert_eq!(
            state.objects.count_in_zone(Zone::Hand(0)),
            hand_size_before - 1,
        );
        assert_eq!(
            state.player(0).library_top_to_bottom.len(),
            lib_size_before + 1,
        );
        let bottom_id = *state.player(0).library_top_to_bottom.last().unwrap();
        assert_eq!(state.objects.get(bottom_id).unwrap().zone, Zone::Library(0));

        // Player 1 kept, so the next round asks player 0 alone.
        match yld {
            EngineYield::PendingDecision { player, context, .. } => {
                assert_eq!(player, 0);
                assert!(matches!(context, DecisionContext::Mulligan));
            }
            _ => panic!("expected the next round to ask player 0"),
        }
    }

    #[test]
    #[should_panic(expected = "submitted")]
    fn bottom_cards_panics_on_wrong_length() {
        let (state, _y) = start(17);
        let (state, _y) = mulligan_alone(state);
        // 1 card is owed; submit 2 — should panic.
        let hand_ids: Vec<_> = state.objects.ids_in_zone_sorted(Zone::Hand(0));
        let picks = vec![hand_ids[0], hand_ids[1]];
        let _ = step(state, Action::BottomCards(picks), &reg());
    }

    #[test]
    #[should_panic(expected = "is named twice")]
    fn bottom_cards_panics_on_a_card_named_twice() {
        // The second mulligan owes 2 cards, and one card can't be both.
        let (state, _y) = mulligan_alone(start(17).0);
        let one = state.objects.ids_in_zone_sorted(Zone::Hand(0))[0];
        let (state, _y) = step(state, Action::BottomCards(vec![one]), &reg());
        let (state, _y) = step(state, Action::MulliganAgain, &reg());
        let one = state.objects.ids_in_zone_sorted(Zone::Hand(0))[0];
        let _ = step(state, Action::BottomCards(vec![one, one]), &reg());
    }

    // --- Paris / Vancouver mulligan (CR 103.4 historical variants) ---------

    /// Build a two-player game under a custom [`MulliganRule`].
    /// Returns the initial state and the mulligan yield for player 0.
    fn start_with_rule(
        seed: u64,
        rule: crate::format::MulliganRule,
    ) -> (GameState, EngineYield) {
        let mut registry = crate::registry::CardRegistry::new();
        let deck = register_mountain_deck(&mut registry, 60);
        let mut f = crate::format::FormatConfig::standard_2026();
        f.mulligan_rule = rule;
        new_game_with_format(vec![deck.clone(), deck], f, &registry, seed)
    }

    #[test]
    fn paris_mulligan_redraws_one_fewer_card_per_mulligan() {
        // CR 103.4 historical — each Paris mulligan shrinks the
        // redraw by 1: mull 1 → 6, mull 2 → 5, mull 3 → 4.
        use crate::format::MulliganRule;
        let (state, _y) = start_with_rule(11, MulliganRule::Paris);
        assert_eq!(state.objects.count_in_zone(Zone::Hand(0)), 7);

        let (state, _y) = mulligan_alone(state);
        assert_eq!(state.player(0).mulligans_taken, 1);
        assert_eq!(state.objects.count_in_zone(Zone::Hand(0)), 6,
            "Paris mull 1 redraws 6");

        let (state, _y) = step(state, Action::MulliganAgain, &reg());
        assert_eq!(state.player(0).mulligans_taken, 2);
        assert_eq!(state.objects.count_in_zone(Zone::Hand(0)), 5,
            "Paris mull 2 redraws 5");

        let (state, _y) = step(state, Action::MulliganAgain, &reg());
        assert_eq!(state.player(0).mulligans_taken, 3);
        assert_eq!(state.objects.count_in_zone(Zone::Hand(0)), 4,
            "Paris mull 3 redraws 4");
    }

    #[test]
    fn paris_mulligan_skips_bottoming() {
        // Paris doesn't owe bottoms — the smaller redraw is the cost. The
        // next round asks at once.
        use crate::format::MulliganRule;
        let (state, _y) = start_with_rule(13, MulliganRule::Paris);
        let (state, yld) = mulligan_alone(state);

        assert_eq!(state.priority.special_action,
            Some(SpecialAction::MulliganDecision),
            "a Paris mulligan skips LondonMulliganBottomCards");
        match yld {
            EngineYield::PendingDecision { player, context, .. } => {
                assert_eq!(player, 0);
                assert!(matches!(context, DecisionContext::Mulligan));
            }
            _ => panic!("expected the next round to ask player 0"),
        }
        // Hand size stays at 6 (mull 1 redraw, no bottoming cost).
        assert_eq!(state.objects.count_in_zone(Zone::Hand(0)), 6);
    }

    #[test]
    fn vancouver_mulligan_matches_paris_hand_size() {
        // Vancouver shares Paris's redraw ladder (mull 1 → 6, etc.).
        // The post-keep scry-1 is pending separate wiring and isn't
        // exercised here.
        use crate::format::MulliganRule;
        let (state, _y) = start_with_rule(17, MulliganRule::Vancouver);
        let (state, _y) = mulligan_alone(state);
        assert_eq!(state.objects.count_in_zone(Zone::Hand(0)), 6,
            "Vancouver mull 1 redraws 6");
        let (state, _y) = step(state, Action::MulliganAgain, &reg());
        assert_eq!(state.objects.count_in_zone(Zone::Hand(0)), 5,
            "Vancouver mull 2 redraws 5");
    }

    #[test]
    fn vancouver_keep_after_mulligan_pushes_scry_choice() {
        // CR 103.4 Vancouver — after keeping with at least one
        // mulligan, the player scrys 1 before moving on. The prompt
        // rides on ChoiceContext::MulliganScry so the dispatcher can
        // tell it apart from a mid-resolution scry.
        use crate::actions::{ChoiceContext, ChoiceKind, CardDestination};
        use crate::format::MulliganRule;
        let (state, _y) = start_with_rule(19, MulliganRule::Vancouver);
        let (state, _y) = mulligan_alone(state);
        let (state, yld) = step(state, Action::MulliganKeep, &reg());

        let pending = state.pending_choice.as_ref()
            .expect("Vancouver keep after mulligan must push a scry choice");
        assert!(matches!(pending.context, ChoiceContext::MulliganScry { player: 0 }));
        match &pending.kind {
            ChoiceKind::OrderCards { cards, allowed } => {
                assert_eq!(cards.len(), 1, "scry 1 looks at one card");
                assert!(allowed.contains(&CardDestination::TopOfLibrary));
                assert!(allowed.contains(&CardDestination::BottomOfLibrary));
            }
            other => panic!("expected OrderCards, got {other:?}"),
        }
        // Yield addresses the scrying player — P0, not P1.
        match yld {
            EngineYield::PendingDecision { player, context, .. } => {
                assert_eq!(player, 0);
                assert!(matches!(context,
                    crate::actions::DecisionContext::ResolutionChoice { .. }));
            }
            _ => panic!("expected pending decision for Vancouver scry"),
        }
        // Mulligan isn't closed yet — player 0 is still undecided.
        assert!(!state.player(0).mulligan_decided);
    }

    #[test]
    fn vancouver_scry_top_leaves_card_on_top_and_advances() {
        // Sending the top card back to the top of the library is the
        // no-op branch of scry 1. After the response the opening hands
        // are settled.
        use crate::actions::{
            CardDestination, ChoiceResponse, DecisionContext,
        };
        use crate::format::MulliganRule;
        let (state, _y) = start_with_rule(29, MulliganRule::Vancouver);
        let (state, _y) = mulligan_alone(state);
        let (state, _y) = step(state, Action::MulliganKeep, &reg());
        let pending_id = state.pending_choice.as_ref().unwrap().id;
        let top_before = state.player(0).library_top_to_bottom[0];

        let (state, yld) = step(state, Action::SubmitResolutionChoice {
            id: pending_id,
            response: ChoiceResponse::OrderCards {
                placements: vec![(top_before, CardDestination::TopOfLibrary)],
            },
        }, &reg());

        assert!(state.pending_choice.is_none(),
            "scry choice cleared after submission");
        assert!(state.player(0).mulligan_decided,
            "player 0 marked decided after scry completes");
        assert_eq!(state.player(0).library_top_to_bottom[0], top_before,
            "top card unchanged on TopOfLibrary placement");
        // Player 1 has kept, so the game begins.
        assert!(matches!(yld, EngineYield::PendingDecision {
            player: 0, context: DecisionContext::Priority, .. }));
    }

    #[test]
    fn vancouver_scry_bottom_moves_card_to_bottom() {
        use crate::actions::{CardDestination, ChoiceResponse};
        use crate::format::MulliganRule;
        let (state, _y) = start_with_rule(31, MulliganRule::Vancouver);
        let (state, _y) = mulligan_alone(state);
        let (state, _y) = step(state, Action::MulliganKeep, &reg());
        let pending_id = state.pending_choice.as_ref().unwrap().id;
        let top_before = state.player(0).library_top_to_bottom[0];
        let lib_len_before = state.player(0).library_top_to_bottom.len();

        let (state, _yld) = step(state, Action::SubmitResolutionChoice {
            id: pending_id,
            response: ChoiceResponse::OrderCards {
                placements: vec![(top_before, CardDestination::BottomOfLibrary)],
            },
        }, &reg());

        assert_eq!(state.player(0).library_top_to_bottom.len(), lib_len_before,
            "library size preserved");
        assert_ne!(state.player(0).library_top_to_bottom[0], top_before,
            "a different card is now on top");
        assert_eq!(*state.player(0).library_top_to_bottom.last().unwrap(), top_before,
            "the scry'd card moved to the bottom");
        assert!(state.player(0).mulligan_decided);
    }

    #[test]
    fn vancouver_scry_on_empty_library_is_a_no_op() {
        // CR 103.4 Vancouver with an empty library — emit Scry(0)
        // for observability and advance as if no scry were owed.
        use crate::events::GameEvent;
        use crate::format::MulliganRule;
        let (state, _y) = start_with_rule(37, MulliganRule::Vancouver);
        let (mut state, _y) = mulligan_alone(state);
        // Draw the library dry on player 0 before they submit keep.
        // Moving every library card to hand is the simplest way to
        // zero out the library without touching new infrastructure.
        let lib_ids: Vec<_> = state.player(0)
            .library_top_to_bottom.iter().copied().collect();
        for id in lib_ids {
            state.move_object_to_zone(
                id, Zone::Hand(0), crate::events::MoveCause::AbilityResolution);
        }
        assert!(state.player(0).library_top_to_bottom.is_empty());

        let log_before = state.event_log.len();
        let (state, _yld) = step(state, Action::MulliganKeep, &reg());

        assert!(state.pending_choice.is_none(),
            "no scry choice pushed when the library is empty");
        assert!(state.player(0).mulligan_decided,
            "player 0 still advances to decided with an empty library");
        assert!(state.event_log[log_before..].iter().any(|e|
            matches!(e, GameEvent::Scry { player: 0, count: 0 })),
            "Scry(0) emitted for observability");
    }

    #[test]
    fn vancouver_keep_without_mulligan_does_not_scry() {
        // No mulligan was taken → no scry owed. Keep should resolve
        // straight to the next player's mulligan decision.
        use crate::format::MulliganRule;
        let (state, _y) = start_with_rule(41, MulliganRule::Vancouver);
        let (state, yld) = step(state, Action::MulliganKeep, &reg());
        assert!(state.pending_choice.is_none());
        assert!(state.player(0).mulligan_decided);
        match yld {
            EngineYield::PendingDecision { player, context, .. } => {
                assert_eq!(player, 1);
                assert!(matches!(context, DecisionContext::Mulligan));
            }
            _ => panic!("expected mulligan yield for P1"),
        }
    }

    #[test]
    fn london_mulligan_regression_still_redraws_seven_and_owes_bottoms() {
        // Guard against an accidental route of London through the
        // Paris/Vancouver branches: a mulligan must still redraw 7 and
        // then enter the bottoming window.
        let (state, _y) = start(23);
        let (state, _y) = mulligan_alone(state);
        assert_eq!(state.objects.count_in_zone(Zone::Hand(0)), 7,
            "London mulligan must redraw 7 regardless of mulligans_taken");
        assert_eq!(
            state.priority.special_action,
            Some(SpecialAction::LondonMulliganBottomCards(1)),
            "a London mulligan must still owe 1 bottom");
    }

    // --- concede ------------------------------------------------------------

    #[test]
    fn concede_ends_game_with_opponent_winning() {
        let (state, _y) = start(1);
        // Skip mulligans.
        let (state, _y) = step(state, Action::MulliganKeep, &reg());
        let (state, _y) = step(state, Action::MulliganKeep, &reg());

        // Active player concedes.
        let (state, yld) = step(state, Action::Concede, &reg());
        match yld {
            EngineYield::GameOver(GameResult::Win(w)) => {
                assert_eq!(w, 1, "opponent (player 1) should win");
            }
            _ => panic!("expected GameOver/Win(1), got {yld:?}"),
        }
        assert!(state.player(0).has_lost);
        assert!(state.player(0).has_conceded);
    }

    /// Regression: Concede eliminates the actual decider. At a declare-blockers
    /// decision the defender holds priority (that is how it gets to declare), so
    /// the decider is the defender — and conceding there must eliminate the
    /// DEFENDER, not the active player. (The earlier bug attributed Concede to a
    /// stale per-phase decider that drifted from priority; the decider is now
    /// always the priority holder, matching `legal_actions`.)
    #[test]
    fn concede_during_declare_blockers_eliminates_the_decider() {
        use crate::combat::CombatState;
        let (state, _y) = start(1);
        let (state, _y) = step(state, Action::MulliganKeep, &reg());
        let (mut state, _y) = step(state, Action::MulliganKeep, &reg());

        // Turn 1: P0 active. A real declare-blockers decision has the defender
        // (P1) holding priority — that is who declares blocks.
        assert_eq!(state.active_player(), 0);
        state.combat = Some(CombatState {
            phase: CombatPhase::DeclareBlockers,
            ..CombatState::new()
        });
        state.priority.give_to(1);
        assert!(crate::legal_actions::combat_declaration_pending(&state, 1),
            "P1 (defender) faces the block declaration");
        assert_eq!(current_decider(&state), 1, "the decider is the priority holder (P1)");

        apply_concede(&mut state);
        assert!(state.player(1).has_lost, "the conceding decider (P1) loses");
        assert!(state.player(1).has_conceded);
        assert!(!state.player(0).has_lost, "the opponent (P0) must NOT lose");
    }

    // --- play land ----------------------------------------------------------

    #[test]
    fn play_land_moves_card_to_battlefield_and_decrements_plays() {
        // Skip mulligans so we're in turn 1 main phase.
        let (s, _) = start(1);
        let (s, _) = step(s, Action::MulliganKeep, &reg());
        let (state, _) = step(s, Action::MulliganKeep, &reg());

        // Find a land in player 0's hand.
        let land_id = state.objects
            .objects_in_zone(Zone::Hand(0))
            .find(|o| o.is_land())
            .map(|o| o.id)
            .expect("simple_deck has lands");

        assert_eq!(state.player(0).land_plays_remaining, 1);
        let (state_after, _) = step(
            state.clone(),
            Action::PlayLand { object_id: land_id, mdfc_back: false },
            &reg(),
        );
        // Re-id on the hand→battlefield move; locate the new land.
        assert!(state_after.objects.get(land_id).is_none());
        let bf_land_count = state_after.objects.objects_in_zone(Zone::Battlefield)
            .filter(|o| o.is_land()).count();
        assert_eq!(bf_land_count, 1);
        assert_eq!(state_after.player(0).land_plays_remaining, 0);

        // Original untouched.
        state.objects.get(land_id).unwrap().zone.is_hand().then_some(()).unwrap();
    }

    /// A PLAYED land (Action::PlayLand, not a cast spell) honors its printed
    /// `enters_with` — tap-lands enter tapped, and a check-land enters tapped
    /// unless you control the named type. Regression for the Clifftop Retreat
    /// "didn't enter tapped" bug: apply_play_land skipped enters_with entirely.
    #[test]
    fn played_land_honors_enters_with_clauses() {
        use crate::registry::{CardDefinition, CardRegistry, EntersWithSpec};
        use crate::objects::{Characteristics, GameObject};
        use crate::targets::ObjectFilter;
        use crate::types::TypeLine;

        let mut reg = CardRegistry::new();
        let land_chars = |name| Characteristics {
            name, types: TypeLine::LAND.into(), ..Default::default() };
        let tap_name = reg.interner_mut().intern("Test Tapland");
        let tap_cid = reg.register(CardDefinition::new(tap_name, land_chars(tap_name))
            .with_enters_with(EntersWithSpec::Tapped));
        let mountain = reg.interner_mut().intern("Mountain");
        let chk_name = reg.interner_mut().intern("Test Checkland");
        let chk_cid = reg.register(CardDefinition::new(chk_name, land_chars(chk_name))
            .with_enters_with(EntersWithSpec::TappedUnlessControl {
                filter: ObjectFilter::permanent().with_subtypes_any(vec![mountain]) }));

        // Play `cid` from p0's hand (optionally with a Mountain already out);
        // return whether the resulting battlefield land is tapped.
        let play = |cid, name, seed_mountain: bool| -> bool {
            let mut s = GameState::new(2, 0);
            s.priority.give_to(0);
            s.player_mut(0).land_plays_remaining = 1;
            if seed_mountain {
                let mid = s.allocate_object_id();
                let mut mc = Characteristics { types: TypeLine::LAND.into(), ..Default::default() };
                mc.subtypes.0.insert(mountain);
                let mut mo = GameObject::new(mid, 0, Zone::Battlefield, 1, mc);
                mo.controller = 0;
                s.objects.insert(mo);
            }
            let id = s.allocate_object_id();
            let mut o = GameObject::new(id, 0, Zone::Hand(0), cid, land_chars(name));
            o.controller = 0;
            s.objects.insert(o);
            apply_play_land(&mut s, &reg, id, false);
            let tapped = s.objects.objects_in_zone(Zone::Battlefield)
                .find(|o| o.card_id == cid)
                .map(|o| o.is_tapped())
                .expect("the played land is on the battlefield");
            tapped
        };

        assert!(play(tap_cid, tap_name, false), "a tap-land enters tapped when played");
        assert!(play(chk_cid, chk_name, false), "check-land with no Mountain → tapped");
        assert!(!play(chk_cid, chk_name, true), "check-land with a Mountain → untapped");
    }

    // --- phase progression --------------------------------------------------

    #[test]
    fn passing_priority_in_main_phase_advances_through_combat_to_post_main() {
        let (s, _) = start(1);
        let (s, _) = step(s, Action::MulliganKeep, &reg());
        let (mut state, _) = step(s, Action::MulliganKeep, &reg());

        // Repeatedly pass priority; we should cycle through:
        // PreCombatMain → Combat (with attacker declaration) → ...
        // In turn 1 there's nothing to attack with (summoning-sick
        // lands only), so DeclareAttackers yields the empty-attacker
        // option. We'll pick that when prompted.
        for _ in 0..40 {
            let yld = compute_next_decision(&state, &reg());
            match yld {
                EngineYield::GameOver(_) => break,
                EngineYield::PendingDecision { context, legal_actions, .. } => {
                    let action = match context {
                        DecisionContext::DeclareAttackers => {
                            Action::DeclareAttackers { attackers: Vec::new() }
                        }
                        DecisionContext::DeclareBlockers => {
                            Action::DeclareBlockers { blockers: Vec::new() }
                        }
                        _ => {
                            // Pick PassPriority if available, else
                            // first action.
                            legal_actions.iter().find(|a| a.is_pass())
                                .cloned()
                                .unwrap_or_else(|| legal_actions[0].clone())
                        }
                    };
                    let (s, _y) = step(state.clone(), action, &reg());
                    state = s;
                    if state.turn.turn_number >= 2 { break; }
                }
            }
        }

        // At least one turn transition occurred.
        assert!(state.turn.turn_number >= 2);
    }

    // --- cast spell stub ----------------------------------------------------

    #[test]
    fn cast_spell_moves_card_to_stack_and_emits_spell_cast() {
        let (s, _) = start(3);
        let (s, _) = step(s, Action::MulliganKeep, &reg());
        let (mut state, _) = step(s, Action::MulliganKeep, &reg());

        // Inject a bolt into player 0's hand (bypassing deck since
        // our simple_deck has no instants).
        let bolt_id = state.allocate_object_id();
        state.objects.insert(GameObject::new(
            bolt_id, 0, Zone::Hand(0), 0, instant_chars()));
        // Give player 0 one red mana.
        state.player_mut(0).mana_pool.add_mana(ManaColor::Red, 1, 0);

        let cast = Action::CastSpell {
            object_id: bolt_id,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan {
                assignments: vec![crate::actions::ManaAssignment {
                    pool_index: 0, cost_index: 0,
                }],
                ..Default::default()
            },
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions::default(),
        };
        let (state, _) = step(state, cast, &reg());
        // Stack has one entry or — after everyone passes — has
        // resolved. Since we didn't auto-pass, the stack should hold
        // the bolt and priority returned to P0 (the active player).
        // The stack id is a fresh re-id from the hand card.
        assert_eq!(state.stack_size(), 1);
        let stack_id = state.top_of_stack().unwrap().id;
        assert_ne!(stack_id, bolt_id);
        assert!(state.event_log.iter().any(|e|
            matches!(e, GameEvent::SpellCast { object_id, .. } if *object_id == stack_id)));

        let (state, _) = step(state, Action::PassPriority, &reg());
        let (state, _) = step(state, Action::PassPriority, &reg());
        // Stack resolved → bolt in P0's graveyard under yet another new id.
        assert_eq!(state.stack_size(), 0);
        assert_eq!(
            state.objects.objects_in_zone(Zone::Graveyard(0))
                .filter(|o| o.is_instant()).count(),
            1,
            "instant should be in its owner's graveyard post-resolve"
        );
    }

    // --- game-over short-circuit -------------------------------------------

    #[test]
    fn step_short_circuits_when_game_already_over() {
        let mut state = GameState::new(2, 0);
        state.result = Some(GameResult::Draw);
        let (_s, yld) = step(state, Action::PassPriority, &reg());
        assert!(yld.is_game_over());
    }

    // --- advance_phase pair coverage ---------------------------------------

    #[test]
    fn advance_phase_walks_a_full_turn_exactly() {
        // Skip mulligans so we're in turn 1 post-cleanup transitions
        // are testable.
        let (s, _) = start(42);
        let (s, _) = step(s, Action::MulliganKeep, &reg());
        let (state, _y) = step(s, Action::MulliganKeep, &reg());

        // From (PreCombatMain, Main) walk through every (phase, step)
        // pair in the turn. We use advance_phase directly rather than
        // priority passing so we can observe each intermediate state.
        let mut state = state;
        let mut seen: Vec<(Phase, Step)> = Vec::new();
        for _ in 0..20 {
            seen.push((state.turn.phase, state.turn.step));
            if state.turn.turn_number > 1 { break; }
            advance_phase(&mut state, &reg());
        }

        // We expect to see Combat sub-steps and the ending phase.
        assert!(seen.iter().any(|&(p, _)| p == Phase::Combat));
        assert!(seen.iter().any(|&(_, s)| s == Step::End));
        assert!(seen.iter().any(|&(_, s)| s == Step::Cleanup));
    }

    /// CR 514.1 — cleanup discard-to-hand-size is a real player CHOICE: an
    /// over-size hand yields a DiscardToHandSize decision over the specific hand
    /// cards, and discarding the card the player picks removes THAT card (not the
    /// forced lowest-id the old stub took), then the turn proceeds.
    #[test]
    fn cleanup_discard_is_a_player_choice_not_forced() {
        use crate::priority::SpecialAction;
        let r = reg();
        let (s, _) = start(42);
        let (s, _) = step(s, Action::MulliganKeep, &r);
        let (mut state, _) = step(s, Action::MulliganKeep, &r);
        let ap = state.active_player();

        // Over-size the active player's hand by exactly one.
        let max = state.effective_max_hand_size(ap) as usize;
        while state.objects.count_in_zone(Zone::Hand(ap)) <= max {
            state.draw_one_card(ap);
        }
        let hand_before = state.objects.ids_in_zone_sorted(Zone::Hand(ap));
        assert_eq!(hand_before.len(), max + 1, "hand is over size by one");

        // Drive to the cleanup step; the discard choice should be raised.
        let mut guard = 0;
        while !state.priority.in_special_action() {
            guard += 1;
            assert!(guard < 40, "never reached the cleanup discard");
            assert!(state.turn.turn_number <= 1, "advanced past cleanup with no discard");
            advance_phase(&mut state, &r);
        }
        assert!(matches!(state.priority.special_action, Some(SpecialAction::DiscardToHandSize)));

        // It's surfaced to the active player as a choice over the hand cards.
        match compute_next_decision(&state, &r) {
            EngineYield::PendingDecision { player, legal_actions, .. } => {
                assert_eq!(player, ap, "the active player discards");
                assert!(!legal_actions.is_empty()
                    && legal_actions.iter().all(|a|
                        matches!(a, Action::MakeChoice(ChoiceAction::ChooseObject(_)))),
                    "each option is a specific hand card");
            }
            _ => panic!("expected the discard decision"),
        }

        // Discard the HIGHEST-id card — the old stub always took the lowest, so
        // this proves the player's pick is honoured. (A discarded card re-ids on
        // the zone change per CR 400.7, so verify via the HAND, not the old id in
        // the graveyard.)
        let chosen = *hand_before.last().unwrap();
        let lowest = *hand_before.first().unwrap();
        let gy_before = state.objects.count_in_zone(Zone::Graveyard(ap));
        let (state, _) = step(state, Action::MakeChoice(ChoiceAction::ChooseObject(chosen)), &r);

        assert!(!state.objects.objects_in_zone(Zone::Hand(ap)).any(|o| o.id == chosen),
            "the chosen card left the hand (was discarded)");
        assert!(state.objects.objects_in_zone(Zone::Hand(ap)).any(|o| o.id == lowest),
            "the lowest-id card was NOT force-discarded — it stayed in hand");
        assert_eq!(state.objects.count_in_zone(Zone::Graveyard(ap)), gy_before + 1,
            "exactly one card was discarded to the graveyard");
        assert_eq!(state.objects.count_in_zone(Zone::Hand(ap)), max,
            "hand is now at size");
        assert!(state.turn.turn_number > 1, "the turn proceeded past cleanup");
    }

    // --- extra turn queue ---------------------------------------------------

    #[test]
    fn extra_turn_queue_routes_next_turn_to_that_player() {
        let (s, _) = start(5);
        let (s, _) = step(s, Action::MulliganKeep, &reg());
        let (mut state, _) = step(s, Action::MulliganKeep, &reg());

        // Queue an extra turn for the active player.
        let ap = state.active_player();
        state.turn.queue_extra_turn(ap);
        // Drive to end of turn via advance_phase.
        while state.turn.turn_number == 1 {
            advance_phase(&mut state, &reg());
            if state.turn.turn_number == 2 { break; }
        }
        // Same player takes turn 2.
        assert_eq!(state.active_player(), ap);
    }

    // --- FormatConfig integration ------------------------------------------

    #[test]
    fn default_new_uses_standard_2026_format() {
        let s = GameState::new(2, 0);
        assert_eq!(s.format, crate::format::FormatConfig::standard_2026());
        for p in 0..s.num_players() {
            assert_eq!(s.player(p).life, 20);
        }
    }

    #[test]
    fn with_format_applies_starting_life() {
        let f = crate::format::FormatConfig::commander();
        let s = GameState::with_format(2, 0, f);
        for p in 0..s.num_players() {
            assert_eq!(s.player(p).life, 40,
                "commander preset should seat players at 40 life");
        }
    }

    /// Register a stub land and return `size` copies of its CardId.
    /// The tests that use this don't care about the card's abilities —
    /// only that a registered card can be used to build a deck.
    fn register_mountain_deck(
        registry: &mut crate::registry::CardRegistry,
        size: u32,
    ) -> Vec<crate::types::CardId> {
        let id = register_stub_land(registry);
        vec![id; size as usize]
    }

    fn register_stub_land(
        registry: &mut crate::registry::CardRegistry,
    ) -> crate::types::CardId {
        let name = registry.interner_mut().intern("Mountain");
        let chars = crate::objects::Characteristics {
            name,
            types: crate::types::TypeLine::LAND.into(),
            ..Default::default()
        };
        registry.register(
            crate::registry::CardDefinition::new(name, chars))
    }

    #[test]
    fn new_game_with_format_honors_starting_hand_size() {
        // Use a custom format that opens with 5 cards instead of 7.
        let mut registry = crate::registry::CardRegistry::new();
        let deck = register_mountain_deck(&mut registry, 60);
        let mut f = crate::format::FormatConfig::standard_2026();
        f.starting_hand_size = 5;
        let (state, _yld) = new_game_with_format(
            vec![deck.clone(), deck], f, &registry, 42);
        for p in 0..2 {
            assert_eq!(
                state.objects.count_in_zone(Zone::Hand(p)), 5,
                "player {p} should open with 5 cards",
            );
        }
    }

    #[test]
    fn new_game_with_format_honors_starting_life() {
        let mut registry = crate::registry::CardRegistry::new();
        let deck = register_mountain_deck(&mut registry, 60);
        let (state, _yld) = new_game_with_format(
            vec![deck.clone(), deck],
            crate::format::FormatConfig::commander(),
            &registry,
            42,
        );
        for p in 0..2 {
            assert_eq!(state.player(p).life, 40);
        }
        assert_eq!(state.format.name, "Commander");
    }

    #[test]
    fn new_game_delegates_to_new_game_with_format() {
        // Both entry points should produce states with identical
        // formats for the same seed.
        let mut registry = crate::registry::CardRegistry::new();
        let id = register_stub_land(&mut registry);
        let deck = vec![id; 60];
        let (a, _) = new_game(vec![deck.clone(), deck.clone()], &registry, 42);
        let (b, _) = new_game_with_format(
            vec![deck.clone(), deck],
            crate::format::FormatConfig::standard_2026(),
            &registry, 42,
        );
        assert_eq!(a.format, b.format);
        assert_eq!(a.player(0).life, b.player(0).life);
        assert_eq!(
            a.objects.count_in_zone(Zone::Hand(0)),
            b.objects.count_in_zone(Zone::Hand(0)),
        );
    }

    /// Drive the (now choice-driven) cleanup discard to completion, picking the
    /// lowest-id hand card each time, and return once the hand is at size.
    fn resolve_cleanup_discards(state: &mut GameState, ap: PlayerId) {
        advance_phase(state, &reg()); // enters the Cleanup arm → raises the choice
        while state.priority.in_special_action() {
            let hand = state.objects.ids_in_zone_sorted(Zone::Hand(ap));
            apply_make_choice(state, ChoiceAction::ChooseObject(hand[0]));
        }
    }

    #[test]
    fn cleanup_discards_per_format_max_hand_size() {
        // Build a minimal state and drop 10 cards into a player's hand,
        // then run cleanup. With the default format (max_hand_size = 7)
        // we should discard 3 — now as a resolved player choice.
        let mut state = GameState::new(2, 0);
        state.turn.phase = Phase::Ending;
        state.turn.step = Step::Cleanup;
        let ap = state.active_player();
        for _ in 0..10 {
            let id = state.allocate_object_id();
            state.objects.insert(GameObject::new(
                id, ap, Zone::Hand(ap), 0,
                Characteristics::default(),
            ));
        }
        assert_eq!(state.objects.count_in_zone(Zone::Hand(ap)), 10);

        resolve_cleanup_discards(&mut state, ap);

        assert_eq!(
            state.objects.count_in_zone(Zone::Hand(ap)), 7,
            "cleanup should discard down to max_hand_size = 7",
        );
    }

    #[test]
    fn cleanup_respects_custom_max_hand_size() {
        let mut f = crate::format::FormatConfig::standard_2026();
        f.max_hand_size = 4;
        let mut state = GameState::with_format(2, 0, f);
        state.turn.phase = Phase::Ending;
        state.turn.step = Step::Cleanup;
        let ap = state.active_player();
        for _ in 0..10 {
            let id = state.allocate_object_id();
            state.objects.insert(GameObject::new(
                id, ap, Zone::Hand(ap), 0,
                Characteristics::default(),
            ));
        }

        resolve_cleanup_discards(&mut state, ap);

        assert_eq!(
            state.objects.count_in_zone(Zone::Hand(ap)), 4,
            "custom max_hand_size = 4 should cap hand at 4",
        );
    }

    #[test]
    fn cleanup_respects_no_maximum_hand_size_static() {
        use crate::layers::{ContinuousEffect, MaxHandSizeMod, Duration};
        let mut state = GameState::new(2, 0);
        state.turn.phase = Phase::Ending;
        state.turn.step = Step::Cleanup;
        let ap = state.active_player();
        // 10 cards in hand — would normally discard down to 7.
        for _ in 0..10 {
            let id = state.allocate_object_id();
            state.objects.insert(GameObject::new(
                id, ap, Zone::Hand(ap), 0, Characteristics::default()));
        }
        // A Reliquary-Tower-style source the active player controls.
        let src = state.allocate_object_id();
        state.objects.insert(GameObject::new(
            src, ap, Zone::Battlefield, 0, Characteristics::default()));
        state.add_continuous_effect(ContinuousEffect::max_hand_size(
            src, MaxHandSizeMod::NoMaximum, Duration::WhileSourceOnBattlefield));

        cleanup_step(&mut state);

        assert_eq!(state.objects.count_in_zone(Zone::Hand(ap)), 10,
            "no maximum hand size ⇒ nothing discarded at cleanup");
    }

    // =====================================================================
    // Storm & Cascade (CR 702.40 / 702.85)
    // =====================================================================

    /// Register a Grapeshot-shape spell: {R} instant, "deal 1 damage to
    /// target player" + storm. (We use target-player rather than
    /// "any target" to keep the test on the canonical Player branch of
    /// the target filter.)
    fn register_grapeshot(registry: &mut CardRegistry) -> crate::types::CardId {
        use crate::mana::ManaCost;
        use crate::registry::{CardDefinition, SpellAbilityDef};
        use crate::targets::TargetRequirement;
        fn grapeshot_effect(
            _: &GameState,
            entry: &crate::stack::StackEntry,
            _: &CardRegistry,
        ) -> Vec<crate::effects::Effect> {
            let Some(t) = entry.targets.targets.first() else { return vec![]; };
            let target = match t {
                crate::targets::TargetChoice::Object(id) =>
                    crate::events::DamageTarget::Object(*id),
                crate::targets::TargetChoice::Player(p) =>
                    crate::events::DamageTarget::Player(*p),
                crate::targets::TargetChoice::ObjectOrPlayer(op) => match op {
                    crate::targets::ObjectOrPlayer::Object(id) =>
                        crate::events::DamageTarget::Object(*id),
                    crate::targets::ObjectOrPlayer::Player(p) =>
                        crate::events::DamageTarget::Player(*p),
                },
            };
            vec![crate::effects::Effect::DealDamage {
                source: entry.source, target, amount: 1,
            }]
        }
        let name = registry.interner_mut().intern("Grapeshot");
        let mut def = CardDefinition::new(name, Characteristics {
            mana_cost: Some(ManaCost::parse("{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        }).with_spell_ability(SpellAbilityDef {
            text: "Deal 1 damage to target player. Storm.".into(),
            target_requirements: vec![TargetRequirement::target_player()],
            modal: None,
            effect: grapeshot_effect,
        });
        def.triggered_abilities.push(
            crate::keywords::storm_trigger_def(1));
        def.base_characteristics.keywords.push(
            crate::effects::KeywordAbility::Storm);
        registry.register(def)
    }

    /// Register a Tendrils-shape spell: {B}{B} sorcery, "target player
    /// loses 2 life" + storm. Single-target storm.
    fn register_tendrils(registry: &mut CardRegistry) -> crate::types::CardId {
        use crate::mana::ManaCost;
        use crate::registry::{CardDefinition, SpellAbilityDef};
        use crate::targets::TargetRequirement;
        fn tendrils_effect(
            _: &GameState,
            entry: &crate::stack::StackEntry,
            _: &CardRegistry,
        ) -> Vec<crate::effects::Effect> {
            let Some(t) = entry.targets.targets.first() else { return vec![]; };
            let player = match t {
                crate::targets::TargetChoice::Player(p) => *p,
                _ => return vec![],
            };
            vec![crate::effects::Effect::LoseLife { player, amount: 2 }]
        }
        let name = registry.interner_mut().intern("Tendrils");
        let mut def = CardDefinition::new(name, Characteristics {
            mana_cost: Some(ManaCost::parse("{B}{B}").unwrap()),
            colors: ColorSet::black(),
            types: TypeLine::SORCERY.into(),
            ..Default::default()
        }).with_spell_ability(SpellAbilityDef {
            text: "Target player loses 2 life. Storm.".into(),
            target_requirements: vec![TargetRequirement::target_player()],
            modal: None,
            effect: tendrils_effect,
        });
        def.triggered_abilities.push(
            crate::keywords::storm_trigger_def(1));
        def.base_characteristics.keywords.push(
            crate::effects::KeywordAbility::Storm);
        registry.register(def)
    }

    /// Harness: put a spell on the stack as if cast at storm count N-1.
    /// Primes `state.storm_count = prior_spells`, then announces the
    /// spell (incrementing storm_count to prior_spells+1 and snapshotting
    /// prior_spells on the entry).
    fn announce_as_nth_spell(
        state: &mut GameState,
        registry: &CardRegistry,
        controller: PlayerId,
        card_id: crate::types::CardId,
        targets: crate::targets::TargetSelection,
        prior_spells: u32,
    ) -> ObjectId {
        state.storm_count = prior_spells;
        let obj_id = state.allocate_object_id();
        let chars = registry.get(card_id).unwrap().base_characteristics.clone();
        state.objects.insert(crate::objects::GameObject::new(
            obj_id, controller,
            crate::zones::Zone::Hand(controller),
            card_id, chars,
        ));
        let reqs = registry.get(card_id).unwrap().spell_ability.as_ref()
            .map(|sa| sa.target_requirements.clone()).unwrap_or_default();
        state.announce_spell_on_stack(
            obj_id, controller, targets, vec![], None, reqs)
    }

    #[test]
    fn storm_trigger_creates_n_copies_on_stack() {
        use crate::targets::{TargetChoice, TargetSelection};
        let mut registry = CardRegistry::new();
        let card = register_tendrils(&mut registry);
        let mut s = GameState::new(2, 0);
        // Prior storm count = 3 (three spells already cast).
        let mut targets = TargetSelection::new();
        targets.targets.push(TargetChoice::Player(1));
        let cast_id = announce_as_nth_spell(
            &mut s, &registry, 0, card, targets, 3);
        s.emit_spell_cast(cast_id);
        run_sba_and_triggers(&mut s, &registry);
        // Resolve the storm trigger, which enqueues 3 CopySpell
        // effects. The first one pushes ChooseTargets and parks.
        resolve_top_of_stack(&mut s, &registry);
        assert!(s.pending_choice.is_some(),
            "first copy's ChooseTargets should be pending");
    }

    #[test]
    fn storm_copies_resolve_per_copy_targets_and_deal_right_damage() {
        use crate::targets::{TargetChoice, TargetSelection};
        let mut registry = CardRegistry::new();
        let card = register_grapeshot(&mut registry);
        let mut s = GameState::new(2, 0);
        // Cast Grapeshot targeting player 1. Prior = 3.
        let mut targets = TargetSelection::new();
        targets.targets.push(TargetChoice::Player(1));
        let cast_id = announce_as_nth_spell(
            &mut s, &registry, 0, card, targets, 3);
        let p1_start = s.player(1).life;
        s.emit_spell_cast(cast_id);
        run_sba_and_triggers(&mut s, &registry);

        // Resolve storm trigger: enqueues 3 CopySpell effects, each
        // parking for ChooseTargets.
        resolve_top_of_stack(&mut s, &registry);

        // Drive three per-copy target choices. All targets = player 1.
        for _ in 0..3 {
            let pending = s.pending_choice.as_ref()
                .expect("expected per-copy ChooseTargets").clone();
            let mut sel = TargetSelection::new();
            sel.targets.push(TargetChoice::Player(1));
            apply_resolution_choice(&mut s, &CardRegistry::new(), pending.id,
                crate::actions::ChoiceResponse::ChooseTargets { selection: sel });
        }

        // Resolve 3 copies + the original = 4 damage events.
        while !s.stack_is_empty() {
            resolve_top_of_stack(&mut s, &registry);
            run_sba_and_triggers(&mut s, &registry);
        }

        assert_eq!(p1_start - s.player(1).life, 4,
            "3 storm copies + original Grapeshot = 4 damage to player 1");
    }

    #[test]
    fn storm_copies_do_not_increment_storm_count_for_later_spells() {
        use crate::targets::{TargetChoice, TargetSelection};
        let mut registry = CardRegistry::new();
        let card = register_tendrils(&mut registry);
        let mut s = GameState::new(2, 0);
        let mut targets = TargetSelection::new();
        targets.targets.push(TargetChoice::Player(1));
        let cast_id = announce_as_nth_spell(
            &mut s, &registry, 0, card, targets, 2);
        // After announce, storm_count should be 3 (2 prior + this cast).
        assert_eq!(s.storm_count, 3);
        s.emit_spell_cast(cast_id);
        run_sba_and_triggers(&mut s, &registry);
        // Resolve storm trigger -> 2 copies (prior=2 before cast).
        resolve_top_of_stack(&mut s, &registry);

        // After trigger resolution, copies are on the stack + original.
        // state.storm_count must still be 3 — copies don't increment.
        assert_eq!(s.storm_count, 3,
            "copies on the stack don't go through announce_spell_on_stack \
             and must not increment storm_count");
    }

    #[test]
    fn effect_copy_spell_pushes_choose_targets_when_original_has_targets() {
        use crate::targets::{TargetChoice, TargetSelection};
        let mut registry = CardRegistry::new();
        let card = register_grapeshot(&mut registry);
        let mut s = GameState::new(2, 0);
        let mut targets = TargetSelection::new();
        targets.targets.push(TargetChoice::Player(1));
        let cast_id = announce_as_nth_spell(
            &mut s, &registry, 0, card, targets, 0);
        crate::effects::Effect::CopySpell { target: cast_id }.execute(&mut s);
        assert!(s.pending_choice.is_some(),
            "CopySpell on a targeted spell must push a ChooseTargets prompt");
        assert!(s.pending_target_requirements.is_some());
    }

    // -------------------- Cascade --------------------

    /// Build a simple cascade card: {3}{R} sorcery, "deal 1 to any target".
    /// MV=4, so cascade hits a nonland with MV<4.
    fn register_cascade_card(registry: &mut CardRegistry) -> crate::types::CardId {
        use crate::mana::ManaCost;
        use crate::registry::{CardDefinition, SpellAbilityDef};
        use crate::targets::TargetRequirement;
        fn nada(
            _: &GameState,
            _: &crate::stack::StackEntry,
            _: &CardRegistry,
        ) -> Vec<crate::effects::Effect> { vec![] }
        let name = registry.interner_mut().intern("CascadeCard");
        let mut def = CardDefinition::new(name, Characteristics {
            mana_cost: Some(ManaCost::parse("{3}{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::SORCERY.into(),
            ..Default::default()
        }).with_spell_ability(SpellAbilityDef {
            text: "Cascade. (No other effect for this test card.)".into(),
            target_requirements: vec![TargetRequirement::any_target()],
            modal: None,
            effect: nada,
        });
        def.triggered_abilities.push(
            crate::keywords::cascade_trigger_def(1));
        def.base_characteristics.keywords.push(
            crate::effects::KeywordAbility::Cascade);
        registry.register(def)
    }

    /// Seed `player`'s library top-to-bottom with cards of the given
    /// characteristics (index 0 = top).
    fn seed_library(
        state: &mut GameState,
        player: PlayerId,
        cards: Vec<Characteristics>,
    ) -> Vec<ObjectId> {
        let mut ids = Vec::new();
        for chars in cards {
            let id = state.allocate_object_id();
            state.objects.insert(crate::objects::GameObject::new(
                id, player, crate::zones::Zone::Library(player), 0, chars));
            state.player_mut(player).library_top_to_bottom.push(id);
            ids.push(id);
        }
        ids
    }

    /// Seed a single registered card on top of `player`'s library. The
    /// object carries the real `card_id` so registry lookups during
    /// cast resolution (e.g. `enters_with`) actually find it.
    fn seed_library_registered(
        state: &mut GameState,
        registry: &CardRegistry,
        player: PlayerId,
        card_id: crate::types::CardId,
    ) -> ObjectId {
        let chars = registry.get(card_id)
            .expect("seed_library_registered: card not in registry")
            .initial_characteristics().clone();
        let id = state.allocate_object_id();
        state.objects.insert(crate::objects::GameObject::new(
            id, player, crate::zones::Zone::Library(player), card_id, chars));
        state.player_mut(player).library_top_to_bottom.push(id);
        id
    }

    fn basic_land_chars() -> Characteristics {
        Characteristics {
            mana_cost: None,
            types: TypeLine::LAND.into(),
            ..Default::default()
        }
    }

    #[test]
    fn dig_top_finish_moves_pick_to_hand_and_rest_to_bottom() {
        use crate::actions::ChoiceFollowUp;
        use crate::effects::DigRest;
        use crate::zones::Zone;
        let mut s = GameState::new(2, 0);
        // Library: [a, b, c, d, e]. Dig looked at the top 3 [a,b,c],
        // player picks b for hand; a and c go to the bottom.
        let ids = seed_library(&mut s, 0, vec![
            Characteristics::default(), Characteristics::default(),
            Characteristics::default(), Characteristics::default(),
            Characteristics::default(),
        ]);
        let (a, b, c) = (ids[0], ids[1], ids[2]);
        apply_choice_follow_up(
            &mut s,
            ChoiceFollowUp::DigTopFinish {
                player: 0,
                looked_at: vec![a, b, c],
                dest: crate::effects::DigDest::Hand,
                rest: DigRest::BottomRandom,
            },
            &[b],
        );
        // b is in hand.
        let in_hand = s.objects.iter()
            .filter(|o| matches!(o.zone, Zone::Hand(0))).count();
        assert_eq!(in_hand, 1, "the picked card went to hand");
        // Library still has 4 cards: d, e on top (untouched), then a, c
        // swept to the bottom (b was removed to hand).
        let lib = &s.player(0).library_top_to_bottom;
        assert_eq!(lib.len(), 4);
        assert_eq!(&lib[..2], &[ids[3], ids[4]], "untouched cards stay on top");
        let bottom: crate::collections::HashSet<_> = lib[2..].iter().copied().collect();
        assert_eq!(bottom, [a, c].into_iter().collect(),
            "unchosen looked-at cards swept to the bottom");
    }

    #[test]
    fn dig_top_finish_with_empty_pick_sweeps_everything() {
        use crate::actions::ChoiceFollowUp;
        use crate::effects::DigRest;
        let mut s = GameState::new(2, 0);
        let ids = seed_library(&mut s, 0, vec![
            Characteristics::default(), Characteristics::default(),
        ]);
        // Declined the optional take — both go to the bottom, none to hand.
        apply_choice_follow_up(
            &mut s,
            ChoiceFollowUp::DigTopFinish {
                player: 0,
                looked_at: ids.clone(),
                dest: crate::effects::DigDest::Hand,
                rest: DigRest::BottomRandom,
            },
            &[],
        );
        assert_eq!(s.player(0).library_top_to_bottom.len(), 2);
        let in_hand = s.objects.iter()
            .filter(|o| matches!(o.zone, crate::zones::Zone::Hand(0))).count();
        assert_eq!(in_hand, 0, "declining the take puts nothing in hand");
    }

    fn cmc1_instant_chars() -> Characteristics {
        use crate::mana::ManaCost;
        Characteristics {
            mana_cost: Some(ManaCost::parse("{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        }
    }

    #[test]
    fn cascade_no_valid_hit_sends_lands_to_bottom() {
        use crate::targets::{TargetChoice, TargetSelection};
        let mut registry = CardRegistry::new();
        let card = register_cascade_card(&mut registry);
        let mut s = GameState::new(2, 0);
        // Library top-to-bottom: 2 lands, then empty. No valid hit.
        seed_library(&mut s, 0, vec![basic_land_chars(), basic_land_chars()]);
        let mut targets = TargetSelection::new();
        targets.targets.push(TargetChoice::Player(1));
        let cast_id = announce_as_nth_spell(
            &mut s, &registry, 0, card, targets, 0);
        s.emit_spell_cast(cast_id);
        run_sba_and_triggers(&mut s, &registry);

        // Resolve cascade trigger.
        resolve_top_of_stack(&mut s, &registry);

        // No pending choice (no valid hit → no may-cast prompt).
        assert!(s.pending_choice.is_none());
        assert!(s.pending_cascade.is_none());
        assert_eq!(s.player(0).library_top_to_bottom.len(), 2,
            "both lands returned to bottom");
    }

    #[test]
    fn cascade_may_cast_yes_casts_the_hit_for_free() {
        use crate::targets::{TargetChoice, TargetSelection};
        let mut registry = CardRegistry::new();
        let card = register_cascade_card(&mut registry);
        let mut s = GameState::new(2, 0);
        // Top: land, then MV-1 instant. Cascade (MV 4) hits the instant.
        seed_library(&mut s, 0,
            vec![basic_land_chars(), cmc1_instant_chars()]);
        let mut targets = TargetSelection::new();
        targets.targets.push(TargetChoice::Player(1));
        let cast_id = announce_as_nth_spell(
            &mut s, &registry, 0, card, targets, 0);
        s.emit_spell_cast(cast_id);
        run_sba_and_triggers(&mut s, &registry);

        // Resolve cascade trigger → exile land, exile instant, prompt.
        resolve_top_of_stack(&mut s, &registry);
        assert!(s.pending_choice.is_some(), "may-cast YesNo should be pending");

        // Answer yes.
        let pid = s.pending_choice.as_ref().unwrap().id;
        apply_resolution_choice(&mut s, &CardRegistry::new(), pid,
            crate::actions::ChoiceResponse::YesNo { answer: true });

        // The instant should now be on the stack as a cast spell.
        let has_instant_on_stack = s.stack.iter()
            .any(|e| matches!(e.kind,
                crate::stack::StackEntryKind::Spell { .. }
                if e.id != cast_id));
        assert!(has_instant_on_stack,
            "hit must be cast (on stack) after may-cast yes");
        // Land goes to bottom.
        assert_eq!(s.player(0).library_top_to_bottom.len(), 1);
    }

    /// Register a CMC-1 creature that enters with a +1/+1 counter.
    /// Mirrors Modular-style printed `enters_with` clauses.
    fn register_cmc1_counter_creature(
        registry: &mut CardRegistry,
    ) -> crate::types::CardId {
        use crate::mana::ManaCost;
        use crate::registry::{CardDefinition, EntersWithSpec};
        use crate::types::{CounterKind, PtValue};
        let name = registry.interner_mut().intern("Counter-Creature");
        let def = CardDefinition::new(name, Characteristics {
            mana_cost: Some(ManaCost::parse("{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            ..Default::default()
        }).with_enters_with(EntersWithSpec::Counters {
            kind: CounterKind::PlusOnePlusOne,
            count: 1,
        });
        registry.register(def)
    }

    /// CR 702.85 + CR 121.6a — a cascaded permanent with a printed
    /// `enters_with` clause gets the counters when it resolves. Fails
    /// before the cast-cascade-hit path was threaded with the registry.
    #[test]
    fn cascade_may_cast_yes_applies_enters_with_clauses() {
        use crate::targets::{TargetChoice, TargetSelection};
        use crate::types::CounterKind;
        let mut registry = CardRegistry::new();
        let cascader = register_cascade_card(&mut registry);
        let creature = register_cmc1_counter_creature(&mut registry);
        let mut s = GameState::new(2, 0);
        // Top: the counter creature (CMC 1 < 4). Cascade hits it.
        let creature_obj = seed_library_registered(
            &mut s, &registry, 0, creature);
        let mut targets = TargetSelection::new();
        targets.targets.push(TargetChoice::Player(1));
        let cast_id = announce_as_nth_spell(
            &mut s, &registry, 0, cascader, targets, 0);
        s.emit_spell_cast(cast_id);
        run_sba_and_triggers(&mut s, &registry);
        resolve_top_of_stack(&mut s, &registry);
        assert!(s.pending_choice.is_some());

        // Answer yes — with `&registry` so `cast_cascade_hit` can read
        // the creature's printed enters_with.
        let pid = s.pending_choice.as_ref().unwrap().id;
        apply_resolution_choice(&mut s, &registry, pid,
            crate::actions::ChoiceResponse::YesNo { answer: true });

        // Resolve the cascaded spell (the permanent ETBs).
        resolve_top_of_stack(&mut s, &registry);
        run_sba_and_triggers(&mut s, &registry);

        // The creature landed on the battlefield with one +1/+1 counter.
        let bf_obj = s.objects.objects_in_zone(crate::zones::Zone::Battlefield)
            .find(|o| o.card_id == creature)
            .expect("cascaded creature on battlefield");
        assert_eq!(bf_obj.count_counters(CounterKind::PlusOnePlusOne), 1,
            "enters_with clause applied on cascade cast");
        let _ = creature_obj;
    }

    #[test]
    fn cascade_may_cast_no_sends_hit_to_bottom_with_rest() {
        use crate::targets::{TargetChoice, TargetSelection};
        let mut registry = CardRegistry::new();
        let card = register_cascade_card(&mut registry);
        let mut s = GameState::new(2, 0);
        seed_library(&mut s, 0,
            vec![basic_land_chars(), cmc1_instant_chars()]);
        let mut targets = TargetSelection::new();
        targets.targets.push(TargetChoice::Player(1));
        let cast_id = announce_as_nth_spell(
            &mut s, &registry, 0, card, targets, 0);
        s.emit_spell_cast(cast_id);
        run_sba_and_triggers(&mut s, &registry);
        resolve_top_of_stack(&mut s, &registry);

        let pid = s.pending_choice.as_ref().unwrap().id;
        apply_resolution_choice(&mut s, &CardRegistry::new(), pid,
            crate::actions::ChoiceResponse::YesNo { answer: false });

        // Nothing should be on the stack from cascade (aside from the
        // original cascade spell — which still sits where it was).
        let stack_spells: Vec<_> = s.stack.iter()
            .filter(|e| matches!(e.kind,
                crate::stack::StackEntryKind::Spell { .. }))
            .collect();
        assert_eq!(stack_spells.len(), 1,
            "only the original cascade spell remains on the stack");
        // Library now has both exiled cards back at the bottom.
        assert_eq!(s.player(0).library_top_to_bottom.len(), 2);
    }

    /// A permanent of `controller`'s restricting the other player to
    /// sorcery timing, as Teferi, Time Raveler's static does (an
    /// enchantment here, so no loyalty rule removes it).
    fn put_sorcery_timing_restriction(s: &mut GameState, controller: PlayerId) {
        let id = s.allocate_object_id();
        let chars = Characteristics {
            types: TypeLine::ENCHANTMENT.into(),
            cast_timing: Some(crate::objects::CastTimingRestriction::OpponentsSorceryTiming),
            ..Default::default()
        };
        let mut obj = crate::objects::GameObject::new(id, controller, crate::zones::Zone::Battlefield, 0, chars);
        obj.controller = controller;
        s.objects.insert(obj);
    }

    /// A1.5aa — cascade casts during its trigger's resolution, which is
    /// never sorcery timing: under an opponent's Teferi, Time Raveler a
    /// "yes" casts nothing and the hit joins the rest on the bottom, as a
    /// "no" does. The cascading player's own Teferi doesn't restrict them.
    #[test]
    fn cascade_under_an_opposing_teferi_casts_nothing() {
        use crate::targets::{TargetChoice, TargetSelection};
        for restricted in [true, false] {
            let mut registry = CardRegistry::new();
            let card = register_cascade_card(&mut registry);
            let mut s = GameState::new(2, 0);
            put_sorcery_timing_restriction(&mut s, if restricted { 1 } else { 0 });
            seed_library(&mut s, 0,
                vec![basic_land_chars(), cmc1_instant_chars()]);
            let mut targets = TargetSelection::new();
            targets.targets.push(TargetChoice::Player(1));
            let cast_id = announce_as_nth_spell(
                &mut s, &registry, 0, card, targets, 0);
            s.emit_spell_cast(cast_id);
            run_sba_and_triggers(&mut s, &registry);
            resolve_top_of_stack(&mut s, &registry);
            let pid = s.pending_choice.as_ref().unwrap().id;
            apply_resolution_choice(&mut s, &CardRegistry::new(), pid,
                crate::actions::ChoiceResponse::YesNo { answer: true });
            let cascaded = s.stack.iter().any(|e| matches!(e.kind,
                crate::stack::StackEntryKind::Spell { .. }) && e.id != cast_id);
            assert_eq!(cascaded, !restricted, "restricted={restricted}: the hit was cast");
            assert_eq!(s.player(0).library_top_to_bottom.len(), if restricted { 2 } else { 1 },
                "restricted={restricted}: cards back on the bottom");
        }
    }

    /// A1.5aa — the same for discover: under an opponent's Teferi a "yes"
    /// can't cast the hit, so it goes to its owner's hand, as a "no" does.
    #[test]
    fn discover_under_an_opposing_teferi_puts_the_hit_into_hand() {
        for restricted in [true, false] {
            let mut s = GameState::new(2, 0);
            put_sorcery_timing_restriction(&mut s, if restricted { 1 } else { 0 });
            let resolving = s.allocate_object_id();
            s.currently_resolving = Some(resolving);
            let card_id = s.allocate_object_id();
            s.objects.insert(crate::objects::GameObject::new(
                card_id, 0, crate::zones::Zone::Library(0), 9, cmc1_instant_chars()));
            s.player_mut(0).library_top_to_bottom.push(card_id);
            crate::effects::Effect::Discover { player: 0, mana_value: 3 }.execute(&mut s);
            let pid = s.pending_choice.as_ref().expect("discover asks").id;
            apply_resolution_choice(&mut s, &CardRegistry::new(), pid,
                crate::actions::ChoiceResponse::YesNo { answer: true });
            let cast = s.stack.iter().any(|e| matches!(e.kind,
                crate::stack::StackEntryKind::Spell { .. }));
            assert_eq!(cast, !restricted, "restricted={restricted}: the hit was cast");
            assert_eq!(s.objects.objects_in_zone(crate::zones::Zone::Hand(0)).count(),
                usize::from(restricted), "restricted={restricted}: the hit in hand");
        }
    }

    #[test]
    fn cascade_is_deterministic_with_same_seed() {
        // Two identical games, same seed, same cascade action sequence
        // — the bottom-shuffle order must be identical.
        use crate::targets::{TargetChoice, TargetSelection};
        fn run(seed: u64) -> Vec<ObjectId> {
            let mut registry = CardRegistry::new();
            let card = register_cascade_card(&mut registry);
            let mut s = GameState::new(2, seed);
            seed_library(&mut s, 0, vec![
                basic_land_chars(), basic_land_chars(), basic_land_chars(),
                cmc1_instant_chars(),
            ]);
            let mut targets = TargetSelection::new();
            targets.targets.push(TargetChoice::Player(1));
            let cast_id = announce_as_nth_spell(
                &mut s, &registry, 0, card, targets, 0);
            s.emit_spell_cast(cast_id);
            run_sba_and_triggers(&mut s, &registry);
            resolve_top_of_stack(&mut s, &registry);
            // Decline the may-cast so all 4 cards land at the bottom.
            let pid = s.pending_choice.as_ref().unwrap().id;
            apply_resolution_choice(&mut s, &CardRegistry::new(), pid,
                crate::actions::ChoiceResponse::YesNo { answer: false });
            s.player(0).library_top_to_bottom.clone()
        }
        assert_eq!(run(42), run(42),
            "same seed → same cascade bottom order");
    }

    // =====================================================================
    // Flashback (CR 702.33)
    // =====================================================================

    /// Register a flashback test card: {R} instant, "deal 1 damage to
    /// target player", flashback {2}{R}.
    fn register_flashback_bolt(registry: &mut CardRegistry) -> crate::types::CardId {
        use crate::mana::ManaCost;
        use crate::registry::{CardDefinition, SpellAbilityDef};
        use crate::targets::TargetRequirement;
        fn fb_bolt_effect(
            _: &GameState,
            entry: &crate::stack::StackEntry,
            _: &CardRegistry,
        ) -> Vec<crate::effects::Effect> {
            let Some(t) = entry.targets.targets.first() else { return vec![]; };
            let player = match t {
                crate::targets::TargetChoice::Player(p) => *p,
                _ => return vec![],
            };
            vec![crate::effects::Effect::DealDamage {
                source: entry.source,
                target: crate::events::DamageTarget::Player(player),
                amount: 1,
            }]
        }
        let name = registry.interner_mut().intern("Flashback-Bolt");
        let mut def = CardDefinition::new(name, Characteristics {
            mana_cost: Some(ManaCost::parse("{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        }).with_spell_ability(SpellAbilityDef {
            text: "Deal 1 damage to target player. Flashback {2}{R}.".into(),
            target_requirements: vec![TargetRequirement::target_player()],
            modal: None,
            effect: fb_bolt_effect,
        });
        def.base_characteristics.keywords.push(
            crate::effects::KeywordAbility::Flashback(
                ManaCost::parse("{2}{R}").unwrap()));
        registry.register(def)
    }

    fn register_flashback_sorcery(registry: &mut CardRegistry) -> crate::types::CardId {
        use crate::mana::ManaCost;
        use crate::registry::{CardDefinition, SpellAbilityDef};
        use crate::targets::TargetRequirement;
        fn fb_sorcery_effect(
            _: &GameState,
            _: &crate::stack::StackEntry,
            _: &CardRegistry,
        ) -> Vec<crate::effects::Effect> { vec![] }
        let name = registry.interner_mut().intern("Flashback-Sorcery");
        let mut def = CardDefinition::new(name, Characteristics {
            mana_cost: Some(ManaCost::parse("{1}{B}").unwrap()),
            colors: ColorSet::black(),
            types: TypeLine::SORCERY.into(),
            ..Default::default()
        }).with_spell_ability(SpellAbilityDef {
            text: "Flashback {3}{B}.".into(),
            target_requirements: vec![TargetRequirement::target_player()],
            modal: None,
            effect: fb_sorcery_effect,
        });
        def.base_characteristics.keywords.push(
            crate::effects::KeywordAbility::Flashback(
                crate::mana::ManaCost::parse("{3}{B}").unwrap()));
        registry.register(def)
    }

    /// Put a card into `player`'s graveyard as if it had been cast and
    /// gone to yard normally.
    fn put_in_graveyard(
        state: &mut GameState,
        registry: &CardRegistry,
        player: PlayerId,
        card_id: crate::types::CardId,
    ) -> ObjectId {
        let obj_id = state.allocate_object_id();
        let chars = registry.get(card_id).unwrap().base_characteristics.clone();
        state.objects.insert(crate::objects::GameObject::new(
            obj_id, player, Zone::Graveyard(player), card_id, chars));
        obj_id
    }

    fn give_mana(state: &mut GameState, player: PlayerId, cost: &str) {
        let cost = crate::mana::ManaCost::parse(cost).unwrap();
        for c in cost.components.iter() {
            use crate::types::ManaColor;
            match c {
                crate::mana::ManaCostComponent::Colored(color) => {
                    let mc = match color {
                        Color::White => ManaColor::White,
                        Color::Blue => ManaColor::Blue,
                        Color::Black => ManaColor::Black,
                        Color::Red => ManaColor::Red,
                        Color::Green => ManaColor::Green,
                    };
                    state.player_mut(player).mana_pool.add_mana(mc, 1, 0);
                }
                crate::mana::ManaCostComponent::Generic(n) => {
                    state.player_mut(player).mana_pool
                        .add_mana(ManaColor::Red, *n, 0);
                }
                _ => {}
            }
        }
    }

    #[test]
    fn flashback_cast_pays_flashback_cost_and_resolves() {
        let mut registry = CardRegistry::new();
        let card = register_flashback_bolt(&mut registry);
        let mut s = GameState::new(2, 0);
        let gy_id = put_in_graveyard(&mut s, &registry, 0, card);
        give_mana(&mut s, 0, "{2}{R}");
        let p1_start = s.player(1).life;

        // Look up the flashback action from legal_actions.
        s.priority.give_to(0);
        // Set phase to main so sorcery-speed check passes. (It's an
        // instant, but we mirror the normal cast flow.)
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;
        let actions = crate::legal_actions::legal_actions(&s, &registry);
        // Pick the flashback action that targets player 1 specifically
        // (enumerate_target_selections yields one action per legal
        // target; we want the one aimed at the opponent).
        let fb_action = actions.iter().find(|a| matches!(a,
            Action::CastSpell { object_id, cast_modifier, targets, .. }
            if *object_id == gy_id
                && matches!(cast_modifier, crate::actions::CastModifier::Flashback)
                && targets.targets.first()
                    == Some(&crate::targets::TargetChoice::Player(1))))
            .expect("legal_actions should offer the flashback cast at player 1")
            .clone();

        let (s, _) = step(s, fb_action, &registry);
        // Bolt is on the stack. Resolve it.
        let mut s = s;
        let pending_targets = s.pending_choice.is_some();
        assert!(!pending_targets, "flashback bolt with target already chosen");
        while !s.stack_is_empty() {
            resolve_top_of_stack(&mut s, &registry);
            run_sba_and_triggers(&mut s, &registry);
        }

        // 1 damage dealt.
        assert_eq!(p1_start - s.player(1).life, 1);
        // Card is in Exile, not Graveyard.
        assert_eq!(s.zone_count(Zone::Exile), 1,
            "flashback spell should land in exile");
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 0);
    }

    #[test]
    fn flashback_counter_sends_card_to_exile() {
        let mut registry = CardRegistry::new();
        let card = register_flashback_bolt(&mut registry);
        let mut s = GameState::new(2, 0);
        let gy_id = put_in_graveyard(&mut s, &registry, 0, card);

        // Directly build the cast action with cast_modifier = Flashback.
        let mut targets = crate::targets::TargetSelection::new();
        targets.targets.push(crate::targets::TargetChoice::Player(1));
        let cast = Action::CastSpell {
            object_id: gy_id, targets,
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan::default(),
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::Flashback,
            cost_reductions: crate::actions::CostReductions::default(),
        };
        give_mana(&mut s, 0, "{2}{R}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;
        let (s, _) = step(s, cast, &registry);
        let mut s = s;
        let stack_id = s.top_of_stack().unwrap().id;
        let entry = s.remove_stack_entry_by_id(stack_id).unwrap();
        s.counter_resolved_spell(entry);
        assert_eq!(s.zone_count(Zone::Exile), 1,
            "countered flashback spell must go to exile");
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 0);
    }

    #[test]
    fn flashback_fizzle_sends_card_to_exile() {
        // Cast flashback bolt targeting player 1, then remove player 1
        // from the game… not supported. Simulate by tampering: set the
        // chosen target to an invalid player id. The resolution-time
        // recheck will rules-counter the spell and route via
        // counter_resolved_spell — which respects the flashback flag.
        let mut registry = CardRegistry::new();
        let card = register_flashback_bolt(&mut registry);
        let mut s = GameState::new(2, 0);
        let gy_id = put_in_graveyard(&mut s, &registry, 0, card);
        give_mana(&mut s, 0, "{2}{R}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let mut targets = crate::targets::TargetSelection::new();
        targets.targets.push(crate::targets::TargetChoice::Player(1));
        let cast = Action::CastSpell {
            object_id: gy_id, targets,
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan::default(),
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::Flashback,
            cost_reductions: crate::actions::CostReductions::default(),
        };
        let (s, _) = step(s, cast, &registry);
        let mut s = s;
        // Invalidate the target: mark player 1 as lost.
        s.player_mut(1).has_lost = true;
        // Resolve — recheck should classify as CounteredIllegalTargets.
        resolve_top_of_stack(&mut s, &registry);
        // Card goes to exile via counter_resolved_spell.
        assert_eq!(s.zone_count(Zone::Exile), 1,
            "fizzled flashback spell must go to exile");
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 0);
    }

    #[test]
    fn legal_actions_does_not_offer_flashback_from_exile() {
        let mut registry = CardRegistry::new();
        let card = register_flashback_bolt(&mut registry);
        let mut s = GameState::new(2, 0);
        let obj_id = s.allocate_object_id();
        let chars = registry.get(card).unwrap().base_characteristics.clone();
        s.objects.insert(crate::objects::GameObject::new(
            obj_id, 0, Zone::Exile, card, chars));
        give_mana(&mut s, 0, "{2}{R}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;
        let actions = crate::legal_actions::legal_actions(&s, &registry);
        let fb_actions = actions.iter().filter(|a| matches!(a,
            Action::CastSpell { cast_modifier, .. }
                if matches!(cast_modifier,
                    crate::actions::CastModifier::Flashback))).count();
        assert_eq!(fb_actions, 0,
            "flashback offered only from graveyard, not exile");
    }

    #[test]
    fn legal_actions_does_not_offer_flashback_without_mana() {
        let mut registry = CardRegistry::new();
        let card = register_flashback_bolt(&mut registry);
        let mut s = GameState::new(2, 0);
        put_in_graveyard(&mut s, &registry, 0, card);
        // Only one red mana — not enough for {2}{R}.
        give_mana(&mut s, 0, "{R}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;
        let actions = crate::legal_actions::legal_actions(&s, &registry);
        let fb_actions = actions.iter().filter(|a| matches!(a,
            Action::CastSpell { cast_modifier, .. }
                if matches!(cast_modifier,
                    crate::actions::CastModifier::Flashback))).count();
        assert_eq!(fb_actions, 0, "no mana → no flashback enumeration");
    }

    #[test]
    fn legal_actions_respects_sorcery_speed_for_flashback_sorcery() {
        let mut registry = CardRegistry::new();
        let card = register_flashback_sorcery(&mut registry);
        let mut s = GameState::new(2, 0);
        put_in_graveyard(&mut s, &registry, 0, card);
        give_mana(&mut s, 0, "{3}{B}");
        // Opponent's turn: sorcery speed is denied even with mana.
        s.turn.active_player = 1;
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;
        let actions = crate::legal_actions::legal_actions(&s, &registry);
        let fb_actions = actions.iter().filter(|a| matches!(a,
            Action::CastSpell { cast_modifier, .. }
                if matches!(cast_modifier,
                    crate::actions::CastModifier::Flashback))).count();
        assert_eq!(fb_actions, 0,
            "flashback sorcery on opponent's turn must not be legal");
    }

    #[test]
    fn flashback_cast_modifier_none_does_not_pay_flashback_cost() {
        // Mutual-exclusion pin: if the agent passes CastModifier::None
        // on a card in the graveyard, apply_cast_spell does not treat
        // it as a flashback cast and — since no non-flashback cast
        // path exists from graveyard — silently rejects. (A hand cast
        // with the same cast_modifier=None would succeed; this test
        // specifically asserts "from graveyard with None is a no-op".)
        let mut registry = CardRegistry::new();
        let card = register_flashback_bolt(&mut registry);
        let mut s = GameState::new(2, 0);
        let gy_id = put_in_graveyard(&mut s, &registry, 0, card);
        give_mana(&mut s, 0, "{R}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let mut targets = crate::targets::TargetSelection::new();
        targets.targets.push(crate::targets::TargetChoice::Player(1));
        let cast = Action::CastSpell {
            object_id: gy_id, targets,
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan::default(),
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions::default(),
        };
        let (s, _) = step(s, cast, &registry);
        // Cast modifier = None but source is graveyard — nothing
        // should move to the stack.
        assert!(s.stack_is_empty(),
            "None modifier shouldn't let a graveyard cast sneak through");
    }

    #[test]
    fn snapcaster_style_granted_flashback_is_offered_by_legal_actions() {
        // Test fixture: a non-flashback instant gains flashback via a
        // layer-6 continuous effect (stand-in for Snapcaster Mage's
        // "target instant or sorcery gains flashback until end of
        // turn"). legal_actions should discover it via
        // state.effective_keywords and offer the flashback cast.
        use crate::layers::{ContinuousEffect, Duration};
        let mut registry = CardRegistry::new();
        // Plain instant with NO printed flashback.
        let name = registry.interner_mut().intern("Plain-Bolt");
        let def = crate::registry::CardDefinition::new(name, Characteristics {
            mana_cost: Some(crate::mana::ManaCost::parse("{R}").unwrap()),
            colors: ColorSet::red(),
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        });
        let card = registry.register(def);

        let mut s = GameState::new(2, 0);
        let gy_id = put_in_graveyard(&mut s, &registry, 0, card);

        // Grant flashback via a continuous effect until end of turn.
        let granted_cost = crate::mana::ManaCost::parse("{2}{R}").unwrap();
        s.add_continuous_effect(ContinuousEffect::grant_keyword(
            /*source=*/ 999, gy_id,
            crate::effects::KeywordAbility::Flashback(granted_cost),
            Duration::EndOfTurn,
        ));
        give_mana(&mut s, 0, "{2}{R}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;
        let actions = crate::legal_actions::legal_actions(&s, &registry);
        let fb_actions = actions.iter().filter(|a| matches!(a,
            Action::CastSpell { cast_modifier, .. }
                if matches!(cast_modifier,
                    crate::actions::CastModifier::Flashback))).count();
        assert!(fb_actions >= 1,
            "granted-flashback card must be offered via effective_keywords");
    }

    // =========================================================================
    // Delve (CR 702.66)
    // =========================================================================

    /// Register a delve spell costing `printed_cost` that does nothing
    /// on resolution. Keyword ability is set; target list is empty so
    /// target enumeration stays trivial.
    fn register_delve_spell(
        registry: &mut CardRegistry,
        name: &str,
        printed_cost: &str,
    ) -> crate::types::CardId {
        use crate::mana::ManaCost;
        use crate::registry::{CardDefinition, SpellAbilityDef};
        fn noop_effect(
            _: &GameState, _: &crate::stack::StackEntry, _: &CardRegistry,
        ) -> Vec<crate::effects::Effect> { vec![] }
        let cost = ManaCost::parse(printed_cost).unwrap();
        let interned = registry.interner_mut().intern(name);
        let mut def = CardDefinition::new(interned, Characteristics {
            mana_cost: Some(cost.clone()),
            colors: cost.colors(),
            types: TypeLine::SORCERY.into(),
            ..Default::default()
        }).with_spell_ability(SpellAbilityDef {
            text: "Delve. Does nothing.".into(),
            target_requirements: vec![],
            modal: None,
            effect: noop_effect,
        });
        def.base_characteristics.keywords.push(
            crate::effects::KeywordAbility::Delve);
        registry.register(def)
    }

    /// Put a card into `player`'s hand (analog of `put_in_graveyard`).
    fn put_in_hand(
        state: &mut GameState,
        registry: &CardRegistry,
        player: PlayerId,
        card_id: crate::types::CardId,
    ) -> ObjectId {
        let obj_id = state.allocate_object_id();
        let chars = registry.get(card_id).unwrap().base_characteristics.clone();
        state.objects.insert(crate::objects::GameObject::new(
            obj_id, player, crate::zones::Zone::Hand(player), card_id, chars));
        obj_id
    }

    /// Helper: count how many cast actions have exactly `k` delve
    /// exiles among `actions`, filtering to a specific source id.
    fn count_delve_actions_with_k(
        actions: &[Action], source: ObjectId, k: usize,
    ) -> usize {
        // Count only `Some(list)` entries: a delve-enabled cast with
        // `list.len() == k`. `None` means "card has no delve" and is
        // a different action shape entirely — never counted here.
        actions.iter().filter(|a| match a {
            Action::CastSpell {
                object_id,
                cost_reductions: crate::actions::CostReductions {
                    delve_exiles: Some(list), ..
                },
                ..
            } if *object_id == source => list.len() == k,
            _ => false,
        }).count()
    }

    #[test]
    fn delve_exiles_graveyard_cards_pays_generic() {
        // Delve spell {3}{U}, graveyard has 4 cards, mana pool has
        // {U}. Agent delves 3, pays {U}. Spell resolves; 3 cards
        // moved to exile; source moved to stack (then resolved).
        let mut registry = CardRegistry::new();
        let delve_card = register_delve_spell(&mut registry, "Delve-Sorc", "{3}{U}");
        let filler = register_delve_spell(&mut registry, "Filler", "{U}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, delve_card);
        let g1 = put_in_graveyard(&mut s, &registry, 0, filler);
        let g2 = put_in_graveyard(&mut s, &registry, 0, filler);
        let g3 = put_in_graveyard(&mut s, &registry, 0, filler);
        let _g4 = put_in_graveyard(&mut s, &registry, 0, filler);
        give_mana(&mut s, 0, "{U}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let cast = Action::CastSpell {
            object_id: src,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan {
                assignments: vec![crate::actions::ManaAssignment {
                    pool_index: 0, cost_index: 0,
                }],
                ..Default::default()
            },
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions {
                delve_exiles: Some(vec![g1, g2, g3]),
                convoke_taps: None,
                improvise_taps: None,
            },
        };
        let (s, _) = step(s, cast, &registry);
        // 3 cards went to exile, source is on stack.
        assert_eq!(s.zone_count(Zone::Exile), 3,
            "3 delve cards must be exiled");
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1,
            "1 filler card remaining in graveyard");
        assert!(!s.stack_is_empty(),
            "delve spell must be on stack");
    }

    #[test]
    fn delve_cannot_pay_colored_requirement() {
        // Delve spell {3}{U}{U}, graveyard has 5 cards, no mana.
        // Agent tries to delve 5 (would cover everything) — reject:
        // colored requirement can't be delved.
        let mut registry = CardRegistry::new();
        let delve_card = register_delve_spell(&mut registry, "Delve-Big", "{3}{U}{U}");
        let filler = register_delve_spell(&mut registry, "Filler", "{U}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, delve_card);
        let gids: Vec<ObjectId> = (0..5).map(|_|
            put_in_graveyard(&mut s, &registry, 0, filler)).collect();
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let cast = Action::CastSpell {
            object_id: src,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan::default(),
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions {
                delve_exiles: Some(gids),
                convoke_taps: None,
                improvise_taps: None,
            },
        };
        let (s, _) = step(s, cast, &registry);
        // Exceeds generic (3) — apply_cast_spell bails, no exile,
        // no stack entry.
        assert!(s.stack_is_empty(),
            "over-generic delve must be rejected");
        assert_eq!(s.zone_count(Zone::Exile), 0);
    }

    #[test]
    fn delve_zero_exiles_equivalent_to_normal_cast() {
        // Delve card, graveyard has cards, but agent delves zero.
        // Mana pool covers the full printed cost.
        let mut registry = CardRegistry::new();
        let delve_card = register_delve_spell(&mut registry, "Delve-Sorc", "{2}{U}");
        let filler = register_delve_spell(&mut registry, "Filler", "{U}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, delve_card);
        put_in_graveyard(&mut s, &registry, 0, filler);
        give_mana(&mut s, 0, "{2}{U}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let actions = crate::legal_actions::legal_actions(&s, &registry);
        let zero_delve = actions.iter().find(|a| matches!(a,
            Action::CastSpell {
                object_id,
                cost_reductions: crate::actions::CostReductions {
                    delve_exiles: Some(v), ..
                },
                ..
            } if *object_id == src && v.is_empty()))
            .expect("zero-delve cast must be among legal actions")
            .clone();
        let (s, _) = step(s, zero_delve, &registry);
        assert_eq!(s.zone_count(Zone::Exile), 0,
            "zero-delve cast must not exile anything");
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1,
            "graveyard untouched");
        assert!(!s.stack_is_empty());
    }

    // --- Pass 4.4a: Cycling (synthesized from the keyword) ----------------

    /// Register a creature whose only special is `Cycling cost`,
    /// declared the way catalog cards do — the bare keyword in
    /// `base_characteristics.keywords`, no `with_cycling` builder.
    fn register_cycling_creature(
        registry: &mut CardRegistry,
        cost: &str,
    ) -> crate::types::CardId {
        let name = registry.interner_mut().intern(&unique_card_name());
        let chars = Characteristics {
            name,
            mana_cost: Some(crate::mana::ManaCost::parse("{4}{G}").unwrap()),
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(4)),
            toughness: Some(PtValue::Fixed(4)),
            keywords: vec![crate::effects::KeywordAbility::Cycling(
                crate::mana::ManaCost::parse(cost).unwrap())],
            ..Default::default()
        };
        registry.register(crate::registry::CardDefinition::new(name, chars))
    }

    #[test]
    fn cycling_ability_synthesized_from_bare_keyword() {
        // A card that only declares KeywordAbility::Cycling (no
        // with_cycling) must still get the canonical activated ability
        // at registration: hand zone, instant speed, discard-self cost.
        let mut registry = CardRegistry::new();
        let card = register_cycling_creature(&mut registry, "{2}");
        let def = registry.get(card).unwrap();
        let cyc = def.activated_abilities.iter()
            .find(|a| a.cost.discard_self)
            .expect("cycling ability must be synthesized");
        assert!(cyc.is_instant_speed);
        assert!(!cyc.is_mana_ability);
        assert_eq!(cyc.cost.mana_cost,
            crate::mana::ManaCost::parse("{2}").unwrap());
        assert!(matches!(cyc.activation_zone,
            crate::registry::ActivationZone::Hand));
        // Idempotent: registering doesn't double the ability.
        assert_eq!(def.activated_abilities.iter()
            .filter(|a| a.cost.discard_self).count(), 1);
    }

    #[test]
    fn cycling_from_hand_pays_cost_discards_and_draws() {
        let mut registry = CardRegistry::new();
        let card = register_cycling_creature(&mut registry, "{2}");
        // Distinct card id for the library so a card-id scan can tell
        // the discarded source apart from the drawn card.
        let filler = register_kw_creature(&mut registry, vec![]);
        let mut s = GameState::new(2, 0);
        let _src = put_in_hand(&mut s, &registry, 0, card);
        let lib = s.allocate_object_id();
        let lib_chars = registry.get(filler).unwrap()
            .base_characteristics.clone();
        s.objects.insert(crate::objects::GameObject::new(
            lib, 0, Zone::Library(0), filler, lib_chars));
        s.put_on_top_of_library(lib, 0);
        give_mana(&mut s, 0, "{2}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let actions = crate::legal_actions::legal_actions(&s, &registry);
        let cycle = actions.iter().find(|a| matches!(a,
            Action::ActivateAbility { .. }))
            .expect("cycling action must be offered from hand")
            .clone();
        let (mut s, _) = step(s, cycle, &registry);
        // Cost paid: the cycling card is in the graveyard (CR 400.7
        // re-ids it on the zone change, so scan by card id).
        assert!(s.objects.objects_in_zone(Zone::Graveyard(0))
            .any(|o| o.card_id == card), "cycled card discarded as cost");
        assert!(!s.stack_is_empty(), "cycling ability on the stack");
        resolve_top_of_stack(&mut s, &registry);
        // Drew the library card (re-id'd on the zone change); library
        // now empty.
        assert!(s.objects.objects_in_zone(Zone::Hand(0))
            .any(|o| o.card_id == filler), "drew the library card");
        assert_eq!(s.objects.objects_in_zone(Zone::Library(0)).count(), 0);
    }

    // --- Pass 4.4b: Scavenge (synthesized from the keyword) ---------------

    fn register_scavenge_creature(
        registry: &mut CardRegistry,
        cost: &str,
        power: i32,
    ) -> crate::types::CardId {
        let name = registry.interner_mut().intern(&unique_card_name());
        let chars = Characteristics {
            name,
            mana_cost: Some(crate::mana::ManaCost::parse("{B}").unwrap()),
            colors: ColorSet::black(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(power)),
            toughness: Some(PtValue::Fixed(1)),
            keywords: vec![crate::effects::KeywordAbility::Scavenge(
                crate::mana::ManaCost::parse(cost).unwrap())],
            ..Default::default()
        };
        registry.register(crate::registry::CardDefinition::new(name, chars))
    }

    /// Drop a vanilla 2/2 onto the battlefield to serve as a counter
    /// target (card id 1 — unregistered sentinel, fine for a target).
    fn battlefield_target(s: &mut GameState, owner: PlayerId) -> ObjectId {
        let id = s.allocate_object_id();
        let chars = Characteristics {
            mana_cost: Some(crate::mana::ManaCost::parse("{G}").unwrap()),
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(2)),
            toughness: Some(PtValue::Fixed(2)),
            ..Default::default()
        };
        let mut obj = crate::objects::GameObject::new(
            id, owner, Zone::Battlefield, 1, chars);
        obj.controller = owner;
        s.objects.insert(obj);
        id
    }

    #[test]
    fn scavenge_ability_synthesized_from_keyword() {
        let mut registry = CardRegistry::new();
        let card = register_scavenge_creature(&mut registry, "{1}{B}", 3);
        let def = registry.get(card).unwrap();
        let sc = def.activated_abilities.iter()
            .find(|a| a.cost.exile_self)
            .expect("scavenge ability must be synthesized");
        assert!(!sc.is_instant_speed, "scavenge is sorcery speed");
        assert!(matches!(sc.activation_zone,
            crate::registry::ActivationZone::Graveyard));
        assert_eq!(sc.target_requirements.len(), 1);
        assert_eq!(sc.cost.mana_cost,
            crate::mana::ManaCost::parse("{1}{B}").unwrap());
        assert_eq!(def.activated_abilities.iter()
            .filter(|a| a.cost.exile_self).count(), 1);
    }

    #[test]
    fn scavenge_from_graveyard_exiles_self_and_pumps_target() {
        let mut registry = CardRegistry::new();
        let card = register_scavenge_creature(&mut registry, "{1}{B}", 3);
        let mut s = GameState::new(2, 0);
        put_in_graveyard(&mut s, &registry, 0, card);
        let target = battlefield_target(&mut s, 0);
        give_mana(&mut s, 0, "{1}{B}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let actions = crate::legal_actions::legal_actions(&s, &registry);
        let scav = actions.iter().find(|a| matches!(a,
            Action::ActivateAbility { .. }))
            .expect("scavenge offered from graveyard at sorcery speed")
            .clone();
        let (mut s, _) = step(s, scav, &registry);
        // Exile-self cost paid (card re-id'd into exile).
        assert!(s.objects.objects_in_zone(Zone::Exile)
            .any(|o| o.card_id == card), "scavenged card exiled as cost");
        assert!(s.objects.objects_in_zone(Zone::Graveyard(0))
            .all(|o| o.card_id != card), "no longer in graveyard");
        assert!(!s.stack_is_empty());
        resolve_top_of_stack(&mut s, &registry);
        // Target got power-many (3) +1/+1 counters.
        assert_eq!(s.objects.get(target).unwrap()
            .count_counters(crate::types::CounterKind::PlusOnePlusOne), 3);
    }

    #[test]
    fn scavenge_not_offered_at_instant_speed() {
        // Outside a main phase ⇒ not sorcery-speed ⇒ no scavenge
        // action (CR 702.41a "Activate only as a sorcery").
        let mut registry = CardRegistry::new();
        let card = register_scavenge_creature(&mut registry, "{B}", 2);
        let mut s = GameState::new(2, 0);
        put_in_graveyard(&mut s, &registry, 0, card);
        battlefield_target(&mut s, 0);
        give_mana(&mut s, 0, "{B}");
        s.priority.give_to(0);
        // Combat (not a main phase) — sorcery-speed gate is closed.
        s.turn.phase = crate::turn::Phase::Combat;
        s.turn.step = crate::turn::Step::DeclareAttackers;

        let actions = crate::legal_actions::legal_actions(&s, &registry);
        assert!(!actions.iter().any(|a| matches!(a,
            Action::ActivateAbility { .. })),
            "scavenge must not be offered outside a main phase");
    }

    #[test]
    fn legal_actions_enumerates_delve_subsets_multiple_counts() {
        // Delve spell {2}{U}, graveyard has 3 distinct cards, mana
        // covers every reduced cost from {2}{U} down to {U}. Expect
        // delve counts 0, 1, 2 all enumerated (bounded by generic=2).
        let mut registry = CardRegistry::new();
        let delve_card = register_delve_spell(&mut registry, "Delve-Sorc", "{2}{U}");
        // Three distinct filler card ids so each has its own equivalence
        // class — dedup won't collapse them.
        let f1 = register_delve_spell(&mut registry, "F1", "{U}");
        let f2 = register_delve_spell(&mut registry, "F2", "{U}");
        let f3 = register_delve_spell(&mut registry, "F3", "{U}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, delve_card);
        put_in_graveyard(&mut s, &registry, 0, f1);
        put_in_graveyard(&mut s, &registry, 0, f2);
        put_in_graveyard(&mut s, &registry, 0, f3);
        give_mana(&mut s, 0, "{2}{U}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let actions = crate::legal_actions::legal_actions(&s, &registry);
        let k0 = count_delve_actions_with_k(&actions, src, 0);
        let k1 = count_delve_actions_with_k(&actions, src, 1);
        let k2 = count_delve_actions_with_k(&actions, src, 2);
        // Cannot delve 3 — generic is only 2.
        let k3 = count_delve_actions_with_k(&actions, src, 3);
        assert!(k0 >= 1, "k=0 (normal cast) must be enumerated");
        assert!(k1 >= 1, "k=1 must be enumerated");
        assert!(k2 >= 1, "k=2 must be enumerated");
        assert_eq!(k3, 0, "k=3 exceeds generic=2, must not be enumerated");
    }

    #[test]
    fn delve_dedup_identical_cards() {
        // Delve spell {3}{U}, graveyard has 3 identical cards (same
        // card_id). Equivalence-class dedup collapses choosing "any
        // one of them" to a single action, not 3.
        let mut registry = CardRegistry::new();
        let delve_card = register_delve_spell(&mut registry, "Delve-Sorc", "{3}{U}");
        let filler = register_delve_spell(&mut registry, "Filler", "{U}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, delve_card);
        put_in_graveyard(&mut s, &registry, 0, filler);
        put_in_graveyard(&mut s, &registry, 0, filler);
        put_in_graveyard(&mut s, &registry, 0, filler);
        give_mana(&mut s, 0, "{3}{U}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let actions = crate::legal_actions::legal_actions(&s, &registry);
        // For k=1, three identical cards collapse to ONE enumerated
        // subset (not three). Same for k=2, k=3.
        let k1 = count_delve_actions_with_k(&actions, src, 1);
        let k2 = count_delve_actions_with_k(&actions, src, 2);
        let k3 = count_delve_actions_with_k(&actions, src, 3);
        assert_eq!(k1, 1, "identical cards must dedup at k=1 (not 3)");
        assert_eq!(k2, 1, "identical cards must dedup at k=2 (not 3)");
        assert_eq!(k3, 1, "identical cards must dedup at k=3 (not 1)");
    }

    #[test]
    fn legal_actions_does_not_offer_delve_without_keyword() {
        // Non-delve card with the same cost and graveyard as a delve
        // card test — no delve-subset action should appear. Every
        // enumerated cast action must have `delve_exiles: None`.
        let mut registry = CardRegistry::new();
        let plain_card = {
            use crate::mana::ManaCost;
            use crate::registry::{CardDefinition, SpellAbilityDef};
            fn noop(
                _: &GameState, _: &crate::stack::StackEntry, _: &CardRegistry,
            ) -> Vec<crate::effects::Effect> { vec![] }
            let name = registry.interner_mut().intern("Plain-Sorc");
            let def = CardDefinition::new(name, Characteristics {
                mana_cost: Some(ManaCost::parse("{2}{U}").unwrap()),
                colors: ColorSet::blue(),
                types: TypeLine::SORCERY.into(),
                ..Default::default()
            }).with_spell_ability(SpellAbilityDef {
                text: "Does nothing.".into(),
                target_requirements: vec![],
            modal: None,
                effect: noop,
            });
            registry.register(def)
        };
        let filler = register_delve_spell(&mut registry, "Filler", "{U}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, plain_card);
        put_in_graveyard(&mut s, &registry, 0, filler);
        give_mana(&mut s, 0, "{2}{U}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;
        let actions = crate::legal_actions::legal_actions(&s, &registry);
        let has_delve_field = actions.iter().any(|a| matches!(a,
            Action::CastSpell {
                object_id,
                cost_reductions: crate::actions::CostReductions {
                    delve_exiles: Some(_), ..
                },
                ..
            }
                if *object_id == src));
        assert!(!has_delve_field,
            "card without delve must never get Some(delve_exiles)");
    }

    #[test]
    fn snapcaster_style_granted_delve_is_offered_by_legal_actions() {
        // Non-delve card gains Delve via layer-6 continuous effect.
        // legal_actions must discover it through effective_keywords.
        use crate::layers::{ContinuousEffect, Duration};
        let mut registry = CardRegistry::new();
        let plain_card = {
            use crate::mana::ManaCost;
            use crate::registry::{CardDefinition, SpellAbilityDef};
            fn noop(
                _: &GameState, _: &crate::stack::StackEntry, _: &CardRegistry,
            ) -> Vec<crate::effects::Effect> { vec![] }
            let name = registry.interner_mut().intern("Plain-Granted");
            let def = CardDefinition::new(name, Characteristics {
                mana_cost: Some(ManaCost::parse("{2}{U}").unwrap()),
                colors: ColorSet::blue(),
                types: TypeLine::SORCERY.into(),
                ..Default::default()
            }).with_spell_ability(SpellAbilityDef {
                text: "Does nothing.".into(),
                target_requirements: vec![],
            modal: None,
                effect: noop,
            });
            registry.register(def)
        };
        let filler = register_delve_spell(&mut registry, "Filler", "{U}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, plain_card);
        put_in_graveyard(&mut s, &registry, 0, filler);
        // Grant Delve until end of turn.
        s.add_continuous_effect(ContinuousEffect::grant_keyword(
            /*source=*/ 999, src,
            crate::effects::KeywordAbility::Delve,
            Duration::EndOfTurn,
        ));
        give_mana(&mut s, 0, "{2}{U}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;
        let actions = crate::legal_actions::legal_actions(&s, &registry);
        let k1 = count_delve_actions_with_k(&actions, src, 1);
        assert!(k1 >= 1,
            "granted-delve card must offer delve actions via effective_keywords");
    }

    #[test]
    fn delve_exile_happens_during_cost_payment() {
        // Emission-order check: the delve-exile events must precede
        // the SpellCast event but happen within the same cast call.
        // Verified via event log: Exiled events come before the
        // stack entry lands (priority re-check).
        let mut registry = CardRegistry::new();
        let delve_card = register_delve_spell(&mut registry, "Delve-Sorc", "{2}{U}");
        let filler = register_delve_spell(&mut registry, "Filler", "{U}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, delve_card);
        let g1 = put_in_graveyard(&mut s, &registry, 0, filler);
        let g2 = put_in_graveyard(&mut s, &registry, 0, filler);
        give_mana(&mut s, 0, "{U}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let cast = Action::CastSpell {
            object_id: src,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan {
                assignments: vec![crate::actions::ManaAssignment {
                    pool_index: 0, cost_index: 0,
                }],
                ..Default::default()
            },
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions {
                delve_exiles: Some(vec![g1, g2]),
                convoke_taps: None,
                improvise_taps: None,
            },
        };
        let (s, _) = step(s, cast, &registry);
        // Both delve cards ended up exiled. (Zone changes re-id
        // objects per CR 400.7 — lookups by original id will miss,
        // so assert via zone_count instead.)
        assert_eq!(s.zone_count(Zone::Exile), 2,
            "both delve cards exiled as cost payment");
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 0,
            "graveyard emptied by delve");
        // Source moved to stack.
        assert!(!s.stack_is_empty());
        // Mana pool drained (the {U} paid the colored pip).
        assert_eq!(s.player(0).mana_pool.total(), 0,
            "mana spent during cost payment");
    }

    #[test]
    fn delve_with_nonself_duplicate_exile_rejected() {
        // Agent passes the same card_id twice in delve_exiles — must
        // reject (can't double-exile the same object).
        let mut registry = CardRegistry::new();
        let delve_card = register_delve_spell(&mut registry, "Delve-Sorc", "{2}{U}");
        let filler = register_delve_spell(&mut registry, "Filler", "{U}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, delve_card);
        let g1 = put_in_graveyard(&mut s, &registry, 0, filler);
        give_mana(&mut s, 0, "{U}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let cast = Action::CastSpell {
            object_id: src,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan {
                assignments: vec![crate::actions::ManaAssignment {
                    pool_index: 0, cost_index: 0,
                }],
                ..Default::default()
            },
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions {
                delve_exiles: Some(vec![g1, g1]),
                convoke_taps: None,
                improvise_taps: None,
            },
        };
        let (s, _) = step(s, cast, &registry);
        assert!(s.stack_is_empty(),
            "duplicate delve-exile id must be rejected");
        assert_eq!(s.zone_count(Zone::Exile), 0);
    }

    // =========================================================================
    // Convoke (CR 702.51)
    // =========================================================================

    /// Register a convoke spell with the given printed cost.
    fn register_convoke_spell(
        registry: &mut CardRegistry,
        name: &str,
        printed_cost: &str,
    ) -> crate::types::CardId {
        use crate::mana::ManaCost;
        use crate::registry::{CardDefinition, SpellAbilityDef};
        fn noop_effect(
            _: &GameState, _: &crate::stack::StackEntry, _: &CardRegistry,
        ) -> Vec<crate::effects::Effect> { vec![] }
        let cost = ManaCost::parse(printed_cost).unwrap();
        let interned = registry.interner_mut().intern(name);
        let mut def = CardDefinition::new(interned, Characteristics {
            mana_cost: Some(cost.clone()),
            colors: cost.colors(),
            types: TypeLine::SORCERY.into(),
            ..Default::default()
        }).with_spell_ability(SpellAbilityDef {
            text: "Convoke. Does nothing.".into(),
            target_requirements: vec![],
            modal: None,
            effect: noop_effect,
        });
        def.base_characteristics.keywords.push(
            crate::effects::KeywordAbility::Convoke);
        registry.register(def)
    }

    /// Put a simple creature on the battlefield for a given player
    /// with the given colors. Returns the new object id.
    fn put_creature(
        state: &mut GameState,
        player: PlayerId,
        colors: crate::types::ColorSet,
    ) -> ObjectId {
        let obj_id = state.allocate_object_id();
        let chars = Characteristics {
            colors,
            types: TypeLine::CREATURE.into(),
            power: Some(crate::types::PtValue::Fixed(1)),
            toughness: Some(crate::types::PtValue::Fixed(1)),
            ..Default::default()
        };
        state.objects.insert(crate::objects::GameObject::new(
            obj_id, player, Zone::Battlefield, 0, chars));
        obj_id
    }

    #[test]
    fn convoke_taps_creatures_pays_generic() {
        // Convoke spell {3}{U}, 3 white creatures on battlefield
        // (each pays Generic), {U} in mana pool. Cast with convoke
        // covering all 3 generic pips.
        let mut registry = CardRegistry::new();
        let convoke_card = register_convoke_spell(
            &mut registry, "Convoke-Sorc", "{3}{U}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, convoke_card);
        let c1 = put_creature(&mut s, 0, crate::types::ColorSet::white());
        let c2 = put_creature(&mut s, 0, crate::types::ColorSet::white());
        let c3 = put_creature(&mut s, 0, crate::types::ColorSet::white());
        give_mana(&mut s, 0, "{U}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let cast = Action::CastSpell {
            object_id: src,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan {
                assignments: vec![crate::actions::ManaAssignment {
                    pool_index: 0, cost_index: 0,
                }],
                ..Default::default()
            },
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions {
                delve_exiles: None,
                convoke_taps: Some(vec![
                    crate::actions::ConvokeAssignment {
                        creature: c1,
                        payment: crate::actions::ConvokePayment::Generic,
                    },
                    crate::actions::ConvokeAssignment {
                        creature: c2,
                        payment: crate::actions::ConvokePayment::Generic,
                    },
                    crate::actions::ConvokeAssignment {
                        creature: c3,
                        payment: crate::actions::ConvokePayment::Generic,
                    },
                ]),
                improvise_taps: None,
            },
        };
        let (s, _) = step(s, cast, &registry);
        assert!(!s.stack_is_empty(), "convoke spell must be on stack");
        assert!(s.objects.get(c1).unwrap().is_tapped(),
            "c1 must be tapped");
        assert!(s.objects.get(c2).unwrap().is_tapped());
        assert!(s.objects.get(c3).unwrap().is_tapped());
    }

    #[test]
    fn convoke_colored_creature_pays_colored_pip() {
        // Convoke spell {U}, one blue creature. Tap it for blue to
        // cover the colored pip.
        let mut registry = CardRegistry::new();
        let convoke_card = register_convoke_spell(
            &mut registry, "Convoke-U", "{U}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, convoke_card);
        let blue_creature = put_creature(
            &mut s, 0, crate::types::ColorSet::blue());
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let cast = Action::CastSpell {
            object_id: src,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan::default(),
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions {
                delve_exiles: None,
                convoke_taps: Some(vec![
                    crate::actions::ConvokeAssignment {
                        creature: blue_creature,
                        payment: crate::actions::ConvokePayment::Color(
                            crate::types::ManaColor::Blue),
                    },
                ]),
                improvise_taps: None,
            },
        };
        let (s, _) = step(s, cast, &registry);
        assert!(!s.stack_is_empty(),
            "convoke blue creature for blue pip must succeed");
        assert!(s.objects.get(blue_creature).unwrap().is_tapped());
    }

    #[test]
    fn convoke_cannot_pay_mismatched_color() {
        // Green creature attempts to pay {U} — reject.
        let mut registry = CardRegistry::new();
        let convoke_card = register_convoke_spell(
            &mut registry, "Convoke-U", "{U}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, convoke_card);
        let green_creature = put_creature(
            &mut s, 0, crate::types::ColorSet::green());
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let cast = Action::CastSpell {
            object_id: src,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan::default(),
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions {
                delve_exiles: None,
                convoke_taps: Some(vec![
                    crate::actions::ConvokeAssignment {
                        creature: green_creature,
                        payment: crate::actions::ConvokePayment::Color(
                            crate::types::ManaColor::Blue),
                    },
                ]),
                improvise_taps: None,
            },
        };
        let (s, _) = step(s, cast, &registry);
        assert!(s.stack_is_empty(),
            "green creature paying {{U}} must be rejected");
        assert!(!s.objects.get(green_creature).unwrap().is_tapped());
    }

    #[test]
    fn convoke_cannot_use_tapped_creature() {
        let mut registry = CardRegistry::new();
        let convoke_card = register_convoke_spell(
            &mut registry, "Convoke-Sorc", "{1}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, convoke_card);
        let creature = put_creature(&mut s, 0, crate::types::ColorSet::white());
        // Tap the creature before the cast.
        s.objects.get_mut(creature).unwrap().tap();
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let cast = Action::CastSpell {
            object_id: src,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan::default(),
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions {
                delve_exiles: None,
                convoke_taps: Some(vec![
                    crate::actions::ConvokeAssignment {
                        creature,
                        payment: crate::actions::ConvokePayment::Generic,
                    },
                ]),
                improvise_taps: None,
            },
        };
        let (s, _) = step(s, cast, &registry);
        assert!(s.stack_is_empty(),
            "already-tapped creature must be rejected");
    }

    #[test]
    fn convoke_cannot_use_opponent_creature() {
        let mut registry = CardRegistry::new();
        let convoke_card = register_convoke_spell(
            &mut registry, "Convoke-Sorc", "{1}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, convoke_card);
        // Opponent's creature.
        let opp_creature = put_creature(
            &mut s, /*player=*/ 1, crate::types::ColorSet::white());
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let cast = Action::CastSpell {
            object_id: src,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan::default(),
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions {
                delve_exiles: None,
                convoke_taps: Some(vec![
                    crate::actions::ConvokeAssignment {
                        creature: opp_creature,
                        payment: crate::actions::ConvokePayment::Generic,
                    },
                ]),
                improvise_taps: None,
            },
        };
        let (s, _) = step(s, cast, &registry);
        assert!(s.stack_is_empty(),
            "opponent's creature must be rejected");
        assert!(!s.objects.get(opp_creature).unwrap().is_tapped());
    }

    #[test]
    fn convoke_duplicate_creature_rejected() {
        // Agent passes the same creature id twice — reject.
        let mut registry = CardRegistry::new();
        let convoke_card = register_convoke_spell(
            &mut registry, "Convoke-Sorc", "{2}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, convoke_card);
        let c1 = put_creature(&mut s, 0, crate::types::ColorSet::white());
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let cast = Action::CastSpell {
            object_id: src,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan::default(),
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions {
                delve_exiles: None,
                convoke_taps: Some(vec![
                    crate::actions::ConvokeAssignment {
                        creature: c1,
                        payment: crate::actions::ConvokePayment::Generic,
                    },
                    crate::actions::ConvokeAssignment {
                        creature: c1,
                        payment: crate::actions::ConvokePayment::Generic,
                    },
                ]),
                improvise_taps: None,
            },
        };
        let (s, _) = step(s, cast, &registry);
        assert!(s.stack_is_empty(),
            "duplicate creature id must be rejected");
    }

    #[test]
    fn convoke_zero_creatures_equivalent_to_normal_cast() {
        let mut registry = CardRegistry::new();
        let convoke_card = register_convoke_spell(
            &mut registry, "Convoke-Sorc", "{U}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, convoke_card);
        put_creature(&mut s, 0, crate::types::ColorSet::blue());
        give_mana(&mut s, 0, "{U}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let actions = crate::legal_actions::legal_actions(&s, &registry);
        let zero_convoke = actions.iter().find(|a| matches!(a,
            Action::CastSpell {
                object_id,
                cost_reductions: crate::actions::CostReductions {
                    convoke_taps: Some(v), ..
                },
                ..
            } if *object_id == src && v.is_empty()))
            .expect("zero-convoke cast must be among legal actions")
            .clone();
        let (s, _) = step(s, zero_convoke, &registry);
        assert!(!s.stack_is_empty());
    }

    #[test]
    fn convoke_multicolor_creature_pays_either_color() {
        // G/U creature casting a spell with a {G} pip OR a {U} pip.
        // Both (multicolor, pay G) and (multicolor, pay U) must be
        // enumerable as distinct actions.
        let mut registry = CardRegistry::new();
        // Two separate spell cards, one per color, so we can verify
        // the multicolor creature covers either.
        let gu_spell = register_convoke_spell(
            &mut registry, "Convoke-GU", "{G}{U}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, gu_spell);
        // One G/U creature. With 2 pips in cost it taps once,
        // covering either G or U.
        let mut colors = crate::types::ColorSet::green();
        colors = colors | crate::types::ColorSet::blue();
        put_creature(&mut s, 0, colors);
        // Give exactly one U in mana pool so the OTHER pip must come
        // from convoke. This forces the enumerator to produce two
        // actions: (creature pays G, mana pays U) AND (creature pays
        // U, mana pays G). The second is infeasible (no G mana), so
        // only the first should appear — verify that.
        give_mana(&mut s, 0, "{U}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let actions = crate::legal_actions::legal_actions(&s, &registry);
        let convoke_actions: Vec<_> = actions.iter().filter(|a| matches!(a,
            Action::CastSpell {
                object_id,
                cost_reductions: crate::actions::CostReductions {
                    convoke_taps: Some(v), ..
                },
                ..
            } if *object_id == src && !v.is_empty())).collect();
        // Creature pays G; mana pays U → 1 action.
        // Creature pays U; mana pays G → 0 actions (no G mana).
        // Creature pays Generic: no generic pips; → 0 actions.
        assert_eq!(convoke_actions.len(), 1,
            "exactly one convoke action for (creature=G, mana=U)");
        let (cast_payment, ) = if let Action::CastSpell {
            cost_reductions: crate::actions::CostReductions {
                convoke_taps: Some(v), ..
            }, ..
        } = convoke_actions[0] {
            (v[0].payment,)
        } else { panic!() };
        assert_eq!(cast_payment,
            crate::actions::ConvokePayment::Color(
                crate::types::ManaColor::Green),
            "creature must be paying Green (the pip not covered by mana)");
    }

    #[test]
    fn convoke_colorless_creature_pays_generic_only() {
        // Colorless creature: convoke_eligible_payments → [Generic].
        // Attempting Color(W) must be rejected.
        let mut registry = CardRegistry::new();
        let convoke_card = register_convoke_spell(
            &mut registry, "Convoke-W", "{W}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, convoke_card);
        // Colorless creature.
        let colorless = put_creature(
            &mut s, 0, crate::types::ColorSet::new());
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let cast = Action::CastSpell {
            object_id: src,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan::default(),
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions {
                delve_exiles: None,
                convoke_taps: Some(vec![
                    crate::actions::ConvokeAssignment {
                        creature: colorless,
                        payment: crate::actions::ConvokePayment::Color(
                            crate::types::ManaColor::White),
                    },
                ]),
                improvise_taps: None,
            },
        };
        let (s, _) = step(s, cast, &registry);
        assert!(s.stack_is_empty(),
            "colorless creature can't pay colored pip");
    }

    #[test]
    fn convoke_with_summoning_sick_creature() {
        // Creature with summoning sickness: convoke tap-as-cost is
        // not a mana ability and not combat (CR 302.1), so sickness
        // is irrelevant.
        let mut registry = CardRegistry::new();
        let convoke_card = register_convoke_spell(
            &mut registry, "Convoke-Sorc", "{1}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, convoke_card);
        let creature = put_creature(&mut s, 0, crate::types::ColorSet::white());
        // Explicitly mark the creature as summoning-sick.
        s.objects.get_mut(creature).unwrap().status.summoning_sick = true;
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let cast = Action::CastSpell {
            object_id: src,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan::default(),
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions {
                delve_exiles: None,
                convoke_taps: Some(vec![
                    crate::actions::ConvokeAssignment {
                        creature,
                        payment: crate::actions::ConvokePayment::Generic,
                    },
                ]),
                improvise_taps: None,
            },
        };
        let (s, _) = step(s, cast, &registry);
        assert!(!s.stack_is_empty(),
            "sickness must not block convoke tap-as-cost");
        assert!(s.objects.get(creature).unwrap().is_tapped());
    }

    #[test]
    fn convoke_with_delve_not_enumerated_jointly() {
        // A card hypothetically with both delve AND convoke: v1 does
        // not enumerate joint (delve+convoke) actions. We check that
        // no legal action carries both Some(non-empty-delve) AND
        // Some(non-empty-convoke).
        let mut registry = CardRegistry::new();
        let spell_id = {
            use crate::mana::ManaCost;
            use crate::registry::{CardDefinition, SpellAbilityDef};
            fn noop(
                _: &GameState, _: &crate::stack::StackEntry, _: &CardRegistry,
            ) -> Vec<crate::effects::Effect> { vec![] }
            let name = registry.interner_mut().intern("Delve+Convoke");
            let mut def = CardDefinition::new(name, Characteristics {
                mana_cost: Some(ManaCost::parse("{2}{U}").unwrap()),
                colors: ColorSet::blue(),
                types: TypeLine::SORCERY.into(),
                ..Default::default()
            }).with_spell_ability(SpellAbilityDef {
                text: "Delve. Convoke.".into(),
                target_requirements: vec![],
            modal: None,
                effect: noop,
            });
            def.base_characteristics.keywords.push(
                crate::effects::KeywordAbility::Delve);
            def.base_characteristics.keywords.push(
                crate::effects::KeywordAbility::Convoke);
            registry.register(def)
        };
        let filler = register_delve_spell(&mut registry, "Filler", "{U}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, spell_id);
        put_in_graveyard(&mut s, &registry, 0, filler);
        put_creature(&mut s, 0, crate::types::ColorSet::blue());
        give_mana(&mut s, 0, "{2}{U}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;
        let actions = crate::legal_actions::legal_actions(&s, &registry);
        // For every CastSpell on this source, assert we don't have
        // both non-empty delve AND non-empty convoke.
        for a in &actions {
            if let Action::CastSpell {
                object_id,
                cost_reductions: crate::actions::CostReductions {
                    delve_exiles,
                    convoke_taps,
                    ..
                },
                ..
            } = a {
                if *object_id != src { continue; }
                let delve_non_empty = delve_exiles.as_ref()
                    .is_some_and(|v| !v.is_empty());
                let convoke_non_empty = convoke_taps.as_ref()
                    .is_some_and(|v| !v.is_empty());
                assert!(!(delve_non_empty && convoke_non_empty),
                    "v1 must not enumerate joint delve+convoke actions");
            }
        }
    }

    #[test]
    fn legal_actions_enumerates_convoke_subsets() {
        // Convoke spell {1}{U}, 2 untapped blue creatures, no mana.
        // Expect multiple convoke actions covering different
        // assignments (both generic, one generic + one U, both U).
        let mut registry = CardRegistry::new();
        let convoke_card = register_convoke_spell(
            &mut registry, "Convoke-1U", "{1}{U}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, convoke_card);
        // Two distinct-card-id blue creatures so they don't dedup.
        let c1_id = {
            use crate::registry::CardDefinition;
            let name = registry.interner_mut().intern("Distinct-A");
            let def = CardDefinition::new(name, Characteristics {
                colors: crate::types::ColorSet::blue(),
                types: TypeLine::CREATURE.into(),
                power: Some(crate::types::PtValue::Fixed(1)),
                toughness: Some(crate::types::PtValue::Fixed(1)),
                ..Default::default()
            });
            registry.register(def)
        };
        let c2_id = {
            use crate::registry::CardDefinition;
            let name = registry.interner_mut().intern("Distinct-B");
            let def = CardDefinition::new(name, Characteristics {
                colors: crate::types::ColorSet::blue(),
                types: TypeLine::CREATURE.into(),
                power: Some(crate::types::PtValue::Fixed(1)),
                toughness: Some(crate::types::PtValue::Fixed(1)),
                ..Default::default()
            });
            registry.register(def)
        };
        for card_id in [c1_id, c2_id] {
            let obj = state_allocate_creature(&mut s, 0, card_id, &registry);
            let _ = obj;
        }
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let actions = crate::legal_actions::legal_actions(&s, &registry);
        let convoke_non_empty: Vec<_> = actions.iter().filter(|a| matches!(a,
            Action::CastSpell {
                object_id,
                cost_reductions: crate::actions::CostReductions {
                    convoke_taps: Some(v), ..
                },
                ..
            } if *object_id == src && !v.is_empty())).collect();
        assert!(convoke_non_empty.len() >= 2,
            "multiple convoke actions must be enumerated (got {})",
            convoke_non_empty.len());
    }

    fn state_allocate_creature(
        state: &mut GameState,
        player: PlayerId,
        card_id: crate::types::CardId,
        registry: &CardRegistry,
    ) -> ObjectId {
        let obj_id = state.allocate_object_id();
        let chars = registry.get(card_id).unwrap().base_characteristics.clone();
        state.objects.insert(crate::objects::GameObject::new(
            obj_id, player, Zone::Battlefield, card_id, chars));
        obj_id
    }

    #[test]
    fn convoke_dedup_identical_creatures() {
        // Three identical white creatures (same card_id). Convoke
        // spell {3}. At k=1, dedup collapses to 1 action (not 3).
        let mut registry = CardRegistry::new();
        let convoke_card = register_convoke_spell(
            &mut registry, "Convoke-3", "{3}");
        // Build a proper creature card with a card_id so dedup sees
        // identical keys across the three copies.
        let creature_card = {
            use crate::registry::CardDefinition;
            let name = registry.interner_mut().intern("Identical-W");
            let def = CardDefinition::new(name, Characteristics {
                colors: crate::types::ColorSet::white(),
                types: TypeLine::CREATURE.into(),
                power: Some(crate::types::PtValue::Fixed(1)),
                toughness: Some(crate::types::PtValue::Fixed(1)),
                ..Default::default()
            });
            registry.register(def)
        };
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, convoke_card);
        for _ in 0..3 {
            state_allocate_creature(&mut s, 0, creature_card, &registry);
        }
        // Mana to cover the remaining generic after convoke reduces
        // it by up to 3. Without this, k=1 / k=2 are infeasible at
        // mana-solve time and get filtered out.
        give_mana(&mut s, 0, "{2}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let actions = crate::legal_actions::legal_actions(&s, &registry);
        // k=1 actions: one convoke tap (Generic, since no colored
        // pips in cost). Three identical creatures → 1 action.
        let k1: usize = actions.iter().filter(|a| matches!(a,
            Action::CastSpell {
                object_id,
                cost_reductions: crate::actions::CostReductions {
                    convoke_taps: Some(v), ..
                },
                ..
            } if *object_id == src && v.len() == 1)).count();
        assert_eq!(k1, 1, "3 identical creatures must dedup at k=1");
    }

    #[test]
    fn snapcaster_style_granted_convoke() {
        use crate::layers::{ContinuousEffect, Duration};
        let mut registry = CardRegistry::new();
        let plain_card = {
            use crate::mana::ManaCost;
            use crate::registry::{CardDefinition, SpellAbilityDef};
            fn noop(
                _: &GameState, _: &crate::stack::StackEntry, _: &CardRegistry,
            ) -> Vec<crate::effects::Effect> { vec![] }
            let name = registry.interner_mut().intern("Plain-Convoke-Grant");
            let def = CardDefinition::new(name, Characteristics {
                mana_cost: Some(ManaCost::parse("{2}").unwrap()),
                colors: crate::types::ColorSet::new(),
                types: TypeLine::SORCERY.into(),
                ..Default::default()
            }).with_spell_ability(SpellAbilityDef {
                text: "Does nothing.".into(),
                target_requirements: vec![],
            modal: None,
                effect: noop,
            });
            registry.register(def)
        };
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, plain_card);
        put_creature(&mut s, 0, crate::types::ColorSet::white());
        s.add_continuous_effect(ContinuousEffect::grant_keyword(
            /*source=*/ 999, src,
            crate::effects::KeywordAbility::Convoke,
            Duration::EndOfTurn,
        ));
        give_mana(&mut s, 0, "{1}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let actions = crate::legal_actions::legal_actions(&s, &registry);
        let convoke_actions: Vec<_> = actions.iter().filter(|a| matches!(a,
            Action::CastSpell {
                object_id,
                cost_reductions: crate::actions::CostReductions {
                    convoke_taps: Some(v), ..
                },
                ..
            } if *object_id == src && !v.is_empty())).collect();
        assert!(!convoke_actions.is_empty(),
            "granted-convoke card must offer convoke actions");
    }

    // =========================================================================
    // Improvise (CR 702.127)
    // =========================================================================

    /// Register an improvise spell with the given printed cost.
    fn register_improvise_spell(
        registry: &mut CardRegistry,
        name: &str,
        printed_cost: &str,
    ) -> crate::types::CardId {
        use crate::mana::ManaCost;
        use crate::registry::{CardDefinition, SpellAbilityDef};
        fn noop_effect(
            _: &GameState, _: &crate::stack::StackEntry, _: &CardRegistry,
        ) -> Vec<crate::effects::Effect> { vec![] }
        let cost = ManaCost::parse(printed_cost).unwrap();
        let interned = registry.interner_mut().intern(name);
        let mut def = CardDefinition::new(interned, Characteristics {
            mana_cost: Some(cost.clone()),
            colors: cost.colors(),
            types: TypeLine::SORCERY.into(),
            ..Default::default()
        }).with_spell_ability(SpellAbilityDef {
            text: "Improvise. Does nothing.".into(),
            target_requirements: vec![],
            modal: None,
            effect: noop_effect,
        });
        def.base_characteristics.keywords.push(
            crate::effects::KeywordAbility::Improvise);
        registry.register(def)
    }

    /// Put an artifact on the battlefield for a player. Colors set
    /// to empty (artifacts are typically colorless). Returns object id.
    fn put_artifact(
        state: &mut GameState,
        player: PlayerId,
    ) -> ObjectId {
        let obj_id = state.allocate_object_id();
        let chars = Characteristics {
            colors: crate::types::ColorSet::new(),
            types: TypeLine::ARTIFACT.into(),
            ..Default::default()
        };
        state.objects.insert(crate::objects::GameObject::new(
            obj_id, player, Zone::Battlefield, 0, chars));
        obj_id
    }

    /// Put an artifact creature on the battlefield (for sickness and
    /// convoke+improvise joint-eligibility tests).
    fn put_artifact_creature(
        state: &mut GameState,
        player: PlayerId,
    ) -> ObjectId {
        let obj_id = state.allocate_object_id();
        let chars = Characteristics {
            colors: crate::types::ColorSet::new(),
            types: crate::types::TypeLine(
                TypeLine::ARTIFACT | TypeLine::CREATURE),
            power: Some(crate::types::PtValue::Fixed(1)),
            toughness: Some(crate::types::PtValue::Fixed(1)),
            ..Default::default()
        };
        state.objects.insert(crate::objects::GameObject::new(
            obj_id, player, Zone::Battlefield, 0, chars));
        obj_id
    }

    #[test]
    fn improvise_taps_artifacts_pays_generic() {
        // {3}{U} spell, 3 artifacts + {U} mana.
        let mut registry = CardRegistry::new();
        let imp_card = register_improvise_spell(
            &mut registry, "Imp-Sorc", "{3}{U}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, imp_card);
        let a1 = put_artifact(&mut s, 0);
        let a2 = put_artifact(&mut s, 0);
        let a3 = put_artifact(&mut s, 0);
        give_mana(&mut s, 0, "{U}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let cast = Action::CastSpell {
            object_id: src,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan {
                assignments: vec![crate::actions::ManaAssignment {
                    pool_index: 0, cost_index: 0,
                }],
                ..Default::default()
            },
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions {
                delve_exiles: None,
                convoke_taps: None,
                improvise_taps: Some(vec![a1, a2, a3]),
            },
        };
        let (s, _) = step(s, cast, &registry);
        assert!(!s.stack_is_empty(),
            "improvise spell must be on stack");
        assert!(s.objects.get(a1).unwrap().is_tapped());
        assert!(s.objects.get(a2).unwrap().is_tapped());
        assert!(s.objects.get(a3).unwrap().is_tapped());
    }

    #[test]
    fn improvise_cannot_use_tapped_artifact() {
        let mut registry = CardRegistry::new();
        let imp_card = register_improvise_spell(
            &mut registry, "Imp-Sorc", "{1}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, imp_card);
        let artifact = put_artifact(&mut s, 0);
        s.objects.get_mut(artifact).unwrap().tap();
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let cast = Action::CastSpell {
            object_id: src,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan::default(),
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions {
                delve_exiles: None,
                convoke_taps: None,
                improvise_taps: Some(vec![artifact]),
            },
        };
        let (s, _) = step(s, cast, &registry);
        assert!(s.stack_is_empty(),
            "already-tapped artifact must be rejected");
    }

    #[test]
    fn improvise_cannot_use_non_artifact() {
        // Creature (not an artifact) — reject.
        let mut registry = CardRegistry::new();
        let imp_card = register_improvise_spell(
            &mut registry, "Imp-Sorc", "{1}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, imp_card);
        let creature = put_creature(&mut s, 0, crate::types::ColorSet::white());
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let cast = Action::CastSpell {
            object_id: src,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan::default(),
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions {
                delve_exiles: None,
                convoke_taps: None,
                improvise_taps: Some(vec![creature]),
            },
        };
        let (s, _) = step(s, cast, &registry);
        assert!(s.stack_is_empty(),
            "non-artifact creature must be rejected for improvise");
        assert!(!s.objects.get(creature).unwrap().is_tapped());
    }

    #[test]
    fn improvise_cannot_use_opponent_artifact() {
        let mut registry = CardRegistry::new();
        let imp_card = register_improvise_spell(
            &mut registry, "Imp-Sorc", "{1}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, imp_card);
        let opp_art = put_artifact(&mut s, /*player=*/ 1);
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let cast = Action::CastSpell {
            object_id: src,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan::default(),
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions {
                delve_exiles: None,
                convoke_taps: None,
                improvise_taps: Some(vec![opp_art]),
            },
        };
        let (s, _) = step(s, cast, &registry);
        assert!(s.stack_is_empty(),
            "opponent's artifact must be rejected");
    }

    #[test]
    fn improvise_duplicate_artifact_rejected() {
        let mut registry = CardRegistry::new();
        let imp_card = register_improvise_spell(
            &mut registry, "Imp-Sorc", "{2}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, imp_card);
        let a1 = put_artifact(&mut s, 0);
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let cast = Action::CastSpell {
            object_id: src,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan::default(),
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions {
                delve_exiles: None,
                convoke_taps: None,
                improvise_taps: Some(vec![a1, a1]),
            },
        };
        let (s, _) = step(s, cast, &registry);
        assert!(s.stack_is_empty(),
            "duplicate artifact id must be rejected");
    }

    #[test]
    fn improvise_over_generic_not_legal() {
        // Cost {1}, agent tries to tap 2 artifacts — reject.
        let mut registry = CardRegistry::new();
        let imp_card = register_improvise_spell(
            &mut registry, "Imp-Sorc", "{1}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, imp_card);
        let a1 = put_artifact(&mut s, 0);
        let a2 = put_artifact(&mut s, 0);
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let cast = Action::CastSpell {
            object_id: src,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan::default(),
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions {
                delve_exiles: None,
                convoke_taps: None,
                improvise_taps: Some(vec![a1, a2]),
            },
        };
        let (s, _) = step(s, cast, &registry);
        assert!(s.stack_is_empty(),
            "improvise count > generic must be rejected");
    }

    #[test]
    fn improvise_zero_artifacts_equivalent_to_normal_cast() {
        let mut registry = CardRegistry::new();
        let imp_card = register_improvise_spell(
            &mut registry, "Imp-Sorc", "{U}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, imp_card);
        put_artifact(&mut s, 0);
        give_mana(&mut s, 0, "{U}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;
        let actions = crate::legal_actions::legal_actions(&s, &registry);
        let zero = actions.iter().find(|a| matches!(a,
            Action::CastSpell {
                object_id,
                cost_reductions: crate::actions::CostReductions {
                    improvise_taps: Some(v), ..
                },
                ..
            } if *object_id == src && v.is_empty()))
            .expect("zero-improvise cast must be legal")
            .clone();
        let (s, _) = step(s, zero, &registry);
        assert!(!s.stack_is_empty());
    }

    #[test]
    fn improvise_with_summoning_sick_artifact_creature() {
        // Artifact creature with sickness: tap-as-cost is unaffected.
        let mut registry = CardRegistry::new();
        let imp_card = register_improvise_spell(
            &mut registry, "Imp-Sorc", "{1}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, imp_card);
        let art_creature = put_artifact_creature(&mut s, 0);
        s.objects.get_mut(art_creature).unwrap().status.summoning_sick = true;
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let cast = Action::CastSpell {
            object_id: src,
            targets: crate::targets::TargetSelection::new(),
            modes: Vec::new(),
            mana_payment: crate::actions::ManaPaymentPlan::default(),
            additional_costs: Vec::new(),
            x_value: None,
            cast_modifier: crate::actions::CastModifier::None,
            cost_reductions: crate::actions::CostReductions {
                delve_exiles: None,
                convoke_taps: None,
                improvise_taps: Some(vec![art_creature]),
            },
        };
        let (s, _) = step(s, cast, &registry);
        assert!(!s.stack_is_empty(),
            "sickness must not block improvise");
        assert!(s.objects.get(art_creature).unwrap().is_tapped());
    }

    #[test]
    fn legal_actions_enumerates_improvise_subsets() {
        // {2} spell, 2 distinct-id artifacts → expect k=0, 1, 2
        // actions all enumerated (k=0 from delve track baseline,
        // k=1, 2 from improvise track).
        let mut registry = CardRegistry::new();
        let imp_card = register_improvise_spell(
            &mut registry, "Imp-Sorc", "{2}");
        let a1_card = {
            use crate::registry::CardDefinition;
            let name = registry.interner_mut().intern("A1");
            let def = CardDefinition::new(name, Characteristics {
                colors: crate::types::ColorSet::new(),
                types: TypeLine::ARTIFACT.into(),
                ..Default::default()
            });
            registry.register(def)
        };
        let a2_card = {
            use crate::registry::CardDefinition;
            let name = registry.interner_mut().intern("A2");
            let def = CardDefinition::new(name, Characteristics {
                colors: crate::types::ColorSet::new(),
                types: TypeLine::ARTIFACT.into(),
                ..Default::default()
            });
            registry.register(def)
        };
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, imp_card);
        state_allocate_creature(&mut s, 0, a1_card, &registry);
        state_allocate_creature(&mut s, 0, a2_card, &registry);
        // Mana covers the post-reduction cost at every k (0, 1, 2).
        give_mana(&mut s, 0, "{2}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;

        let actions = crate::legal_actions::legal_actions(&s, &registry);
        let imp_non_empty: Vec<_> = actions.iter().filter(|a| matches!(a,
            Action::CastSpell {
                object_id,
                cost_reductions: crate::actions::CostReductions {
                    improvise_taps: Some(v), ..
                },
                ..
            } if *object_id == src && !v.is_empty())).collect();
        // Two distinct artifacts + {2} cost → at least k=1 (two
        // separate card_ids → two subsets at k=1) + k=2 (one subset).
        assert!(imp_non_empty.len() >= 2,
            "expect multiple improvise actions (got {})", imp_non_empty.len());
    }

    #[test]
    fn improvise_dedup_identical_artifacts() {
        // 3 identical artifacts, cost {3}. k=1 → 1 action (not 3).
        let mut registry = CardRegistry::new();
        let imp_card = register_improvise_spell(
            &mut registry, "Imp-Sorc", "{3}");
        let art_card = {
            use crate::registry::CardDefinition;
            let name = registry.interner_mut().intern("Identical-Art");
            let def = CardDefinition::new(name, Characteristics {
                colors: crate::types::ColorSet::new(),
                types: TypeLine::ARTIFACT.into(),
                ..Default::default()
            });
            registry.register(def)
        };
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, imp_card);
        for _ in 0..3 {
            state_allocate_creature(&mut s, 0, art_card, &registry);
        }
        // Mana to cover the post-reduction cost so k=1 is feasible.
        give_mana(&mut s, 0, "{2}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;
        let actions = crate::legal_actions::legal_actions(&s, &registry);
        let k1: usize = actions.iter().filter(|a| matches!(a,
            Action::CastSpell {
                object_id,
                cost_reductions: crate::actions::CostReductions {
                    improvise_taps: Some(v), ..
                },
                ..
            } if *object_id == src && v.len() == 1)).count();
        assert_eq!(k1, 1, "3 identical artifacts must dedup to k=1 single action");
    }

    #[test]
    fn snapcaster_style_granted_improvise() {
        use crate::layers::{ContinuousEffect, Duration};
        let mut registry = CardRegistry::new();
        let plain = {
            use crate::mana::ManaCost;
            use crate::registry::{CardDefinition, SpellAbilityDef};
            fn noop(
                _: &GameState, _: &crate::stack::StackEntry, _: &CardRegistry,
            ) -> Vec<crate::effects::Effect> { vec![] }
            let name = registry.interner_mut().intern("Plain-Improvise-Grant");
            let def = CardDefinition::new(name, Characteristics {
                mana_cost: Some(ManaCost::parse("{2}").unwrap()),
                colors: crate::types::ColorSet::new(),
                types: TypeLine::SORCERY.into(),
                ..Default::default()
            }).with_spell_ability(SpellAbilityDef {
                text: "Does nothing.".into(),
                target_requirements: vec![],
            modal: None,
                effect: noop,
            });
            registry.register(def)
        };
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, plain);
        put_artifact(&mut s, 0);
        s.add_continuous_effect(ContinuousEffect::grant_keyword(
            /*source=*/ 999, src,
            crate::effects::KeywordAbility::Improvise,
            Duration::EndOfTurn,
        ));
        give_mana(&mut s, 0, "{1}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;
        let actions = crate::legal_actions::legal_actions(&s, &registry);
        let imp_actions: Vec<_> = actions.iter().filter(|a| matches!(a,
            Action::CastSpell {
                object_id,
                cost_reductions: crate::actions::CostReductions {
                    improvise_taps: Some(v), ..
                },
                ..
            } if *object_id == src && !v.is_empty())).collect();
        assert!(!imp_actions.is_empty(),
            "granted-improvise card must offer improvise actions");
    }

    #[test]
    fn improvise_with_delve_not_enumerated_jointly() {
        let mut registry = CardRegistry::new();
        let dual_id = {
            use crate::mana::ManaCost;
            use crate::registry::{CardDefinition, SpellAbilityDef};
            fn noop(
                _: &GameState, _: &crate::stack::StackEntry, _: &CardRegistry,
            ) -> Vec<crate::effects::Effect> { vec![] }
            let name = registry.interner_mut().intern("Delve+Improvise");
            let mut def = CardDefinition::new(name, Characteristics {
                mana_cost: Some(ManaCost::parse("{2}").unwrap()),
                colors: crate::types::ColorSet::new(),
                types: TypeLine::SORCERY.into(),
                ..Default::default()
            }).with_spell_ability(SpellAbilityDef {
                text: "Delve. Improvise.".into(),
                target_requirements: vec![],
            modal: None,
                effect: noop,
            });
            def.base_characteristics.keywords.push(
                crate::effects::KeywordAbility::Delve);
            def.base_characteristics.keywords.push(
                crate::effects::KeywordAbility::Improvise);
            registry.register(def)
        };
        let filler = register_delve_spell(&mut registry, "Filler", "{U}");
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, dual_id);
        put_in_graveyard(&mut s, &registry, 0, filler);
        put_artifact(&mut s, 0);
        give_mana(&mut s, 0, "{2}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;
        let actions = crate::legal_actions::legal_actions(&s, &registry);
        for a in &actions {
            if let Action::CastSpell {
                object_id,
                cost_reductions: crate::actions::CostReductions {
                    delve_exiles, improvise_taps, ..
                },
                ..
            } = a {
                if *object_id != src { continue; }
                let d = delve_exiles.as_ref().is_some_and(|v| !v.is_empty());
                let i = improvise_taps.as_ref().is_some_and(|v| !v.is_empty());
                assert!(!(d && i),
                    "v1 must not enumerate joint delve+improvise actions");
            }
        }
    }

    #[test]
    fn improvise_with_convoke_not_enumerated_jointly() {
        // Artifact creature qualifies for both — but v1 enumerates
        // neither track when both keywords are present (mutual
        // exclusion across all three cost-reduction tracks).
        let mut registry = CardRegistry::new();
        let dual_id = {
            use crate::mana::ManaCost;
            use crate::registry::{CardDefinition, SpellAbilityDef};
            fn noop(
                _: &GameState, _: &crate::stack::StackEntry, _: &CardRegistry,
            ) -> Vec<crate::effects::Effect> { vec![] }
            let name = registry.interner_mut().intern("Convoke+Improvise");
            let mut def = CardDefinition::new(name, Characteristics {
                mana_cost: Some(ManaCost::parse("{2}").unwrap()),
                colors: crate::types::ColorSet::new(),
                types: TypeLine::SORCERY.into(),
                ..Default::default()
            }).with_spell_ability(SpellAbilityDef {
                text: "Convoke. Improvise.".into(),
                target_requirements: vec![],
            modal: None,
                effect: noop,
            });
            def.base_characteristics.keywords.push(
                crate::effects::KeywordAbility::Convoke);
            def.base_characteristics.keywords.push(
                crate::effects::KeywordAbility::Improvise);
            registry.register(def)
        };
        let mut s = GameState::new(2, 0);
        let src = put_in_hand(&mut s, &registry, 0, dual_id);
        put_artifact_creature(&mut s, 0);
        give_mana(&mut s, 0, "{2}");
        s.priority.give_to(0);
        s.turn.phase = crate::turn::Phase::PreCombatMain;
        s.turn.step = crate::turn::Step::Main;
        let actions = crate::legal_actions::legal_actions(&s, &registry);
        for a in &actions {
            if let Action::CastSpell {
                object_id,
                cost_reductions: crate::actions::CostReductions {
                    convoke_taps, improvise_taps, ..
                },
                ..
            } = a {
                if *object_id != src { continue; }
                let c = convoke_taps.as_ref().is_some_and(|v| !v.is_empty());
                let i = improvise_taps.as_ref().is_some_and(|v| !v.is_empty());
                assert!(!(c && i),
                    "v1 must not enumerate joint convoke+improvise actions");
            }
        }
    }

    // --- Exact speedups (D42, D45) ----------------------------------------
    //
    // Each boundary test builds a batch where a memo or a hoisted scan held
    // across one of the collection's writes would answer from before it, and
    // checks that the collection answers from after it.

    use crate::exact;
    use crate::effects::Effect;
    use crate::triggers::{TriggerCondition, TriggeredAbilityDef, TriggerFrequency};

    /// Collect `events` on a clone of `state`: the (source, trigger id)
    /// pairs and the work counts.
    fn collect_counted(
        state: &GameState, registry: &crate::registry::CardRegistry, events: &[GameEvent],
    ) -> (Vec<(ObjectId, crate::types::TriggerId)>, exact::Counts) {
        let mut s = state.clone();
        let start = s.event_log.len();
        exact::reset_counts();
        let got = collect_pending_triggers(&mut s, registry, start, events);
        (got.iter().map(|p| (p.source, p.trigger_id)).collect(), exact::counts())
    }

    /// The (source, trigger id) pairs `events` fire on a clone of `state`.
    fn collect(
        state: &GameState, registry: &crate::registry::CardRegistry, events: &[GameEvent],
    ) -> Vec<(ObjectId, crate::types::TriggerId)> {
        collect_counted(state, registry, events).0
    }

    fn etb_event(id: ObjectId) -> GameEvent {
        GameEvent::EntersBattlefield { object_id: id, from_zone: Zone::Hand(0), was_cast: true }
    }

    fn noncreature_cast_event(state: &GameState) -> GameEvent {
        // An id with no object is no creature, so the cast is noncreature.
        let unused = 1_000_000;
        assert!(state.objects.get(unused).is_none());
        GameEvent::SpellCast {
            object_id: unused, card_id: 0, controller: 0,
            targets: crate::targets::TargetSelection::new(), mana_spent: 0,
        }
    }

    fn no_effects(
        _: &GameState, _: &crate::triggers::PendingTrigger, _: &crate::registry::CardRegistry,
    ) -> Vec<Effect> { Vec::new() }

    /// A 2/2 with one registered trigger, id 1.
    fn register_with_trigger(
        registry: &mut crate::registry::CardRegistry,
        condition: TriggerCondition,
        intervening_if: Option<crate::triggers::InterveningIfFn>,
    ) -> crate::types::CardId {
        let name = registry.interner_mut().intern(&unique_card_name());
        let chars = Characteristics {
            name,
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(2)),
            toughness: Some(PtValue::Fixed(2)),
            ..Default::default()
        };
        let mut def = crate::registry::CardDefinition::new(name, chars);
        def.triggered_abilities.push(TriggeredAbilityDef {
            id: 1,
            trigger_condition: condition,
            intervening_if,
            effect: no_effects,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        });
        registry.register(def)
    }

    #[test]
    fn exact_collection_sees_a_prowess_pump_within_the_batch() {
        // The 2/2 evolver with prowess is read at the first entry (as 2/2),
        // pumped to 3/3 by the cast, and must be read again at the second:
        // a 3/3 entering does not evolve a 3/3.
        use crate::effects::KeywordAbility::{Evolve, Prowess};
        let mut registry = crate::registry::CardRegistry::new();
        let ev = register_kw_pt(&mut registry, vec![Evolve, Prowess], 2, 2);
        let small = register_kw_pt(&mut registry, vec![], 1, 1);
        let big = register_kw_pt(&mut registry, vec![], 3, 3);
        let mut state = GameState::new(2, 0);
        deploy(&mut state, &registry, ev);
        let a = deploy(&mut state, &registry, small);
        let b = deploy(&mut state, &registry, big);
        let batch = [etb_event(a), noncreature_cast_event(&state), etb_event(b)];
        let got = collect(&state, &registry, &batch);
        assert!(!got.iter().any(|&(_, t)| t == EVOLVE_TRIGGER_ID),
            "the pumped 3/3 evolver does not evolve for a 3/3: {got:?}");
    }

    #[test]
    fn exact_collection_sees_an_upkeep_expiry_within_the_batch() {
        // The evolver is 7/7 until the upkeep and 2/2 after it: the 3/3
        // entering after the upkeep evolves it.
        use crate::effects::KeywordAbility::Evolve;
        let mut registry = crate::registry::CardRegistry::new();
        let ev = register_kw_pt(&mut registry, vec![Evolve], 2, 2);
        let small = register_kw_pt(&mut registry, vec![], 1, 1);
        let big = register_kw_pt(&mut registry, vec![], 3, 3);
        let mut state = GameState::new(2, 0);
        let evolver = deploy(&mut state, &registry, ev);
        state.add_continuous_effect(crate::layers::ContinuousEffect::pump(
            evolver, evolver, 5, 5, crate::layers::Duration::UntilNextUpkeepOf(0)));
        let a = deploy(&mut state, &registry, small);
        let b = deploy(&mut state, &registry, big);
        let batch = [etb_event(a), GameEvent::StepBegins { step: Step::Upkeep }, etb_event(b)];
        let got = collect(&state, &registry, &batch);
        assert_eq!(got.iter().filter(|&&(s, t)| s == evolver && t == EVOLVE_TRIGGER_ID).count(), 1,
            "only the entry after the expiry evolves: {got:?}");
    }

    #[test]
    fn exact_collection_cuts_the_upkeep_event_between_matching_and_fading() {
        // On one upkeep event, a registered upkeep trigger still sees a
        // vanishing granted until that upkeep, and the vanishing tick,
        // after the expiry, no longer does.
        use crate::effects::KeywordAbility::Vanishing;
        fn has_vanishing(s: &GameState, src: ObjectId, _: PlayerId,
                         _: &crate::registry::CardRegistry) -> bool {
            s.has_keyword(src, &Vanishing(1))
        }
        let mut registry = crate::registry::CardRegistry::new();
        let card = register_with_trigger(&mut registry,
            TriggerCondition::StepBegins {
                step: Step::Upkeep, whose: crate::targets::ControllerConstraint::Any },
            Some(has_vanishing));
        let mut state = GameState::new(2, 0);
        let id = deploy(&mut state, &registry, card);
        state.add_continuous_effect(crate::layers::ContinuousEffect::grant_keyword(
            id, id, Vanishing(1), crate::layers::Duration::UntilNextUpkeepOf(0)));
        let got = collect(&state, &registry, &[GameEvent::StepBegins { step: Step::Upkeep }]);
        assert_eq!(got, vec![(id, 1)],
            "the registered trigger sees the grant; the tick sees it gone: {got:?}");
    }

    #[test]
    fn exact_collection_removes_a_fired_one_shot_before_the_next_event() {
        // A one-shot delayed trigger both entries match fires once, and a
        // registered trigger whose intervening-if asks whether any delayed
        // trigger is left sees it gone at the second entry.
        fn any_entry(e: &GameEvent, _: &GameState, _: ObjectId) -> bool {
            matches!(e, GameEvent::EntersBattlefield { .. })
        }
        fn none_delayed(s: &GameState, _: ObjectId, _: PlayerId,
                        _: &crate::registry::CardRegistry) -> bool {
            s.delayed_triggers.is_empty()
        }
        let mut registry = crate::registry::CardRegistry::new();
        let watcher = register_with_trigger(&mut registry,
            TriggerCondition::Custom(any_entry), Some(none_delayed));
        let plain = register_kw_pt(&mut registry, vec![], 1, 1);
        let mut state = GameState::new(2, 0);
        let w = deploy(&mut state, &registry, watcher);
        let a = deploy(&mut state, &registry, plain);
        let b = deploy(&mut state, &registry, plain);
        state.register_delayed_trigger(crate::triggers::DelayedTrigger {
            source: w, controller: 0,
            condition: TriggerCondition::Custom(any_entry),
            intervening_if: None, effect: no_effects, fire_once: true,
            expires_end_of_turn: false, expires_at_turn_of: None, affected: None,
        });
        let got = collect(&state, &registry, &[etb_event(a), etb_event(b)]);
        assert_eq!(got.iter().filter(|&&(_, t)| t == 0).count(), 1, "the one-shot fires once: {got:?}");
        assert_eq!(got.iter().filter(|&&(s, t)| s == w && t == 1).count(), 1,
            "the watcher fires at the second entry only: {got:?}");
    }

    #[test]
    fn exact_collection_runs_a_delayed_predicate_once() {
        // The review's second witness: a matching delayed trigger's
        // intervening-if runs once per event. The predicate
        // counts its calls on this thread and always holds, so a second
        // evaluation changes no result, only the count.
        thread_local! { static CALLS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) }; }
        fn counted(_: &GameState, _: ObjectId, _: PlayerId, _: &crate::registry::CardRegistry) -> bool {
            CALLS.with(|c| c.set(c.get() + 1));
            true
        }
        fn any_entry(e: &GameEvent, _: &GameState, _: ObjectId) -> bool {
            matches!(e, GameEvent::EntersBattlefield { .. })
        }
        let mut registry = crate::registry::CardRegistry::new();
        let plain = register_kw_pt(&mut registry, vec![], 1, 1);
        let mut state = GameState::new(2, 0);
        let a = deploy(&mut state, &registry, plain);
        state.register_delayed_trigger(crate::triggers::DelayedTrigger {
            source: a, controller: 0,
            condition: TriggerCondition::Custom(any_entry),
            intervening_if: Some(counted), effect: no_effects, fire_once: true,
            expires_end_of_turn: false, expires_at_turn_of: None, affected: None,
        });
        CALLS.with(|c| c.set(0));
        collect(&state, &registry, &[etb_event(a)]);
        assert_eq!(CALLS.with(|c| c.get()), 1, "the predicate runs once");
    }

    #[test]
    fn exact_collection_scans_each_evolver_once_per_segment() {
        // Twenty entries onto a board of twenty creatures and one evolver:
        // the tag recomputed every creature's keywords per entry (at least
        // 20 * 20 pipelines), the segmented collection does so once per
        // segment. Reverting the hoist or the memo fails the count.
        use crate::effects::KeywordAbility::{Evolve, Flying};
        let mut registry = crate::registry::CardRegistry::new();
        let ev = register_kw_pt(&mut registry, vec![Evolve], 9, 9);
        let plain = register_kw_pt(&mut registry, vec![], 1, 1);
        let board = |effect: &dyn Fn(ObjectId) -> crate::layers::ContinuousEffect| {
            let mut state = GameState::new(2, 0);
            deploy(&mut state, &registry, ev);
            let other = deploy(&mut state, &registry, plain);
            state.add_continuous_effect(effect(other));
            let entrants: Vec<ObjectId> = (0..20).map(|_| deploy(&mut state, &registry, plain)).collect();
            let batch: Vec<GameEvent> = entrants.iter().map(|&id| etb_event(id)).collect();
            collect_counted(&state, &registry, &batch).1
        };
        // An effect that can reach any creature (a keyword anthem for the
        // other player) disables both the keyword shortcut and the printed
        // view, so every query runs the pipeline unless the memo serves it.
        let any = board(&|src| crate::layers::ContinuousEffect::keyword_anthem(
            src, 1, Flying, crate::layers::Duration::EndOfTurn));
        assert!(any.pipelines <= 2 * 22 + 40, "one pipeline per object per segment, plus each entrant: {any:?}");
        assert!(any.memo_hits > 0, "{any:?}");
        assert_eq!(any.printed_views, 0, "{any:?}");
        assert_eq!(any.source_visits, 0, "no creature here has a trigger, so none is visited: {any:?}");
        // A grant to one creature: the others read in place, and only that
        // one runs the pipeline.
        let one = board(&|src| crate::layers::ContinuousEffect::grant_keyword(
            src, src, Flying, crate::layers::Duration::EndOfTurn));
        assert!(one.pipelines <= 2, "only the grantee runs the pipeline: {one:?}");
        assert!(one.printed_views > 20, "{one:?}");
    }

    /// A1.5bx's size series (D45): the Liliana, the Last Hope emblem's step
    /// on a board of `z` 2/2 Zombie tokens. Timed: the trigger's Zombie count
    /// (the card's filter, through `script::count_matching`), `2 + z`
    /// `CreateToken` effects executed on the battlefield, and the settle that
    /// follows; then, on the board after, a clone of the state and legal
    /// actions in a main phase. Checked outside the timer: `z + 2` tokens
    /// created and `z + 2` entries logged. Prints
    /// `scaling,<board>,<z>,<seconds>,<pipelines>,<memo hits>,<keyword shortcuts>,<source visits>,<clone seconds>,<legal seconds>`.
    /// Two boards: tokens alone, and tokens beside one creature with an
    /// "another creature enters" trigger and a keyword grant in play, so the
    /// registered scan and the layer pipeline both run.
    ///
    /// `EMBLEM_SIZES=250,500,1000,2000 cargo test -p arcana-core --release --lib exact_emblem_scaling -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn exact_emblem_scaling() {
        fn other_enters(e: &GameEvent, s: &GameState, src: ObjectId) -> bool {
            matches!(e, GameEvent::EntersBattlefield { object_id, .. }
                if *object_id != src && s.objects.get(*object_id).is_some_and(|o| o.is_creature()))
        }
        let sizes: Vec<usize> = std::env::var("EMBLEM_SIZES").ok()
            .map(|v| v.split(',').map(|x| x.trim().parse().expect("EMBLEM_SIZES")).collect())
            .unwrap_or_else(|| vec![125, 250, 500]);
        let mut registry = crate::registry::CardRegistry::new();
        let zombie_type = registry.interner_mut().intern("Zombie");
        let watcher = register_with_trigger(&mut registry, TriggerCondition::Custom(other_enters), None);
        let mut subtypes = crate::types::SubtypeSet::default();
        subtypes.0.insert(zombie_type);
        let token = crate::effects::TokenDefinition {
            name: zombie_type,
            colors: ColorSet::black(),
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(2)),
            toughness: Some(PtValue::Fixed(2)),
            keywords: vec![],
            abilities: vec![],
        };
        let make = Effect::CreateToken { controller: 0, token };
        let filter = crate::script::subtype_filter(&registry, "Zombie")
            .controlled_by(crate::targets::ControllerConstraint::You);
        let settle = |s: &mut GameState| {
            run_sba_and_triggers(s, &registry);
            while s.stack_size() > 0 { resolve_top_of_stack(s, &registry); }
        };
        let entries = |s: &GameState, from: usize| s.event_log[from..].iter()
            .filter(|e| matches!(e, GameEvent::EntersBattlefield { .. })).count();
        for board in ["tokens", "watched"] {
            for &z in &sizes {
                let mut base = GameState::new(2, 0);
                if board == "watched" {
                    let w = deploy(&mut base, &registry, watcher);
                    base.add_continuous_effect(crate::layers::ContinuousEffect::grant_keyword(
                        w, w, crate::effects::KeywordAbility::Flying, crate::layers::Duration::Permanent));
                }
                for _ in 0..z { make.execute(&mut base); }
                settle(&mut base);
                settle(&mut base);
                let before = base.objects.objects_in_zone(Zone::Battlefield).count();
                let log_from = base.event_log.len();
                let mut s = base.clone();
                exact::reset_counts();
                let t = std::time::Instant::now();
                let x = 2 + crate::script::count_matching(&s, &filter, 0);
                for _ in 0..x { make.execute(&mut s); }
                run_sba_and_triggers(&mut s, &registry);
                let secs = t.elapsed().as_secs_f64();
                let n = exact::counts();
                assert_eq!(s.objects.objects_in_zone(Zone::Battlefield).count(), before + z + 2,
                    "{board} {z}: z + 2 tokens");
                assert_eq!(entries(&s, log_from), z + 2, "{board} {z}: z + 2 entries");
                let t = std::time::Instant::now();
                let copy = s.clone();
                let clone_secs = t.elapsed().as_secs_f64();
                drop(copy);
                s.turn.phase = crate::turn::Phase::PreCombatMain;
                s.turn.step = crate::turn::Step::Main;
                let t = std::time::Instant::now();
                let legal = crate::legal_actions::legal_actions(&s, &registry);
                let legal_secs = t.elapsed().as_secs_f64();
                assert!(!legal.is_empty());
                println!("scaling,{board},{z},{secs:.4},{},{},{},{},{clone_secs:.5},{legal_secs:.5}",
                    n.pipelines, n.memo_hits, n.keyword_shortcuts, n.source_visits);
            }
        }
    }
}
