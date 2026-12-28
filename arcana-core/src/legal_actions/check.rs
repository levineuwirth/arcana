// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Is one action legal? ([`check_action`], A8.1)
//!
//! The rules decide, not [`legal_actions`]. The list leaves out legal
//! actions: it is cut short for attacks, blocks, divided damage and targets,
//! names one set of cards for the bottom, one crew and one unit of mana of
//! each kind, and doesn't offer every joint use of convoke, delve and
//! improvise. Everything it does hold is legal here, which `legal_actions`
//! itself asserts in a build with debug assertions.
//!
//! Each kind of action has one function below, built from what the
//! enumerator is built from. [`crate::engine::step`] asks before it changes
//! anything and panics with the reason; [`crate::engine::try_step`] returns
//! it. What happens to a legal action later, such as a spell whose targets
//! are gone when it resolves, is the game and not a refusal.

use super::*;
use super::casts::total_cost;
use crate::actions::{
    AdditionalCostPayment as Paid, ChoiceKind, ChoiceResponse, ConvokePayment, CostReductions, PendingChoice,
};
use crate::effects::KeywordAbility;
use crate::engine::CastPermission;
use crate::mana::ManaCost;
use crate::registry::{ActivatedAbilityDef, SpellAbilityDef, SpellAdditionalCost};
use crate::stack::ModeChoice;
use crate::targets::{TargetCount, TargetLegality};

/// Why an action is not legal, in words that name no card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Illegal(&'static str);

impl std::fmt::Display for Illegal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(self.0) }
}
impl std::error::Error for Illegal {}
impl From<&'static str> for Illegal {
    fn from(why: &'static str) -> Self { Illegal(why) }
}

type Checked = Result<(), Illegal>;

