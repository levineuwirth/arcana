// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5dv: prowess is a triggered ability that uses the stack (CR
//! 702.108a). A noncreature spell cast by the creature's controller puts
//! one trigger on the stack for each instance of prowess the creature has,
//! printed or granted (702.108b); the creature gets +1/+1 as each resolves,
//! and nothing before. The seven files that wrote prowess as a trigger of
//! their own list the keyword instead, and the two that wrote their second
//! instance that way list it twice.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::effects::KeywordAbility;
use arcana_core::engine;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::record::Catchup;
use arcana_core::registry::CardRegistry;
use arcana_core::stack::StackEntryKind;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice};
use arcana_core::triggers::TriggerCondition;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ManaColor, PlayerId};
use arcana_core::zones::Zone;

/// The files that wrote prowess as a `SpellCast` trigger of their own, and
/// the `SpellCast` triggers each still has (Shu Yun's double strike).
const CONVERTED: [(&str, usize); 7] = [
    ("Shu Yun, the Silent Tempest", 1), ("Mistral Singer", 0), ("Pinnacle Monk", 0),
    ("Lilah, Undefeated Slickshot", 0), ("Iguana Parrot", 0), ("Mai, Jaded Edge", 0),
    ("Whirlwind Adept", 0),
];

fn catalog() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn put_card(s: &mut GameState, player: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let reg = catalog();
    let (cid, def) = reg.iter().find(|(_, d)| reg.interner().resolve(d.name) == Some(name))
        .unwrap_or_else(|| panic!("{name} is registered"));
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, player, zone, cid, def.base_characteristics.clone()));
    match zone {
        Zone::Battlefield => {
            s.after_enter_battlefield(id);
            s.objects.get_mut(id).unwrap().status.summoning_sick = false;
        }
        Zone::Library(p) => s.player_mut(p).library_top_to_bottom.push(id),
        _ => {}
    }
    id
}

/// Player 0's first main phase, each player with ten red mana floating and
/// five Forests in the library.
fn table() -> GameState {
    let mut s = GameState::new(2, 42);
    s.turn.active_player = 0;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for p in [0, 1] {
        for _ in 0..5 { put_card(&mut s, p, Zone::Library(p), "Forest"); }
        s.player_mut(p).mana_pool.add_mana(ManaColor::Red, 10, NULL_OBJECT_ID);
    }
    s
}

fn act(s: GameState, what: &str, want: impl Fn(&Action) -> bool) -> GameState {
    let legal = legal_actions(&s, catalog());
    let action = legal.iter().find(|a| want(a))
        .unwrap_or_else(|| panic!("no {what}; pending {:?}, legal {legal:?}", s.pending_choice))
        .clone();
    engine::step(s, action, catalog()).0
}

/// Cast `spell`, which takes any target, at `target`.
fn cast_at(s: GameState, spell: ObjectId, target: ObjectOrPlayer) -> GameState {
    let target = TargetChoice::ObjectOrPlayer(target);
    act(s, "cast at the target", |a| matches!(a, Action::CastSpell { object_id, targets, .. }
        if *object_id == spell && targets.targets.first() == Some(&target)))
}

/// Shock from `caster`'s hand at the other player's face.
fn shock_face(mut s: GameState, caster: PlayerId) -> GameState {
    let shock = put_card(&mut s, caster, Zone::Hand(caster), "Shock");
    cast_at(s, shock, ObjectOrPlayer::Player(1 - caster))
}

fn pass(s: GameState) -> GameState {
    act(s, "a pass", |a| matches!(a, Action::PassPriority))
}

/// Both players pass, so the top of the stack resolves.
fn resolve_top(mut s: GameState) -> GameState {
    let n = s.stack_size();
    for _ in 0..4 {
        if s.stack_size() < n { return s; }
        assert!(s.pending_choice.is_none(), "nothing is asked: {:?}", s.pending_choice);
        s = pass(s);
    }
    assert!(s.stack_size() < n, "the top of the stack resolved");
    s
}

