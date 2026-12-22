// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5ee: what the game remembers of this turn's attacks, entries and
//! departures.
//!
//! Raid, revolt, celebration and "each Zubera that died this turn" ask about
//! permanents that have often left since. Before, each was looked up in the
//! arena or among the last-known snapshots, which are dropped at the next
//! sweep after the stack empties, so an attacker that had died stopped
//! counting. Every test here lets two spells resolve in between
//! ([`time_passes`]).

use arcana_core::actions::Action;
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine;
use arcana_core::events::{GameEvent, MoveCause};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, ManaColor, PlayerId, PtValue, TypeLine};
use arcana_core::zones::Zone;

const INSTANT: &str = "Test Instant";
const CREATURE: &str = "Test Creature";
const CHANGELING: &str = "Test Changeling";
const FOUR_DROP: &str = "Test Four Drop";
const LAND: &str = "Test Land";
const PHYREXIAN: &str = "Test Phyrexian";
const HUMAN: &str = "Test Human";
const WALKER: &str = "Test Planeswalker";

fn nothing(_: &GameState, _: &StackEntry, _: &CardRegistry) -> Vec<Effect> { Vec::new() }

fn registry() -> CardRegistry {
    let mut reg = CardRegistry::new();
    for register in [
        arcana_cards::aer::fatal_push::register,
        arcana_cards::chk::silent_chant_zubera::register,
        arcana_cards::fdn::storm_fleet_spy::register,
        arcana_cards::me1::khab_l_ghoul::register,
        arcana_cards::moc::brimaz_blight_of_oreskos::register,
        arcana_cards::pip::white_glove_gourmand::register,
        arcana_cards::spm::spider_uk::register,
    ] {
        register(&mut reg);
    }
    for (name, cost, types, subtype) in [
        (INSTANT, "{0}", TypeLine::INSTANT, None),
        (CREATURE, "{0}", TypeLine::CREATURE, None),
        (CHANGELING, "{0}", TypeLine::CREATURE, None),
        (FOUR_DROP, "{4}", TypeLine::CREATURE, None),
        (LAND, "{0}", TypeLine::LAND, None),
        (PHYREXIAN, "{0}", TypeLine::CREATURE, Some("Phyrexian")),
        (HUMAN, "{0}", TypeLine::CREATURE, Some("Human")),
        (WALKER, "{0}", TypeLine::PLANESWALKER, None),
    ] {
        let sym = reg.interner_mut().intern(name);
        let mut chars = Characteristics {
            name: sym,
            mana_cost: Some(ManaCost::parse(cost).unwrap()),
            types: types.into(),
            keywords: if name == CHANGELING { vec![KeywordAbility::Changeling] } else { Vec::new() },
            power: (types == TypeLine::CREATURE).then_some(PtValue::Fixed(1)),
            toughness: (types == TypeLine::CREATURE).then_some(PtValue::Fixed(1)),
            ..Default::default()
        };
        if let Some(subtype) = subtype {
            chars.subtypes.0.insert(reg.interner_mut().intern(subtype));
        }
        let card = CardDefinition::new(sym, chars);
        reg.register(if types != TypeLine::INSTANT { card } else {
            card.with_spell_ability(SpellAbilityDef {
                text: name.into(), target_requirements: Vec::new(), modal: None, effect: nothing,
            })
        });
    }
    reg
}