fn ensure(legal: bool, why: &'static str) -> Checked { if legal { Ok(()) } else { Err(Illegal(why)) } }

/// Is each of `items` there once?
fn distinct<T: PartialEq>(items: &[T]) -> bool {
    items.iter().enumerate().all(|(i, a)| !items[..i].contains(a))
}

/// May the player the position asks take `action` now? If not, why not. The
/// state is only read, so a caller that is refused still has its position.
pub fn check_action(state: &GameState, action: &Action, registry: &CardRegistry) -> Checked {
    ensure(!state.is_game_over(), "the game is over")?;
    // A player may concede at any time (CR 104.3a).
    if matches!(action, Action::Concede) { return Ok(()); }
    match action {
        // These ask for few characteristics or none, and are most of a game:
        // opening the memo would cost more than it saves.
        Action::PassPriority | Action::PlayLand { .. } | Action::ActivateAbility { .. } =>
            check_asked(state, action, registry),
        _ => crate::exact::with_memo(state, |state| check_asked(state, action, registry)),
    }
}

fn check_asked(state: &GameState, action: &Action, registry: &CardRegistry) -> Checked {
    let player = state.priority_player();
    match (asked(state), action) {
        (Asked::Choice(_), Action::SubmitResolutionChoice { id, response }) =>
            check_answer(state, registry, *id, response),
        // CR 605.3a: whoever is asked for mana may activate mana abilities.
        (Asked::Choice(choice), Action::ActivateAbility { .. }) => {
            ensure(pending_choice_asks_mana(state, registry), "the choice that is asked needs no mana")?;
            ensure(is_mana_activation(state, action, registry), "only a mana ability may be activated during a choice")?;
            check_activation(state, registry, choice.choosing_player, action)
        }
        (Asked::Choice(_), _) => ensure(false, "a choice is waiting for its answer"),

        (Asked::Special(special), _) => check_special(state, player, special, action),

        (Asked::Damage(pass), Action::AssignCombatDamage { distributions }) => {
            let owed = state.attackers_needing_damage_assignment(pass);
            ensure(owed.len() == distributions.len()
                && owed.iter().all(|a| distributions.iter().any(|d| d.attacker == *a)),
                "each attacker that divides its damage is named once, and no other")?;
            ensure(distributions.iter().all(|d| state.is_legal_damage_assignment(d.attacker, &d.distribution)),
                "an attacker can't divide its damage this way")
        }
        (Asked::Damage(_), _) => ensure(false, "the attackers' damage is still to be divided"),

        (Asked::Attackers, Action::DeclareAttackers { attackers }) => check_attack(state, player, attackers),
        (Asked::Attackers, _) => ensure(false, "the attack is still to be declared"),
        (Asked::Blockers, Action::DeclareBlockers { blockers }) => check_block(state, player, blockers),
        (Asked::Blockers, _) => ensure(false, "the blocks are still to be declared"),

        (Asked::Priority, Action::PassPriority) => Ok(()),
        (Asked::Priority, Action::PlayLand { object_id, mdfc_back }) =>
            check_land(state, registry, player, *object_id, *mdfc_back),
        (Asked::Priority, Action::CastSpell { .. }) =>
            check_cast(state, registry, player, CastPermission::Window, action),
        (Asked::Priority, Action::ActivateAbility { .. }) => check_activation(state, registry, player, action),
        (Asked::Priority, _) => ensure(false, "nothing asks for this now"),
    }
}

fn check_special(state: &GameState, player: PlayerId, special: &SpecialAction, action: &Action) -> Checked {
    let in_hand = |id: &ObjectId| state.objects.get(*id).is_some_and(|o| o.zone == Zone::Hand(player));
    match (special, action) {
        (SpecialAction::MulliganDecision, Action::MulliganKeep) => Ok(()),
        // No further mulligan once the opening hand is zero cards (CR 103.5).
        (SpecialAction::MulliganDecision, Action::MulliganAgain) =>
            ensure(state.objects.count_in_zone(Zone::Hand(player)) > 0, "a hand of no cards is kept"),
        (SpecialAction::MulliganDecision, _) => ensure(false, "the player keeps or takes a mulligan first"),
        // A hand smaller than what is owed goes whole.
        (SpecialAction::LondonMulliganBottomCards(owed), Action::BottomCards(cards)) => {
            let hand = state.objects.count_in_zone(Zone::Hand(player));
            ensure(cards.len() == hand.min(*owed as usize), "another number of cards is owed to the bottom")?;
            ensure(distinct(cards), "a card for the bottom is named twice")?;
            ensure(cards.iter().all(in_hand), "a card for the bottom isn't in the player's hand")
        }
        (SpecialAction::LondonMulliganBottomCards(_), _) => ensure(false, "cards are still owed to the bottom"),
        (SpecialAction::DiscardToHandSize, Action::MakeChoice(ChoiceAction::ChooseObject(id))) =>
            ensure(in_hand(id), "the card to discard isn't in the player's hand"),
        (SpecialAction::DiscardToHandSize, _) => ensure(false, "the player discards to hand size first"),
        (SpecialAction::ChooseFirstPlayer, Action::MakeChoice(ChoiceAction::ChoosePlayer(p))) =>
            ensure(*p < state.num_players(), "there is no such player"),
        (SpecialAction::ChooseFirstPlayer, _) => ensure(false, "who goes first is still to be chosen"),
        (SpecialAction::Sideboarding, _) => ensure(false, "sideboarding takes no action"),
    }
}

// ----- Combat ---------------------------------------------------------------

/// May `active` attack with `chosen`? Every attacker is a creature of theirs
/// that can attack, named once, at a defender it may attack; the tax can be
/// paid from floating mana; and every creature that must attack does, unless
/// no declaration with all of them can be paid for (CR 508.1a, the
/// enumerator's own fallback). Whether it is time to is asked elsewhere.
pub(crate) fn check_attack(state: &GameState, active: PlayerId, chosen: &[AttackerDeclaration]) -> Checked {
    let must: Vec<ObjectId> = state.objects.objects_in_zone(Zone::Battlefield)
        .filter(|o| o.controller == active && state.must_attack(o.id))
        .map(|o| o.id)
        .collect();
    if chosen.is_empty() && must.is_empty() { return Ok(()); }
    let AttackSlots { slots, .. } = attack_slots(state, active);
    let mut seen: crate::collections::HashSet<ObjectId> = Default::default();
    for d in chosen {
        let Some((_, defenders)) = slots.iter().find(|(atk, _)| *atk == d.attacker) else {
            return Err(match state.objects.get(d.attacker) {
                Some(o) if o.zone.is_battlefield() && o.controller != active =>
                    "an attacker isn't controlled by the active player",
                _ => "an attacker can't attack",
            }.into());
        };
        ensure(defenders.contains(&d.defending), "an attacker can't attack that")?;
        ensure(seen.insert(d.attacker), "an attacker is named twice")?;
    }
    let floated = state.player(active).mana_pool.total() as u32;
    ensure(attack_tax(state, chosen) <= floated, "the cost to attack can't be paid")?;

    // CR 508.1a: the cheapest declaration holding every creature that must
    // attack sends each at its cheapest defender. If that can be paid for,
    // one of them left out makes this declaration illegal.
    let required: Vec<&(ObjectId, Vec<DefendingEntity>)> = slots.iter()
        .filter(|(atk, _)| must.contains(atk))
        .collect();
    if required.iter().any(|(atk, _)| !seen.contains(atk)) {
        let least: u32 = required.iter()
            .map(|(_, defs)| defs.iter().map(|&d| defender_tax(state, d)).min().unwrap_or(0))
            .sum();
        ensure(least > floated, "a creature that must attack is left out")?;
    }
    Ok(())
}

/// May `defender` block with `chosen`? Every blocker is a creature of theirs
/// that can block, named once (CR 509.1a), at an attacker it can block, and
/// each blocked attacker has a number of blockers it allows (menace). Whether
/// it is time to is asked elsewhere.
pub(crate) fn check_block(state: &GameState, defender: PlayerId, chosen: &[BlockerDeclaration]) -> Checked {
    let combat = state.combat.as_ref().ok_or("there is no combat")?;
    for (i, d) in chosen.iter().enumerate() {
        ensure(state.objects.get(d.blocker).is_some_and(|o| o.controller == defender),
            "a blocker isn't controlled by the defending player")?;
        ensure(state.can_block_at_all(d.blocker), "a blocker can't block")?;
        ensure(combat.is_attacker(d.blocking), "a blocker is put to a creature that isn't attacking")?;
        ensure(state.blocker_eligible(d.blocker, d.blocking), "a blocker can't block that attacker")?;
        ensure(chosen[..i].iter().all(|e| e.blocker != d.blocker), "a blocker is named twice")?;
        if chosen[..i].iter().all(|e| e.blocking != d.blocking) {
            let count = chosen.iter().filter(|e| e.blocking == d.blocking).count() as u32;
            ensure(state.block_constraints(d.blocking).allows_block_count(count),
                "an attacker can't be blocked by that many creatures")?;
        }
    }
    Ok(())
}

// ----- Lands ----------------------------------------------------------------

fn check_land(
    state: &GameState, registry: &CardRegistry, player: PlayerId, id: ObjectId, mdfc_back: bool,
) -> Checked {
    ensure(can_play_land_now(state, player), "the player can't play a land now")?;
    let obj = state.objects.get(id).ok_or("there is no such card")?;
    let on_top = || state.can_play_from_top_of_library(player)
        && state.player(player).library_top_to_bottom.first() == Some(&id);
    ensure(obj.zone == Zone::Hand(player) || on_top() || land_from_exile(obj, player), "it can't be played from there")?;
    ensure(is_land_face(obj, registry, mdfc_back), "it has no such face as a land")
}

// ----- Targets and modes ----------------------------------------------------

/// CR 700.2a: a modal spell has a choice of between `min_modes` and
/// `max_modes` clauses, in order and each once. One that isn't modal has none,
/// or one that is empty.
fn check_modes(ability: Option<&SpellAbilityDef>, modes: &[ModeChoice]) -> Checked {
    let Some(modal) = ability.and_then(|a| a.modal.as_ref()) else {
        return ensure(modes.iter().all(|m| m.is_empty()), "it has no modes to choose");
    };
    let [choice] = modes else { return Err("it needs one choice of modes".into()) };
    let picks = &choice.mode_indices;
    ensure((modal.min_modes..=modal.max_modes).contains(&picks.len()), "it takes another number of modes")?;
    ensure(picks.iter().all(|&i| i < modal.clauses.len()) && picks.windows(2).all(|w| w[0] < w[1]),
        "its modes are chosen in order, each once")
}

/// Is `chosen` a choice of targets for `requirements`: each clause with a
/// number it takes, each target legal, and none twice where that isn't
/// allowed (CR 115.3)? Without clause lengths each clause has one target, as
/// the resolution reads it. With X unknown, a clause of X targets takes none.
fn check_targets(
    requirements: &[TargetRequirement], chosen: &TargetSelection,
    state: &GameState, source: ObjectId, controller: PlayerId, x: Option<u32>,
) -> Checked {
    let targets = &chosen.targets;
    if x.is_none() && requirements.iter().any(|r| r.count.reads_x()) {
        return ensure(targets.is_empty(), "X is unknown, so there are no X targets");
    }
    let lengths: Vec<usize> = if !chosen.clause_lengths.is_empty() {
        chosen.clause_lengths.iter().map(|&n| n as usize).collect()
    } else if targets.is_empty() {
        vec![0; requirements.len()]
    } else {
        requirements.iter().map(|r| usize::from(!matches!(r.count, TargetCount::Exactly(0)))).collect()
    };
    ensure(lengths.len() == requirements.len() && lengths.iter().sum::<usize>() == targets.len(),
        "the targets don't match what it targets")?;
    let mut at = 0;
    for (requirement, n) in requirements.iter().zip(lengths) {
        let clause = &targets[at..at + n];
        ensure(requirement.count.is_valid_count(n as u32, x), "it takes another number of targets")?;
        ensure(requirement.legality_of(clause, state, source, controller).iter().all(|l| *l == TargetLegality::Legal),
            "a target isn't legal")?;
        let since = if requirement.filter.bars_earlier_targets() { 0 } else { at };
        ensure((at..at + n).all(|i| targets[since..i].iter().all(|t| !t.is_same_target(&targets[i]))),
            "a target is chosen twice")?;
        at += n;
    }
    Ok(())
}

// ----- Casting --------------------------------------------------------------

/// May `player` make `cast`, with this permission?
fn check_cast(
    state: &GameState, registry: &CardRegistry, player: PlayerId, permission: CastPermission, cast: &Action,
) -> Checked {
    let Action::CastSpell {
        object_id: id, targets, modes, mana_payment, additional_costs, x_value, cast_modifier: how, cost_reductions,
    } = cast else { return Err("the answer isn't a cast".into()) };
    let (id, how) = (*id, *how);

    // The way of casting, the face and the time.
    let face = match permission {
        CastPermission::Window => {
            let window = CastWindow::new(state, registry, player);
            match how {
                // CR 118.9: the card's own alternative cost, from hand, in
                // the window of an ordinary cast.
                CastModifier::WithoutPayingManaCost { face } => {
                    let own = window.permits(id, CastModifier::None)?;
                    ensure(crate::engine::hand_free_cast_permitted(state, registry, player, id, face),
                        "it can't be cast without paying its mana cost")?;
                    own
                }
                how => window.permits(id, how)?,
            }
        }
        // CR 608.2g: only the choice a resolving effect opened for this card
        // permits these, each its own way.
        CastPermission::FreeInResolution | CastPermission::PaidInResolution => {
            ensure(match how {
                CastModifier::WithoutPayingManaCost { .. } => permission == CastPermission::FreeInResolution,
                CastModifier::DuringResolution { .. } => permission == CastPermission::PaidInResolution,
                _ => false,
            }, "the effect doesn't let it be cast this way")?;
            resolution_cast_faces(state, registry, player, id).into_iter()
                .find(|f| f.face == how.face())
                .ok_or("that face can't be cast during the resolution")?
        }
    };

    check_modes(face.ability, modes)?;
    let requirements = face.ability
        .map(|a| crate::registry::effective_target_requirements(a, modes))
        .unwrap_or_default();
    // The list offers a spell of X targets with none (A1.5aw), whatever X is.
    let none_of_x = targets.is_empty() && requirements.iter().any(|r| r.count.reads_x());
    if !none_of_x { check_targets(&requirements, targets, state, id, player, *x_value)?; }

    // CR 702.33a: a spell with kicker is kicked once at most.
    let keywords = face.keywords(state);
    let (kicks, others): (Vec<&Paid>, Vec<&Paid>) =
        additional_costs.iter().partition(|p| matches!(p, Paid::Kicker));
    let kicker = if kicks.is_empty() { None } else {
        ensure(kicks.len() == 1, "it is kicked more than once")?;
        Some(kicker(&keywords).ok_or("it has no kicker")?)
    };
    ensure(total_life_paid(additional_costs) <= life_left_to_pay(state, player, &[]),
        "the player hasn't that much life to pay (CR 119.4)")?;
    let given = consumed_object_ids(additional_costs);
    ensure(distinct(&given), "a card is given up twice")?;
    let mandatory = mana_owed_beside(
        &MandatoryCosts { state, player, spell: id },
        mandatory_costs(state, registry, id, face.chars).iter().collect(), others, ManaCost::default());
    ensure(!mandatory.is_empty(), "its additional costs aren't what it asks for")?;

    let taps = check_reductions(state, player, id, &keywords, &given, cost_reductions)?;

    // CR 601.2f: the total, for whichever cost it has and additional cost
    // was chosen.
    let free = matches!(how, CastModifier::WithoutPayingManaCost { .. });
    let changes = cast_cost_delta(state, registry, id, face.chars, player);
    let ctx = SpendContext::for_spell(face.chars.types, face.chars.colors);
    let life = life_left_to_pay(state, player, additional_costs);
    let mut why = Illegal("it has no such cost (CR 118.6)");
    for base in face.base_costs(state, how).iter() {
        let has_x = base.x_count() > 0;
        // Without paying a mana cost with X in it, X is 0 (CR 107.3b).
        let zero_x = free && face.chars.mana_cost.as_ref().is_some_and(|c| c.x_count() > 0);
        let base = match x_value {
            Some(x) if has_x => base.with_x_expanded(*x),
            Some(0) if zero_x => base.clone(),
            None if !has_x => base.clone(),
            Some(_) => { why = Illegal("it has no such X"); continue }
            None => { why = Illegal("its X isn't chosen"); continue }
        };
        for mana in &mandatory {
            let total = total_cost(&base, kicker, mana, changes);
            match crate::mana::check_payment(&total, &state.player(player).mana_pool, mana_payment, &taps, life, &ctx) {
                Ok(()) => return Ok(()),
                Err(no) => why = Illegal(no),
            }
        }
    }
    Err(why)
}

/// What the additional costs of a spell are held to.
struct MandatoryCosts<'a> { state: &'a GameState, player: PlayerId, spell: ObjectId }

