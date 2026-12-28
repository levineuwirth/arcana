// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Casting a spell: every way to cast a card, and the one builder that turns
//! a way into the casts on offer (audit L3-3).
//!
//! A way of casting is a [`CastModifier`]. It says which face of the card is
//! cast ([`CastModifier::face`]), from where ([`castable_from_there`]) and
//! for what cost ([`SpellFace::base_costs`]). Everything else is the same for
//! all of them and is asked in one place, of the face being cast (CR 709.3a,
//! 712.8c, 716.3a): whether the cast is permitted and timely ([`CastWindow::offer`]),
//! and its modes, X, additional costs, cost changes, what is tapped or exiled
//! to pay, payment and targets ([`cast_variants`]).
//! [`super::check`] judges a cast with the same functions.

use std::borrow::Cow;
use std::cell::{LazyCell, OnceCell};

use super::*;
use super::pay_with::PaysWith;
use crate::actions::{AdditionalCostPayment, CastFace, CastModifier, CostReductions, ManaPaymentPlan};
use crate::collections::HashSet;
use crate::effects::KeywordAbility;
use crate::mana::{ManaCost, ManaCostComponent};
use crate::objects::{Characteristics, GameObject};
use crate::registry::{AlternateFace, SpellAbilityDef};

/// A face of a card as a spell: which face, its characteristics and its
/// spell ability.
#[derive(Clone, Copy)]
pub(crate) struct SpellFace<'a> {
    pub obj: &'a GameObject,
    pub face: CastFace,
    pub chars: &'a Characteristics,
    pub ability: Option<&'a SpellAbilityDef>,
}

impl<'a> SpellFace<'a> {
    /// `obj`'s `face`, when the card has it and it is a spell; a land face
    /// is played, not cast. A split card's main face is its left half, not
    /// the two combined that it is off the stack (CR 709.3b, 709.4).
    pub(crate) fn of(obj: &'a GameObject, registry: &'a CardRegistry, face: CastFace) -> Option<Self> {
        let def = registry.get(obj.card_id);
        let other = def.and_then(|d| d.alternate_face.as_ref());
        let (chars, ability) = match face {
            CastFace::Main => (
                match def {
                    Some(d) if other.and_then(AlternateFace::as_split).is_some() => &d.base_characteristics,
                    _ => &obj.characteristics,
                },
                def.and_then(|d| d.spell_ability.as_ref()),
            ),
            _ => {
                let f = match face {
                    CastFace::SplitRight => other?.as_split(),
                    CastFace::Adventure => other?.as_adventure(),
                    CastFace::MdfcBack => other?.as_mdfc(),
                    CastFace::Main => unreachable!(),
                }?;
                (&f.characteristics, f.spell_ability.as_ref())
            }
        };
        (!chars.types.is_land()).then_some(SpellFace { obj, face, chars, ability })
    }

    /// The faces `obj` has as a spell (CR 709.3).
    pub(super) fn all(obj: &'a GameObject, registry: &'a CardRegistry) -> impl Iterator<Item = Self> {
        [CastFace::Main, CastFace::SplitRight, CastFace::Adventure, CastFace::MdfcBack].into_iter()
            .filter_map(move |face| Self::of(obj, registry, face))
    }

    /// Is this face what the card is where it is? Otherwise the card takes
    /// on the face's characteristics as it is cast.
    pub(crate) fn is_the_card(&self) -> bool { std::ptr::eq(self.chars, &self.obj.characteristics) }

    /// Its keywords: with every effect on them when it is what the card is,
    /// and otherwise those printed on the face.
    pub(crate) fn keywords(&self, state: &GameState) -> Vec<KeywordAbility> {
        if self.is_the_card() { state.effective_keywords(self.obj.id) } else { self.chars.keywords.clone() }
    }

    fn has_flash(&self, state: &GameState) -> bool {
        if self.is_the_card() {
            state.has_keyword(self.obj.id, &KeywordAbility::Flash)
        } else {
            self.chars.keywords.contains(&KeywordAbility::Flash)
        }
    }

