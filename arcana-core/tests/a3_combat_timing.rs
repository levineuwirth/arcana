// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The draw step and combat as the Comprehensive Rules have them: each
//! step's turn-based action happens as the step begins, before anyone has
//! priority (A1.5ct); damage is divided among blockers freely (A1.5cs);
//! who strikes first is settled as combat damage begins (A1.5cu); lethal
//! damage counts pumps (A1.5cv). Scenario names in the comments are PREME
//! Oracle's, in `scenarios/core/`.
use arcana_core::actions::{Action, DecisionContext};
use arcana_core::combat::{AttackerDeclaration, BlockerDeclaration, DefendingEntity};
use arcana_core::effects::KeywordAbility as K;
use arcana_core::engine::{step, EngineYield};
use arcana_core::events::MoveCause;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{TriggerCondition, TriggerFrequency, TriggeredAbilityDef};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{PlayerId, PtValue, TypeLine};
use arcana_core::zones::Zone;

const BEARS: &str = "Grizzly Bears";

fn registry() -> CardRegistry {
    let mut r = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut r);
    r
}

/// `you` to act at the start of `phase`, with ten Mountains in each library.
fn table(r: &CardRegistry, you: PlayerId, turn: u32, phase: Phase, step: Step) -> GameState {
    let mut s = GameState::new(2, 20261219);
    s.turn.active_player = you;
    s.turn.turn_number = turn;
    s.turn.phase = phase;
    s.turn.step = step;
    s.priority.give_to(you);
    for p in [0, 1] {
        for _ in 0..10 { add(&mut s, r, p, "Mountain", Zone::Library(p)); }
    }
    s
}

fn add(s: &mut GameState, r: &CardRegistry, p: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card = r.card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, p, zone, card,
        r.get(card).unwrap().initial_characteristics().clone()));
    if let Zone::Library(owner) = zone {
        s.player_mut(owner).library_top_to_bottom.insert(0, id);
    }
    id
}

fn enter(s: &mut GameState, r: &CardRegistry, p: PlayerId, name: &str) -> ObjectId {
    let id = add(s, r, p, name, Zone::Hand(p));
    let id = s.move_object_to_zone(id, Zone::Battlefield, MoveCause::SpellResolution).expect("entered");
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    s.trigger_event_cursor = s.event_log.len();
    id
}

/// A Grizzly Bears made into a `p`/`t` with `keywords`.
fn body(s: &mut GameState, r: &CardRegistry, who: PlayerId, p: i32, t: i32, keywords: &[K]) -> ObjectId {
    let id = enter(s, r, who, BEARS);
    let c = &mut s.objects.get_mut(id).unwrap().characteristics;
    c.power = Some(PtValue::Fixed(p));
    c.toughness = Some(PtValue::Fixed(t));
    c.keywords.extend(keywords.iter().cloned());
    id
}

fn gain(s: &mut GameState, id: ObjectId, k: K) {
    s.objects.get_mut(id).unwrap().characteristics.keywords.push(k);
}

fn act(s: GameState, r: &CardRegistry, pick: impl Fn(&Action) -> bool) -> GameState {
    let legal = legal_actions(&s, r);
    let chosen = legal.iter().find(|a| pick(a))
        .unwrap_or_else(|| panic!("no such action at {:?}: {legal:?}", s.turn.step)).clone();
    step(s, chosen, r).0
}

fn pass(s: GameState, r: &CardRegistry) -> GameState { act(s, r, Action::is_pass) }

fn declaring_blocks(s: &GameState, r: &CardRegistry) -> bool {
    legal_actions(s, r).iter().any(|a| matches!(a, Action::DeclareBlockers { .. }))
}

fn dividing(s: &GameState) -> bool {
    s.combat.as_ref().is_some_and(|c| c.pending_damage_assignment.is_some())
}

/// Pass until `step` holds with an empty stack and a player has priority.
fn to(mut s: GameState, r: &CardRegistry, step_: Step) -> GameState {
    for _ in 0..40 {
        if s.turn.step == step_ && s.stack_is_empty() { return s; }
        s = pass(s, r);
    }
    panic!("never reached {step_:?}");
}

