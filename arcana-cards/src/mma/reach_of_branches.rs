// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Reach of Branches — `{4}{G}` Kindred Instant — Treefolk.
//! "Create a 2/5 green Treefolk Shaman creature token.
//! Whenever a Forest you control enters, you may return this card from your graveyard to your hand."

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Reach of Branches");
    let treefolk = reg.interner_mut().intern("Treefolk");
    let _shaman = reg.interner_mut().intern("Shaman");
    let _treefolk_shaman = reg.interner_mut().intern("Treefolk Shaman");
    let forest = reg.interner_mut().intern("Forest");
    let mut subtypes = SubtypeSet::new();
    subtypes.insert(treefolk);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine(TypeLine::KINDRED | TypeLine::INSTANT),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Create a 2/5 green Treefolk Shaman creature token.".into(),
                target_requirements: vec![],
                modal: None,
                effect: resolve,
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::ZoneChange {
                    filter: ObjectFilter::permanent()
                        .with_types(TypeLine::LAND.into())
                        .with_subtype_sym(forest)
                        .controlled_by(ControllerConstraint::You),
                    from: None,
                    to: Zone::Battlefield,
                },
                intervening_if: None,
                effect: on_forest_enters,
                trigger_zones: vec![Zone::Graveyard(0)],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![],
            }),
    )
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let treefolk = reg.interner().lookup("Treefolk").unwrap_or_default();
    let shaman = reg.interner().lookup("Shaman").unwrap_or_default();
    let token_name = reg
        .interner()
        .lookup("Treefolk Shaman")
        .unwrap_or(treefolk);
    let mut subtypes = SubtypeSet::new();
    subtypes.insert(treefolk);
    subtypes.insert(shaman);
    vec![Effect::CreateToken {
        controller: entry.controller,
        token: TokenDefinition {
            name: token_name,
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            subtypes,
            power: Some(PtValue::Fixed(2)),
            toughness: Some(PtValue::Fixed(5)),
            keywords: vec![],
            abilities: vec![],
        },
    }]
}

fn on_forest_enters(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    if !state
        .objects
        .get(trig.source)
        .is_some_and(|o| o.zone == Zone::Graveyard(trig.controller))
    {
        return Vec::new();
    }
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::ReturnFromGraveyardToHand {
            target: trig.source,
        }),
        otherwise: None,
    }]
}
