// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Rundvelt Hordemaster — `{1}{R}` 1/1 red Goblin Warrior.
//!
//! Oracle:
//! * Other Goblins you control get +1/+1.
//! * Whenever this creature or another Goblin you control dies, exile the top
//!   card of your library. If it's a Goblin creature card, you may cast that
//!   card until the end of your next turn.

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, PlayUntil, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Rundvelt Hordemaster");
    let goblin = reg.interner_mut().intern("Goblin");
    let warrior = reg.interner_mut().intern("Warrior");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(goblin);
    subtypes.0.insert(warrior);

    let goblin_filter =
        script::subtype_filter(reg, "Goblin").controlled_by(ControllerConstraint::You);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };

    // "Other Goblins you control get +1/+1."
    let other_goblins = ObjectFilter::permanent()
        .with_subtype_sym(goblin)
        .excluding_source()
        .controlled_by(ControllerConstraint::You);
    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::filtered_pump(
                NULL_OBJECT_ID,
                other_goblins,
                1,
                1,
                Duration::WhileSourceOnBattlefield,
            )])
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::ZoneChange {
                    filter: goblin_filter,
                    from: Some(Zone::Battlefield),
                    to: Zone::Graveyard(0),
                },
                intervening_if: None,
                effect: exile_top_may_cast,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn exile_top_may_cast(state: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect> {
    let you = trig.controller;
    let Some(&top) = state.player(you).library_top_to_bottom.first() else {
        return Vec::new();
    };
    let goblin = script::subtype_filter(reg, "Goblin").with_types(TypeLine::CREATURE.into());
    if state
        .objects
        .get(top)
        .is_some_and(|card| goblin.matches(card, state, you))
    {
        vec![Effect::ExileTopMayPlay {
            player: you,
            count: 1,
            until: PlayUntil::EndOfYourNextTurn,
        }]
    } else {
        vec![Effect::ExilePermanent { target: top }]
    }
}
