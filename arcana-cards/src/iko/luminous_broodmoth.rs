// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Luminous Broodmoth — `{2}{W}{W}` 3/4 Insect with Flying.
//! "Whenever a creature you control without flying dies, return it to
//!  the battlefield under its owner's control with a flying counter on
//!  it."
//!
//! AnotherMatching is not available on ZoneChange, but the source
//! itself HAS flying so the without-flying filter already excludes it.
//! The card returns with a flying counter on it. GAP: the counter gives
//! no flying; a creature that dies with one on it is not returned again.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Luminous Broodmoth");
    let insect = reg.interner_mut().intern("Insect");
    reg.interner_mut().intern("flying");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(insect);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::ZoneChange {
                filter: ObjectFilter::creature()
                    .controlled_by(ControllerConstraint::You)
                    .without_keyword(KeywordAbility::Flying),
                from: Some(Zone::Battlefield),
                to: Zone::Graveyard(0),
            },
            intervening_if: None,
            effect: return_dying_creature,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    )
}

fn return_dying_creature(
    state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(id) = trig.dying_object() else {
        return Vec::new();
    };
    let Some(flying) = reg.interner().lookup("flying").map(CounterKind::Named) else {
        return Vec::new();
    };
    // GAP: a flying counter gives no flying here, so the trigger's "without
    // flying" would bring the same creature back each time it died. One that
    // died with the counter on it is taken to have had flying.
    if state.object_or_lki(id).is_some_and(|o| o.count_counters(flying.clone()) > 0) {
        return Vec::new();
    }
    vec![Effect::ReturnFromGraveyardAs {
        target: id,
        controller: None,
        tapped: false,
        transformed: false,
        counters: vec![(flying, 1)],
        becomes: Vec::new(),
    }]
}