/// From the first main phase to the declare attackers step, attacking with
/// `attackers`; the active player has priority.
fn attack(s: GameState, r: &CardRegistry, attackers: &[ObjectId]) -> GameState {
    let foe = 1 - s.active_player();
    let want: Vec<AttackerDeclaration> = attackers.iter()
        .map(|a| AttackerDeclaration { attacker: *a, defending: DefendingEntity::Player(foe) }).collect();
    let s = pass(pass(s, r), r); // to the beginning of combat
    let s = pass(pass(s, r), r);
    act(s, r, |a| matches!(a, Action::DeclareAttackers { attackers } if *attackers == want))
}

/// On to the declare blockers step, blocking `attacker` with `blockers`.
fn block(s: GameState, r: &CardRegistry, pairs: &[(ObjectId, ObjectId)]) -> GameState {
    let s = pass(pass(s, r), r);
    let want: Vec<BlockerDeclaration> = pairs.iter()
        .map(|&(blocker, blocking)| BlockerDeclaration { blocker, blocking }).collect();
    assert!(declaring_blocks(&s, r), "blocks come before anyone has priority");
    assert!(s.stack_is_empty());
    step(s, Action::DeclareBlockers { blockers: want }, r).0
}

/// `p`, who has priority, casts `name` from hand on `target` with a land of
/// its color, and it resolves.
fn cast(mut s: GameState, r: &CardRegistry, p: PlayerId, name: &str, land: &str, target: ObjectId) -> GameState {
    if s.priority_player() != p { s = pass(s, r); }
    let spell = add(&mut s, r, p, name, Zone::Hand(p));
    for _ in 0..2 {
        let land = enter(&mut s, r, p, land);
        s = act(s, r, |a| matches!(a, Action::ActivateAbility { source, .. } if *source == land));
    }
    s = act(s, r, |a| matches!(a, Action::CastSpell { object_id, targets, .. }
        if *object_id == spell && format!("{targets:?}").contains(&format!("Object({target})"))));
    while !s.stack_is_empty() { s = pass(s, r); }
    s
}

fn alive(s: &GameState, id: ObjectId) -> bool {
    s.objects.get(id).is_some_and(|o| o.zone == Zone::Battlefield)
}

fn damage(s: &GameState, id: ObjectId) -> u32 { s.objects.get(id).unwrap().damage_marked }

/// The amounts each offered division gives the blockers, in order.
fn divisions(s: &GameState, r: &CardRegistry) -> Vec<Vec<u32>> {
    legal_actions(s, r).iter().filter_map(|a| match a {
        Action::AssignCombatDamage { distributions } =>
            Some(distributions[0].distribution.iter().map(|(_, n)| *n).collect()),
        _ => None,
    }).collect()
}

fn divide(s: GameState, r: &CardRegistry, want: &[u32]) -> GameState {
    act(s, r, |a| matches!(a, Action::AssignCombatDamage { distributions }
        if distributions[0].distribution.iter().map(|(_, n)| *n).eq(want.iter().copied())))
}

// --- The draw step ------------------------------------------------------

/// CR 504.1, 504.2: the card is drawn before anyone has priority, and can be
/// cast in that draw step; a draw step trigger resolves after it
/// (`draw-step-turn-based-draw-does-not-use-stack-and-gives-priority`).
#[test]
fn the_turns_card_is_drawn_before_priority_in_the_draw_step() {
    let r = registry();
    for you in [0, 1] {
        let mut s = table(&r, you, 2, Phase::Beginning, Step::Upkeep);
        add(&mut s, &r, you, "Lightning Bolt", Zone::Library(you));
        let land = enter(&mut s, &r, you, "Mountain");
        enter(&mut s, &r, you, "Howling Mine");
        let s = pass(pass(s, &r), &r);
        assert_eq!((s.turn.step, s.priority_player()), (Step::Draw, you));
        assert_eq!(s.objects.count_in_zone(Zone::Hand(you)), 1, "seat {you}: the turn's card");
        assert_eq!(s.stack.len(), 1, "Howling Mine's trigger waits on the stack");
        let s = act(s, &r, |a| matches!(a, Action::ActivateAbility { source, .. } if *source == land));
        let s = act(s, &r, |a| matches!(a, Action::CastSpell { .. }));
        assert_eq!((s.turn.step, s.stack.len()), (Step::Draw, 2));
        let s = to(s, &r, Step::Draw);
        assert_eq!(s.objects.count_in_zone(Zone::Hand(you)), 1, "Howling Mine's card");
        let s = pass(pass(s, &r), &r);
        assert_eq!(s.turn.phase, Phase::PreCombatMain);
        assert_eq!(s.objects.count_in_zone(Zone::Hand(you)), 1, "and no draw on leaving the step");
    }
}

