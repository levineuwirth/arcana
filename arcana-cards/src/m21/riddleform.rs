// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Riddleform — `{1}{U}` enchantment.
//! "Whenever you cast a noncreature spell, you may have this enchantment become a 3/3 Sphinx creature with flying in addition to its other types until end of turn."
//! "{2}{U}: Scry 1."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Riddleform");
    let _ = reg.interner_mut().intern("Sphinx");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SpellCast {
                    filter: Some(
                        ObjectFilter::new().without_types(TypeLine::CREATURE.into()),
                    ),
                    caster: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: may_animate_sphinx,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "{2}{U}: Scry 1.".into(),
                cost: ActivationCost {
                    mana_cost: ManaCost::parse("{2}{U}").expect("valid cost"),
                    ..ActivationCost::default()
                },
                target_requirements: Vec::new(),
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: scry_one,
            }),
    )
}

fn may_animate_sphinx(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let mut subtypes = SubtypeSet::new();
    if let Some(sphinx) = reg.interner().lookup("Sphinx") {
        subtypes.insert(sphinx);
    }
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::Sequence(vec![
            Effect::AddType {
                target: trig.source,
                types: TypeLine::CREATURE.into(),
                duration: Duration::EndOfTurn,
            },
            Effect::InstallContinuousEffect {
                effect: ContinuousEffect::add_subtypes(
                    trig.source,
                    trig.source,
                    subtypes,
                    Duration::EndOfTurn,
                ),
            },
            Effect::SetBasePT {
                target: trig.source,
                power: 3,
                toughness: 3,
                duration: Duration::EndOfTurn,
            },
            Effect::GrantKeyword {
                target: trig.source,
                keyword: KeywordAbility::Flying,
                duration: Duration::EndOfTurn,
            },
        ])),
        otherwise: None,
    }]
}

fn scry_one(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::Scry {
        player: ctx.controller,
        count: 1,
    }]
}
