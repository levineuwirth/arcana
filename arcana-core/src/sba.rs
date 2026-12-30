// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! State-based actions per CR 704.5.
//!
//! Phase 1 Task #14. Depends on tasks 4 (objects), 5 (events),
//! 6 (state), 13 (effects), 16 (combat — for the shared
//! [`GameState::move_object_to_zone`] primitive).
//!
//! # Model (CR 704.3)
//!
//! State-based actions are checked whenever a player would receive
//! priority. All SBAs that apply are performed simultaneously as a
//! single event. The engine loops: check → apply → re-check, until
//! a pass finds nothing pending.
//!
//! [`apply_state_based_actions`] is the public entry point — it's
//! what the engine (Task #20) calls between any two priority windows
//! (including after every spell or ability resolves).
//!
//! # What's implemented
//!
//! | CR      | SBA                                 | Status |
//! |---------|-------------------------------------|--------|
//! | 704.5a  | Life ≤ 0 → player loses             | ✅ |
//! | 704.5b  | Drew from empty library → loses     | ✅ |
//! | 704.5c  | Poison ≥ 10 → player loses          | ✅ |
//! | 704.5f  | Toughness ≤ 0 → graveyard           | ✅ |
//! | 704.5g,h| Lethal or deathtouch damage → destroyed | ✅ |
//! | 704.5i  | Planeswalker loyalty = 0 → graveyard| ✅ |
//! | 704.5j  | Legend rule (name duplicate)        | ✅ (its controller chooses) |
//! | 704.5q  | ±1/±1 counter annihilation          | ✅ |
//! | 704.5d,e| Tokens/copies in wrong zone         | ✅ |
//! | 704.5n  | Equipment or Fortification attached to illegal perm | ✅ |
//! | 704.5p  | Other permanent attached to one that left | ✅ |
//! | 704.5m  | Aura illegally attached or unattached | ✅ (zone-only; type-filter deferred) |
//! | 704.5s  | Saga sacrificed after final chapter | ✅ |
//! | 704.5v,w| Battle with defense 0               | ✅ |
//! | 506.4   | Combatant that is no creature leaves combat | ✅ (checked with them) |
//!
//! [`Rule`] lists them in the order a pass applies them, and [`Rule::apply`]
//! applies each. Its condition is written once, and the pass, the
//! quiet-board check and the diagnostic all read it (audit L4-4).
//!
//! The legend rule per CR 704.5j says "that player chooses one". It is
//! part of the check like any other rule (CR 704.3), so every question it
//! has is asked and answered before the check does anything.
//!
//! # Game-over side effect
//!
//! After each round of SBAs, if exactly one player remains alive the
//! game result is set to `Win(that_player)`; if zero remain, it's
//! `Draw`. The engine stops stepping once `GameState::is_game_over`.

use std::ops::ControlFlow;

use crate::events::{GameEvent, LoseReason, MoveCause};
use crate::layers::CharsView;
use crate::objects::{Characteristics, GameObject, ObjectId};
use crate::replacement::DeathKind;
use crate::state::{GameResult, GameState};
use crate::targets::TargetChoice;
use crate::types::*;
use crate::zones::Zone;

// =============================================================================
// Public entry points
// =============================================================================

/// Check and apply every pending state-based action. Per CR 704.3,
/// SBAs happen as one simultaneous event — this function loops the
/// per-variant checks until a pass applies nothing, matching that
/// semantics.
///
/// After the SBA loop settles, this function also updates
/// [`GameState::result`] when the game has ended (sole survivor or
/// universal draw).
///
/// Returns the number of loop iterations that applied at least one
/// SBA (`0` means nothing changed).
pub fn apply_state_based_actions(state: &mut GameState) -> u32 {
    let _diag = crate::diag::scope(crate::diag::Scope::Sba);
    // Most calls find nothing to do (about 98% in rollouts). One read-only
    // walk asks whether any check below could fire; when none could, the
    // pass would change nothing, so only the game result is updated.
    if board_is_quiet(state) {
        // The pass stops at a pending choice and counts that as one
        // iteration, whether or not anything fired; so does this.
        let n = u32::from(state.pending_choice.is_some());
        #[cfg(debug_assertions)]
        {
            let mut probe = state.clone();
            let fired = apply_state_based_actions_pass(&mut probe, Vec::new());
            assert_eq!(fired, n, "board_is_quiet said quiet, but an SBA pass fired");
        }
        update_game_result(state);
        return n;
    }
    apply_state_based_actions_pass(state, Vec::new())
}

/// The full loop of [`apply_state_based_actions`], without the quiet-board
/// shortcut. `going` is what the legend rule buries by the answers this
/// check has had.
fn apply_state_based_actions_pass(state: &mut GameState, mut going: Vec<ObjectId>) -> u32 {
    let mut iterations = 0;
    loop {
        // The engine yields for the answer, which re-enters here
        // ([`answer_legend_rule`]); until then nothing of the check is done.
        if ask_legend_rule(state, &going) {
            update_game_result(state);
            return iterations + 1;
        }
        let mut fired = false;
        let check = Check::now(state, std::mem::take(&mut going));
        // What goes to a graveyard goes at once: each one's last-known
        // characteristics show the board before any of them moved (A1.5bp),
        // so a lord's bonus is in the snapshot of a creature that dies
        // beside it.
        let staged = state.stage_departures(&check.leaving());
        // Order within a pass is canonical and deterministic; the
        // loop ensures simultaneity-of-outcome.
        for rule in Rule::ORDER {
            fired |= rule.apply(state, &check);
            if rule != Rule::Legends { continue; }
            state.unstage_departures(&staged);
            // A resolver's choice is pending: the rest waits for its answer.
            if state.pending_choice.is_some() {
                iterations += 1;
                update_game_result(state);
                return iterations;
            }
        }
        if !fired { break; }
        iterations += 1;
    }
    update_game_result(state);
    iterations
}

/// What a check does to each permanent it moves or takes off another. All
/// the actions of a check happen at once (CR 704.3), so these are picked
/// before any of them is done.
struct Check {
    creatures: Vec<(ObjectId, DeathKind)>,
    planeswalkers: Vec<ObjectId>,
    /// What the legend rule buries.
    legends: Vec<ObjectId>,
    /// What has to come off, with what it is on.
    off: Vec<(ObjectId, ObjectId)>,
    /// The Auras to put into a graveyard.
    falling: Vec<ObjectId>,
}

impl Check {
    fn now(state: &GameState, legends: Vec<ObjectId>) -> Check {
        Check {
            creatures: dying_creatures(state),
            planeswalkers: dying_planeswalkers(state),
            legends,
            off: coming_off(state),
            falling: falling_off(state),
        }
    }

    /// The creatures, planeswalkers and legends that go to a graveyard.
    fn leaving(&self) -> Vec<ObjectId> {
        let mut ids: Vec<ObjectId> = self.creatures.iter().map(|&(id, _)| id)
            .chain(self.planeswalkers.iter().copied())
            .chain(self.legends.iter().copied())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }
}

/// Put `ids` into their owners' graveyards by a rule, neither destroyed nor
/// sacrificed: deaths, so an exile-instead applies and no regeneration does
/// (A1.5bk). One that has left already is passed over.
fn bury(state: &mut GameState, ids: &[ObjectId]) -> bool {
    for &id in ids {
        state.put_into_graveyard_dying(id, DeathKind::Other, MoveCause::StateBasedAction);
    }
    !ids.is_empty()
}

/// A rule the pass applies, in the order it applies them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Rule {
    LeavesCombat,
    /// Before the counters cancel. Both are performed at the same time (CR
    /// 704.3), so a creature that dies in this pass dies with the counters it
    /// has now, and what looks back at it sees both kinds (A1.5jc). Pairing
    /// them off changes no toughness, so the deaths are the same either way.
    /// The two after it go before the counters for the same reason.
    CreatureDies,
    PlaneswalkerDies,
    Legends,
    CountersCancel,
    /// After every rule before it that moves an object, so that a token
    /// they sent somewhere ceases to exist in the same pass. Its last-known
    /// information was stored by the move, so Dies / LeavesBattlefield
    /// triggers still see it.
    CeasesToExist,
    ComesOff,
    AuraFallsOff,
    SagaEnds,
    BattleDefeated,
    PlayerLoses,
}

impl Rule {
    const ORDER: [Rule; 11] = [
        Rule::LeavesCombat, Rule::CreatureDies, Rule::PlaneswalkerDies, Rule::Legends,
        Rule::CountersCancel, Rule::CeasesToExist, Rule::ComesOff, Rule::AuraFallsOff, Rule::SagaEnds,
        Rule::BattleDefeated, Rule::PlayerLoses,
    ];

