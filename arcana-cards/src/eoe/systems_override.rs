// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Systems Override — `{2}{R}` sorcery.
//! "Gain control of target artifact or creature until end of turn. Untap that
//! permanent. It gains haste until end of turn. If it's a Spacecraft, put ten
//! charge counters on it. If you do, remove ten charge counters from it at the
//! beginning of the next end step."

use arcana_core::effects::{DelayedWhen, Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetChoice, TargetCount, TargetFilter, TargetRequirement};
use arcana_core::triggers::PendingTrigger;
use arcana_core::types::{CardId, ColorSet, CounterKind, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Systems Override");
    let _spacecraft = reg.interner_mut().intern("Spacecraft");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
            text: "Gain control of target artifact or creature until end of turn. Untap that permanent. It gains haste until end of turn. If it's a Spacecraft, put ten charge counters on it. If you do, remove ten charge counters from it at the beginning of the next end step.".into(),
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(
                    ObjectFilter::permanent()
                        .with_types_any(TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE)),
                ),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
            modal: None,
            effect: resolve,
        }),
    )
}

fn resolve(state: &GameState, entry: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
        return Vec::new();
    };
    let id = *id;
    let mut effects = vec![
        Effect::ChangeControlEot {
            target: id,
            new_controller: entry.controller,
        },
        Effect::Untap { target: id },
        Effect::GrantKeyword {
            target: id,
            keyword: KeywordAbility::Haste,
            duration: Duration::EndOfTurn,
        },
    ];
    let is_spacecraft = reg.interner().lookup("Spacecraft").is_some_and(|sym| {
        state
            .characteristics_view(id)
            .is_some_and(|c| c.types.is_artifact() && c.subtypes.contains(sym))
    });
    if is_spacecraft {
        effects.push(Effect::AddCounters {
            target: id,
            kind: CounterKind::Charge,
            count: 10,
        });
        // The delayed ability is this spell's (CR 603.7d), about the permanent.
        effects.push(Effect::ScheduleDelayedEffectOn {
            source: entry.source,
            affected: id,
            controller: entry.controller,
            when: DelayedWhen::NextEndStep,
            effect: remove_ten_charge_counters,
        });
    }
    effects
}

fn remove_ten_charge_counters(
    _state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(permanent) = trig.affected else { return Vec::new(); };
    vec![Effect::RemoveCounters {
        target: permanent,
        kind: CounterKind::Charge,
        count: 10,
    }]
}
