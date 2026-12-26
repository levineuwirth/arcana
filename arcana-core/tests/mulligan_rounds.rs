// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Mulligans go in rounds (CR 103.5): everyone still choosing declares, in
//! turn order; those who declared a mulligan then take it together; and the
//! next round asks only them. The first mulligan is free with three or more
//! players (CR 103.5c).

use arcana_core::actions::{Action, DecisionContext};
use arcana_core::engine::{new_game, new_game_first_player, new_game_with_format, step, EngineYield};
use arcana_core::events::{GameEvent, LoseReason};
use arcana_core::format::{FormatConfig, MulliganRule};
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::turn::Step;
use arcana_core::types::{CardId, PlayerId, TypeLine};
use arcana_core::zones::Zone;

use Action::{MulliganAgain as Again, MulliganKeep as Keep};

/// `n` lands, no two of the same name.
fn cards(reg: &mut CardRegistry, n: usize) -> Vec<CardId> {
    (0..n).map(|i| {
        let name = reg.interner_mut().intern(&format!("Land {i}"));
        reg.register(CardDefinition::new(name, Characteristics {
            name, types: TypeLine::LAND.into(), ..Default::default()
        }))
    }).collect()
}

struct Table { reg: CardRegistry, state: GameState, yld: EngineYield }

