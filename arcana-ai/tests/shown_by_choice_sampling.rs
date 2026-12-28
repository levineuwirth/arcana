// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! What a player's pending choice is showing them is in every world sampled
//! for that player (roadmap A1.5gu). A scry, a surveil, a dig, a library
//! search, a pick from a revealed hand and an explore each ask about cards
//! of a hidden zone that the player is looking at; a search scored on
//! worlds that hold other cards under those ids answers a question about a
//! different game.
use arcana_ai::information_set::{determinize, project, sample_world};
use arcana_core::actions::{Action, ChoiceContext, ChoiceFollowUp, ChoiceKind, ChoiceResponse};
use arcana_core::effects::{DigDest, DigRest};
use arcana_core::engine::step;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, ManaColor, PlayerId};
use arcana_core::zones::Zone;

fn card(r: &CardRegistry, name: &str) -> CardId {
    r.card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"))
}

fn add(s: &mut GameState, r: &CardRegistry, p: PlayerId, c: CardId, zone: Zone) -> ObjectId {
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, p, zone, c,
        r.get(c).unwrap().initial_characteristics().clone()));
    if let Zone::Library(owner) = zone {
        s.player_mut(owner).library_top_to_bottom.insert(0, id);
    }
    id
}

/// Opt resolves and its controller is asked what to do with the top
/// card of their library, which they are looking at (CR 701.22a). A world
/// sampled for that player has to hold that card where it is: the choice
/// names it, and the search scores the answers on the worlds. The projection
/// hides it with the rest of the library, so each world puts some other
/// card of the deck under the id the choice names.
#[test]
fn a_sampled_world_keeps_the_card_a_scry_is_showing_its_player() {
    let r = arcana_cards::build_catalog();
    let (mountain, bears, opt) = (card(&r, "Mountain"), card(&r, "Grizzly Bears"), card(&r, "Opt"));

    let mut s = GameState::new(2, 0);
    s.turn.active_player = 0;
    s.turn.turn_number = 2;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for p in [0, 1] {
        for _ in 0..10 { add(&mut s, &r, p, mountain, Zone::Library(p)); }
    }
    let top = add(&mut s, &r, 0, bears, Zone::Library(0));
    assert_eq!(s.player(0).library_top_to_bottom[0], top, "the Bears is the top card");
    let spell = add(&mut s, &r, 0, opt, Zone::Hand(0));
    s.player_mut(0).mana_pool.add_mana(ManaColor::Blue, 1, 0);

    let cast = legal_actions(&s, &r).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell))
        .expect("Opt is castable");
    let mut s = step(s, cast, &r).0;
    let scrying = |s: &GameState| legal_actions(s, &r).iter().any(|a| matches!(a,
        Action::SubmitResolutionChoice { response: ChoiceResponse::OrderCards { .. }, .. }));
    for _ in 0..4 {
        if scrying(&s) { break; }
        s = step(s, Action::PassPriority, &r).0;
    }
    assert!(scrying(&s), "Opt's scry is pending");
    let naming_top = legal_actions(&s, &r).iter().any(|a| matches!(a,
        Action::SubmitResolutionChoice { response: ChoiceResponse::OrderCards { placements }, .. }
            if placements.iter().any(|(id, _)| *id == top)));
    assert!(naming_top, "the answers name the top card");
    assert_eq!(s.objects.get(top).unwrap().card_id, bears);

    let decks = vec![
        [vec![mountain; 10], vec![bears, opt]].concat(),
        vec![mountain; 10],
    ];
    let seen = project(&s, 0);
    let worlds = 40;
    let kept = (0..worlds).filter(|&i| {
        let w = sample_world(&seen, &decks, &r, i, i);
        w.objects.get(top).is_some_and(|o| o.card_id == bears)
            && w.player(0).library_top_to_bottom.first() == Some(&top)
    }).count();
    assert_eq!(kept, worlds as usize,
        "the card being looked at is the top card of the library in every sampled world");
    assert!(!seen.is_anonymous(top), "the projection shows the scrying player the card");
}

