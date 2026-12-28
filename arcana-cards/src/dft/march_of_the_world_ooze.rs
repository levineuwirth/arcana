// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! March of the World Ooze — `{3}{G}{G}{G}` Enchantment.
//! "Creatures you control have base power and toughness 6/6 and are Oozes in
//!  addition to their other types."
//! "Whenever an opponent casts a spell, if it's not their turn, you create a
//!  3/3 green Elephant creature token."

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::events::GameEvent;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("March of the World Ooze");
    let ooze = reg.interner_mut().intern("Ooze");
    let _elephant = reg.interner_mut().intern("Elephant");

    let mut ooze_subtypes = SubtypeSet::default();
    ooze_subtypes.0.insert(ooze);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };

    let your_creatures = ObjectFilter::creature().controlled_by(ControllerConstraint::You);

    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![
                ContinuousEffect::filtered_add_subtypes(
                    NULL_OBJECT_ID,
                    your_creatures.clone(),
                    ooze_subtypes,
                    Duration::WhileSourceOnBattlefield,
                ),
                ContinuousEffect::filtered_set_base_pt(
                    NULL_OBJECT_ID,
                    your_creatures,
                    6,
                    6,
                    Duration::WhileSourceOnBattlefield,
                ),
            ])
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(opponent_casts_not_their_turn),
                intervening_if: None,
                effect: create_elephant,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn opponent_casts_not_their_turn(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::SpellCast { controller, .. } = event else {
        return false;
    };
    let Some(you) = state.object_or_lki(source).map(|o| o.controller) else {
        return false;
    };
    *controller != you && *controller != state.active_player()
}

fn create_elephant(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let elephant = reg.interner().lookup("Elephant").expect("Elephant interned");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elephant);
    let token = TokenDefinition {
        name: elephant,
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![],
        abilities: vec![],
    };
    vec![Effect::CreateToken {
        controller: trig.controller,
        token,
    }]
}
