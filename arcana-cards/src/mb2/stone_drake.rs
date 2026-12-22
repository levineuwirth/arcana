// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Stone Drake — `{3}{U}{B}` 4/4 Drake with Flying.
//! "Flying
//! When Stone Drake enters the battlefield, choose one —
//! • Distract — Tap target land. Draw a card.
//! • Enthrall — Target player discards a card for each spell you've cast this
//! turn."

use arcana_core::effects::{DiscardChoice, Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ObjectFilter, ObjectOrPlayer, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggerMode, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Stone Drake");
    let drake = reg.interner_mut().intern("Drake");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(drake);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{U}{B}").expect("valid cost")),
        colors: ColorSet::blue() | ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_modal_placeholder,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_trigger_modes(
                1,
                vec![
                    TriggerMode {
                        description: "Distract — Tap target land. Draw a card.".into(),
                        target_requirements: vec![TargetRequirement {
                            filter: TargetFilter::Permanent(
                                ObjectFilter::new().with_types(TypeLine::LAND.into()),
                            ),
                            count: TargetCount::Exactly(1),
                            controller: None,
                        }],
                        effect: distract_mode,
                    },
                    TriggerMode {
                        description: "Enthrall — Target player discards a card for each spell you've cast this turn.".into(),
                        target_requirements: vec![TargetRequirement::target_player()],
                        effect: enthrall_mode,
                    },
                ],
            ),
    )
}

fn etb_modal_placeholder(
    _state: &GameState,
    _trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    Vec::new()
}

fn distract_mode(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = trig.targets.targets.first() else {
        return Vec::new();
    };
    let land_id = match target {
        TargetChoice::Object(id) => *id,
        TargetChoice::Player(_) => return Vec::new(),
        TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id)) => *id,
        TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(_)) => return Vec::new(),
    };
    vec![
        Effect::Tap { target: land_id },
        Effect::DrawCards {
            player: trig.controller,
            count: 1,
        },
    ]
}

fn enthrall_mode(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = trig.targets.targets.first() else {
        return Vec::new();
    };
    let player = match target {
        TargetChoice::Player(p) => *p,
        TargetChoice::Object(_) => return Vec::new(),
        TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(p)) => *p,
        TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(_)) => return Vec::new(),
    };
    let count = script::spells_cast_this_turn(state, &ObjectFilter::new(), trig.controller);
    if count == 0 {
        return Vec::new();
    }
    vec![Effect::Discard {
        player,
        count,
        choice: DiscardChoice::ControllerChooses,
    }]
}
