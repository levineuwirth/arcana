// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Lys Alana Huntmaster — `{2}{G}{G}` 3/3 green Elf Warrior.
//! "Whenever you cast an Elf spell, you may create a 1/1 green Elf Warrior
//! creature token."
//!
//! GAP: trigger filter for "Elf spell" (subtype on a spell) is not available
//! on ObjectFilter. Using SpellCast with creature-type approximation.

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Lys Alana Huntmaster");
    // A token is named for all its subtypes, as printed (CR 111.4).
    let _ = reg.interner_mut().intern("Elf Warrior");
    let elf = reg.interner_mut().intern("Elf");
    let warrior = reg.interner_mut().intern("Warrior");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elf);
    subtypes.0.insert(warrior);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{G}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet::default(),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            // GAP: SpellCast filter for "Elf subtype" spell not expressible;
            // using creature spell filter as approximation.
            trigger_condition: TriggerCondition::SpellCast {
                filter: Some(ObjectFilter {
                    types_any: Some(TypeLine::CREATURE.into()),
                    ..Default::default()
                }),
                caster: ControllerConstraint::You,
            },
            intervening_if: None,
            effect: on_elf_spell,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn on_elf_spell(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let elf = reg
        .interner()
        .lookup("Elf")
        .expect("Elf interned during register()");
    let warrior = reg
        .interner()
        .lookup("Warrior")
        .expect("Warrior interned during register()");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elf);
    subtypes.0.insert(warrior);
    let token = TokenDefinition {
        name: reg.interner().lookup("Elf Warrior").expect("Elf Warrior interned during register()"),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![],
        abilities: vec![],
    };
    vec![Effect::CreateToken {
        controller: trig.controller,
        token,
    }]
}
