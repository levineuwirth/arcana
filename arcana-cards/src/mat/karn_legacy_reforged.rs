// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Karn, Legacy Reforged — `{5}` */* Legendary Artifact Creature — Golem.
//!
//! * "Karn's power and toughness are each equal to the greatest mana value among
//!   artifacts you control." — characteristic-defining, a printed static.
//! * "At the beginning of your upkeep, add {C} for each artifact you control."
//!   The mana lasts until end of turn. The "can't be spent to cast nonartifact
//!   spells" rider is not expressible (see GAP).

use arcana_core::effects::Effect;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, ManaColor, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Karn, Legacy Reforged");
    let golem = reg.interner_mut().intern("Golem");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(golem);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}").expect("valid cost")),
        colors: ColorSet::colorless(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Star),
        toughness: Some(PtValue::Star),
        ..Default::default()
    };

    // The printed `*`: the greatest mana value among artifacts you control.
    let star = vec![ContinuousEffect::self_pt_cda(
        NULL_OBJECT_ID,
        star_value,
        Duration::WhileSourceOnBattlefield,
    )];
    reg.register(
        CardDefinition::new(name, chars).with_static(star).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::StepBegins {
                step: Step::Upkeep,
                whose: ControllerConstraint::You,
            },
            intervening_if: None,
            effect: add_mana_per_artifact,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn add_mana_per_artifact(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // GAP: "This mana can't be spent to cast nonartifact spells" — a `SpendRestriction`
    // names the one thing its mana may pay for, and this mana may pay for artifact
    // spells, abilities and anything else that is not a spell.
    let n = script::count_matching(
        state,
        &ObjectFilter::permanent()
            .with_types(TypeLine::ARTIFACT.into())
            .controlled_by(ControllerConstraint::You),
        trig.controller,
    );
    if n == 0 {
        return Vec::new();
    }
    vec![Effect::AddMana {
        player: trig.controller,
        mana: vec![ManaUnit::plain(ManaColor::Colorless, trig.source).keep_until_end_of_turn(); n as usize],
    }]
}

/// Power and toughness: the greatest mana value among artifacts its controller
/// controls, Karn's own five among them.
fn star_value(s: &GameState, source: ObjectId) -> (i32, i32) {
    let you = s.objects.get(source).map(|o| o.controller).unwrap_or(0);
    // What is an artifact now: the filter reads types as the layers leave them.
    let artifacts = ObjectFilter::permanent()
        .with_types(TypeLine::ARTIFACT.into())
        .controlled_by(ControllerConstraint::You);
    let n = script::ids_matching(s, &artifacts, you).into_iter()
        .filter_map(|id| s.objects.get(id))
        .map(|o| o.characteristics.mana_value())
        .max()
        .unwrap_or(0) as i32;
    (n, n)
}
