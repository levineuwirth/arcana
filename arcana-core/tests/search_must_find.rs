// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5jz: a search of a library for "a card" finds one (CR 701.23d). Only
//! a search for a stated quality may fail to find (CR 701.23b).
//!
//! Before, every search asked for at most one card and at least none, so
//! Demonic Tutor could be cast for nothing.

use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse};
use arcana_core::engine::step;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::GameObject;
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, ManaColor, PlayerId};
use arcana_core::zones::Zone;
use arcana_core::{EngineYield, ObjectId};

struct Cards {
    reg: CardRegistry,
    tutor: CardId,
    entomb: CardId,
    demon: CardId,
    growth: CardId,
    sidisi: CardId,
    courier: CardId,
    bears: CardId,
    forest: CardId,
}

fn cards() -> Cards {
    let mut reg = CardRegistry::new();
    Cards {
        // "Search your library for a card, put that card into your hand."
        tutor: arcana_cards::cmm::demonic_tutor::register(&mut reg),
        // "Search your library for a card, put that card into your graveyard."
        entomb: arcana_cards::dmr::entomb::register(&mut reg),
        // "When this creature enters, search your library for a card."
        demon: arcana_cards::fdn::rune_scarred_demon::register(&mut reg),
        // "Search your library for a basic land card."
        growth: arcana_cards::tdc::rampant_growth::register(&mut reg),
        // "you may search your library for a card".
        sidisi: arcana_cards::dtk::sidisi_undead_vizier::register(&mut reg),
        // "search your library for a Food card": a quality its file leaves out.
        courier: arcana_cards::tmt::courier_of_comestibles::register(&mut reg),
        bears: arcana_cards::lea::grizzly_bears::register(&mut reg),
        forest: arcana_cards::lea::forest::register(&mut reg),
        reg,
    }
}

fn add(s: &mut GameState, c: &Cards, owner: PlayerId, card: CardId, zone: Zone) -> ObjectId {
    let id = s.allocate_object_id();
    let chars = c.reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

/// Player 0's main phase with mana for anything here, and a library of
/// one Grizzly Bears and one Forest.
fn table(c: &Cards) -> GameState {
    let mut s = GameState::new(2, 0);
    s.turn.active_player = 0;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Black, 7, 0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Green, 2, 0);
    add(&mut s, c, 0, c.bears, Zone::Library(0));
    add(&mut s, c, 0, c.forest, Zone::Library(0));
    s
}

/// What the engine asks after `card` is cast from hand and both players
/// have passed until a choice is pending or the stack is empty.
fn cast(mut s: GameState, c: &Cards, card: CardId) -> (GameState, EngineYield) {
    let spell = add(&mut s, c, 0, card, Zone::Hand(0));
    let cast = legal_actions(&s, &c.reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell))
        .expect("the spell is castable");
    let (mut s, mut y) = step(s, cast, &c.reg);
    for _ in 0..20 {
        if s.pending_choice.is_some() || s.stack_is_empty() { return (s, y); }
        (s, y) = step(s, Action::PassPriority, &c.reg);
    }
    panic!("nothing was asked and the stack did not empty");
}

/// The numbers of cards the pending pick may be answered with.
fn pick_sizes(y: &EngineYield) -> Vec<usize> {
    let EngineYield::PendingDecision { legal_actions, .. } = y else { return Vec::new() };
    let mut out: Vec<usize> = legal_actions.iter().filter_map(|a| match a {
        Action::SubmitResolutionChoice { response: ChoiceResponse::PickCards { picked }, .. } => Some(picked.len()),
        _ => None,
    }).collect();
    out.sort();
    out.dedup();
    out
}

fn bounds(s: &GameState) -> Option<(u32, u32)> {
    match s.pending_choice.as_ref().map(|pc| &pc.kind) {
        Some(ChoiceKind::PickCards { min, max, .. }) => Some((*min, *max)),
        _ => None,
    }
}

fn answer(s: GameState, y: &EngineYield, c: &Cards, pick: impl Fn(&Action) -> bool) -> (GameState, EngineYield) {
    let EngineYield::PendingDecision { legal_actions, .. } = y else { panic!("a decision") };
    let a = legal_actions.iter().find(|a| pick(a)).cloned().expect("that answer is offered");
    step(s, a, &c.reg)
}

fn count(s: &GameState, card: CardId, zone: Zone) -> usize {
    s.objects.objects_in_zone(zone).filter(|o| o.card_id == card).count()
}

