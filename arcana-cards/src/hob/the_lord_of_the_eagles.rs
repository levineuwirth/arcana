// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! The Lord of the Eagles — `{7}{U}{U}` 8/8 Legendary Bird Noble.
//! Flash, flying.
//! "This spell costs `{X}` less to cast, where X is the total power of creatures
//! you control with flying."

use arcana_core::effects::KeywordAbility;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter};
use arcana_core::types::{CardId, ColorSet, PlayerId, PtValue, SubtypeSet, SupertypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("The Lord of the Eagles");
    let bird = reg.interner_mut().intern("Bird");
    let noble = reg.interner_mut().intern("Noble");

    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(bird);
    subtypes.0.insert(noble);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{7}{U}{U}").expect("valid cost")),
        colors: ColorSet::blue(),
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(8)),
        toughness: Some(PtValue::Fixed(8)),
        keywords: vec![KeywordAbility::Flash, KeywordAbility::Flying],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_cost_reduction(flying_total_power_reduction),
    )
}

fn flying_total_power_reduction(
    state: &GameState,
    _card: ObjectId,
    caster: PlayerId,
    _reg: &CardRegistry,
) -> u32 {
    let filter = ObjectFilter::creature()
        .controlled_by(ControllerConstraint::You)
        .with_keyword(KeywordAbility::Flying);
    let total: i32 = script::ids_matching(state, &filter, caster)
        .into_iter()
        .map(|id| script::power_of(state, id))
        .sum();
    total.max(0) as u32
}
