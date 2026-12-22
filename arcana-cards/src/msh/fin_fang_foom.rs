// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Fin Fang Foom — `{2}{R}{R}` 3/5 Legendary Alien Dragon Villain.
//! "Flying"
//! "Whenever you cast an instant or sorcery spell that targets an artifact or
//! land, copy that spell. You may choose new targets for the copy. Put two
//! +1/+1 counters on Fin Fang Foom."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Fin Fang Foom");
    let alien = reg.interner_mut().intern("Alien");
    let dragon = reg.interner_mut().intern("Dragon");
    let villain = reg.interner_mut().intern("Villain");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(alien);
    subtypes.0.insert(dragon);
    subtypes.0.insert(villain);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(5)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::Custom(
                you_cast_inst_sorc_targeting_artifact_or_land,
            ),
            intervening_if: None,
            effect: copy_spell_and_grow,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn you_cast_inst_sorc_targeting_artifact_or_land(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::SpellCast {
        object_id,
        controller,
        targets,
        ..
    } = event
    else {
        return false;
    };
    let Some(you) = state.object_or_lki(source).map(|o| o.controller) else {
        return false;
    };
    if *controller != you {
        return false;
    }
    let is_inst_or_sorc = state.objects.get(*object_id).is_some_and(|o| {
        o.characteristics.types.is_instant() || o.characteristics.types.is_sorcery()
    });
    if !is_inst_or_sorc {
        return false;
    }
    targets.targets.iter().any(|choice| {
        let Some(id) = choice.object_id() else {
            return false;
        };
        state.objects.get(id).is_some_and(|o| {
            o.zone.is_battlefield()
                && state
                    .characteristics_view(id)
                    .is_some_and(|c| c.types.is_artifact() || c.types.is_land())
        })
    })
}

fn copy_spell_and_grow(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let GameEvent::SpellCast {
        object_id: spell_id,
        ..
    } = trig.trigger_event
    else {
        return Vec::new();
    };
    vec![
        Effect::CopySpell { target: spell_id },
        Effect::AddCounters {
            target: trig.source,
            kind: CounterKind::PlusOnePlusOne,
            count: 2,
        },
    ]
}
