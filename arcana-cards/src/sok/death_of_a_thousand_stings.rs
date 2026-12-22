// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Death of a Thousand Stings — `{4}{B}` Instant — Arcane.
//! "Target player loses 1 life and you gain 1 life.
//! At the beginning of your upkeep, if you have more cards in hand than each opponent, you may return this card from your graveyard to your hand."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, TargetChoice, TargetRequirement};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, PlayerId, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Death of a Thousand Stings");
    let arcane = reg.interner_mut().intern("Arcane");
    let mut subtypes = SubtypeSet::new();
    subtypes.insert(arcane);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::INSTANT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Target player loses 1 life and you gain 1 life.".into(),
                target_requirements: vec![TargetRequirement::target_player()],
                modal: None,
                effect: resolve,
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::Upkeep,
                    whose: ControllerConstraint::You,
                },
                intervening_if: Some(if_more_cards_than_each_opponent),
                effect: on_upkeep,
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
    let Some(TargetChoice::Player(target_player)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    vec![
        Effect::LoseLife {
            player: *target_player,
            amount: 1,
        },
        Effect::GainLife {
            player: entry.controller,
            amount: 1,
        },
    ]
}

fn if_more_cards_than_each_opponent(
    s: &GameState,
    _src: ObjectId,
    you: PlayerId,
    _reg: &CardRegistry,
) -> bool {
    let my_hand = script::hand_size(s, you);
    script::opponents(s, you)
        .into_iter()
        .filter(|&opp| s.player(opp).is_alive())
        .all(|opp| my_hand > script::hand_size(s, opp))
}

fn on_upkeep(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    if !state
        .objects
        .get(trig.source)
        .is_some_and(|o| o.zone == Zone::Graveyard(trig.controller))
    {
        return Vec::new();
    }
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::ReturnFromGraveyardToHand {
            target: trig.source,
        }),
        otherwise: None,
    }]
}
