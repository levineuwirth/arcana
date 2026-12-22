// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Council's Deliberation — `{1}{U}` Instant.
//! "Draw a card.
//! Whenever you scry, if you control an Island, you may exile this card from your graveyard. If you do, draw a card."

use arcana_core::conditions;
use arcana_core::effects::Effect;
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Council's Deliberation");
    let _island = reg.interner_mut().intern("Island");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Draw a card.".into(),
                target_requirements: vec![],
                modal: None,
                effect: resolve,
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(on_you_scry),
                intervening_if: Some(if_control_island),
                effect: on_scry_effect,
                trigger_zones: vec![Zone::Graveyard(0)],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![],
            }),
    )
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::DrawCards {
        player: entry.controller,
        count: 1,
    }]
}

fn on_you_scry(event: &GameEvent, state: &GameState, source: ObjectId) -> bool {
    matches!(
        event,
        GameEvent::Scry { player, count }
            if *count > 0
                && state
                    .object_or_lki(source)
                    .is_some_and(|o| o.controller == *player)
    )
}

fn if_control_island(
    s: &GameState,
    _src: ObjectId,
    you: PlayerId,
    reg: &CardRegistry,
) -> bool {
    let Some(island) = reg.interner().lookup("Island") else {
        return false;
    };
    conditions::you_control_a(
        s,
        you,
        &ObjectFilter::permanent()
            .with_types(TypeLine::LAND.into())
            .with_subtype_sym(island),
    )
}

fn on_scry_effect(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    if !script::graveyard_ids_matching(
        state,
        &ObjectFilter::default(),
        trig.controller,
        trig.controller,
    )
    .contains(&trig.source)
    {
        return Vec::new();
    }
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::Sequence(vec![
            Effect::ExileFromGraveyard {
                target: trig.source,
            },
            Effect::DrawCards {
                player: trig.controller,
                count: 1,
            },
        ])),
        otherwise: None,
    }]
}
