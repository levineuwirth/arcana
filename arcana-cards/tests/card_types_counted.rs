// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! "The number of card types among cards in" a graveyard counts Kindred,
//! which is a card type (CR 300.1), and no token, which is not a card
//! (CR 111.6). Seven cards counted eight types with a mask of their own;
//! 31 cards have had the Kindred type since A1.5fr (A1.5ga).

use arcana_core::actions::{Action, CastModifier};
use arcana_core::engine;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::ManaColor;
use arcana_core::zones::Zone;

fn put(s: &mut GameState, reg: &CardRegistry, owner: u8, zone: Zone, card: &str) -> ObjectId {
    let id = s.allocate_object_id();
    let card_id = reg.card_id_by_name(card).expect(card);
    s.objects.insert(engine::instantiate_card_object(reg, id, owner, zone, card_id));
    id
}

#[test]
fn kindred_is_a_card_type_and_a_token_is_not_a_card() {
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    let mut wrong = Vec::new();
    // Player 0's graveyard holds Tarfire, a kindred instant: two card types.
    // Player 1's holds Tarfire and a Forest: three, and three in all.
    for (card, mana, want) in [
        // All graveyards.
        ("Pyrogoyf", "CCCR", (3, 4)),
        ("Chimney Goyf", "CCCCB", (3, 4)),
        ("Polygoyf", "CCG", (3, 4)),
        ("The Duke of Midrange", "CCBRG", (3, 4)),
        ("Tarmogoyf", "CG", (3, 4)),
        ("Barrowgoyf", "CCB", (3, 4)),
        // Your graveyard.
        ("Nethergoyf", "B", (2, 3)),
        ("Consuming Blob", "CCCGG", (2, 3)),
        // Your opponents' graveyards, plus one.
        ("Nighthawk Scavenger", "CBB", (4, 3)),
    ] {
        let mut s = GameState::new(2, 7);
        s.turn.phase = Phase::PreCombatMain;
        s.turn.step = Step::Main;
        s.priority.give_to(0);
        put(&mut s, &reg, 0, Zone::Graveyard(0), "Tarfire");
        put(&mut s, &reg, 1, Zone::Graveyard(1), "Tarfire");
        put(&mut s, &reg, 1, Zone::Graveyard(1), "Forest");
        let spell = put(&mut s, &reg, 0, Zone::Hand(0), card);
        for symbol in mana.chars() {
            let color = match symbol {
                'B' => ManaColor::Black, 'R' => ManaColor::Red, 'G' => ManaColor::Green, _ => ManaColor::Colorless,
            };
            s.player_mut(0).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID));
        }
        let cast = legal_actions(&s, &reg).into_iter().find(|a| matches!(a,
            Action::CastSpell { object_id, cast_modifier: CastModifier::None, .. } if *object_id == spell)).expect(card);
        s = engine::step(s, cast, &reg).0;
        // The spell resolves, and whatever triggers as it enters.
        for _ in 0..40 {
            if s.stack_is_empty() && s.pending_choice.is_none() { break; }
            let actions = legal_actions(&s, &reg);
            let next = actions.iter().find(|a| matches!(a, Action::PassPriority)).unwrap_or(&actions[0]).clone();
            s = engine::step(s, next, &reg).0;
        }
        let card_id = reg.card_id_by_name(card).expect(card);
        let id = s.objects.objects_in_zone(Zone::Battlefield).find(|o| o.card_id == card_id).expect(card).id;
        let read = |s: &GameState| (s.computed_power(id).unwrap_or(-1), s.computed_toughness(id).unwrap_or(-1));
        let mut check = |s: &GameState, want: (i32, i32), what: &str| {
            if read(s) != want { wrong.push(format!("{card}, {what}: {:?}, not {want:?}", read(s))); }
        };
        check(&s, want, "Kindred is counted");
        // A creature token in each graveyard, there until state-based actions.
        for player in [0, 1] {
            let token = put(&mut s, &reg, player, Zone::Graveyard(player), "Colossal Dreadmaw");
            s.objects.get_mut(token).unwrap().is_token = true;
        }
        check(&s, want, "a token is not counted");
        // A creature card is.
        put(&mut s, &reg, 0, Zone::Graveyard(0), "Colossal Dreadmaw");
        put(&mut s, &reg, 1, Zone::Graveyard(1), "Colossal Dreadmaw");
        let more = if card == "Nighthawk Scavenger" { (want.0 + 1, want.1) } else { (want.0 + 1, want.1 + 1) };
        check(&s, more, "a creature card is counted");
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
