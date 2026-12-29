// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5ok: every Class enters at level 1 and gains level 2 and then level 3,
//! each once and in that order (CR 717.2a). A level is no counter (CR 717.4),
//! so nothing else changes it.
//!
//! A1.5on: it has the abilities below a level bar from that level on.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use arcana_core::actions::Action;
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::{DiscardChoice, Effect};
use arcana_core::engine::step;
use arcana_core::events::GameEvent;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::stack::StackEntryKind;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, CounterKind, ManaColor, PlayerId, TriggerId};
use arcana_core::zones::Zone;

fn registry() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn put(s: &mut GameState, name: &str, zone: Zone, owner: PlayerId) -> ObjectId {
    let card = registry().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, owner, zone, card, registry().get(card).unwrap().initial_characteristics().clone()));
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    if zone.is_battlefield() {
        s.after_enter_battlefield(id);
        s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    }
    id
}

/// Player 0's main phase, with cards to draw and a creature on each side.
/// The graveyards are empty.
fn table() -> GameState {
    let mut s = GameState::new(2, 7);
    for p in [0, 1] {
        s.player_mut(p).life = 1000;
        for _ in 0..40 { put(&mut s, "Forest", Zone::Library(p), p); }
        put(&mut s, "Grizzly Bears", Zone::Battlefield, p);
    }
    s.turn.turn_number = 3;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    s
}

/// Take this action and pass, or give the first answer to a question, until
/// the stack is empty.
fn resolved(s: GameState, action: Action) -> GameState {
    let mut s = step(s, action, registry()).0;
    for _ in 0..200 {
        if s.stack_is_empty() && s.pending_choice.is_none() { return s; }
        let actions = legal_actions(&s, registry());
        let next = actions.iter().find(|a| a.is_pass())
            .or_else(|| actions.iter().find(|a| !matches!(a, Action::Concede))).expect("something to do").clone();
        s = step(s, next, registry()).0;
    }
    panic!("the stack never emptied");
}

fn mana(s: &mut GameState) {
    for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green] {
        s.player_mut(0).mana_pool.add_mana(color, 8, NULL_OBJECT_ID);
    }
}

/// Player 0 casts it, and this is the permanent that comes.
fn cast(mut s: GameState, card: CardId) -> (GameState, ObjectId) {
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, 0, Zone::Hand(0), card, registry().get(card).unwrap().initial_characteristics().clone()));
    mana(&mut s);
    let action = legal_actions(&s, registry()).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id)).expect("can be cast");
    let s = resolved(s, action);
    let class = newest(&s, card);
    (s, class)
}

fn newest(s: &GameState, card: CardId) -> ObjectId {
    s.event_log.iter().rev().find_map(|e| match e {
        GameEvent::EntersBattlefield { object_id, .. }
            if s.objects.get(*object_id).is_some_and(|o| o.card_id == card) => Some(*object_id),
        _ => None,
    }).expect("it entered")
}

/// The levels the Class can gain now, and one action for the first of them.
fn offered(s: &GameState, class: ObjectId) -> (Vec<String>, Option<Action>) {
    let mut s = s.clone();
    mana(&mut s);
    let def = registry().get(s.objects.get(class).unwrap().card_id).unwrap();
    let mut levels = Vec::new();
    let mut first = None;
    for a in legal_actions(&s, registry()) {
        let Action::ActivateAbility { source, ability_index, .. } = &a else { continue };
        if *source != class { continue }
        let text = &def.activated_abilities[*ability_index].text;
        let bar = text[text.find("Level ").unwrap_or_else(|| panic!("{text}"))..][..7].to_string();
        if !levels.contains(&bar) { levels.push(bar) }
        first.get_or_insert(a);
    }
    (levels, first)
}

fn classes() -> Vec<(CardId, String)> {
    let class = registry().interner().lookup("Class").unwrap();
    (0..registry().len() as CardId).filter_map(|id| registry().get(id).map(|def| (id, def)))
        .filter(|(_, def)| def.base_characteristics.subtypes.contains(class))
        .map(|(id, def)| (id, registry().interner().resolve(def.name).unwrap().to_string())).collect()
}

/// What could change a counter: it must not change a level.
fn meddle(s: &mut GameState, class: ObjectId) {
    Effect::Proliferate.execute(s);
    Effect::RemoveCounters { target: class, kind: CounterKind::Level, count: 1 }.execute(s);
}

#[test]
fn every_class_gains_each_level_once_and_in_order() {
    let classes = classes();
    assert_eq!(classes.len(), 37);
    for (card, name) in &classes {
        // Doubling Season doubles counters.
        for doubling in [false, true] {
            let mut s = table();
            if doubling { put(&mut s, "Doubling Season", Zone::Battlefield, 0); }
            let (mut s, class) = cast(s, *card);
            for level in 1..=3 {
                let what = format!("{name} at level {level}, Doubling Season: {doubling}");
                for _ in 0..2 {
                    let o = s.objects.get(class).unwrap();
                    assert_eq!((o.class_level(), o.count_counters(CounterKind::Level), o.has_any_counter()), (level, level, false), "{what}");
                    let next: Vec<_> = (level < 3).then(|| format!("Level {}", level + 1)).into_iter().collect();
                    assert_eq!(offered(&s, class).0, next, "{what}");
                    meddle(&mut s, class);
                }
                let Some(up) = offered(&s, class).1 else { break };
                mana(&mut s);
                s = resolved(s, up);
            }
        }
    }
}

