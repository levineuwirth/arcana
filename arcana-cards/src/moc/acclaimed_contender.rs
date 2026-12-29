// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Acclaimed Contender — `{2}{W}` Creature — Human Knight 3/3.
//!
//! When this creature enters, if you control another Knight, look at the top
//! five cards of your library. You may reveal a Knight, Aura, Equipment, or
//! legendary artifact card from among them and put it into your hand. Put the
//! rest on the bottom of your library in a random order.

use arcana_core::conditions;
use arcana_core::effects::{DigRest, Effect};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggeredAbilityDef, TriggerFrequency,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Acclaimed Contender");
    let human = reg.interner_mut().intern("Human");
    let knight = reg.interner_mut().intern("Knight");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(knight);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet::default(),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: Some(if_you_control_another_knight),
                effect: look_at_the_top_five,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// "if you control another Knight"
fn if_you_control_another_knight(s: &GameState, src: ObjectId, you: PlayerId, reg: &CardRegistry) -> bool {
    conditions::you_control_others_at_least(s, src, you, &script::subtype_filter(reg, "Knight"), 1)
}

fn look_at_the_top_five(_: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect> {
    let kinds = ["Knight", "Aura", "Equipment"].iter().filter_map(|t| reg.interner().lookup(t)).collect();
    let legendary_artifact = ObjectFilter::new()
        .with_types(TypeLine::ARTIFACT.into())
        .with_supertypes(SupertypeSet(SupertypeSet::LEGENDARY));
    vec![Effect::DigTopN {
        player: trig.controller,
        count: 5,
        filter: Some(ObjectFilter {
            or: Some(Box::new(legendary_artifact)),
            ..ObjectFilter::new().with_subtypes_any(kinds)
        }),
        rest: DigRest::BottomRandom,
    }]
}