/// Pass, and answer what is asked with yes or the first option, until only
/// spells are left on the stack.
fn resolve_triggers(mut s: GameState) -> GameState {
    for _ in 0..60 {
        let triggers = s.stack_entries().iter()
            .any(|e| matches!(e.kind, StackEntryKind::TriggeredAbility { .. }));
        if !triggers && s.pending_choice.is_none() { return s; }
        s = if s.pending_choice.is_some() {
            let legal = legal_actions(&s, catalog());
            let yes = legal.iter().find(|a| matches!(a,
                Action::SubmitResolutionChoice { response: ChoiceResponse::YesNo { answer: true }, .. }));
            let a = yes.or(legal.first()).expect("an answer").clone();
            engine::step(s, a, catalog()).0
        } else {
            pass(s)
        };
    }
    panic!("the triggers never resolved: {:?}", s.pending_choice);
}

/// The triggered abilities of `source` on the stack.
fn triggers_of(s: &GameState, source: ObjectId) -> usize {
    s.stack_entries().iter()
        .filter(|e| matches!(e.kind, StackEntryKind::TriggeredAbility { .. }) && e.source == source)
        .count()
}

fn pt(s: &GameState, id: ObjectId) -> (i32, i32) {
    (s.computed_power(id).expect("a power"), s.computed_toughness(id).expect("a toughness"))
}

/// The trigger sits above the spell that caused it; the creature is not
/// pumped until the trigger resolves, and is pumped before the spell does.
#[test]
fn a_prowess_trigger_goes_on_the_stack_and_pumps_when_it_resolves() {
    let mut s = table();
    let student = put_card(&mut s, 0, Zone::Battlefield, "Jeskai Student");
    let s = shock_face(s, 0);
    assert_eq!(s.stack_size(), 2, "the spell and one trigger");
    let top = s.stack_entries().last().expect("a top");
    assert!(matches!(top.kind, StackEntryKind::TriggeredAbility { .. }) && top.source == student
        && top.controller == 0, "the trigger is on top: {top:?}");
    assert_eq!(pt(&s, student), (1, 3), "nothing yet");
    let s = resolve_top(s);
    assert_eq!(pt(&s, student), (2, 4), "pumped as the trigger resolves");
    assert_eq!(s.stack_size(), 1, "the spell is still on the stack");
    assert_eq!(s.player(1).life, 20);
    let s = resolve_top(s);
    assert_eq!(s.player(1).life, 18);
    assert_eq!(pt(&s, student), (2, 4), "until end of turn");
}

/// A creature spell and an opponent's spell put nothing on the stack for it.
#[test]
fn prowess_does_not_trigger_for_a_creature_spell_or_an_opponents_spell() {
    let mut s = table();
    let student = put_card(&mut s, 0, Zone::Battlefield, "Jeskai Student");
    s.player_mut(0).mana_pool.add_mana(ManaColor::Green, 2, NULL_OBJECT_ID);
    let bears = put_card(&mut s, 0, Zone::Hand(0), "Grizzly Bears");
    let s = act(s, "cast", |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == bears));
    assert_eq!((s.stack_size(), triggers_of(&s, student)), (1, 0));

    let mut s = table();
    let student = put_card(&mut s, 0, Zone::Battlefield, "Jeskai Student");
    s.turn.active_player = 1;
    s.priority.give_to(1);
    let s = shock_face(s, 1);
    assert_eq!((s.stack_size(), triggers_of(&s, student)), (1, 0));
}

