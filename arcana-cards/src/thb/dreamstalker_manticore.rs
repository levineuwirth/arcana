// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Dreamstalker Manticore — `{2}{R}` 4/2 red Enchantment Creature — Manticore.
//! "Whenever you cast your first spell during each opponent's turn, this creature
//! deals 1 damage to any target."

use arcana_core::effects::Effect;
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectOrPlayer, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    your_nth_spell, PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Dreamstalker Manticore");
    let manticore = reg.interner_mut().intern("Manticore");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(manticore);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine(TypeLine::ENCHANTMENT | TypeLine::CREATURE),
        subtypes,
        supertypes: SupertypeSet::default(),
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(your_first_spell_on_an_opponents_turn),
                intervening_if: None,
                effect: spell_deal_damage,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement {
                    filter: TargetFilter::AnyTarget,
                    count: TargetCount::Exactly(1),
                    controller: None,
                }],
            }),
    )
}

/// "Whenever you cast your first spell during each opponent's turn".
fn your_first_spell_on_an_opponents_turn(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    your_nth_spell::<1>(event, state, source)
        && state.object_or_lki(source).is_some_and(|o| o.controller != state.active_player())
}

fn spell_deal_damage(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = trig.targets.targets.first() else { return Vec::new(); };
    match target {
        TargetChoice::Object(id)
        | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id)) => vec![Effect::DealDamage {
            target: DamageTarget::Object(*id),
            amount: 1,
            source: trig.source,
        }],
        TargetChoice::Player(p)
        | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(p)) => vec![Effect::DealDamage {
            target: DamageTarget::Player(*p),
            amount: 1,
            source: trig.source,
        }],
    }
}