fn put(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let card = reg.card_id_by_name(name).expect("a registered card");
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

/// Player 0's main phase, libraries stocked.
fn table(reg: &CardRegistry) -> GameState {
    let mut s = GameState::new(2, 7);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    for p in [0, 1] { for _ in 0..10 { put(&mut s, reg, p, Zone::Library(p), CREATURE); } }
    s.priority.give_to(0);
    s
}

/// `name` enters the battlefield under `p`'s control.
fn enters(s: &mut GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> ObjectId {
    let id = put(s, reg, p, Zone::Hand(p), name);
    s.move_object_to_zone(id, Zone::Battlefield, MoveCause::SpellResolution).expect("it enters")
}

fn dies(s: &mut GameState, id: ObjectId) {
    let owner = s.objects.get(id).expect("on the battlefield").owner;
    s.move_object_to_zone(id, Zone::Graveyard(owner), MoveCause::StateBasedAction);
}

/// `p` casts `name`, at `target` if there is one, and the stack empties.
fn cast(mut s: GameState, reg: &CardRegistry, p: PlayerId, name: &str, target: Option<ObjectId>) -> GameState {
    s.priority.give_to(p);
    let id = put(&mut s, reg, p, Zone::Hand(p), name);
    let action = legal_actions(&s, reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, targets, .. } if *object_id == id
            && target.is_none_or(|t| targets.targets.contains(&TargetChoice::Object(t)))))
        .unwrap_or_else(|| panic!("{name} is castable"));
    let (s, _) = engine::step(s, action, reg);
    pass_until(s, reg, |s| s.stack_is_empty() && s.pending_choice.is_none())
}

/// Two spells resolve, after which no last-known snapshot is left.
fn time_passes(s: GameState, reg: &CardRegistry) -> GameState {
    let s = cast(s, reg, 0, INSTANT, None);
    let mut s = cast(s, reg, 0, INSTANT, None);
    s.priority.give_to(0);
    s
}

/// Pass, or take the first action where there is no passing, until `stop`.
fn pass_until(mut s: GameState, reg: &CardRegistry, stop: impl Fn(&GameState) -> bool) -> GameState {
    for _ in 0..200 {
        if stop(&s) { return s; }
        let acts = legal_actions(&s, reg);
        let act = acts.iter().find(|a| a.is_pass())
            .or_else(|| acts.first()).expect("an action").clone();
        (s, _) = engine::step(s, act, reg);
    }
    panic!("never reached");
}

fn to_next_turn(mut s: GameState, reg: &CardRegistry) -> GameState {
    s.priority.give_to(0);
    pass_until(s, reg, |s| s.turn.active_player == 1)
}

fn hand(s: &GameState, p: PlayerId) -> u32 { script::hand_size(s, p) }

fn tokens(s: &GameState) -> usize {
    s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token).count()
}

/// Raid (Storm Fleet Spy): "if you attacked this turn", whatever became of
/// the attacker.
#[test]
fn raid_remembers_an_attacker_that_has_died() {
    for (attacks, drawn) in [(true, 1), (false, 0)] {
        let reg = registry();
        let mut s = table(&reg);
        let attacker = put(&mut s, &reg, 0, Zone::Battlefield, CREATURE);
        s.objects.get_mut(attacker).unwrap().status.summoning_sick = false;
        let mut s = pass_until(s, &reg, |s| s.turn.step == Step::DeclareAttackers
            && legal_actions(s, &reg).iter().any(|a| matches!(a, Action::DeclareAttackers { .. })));
        let attackers = if attacks {
            vec![AttackerDeclaration { attacker, defending: DefendingEntity::Player(1) }]
        } else { Vec::new() };
        (s, _) = engine::step(s, Action::DeclareAttackers { attackers }, &reg);
        dies(&mut s, attacker);
        let s = pass_until(s, &reg, |s| s.turn.phase == Phase::PostCombatMain);
        let mut s = time_passes(s, &reg);
        s.player_mut(0).mana_pool.add_mana(ManaColor::Blue, 3, 0);
        let before = hand(&s, 0);
        let s = cast(s, &reg, 0, "Storm Fleet Spy", None);
        assert_eq!(hand(&s, 0) - before, drawn, "attacked: {attacks}");
        assert!(!script::player_attacked_this_turn(&s, 1), "player 1 did not attack");
        let s = to_next_turn(s, &reg);
        assert!(!script::player_attacked_this_turn(&s, 0), "a new turn");
    }
}

