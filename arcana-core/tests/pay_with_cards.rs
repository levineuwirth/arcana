// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Which sets of creatures, artifacts and graveyard cards a spell with
//! convoke, improvise or delve is offered with (A8.1, audit L3-4;
//! Comprehensive Rules of November 6, 2026).
//!
//! The cards here are made for the test.

use arcana_core::actions::{Action, ConvokePayment, ManaPaymentPlan};
use arcana_core::effects::KeywordAbility as K;
use arcana_core::legal_actions::{casts_helped_by, check_action, helpers_to_cast, legal_actions};
use arcana_core::mana::{enumerate_payment_plans, ManaCost, ManaCostComponent, SpendContext};
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAdditionalCost};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{Color, ColorSet, ManaColor, PtValue, TypeLine};
use arcana_core::zones::Zone;

const CREATURE: u16 = TypeLine::CREATURE;
const ARTIFACT: u16 = TypeLine::ARTIFACT;

fn set_of(colors: &[Color]) -> ColorSet {
    colors.iter().fold(ColorSet::default(), |set, &c| set | ColorSet::from(c))
}

struct Table { reg: CardRegistry, s: GameState }

impl Table {
    /// Player 0's first main phase, with nothing out.
    fn new() -> Self {
        let mut s = GameState::new(2, 7);
        s.turn.turn_number = 3;
        s.turn.phase = Phase::PreCombatMain;
        s.turn.step = Step::Main;
        s.priority.give_to(0);
        Table { reg: CardRegistry::new(), s }
    }
    /// A new card of player 0's in `zone`, unlike every other.
    fn card(&mut self, zone: Zone, types: u16, colors: &[Color], cost: &str, keywords: Vec<K>) -> ObjectId {
        let name = format!("Card {}", self.reg.len());
        let name = self.reg.interner_mut().intern(&name);
        let creature = types & CREATURE != 0;
        let chars = Characteristics {
            name,
            types: TypeLine(types),
            colors: set_of(colors),
            mana_cost: Some(ManaCost::parse(cost).unwrap()),
            keywords,
            power: creature.then_some(PtValue::Fixed(2)),
            toughness: creature.then_some(PtValue::Fixed(2)),
            ..Default::default()
        };
        let card = self.reg.register(CardDefinition::new(name, chars.clone()));
        let id = self.s.allocate_object_id();
        self.s.objects.insert(GameObject::new(id, 0, zone, card, chars));
        id
    }
    fn creature(&mut self, colors: &[Color]) -> ObjectId { self.card(Zone::Battlefield, CREATURE, colors, "{1}", Vec::new()) }
    /// Another copy of `of`, where it is.
    fn twin(&mut self, of: ObjectId) -> ObjectId {
        let twin = self.s.objects.get(of).unwrap().clone();
        let id = self.s.allocate_object_id();
        self.s.objects.insert(GameObject::new(id, 0, twin.zone, twin.card_id, twin.characteristics));
        id
    }
    fn mana(&mut self, colors: &[ManaColor]) {
        for &c in colors { self.s.player_mut(0).mana_pool.add_mana(c, 1, 0); }
    }
    /// The casts of `spell` on offer: what is tapped or exiled for it, and
    /// its payment.
    fn casts(&self, spell: ObjectId) -> Vec<Cast> { Self::of(spell, legal_actions(&self.s, &self.reg)) }
    /// The casts of `spell` that tap or exile exactly `cards`, each legal.
    fn helped_by(&self, spell: ObjectId, cards: &[ObjectId]) -> Vec<Cast> {
        let casts = casts_helped_by(&self.s, &self.reg, spell, cards);
        for a in &casts { assert_eq!(check_action(&self.s, a, &self.reg), Ok(()), "{a:?}"); }
        Self::of(spell, casts)
    }
    fn of(spell: ObjectId, actions: Vec<Action>) -> Vec<Cast> {
        actions.into_iter().filter_map(|a| match a {
            Action::CastSpell { object_id, mana_payment, x_value, cost_reductions: r, .. } if object_id == spell => Some(Cast {
                x: x_value,
                creatures: r.convoke_taps.map(|t| t.iter().map(|t| (t.creature, t.payment)).collect()),
                cards: r.delve_exiles.or(r.improvise_taps),
                plan: mana_payment,
            }),
            _ => None,
        }).collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Cast {
    x: Option<u32>,
    creatures: Option<Vec<(ObjectId, ConvokePayment)>>,
    cards: Option<Vec<ObjectId>>,
    plan: ManaPaymentPlan,
}

impl Cast {
    /// What happens when it is cast: what is tapped or exiled, the units of
    /// mana spent and the life paid.
    fn takes(&self) -> (Option<u32>, Vec<ObjectId>, Vec<usize>, u32) {
        let mut cards: Vec<_> = self.creatures.iter().flatten().map(|c| c.0)
            .chain(self.cards.iter().flatten().copied()).collect();
        let mut units: Vec<_> = self.plan.assignments.iter().map(|a| a.pool_index).collect();
        cards.sort_unstable();
        units.sort_unstable();
        (self.x, cards, units, self.plan.life_paid())
    }
}

/// Every subset of at most `most` of `from`, the first member varying
/// slowest and left out first.
fn subsets(from: &[ObjectId], most: usize) -> Vec<Vec<ObjectId>> {
    let Some((&first, rest)) = from.split_first() else { return vec![Vec::new()] };
    let mut out = subsets(rest, most);
    if most > 0 {
        out.extend(subsets(rest, most - 1).into_iter().map(|mut s| { s.insert(0, first); s }));
    }
    out
}

/// `cost` less what these creatures pay for, or nothing when it doesn't ask
/// for that much of a kind.
fn less(cost: &ManaCost, paid: &[ConvokePayment]) -> Option<ManaCost> {
    let mut left = cost.clone();
    for p in paid {
        let at = left.components.iter().position(|c| match (c, p) {
            (ManaCostComponent::Generic(_), ConvokePayment::Generic) => true,
            (ManaCostComponent::Colored(c), ConvokePayment::Color(p)) => c.to_mana() == *p,
            _ => false,
        })?;
        match &mut left.components[at] {
            ManaCostComponent::Generic(n) if *n > 1 => *n -= 1,
            _ => { left.components.remove(at); }
        }
    }
    Some(left)
}

/// All casts there would be with one entry for each symbol a creature could
/// pay for: the list as it was, less its second entry for tapping nothing.
fn every_assignment(t: &Table, creatures: &[(ObjectId, ColorSet)], cost: &ManaCost) -> Vec<Cast> {
    let ctx = SpendContext::for_spell(TypeLine(TypeLine::INSTANT), ColorSet::default());
    let ids: Vec<_> = creatures.iter().map(|c| c.0).collect();
    let mut out = Vec::new();
    for set in subsets(&ids, 99) {
        let mut assignments = vec![Vec::new()];
        for id in &set {
            let colors = creatures.iter().find(|c| c.0 == *id).unwrap().1;
            let options: Vec<_> = std::iter::once(ConvokePayment::Generic)
                .chain(colors.iter().map(|c| ConvokePayment::Color(c.to_mana()))).collect();
            assignments = assignments.iter().flat_map(|a: &Vec<_>| options.iter().map(move |&o| {
                let mut a = a.clone(); a.push(o); a
            })).collect();
        }
        for paid in assignments {
            let Some(left) = less(cost, &paid) else { continue };
            for plan in enumerate_payment_plans(&left, &t.s.player(0).mana_pool, 20, None, &ctx) {
                let creatures = (!set.is_empty()).then(|| set.iter().copied().zip(paid.iter().copied()).collect());
                out.push(Cast { x: None, creatures, cards: None, plan });
            }
        }
    }
    out
}

/// Which symbol each creature pays for changes nothing that happens later.
/// The list is the full one less every entry that taps, spends and pays the
/// same as an earlier one, in the same order (CR 702.51b).
#[test]
fn a_cast_is_listed_once_whatever_each_creature_pays_for() {
    use Color::{Green as G, Red as R, White as W};
    let boards: [(&str, &[&[Color]], &[ManaColor]); 9] = [
        ("{2}{R}{R}", &[&[R], &[R], &[R], &[R], &[R]], &[]),
        ("{2}{R}{R}", &[&[R], &[G], &[R, G], &[]], &[ManaColor::Red, ManaColor::Green]),
        ("{1}{R}{G}{W}", &[&[R, G], &[G, W], &[R, W], &[R, G, W]], &[ManaColor::White, ManaColor::Red]),
        ("{3}{G}", &[&[G], &[G], &[]], &[ManaColor::Green, ManaColor::Red, ManaColor::Red]),
        ("{R}{R}{R}", &[&[R], &[G], &[R]], &[ManaColor::Red, ManaColor::Red]),
        ("{4}", &[&[R], &[G], &[]], &[ManaColor::Red, ManaColor::Green]),
        ("{2}{R/G}{R}", &[&[R], &[G], &[R, G]], &[ManaColor::Red, ManaColor::Green, ManaColor::Red]),
        ("{2}{R/P}{G}", &[&[R], &[G], &[]], &[ManaColor::Red, ManaColor::Green]),
        ("{R}", &[&[G]], &[ManaColor::Red]),
    ];
    let mut dropped = 0;
    for (cost, colors, mana) in boards {
        let mut t = Table::new();
        let creatures: Vec<_> = colors.iter().map(|c| (t.creature(c), set_of(c))).collect();
        let spell = t.card(Zone::Hand(0), TypeLine::INSTANT, &[], cost, vec![K::Convoke]);
        t.mana(mana);
        let full = every_assignment(&t, &creatures, &ManaCost::parse(cost).unwrap());
        let mut once: Vec<Cast> = Vec::new();
        for c in &full {
            // The payments of a cast that taps nothing are not this rule's.
            if c.creatures.is_none() || !once.iter().any(|o| o.takes() == c.takes()) { once.push(c.clone()); }
        }
        assert!(!once.is_empty(), "{cost}: nothing can be cast");
        assert_eq!(t.casts(spell), once, "{cost} with {colors:?} and {mana:?}");
        dropped += full.len() - once.len();
    }
    assert!(dropped > 100, "only {dropped} repeats in the boards");
}

/// A cast with nothing tapped is the plain cast, and is listed once.
#[test]
fn tapping_nothing_is_not_a_second_cast() {
    for (keyword, types) in [(K::Convoke, CREATURE), (K::Improvise, ARTIFACT)] {
        let mut t = Table::new();
        for _ in 0..2 { t.card(Zone::Battlefield, types, &[], "{1}", Vec::new()); }
        let spell = t.card(Zone::Hand(0), TypeLine::INSTANT, &[], "{2}", vec![keyword.clone()]);
        t.mana(&[ManaColor::Red; 2]);
        let casts = t.casts(spell);
        // None, either one with one mana, and both.
        assert_eq!(casts.iter().map(|c| c.takes().1.len()).collect::<Vec<_>>(), [0, 1, 1, 2], "{keyword:?}: {casts:#?}");
        assert!(casts[0].creatures.is_none() && casts[0].cards.is_none(), "{keyword:?}");
    }
}

/// Any set of creatures may be named, one of several alike as well, and
/// gets every cast on which exactly those are tapped (A8.1, audit L3-4).
#[test]
fn any_creatures_may_be_named() {
    use Color::{Green as G, Red as R};
    let mut t = Table::new();
    let red = t.creature(&[R]);
    let creatures = [red, t.twin(red), t.creature(&[G]), t.creature(&[R, G]), t.twin(red)];
    let colors: Vec<_> = [&[R][..], &[R], &[G], &[R, G], &[R]].iter().map(|c| set_of(c)).collect();
    let tapped = t.creature(&[R]);
    t.s.objects.get_mut(tapped).unwrap().status.tapped = true;
    let spell = t.card(Zone::Hand(0), TypeLine::INSTANT, &[], "{1}{R}{R}{G}", vec![K::Convoke]);
    t.mana(&[ManaColor::Red, ManaColor::Green]);
    assert_eq!(helpers_to_cast(&t.s, &t.reg, spell), creatures);

    let cost = ManaCost::parse("{1}{R}{R}{G}").unwrap();
    let full = every_assignment(&t, &creatures.iter().copied().zip(colors).collect::<Vec<_>>(), &cost);
    let listed = t.casts(spell);
    let (mut unlisted, mut unpaid) = (0, 0);
    for set in subsets(&creatures, 9) {
        let mut once: Vec<Cast> = Vec::new();
        for c in full.iter().filter(|c| c.takes().1 == set) {
            if !once.iter().any(|o| o.takes() == c.takes()) { once.push(c.clone()); }
        }
        let mut backwards = set.clone();
        backwards.reverse();
        assert_eq!(t.helped_by(spell, &set), once, "{set:?}");
        assert_eq!(t.helped_by(spell, &backwards).len(), once.len(), "in any order: {set:?}");
        unpaid += usize::from(once.is_empty());
        unlisted += usize::from(!once.is_empty() && !listed.iter().any(|c| c.takes().1 == set));
    }
    assert!(unlisted > 5 && unpaid > 5, "{unlisted} sets are not listed, {unpaid} don't pay");

    let foreign = t.creature(&[R]);
    t.s.objects.get_mut(foreign).unwrap().controller = 1;
    for bad in [vec![red, red], vec![red, tapped], vec![red, foreign], vec![red, spell]] {
        assert!(t.helped_by(spell, &[red, creatures[1]]).len() == 1 && t.helped_by(spell, &bad).is_empty(), "{bad:?}");
    }
    // The other player has priority, and the spell isn't theirs.
    t.s.priority.give_to(1);
    assert!(t.helped_by(spell, &creatures[..2]).is_empty() && helpers_to_cast(&t.s, &t.reg, spell).is_empty());
}

/// A sorcery is no more castable for naming what pays, and a card that
/// another cost exiles can't be delved as well (CR 601.2h).
#[test]
fn naming_cards_keeps_the_other_rules() {
    let mut t = Table::new();
    let graveyard: Vec<_> = (0..4).map(|_| t.card(Zone::Graveyard(0), TypeLine::INSTANT, &[], "{1}", Vec::new())).collect();
    let spell = t.card(Zone::Hand(0), TypeLine::SORCERY, &[], "{2}{U}", vec![K::Delve]);
    t.mana(&[ManaColor::Blue]);
    assert_eq!(helpers_to_cast(&t.s, &t.reg, spell), graveyard);
    assert_eq!(t.helped_by(spell, &graveyard[2..]).len(), 1);
    assert!(t.helped_by(spell, &graveyard[1..]).is_empty(), "delve pays for generic mana only");
    t.s.turn.phase = Phase::Beginning;
    t.s.turn.step = Step::Upkeep;
    assert!(t.helped_by(spell, &graveyard[2..]).is_empty() && helpers_to_cast(&t.s, &t.reg, spell).is_empty(), "in the upkeep");

    let mut t = Table::new();
    let graveyard: Vec<_> = (0..3).map(|_| t.card(Zone::Graveyard(0), TypeLine::INSTANT, &[], "{1}", Vec::new())).collect();
    let spell = t.card(Zone::Hand(0), TypeLine::SORCERY, &[], "{2}", vec![K::Delve]);
    let name = t.reg.interner_mut().intern("Exiling Spell");
    let chars = Characteristics { name, ..t.s.objects.get(spell).unwrap().characteristics.clone() };
    let def = CardDefinition::new(name, chars)
        .with_additional_cost(SpellAdditionalCost::exile_from_graveyard(ObjectFilter::default(), 1));
    t.s.objects.get_mut(spell).unwrap().card_id = t.reg.register(def);
    let casts = t.helped_by(spell, &graveyard[..2]);
    assert_eq!(casts.len(), 1, "the third card pays the other cost");
    assert!(t.helped_by(spell, &graveyard).is_empty());
}
