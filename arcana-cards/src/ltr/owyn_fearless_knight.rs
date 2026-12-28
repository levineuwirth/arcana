// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Éowyn, Fearless Knight — `{2}{R}{W}` 3/4 Legendary Human Knight.
//!
//! Oracle:
//! * Haste → `keywords`.
//! * "When Éowyn enters, exile target creature an opponent controls with
//!   greater power. Legendary creatures you control gain protection from
//!   each of that creature's colors until end of turn." — an ETB trigger
//!   targeting an opponent-controlled creature. The exile is modeled
//!   (`ExilePermanent`). The "with greater power" restriction (relative to
//!   this creature's power) is not expressible as a target filter — GAP'd
//!   (the filter restricts to opponent-controlled creatures only). The
//!   protection is one `Effect::GrantKeyword` for each color of the exiled
//!   creature, on each legendary creature you control.

use arcana_core::effects::{Effect, KeywordAbility, ProtectionQuality};
use arcana_core::layers::Duration;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Éowyn, Fearless Knight");
    let human = reg.interner_mut().intern("Human");
    let knight = reg.interner_mut().intern("Knight");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(knight);

    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}{W}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(4)),
        keywords: vec![KeywordAbility::Haste],
        ..Default::default()
    };

    reg.register(
        CardDefinition::new(name, chars).with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfEntersBattlefield,
            intervening_if: None,
            effect: etb_exile,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            // GAP: "with greater power" — power-relative target restriction
            // not expressible; filter restricts to opponent creatures only.
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Permanent(
                    ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent),
                ),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
        }),
    )
}

fn etb_exile(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(target) = trig.targets.targets.first() else { return Vec::new(); };
    let TargetChoice::Object(id) = target else { return Vec::new(); };
    // "Legendary creatures you control gain protection from each of that
    // creature's colors until end of turn." Its colors are read before it
    // is exiled.
    let colors = state.compute_characteristics(*id).map(|c| c.colors).unwrap_or_default();
    let legends = ObjectFilter::creature()
        .with_supertypes(SupertypeSet(SupertypeSet::LEGENDARY))
        .controlled_by(ControllerConstraint::You);
    let mut effects = vec![Effect::ExilePermanent { target: *id }];
    for creature in script::ids_matching(state, &legends, trig.controller) {
        for color in colors.iter() {
            effects.push(Effect::GrantKeyword {
                target: creature,
                keyword: KeywordAbility::Protection(ProtectionQuality::Color(color)),
                duration: Duration::EndOfTurn,
            });
        }
    }
    effects
}
