// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Phlox, Unorthodox Doctor — `{2}{G}{W}` 3/4 Legendary Denobulan Doctor with
//! Trample.
//! "Whenever a creature you control with a counter on it deals combat damage
//! to a player, draw a card."

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Phlox, Unorthodox Doctor");
    let denobulan = reg.interner_mut().intern("Denobulan");
    let doctor = reg.interner_mut().intern("Doctor");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(denobulan);
    subtypes.0.insert(doctor);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}{W}").expect("valid cost")),
        colors: ColorSet::green() | ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Trample],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::Custom(countered_creature_combat_damage_to_player),
            intervening_if: None,
            effect: on_countered_creature_combat_damage,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn countered_creature_combat_damage_to_player(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::DamageDealt {
        source: dmg_src,
        target: DamageTarget::Player(_),
        amount,
        is_combat: true,
    } = event
    else {
        return false;
    };
    if *amount == 0 {
        return false;
    }
    let Some(you) = state.object_or_lki(source).map(|o| o.controller) else {
        return false;
    };
    let Some(src_obj) = state.object_or_lki(*dmg_src) else {
        return false;
    };
    if src_obj.controller != you || !src_obj.has_any_counter() {
        return false;
    }
    if state.objects.get(*dmg_src).is_some() {
        state.is_creature_now(*dmg_src)
    } else {
        state
            .last_known_characteristics(*dmg_src)
            .map_or(src_obj.characteristics.types.is_creature(), |c| {
                c.types.is_creature()
            })
    }
}

fn on_countered_creature_combat_damage(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::DrawCards {
        player: trig.controller,
        count: 1,
    }]
}
