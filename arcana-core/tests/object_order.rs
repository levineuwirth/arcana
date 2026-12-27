// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! What the engine lists or does by walking the objects goes in id order: the
//! order in which things got where they are, and not a hash's (roadmap P.3).

use arcana_core::actions::Action;
use arcana_core::engine::{step, EngineYield};
use arcana_core::events::GameEvent;
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice};
use arcana_core::types::{CardId, ManaColor, PlayerId};
use arcana_core::zones::Zone;

fn put(s: &mut GameState, reg: &CardRegistry, card: CardId, who: PlayerId, zone: Zone) -> ObjectId {
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, who, zone, card, reg.get(card).unwrap().base_characteristics.clone()));
    id
}

fn main_phase(s: &mut GameState) {
    s.turn.phase = arcana_core::turn::Phase::PreCombatMain;
    s.turn.step = arcana_core::turn::Step::Main;
    s.priority.give_to(0);
}

fn casts_of(s: &GameState, reg: &CardRegistry, spell: ObjectId) -> Vec<Action> {
    arcana_core::legal_actions::legal_actions(s, reg).into_iter()
        .filter(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell)).collect()
}

/// Pass until the stack holds something other than the spell just cast, and
/// give the sources on it, the first to be put there first.
fn stacked_by(mut s: GameState, cast: Action, reg: &CardRegistry) -> (GameState, Vec<ObjectId>) {
    let mut yld;
    (s, yld) = step(s, cast, reg);
    while s.stack.len() == 1 {
        let EngineYield::PendingDecision { legal_actions, .. } = &yld else { panic!("the game ended") };
        let pass = legal_actions.iter().find(|a| a.is_pass()).cloned().expect("a pass");
        (s, yld) = step(s, pass, reg);
    }
    let sources = s.stack.iter().map(|e| e.source).collect();
    (s, sources)
}

#[test]
fn targets_are_listed_in_the_order_they_entered() {
    let mut reg = CardRegistry::new();
    let bears = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let bolt = arcana_cards::lea::lightning_bolt::register(&mut reg);
    let mut s = GameState::new(2, 0);
    let creatures: Vec<ObjectId> = (0..24).map(|n| put(&mut s, &reg, bears, n % 2, Zone::Battlefield)).collect();
    let spell = put(&mut s, &reg, bolt, 0, Zone::Hand(0));
    s.player_mut(0).mana_pool.add_mana(ManaColor::Red, 1, 0);
    main_phase(&mut s);

    let listed: Vec<ObjectOrPlayer> = casts_of(&s, &reg, spell).iter().map(|a| {
        let Action::CastSpell { targets, .. } = a else { unreachable!() };
        let [TargetChoice::ObjectOrPlayer(t)] = &targets.targets[..] else { panic!("one target: {targets:?}") };
        t.clone()
    }).collect();
    let expected: Vec<ObjectOrPlayer> = creatures.into_iter().map(ObjectOrPlayer::Object)
        .chain([ObjectOrPlayer::Player(0), ObjectOrPlayer::Player(1)]).collect();
    assert_eq!(listed, expected);
}

/// Every Soul Warden watches the last one enter. CR 603.3b leaves the order
/// of their abilities to their controller, who is not asked, because nothing
/// tells the Wardens apart.
#[test]
fn abilities_triggered_together_go_on_the_stack_in_id_order() {
    let mut reg = CardRegistry::new();
    let warden = arcana_cards::mm3::soul_warden::register(&mut reg);
    let mut s = GameState::new(2, 0);
    let wardens: Vec<ObjectId> = (0..12).map(|_| put(&mut s, &reg, warden, 0, Zone::Battlefield)).collect();
    let spell = put(&mut s, &reg, warden, 0, Zone::Hand(0));
    s.player_mut(0).mana_pool.add_mana(ManaColor::White, 1, 0);
    main_phase(&mut s);
    let cast = casts_of(&s, &reg, spell).remove(0);
    let (_, stacked) = stacked_by(s, cast, &reg);
    assert_eq!(stacked, wardens);
}

/// The same for creatures that die together, whose abilities are found by
/// their last-known information. Zulaport Cutthroat watches each death, its own
/// too, so every death puts one ability of each on the stack.
#[test]
fn abilities_of_creatures_that_died_together_go_on_the_stack_in_id_order() {
    const N: usize = 7;
    let mut reg = CardRegistry::new();
    let watcher = arcana_cards::soc::zulaport_cutthroat::register(&mut reg);
    // The Cutthroats' owner is not asked for the order: they are alike, and
    // cannot tell which of them died.
    reg.only_these_read_their_event(watcher, &[]);
    let wrath = arcana_cards::cmm::wrath_of_god::register(&mut reg);
    let mut s = GameState::new(2, 0);
    let watchers: Vec<ObjectId> = (0..N).map(|_| put(&mut s, &reg, watcher, 0, Zone::Battlefield)).collect();
    let spell = put(&mut s, &reg, wrath, 0, Zone::Hand(0));
    s.player_mut(0).mana_pool.add_mana(ManaColor::White, 4, 0);
    main_phase(&mut s);
    let cast = casts_of(&s, &reg, spell).remove(0);
    let (s, stacked) = stacked_by(s, cast, &reg);

    let deaths: Vec<ObjectId> = s.event_log.iter()
        .filter_map(|e| match e { GameEvent::Dies { object_id } => Some(*object_id), _ => None }).collect();
    assert_eq!(deaths, watchers, "they die in id order as well");
    let each_death_in_turn: Vec<ObjectId> = watchers.iter().flat_map(|_| watchers.clone()).collect();
    assert_eq!(stacked, each_death_in_turn);
}
