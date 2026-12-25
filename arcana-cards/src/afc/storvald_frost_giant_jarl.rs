// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Storvald, Frost Giant Jarl — `{4}{G}{W}{U}` 7/7 Legendary Giant with Ward {3}.
//!
//! Oracle:
//! * Ward {3}.
//! * Other creatures you control have ward {3}. (No static keyword-grant
//!   primitive here — GAP'd.)
//! * Whenever Storvald enters or attacks, choose one or both —
//!     • Target creature has base P/T 7/7 until end of turn.
//!     • Target creature has base P/T 1/1 until end of turn.
//!   (Each of the two triggers, enters and attacks, has three modes: either
//!   half, or both with a target for each.)

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Storvald, Frost Giant Jarl");
    let giant = reg.interner_mut().intern("Giant");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(giant);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{4}{G}{W}{U}").expect("valid cost")),
        colors: ColorSet::green() | ColorSet::white() | ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(7)),
        toughness: Some(PtValue::Fixed(7)),
        keywords: vec![KeywordAbility::Ward(
            ManaCost::parse("{3}").expect("valid cost"),
        )],
        ..Default::default()
    };

    // GAP: "Other creatures you control have ward {3}" — no static
    // keyword-grant primitive available; static omitted.
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::SelfEntersBattlefield,
                intervening_if: None,
                effect: modal_dispatch_placeholder,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_triggered_ability(TriggeredAbilityDef {
                id: 2,
                trigger_condition: TriggerCondition::SelfAttacks,
                intervening_if: None,
                effect: modal_dispatch_placeholder,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            })
            .with_trigger_modes(1, one_or_both())
            .with_trigger_modes(2, one_or_both()),
    )
}

/// "Choose one or both —": either half, or both with a target for each.
fn one_or_both() -> Vec<arcana_core::triggers::TriggerMode> {
    let seven = "Target creature has base power and toughness 7/7 until end of turn.";
    let one = "Target creature has base power and toughness 1/1 until end of turn.";
    vec![
        arcana_core::triggers::TriggerMode {
            description: seven.into(),
            target_requirements: vec![TargetRequirement::target_creature()],
            effect: set_seven_seven,
        },
        arcana_core::triggers::TriggerMode {
            description: one.into(),
            target_requirements: vec![TargetRequirement::target_creature()],
            effect: set_one_one,
        },
        arcana_core::triggers::TriggerMode {
            description: format!("{seven} {one}"),
            target_requirements: vec![
                TargetRequirement::target_creature(),
                TargetRequirement::target_creature(),
            ],
            effect: set_both,
        },
    ]
}

fn modal_dispatch_placeholder(_state: &GameState, _trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    Vec::new()
}

/// The `nth` target gets base power and toughness `size`/`size`.
fn set_base(trig: &PendingTrigger, nth: usize, size: i32) -> Vec<Effect> {
    match trig.targets.targets.get(nth) {
        Some(TargetChoice::Object(id)) => vec![Effect::SetBasePT {
            target: *id,
            power: size,
            toughness: size,
            duration: Duration::EndOfTurn,
        }],
        _ => Vec::new(),
    }
}

fn set_seven_seven(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    set_base(trig, 0, 7)
}

fn set_one_one(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    set_base(trig, 0, 1)
}

/// Both modes, in printed order (CR 700.2).
fn set_both(_state: &GameState, trig: &PendingTrigger, _reg: &CardRegistry) -> Vec<Effect> {
    let mut effects = set_base(trig, 0, 7);
    effects.extend(set_base(trig, 1, 1));
    effects
}
