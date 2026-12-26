// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Sagas played from start to finish (A1.5lf; CR 715, and 122.7 for the
//! Classes and Homarid, whose "the Nth counter" is the same trigger).
//!
//! No chapter after the first used to trigger, and a Saga left as its last
//! lore counter arrived. Nothing here makes up an event: a Saga is cast or
//! put on the battlefield, and turns pass. The engine's own rules are tested
//! on made-up Sagas in `arcana-core/tests/sagas.rs`.

use std::collections::BTreeMap;

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine;
use arcana_core::events::GameEvent;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry, EntersWithSpec};
use arcana_core::replacement::CounterTarget;
use arcana_core::script;
use arcana_core::stack::StackEntryKind;
use arcana_core::state::GameState;
use arcana_core::targets::TargetChoice;
use arcana_core::triggers::TriggerCondition;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, CounterKind, ManaColor, PlayerId, PtValue, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

const LORE: CounterKind = CounterKind::Lore;

fn registry() -> CardRegistry {
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    reg
}

/// Player 0's precombat main phase, with both players at 1000 life and forty
/// blank cards in each library.
fn table() -> GameState {
    let mut s = GameState::new(2, 7);
    s.turn.turn_number = 3;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for p in [0u8, 1] {
        s.player_mut(p).life = 1000;
        for _ in 0..40 { plain(&mut s, p, Zone::Library(p), TypeLine::ENCHANTMENT); }
    }
    s
}

/// A card of no registered name: a 2/2 creature, or a bare card of `types`.
fn plain(s: &mut GameState, owner: PlayerId, zone: Zone, types: u16) -> ObjectId {
    let id = s.allocate_object_id();
    let creature = types & TypeLine::CREATURE != 0;
    s.objects.insert(GameObject::new(id, owner, zone, 0, Characteristics {
        types: TypeLine(types),
        power: creature.then_some(PtValue::Fixed(2)),
        toughness: creature.then_some(PtValue::Fixed(2)),
        ..Default::default()
    }));
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

fn put(s: &mut GameState, reg: &CardRegistry, card: CardId, zone: Zone) -> ObjectId {
    let id = s.allocate_object_id();
    let def = reg.get(card).unwrap();
    let mut obj = GameObject::new(id, 0, zone, card, def.initial_characteristics().clone());
    if let Some(back) = def.alternate_face.as_ref().and_then(|a| a.as_transform()) {
        obj.back_face_characteristics = Some(back.characteristics.clone());
    }
    s.objects.insert(obj);
    if zone.is_battlefield() {
        s.after_enter_battlefield(id);
        s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    }
    id
}

fn mana(s: &mut GameState) {
    for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green] {
        for _ in 0..8 { s.player_mut(0).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID)); }
    }
}

/// One step of play: pass, or the first answer to a question.
fn act(s: GameState, reg: &CardRegistry) -> GameState {
    let actions = legal_actions(&s, reg);
    let a = actions.iter().find(|a| a.is_pass())
        .or_else(|| actions.iter().find(|a| !matches!(a, Action::Concede)))
        .expect("something to do").clone();
    engine::step(s, a, reg).0
}

fn settled(s: &GameState) -> bool { s.stack_is_empty() && s.pending_choice.is_none() }

fn resolved(mut s: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..200 {
        if settled(&s) { return s; }
        s = act(s, reg);
    }
    panic!("the stack never emptied");
}

/// Play on to player 0's next precombat main phase.
fn next_main(mut s: GameState, reg: &CardRegistry) -> GameState {
    let from = s.turn.turn_number;
    for _ in 0..400 {
        if s.turn.turn_number > from && s.turn.active_player == 0 && s.turn.phase == Phase::PreCombatMain {
            return s;
        }
        s = act(s, reg);
    }
    panic!("never reached the next main phase");
}

