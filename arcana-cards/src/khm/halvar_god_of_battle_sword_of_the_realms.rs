// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Halvar, God of Battle // Sword of the Realms — `{2}{W}{W}` white MDFC.
//! Front: Legendary Creature — God 4/4, white.
//!   "Creatures you control that are enchanted or equipped have double strike."
//!   "At the beginning of each combat, you may attach target Aura or Equipment
//!    attached to a creature you control to target creature you control."
//! Back: Legendary Artifact — Equipment (cast for `{1}{W}`).
//!   "Equipped creature gets +2/+0 and has vigilance."
//!   "Whenever equipped creature dies, return it to its owner's hand."
//!   "Equip {1}{W}"
//! GAP: "attach target Aura or Equipment to target creature" — attach-reroute at
//!      beginning of combat not expressible (no Aura/Equipment filter for targets,
//!      no reroute-attach effect).
//! GAP: "whenever equipped creature dies, return it to its owner's hand" —
//!      back-face-only triggered ability; triggers live on CardDefinition not on face.
//! Back-face Equip {1}{W} wired via `with_equip_face_gated({1}{W}, 1)` (face-gated
//! to the back/Equipment face; MDFC back-cast sets visible_face=1). The back-face
//! pump (+2/+0, vigilance) is installed as attached_pt + attached_keyword
//! continuous effects from an ETB trigger; both are inert while unattached, so the
//! trigger also firing for the front-face creature (definition-level triggers are
//! shared across faces) is a functional no-op — creatures can't be equipped to.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardFace, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Halvar, God of Battle");
    let god = reg.interner_mut().intern("God");
    let mut front_subs = SubtypeSet::default();
    front_subs.0.insert(god);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes: front_subs,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(4)),
        toughness: Some(PtValue::Fixed(4)),
        // GAP: "creatures enchanted or equipped have double strike" — continuous
        // effect conditioned on enchanted/equipped status not expressible.
        keywords: vec![],
        ..Default::default()
    };

    let back_name = reg.interner_mut().intern("Sword of the Realms");
    let equipment = reg.interner_mut().intern("Equipment");
    let mut back_subs = SubtypeSet::default();
    back_subs.0.insert(equipment);

    let back = CardFace {
        name: back_name,
        characteristics: Characteristics {
            name: back_name,
            mana_cost: Some(ManaCost::parse("{1}{W}").expect("valid back cost")),
            colors: ColorSet::white(),
            types: TypeLine(TypeLine::ARTIFACT),
            subtypes: back_subs,
            supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
            // MDFC back: `with_equip_face_gated` only records the Equip keyword onto
            // a Transform back face, so record it here on the MDFC back manually.
            keywords: vec![KeywordAbility::Equip(ManaCost::parse("{1}{W}").expect("valid cost"))],
            ..Default::default()
        },
        spell_ability: None,
    };

    reg.register(
        CardDefinition::new(name, chars)
            // The front face's.
            .with_static(vec![
                ContinuousEffect::filtered_keyword(
                    NULL_OBJECT_ID,
                    ObjectFilter::creature().enchanted_or_equipped().controlled_by(ControllerConstraint::You),
                    KeywordAbility::DoubleStrike,
                    Duration::WhileSourceShowsFace(0),
                ),
            ])
            .with_mdfc_back(back)
            // GAP: "At the beginning of each combat, you may attach target Aura or Equipment
            // to target creature" — attach-reroute trigger not expressible.
            // Back face "Sword of the Realms": Equip {1}{W} (face-gated to the
            // back/Equipment face; MDFC back-cast sets visible_face=1 so face 1 gates).
            .with_equip_face_gated(ManaCost::parse("{1}{W}").expect("valid equip cost"), 1)
            // Back-face static "Equipped creature gets +2/+0 and has vigilance":
            // installed on ETB; inert unless this object is attached to a creature.
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: etb_install_attached_pump,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
        // GAP: back-face triggered "whenever equipped creature dies, return it to its
        // owner's hand" — back-face-only triggered ability not modeled (engine debt).
    )
}

/// ETB trigger: install the back-face "equipped creature gets +2/+0 and
/// has vigilance" continuous effects anchored to this object. Both are
/// inert while unattached (incl. whenever the front-face creature is the
/// battlefield object).
fn etb_install_attached_pump(
    _state: &GameState,
    trig: &PendingTrigger,
    _: &CardRegistry,
) -> Vec<Effect> {
    vec![
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::attached_pt(
                trig.source,
                2,
                0,
                Duration::WhileSourceOnBattlefield,
            ),
        },
        Effect::InstallContinuousEffect {
            effect: ContinuousEffect::attached_keyword(
                trig.source,
                KeywordAbility::Vigilance,
                Duration::WhileSourceOnBattlefield,
            ),
        },
    ]
}