    /// Its numbers in the Comprehensive Rules, and what it is about.
    fn name(self) -> &'static str {
        match self {
            Rule::LeavesCombat => "506.4 in combat but not a creature",
            Rule::CreatureDies => "704.5f/g/h creature to graveyard",
            Rule::CountersCancel => "704.5q +1/+1 & -1/-1 annihilation",
            Rule::PlaneswalkerDies => "704.5i planeswalker loyalty 0",
            Rule::Legends => "704.5j legend rule",
            Rule::CeasesToExist => "704.5d/e token or spell copy in the wrong zone",
            Rule::ComesOff => "704.5n/p attached to what it can't be",
            Rule::AuraFallsOff => "704.5m aura illegally attached / unattached",
            Rule::SagaEnds => "704.5s saga past final chapter",
            Rule::BattleDefeated => "704.5v/w battle defeated",
            Rule::PlayerLoses => "704.5a/b/c player loss",
        }
    }

    /// Do what it says to everything it applies to, as `check` has it or as
    /// it finds it. Did it apply to anything?
    fn apply(self, state: &mut GameState, check: &Check) -> bool {
        match self {
            Rule::LeavesCombat => remove_noncreatures_from_combat(state),
            Rule::CreatureDies => {
                for &(id, kind) in &check.creatures {
                    // CR 614 — the death replacements apply before the move (A1.5bk).
                    state.put_into_graveyard_dying(id, kind, MoveCause::StateBasedAction);
                }
                !check.creatures.is_empty()
            }
            Rule::CountersCancel => annihilate_pt_counters(state),
            Rule::PlaneswalkerDies => bury(state, &check.planeswalkers),
            Rule::Legends => bury(state, &check.legends),
            Rule::CeasesToExist => check_token_ceases_to_exist(state),
            Rule::ComesOff => unattach(state, &check.off),
            Rule::AuraFallsOff => put_fallen_auras_into_graveyards(state, &check.falling),
            Rule::SagaEnds => check_saga_sacrifice(state),
            Rule::BattleDefeated => check_battle_defeat(state),
            Rule::PlayerLoses => check_player_losses(state),
        }
    }
}

/// What the permanent `obj` is now. The rules here read a type, a name and
/// a supertype of any permanent, and more only of a creature, so one that is
/// no creature is not computed when nothing in play changes types.
#[inline]
fn as_it_is<'a>(state: &'a GameState, obj: &'a GameObject) -> CharsView<'a> {
    if state.may_change_types() || obj.is_creature() {
        if let Some(now) = state.characteristics_view(obj.id) { return now; }
    }
    CharsView::Printed(&obj.characteristics)
}

/// The permanents that `applies` to as they are now.
fn permanents<'a>(
    state: &'a GameState, applies: impl Fn(&GameObject, &Characteristics) -> bool + 'a,
) -> impl Iterator<Item = ObjectId> + 'a {
    state.objects.objects_in_zone(Zone::Battlefield)
        .filter(move |obj| applies(obj, &as_it_is(state, obj)))
        .map(|obj| obj.id)
}

/// The first rule that applies to the permanent `obj` by itself, if any;
/// `now` is what it is ([`as_it_is`]).
#[inline]
fn rule_for(state: &GameState, obj: &GameObject, now: &Characteristics) -> Option<Rule> {
    if creature_dies(obj, now).is_some() { return Some(Rule::CreatureDies); }
    if counters_cancel(obj) { return Some(Rule::CountersCancel); }
    if planeswalker_dies(obj, now) { return Some(Rule::PlaneswalkerDies); }
    if must_come_off(state, obj).is_some() { return Some(Rule::ComesOff); }
    if aura_falls_off(state, obj) { return Some(Rule::AuraFallsOff); }
    if saga_is_over(state, obj) { return Some(Rule::SagaEnds); }
    if battle_is_defeated(state, obj, now) { return Some(Rule::BattleDefeated); }
    None
}

/// Tell `found` each rule that applies, in one read-only walk of the board
/// and in no order: for an object, the first that applies to it. `found`
/// says whether to go on. A legend conflict is told even when a pending
/// choice would defer it; the pass then decides.
fn rules_that_apply(
    state: &GameState, mut found: impl FnMut(Rule) -> ControlFlow<()>,
) -> ControlFlow<()> {
    if (0..state.num_players()).any(|p| reason_to_lose(state, p).is_some()) { found(Rule::PlayerLoses)?; }
    if not_creatures_in_combat(state).next().is_some() { found(Rule::LeavesCombat)?; }
    let mut legends: Vec<(PlayerId, SmallString)> = Vec::new();
    for obj in state.objects.iter() {
        if !obj.zone.is_battlefield() {
            if ceases_to_exist(obj) { found(Rule::CeasesToExist)?; }
            continue;
        }
        let now = as_it_is(state, obj);
        if let Some(rule) = rule_for(state, obj, &now) { found(rule)?; }
        legends.extend(legend(obj, &now));
    }
    if legends.len() >= 2 {
        legends.sort_unstable();
        if legends.windows(2).any(|w| w[0] == w[1]) { found(Rule::Legends)?; }
    }
    ControlFlow::Continue(())
}

/// Could no rule in the pass apply? A rule that applies to nothing changes
/// nothing, so a quiet board's pass is a no-op.
fn board_is_quiet(state: &GameState) -> bool {
    rules_that_apply(state, |_| ControlFlow::Break(())).is_continue()
}

/// Non-mutating variant: does any SBA apply right now? Useful as a
/// cheap check ("is resolution pending interruption?") in the engine.
pub fn has_pending_state_based_actions(state: &GameState) -> bool { !board_is_quiet(state) }

/// Diagnostic variant of [`has_pending_state_based_actions`]: returns the
/// CR clause + name of the SBA that [`apply_state_based_actions`] would
/// apply first, or `None` when the state is fully settled. Intended for
/// assertions / fuzz harnesses that want an actionable message, so that a
/// checker asks the engine and keeps no copy of its own.
pub fn pending_state_based_action_kind(state: &GameState) -> Option<&'static str> {
    let mut first: Option<Rule> = None;
    let _ = rules_that_apply(state, |rule| {
        first = Some(first.map_or(rule, |f| f.min(rule)));
        ControlFlow::Continue(())
    });
    first.map(Rule::name)
}

// =============================================================================
// 704.5a / 704.5b / 704.5c — player losses
// =============================================================================

/// Why player `p` loses now, if they do.
fn reason_to_lose(state: &GameState, p: PlayerId) -> Option<LoseReason> {
    let player = state.player(p);
    if player.has_lost {
        None
    } else if player.life <= 0 {
        Some(LoseReason::LifeZero)
    } else if player.has_drawn_from_empty_library {
        Some(LoseReason::Decked)
    } else if player.poison_counters >= 10 {
        Some(LoseReason::PoisonCounters)
    } else {
        None
    }
}

fn check_player_losses(state: &mut GameState) -> bool {
    let mut any = false;
    for p in 0..state.num_players() {
        if let Some(reason) = reason_to_lose(state, p) {
            state.player_mut(p).has_lost = true;
            state.emit(GameEvent::PlayerLoses { player: p, reason });
            any = true;
        }
    }
    any
}

// =============================================================================
// 704.5f / 704.5g / 704.5h — creature to graveyard
// =============================================================================

/// How `obj` dies now, if it is a creature that does. Toughness 0 or less
/// puts it into its owner's graveyard without destroying it (CR 704.5f), so
/// no regeneration shield applies and indestructible doesn't help. Lethal
/// damage (704.5g) and any damage from a source with deathtouch (704.5h,
/// 702.2b) destroy it, unless it is indestructible (702.12b).
///
/// Deathtouch asks for no marked damage: a source that also has wither or
/// infect deals its damage as -1/-1 counters (120.3d), and the creature is
/// destroyed all the same (A1.5jx). The flag is set only by damage that was
/// dealt (`deal_damage`) and cleared with the damage, at cleanup or on
/// regeneration.
#[inline]
fn creature_dies(obj: &GameObject, now: &Characteristics) -> Option<DeathKind> {
    if !now.types.is_creature() { return None; }
    let Some(PtValue::Fixed(toughness)) = now.toughness else { return None };
    if toughness <= 0 { return Some(DeathKind::Other); }
    let destroyed = (obj.damage_marked as i32) >= toughness
        || obj.has_deathtouch_damage;
    (destroyed && !now.keywords.contains(&crate::effects::KeywordAbility::Indestructible))
        .then_some(DeathKind::Destruction)
}

/// The creatures that die now, in id order.
fn dying_creatures(state: &GameState) -> Vec<(ObjectId, DeathKind)> {
    let mut dying: Vec<(ObjectId, DeathKind)> = state.objects.objects_in_zone(Zone::Battlefield)
        .filter_map(|obj| Some((obj.id, creature_dies(obj, &as_it_is(state, obj))?)))
        .collect();
    dying.sort_by_key(|&(id, _)| id);
    dying
}

// =============================================================================
// 506.4 — a permanent that stops being a creature leaves combat
// =============================================================================

/// The attacking and blocking permanents that aren't creatures now.
fn not_creatures_in_combat(state: &GameState) -> impl Iterator<Item = ObjectId> + '_ {
    state.combat.iter()
        .flat_map(|c| c.attackers.iter().map(|a| a.object_id).chain(c.blockers.iter().map(|b| b.object_id)))
        .filter(|&id| !state.is_creature_now(id))
}

/// CR 506.4: an attacking or blocking permanent that stops being a creature
/// (its animation ends, say) is removed from combat. Checked with the SBAs,
/// before any player next gets priority; an attacker it was blocking stays
/// blocked (CR 506.4c).
fn remove_noncreatures_from_combat(state: &mut GameState) -> bool {
    let mut gone: Vec<ObjectId> = not_creatures_in_combat(state).collect();
    gone.sort_unstable();
    gone.dedup();
    for &id in &gone {
        state.remove_from_combat(id);
    }
    !gone.is_empty()
}

// =============================================================================
// 704.5i — planeswalker loyalty = 0
// =============================================================================

fn planeswalker_dies(obj: &GameObject, now: &Characteristics) -> bool {
    now.types.is_planeswalker() && planeswalker_loyalty(obj) <= 0
}

/// The planeswalkers put into a graveyard now, in id order.
fn dying_planeswalkers(state: &GameState) -> Vec<ObjectId> {
    let mut dying: Vec<ObjectId> = permanents(state, planeswalker_dies).collect();
    dying.sort_unstable();
    dying
}

