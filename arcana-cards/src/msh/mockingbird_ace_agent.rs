// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Mockingbird, Ace Agent — `{3}{W}` 2/2 Legendary Creature — Human Spy Hero.
//! Double strike.
//! Whenever you cast a spell that targets a creature you control, put a +1/+1
//! counter on Mockingbird.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Mockingbird, Ace Agent");
    let human = reg.interner_mut().intern("Human");
    let spy = reg.interner_mut().intern("Spy");
    let hero = reg.interner_mut().intern("Hero");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(spy);
    subtypes.0.insert(hero);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::DoubleStrike],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::Custom(you_cast_spell_targeting_your_creature),
            intervening_if: None,
            effect: cast_targeting_put_counter,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn you_cast_spell_targeting_your_creature(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::SpellCast {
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
    let filter = ObjectFilter::creature().controlled_by(ControllerConstraint::You);
    targets.targets.iter().any(|choice| {
        choice.object_id().is_some_and(|id| {
            state
                .object_or_lki(id)
                .is_some_and(|o| o.zone.is_battlefield() && filter.matches(o, state, you))
        })
    })
}

fn cast_targeting_put_counter(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::AddCounters {
        target: trig.source,
        kind: CounterKind::PlusOnePlusOne,
        count: 1,
    }]
}