    /// The card as this spell, for a rule about which spells may be cast.
    fn as_spell(&self, state: &GameState) -> Cow<'a, GameObject> {
        if self.is_the_card() || !state.some_rule_reads_the_spell() { return Cow::Borrowed(self.obj); }
        let mut spell = self.obj.clone();
        spell.characteristics = self.chars.clone();
        Cow::Owned(spell)
    }

    /// Is `player` past a limit on the spells they cast (Rule of Law)?
    pub(super) fn past_the_limit(&self, state: &GameState, player: PlayerId) -> bool {
        state.spell_cast_limit_reached(&self.as_spell(state), player)
    }

    /// What casting it this way costs, before additional costs and changes:
    /// nothing, an alternative cost, or its mana cost. Empty when there is
    /// no such cost, which can't be paid (CR 118.6). A card with several
    /// flashback costs may be cast for any (Snapcaster Mage on a card that
    /// has its own).
    pub(crate) fn base_costs(&self, state: &GameState, how: CastModifier) -> Cow<'a, [ManaCost]> {
        let card = || state.effective_keywords(self.obj.id).into_iter();
        match how {
            CastModifier::Flashback => card().filter_map(|k| match k {
                KeywordAbility::Flashback(cost) => Some(cost),
                _ => None,
            }).collect(),
            CastModifier::Madness => card().find_map(|k| match k {
                KeywordAbility::Madness(cost) => Some(cost),
                _ => None,
            }).into_iter().collect(),
            CastModifier::WithoutPayingManaCost { .. } => vec![ManaCost::default()].into(),
            _ => self.chars.mana_cost.as_slice().into(),
        }
    }

    /// What is added to a base cost, and what changes the total.
    pub(super) fn extra_costs(
        &self, state: &GameState, registry: &CardRegistry, player: PlayerId, keywords: &[KeywordAbility],
    ) -> ExtraCosts {
        ExtraCosts {
            kicker: kicker(keywords).cloned(),
            mandatory: mandatory_additional_cost_variants(state, registry, self.obj.id, self.chars, player),
            changes: cast_cost_delta(state, registry, self.obj.id, self.chars, player),
        }
    }
}

/// The least mana that pays `cost`, each Phyrexian symbol paid with life.
fn least_mana(cost: &ManaCost) -> usize {
    cost.components.iter().map(|c| match c {
        ManaCostComponent::Generic(n) => *n as usize,
        ManaCostComponent::PhyrexianColored(_) | ManaCostComponent::PhyrexianHybrid(..) => 0,
        _ => 1,
    }).sum()
}

/// The kicker cost among `keywords`. Multikicker is not modeled.
pub(crate) fn kicker(keywords: &[KeywordAbility]) -> Option<&ManaCost> {
    keywords.iter().find_map(|k| match k {
        KeywordAbility::Kicker(cost) => Some(cost),
        _ => None,
    })
}

/// What is added to a spell's mana cost or alternative cost, and what
/// changes the total (CR 601.2f, 118.9d).
pub(super) struct ExtraCosts {
    kicker: Option<ManaCost>,
    /// Each way to pay the mandatory additional costs; none when they can't
    /// be paid.
    mandatory: Vec<(ManaCost, Vec<AdditionalCostPayment>)>,
    /// Increases less reductions, on the generic part.
    changes: i32,
}

impl ExtraCosts {
    /// The total costs with `base`, each with the additional costs it
    /// includes, first unkicked and then kicked. The changes come last, so a
    /// reduction reaches the additional mana costs and the X in `base`.
    pub(super) fn totals(&self, base: &ManaCost) -> Vec<(ManaCost, Vec<AdditionalCostPayment>)> {
        let mut out = Vec::with_capacity(self.mandatory.len() * if self.kicker.is_some() { 2 } else { 1 });
        for kicker in std::iter::once(None).chain(self.kicker.iter().map(Some)) {
            for (mana, payments) in &self.mandatory {
                let mut paid = Vec::with_capacity(payments.len() + usize::from(kicker.is_some()));
                paid.extend(kicker.map(|_| AdditionalCostPayment::Kicker));
                paid.extend_from_slice(payments);
                out.push((total_cost(base, kicker, mana, self.changes), paid));
            }
        }
        out
    }

    /// The least mana any total with `base` asks for; that is one without
    /// kicker.
    fn least_mana(&self, base: &ManaCost) -> usize {
        self.mandatory.iter().map(|(mana, _)| {
            let mut cost = base.clone();
            cost.components.extend(&mana.components);
            least_mana(&cost.with_generic_delta(self.changes))
        }).min().unwrap_or(0)
    }

    /// Can the total with `base` ask for mana at all?
    pub(super) fn can_owe_mana(&self, base: &ManaCost) -> bool {
        self.totals(base).iter().any(|(cost, _)| !cost.is_empty())
    }
}

