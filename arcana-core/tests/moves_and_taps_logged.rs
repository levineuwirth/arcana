// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A tap or a move is logged however it is made: a creature tapped for
//! enlist becomes tapped, and a spell exiled as it resolves is exiled.

use arcana_core::actions::{Action, CastModifier, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::engine::step;
use arcana_core::events::GameEvent;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, ManaColor, PlayerId};
use arcana_core::zones::Zone;

fn table() -> GameState {
    let mut s = GameState::new(2, 0);
    s.turn.active_player = 0;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    s
}

fn add(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, card: CardId, zone: Zone) -> ObjectId {
    let id = s.allocate_object_id();
    let mut o = GameObject::new(id, owner, zone, card, reg.get(card).unwrap().initial_characteristics().clone());
    o.status.summoning_sick = false;
    s.objects.insert(o);
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

/// The one offered action `want` picks, taken.
fn act(s: GameState, reg: &CardRegistry, want: impl Fn(&Action) -> bool) -> GameState {
    let a = legal_actions(&s, reg).into_iter().find(want).expect("the action is offered");
    step(s, a, reg).0
}

/// Everyone passes until the stack is empty.
fn resolve(mut s: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..20 {
        if s.stack_is_empty() { return s; }
        s = step(s, Action::PassPriority, reg).0;
    }
    panic!("the stack did not empty");
}

/// Magda, Brazen Outlaw: "Whenever a Dwarf you control becomes tapped,
/// create a Treasure token." Tapping her for enlist is becoming tapped.
#[test]
fn a_creature_tapped_for_enlist_becomes_tapped() {
    let mut reg = CardRegistry::new();
    let faithbonder = arcana_cards::dmu::benalish_faithbonder::register(&mut reg);
    let magda = arcana_cards::khm::magda_brazen_outlaw::register(&mut reg);
    let mut s = table();
    let enlister = add(&mut s, &reg, 0, faithbonder, Zone::Battlefield);
    let dwarf = add(&mut s, &reg, 0, magda, Zone::Battlefield);
    let permanents = |s: &GameState| s.objects.objects_in_zone(Zone::Battlefield).count();
    assert_eq!(permanents(&s), 2);
    let attack = vec![AttackerDeclaration { attacker: enlister, defending: DefendingEntity::Player(1) }];
    // To the beginning of combat, then the attack, then enlist's trigger.
    for _ in 0..4 { s = act(s, &reg, |a| matches!(a, Action::PassPriority)); }
    s = act(s, &reg, |a| matches!(a, Action::DeclareAttackers { attackers } if *attackers == attack));
    for _ in 0..2 { s = act(s, &reg, |a| matches!(a, Action::PassPriority)); }
    let s = act(s, &reg, |a| matches!(a,
        Action::SubmitResolutionChoice { response: ChoiceResponse::PickCards { picked }, .. } if picked == &[dwarf]));
    assert!(s.objects.get(dwarf).unwrap().is_tapped());
    assert!(s.event_log.iter().any(|e| matches!(e, GameEvent::Tapped { object_id } if *object_id == dwarf)));
    assert_eq!(permanents(&resolve(s, &reg)), 3, "Magda makes a Treasure");
}

/// The `Exiled` events of one cast and its resolution, with the exile's
/// objects of `card`.
fn exiled_by(s: GameState, reg: &CardRegistry, card: CardId, cast: Action) -> (Vec<(ObjectId, Zone)>, Vec<ObjectId>) {
    let from = s.event_log.len();
    let s = resolve(step(s, cast, reg).0, reg);
    let events = s.event_log.iter().skip(from).filter_map(|e| match e {
        GameEvent::Exiled { object_id, from } => Some((*object_id, *from)),
        _ => None,
    }).collect();
    let there = s.objects.objects_in_zone(Zone::Exile).filter(|o| o.card_id == card).map(|o| o.id).collect();
    (events, there)
}

/// Think Twice, cast from the graveyard: "then exile it".
#[test]
fn a_flashback_spell_that_resolves_is_logged_as_exiled() {
    let mut reg = CardRegistry::new();
    let island = arcana_cards::lea::island::register(&mut reg);
    let think = arcana_cards::msc::think_twice::register(&mut reg);
    let mut s = table();
    add(&mut s, &reg, 0, island, Zone::Library(0));
    let id = add(&mut s, &reg, 0, think, Zone::Graveyard(0));
    s.player_mut(0).mana_pool.add_mana(ManaColor::Blue, 5, 0);
    let cast = legal_actions(&s, &reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, cast_modifier: CastModifier::Flashback, .. } if *object_id == id))
        .expect("Think Twice has flashback");
    let (events, there) = exiled_by(s, &reg, think, cast);
    assert_eq!(there.len(), 1);
    assert_eq!(events, vec![(there[0], Zone::Stack)]);
}

/// Stomp, Bonecrusher Giant's Adventure, is exiled as it resolves, as the
/// whole card.
#[test]
fn an_adventure_that_resolves_is_logged_as_exiled() {
    let mut reg = CardRegistry::new();
    let giant = arcana_cards::eld::bonecrusher_giant::register(&mut reg);
    let mut s = table();
    let id = add(&mut s, &reg, 0, giant, Zone::Hand(0));
    s.player_mut(0).mana_pool.add_mana(ManaColor::Red, 2, 0);
    let cast = legal_actions(&s, &reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id))
        .expect("Stomp can be cast for two mana");
    let (events, there) = exiled_by(s, &reg, giant, cast);
    assert_eq!(there.len(), 1);
    assert_eq!(events, vec![(there[0], Zone::Stack)]);
}