/// Player 0 casts `name` with mana to spare; it has resolved, and what
/// triggered on its arrival too.
fn cast(mut s: GameState, reg: &CardRegistry, name: &str) -> (GameState, ObjectId) {
    let card = reg.card_id_by_name(name).unwrap_or_else(|| panic!("{name} is registered"));
    let spell = put(&mut s, reg, card, Zone::Hand(0));
    mana(&mut s);
    let cast = legal_actions(&s, reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell))
        .unwrap_or_else(|| panic!("{name} can be cast"));
    let s = resolved(engine::step(s, cast, reg).0, reg);
    let id = s.event_log.iter().rev().find_map(|e| match e {
        GameEvent::EntersBattlefield { object_id, .. }
            if s.object_or_lki(*object_id).is_some_and(|o| o.card_id == card) => Some(*object_id),
        _ => None,
    }).unwrap_or_else(|| panic!("{name} entered"));
    (s, id)
}

fn here(s: &GameState, id: ObjectId) -> bool {
    s.objects.get(id).is_some_and(|o| o.zone.is_battlefield())
}

fn counters(s: &GameState, id: ObjectId, kind: CounterKind) -> u32 {
    s.objects.get(id).map_or(0, |o| o.count_counters(kind))
}

/// Player 0's permanents of a type, the ones in `but` aside.
fn mine(s: &GameState, types: u16, but: ObjectId) -> Vec<ObjectId> {
    s.objects.objects_in_zone(Zone::Battlefield)
        .filter(|o| o.controller == 0 && o.id != but && o.characteristics.types.0 & types != 0)
        .map(|o| o.id).collect()
}

/// One Saga of each length the catalog has, cast from hand and played until
/// it has gone. `after` sees the game as each chapter has resolved.
#[test]
fn one_saga_of_each_length_from_start_to_finish() {
    let reg = registry();
    let tell = |name: &str, last: u32, s: GameState, after: &dyn Fn(u32, &GameState, ObjectId)| {
        let (mut s, saga) = cast(s, &reg, name);
        for n in 1..=last {
            if n > 1 {
                assert!(here(&s, saga) && counters(&s, saga, LORE) == n - 1, "{name} before {n}");
                s = next_main(s, &reg);
                assert_eq!(s.stack.len(), 1, "{name}: chapter {n} is on the stack");
                assert!(here(&s, saga) && counters(&s, saga, LORE) == n, "{name} under chapter {n}");
                s = resolved(s, &reg);
            }
            after(n, &s, saga);
        }
        assert!(!here(&s, saga), "{name} is sacrificed after its last chapter");
        assert!(s.event_log.iter().any(|e| matches!(e, GameEvent::Sacrifice { object_id, .. } if *object_id == saga)));
        // It says nothing more.
        let quiet = next_main(s, &reg);
        assert!(quiet.stack_is_empty(), "{name} is over");
    };

    // Two: destroy all creatures; return a legendary creature card.
    let mut s = table();
    let hero = plain(&mut s, 0, Zone::Graveyard(0), TypeLine::CREATURE);
    s.objects.get_mut(hero).unwrap().characteristics.supertypes = SupertypeSet::new().with(SupertypeSet::LEGENDARY);
    plain(&mut s, 1, Zone::Battlefield, TypeLine::CREATURE);
    tell("The Night of the Doctor", 2, s, &|n, s, _| {
        let all = s.objects.objects_in_zone(Zone::Battlefield)
            .filter(|o| o.characteristics.types.is_creature()).count();
        assert_eq!(all, [0, 1][n as usize - 1], "chapter {n}");
    });

    // Three: a Knight, a Knight, and Knights get +2/+1.
    tell("History of Benalia", 3, table(), &|n, s, _| {
        let knights = mine(s, TypeLine::CREATURE, 0);
        assert_eq!(knights.len(), [1, 2, 2][n as usize - 1], "chapter {n}");
        let size = if n == 3 { (4, 3) } else { (2, 2) };
        for k in knights { assert_eq!((script::power_of(s, k), script::toughness_of(s, k)), size, "chapter {n}"); }
    });

    // Four: a Soldier, three counters on it, two cards, a Gold token.
    let hand = std::cell::Cell::new(0);
    tell("The First Iroan Games", 4, table(), &|n, s, _| {
        let soldier = mine(s, TypeLine::CREATURE, 0);
        assert_eq!(soldier.len(), 1);
        assert_eq!(counters(s, soldier[0], CounterKind::PlusOnePlusOne), if n > 1 { 3 } else { 0 }, "chapter {n}");
        // One card is drawn each turn, and two more by chapter III.
        let drew = s.zone_count(Zone::Hand(0)) - hand.replace(s.zone_count(Zone::Hand(0)));
        assert_eq!(drew, [0, 1, 3, 1][n as usize - 1], "chapter {n}");
        assert_eq!(mine(s, TypeLine::ARTIFACT, 0).len(), usize::from(n == 4), "chapter {n}");
    });

    // Five: three Knights, four times over, and then the Ultimate End.
    tell("Summon: Knights of Round", 5, table(), &|n, s, saga| {
        let knights = mine(s, TypeLine::CREATURE, saga);
        assert_eq!(knights.len(), 3 * n.min(4) as usize, "chapter {n}");
        for k in knights {
            assert_eq!(script::power_of(s, k), if n == 5 { 4 } else { 2 }, "chapter {n}");
            assert_eq!(s.has_keyword(k, &KeywordAbility::Indestructible), n == 5, "chapter {n}");
        }
    });

    // Six: a Treasure, and a copy of it five times.
    tell("City of Death", 6, table(), &|n, s, _| {
        assert_eq!(mine(s, TypeLine::ARTIFACT, 0).len(), n as usize, "chapter {n}");
    });
}

