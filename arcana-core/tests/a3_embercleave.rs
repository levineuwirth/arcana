// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A3, Embercleave: "Flash. This spell costs {1} less to cast for each
//! attacking creature you control. When Embercleave enters, attach it to
//! target creature you control. Equipped creature gets +1/+1 and has double
//! strike and trample. Equip {3}." A spell's own cost reduction (CR
//! 601.2f), counted as it is cast, at every site that prices a cast.
use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::effects::KeywordAbility;
use arcana_core::engine::step;
use arcana_core::events::MoveCause;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ManaColor, PlayerId};
use arcana_core::zones::Zone;

const CLEAVE: &str = "Embercleave";
const BEARS: &str = "Grizzly Bears";

fn registry() -> CardRegistry {
    let mut r = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut r);
    r
}

/// `p`'s precombat main phase, `p` with priority, nothing in any pool.
fn table(p: PlayerId) -> GameState {
    let mut s = GameState::new(2, 20261210);
    s.turn.active_player = p;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(p);
    s
}

fn add(s: &mut GameState, r: &CardRegistry, p: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card = r.card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, p, zone, card,
        r.get(card).unwrap().initial_characteristics().clone()));
    id
}

/// A permanent that has been under `p`'s control since the turn began.
fn enter(s: &mut GameState, r: &CardRegistry, p: PlayerId, name: &str) -> ObjectId {
    let id = add(s, r, p, name, Zone::Hand(p));
    let id = s.move_object_to_zone(id, Zone::Battlefield, MoveCause::SpellResolution)
        .expect("entered");
    s.trigger_event_cursor = s.event_log.len();
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    id
}

/// Float `n` mana of `color` in `p`'s pool.
fn float(s: &mut GameState, p: PlayerId, color: ManaColor, n: u32) {
    s.player_mut(p).mana_pool.add_mana(color, n, 0);
}

/// Play on from `s`, choosing for whoever decides: `attack` as the active
/// player's attack, no blocks, `target` for any target prompt, and
/// otherwise a pass; until `done` holds. Panics if it does not within a
/// bound.
fn play_until(
    mut s: GameState, r: &CardRegistry, attack: &[ObjectId], target: Option<ObjectId>,
    done: impl Fn(&GameState) -> bool,
) -> GameState {
    for _ in 0..200 {
        if done(&s) { return s; }
        let acts = legal_actions(&s, r);
        let pick = acts.iter().find(|a| match a {
            Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. } =>
                target.is_some_and(|t| selection.targets.first() == Some(&TargetChoice::Object(t))),
            Action::DeclareAttackers { attackers } => {
                let mut ids: Vec<ObjectId> = attackers.iter().map(|d| d.attacker).collect();
                ids.sort();
                let mut want = attack.to_vec();
                want.sort();
                ids == want
            }
            Action::DeclareBlockers { blockers } => blockers.is_empty(),
            _ => false,
        }).or_else(|| acts.iter().find(|a| matches!(a, Action::PassPriority)))
            .unwrap_or_else(|| panic!("no choice to make among {acts:?}"))
            .clone();
        s = step(s, pick, r).0;
    }
    panic!("the condition never held");
}

/// `p`'s declare attackers step, `attackers` attacking, `p` with priority.
fn attacking(r: &CardRegistry, s: GameState, attackers: &[ObjectId]) -> GameState {
    let p = s.turn.active_player;
    play_until(s, r, attackers, None, |s| {
        s.turn.step == Step::DeclareAttackers
            && s.combat.as_ref().is_some_and(|c| !c.attackers.is_empty())
            && s.priority.player == p
    })
}

/// Is a cast of `card` among `p`'s legal actions?
fn castable(s: &GameState, r: &CardRegistry, card: ObjectId) -> bool {
    legal_actions(s, r).iter().any(|a| matches!(a,
        Action::CastSpell { object_id, .. } if *object_id == card))
}

/// Player 0 attacks with `n` Bears and floats `pool`; may Embercleave be cast?
fn castable_with(n: usize, pool: &[(ManaColor, u32)]) -> bool {
    let r = registry();
    let mut s = table(0);
    let bears: Vec<ObjectId> = (0..n).map(|_| enter(&mut s, &r, 0, BEARS)).collect();
    let cleave = add(&mut s, &r, 0, CLEAVE, Zone::Hand(0));
    let mut s = if n == 0 { s } else { attacking(&r, s, &bears) };
    for &(c, k) in pool { float(&mut s, 0, c, k); }
    castable(&s, &r, cleave)
}