/// A search names the cards it may find by id. In a world sampled for the
/// searcher, each of those ids has to hold the card the searcher sees
/// there: a land search answered on a world that holds a creature under the
/// id it picks puts the creature onto the battlefield. Both samplers, the
/// one sampled-state search uses and the one PIMC uses.
#[test]
fn a_sampled_world_keeps_the_cards_a_search_names() {
    let r = arcana_cards::build_catalog();
    let (mountain, forest, bears) = (card(&r, "Mountain"), card(&r, "Forest"), card(&r, "Grizzly Bears"));
    let mut s = GameState::new(2, 0);
    for p in [0, 1] {
        for _ in 0..12 { add(&mut s, &r, p, bears, Zone::Library(p)); }
    }
    let lands = [add(&mut s, &r, 0, forest, Zone::Library(0)), add(&mut s, &r, 0, mountain, Zone::Library(0))];
    s.push_pending_choice(0, ChoiceContext::ResolvingStack(NULL_OBJECT_ID),
        ChoiceKind::PickCards { candidates: lands.to_vec(), min: 0, max: 1 });
    s.pending_choice_follow_up = Some(ChoiceFollowUp::MoveToZone {
        destination: Zone::Hand(0), reveal: false, shuffle_library_owner: Some(0),
    });

    let decks = vec![[vec![bears; 12], vec![forest, mountain]].concat(), vec![bears; 12]];
    let seen = project(&s, 0);
    let holds = |w: &GameState| w.objects.get(lands[0]).is_some_and(|o| o.card_id == forest)
        && w.objects.get(lands[1]).is_some_and(|o| o.card_id == mountain);
    for i in 0..40 {
        assert!(holds(&sample_world(&seen, &decks, &r, i, i)), "sampled-state world {i}");
        assert!(holds(&determinize(&seen, &decks, &r, i)), "PIMC world {i}");
    }
    // The other player's worlds know nothing of it: over forty of them the
    // Forest's id holds something else at least once.
    let other = project(&s, 1);
    assert!((0..40).any(|i| !holds(&sample_world(&other, &decks, &r, i, i))),
        "the opponent is not shown the library");
}

/// A library being searched is shuffled when the search ends, so where its
/// cards lie now is no part of what the searcher knows, and a sampled world
/// may not depend on it. PIMC and ISMCTS build their worlds with the game's
/// own engine seed: a world that kept the library's order, with the cards
/// the search names in their places, would shuffle them to where the game
/// itself is about to put them, in every sample. Two games that differ only
/// in the order of the searched library give the same worlds.
#[test]
fn a_sampled_world_does_not_depend_on_the_order_of_a_library_being_searched() {
    let r = arcana_cards::build_catalog();
    let (mountain, forest, bears) = (card(&r, "Mountain"), card(&r, "Forest"), card(&r, "Grizzly Bears"));
    let mut s = GameState::new(2, 7);
    for p in [0, 1] {
        for _ in 0..12 { add(&mut s, &r, p, bears, Zone::Library(p)); }
    }
    let lands = [add(&mut s, &r, 0, forest, Zone::Library(0)), add(&mut s, &r, 0, mountain, Zone::Library(0)),
        add(&mut s, &r, 0, forest, Zone::Library(0))];
    s.push_pending_choice(0, ChoiceContext::ResolvingStack(NULL_OBJECT_ID),
        ChoiceKind::PickCards { candidates: lands.to_vec(), min: 0, max: 1 });
    s.pending_choice_follow_up = Some(ChoiceFollowUp::MoveToZone {
        destination: Zone::Hand(0), reveal: false, shuffle_library_owner: Some(0),
    });
    // The same game with the searched library in the opposite order: the
    // lands at the bottom and not at the top.
    let mut other = s.clone();
    other.player_mut(0).library_top_to_bottom.reverse();
    assert_ne!(s.player(0).library_top_to_bottom, other.player(0).library_top_to_bottom);

    let decks = vec![[vec![bears; 12], vec![forest, mountain, forest]].concat(), vec![bears; 12]];
    let layout = |w: &GameState| -> Vec<(ObjectId, CardId)> {
        w.player(0).library_top_to_bottom.iter().map(|&id| (id, w.objects.get(id).unwrap().card_id)).collect()
    };
    let (a, b) = (project(&s, 0), project(&other, 0));
    for i in 0..20 {
        assert_eq!(layout(&determinize(&a, &decks, &r, i)), layout(&determinize(&b, &decks, &r, i)),
            "PIMC world {i}");
        assert_eq!(layout(&sample_world(&a, &decks, &r, i, i)), layout(&sample_world(&b, &decks, &r, i, i)),
            "sampled-state world {i}");
    }
    // A pick that shuffles nothing leaves the library in its order.
    s.pending_choice_follow_up = None;
    assert_eq!(project(&s, 0).state.player(0).library_top_to_bottom, s.player(0).library_top_to_bottom);
}

