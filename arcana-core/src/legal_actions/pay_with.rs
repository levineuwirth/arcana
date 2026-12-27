// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! What helps to pay for a spell besides mana: creatures tapped for convoke
//! (CR 702.51), artifacts tapped for improvise (702.126) and cards exiled
//! from the graveyard for delve (702.66).

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use super::*;
use crate::actions::{ConvokeAssignment, ConvokePayment, CostReductions};
use crate::collections::HashSet;
use crate::effects::KeywordAbility;
use crate::mana::{ManaCost, ManaCostComponent as C};
use crate::registry::ActivationZone;
use crate::turn::{Phase, Step};
use crate::types::{Color, ColorSet};

/// The most sets of cards a cast is listed with for one X, choice of modes
/// and way to pay the additional costs. Ordinary boards stay below it. Twelve
/// different creatures, or twenty cards in a graveyard, have thousands
/// (audit L3-4). [`check_action`] allows a set that isn't listed, and
/// [`casts_helped_by`] finds its casts.
const MAX_HELPER_SETS: usize = 256;

/// A keyword that lets cards pay part of a spell's total cost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PaysWith { Convoke, Improvise, Delve }

impl PaysWith {
    /// What may help to pay for a spell with `keywords`. A spell with delve
    /// and another of these is offered with delve alone, and one with
    /// convoke and improvise with neither: [`check_action`] allows their
    /// joint use, which isn't listed.
    pub(super) fn of(keywords: &[KeywordAbility]) -> Option<Self> {
        let has = |k| keywords.contains(&k);
        match (has(KeywordAbility::Delve), has(KeywordAbility::Convoke), has(KeywordAbility::Improvise)) {
            (true, _, _) => Some(PaysWith::Delve),
            (false, true, false) => Some(PaysWith::Convoke),
            (false, false, true) => Some(PaysWith::Improvise),
            _ => None,
        }
    }

    /// Every card `player` could tap or exile this way for `spell`, by id.
    /// Summoning sickness is no barrier. A spell cast from the graveyard is
    /// on the stack when its costs are paid.
    pub(super) fn helpers(self, state: &GameState, player: PlayerId, spell: ObjectId) -> Vec<ObjectId> {
        let untapped = |test: &dyn Fn(ObjectId) -> bool| -> Vec<ObjectId> {
            state.objects.ids_in_zone_sorted(Zone::Battlefield).into_iter()
                .filter(|&id| state.objects.get(id).is_some_and(|o| o.controller == player && !o.is_tapped()) && test(id))
                .collect()
        };
        match self {
            PaysWith::Convoke => untapped(&|id| state.is_creature_now(id)),
            PaysWith::Improvise => untapped(&|id| state.objects.get(id).is_some_and(|o| state.types_now(o).is_artifact())),
            PaysWith::Delve => {
                let mut cards = state.objects.ids_in_zone_sorted(Zone::Graveyard(player));
                cards.retain(|&id| id != spell);
                cards
            }
        }
    }

    /// The most cards that can help to pay `cost`: one for each symbol a
    /// creature could pay for, or for each generic mana (CR 702.51b,
    /// 702.66b, 702.126b).
    pub(super) fn most(self, cost: &ManaCost) -> usize {
        (if self == PaysWith::Convoke { total_pips(cost) } else { generic_total(cost) }) as usize
    }

    /// `helpers` by what they are, each kind with the lowest ids first and in
    /// the order of its first. Permanents are alike only if they are the same
    /// on the battlefield too: which of two creatures is tapped matters when
    /// one is damaged, enchanted or attacking.
    pub(super) fn kinds(self, state: &GameState, registry: &CardRegistry, helpers: &[ObjectId]) -> Vec<Kind> {
        let groups = match self {
            PaysWith::Delve => group_alike(helpers, |&id| object_equivalence_key(state, id)),
            _ => group_alike(helpers, |&id| (sacrifice_equivalence_key(state, id), colors(state, id), combat_role(state, id))),
        };
        groups.into_iter().map(|cards| Kind {
            colors: if self == PaysWith::Convoke { colors(state, cards[0]) } else { ColorSet::default() },
            loss: self.loss(state, registry, cards[0]),
            cards,
        }).collect()
    }

