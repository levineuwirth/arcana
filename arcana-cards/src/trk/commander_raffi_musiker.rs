// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Commander Raffi Musiker — `{2}{B}` 3/2 Legendary Human Officer.
//! When Commander Musiker enters, choose one —
//! • Exile up to one target card from a graveyard. You gain 2 life.
//! • Investigate. You lose 2 life.

use arcana_core::effects::{CommodityToken, Effect};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggerMode, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Commander Raffi Musiker");
    let human = reg.interner_mut().intern("Human");
    let officer = reg.interner_mut().intern("Officer");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(officer);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: unused_modal_fallback,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_trigger_modes(
                1,
                vec![
                    TriggerMode {
                        description: "Exile up to one target card from a graveyard. You gain 2 life.".into(),
                        target_requirements: vec![TargetRequirement {
                            filter: TargetFilter::Card {
                                zone: Zone::Graveyard(0),
                                filter: ObjectFilter::default(),
                            },
                            count: TargetCount::UpTo(1),
                            controller: Some(ControllerConstraint::Any),
                        }],
                        effect: mode_exile_and_gain_life,
                    },
                    TriggerMode {
                        description: "Investigate. You lose 2 life.".into(),
                        target_requirements: Vec::new(),
                        effect: mode_investigate_and_lose_life,
                    },
                ],
            ),
    )
}

fn unused_modal_fallback(
    _state: &GameState,
    _trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    Vec::new()
}

fn mode_exile_and_gain_life(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let mut effects = Vec::new();
    if let Some(TargetChoice::Object(id)) = trig.targets.targets.first() {
        effects.push(Effect::ExileFromGraveyard { target: *id });
    }
    effects.push(Effect::GainLife {
        player: trig.controller,
        amount: 2,
    });
    effects
}

fn mode_investigate_and_lose_life(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![
        Effect::CreateCommodityToken {
            controller: trig.controller,
            kind: CommodityToken::Clue,
            count: 1,
        },
        Effect::LoseLife {
            player: trig.controller,
            amount: 2,
        },
    ]
}
