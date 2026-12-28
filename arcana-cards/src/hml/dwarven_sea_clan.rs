// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Dwarven Sea Clan — `{2}{R}` 1/1 red Dwarf.
//! "{T}: Choose target attacking or blocking creature whose controller controls an Island.
//! This creature deals 2 damage to that creature at end of combat. Activate only before
//! the end of combat step."
//! The damage is this creature's own delayed ability at the next end of
//! combat, about the chosen creature and dealt by this creature
//! (`Effect::ScheduleDelayedEffectOn`; CR 603.7e).
//! GAP: "activate only before the end of combat step". The engine has no
//! such window and keeps an ability with another timing restriction at
//! sorcery timing (A1.5v), when no creature is attacking or blocking, so the
//! target is any creature. "Whose controller controls an Island" is not
//! asked either.

use arcana_core::effects::{DelayedWhen, Effect};
use arcana_core::events::DamageTarget;
use arcana_core::mana::ManaCost;
use arcana_core::objects::Characteristics;
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone,
    CardDefinition, CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::triggers::PendingTrigger;
use arcana_core::types::{CardId, ColorSet, PtValue, SubtypeSet, TypeLine};

pub fn register(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Dwarven Sea Clan");
    let dwarf = reg.interner_mut().intern("Dwarf");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(dwarf);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{2}{R}").expect("valid cost")),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        subtypes,
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars)
            .with_activated_ability(ActivatedAbilityDef {
                text: "{T}: Choose target attacking or blocking creature whose controller controls an Island. This creature deals 2 damage to that creature at end of combat.".into(),
                cost: ActivationCost::tap_only(),
                // GAP: any creature (see the header): at sorcery timing nothing is
                // attacking or blocking.
                target_requirements: vec![TargetRequirement::target_creature()],
                is_mana_ability: false,
                is_loyalty_ability: false,
                activation_zone: ActivationZone::Battlefield,
                is_instant_speed: false,
                face_gate: None,
                effect: delayed_damage_at_eoc,
            }),
    )
}

fn delayed_damage_at_eoc(
    _state: &GameState,
    ctx: &ActivationContext,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(TargetChoice::Object(id)) = ctx.targets.targets.first() else {
        return Vec::new();
    };
    vec![Effect::ScheduleDelayedEffectOn {
        source: ctx.source,
        affected: *id,
        controller: ctx.controller,
        when: DelayedWhen::NextEndOfCombat,
        effect: delayed_two_damage,
    }]
}

/// The delayed ability, at end of combat: "this creature deals 2 damage to
/// that creature". A creature that has left the battlefield since is a new
/// object and is dealt nothing (CR 400.7).
fn delayed_two_damage(
    state: &GameState,
    trig: &PendingTrigger,
    _reg: &CardRegistry,
) -> Vec<Effect> {
    let Some(creature) = trig.affected.filter(|id| script::still_on_battlefield(state, *id)) else {
        return Vec::new();
    };
    vec![Effect::DealDamage {
        source: trig.source,
        target: DamageTarget::Object(creature),
        amount: 2,
    }]
}