/// Do `paid` pay `clauses`, all of them and nothing else, in any order? Each
/// way they do leaves an amount of mana to pay besides: what the clauses
/// that ask for mana ask for. Empty when they don't.
fn mana_owed_beside(
    of: &MandatoryCosts<'_>, mut clauses: Vec<&SpellAdditionalCost>, paid: Vec<&Paid>, mut mana: ManaCost,
) -> Vec<ManaCost> {
    use SpellAdditionalCost as C;
    let Some(clause) = clauses.pop() else {
        return if paid.is_empty() { vec![mana] } else { Vec::new() };
    };
    let MandatoryCosts { state, player, spell } = *of;
    let can = |id: ObjectId, filter: &crate::targets::ObjectFilter, zone: Zone| state.objects.get(id)
        .is_some_and(|o| can_give_up(state, player, spell, filter, zone, o));
    // The payments one clause can take: `count` of those that `fit`.
    let each = |count: u32, fit: &dyn Fn(&Paid) -> bool| -> Vec<ManaCost> {
        let fits: Vec<usize> = (0..paid.len()).filter(|&i| fit(paid[i])).collect();
        choose(&fits, count as usize).into_iter().flat_map(|taken| {
            let left = paid.iter().enumerate().filter(|(i, _)| !taken.contains(i)).map(|(_, p)| *p).collect();
            mana_owed_beside(of, clauses.clone(), left, mana.clone())
        }).collect()
    };
    match clause {
        C::Discard { filter, count } =>
            each(*count, &|p| matches!(p, Paid::Discard(id) if can(*id, filter, Zone::Hand(player)))),
        C::Sacrifice { filter, count } =>
            each(*count, &|p| matches!(p, Paid::Sacrifice(id) if can(*id, filter, Zone::Battlefield))),
        C::ExileFromGraveyard { filter, count } =>
            each(u32::from(*count > 0), &|p| matches!(p, Paid::ExileFromGraveyard(ids) if ids.len() == *count as usize
                && ids.iter().all(|&id| can(id, filter, Zone::Graveyard(player))))),
        C::PayLife(amount) => each(u32::from(*amount > 0), &|p| matches!(p, Paid::PayLife(n) if n == amount)),
        C::PayMana(cost) => {
            mana.components.extend(&cost.components);
            mana_owed_beside(of, clauses, paid, mana)
        }
        C::Either(a, b) => [a, b].into_iter().flat_map(|clause| {
            let mut clauses = clauses.clone();
            clauses.push(clause);
            mana_owed_beside(of, clauses, paid.clone(), mana.clone())
        }).collect(),
    }
}

