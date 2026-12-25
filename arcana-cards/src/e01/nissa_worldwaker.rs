// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Nissa, Worldwaker — `{3}{G}{G}` Legendary Planeswalker — Nissa, starting loyalty 3.
//!
//! +1: Target land you control becomes a 4/4 Elemental creature with
//!   trample. It's still a land. IMPLEMENTED via AddType(CREATURE) + the
//!   Elemental subtype + SetBasePT(4/4) + GrantKeyword(Trample), all
//!   Permanent (land type kept since AddType is additive).
//! +1: Untap up to four target Forests. IMPLEMENTED via up-to-4 targets +
//!   per-target Untap.
//! −7: Search your library for any number of basic land cards, put them
//!   onto the battlefield, then shuffle. Those lands become 4/4 Elemental
//!   creatures with trample. They're still lands. The search is
//!   IMPLEMENTED via SearchLibrary. GAP: the found lands are not animated;
//!   the resolver cannot see which lands the search finds.

use arcana_core::effects::{Effect, KeywordAbility, SearchFor, SearchTo};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::types::{
    listed_subtype, CardId, ColorSet, CounterKind, SmallString, SubtypeSet, SupertypeSet, TypeLine,
};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Nissa, Worldwaker");
    let nissa = reg.interner_mut().intern("Nissa");
    let forest = reg.interner_mut().intern("Forest");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(nissa);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::PLANESWALKER.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        loyalty: Some(3),
        ..Default::default()
    };

    let land_target = TargetRequirement {
        filter: TargetFilter::Permanent(
            ObjectFilter::permanent()
                .with_types(TypeLine::LAND.into())
                .controlled_by(ControllerConstraint::You),
        ),
        count: TargetCount::Exactly(1),
        controller: None,
    };

    let forest_target = TargetRequirement {
        filter: TargetFilter::Permanent(ObjectFilter::permanent().with_subtype_sym(forest)),
        count: TargetCount::UpTo(4),
        controller: None,
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "+1: Target land you control becomes a 4/4 Elemental \
                       creature with trample. It's still a land.".into(),
                cost: ActivationCost {
                    add_self_counter: Some((CounterKind::Loyalty, 1)),
                    ..ActivationCost::default()
                },
                target_requirements: vec![land_target],
                is_mana_ability: false,
                is_loyalty_ability: true,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: plus_one_animate_land,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "+1: Untap up to four target Forests.".into(),
                cost: ActivationCost {
                    add_self_counter: Some((CounterKind::Loyalty, 1)),
                    ..ActivationCost::default()
                },
                target_requirements: vec![forest_target],
                is_mana_ability: false,
                is_loyalty_ability: true,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: plus_one_untap_forests,
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "−7: Search your library for any number of basic land \
                       cards, put them onto the battlefield, then shuffle. Those \
                       lands become 4/4 Elemental creatures with trample. They're \
                       still lands.".into(),
                cost: ActivationCost {
                    remove_self_counter: Some((CounterKind::Loyalty, 7)),
                    ..ActivationCost::default()
                },
                target_requirements: vec![],
                is_mana_ability: false,
                is_loyalty_ability: true,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: minus_seven_search,
            }),
    )
}

const ELEMENTAL: SmallString = listed_subtype("Elemental");

/// `+1` — target land becomes a 4/4 Elemental with trample (still a land).
fn plus_one_animate_land(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    let id = *id;
    let mut elemental = SubtypeSet::default();
    elemental.0.insert(ELEMENTAL);
    vec![
        Effect::AddType {
            target: id,
            types: TypeLine::CREATURE.into(),
            duration: Duration::Permanent,
        },
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::add_subtypes(
                ctx.source,
                id,
                elemental,
                Duration::Permanent,
            ),
        },
        Effect::SetBasePT {
            target: id,
            power: 4,
            toughness: 4,
            duration: Duration::Permanent,
        },
        Effect::GrantKeyword {
            target: id,
            keyword: KeywordAbility::Trample,
            duration: Duration::Permanent,
        },
    ]
}

/// `+1` — untap up to four target Forests.
fn plus_one_untap_forests(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    ctx.targets
        .targets
        .iter()
        .filter_map(|t| match t {
            TargetChoice::Object(id) => Some(Effect::Untap { target: *id }),
            _ => None,
        })
        .collect()
}

/// `−7` — search for basic lands, put them onto the battlefield.
fn minus_seven_search(
    state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // GAP: "Those lands become 4/4 Elemental creatures with trample" — the
    // resolver cannot see which lands the search finds, so they enter as
    // plain lands.
    let any_number = script::library_size(state, ctx.controller);
    let basic_land = ObjectFilter::new()
        .with_types(TypeLine::LAND.into())
        .with_supertypes(SupertypeSet(SupertypeSet::BASIC));
    vec![Effect::SearchLibrary {
        player: ctx.controller,
        find: vec![SearchFor::up_to(any_number, basic_land, SearchTo::Battlefield { tapped: false })],
        different_names: false,
    }]
}
