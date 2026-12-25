// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Compass Gnome — `{2}` 2/1 colorless Artifact Creature — Gnome.
//! "When this creature enters, you may search your library for a basic land card or Cave
//! card, reveal it, then shuffle and put that card on top."
//! GAP: "shuffle and put that card on top" — no library search does that. Using TutorToHand
//! as partial approximation (puts to hand not top of library).

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{
    listed_subtype, CardId, ColorSet, PtValue, SmallString, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Compass Gnome");
    let gnome = reg.interner_mut().intern("Gnome");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(gnome);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}").expect("valid cost")),
        colors: ColorSet::colorless(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        supertypes: SupertypeSet::default(),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_tutor_land,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

const CAVE: SmallString = listed_subtype("Cave");

fn is_basic_land_or_cave(obj: &GameObject, _state: &GameState) -> bool {
    let chars = &obj.characteristics;
    (chars.types.is_land() && chars.supertypes.is_basic()) || chars.subtypes.contains(CAVE)
}

fn etb_tutor_land(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    // GAP: "put on top of library" not matching TutorToHand.
    vec![Effect::May {
        player: trig.controller,
        then: Box::new(Effect::TutorToHand {
            player: trig.controller,
            filter: ObjectFilter {
                custom: Some(is_basic_land_or_cave),
                ..ObjectFilter::default()
            },
            reveal: true,
        }),
        otherwise: None,
    }]
}
