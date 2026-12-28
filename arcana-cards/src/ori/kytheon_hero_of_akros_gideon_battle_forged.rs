// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Kytheon, Hero of Akros // Gideon, Battle-Forged — `{W}` Legendary Human Soldier 2/1.
//!
//! Front face (Kytheon):
//! - At end of combat, if Kytheon and at least two other creatures attacked this combat,
//!   exile Kytheon, then return him to the battlefield transformed (Gideon planeswalker).
//!   The intervening if reads the creatures declared as attackers this combat
//!   (`conditions::source_attacked_this_combat`, `others_attacked_this_combat`).
//!   GAP: Kytheon transforms in place; he is not exiled and returned.
//! - {2}{W}: Kytheon gains indestructible until end of turn.
//!   GAP: ActivatedAbilityDef not modeled for transform cards; omitting activated ability.
//!
//! Back face (Gideon, Battle-Forged): Legendary Planeswalker — Gideon, loyalty 3.
//! GAP: back-face-only planeswalker loyalty abilities (+2, +1 indestructible+untap, 0 creature)
//! not modeled (back-face triggered abilities not auto-installed on transform). The +2 is not
//! goad: "attacks Gideon during its controller's next turn if able" names what is attacked,
//! and no attack requirement does.

use arcana_core::conditions;
use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardFace, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Kytheon, Hero of Akros");
    let human_sub = reg.interner_mut().intern("Human");
    let soldier_sub = reg.interner_mut().intern("Soldier");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human_sub);
    subtypes.0.insert(soldier_sub);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };

    // Back face: Gideon, Battle-Forged — Legendary Planeswalker — Gideon, loyalty 3
    let back_name = reg.interner_mut().intern("Gideon, Battle-Forged");
    let gideon_sub = reg.interner_mut().intern("Gideon");
    let mut back_subtypes = SubtypeSet::default();
    back_subtypes.0.insert(gideon_sub);

    let back = CardFace {
        name: back_name,
        characteristics: Characteristics {
            name: back_name,
            colors: ColorSet::white(),
            types: TypeLine::PLANESWALKER.into(),
            subtypes: back_subtypes,
            supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
            loyalty: Some(3),
            ..Default::default()
        },
        spell_ability: None,
    };

    // Front transform trigger: at end of combat step, transform.
    // GAP: "if Kytheon and at least two other creatures attacked this combat" condition
    // not expressible. Wiring on EndCombat step without the attack-count guard.
    reg.register(
        CardDefinition::new(name, chars)
            .with_transform_back(back)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::EndCombat,
                    whose: ControllerConstraint::Any,
                },
                intervening_if: Some(if_kytheon_and_two_others_attacked),
                effect: transform_to_gideon,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_trigger_face_gate(1, 0),
    )
}

fn transform_to_gideon(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    vec![Effect::Transform { target: trig.source }]
}

/// "If Kytheon and at least two other creatures attacked this combat"
/// (CR 603.4): asked as the end of combat step begins and again as the
/// ability resolves.
fn if_kytheon_and_two_others_attacked(
    s: &GameState,
    src: ObjectId,
    _you: PlayerId,
    _reg: &CardRegistry,
) -> bool {
    conditions::source_attacked_this_combat(s, src)
        && conditions::others_attacked_this_combat(s, src) >= 2
}