    /// What the player gives up with `id`, the least first: a creature that
    /// can't attack this turn before one that can, an artifact without a {T}
    /// ability, a card with no use in the graveyard, and then the weakest and
    /// cheapest.
    fn loss(self, state: &GameState, registry: &CardRegistry, id: ObjectId) -> Loss {
        let Some(obj) = state.objects.get(id) else { return (false, 0, 0, 0, id) };
        let def = registry.get(obj.card_id);
        let mana_value = obj.characteristics.mana_cost.as_ref().map_or(0, |c| c.mana_value());
        if self == PaysWith::Delve {
            let useful = state.effective_keywords(id).iter()
                .any(|k| matches!(k, KeywordAbility::Flashback(_) | KeywordAbility::Scavenge(_)))
                || def.is_some_and(|d| d.activated_abilities.iter().any(|a| a.activation_zone == ActivationZone::Graveyard)
                    || d.triggered_abilities.iter().any(|t| t.trigger_zones.iter().any(|z| z.same_kind(Zone::Graveyard(0)))));
            return (useful, 0, 0, mana_value, id);
        }
        let may_attack = state.turn.active_player == obj.controller
            && (matches!(state.turn.phase, Phase::Beginning | Phase::PreCombatMain) || state.turn.step == Step::BeginCombat)
            && can_attack(state, obj);
        let taps = self == PaysWith::Improvise && def.is_some_and(|d| d.activated_abilities.iter().any(|a| a.cost.tap));
        (may_attack || taps, state.computed_power(id).unwrap_or(0), state.computed_toughness(id).unwrap_or(0), mana_value, id)
    }

    /// The sets of at most `most` cards to offer for `cost`, in the order of
    /// `kinds`, that of none first. Of alike cards a set takes the first.
    /// When there are more than [`MAX_HELPER_SETS`], only sets that pay are
    /// among those chosen: `pays` tells whether mana can pay what is left of
    /// the cost.
    pub(super) fn sets(
        self, kinds: &[Kind], cost: &ManaCost, pays: impl Fn(&ManaCost) -> bool,
    ) -> Vec<Vec<ObjectId>> {
        let most = self.most(cost);
        let groups: Vec<Vec<ObjectId>> = kinds.iter().map(|k| k.cards.clone()).collect();
        if sets_in_all(&groups, most) <= MAX_HELPER_SETS { return enumerate_groups(&groups, most, usize::MAX); }
        SetChoice::new(kinds, cost, pays).choose()
    }

    /// The ways `cards`, all of them tapped or exiled, can pay part of
    /// `cost`, each with the cost that is left. With no cards the cast is the
    /// plain one, except that one with delve says it exiles none.
    pub(super) fn payments(
        self, state: &GameState, cards: &[ObjectId], cost: &ManaCost,
    ) -> Vec<(CostReductions, ManaCost)> {
        let none = CostReductions::default();
        match self {
            PaysWith::Delve => vec![(
                CostReductions { delve_exiles: Some(cards.to_vec()), ..none },
                less_generic(cost, cards.len() as u32),
            )],
            _ if cards.is_empty() => vec![(none, cost.clone())],
            PaysWith::Improvise => vec![(
                CostReductions { improvise_taps: Some(cards.to_vec()), ..none },
                less_generic(cost, cards.len() as u32),
            )],
            PaysWith::Convoke => convoke_payments(state, cards, cost).into_iter().map(|(paid, left)| {
                let taps = cards.iter().zip(paid)
                    .map(|(&creature, payment)| ConvokeAssignment { creature, payment }).collect();
                (CostReductions { convoke_taps: Some(taps), ..none.clone() }, left)
            }).collect(),
        }
    }
}

/// Cards that are alike to tap or exile.
pub(super) struct Kind {
    /// Which they are, by id.
    pub(super) cards: Vec<ObjectId>,
    /// The colors of mana each pays for, tapped for convoke.
    colors: ColorSet,
    loss: Loss,
}

/// What a player gives up by tapping or exiling a card, the least first: any
/// use it had this turn, its power, toughness and mana value, and the id.
type Loss = (bool, i32, i32, u32, ObjectId);

fn colors(state: &GameState, id: ObjectId) -> ColorSet {
    state.characteristics_view(id).map(|c| c.colors).unwrap_or_default()
}

/// What a creature is doing in combat: whom or what it attacks and who blocks
/// it, and what it blocks.
type CombatRole = (Option<(PlayerId, Option<ObjectId>, bool, Vec<ObjectId>)>, Vec<ObjectId>);

fn combat_role(state: &GameState, id: ObjectId) -> CombatRole {
    let Some(combat) = &state.combat else { return (None, Vec::new()) };
    let attacks = combat.attackers.iter().find(|a| a.object_id == id)
        .map(|a| (a.defending_player, a.defending_planeswalker, a.is_blocked, a.blocked_by.clone()));
    (attacks, combat.blockers.iter().filter(|b| b.object_id == id).map(|b| b.blocking).collect())
}