/// A Class that leaves and comes back is a new object, at level 1.
#[test]
fn a_class_that_comes_back_is_level_one() {
    let card = registry().card_id_by_name("Ranger Class").unwrap();
    let (mut s, class) = cast(table(), card);
    let up = offered(&s, class).1.unwrap();
    mana(&mut s);
    let mut s = resolved(s, up);
    assert_eq!(s.objects.get(class).unwrap().class_level(), 2);
    let flicker = put(&mut s, "Flicker of Fate", Zone::Hand(0), 0);
    let action = legal_actions(&s, registry()).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, targets, .. } if *object_id == flicker
            && format!("{targets:?}").contains(&format!("Object({class})")))).expect("Flicker of Fate on the Class");
    let s = resolved(s, action);
    let back = newest(&s, card);
    assert_ne!(back, class);
    assert_eq!((s.objects.get(back).unwrap().class_level(), offered(&s, back).0), (1, vec!["Level 2".to_string()]));
}

/// A token copy enters at level 1, whatever level the Class it copies has, and
/// gains level 2 with one payment (CR 707.5).
#[test]
fn a_copy_of_a_class_gains_level_two_with_one_payment() {
    for (card, name) in &classes() {
        let (mut s, class) = at_level(table(), *card, 2);
        Effect::CopyPermanent { target: class }.execute(&mut s);
        let copy = newest(&s, *card);
        assert_ne!(copy, class, "{name}");
        assert_eq!((s.objects.get(copy).unwrap().class_level(), offered(&s, copy).0), (1, vec!["Level 2".to_string()]), "{name}");
        let up = offered(&s, copy).1.unwrap();
        mana(&mut s);
        let s = resolved(s, up);
        assert_eq!([copy, class].map(|id| s.objects.get(id).unwrap().class_level()), [2, 2], "{name}");
    }
}

/// The Class, with levels gained up to this one.
fn at_level(mut s: GameState, card: CardId, level: u32) -> (GameState, ObjectId) {
    let class;
    (s, class) = cast(s, card);
    while s.objects.get(class).unwrap().class_level() < level {
        let up = offered(&s, class).1.expect("the next level is offered");
        mana(&mut s);
        s = resolved(s, up);
    }
    (s, class)
}

/// Play a turn cycle in which everything happens that a Class waits for, and
/// see which of its triggered abilities go on the stack.
fn triggered(mut s: GameState, class: ObjectId) -> BTreeSet<TriggerId> {
    let attackers = ["Craw Wurm", "Grizzly Bears"].map(|name| put(&mut s, name, Zone::Battlefield, 0));
    let leaves = put(&mut s, "Grizzly Bears", Zone::Battlefield, 0);
    s.objects.get_mut(leaves).unwrap().add_counters(CounterKind::PlusOnePlusOne, 1);
    Effect::ReturnToHand { target: leaves }.execute(&mut s);
    let mine = put(&mut s, "Bonesplitter", Zone::Battlefield, 0);
    let theirs = put(&mut s, "Bonesplitter", Zone::Battlefield, 1);
    put(&mut s, "Forest", Zone::Hand(0), 0);
    Effect::Discard { player: 0, count: 1, choice: DiscardChoice::Random }.execute(&mut s);
    let spells = ["Lightning Bolt", "Isamaru, Hound of Konda", "Bonesplitter"].map(|name| put(&mut s, name, Zone::Hand(0), 0));
    Effect::GainLife { player: 0, amount: 1 }.execute(&mut s);
    for player in [0, 1] { Effect::LoseLife { player, amount: 1 }.execute(&mut s); }
    Effect::SacrificePermanent { target: mine }.execute(&mut s);
    Effect::DestroyPermanent { target: theirs }.execute(&mut s);
    let mut seen = BTreeSet::new();
    for _ in 0..600 {
        seen.extend(s.stack.iter().filter(|e| e.source == class).filter_map(|e| match e.kind {
            StackEntryKind::TriggeredAbility { trigger_id, .. } => Some(trigger_id),
            _ => None,
        }));
        if s.turn.turn_number == 5 && s.turn.phase == Phase::PreCombatMain { return seen; }
        if s.stack_is_empty() && s.pending_choice.is_none() && s.turn.turn_number == 3 { mana(&mut s); }
        let legal = legal_actions(&s, registry());
        let next = if s.turn.active_player == 0 && legal.iter().any(|a| matches!(a, Action::DeclareAttackers { .. })) {
            Action::DeclareAttackers { attackers: attackers.map(|attacker| AttackerDeclaration { attacker, defending: DefendingEntity::Player(1) }).to_vec() }
        } else {
            legal.iter().find(|a| s.stack_is_empty() && matches!(a, Action::CastSpell { object_id, .. } if spells.contains(object_id)))
                .or_else(|| legal.iter().find(|a| a.is_pass()))
                .or_else(|| legal.iter().find(|a| !matches!(a, Action::Concede))).expect("something to do").clone()
        };
        s = step(s, next, registry()).0;
    }
    panic!("the turn cycle never ended");
}