/// CR 103.8a (`starting-player-skips-first-draw-step`).
#[test]
fn the_first_player_has_no_draw_step_on_turn_one() {
    let r = registry();
    for you in [0, 1] {
        let s = table(&r, you, 1, Phase::Beginning, Step::Upkeep);
        let s = pass(pass(s, &r), &r);
        assert_eq!((s.turn.phase, s.turn.step), (Phase::PreCombatMain, Step::Main));
        assert_eq!(s.objects.count_in_zone(Zone::Hand(you)), 0, "seat {you}");
    }
}

// --- The steps of combat ------------------------------------------------

/// Every decision of a combat with a block, in order: one round of priority
/// in each step, after the step's turn-based action.
#[test]
fn each_combat_step_acts_first_and_gives_priority_once() {
    let r = registry();
    for you in [0, 1] {
        let foe = 1 - you;
        let mut s = table(&r, you, 2, Phase::PreCombatMain, Step::Main);
        let mine = body(&mut s, &r, you, 2, 3, &[]);
        let theirs = body(&mut s, &r, foe, 1, 3, &[]);
        let mut s = pass(pass(s, &r), &r);
        let mut seen = Vec::new();
        while s.turn.phase == Phase::Combat {
            let (a, what) = {
                let legal = legal_actions(&s, &r);
                let pick = |f: &dyn Fn(&Action) -> bool| legal.iter().find(|a| f(a)).cloned();
                if let Some(a) = pick(&|a| matches!(a, Action::DeclareAttackers { attackers } if !attackers.is_empty())) {
                    (a, "attack")
                } else if let Some(a) = pick(&|a| matches!(a, Action::DeclareBlockers { blockers } if !blockers.is_empty())) {
                    (a, "block")
                } else { (Action::PassPriority, "pass") }
            };
            seen.push((s.turn.step, s.priority_player(), what, damage(&s, mine), damage(&s, theirs)));
            s = step(s, a, &r).0;
        }
        use Step::*;
        assert_eq!(seen, [
            (BeginCombat, you, "pass", 0, 0), (BeginCombat, foe, "pass", 0, 0),
            (DeclareAttackers, you, "attack", 0, 0),
            (DeclareAttackers, you, "pass", 0, 0), (DeclareAttackers, foe, "pass", 0, 0),
            (DeclareBlockers, foe, "block", 0, 0),
            (DeclareBlockers, you, "pass", 0, 0), (DeclareBlockers, foe, "pass", 0, 0),
            (CombatDamageRegular, you, "pass", 1, 2), (CombatDamageRegular, foe, "pass", 1, 2),
            (EndCombat, you, "pass", 1, 2), (EndCombat, foe, "pass", 1, 2),
        ], "seat {you}");
    }
}

/// CR 508.8 (`no-attackers-skips-declare-blockers-and-combat-damage`). The
/// steps are skipped when no creature attacked, not when the one that did
/// has left combat.
#[test]
fn blockers_and_damage_are_skipped_only_if_nothing_attacked() {
    let r = registry();
    for you in [0, 1] {
        let mut s = table(&r, you, 2, Phase::PreCombatMain, Step::Main);
        let mine = enter(&mut s, &r, you, BEARS);
        let none = attack(s.clone(), &r, &[]);
        assert_eq!((none.turn.step, none.priority_player()), (Step::DeclareAttackers, you));
        let none = pass(pass(none, &r), &r);
        assert_eq!(none.turn.step, Step::EndCombat, "seat {you}");

        let mut gone = attack(s, &r, &[mine]);
        gone.remove_from_combat(mine);
        let gone = pass(pass(gone, &r), &r);
        assert_eq!(gone.turn.step, Step::DeclareBlockers);
        assert!(declaring_blocks(&gone, &r));
        let gone = act(gone, &r, |a| matches!(a, Action::DeclareBlockers { .. }));
        let gone = pass(pass(gone, &r), &r);
        assert_eq!(gone.turn.step, Step::CombatDamageRegular);
        assert_eq!(gone.player(1 - you).life, 20);
    }
}