/// How many sets of at most `most` there are, taking the first few of each
/// group; past the cap, only that there are more.
fn sets_in_all(groups: &[Vec<ObjectId>], most: usize) -> usize {
    // `of[n]`: the sets of n from the groups so far.
    let mut of = vec![1];
    for g in groups {
        let mut next = vec![0; (of.len() + g.len()).min(most + 1)];
        for (n, sets) in of.iter().enumerate() {
            for more in next.iter_mut().skip(n).take(g.len() + 1) { *more += sets; }
        }
        of = next;
        if of.iter().sum::<usize>() > MAX_HELPER_SETS { return MAX_HELPER_SETS + 1; }
    }
    of.iter().sum()
}

/// A set of cards: how many of each kind, in the order of the kinds.
type Takes = Vec<usize>;

/// What a set of cards pays for: some of the colored symbols of a cost, by
/// which symbol it is, and some of its generic mana.
struct Share {
    size: usize,
    /// For each set of the colors asked for, as bits: how many symbols the
    /// cards that have no color outside it can pay for, which are those with
    /// a color in it and the generic mana. By Hall's theorem the cards can
    /// pay for as many symbols as there are of them if no set of colors has
    /// more cards than this.
    room: Vec<usize>,
}

/// Which sets to list when there are more than [`MAX_HELPER_SETS`]. A set
/// gives up the less, the lower its cards rank by [`Loss`].
///
/// The sets that pay for one [`Share`] are the bases of a matroid, so the one
/// that gives up least is found greedily, and the others by exchanging a card
/// at a time. Nothing here walks through all sets.
struct SetChoice<'a> {
    kinds: &'a [Kind],
    /// The kinds, the least given up first.
    order: Vec<usize>,
    /// Each kind's place in that order.
    rank: Vec<usize>,
    /// The colors asked for that each kind has, as bits.
    colors: Vec<usize>,
    /// The shares that leave a cost mana can pay.
    shares: Vec<Share>,
}

impl<'a> SetChoice<'a> {
    /// With what the cards can pay for taken from `cost`, `pays` tells
    /// whether mana can pay the rest.
    fn new(kinds: &'a [Kind], cost: &ManaCost, pays: impl Fn(&ManaCost) -> bool) -> Self {
        // The colors that some kind has and some symbol asks for. A symbol of
        // no other color is mana's to pay.
        let held = kinds.iter().fold(ColorSet::default(), |all, k| all | k.colors);
        let colors: Vec<Color> = held.iter().filter(|c| cost.colors().contains(*c)).collect();
        let bits = |of: ColorSet| -> usize {
            colors.iter().enumerate().filter(|(_, c)| of.contains(**c)).map(|(i, _)| 1 << i).sum()
        };
        // Each colored symbol that one of them pays for, and how many there
        // are of it. A hybrid symbol has more than one color (CR 107.4e).
        let mut asked: Vec<(C, usize)> = Vec::new();
        for &c in cost.components.iter().filter(|c| bits(c.colors()) != 0) {
            match asked.iter_mut().find(|(a, _)| *a == c) {
                Some((_, n)) => *n += 1,
                None => asked.push((c, 1)),
            }
        }
        let mut order: Vec<usize> = (0..kinds.len()).collect();
        order.sort_by_key(|&k| kinds[k].loss);
        let mut rank = vec![0; kinds.len()];
        for (place, &k) in order.iter().enumerate() { rank[k] = place; }
        let cards: usize = kinds.iter().map(|k| k.cards.len()).sum();

        let mut shares = Vec::new();
        // How many of each symbol, counting up like a clock.
        let mut paid = vec![0; asked.len()];
        loop {
            let colored: usize = paid.iter().sum();
            let mut left = cost.clone();
            for (&(symbol, _), &n) in asked.iter().zip(&paid) {
                for _ in 0..n { left = less_symbol(&left, symbol); }
            }
            for generic in 0..=generic_total(cost) as usize {
                if colored + generic > cards { break; }
                if !pays(&less_generic(&left, generic as u32)) { continue; }
                let room = (0..1 << colors.len()).map(|set: usize| {
                    generic + asked.iter().zip(&paid)
                        .filter(|((symbol, _), _)| bits(symbol.colors()) & set != 0).map(|(_, n)| n).sum::<usize>()
                }).collect();
                shares.push(Share { size: colored + generic, room });
            }
            let Some(next) = (0..paid.len()).find(|&i| paid[i] < asked[i].1) else { break };
            paid[..next].fill(0);
            paid[next] += 1;
        }
        SetChoice { kinds, order, rank, colors: kinds.iter().map(|k| bits(k.colors)).collect(), shares }
    }

