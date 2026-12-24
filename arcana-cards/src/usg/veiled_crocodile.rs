// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Veiled Crocodile — `{2}{U}` enchantment.
//! "When a player has no cards in hand, if this permanent is an
//! enchantment, it becomes a 4/4 Crocodile creature."
//!
//! The trigger sets this permanent's card types to creature and its
//! creature types to Crocodile (CR 205.1a). It is no enchantment
//! afterwards, so the "if this permanent is an enchantment" check keeps
//! it from waking twice. GAP: "when a player has no cards in hand" is a
//! state trigger; a discard that leaves a hand empty stands in for it.

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Veiled Crocodile");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_trigger_time_condition(1).with_triggered_ability(
            TriggeredAbilityDef {
                id: 1,
                // GAP: trigger — "when a player has no cards in hand" is a
                // state trigger; CardDiscarded(Any) + an empty-hand
                // intervening-if is the closest approximation (misses
                // hands emptied by casting/playing the last card).
                trigger_condition: TriggerCondition::CardDiscarded {
                    player: ControllerConstraint::Any,
                },
                intervening_if: Some(if_a_player_has_empty_hand),
                effect: awaken_crocodile,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            },
        ),
    )
}

/// "…a player has no cards in hand…"
fn if_a_player_has_empty_hand(
    s: &GameState,
    src: ObjectId,
    _you: PlayerId,
    _reg: &CardRegistry,
) -> bool {
    is_an_enchantment(s, src)
        && script::all_players(s)
        .into_iter()
        .any(|p| script::hand_size(s, p) == 0)
}

/// "…it becomes a 4/4 Crocodile creature."
fn awaken_crocodile(
    state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    // The trigger-time condition above is not checked again on resolution,
    // so "if this permanent is an enchantment" is checked here as well
    // (CR 603.4): a second trigger already on the stack does nothing.
    if !is_an_enchantment(state, trig.source) {
        return Vec::new();
    }
    // Its card types are set to creature and its creature types to
    // Crocodile: it is no enchantment afterwards (CR 205.1a).
    let mut kinds = SubtypeSet::default();
    for name in ["Crocodile"] {
        if let Some(sym) = reg.interner().lookup(name) { kinds.0.insert(sym); }
    }
    vec![
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::set_card_types(
                trig.source, trig.source, TypeLine::CREATURE.into(),
                Duration::WhileSourceOnBattlefield),
        },
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::set_creature_types(
                trig.source, trig.source, kinds,
                Duration::WhileSourceOnBattlefield),
        },
        Effect::SetBasePT {
            target: trig.source,
            power: 4,
            toughness: 4,
            duration: Duration::WhileSourceOnBattlefield,
        },
    ]
}

/// "…if this permanent is an enchantment…"
fn is_an_enchantment(s: &GameState, src: ObjectId) -> bool {
    s.compute_characteristics(src)
        .is_some_and(|c| c.types.0 & TypeLine::ENCHANTMENT != 0)
}