/// CR 509.1: a spell cast by the attacker resolves in the declare attackers
/// step, and the defender can answer it, before blocks.
#[test]
fn no_spell_is_on_the_stack_while_blocks_are_declared() {
    let r = registry();
    for you in [0, 1] {
        let foe = 1 - you;
        let mut s = table(&r, you, 2, Phase::PreCombatMain, Step::Main);
        let mine = enter(&mut s, &r, you, BEARS);
        let theirs = enter(&mut s, &r, foe, BEARS);
        let bolt = add(&mut s, &r, you, "Lightning Bolt", Zone::Hand(you));
        let land = enter(&mut s, &r, you, "Mountain");
        let s = attack(s, &r, &[mine]);
        let s = act(s, &r, |a| matches!(a, Action::ActivateAbility { source, .. } if *source == land));
        let s = act(s, &r, |a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == bolt && format!("{targets:?}").contains(&format!("Object({theirs})"))));
        let s = pass(s, &r);
        assert_eq!((s.turn.step, s.priority_player(), s.stack.len()), (Step::DeclareAttackers, foe, 1));
        assert!(!declaring_blocks(&s, &r), "seat {you}: the defender can respond to the Bolt first");
        let s = pass(s, &r);
        assert!(!alive(&s, theirs), "it resolved");
        let s = pass(pass(s, &r), &r);
        assert!(declaring_blocks(&s, &r) && s.stack_is_empty());
        assert!(legal_actions(&s, &r).iter().all(|a| !matches!(a,
            Action::DeclareBlockers { blockers } if !blockers.is_empty())), "nothing is left to block");
    }
}

/// CR 508.2: what triggers as the declare attackers step begins goes on the
/// stack after the attack is declared.
#[test]
fn a_step_beginning_trigger_waits_for_the_declaration() {
    let mut r = registry();
    let name = r.interner_mut().intern("Herald of the Charge");
    r.register(CardDefinition::new(name, Characteristics {
        name,
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    }).with_triggered_ability(TriggeredAbilityDef {
        id: 1,
        trigger_condition: TriggerCondition::StepBegins {
            step: Step::DeclareAttackers, whose: ControllerConstraint::Any,
        },
        intervening_if: None,
        effect: |_, _, _| Vec::new(),
        trigger_zones: vec![Zone::Battlefield],
        frequency: TriggerFrequency::EachTime,
        target_requirements: Vec::new(),
    }));
    for you in [0, 1] {
        let mut s = table(&r, you, 2, Phase::PreCombatMain, Step::Main);
        enter(&mut s, &r, you, "Herald of the Charge");
        let s = pass(pass(s, &r), &r);
        let s = pass(pass(s, &r), &r);
        assert!(legal_actions(&s, &r).iter().any(|a| matches!(a, Action::DeclareAttackers { .. })));
        assert!(s.stack_is_empty(), "seat {you}");
        let s = act(s, &r, |a| matches!(a, Action::DeclareAttackers { attackers } if attackers.is_empty()));
        assert_eq!((s.turn.step, s.stack.len()), (Step::DeclareAttackers, 1));
    }
}

/// "Whenever a player attacks" (CR 508.6): either player, and not when
/// nothing is declared.
#[test]
fn avatar_roku_triggers_when_a_player_attacks_with_something() {
    let r = registry();
    for you in [0, 1] {
        for keeper in [0, 1] {
            let mut s = table(&r, you, 2, Phase::PreCombatMain, Step::Main);
            enter(&mut s, &r, keeper, "Avatar Roku, Firebender");
            let mine = enter(&mut s, &r, you, BEARS);
            assert!(attack(s.clone(), &r, &[]).stack_is_empty());
            assert_eq!(attack(s, &r, &[mine]).stack.len(), 1);
        }
    }
}

/// CR 510.3a: what triggers on combat damage resolves in that step.
#[test]
fn a_damage_trigger_resolves_in_the_combat_damage_step() {
    let r = registry();
    for you in [0, 1] {
        let mut s = table(&r, you, 2, Phase::PreCombatMain, Step::Main);
        let thief = enter(&mut s, &r, you, "Thieving Magpie");
        let s = block(attack(s, &r, &[thief]), &r, &[]);
        let s = pass(pass(s, &r), &r);
        assert_eq!((s.turn.step, s.stack.len()), (Step::CombatDamageRegular, 1));
        let s = to(s, &r, Step::CombatDamageRegular);
        assert_eq!(s.objects.count_in_zone(Zone::Hand(you)), 1, "seat {you}");
    }
}

