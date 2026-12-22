// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Fiery Temper — `{1}{R}{R}` instant, "Fiery Temper deals 3
//! damage to any target." Madness `{R}`. Torment common. The
//! seed's touchstone for CR 702.34 Madness: a discard replacement
//! that routes the card to exile with a `madness_pending` marker,
//! and a cast pipeline that reads that marker to offer a
//! [`CastModifier::Madness`] alternative cost.
//!
//! # Rules references
//!
//! * CR 702.34a — Madness is a replacement effect (discard→exile)
//!   paired with a triggered ability (cast for the madness cost or
//!   go to graveyard). This engine's Phase 2 implementation folds
//!   the two into a single-step pipeline: the replacement exiles
//!   with a flag; the legal-action enumerator emits a madness-cast
//!   for flagged cards. The explicit trigger-on-stack window is a
//!   TODO for when response-to-madness cards enter scope.
//! * CR 601.2f — Madness is an *alternative* cost; `CastModifier::-
//!   Madness` sits in the same slot as `CastModifier::Flashback`
//!   and is mutually exclusive with a normal cast.
//! * CR 400.7 — Zone changes re-id the object; the flag doesn't
//!   travel across that re-id, so the post-cast stack entry is
//!   clean and routes to its normal destination (graveyard for
//!   non-permanents) on leave-stack — the exile was a stepping
//!   stone, not the post-resolution zone.

use arcana_core::effects::Effect;
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice, TargetRequirement};
use arcana_core::types::{CardId, ColorSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Fiery Temper");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_spell_ability(SpellAbilityDef {
                text: "Fiery Temper deals 3 damage to any target.".into(),
                target_requirements: vec![TargetRequirement::any_target()],
                modal: None,
                effect: resolve,
            })
            .with_madness(ManaCost::parse("{R}").expect("valid madness cost")),
    )
}

fn resolve(
    _state: &GameState,
    entry: &StackEntry,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = entry.targets.targets.first() else { return Vec::new(); };
    let dt = match target {
        TargetChoice::Object(id) => DamageTarget::Object(*id),
        TargetChoice::Player(p) => DamageTarget::Player(*p),
        TargetChoice::ObjectOrPlayer(o) => match o {
            ObjectOrPlayer::Object(id) => DamageTarget::Object(*id),
            ObjectOrPlayer::Player(p) => DamageTarget::Player(*p),
        },
    };
    vec![Effect::DealDamage {
        source: entry.source,
        target: dt,
        amount: 3,
    }]
}