/// The chapter each of `def`'s chapter abilities is, by trigger id, for the
/// face that is a Saga.
fn chapters(def: &CardDefinition, face: u8) -> BTreeMap<u32, u32> {
    def.triggered_abilities.iter()
        .filter(|t| def.trigger_face_gate(t.id).is_none_or(|f| f == face))
        .filter_map(|t| match t.trigger_condition {
            TriggerCondition::CounterAdded { kind: Some(CounterKind::Lore), chapter: Some(n), .. } => Some((t.id, n)),
            _ => None,
        }).collect()
}

/// Every Saga in the catalog, on whichever face it is one, told by the
/// passing of turns: each chapter ability triggers once, in its turn, and the
/// Saga is there until the last has left the stack and gone after it, unless
/// that chapter turned it into something else. A chapter with nothing to
/// target has triggered too.
#[test]
fn every_saga_in_the_catalog_is_told() {
    let reg = registry();
    let (mut told, mut wrong) = (0, Vec::new());
    let mut lengths: BTreeMap<u32, u32> = BTreeMap::new();
    for (card, def) in reg.iter() {
        let name = reg.interner().resolve(def.name).unwrap().to_string();
        let back = def.alternate_face.as_ref().and_then(|a| a.as_transform())
            .and_then(|f| f.characteristics.saga_final_chapter);
        let (face, last) = match (def.base_characteristics.saga_final_chapter, back) {
            (Some(n), None) => (0u8, n),
            (None, Some(n)) => (1, n),
            (None, None) => continue,
            both => panic!("{name}: {both:?}"),
        };
        let chapters = chapters(def, face);
        // A front face that is a Saga says itself that it enters with one.
        let enters = def.enters_with.iter()
            .any(|e| matches!(e, EntersWithSpec::Counters { kind: LORE, count: 1 }));
        if face == 0 && !enters { wrong.push(format!("{name}: does not enter with a lore counter")); }

        let mut s = table();
        for p in [0u8, 1] {
            for types in [TypeLine::CREATURE, TypeLine::CREATURE, TypeLine::ARTIFACT, TypeLine::ENCHANTMENT, TypeLine::LAND] {
                plain(&mut s, p, Zone::Battlefield, types);
                plain(&mut s, p, Zone::Graveyard(p), types);
                plain(&mut s, p, Zone::Hand(p), types);
            }
        }
        let saga = put(&mut s, &reg, card, Zone::Battlefield);
        if face == 1 { Effect::Transform { target: saga }.execute(&mut s); }
        s.place_counters(CounterTarget::Object(saga), LORE, 1);

        // The turn of each chapter ability's trigger, by entry or removal.
        let (mut seen, mut entries, mut logged): (Vec<(u32, u32)>, Vec<ObjectId>, usize) = Default::default();
        let mut turn = 1;
        let mut left = None;
        let mut steps = 0;
        let from = s.turn.turn_number;
        while turn <= last + 1 && steps < 3000 {
            s = act(s, &reg);
            steps += 1;
            turn = (s.turn.turn_number - from) / 2 + 1;
            for e in s.stack.iter().filter(|e| e.source == saga) {
                if let StackEntryKind::TriggeredAbility { trigger_id, .. } = e.kind {
                    if !entries.contains(&e.id) {
                        entries.push(e.id);
                        if let Some(n) = chapters.get(&trigger_id) { seen.push((*n, turn)); }
                    }
                }
            }
            for e in &s.event_log[logged..] {
                if let GameEvent::TriggerRemoved { source, trigger_id, .. } = e {
                    if *source == saga {
                        if let Some(n) = chapters.get(trigger_id) { seen.push((*n, turn)); }
                    }
                }
            }
            logged = s.event_log.len();
            let is_saga = s.objects.get(saga).is_some_and(|o|
                o.zone.is_battlefield() && o.characteristics.saga_final_chapter.is_some());
            if !is_saga && left.is_none() { left = Some(turn); }
        }
        let mut want: Vec<(u32, u32)> = chapters.values().map(|&n| (n, n)).collect();
        want.sort();
        seen.sort();
        if seen != want || left != Some(last) {
            wrong.push(format!("{name}: (chapter, turn) {seen:?}, gone in turn {left:?} of {last}"));
        }
        // Every front-face Saga with a back turns over in its last chapter,
        // and so do three of those on the back, which then keep no counter
        // of their story. The rest are in the graveyard.
        let turned = match face {
            0 if def.alternate_face.as_ref().is_some_and(|a| a.as_transform().is_some()) => Some(1),
            1 if ["Elesh Norn", "Jill, Shiva's Dominant", "Terra, Magical Adept"].contains(&name.as_str()) => Some(0),
            _ => None,
        };
        let ended = s.objects.get(saga).filter(|o| o.zone.is_battlefield()).map(|o| o.visible_face);
        if ended != turned || (turned == Some(0) && counters(&s, saga, LORE) != 0) {
            wrong.push(format!("{name}: on the battlefield at the end with face {ended:?}, not {turned:?}"));
        }
        told += 1;
        *lengths.entry(last).or_default() += 1;
    }
    println!("{told} Sagas, by length {lengths:?}");
    assert!(wrong.is_empty(), "{} of {told}:\n{}", wrong.len(), wrong.join("\n"));
    assert!(told > 200 && (2..=6).all(|n| lengths.contains_key(&n)), "{lengths:?}");
}