/// What is exiled or tapped to pay for `spell`, each as what it pays: cards
/// in the caster's graveyard that no other cost exiles (delve, CR 702.66),
/// their untapped creatures, for generic mana or one of their colors
/// (convoke, 702.51), and their untapped artifacts (improvise, 702.126).
/// Summoning sickness is no barrier: CR 302.6 is about the {T} symbol and
/// attacking. A permanent tapped to pay may be sacrificed to pay as well.
fn check_reductions(
    state: &GameState, player: PlayerId, spell: ObjectId, keywords: &[KeywordAbility], given: &[ObjectId],
    CostReductions { delve_exiles, convoke_taps, improvise_taps }: &CostReductions,
) -> Result<Vec<ConvokePayment>, Illegal> {
    let delved = delve_exiles.as_deref().unwrap_or_default();
    let convoked = convoke_taps.as_deref().unwrap_or_default();
    let improvised = improvise_taps.as_deref().unwrap_or_default();
    for (used, keyword) in [
        (!delved.is_empty(), KeywordAbility::Delve),
        (!convoked.is_empty(), KeywordAbility::Convoke),
        (!improvised.is_empty(), KeywordAbility::Improvise),
    ] {
        ensure(!used || keywords.contains(&keyword), "it is paid for with a keyword it hasn't")?;
    }
    ensure(distinct(delved) && delved.iter().all(|id| *id != spell && !given.contains(id)
        && state.objects.get(*id).is_some_and(|o| o.zone == Zone::Graveyard(player))),
        "a card can't be exiled for delve")?;
    let tapped: Vec<ObjectId> = convoked.iter().map(|t| t.creature).chain(improvised.iter().copied()).collect();
    ensure(distinct(&tapped), "a permanent is tapped twice to pay")?;
    let mine = |id: ObjectId| state.objects.get(id)
        .filter(|o| o.controller == player && o.zone.is_battlefield() && !o.is_tapped());
    ensure(convoked.iter().all(|t| mine(t.creature).is_some() && state.is_creature_now(t.creature)
        && match t.payment {
            ConvokePayment::Generic => true,
            ConvokePayment::Color(mana) => mana.as_color().is_some_and(|color|
                state.characteristics_view(t.creature).is_some_and(|c| c.colors.contains(color))),
        }), "a creature can't be tapped for convoke this way")?;
    ensure(improvised.iter().all(|&id| mine(id).is_some_and(|o| state.types_now(o).is_artifact())),
        "an artifact can't be tapped for improvise")?;
    let for_generic = delved.len() + improvised.len();
    Ok(convoked.iter().map(|t| t.payment)
        .chain(std::iter::repeat(ConvokePayment::Generic).take(for_generic)).collect())
}

