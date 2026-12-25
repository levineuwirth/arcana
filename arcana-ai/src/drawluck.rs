// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! What the shuffle gave a game, apart from how it was played (roadmap A2.7).
//!
//! A result is one bit, and most of what moves it from game to game is which
//! cards came. The engine can price that. Where a player draws for the turn
//! the card is one of those left in the library, each as likely as it has
//! copies there, so the position can be valued with the card that came and
//! with each card that could have ([`score_step`]). The first less the
//! average of the second is the draw's luck: zero on average whatever the
//! valuation is worth, since the valuation of each card does not depend on
//! which one came. A game's result less its summed luck is then an estimate
//! of the same win rate with less noise in it. Poker bots are evaluated so
//! (AIVAT); here it is a probe of how much of the noise a cheap valuation
//! removes ([`summarize`]).
//!
//! The valuation ([`position_value`]) is the playout the search scores with
//! ([`crate::search::play_out`]) from the hands as they are, with each
//! library reshuffled. It is the playout rule's opinion of a position a few
//! turns on, not a chance of winning, and not the opinion of whoever played.
//!
//! The deal is priced the same way: the game's start against the average
//! start for the two lists ([`matchup_value`]).
//!
//! What a draw is taken from is what its player could not place
//! ([`Known`]). A card put on the bottom in a mulligan, shown by a scry or
//! revealed is not one the turn's draw might have been; and a draw of such a
//! card was no luck at the time it came. So is a card a dig looked at and
//! put on the bottom, which the engine does by reordering the library in
//! place. Limits: a card placed after a shuffle within one step of the
//! engine (a tutor that shuffles and then puts its find on top) is taken as
//! unplaced; a draw outside the draw step and a hand dealt again in a
//! mulligan are not priced, only counted; and the playout keeps every hand
//! it is dealt, so a deal is priced as kept where the player might not have.

use std::collections::{BTreeMap, HashSet};

use arcana_core::actions::Action;
use arcana_core::engine::{new_game_first_player, step, EngineYield};
use arcana_core::events::GameEvent;
use arcana_core::objects::ObjectId;
use arcana_core::registry::CardRegistry;
use arcana_core::state::{GameResult, GameState};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, PlayerId};
use rand::seq::SliceRandom;
use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;

use crate::search::{play_out, value, StatePolicy};

/// How a position is valued: playouts, and the steps each may take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    pub rollouts: u32,
    pub cap: u32,
}

impl Default for Budget {
    /// Four times the worlds of Review's first check, at its length.
    fn default() -> Self { Budget { rollouts: 64, cap: crate::review::FIRST.1 } }
}