/// A creature that turns into a Saga starts its story with a lore counter,
/// and one that comes back front face up starts a new story the next time.
#[test]
fn jill_tells_her_story_twice() {
    let reg = registry();
    let trance = |mut s: GameState, jill: ObjectId| {
        mana(&mut s);
        let a = legal_actions(&s, &reg).into_iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == jill))
            .expect("Trance can be activated");
        engine::step(s, a, &reg).0
    };
    let mut s = table();
    plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE);
    let jill = put(&mut s, &reg, reg.card_id_by_name("Jill, Shiva's Dominant").unwrap(), Zone::Battlefield);
    for story in 1..=2 {
        s = resolved(trance(s, jill), &reg);
        assert_eq!((s.objects.get(jill).unwrap().visible_face, counters(&s, jill, LORE)), (1, 1), "story {story}");
        for n in 2..=3 {
            s = next_main(s, &reg);
            assert_eq!((counters(&s, jill, LORE), s.stack.len()), (n, 1), "story {story}, chapter {n}");
            s = resolved(s, &reg);
        }
        assert!(here(&s, jill), "story {story}: she comes back");
        assert_eq!((s.objects.get(jill).unwrap().visible_face, counters(&s, jill, LORE)), (0, 0), "story {story}");
        s = next_main(s, &reg);
        assert_eq!(counters(&s, jill, LORE), 0, "the front is a creature");
    }
}

