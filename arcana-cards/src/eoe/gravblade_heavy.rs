// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Gravblade Heavy — `{3}{B}` 3/4 Creature — Human Soldier.
//! "As long as you control an artifact, this creature gets +1/+0 and has
//! deathtouch."

use arcana_core::effects::KeywordAbility;
use arcana_core::layers::{ContinuousEffect, Duration, SelfModification, SourceCondition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::targets::ObjectFilter;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Gravblade Heavy");
    let human = reg.interner_mut().intern("Human");
    let soldier = reg.interner_mut().intern("Soldier");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(soldier);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };

    let controls_artifact = SourceCondition::ControllerControlsAtLeast {
        filter: ObjectFilter::permanent().with_types(TypeLine::ARTIFACT.into()),
        min: 1,
    };

    reg.register(CardDefinition::new(name, chars).with_static(vec![
        ContinuousEffect::conditional_self(
            NULL_OBJECT_ID,
            controls_artifact.clone(),
            SelfModification::ModifyPt {
                power: 1,
                toughness: 0,
            },
            Duration::WhileSourceOnBattlefield,
        ),
        ContinuousEffect::conditional_self(
            NULL_OBJECT_ID,
            controls_artifact,
            SelfModification::GrantKeyword(KeywordAbility::Deathtouch),
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}