/// Revolt (Fatal Push): the permanent counts for the player who controlled it
/// as it left, not for its owner.
#[test]
fn revolt_remembers_who_controlled_what_left() {
    for (owner, controller, revolt) in [(0, 0, true), (1, 1, false), (0, 1, false), (1, 0, true)] {
        let reg = registry();
        let mut s = table(&reg);
        let left = put(&mut s, &reg, owner, Zone::Battlefield, LAND);
        s.objects.get_mut(left).unwrap().controller = controller;
        let target = put(&mut s, &reg, 1, Zone::Battlefield, FOUR_DROP);
        dies(&mut s, left);
        let mut s = time_passes(s, &reg);
        s.player_mut(0).mana_pool.add_mana(ManaColor::Black, 1, 0);
        let s = cast(s, &reg, 0, "Fatal Push", Some(target));
        assert_eq!(s.objects.get(target).is_none(), revolt, "owner {owner}, controller {controller}");
        let s = to_next_turn(s, &reg);
        assert!(!script::permanent_left_battlefield_this_turn(&s, controller), "a new turn");
    }
}

/// Spider-UK: "if two or more creatures entered the battlefield under your
/// control this turn", whether or not they are still there.
#[test]
fn a_creature_that_entered_and_died_did_enter() {
    for (names, gained) in [([CREATURE, CREATURE], 2), ([CREATURE, LAND], 0)] {
        let reg = registry();
        let mut s = table(&reg);
        put(&mut s, &reg, 0, Zone::Battlefield, "Spider-UK");
        for name in names {
            let id = enters(&mut s, &reg, 0, name);
            dies(&mut s, id);
        }
        let s = time_passes(s, &reg);
        let before = s.player(0).life;
        let s = to_next_turn(s, &reg);
        assert_eq!(s.player(0).life - before, gained, "{names:?}");
    }
}

/// What entered is what it was then, though it is still on the battlefield
/// and something else now.
#[test]
fn an_entry_is_remembered_as_it_was() {
    let reg = registry();
    let mut s = table(&reg);
    let mine = |s: &GameState, f: ObjectFilter, you| script::entered_this_turn_matching(
        s, &f.controlled_by(ControllerConstraint::You), you);
    let stolen = enters(&mut s, &reg, 0, CREATURE);
    Effect::ChangeControl { target: stolen, new_controller: 1 }.execute(&mut s);
    assert_eq!(mine(&s, ObjectFilter::creature(), 0), 1, "it entered under player 0's control");
    assert_eq!(mine(&s, ObjectFilter::creature(), 1), 0);

    let land = enters(&mut s, &reg, 0, LAND);
    s.add_continuous_effect(ContinuousEffect::add_type(
        land, land, TypeLine::CREATURE.into(), Duration::EndOfTurn));
    assert_eq!(script::count_matching(&s, &ObjectFilter::creature(), 0), 2, "the land is a creature now");
    assert_eq!(mine(&s, ObjectFilter::creature(), 0), 1, "it was not one as it entered");
}

/// Silent-Chant Zubera: 2 life "for each Zubera that died this turn". A
/// Changeling was one (CR 702.73a).
#[test]
fn each_zubera_that_died_counts_to_the_end_of_the_turn() {
    for (first, gained) in [("Silent-Chant Zubera", 2 + 4), (CHANGELING, 4), (CREATURE, 2)] {
        let reg = registry();
        let mut s = table(&reg);
        let a = put(&mut s, &reg, 1, Zone::Battlefield, first);
        let b = put(&mut s, &reg, 1, Zone::Battlefield, "Silent-Chant Zubera");
        let before = s.player(1).life;
        dies(&mut s, a);
        let mut s = time_passes(s, &reg);
        dies(&mut s, b);
        let s = time_passes(s, &reg);
        assert_eq!(s.player(1).life - before, gained, "{first} died first");
    }
}

