// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Mwonvuli Ooze — `{G}` Ooze.
//! Cumulative upkeep {2}.
//! Power and toughness are each equal to 1 plus twice the number of age
//! counters on it.
//!
//! The `1+*` is a printed static: 1 plus twice the age counters on it.
//! Cumulative upkeep is unexpressible: it is not a recognized
//! KeywordAbility (nor a triggered/activated shape with the demonstrated
//! API — it adds an age counter then a per-counter pay-or-sacrifice), so
//! nothing of its own gives it an age counter.

use arcana_core::layers::{ContinuousEffect, Duration, StarTerm};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Mwonvuli Ooze");
    let ooze = reg.interner_mut().intern("Ooze");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(ooze);

    // GAP: Cumulative upkeep {2} — no KeywordAbility variant / no expressible
    // "add an age counter, then sacrifice unless you pay {2} per age counter".

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{G}").expect("valid cost")),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::StarPlus(1)),
        toughness: Some(PtValue::StarPlus(1)),
        ..Default::default()
    };

    // The printed `1+*`: 1 plus twice the age counters on it.
    let age = reg.interner_mut().intern("age");
    let star = vec![ContinuousEffect::self_pt_from_sum(
        NULL_OBJECT_ID,
        1,
        vec![StarTerm::CountersOnSource { kind: CounterKind::Named(age), each: 2 }],
        Duration::WhileSourceOnBattlefield,
    )];

    reg.register(CardDefinition::new(name, chars).with_static(star))
}
