// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Quandrix, the Proof — `{4}{G}{U}` 6/6 Legendary Creature — Elder Dragon.
//! Flying, trample.
//! Cascade.
//! Instant and sorcery spells you cast from your hand have cascade.
//!
//! Cascade is the keyword and its cast trigger (`keywords::cascade_trigger_def`).
//! GAP (static): "Instant and sorcery spells you cast from your hand have
//! cascade" is a pure continuous ability granting an ability to a class of
//! spells — not a triggered/activated ability and not expressible here.

use arcana_core::effects::KeywordAbility;
use arcana_core::keywords::cascade_trigger_def;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Quandrix, the Proof");
    let elder = reg.interner_mut().intern("Elder");
    let dragon = reg.interner_mut().intern("Dragon");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(elder);
    subtypes.0.insert(dragon);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{G}{U}").expect("valid cost")),
        colors: ColorSet::green() | ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(6)),
        toughness: Some(PtValue::Fixed(6)),
        keywords: vec![KeywordAbility::Flying, KeywordAbility::Trample, KeywordAbility::Cascade],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(cascade_trigger_def(1)),
    )
}