// ----- Activating -----------------------------------------------------------

/// May `player` make `activation`?
fn check_activation(
    state: &GameState, registry: &CardRegistry, player: PlayerId, activation: &Action,
) -> Checked {
    let Action::ActivateAbility { source, ability_index, targets, mana_payment, additional_costs } = activation
        else { return Err("this isn't an activation".into()) };
    let source = *source;
    let obj = state.objects.get(source).ok_or("there is no such source")?;
    ensure(activator_of(obj) == player, "the ability isn't that player's to activate")?;
    let ability = lookup_activated_ability(obj, registry, state, *ability_index).ok_or("it has no such ability")?;
    let sorcery_speed = player == state.active_player() && state.turn.is_main_phase() && state.stack_is_empty();
    ensure(ability_is_activatable(state, obj, ability, *ability_index, player, sorcery_speed, registry),
        "the ability can't be activated now")?;

    let mana_x = check_activation_costs(state, player, obj, ability, additional_costs)?;
    let mana = activation_mana_cost(state, registry, player, source, ability);
    let mana = match mana_x {
        Some(x) if mana.x_count() > 0 => mana.with_x_expanded(x),
        None if mana.x_count() == 0 => mana,
        Some(_) => return Err("its cost has no X".into()),
        None => return Err("its X isn't chosen".into()),
    };
    let life = life_left_to_pay(state, player, &[]).saturating_sub(ability.cost.life);
    crate::mana::check_payment(
        &mana, &state.player(player).mana_pool, mana_payment, &[], life, &SpendContext::for_activated_ability())?;

    let x = crate::engine::activation_x_value(additional_costs);
    crate::layers::with_ability_targeting(true, ||
        check_targets(&ability.target_requirements, targets, state, source, player, x))
}

