// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! What helps to pay for a spell besides mana: creatures tapped for convoke
//! (CR 702.51), artifacts tapped for improvise (702.126) and cards exiled
//! from the graveyard for delve (702.66).

use super::*;
use crate::actions::{ConvokeAssignment, ConvokePayment, CostReductions};
use crate::effects::KeywordAbility;
use crate::mana::{ManaCost, ManaCostComponent as C};
use crate::types::{CardId, Color};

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

    /// The sets of at most `most` of `helpers` to offer, that of none first.
    /// Of cards that are alike for this, a set takes those with the lowest
    /// ids.
    pub(super) fn sets(self, state: &GameState, helpers: &[ObjectId], most: usize) -> Vec<Vec<ObjectId>> {
        if self == PaysWith::Convoke {
            enumerate_equivalence_subsets(helpers, most, usize::MAX, |&id| convoke_creature_key(state, id))
        } else {
            enumerate_equivalence_subsets(helpers, most, usize::MAX, |&id| object_equivalence_key(state, id))
        }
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

/// The ways `creatures`, all of them tapped, can pay part of `cost`: what
/// each pays for, and the cost that is left. Each creature pays for {1} or
/// for one mana of a color it has (CR 702.51b), and never for more than the
/// cost asks. One way is listed for each cost that can be left, the first in
/// the order of [`crate::engine::convoke_eligible_payments`] by creature;
/// which of the creatures pays for which symbol changes nothing that happens
/// later.
///
/// Creatures pay for generic and colored symbols only. A hybrid, Phyrexian,
/// colorless or snow symbol is left for mana to pay.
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
                let Some(left) = less_one_symbol(left, payment) else { continue };
                if next.iter().any(|(_, seen)| *seen == left) { continue; }
                let mut paid = paid.clone();
                paid.push(payment);
                next.push((paid, left));
            }
        }
        ways = next;
    }
    ways
}

/// `cost` without what one creature's `payment` covers, from the left.
/// `None` when it asks for nothing of the kind.
fn less_one_symbol(cost: &ManaCost, payment: ConvokePayment) -> Option<ManaCost> {
    let at = cost.components.iter().position(|c| match (c, payment) {
        (C::Generic(n), ConvokePayment::Generic) => *n > 0,
        (C::Colored(c), ConvokePayment::Color(paid)) => c.to_mana() == paid,
        _ => false,
    })?;
    let mut left = cost.clone();
    match &mut left.components[at] {
        C::Generic(n) if *n > 1 => *n -= 1,
        _ => { left.components.remove(at); }
    }
    Some(left)
}

/// Creatures with the same key are alike to tap for convoke: the same card,
/// colors and keywords.
fn convoke_creature_key(state: &GameState, id: ObjectId) -> (CardId, Vec<Color>, Vec<KeywordAbility>) {
    let (card, keywords) = object_equivalence_key(state, id);
    let colors = state.characteristics_view(id).map(|c| c.colors.iter().collect()).unwrap_or_default();
    (card, colors, keywords)
}
