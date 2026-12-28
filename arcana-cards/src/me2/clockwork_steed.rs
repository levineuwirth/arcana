// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Clockwork Steed — `{4}` 0/3 colorless Artifact Creature — Horse. "This creature
//! enters with four +1/+0 counters on it." "This creature can't be blocked by artifact
//! creatures." — filtered can't-be-blocked (only by a creature type) is not
//! expressible; GAP'd. "At end of combat, if this creature attacked or blocked this
//! combat, remove a +1/+0 counter from it." — the intervening if is
//! `conditions::source_attacked_or_blocked_this_combat`. "{X}, {T}: Put up
//! to X +1/+0 counters on this creature... can't exceed four. Activate only during
//! your upkeep." — X-cost + upkeep-only timing + the four-cap rider are not
//! expressible; the ability is GAP'd.
//!
//! The counters it enters with are declared with
//! [`EntersWithSpec::Counters`] (CR 614.1c).

use arcana_core::conditions;
use arcana_core::effects::Effect;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, EntersWithSpec};
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Step;
use arcana_core::types::{CardId, ColorSet, CounterKind, PlayerId, PtValue, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Clockwork Steed");
    let horse = reg.interner_mut().intern("Horse");
    let _plus = reg.interner_mut().intern("+1/+0");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(horse);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}").expect("valid cost")),
        colors: ColorSet::colorless(),
        types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        subtypes,
        power: Some(PtValue::Fixed(0)),
        toughness: Some(PtValue::Fixed(3)),
        ..Default::default()
    };

    let enters_with = CounterKind::Named(reg.interner_mut().intern("+1/+0"));
    // GAP: "can't be blocked by artifact creatures" — filtered (by-type) evasion not expressible.
    // GAP: "{X}, {T}: Put up to X +1/+0 counters (cap 4), only during your upkeep" — X-cost,
    //   timing restriction, and the cap rider are not expressible.
    reg.register(
        CardDefinition::new(name, chars)
            .with_enters_with(EntersWithSpec::Counters { kind: enters_with, count: 4 })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::StepBegins {
                    step: Step::EndCombat,
                    whose: ControllerConstraint::Any,
                },
                intervening_if: Some(if_attacked_or_blocked_this_combat),
                effect: end_combat_remove_counter,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

fn end_combat_remove_counter(
    _state: &GameState,
    trig: &PendingTrigger,
    reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(plus) = reg.interner().lookup("+1/+0") else { return Vec::new(); };
    vec![Effect::RemoveCounters {
        target: trig.source,
        kind: CounterKind::Named(plus),
        count: 1,
    }]
}

/// "If this creature attacked or blocked this combat" (CR 603.4): asked as
/// the end of combat step begins and again as the ability resolves.
fn if_attacked_or_blocked_this_combat(
    s: &GameState,
    src: ObjectId,
    _you: PlayerId,
    _reg: &CardRegistry,
) -> bool {
    conditions::source_attacked_or_blocked_this_combat(s, src)
}