#[test]
fn it_costs_one_less_for_each_attacking_creature() {
    use ManaColor::Red;
    // No attacker: the full {4}{R}{R}.
    assert!(castable_with(0, &[(Red, 6)]));
    assert!(!castable_with(0, &[(Red, 5)]), "five mana without an attacker is short");
    // Two attackers: {2}{R}{R}.
    assert!(castable_with(2, &[(Red, 4)]));
    assert!(!castable_with(2, &[(Red, 3)]));
    // Four or more: {R}{R}, the generic part floored at zero.
    assert!(castable_with(4, &[(Red, 2)]), "four attackers take off all four generic");
    assert!(!castable_with(3, &[(Red, 2)]));
    assert!(castable_with(6, &[(Red, 2)]), "more attackers than generic mana: still {{R}}{{R}}");
    assert!(!castable_with(6, &[(Red, 1), (ManaColor::Colorless, 5)]),
        "the reduction never reaches the colored part");
}

/// Player 0 attacks with `n` Bears and floats `pool`; with `tax` not zero,
/// player 1's Bears source a "spells cost {tax} more" effect. Casts
/// Embercleave if a cast is offered and returns the mana left in the pool
/// once it is on the stack; `None` if no cast is offered.
fn cast_leaving(n: usize, pool: &[(ManaColor, u32)], tax: i32) -> Option<usize> {
    let r = registry();
    let mut s = table(0);
    let bears: Vec<ObjectId> = (0..n).map(|_| enter(&mut s, &r, 0, BEARS)).collect();
    if tax != 0 {
        let source = enter(&mut s, &r, 1, BEARS);
        s.add_continuous_effect(ContinuousEffect::spell_cost_modifier(source, ObjectFilter::new(),
            ControllerConstraint::Any, tax, Duration::WhileSourceOnBattlefield));
    }
    let cleave = add(&mut s, &r, 0, CLEAVE, Zone::Hand(0));
    let mut s = if n == 0 { s } else { attacking(&r, s, &bears) };
    for &(c, k) in pool { float(&mut s, 0, c, k); }
    let cast = legal_actions(&s, &r).into_iter().find(|a| matches!(a,
        Action::CastSpell { object_id, .. } if *object_id == cleave))?;
    let s = step(s, cast, &r).0;
    assert!(s.objects.objects_in_zone(Zone::Stack).any(|o|
        r.interner().resolve(r.get(o.card_id).unwrap().name) == Some(CLEAVE)), "Embercleave is on the stack");
    Some(s.player(0).mana_pool.total())
}

/// The cast is charged the reduced cost, not only offered at it.
#[test]
fn a_reduced_cast_pays_only_the_reduced_cost() {
    use ManaColor::Red;
    assert_eq!(cast_leaving(1, &[(Red, 6)], 0), Some(1), "one attacker: {{3}}{{R}}{{R}} paid from six");
    assert_eq!(cast_leaving(4, &[(Red, 2)], 0), Some(0), "four attackers: {{R}}{{R}}, the pool spent");
    assert_eq!(cast_leaving(6, &[(Red, 3)], 0), Some(1), "six attackers still pay {{R}}{{R}}");
}

/// Its reduction and a tax from another permanent add up before the
/// generic part is floored (CR 601.2f): {4} + {1} - attackers.
#[test]
fn it_adds_up_with_a_tax_before_the_floor() {
    use ManaColor::Red;
    assert_eq!(cast_leaving(0, &[(Red, 6)], 1), None, "no attacker: {{5}}{{R}}{{R}}");
    assert_eq!(cast_leaving(4, &[(Red, 2)], 1), None, "four attackers against the tax leave {{1}}");
    assert_eq!(cast_leaving(4, &[(Red, 3)], 1), Some(0));
    assert_eq!(cast_leaving(5, &[(Red, 2)], 1), Some(0), "five attackers absorb the tax: {{R}}{{R}}");
}

#[test]
fn the_opponents_attackers_do_not_count() {
    let r = registry();
    let mut s = table(1);
    let theirs: Vec<ObjectId> = (0..4).map(|_| enter(&mut s, &r, 1, BEARS)).collect();
    let cleave = add(&mut s, &r, 0, CLEAVE, Zone::Hand(0));
    let mut s = attacking(&r, s, &theirs);
    s.priority.give_to(0);
    float(&mut s, 0, ManaColor::Red, 2);
    assert!(!castable(&s, &r, cleave), "four attackers of the opponent's take off nothing");
    float(&mut s, 0, ManaColor::Red, 4);
    assert!(castable(&s, &r, cleave), "at full cost, with flash, on the opponent's turn");
}