/// One stream's seed from another's and a number (splitmix64's finalizer).
fn mix(seed: u64, n: u64) -> u64 {
    let mut z = seed ^ n.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The cards of each library whose place its owner knows: put there since
/// the last shuffle, shown by a choice, or revealed. Kept up by [`Self::note`]
/// after every step of a game.
#[derive(Clone, Debug)]
pub struct Known {
    placed: Vec<HashSet<ObjectId>>,
    libraries: Vec<Vec<ObjectId>>,
    events: usize,
}

impl Known {
    /// At a game's first decision: both libraries are freshly shuffled.
    pub fn at_start(state: &GameState) -> Self {
        let n = state.num_players() as usize;
        let libraries = (0..n).map(|p| state.player(p as PlayerId).library_top_to_bottom.clone()).collect();
        let mut known = Known { placed: vec![HashSet::new(); n], libraries, events: state.event_log.len() };
        known.look(state);
        known
    }

    /// Take in the state a step led to.
    pub fn note(&mut self, state: &GameState) {
        let n = self.placed.len();
        let mut shuffled = vec![false; n];
        for e in state.event_log.get(self.events..).unwrap_or(&[]) {
            if let GameEvent::LibraryShuffled { player } = e {
                if let Some(s) = shuffled.get_mut(*player as usize) { *s = true; }
            }
        }
        self.events = state.event_log.len();
        for p in 0..n {
            let library = &state.player(p as PlayerId).library_top_to_bottom;
            if shuffled[p] {
                self.placed[p].clear();
            } else {
                let before: HashSet<ObjectId> = self.libraries[p].iter().copied().collect();
                self.placed[p].extend(library.iter().copied().filter(|id| !before.contains(id)));
                // Cards that were there and are still, in the order they
                // had and the order they have: where the two differ the
                // library was reordered in place (a dig's rest to the bottom).
                let now: HashSet<ObjectId> = library.iter().copied().collect();
                let had: Vec<ObjectId> = self.libraries[p].iter().copied().filter(|id| now.contains(id)).collect();
                let have: Vec<ObjectId> = library.iter().copied().filter(|id| before.contains(id)).collect();
                self.placed[p].extend(moved(&had, &have));
            }
            self.libraries[p] = library.clone();
        }
        self.look(state);
    }

    /// What a pending choice shows its player of their own library, and what
    /// has been revealed there; and forget what has left.
    fn look(&mut self, state: &GameState) {
        for p in 0..self.placed.len() {
            let player = state.player(p as PlayerId);
            let library: HashSet<ObjectId> = player.library_top_to_bottom.iter().copied().collect();
            let shown = arcana_core::view::shown_by_pending_choice(state, p as PlayerId);
            let placed = &mut self.placed[p];
            placed.extend(shown.into_iter().chain(player.known_cards.iter().copied()));
            placed.retain(|id| library.contains(id));
        }
    }

    /// Does `player` know where `id` sits in their own library?
    pub fn knows(&self, player: PlayerId, id: ObjectId) -> bool {
        self.placed.get(player as usize).is_some_and(|s| s.contains(&id))
    }

    /// Reshuffle, in each library, the cards its owner cannot place among the
    /// places they hold.
    pub fn shuffle_rest(&self, state: &mut GameState, rng: &mut ChaCha8Rng) {
        for p in 0..self.placed.len().min(state.num_players() as usize) {
            let placed = &self.placed[p];
            let library = &mut state.player_mut(p as PlayerId).library_top_to_bottom;
            let slots: Vec<usize> = (0..library.len()).filter(|&i| !placed.contains(&library[i])).collect();
            let mut ids: Vec<ObjectId> = slots.iter().map(|&i| library[i]).collect();
            ids.shuffle(rng);
            for (&i, id) in slots.iter().zip(ids) { library[i] = id; }
        }
    }
}

/// The cards that changed place between two orders of the same cards. Where
/// the top cards went to the bottom, in any order, it is those, however many:
/// what a dig that takes nothing does. Otherwise it is the fewest cards
/// whose removal leaves the two orders the same.
fn moved(had: &[ObjectId], have: &[ObjectId]) -> Vec<ObjectId> {
    let n = had.len();
    if had == have || n != have.len() { return Vec::new(); }
    if let Some(k) = (1..n).find(|&k| had[k..] == have[..n - k]) {
        return had[..k].to_vec();
    }
    // The longest run of cards in the same order in both stayed put.
    let mut longest = vec![vec![0u16; n + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..n).rev() {
            longest[i][j] = if had[i] == have[j] { longest[i + 1][j + 1] + 1 } else { longest[i + 1][j].max(longest[i][j + 1]) };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < n && j < n {
        if had[i] == have[j] { i += 1; j += 1; }
        else if longest[i + 1][j] >= longest[i][j + 1] { out.push(had[i]); i += 1; }
        else { j += 1; }
    }
    out.extend_from_slice(&had[i..]);
    out
}

/// The world one playout starts from: the hands as they are, each library
/// reshuffled where its owner cannot place the cards, and the engine's own
/// seed drawn afresh. That seed decides the shuffles, random discards and
/// flips still to come; left as the game's it would give every playout the
/// same ones, and the game's own.
fn playout_world(state: &GameState, known: &Known, rng: &mut ChaCha8Rng) -> GameState {
    let mut world = state.clone();
    known.shuffle_rest(&mut world, rng);
    world.rng_seed = rng.gen();
    world
}

/// A position's value to `seat`, in the search's units ([`value`]: a win is
/// 1, a loss -1): the mean of `budget.rollouts` playouts, each from the hands
/// as they are and the libraries reshuffled where their owners cannot place
/// the cards. The same `seed` gives two positions the same shuffles and the
/// same playout streams, so their difference carries less of the noise.
pub fn position_value(
    state: &GameState, yld: &EngineYield, seat: PlayerId, known: &Known,
    registry: &CardRegistry, budget: Budget, seed: u64,
) -> f32 {
    if matches!(yld, EngineYield::GameOver(_)) || state.result.is_some() {
        return value(state, seat);
    }
    let mut sum = 0.0f64;
    for r in 0..budget.rollouts {
        let mut rng = ChaCha8Rng::seed_from_u64(mix(seed, r as u64));
        let world = playout_world(state, known, &mut rng);
        let end = play_out(world, yld.clone(), registry, budget.cap, &mut rng);
        sum += value(&end, seat) as f64;
    }
    (sum / budget.rollouts.max(1) as f64) as f32
}

/// One draw for the turn, priced for the player who drew.
#[derive(Clone, Debug, PartialEq)]
pub struct Draw {
    pub turn: u32,
    pub player: PlayerId,
    /// The card that came.
    pub card: CardId,
    /// The position with it in hand.
    pub value: f32,
    /// The position averaged over what could have come.
    pub mean: f32,
    /// Each card that could have come, the one that did among them: how many
    /// copies the player could not place, and the position with it in hand.
    pub could: Vec<(CardId, u32, f32)>,
}

impl Draw {
    /// What the draw was worth over the average draw: zero on average.
    pub fn luck(&self) -> f32 { self.value - self.mean }
}

/// What a step of a game was, as to the turn's draw.
#[derive(Clone, Debug, PartialEq)]
pub enum Scored {
    /// A card the player could not place came, and is priced.
    Chance(Draw),
    /// The player knew the card on top: no luck at the time it came.
    Known,
    /// The draw could not be set apart: the library moved otherwise in the
    /// same step, or the step did not reach the same place with another card
    /// on top.
    Unclean,
}

/// The same step taken with the card at `index` of `player`'s library on top.
fn drawn_instead(
    before: &GameState, action: &Action, player: PlayerId, index: usize, registry: &CardRegistry,
) -> (GameState, EngineYield) {
    let mut world = before.clone();
    world.player_mut(player).library_top_to_bottom.swap(0, index);
    step(world, action.clone(), registry)
}

/// Did `action`, taken at `before` and leading to `after`, take the turn's
/// draw, and what was that draw worth? `None` where no card was drawn for
/// the turn in this step. `known` is as of `before`.
#[allow(clippy::too_many_arguments)]
pub fn score_step(
    before: &GameState, action: &Action, after: &GameState, after_yield: &EngineYield,
    known: &Known, registry: &CardRegistry, budget: Budget, seed: u64,
) -> Option<Scored> {
    let entered = after.turn.step == Step::Draw
        && !(before.turn.step == Step::Draw && before.turn.turn_number == after.turn.turn_number);
    if !entered { return None; }
    let player = after.turn.active_player;
    let draws: Vec<PlayerId> = after.event_log.get(before.event_log.len()..).unwrap_or(&[]).iter()
        .filter_map(|e| match e { GameEvent::DrawCard { player, .. } => Some(*player), _ => None })
        .collect();
    if draws.is_empty() { return None; }
    let library = &before.player(player).library_top_to_bottom;
    let clean = draws == [player]
        && library.split_first().is_some_and(|(_, rest)| rest == after.player(player).library_top_to_bottom.as_slice());
    if !clean { return Some(Scored::Unclean); }
    let top = library[0];
    if known.knows(player, top) { return Some(Scored::Known); }

    // Each distinct card the draw could have been: where its first copy
    // sits, and how many copies there are.
    let mut cards: BTreeMap<CardId, (usize, u32)> = BTreeMap::new();
    for (i, id) in library.iter().enumerate() {
        if known.knows(player, *id) { continue; }
        let Some(card) = before.objects.get(*id).map(|o| o.card_id) else { return Some(Scored::Unclean) };
        cards.entry(card).or_insert((i, 0)).1 += 1;
    }
    let drawn = before.objects.get(top).map(|o| o.card_id)?;
    let total: u32 = cards.values().map(|c| c.1).sum();
    let mut could = Vec::with_capacity(cards.len());
    let (mut mean, mut value_drawn) = (0.0f64, 0.0f32);
    for (card, (index, copies)) in cards {
        let v = if card == drawn {
            value_drawn = position_value(after, after_yield, player, known, registry, budget, seed);
            value_drawn
        } else {
            let (world, yld) = drawn_instead(before, action, player, index, registry);
            let same_place = world.turn.step == Step::Draw && world.turn.turn_number == after.turn.turn_number
                && world.turn.active_player == player;
            if !same_place { return Some(Scored::Unclean); }
            position_value(&world, &yld, player, known, registry, budget, seed)
        };
        mean += v as f64 * copies as f64 / total as f64;
        could.push((card, copies, v));
    }
    Some(Scored::Chance(Draw {
        turn: after.turn.turn_number, player, card: drawn, value: value_drawn, mean: mean as f32, could,
    }))
}

/// A game played, and what its draws and its deal were worth.
#[derive(Clone, Debug)]
pub struct GameLuck {
    pub first: PlayerId,
    /// `None` for a game stopped at the step cap.
    pub result: Option<GameResult>,
    pub turns: u32,
    pub steps: u32,
    /// The position before any decision, to seat 0: the deal, against
    /// [`matchup_value`].
    pub opening: f32,
    pub draws: Vec<Draw>,
    /// Draws for the turn of a card its player could place.
    pub known: u32,
    /// Draws for the turn that could not be set apart.
    pub unclean: u32,
    /// Cards drawn any other way, mulligans included: not priced.
    pub elsewhere: u32,
}

impl GameLuck {
    /// The result to seat 0, in the valuation's units; `None` if undecided.
    pub fn outcome(&self) -> Option<f32> {
        match self.result.as_ref()? {
            GameResult::Win(p) => Some(if *p == 0 { 1.0 } else { -1.0 }),
            GameResult::Eliminated(p) => Some(if *p == 0 { -1.0 } else { 1.0 }),
            GameResult::Draw => Some(0.0),
        }
    }

    /// The draws' luck summed, to seat 0: the other seat's counts against.
    pub fn draw_luck(&self) -> f32 {
        self.draws.iter().map(|d| if d.player == 0 { d.luck() } else { -d.luck() }).sum()
    }
}

/// Play one game between `policies` and price its deal and each draw for
/// the turn. The pricing has its own streams from `seed`, and the policies
/// see nothing of it: the game is the one they would play unpriced.
pub fn play_and_score(
    decks: Vec<Vec<CardId>>, registry: &CardRegistry, seed: u64, first: PlayerId,
    policies: &mut [&mut dyn StatePolicy], max_steps: u32, budget: Budget,
) -> GameLuck {
    let (mut state, mut yld) = new_game_first_player(decks, registry, seed, first);
    let mut known = Known::at_start(&state);
    let pricing = mix(seed, 0xD4A7);
    let mut game = GameLuck {
        first, result: None, turns: 0, steps: 0,
        opening: position_value(&state, &yld, 0, &known, registry, budget, mix(pricing, 0)),
        draws: Vec::new(), known: 0, unclean: 0, elsewhere: 0,
    };
    loop {
        match yld {
            EngineYield::GameOver(result) => { game.result = Some(result); break; }
            EngineYield::PendingDecision { player, legal_actions, .. } => {
                if game.steps >= max_steps || legal_actions.is_empty() { break; }
                let action = policies[player as usize].choose(&state, registry, player, &legal_actions);
                let before = state.clone();
                let (after, after_yield) = step(state, action.clone(), registry);
                game.steps += 1;
                let drawn = after.event_log.get(before.event_log.len()..).unwrap_or(&[]).iter()
                    .filter(|e| matches!(e, GameEvent::DrawCard { .. })).count() as u32;
                let event = mix(pricing, game.steps as u64);
                match score_step(&before, &action, &after, &after_yield, &known, registry, budget, event) {
                    Some(Scored::Chance(draw)) => { game.draws.push(draw); game.elsewhere += drawn - 1; }
                    Some(Scored::Known) => { game.known += 1; game.elsewhere += drawn - 1; }
                    Some(Scored::Unclean) => { game.unclean += 1; game.elsewhere += drawn.saturating_sub(1); }
                    None => game.elsewhere += drawn,
                }
                known.note(&after);
                state = after;
                yld = after_yield;
            }
        }
    }
    game.turns = state.turn.turn_number;
    game
}

/// The average start for two lists, to seat 0, and its standard error: one
/// playout from each of `deals` fresh deals. A game's [`GameLuck::opening`]
/// less this is what its deal was worth.
pub fn matchup_value(
    decks: &[Vec<CardId>], registry: &CardRegistry, first: PlayerId, cap: u32, deals: u32, seed: u64,
) -> (f32, f32) {
    let values: Vec<f32> = (0..deals).map(|i| deal_value(decks, registry, first, cap, seed, i)).collect();
    mean_and_error(&values)
}

/// One fresh deal of [`matchup_value`], played out once: the `deal`th of `seed`.
pub fn deal_value(
    decks: &[Vec<CardId>], registry: &CardRegistry, first: PlayerId, cap: u32, seed: u64, deal: u32,
) -> f32 {
    let s = mix(seed, deal as u64);
    let (state, yld) = new_game_first_player(decks.to_vec(), registry, s, first);
    let mut rng = ChaCha8Rng::seed_from_u64(mix(s, 1));
    value(&play_out(state, yld, registry, cap, &mut rng), 0)
}

/// The mean of `values` and its standard error, summed in their order.
pub fn mean_and_error(values: &[f32]) -> (f32, f32) {
    let n = values.len().max(1) as f64;
    let mean = values.iter().map(|&v| v as f64).sum::<f64>() / n;
    let var = values.iter().map(|&v| { let d = v as f64 - mean; d * d }).sum::<f64>() / n;
    (mean as f32, (var / n).sqrt() as f32)
}

/// What a luck term does for a set of games: `(outcome, luck)` a game.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Summary {
    pub games: usize,
    pub mean_outcome: f64,
    pub var_outcome: f64,
    /// The luck's mean and its standard error: zero within a few of them, or
    /// the pricing is wrong.
    pub mean_luck: f64,
    pub se_luck: f64,
    /// The variance of the outcome less the luck as it is.
    pub var_less_luck: f64,
    /// The multiple of the luck that removes the most, and the share of the
    /// outcome's variance it removes: the games needed for the same
    /// precision fall by that share.
    pub slope: f64,
    pub removed: f64,
}

/// `None` for fewer than two games.
pub fn summarize(pairs: &[(f32, f32)]) -> Option<Summary> {
    let n = pairs.len();
    if n < 2 { return None; }
    let nf = n as f64;
    let mean = |f: &dyn Fn(&(f32, f32)) -> f64| pairs.iter().map(f).sum::<f64>() / nf;
    let (mo, ml) = (mean(&|p| p.0 as f64), mean(&|p| p.1 as f64));
    let var = |f: &dyn Fn(&(f32, f32)) -> f64, m: f64| pairs.iter().map(|p| { let d = f(p) - m; d * d }).sum::<f64>() / (nf - 1.0);
    let (vo, vl) = (var(&|p| p.0 as f64, mo), var(&|p| p.1 as f64, ml));
    let cov = pairs.iter().map(|p| (p.0 as f64 - mo) * (p.1 as f64 - ml)).sum::<f64>() / (nf - 1.0);
    let less = var(&|p| (p.0 - p.1) as f64, mo - ml);
    let slope = if vl > 0.0 { cov / vl } else { 0.0 };
    let removed = if vo > 0.0 && vl > 0.0 { cov * cov / (vo * vl) } else { 0.0 };
    Some(Summary {
        games: n, mean_outcome: mo, var_outcome: vo, mean_luck: ml, se_luck: (vl / nf).sqrt(),
        var_less_luck: less, slope, removed,
    })
}

/// The two multiples, of a game's deal luck and of its draw luck, that
/// together remove the most of the outcome's variance, and the share they
/// remove: `(outcome, deal, draws)` a game. The two terms are on different
/// scales (one valuation at the start; a sum over the turns, the late ones
/// near a decided game), so one multiple of their sum understates them.
/// `None` for fewer than three games or where the fit is not determined.
pub fn removed_by_two(rows: &[(f32, f32, f32)]) -> Option<(f64, f64, f64)> {
    let n = rows.len();
    if n < 3 { return None; }
    let nf = n as f64;
    let mean = |f: &dyn Fn(&(f32, f32, f32)) -> f64| rows.iter().map(f).sum::<f64>() / nf;
    let (my, ma, mb) = (mean(&|r| r.0 as f64), mean(&|r| r.1 as f64), mean(&|r| r.2 as f64));
    let (mut yy, mut aa, mut bb, mut ab, mut ay, mut by) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for r in rows {
        let (y, a, b) = (r.0 as f64 - my, r.1 as f64 - ma, r.2 as f64 - mb);
        yy += y * y; aa += a * a; bb += b * b; ab += a * b; ay += a * y; by += b * y;
    }
    let det = aa * bb - ab * ab;
    if yy <= 0.0 || det <= 1e-12 * aa * bb { return None; }
    let (sa, sb) = ((ay * bb - by * ab) / det, (by * aa - ay * ab) / det);
    Some((sa, sb, (sa * ay + sb * by) / yy))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deckeval::sample_deck;
    use crate::search::{play_match, MaterialValue, ValueMcPolicy};
    use arcana_core::zones::Zone;

    const SMALL: Budget = Budget { rollouts: 4, cap: 40 };
    /// Long enough to play the card drawn: at forty steps a card still in
    /// hand is a card in hand, whichever it is, and every card is worth the same.
    const PLAYED: Budget = Budget { rollouts: 4, cap: 160 };

    fn decks(reg: &CardRegistry) -> Vec<Vec<CardId>> {
        vec![sample_deck(reg, 7), sample_deck(reg, 11)]
    }

    fn bot(seed: u64) -> ValueMcPolicy {
        ValueMcPolicy::with_budget(Box::new(MaterialValue), seed, 2, 20, 6)
    }

    /// Play on with `policy` in both seats until `stop` holds of a step, and
    /// hand that step back: the state before, the action, the state and
    /// yield after, and what was known before.
    fn until(
        reg: &CardRegistry, seed: u64,
        stop: impl Fn(&GameState, &Action, &GameState) -> bool,
    ) -> (GameState, Action, GameState, EngineYield, Known) {
        let (mut state, mut yld) = new_game_first_player(decks(reg), reg, seed, 0);
        let mut known = Known::at_start(&state);
        let mut policy = bot(seed);
        for _ in 0..4000 {
            let EngineYield::PendingDecision { player, legal_actions, .. } = yld else { break };
            let action = policy.choose(&state, reg, player, &legal_actions);
            let before = state.clone();
            let (after, after_yield) = step(state, action.clone(), reg);
            if stop(&before, &action, &after) { return (before, action, after, after_yield, known); }
            known.note(&after);
            state = after;
            yld = after_yield;
        }
        panic!("seed {seed} never reached the step asked for");
    }

    fn hand_copies(state: &GameState, player: PlayerId, card: CardId) -> usize {
        state.objects.objects_in_zone(Zone::Hand(player)).filter(|o| o.card_id == card).count()
    }

    #[test]
    fn a_draw_is_priced_against_every_card_that_could_have_come() {
        let reg = arcana_cards::build_catalog();
        // The first draw for the turn: seat 1's, on turn two.
        let (before, action, after, after_yield, known) = until(&reg, 3, |b, _, a| {
            a.turn.step == Step::Draw && b.turn.step != Step::Draw
                && a.player(a.turn.active_player).library_top_to_bottom.len()
                    < b.player(a.turn.active_player).library_top_to_bottom.len()
        });
        let scored = score_step(&before, &action, &after, &after_yield, &known, &reg, PLAYED, 5);
        let Some(Scored::Chance(draw)) = scored.clone() else { panic!("not priced: {scored:?}") };
        let player = after.turn.active_player;
        let library = &before.player(player).library_top_to_bottom;
        assert_eq!(draw.player, player);
        assert_eq!(Some(draw.card), before.objects.get(library[0]).map(|o| o.card_id));
        // Every card of the library is counted once, under its own name.
        assert_eq!(draw.could.iter().map(|c| c.1 as usize).sum::<usize>(), library.len());
        for &(card, copies, _) in &draw.could {
            let there = library.iter().filter(|id| before.objects.get(**id).is_some_and(|o| o.card_id == card)).count();
            assert_eq!(copies as usize, there, "copies of card {card}");
        }
        assert!(draw.could.len() > 3, "a sample deck's library holds several cards");
        assert!(draw.could.iter().any(|c| c.2 != draw.value), "some other card is worth something else");
        // The card that came is valued at the position the game reached.
        let came = draw.could.iter().find(|c| c.0 == draw.card).expect("the card that came is among them");
        assert_eq!(came.2, draw.value);
        assert_eq!(draw.value, position_value(&after, &after_yield, player, &known, &reg, PLAYED, 5));
        // And the mean is the copies' average, so the luck of the cards that
        // could have come sums to nothing.
        let total: f32 = draw.could.iter().map(|c| c.1 as f32).sum();
        let mean: f32 = draw.could.iter().map(|c| c.2 * c.1 as f32).sum::<f32>() / total;
        assert!((mean - draw.mean).abs() < 1e-5, "{mean} against {}", draw.mean);
        // Priced again, the same.
        assert_eq!(scored, score_step(&before, &action, &after, &after_yield, &known, &reg, PLAYED, 5));
    }

    #[test]
    fn the_other_card_is_the_one_in_hand() {
        let reg = arcana_cards::build_catalog();
        let (before, action, after, _, _) = until(&reg, 3, |b, _, a| {
            a.turn.step == Step::Draw && b.turn.step != Step::Draw
                && a.player(a.turn.active_player).library_top_to_bottom.len()
                    < b.player(a.turn.active_player).library_top_to_bottom.len()
        });
        let player = after.turn.active_player;
        let library = &before.player(player).library_top_to_bottom;
        let card_at = |i: usize| before.objects.get(library[i]).map(|o| o.card_id).unwrap();
        let drawn = card_at(0);
        let index = (1..library.len()).find(|&i| card_at(i) != drawn).expect("another card in the library");
        let other = card_at(index);
        let (world, _) = drawn_instead(&before, &action, player, index, &reg);
        assert_eq!(world.turn.step, Step::Draw);
        assert_eq!(hand_copies(&world, player, other), hand_copies(&before, player, other) + 1);
        assert_eq!(hand_copies(&world, player, drawn), hand_copies(&before, player, drawn));
        assert_eq!(hand_copies(&after, player, drawn), hand_copies(&before, player, drawn) + 1);
        // The card that came is back in the library, where the other was.
        assert_eq!(world.player(player).library_top_to_bottom.len(), library.len() - 1);
        assert!(world.player(player).library_top_to_bottom.contains(&library[0]));
    }

    #[test]
    fn a_card_put_on_the_bottom_is_known_and_a_shuffle_forgets() {
        let reg = arcana_cards::build_catalog();
        // Seat 0 takes a mulligan, keeps, and puts one card on the bottom.
        let (mut state, mut yld) = new_game_first_player(decks(&reg), &reg, 3, 0);
        let mut known = Known::at_start(&state);
        assert!(known.placed.iter().all(HashSet::is_empty));
        let mut bottomed = None;
        let mut again = false;
        for _ in 0..20 {
            let EngineYield::PendingDecision { player, legal_actions, .. } = &yld else { break };
            let action = if *player == 0 && !again && legal_actions.contains(&Action::MulliganAgain) {
                again = true;
                Action::MulliganAgain
            } else if let Some(b) = legal_actions.iter().find(|a| matches!(a, Action::BottomCards(_))) {
                bottomed = Some(state.player(0).library_top_to_bottom.len());
                b.clone()
            } else if legal_actions.contains(&Action::MulliganKeep) {
                Action::MulliganKeep
            } else { break };
            let was_again = action == Action::MulliganAgain;
            let (s, y) = step(state, action, &reg);
            state = s;
            yld = y;
            known.note(&state);
            if was_again {
                assert!(known.placed[0].is_empty(), "the hand went back and the library was shuffled");
            }
            if bottomed.is_some() { break; }
        }
        let size = bottomed.expect("seat 0 was asked to put a card on the bottom");
        let library = state.player(0).library_top_to_bottom.clone();
        assert_eq!(library.len(), size + 1);
        let bottom = *library.last().unwrap();
        assert!(known.knows(0, bottom), "the card put on the bottom is known");
        assert_eq!(known.placed[0].len(), 1);
        assert!(known.placed[1].is_empty());

        // A reshuffle of the rest leaves it where it is and moves others,
        // whatever the shuffle.
        for shuffle in 1..=8 {
            let mut world = state.clone();
            known.shuffle_rest(&mut world, &mut ChaCha8Rng::seed_from_u64(shuffle));
            let after = &world.player(0).library_top_to_bottom;
            assert_eq!(after.last(), Some(&bottom), "shuffle {shuffle}");
            assert_ne!(after, &library);
            let (mut a, mut b) = (after.clone(), library.clone());
            a.sort_unstable();
            b.sort_unstable();
            assert_eq!(a, b, "the same cards");
        }

        // A shuffle forgets it.
        state.shuffle_library(0);
        known.note(&state);
        assert!(known.placed[0].is_empty());
    }

    #[test]
    fn a_dig_that_reorders_the_library_in_place_is_seen() {
        let reg = arcana_cards::build_catalog();
        let (state, _) = new_game_first_player(decks(&reg), &reg, 3, 0);
        let library = state.player(0).library_top_to_bottom.clone();
        let n = library.len();
        // The top cards to the bottom in another order, as a dig that takes
        // nothing leaves them: three of them, and most of the library.
        for k in [3, n - 5] {
            let mut known = Known::at_start(&state);
            let mut after = state.clone();
            // Nearly the order they had: most of them still follow one another.
            let mut rest: Vec<ObjectId> = library[..k].to_vec();
            rest.swap(0, 1);
            let lib = &mut after.player_mut(0).library_top_to_bottom;
            *lib = library[k..].iter().copied().chain(rest).collect();
            known.note(&after);
            let mut placed: Vec<ObjectId> = known.placed[0].iter().copied().collect();
            let mut top: Vec<ObjectId> = library[..k].to_vec();
            placed.sort_unstable();
            top.sort_unstable();
            assert_eq!(placed, top, "the {k} cards looked at are known, and no others");
            assert!(known.placed[1].is_empty());
            // The card now on top is one the next draw is priced among.
            assert!(!known.knows(0, library[k]));
        }
        // One card brought to the top from lower down.
        let mut known = Known::at_start(&state);
        let mut after = state.clone();
        let lib = &mut after.player_mut(0).library_top_to_bottom;
        let card = lib.remove(9);
        lib.insert(0, card);
        known.note(&after);
        assert_eq!(known.placed[0].iter().copied().collect::<Vec<_>>(), vec![card]);
        // And a draw moves nothing.
        let mut known = Known::at_start(&state);
        let mut after = state.clone();
        after.player_mut(0).library_top_to_bottom.remove(0);
        known.note(&after);
        assert!(known.placed[0].is_empty());
    }

    #[test]
    fn each_playout_has_its_own_engine_seed() {
        let reg = arcana_cards::build_catalog();
        let (state, _) = new_game_first_player(decks(&reg), &reg, 3, 0);
        let known = Known::at_start(&state);
        let world = |seed: u64| playout_world(&state, &known, &mut ChaCha8Rng::seed_from_u64(seed));
        let (a, b) = (world(1), world(2));
        assert_ne!(a.rng_seed, state.rng_seed, "not the game's own");
        assert_ne!(a.rng_seed, b.rng_seed, "nor the next playout's");
        assert_ne!(a.player(0).library_top_to_bottom, b.player(0).library_top_to_bottom);
        // The same stream gives the same world: two cards are compared on it.
        assert_eq!(world(1).rng_seed, a.rng_seed);
        assert_eq!(world(1).player(1).library_top_to_bottom, a.player(1).library_top_to_bottom);
    }

    #[test]
    fn a_known_card_on_top_is_no_luck() {
        let reg = arcana_cards::build_catalog();
        let (before, action, after, after_yield, mut known) = until(&reg, 3, |b, _, a| {
            a.turn.step == Step::Draw && b.turn.step != Step::Draw
                && a.player(a.turn.active_player).library_top_to_bottom.len()
                    < b.player(a.turn.active_player).library_top_to_bottom.len()
        });
        let player = after.turn.active_player;
        let top = before.player(player).library_top_to_bottom[0];
        known.placed[player as usize].insert(top);
        assert_eq!(score_step(&before, &action, &after, &after_yield, &known, &reg, SMALL, 5), Some(Scored::Known));
        // And a card known lower down is not one the draw could have been.
        known.placed[player as usize].clear();
        let low = *before.player(player).library_top_to_bottom.last().unwrap();
        known.placed[player as usize].insert(low);
        let Some(Scored::Chance(draw)) = score_step(&before, &action, &after, &after_yield, &known, &reg, SMALL, 5)
            else { panic!("not priced") };
        assert_eq!(draw.could.iter().map(|c| c.1 as usize).sum::<usize>(),
            before.player(player).library_top_to_bottom.len() - 1);
    }

    #[test]
    fn pricing_a_game_does_not_change_it() {
        let reg = arcana_cards::build_catalog();
        for seed in [3u64, 4] {
            let (mut a, mut b) = (bot(seed * 2 + 1), bot(seed * 2 + 2));
            let plain = play_match(decks(&reg), &reg, seed, &mut [&mut a, &mut b], 4000);
            let (mut a, mut b) = (bot(seed * 2 + 1), bot(seed * 2 + 2));
            let game = play_and_score(decks(&reg), &reg, seed, 0, &mut [&mut a, &mut b], 4000, SMALL);
            assert_eq!(game.result, Some(plain), "seed {seed}");
            // Every turn but the first of the player on the play has a draw
            // for the turn, priced or set aside.
            let turn_draws = game.draws.len() as u32 + game.known + game.unclean;
            assert!(turn_draws + 1 >= game.turns.saturating_sub(1) && turn_draws <= game.turns,
                "seed {seed}: {turn_draws} draws for the turn in {} turns", game.turns);
            assert!(game.draws.len() >= 2, "seed {seed}: {} priced", game.draws.len());
            assert!(game.opening.abs() <= 1.0);
        }
    }

    #[test]
    fn a_summary_says_what_the_luck_removes() {
        // The outcome is twice the luck: all of its variance goes at slope two.
        let exact: Vec<(f32, f32)> = (0..20).map(|i| { let l = i as f32 / 10.0 - 1.0; (2.0 * l, l) }).collect();
        let s = summarize(&exact).unwrap();
        assert!((s.slope - 2.0).abs() < 1e-9 && (s.removed - 1.0).abs() < 1e-9);
        assert!((s.var_less_luck - s.var_outcome / 4.0).abs() < 1e-9);
        // Luck that has nothing to do with the outcome removes nothing, and
        // subtracting it adds its own variance.
        let none: Vec<(f32, f32)> = (0..40).map(|i| (if i % 2 == 0 { 1.0 } else { -1.0 }, if (i / 2) % 2 == 0 { 0.5 } else { -0.5 })).collect();
        let s = summarize(&none).unwrap();
        assert!(s.removed.abs() < 1e-9 && s.mean_luck.abs() < 1e-9);
        assert!(s.var_less_luck > s.var_outcome);
        assert_eq!(summarize(&[(1.0, 0.0)]), None);
    }

    #[test]
    fn two_terms_are_fitted_each_on_its_own_scale() {
        // The outcome is three of the deal and half of the draws: the two
        // multiples remove all of it, where one multiple of their sum does not.
        let rows: Vec<(f32, f32, f32)> = (0..30).map(|i| {
            let (a, b) = ((i % 5) as f32 / 5.0 - 0.4, (i % 7) as f32 / 7.0 - 0.4);
            (3.0 * a + 0.5 * b, a, b)
        }).collect();
        let (sa, sb, removed) = removed_by_two(&rows).unwrap();
        assert!((sa - 3.0).abs() < 1e-5 && (sb - 0.5).abs() < 1e-5, "{sa} {sb}");
        assert!((removed - 1.0).abs() < 1e-6);
        let summed = summarize(&rows.iter().map(|r| (r.0, r.1 + r.2)).collect::<Vec<_>>()).unwrap();
        assert!(summed.removed < 0.9, "one multiple of the sum removes {}", summed.removed);
        // Two terms that are one term cannot be told apart.
        assert_eq!(removed_by_two(&rows.iter().map(|r| (r.0, r.1, r.1)).collect::<Vec<_>>()), None);
        assert_eq!(removed_by_two(&rows[..2]), None);
        // And the baseline's mean and error are those of its deals.
        let (mean, se) = mean_and_error(&[1.0, -1.0, 1.0, -1.0]);
        assert_eq!((mean, se), (0.0, 0.5));
    }
}
