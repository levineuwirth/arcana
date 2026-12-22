// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Shadow in the Warp — `{1}{R}{G}` enchantment.
//! "The first creature spell you cast each turn costs {2} less to cast."
//! "Whenever an opponent casts their first noncreature spell each turn, this
//! enchantment deals 2 damage to that player."

use arcana_core::effects::Effect;
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Shadow in the Warp");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}{G}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::green(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    let first_creature_filter = ObjectFilter {
        types: Some(TypeLine::CREATURE.into()),
        custom: Some(is_first_creature_spell_this_turn),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::spell_cost_modifier(
                NULL_OBJECT_ID,
                first_creature_filter,
                ControllerConstraint::You,
                -2,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(opponent_first_noncreature_spell),
                intervening_if: None,
                effect: deal_two_to_caster,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn is_first_creature_spell_this_turn(spell: &GameObject, state: &GameState) -> bool {
    script::spells_cast_this_turn(
        state,
        &ObjectFilter::new().with_types(TypeLine::CREATURE.into()),
        spell.controller,
    ) == 0
}

fn opponent_first_noncreature_spell(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let GameEvent::SpellCast {
        object_id,
        controller,
        ..
    } = event
    else {
        return false;
    };
    let Some(src) = state.object_or_lki(source) else {
        return false;
    };
    if *controller == src.controller {
        return false;
    }
    let noncreature = ObjectFilter::new().without_types(TypeLine::CREATURE.into());
    let Some(spell) = state.object_or_lki(*object_id) else {
        return false;
    };
    if !noncreature.matches(spell, state, src.controller) {
        return false;
    }
    script::spells_cast_this_turn(state, &noncreature, *controller) == 1
}

fn deal_two_to_caster(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(caster) = trig.triggering_caster() else {
        return Vec::new();
    };
    vec![Effect::DealDamage {
        source: trig.source,
        target: DamageTarget::Player(caster),
        amount: 2,
    }]
}
