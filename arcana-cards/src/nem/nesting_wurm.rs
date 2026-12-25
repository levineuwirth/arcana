// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Nesting Wurm — `{4}{G}{G}` 4/3 Creature — Wurm with Trample.
//!
//! Oracle text:
//! * Trample — base keyword.
//! * "When this creature enters, you may search your library for up to three
//!   cards named Nesting Wurm, reveal them, put them into your hand, then
//!   shuffle." — one optional `SearchLibrary` by exact name.

use arcana_core::effects::{Effect, KeywordAbility, SearchFor, SearchTo};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Nesting Wurm");
    let wurm = reg.interner_mut().intern("Wurm");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(wurm);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Trample],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_tutor_copies,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn etb_tutor_copies(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let named = ObjectFilter {
        name: reg.interner().lookup("Nesting Wurm"),
        ..ObjectFilter::default()
    };
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::SearchLibrary {
            player: trig.controller,
            find: vec![SearchFor::up_to(3, named, SearchTo::Hand { reveal: true })],
            different_names: false,
        }),
        otherwise: None,
    }]
}
