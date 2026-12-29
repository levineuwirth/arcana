// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Orator of Ojutai — `{1}{W}` Creature — Bird Monk 0/4.
//!
//! As an additional cost to cast this spell, you may reveal a Dragon card from
//! your hand.
//! Defender, flying
//! When this creature enters, if you revealed a Dragon card or controlled a
//! Dragon as you cast this spell, draw a card.
//!
//! GAP: "if you revealed a Dragon card or controlled a Dragon as you cast this
//! spell": there is no reveal as an additional cost, and nothing records what you
//! controlled as you cast a spell. The ability asks as it triggers and resolves
//! whether you have a Dragon card in hand or control a Dragon.

use arcana_core::conditions;
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggeredAbilityDef, TriggerFrequency,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Orator of Ojutai");
    let bird = reg.interner_mut().intern("Bird");
    let monk = reg.interner_mut().intern("Monk");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(bird);
    subtypes.0.insert(monk);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(0)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Defender, KeywordAbility::Flying],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfEntersBattlefield,
            intervening_if: Some(if_you_have_a_dragon),
            effect: etb_draw,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

/// What stands in for the reveal and the Dragon you controlled.
fn if_you_have_a_dragon(s: &GameState, _: ObjectId, you: PlayerId, reg: &CardRegistry) -> bool {
    let dragon = script::subtype_filter(reg, "Dragon");
    conditions::you_control_a(s, you, &dragon) || s.objects.iter().any(|o| o.zone == Zone::Hand(you) && dragon.matches(o, s, you))
}

fn etb_draw(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    vec![Effect::DrawCards { player: trig.controller, count: 1 }]
}