    /// The sets to list, all of them that pay if there are few enough. Else
    /// the one that gives up least of each number of cards, of those with
    /// each kind and of those without it, and then the next of each number
    /// in turn.
    fn choose(&self) -> Vec<Vec<ObjectId>> {
        let most = self.shares.iter().map(|s| s.size).max().unwrap_or(0);
        // The sets not yet reached that give up least, by their number of
        // cards. Taking one adds those an exchange away.
        let mut next: Vec<BinaryHeap<Reverse<(usize, Takes)>>> = vec![BinaryHeap::new(); most + 1];
        let mut reached: HashSet<Takes> = HashSet::default();
        for share in &self.shares {
            let Some(takes) = self.cheapest(share, None, None) else { continue };
            if reached.insert(takes.clone()) { next[share.size].push(Reverse((self.gives_up(&takes), takes))); }
        }
        let mut chosen: HashSet<Takes> = next.iter().filter_map(|sets| sets.peek().map(|Reverse((_, t))| t.clone()))
            .take(MAX_HELPER_SETS).collect();

        for &k in &self.order {
            for with in [true, false] {
                if chosen.len() >= MAX_HELPER_SETS || chosen.iter().any(|t| (t[k] > 0) == with) { continue; }
                chosen.extend(self.shares.iter()
                    .filter_map(|s| self.cheapest(s, with.then_some(k), (!with).then_some(k)))
                    .min_by_key(|t| (t.iter().sum::<usize>(), self.gives_up(t), t.clone())));
            }
        }

        while chosen.len() < MAX_HELPER_SETS && next.iter().any(|sets| !sets.is_empty()) {
            for sets in &mut next {
                let Some(Reverse((_, takes))) = sets.pop() else { continue };
                for dearer in self.an_exchange_dearer(&takes) {
                    if !reached.contains(&dearer) && self.pays(&dearer) {
                        sets.push(Reverse((self.gives_up(&dearer), dearer.clone())));
                        reached.insert(dearer);
                    }
                }
                if chosen.len() < MAX_HELPER_SETS { chosen.insert(takes); }
            }
        }
        let mut chosen: Vec<Takes> = chosen.into_iter().collect();
        chosen.sort_unstable();
        chosen.iter().map(|t| self.cards(t)).collect()
    }

    fn cards(&self, takes: &Takes) -> Vec<ObjectId> {
        self.kinds.iter().zip(takes).flat_map(|(k, &n)| &k.cards[..n]).copied().collect()
    }

    fn gives_up(&self, takes: &Takes) -> usize {
        takes.iter().zip(&self.rank).map(|(n, place)| n * place).sum()
    }

    /// Can the cards of `takes` pay for one of the shares?
    fn pays(&self, takes: &Takes) -> bool {
        let size: usize = takes.iter().sum();
        let mut used = vec![0; self.shares.first().map_or(0, |s| s.room.len())];
        for (k, &n) in takes.iter().enumerate().filter(|(_, &n)| n > 0) {
            for (set, used) in used.iter_mut().enumerate() { if self.colors[k] & !set == 0 { *used += n; } }
        }
        self.shares.iter().any(|s| s.size == size && used.iter().zip(&s.room).all(|(used, room)| used <= room))
    }

    /// The set that pays for `share` and gives up least, of those with a card
    /// of kind `with` and none of kind `without`: cards are added while the
    /// rest can still be paid for, the least given up first.
    fn cheapest(&self, share: &Share, with: Option<usize>, without: Option<usize>) -> Option<Takes> {
        let mut takes = vec![0; self.kinds.len()];
        let mut used = vec![0; share.room.len()];
        let mut left = share.size;
        for (k, forced) in with.into_iter().map(|k| (k, true)).chain(self.order.iter().map(|&k| (k, false))) {
            if left == 0 { break; }
            if Some(k) == without { continue; }
            let holds = |set: &usize| self.colors[k] & !set == 0;
            let room = (0..used.len()).filter(holds).map(|set| share.room[set] - used[set]).min().unwrap_or(0);
            let more = room.min(self.kinds[k].cards.len() - takes[k]).min(if forced { 1 } else { left });
            for set in (0..used.len()).filter(holds) { used[set] += more; }
            takes[k] += more;
            left -= more;
        }
        (left == 0 && with.is_none_or(|k| takes[k] > 0)).then_some(takes)
    }