#[test]
fn it_is_cast_with_flash_during_combat() {
    let r = registry();
    let mut s = table(0);
    let bear = enter(&mut s, &r, 0, BEARS);
    let cleave = add(&mut s, &r, 0, CLEAVE, Zone::Hand(0));
    let mut s = attacking(&r, s, &[bear]);
    float(&mut s, 0, ManaColor::Red, 5);
    assert_eq!(s.turn.step, Step::DeclareAttackers);
    assert!(castable(&s, &r, cleave), "flash: castable in the declare attackers step");
}

/// Cast Embercleave in player 0's declare attackers step with `bears`
/// attacking, attach it to `onto`, and let the trigger resolve.
fn cleave_in(r: &CardRegistry, bears: &[ObjectId], onto: ObjectId, s: GameState) -> (GameState, ObjectId) {
    let mut s = attacking(r, s, bears);
    float(&mut s, 0, ManaColor::Red, 6);
    let cast = legal_actions(&s, r).into_iter().find(|a| matches!(a,
        Action::CastSpell { object_id, .. }
            if s.objects.get(*object_id).is_some_and(|o| r.get(o.card_id).is_some_and(|d|
                r.interner().resolve(d.name) == Some(CLEAVE)))))
        .expect("Embercleave is castable");
    let s = step(s, cast, r).0;
    let s = play_until(s, r, bears, Some(onto), |s| {
        s.stack.is_empty() && s.pending_choice.is_none()
            && s.objects.objects_in_zone(Zone::Battlefield).any(|o|
                r.interner().resolve(r.get(o.card_id).unwrap().name) == Some(CLEAVE))
    });
    let cleave = s.objects.objects_in_zone(Zone::Battlefield)
        .find(|o| r.interner().resolve(r.get(o.card_id).unwrap().name) == Some(CLEAVE))
        .unwrap().id;
    (s, cleave)
}

#[test]
fn it_attaches_on_entering() {
    let r = registry();
    let mut s = table(0);
    let bear = enter(&mut s, &r, 0, BEARS);
    let other = enter(&mut s, &r, 0, BEARS);
    add(&mut s, &r, 0, CLEAVE, Zone::Hand(0));
    let (s, cleave) = cleave_in(&r, &[bear], other, s);
    assert_eq!(s.objects.get(cleave).unwrap().attached_to, Some(other),
        "attached to the creature its trigger targeted, attacking or not");
    assert_eq!((s.computed_power(other), s.computed_toughness(other)), (Some(3), Some(3)));
    assert!(s.has_keyword(other, &KeywordAbility::DoubleStrike));
    assert!(s.has_keyword(other, &KeywordAbility::Trample));
    assert_eq!(s.computed_power(bear), Some(2), "the other Bears get nothing");
}

#[test]
fn double_strike_deals_damage_in_both_steps() {
    let r = registry();
    let mut s = table(0);
    let bear = enter(&mut s, &r, 0, BEARS);
    add(&mut s, &r, 0, CLEAVE, Zone::Hand(0));
    let (s, _) = cleave_in(&r, &[bear], bear, s);
    let s = play_until(s, &r, &[bear], None, |s| s.turn.phase == Phase::PostCombatMain);
    assert_eq!(s.player(1).life, 20 - 3 - 3,
        "a 3/3 with double strike, unblocked, deals 3 in each damage step");
}

#[test]
fn re_equipping_moves_the_bonus() {
    let r = registry();
    let mut s = table(0);
    let bear = enter(&mut s, &r, 0, BEARS);
    let other = enter(&mut s, &r, 0, BEARS);
    add(&mut s, &r, 0, CLEAVE, Zone::Hand(0));
    let (s, cleave) = cleave_in(&r, &[bear], bear, s);
    let mut s = play_until(s, &r, &[bear], None, |s| s.turn.phase == Phase::PostCombatMain
        && s.stack.is_empty() && s.priority.player == 0);
    float(&mut s, 0, ManaColor::Colorless, 3);
    let equip = legal_actions(&s, &r).into_iter().find(|a| matches!(a,
        Action::ActivateAbility { source, targets, .. }
            if *source == cleave && targets.targets.first() == Some(&TargetChoice::Object(other))))
        .expect("Equip {3} onto the other Bears is offered");
    let s = step(s, equip, &r).0;
    let s = play_until(s, &r, &[], None, |s| s.stack.is_empty());
    assert_eq!(s.objects.get(cleave).unwrap().attached_to, Some(other));
    assert_eq!(s.computed_power(other), Some(3));
    assert!(s.has_keyword(other, &KeywordAbility::DoubleStrike));
    assert_eq!(s.computed_power(bear), Some(2), "the bonus left with the Equipment");
    assert!(!s.has_keyword(bear, &KeywordAbility::DoubleStrike));
    assert!(!s.has_keyword(bear, &KeywordAbility::Trample));
}
