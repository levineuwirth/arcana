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
//! [`crate::engine::apply_cast_spell`] checks a cast with the same functions.

use std::borrow::Cow;
use std::cell::{LazyCell, OnceCell};

use super::*;
use crate::actions::{AdditionalCostPayment, CastFace, CastModifier, CostReductions};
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

    /// The most generic mana in the total cost of casting it this way: what
    /// delve and improvise can pay for together (CR 702.66a, 702.126a).
    pub(crate) fn most_generic(
        &self, state: &GameState, registry: &CardRegistry, player: PlayerId, how: CastModifier,
        x_value: Option<u32>, kicked: bool,
    ) -> u32 {
        let mut added: Vec<ManaCostComponent> = registry.get(self.obj.card_id)
            .filter(|_| self.face == CastFace::Main)
            .into_iter().flat_map(|def| &def.spell_additional_costs)
            .map(|c| ManaCostComponent::Generic(c.max_additional_generic()))
            .collect();
        if kicked {
            added.extend(kicker(&self.keywords(state)).into_iter().flat_map(|k| &k.components));
        }
        let changes = cast_cost_delta(state, registry, self.obj.id, self.chars, player);
        self.base_costs(state, how).iter().map(|base| {
            let mut cost = base.with_x_expanded(x_value.unwrap_or(0));
            cost.components.extend(&added);
            generic_total(&cost.with_generic_delta(changes))
        }).max().unwrap_or(0)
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
                let mut cost = base.clone();
                cost.components.extend(kicker.iter().flat_map(|k| &k.components).chain(&mana.components));
                let mut paid = Vec::with_capacity(payments.len() + usize::from(kicker.is_some()));
                paid.extend(kicker.map(|_| AdditionalCostPayment::Kicker));
                paid.extend_from_slice(payments);
                out.push((cost.with_generic_delta(self.changes), paid));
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

/// Does this way of casting let `player` cast `obj` from where it is? The
/// casts a resolving effect or a card's own free cast permits are not ways
/// of the priority window, and ask elsewhere.
pub(crate) fn castable_from_there(
    state: &GameState, player: PlayerId, obj: &GameObject, how: CastModifier,
) -> bool {
    let from_exile = |flag: bool| flag && obj.zone == Zone::Exile && obj.owner == player;
    match how {
        CastModifier::None | CastModifier::MdfcBack | CastModifier::SplitRight
        | CastModifier::Adventure => obj.zone == Zone::Hand(player),
        CastModifier::Flashback => obj.zone == Zone::Graveyard(player),
        CastModifier::Madness => from_exile(obj.madness_pending),
        CastModifier::AdventureCreature => from_exile(obj.adventure_exile_pending),
        CastModifier::ImpulsePlay => from_exile(obj.impulse_play_pending),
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

    /// Add every cast of `id` this way that `player` may make now.
    pub(super) fn offer(&self, id: ObjectId, how: CastModifier, out: &mut Vec<Action>) {
        let &CastWindow { state, registry, player, .. } = self;
        let Some(obj) = state.objects.get(id) else { return };
        if !castable_from_there(state, player, obj, how) { return; }
        let Some(face) = SpellFace::of(obj, registry, how.face()) else { return };
        if face.past_the_limit(state, player) { return; }
        // An instant, a spell with flash, or one that may be cast as though
        // it had flash (CR 601.3b).
        let instant_speed = || face.chars.types.is_instant()
            || face.has_flash(state)
            || state.can_cast_as_though_flash(&face.as_spell(state), player);
        if !self.sorcery_speed && (self.sorcery_only || !instant_speed()) { return; }
        let bans = self.bans.get_or_init(|| cast_restrictions(state, player, registry));
        if bans.iter().any(|b| b.forbids(face.chars.types)) { return; }
        // The card's own alternative cost keeps this window's timing and cast
        // limit. It never grants another zone or face, and does not need a
        // payable mana cost.
        if how == CastModifier::None
            && crate::engine::hand_free_cast_permitted(state, registry, player, id, face.face)
        {
            cast_variants(state, registry, player, face,
                CastModifier::WithoutPayingManaCost { face: face.face }, out);
        }
        cast_variants(state, registry, player, face, how, out);
    }
}

/// Every cast of `face` this way: for each cost the way has, each choice of
/// modes that has targets, each X that could be paid for, with and without
/// kicker, each way to pay the mandatory additional costs, each set of cards
/// exiled or permanents tapped to pay, each payment from the pool and each
/// selection of targets, in that order. The total is the cost with X, plus
/// the additional costs, plus increases and less reductions (CR 601.2f,
/// 118.9d); delve, convoke and improvise then pay part of it (702.51b,
/// 702.66b, 702.126b). They are not offered for a cast a resolving effect
/// allows or one without paying the mana cost.
pub(super) fn cast_variants(
    state: &GameState,
    registry: &CardRegistry,
    player: PlayerId,
    face: SpellFace<'_>,
    how: CastModifier,
    out: &mut Vec<Action>,
) {
    let id = face.obj.id;
    let costs = face.base_costs(state, how);
    if costs.is_empty() { return; }
    let keywords = face.keywords(state);
    let extra = face.extra_costs(state, registry, player, &keywords);
    if extra.mandatory.is_empty() { return; }
    let free = matches!(how, CastModifier::WithoutPayingManaCost { .. });
    let pays_with_others = !free && !matches!(how, CastModifier::DuringResolution { .. });
    let has = |k: KeywordAbility| pays_with_others && keywords.contains(&k);
    let delve = has(KeywordAbility::Delve);
    let convoke = has(KeywordAbility::Convoke) && !delve;
    let improvise = has(KeywordAbility::Improvise) && !delve;
    let ctx = SpendContext::for_spell(face.chars.types, face.chars.colors);
    let pool = &state.player(player).mana_pool;
    let mode_choices = mode_choices(face.ability);
    // All that can pay for the total, X included, a mana each.
    let payers = LazyCell::new(|| pool.total() + if delve {
        state.objects.ids_in_zone_sorted(Zone::Graveyard(player)).len()
    } else if convoke && !improvise {
        convoke_candidate_creatures(state, player).len()
    } else if improvise && !convoke {
        improvise_candidate_artifacts(state, player).len()
    } else {
        0
    });

    for base in costs.iter() {
        // X is chosen before the total is known (601.2b, 601.2f), so it goes
        // as far as the total can be paid, by whatever pays it. Without
        // paying the mana cost, or a cost with X in it, X is 0 (107.3b).
        let x_values: Vec<Option<u32>> = if base.x_count() > 0 {
            (0..).take_while(|&x| extra.least_mana(&base.with_x_expanded(x)) <= *payers).map(Some).collect()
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
                    let mut pay = |cost: &ManaCost, cost_reductions: &CostReductions| {
                        for plan in enumerate_payment_plans(cost, pool, life, None, &ctx) {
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
                        }
                    };
                    let generic = generic_total(cost) as usize;
                    if delve {
                        // Neither the spell nor what another cost exiles.
                        let mut taken = vec![id];
                        for payment in additional_costs {
                            if let AdditionalCostPayment::ExileFromGraveyard(ids) = payment { taken.extend(ids); }
                        }
                        for cards in some_or_none(generic, |most| enumerate_delve_subsets(state, player, most, &taken)) {
                            pay(&reduce_generic_cost(cost, cards.len() as u32),
                                &CostReductions { delve_exiles: Some(cards), ..Default::default() });
                        }
                        continue;
                    }
                    pay(cost, &CostReductions::default());
                    if convoke && !improvise {
                        let most = total_pips(cost) as usize;
                        let owed = least_mana(cost);
                        for creatures in some_or_none(most, |most| enumerate_convoke_subsets(state, player, most)) {
                            // Too few to pay, whatever each pays for.
                            if creatures.len() + pool.total() < owed { continue; }
                            for assignment in enumerate_convoke_assignments(state, &creatures) {
                                let Some(cost) = reduce_cost_by_convoke(cost, &assignment) else { continue };
                                let taps = creatures.iter().zip(&assignment)
                                    .map(|(&creature, &payment)| crate::actions::ConvokeAssignment { creature, payment })
                                    .collect();
                                pay(&cost, &CostReductions { convoke_taps: Some(taps), ..Default::default() });
                            }
                        }
                    }
                    if improvise && !convoke {
                        for artifacts in some_or_none(generic, |most| enumerate_improvise_subsets(state, player, most)) {
                            pay(&reduce_generic_cost(cost, artifacts.len() as u32),
                                &CostReductions { improvise_taps: Some(artifacts), ..Default::default() });
                        }
                    }
                }
            }
        }
    }
}

/// The subsets of at most `most`, or only the empty one when nothing can be
/// reduced.
fn some_or_none(most: usize, subsets: impl FnOnce(usize) -> Vec<Vec<ObjectId>>) -> Vec<Vec<ObjectId>> {
    if most > 0 { subsets(most) } else { vec![Vec::new()] }
}

/// The choices of modes for a spell ability; one, of none, when it is not
/// modal.
pub(super) fn mode_choices(ability: Option<&SpellAbilityDef>) -> Vec<Vec<crate::stack::ModeChoice>> {
    match ability.and_then(|a| a.modal.as_ref()) {
        Some(modal) => enumerate_mode_combinations(modal).into_iter().map(|c| vec![c]).collect(),
        None => vec![Vec::new()],
    }
}
