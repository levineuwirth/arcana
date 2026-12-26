// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Casting a spell: every way to cast a card, and the one builder that turns
//! a way into the casts on offer (audit L3-3).
//!
//! A way of casting is a [`CastModifier`]. It says which face of the card is
//! cast ([`CastModifier::face`]), from where ([`castable_from_there`]) and
//! for what cost ([`base_costs`]). Everything else is the same for all of
//! them and is asked in one place: whether the cast is permitted and timely
//! ([`CastWindow::offer`]), and its modes, X, additional costs, cost changes,
//! what is tapped or exiled to pay, payment and targets ([`cast_variants`]).

use super::*;
use crate::actions::{CastFace, CastModifier, CostReductions};
use crate::effects::KeywordAbility;
use crate::mana::ManaCost;
use crate::objects::{Characteristics, GameObject};
use crate::registry::{AlternateFace, SpellAbilityDef};

/// A face of a card as a spell: which face, its characteristics and its
/// spell ability.
#[derive(Clone, Copy)]
pub(crate) struct SpellFace<'a> {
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
        (!chars.types.is_land()).then_some(SpellFace { face, chars, ability })
    }

    /// The faces `obj` has as a spell (CR 709.3).
    pub(super) fn all(obj: &'a GameObject, registry: &'a CardRegistry) -> impl Iterator<Item = Self> {
        [CastFace::Main, CastFace::SplitRight, CastFace::Adventure, CastFace::MdfcBack].into_iter()
            .filter_map(|face| Self::of(obj, registry, face))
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
}

/// What a way of casting does not ask yet, though a cast from hand does. The
/// eight loops this module replaces had drifted apart, and they are kept as
/// they were here, so that putting them together changes nothing (audit
/// L3-3; A1.5z, A1.5aj, A1.5av).
fn asks(how: CastModifier) -> Asks {
    use CastModifier::*;
    let hand = matches!(how, None | TopOfLibrary);
    let other_face = how.face() != CastFace::Main;
    let resolving = matches!(how, WithoutPayingManaCost { .. } | DuringResolution { .. });
    Asks {
        limit: hand || how == Flashback,
        ban: hand,
        flash_permission: hand || how == Flashback,
        cost_changes: !matches!(how, Flashback | Madness),
        changes_before_x: other_face && !resolving,
        kicker: hand || resolving,
        modes: resolving || !(other_face || how == AdventureCreature),
        reductions: hand,
    }
}

struct Asks {
    limit: bool,
    ban: bool,
    flash_permission: bool,
    cost_changes: bool,
    changes_before_x: bool,
    kicker: bool,
    modes: bool,
    reductions: bool,
}

impl<'a> CastWindow<'a> {
    pub(super) fn new(state: &'a GameState, registry: &'a CardRegistry, player: PlayerId) -> Self {
        CastWindow {
            state, registry, player,
            sorcery_speed: player == state.active_player()
                && state.turn.is_main_phase()
                && state.stack_is_empty(),
            sorcery_only: state.casts_restricted_to_sorcery_timing(player),
        }
    }

    /// Add every cast of `id` this way that `player` may make now.
    pub(super) fn offer(&self, id: ObjectId, how: CastModifier, out: &mut Vec<Action>) {
        let CastWindow { state, registry, player, .. } = *self;
        let Some(obj) = state.objects.get(id) else { return };
        if !castable_from_there(state, player, obj, how) { return; }
        let Some(mut face) = SpellFace::of(obj, registry, how.face()) else { return };
        if face.face == CastFace::Main && !matches!(how, CastModifier::None | CastModifier::TopOfLibrary) {
            face.chars = &obj.characteristics;
        }
        let asks = asks(how);
        // Rule of Law and its kind.
        if asks.limit && state.spell_cast_limit_reached(obj, player) { return; }
        let instant_speed = if face.face == CastFace::Main {
            obj.is_instant()
                || state.has_keyword(id, &KeywordAbility::Flash)
                || asks.flash_permission && state.can_cast_as_though_flash(obj, player)
        } else {
            face.chars.types.is_instant()
        };
        if !cast_timing_ok(instant_speed, self.sorcery_speed, self.sorcery_only) { return; }
        // The card's own alternative cost keeps this window's timing and cast
        // limit. It never grants another zone or face, and does not need a
        // payable mana cost.
        if how == CastModifier::None
            && crate::engine::hand_free_cast_permitted(state, registry, player, id, CastFace::Main)
        {
            free_casts_for_face(state, registry, player, obj, face, out);
        }
        if asks.ban && cast_restricted(state, player, registry, face.chars.types) { return; }
        let alternative: Vec<ManaCost>;
        let costs: &[ManaCost] = match how {
            // Each flashback a card has may be used (Snapcaster Mage on a
            // card that has its own).
            CastModifier::Flashback => {
                alternative = crate::engine::all_flashback_costs_for(state, id);
                &alternative
            }
            CastModifier::Madness => {
                alternative = crate::engine::madness_cost_for(state, id).into_iter().collect();
                &alternative
            }
            _ => face.chars.mana_cost.as_slice(),
        };
        for cost in costs {
            cast_variants(state, registry, player, obj, face, how, cost, out);
        }
    }
}