// --- Dividing damage ----------------------------------------------------

/// CR 510.1c (`attacker-blocked-by-several-divides-damage-freely`,
/// `multi-blocked-attacker-may-assign-all-damage-to-one-blocker`).
#[test]
fn an_attacker_divides_its_damage_among_its_blockers_freely() {
    let r = registry();
    for you in [0, 1] {
        let foe = 1 - you;
        let mut s = table(&r, you, 2, Phase::PreCombatMain, Step::Main);
        let mine = body(&mut s, &r, you, 4, 7, &[]);
        let (a, b) = (body(&mut s, &r, foe, 3, 3, &[]), body(&mut s, &r, foe, 3, 3, &[]));
        let s = block(attack(s, &r, &[mine]), &r, &[(a, mine), (b, mine)]);
        assert_eq!(s.priority_player(), you, "priority follows blocks; there is no order to choose");
        let s = pass(pass(s, &r), &r);
        assert!(dividing(&s) && s.stack_is_empty());
        assert_eq!(s.turn.step, Step::CombatDamageRegular);
        let offered = divisions(&s, &r);
        assert_eq!(offered[0], [3, 1], "the division that kills the most is first");
        let mut sorted = offered.clone();
        sorted.sort();
        assert_eq!(sorted, [[0, 4], [1, 3], [2, 2], [3, 1], [4, 0]], "seat {you}");
        let even = divide(s.clone(), &r, &[2, 2]);
        assert_eq!((damage(&even, a), damage(&even, b)), (2, 2));
        assert_eq!((even.turn.step, even.priority_player()), (Step::CombatDamageRegular, you));
        let one = divide(s, &r, &[0, 4]);
        assert!(alive(&one, a) && !alive(&one, b));
    }
}

/// CR 702.19b: a trampler sends nothing past a blocker it doesn't assign
/// lethal damage, counting every pump (`trample.yaml`).
#[test]
fn a_trampler_owes_each_blocker_lethal_damage_counting_pumps() {
    let r = registry();
    for you in [0, 1] {
        let foe = 1 - you;
        let mut s = table(&r, you, 2, Phase::PreCombatMain, Step::Main);
        let mine = body(&mut s, &r, you, 7, 7, &[K::Trample]);
        let theirs = enter(&mut s, &r, foe, BEARS);
        let s = block(attack(s, &r, &[mine]), &r, &[(theirs, mine)]);
        let s = cast(s, &r, foe, "Giant Growth", "Forest", theirs);
        assert_eq!(s.computed_toughness(theirs), Some(5));
        let s = pass(pass(s, &r), &r);
        assert_eq!(divisions(&s, &r), [[5], [7], [6]], "seat {you}: at least 5 to the 5/5");
        let s = divide(s, &r, &[5]);
        assert_eq!(s.player(foe).life, 18);
        assert!(!alive(&s, theirs));

        // Two blockers it can't both kill: all of it stays on them.
        let mut s = table(&r, you, 2, Phase::PreCombatMain, Step::Main);
        let mine = body(&mut s, &r, you, 4, 7, &[K::Trample]);
        let (a, b) = (body(&mut s, &r, foe, 1, 3, &[]), body(&mut s, &r, foe, 1, 3, &[]));
        let s = block(attack(s, &r, &[mine]), &r, &[(a, mine), (b, mine)]);
        let s = pass(pass(s, &r), &r);
        assert!(divisions(&s, &r).iter().all(|d| d.iter().sum::<u32>() == 4));
        assert_eq!(divide(s, &r, &[4, 0]).player(foe).life, 20);
    }
}

// --- First strike -------------------------------------------------------

