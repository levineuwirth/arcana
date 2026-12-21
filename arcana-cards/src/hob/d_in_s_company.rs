// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Dáin's Company — `{R}{W}` 2/2 Dwarf Warrior.
//! "This creature has lifelink as long as you control another Dwarf.
//! When this creature enters, look at the top four cards of your library. You
//! may reveal a Dwarf or Equipment card from among them and put it into your
//! hand. Put the rest on the bottom of your library in a random order."

use arcana_core::effects::{DigRest, Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Dáin's Company");
    let dwarf = reg.interner_mut().intern("Dwarf");
    let warrior = reg.interner_mut().intern("Warrior");
    let _ = reg.interner_mut().intern("Equipment");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(dwarf);
    subtypes.0.insert(warrior);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{R}{W}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };

    let another_dwarf = ObjectFilter::permanent()
        .with_subtype_sym(dwarf)
        .excluding_source();

    reg.register(
        CardDefinition::new(name, chars)
            .with_static(vec![ContinuousEffect::conditional_self(
                NULL_OBJECT_ID,
                SourceCondition::ControllerControlsAtLeast {
                    filter: another_dwarf,
                    min: 1,
                },
                SelfModification::GrantKeyword(KeywordAbility::Lifelink),
                Duration::WhileSourceOnBattlefield,
            )])
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: on_etb,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn on_etb(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let mut syms = Vec::new();
    if let Some(dwarf) = reg.interner().lookup("Dwarf") {
        syms.push(dwarf);
    }
    if let Some(equipment) = reg.interner().lookup("Equipment") {
        syms.push(equipment);
    }
    vec![Effect::DigTopN {
        player: trig.controller,
        count: 4,
        filter: Some(ObjectFilter::new().with_subtypes_any(syms)),
        rest: DigRest::BottomRandom,
    }]
}
