// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A printed replacement effect is a static ability: it is in force as its
//! permanent enters, puts nothing on the stack, stops when the permanent
//! loses its abilities and reads "you" as whoever controls it now (CR 614.1,
//! 604.1; A1.5ig). These cards installed theirs with an enters trigger, so a
//! token made in response to Parallel Lives was not doubled.

use arcana_core::actions::Action;
use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::engine;
use arcana_core::events::{DamageTarget, MoveCause};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ColorSet, CounterKind, ManaColor, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

const INSTANT: &str = "Test Instant";
const CREATURE: &str = "Test Creature";
const RELIC: &str = "Test Relic";
const COLORED: [&str; 5] = ["Test White", "Test Blue", "Test Black", "Test Red", "Test Green"];

/// Every card whose printed replacement effect is declared on its definition.
const CARDS: [&str; 29] = [
    "Anointed Procession", "Authority of the Consuls", "Boon Reflection", "Branching Evolution",
    "Divine Presence", "Doubling Season", "Frozen Aether", "Furnace of Rath", "Gratuitous Violence",
    "Hardened Scales", "Kismet", "Light of Sanction", "Mana Reflection", "Mark of Asylum",
    "Parallel Lives", "Personal Sanctuary", "Protection of the Hekma", "Root Maze", "Sphere of Duty",
    "Sphere of Grace", "Sphere of Law", "Sphere of Purity", "Sphere of Reason", "Sphere of Truth",
    "Spirit of Resistance", "Statecraft", "Uphill Battle", "Winding Constrictor", "Worship",
];

