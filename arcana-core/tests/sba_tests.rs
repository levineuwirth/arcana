// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The rules the state-based pass applies, one board for each (CR 704.5,
//! and 506.4 with them): the diagnostic names the rule, the pass applies it,
//! and then nothing is pending (audit L4-4, A1.5ha).

use arcana_core::combat::{AttackerInfo, CombatState};
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::sba::{
    apply_state_based_actions, has_pending_state_based_actions, pending_state_based_action_kind,
};
use arcana_core::state::GameState;
use arcana_core::types::{CounterKind, PtValue, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

fn put(s: &mut GameState, zone: Zone, types: u16, edit: impl FnOnce(&mut GameObject)) -> ObjectId {
    let id = s.allocate_object_id();
    let creature = types & TypeLine::CREATURE != 0;
    let chars = Characteristics {
        types: TypeLine(types),
        power: creature.then_some(PtValue::Fixed(2)),
        toughness: creature.then_some(PtValue::Fixed(2)),
        ..Default::default()
    };
    let mut obj = GameObject::new(id, 0, zone, 1, chars);
    edit(&mut obj);
    s.objects.insert(obj);
    id
}

fn on_board(s: &mut GameState, types: u16, edit: impl FnOnce(&mut GameObject)) -> ObjectId {
    put(s, Zone::Battlefield, types, edit)
}

const CREATURE: u16 = TypeLine::CREATURE;
const ENCHANTMENT: u16 = TypeLine::ENCHANTMENT;

/// A rule by its number, and a board that only it applies to.
type Row = (&'static str, fn(&mut GameState));

/// In the order the pass applies them.
const RULES: [Row; 14] = [
    ("506.4", |s| {
        // An attacking land whose animation has ended.
        let land = on_board(s, TypeLine::LAND, |_| {});
        let mut combat = CombatState::new();
        combat.attackers.push(AttackerInfo {
            object_id: land, defending_player: 1, defending_planeswalker: None,
            blocked_by: Vec::new(), is_blocked: false,
        });
        s.combat = Some(combat);
    }),
    ("704.5f", |s| { on_board(s, CREATURE, |o| o.characteristics.toughness = Some(PtValue::Fixed(0))); }),
    ("704.5f/g", |s| { on_board(s, CREATURE, |o| o.damage_marked = 2); }),
    ("704.5f/g/h", |s| {
        // No marked damage: it was dealt as -1/-1 counters (CR 120.3d).
        on_board(s, CREATURE, |o| {
            o.add_counters(CounterKind::MinusOneMinusOne, 1);
            o.has_deathtouch_damage = true;
        });
    }),
    ("704.5i", |s| { on_board(s, TypeLine::PLANESWALKER, |_| {}); }),
    ("704.5j", |s| {
        for _ in 0..2 {
            on_board(s, TypeLine::ARTIFACT, |o|
                o.characteristics.supertypes = SupertypeSet(SupertypeSet::LEGENDARY));
        }
    }),
    ("704.5q", |s| {
        on_board(s, CREATURE, |o| {
            o.add_counters(CounterKind::PlusOnePlusOne, 1);
            o.add_counters(CounterKind::MinusOneMinusOne, 1);
        });
    }),
    ("704.5d", |s| { put(s, Zone::Graveyard(0), CREATURE, |o| o.is_token = true); }),
    ("704.5d/e", |s| { put(s, Zone::Graveyard(0), TypeLine::INSTANT, |o| o.is_spell_copy = true); }),
    ("704.5n", |s| {
        let land = on_board(s, TypeLine::LAND, |_| {});
        on_board(s, TypeLine::ARTIFACT, |o| o.attached_to = Some(land));
    }),
    ("704.5m", |s| { on_board(s, ENCHANTMENT, |o| o.characteristics.is_aura = true); }),
    ("704.5s", |s| {
        on_board(s, ENCHANTMENT, |o| {
            o.characteristics.saga_final_chapter = Some(3);
            o.add_counters(CounterKind::Lore, 3);
        });
    }),
    ("704.5v", |s| { on_board(s, TypeLine::BATTLE, |_| {}); }),
    ("704.5a", |s| s.player_mut(1).life = 0),
];

fn table() -> GameState { GameState::new(2, 0) }

#[test]
fn a_settled_board_has_nothing_pending() {
    let mut s = table();
    on_board(&mut s, CREATURE, |_| {});
    on_board(&mut s, TypeLine::LAND, |_| {});
    assert_eq!(pending_state_based_action_kind(&s), None);
    assert!(!has_pending_state_based_actions(&s));
    assert_eq!(apply_state_based_actions(&mut s), 0);
}

/// Each rule by itself: named, applied, and gone.
#[test]
fn every_rule_the_pass_applies_is_named() {
    let mut wrong = Vec::new();
    for (rule, set) in RULES {
        let mut s = table();
        set(&mut s);
        let named = pending_state_based_action_kind(&s);
        if !named.is_some_and(|n| n.starts_with(rule)) || !has_pending_state_based_actions(&s) {
            wrong.push(format!("{rule}: named {named:?}"));
        }
        assert!(apply_state_based_actions(&mut s) > 0, "{rule}: the pass did nothing");
        if s.pending_choice.is_none() {
            assert_eq!(pending_state_based_action_kind(&s), None, "{rule}: still pending after the pass");
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// With two rules to apply, the one the pass applies first is named, and
/// the order the objects came in makes no difference.
#[test]
fn the_first_rule_the_pass_applies_is_named() {
    let mut wrong = Vec::new();
    for (i, (first, set_first)) in RULES.iter().enumerate() {
        for (second, set_second) in &RULES[i + 1..] {
            for swapped in [false, true] {
                let mut s = table();
                if swapped { set_second(&mut s); set_first(&mut s); } else { set_first(&mut s); set_second(&mut s); }
                let named = pending_state_based_action_kind(&s);
                if !named.is_some_and(|n| n.starts_with(first)) {
                    wrong.push(format!("{first} before {second}: named {named:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} pairs, such as {:#?}", wrong.len(), &wrong[..wrong.len().min(5)]);
}