/// Every cast of `face` this way for `base`, its mana cost or alternative
/// cost: each choice of modes that has targets, each X the pool could cover,
/// with and without kicker, each way to pay the mandatory additional costs,
/// each set of cards exiled or permanents tapped to pay, each payment from
/// the pool and each selection of targets, in that order. The total is the
/// cost with X, plus the additional costs, plus increases and less
/// reductions (CR 601.2f); delve, convoke and improvise then pay part of it
/// (702.51b, 702.66b, 702.126b).
#[allow(clippy::too_many_arguments)]
pub(super) fn cast_variants(
    state: &GameState,
    registry: &CardRegistry,
    player: PlayerId,
    obj: &GameObject,
    face: SpellFace<'_>,
    how: CastModifier,
    base: &ManaCost,
    out: &mut Vec<Action>,
) {
    let id = obj.id;
    let asks = asks(how);
    let mandatory = mandatory_additional_cost_variants(state, registry, id, face.chars, player);
    if mandatory.is_empty() { return; }
    let changes = if asks.cost_changes { cast_cost_delta(state, registry, id, face.chars, player) } else { 0 };
    let early;
    let (base, after_x) = if asks.changes_before_x {
        early = base.with_generic_delta(changes);
        (&early, 0)
    } else {
        (base, changes)
    };
    let kicker = if asks.kicker { crate::engine::kicker_cost_for(state, id) } else { None };
    let delve = asks.reductions && crate::engine::has_delve(state, id);
    let convoke = asks.reductions && crate::engine::has_convoke(state, id) && !delve;
    let improvise = asks.reductions && crate::engine::has_improvise(state, id) && !delve;
    let ctx = SpendContext::for_spell(face.chars.types, face.chars.colors);
    let pool = &state.player(player).mana_pool;

    let mode_choices: Vec<Vec<crate::stack::ModeChoice>> =
        match face.ability.and_then(|a| a.modal.as_ref()) {
            Some(modal) if asks.modes => enumerate_mode_combinations(modal)
                .into_iter().map(|c| vec![c]).collect(),
            _ => vec![Vec::new()],
        };
    // Without paying the mana cost, or a cost with X in it, X is 0 (107.3b).
    let free = matches!(how, CastModifier::WithoutPayingManaCost { .. });
    let x_values: Vec<Option<u32>> = if base.x_count() > 0 {
        (0..=pool.total() as u32).map(Some).collect()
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
        let targets = std::cell::LazyCell::new(||
            enumerate_target_selections(&requirements, state, id, player));
        for &x_value in &x_values {
            let with_x = match x_value {
                Some(x) => &base.with_x_expanded(x),
                None => base,
            };
            for (cost, additional_costs) in
                &combine_cost_variants(with_x, kicker.as_ref(), &mandatory, after_x)
            {
                let life = life_left_to_pay(state, player, additional_costs);
                let mut pay = |cost: &ManaCost, cast_modifier: CastModifier, cost_reductions: &CostReductions| {
                    for plan in enumerate_payment_plans(cost, pool, life, None, &ctx) {
                        for targets in targets.iter() {
                            out.push(Action::CastSpell {
                                object_id: id,
                                targets: targets.clone(),
                                modes: modes.clone(),
                                mana_payment: plan.clone(),
                                additional_costs: additional_costs.clone(),
                                x_value,
                                cast_modifier,
                                cost_reductions: cost_reductions.clone(),
                            });
                        }
                    }
                };
                let generic = generic_total(cost) as usize;
                if delve {
                    let exiled: Vec<ObjectId> = additional_costs.iter()
                        .filter_map(|p| match p {
                            crate::actions::AdditionalCostPayment::ExileFromGraveyard(ids) => Some(ids),
                            _ => None,
                        })
                        .flatten().copied().collect();
                    for cards in some_or_none(generic, |most| enumerate_delve_subsets(state, player, most, &exiled)) {
                        pay(&reduce_generic_cost(cost, cards.len() as u32), how,
                            &CostReductions { delve_exiles: Some(cards), ..Default::default() });
                    }
                    continue;
                }
                pay(cost, how, &CostReductions::default());
                if convoke && !improvise {
                    let most = total_pips(cost) as usize;
                    for creatures in some_or_none(most, |most| enumerate_convoke_subsets(state, player, most)) {
                        for assignment in enumerate_convoke_assignments(state, &creatures) {
                            let Some(cost) = reduce_cost_by_convoke(cost, &assignment) else { continue };
                            let taps = creatures.iter().zip(&assignment)
                                .map(|(&creature, &payment)| crate::actions::ConvokeAssignment { creature, payment })
                                .collect();
                            pay(&cost, CastModifier::None,
                                &CostReductions { convoke_taps: Some(taps), ..Default::default() });
                        }
                    }
                }
                if improvise && !convoke {
                    for artifacts in some_or_none(generic, |most| enumerate_improvise_subsets(state, player, most)) {
                        pay(&reduce_generic_cost(cost, artifacts.len() as u32), CastModifier::None,
                            &CostReductions { improvise_taps: Some(artifacts), ..Default::default() });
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

/// Every cast of `face` without paying its mana cost, once the caller has
/// checked its zone, permission, timing and cast limit. Nothing is owed for
/// the mana cost, but the additional costs and the cost changes still are
/// (CR 118.9d).
pub(super) fn free_casts_for_face(
    state: &GameState,
    registry: &CardRegistry,
    player: PlayerId,
    obj: &GameObject,
    face: SpellFace<'_>,
    out: &mut Vec<Action>,
) {
    if cast_restricted(state, player, registry, face.chars.types) { return; }
    cast_variants(state, registry, player, obj, face,
        CastModifier::WithoutPayingManaCost { face: face.face }, &ManaCost::default(), out);
}
