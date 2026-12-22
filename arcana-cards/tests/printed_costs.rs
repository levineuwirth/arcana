// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Every registered card face has its printed mana cost (A1.5fh).
//!
//! `printed_costs.tsv` is written by `arcana-gen/scripts/printed_costs.py`.

use std::collections::{BTreeSet, HashMap};

use arcana_core::actions::{Action, CastModifier};
use arcana_core::engine;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::NULL_OBJECT_ID;
use arcana_core::registry::{AlternateFace, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::ManaColor;
use arcana_core::zones::Zone;

/// Faces whose printed cost has a symbol the engine lacks: {C/P}, {HW}, {L}.
const INEXPRESSIBLE: [&str; 3] = ["Kozilek, Compleated", "Little Girl", "Keeper of the Crown"];

/// The symbols of a cost in a fixed order; `{B}{R}` and `{R}{B}` are one cost.
fn symbols(cost: &str) -> Vec<&str> {
    let mut symbols: Vec<_> = cost.split_inclusive('}').collect();
    symbols.sort();
    symbols
}

#[test]
fn every_card_has_its_printed_mana_cost() {
    let mut printed: HashMap<(&str, &str), Vec<Vec<&str>>> = HashMap::new();
    for line in include_str!("printed_costs.tsv").lines() {
        let [card, face, cost] = line.split('\t').collect::<Vec<_>>()[..] else { panic!("{line:?}") };
        printed.entry((card, if face.is_empty() { card } else { face })).or_default().push(symbols(cost));
    }
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    let name = |id| reg.interner().resolve(id).expect("an interned name");

    let (mut unlisted, mut wrong) = (BTreeSet::new(), BTreeSet::new());
    for (_, card) in reg.iter() {
        let mut faces = vec![(name(card.name), &card.base_characteristics)];
        if let Some(AlternateFace::Adventure(f) | AlternateFace::Mdfc(f) | AlternateFace::Split(f)
            | AlternateFace::Transform(f)) = &card.alternate_face
        {
            faces.push((name(f.name), &f.characteristics));
        }
        for (face, characteristics) in faces {
            let Some(costs) = printed.get(&(name(card.name), face)) else {
                // Arena's rebalanced cards are not in the Scryfall file.
                if !name(card.name).starts_with("A-") { unlisted.insert(face); }
                continue;
            };
            // No cost cannot be paid (CR 118.6), but an empty one is free.
            let cost = match &characteristics.mana_cost {
                None => String::new(),
                Some(c) if c.components.is_empty() => "free".into(),
                Some(c) => c.to_string(),
            };
            if !costs.contains(&symbols(&cost)) && !INEXPRESSIBLE.contains(&face) {
                wrong.insert(format!("{face}: {cost:?}, printed {costs:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // A few cards may be newer than the table; a misspelled name is not one.
    assert!(unlisted.len() <= 20,
        "misspelled, or run arcana-gen/scripts/printed_costs.py on a newer Scryfall file: {unlisted:#?}");
}

/// Either half of a hybrid symbol pays it: {2}{G/U} is not {2}{G}.
#[test]
fn gilder_bairn_activates_for_a_hybrid_cost() {
    let mut reg = CardRegistry::new();
    let id = arcana_cards::eve::gilder_bairn::register(&mut reg);
    let ability = &reg.get(id).unwrap().activated_abilities[0];
    assert_eq!(ability.cost.mana_cost.to_string(), "{2}{G/U}");
}

/// A back face with no cost could not be cast at all.
#[test]
fn a_modal_back_face_is_cast_for_its_own_cost() {
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    for (card, mana) in [
        ("Cosima, God of the Voyage", "CU"), ("Jorn, God of Winter", "CUB"), ("Tergrid, God of Fright", "CCCB"),
        ("Egon, God of Death", "B"), ("Bruce Banner", "CCRRGG"), ("Norman Osborn", "CUBR"), ("Peter Parker", "CGWU"),
    ] {
        for short in [false, true] {
            let mut s = GameState::new(2, 7);
            s.turn.phase = Phase::PreCombatMain;
            s.turn.step = Step::Main;
            s.priority.give_to(0);
            let id = s.allocate_object_id();
            let card_id = reg.card_id_by_name(card).expect(card);
            s.objects.insert(engine::instantiate_card_object(&reg, id, 0, Zone::Hand(0), card_id));
            for symbol in mana.chars().skip(short as usize) {
                let color = match symbol {
                    'W' => ManaColor::White, 'U' => ManaColor::Blue, 'B' => ManaColor::Black,
                    'R' => ManaColor::Red, 'G' => ManaColor::Green, _ => ManaColor::Colorless,
                };
                s.player_mut(0).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID));
            }
            let back = legal_actions(&s, &reg).into_iter().find(|a| matches!(a,
                Action::CastSpell { cast_modifier: CastModifier::MdfcBack, .. }));
            assert_eq!(back.is_some(), !short, "{card} with {mana}, one short: {short}");
            // It stays on the battlefield: a creature face has its toughness.
            let Some(back) = back else { continue };
            s = engine::step(s, back, &reg).0;
            for _ in 0..4 {
                if s.stack_is_empty() { break; }
                s = engine::step(s, Action::PassPriority, &reg).0;
            }
            assert_eq!(s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.card_id == card_id).count(), 1, "{card}");
        }
    }
}
