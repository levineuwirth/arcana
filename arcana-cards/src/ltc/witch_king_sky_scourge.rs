// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Witch-king, Sky Scourge — `{5}{B}{R}` 5/5 Legendary Wraith Noble (B/R).
//! Flying, Undying. Whenever you attack with one or more Wraiths, exile the
//! top X cards of your library (X = their total power); you may play them
//! this turn.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, PlayUntil};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Witch-king, Sky Scourge");
    let wraith = reg.interner_mut().intern("Wraith");
    let noble = reg.interner_mut().intern("Noble");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(wraith);
    subtypes.0.insert(noble);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{5}{B}{R}").expect("valid cost")),
        colors: ColorSet::black() | ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(5)),
        toughness: Some(PtValue::Fixed(5)),
        keywords: vec![KeywordAbility::Flying, KeywordAbility::Undying],
        ..Default::default()
    };

    let wraith_filter = script::subtype_filter(reg, "Wraith");

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::you_attack_with(wraith_filter, 1),
                intervening_if: None,
                effect: wraith_attack_impulse,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// X is the total power of the Wraiths that attacked, also of one that has left.
fn wraith_attack_impulse(state: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect> {
    let x: i32 = trig.declared_attackers(state, &script::subtype_filter(reg, "Wraith")).into_iter()
        .filter_map(|id| script::last_known_power(state, id)).sum();
    if x <= 0 { return Vec::new(); }
    vec![Effect::ExileTopMayPlay { player: trig.controller, count: x as u32, until: PlayUntil::EndOfTurn }]
}
