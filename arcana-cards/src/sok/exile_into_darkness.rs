// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Exile into Darkness — `{4}{B}` Sorcery.
//! "Target player sacrifices a creature of their choice with mana value 3 or less.
//! At the beginning of your upkeep, if you have more cards in hand than each opponent, you may return this card from your graveyard to your hand."

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, PlayerId, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Exile into Darkness");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Target player sacrifices a creature of their choice with mana value 3 or less.".into(),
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
    vec![Effect::Sacrifice {
        player: *target_player,
        filter: ObjectFilter::creature().with_max_cmc(3),
        count: 1,
    }]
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
