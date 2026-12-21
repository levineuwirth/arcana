// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Bonesplitter — Mirrodin common. `{1}` artifact — Equipment.
//! "Equipped creature gets +2/+0. Equip `{1}`." The seed's touchstone
//! for CR 702.6 (Equip) and CR 704.5q (illegal-attachment SBA).
//!
//! # Rules references
//!
//! * CR 702.6 — Equip. Activated ability; sorcery speed; target
//!   "creature you control"; resolution attaches this Equipment to
//!   the chosen creature.
//! * CR 702.6a — activating Equip moves the attachment to the new
//!   target, removing any prior attachment.
//! * CR 702.6b — an Equipment attached to a creature that changes
//!   control stays attached (no auto-detach); but see 704.5q.
//! * CR 704.5q — an Equipment attached to an illegal permanent
//!   (non-creature) becomes unattached. Handled by
//!   [`arcana_core::sba::apply_state_based_actions`].
//!
//! # Implementation shape
//!
//! `with_equip({1})` on [`CardDefinition`] appends the canonical Equip
//! activated ability (cost + target-creature-you-control + attach
//! effect). The "+2/+0 to equipped creature" pump is a printed static
//! [`ContinuousEffect::attached_pt`] installed via `with_static` with
//! `NULL_OBJECT_ID` (repointed on entry before SBAs, zero ETB trigger).
//! The layer's `applies_to` reads `attached_to` dynamically so the
//! pump follows every re-equip.

use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::types::{CardId, ColorSet, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Bonesplitter");
    let equipment = reg.interner_mut().intern("Equipment");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(equipment);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}").expect("valid cost")),
        colors: ColorSet::new(),
        types: TypeLine::ARTIFACT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_equip(ManaCost::parse("{1}").expect("valid cost"))
            .with_static(vec![ContinuousEffect::attached_pt(
                NULL_OBJECT_ID,
                2,
                0,
                Duration::WhileSourceOnBattlefield,
            )]),
    )
}