/// CR 510.4: who has first strike is settled as combat damage begins, so
/// gaining it after blocks works, for an attacker or a blocker
/// (`first-strike.yaml`).
#[test]
fn first_strike_gained_after_blocks_strikes_first() {
    let r = registry();
    for you in [0, 1] {
        for caster in [0, 1] {
            let mut s = table(&r, you, 2, Phase::PreCombatMain, Step::Main);
            let mine = enter(&mut s, &r, you, BEARS);
            let theirs = enter(&mut s, &r, 1 - you, BEARS);
            let (hers, other) = if caster == you { (mine, theirs) } else { (theirs, mine) };
            let s = block(attack(s, &r, &[mine]), &r, &[(theirs, mine)]);
            let s = cast(s, &r, caster, "Kindled Fury", "Mountain", hers);
            let s = pass(pass(s, &r), &r);
            assert_eq!(s.turn.step, Step::CombatDamage, "attacker {you}, caster {caster}");
            assert!(alive(&s, hers) && !alive(&s, other));
            let s = pass(pass(s, &r), &r);
            assert_eq!(s.turn.step, Step::CombatDamageRegular);
            assert_eq!(damage(&s, hers), 0);
        }
    }
}

/// CR 510.4, 702.7c, 702.4b: in the second step strike those that had
/// neither keyword as the first began, and those with double strike now
/// (`first-strike-gained-after-the-first-step`).
#[test]
fn the_second_damage_step_goes_by_what_each_creature_had_in_the_first() {
    let r = registry();
    for you in [0, 1] {
        let mut s = table(&r, you, 2, Phase::PreCombatMain, Step::Main);
        let quick = body(&mut s, &r, you, 1, 1, &[K::FirstStrike]);
        let turned = body(&mut s, &r, you, 2, 2, &[K::FirstStrike]);
        let lost = body(&mut s, &r, you, 4, 4, &[K::FirstStrike]);
        let slow = body(&mut s, &r, you, 8, 8, &[]);
        let s = block(attack(s, &r, &[quick, turned, lost, slow]), &r, &[]);
        let mut s = pass(pass(s, &r), &r);
        assert_eq!((s.turn.step, s.player(1 - you).life), (Step::CombatDamage, 20 - 1 - 2 - 4));
        gain(&mut s, slow, K::FirstStrike);
        gain(&mut s, turned, K::DoubleStrike);
        s.objects.get_mut(lost).unwrap().characteristics.keywords.retain(|k| *k != K::FirstStrike);
        let s = pass(pass(s, &r), &r);
        assert_eq!((s.turn.step, s.player(1 - you).life), (Step::CombatDamageRegular, 13 - 2 - 8),
            "seat {you}: the 8 once, the double striker again, the others not");
        let s = pass(pass(s, &r), &r);
        assert_eq!((s.turn.step, s.player(1 - you).life), (Step::EndCombat, 3));
    }
}

/// CR 702.12b: lethal damage doesn't destroy an indestructible creature,
/// which goes on dealing combat damage, and a trampler owes it no more.
#[test]
fn an_indestructible_creature_with_lethal_damage_still_fights() {
    let r = registry();
    for you in [0, 1] {
        let foe = 1 - you;
        let mut s = table(&r, you, 2, Phase::PreCombatMain, Step::Main);
        let mine = body(&mut s, &r, you, 3, 3, &[K::Trample]);
        let theirs = body(&mut s, &r, foe, 2, 2, &[K::Indestructible]);
        s.objects.get_mut(theirs).unwrap().damage_marked = 2;
        let s = block(attack(s, &r, &[mine]), &r, &[(theirs, mine)]);
        let s = pass(pass(s, &r), &r);
        assert_eq!(divisions(&s, &r)[0], [0]);
        let s = divide(s, &r, &[0]);
        assert_eq!((s.player(foe).life, damage(&s, mine)), (17, 2), "seat {you}");
    }
}

/// CR 510.1a: a creature with no power assigns no damage, so nobody is
/// asked to divide it.
#[test]
fn no_one_divides_the_damage_of_a_creature_without_power() {
    let r = registry();
    let mut s = table(&r, 0, 2, Phase::PreCombatMain, Step::Main);
    let mine = body(&mut s, &r, 0, 0, 4, &[]);
    let (a, b) = (enter(&mut s, &r, 1, BEARS), enter(&mut s, &r, 1, BEARS));
    let s = block(attack(s, &r, &[mine]), &r, &[(a, mine), (b, mine)]);
    let s = pass(s, &r);
    let (s, next) = step(s, Action::PassPriority, &r);
    assert_eq!(s.turn.step, Step::CombatDamageRegular);
    assert!(matches!(next, EngineYield::PendingDecision { context: DecisionContext::Priority, .. }));
    assert!(!alive(&s, mine));
}