    /// The sets that differ from `takes` by one card given up for one that
    /// ranks higher, the next with a card left of those with some colors;
    /// not all of them pay. Every set that pays for a share is reached this
    /// way from the cheapest that does, through sets that pay for it and
    /// give up less.
    fn an_exchange_dearer(&self, takes: &Takes) -> Vec<Takes> {
        let mut out = Vec::new();
        for (k, _) in takes.iter().enumerate().filter(|(_, &n)| n > 0) {
            let mut seen: Vec<usize> = Vec::new();
            for &to in &self.order[self.rank[k] + 1..] {
                if takes[to] == self.kinds[to].cards.len() || seen.contains(&self.colors[to]) { continue; }
                seen.push(self.colors[to]);
                let mut dearer = takes.clone();
                dearer[k] -= 1;
                dearer[to] += 1;
                out.push(dearer);
            }
        }
        out
    }
}

/// The total generic mana in `cost`.
fn generic_total(cost: &ManaCost) -> u32 {
    cost.components.iter().map(|c| if let C::Generic(n) = c { *n } else { 0 }).sum()
}

/// The mana and other symbols in `cost`, X not counted for what it stands
/// for.
pub(super) fn total_pips(cost: &ManaCost) -> u32 {
    cost.components.iter().map(|c| if let C::Generic(n) = c { *n } else { 1 }).sum()
}

/// `cost` with `by` less generic mana, or none when it has no more than
/// that. Delve and improvise pay for no other symbol.
fn less_generic(cost: &ManaCost, mut by: u32) -> ManaCost {
    let mut left = cost.clone();
    left.components.retain_mut(|c| {
        let C::Generic(n) = c else { return true };
        let paid = by.min(*n);
        by -= paid;
        *n -= paid;
        paid == 0 || *n > 0
    });
    left
}

/// `cost` without one `symbol`, the first of them.
fn less_symbol(cost: &ManaCost, symbol: C) -> ManaCost {
    let mut left = cost.clone();
    left.components.remove(cost.components.iter().position(|c| *c == symbol).expect("the cost has it"));
    left
}

/// The ways `creatures`, all of them tapped, can pay part of `cost`: what
/// each pays for, and the cost that is left. Each creature pays for {1} or
/// for one mana of a color it has (CR 702.51b), and never for more than the
/// cost asks. One way is listed for each cost that can be left, the first in
/// the order of [`crate::engine::convoke_eligible_payments`] by creature;
/// which of the creatures pays for which symbol changes nothing that happens
/// later.
///
/// A creature pays for any symbol that has its color: a hybrid symbol is of
/// both its colors, and a Phyrexian one is colored too (CR 107.4e, 107.4f).
/// The {2} of {2/W} is left for mana to pay, though [`check_action`] allows
/// creatures to: no card with convoke has such a cost.
fn convoke_payments(
    state: &GameState, creatures: &[ObjectId], cost: &ManaCost,
) -> Vec<(Vec<ConvokePayment>, ManaCost)> {
    let mut ways = vec![(Vec::new(), cost.clone())];
    for &id in creatures {
        let options = state.characteristics_view(id)
            .map(|c| crate::engine::convoke_eligible_payments(&c))
            .unwrap_or_else(|| vec![ConvokePayment::Generic]);
        let mut next: Vec<(Vec<_>, ManaCost)> = Vec::new();
        for (paid, left) in &ways {
            for &payment in &options {
                for left in less_one_symbol(left, payment) {
                    if next.iter().any(|(_, seen)| *seen == left) { continue; }
                    let mut paid = paid.clone();
                    paid.push(payment);
                    next.push((paid, left));
                }
            }
        }
        ways = next;
    }
    ways
}

/// What can be left of `cost` once one creature's `payment` covers a symbol:
/// a cost for each symbol it can pay for, from the left. Alike symbols leave
/// the same.
fn less_one_symbol(cost: &ManaCost, payment: ConvokePayment) -> Vec<ManaCost> {
    match payment {
        ConvokePayment::Generic if generic_total(cost) == 0 => Vec::new(),
        ConvokePayment::Generic => vec![less_generic(cost, 1)],
        ConvokePayment::Color(paid) => cost.components.iter()
            .filter(|c| c.colors().iter().any(|c| c.to_mana() == paid))
            .map(|&c| less_symbol(cost, c)).collect(),
    }
}