/// Current loyalty of a planeswalker object = Loyalty counter count.
/// Returns 0 for non-planeswalkers.
///
/// CR 113.3c — a PW enters the battlefield with Loyalty counters
/// equal to its printed loyalty; afterwards, loyalty = counter count.
/// `Characteristics.loyalty` is only the *printed* starting value,
/// used by [`crate::state::GameState::after_enter_battlefield`] to
/// seed the ETB counter placement. Once on the battlefield the
/// counter count is the sole source of truth; `+N:` / `−N:` costs
/// modify the counter count via place_counters / remove_counters and
/// the CR 704.5i check reads the counter count directly here.
fn planeswalker_loyalty(obj: &GameObject) -> i32 {
    obj.count_counters(CounterKind::Loyalty) as i32
}

// =============================================================================
// 704.5j — legend rule
// =============================================================================

/// CR 704.5j — if a player controls two or more legendary permanents
/// with the same name, "that player chooses one of them, and the rest
/// are put into their owners' graveyards."
///
/// Asks about the first such group ([`ChoiceKind::PickCards`]: which one to
/// keep), leaving out what is `going` by the answers this check has had
/// already. Did it ask? [`answer_legend_rule`] takes the answer and goes on.
///
/// [`ChoiceKind::PickCards`]: crate::actions::ChoiceKind
///
/// [`legend`] says which permanents count as the same.
fn ask_legend_rule(state: &mut GameState, going: &[ObjectId]) -> bool {
    use std::collections::BTreeMap;

    // `pending_choice` is a single slot: if a resolver's choice is already
    // pending when this pass runs (a tutor that put a second same-name
    // legendary onto the battlefield mid-sequence; found by the random-game
    // harness), the question waits for the pass after that answer. Deaths
    // don't.
    if state.pending_choice.is_some() { return false; }

    // Sorted by (controller, name), so which group comes first is the same
    // on every run.
    let mut groups: BTreeMap<(PlayerId, SmallString), Vec<ObjectId>> = BTreeMap::new();
    for obj in state.objects.objects_in_zone(Zone::Battlefield) {
        if going.contains(&obj.id) { continue; }
        if let Some(key) = legend(obj, &as_it_is(state, obj)) { groups.entry(key).or_default().push(obj.id); }
    }
    let Some(((controller, _), mut ids)) = groups.into_iter().find(|(_, ids)| ids.len() >= 2)
        else { return false };
    ids.sort_unstable();
    state.push_pending_choice(
        controller,
        crate::actions::ChoiceContext::Sba,
        crate::actions::ChoiceKind::PickCards { candidates: ids, min: 1, max: 1 },
    );
    if !going.is_empty() {
        state.pending_choice_follow_up =
            Some(crate::actions::ChoiceFollowUp::LegendRule { going: going.to_vec() });
    }
    true
}

/// The legend rule's question is answered: of `candidates`, `kept` stays.
/// Go on with the check that asked it, with the next question or, after the
/// last one, with everything the check does.
pub(crate) fn answer_legend_rule(state: &mut GameState, candidates: &[ObjectId], kept: &[ObjectId]) {
    let mut going = match state.pending_choice_follow_up.take() {
        None => Vec::new(),
        Some(crate::actions::ChoiceFollowUp::LegendRule { going }) => going,
        Some(other) => panic!("the legend rule's question: unexpected follow-up {other:?}"),
    };
    going.extend(candidates.iter().copied().filter(|id| !kept.contains(id)));
    apply_state_based_actions_pass(state, going);
}

/// For a permanent that is legendary now, what no other may share with it:
/// its controller and its name.
fn legend(obj: &GameObject, now: &Characteristics) -> Option<(PlayerId, SmallString)> {
    now.supertypes.is_legendary().then_some((obj.controller, now.name))
}

// =============================================================================
// 704.5q — +1/+1 / -1/-1 annihilation
// =============================================================================

fn counters_cancel(obj: &GameObject) -> bool {
    obj.has_counter(CounterKind::PlusOnePlusOne) && obj.has_counter(CounterKind::MinusOneMinusOne)
}

fn annihilate_pt_counters(state: &mut GameState) -> bool {
    let ids: Vec<ObjectId> = state.objects.objects_in_zone(Zone::Battlefield)
        .filter(|o| counters_cancel(o))
        .map(|o| o.id)
        .collect();

    if ids.is_empty() { return false; }
    let mut any = false;
    for id in ids {
        let pairs = state.objects.get_mut(id)
            .map(|o| o.annihilate_pt_counters())
            .unwrap_or(0);
        if pairs > 0 {
            state.emit(GameEvent::CounterRemoved {
                object_id: id,
                kind: CounterKind::PlusOnePlusOne,
                count: pairs,
            });
            state.emit(GameEvent::CounterRemoved {
                object_id: id,
                kind: CounterKind::MinusOneMinusOne,
                count: pairs,
            });
            any = true;
        }
    }
    any
}

// =============================================================================
// 704.5d — tokens cease to exist in zones other than the battlefield
// =============================================================================

/// CR 704.5d, 704.5e — a token anywhere but the battlefield ceases to
/// exist, and so does a copy of a spell anywhere but the stack (one that
/// resolved onto the battlefield has become a token).
fn ceases_to_exist(o: &GameObject) -> bool {
    !o.zone.is_battlefield()
        && (o.is_token || (o.is_spell_copy && o.zone != crate::zones::Zone::Stack))
}

/// CR 704.5d — a token not on the battlefield ceases to exist. This
/// runs after every zone-movement SBA in the same loop pass so a
/// token that dies / gets exiled / is bounced is removed from the
/// arena before the next pass sees it. LKI was already captured by
/// the zone move (CR 603.10), so dies / leaves-the-battlefield
/// triggers read the pre-cease state normally.
fn check_token_ceases_to_exist(state: &mut GameState) -> bool {
    let to_remove: Vec<ObjectId> = state.objects.iter()
        .filter(|o| ceases_to_exist(o))
        .map(|o| o.id)
        .collect();
    if to_remove.is_empty() { return false; }
    for id in to_remove {
        if let Some(obj) = state.objects.remove(id) {
            if let crate::zones::Zone::Library(p) = obj.zone {
                state.player_mut(p).library_top_to_bottom.retain(|&o| o != id);
            }
        }
    }
    true
}

// =============================================================================
// 704.5n, 704.5p — attached to what it can't be attached to
// =============================================================================

/// What `obj` has to come off, if anything: it is on the battlefield and
/// attached to something that has left, or that it can't be attached to. It
/// stays on the battlefield, unattached (CR 704.5n, 704.5p). An Aura goes to
/// the graveyard instead ([`aura_falls_off`]).
///
/// Whether the host is a legal one is asked as [`can_be_attached`] has it.
#[inline]
fn must_come_off(state: &GameState, obj: &GameObject) -> Option<ObjectId> {
    if !obj.zone.is_battlefield() || obj.characteristics.is_aura { return None; }
    let host = obj.attached_to?;
    (!can_be_attached(state, obj, host)).then_some(host)
}

/// May `attachment` be attached to `host`, and so stay on it? An Aura goes on
/// what its enchant ability allows (CR 303.4c), an Equipment on a creature
/// (CR 301.5), a Fortification on a land (CR 301.6). An effect that would
/// attach it to anything else doesn't move it (CR 701.3b), which is why
/// `Effect::Attach` asks here too.
pub(crate) fn can_be_attached(state: &GameState, attachment: &GameObject, host: ObjectId) -> bool {
    let c = &attachment.characteristics;
    state.objects.get(host).is_some_and(|h| h.zone.is_battlefield())
        && if c.is_aura {
            !state.is_protected_from_attachment(host, attachment.id)
                && enchant_ability_allows(state, attachment, host)
        } else if c.is_fortification {
            is_legal_fortification_target(state, host)
        } else {
            !is_equipment(attachment) || is_legal_equipment_target(state, attachment.id, host)
        }
}

/// Every attachment that has to come off, with what it is on.
fn coming_off(state: &GameState) -> Vec<(ObjectId, ObjectId)> {
    state.objects.iter().filter_map(|o| Some((o.id, must_come_off(state, o)?))).collect()
}

/// Take off what [`coming_off`] found when this check began. All the actions
/// of a check happen at once (CR 704.3), so an Equipment whose creature dies
/// in this one is still attached, and comes off in the next.
fn unattach(state: &mut GameState, coming_off: &[(ObjectId, ObjectId)]) -> bool {
    let mut any = false;
    for &(id, host) in coming_off {
        // It may have left the battlefield itself since.
        let Some(obj) = state.objects.get_mut(id) else { continue; };
        obj.detach();
        if let Some(holder) = state.objects.get_mut(host) {
            holder.attachments.retain(|&a| a != id);
        }
        state.emit(GameEvent::Detached { equipment_or_aura: id, from: host });
        state.refresh_control_from(id);
        any = true;
    }
    any
}

/// Is `attachment`, which is attached to something or about to be, an
/// Equipment? Told heuristically: it is an artifact and neither an
/// enchantment nor a Fortification.
pub(crate) fn is_equipment(attachment: &GameObject) -> bool {
    let c = &attachment.characteristics;
    c.types.is_artifact() && !c.types.is_enchantment() && !c.is_fortification
}

fn is_legal_equipment_target(state: &GameState, equip_id: ObjectId, target: ObjectId) -> bool {
    state.objects.get(target).is_some_and(|t| t.zone.is_battlefield())
        && state.is_creature_now(target)
        && !state.is_protected_from_attachment(target, equip_id)
}

fn is_legal_fortification_target(state: &GameState, target: ObjectId) -> bool {
    state.objects.get(target).is_some_and(|t|
        t.zone.is_battlefield() && state.types_now(t).is_land())
}

// =============================================================================
// 704.5m — Aura attached to an illegal object or unattached
// =============================================================================

