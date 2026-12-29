// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5ok: every Class enters at level 1 and gains level 2 and then level 3,
//! each once and in that order (CR 717.2a). A level is no counter (CR 717.4),
//! so nothing else changes it.

use std::sync::OnceLock;

use arcana_core::actions::Action;
use arcana_core::effects::Effect;
use arcana_core::engine::step;
use arcana_core::events::GameEvent;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, CounterKind, ManaColor, PlayerId};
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

/// Player 0's main phase, with cards to draw, a creature on each side, and
/// what some Classes ask for as they gain a level: a token, and an artifact,
/// a creature and an instant card in the graveyard.
fn table() -> GameState {
    let mut s = GameState::new(2, 7);
    for p in [0, 1] {
        s.player_mut(p).life = 1000;
        for _ in 0..40 { put(&mut s, "Forest", Zone::Library(p), p); }
        put(&mut s, "Grizzly Bears", Zone::Battlefield, p);
    }
    let token = put(&mut s, "Grizzly Bears", Zone::Battlefield, 0);
    s.objects.get_mut(token).unwrap().is_token = true;
    for name in ["Bonesplitter", "Grizzly Bears", "Lightning Bolt"] { put(&mut s, name, Zone::Graveyard(0), 0); }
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
