// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5jz: a search of a library for "a card" finds one (CR 701.23d). Only
//! a search for a stated quality may fail to find (CR 701.23b).
//!
//! Before, every search asked for at most one card and at least none, so
//! Demonic Tutor could be cast for nothing.

use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse};
use arcana_core::effects::{Effect, SearchFor, SearchTo};
use arcana_core::engine::step;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::GameObject;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::targets::ObjectFilter;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, ColorSet, ManaColor, PlayerId, TypeLine};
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
    vegetation: CardId,
    they_search: CardId,
    up_to_two: CardId,
    onto_battlefield: CardId,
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
        // "Search your library for up to two basic land cards."
        vegetation: arcana_cards::dsc::explosive_vegetation::register(&mut reg),
        they_search: test_sorcery(&mut reg, "Test They Search", |_, _, _| vec![Effect::Search {
            player: 1,
            zone: Zone::Library(1),
            filter: ObjectFilter::new(),
            destination: Zone::Library(1),
            reveal: false,
        }]),
        up_to_two: test_sorcery(&mut reg, "Test Up To Two", |_, entry, _| vec![Effect::SearchLibrary {
            player: entry.controller,
            find: vec![SearchFor::up_to(2, ObjectFilter::new(), SearchTo::Hand { reveal: false })],
            different_names: false,
        }]),
        onto_battlefield: test_sorcery(&mut reg, "Test Onto Battlefield", |_, entry, _| vec![
            Effect::TutorToBattlefield { player: entry.controller, filter: ObjectFilter::new(), tapped: false },
        ]),
        bears: arcana_cards::lea::grizzly_bears::register(&mut reg),
        forest: arcana_cards::lea::forest::register(&mut reg),
        reg,
    }
}

/// A {B} sorcery for this file only, for a search no registered card has:
/// "up to two cards" of no stated quality, and "a card" put onto the
/// battlefield.
fn test_sorcery(
    reg: &mut CardRegistry,
    name: &str,
    effect: fn(&GameState, &StackEntry, &CardRegistry) -> Vec<Effect>,
) -> CardId {
    let name = reg.interner_mut().intern(name);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
        text: "A search.".into(),
        target_requirements: vec![],
        modal: None,
        effect,
    }))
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

fn empty_library(s: &mut GameState, p: PlayerId) {
    let cards: Vec<ObjectId> = s.objects.objects_in_zone(Zone::Library(p)).map(|o| o.id).collect();
    for id in cards { s.objects.remove(id); }
    s.player_mut(p).library_top_to_bottom.clear();
}

fn pick_none(a: &Action) -> bool {
    matches!(a, Action::SubmitResolutionChoice { response: ChoiceResponse::PickCards { picked }, .. } if picked.is_empty())
}

/// "Up to two basic land cards" (Explosive Vegetation): each pick may be
/// left empty, and a search that finds none still ends and shuffles.
#[test]
fn a_search_for_up_to_two_of_a_quality_may_find_none() {
    let c = cards();
    let mut s = table(&c);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Green, 2, 0);
    let (s, y) = cast(s, &c, c.vegetation);
    assert_eq!(bounds(&s), Some((0, 1)), "the first of up to two");
    assert_eq!(pick_sizes(&y), vec![0, 1]);
    let (s, _) = answer(s, &y, &c, pick_none);
    assert!(s.pending_choice.is_none(), "no second pick after none was found");
    assert!(s.stack_is_empty());
    assert_eq!(count(&s, c.forest, Zone::Library(0)), 1, "the Forest stays in the library");
    assert_eq!(count(&s, c.vegetation, Zone::Graveyard(0)), 1, "the spell resolved");
}