/// CR 303.4c, 704.5m — an Aura is put into its owner's graveyard if it is
/// attached to something it can't enchant, or to nothing. Detection rides on
/// the [`Characteristics::is_aura`] flag and on [`Characteristics::enchant`],
/// both set by [`crate::registry::CardRegistry::register`], which lets this
/// check stay registry-free.
///
/// Its host is legal while it is on the battlefield, has no protection from
/// the Aura, and is what the enchant ability asks for ([`can_be_attached`]).
fn aura_falls_off(state: &GameState, obj: &GameObject) -> bool {
    obj.characteristics.is_aura && obj.zone.is_battlefield()
        && !obj.attached_to.is_some_and(|host| can_be_attached(state, obj, host))
}

/// Every Aura to put into a graveyard.
fn falling_off(state: &GameState) -> Vec<ObjectId> {
    state.objects.iter().filter(|o| aura_falls_off(state, o)).map(|o| o.id).collect()
}

/// Put what [`falling_off`] found when this check began into the graveyard.
/// An Aura that a creature dying in this check makes legal goes all the same,
/// and one that it makes illegal goes in the next (CR 704.3).
fn put_fallen_auras_into_graveyards(state: &mut GameState, falling: &[ObjectId]) -> bool {
    let mut any = false;
    for &id in falling {
        // It may have left the battlefield itself since.
        if !state.objects.get(id).is_some_and(|o| o.zone.is_battlefield()) { continue; }
        // Through the death replacements as a non-destruction move: the
        // replacement's own condition decides whether it applies to an
        // Aura (A1.5bk).
        state.put_into_graveyard_dying(
            id, crate::replacement::DeathKind::Other, MoveCause::StateBasedAction);
        any = true;
    }
    any
}

/// CR 303.4g: is there an object or a player that `aura` could enchant if it
/// entered the battlefield under `controller`'s control? What its enchant
/// ability asks for decides, wherever that is (a creature on the
/// battlefield, a card in a graveyard), and protection from the Aura rules
/// an object out. True for an Aura whose enchant ability is not recorded:
/// nothing says it has nowhere to go.
///
/// Which of them it then enchants is its controller's choice (CR 303.4f),
/// which the engine does not offer yet: the Aura enters attached to
/// nothing and is put into its owner's graveyard (CR 704.5m).
pub(crate) fn has_something_to_enchant(state: &GameState, aura: &GameObject, controller: PlayerId) -> bool {
    let Some(enchant) = aura.characteristics.enchant.as_deref() else { return true; };
    let can_enchant = |host: &GameObject| host.id != aura.id
        && enchant.controller.is_none_or(|c| c.matches(host.controller, controller))
        && enchant.filter.matches(&TargetChoice::Object(host.id), state, aura.id, controller)
        && !state.is_protected_from_attachment(host.id, aura.id);
    state.objects.iter().any(can_enchant)
        || (0..state.num_players() as PlayerId)
            .any(|p| enchant.filter.matches(&TargetChoice::Player(p), state, aura.id, controller))
}

/// Does the enchant ability of `aura`, if it has one, let it enchant `host`
/// (CR 303.4c, 702.5a)? "You" is the controller of the Aura (CR 109.5,
/// 303.4e). It asks what `host` is now, through the layers. That it can't be
/// a target, by hexproof or shroud, is no matter: an enchant ability targets
/// only as the Aura is cast.
fn enchant_ability_allows(state: &GameState, aura: &GameObject, host: ObjectId) -> bool {
    let Some(enchant) = aura.characteristics.enchant.as_deref() else { return true; };
    enchant.controller.is_none_or(|c| state.objects.get(host).is_some_and(|h| c.matches(h.controller, aura.controller)))
        && enchant.filter.matches(&TargetChoice::Object(host), state, aura.id, aura.controller)
}

// =============================================================================
// 704.5s — Saga sacrificed after the final chapter ability leaves the stack
// =============================================================================

/// CR 715.4, 704.5s — a Saga with chapter abilities whose lore counters have
/// reached its final chapter number is sacrificed, unless it is the source of
/// a chapter ability that has triggered but not yet left the stack. One that
/// has turned into something else has no final chapter number, and one that
/// has lost its abilities, or its printed ones, has no chapter ability.
fn saga_is_over(state: &GameState, obj: &GameObject) -> bool {
    let Some(last) = obj.characteristics.saga_final_chapter else { return false };
    obj.count_counters(CounterKind::Lore) >= last
        && !state.has_lost_all_abilities(obj.id)
        && state.has_printed_abilities(obj.id)
        && !chapter_ability_waits(state, obj.id, last)
}

/// Has a chapter ability of `saga` triggered and not yet left the stack? It
/// may be on the stack, queued to be put there, or not collected yet:
/// state-based actions are checked before triggers are looked for, so the
/// counter that reaches the last chapter is still only an event the first
/// time round. One that is resolving with a question open is not looked for:
/// the pass stops at a pending choice before it comes to the Sagas.
fn chapter_ability_waits(state: &GameState, saga: ObjectId, last: u32) -> bool {
    use crate::stack::StackEntryKind;
    use crate::types::CounterKind::Lore;
    let lore_on_it = |e: &GameEvent|
        matches!(e, GameEvent::CounterAdded { object_id, kind: Lore, .. } if *object_id == saga);
    let chapter = |e: &crate::stack::StackEntry| e.source == saga
        && matches!(&e.kind, StackEntryKind::TriggeredAbility { trigger_event, .. }
            if lore_on_it(trigger_event));
    state.stack.iter().any(chapter)
        || state.pending_trigger_queue.iter()
            .any(|t| t.source == saga && lore_on_it(&t.trigger_event))
        || state.event_log.get(state.trigger_event_cursor..).unwrap_or_default().iter()
            .any(|e| lore_on_it(e)
                && matches!(e, GameEvent::CounterAdded { before, .. } if *before < last))
}

fn check_saga_sacrifice(state: &mut GameState) -> bool {
    let to_sacrifice: Vec<(ObjectId, PlayerId)> = state.objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|obj| saga_is_over(state, obj))
        .map(|obj| (obj.id, obj.controller))
        .collect();
    if to_sacrifice.is_empty() { return false; }
    for (id, controller) in to_sacrifice {
        if state.objects.get(id).is_none() { continue; }
        // Emit the sacrifice event (CR 701.16) so "whenever you
        // sacrifice an enchantment / a permanent" triggers see it,
        // then route the card to graveyard.
        state.emit(GameEvent::Sacrifice { player: controller, object_id: id });
        state.put_into_graveyard_dying(
            id, crate::replacement::DeathKind::Other, MoveCause::StateBasedAction);
    }
    true
}

// =============================================================================
// 704.5v, 704.5w — Battle with no defense counters is defeated
// =============================================================================

/// CR 704.5v — "If a Siege battle has defense 0 and it isn't the source of
/// an ability that has triggered but not yet left the stack, it's put into
/// its owner's /// graveyard." Damage to a battle removes defense counters (CR 310.8,
/// handled in `combat::deal_damage`), so this is how a battle leaves
/// the battlefield once defeated.
///
/// CR 310.11 — a defeated battle is cast transformed (its back face). This
/// is modeled as an in-place transform (see the loop below): the back-face
/// permanent stays on the battlefield under its controller and its
/// face-gated abilities + SelfTransforms{to_face:1} triggers fire. (The
/// "may cast / from exile / fresh ETB" timing nuance is simplified to a
/// mandatory transform; battles without a back face still go to the
/// graveyard.) One with an ability waiting stays, so that its own ETB or
/// attack trigger isn't skipped by an early defeat.
#[inline]
fn battle_is_defeated(state: &GameState, obj: &GameObject, now: &Characteristics) -> bool {
    now.types.is_battle()
        && obj.count_counters(CounterKind::Defense) == 0
        && !has_ability_waiting(state, obj.id)
}

/// Is `id` the source of an ability on the stack, or of one that has
/// triggered and is still to be put there?
fn has_ability_waiting(state: &GameState, id: ObjectId) -> bool {
    state.stack.iter().any(|e| e.source == id)
        || state.pending_trigger_queue.iter().any(|t| t.source == id)
}

fn check_battle_defeat(state: &mut GameState) -> bool {
    let to_defeat: Vec<ObjectId> =
        permanents(state, |obj, now| battle_is_defeated(state, obj, now)).collect();
    if to_defeat.is_empty() { return false; }
    for id in to_defeat {
        // CR 310.11 — a defeated Siege is cast transformed (its back face).
        // Modeled as an in-place transform: the back-face permanent stays on
        // the battlefield under its controller, firing SelfTransforms{to_face:1}
        // (the back-face's abilities are face-gated to face 1). Battles with no
        // seeded back face fall back to the graveyard (CR 704.5v).
        let has_back = state.objects.get(id)
            .is_some_and(|o| o.back_face_characteristics.is_some());
        if has_back {
            crate::effects::Effect::Transform { target: id }.execute(state);
        } else {
            // Through the death replacements as a non-destruction move;
            // the replacement's condition decides (A1.5bk).
            state.put_into_graveyard_dying(
                id, crate::replacement::DeathKind::Other, MoveCause::StateBasedAction);
        }
    }
    true
}

// =============================================================================
// Game result
// =============================================================================

