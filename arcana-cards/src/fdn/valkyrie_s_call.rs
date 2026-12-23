// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Valkyrie's Call — `{3}{W}{W}` enchantment.
//! "Whenever a nontoken, non-Angel creature you control dies, return
//! that card to the battlefield under its owner's control with a
//! +1/+1 counter on it. It has flying and is an Angel in addition to
//! its other types."
//!
//! GAP: the card that returns cannot be made an Angel with flying, so it
//! would never be the non-Angel exception and would return each time it
//! died. The ability does nothing.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Valkyrie's Call");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(
            TriggeredAbilityDef {
                id: 1,
                // Any nontoken creature of yours; the ability does nothing
                // (see `valkyrie_raise`).
                trigger_condition: TriggerCondition::ZoneChange {
                    filter: ObjectFilter::creature()
                        .controlled_by(ControllerConstraint::You)
                        .nontoken(),
                    from: Some(Zone::Battlefield),
                    to: Zone::Graveyard(0),
                },
                intervening_if: None,
                effect: valkyrie_raise,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            },
        ),
    )
}

/// "…return that card to the battlefield under its owner's control
/// with a +1/+1 counter on it." GAP: the permanent flying/Angel grant
/// is omitted (no permanent-duration keyword grant, no add-subtype
/// effect).
fn valkyrie_raise(
    _state: &GameState,
    _trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // GAP: the card that returns "has flying and is an Angel", which nothing
    // here can give it, so it would not be the non-Angel exception the next
    // time it died and would return without end. Nothing is returned.
    Vec::new()
}
