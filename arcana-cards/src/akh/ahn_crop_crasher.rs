// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Ahn-Crop Crasher — AKH uncommon. `{2}{R}` 3/2 Minotaur Warrior with
//! Menace. "You may exert this creature as it attacks. When you do,
//! target creature can't block this turn." The seed's touchstone for
//! CR 702.110 Menace.
//!
//! The exert is `with_exert_as_it_attacks`; the "when you do" trigger
//! matches the creature's own exert and forbids its target to block
//! until end of turn (`Effect::ForbidBlocking`).
//!
//! # Rules references
//!
//! * CR 702.110a — Menace. "A creature with menace can't be blocked
//!   except by two or more creatures." Expressed in the engine via
//!   [`arcana_core::combat::AttackerBlockConstraints`] with
//!   `min_blockers = 2`; the enumerator then produces pair-and-larger
//!   subsets of eligible blockers and the apply-side drops
//!   declarations that violate the count constraint.
//!
//! # Engine wiring
//!
//! Menace rides on `base_characteristics.keywords` and dispatches
//! through the layer-aware
//! [`arcana_core::state::GameState::has_keyword`] lookup —
//! [`arcana_core::combat::GameState::block_constraints`] raises
//! `min_blockers` to 2 when it sees the keyword. Menace needs no
//! per-card effect function; the keyword is declarative.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggeredAbilityDef, TriggerFrequency,
};
use arcana_core::types::{
    CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Ahn-Crop Crasher");
    let minotaur = reg.interner_mut().intern("Minotaur");
    let warrior = reg.interner_mut().intern("Warrior");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(minotaur);
    subtypes.0.insert(warrior);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet::default(),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::Menace],
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_exert_as_it_attacks()
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::Custom(arcana_core::triggers::self_exerted),
                intervening_if: None,
                effect: exert_cant_block,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement::target_creature()],
            }),
    )
}

fn exert_cant_block(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::ForbidBlocking {
        target: *id,
        duration: Duration::EndOfTurn,
    }]
}
