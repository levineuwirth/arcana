// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Lictor — `{3}{G}` Creature — Tyranid 3/3.
//!
//! Flash
//! Pheromone Trail — When this creature enters, if a creature entered the
//! battlefield under an opponent's control this turn, create a 3/3 green
//! Tyranid Warrior creature token with trample.

use arcana_core::conditions;
use arcana_core::effects::{Effect, KeywordAbility, TokenDefinition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggeredAbilityDef, TriggerFrequency,
};
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Lictor");
    let tyranid = reg.interner_mut().intern("Tyranid");
    reg.interner_mut().intern("Warrior");
    reg.interner_mut().intern("Tyranid Warrior");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(tyranid);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Flash],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfEntersBattlefield,
            intervening_if: Some(if_an_opponents_creature_entered),
            effect: make_a_warrior,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

/// "if a creature entered the battlefield under an opponent's control this
/// turn"
fn if_an_opponents_creature_entered(s: &GameState, _: ObjectId, you: PlayerId, _: &CardRegistry) -> bool {
    conditions::entered_this_turn(s, you, &ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent))
}

/// "…create a 3/3 green Tyranid Warrior creature token with trample."
fn make_a_warrior(_: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect> {
    let mut subtypes = SubtypeSet::default();
    subtypes.0.extend(["Tyranid", "Warrior"].iter().filter_map(|t| reg.interner().lookup(t)));
    vec![Effect::CreateToken {
        controller: trig.controller,
        token: TokenDefinition {
            name: reg.interner().lookup("Tyranid Warrior").expect("interned during register()"),
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(3)),
            toughness: Some(PtValue::Fixed(3)),
            keywords: vec![KeywordAbility::Trample],
            abilities: vec![],
        },
    }]
}