/// Are `paid` the costs of `ability` beside its mana, all of them and nothing
/// else, in any order (CR 602.2b, 601.2h)? Returns the X they name for the
/// mana.
fn check_activation_costs(
    state: &GameState, player: PlayerId, obj: &crate::objects::GameObject, ability: &ActivatedAbilityDef, paid: &[Paid],
) -> Result<Option<u32>, Illegal> {
    let source = obj.id;
    let mut left: Vec<&Paid> = paid.iter().collect();
    // What it costs without a choice.
    for fixed in build_additional_costs(&ability.cost, source) {
        let at = left.iter().position(|p| **p == fixed).ok_or("one of its costs isn't paid")?;
        left.remove(at);
    }
    // Then what the player chose.
    let (mut mana_x, mut loyalty) = (Vec::new(), Vec::new());
    let (mut exiled, mut sacrificed, mut discarded, mut tapped) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for p in left {
        match p {
            Paid::ActivationX(x) => mana_x.push(*x),
            Paid::RemoveCounters { source: from, kind: crate::types::CounterKind::Loyalty, count }
                if *from == source && ability.cost.remove_loyalty_x => loyalty.push(*count),
            Paid::ExileFromGraveyard(ids) => exiled.extend(ids),
            Paid::Sacrifice(id) => sacrificed.push(*id),
            Paid::Discard(id) => discarded.push(*id),
            Paid::TapCreatures(ids) => tapped.extend(ids),
            _ => return Err("it is paid for with something it doesn't ask for".into()),
        }
    }
    ensure(mana_x.len() <= 1, "its X is chosen twice")?;
    // CR 606.5: "−X" removes at least one counter.
    if ability.cost.remove_loyalty_x {
        let most = obj.count_counters(crate::types::CounterKind::Loyalty);
        ensure(matches!(loyalty[..], [x] if (1..=most).contains(&x)), "it can't remove that many loyalty counters")?;
    }
    let pays = |given: &[ObjectId], asked: Option<(Vec<ObjectId>, usize)>| {
        let Some((from, n)) = asked else { return given.is_empty() };
        given.len() == n && distinct(given) && given.iter().all(|id| from.contains(id))
    };
    ensure(pays(&exiled, exile_candidates(state, ability, player)), "the cards exiled don't pay its cost")?;
    ensure(pays(&sacrificed, sacrifice_candidates(state, ability, player, source)), "the sacrifices don't pay its cost")?;
    ensure(pays(&discarded, discard_candidates(state, ability, player, source)), "the discards don't pay its cost")?;
    ensure(can_discard_at_random(state, ability, player), "the player hasn't the cards to discard")?;
    match ability.cost.crew {
        // CR 702.122a: any number of creatures with that much power together.
        Some(needed) => {
            let able = crew_candidates(state, player, source);
            let power: i64 = tapped.iter().map(|&id| i64::from(state.computed_power(id).unwrap_or(0))).sum();
            ensure(distinct(&tapped) && tapped.iter().all(|id| able.contains(id)) && power >= i64::from(needed),
                "the creatures tapped can't crew it")?;
        }
        None => ensure(pays(&tapped, tap_candidates(state, ability, player, source)),
            "the permanents tapped don't pay its cost")?,
    }
    Ok(mana_x.pop())
}

