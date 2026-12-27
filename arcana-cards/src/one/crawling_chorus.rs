// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Crawling Chorus — `{W}` 1/1 white Phyrexian Horror.
//! Toxic 1. "When this creature dies, create a 1/1 colorless Phyrexian Mite
//! artifact creature token with toxic 1 and 'This token can't block.'"

use arcana_core::effects::{Effect, KeywordAbility, TokenDefinition};
use arcana_core::layers::{ContinuousEffect, Duration};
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
    let name = reg.interner_mut().intern("Crawling Chorus");
    // A token is named for all its subtypes, as printed (CR 111.4).
    let _ = reg.interner_mut().intern("Phyrexian Mite");
    let phyrexian = reg.interner_mut().intern("Phyrexian");
    let horror = reg.interner_mut().intern("Horror");
    // Pre-intern the token subtype.
    let _mite = reg.interner_mut().intern("Mite");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(phyrexian);
    subtypes.0.insert(horror);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![KeywordAbility::Toxic(1)],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfDies,
            intervening_if: None,
            effect: make_mite,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn make_mite(_state: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect> {
    let mite = reg.interner().lookup("Mite").unwrap_or_default();
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(mite);
    subtypes.0.insert(
        reg.interner().lookup("Phyrexian").expect("Phyrexian interned during register()"),
    );
    vec![Effect::CreateToken {
        controller: trig.controller,
        token: TokenDefinition {
            name: reg.interner().lookup("Phyrexian Mite")
                .expect("Phyrexian Mite interned during register()"),
            colors: ColorSet::colorless(),
            types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
            subtypes,
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            keywords: vec![KeywordAbility::Toxic(1)],
            abilities: vec![],
        }
        .with_static(vec![ContinuousEffect::filtered_cant_block(
            NULL_OBJECT_ID,
            ObjectFilter::this_object(),
            Duration::WhileSourceOnBattlefield,
        )]),
    }]
}
