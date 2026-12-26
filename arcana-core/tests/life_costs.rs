// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5bd: an activated ability's life cost is paid once. Before, the
//! engine deducted the cost itself and then paid the action's declared
//! `PayLife` again, so each Mana Confluence tap cost 2 life.
//!
//! A1.5en: a player can't pay more life than they have (CR 119.4), so no
//! activation, and no Phyrexian mana, is offered to one who has less.

use arcana_core::actions::{Action, AdditionalCostPayment};
use arcana_core::engine::step;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::GameObject;
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::mana::{ManaCost, ManaCostComponent};
use arcana_core::types::{CardId, ManaColor, PlayerId};
use arcana_core::zones::Zone;
use arcana_core::ObjectId;

fn add(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, card: CardId, zone: Zone) -> ObjectId {
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

fn table() -> GameState {
    let mut s = GameState::new(2, 0);
    s.turn.active_player = 0;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    s
}

/// Every offered activation of `source`, applied to a copy of `s`, costs
/// exactly `life` life.
fn each_activation_costs(s: &GameState, reg: &CardRegistry, source: ObjectId, life: i32) -> usize {
    let acts: Vec<Action> = legal_actions(s, reg).into_iter()
        .filter(|a| matches!(a, Action::ActivateAbility { source: x, .. } if *x == source))
        .collect();
    for a in &acts {
        let before = s.player(0).life;
        let (after, _) = step(s.clone(), a.clone(), reg);
        assert_eq!(before - after.player(0).life, life, "one activation of {source} costs {life} life");
    }
    acts.len()
}

#[test]
fn mana_confluence_costs_one_life_a_tap() {
    let mut reg = CardRegistry::new();
    let conf = arcana_cards::jou::mana_confluence::register(&mut reg);
    let mut s = table();
    let c = add(&mut s, &reg, 0, conf, Zone::Battlefield);
    assert_eq!(each_activation_costs(&s, &reg, c, 1), 5, "one activation per color");
}

#[test]
fn ramunap_ruins_red_costs_one_life() {
    let mut reg = CardRegistry::new();
    let ruins = arcana_cards::hou::ramunap_ruins::register(&mut reg);
    let mut s = table();
    let r = add(&mut s, &reg, 0, ruins, Zone::Battlefield);
    // The colorless ability is free and the red one costs 1 life; check
    // the red one by its mana.
    let acts: Vec<Action> = legal_actions(&s, &reg).into_iter()
        .filter(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == r))
        .collect();
    let lives: Vec<i32> = acts.iter().map(|a| 20 - step(s.clone(), a.clone(), &reg).0.player(0).life).collect();
    assert!(lives.contains(&1), "the red ability costs 1 life: {lives:?}");
    assert!(lives.iter().all(|&l| l <= 1), "no activation costs more than 1 life: {lives:?}");
}

/// A fetchland pays 1 life and sacrifices itself once, before its search
/// resolves.
#[test]
fn flooded_strand_pays_one_life_and_leaves() {
    let mut reg = CardRegistry::new();
    let strand = arcana_cards::mh3::flooded_strand::register(&mut reg);
    let island = arcana_cards::lea::island::register(&mut reg);
    let mut s = table();
    add(&mut s, &reg, 0, island, Zone::Library(0));
    let f = add(&mut s, &reg, 0, strand, Zone::Battlefield);
    let a = legal_actions(&s, &reg).into_iter()
        .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == f))
        .expect("Flooded Strand can be activated");
    let (after, _) = step(s, a, &reg);
    assert_eq!(after.player(0).life, 19);
    assert!(after.objects.get(f).is_none(), "the Strand was sacrificed");
    assert!(after.objects.iter().any(|o| o.card_id == strand && o.zone == Zone::Graveyard(0)));
}

/// The life an action asks for: its declared life payments and 2 for each
/// Phyrexian symbol paid with life.
fn life_asked(a: &Action) -> i32 {
    let (plan, costs) = match a {
        Action::CastSpell { mana_payment, additional_costs, .. }
        | Action::ActivateAbility { mana_payment, additional_costs, .. } => (mana_payment, additional_costs),
        _ => return 0,
    };
    let paid: u32 = costs.iter()
        .map(|c| if let AdditionalCostPayment::PayLife(n) = c { *n } else { 0 }).sum();
    (paid + 2 * plan.phyrexian_life_payments.len() as u32) as i32
}

/// The life each offered cast or activation of `id` asks for, in order and
/// without repeats, when player 0 has `life`.
fn asked_at(s: &GameState, reg: &CardRegistry, id: ObjectId, life: i32) -> Vec<i32> {
    let mut s = s.clone();
    s.player_mut(0).life = life;
    let mut asked: Vec<i32> = legal_actions(&s, reg).iter()
        .filter(|a| matches!(a, Action::CastSpell { object_id: x, .. }
            | Action::ActivateAbility { source: x, .. } if *x == id))
        .map(life_asked).collect();
    asked.sort_unstable();
    asked.dedup();
    asked
}

