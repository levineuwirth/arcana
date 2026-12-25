// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Embermouth Sentinel — `{2}` 2/1 colorless artifact creature (Chimera).
//! "When this creature enters, you may search your library for a basic
//! land card, reveal it, then shuffle and put that card on top. If you
//! control a Dragon, put that card onto the battlefield tapped instead."
//!
//! GAP: "shuffle and put that card on top" — no tutor puts its find on top
//! of the library. Without a Dragon, the card goes to hand as best effort.
//! NOTE: NOT an intervening-if — the ETB trigger fires regardless of Dragon
//! control; "if you control a Dragon" only switches the search destination
//! WITHIN the effect. Gating the whole trigger would wrongly suppress the
//! unconditional search.

use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Embermouth Sentinel");
    let chimera = reg.interner_mut().intern("Chimera");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(chimera);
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
                effect: on_enters,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn on_enters(
    state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let player = trig.controller;
    let filter = ObjectFilter::new()
        .with_types(TypeLine::LAND.into())
        .with_supertypes(SupertypeSet(SupertypeSet::BASIC));
    let dragon = reg.interner().lookup("Dragon").expect("Dragon is a creature type");
    let dragons = ObjectFilter::permanent()
        .with_subtype_sym(dragon)
        .controlled_by(ControllerConstraint::You);
    let search = if script::count_matching(state, &dragons, player) > 0 {
        Effect::TutorToBattlefield { player, filter, tapped: true }
    } else {
        // GAP: "shuffle and put that card on top" — the card goes to hand.
        Effect::TutorToHand { player, filter, reveal: true }
    };
    vec![Effect::May { player, then: Box::new(search), otherwise: None }]
}
