// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Quest for Ancient Secrets — `{U}` enchantment.
//! "Whenever a card is put into your graveyard from anywhere, you may put a
//! quest counter on this enchantment."
//! "Remove five quest counters from this enchantment and sacrifice it: Target
//! player shuffles their graveyard into their library."

use arcana_core::effects::Effect;
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetChoice, TargetRequirement};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Quest for Ancient Secrets");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(
                    card_put_into_your_graveyard,
                ),
                intervening_if: None,
                effect: may_add_quest_counter,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_activated_ability(ActivatedAbilityDef {
                text: "Remove five quest counters from this enchantment and sacrifice it: Target player shuffles their graveyard into their library.".into(),
                cost: ActivationCost {
                    remove_self_counter: Some((CounterKind::Quest, 5)),
                    sacrifice: true,
                    ..ActivationCost::default()
                },
                target_requirements: vec![TargetRequirement::target_player()],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: true,
                face_gate: None,
                effect: shuffle_graveyard_into_library,
            }),
    )
}

fn card_put_into_your_graveyard(
    event: &GameEvent,
    state: &GameState,
    source: ObjectId,
) -> bool {
    let Some(you) = state.object_or_lki(source).map(|o| o.controller) else {
        return false;
    };
    let GameEvent::ZoneChange { object_id, to, .. } = event else {
        return false;
    };
    // CR 603.10a: "put into your graveyard from anywhere" does not look back,
    // so this enchantment does not see itself go.
    *object_id != source
        && *to == Zone::Graveyard(you)
        && state.object_or_lki(*object_id).is_some_and(|o| !o.is_token)
}

fn may_add_quest_counter(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::AddCounters {
            target: trig.source,
            kind: CounterKind::Quest,
            count: 1,
        }),
        otherwise: None,
    }]
}

fn shuffle_graveyard_into_library(
    state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Player(target)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    let ids = script::graveyard_ids_matching(
        state,
        &ObjectFilter::new(),
        *target,
        ctx.controller,
    );
    let mut effects: Vec<Effect> = ids
        .into_iter()
        .map(|id| Effect::PutOnBottomOfLibrary { target: id })
        .collect();
    effects.push(Effect::Shuffle { player: *target });
    effects
}