/// Each instance triggers separately (CR 702.108b): two printed, one
/// printed and one granted, one granted to a creature with none, and two
/// granted by two effects.
#[test]
fn each_instance_of_prowess_triggers_separately() {
    let grant = |s: &mut GameState, to: ObjectId| {
        let from = put_card(s, 0, Zone::Battlefield, "Forest");
        s.add_continuous_effect(ContinuousEffect::grant_keyword(
            from, to, KeywordAbility::Prowess, Duration::EndOfTurn));
    };
    let anthem = |s: &mut GameState| {
        let from = put_card(s, 0, Zone::Battlefield, "Forest");
        s.add_continuous_effect(ContinuousEffect::keyword_anthem(
            from, 0, KeywordAbility::Prowess, Duration::EndOfTurn));
    };
    // (the creature, printed instances added by hand, grants to it, anthems, triggers)
    for (name, extra, grants, anthems, want) in [
        ("Jeskai Student", 0, 0, 0, 1),
        ("Jeskai Student", 1, 0, 0, 2),
        ("Jeskai Student", 0, 1, 0, 2),
        ("Grizzly Bears", 0, 1, 0, 1),
        ("Grizzly Bears", 0, 2, 0, 2),
        ("Grizzly Bears", 0, 0, 2, 2),
        ("Jeskai Student", 0, 1, 1, 3),
        ("Grizzly Bears", 0, 0, 0, 0),
    ] {
        let case = format!("{name}, {extra} more printed, {grants} granted, {anthems} anthem(s)");
        let mut s = table();
        let it = put_card(&mut s, 0, Zone::Battlefield, name);
        for _ in 0..extra {
            s.objects.get_mut(it).unwrap().characteristics.keywords.push(KeywordAbility::Prowess);
        }
        for _ in 0..grants { grant(&mut s, it); }
        for _ in 0..anthems { anthem(&mut s); }
        let before = pt(&s, it);
        let s = shock_face(s, 0);
        assert_eq!(triggers_of(&s, it), want, "{case}");
        assert_eq!(s.stack_size(), want + 1, "{case}");
        assert_eq!(pt(&s, it), before, "{case}: nothing yet");
        let s = resolve_triggers(s);
        let n = want as i32;
        assert_eq!(pt(&s, it), (before.0 + n, before.1 + n), "{case}");
        assert_eq!(s.stack_size(), 1, "{case}: the spell is still there");
    }
}

/// The two cards that print "prowess, prowess" list it twice and get +2/+2
/// from two triggers.
#[test]
fn a_card_that_prints_prowess_twice_triggers_twice() {
    let reg = catalog();
    for name in ["Thor Odinson", "Ruric Thar, Biomagus"] {
        let d = reg.iter().map(|(_, d)| d).find(|d| reg.interner().resolve(d.name) == Some(name))
            .unwrap_or_else(|| panic!("{name} is registered"));
        let listed = d.base_characteristics.keywords.iter()
            .filter(|k| matches!(k, KeywordAbility::Prowess)).count();
        assert_eq!(listed, 2, "{name} lists both instances");
        assert!(!d.triggered_abilities.iter()
            .any(|t| matches!(t.trigger_condition, TriggerCondition::SpellCast { .. })),
            "{name} has no prowess trigger of its own");
        let mut s = table();
        let it = put_card(&mut s, 0, Zone::Battlefield, name);
        let before = pt(&s, it);
        let s = shock_face(s, 0);
        assert_eq!((triggers_of(&s, it), pt(&s, it)), (2, before), "{name}");
        let s = resolve_triggers(s);
        assert_eq!(pt(&s, it), (before.0 + 2, before.1 + 2), "{name}");
    }
}

