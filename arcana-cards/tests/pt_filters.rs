// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A power or toughness filter reads what a creature's are now, with every
//! effect and counter, or were as it left (CR 613, 608.2h; A1.5cy).

use arcana_core::actions::Action;
use arcana_core::engine;
use arcana_core::events::MoveCause;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, PtCompare, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, ManaColor, PlayerId, PtValue, TypeLine};
use arcana_core::zones::Zone;

const INSTANT: &str = "Test Instant";
const CREATURE: &str = "Test Creature";
const BEAR: &str = "Test Bear";
const GIANT: &str = "Test Giant";

fn registry() -> CardRegistry {
    let mut reg = CardRegistry::new();
    for register in [
        arcana_cards::anb::cruel_cut::register,
        arcana_cards::arb::mycoid_shepherd::register,
        arcana_cards::clu::turret_ogre::register,
        arcana_cards::mmq::crackdown::register,
        arcana_cards::sok::reverence::register,
    ] {
        register(&mut reg);
    }
    let instant = reg.interner_mut().intern(INSTANT);
    reg.register(CardDefinition::new(instant, Characteristics {
        name: instant,
        mana_cost: Some(ManaCost::parse("{0}").unwrap()),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    }).with_spell_ability(SpellAbilityDef {
        text: INSTANT.into(), target_requirements: Vec::new(), modal: None, effect: |_, _, _| Vec::new(),
    }));
    for (name, pt) in [(CREATURE, 1), (BEAR, 2), (GIANT, 4)] {
        let name = reg.interner_mut().intern(name);
        reg.register(CardDefinition::new(name, Characteristics {
            name,
            mana_cost: Some(ManaCost::parse("{0}").unwrap()),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(pt)),
            toughness: Some(PtValue::Fixed(pt)),
            ..Default::default()
        }));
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

/// `p` casts `name`, which is now on the stack.
fn announce(mut s: GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> GameState {
    s.priority.give_to(p);
    let id = put(&mut s, reg, p, Zone::Hand(p), name);
    let action = legal_actions(&s, reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id))
        .unwrap_or_else(|| panic!("{name} is castable"));
    engine::step(s, action, reg).0
}

/// `p` casts `name`, and the stack empties.
fn cast(s: GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> GameState {
    resolve_all(announce(s, reg, p, name), reg)
}

fn resolve_all(s: GameState, reg: &CardRegistry) -> GameState {
    pass_until(s, reg, |s| s.stack_is_empty() && s.pending_choice.is_none())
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

/// `target` gets +P/+T until end of turn.
fn pump(s: &mut GameState, target: ObjectId, power: i32, toughness: i32) {
    s.add_continuous_effect(ContinuousEffect::pump(target, target, power, toughness, Duration::EndOfTurn));
}

fn can_target(s: &GameState, reg: &CardRegistry, spell: ObjectId, target: ObjectId) -> bool {
    legal_actions(s, reg).iter().any(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
        if *object_id == spell && targets.targets.contains(&TargetChoice::Object(target))))
}

/// Each predicate over a creature that is bigger or smaller than printed.
#[test]
fn filters_see_effects_and_counters_once() {
    let reg = registry();
    let mut s = table(&reg);
    let bear = put(&mut s, &reg, 0, Zone::Battlefield, BEAR);
    let matches = |s: &GameState, f: ObjectFilter| f.matches(s.objects.get(bear).unwrap(), s, 0);
    pump(&mut s, bear, 3, 0);
    s.objects.get_mut(bear).unwrap().add_counters(CounterKind::PlusOnePlusOne, 1);
    // 6/3.
    assert!(matches(&s, ObjectFilter::creature().with_min_power(6)));
    assert!(!matches(&s, ObjectFilter::creature().with_min_power(7)));
    assert!(!matches(&s, ObjectFilter::creature().with_max_power(5)));
    assert!(matches(&s, ObjectFilter::creature().with_pt_compare(PtCompare::PowerGreater)));
    pump(&mut s, bear, -5, 0);
    assert!(matches(&s, ObjectFilter::creature().with_max_power(1)));
    assert!(matches(&s, ObjectFilter::creature().with_pt_compare(PtCompare::ToughnessGreater)));
}

/// Turret Ogre: "another creature with power 4 or greater".
#[test]
fn a_condition_counts_a_pumped_creature() {
    for (bonus, life) in [(2, 18), (1, 20)] {
        let reg = registry();
        let mut s = table(&reg);
        let bear = put(&mut s, &reg, 0, Zone::Battlefield, BEAR);
        pump(&mut s, bear, bonus, 0);
        enters(&mut s, &reg, 0, "Turret Ogre");
        let s = cast(s, &reg, 0, INSTANT);
        assert_eq!(s.player(1).life, life, "+{bonus}/+0");
    }
}

/// Cruel Cut: "target creature with power 2 or less", as it is cast and as it
/// resolves (CR 608.2b).
#[test]
fn a_target_is_judged_by_the_power_it_has() {
    let reg = registry();
    for grows in [false, true] {
        let mut s = table(&reg);
        let bear = put(&mut s, &reg, 1, Zone::Battlefield, BEAR);
        let pumped = put(&mut s, &reg, 1, Zone::Battlefield, BEAR);
        pump(&mut s, pumped, 1, 1);
        let shrunk = put(&mut s, &reg, 1, Zone::Battlefield, GIANT);
        pump(&mut s, shrunk, -2, 0);
        s.player_mut(0).mana_pool.add_mana(ManaColor::Black, 2, 0);
        let cut = put(&mut s, &reg, 0, Zone::Hand(0), "Cruel Cut");
        assert!(can_target(&s, &reg, cut, bear));
        assert!(!can_target(&s, &reg, cut, pumped));
        assert!(can_target(&s, &reg, cut, shrunk));
        let act = legal_actions(&s, &reg).into_iter().find(|a| matches!(a,
            Action::CastSpell { object_id, targets, .. } if *object_id == cut
                && targets.targets.contains(&TargetChoice::Object(bear)))).unwrap();
        let (mut s, _) = engine::step(s, act, &reg);
        if grows { pump(&mut s, bear, 1, 1); }
        let s = resolve_all(s, &reg);
        assert_eq!(s.objects.get(bear).is_some(), grows, "grows in response: {grows}");
    }
}

/// Mycoid Shepherd: "another creature you control with power 5 or greater
/// dies", by the power it had on the battlefield, its counters added once.
#[test]
fn a_dead_creature_keeps_the_power_it_had() {
    for (bonus, counters, gained) in [(0, 0, 0), (1, 0, 5), (0, 1, 5), (-2, 2, 0)] {
        let reg = registry();
        let mut s = table(&reg);
        put(&mut s, &reg, 0, Zone::Battlefield, "Mycoid Shepherd");
        let giant = put(&mut s, &reg, 0, Zone::Battlefield, GIANT);
        pump(&mut s, giant, bonus, 0);
        s.objects.get_mut(giant).unwrap().add_counters(CounterKind::PlusOnePlusOne, counters);
        dies(&mut s, giant);
        let s = cast(s, &reg, 0, INSTANT);
        assert_eq!(s.player(0).life, 20 + gained, "{bonus:+}, {counters} counters");
    }
}

/// Reverence ("power 2 or less can't attack you") and Crackdown ("nonwhite
/// creatures with power 3 or greater don't untap").
#[test]
fn restrictions_read_the_power_it_has() {
    let reg = registry();
    let mut s = table(&reg);
    enters(&mut s, &reg, 1, "Reverence");
    enters(&mut s, &reg, 1, "Crackdown");
    let mut s = cast(s, &reg, 0, INSTANT);
    let bear = put(&mut s, &reg, 0, Zone::Battlefield, BEAR);
    let giant = put(&mut s, &reg, 0, Zone::Battlefield, GIANT);
    let read = |s: &GameState| [bear, giant].map(|id| (s.cant_attack(id), s.skips_untap(id)));
    assert_eq!(read(&s), [(true, false), (false, true)]);
    pump(&mut s, bear, 2, 2);
    pump(&mut s, giant, -2, 0);
    assert_eq!(read(&s), [(false, true), (true, false)]);
}

/// Creatures whose power counts the others with power 1 or less ask about each
/// other. The answer ends, and is the same whoever is asked first.
#[test]
fn creatures_that_count_each_others_power_settle() {
    fn one_plus_the_weak(s: &GameState, source: ObjectId) -> (i32, i32) {
        let weak = script::ids_matching(s, &ObjectFilter::creature().with_max_power(1), 0);
        let n = 1 + weak.iter().filter(|&&id| id != source).count() as i32;
        (n, n)
    }
    let reg = registry();
    let mut s = table(&reg);
    let ids: Vec<_> = (0..12).map(|_| put(&mut s, &reg, 0, Zone::Battlefield, CREATURE)).collect();
    for &id in &ids {
        s.add_continuous_effect(ContinuousEffect::self_pt_cda(
            id, one_plus_the_weak, Duration::WhileSourceOnBattlefield));
    }
    let powers: Vec<_> = ids.iter().map(|&id| s.computed_power(id)).collect();
    assert_eq!(powers, vec![Some(12); 12]);
}
