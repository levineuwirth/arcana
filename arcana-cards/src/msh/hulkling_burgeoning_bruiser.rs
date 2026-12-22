// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Hulkling, Burgeoning Bruiser — `{2}{G}` 2/3 Legendary Creature — Kree Skrull Hero.
//! Vigilance.
//! Whenever another creature you control enters, if it has greater power or
//! toughness than Hulkling, put a +1/+1 counter on Hulkling.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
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
    let name = reg.interner_mut().intern("Hulkling, Burgeoning Bruiser");
    let kree = reg.interner_mut().intern("Kree");
    let skrull = reg.interner_mut().intern("Skrull");
    let hero = reg.interner_mut().intern("Hero");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(kree);
    subtypes.0.insert(skrull);
    subtypes.0.insert(hero);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Vigilance],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::Custom(another_larger_creature_enters),
            intervening_if: None,
            effect: etb_put_counter,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn another_larger_creature_enters(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::EntersBattlefield { object_id, .. } = event else {
        return false;
    };
    if *object_id == source {
        return false;
    }
    let Some(src) = state.object_or_lki(source) else {
        return false;
    };
    let Some(entering) = state.object_or_lki(*object_id) else {
        return false;
    };
    if !entering.zone.is_battlefield() {
        return false;
    }
    let filter = ObjectFilter::creature()
        .controlled_by(ControllerConstraint::You)
        .excluding_source();
    if !filter.matches_with_source(entering, state, source, src.controller) {
        return false;
    }
    script::power_of(state, *object_id) > script::power_of(state, source)
        || script::toughness_of(state, *object_id) > script::toughness_of(state, source)
}

fn etb_put_counter(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(entering) = trig.entering_object() else {
        return Vec::new();
    };
    // CR 603.4: recheck intervening-if condition on resolution.
    if script::power_of(state, entering) > script::power_of(state, trig.source)
        || script::toughness_of(state, entering) > script::toughness_of(state, trig.source)
    {
        vec![Effect::AddCounters {
            target: trig.source,
            kind: CounterKind::PlusOnePlusOne,
            count: 1,
        }]
    } else {
        Vec::new()
    }
}