/// Narset, Enlightened Exile: "Creatures you control have prowess." She
/// has one instance, a creature with none has one, and a creature that
/// prints prowess has two.
#[test]
fn prowess_granted_by_a_card_counts_with_the_printed_instance() {
    let mut s = table();
    for color in [ManaColor::Blue, ManaColor::White] {
        s.player_mut(0).mana_pool.add_mana(color, 1, NULL_OBJECT_ID);
    }
    let student = put_card(&mut s, 0, Zone::Battlefield, "Jeskai Student");
    let bears = put_card(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    let theirs = put_card(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
    let narset = put_card(&mut s, 0, Zone::Hand(0), "Narset, Enlightened Exile");
    let mut s = act(s, "cast", |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == narset));
    for _ in 0..20 {
        if s.stack_size() == 0 && s.pending_choice.is_none() { break; }
        s = pass(s);
    }
    let narset = s.objects.objects_in_zone(Zone::Battlefield)
        .find(|o| catalog().interner().resolve(o.characteristics.name) == Some("Narset, Enlightened Exile"))
        .map(|o| o.id).expect("Narset resolved");
    assert!(s.has_keyword(bears, &KeywordAbility::Prowess) && !s.has_keyword(theirs, &KeywordAbility::Prowess));
    let mut s = shock_face(s, 0);
    // Three creatures that differ: their controller orders the triggers.
    while let Some(first) = Catchup::new(false).missing(&s) { s = engine::step(s, first, catalog()).0; }
    assert_eq!([narset, bears, student, theirs].map(|id| triggers_of(&s, id)), [1, 1, 2, 0]);
    let s = resolve_triggers(s);
    assert_eq!([pt(&s, narset), pt(&s, bears), pt(&s, student), pt(&s, theirs)],
        [(4, 5), (3, 3), (3, 5), (2, 2)]);
}

/// The trigger can be answered: Shock in response kills the 2/2 before it
/// is pumped, and the trigger then resolves and does nothing.
#[test]
fn a_prowess_creature_can_be_killed_with_its_trigger_on_the_stack() {
    let mut s = table();
    let singer = put_card(&mut s, 0, Zone::Battlefield, "Mistral Singer");
    let s = shock_face(s, 0);
    assert_eq!(triggers_of(&s, singer), 1);
    let mut s = pass(s);
    let answer = put_card(&mut s, 1, Zone::Hand(1), "Shock");
    let s = cast_at(s, answer, ObjectOrPlayer::Object(singer));
    assert_eq!(s.stack_size(), 3);
    let s = resolve_top(s);
    assert!(s.objects.get(singer).is_none_or(|o| !o.zone.is_battlefield()),
        "the 2/2 died to the Shock cast in response");
    assert_eq!(s.objects.objects_in_zone(Zone::Graveyard(0))
        .filter(|o| catalog().interner().resolve(o.characteristics.name) == Some("Mistral Singer")).count(), 1);
    assert_eq!(s.stack_size(), 2, "its trigger is still on the stack");
    let s = resolve_top(s);
    assert_eq!(s.stack_size(), 1, "and resolves without effect");
    let s = resolve_top(s);
    assert_eq!(s.player(1).life, 18);
}

/// A creature that loses prowess with its trigger on the stack still gets
/// the bonus: the trigger is independent of its source's abilities.
#[test]
fn a_trigger_on_the_stack_does_not_need_the_keyword_any_more() {
    let mut s = table();
    let student = put_card(&mut s, 0, Zone::Battlefield, "Jeskai Student");
    let mut s = shock_face(s, 0);
    assert_eq!(triggers_of(&s, student), 1);
    s.objects.get_mut(student).unwrap().characteristics.keywords.clear();
    assert!(!s.has_keyword(student, &KeywordAbility::Prowess));
    let s = resolve_top(s);
    assert_eq!(pt(&s, student), (2, 4));
}

/// Each of the seven lists the keyword once, has no prowess trigger of its
/// own left, and gets +1/+1 once for one noncreature spell.
#[test]
fn the_seven_hand_written_files_use_the_keyword() {
    let reg = catalog();
    let mut wrong = Vec::new();
    for (name, other_cast_triggers) in CONVERTED {
        let d = reg.iter().map(|(_, d)| d).find(|d| reg.interner().resolve(d.name) == Some(name))
            .unwrap_or_else(|| panic!("{name} is registered"));
        let listed = d.base_characteristics.keywords.iter()
            .filter(|k| matches!(k, KeywordAbility::Prowess)).count();
        let cast_triggers = d.triggered_abilities.iter()
            .filter(|t| matches!(t.trigger_condition, TriggerCondition::SpellCast { .. })).count();
        if listed != 1 { wrong.push(format!("{name}: the keyword is listed {listed} time(s)")); }
        if cast_triggers != other_cast_triggers {
            wrong.push(format!("{name}: {cast_triggers} spell-cast trigger(s), not {other_cast_triggers}"));
        }
        let mut s = table();
        let it = put_card(&mut s, 0, Zone::Battlefield, name);
        let before = pt(&s, it);
        let s = shock_face(s, 0);
        if pt(&s, it) != before { wrong.push(format!("{name}: pumped before anything resolved")); }
        let s = resolve_triggers(s);
        let after = pt(&s, it);
        if after != (before.0 + 1, before.1 + 1) {
            wrong.push(format!("{name}: {before:?} became {after:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
