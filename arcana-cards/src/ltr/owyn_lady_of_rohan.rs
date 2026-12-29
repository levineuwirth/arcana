// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Éowyn, Lady of Rohan — `{2}{W}` 2/4 Legendary Creature — Human Noble.
//! At the beginning of combat on your turn, target creature gains your choice of
//! first strike or vigilance until end of turn. If that creature is equipped, it
//! gains first strike and vigilance until end of turn instead.
//! Equip abilities you activate cost {1} less to activate. GAP: left out.

use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::Phase;
use arcana_core::targets::ControllerConstraint;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Éowyn, Lady of Rohan");
    let human = reg.interner_mut().intern("Human");
    let noble = reg.interner_mut().intern("Noble");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(noble);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{W}").expect("valid cost")),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(4)),
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::PhaseBegins {
                    phase: Phase::Combat,
                    whose: ControllerConstraint::You,
                },
                intervening_if: None,
                effect: gain_one_or_both,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: vec![TargetRequirement::target_creature()],
            }),
        // GAP static: "Equip abilities you activate cost {1} less to activate."
    )
}

/// Whether it is equipped is asked as the ability resolves.
fn gain_one_or_both(state: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else { return Vec::new(); };
    let equipped = script::ids_matching(state, &script::subtype_filter(reg, "Equipment"), trig.controller).into_iter()
        .any(|e| state.objects.get(e).is_some_and(|e| e.attached_to == Some(*id)));
    if equipped {
        return [KeywordAbility::FirstStrike, KeywordAbility::Vigilance].into_iter()
            .map(|keyword| Effect::GrantKeyword { target: *id, keyword, duration: Duration::EndOfTurn }).collect();
    }
    vec![script::gain_your_choice(trig.controller, &[*id], &[
        ("First strike", KeywordAbility::FirstStrike),
        ("Vigilance", KeywordAbility::Vigilance),
    ])]
}