/// Brimaz: "if a Phyrexian died under your control this turn, proliferate".
#[test]
fn brimaz_counts_phyrexians_you_controlled() {
    for (controller, counters) in [(0, 2), (1, 1)] {
        let reg = registry();
        let mut s = table(&reg);
        let brimaz = put(&mut s, &reg, 0, Zone::Battlefield, "Brimaz, Blight of Oreskos");
        s.objects.get_mut(brimaz).unwrap().add_counters(CounterKind::PlusOnePlusOne, 1);
        let left = put(&mut s, &reg, controller, Zone::Battlefield, PHYREXIAN);
        dies(&mut s, left);
        let mut s = time_passes(s, &reg);
        s.priority.give_to(0);
        // Proliferate offers its choices; take the one that adds a counter.
        for _ in 0..200 {
            if s.turn.active_player == 1 { break; }
            let acts = legal_actions(&s, &reg);
            let act = acts.iter().find(|a| a.is_pass()).or_else(|| acts.last()).unwrap().clone();
            (s, _) = engine::step(s, act, &reg);
        }
        assert_eq!(s.turn.active_player, 1);
        assert_eq!(s.objects.get(brimaz).unwrap().count_counters(CounterKind::PlusOnePlusOne), counters,
            "a Phyrexian of player {controller}'s");
    }
}

/// White Glove Gourmand: "if another Human died under your control this turn".
#[test]
fn gourmand_counts_humans_you_controlled() {
    for (controller, food) in [(0, 1), (1, 0)] {
        let reg = registry();
        let mut s = table(&reg);
        put(&mut s, &reg, 0, Zone::Battlefield, "White Glove Gourmand");
        let left = put(&mut s, &reg, controller, Zone::Battlefield, HUMAN);
        dies(&mut s, left);
        let s = to_next_turn(time_passes(s, &reg), &reg);
        assert_eq!(tokens(&s), food, "a Human of player {controller}'s");
    }
}

/// Khabál Ghoul: a counter "for each creature that died this turn".
#[test]
fn khabal_ghoul_counts_every_creature() {
    let reg = registry();
    let mut s = table(&reg);
    let ghoul = put(&mut s, &reg, 0, Zone::Battlefield, "Khabál Ghoul");
    for (p, name) in [(0, CREATURE), (1, HUMAN), (1, LAND)] {
        let id = put(&mut s, &reg, p, Zone::Battlefield, name);
        dies(&mut s, id);
    }
    assert_eq!(s.event_log.iter().filter(|e| matches!(e, GameEvent::Dies { .. })).count(), 2);
    let s = to_next_turn(time_passes(s, &reg), &reg);
    assert_eq!(s.objects.get(ghoul).unwrap().count_counters(CounterKind::PlusOnePlusOne), 2);
}

/// A planeswalker dies too, and is not "a creature that died". A land that
/// was a creature when it died is one.
#[test]
fn a_dead_planeswalker_is_not_a_creature_that_died() {
    let reg = registry();
    let mut s = table(&reg);
    let walker = put(&mut s, &reg, 0, Zone::Battlefield, WALKER);
    let land = put(&mut s, &reg, 1, Zone::Battlefield, LAND);
    s.add_continuous_effect(ContinuousEffect::add_type(
        land, land, TypeLine::CREATURE.into(), Duration::EndOfTurn));
    dies(&mut s, walker);
    dies(&mut s, land);
    assert_eq!(s.event_log.iter().filter(|e| matches!(e, GameEvent::Dies { .. })).count(), 2);
    let s = time_passes(s, &reg);
    assert_eq!(script::creatures_died_this_turn(&s), 1);
    assert_eq!(script::creatures_died_this_turn_controlled_by(&s, 0), 0);
    assert_eq!(script::creatures_died_this_turn_controlled_by(&s, 1), 1);
}

