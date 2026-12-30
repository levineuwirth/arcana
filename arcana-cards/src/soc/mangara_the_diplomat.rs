// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Mangara, the Diplomat — `{3}{W}` 2/4 Legendary Human Cleric with Lifelink.
//! "Whenever an opponent attacks with creatures, if two or more of those
//!  creatures are attacking you and/or planeswalkers you control, draw a
//!  card."
//! "Whenever an opponent casts their second spell each turn, draw a card."

use arcana_core::effects::Effect;
use arcana_core::effects::KeywordAbility;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Mangara, the Diplomat");
    let human = reg.interner_mut().intern("Human");
    let cleric = reg.interner_mut().intern("Cleric");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(cleric);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Lifelink],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::PlayerAttacks { player: ControllerConstraint::Opponent, with: ObjectFilter::creature(), at_least: 1 },
                intervening_if: Some(two_are_attacking_you),
                effect: draw_a_card,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::Custom(an_opponents_second_spell),
                intervening_if: None,
                effect: draw_a_card,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// "If two or more of those creatures are attacking you and/or planeswalkers
/// you control"
fn two_are_attacking_you(state: &GameState, _source: ObjectId, you: PlayerId, _reg: &CardRegistry) -> bool {
    script::count_matching(state, &ObjectFilter::creature().attacking_you_only(), you) >= 2
}

/// "Whenever an opponent casts their second spell each turn"
fn an_opponents_second_spell(event: &arcana_core::events::GameEvent, s: &GameState, source: ObjectId) -> bool {
    script::spell_ordinal(s, event, &ObjectFilter::default()).is_some_and(|(player, n)|
        n == 2 && s.object_or_lki(source).is_some_and(|o| o.controller != player))
}

fn draw_a_card(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    vec![Effect::DrawCards { player: trig.controller, count: 1 }]
}