/// The other choices that show their player hidden cards, each on both
/// samplers: a look at the top three of which one may be taken (all three
/// are seen), a pick from a hand its owner revealed, a look at the top of the
/// other player's library, and an explore's card, which its player may put
/// into the graveyard.
#[test]
fn a_sampled_world_keeps_what_a_dig_a_revealed_hand_and_an_explore_show() {
    let r = arcana_cards::build_catalog();
    let (mountain, forest, bears, opt) =
        (card(&r, "Mountain"), card(&r, "Forest"), card(&r, "Grizzly Bears"), card(&r, "Opt"));
    // Each player: twelve Bears in the library; player 0 with three other
    // cards on top of them, player 1 with three in hand.
    let board = || {
        let mut s = GameState::new(2, 0);
        for p in [0, 1] {
            for _ in 0..12 { add(&mut s, &r, p, bears, Zone::Library(p)); }
        }
        let top = [mountain, forest, opt].map(|c| (add(&mut s, &r, 0, c, Zone::Library(0)), c));
        let hand = [mountain, forest, opt].map(|c| (add(&mut s, &r, 1, c, Zone::Hand(1)), c));
        (s, top, hand)
    };
    let decks = vec![[vec![bears; 12], vec![mountain, forest, opt]].concat(); 2];
    let ctx = || ChoiceContext::ResolvingStack(NULL_OBJECT_ID);
    let kept = |s: &GameState, shown: &[(ObjectId, CardId)], what: &str| {
        let seen = project(s, 0);
        for &(id, _) in shown {
            assert!(!seen.is_anonymous(id), "{what}: shown to the player choosing");
            assert!(project(s, 1).is_anonymous(id) || matches!(s.objects.get(id).unwrap().zone, Zone::Hand(1)),
                "{what}: not shown to the other player");
        }
        let holds = |w: &GameState| shown.iter().all(|&(id, c)| w.objects.get(id).is_some_and(|o| o.card_id == c));
        for i in 0..40 {
            assert!(holds(&sample_world(&seen, &decks, &r, i, i)), "{what}: sampled-state world {i}");
            assert!(holds(&determinize(&seen, &decks, &r, i)), "{what}: PIMC world {i}");
        }
    };

    // A dig: the one card that may be taken is the candidate, and the two
    // others looked at are seen with it, where they lie.
    let (mut s, top, _) = board();
    s.push_pending_choice(0, ctx(), ChoiceKind::PickCards { candidates: vec![top[2].0], min: 0, max: 1 });
    s.pending_choice_follow_up = Some(ChoiceFollowUp::DigTopFinish {
        player: 0, looked_at: top.iter().map(|t| t.0).collect(), dest: DigDest::Hand, rest: DigRest::BottomRandom,
    });
    kept(&s, &top, "dig");
    let order = s.player(0).library_top_to_bottom.clone();
    assert_eq!(project(&s, 0).state.player(0).library_top_to_bottom, order, "a dig's library keeps its order");

    // Player 1 revealed their hand and player 0 picks the card to discard.
    let (mut s, _, hand) = board();
    s.push_pending_choice(0, ctx(), ChoiceKind::PickCards {
        candidates: hand.iter().map(|h| h.0).collect(), min: 1, max: 1 });
    s.pending_choice_follow_up = Some(ChoiceFollowUp::Discard { player: 1 });
    kept(&s, &hand, "revealed hand");

    // Player 1's three cards are on their library instead, and player 0 looks
    // at the top two, to exile one.
    let (mut s, _, hand) = board();
    for (id, _) in hand { s.objects.remove(id); }
    let [third, second, first] = [mountain, forest, opt].map(|c| (add(&mut s, &r, 1, c, Zone::Library(1)), c));
    let theirs = [first, second];
    s.push_pending_choice(0, ctx(), ChoiceKind::PickCards {
        candidates: theirs.map(|(id, _)| id).to_vec(), min: 1, max: 1 });
    s.pending_choice_follow_up = Some(ChoiceFollowUp::MoveToZone {
        destination: Zone::Exile, reveal: false, shuffle_library_owner: None,
    });
    kept(&s, &theirs, "look at the other library");
    let seen = project(&s, 0);
    assert!(seen.is_anonymous(third.0), "the third card is not shown");
    assert_eq!(seen.state.player(1).library_top_to_bottom, s.player(1).library_top_to_bottom, "it keeps its order");

    // An explore turned up a card that is not a land.
    let (mut s, top, _) = board();
    let card_on_top = (s.player(0).library_top_to_bottom[0], opt);
    assert_eq!(card_on_top.0, top[2].0);
    s.push_pending_choice(0, ctx(), ChoiceKind::YesNo { prompt: 0 });
    s.pending_choice_follow_up = Some(ChoiceFollowUp::ExploreMayMill { card: card_on_top.0, player: 0 });
    kept(&s, &[card_on_top], "explore");
}