fn registry() -> CardRegistry {
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    let instant = reg.interner_mut().intern(INSTANT);
    reg.register(CardDefinition::new(instant, Characteristics {
        name: instant,
        mana_cost: Some(ManaCost::parse("{0}").unwrap()),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    }).with_spell_ability(SpellAbilityDef {
        text: INSTANT.into(), target_requirements: Vec::new(), modal: None, effect: |_, _, _| Vec::new(),
    }));
    let colors = [ColorSet::white(), ColorSet::blue(), ColorSet::black(), ColorSet::red(), ColorSet::green()];
    let creatures = COLORED.iter().zip(colors).map(|(n, c)| (*n, c, TypeLine::CREATURE))
        .chain([(CREATURE, ColorSet::default(), TypeLine::CREATURE),
                (RELIC, ColorSet::default(), TypeLine::ARTIFACT | TypeLine::CREATURE)]);
    for (name, colors, types) in creatures {
        let name = reg.interner_mut().intern(name);
        reg.register(CardDefinition::new(name, Characteristics {
            name,
            colors,
            mana_cost: Some(ManaCost::parse("{0}").unwrap()),
            types: types.into(),
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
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

/// `you`'s main phase, libraries stocked; each player has a creature of each
/// color and an artifact creature.
fn table(reg: &CardRegistry, you: PlayerId) -> GameState {
    let mut s = GameState::new(2, 7);
    s.turn.active_player = you;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    for p in [0, 1] {
        for _ in 0..10 { put(&mut s, reg, p, Zone::Library(p), CREATURE); }
        for name in COLORED.iter().chain([&RELIC]) { put(&mut s, reg, p, Zone::Battlefield, name); }
    }
    s.priority.give_to(you);
    s
}

/// `name` enters the battlefield under `p`'s control.
fn enters(s: &mut GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> ObjectId {
    let id = put(s, reg, p, Zone::Hand(p), name);
    s.move_object_to_zone(id, Zone::Battlefield, MoveCause::SpellResolution).expect("it enters")
}

/// `p` casts the test instant, which is now on the stack above any trigger
/// that was waiting.
fn announce(mut s: GameState, reg: &CardRegistry, p: PlayerId) -> GameState {
    s.priority.give_to(p);
    let id = put(&mut s, reg, p, Zone::Hand(p), INSTANT);
    let action = legal_actions(&s, reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id))
        .expect("the instant is castable");
    engine::step(s, action, reg).0
}

/// The stack empties, everyone passing.
fn settle(mut s: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..50 {
        if s.stack_is_empty() && s.pending_choice.is_none() { return s; }
        let acts = legal_actions(&s, reg);
        let act = acts.iter().find(|a| a.is_pass()).or_else(|| acts.first()).expect("an action").clone();
        (s, _) = engine::step(s, act, reg);
    }
    panic!("the stack never emptied");
}

fn named(s: &GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> ObjectId {
    let card = reg.card_id_by_name(name).unwrap();
    s.objects.objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == card && o.controller == p).expect("on the battlefield").id
}

fn token(s: &mut GameState, reg: &CardRegistry, p: PlayerId) {
    let name = reg.interner().lookup(CREATURE).unwrap();
    Effect::CreateToken { controller: p, token: TokenDefinition {
        name, colors: ColorSet::default(), types: TypeLine::CREATURE.into(),
        subtypes: SubtypeSet::default(), power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)), keywords: vec![], abilities: vec![],
    } }.execute(s);
}

fn tokens(s: &GameState, p: PlayerId) -> usize {
    s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token && o.controller == p).count()
}

/// Everything these cards replace, tried once for `you` and once for the
/// other player, and what came of each.
fn battery(mut s: GameState, reg: &CardRegistry, you: PlayerId) -> String {
    let foe = 1 - you;
    let mut seen = Vec::new();
    let s = &mut s;

    // Tokens, +1/+1 counters, life and mana.
    for p in [you, foe] { token(s, reg, p); }
    seen.push(format!("tokens {} {}", tokens(s, you), tokens(s, foe)));
    let (mine, theirs) = (named(s, reg, you, COLORED[4]), named(s, reg, foe, COLORED[4]));
    for id in [mine, theirs] {
        Effect::AddCounters { target: id, kind: CounterKind::PlusOnePlusOne, count: 1 }.execute(s);
    }
    let plus = |s: &GameState, id| s.objects.get(id).unwrap().count_counters(CounterKind::PlusOnePlusOne);
    seen.push(format!("counters {} {}", plus(s, mine), plus(s, theirs)));
    for p in [you, foe] { Effect::GainLife { player: p, amount: 2 }.execute(s); }
    seen.push(format!("gained {} {}", s.player(you).life - 20, s.player(foe).life - 20));
    let mana = |s: &GameState, p| {
        let land = named(s, reg, p, "Forest");
        s.replace_produced_mana(land, p, vec![ManaUnit::plain(ManaColor::Green, land)]).len()
    };

    // What enters tapped.
    let mut tapped = String::new();
    for p in [you, foe] {
        for name in [CREATURE, RELIC, "Forest"] {
            let id = enters(s, reg, p, name);
            tapped.push(if s.objects.get(id).unwrap().is_tapped() { 'T' } else { '-' });
        }
    }
    seen.push(format!("enter {tapped}"));
    seen.push(format!("mana {} {}", mana(s, you), mana(s, foe)));

    // Damage to a creature: combat and not, from either side.
    let marked = |s: &mut GameState, from: ObjectId, to: ObjectId, n: u32, combat: bool| {
        let before = s.objects.get(to).unwrap().damage_marked;
        s.deal_damage(from, DamageTarget::Object(to), n, combat);
        s.objects.get(to).unwrap().damage_marked - before
    };
    let (my_red, their_red) = (named(s, reg, you, COLORED[3]), named(s, reg, foe, COLORED[3]));
    seen.push(format!("creature {} {} {} {} {}",
        marked(s, their_red, mine, 1, false), marked(s, their_red, mine, 1, true),
        marked(s, my_red, mine, 1, false), marked(s, my_red, theirs, 5, false),
        marked(s, my_red, theirs, 1, true)));

    // Damage to a player: 3 to you from each of the opponent's sources, 3
    // to the opponent, 2 combat damage each way, then 40 to you.
    let lost = |s: &mut GameState, from: ObjectId, to: PlayerId, n: u32, combat: bool| {
        let before = s.player(to).life;
        s.deal_damage(from, DamageTarget::Player(to), n, combat);
        before - s.player(to).life
    };
    let mut to_you = Vec::new();
    for name in COLORED.iter().chain([&RELIC]) {
        let source = named(s, reg, foe, name);
        to_you.push(lost(s, source, you, 3, false).to_string());
    }
    seen.push(format!("you {}", to_you.join(" ")));
    seen.push(format!("player {} {} {}",
        lost(s, my_red, foe, 3, false), lost(s, my_red, foe, 2, true), lost(s, their_red, you, 2, true)));
    lost(s, their_red, you, 40, false);
    seen.push(format!("life {}", s.player(you).life));
    seen.join("; ")
}

/// The table with `name` just entered under `you`, and a Forest each.
fn with(reg: &CardRegistry, name: Option<&str>, you: PlayerId) -> GameState {
    let mut s = table(reg, you);
    for p in [0, 1] { put(&mut s, reg, p, Zone::Battlefield, "Forest"); }
    if let Some(name) = name { enters(&mut s, reg, you, name); }
    s
}

/// Each card is in force the moment it has entered, exactly as it is once
/// the stack has emptied, and it puts no trigger on the stack.
#[test]
fn a_printed_replacement_is_in_force_as_its_permanent_enters() {
    let reg = registry();
    let (mut record, mut wrong) = (String::new(), Vec::new());
    for you in [0, 1] {
        let without = battery(with(&reg, None, you), &reg, you);
        for name in CARDS {
            let at_once = battery(with(&reg, Some(name), you), &reg, you);
            let stacked = announce(with(&reg, Some(name), you), &reg, you);
            if stacked.stack.iter().count() != 1 { wrong.push(format!("{name} puts a trigger on the stack")); }
            let settled = battery(settle(stacked, &reg), &reg, you);
            if at_once != settled { wrong.push(format!("{name}, player {you}: {at_once}, then {settled}")); }
            if settled == without { wrong.push(format!("{name} replaces nothing, player {you}")); }
            record.push_str(&format!("{name}\t{you}\t{settled}\n"));
        }
    }
    // What each card does once settled, for comparing two builds.
    if let Ok(path) = std::env::var("REPLACEMENT_RECORD") {
        std::fs::write(path, record).unwrap();
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What a few of them do, in numbers.
#[test]
fn a_printed_replacement_does_what_its_card_says() {
    let reg = registry();
    let seen = |name: &str| battery(with(&reg, Some(name), 0), &reg, 0);
    let plain = battery(with(&reg, None, 0), &reg, 0);
    assert_eq!(plain, "tokens 1 1; counters 1 1; gained 2 2; enter ------; mana 1 1; \
        creature 1 1 1 5 1; you 3 3 3 3 3 3; player 3 2 2; life -38");
    // The parts that differ from the plain table, each "name value".
    let differs = |name: &str, parts: &[&str]| {
        let mut want = plain.clone();
        for now in parts {
            let part = now.split(' ').next().unwrap();
            let was = plain.split("; ").find(|p| p.starts_with(part)).unwrap();
            want = want.replace(was, now);
        }
        assert_eq!(seen(name), want, "{name}");
    };
    differs("Parallel Lives", &["tokens 2 1"]);
    differs("Anointed Procession", &["tokens 2 1"]);
    differs("Doubling Season", &["tokens 2 1", "counters 2 1"]);
    differs("Hardened Scales", &["counters 2 1"]);
    differs("Winding Constrictor", &["counters 2 1"]);
    differs("Branching Evolution", &["counters 2 1"]);
    differs("Boon Reflection", &["gained 4 2", "life -36"]);
    differs("Mana Reflection", &["mana 2 1"]);
    differs("Kismet", &["enter ---TTT"]);
    differs("Frozen Aether", &["enter ---TTT"]);
    differs("Root Maze", &["enter -TT-TT"]);
    differs("Authority of the Consuls", &["enter ---TT-"]);
    differs("Uphill Battle", &["enter ---TT-"]);
    differs("Mark of Asylum", &["creature 0 1 0 5 1"]);
    differs("Light of Sanction", &["creature 1 1 0 5 1"]);
    differs("Statecraft", &["creature 1 0 1 5 0", "player 3 0 2"]);
    differs("Sphere of Law", &["you 3 3 3 1 3 3", "player 3 2 0", "life -32"]);
    differs("Sphere of Purity", &["you 3 3 3 3 3 2", "life -37"]);
    differs("Protection of the Hekma", &["you 2 2 2 2 2 2", "player 3 2 1", "life -30"]);
    differs("Divine Presence", &["creature 1 1 1 3 1", "life -1"]);
    differs("Furnace of Rath", &["creature 2 2 2 10 2", "you 6 6 6 6 6 6", "player 6 4 4", "life -98"]);
    differs("Gratuitous Violence", &["creature 1 1 2 10 2", "player 6 4 2"]);
    assert!(seen("Worship").ends_with("life 1"));
    assert!(seen("Personal Sanctuary").contains("you 0 0 0 0 0 0; player 3 2 0; life 22"));
    assert!(seen("Spirit of Resistance").contains("you 0 0 0 0 0 0; player 3 2 0; life 22"));
}

/// The effect is the permanent's ability: it stops when the abilities are
/// lost (CR 613.1f) and when the permanent leaves, and "you" is whoever
/// controls the permanent now.
#[test]
fn a_printed_replacement_follows_its_permanent() {
    let reg = registry();
    let made = |s: &mut GameState, p: PlayerId| {
        let before = tokens(s, p);
        token(s, &reg, p);
        tokens(s, p) - before
    };
    for name in ["Parallel Lives", "Anointed Procession", "Doubling Season"] {
        let mut s = with(&reg, None, 0);
        let id = enters(&mut s, &reg, 0, name);
        assert_eq!((made(&mut s, 0), made(&mut s, 1)), (2, 1), "{name}");
        Effect::ChangeControl { target: id, new_controller: 1 }.execute(&mut s);
        assert_eq!((made(&mut s, 0), made(&mut s, 1)), (1, 2), "{name}, under the other player");
        s.add_continuous_effect(ContinuousEffect::lose_all_abilities(id, id, Duration::EndOfTurn));
        assert_eq!((made(&mut s, 0), made(&mut s, 1)), (1, 1), "{name}, without abilities");
    }
    let mut s = with(&reg, None, 0);
    let id = enters(&mut s, &reg, 0, "Parallel Lives");
    s.move_object_to_zone(id, Zone::Graveyard(0), MoveCause::StateBasedAction);
    assert_eq!(made(&mut s, 0), 1, "gone");
}

/// "Damage that would be dealt to you" names the controller of the moment,
/// not the player who controlled the permanent as it entered.
#[test]
fn damage_to_you_follows_the_permanent() {
    let reg = registry();
    for name in ["Worship", "Personal Sanctuary", "Spirit of Resistance"] {
        let hit = |s: &mut GameState, p: PlayerId| {
            let before = s.player(p).life;
            let source = named(s, &reg, 1 - p, COLORED[3]);
            s.deal_damage(source, DamageTarget::Player(p), 30, false);
            before - s.player(p).life
        };
        let kept = if name == "Worship" { 19 } else { 0 };
        let mut s = with(&reg, None, 0);
        enters(&mut s, &reg, 0, name);
        assert_eq!(hit(&mut s, 0), kept, "{name}");
        let mut s = with(&reg, None, 1);
        let id = enters(&mut s, &reg, 0, name);
        Effect::ChangeControl { target: id, new_controller: 1 }.execute(&mut s);
        assert_eq!((hit(&mut s, 1), hit(&mut s, 0)), (kept, 30), "{name}, under the other player");
    }
}