// ----- Choices --------------------------------------------------------------

/// Is `response` an answer to the choice `id` that is asked?
pub(crate) fn check_answer(
    state: &GameState, registry: &CardRegistry, id: u64, response: &ChoiceResponse,
) -> Checked {
    use ChoiceResponse as R;
    let choice: &PendingChoice = state.pending_choice.as_ref().ok_or("no choice is asked")?;
    ensure(choice.id == id, "it answers another choice than the one asked")?;
    let chooser = choice.choosing_player;
    match (&choice.kind, response) {
        (ChoiceKind::OrderCards { cards, allowed }, R::OrderCards { placements }) => {
            let placed: Vec<ObjectId> = placements.iter().map(|(id, _)| *id).collect();
            ensure(placed.len() == cards.len() && distinct(&placed) && placed.iter().all(|id| cards.contains(id)),
                "each card is placed once, and no other")?;
            ensure(placements.iter().all(|(_, to)| allowed.contains(to)), "a card can't be put there")
        }
        (ChoiceKind::PickCards { candidates, min, max }, R::PickCards { picked }) => {
            ensure((*min as usize..=*max as usize).contains(&picked.len()), "another number of cards is picked")?;
            ensure(distinct(picked), "a card is picked twice")?;
            ensure(picked.iter().all(|id| candidates.contains(id)), "a card that can't be picked")
        }
        (ChoiceKind::DistributeCounters { among, total, .. }, R::DistributeCounters { distribution })
        | (ChoiceKind::DistributeDamage { among, total, .. }, R::DistributeDamage { distribution }) => {
            let to: Vec<ObjectId> = distribution.iter().map(|(id, _)| *id).collect();
            ensure(distinct(&to) && to.iter().all(|id| among.contains(id)), "each is named once, and no other")?;
            ensure(distribution.iter().map(|(_, n)| u64::from(*n)).sum::<u64>() == u64::from(*total),
                "another number is divided")
        }
        (ChoiceKind::PayOrDecline { cost, .. }, R::PayOrDecline { pay }) =>
            ensure(!pay || can_pay_mana(state, chooser, cost), "the player can't pay"),
        (ChoiceKind::OptionalCost { cost }, R::OptionalCost { pay }) =>
            ensure(!pay || can_pay_optional(state, chooser, cost), "the player can't pay"),
        (ChoiceKind::YesNo { .. }, R::YesNo { .. })
        | (ChoiceKind::ChooseColor, R::ChooseColor { .. })
        | (ChoiceKind::Exert { .. }, R::Exert { .. }) => Ok(()),
        (ChoiceKind::PickPlayer { candidates }, R::PickPlayer { picked }) =>
            ensure(candidates.contains(picked), "a player who can't be picked"),
        (ChoiceKind::ChooseTriggerMode { modes, .. }, R::ChooseTriggerMode { mode }) =>
            ensure(modes.iter().any(|(m, _)| m == mode), "a mode that can't be chosen"),
        (ChoiceKind::ChooseTargets { source }, R::ChooseTargets { selection }) => {
            let requirements = state.pending_target_requirements.as_ref().ok_or("nothing asks for targets")?;
            let entry = state.find_stack_entry(*source).ok_or("what targets has left the stack")?;
            crate::layers::with_ability_targeting(entry.is_ability(), ||
                check_targets(requirements, selection, state, entry.source, entry.controller, entry.x_value))
        }
        (ChoiceKind::CastWithoutPaying { object }, R::CastWithoutPaying { cast }) =>
            check_offered_cast(state, registry, chooser, CastPermission::FreeInResolution, *object, cast.as_deref()),
        (ChoiceKind::CastDuringResolution { object }, R::CastDuringResolution { cast }) =>
            check_offered_cast(state, registry, chooser, CastPermission::PaidInResolution, *object, cast.as_deref()),
        (ChoiceKind::NextTrigger { options }, R::NextTrigger { pick }) =>
            ensure(*pick < options.len(), "no such ability is waiting"),
        // Every kind is named, so a new one does not compile until it has its
        // case above.
        (ChoiceKind::OrderCards { .. } | ChoiceKind::PickCards { .. } | ChoiceKind::DistributeCounters { .. }
        | ChoiceKind::DistributeDamage { .. } | ChoiceKind::PayOrDecline { .. } | ChoiceKind::OptionalCost { .. }
        | ChoiceKind::YesNo { .. } | ChoiceKind::PickPlayer { .. } | ChoiceKind::ChooseTargets { .. }
        | ChoiceKind::ChooseTriggerMode { .. } | ChoiceKind::NextTrigger { .. } | ChoiceKind::ChooseColor
        | ChoiceKind::CastWithoutPaying { .. } | ChoiceKind::CastDuringResolution { .. } | ChoiceKind::Exert { .. }, _) =>
            ensure(false, "it answers another kind of choice"),
    }
}

/// The cast a resolving effect offers of `object`, or declining it.
fn check_offered_cast(
    state: &GameState, registry: &CardRegistry, player: PlayerId, permission: CastPermission,
    object: ObjectId, cast: Option<&Action>,
) -> Checked {
    let Some(cast) = cast else { return Ok(()) };
    ensure(matches!(cast, Action::CastSpell { object_id, .. } if *object_id == object),
        "another card than the one offered is cast")?;
    check_cast(state, registry, player, permission, cast)
}