/// "Up to two cards" with no quality at all is still "up to": the number
/// found is the player's to choose, none included (CR 701.23d speaks of a
/// search for a quantity, and "up to two" is not one quantity). The rule
/// of this file does not reach `Effect::SearchLibrary`.
#[test]
fn a_search_for_up_to_two_cards_of_no_quality_may_find_none() {
    for take in [0usize, 1, 2] {
        let c = cards();
        let (mut s, mut y) = cast(table(&c), &c, c.up_to_two);
        let mut asked = 0;
        while s.pending_choice.is_some() {
            assert_eq!(bounds(&s), Some((0, 1)), "pick {asked} of take {take}");
            assert!(pick_sizes(&y).contains(&0), "finding none is offered at pick {asked}");
            let stop = asked == take;
            (s, y) = answer(s, &y, &c, |a| if stop { pick_none(a) }
                else { matches!(a, Action::SubmitResolutionChoice { .. }) && !pick_none(a) });
            asked += 1;
            assert!(asked <= 3, "the search ends");
        }
        assert!(s.stack_is_empty());
        assert_eq!(s.zone_count(Zone::Hand(0)), take, "take {take}");
        assert_eq!(s.zone_count(Zone::Library(0)), 2 - take);
    }
}

/// A search that must find, made of an empty library, asks nothing and
/// the spell or ability goes on to resolve: into the hand, into the
/// graveyard, onto the battlefield, and by a trigger.
#[test]
fn a_required_search_of_an_empty_library_asks_nothing() {
    for name in ["tutor", "entomb", "onto_battlefield", "demon"] {
        let c = cards();
        let card = match name {
            "tutor" => c.tutor, "entomb" => c.entomb, "onto_battlefield" => c.onto_battlefield, _ => c.demon,
        };
        let mut s = table(&c);
        empty_library(&mut s, 0);
        let (s, y) = cast(s, &c, card);
        assert!(s.pending_choice.is_none(), "{name}: nothing is asked");
        assert!(s.stack_is_empty(), "{name}: the stack empties");
        assert!(s.result.is_none(), "{name}: the game goes on");
        assert!(matches!(y, EngineYield::PendingDecision { .. }), "{name}: a player has priority");
        let (zone, n) = if name == "demon" { (Zone::Battlefield, 1) } else { (Zone::Graveyard(0), 1) };
        assert_eq!(count(&s, card, zone), n, "{name} resolved");
    }
}

/// The same when the last card is found by the first of two searches in
/// one resolution, and when a required search has exactly one card to
/// find: it is found, with no way round it and nothing left pending.
#[test]
fn a_required_search_of_one_card_finds_it_and_ends() {
    for name in ["tutor", "onto_battlefield"] {
        let c = cards();
        let mut s = table(&c);
        empty_library(&mut s, 0);
        add(&mut s, &c, 0, c.bears, Zone::Library(0));
        let (s, y) = cast(s, &c, if name == "tutor" { c.tutor } else { c.onto_battlefield });
        assert_eq!(bounds(&s), Some((1, 1)), "{name}");
        assert_eq!(pick_sizes(&y), vec![1], "{name}");
        let (s, _) = answer(s, &y, &c, |a| matches!(a, Action::SubmitResolutionChoice { .. }));
        assert!(s.pending_choice.is_none() && s.stack_is_empty(), "{name}");
        assert_eq!(s.zone_count(Zone::Library(0)), 0, "{name}");
        let to = if name == "tutor" { Zone::Hand(0) } else { Zone::Battlefield };
        assert_eq!(count(&s, c.bears, to), 1, "{name}");
    }
}

/// Another player's required search of their own empty library (the
/// effect of Varragoth's boast, with the player fixed): the spell
/// resolves and asks no one. With a card there, that player must take it.
#[test]
fn a_required_search_by_another_player_asks_only_when_a_card_is_there() {
    for stocked in [false, true] {
        let c = cards();
        let mut s = table(&c);
        if stocked { add(&mut s, &c, 1, c.bears, Zone::Library(1)); }
        let (s, y) = cast(s, &c, c.they_search);
        if stocked {
            assert_eq!(bounds(&s), Some((1, 1)));
            assert_eq!(pick_sizes(&y), vec![1]);
            assert_eq!(s.pending_choice.as_ref().map(|pc| pc.choosing_player), Some(1), "the searching player picks");
        } else {
            assert!(s.pending_choice.is_none(), "nothing is asked");
            assert!(s.stack_is_empty());
            assert!(matches!(y, EngineYield::PendingDecision { .. }));
        }
    }
}