/// The total cost (CR 601.2f): `base` with its X, the kicker if it is paid
/// and the mana of the mandatory additional costs, then the `changes` to the
/// generic part.
pub(super) fn total_cost(base: &ManaCost, kicker: Option<&ManaCost>, mandatory: &ManaCost, changes: i32) -> ManaCost {
    let mut cost = base.clone();
    cost.components.extend(kicker.iter().flat_map(|k| &k.components).chain(&mandatory.components));
    cost.with_generic_delta(changes)
}

/// Does this way of casting let `player` cast `obj` from where it is? The
/// casts a resolving effect or a card's own free cast permits are not ways
/// of the priority window, and ask elsewhere.
fn castable_from_there(
    state: &GameState, player: PlayerId, obj: &GameObject, how: CastModifier,
) -> bool {
    let from_exile = |flag: bool| flag && obj.zone == Zone::Exile && obj.owner == player;
    match how {
        CastModifier::None | CastModifier::MdfcBack | CastModifier::SplitRight
        | CastModifier::Adventure => obj.zone == Zone::Hand(player),
        CastModifier::Flashback => obj.zone == Zone::Graveyard(player),
        CastModifier::Madness => from_exile(obj.madness_pending),
        CastModifier::AdventureCreature => from_exile(obj.adventure_exile_pending),
        CastModifier::ImpulsePlay => from_exile(obj.play_from_exile.is_some()),
        CastModifier::TopOfLibrary =>
            state.player(player).library_top_to_bottom.first() == Some(&obj.id)
                && state.can_play_from_top_of_library(player),
        CastModifier::WithoutPayingManaCost { .. } | CastModifier::DuringResolution { .. } => false,
    }
}

/// A priority window as a caster sees it.
pub(super) struct CastWindow<'a> {
    state: &'a GameState,
    registry: &'a CardRegistry,
    player: PlayerId,
    /// The player could cast a sorcery now.
    sorcery_speed: bool,
    /// Teferi, Time Raveler: the player casts only at that time (A1.5aa).
    sorcery_only: bool,
    /// What the player may not cast, found when the first cast asks.
    bans: OnceCell<Vec<crate::registry::CastRestriction>>,
}

impl<'a> CastWindow<'a> {
    pub(super) fn new(state: &'a GameState, registry: &'a CardRegistry, player: PlayerId) -> Self {
        CastWindow {
            state, registry, player,
            sorcery_speed: player == state.active_player()
                && state.turn.is_main_phase()
                && state.stack_is_empty(),
            sorcery_only: state.casts_restricted_to_sorcery_timing(player),
            bans: OnceCell::new(),
        }
    }

    /// The face `player` may cast `id` as this way now, or why they may not.
    pub(super) fn permits(&self, id: ObjectId, how: CastModifier) -> Result<SpellFace<'a>, &'static str> {
        let &CastWindow { state, registry, player, .. } = self;
        let obj = state.objects.get(id).ok_or("there is no such card")?;
        if !castable_from_there(state, player, obj, how) { return Err("it can't be cast from there this way"); }
        let face = SpellFace::of(obj, registry, how.face()).ok_or("it has no such face as a spell")?;
        if face.past_the_limit(state, player) { return Err("the player may cast no more such spells this turn"); }
        // An instant, a spell with flash, or one that may be cast as though
        // it had flash (CR 601.3b).
        let instant_speed = || face.chars.types.is_instant()
            || face.has_flash(state)
            || state.can_cast_as_though_flash(&face.as_spell(state), player);
        if !self.sorcery_speed && (self.sorcery_only || !instant_speed()) {
            return Err("it can't be cast at this time");
        }
        let bans = self.bans.get_or_init(|| cast_restrictions(state, player, registry));
        if bans.iter().any(|b| b.forbids(face.chars.types)) {
            return Err("something the player controls forbids casting it");
        }
        Ok(face)
    }

    /// Add every cast of `id` this way that `player` may make now.
    pub(super) fn offer(&self, id: ObjectId, how: CastModifier, out: &mut Vec<Action>) {
        self.offer_with(id, how, None, out);
    }