/// Demonic Tutor: exactly one card is found. Finding none is not offered.
#[test]
fn a_search_for_a_card_must_find_one() {
    let c = cards();
    let (s, y) = cast(table(&c), &c, c.tutor);
    assert_eq!(bounds(&s), Some((1, 1)), "one card, no fewer");
    assert_eq!(pick_sizes(&y), vec![1], "an empty answer is not offered");
    let (s, _) = answer(s, &y, &c, |a| matches!(a, Action::SubmitResolutionChoice { .. }));
    assert_eq!(s.zone_count(Zone::Hand(0)), 1, "the card found is in hand");
    assert_eq!(s.zone_count(Zone::Library(0)), 1);
}

/// The same for a card put into the graveyard (Entomb) and for a search
/// made by a triggered ability (Rune-Scarred Demon).
#[test]
fn the_rule_holds_for_entomb_and_for_a_trigger() {
    for card in ["entomb", "demon"] {
        let c = cards();
        let (s, y) = cast(table(&c), &c, if card == "entomb" { c.entomb } else { c.demon });
        assert_eq!(bounds(&s), Some((1, 1)), "{card}");
        assert_eq!(pick_sizes(&y), vec![1], "{card}");
    }
}

/// "As many as possible": with an empty library nothing is asked and the
/// spell still resolves (CR 701.23d).
#[test]
fn an_empty_library_finds_nothing() {
    let c = cards();
    let mut s = table(&c);
    let cards_in_library: Vec<ObjectId> = s.objects.objects_in_zone(Zone::Library(0)).map(|o| o.id).collect();
    for id in cards_in_library { s.objects.remove(id); }
    s.player_mut(0).library_top_to_bottom.clear();
    let (s, _) = cast(s, &c, c.tutor);
    assert!(s.pending_choice.is_none());
    assert!(s.stack_is_empty());
    assert_eq!(count(&s, c.tutor, Zone::Graveyard(0)), 1, "Demonic Tutor resolved");
}

/// Rampant Growth searches for a basic land card: a stated quality, so
/// its controller may fail to find though a Forest is there (CR 701.23b).
#[test]
fn a_search_for_a_stated_quality_may_fail_to_find() {
    let c = cards();
    let (s, y) = cast(table(&c), &c, c.growth);
    assert_eq!(bounds(&s), Some((0, 1)));
    assert_eq!(pick_sizes(&y), vec![0, 1]);
    let (s, _) = answer(s, &y, &c, |a| matches!(a,
        Action::SubmitResolutionChoice { response: ChoiceResponse::PickCards { picked }, .. } if picked.is_empty()));
    assert_eq!(count(&s, c.forest, Zone::Library(0)), 1, "the Forest stays in the library");
}

/// Sidisi, Undead Vizier: "you may search your library for a card". The
/// choice is whether to search; a search that is made finds a card.
#[test]
fn an_optional_search_is_asked_first_and_then_must_find() {
    for search in [true, false] {
        let c = cards();
        let (s, y) = cast(table(&c), &c, c.sidisi);
        // The file sacrifices a creature first (its exploit, always made):
        // Sidisi is the only one.
        assert_eq!(bounds(&s), Some((1, 1)), "the sacrifice");
        let (s, y) = answer(s, &y, &c, |a| matches!(a, Action::SubmitResolutionChoice { .. }));
        assert_eq!(s.zone_count(Zone::Library(0)), 2, "nothing has been searched for yet");
        assert!(matches!(s.pending_choice.as_ref().map(|pc| &pc.kind), Some(ChoiceKind::YesNo { .. })),
            "the search is offered, got {:?}", s.pending_choice.as_ref().map(|pc| &pc.kind));
        let (s, y) = answer(s, &y, &c, |a| matches!(a,
            Action::SubmitResolutionChoice { response: ChoiceResponse::YesNo { answer }, .. } if *answer == search));
        if search {
            assert_eq!(bounds(&s), Some((1, 1)));
            assert_eq!(pick_sizes(&y), vec![1]);
        } else {
            assert!(bounds(&s).is_none(), "no search was made");
            assert_eq!(s.zone_count(Zone::Library(0)), 2);
        }
    }
}

/// Courier of Comestibles searches for a Food card, a quality its file
/// does not write. The search is still one for a stated quality, so it may
/// fail to find.
#[test]
fn a_search_whose_quality_the_file_leaves_out_may_still_fail_to_find() {
    let c = cards();
    let (s, y) = cast(table(&c), &c, c.courier);
    assert_eq!(bounds(&s), Some((0, 1)));
    assert_eq!(pick_sizes(&y), vec![0, 1]);
}
