// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Scourge of the Throne — `{4}{R}{R}` Creature — Dragon 5/5.
//!
//! Flying
//! Dethrone
//! Whenever this creature attacks for the first time each turn, if it's
//! attacking the player with the most life or tied for most life, untap all
//! attacking creatures. After this phase, there is an additional combat phase.

use arcana_core::conditions;
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggeredAbilityDef, TriggerFrequency,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Scourge of the Throne");
    let dragon = reg.interner_mut().intern("Dragon");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(dragon);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(5)),
        toughness: Some(PtValue::Fixed(5)),
        keywords: vec![KeywordAbility::Flying, KeywordAbility::Dethrone],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::Custom(attacks_for_the_first_time),
            intervening_if: Some(if_it_attacks_the_player_with_the_most_life),
            effect: untap_attackers_extra_combat,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

/// "if it's attacking the player with the most life or tied for most life"
fn if_it_attacks_the_player_with_the_most_life(s: &GameState, src: ObjectId, _: PlayerId, _: &CardRegistry) -> bool {
    conditions::source_attacks_the_player_with_the_most_life(s, src)
}

/// "Whenever this creature attacks for the first time each turn".
fn attacks_for_the_first_time(event: &GameEvent, s: &GameState, src: ObjectId) -> bool {
    matches!(event, GameEvent::CreatureAttacks { attacker, .. } if *attacker == src)
        && script::times_attacked_this_turn(s, src) == 1
}

fn untap_attackers_extra_combat(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let attackers = script::ids_matching(
        state,
        &ObjectFilter::creature().attacking_only(),
        trig.controller,
    );
    vec![
        Effect::ForEach {
            targets: attackers,
            effect: Box::new(Effect::Untap { target: NULL_OBJECT_ID }),
        },
        Effect::AdditionalCombatPhase,
    ]
}