/// Apply the "last player standing wins / universal draw" rule.
/// Called after each SBA pass, and directly after a concession so a
/// pending resolution choice cannot delay the end of the game.
pub(crate) fn update_game_result(state: &mut GameState) {
    if state.result.is_some() { return; }
    let alive: Vec<PlayerId> = (0..state.num_players())
        .filter(|&p| !state.player(p).has_lost)
        .collect();
    if alive.is_empty() {
        state.result = Some(GameResult::Draw);
    } else if alive.len() == 1 {
        let winner = alive[0];
        state.result = Some(GameResult::Win(winner));
        state.emit(GameEvent::PlayerWins { player: winner });
    }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mana::ManaCost;

    fn applies(state: &GameState, rule: Rule) -> bool {
        rules_that_apply(state, |r| if r == rule { ControlFlow::Break(()) } else { ControlFlow::Continue(()) })
            .is_break()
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

    fn put_creature(s: &mut GameState, owner: PlayerId, zone: Zone, p: i32, t: i32)
        -> ObjectId
    {
        let id = s.allocate_object_id();
        let mut obj = GameObject::new(id, owner, zone, 1, creature_chars(p, t));
        obj.controller = owner;
        s.objects.insert(obj);
        id
    }

    /// A copy of a spell that is neither on the stack nor on the
    /// battlefield ceases to exist. The pass removed it, but the walk
    /// that decides whether to run the pass looked for tokens only, so on
    /// an otherwise quiet board the copy stayed (roadmap A1.5ha).
    #[test]
    fn a_spell_copy_off_the_stack_ceases_to_exist_on_a_quiet_board() {
        let mut s = GameState::new(2, 0);
        let stray = put_creature(&mut s, 0, Zone::Graveyard(0), 2, 2);
        s.objects.get_mut(stray).unwrap().is_spell_copy = true;
        let on_the_stack = put_creature(&mut s, 0, Zone::Stack, 2, 2);
        s.objects.get_mut(on_the_stack).unwrap().is_spell_copy = true;
        assert!(!board_is_quiet(&s), "a copy in a graveyard is something to do");
        assert_eq!(apply_state_based_actions(&mut s), 1);
        assert!(s.objects.get(stray).is_none(), "the copy in the graveyard is gone");
        assert!(s.objects.get(on_the_stack).is_some(), "the one on the stack stays");
        assert!(board_is_quiet(&s));
    }

    fn put_pw(s: &mut GameState, owner: PlayerId, loyalty: i32) -> ObjectId {
        let id = s.allocate_object_id();
        let chars = Characteristics {
            types: TypeLine::PLANESWALKER.into(),
            loyalty: Some(loyalty),
            ..Default::default()
        };
        let mut obj = GameObject::new(id, owner, Zone::Battlefield, 1, chars);
        obj.controller = owner;
        s.objects.insert(obj);
        id
    }

    fn put_legendary_creature(
        s: &mut GameState,
        owner: PlayerId,
        name: SmallString,
    ) -> ObjectId {
        let id = s.allocate_object_id();
        let chars = Characteristics {
            name,
            types: TypeLine::CREATURE.into(),
            supertypes: SupertypeSet::new().with(SupertypeSet::LEGENDARY),
            power: Some(PtValue::Fixed(3)),
            toughness: Some(PtValue::Fixed(3)),
            ..Default::default()
        };
        let mut obj = GameObject::new(id, owner, Zone::Battlefield, 1, chars);
        obj.controller = owner;
        s.objects.insert(obj);
        id
    }

    // --- 704.5a / b / c: player loss ---------------------------------------

    #[test]
    fn life_zero_loses_the_game() {
        let mut s = GameState::new(2, 0);
        s.player_mut(0).life = 0;
        apply_state_based_actions(&mut s);
        assert!(s.player(0).has_lost);
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::PlayerLoses { player: 0, reason: LoseReason::LifeZero })));
    }

    #[test]
    fn negative_life_also_loses() {
        let mut s = GameState::new(2, 0);
        s.player_mut(0).life = -3;
        apply_state_based_actions(&mut s);
        assert!(s.player(0).has_lost);
    }

    #[test]
    fn decked_player_loses() {
        let mut s = GameState::new(2, 0);
        s.player_mut(0).has_drawn_from_empty_library = true;
        apply_state_based_actions(&mut s);
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::PlayerLoses { reason: LoseReason::Decked, .. })));
    }

    #[test]
    fn poison_ten_loses() {
        let mut s = GameState::new(2, 0);
        s.player_mut(0).poison_counters = 10;
        apply_state_based_actions(&mut s);
        assert!(s.player(0).has_lost);
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::PlayerLoses { reason: LoseReason::PoisonCounters, .. })));
    }

    #[test]
    fn poison_nine_does_not_lose() {
        let mut s = GameState::new(2, 0);
        s.player_mut(0).poison_counters = 9;
        apply_state_based_actions(&mut s);
        assert!(!s.player(0).has_lost);
    }

    // --- 704.5f / g: creature graveyard ------------------------------------

    #[test]
    fn creature_with_zero_toughness_dies() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 1);
        // Put a -1/-1 counter on it → effective toughness 0.
        s.objects.get_mut(c).unwrap().add_counters(CounterKind::MinusOneMinusOne, 1);
        apply_state_based_actions(&mut s);
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1);
        assert_eq!(s.zone_count(Zone::Battlefield), 0);
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::Dies { object_id } if *object_id == c)));
    }

    #[test]
    fn creature_with_lethal_damage_dies() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        s.objects.get_mut(c).unwrap().mark_damage(2);
        apply_state_based_actions(&mut s);
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1);
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::Dies { object_id } if *object_id == c)));
    }

    #[test]
    fn creature_below_lethal_survives() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 3);
        s.objects.get_mut(c).unwrap().mark_damage(2);
        apply_state_based_actions(&mut s);
        assert_eq!(s.objects.get(c).unwrap().zone, Zone::Battlefield);
    }

    #[test]
    fn indestructible_survives_lethal_damage() {
        use crate::effects::KeywordAbility;
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        s.objects.get_mut(c).unwrap().characteristics.keywords
            .push(KeywordAbility::Indestructible);
        s.objects.get_mut(c).unwrap().mark_damage(20);
        apply_state_based_actions(&mut s);
        assert_eq!(s.objects.get(c).unwrap().zone, Zone::Battlefield);
    }

    #[test]
    fn indestructible_survives_deathtouch_damage() {
        use crate::effects::KeywordAbility;
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        s.objects.get_mut(c).unwrap().characteristics.keywords
            .push(KeywordAbility::Indestructible);
        s.objects.get_mut(c).unwrap().mark_damage(1);
        s.objects.get_mut(c).unwrap().has_deathtouch_damage = true;
        apply_state_based_actions(&mut s);
        assert_eq!(s.objects.get(c).unwrap().zone, Zone::Battlefield);
    }

    #[test]
    fn indestructible_still_dies_to_zero_toughness() {
        use crate::effects::KeywordAbility;
        use crate::layers::{ContinuousEffect, ContinuousEffectKind, Layer, Duration};
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        s.objects.get_mut(c).unwrap().characteristics.keywords
            .push(KeywordAbility::Indestructible);
        // Drop toughness to 0 via a -2/-2 pump.
        s.add_continuous_effect(ContinuousEffect {
            source: 0,
            layer: Layer::L7cPTModifying,
            timestamp: 0,
            duration: Duration::Permanent,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::PumpTarget {
                target: c, power: 0, toughness: -2,
            },
        });
        apply_state_based_actions(&mut s);
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1);
        assert_eq!(s.zone_count(Zone::Battlefield), 0);
    }

    // --- 704.5i: planeswalker ----------------------------------------------

    #[test]
    fn planeswalker_zero_loyalty_goes_to_graveyard() {
        let mut s = GameState::new(2, 0);
        let pw = put_pw(&mut s, 0, 0);
        apply_state_based_actions(&mut s);
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1);
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::Dies { object_id } if *object_id == pw)));
    }

    #[test]
    fn planeswalker_with_loyalty_counters_survives() {
        let mut s = GameState::new(2, 0);
        let pw = put_pw(&mut s, 0, 0);
        // Add 3 loyalty counters; base 0 + 3 = 3 total loyalty.
        s.objects.get_mut(pw).unwrap().add_counters(CounterKind::Loyalty, 3);
        apply_state_based_actions(&mut s);
        assert_eq!(s.objects.get(pw).unwrap().zone, Zone::Battlefield);
    }

    // --- 704.5j: legend rule -----------------------------------------------

    /// Legend rule now yields a `PickCards` choice; the SBA loop
    /// breaks out with `pending_choice` set, waiting for the agent.
    #[test]
    fn legend_rule_pushes_pick_cards_choice() {
        use crate::actions::{ChoiceContext, ChoiceKind};
        let mut s = GameState::new(2, 0);
        let name = s.players[0].id as SmallString;
        let first = put_legendary_creature(&mut s, 0, name);
        let second = put_legendary_creature(&mut s, 0, name);
        let third = put_legendary_creature(&mut s, 0, name);

        apply_state_based_actions(&mut s);
        let pc = s.pending_choice.as_ref()
            .expect("legend rule should have pushed a choice");
        assert_eq!(pc.choosing_player, 0);
        assert!(matches!(pc.context, ChoiceContext::Sba));
        match &pc.kind {
            ChoiceKind::PickCards { candidates, min, max } => {
                assert_eq!(*min, 1);
                assert_eq!(*max, 1);
                assert_eq!(candidates, &vec![first, second, third]);
            }
            other => panic!("expected PickCards, got {other:?}"),
        }
        // No graveyard movement until the agent answers.
        assert_eq!(s.objects.get(first).unwrap().zone, Zone::Battlefield);
        assert_eq!(s.objects.get(second).unwrap().zone, Zone::Battlefield);
        assert_eq!(s.objects.get(third).unwrap().zone, Zone::Battlefield);
    }

    #[test]
    fn sba_pass_defers_while_a_choice_is_pending() {
        use crate::actions::{ChoiceContext, ChoiceKind};
        let mut s = GameState::new(2, 0);
        let name = s.players[0].id as SmallString;
        put_legendary_creature(&mut s, 0, name);
        put_legendary_creature(&mut s, 0, name);
        // A resolution choice is already pending (e.g. a tutor's pick)
        // when SBAs run — the legend rule must NOT double-push into the
        // single-slot pending_choice (found by the random-game harness).
        // The rest of the pass still runs (deaths, losses, game result).
        s.push_pending_choice(0, ChoiceContext::ResolvingStack(999),
            ChoiceKind::YesNo { prompt: 0 });
        apply_state_based_actions(&mut s);
        // Still the ORIGINAL choice, not a legend-rule PickCards.
        assert!(matches!(s.pending_choice.as_ref().unwrap().kind,
            ChoiceKind::YesNo { .. }));
        // Once the choice clears, the deferred legend rule fires.
        s.pending_choice = None;
        apply_state_based_actions(&mut s);
        assert!(matches!(s.pending_choice.as_ref().unwrap().kind,
            ChoiceKind::PickCards { .. }));
    }

    #[test]
    fn legend_rule_ignores_different_names() {
        let mut s = GameState::new(2, 0);
        let name_a = 1 as SmallString;
        let name_b = 2 as SmallString;
        let a = put_legendary_creature(&mut s, 0, name_a);
        let b = put_legendary_creature(&mut s, 0, name_b);
        apply_state_based_actions(&mut s);
        assert_eq!(s.objects.get(a).unwrap().zone, Zone::Battlefield);
        assert_eq!(s.objects.get(b).unwrap().zone, Zone::Battlefield);
    }

    #[test]
    fn legend_rule_ignores_different_controllers() {
        let mut s = GameState::new(2, 0);
        let name = 5 as SmallString;
        let mine = put_legendary_creature(&mut s, 0, name);
        let theirs = put_legendary_creature(&mut s, 1, name);
        apply_state_based_actions(&mut s);
        assert_eq!(s.objects.get(mine).unwrap().zone, Zone::Battlefield);
        assert_eq!(s.objects.get(theirs).unwrap().zone, Zone::Battlefield);
    }

    // --- 704.5q: +1/+1 / -1/-1 annihilation --------------------------------

    #[test]
    fn annihilation_removes_matching_pairs() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        s.objects.get_mut(c).unwrap().add_counters(CounterKind::PlusOnePlusOne, 3);
        s.objects.get_mut(c).unwrap().add_counters(CounterKind::MinusOneMinusOne, 2);
        apply_state_based_actions(&mut s);
        let obj = s.objects.get(c).unwrap();
        assert_eq!(obj.count_counters(CounterKind::PlusOnePlusOne), 1);
        assert_eq!(obj.count_counters(CounterKind::MinusOneMinusOne), 0);
    }

    #[test]
    fn annihilation_does_not_apply_with_only_one_kind() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        s.objects.get_mut(c).unwrap().add_counters(CounterKind::PlusOnePlusOne, 2);
        apply_state_based_actions(&mut s);
        assert_eq!(s.objects.get(c).unwrap()
            .count_counters(CounterKind::PlusOnePlusOne), 2);
    }

    // --- Game-over detection ----------------------------------------------

    #[test]
    fn sole_survivor_wins() {
        let mut s = GameState::new(2, 0);
        s.player_mut(1).life = 0;
        apply_state_based_actions(&mut s);
        assert_eq!(s.result, Some(GameResult::Win(0)));
        assert!(s.event_log.iter().any(|e|
            matches!(e, GameEvent::PlayerWins { player: 0 })));
    }

    #[test]
    fn both_losing_simultaneously_is_draw() {
        let mut s = GameState::new(2, 0);
        s.player_mut(0).life = 0;
        s.player_mut(1).life = 0;
        apply_state_based_actions(&mut s);
        assert_eq!(s.result, Some(GameResult::Draw));
    }

    #[test]
    fn three_player_last_standing_wins() {
        let mut s = GameState::new(3, 0);
        s.player_mut(0).life = 0;
        s.player_mut(2).life = 0;
        apply_state_based_actions(&mut s);
        assert_eq!(s.result, Some(GameResult::Win(1)));
    }

    // --- Idempotence / cascade ---------------------------------------------

    #[test]
    fn sba_is_idempotent_when_settled() {
        let mut s = GameState::new(2, 0);
        put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        assert_eq!(apply_state_based_actions(&mut s), 0);
        // Second call produces nothing further.
        assert_eq!(apply_state_based_actions(&mut s), 0);
    }

    // --- 704.5d: tokens cease to exist -------------------------------------

    /// A token in a non-battlefield zone ceases to exist in the same
    /// SBA loop pass as the zone move that put it there. Simulates a
    /// dying token: put the 1/1 token on the battlefield with lethal
    /// damage pre-marked, call SBAs once, expect both the move and
    /// the cease in a single iteration pair.
    #[test]
    fn token_dies_and_ceases_to_exist_in_one_sba_call() {
        let mut s = GameState::new(2, 0);
        let t = put_creature(&mut s, 0, Zone::Battlefield, 1, 1);
        s.objects.get_mut(t).unwrap().is_token = true;
        s.objects.get_mut(t).unwrap().damage_marked = 1;

        apply_state_based_actions(&mut s);

        assert!(s.objects.get(t).is_none()
            && s.objects.iter().find(|o| o.id == t + 1).is_none(),
            "token removed from arena entirely after dying");
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 0,
            "no token residue in graveyard");
        assert_eq!(s.zone_count(Zone::Battlefield), 0);
    }

    /// A non-token creature with the same setup goes to the graveyard
    /// and stays there. Negative control for the token-cease SBA.
    #[test]
    fn nontoken_creature_goes_to_graveyard_and_stays() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 1, 1);
        s.objects.get_mut(c).unwrap().damage_marked = 1;

        apply_state_based_actions(&mut s);

        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1,
            "ordinary creature corpse remains in graveyard");
    }

    /// A token placed directly into a graveyard (simulating a side
    /// door that skipped the normal zone-move path) is still removed
    /// on the next SBA pass.
    #[test]
    fn token_in_graveyard_ceases_on_next_sba() {
        let mut s = GameState::new(2, 0);
        let t = put_creature(&mut s, 0, Zone::Graveyard(0), 1, 1);
        s.objects.get_mut(t).unwrap().is_token = true;
        assert!(applies(&s, Rule::CeasesToExist));
        apply_state_based_actions(&mut s);
        assert!(s.objects.get(t).is_none(),
            "token in graveyard was removed");
        assert!(!applies(&s, Rule::CeasesToExist));
    }

    #[test]
    fn sba_cascades_annihilate_then_die() {
        // A creature with +1/+1 and -1/-1 counters AND matching
        // base toughness: after annihilation the remaining -1/-1
        // counter drops toughness to 0, and the SBA loop catches
        // that in its second check. The cascade happens within a
        // single `apply_state_based_actions` call.
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, Zone::Battlefield, 1, 1);
        s.objects.get_mut(c).unwrap().add_counters(CounterKind::PlusOnePlusOne, 1);
        s.objects.get_mut(c).unwrap().add_counters(CounterKind::MinusOneMinusOne, 2);
        // Base (1) + 1 − 2 = 0 toughness after annihilation.
        apply_state_based_actions(&mut s);
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1);
        assert_eq!(s.zone_count(Zone::Battlefield), 0);
    }

    // --- has_pending_state_based_actions -----------------------------------

    #[test]
    fn pending_checks_reflect_dirty_state() {
        let mut s = GameState::new(2, 0);
        assert!(!has_pending_state_based_actions(&s));
        s.player_mut(0).life = 0;
        assert!(has_pending_state_based_actions(&s));
    }

    // --- Full integration: bolt kills 1-toughness creature ----------------

    #[test]
    fn bolt_kills_bear_via_sba() {
        // Simulate Lightning Bolt (3 damage) hitting a Grizzly Bears (2/2).
        let mut s = GameState::new(2, 0);
        let bear = put_creature(&mut s, 1, Zone::Battlefield, 2, 2);
        s.deal_damage(99, crate::events::DamageTarget::Object(bear), 3, false);
        apply_state_based_actions(&mut s);
        assert_eq!(s.zone_count(Zone::Graveyard(1)), 1);
        assert!(s.event_log.iter().any(|e| matches!(e,
            GameEvent::Dies { object_id } if *object_id == bear)));
    }

    #[test]
    fn bolt_kills_player_via_sba() {
        // Bolt at player for 3 × ~7 hits takes player from 20 to -1.
        let mut s = GameState::new(2, 0);
        for _ in 0..7 {
            s.deal_damage(99, crate::events::DamageTarget::Player(1), 3, false);
        }
        apply_state_based_actions(&mut s);
        assert!(s.player(1).has_lost);
        assert_eq!(s.result, Some(GameResult::Win(0)));
    }

    // --- 704.5m: Aura attachment -------------------------------------------

    fn put_aura(s: &mut GameState, owner: PlayerId, zone: Zone) -> ObjectId {
        let id = s.allocate_object_id();
        let chars = Characteristics {
            types: TypeLine::ENCHANTMENT.into(),
            is_aura: true,
            ..Default::default()
        };
        let mut obj = GameObject::new(id, owner, zone, 1, chars);
        obj.controller = owner;
        s.objects.insert(obj);
        id
    }

    /// CR 303.4g: an Aura that would enter the battlefield from anywhere but
    /// the stack, with nothing it could enchant, stays where it is.
    #[test]
    fn an_aura_with_nothing_to_enchant_does_not_enter() {
        use crate::effects::Effect;
        use crate::targets::{TargetCount, TargetFilter, TargetRequirement};
        let enchant_creature = || Some(std::sync::Arc::new(TargetRequirement {
            filter: TargetFilter::Creature, count: TargetCount::Exactly(1), controller: None,
        }));
        for zone in [Zone::Graveyard(0), Zone::Exile] {
            let back = |s: &mut GameState, aura| match zone {
                Zone::Exile => Effect::ReturnFromExileToBattlefield { target: aura }.execute(s),
                _ => Effect::ReturnFromGraveyardToBattlefield { target: aura }.execute(s),
            };
            // No creature: it stays, the same object.
            let mut s = GameState::new(2, 0);
            let aura = put_aura(&mut s, 0, zone);
            s.objects.get_mut(aura).unwrap().characteristics.enchant = enchant_creature();
            back(&mut s, aura);
            assert_eq!(s.objects.get(aura).map(|o| o.zone), Some(zone), "it stays in {zone:?}");
            assert_eq!(s.zone_count(Zone::Battlefield), 0);

            // A creature it could enchant, another player's too: it enters.
            put_creature(&mut s, 1, Zone::Battlefield, 2, 2);
            back(&mut s, aura);
            assert!(s.objects.get(aura).is_none(), "it left {zone:?}");
            assert_eq!(s.zone_count(Zone::Battlefield), 2);

            // An Aura with no enchant ability on record enters as before.
            let mut s = GameState::new(2, 0);
            let aura = put_aura(&mut s, 0, zone);
            back(&mut s, aura);
            assert_eq!(s.zone_count(Zone::Battlefield), 1);
        }
    }

    #[test]
    fn unattached_aura_on_battlefield_goes_to_graveyard() {
        // CR 704.5m — an Aura with no attached_to belongs in the owner's
        // graveyard on the next SBA pass.
        let mut s = GameState::new(2, 0);
        let aura = put_aura(&mut s, 0, Zone::Battlefield);
        assert!(applies(&s, Rule::AuraFallsOff));
        apply_state_based_actions(&mut s);
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1,
            "unattached Aura lands in owner's graveyard");
        assert_eq!(s.zone_count(Zone::Battlefield), 0);
        // Original id is LKI; the graveyard object has a fresh id.
        let _ = aura;
    }

    #[test]
    fn a_card_that_transforms_into_an_aura_is_held_to_the_aura_rule() {
        use crate::objects::{Characteristics, GameObject};
        use crate::registry::{CardDefinition, CardFace, CardRegistry};
        use crate::types::{SubtypeSet, TypeLine};
        let mut r = CardRegistry::new();
        let front_name = r.interner_mut().intern("Kindly Ancestor");
        let back_name = r.interner_mut().intern("Ancestor's Embrace");
        let aura = SubtypeSet::from_names(r.interner_mut(), ["Aura"]);
        let card = r.register(CardDefinition::new(front_name, Characteristics {
            name: front_name, types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(2)), toughness: Some(PtValue::Fixed(3)),
            ..Default::default()
        }).with_transform_back(CardFace {
            name: back_name,
            characteristics: Characteristics {
                name: back_name, types: TypeLine::ENCHANTMENT.into(), subtypes: aura,
                ..Default::default()
            },
            spell_ability: None,
        }));
        let def = r.get(card).unwrap();

        // On the battlefield as the registry describes it, enchanting a
        // creature, then turned to its back.
        let mut s = GameState::new(2, 0);
        let host = put_creature(&mut s, 1, Zone::Battlefield, 2, 2);
        let id = s.allocate_object_id();
        let mut obj = GameObject::new(id, 0, Zone::Battlefield, 1, def.base_characteristics.clone());
        obj.controller = 0;
        obj.back_face_characteristics = Some(
            def.alternate_face.as_ref().unwrap().as_transform().unwrap().characteristics.clone());
        assert!(obj.show_back_face());
        obj.attached_to = Some(host);
        s.objects.insert(obj);
        s.objects.get_mut(host).unwrap().attachments.push(id);
        apply_state_based_actions(&mut s);
        assert!(s.objects.get(id).is_some_and(|o| o.zone.is_battlefield()),
            "attached to a creature, it stays");

        // What it enchants leaves: CR 704.5m puts the Aura into its
        // owner's graveyard. Without the flag on the back face the pass
        // never looked at it.
        s.objects.remove(host);
        s.objects.get_mut(id).unwrap().attached_to = None;
        apply_state_based_actions(&mut s);
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1, "the Aura went to its owner's graveyard");
        assert!(!s.objects.iter().any(|o| o.zone.is_battlefield()), "and nothing is left on the battlefield");
    }

    #[test]
    fn defeated_battle_with_back_face_transforms() {
        use crate::objects::{Characteristics, GameObject};
        use crate::types::TypeLine;
        let mut s = GameState::new(2, 0);
        let id = s.allocate_object_id();
        let chars = Characteristics { types: TypeLine::BATTLE.into(), ..Default::default() };
        let mut obj = GameObject::new(id, 0, Zone::Battlefield, 1, chars);
        obj.controller = 0;
        obj.back_face_characteristics = Some(Characteristics {
            types: TypeLine::ENCHANTMENT.into(), ..Default::default() });
        // No defense counters → defeated (CR 310.11).
        s.objects.insert(obj);

        apply_state_based_actions(&mut s);

        let o = s.objects.get(id).expect("defeated battle stays (transformed in place)");
        assert_eq!(o.visible_face, 1, "transformed to its back face");
        assert!(o.characteristics.types.is_enchantment(), "now the back-face permanent");
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 0, "not sent to graveyard");
    }

    #[test]
    fn defeated_battle_without_back_face_goes_to_graveyard() {
        use crate::objects::{Characteristics, GameObject};
        use crate::types::TypeLine;
        let mut s = GameState::new(2, 0);
        let id = s.allocate_object_id();
        let chars = Characteristics { types: TypeLine::BATTLE.into(), ..Default::default() };
        let mut obj = GameObject::new(id, 0, Zone::Battlefield, 1, chars);
        obj.controller = 0;
        s.objects.insert(obj);

        apply_state_based_actions(&mut s);

        assert_eq!(s.zone_count(Zone::Graveyard(0)), 1, "no back face → graveyard");
        assert_eq!(s.zone_count(Zone::Battlefield), 0);
    }

    #[test]
    fn aura_whose_host_left_goes_to_graveyard() {
        // Create an Aura attached to a creature that dies. The creature's
        // move to graveyard clears the Aura's attached_to; the next check
        // catches the unattached Aura (CR 704.3).
        let mut s = GameState::new(2, 0);
        let creature = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let aura = put_aura(&mut s, 0, Zone::Battlefield);
        // Wire up the attachment.
        s.objects.get_mut(aura).unwrap().attached_to = Some(creature);
        s.objects.get_mut(creature).unwrap().attachments.push(aura);
        // Lethal damage to creature.
        s.objects.get_mut(creature).unwrap().damage_marked = 3;

        apply_state_based_actions(&mut s);

        assert_eq!(s.zone_count(Zone::Battlefield), 0,
            "creature died and Aura followed");
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 2,
            "creature + Aura both in owner's graveyard");
    }

    #[test]
    fn non_aura_enchantment_stays_on_battlefield() {
        // Glorious Anthem-shaped enchantment (not an Aura). attached_to
        // is None permanently; SBA must leave it alone.
        let mut s = GameState::new(2, 0);
        let id = s.allocate_object_id();
        let chars = Characteristics {
            types: TypeLine::ENCHANTMENT.into(),
            is_aura: false,  // explicit: not an Aura
            ..Default::default()
        };
        s.objects.insert(GameObject::new(id, 0, Zone::Battlefield, 1, chars));
        assert!(!applies(&s, Rule::AuraFallsOff));
        apply_state_based_actions(&mut s);
        assert_eq!(s.zone_count(Zone::Battlefield), 1,
            "non-Aura enchantment stays put");
    }

    #[test]
    fn aura_attached_to_legal_target_stays() {
        let mut s = GameState::new(2, 0);
        let creature = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let aura = put_aura(&mut s, 0, Zone::Battlefield);
        s.objects.get_mut(aura).unwrap().attached_to = Some(creature);
        s.objects.get_mut(creature).unwrap().attachments.push(aura);

        apply_state_based_actions(&mut s);

        assert_eq!(s.zone_count(Zone::Battlefield), 2,
            "both remain on the battlefield");
        assert!(s.objects.get(aura).is_some_and(|o|
            o.attached_to == Some(creature)));
    }

    // --- 704.5n: Fortification attachment ----------------------------------

    fn put_land(s: &mut GameState, owner: PlayerId) -> ObjectId {
        let id = s.allocate_object_id();
        let chars = Characteristics {
            types: TypeLine::LAND.into(),
            ..Default::default()
        };
        let mut obj = GameObject::new(id, owner, Zone::Battlefield, 1, chars);
        obj.controller = owner;
        s.objects.insert(obj);
        id
    }

    fn put_fortification(s: &mut GameState, owner: PlayerId) -> ObjectId {
        let id = s.allocate_object_id();
        let chars = Characteristics {
            types: TypeLine::ARTIFACT.into(),
            is_fortification: true,
            ..Default::default()
        };
        let mut obj = GameObject::new(id, owner, Zone::Battlefield, 1, chars);
        obj.controller = owner;
        s.objects.insert(obj);
        id
    }

    fn put_equipment(s: &mut GameState, owner: PlayerId) -> ObjectId {
        let id = s.allocate_object_id();
        let chars = Characteristics {
            types: TypeLine::ARTIFACT.into(),
            ..Default::default()
        };
        let mut obj = GameObject::new(id, owner, Zone::Battlefield, 1, chars);
        obj.controller = owner;
        s.objects.insert(obj);
        id
    }

    #[test]
    fn fortification_on_legal_land_stays_attached() {
        let mut s = GameState::new(2, 0);
        let land = put_land(&mut s, 0);
        let fort = put_fortification(&mut s, 0);
        s.objects.get_mut(fort).unwrap().attached_to = Some(land);
        s.objects.get_mut(land).unwrap().attachments.push(fort);

        assert!(coming_off(&s).is_empty());
        apply_state_based_actions(&mut s);
        assert_eq!(s.zone_count(Zone::Battlefield), 2);
        assert_eq!(s.objects.get(fort).unwrap().attached_to, Some(land));
    }

    #[test]
    fn fortification_on_creature_detaches() {
        // A Fortification attached to a non-land permanent becomes
        // unattached (stays on the battlefield — unlike an illegally-
        // attached Aura, which is moved to the graveyard).
        let mut s = GameState::new(2, 0);
        let creature = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let fort = put_fortification(&mut s, 0);
        s.objects.get_mut(fort).unwrap().attached_to = Some(creature);
        s.objects.get_mut(creature).unwrap().attachments.push(fort);

        assert!(!coming_off(&s).is_empty());
        apply_state_based_actions(&mut s);

        assert_eq!(s.zone_count(Zone::Battlefield), 2,
            "both still on the battlefield");
        assert_eq!(s.objects.get(fort).unwrap().attached_to, None,
            "Fortification detached from creature");
        assert!(s.objects.get(creature).unwrap().attachments.is_empty(),
            "creature's attachments list cleared");
    }

    #[test]
    fn fortification_whose_land_left_becomes_unattached() {
        // The Fortification stays attached to the land that left until
        // state-based actions are checked (CR 704.5n).
        let mut s = GameState::new(2, 0);
        let land = put_land(&mut s, 0);
        let fort = put_fortification(&mut s, 0);
        s.objects.get_mut(fort).unwrap().attached_to = Some(land);
        s.objects.get_mut(land).unwrap().attachments.push(fort);
        // Ship the land to the graveyard directly.
        s.move_object_to_zone(
            land, Zone::Graveyard(0), MoveCause::StateBasedAction);

        apply_state_based_actions(&mut s);

        assert_eq!(s.objects.get(fort).unwrap().attached_to, None,
            "Fortification left unattached once its land was gone");
        assert_eq!(s.zone_count(Zone::Battlefield), 1,
            "Fortification stays on the battlefield");
    }

    #[test]
    fn equipment_sba_ignores_fortification_on_land() {
        // Regression guard: before splitting the SBA, the Equipment
        // heuristic (artifact + !enchantment + attached_to.is_some())
        // would match a Fortification on a land and wrongly detach it
        // because lands aren't creatures. With is_fortification now
        // excluded from is_equipment, the Fort stays attached.
        let mut s = GameState::new(2, 0);
        let land = put_land(&mut s, 0);
        let fort = put_fortification(&mut s, 0);
        s.objects.get_mut(fort).unwrap().attached_to = Some(land);
        s.objects.get_mut(land).unwrap().attachments.push(fort);

        assert!(coming_off(&s).is_empty(),
            "Equipment SBA must ignore Fortifications");
        apply_state_based_actions(&mut s);
        assert_eq!(s.objects.get(fort).unwrap().attached_to, Some(land));
    }

    #[test]
    fn equipment_on_land_still_detaches() {
        // Symmetry check: a plain Equipment (not a Fortification)
        // attached to a land is still illegal under CR 704.5n.
        let mut s = GameState::new(2, 0);
        let land = put_land(&mut s, 0);
        let equip = put_equipment(&mut s, 0);
        s.objects.get_mut(equip).unwrap().attached_to = Some(land);
        s.objects.get_mut(land).unwrap().attachments.push(equip);

        assert!(!coming_off(&s).is_empty());
        apply_state_based_actions(&mut s);
        assert_eq!(s.objects.get(equip).unwrap().attached_to, None);
    }

    /// CR 701.3b: an effect that would attach a Fortification to what is no
    /// land, or an Equipment to what is no creature, leaves it where it is.
    #[test]
    fn an_attachment_does_not_move_onto_what_it_cannot_be_on() {
        use crate::effects::Effect;
        let mut s = GameState::new(2, 0);
        let creature = put_creature(&mut s, 0, Zone::Battlefield, 2, 2);
        let land = put_land(&mut s, 0);
        let fort = put_fortification(&mut s, 0);
        let equip = put_equipment(&mut s, 0);
        for (attachment, right, wrong) in [(fort, land, creature), (equip, creature, land)] {
            let mut attach = |target| {
                Effect::Attach { equipment_or_aura: attachment, target }.execute(&mut s);
                s.objects.get(attachment).unwrap().attached_to
            };
            assert_eq!(attach(wrong), None);
            assert_eq!(attach(right), Some(right));
            assert_eq!(attach(wrong), Some(right));
            assert!(!s.objects.get(wrong).unwrap().attachments.contains(&attachment));
        }
    }

    // === 704.5s — Saga sacrifice =========================================

    fn put_saga(s: &mut GameState, owner: PlayerId, final_chapter: u32)
        -> ObjectId
    {
        let id = s.allocate_object_id();
        let chars = Characteristics {
            types: TypeLine::ENCHANTMENT.into(),
            saga_final_chapter: Some(final_chapter),
            ..Default::default()
        };
        let mut obj = GameObject::new(id, owner, Zone::Battlefield, 1, chars);
        obj.controller = owner;
        s.objects.insert(obj);
        id
    }

    #[test]
    fn saga_not_sacrificed_before_final_chapter_count_reached() {
        let mut s = GameState::new(2, 0);
        let saga = put_saga(&mut s, 0, 3);
        // Two lore counters — chapter II just resolved, but the
        // final chapter (III) hasn't fired yet.
        s.objects.get_mut(saga).unwrap()
            .add_counters(CounterKind::Lore, 2);
        assert!(!applies(&s, Rule::SagaEnds));
        apply_state_based_actions(&mut s);
        assert!(s.objects.get(saga).unwrap().zone.is_battlefield(),
            "Saga must stay on the battlefield until the final chapter");
    }

    #[test]
    fn saga_sacrificed_once_final_chapter_count_reached() {
        let mut s = GameState::new(2, 0);
        let saga = put_saga(&mut s, 0, 3);
        s.objects.get_mut(saga).unwrap()
            .add_counters(CounterKind::Lore, 3);
        // Stack is empty and no pending triggers → SBA fires.
        assert!(applies(&s, Rule::SagaEnds));
        apply_state_based_actions(&mut s);
        // Zone-change re-IDs the object (CR 400.7); look up the new
        // id by ZoneChange event so we can assert on the post-move
        // identity. Saga isn't a creature, so it doesn't die — the
        // Dies event isn't emitted; ZoneChange + Sacrifice are.
        let new_id = s.event_log.iter().find_map(|e| match e {
            crate::events::GameEvent::ZoneChange { object_id, new_id, .. }
                if *object_id == saga => Some(*new_id),
            _ => None,
        }).expect("saga moved via ZoneChange");
        let obj = s.objects.get(new_id).expect("saga lives at its new id");
        assert!(matches!(obj.zone, Zone::Graveyard(0)),
            "saga moved to controller's graveyard after final chapter");
        // The sacrifice path emitted a Sacrifice event (not just a
        // bare zone-change) so "whenever you sacrifice" can react.
        assert!(s.event_log.iter().any(|e| matches!(e,
            crate::events::GameEvent::Sacrifice { player: 0, object_id }
                if *object_id == saga)),
            "sacrifice event emitted for the saga (pre-zone-change id)");
        assert!(!applies(&s, Rule::SagaEnds),
            "SBA settles after the saga leaves the battlefield");
    }

    #[test]
    fn saga_not_sacrificed_while_chapter_pending_on_stack() {
        let mut s = GameState::new(2, 0);
        let saga = put_saga(&mut s, 0, 3);
        s.objects.get_mut(saga).unwrap()
            .add_counters(CounterKind::Lore, 3);
        // Simulate: chapter III is currently on the stack (the
        // CounterAdded trigger fired and was put on the stack but
        // hasn't resolved yet). The SBA must wait.
        let stack_id = s.allocate_object_id();
        let entry = crate::stack::StackEntry::new_triggered_ability(
            stack_id,
            saga,
            0,
            1,
            crate::events::GameEvent::CounterAdded {
                object_id: saga,
                kind: CounterKind::Lore,
                before: 2,
                count: 1,
            },
            "Chapter III".into(),
            crate::targets::TargetSelection::default(),
            Vec::new(),
        );
        s.stack.push(entry);
        assert!(!applies(&s, Rule::SagaEnds),
            "saga must not be sacrificed while its chapter is on the stack");
        apply_state_based_actions(&mut s);
        assert!(s.objects.get(saga).unwrap().zone.is_battlefield());
    }

    #[test]
    fn saga_not_sacrificed_while_chapter_trigger_pending_in_queue() {
        let mut s = GameState::new(2, 0);
        let saga = put_saga(&mut s, 0, 3);
        s.objects.get_mut(saga).unwrap()
            .add_counters(CounterKind::Lore, 3);
        // Simulate: the chapter-III trigger has matched but is still
        // waiting in the pending queue (hasn't been put on the stack
        // yet). SBA must wait — without this guard it would race the
        // queue and sacrifice the saga before its own chapter fires.
        s.pending_trigger_queue.push_back(crate::triggers::PendingTrigger {
            source: saga,
            trigger_id: 1,
            controller: 0,
            trigger_event: crate::events::GameEvent::CounterAdded {
                object_id: saga,
                kind: CounterKind::Lore,
                before: 2,
                count: 1,
            },
            targets: crate::targets::TargetSelection::default(),
            effect_override: None,
            intervening_if: None,
            affected: None,
        });
        assert!(!applies(&s, Rule::SagaEnds));
        apply_state_based_actions(&mut s);
        assert!(s.objects.get(saga).unwrap().zone.is_battlefield());
    }
}
