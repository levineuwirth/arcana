// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Gemini Engine — `{6}` 3/4 Artifact Creature — Construct.
//! "Whenever this creature attacks, create a colorless Construct
//! artifact creature token named Twin that's attacking. Its power is
//! equal to this creature's power and its toughness is equal to this
//! creature's toughness. Sacrifice the token at end of combat."
//!
//! The Twin is created attacking and untapped, with the power and toughness
//! this creature has as the ability resolves, and the ability's controller
//! sacrifices it at the next end of combat
//! (`Effect::CreateTokenAttackingSacEoc`).
//! Unverified: that the Twin's power and toughness are set as it is created
//! and do not follow this creature's afterwards (no ruling on disk).

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Gemini Engine");
    let construct = reg.interner_mut().intern("Construct");
    let _twin = reg.interner_mut().intern("Twin");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(construct);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{6}").expect("valid cost")),
        colors: ColorSet::colorless(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        supertypes: SupertypeSet::default(),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfAttacks,
                intervening_if: None,
                effect: on_attacks,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn on_attacks(state: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect> {
    let twin = reg
        .interner()
        .lookup("Twin")
        .expect("Twin interned during register()");
    let construct = reg
        .interner()
        .lookup("Construct")
        .expect("Construct interned during register()");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(construct);
    let token = TokenDefinition {
        name: twin,
        colors: ColorSet::colorless(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(script::power_of(state, trig.source))),
        toughness: Some(PtValue::Fixed(script::toughness_of(state, trig.source))),
        keywords: vec![],
        abilities: vec![],
    };
    vec![Effect::CreateTokenAttackingSacEoc {
        source: trig.source,
        controller: trig.controller,
        token,
        tapped: false,
    }]
}