/// Three Sagas become a 0/0 creature that counts something. The count is
/// printed on the back face alone.
#[test]
fn a_saga_that_becomes_a_counting_creature_survives() {
    let reg = registry();
    for name in ["Boseiju Reaches Skyward", "Michiko's Reign of Truth", "Behold the Unspeakable"] {
        let mut s = table();
        for _ in 0..2 {
            plain(&mut s, 0, Zone::Battlefield, TypeLine::LAND);
            plain(&mut s, 0, Zone::Battlefield, TypeLine::ARTIFACT | TypeLine::ENCHANTMENT);
            plain(&mut s, 1, Zone::Battlefield, TypeLine::LAND);
        }
        let saga = put(&mut s, &reg, reg.card_id_by_name(name).unwrap(), Zone::Battlefield);
        s.place_counters(CounterTarget::Object(saga), LORE, 2);
        Effect::Transform { target: saga }.execute(&mut s);
        let hand = s.zone_count(Zone::Hand(0)) as i32;
        // Two lands; or two artifact enchantments and the Portrait itself.
        let want = match name { "Boseiju Reaches Skyward" => 2, "Michiko's Reign of Truth" => 3, _ => hand };
        assert_eq!((script::power_of(&s, saga), script::toughness_of(&s, saga)), (want, want), "{name}");
        plain(&mut s, 0, Zone::Hand(0), TypeLine::INSTANT);
        if name == "Behold the Unspeakable" {
            assert_eq!(script::power_of(&s, saga), hand + 1, "it counts as the hand changes");
        }
    }
}

/// "When this Class becomes level 2" is the second level counter. Reaching
/// level 3 is not reaching level 2 again, and a Class is no Saga.
#[test]
fn a_class_becomes_level_two_once() {
    let reg = registry();
    let activate = |mut s: GameState, class: ObjectId| {
        mana(&mut s);
        let up = legal_actions(&s, &reg).into_iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == class))
            .expect("the Class can level up");
        engine::step(s, up, &reg).0
    };
    let level = |s, class| resolved(activate(s, class), &reg);
    // Wizard Class draws two cards.
    let (s, class) = cast(table(), &reg, "Wizard Class");
    let hand = s.zone_count(Zone::Hand(0));
    let s = level(s, class);
    assert_eq!((counters(&s, class, CounterKind::Level), s.zone_count(Zone::Hand(0))), (2, hand + 2));
    let s = level(s, class);
    assert_eq!((counters(&s, class, CounterKind::Level), s.zone_count(Zone::Hand(0))), (3, hand + 2));
    let s = next_main(s, &reg);
    assert!(here(&s, class) && counters(&s, class, LORE) == 0, "a Class is not a Saga");

    // Monk Class returns a nonland permanent to its owner's hand.
    let mut s = table();
    let theirs = plain(&mut s, 1, Zone::Battlefield, TypeLine::CREATURE);
    let (s, class) = cast(s, &reg, "Monk Class");
    let mut s = activate(s, class);
    while !settled(&s) {
        let offered = legal_actions(&s, &reg);
        let back = offered.iter().find(|a| matches!(a, Action::SubmitResolutionChoice {
            response: ChoiceResponse::ChooseTargets { selection }, ..
        } if selection.targets == [TargetChoice::Object(theirs)])).cloned();
        s = match back { Some(a) => engine::step(s, a, &reg).0, None => act(s, &reg) };
    }
    assert!(!here(&s, theirs) && here(&s, class));

    // Stormchaser's Talent returns an instant from the graveyard.
    let mut s = table();
    plain(&mut s, 0, Zone::Graveyard(0), TypeLine::INSTANT);
    let (s, class) = cast(s, &reg, "Stormchaser's Talent");
    let hand = s.zone_count(Zone::Hand(0));
    let s = level(s, class);
    assert_eq!((s.zone_count(Zone::Hand(0)), s.zone_count(Zone::Graveyard(0))), (hand + 1, 0));
}

/// Homarid's fourth tide counter takes them all away, and the tide comes in
/// again.
#[test]
fn homarids_tide_goes_out_at_four() {
    let reg = registry();
    let tide = CounterKind::Named(reg.interner().lookup("tide").unwrap());
    let (mut s, homarid) = cast(table(), &reg, "Homarid");
    let mut seen = vec![counters(&s, homarid, tide)];
    for _ in 0..5 {
        s = next_main(s, &reg);
        seen.push(counters(&s, homarid, tide));
    }
    assert_eq!(seen, [1, 2, 3, 0, 1, 2]);
}
