// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Donal, Herald of Wings — `{2}{U}{U}` 3/3 blue Legendary Creature — Human Wizard.
//! "Whenever you cast a nonlegendary creature spell with flying, you may copy it, except
//! the copy is a 1/1 Spirit in addition to its other types. Do this only once each turn."
//!
//! # Notes
//! GAP: "except the copy is a 1/1 Spirit in addition to its other types" — CopySpell
//! cannot change what it copies, so the copy keeps its power, toughness and types.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Donal, Herald of Wings");
    let human = reg.interner_mut().intern("Human");
    let wizard = reg.interner_mut().intern("Wizard");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(wizard);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SpellCast {
                    filter: Some(
                        ObjectFilter::creature()
                            .without_supertypes(SupertypeSet(SupertypeSet::LEGENDARY))
                            .with_keyword(KeywordAbility::Flying),
                    ),
                    caster: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: flying_creature_copy,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::DoOncePerTurn,
                target_requirements: Vec::new(),
            }),
    )
}

fn flying_creature_copy(
    _state: &GameState,
    trig: &PendingTrigger,
    _: &CardRegistry,
) -> Vec<Effect> {
    let GameEvent::SpellCast { object_id, .. } = &trig.trigger_event else { return Vec::new(); };
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::CopySpell { target: *object_id }),
        otherwise: None,
    }]
}
