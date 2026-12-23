// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Bloatfly Swarm — `{3}{B}` 0/0 Insect Mutant with Flying.
//!
//! Oracle:
//! * Flying.
//! * This creature enters with five +1/+1 counters on it.
//! * If damage would be dealt to this creature while it has a +1/+1 counter on
//!   it, prevent that damage, remove that many +1/+1 counters from it, then
//!   give each player a rad counter for each +1/+1 counter removed this way.
//!
//! The damage-replacement clause is GAP'd: it is a self-referential
//! replacement effect (prevent damage → remove that many +1/+1 counters →
//! distribute rad counters by the amount removed), which has no expressible
//! triggered/activated form.
//!
//! The counters it enters with are declared with
//! [`EntersWithSpec::Counters`] (CR 614.1c).

use arcana_core::effects::KeywordAbility;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, EntersWithSpec};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Bloatfly Swarm");
    let insect = reg.interner_mut().intern("Insect");
    let mutant = reg.interner_mut().intern("Mutant");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(insect);
    subtypes.0.insert(mutant);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{3}{B}").expect("valid cost")),
        colors: ColorSet::black(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(0)),
        toughness: Some(PtValue::Fixed(0)),
        keywords: vec![KeywordAbility::Flying],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_enters_with(EntersWithSpec::Counters {
                kind: CounterKind::PlusOnePlusOne,
                count: 5,
            }),
    )
    // GAP (replacement): "If damage would be dealt to this creature while it
    // has a +1/+1 counter, prevent that damage, remove that many +1/+1
    // counters, then give each player a rad counter per counter removed." —
    // a self-referential damage replacement, not expressible.
}