/// CR 717.2a: "as long as this Class is level N or greater, it has
/// [abilities]". Every trigger with a level is set off at each level, and
/// answers from its own level on.
#[test]
fn a_class_has_the_triggers_of_its_level() {
    let mut gates = 0;
    for (card, name) in classes() {
        let def = registry().get(card).unwrap();
        if def.trigger_levels.is_empty() { continue }
        for &(id, level) in &def.trigger_levels {
            assert!(def.triggered_abilities.iter().any(|t| t.id == id) && (2..=3).contains(&level), "{name}, trigger {id}");
            gates += 1;
        }
        for level in 1..=3 {
            let (s, class) = at_level(table(), card, level);
            let seen = triggered(s, class);
            for &(id, from) in &def.trigger_levels {
                assert_eq!(seen.contains(&id), level >= from, "{name} at level {level}, trigger {id}, saw {seen:?}");
            }
        }
    }
    assert_eq!(gates, 31);
    // Nothing else has levels.
    assert_eq!(registry().iter().filter(|(_, def)| !def.trigger_levels.is_empty()).count(), 24);
}

/// A Class that leaves with what its ability waits for looks back at the
/// level it had (CR 603.10a).
#[test]
fn a_class_that_leaves_remembers_its_level() {
    let card = registry().card_id_by_name("Party Dude").unwrap();
    for level in 1..=2 {
        let (mut s, class) = at_level(table(), card, level);
        put(&mut s, "Bonesplitter", Zone::Battlefield, 1);
        let purify = put(&mut s, "Purify", Zone::Hand(0), 0);
        mana(&mut s);
        let action = legal_actions(&s, registry()).into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == purify)).expect("Purify");
        let s = resolved(s, action);
        assert!(s.objects.get(class).is_none());
        assert_eq!(s.zone_count(Zone::Hand(0)), if level == 1 { 0 } else { 1 }, "at level {level}");
    }
}

/// "When this Class becomes level 3, return target …" is chosen for as it
/// triggers: with nothing to return, the level is gained all the same.
#[test]
fn becoming_level_three_returns_a_card() {
    for (name, back, others) in [
        ("Cleric Class", "Craw Wurm", ["Bonesplitter", "Forest", "Lightning Bolt"]),
        ("Builder's Talent", "Bonesplitter", ["Craw Wurm", "Forest", "Lightning Bolt"]),
    ] {
        let card = registry().card_id_by_name(name).unwrap();
        for there in [false, true] {
            let (mut s, class) = at_level(table(), card, 2);
            let others = others.map(|other| put(&mut s, other, Zone::Graveyard(0), 0));
            // The opponent's is not in your graveyard.
            put(&mut s, back, Zone::Graveyard(1), 1);
            if there { put(&mut s, back, Zone::Graveyard(0), 0); }
            let up = offered(&s, class).1.unwrap();
            mana(&mut s);
            let s = resolved(s, up);
            let back = registry().card_id_by_name(back).unwrap();
            assert_eq!(s.objects.get(class).unwrap().class_level(), 3, "{name}");
            assert_eq!(s.objects.iter().filter(|o| o.zone.is_battlefield() && o.card_id == back).count(), there as usize, "{name}");
            assert!(others.iter().all(|&id| s.objects.get(id).is_some_and(|o| o.zone == Zone::Graveyard(0))), "{name}");
        }
    }
}

/// Builder's Talent waits for noncreature, nonland permanents.
#[test]
fn builders_talent_passes_over_creatures_and_lands() {
    let counters = |s: &GameState| s.objects.iter().map(|o| o.count_counters(CounterKind::PlusOnePlusOne)).sum::<u32>();
    for (name, counted) in [("Bonesplitter", 1), ("Isamaru, Hound of Konda", 0), ("Forest", 0)] {
        let (mut s, _) = at_level(table(), registry().card_id_by_name("Builder's Talent").unwrap(), 2);
        let id = put(&mut s, name, Zone::Hand(0), 0);
        mana(&mut s);
        let action = legal_actions(&s, registry()).into_iter().find(|a| match a {
            Action::CastSpell { object_id, .. } | Action::PlayLand { object_id, .. } => *object_id == id,
            _ => false,
        }).expect("playable");
        assert_eq!(counters(&resolved(s, action)), counted, "{name}");
    }
}
