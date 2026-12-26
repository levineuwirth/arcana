// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Loyal Inventor — `{2}{U}` 2/3 Human Artificer with Vigilance.
//!
//! "When this creature enters, you may search your library for an artifact card,
//! reveal it, then shuffle. Put that card into your hand if you control an
//! Assassin. Otherwise, put that card on top of your library."
//!
//! * Keyword line → Vigilance.
//! * ETB trigger: if you control an Assassin, tutor an artifact card to hand.
//!   GAP: the "otherwise, put it on top of your library" branch — there is no
//!   tutor-to-top-of-library effect, so only the to-hand branch is modeled
//!   (gated on controlling an Assassin via Effect::Conditional).

use arcana_core::effects::{Condition, Effect, KeywordAbility};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Loyal Inventor");
    let human = reg.interner_mut().intern("Human");
    let artificer = reg.interner_mut().intern("Artificer");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(artificer);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(3)),
        keywords: vec![KeywordAbility::Vigilance],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_search_artifact,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn etb_search_artifact(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    // GAP: "Otherwise, put that card on top of your library." — no
    // tutor-to-top-of-library effect; only the if-you-control-an-Assassin
    // to-hand branch is modeled.
    let assassin = script::subtype_filter(reg, "Assassin")
        .controlled_by(ControllerConstraint::Player(trig.controller));
    vec![Effect::Conditional {
        condition: Condition::ControlPermanentMatching(assassin),
        then: Box::new(Effect::TutorToHand {
            player: trig.controller,
            filter: ObjectFilter::new().with_types(TypeLine::ARTIFACT.into()),
            reveal: true,
        }),
        otherwise: None,
    }]
}
