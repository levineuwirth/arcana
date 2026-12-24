// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Gaea's Liege — `{3}{G}{G}{G}` */* Avatar. P/T equal to Forests you control
//! (or, while attacking, Forests the defending player controls); `{T}: Target
//! land becomes a Forest until this creature leaves the battlefield.`
//!
//! The self-CDA is wired at Layer 7a via `ContinuousEffect::self_pt_from_match`
//! counting Forests you control (the default, non-attacking value), a printed
//! static. The "while attacking, count the DEFENDING player's
//! Forests instead" clause swaps which player the count is relative to based
//! on combat context, which a static count_filter can't express — that
//! context-switch refinement stays unmodeled.

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Gaea's Liege");
    let avatar = reg.interner_mut().intern("Avatar");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(avatar);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        // Self-CDA — P/T equal to the number of Forests you control (the
        // default value), set at Layer 7a by the printed static below. The "while
        // attacking, count the defending player's Forests" refinement is a
        // combat-context swap a static count_filter can't express.
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        ..Default::default()
    };

    // The printed `*`, a characteristic-defining ability (CR 604.3).
    let star = {
        let filter = ObjectFilter::permanent().with_subtype_sym(reg.interner_mut().intern("Forest"))
            .controlled_by(ControllerConstraint::You);
        vec![ContinuousEffect::self_pt_from_match(
            NULL_OBJECT_ID,
            filter,
            Duration::WhileSourceOnBattlefield,
        )]
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(star)
            .with_activated_ability(ActivatedAbilityDef {
            text: "{T}: Target land becomes a Forest until this creature leaves the battlefield.".into(),
            cost: ActivationCost {
                tap: true,
                ..ActivationCost::default()
            },
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(
                    ObjectFilter::permanent().with_types(TypeLine::LAND.into()),
                ),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
            is_mana_ability: false,
            is_loyalty_ability: false,
            activation_zone: ActivationZone::Battlefield,
            is_instant_speed: true,
            face_gate: None,
            effect: become_forest,
        }),
    )
}

fn become_forest(
    _state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<Effect> {
    // "Target land becomes a Forest": its land types are set (CR 305.7).
    // GAP: it keeps the abilities it was printed with.
    // "Until this creature leaves the battlefield": the creature is the
    // effect's source.
    let Some(TargetChoice::Object(land)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    let mut kinds = SubtypeSet::default();
    if let Some(sym) = reg.interner().lookup("Forest") { kinds.0.insert(sym); }
    vec![Effect::InstallContinuousEffect {
        effect: ContinuousEffect::set_land_types(
            ctx.source, *land, kinds, Duration::WhileSourceOnBattlefield),
    }]
}