    /// The same, on which exactly the cards in `named` are tapped or exiled
    /// to help pay.
    fn offer_with(&self, id: ObjectId, how: CastModifier, named: Option<&[ObjectId]>, out: &mut Vec<Action>) {
        let &CastWindow { state, registry, player, .. } = self;
        let Ok(face) = self.permits(id, how) else { return };
        // The card's own alternative cost keeps this window's timing and cast
        // limit. It never grants another zone or face, and does not need a
        // payable mana cost.
        if how == CastModifier::None
            && crate::engine::hand_free_cast_permitted(state, registry, player, id, face.face)
        {
            cast_variants(state, registry, player, face,
                CastModifier::WithoutPayingManaCost { face: face.face }, named, out);
        }
        cast_variants(state, registry, player, face, how, named, out);
    }
}

/// The ways a priority window lets a card be cast from where it is.
const WINDOW_WAYS: [CastModifier; 9] = [
    CastModifier::None, CastModifier::TopOfLibrary, CastModifier::Flashback, CastModifier::Madness,
    CastModifier::MdfcBack, CastModifier::SplitRight, CastModifier::Adventure, CastModifier::AdventureCreature,
    CastModifier::ImpulsePlay,
];

/// The permanents and cards the player with priority could tap or exile to
/// help pay for `id`, whichever way they may cast it now, by id. It has to be
/// one of those casts that convoke, improvise or delve applies to.
pub fn helpers_to_cast(state: &GameState, registry: &CardRegistry, id: ObjectId) -> Vec<ObjectId> {
    let player = state.priority_player();
    let window = CastWindow::new(state, registry, player);
    let mut helpers: Vec<ObjectId> = WINDOW_WAYS.into_iter()
        .filter_map(|how| PaysWith::of(&window.permits(id, how).ok()?.keywords(state)))
        .flat_map(|with| with.helpers(state, player, id))
        .collect();
    helpers.sort_unstable();
    helpers.dedup();
    helpers
}

/// Every cast of `id` the player with priority may make now on which exactly
/// `cards` are tapped or exiled to help pay. [`legal_actions`] doesn't list
/// every set of them, and a person may name any (A8.1, audit L3-4). With no
/// cards these are the casts paid for with mana alone.
pub fn casts_helped_by(
    state: &GameState, registry: &CardRegistry, id: ObjectId, cards: &[ObjectId],
) -> Vec<Action> {
    crate::exact::with_memo(state, |state| {
        let window = CastWindow::new(state, registry, state.priority_player());
        let mut out = Vec::new();
        for how in WINDOW_WAYS { window.offer_with(id, how, Some(cards), &mut out); }
        // Whether it is the time to cast anything at all is the check's.
        out.retain(|a| check_action(state, a, registry).is_ok());
        out
    })
}