impl Table {
    fn new(sizes: &[usize]) -> Self { Self::seeded(sizes, 7) }
    fn seeded(sizes: &[usize], seed: u64) -> Self {
        let mut reg = CardRegistry::new();
        let all = cards(&mut reg, *sizes.iter().max().unwrap());
        let decks = sizes.iter().map(|&n| all[..n].to_vec()).collect();
        let (state, yld) = new_game(decks, &reg, seed);
        Table { reg, state, yld }
    }
    fn with_rule(players: usize, rule: MulliganRule) -> Self {
        let mut reg = CardRegistry::new();
        let deck = cards(&mut reg, 40);
        let format = FormatConfig { mulligan_rule: rule, ..FormatConfig::standard_2026() };
        let (state, yld) = new_game_with_format(vec![deck; players], format, &reg, 7);
        Table { reg, state, yld }
    }
    /// Who is asked, and what.
    fn asked(&self) -> (PlayerId, Asked) {
        let EngineYield::PendingDecision { player, context, .. } = &self.yld else {
            panic!("the game ended")
        };
        (*player, match context {
            DecisionContext::Mulligan => Asked::Declare,
            DecisionContext::BottomCards { count } => Asked::Bottom(*count),
            _ => Asked::Other,
        })
    }
    fn offered(&self) -> Vec<Action> {
        let EngineYield::PendingDecision { legal_actions, .. } = &self.yld else { panic!("the game ended") };
        legal_actions.clone()
    }
    /// `player` is asked, and answers `action`.
    fn does(&mut self, player: PlayerId, action: Action) {
        assert_eq!(self.asked().0, player, "whose decision it is, before {action:?}");
        assert!(self.offered().contains(&action), "{action:?} is offered to player {player}");
        let (state, yld) = step(self.state.clone(), action, &self.reg);
        (self.state, self.yld) = (state, yld);
    }
    /// `player` is asked for cards for the bottom, and puts `n` there.
    fn bottoms(&mut self, player: PlayerId, n: usize) {
        assert_eq!(self.asked().0, player, "whose cards go to the bottom");
        let offer = self.offered();
        let [Action::BottomCards(ids)] = &offer[..] else { panic!("no cards are asked for: {offer:?}") };
        assert_eq!(ids.len(), n, "how many cards go to the bottom");
        self.does(player, Action::BottomCards(ids.clone()));
    }
    fn hand(&self, p: PlayerId) -> usize { self.state.objects.count_in_zone(Zone::Hand(p)) }
    fn hand_cards(&self, p: PlayerId) -> Vec<CardId> {
        let mut v: Vec<CardId> = self.state.objects.objects_in_zone(Zone::Hand(p)).map(|o| o.card_id).collect();
        v.sort_unstable();
        v
    }
    /// The card names in `p`'s library, top first.
    fn library_cards(&self, p: PlayerId) -> Vec<CardId> {
        self.state.player(p).library_top_to_bottom.iter()
            .map(|&id| self.state.objects.get(id).unwrap().card_id).collect()
    }
    fn may_mulligan(&self) -> bool { self.offered().contains(&Again) }
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Asked { Declare, Bottom(u32), Other }

#[test]
fn nobody_redraws_before_the_last_declaration() {
    let mut t = Table::new(&[40, 40]);
    let (mine, theirs) = (t.hand_cards(0), t.hand_cards(1));
    let log = t.state.event_log.len();
    t.does(0, Again);
    assert_eq!((t.hand_cards(0), t.hand_cards(1)), (mine.clone(), theirs), "a declaration moves no card");
    assert_eq!(t.state.event_log.len(), log);
    assert_eq!(t.state.player(0).mulligans_taken, 0, "it is not taken yet");
    assert!(t.state.player(0).mulligan_declared, "and the next player can see it was declared");
    assert_eq!(t.asked(), (1, Asked::Declare));
    t.does(1, Keep);
    assert_ne!(t.hand_cards(0), mine, "the last declaration made, the first player has a new hand");
    assert_eq!((t.hand(0), t.state.player(0).mulligans_taken), (7, 1));
    assert_eq!(t.asked(), (0, Asked::Bottom(1)));
}

#[test]
fn a_round_asks_everyone_then_redraws_then_bottoms_in_turn_order() {
    let mut t = Table::new(&[40, 40]);
    t.does(0, Again);
    let (before, log) = ([t.hand_cards(0), t.hand_cards(1)], t.state.event_log.len());
    t.does(1, Again);
    // Both new hands are drawn, the first player's first, before either puts
    // a card on the bottom.
    assert_ne!([t.hand_cards(0), t.hand_cards(1)], before);
    let drew: Vec<PlayerId> = t.state.event_log.iter().skip(log)
        .filter_map(|e| match e { GameEvent::DrawCard { player, .. } => Some(*player), _ => None }).collect();
    assert_eq!(drew, [[0; 7], [1; 7]].concat());
    t.bottoms(0, 1);
    t.bottoms(1, 1);
    // The next round starts with the first player again.
    assert_eq!(t.asked(), (0, Asked::Declare));
    t.does(0, Again);
    t.does(1, Keep);
    t.bottoms(0, 2);
    assert_eq!((t.hand(0), t.hand(1)), (5, 6));
    // The player who kept is not asked again.
    t.does(0, Again);
    t.bottoms(0, 3);
    t.does(0, Keep);
    assert_eq!((t.hand(0), t.hand(1)), (4, 6));
    assert_eq!(t.state.turn.step, Step::Upkeep, "the game has begun");
}

#[test]
fn the_player_who_goes_first_declares_first() {
    let mut reg = CardRegistry::new();
    let deck = cards(&mut reg, 40);
    let (state, yld) = new_game_first_player(vec![deck.clone(), deck.clone(), deck], &reg, 7, 2);
    let mut t = Table { reg, state, yld };
    for p in [2, 0, 1] { t.does(p, Again); }
    for p in [2, 0] { t.does(p, Again); }
    t.does(1, Keep);
    t.bottoms(2, 1);
    t.bottoms(0, 1);
    assert_eq!(t.asked(), (2, Asked::Declare));
}

#[test]
fn with_three_players_the_first_mulligan_is_free() {
    let mut t = Table::new(&[40, 40, 40]);
    t.does(0, Again);
    t.does(1, Keep);
    let kept = t.hand_cards(1);
    t.does(2, Again);
    // Free for the bottom as well: nobody is asked for a card.
    assert_eq!(t.asked(), (0, Asked::Declare));
    assert_eq!((t.hand(0), t.hand(1), t.hand(2)), (7, 7, 7));
    // The second one costs one card, not two.
    t.does(0, Again);
    t.does(2, Keep);
    t.bottoms(0, 1);
    t.does(0, Keep);
    assert_eq!((t.hand(0), t.hand(1), t.hand(2)), (6, 7, 7));
    assert_eq!(t.hand_cards(1), kept, "a hand that was kept is not touched");
    assert_eq!(t.state.turn.step, Step::Upkeep);
}

/// Player 0 takes every mulligan offered, the others keep. Returns the hand
/// after each.
fn all_the_way_down(players: usize, sizes: usize) -> Vec<usize> {
    let mut t = Table::new(&vec![sizes; players]);
    let mut hands = Vec::new();
    t.does(0, Again);
    for p in 1..players as PlayerId { t.does(p, Keep); }
    loop {
        if let (0, Asked::Bottom(n)) = t.asked() { t.bottoms(0, n.min(t.hand(0) as u32) as usize); }
        hands.push(t.hand(0));
        assert_eq!(t.asked(), (0, Asked::Declare));
        if !t.may_mulligan() { break; }
        t.does(0, Again);
    }
    assert!(t.offered().contains(&Keep), "a hand of no cards can still be kept");
    t.does(0, Keep);
    assert_eq!(t.state.turn.step, Step::Upkeep);
    assert!(!t.state.player(0).has_lost, "no cards in hand is not a loss");
    hands
}

#[test]
fn with_two_players_the_seventh_mulligan_is_the_last() {
    assert_eq!(all_the_way_down(2, 40), [6, 5, 4, 3, 2, 1, 0]);
}

#[test]
fn with_three_players_the_eighth_mulligan_is_the_last() {
    assert_eq!(all_the_way_down(3, 40), [7, 6, 5, 4, 3, 2, 1, 0]);
}

#[test]
fn the_cards_put_on_the_bottom_are_the_ones_chosen_and_go_back_in_the_next_shuffle() {
    let mut t = Table::new(&[40, 40]);
    t.does(0, Again);
    t.does(1, Keep);
    t.bottoms(0, 1);
    t.does(0, Again);
    // Two cards, in the order the player gives.
    let hand = t.state.objects.ids_in_zone_sorted(Zone::Hand(0));
    let card = |id| t.state.objects.get(id).unwrap().card_id;
    let (x, y) = (hand[5], hand[2]);
    let (cx, cy) = (card(x), card(y));
    let (state, yld) = step(t.state.clone(), Action::BottomCards(vec![x, y]), &t.reg);
    (t.state, t.yld) = (state, yld);
    assert!(t.library_cards(0).ends_with(&[cx, cy]), "in that order, the last at the very bottom");
    assert_eq!(t.hand(0), 5);
    // The next mulligan shuffles them in with everything else.
    let mut moved = false;
    for seed in 0..20 {
        let mut t = Table::seeded(&[40, 40], seed);
        t.does(0, Again);
        t.does(1, Keep);
        t.bottoms(0, 1);
        let bottom = *t.library_cards(0).last().unwrap();
        t.does(0, Again);
        let (hand, library) = (t.hand_cards(0), t.library_cards(0));
        assert_eq!(hand.len() + library.len(), 40);
        moved |= hand.contains(&bottom) || *library.last().unwrap() != bottom;
    }
    assert!(moved, "the bottom card never moved in twenty shuffles");
}

#[test]
fn a_library_too_short_for_a_hand_loses_no_game_before_it_starts() {
    let lost = |t: &Table| t.state.event_log.iter()
        .any(|e| matches!(e, GameEvent::PlayerLoses { player: 0, reason: LoseReason::Decked }));
    // Five cards: the first hand already asks for two that are not there.
    let mut t = Table::new(&[5, 40]);
    let mut hands = vec![t.hand(0)];
    t.does(0, Again);
    t.does(1, Keep);
    loop {
        let (0, Asked::Bottom(n)) = t.asked() else { panic!("asked {:?}", t.asked()) };
        t.bottoms(0, n as usize);
        hands.push(t.hand(0));
        assert!(!lost(&t) && !t.state.player(0).has_lost, "nobody loses between mulligans");
        if !t.may_mulligan() { break; }
        t.does(0, Again);
    }
    assert_eq!(hands, [5, 4, 3, 2, 1, 0], "the limit is the cards in hand, not seven");
    // The game begins, and the first time a player would receive priority
    // the draws from an empty library lose it (CR 704.5b).
    let (state, yld) = step(t.state.clone(), Keep, &t.reg);
    assert!(matches!(yld, EngineYield::GameOver(_)));
    assert!(state.player(0).has_lost && !state.player(1).has_lost);
    t.state = state;
    assert!(lost(&t));
    // A deck of exactly seven draws its hand each time and has not lost when
    // the first turn begins.
    let mut t = Table::new(&[7, 40]);
    t.does(0, Again);
    t.does(1, Keep);
    t.bottoms(0, 1);
    t.does(0, Keep);
    assert_eq!(t.state.turn.step, Step::Upkeep);
    assert!(!t.state.player(0).has_lost);
}

#[test]
fn paris_and_vancouver_go_in_the_same_rounds_with_their_own_draws() {
    for rule in [MulliganRule::Paris, MulliganRule::Vancouver] {
        let mut t = Table::with_rule(2, rule);
        t.does(0, Again);
        assert_eq!(t.hand(0), 7, "{rule:?}: not before the other player has declared");
        t.does(1, Again);
        assert_eq!((t.hand(0), t.hand(1)), (6, 6));
        t.does(0, Again);
        t.does(1, Again);
        assert_eq!((t.hand(0), t.hand(1)), (5, 5));
        // With three players the first redraw is seven cards.
        let mut t = Table::with_rule(3, rule);
        for p in 0..3 { t.does(p, Again); }
        assert_eq!([t.hand(0), t.hand(1), t.hand(2)], [7, 7, 7]);
        t.does(0, Again);
        assert_eq!(t.asked(), (1, Asked::Declare));
    }
}
