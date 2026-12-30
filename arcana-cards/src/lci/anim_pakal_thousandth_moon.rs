// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Anim Pakal, Thousandth Moon — `{1}{R}{W}` 1/2 Legendary red/white Human Soldier.
//! "Whenever you attack with one or more non-Gnome creatures, put a +1/+1 counter on
//!  Anim Pakal, then create X 1/1 colorless Gnome artifact creature tokens that are
//!  tapped and attacking, where X is the number of +1/+1 counters on Anim Pakal."

use arcana_core::effects::{Effect, TokenDefinition};
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::types::{CardId, ColorSet, CounterKind, PtValue, SubtypeSet, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Anim Pakal, Thousandth Moon");
    let human = reg.interner_mut().intern("Human");
    let soldier = reg.interner_mut().intern("Soldier");
    let gnome = reg.interner_mut().intern("Gnome");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(human);
    subtypes.0.insert(soldier);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{R}{W}").expect("valid cost")),
        colors: ColorSet::red() | ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        supertypes: SupertypeSet(SupertypeSet::LEGENDARY),
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_triggered_ability(TriggeredAbilityDef {
                id: 1,
                trigger_condition: TriggerCondition::you_attack_with(ObjectFilter::creature().without_subtype_sym(gnome), 1),
                intervening_if: None,
                effect: attack_trigger,
                trigger_zones: vec![Zone::Battlefield],
                frequency: TriggerFrequency::EachTime,
                target_requirements: Vec::new(),
            }),
    )
}

/// X counts the counter this puts, or both with Doubling Season. If Anim Pakal
/// has left, it gets none, and X is what it had.
fn attack_trigger(state: &GameState, trig: &PendingTrigger, reg: &CardRegistry) -> Vec<Effect> {
    let (it, kind) = (trig.source, CounterKind::PlusOnePlusOne);
    let x = script::source_counter_count(state, it, kind) + script::counters_put_on(state, it, kind, 1);
    let mut effects = vec![Effect::AddCounters { target: it, kind, count: 1 }];
    effects.extend((0..x).map(|_| Effect::CreateTokenTappedAttacking {
        controller: trig.controller,
        token: gnome_token(reg),
    }));
    effects
}

fn gnome_token(reg: &CardRegistry) -> TokenDefinition {
    let gnome = reg.interner().lookup("Gnome").expect("Gnome interned during register()");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(gnome);
    TokenDefinition {
        name: gnome,
        colors: ColorSet::colorless(),
        types: (TypeLine::ARTIFACT | TypeLine::CREATURE).into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![],
        abilities: vec![],
    }
}
