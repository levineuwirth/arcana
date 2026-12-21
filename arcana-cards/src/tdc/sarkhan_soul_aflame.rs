// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Sarkhan, Soul Aflame — `{1}{U}{R}` 2/4 Legendary Human Shaman.
//!
//! Oracle:
//! * Dragon spells you cast cost {1} less to cast. (static cost reduction — GAP)
//! * Whenever a Dragon you control enters, you may have Sarkhan become a copy
//!   of it until end of turn (copy-self transform — GAP).

use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;
use arcana_core::effects::Effect;
use arcana_core::targets::ObjectFilter;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Sarkhan, Soul Aflame");
    let human = reg.interner_mut().intern("Human");
    let shaman = reg.interner_mut().intern("Shaman");
    let dragon = reg.interner_mut().intern("Dragon");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(shaman);
    let _ = dragon;

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{U}{R}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };

    // GAP: "Dragon spells you cast cost {1} less to cast." — static cost
    // reduction is not expressible with the demonstrated Effect/ability API.

    reg.register(
        CardDefinition::new(name, chars)
            // Trigger fires on a Dragon you control entering; the "become a
            // copy of it" payload is unexpressible (no self-copy effect),
            // so the effect body is empty.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::ZoneChange {
                    filter: ObjectFilter::creature()
                        .controlled_by(ControllerConstraint::You),
                    from: None,
                    to: Zone::Battlefield,
                },
                intervening_if: None,
                effect: dragon_enters_become_copy,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn dragon_enters_become_copy(
    _state: &GameState,
    _trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // GAP: "you may have Sarkhan become a copy of it until end of turn,
    // except its name is Sarkhan, Soul Aflame and it's legendary" — there is
    // no Effect to make THIS permanent become a copy of another existing
    // permanent (CopyPermanent mints a new token; it does not transform self).
    Vec::new()
}
