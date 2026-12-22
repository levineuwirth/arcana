// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Hemmer, Fixing What Is Broken — `{W}{U}` 2/3 Legendary Aenar Artificer.
//! "During your turn, Spacecraft you control have hexproof."
//! "Whenever Hemmer becomes tapped, draw a card, then discard a card."

use arcana_core::effects::{DiscardChoice, Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Hemmer, Fixing What Is Broken");
    let aenar = reg.interner_mut().intern("Aenar");
    let artificer = reg.interner_mut().intern("Artificer");
    let spacecraft = reg.interner_mut().intern("Spacecraft");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aenar);
    subtypes.0.insert(artificer);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{W}{U}").expect("valid cost")),
        colors: ColorSet::white() | ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::filtered_keyword(
                NULL_OBJECT_ID,
                ObjectFilter::permanent()
                    .with_types(TypeLine::ARTIFACT.into())
                    .with_subtype_sym(spacecraft)
                    .controlled_by(ControllerConstraint::You),
                KeywordAbility::Hexproof,
                Duration::WhileControllerTurn,
            )])
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfBecomesTapped,
                intervening_if: None,
                effect: on_tapped_loot,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn on_tapped_loot(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![
        Effect::DrawCards {
            player: trig.controller,
            count: 1,
        },
        Effect::Discard {
            player: trig.controller,
            count: 1,
            choice: DiscardChoice::ControllerChooses,
        },
    ]
}