/// Every cast of `face` this way: for each cost the way has, each choice of
/// modes that has targets, each X that could be paid for, with and without
/// kicker, each way to pay the mandatory additional costs, each set of cards
/// exiled or permanents tapped to pay, each payment from the pool and each
/// selection of targets, in that order. The total is the cost with X, plus
/// the additional costs, plus increases and less reductions (CR 601.2f,
/// 118.9d); delve, convoke and improvise then pay part of it (702.51b,
/// 702.66b, 702.126b). They are not offered for a cast a resolving effect
/// allows or one without paying the mana cost. With `named`, only casts on
/// which exactly those cards are tapped or exiled.
pub(super) fn cast_variants(
    state: &GameState,
    registry: &CardRegistry,
    player: PlayerId,
    face: SpellFace<'_>,
    how: CastModifier,
    named: Option<&[ObjectId]>,
    out: &mut Vec<Action>,
) {
    let id = face.obj.id;
    let costs = face.base_costs(state, how);
    if costs.is_empty() { return; }
    let keywords = face.keywords(state);
    let extra = face.extra_costs(state, registry, player, &keywords);
    if extra.mandatory.is_empty() { return; }
    let free = matches!(how, CastModifier::WithoutPayingManaCost { .. });
    let help = (!free && !matches!(how, CastModifier::DuringResolution { .. }))
        .then(|| PaysWith::of(&keywords)).flatten();
    let ctx = SpendContext::for_spell(face.chars.types, face.chars.colors);
    let pool = &state.player(player).mana_pool;
    let mode_choices = mode_choices(face.ability);
    // All that may help to pay, and all that can pay for the total, X
    // included, a mana each.
    let helpers = help.map(|h| h.helpers(state, player, id)).unwrap_or_default();
    if named.is_some_and(|cards| !cards.iter().all(|c| helpers.contains(c))) { return; }
    let payers = pool.total() + named.map_or(helpers.len(), <[ObjectId]>::len);
    // Read once: which are alike doesn't depend on what the cast costs.
    let kinds = LazyCell::new(|| help.map(|h| h.kinds(state, registry, &helpers)).unwrap_or_default());

    for base in costs.iter() {
        // X is chosen before the total is known (601.2b, 601.2f), so it goes
        // as far as the total can be paid, by whatever pays it. Without
        // paying the mana cost, or a cost with X in it, X is 0 (107.3b).
        let x_values: Vec<Option<u32>> = if base.x_count() > 0 {
            (0..).take_while(|&x| extra.least_mana(&base.with_x_expanded(x)) <= payers).map(Some).collect()
        } else if free && face.chars.mana_cost.as_ref().is_some_and(|c| c.x_count() > 0) {
            vec![Some(0)]
        } else {
            vec![None]
        };
        for modes in &mode_choices {
            let requirements = face.ability
                .map(|a| crate::registry::effective_target_requirements(a, modes))
                .unwrap_or_default();
            // Targets are looked for once something can be paid.
            let targets = LazyCell::new(||
                enumerate_target_selections(&requirements, state, id, player));
            for &x_value in &x_values {
                let with_x = x_value.map_or(Cow::Borrowed(base), |x| Cow::Owned(base.with_x_expanded(x)));
                for (cost, additional_costs) in &extra.totals(&with_x) {
                    let life = life_left_to_pay(state, player, additional_costs);
                    let plans = |cost: &ManaCost| enumerate_payment_plans(cost, pool, life, None, &ctx);
                    let mut list = |plan: &ManaPaymentPlan, cost_reductions: &CostReductions| {
                        for targets in targets.iter() {
                            out.push(Action::CastSpell {
                                object_id: id,
                                targets: targets.clone(),
                                modes: modes.clone(),
                                mana_payment: plan.clone(),
                                additional_costs: additional_costs.clone(),
                                x_value,
                                cast_modifier: how,
                                cost_reductions: cost_reductions.clone(),
                            });
                        }
                    };
                    let Some(help) = help else {
                        for plan in &plans(cost) { list(plan, &CostReductions::default()); }
                        continue;
                    };
                    let owed = least_mana(cost);
                    // What another cost exiles can't be exiled for this one.
                    let taken: Vec<ObjectId> = additional_costs.iter().filter_map(|payment| match payment {
                        AdditionalCostPayment::ExileFromGraveyard(ids) => Some(ids),
                        _ => None,
                    }).flatten().copied().collect();
                    // Too few to pay, whatever each pays for.
                    let too_few = |cards: usize| cards + pool.total() < owed;
                    let pays = |left: &ManaCost| least_mana(left) <= pool.total() && !plans(left).is_empty();
                    let sets = match named {
                        Some(cards) if cards.len() > help.most(cost) || cards.iter().any(|c| taken.contains(c)) => Vec::new(),
                        Some(cards) => vec![cards.to_vec()],
                        None if taken.is_empty() => help.sets(&kinds, cost, pays),
                        None => {
                            let others: Vec<_> = helpers.iter().copied().filter(|c| !taken.contains(c)).collect();
                            help.sets(&help.kinds(state, registry, &others), cost, pays)
                        }
                    };
                    for cards in &sets {
                        if too_few(cards.len()) { continue; }
                        // Which symbol each pays for changes nothing that
                        // happens later, so what is spent beside them is
                        // listed once.
                        let mut spent = HashSet::default();
                        for (reductions, cost) in help.payments(state, cards, cost) {
                            for plan in &plans(&cost) {
                                if cards.is_empty() || spent.insert(what_it_spends(plan)) { list(plan, &reductions); }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// What a payment takes from the player: the units of mana, and the life.
fn what_it_spends(plan: &ManaPaymentPlan) -> (Vec<usize>, u32) {
    let mut units: Vec<usize> = plan.assignments.iter().map(|a| a.pool_index).collect();
    units.sort_unstable();
    (units, plan.life_paid())
}

/// The choices of modes for a spell ability; one, of none, when it is not
/// modal.
pub(super) fn mode_choices(ability: Option<&SpellAbilityDef>) -> Vec<Vec<crate::stack::ModeChoice>> {
    match ability.and_then(|a| a.modal.as_ref()) {
        Some(modal) => enumerate_mode_combinations(modal).into_iter().map(|c| vec![c]).collect(),
        None => vec![Vec::new()],
    }
}
