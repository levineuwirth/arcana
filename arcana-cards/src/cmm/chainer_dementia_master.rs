// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Chainer, Dementia Master — `{3}{B}{B}` 3/3 Legendary Human Minion.
//! "All Nightmares get +1/+1.
//!  {B}{B}{B}, Pay 3 life: Put target creature card from a graveyard onto
//!  the battlefield under your control. That creature is black and is a
//!  Nightmare in addition to its other creature types.
//!  When Chainer leaves the battlefield, exile all Nightmares."
//!
//! GAP (static): "All Nightmares get +1/+1" is a continuous anthem — not a
//! triggered/activated ability.
//! The card comes back under the activating player's control, black and a
//! Nightmare for as long as it is that permanent (`becomes`).

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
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
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Chainer, Dementia Master");
    let human = reg.interner_mut().intern("Human");
    let minion = reg.interner_mut().intern("Minion");
    let _nightmare = reg.interner_mut().intern("Nightmare");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(minion);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{B}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{B}{B}{B}, Pay 3 life: Put target creature card from a graveyard onto the battlefield under your control.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{B}{B}{B}").expect("valid cost"),
                    life: 3,
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::Card {
                        zone: Zone::Graveyard(0),
                        filter: ObjectFilter::creature(),
                    },
                    count: TargetCount::Exactly(1),
                    controller: Some(ControllerConstraint::Any),
                }],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: reanimate_creature,
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfLeavesBattlefield,
                intervening_if: None,
                effect: exile_all_nightmares,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn reanimate_creature(
    _state: &GameState,
    ctx: &ActivationContext,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = ctx.targets.targets.first() else { return Vec::new(); };
    let TargetChoice::Object(id) = target else { return Vec::new(); };
    let mut kinds = SubtypeSet::default();
    for kind in ["Nightmare"] {
        if let Some(sym) = reg.interner().lookup(kind) { kinds.0.insert(sym); }
    }
    vec![Effect::ReturnFromGraveyardAs {
        target: *id,
        controller: Some(ctx.controller),
        tapped: false,
        transformed: false,
        counters: Vec::new(),
        // "That creature is black and is a Nightmare in addition…"
        becomes: vec![
            Effect::InstallContinuousEffect { effect: ContinuousEffect::set_color(NULL_OBJECT_ID, NULL_OBJECT_ID, ColorSet::black(), Duration::WhileSourceOnBattlefield) },
            Effect::InstallContinuousEffect { effect: ContinuousEffect::add_subtypes(NULL_OBJECT_ID, NULL_OBJECT_ID, kinds, Duration::WhileSourceOnBattlefield) },
        ],
    }]
}

fn exile_all_nightmares(
    state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let ids = script::ids_matching(
        state,
        &script::subtype_filter(reg, "Nightmare").controlled_by(ControllerConstraint::Any),
        trig.controller,
    );
    vec![Effect::ForEach {
        targets: ids,
        effect: Box::new(Effect::ExilePermanent { target: NULL_OBJECT_ID }),
    }]
}