/// Creatures that die together are each as they were before any had left, so
/// one that was a Human because of another is still a Human that died.
#[test]
fn creatures_that_die_together_keep_what_they_gave_each_other() {
    let reg = registry();
    let mut s = table(&reg);
    let lord = put(&mut s, &reg, 0, Zone::Battlefield, CREATURE);
    let other = put(&mut s, &reg, 0, Zone::Battlefield, CREATURE);
    let mut human = arcana_core::types::SubtypeSet::default();
    human.0.insert(reg.interner().lookup("Human").unwrap());
    s.add_continuous_effect(ContinuousEffect::add_subtypes(
        lord, other, human, Duration::WhileSourceOnBattlefield));
    Effect::ForEach {
        targets: vec![lord, other],
        effect: Box::new(Effect::DestroyPermanent { target: arcana_core::objects::NULL_OBJECT_ID }),
    }.execute(&mut s);
    assert!(s.objects.get(lord).is_none() && s.objects.get(other).is_none());
    let s = time_passes(s, &reg);
    assert_eq!(script::creatures_of_subtype_died_this_turn(&s, &reg, "Human"), 1);
}

/// A card function may count this turn's entries ([`arcana_core::char_cache`]),
/// so an entering creature's characteristics are worked out once its own entry
/// is in the log, and the cache keeps no earlier answer.
#[test]
fn an_entering_creature_counts_its_own_entry() {
    fn per_entry(s: &GameState, _: ObjectId) -> (i32, i32) {
        let start = s.turn_event_log_start.min(s.event_log.len());
        let n = s.event_log[start..].iter()
            .filter(|e| matches!(e, GameEvent::EntersBattlefield { .. })).count() as i32;
        (n, n)
    }
    let reg = registry();
    let mut s = table(&reg);
    let source = put(&mut s, &reg, 0, Zone::Battlefield, LAND);
    s.add_continuous_effect(ContinuousEffect::filtered_pump_dynamic(
        source, ObjectFilter::creature(), per_entry, Duration::WhileSourceOnBattlefield));
    let first = enters(&mut s, &reg, 0, CREATURE);
    assert_eq!(script::power_of(&s, first), 1 + 1);
    let second = enters(&mut s, &reg, 0, CREATURE);
    assert_eq!((script::power_of(&s, first), script::power_of(&s, second)), (1 + 2, 1 + 2));
    let three_power = ObjectFilter::creature().with_min_power(3);
    assert_eq!(script::entered_this_turn_matching(&s, &three_power, 0), 1, "the second, as it entered");
}

/// "Creatures of a subtype that died" leaves out a planeswalker with it.
#[test]
fn a_dead_planeswalker_is_not_a_creature_of_its_subtype() {
    let reg = registry();
    let mut s = table(&reg);
    let walker = put(&mut s, &reg, 0, Zone::Battlefield, WALKER);
    let human = reg.interner().lookup("Human").unwrap();
    s.objects.get_mut(walker).unwrap().characteristics.subtypes.0.insert(human);
    dies(&mut s, walker);
    assert!(s.event_log.iter().any(|e| matches!(e, GameEvent::Dies { .. })));
    assert_eq!(script::creatures_of_subtype_died_this_turn(&s, &reg, "Human"), 0);
    assert_eq!(script::creatures_of_subtype_died_this_turn_controlled_by(&s, &reg, "Human", 0), 0);
}

/// A land that another permanent makes a creature dies with it as a creature,
/// whichever of the two is moved first (CR 704.3).
#[test]
fn an_animated_land_dies_as_a_creature_with_what_animated_it() {
    for animator_first in [true, false] {
        let reg = registry();
        let mut s = table(&reg);
        let animator = put(&mut s, &reg, 0, Zone::Battlefield, CREATURE);
        let land = put(&mut s, &reg, 0, Zone::Battlefield, LAND);
        s.add_continuous_effect(ContinuousEffect::add_type(
            animator, land, TypeLine::CREATURE.into(), Duration::WhileSourceOnBattlefield));
        Effect::ForEach {
            targets: if animator_first { vec![animator, land] } else { vec![land, animator] },
            effect: Box::new(Effect::DestroyPermanent { target: arcana_core::objects::NULL_OBJECT_ID }),
        }.execute(&mut s);
        assert!(s.objects.get(animator).is_none() && s.objects.get(land).is_none());
        assert_eq!(script::creatures_died_this_turn(&s), 2, "animator first: {animator_first}");
    }
}
