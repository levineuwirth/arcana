// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Which sets of creatures, artifacts and graveyard cards a spell with
//! convoke, improvise or delve is offered with (A8.1, audit L3-4;
//! Comprehensive Rules of November 6, 2026).
//!
//! The cards here are made for the test.

use std::collections::{BTreeMap, BTreeSet};

use arcana_core::actions::{Action, CastModifier, ConvokeAssignment, ConvokePayment, CostReductions, ManaAssignment, ManaPaymentPlan};
use arcana_core::effects::KeywordAbility as K;
use arcana_core::legal_actions::{casts_helped_by, check_action, helpers_to_cast, legal_actions};
use arcana_core::mana::{enumerate_payment_plans, ManaCost, ManaCostComponent, SpendContext};
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::{ActivatedAbilityDef, ActivationCost, ActivationZone, CardDefinition, CardRegistry, SpellAdditionalCost};
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetSelection};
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
    /// Give `id` an ability with {T} in its cost, on a card of its own.
    fn gains_a_tap_ability(&mut self, id: ObjectId) {
        let name = format!("Rock {}", self.reg.len());
        let name = self.reg.interner_mut().intern(&name);
        let chars = Characteristics { name, ..self.s.objects.get(id).unwrap().characteristics.clone() };
        let card = self.reg.register(CardDefinition::new(name, chars).with_activated_ability(ActivatedAbilityDef {
            text: "{T}: Nothing happens.".into(),
            cost: ActivationCost::tap_only(),
            target_requirements: Vec::new(),
            is_mana_ability: false,
            is_loyalty_ability: false,
            activation_zone: ActivationZone::Battlefield,
            is_instant_speed: true,
            face_gate: None,
            effect: |_, _, _| Vec::new(),
        }));
        self.s.objects.get_mut(id).unwrap().card_id = card;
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

/// What can be left of `cost` once each creature has paid: for {1}, or for
/// any symbol that has the color it pays (CR 107.4e, 702.51a). Nothing when
/// one of them finds no such symbol.
fn less(cost: &ManaCost, paid: &[ConvokePayment]) -> Vec<ManaCost> {
    let mut ways = vec![cost.clone()];
    for p in paid {
        let mut next: Vec<ManaCost> = Vec::new();
        for (way, at) in ways.iter().flat_map(|w| (0..w.components.len()).map(move |at| (w, at))) {
            let mut left = way.clone();
            match (way.components[at], p) {
                (ManaCostComponent::Generic(n), ConvokePayment::Generic) if n > 1 =>
                    left.components[at] = ManaCostComponent::Generic(n - 1),
                (ManaCostComponent::Generic(_), ConvokePayment::Generic) => { left.components.remove(at); }
                (c, ConvokePayment::Color(p)) if c.colors().iter().any(|c| c.to_mana() == *p) => { left.components.remove(at); }
                _ => continue,
            }
            if !next.contains(&left) { next.push(left); }
        }
        ways = next;
    }
    ways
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
            for plan in less(cost, &paid).iter()
                .flat_map(|left| enumerate_payment_plans(left, &t.s.player(0).mana_pool, 20, None, &ctx))
            {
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

/// What a cast takes: the creatures tapped, how much mana and how much life.
/// Which mana it is isn't convoke's to list.
type Paid = (Vec<ObjectId>, usize, u32);

/// Every way to pay for `spell` that [`check_action`] allows, with the fewest
/// creatures that pay generic mana in it. All there are have been tried: any
/// creatures, each for {1} or for a color it has, any part of the pool, and
/// life for up to `most_life` symbols.
fn every_legal_payment(
    t: &Table, spell: ObjectId, creatures: &[(ObjectId, ColorSet)], most_life: usize,
) -> BTreeMap<Paid, usize> {
    let pool = t.s.player(0).mana_pool.pool.len();
    let mut taps: Vec<Vec<ConvokeAssignment>> = vec![Vec::new()];
    for &(creature, colors) in creatures {
        let options: Vec<_> = std::iter::once(ConvokePayment::Generic)
            .chain(colors.iter().map(|c| ConvokePayment::Color(c.to_mana()))).collect();
        for set in taps.clone() {
            taps.extend(options.iter().map(|&payment| {
                let mut set = set.clone(); set.push(ConvokeAssignment { creature, payment }); set
            }));
        }
    }
    let mut legal = BTreeMap::new();
    for taps in &taps {
        let generic = taps.iter().filter(|t| t.payment == ConvokePayment::Generic).count();
        for units in 0..1usize << pool {
            let units: Vec<usize> = (0..pool).filter(|i| units >> i & 1 == 1).collect();
            for life in 0..=most_life {
                let action = Action::CastSpell {
                    object_id: spell,
                    targets: TargetSelection::new(),
                    modes: Vec::new(),
                    mana_payment: ManaPaymentPlan {
                        assignments: units.iter().map(|&pool_index| ManaAssignment { pool_index, cost_index: 0 }).collect(),
                        phyrexian_life_payments: vec![0; life],
                        ..ManaPaymentPlan::empty()
                    },
                    additional_costs: Vec::new(),
                    x_value: None,
                    cast_modifier: CastModifier::None,
                    cost_reductions: CostReductions {
                        convoke_taps: (!taps.is_empty()).then(|| taps.clone()), ..CostReductions::default()
                    },
                };
                if check_action(&t.s, &action, &t.reg).is_err() { continue; }
                let paid = (taps.iter().map(|t| t.creature).collect(), units.len(), 2 * life as u32);
                let fewest = legal.entry(paid).or_insert(generic);
                *fewest = generic.min(*fewest);
            }
        }
    }
    legal
}

/// A creature pays for any symbol that has one of its colors: a hybrid or
/// Phyrexian one as well as a plain one, and {2/W} as {W} (CR 107.4e, 107.4f,
/// 702.51a). For any creatures that are named, every way to pay that the
/// rules allow is found, and no other.
///
/// One thing the rules allow isn't found: creatures that pay for the {2} of
/// {2/W}, that is, more of them for generic mana than the cost has besides
/// (A1.5mu).
#[test]
fn creatures_pay_for_every_symbol_that_has_their_color() {
    use Color::{Black as B, Blue as U, White as W};
    use ManaColor as M;
    let costs = ["{1}{W}{U}", "{W/U}{W/U}", "{1}{W/U}{W/U}", "{W/U}{W}", "{W/U}{U/B}{B}", "{W/P}{U}", "{1}{W/U/P}{B}",
        "{W/P}{W/P}{W/U}", "{2/W}{1}", "{2/W}{2/U}", "{W/U}{C}"];
    let pools: [&[M]; 4] = [&[], &[M::White], &[M::Blue, M::Red], &[M::Black, M::Green, M::Colorless]];
    let (mut wrong, mut ways, mut not_found) = (Vec::new(), 0, BTreeSet::new());
    for cost in costs {
        for mana in pools {
            let mut t = Table::new();
            let creatures: Vec<_> = [&[W][..], &[U], &[W, U], &[B], &[]].iter()
                .map(|c| (t.creature(c), set_of(c))).collect();
            let spell = t.card(Zone::Hand(0), TypeLine::INSTANT, &[], cost, vec![K::Convoke]);
            t.mana(mana);
            let printed = ManaCost::parse(cost).unwrap().components;
            let life = printed.iter().filter(|c| matches!(c,
                ManaCostComponent::PhyrexianColored(_) | ManaCostComponent::PhyrexianHybrid(..))).count();
            let generic: usize = printed.iter().map(|c| if let ManaCostComponent::Generic(n) = c { *n as usize } else { 0 }).sum();

            let legal = every_legal_payment(&t, spell, &creatures, life + 1);
            let ids: Vec<_> = creatures.iter().map(|c| c.0).collect();
            let mut found: BTreeSet<Paid> = BTreeSet::new();
            for set in subsets(&ids, 9) {
                found.extend(t.helped_by(spell, &set).iter().map(Cast::takes).map(|(_, set, units, life)| (set, units.len(), life)));
            }
            let expected: BTreeSet<Paid> = legal.iter().filter(|(_, &taps)| taps <= generic).map(|(p, _)| p.clone()).collect();
            if expected.len() < legal.len() { not_found.insert(cost); }
            let missing = expected.difference(&found).count();
            if missing > 0 { wrong.push(format!("{cost} with {mana:?}: {missing} of {} ways aren't found", expected.len())); }
            let extra: Vec<_> = found.difference(&expected).collect();
            assert!(extra.is_empty(), "{cost} with {mana:?}: found and not legal: {extra:?}");
            ways += found.len();
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
    assert_eq!(not_found.into_iter().collect::<Vec<_>>(), ["{2/W}{1}", "{2/W}{2/U}"], "the {{2}} of {{2/W}}");
    assert!(ways > 300, "only {ways} ways to pay");
}

/// {W/U}{W/U} is cast with a white and a blue creature. Each symbol is paid
/// once: not by three creatures, nor twice by one that is white and blue.
#[test]
fn a_hybrid_symbol_is_paid_once() {
    use Color::{Blue as U, Red as R, White as W};
    let mut t = Table::new();
    let [white, blue, other, both] = [&[W][..], &[U], &[W], &[W, U]].map(|c| t.creature(c));
    for c in [&[R][..], &[]] { t.creature(c); }
    let spell = t.card(Zone::Hand(0), TypeLine::INSTANT, &[], "{W/U}{W/U}", vec![K::Convoke]);
    let mut sets = listed_sets(&t, spell, None);
    sets.sort_unstable();
    assert_eq!(sets, [[white, blue], [white, other], [white, both], [blue, other], [blue, both], [other, both]]);

    let cast = legal_actions(&t.s, &t.reg).into_iter().find(|a| matches!(a,
        Action::CastSpell { object_id, cost_reductions: r, .. } if *object_id == spell
            && r.convoke_taps.iter().flatten().map(|t| t.creature).eq([white, blue]))).expect("a white and a blue creature");
    let paid_by = |taps: &[(ObjectId, Color)]| {
        let mut cast = cast.clone();
        let Action::CastSpell { cost_reductions, .. } = &mut cast else { unreachable!() };
        cost_reductions.convoke_taps = Some(taps.iter()
            .map(|&(creature, c)| ConvokeAssignment { creature, payment: ConvokePayment::Color(c.to_mana()) }).collect());
        check_action(&t.s, &cast, &t.reg)
    };
    assert_eq!(paid_by(&[(white, W), (blue, U)]), Ok(()));
    for bad in [&[(white, W), (blue, U), (other, W)][..], &[(both, W), (both, U)], &[(both, W)]] {
        assert!(paid_by(bad).is_err(), "{bad:?}");
    }

    let s = arcana_core::engine::step(t.s.clone(), cast.clone(), &t.reg).0;
    assert_eq!(s.stack_size(), 1);
    let tapped = |id| s.objects.get(id).unwrap().is_tapped();
    assert_eq!([white, blue, other, both].map(tapped), [true, true, false, false]);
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

/// The set of cards each listed cast of `spell` with this X taps or exiles.
fn listed_sets(t: &Table, spell: ObjectId, x: Option<u32>) -> Vec<Vec<ObjectId>> {
    let mut sets: Vec<Vec<ObjectId>> = t.casts(spell).iter().filter(|c| c.x == x).map(|c| c.takes().1).collect();
    sets.dedup();
    sets
}

/// What the capped list holds, against every set there is. `cards` are
/// unlike each other and sorted by what the player gives up, the least
/// first. Returns how many sets pay and how many are listed.
fn check_the_choice(t: &Table, spell: ObjectId, x: Option<u32>, cards: &[ObjectId], what: &str) -> (usize, usize) {
    let mut by_id = cards.to_vec();
    by_id.sort_unstable();
    let paying: Vec<_> = subsets(&by_id, 99).into_iter()
        .filter(|set| t.helped_by(spell, set).iter().any(|c| c.x == x)).collect();
    let listed = listed_sets(t, spell, x);
    assert_eq!(listed.len(), paying.len().min(256), "{what}: {} sets pay", paying.len());
    // Sets that pay, each once and in the order of the whole list.
    let mut all = paying.iter();
    for set in &listed { assert!(all.any(|p| p == set), "{what}: {set:?} doesn't pay, or is out of order"); }

    let gives_up = |set: &[ObjectId]| -> usize { set.iter().map(|c| cards.iter().position(|o| o == c).unwrap()).sum() };
    let least = |of: &mut dyn Iterator<Item = &Vec<ObjectId>>| of.map(|s| gives_up(s)).min();
    for &c in cards {
        for with in [true, false] {
            assert_eq!(paying.iter().any(|s| s.contains(&c) == with), listed.iter().any(|s| s.contains(&c) == with),
                "{what}: card {c} is never {}", if with { "in a set" } else { "left out" });
        }
    }
    for n in 0..=cards.len() {
        let of_n = |sets: &[Vec<ObjectId>]| -> Vec<Vec<ObjectId>> { sets.iter().filter(|s| s.len() == n).cloned().collect() };
        let (paying, listed) = (of_n(&paying), of_n(&listed));
        assert_eq!(least(&mut paying.iter()), least(&mut listed.iter()), "{what}: the least given up with {n} cards");
        // One that gives up more than a set left out is there for one card
        // it has, or one it lacks.
        let Some(left_out) = least(&mut paying.iter().filter(|s| !listed.contains(s))) else { continue };
        for set in listed.iter().filter(|s| gives_up(s) > left_out) {
            let for_a_card = cards.iter().any(|c| {
                let same = |s: &&Vec<ObjectId>| s.contains(c) == set.contains(c);
                least(&mut paying.iter().filter(same)) == Some(gives_up(set))
            });
            assert!(for_a_card, "{what}: {set:?} gives up more than one left out");
        }
    }
    (paying.len(), listed.len())
}

/// Eleven different creatures have thousands of sets. A cast is listed with
/// 256 of them for each X: every number of creatures, each creature in one
/// and out of one, and else those that give up least, which are creatures
/// that can't attack this turn and then the weakest.
#[test]
fn at_most_256_sets_of_creatures_are_listed_for_each_x() {
    use Color::{Green as G, Red as R, White as W};
    use ManaColor as M;
    let boards: [(&str, &[M], bool, Phase, Step); 9] = [
        ("{2}{R}{R}", &[M::Red, M::Red, M::Green, M::Green], true, Phase::PreCombatMain, Step::Main),
        ("{3}{R}{G}{W}", &[M::Red], true, Phase::Combat, Step::BeginCombat),
        ("{5}{R}{R}{R}", &[M::Green, M::Green], true, Phase::PostCombatMain, Step::Main),
        ("{8}{R}", &[], false, Phase::PreCombatMain, Step::Main),
        ("{3}{G}{G}", &[M::White], true, Phase::PreCombatMain, Step::Main),
        ("{X}{G}{G}", &[M::Green, M::White], true, Phase::PreCombatMain, Step::Main),
        ("{3}{R/G}{R/G}{W}", &[M::Red], true, Phase::PreCombatMain, Step::Main),
        ("{4}{G/W}{R/W}{G}", &[], true, Phase::PreCombatMain, Step::Main),
        ("{3}{R/P}{2/G}{R/W}", &[M::Red, M::Green], true, Phase::PreCombatMain, Step::Main),
    ];
    let mut capped = 0;
    for (i, (cost, mana, mine, phase, step)) in boards.into_iter().enumerate() {
        let mut t = Table::new();
        // Colors, power, and whether it came this turn.
        let board: [(&[Color], i32, bool); 11] = [
            (&[R], 5, false), (&[G], 3, true), (&[], 1, false), (&[R, G], 2, true), (&[W], 0, false), (&[G], 6, false),
            (&[], 4, true), (&[R], 7, true), (&[G, W], 8, false), (&[W], 9, true), (&[R], 10, false),
        ];
        let mut creatures: Vec<(bool, i32, ObjectId)> = board.iter().map(|&(colors, power, sick)| {
            let id = t.creature(colors);
            let obj = t.s.objects.get_mut(id).unwrap();
            obj.characteristics.power = Some(PtValue::Fixed(power));
            obj.status.summoning_sick = sick;
            let before_attacks = mine && phase != Phase::PostCombatMain;
            (before_attacks && !sick, power, id)
        }).collect();
        creatures.sort_unstable();
        let spell = t.card(Zone::Hand(0), TypeLine::INSTANT, &[], cost, vec![K::Convoke]);
        t.mana(mana);
        t.s.turn.active_player = if mine { 0 } else { 1 };
        t.s.turn.phase = phase;
        t.s.turn.step = step;
        let cards: Vec<_> = creatures.iter().map(|c| c.2).collect();
        let xs: Vec<Option<u32>> = if cost.starts_with("{X}") { vec![Some(0), Some(4), Some(7), Some(11)] } else { vec![None] };
        for x in xs {
            let (pay, listed) = check_the_choice(&t, spell, x, &cards, &format!("board {i}, {cost}, X = {x:?}"));
            assert!(pay > 0);
            capped += usize::from(listed < pay);
        }
    }
    assert!(capped >= 8, "only {capped} lists were cut");
}

/// The same for cards exiled for delve, those with a use in the graveyard
/// last, and for artifacts tapped for improvise, those with a {T} ability
/// last.
#[test]
fn at_most_256_sets_are_listed_for_delve_and_improvise() {
    for (keyword, cost) in [(K::Delve, "{5}{U}"), (K::Delve, "{X}{U}"), (K::Improvise, "{4}{U}"), (K::Improvise, "{9}")] {
        let mut t = Table::new();
        let mut cards: Vec<(bool, u32, ObjectId)> = Vec::new();
        for i in 0..11u32 {
            let (useful, value) = (i % 3 == 1, (i * 7) % 11);
            let printed = format!("{{{value}}}");
            let id = if keyword == K::Delve {
                let keywords = if useful { vec![K::Flashback(ManaCost::parse("{9}").unwrap())] } else { Vec::new() };
                t.card(Zone::Graveyard(0), TypeLine::INSTANT, &[], &printed, keywords)
            } else {
                let id = t.card(Zone::Battlefield, ARTIFACT, &[], &printed, Vec::new());
                if useful { t.gains_a_tap_ability(id); }
                id
            };
            cards.push((useful, value, id));
        }
        cards.sort_unstable();
        let spell = t.card(Zone::Hand(0), TypeLine::INSTANT, &[], cost, vec![keyword.clone()]);
        t.mana(&[ManaColor::Blue, ManaColor::Blue, ManaColor::Red]);
        let ids: Vec<_> = cards.iter().map(|c| c.2).collect();
        let xs = if cost.starts_with("{X}") { vec![Some(1), Some(6)] } else { vec![None] };
        let counts: Vec<_> = xs.into_iter()
            .map(|x| check_the_choice(&t, spell, x, &ids, &format!("{keyword:?} {cost}, X = {x:?}"))).collect();
        assert!(counts.iter().any(|&(pay, listed)| pay > listed) || cost == "{9}", "{keyword:?} {cost}: {counts:?}");
    }
}

/// With so many cards that the cheapest sets hold only a few of them, each
/// card is still in one set and out of another, and every number of cards
/// is listed. With more cards than sets, the numbers come first and then the
/// cards that are given up most easily.
#[test]
fn a_large_board_keeps_every_card_and_every_number() {
    for n in [40, 300] {
        let mut t = Table::new();
        let cards: Vec<_> = (0..n).map(|i| {
            t.card(Zone::Graveyard(0), TypeLine::INSTANT, &[], &format!("{{{}}}", i + 1), Vec::new())
        }).collect();
        let spell = t.card(Zone::Hand(0), TypeLine::SORCERY, &[], "{6}{U}", vec![K::Delve]);
        t.mana(&[ManaColor::Blue; 7]);
        let sets = listed_sets(&t, spell, None);
        assert_eq!(sets.len(), 256);
        for number in 0..=6 { assert!(sets.iter().any(|s| s.len() == number), "{n} cards: no set of {number}"); }
        let kept = if n == 40 { 40 } else { 240 };
        for c in &cards[..kept] {
            assert!(sets.iter().any(|s| s.contains(c)) && sets.iter().any(|s| !s.contains(c)), "{n} cards: {c}");
        }
    }

    // Only the two strongest creatures can pay for {G}{G}, so they are in
    // every set, and each of the others is in one and out of one.
    let mut t = Table::new();
    let creatures: Vec<_> = (0..40).map(|i| {
        let id = t.creature(if i < 2 { &[Color::Green] } else { &[] });
        t.s.objects.get_mut(id).unwrap().characteristics.power = Some(PtValue::Fixed(50 - i));
        id
    }).collect();
    let spell = t.card(Zone::Hand(0), TypeLine::INSTANT, &[], "{4}{G}{G}", vec![K::Convoke]);
    let sets = listed_sets(&t, spell, None);
    assert_eq!(sets.len(), 256);
    for (i, c) in creatures.iter().enumerate() {
        assert!(sets.iter().any(|s| s.contains(c)), "creature {i} is in no set");
        assert_eq!(sets.iter().any(|s| !s.contains(c)), i >= 2, "creature {i}");
    }
}

/// Creatures of one kind are listed once while they are the same on the
/// battlefield, and each for itself when one is damaged, attacking or has a
/// counter. Whichever is listed, the other may be named.
#[test]
fn creatures_unlike_on_the_battlefield_are_both_listed() {
    let singles = |t: &Table, spell| {
        let mut sets: Vec<_> = listed_sets(t, spell, None).into_iter().filter(|s| s.len() == 1).collect();
        sets.sort_unstable();
        sets
    };
    let mut t = Table::new();
    let first = t.creature(&[Color::Red]);
    let second = t.twin(first);
    let spell = t.card(Zone::Hand(0), TypeLine::INSTANT, &[], "{1}", vec![K::Convoke]);
    assert_eq!(singles(&t, spell), [[first]], "one of two that are the same");
    assert_eq!(t.helped_by(spell, &[second]).len(), 1);
    let whole = t.s.clone();
    t.s.objects.get_mut(second).unwrap().damage_marked = 1;
    assert_eq!(singles(&t, spell), [[first], [second]], "one is damaged");
    t.s = whole.clone();
    t.s.objects.get_mut(second).unwrap().counters.insert(arcana_core::types::CounterKind::PlusOnePlusOne, 1);
    assert_eq!(singles(&t, spell), [[first], [second]], "one has a counter");
    t.s = whole;
    let mut combat = arcana_core::combat::CombatState::new();
    combat.attackers.push(arcana_core::combat::AttackerInfo {
        object_id: second, defending_player: 1, defending_planeswalker: None, blocked_by: Vec::new(), is_blocked: false,
    });
    t.s.combat = Some(combat);
    t.s.turn.phase = Phase::Combat;
    t.s.turn.step = Step::DeclareBlockers;
    assert_eq!(singles(&t, spell), [[first], [second]], "one is attacking");
}