/// "Pay 8 life: Untap this creature."
#[test]
fn a_life_cost_is_offered_only_to_a_player_who_has_the_life() {
    let mut reg = CardRegistry::new();
    let colossus = arcana_cards::dde::phyrexian_colossus::register(&mut reg);
    let mut s = table();
    let c = add(&mut s, &reg, 0, colossus, Zone::Battlefield);
    assert_eq!(asked_at(&s, &reg, c, 8), vec![8], "all of one's life can be paid");
    assert_eq!(asked_at(&s, &reg, c, 7), Vec::<i32>::new());
}

/// Mutagenic Growth, {G/P}, and Dismember, {1}{B/P}{B/P}.
#[test]
fn phyrexian_mana_is_paid_with_life_only_from_life_the_player_has() {
    let mut reg = CardRegistry::new();
    let bears = arcana_cards::lea::grizzly_bears::register(&mut reg);
    let growth = arcana_cards::mm2::mutagenic_growth::register(&mut reg);
    let dismember = arcana_cards::mm2::dismember::register(&mut reg);
    let mut s = table();
    add(&mut s, &reg, 0, bears, Zone::Battlefield);
    let g = add(&mut s, &reg, 0, growth, Zone::Hand(0));
    assert_eq!(asked_at(&s, &reg, g, 2), vec![2]);
    assert_eq!(asked_at(&s, &reg, g, 1), Vec::<i32>::new());
    s.player_mut(0).mana_pool.add_mana(ManaColor::Green, 1, 0);
    assert_eq!(asked_at(&s, &reg, g, 1), vec![0], "the mana still pays for it");

    let d = add(&mut s, &reg, 0, dismember, Zone::Hand(0));
    s.player_mut(0).mana_pool.add_mana(ManaColor::Black, 1, 0);
    assert_eq!(asked_at(&s, &reg, d, 4), vec![2, 4]);
    assert_eq!(asked_at(&s, &reg, d, 3), vec![2], "one symbol's life, not both");
}

/// The most life `cost` can ask for in Phyrexian symbols.
fn phyrexian_life(cost: &ManaCost) -> i32 {
    2 * cost.components.iter().filter(|c| matches!(c,
        ManaCostComponent::PhyrexianColored(_) | ManaCostComponent::PhyrexianHybrid(..))).count() as i32
}

/// Every registered card that can ask for life, in hand, on the battlefield
/// and in the graveyard, at each life total from 0 to the most it asks for:
/// no offered action asks for more life than its player has. A player can
/// act at 0 life (Platinum Angel), and there a cost of 1 is too much.
#[test]
fn no_card_offers_a_life_payment_its_player_cannot_make() {
    let reg = arcana_cards::build_catalog();
    let bears = reg.card_id_by_name("Grizzly Bears").unwrap();
    let (mut cards, mut offered, mut wrong) = (0, 0, Vec::new());
    for (card, def) in reg.iter() {
        let other_face = def.alternate_face.clone().map(|mut f| f.face_mut().characteristics.clone());
        let casts = [Some(&def.base_characteristics), other_face.as_ref()].into_iter().flatten()
            .filter_map(|c| c.mana_cost.as_ref()).map(phyrexian_life);
        let activations = def.activated_abilities.iter()
            .map(|a| a.cost.life as i32 + phyrexian_life(&a.cost.mana_cost));
        let most = casts.chain(activations).max().unwrap_or(0);
        if most == 0 { continue; }
        cards += 1;
        let mut s = table();
        for p in 0..2 {
            add(&mut s, &reg, p, bears, Zone::Battlefield);
            add(&mut s, &reg, p, bears, Zone::Graveyard(p));
        }
        for c in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green] {
            s.player_mut(0).mana_pool.add_mana(c, 1, 0);
        }
        s.player_mut(0).mana_pool.add_mana(ManaColor::Colorless, 6, 0);
        let copies: Vec<ObjectId> = [Zone::Hand(0), Zone::Battlefield, Zone::Graveyard(0)].into_iter()
            .map(|z| add(&mut s, &reg, 0, card, z)).collect();
        let mut seen = false;
        for life in 0..=most {
            for &id in &copies {
                let asked = asked_at(&s, &reg, id, life);
                seen |= asked.iter().any(|&n| n > 0);
                if let Some(n) = asked.into_iter().find(|&n| n > life) {
                    wrong.push(format!("{}: {n} life asked of a player with {life}",
                        reg.interner().resolve(def.name).unwrap_or("?")));
                }
            }
        }
        offered += seen as u32;
    }
    assert!(cards > 100 && offered * 10 > cards * 7, "{offered} of {cards} cards offered a life payment");
    assert!(wrong.is_empty(), "{} payments too large:\n{}", wrong.len(), wrong.join("\n"));
}
