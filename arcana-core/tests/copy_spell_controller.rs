// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! CR 707.10 / CR 112.2 / CR 115.5: `Effect::CopySpell` creates the copy
//! under the resolving spell or ability's controller (and owner), prompts that
//! controller for new targets only when legal targets exist, and never offers
//! the copy itself as a legal `TargetFilter::Spell` target.

use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine::step;
use arcana_core::events::DamageTarget;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationContext, ActivationCost, ActivationZone, CardDefinition,
    CardRegistry, SpellAbilityDef,
};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, TargetChoice, TargetCount, TargetFilter,
    TargetRequirement,
};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, ColorSet, ManaColor, PlayerId, PtValue, TypeLine};
use arcana_core::zones::Zone;
use arcana_core::{EngineYield, ObjectId};

fn add_obj(
    s: &mut GameState,
    reg: &CardRegistry,
    owner: PlayerId,
    card: CardId,
    zone: Zone,
) -> ObjectId {
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    id
}

fn fill_libraries(s: &mut GameState, reg: &CardRegistry, filler: CardId, count: usize) {
    for p in 0..2 {
        for _ in 0..count {
            let id = add_obj(s, reg, p, filler, Zone::Library(p));
            s.player_mut(p).library_top_to_bottom.push(id);
        }
    }
}

fn setup_main(active: PlayerId) -> GameState {
    let mut s = GameState::new(2, 0);
    s.turn.active_player = active;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(active);
    s
}

fn register_filler(reg: &mut CardRegistry) -> CardId {
    let name = reg.interner_mut().intern("Filler Creature");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{1}{G}").unwrap()),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars))
}

fn register_draw_two(reg: &mut CardRegistry) -> CardId {
    fn resolve(_: &GameState, entry: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
        vec![Effect::DrawCards {
            player: entry.controller,
            count: 2,
        }]
    }
    let name = reg.interner_mut().intern("Draw Two");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{U}").unwrap()),
        colors: ColorSet::blue(),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
        text: "Draw two cards.".into(),
        target_requirements: Vec::new(),
        modal: None,
        effect: resolve,
    }))
}

fn register_bolt(reg: &mut CardRegistry) -> CardId {
    fn resolve(_: &GameState, entry: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
        let Some(TargetChoice::Player(p)) = entry.targets.targets.first() else {
            return Vec::new();
        };
        vec![Effect::DealDamage {
            target: DamageTarget::Player(*p),
            amount: 3,
            source: entry.source,
        }]
    }
    let name = reg.interner_mut().intern("Face Bolt");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{R}").unwrap()),
        colors: ColorSet::red(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
        text: "Deal 3 damage to target player.".into(),
        target_requirements: vec![TargetRequirement::target_player()],
        modal: None,
        effect: resolve,
    }))
}

fn register_copy_spell(reg: &mut CardRegistry, bounce_original: bool) -> CardId {
    fn resolve_copy(_: &GameState, entry: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
        let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
            return Vec::new();
        };
        vec![Effect::CopySpell { target: *id }]
    }
    fn resolve_copy_and_bounce(_: &GameState, entry: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
        let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
            return Vec::new();
        };
        vec![
            Effect::CopySpell { target: *id },
            Effect::ReturnToHand { target: *id },
        ]
    }
    let label = if bounce_original { "Copy And Bounce" } else { "Copy Spell" };
    let name = reg.interner_mut().intern(label);
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{U}").unwrap()),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
        text: label.into(),
        target_requirements: vec![TargetRequirement {
            filter: TargetFilter::Spell(ObjectFilter::new()),
            count: TargetCount::Exactly(1),
            controller: None,
        }],
        modal: None,
        effect: if bounce_original {
            resolve_copy_and_bounce
        } else {
            resolve_copy
        },
    }))
}

fn register_copier_creature(reg: &mut CardRegistry) -> CardId {
    fn act(_: &GameState, ctx: &ActivationContext, _: &CardRegistry) -> Vec<Effect> {
        let Some(TargetChoice::Object(id)) = ctx.targets.targets.first() else {
            return Vec::new();
        };
        vec![Effect::CopySpell { target: *id }]
    }
    let name = reg.interner_mut().intern("Copier Wizard");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{U}").unwrap()),
        colors: ColorSet::blue(),
        types: TypeLine::CREATURE.into(),
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(name, chars).with_activated_ability(ActivatedAbilityDef {
            text: "{U}: Copy target spell.".into(),
            cost: ActivationCost {
                mana_cost: ManaCost::parse("{U}").unwrap(),
                ..ActivationCost::default()
            },
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Spell(ObjectFilter::new()),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
            is_mana_ability: false,
            is_loyalty_ability: false,
            activation_zone: ActivationZone::Battlefield,
            is_instant_speed: true,
            face_gate: None,
            effect: act,
        }),
    )
}

fn register_kill_opp_creature(reg: &mut CardRegistry) -> CardId {
    fn resolve(_: &GameState, entry: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
        let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
            return Vec::new();
        };
        vec![Effect::DestroyPermanent { target: *id }]
    }
    let name = reg.interner_mut().intern("Kill Opp Creature");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{B}").unwrap()),
        colors: ColorSet::black(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
        text: "Destroy target creature an opponent controls.".into(),
        target_requirements: vec![TargetRequirement {
            filter: TargetFilter::Permanent(
                ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent),
            ),
            count: TargetCount::Exactly(1),
            controller: None,
        }],
        modal: None,
        effect: resolve,
    }))
}

fn register_counterspell(reg: &mut CardRegistry) -> CardId {
    fn resolve(_: &GameState, entry: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
        let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
            return Vec::new();
        };
        vec![Effect::Counter { target: *id }]
    }
    let name = reg.interner_mut().intern("Test Counterspell");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{U}").unwrap()),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_spell_ability(SpellAbilityDef {
        text: "Counter target spell.".into(),
        target_requirements: vec![TargetRequirement {
            filter: TargetFilter::Spell(ObjectFilter::new()),
            count: TargetCount::Exactly(1),
            controller: None,
        }],
        modal: None,
        effect: resolve,
    }))
}

fn pass(s: GameState, reg: &CardRegistry) -> (GameState, EngineYield) {
    let a = legal_actions(&s, reg)
        .into_iter()
        .find(|a| a.is_pass())
        .expect("pass available");
    step(s, a, reg)
}

#[test]
fn copying_opponents_untargeted_spell_gives_copy_to_copier_for_spell_and_ability() {
    for via_ability in [false, true] {
        let mut reg = CardRegistry::new();
        let filler = register_filler(&mut reg);
        let draw_two = register_draw_two(&mut reg);
        let copier_spell = register_copy_spell(&mut reg, false);
        let copier_creature = register_copier_creature(&mut reg);

        let mut s = setup_main(0);
        fill_libraries(&mut s, &reg, filler, 5);
        s.player_mut(0).mana_pool.add_mana(ManaColor::Blue, 1, 0);
        s.player_mut(1).mana_pool.add_mana(ManaColor::Blue, 1, 0);

        let p0_draw = add_obj(&mut s, &reg, 0, draw_two, Zone::Hand(0));
        let p1_copier = if via_ability {
            add_obj(&mut s, &reg, 1, copier_creature, Zone::Battlefield)
        } else {
            add_obj(&mut s, &reg, 1, copier_spell, Zone::Hand(1))
        };

        // P0 casts Draw Two and passes priority to P1.
        let cast_draw = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == p0_draw))
            .expect("P0 can cast Draw Two");
        let (s, _) = step(s, cast_draw, &reg);
        let (s, _) = pass(s, &reg);

        // P1 responds by copying P0's Draw Two (either via spell or activated ability).
        let copy_action = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| {
                if via_ability {
                    matches!(a, Action::ActivateAbility { source, .. } if *source == p1_copier)
                } else {
                    matches!(a, Action::CastSpell { object_id, .. } if *object_id == p1_copier)
                }
            })
            .expect("P1 can copy P0's spell");
        let (mut s, _) = step(s, copy_action, &reg);

        // Both pass to resolve the copy effect -> copy sits on top of stack owned/controlled by P1.
        (s, _) = pass(s, &reg);
        (s, _) = pass(s, &reg);
        let top = s.stack.last().expect("copy on stack");
        assert_eq!(top.controller, 1, "CR 707.10: copier controls the copy");
        let top_obj = s.objects.get(top.id).expect("copy arena object");
        assert_eq!(top_obj.controller, 1);
        assert_eq!(top_obj.owner, 1, "CR 112.2: copier owns the copy");

        // Resolve copy (P1 draws 2), then resolve original (P0 draws 2).
        (s, _) = pass(s, &reg);
        (s, _) = pass(s, &reg);
        assert_eq!(
            s.objects.count_in_zone(Zone::Hand(1)),
            2,
            "P1 drew 2 from their copy (via_ability={via_ability})"
        );
        assert_eq!(
            s.objects.count_in_zone(Zone::Hand(0)),
            0,
            "P0 has not drawn yet before original resolves"
        );

        (s, _) = pass(s, &reg);
        (s, _) = pass(s, &reg);
        assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 2);
        assert_eq!(s.objects.count_in_zone(Zone::Hand(1)), 2);
    }
}

#[test]
fn copy_and_bounce_opponents_targeted_spell_redirects_under_copier() {
    let mut reg = CardRegistry::new();
    let bolt = register_bolt(&mut reg);
    let reversal = register_copy_spell(&mut reg, true);

    let mut s = setup_main(0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Red, 1, 0);
    s.player_mut(1).mana_pool.add_mana(ManaColor::Blue, 1, 0);

    let p0_bolt = add_obj(&mut s, &reg, 0, bolt, Zone::Hand(0));
    let p1_rev = add_obj(&mut s, &reg, 1, reversal, Zone::Hand(1));

    // P0 casts Face Bolt targeting P1.
    let cast_bolt = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::CastSpell { object_id, targets, .. }
                    if *object_id == p0_bolt
                        && targets.targets.first() == Some(&TargetChoice::Player(1))
            )
        })
        .expect("P0 can bolt P1");
    let (s, _) = step(s, cast_bolt, &reg);
    let (s, _) = pass(s, &reg);

    // P1 casts Copy And Bounce targeting P0's Bolt.
    let cast_rev = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == p1_rev))
        .expect("P1 can cast Copy And Bounce");
    let (mut s, _) = step(s, cast_rev, &reg);

    // Resolve Copy And Bounce -> parks on ChooseTargets for P1.
    (s, _) = pass(s, &reg);
    let (s, yld) = pass(s, &reg);
    let pending = s.pending_choice.as_ref().expect("ChooseTargets pending");
    assert_eq!(
        pending.choosing_player, 1,
        "copier (P1) must choose new targets for the copy"
    );
    assert!(matches!(pending.kind, ChoiceKind::ChooseTargets { .. }));

    // P1 redirects the copy at P0.
    let EngineYield::PendingDecision { legal_actions: acts, .. } = yld else {
        panic!("expected PendingDecision");
    };
    let pick_p0 = acts
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::ChooseTargets { selection },
                    ..
                } if selection.targets.first() == Some(&TargetChoice::Player(0))
            )
        })
        .expect("P1 can redirect copy to P0");
    let (mut s, _) = step(s, pick_p0, &reg);

    // Copy And Bounce resumed and bounced original Bolt to P0's hand; only P1's copy remains on stack.
    assert_eq!(s.stack.len(), 1, "original bounced, only copy remains on stack");
    assert_eq!(s.stack[0].controller, 1);
    assert_eq!(
        s.objects.count_in_zone(Zone::Hand(0)),
        1,
        "original Bolt returned to P0's hand"
    );

    // Resolve P1's copied Bolt -> deals 3 damage to P0; P1 stays at 20.
    (s, _) = pass(s, &reg);
    (s, _) = pass(s, &reg);
    assert!(s.stack_is_empty());
    assert_eq!(s.player(0).life, 17, "redirected copy hit P0");
    assert_eq!(s.player(1).life, 20, "bounced original never resolved against P1");
}

#[test]
fn copying_spell_with_no_legal_targets_for_copier_does_not_deadlock() {
    let mut reg = CardRegistry::new();
    let filler = register_filler(&mut reg);
    let kill_opp = register_kill_opp_creature(&mut reg);
    let copy_spell = register_copy_spell(&mut reg, false);

    let mut s = setup_main(0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Black, 1, 0);
    s.player_mut(1).mana_pool.add_mana(ManaColor::Blue, 1, 0);

    // Only P1 controls a creature; P0 controls none.
    let p1_bear = add_obj(&mut s, &reg, 1, filler, Zone::Battlefield);
    let p0_kill = add_obj(&mut s, &reg, 0, kill_opp, Zone::Hand(0));
    let p1_copy = add_obj(&mut s, &reg, 1, copy_spell, Zone::Hand(1));

    // P0 casts Kill Opp Creature targeting P1's bear.
    let cast_kill = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == p0_kill))
        .expect("P0 can target P1's bear");
    let (s, _) = step(s, cast_kill, &reg);
    let (s, _) = pass(s, &reg);

    // P1 copies P0's Kill Opp Creature even though P0 controls 0 creatures.
    let cast_copy = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == p1_copy))
        .expect("P1 can cast Copy Spell");
    let (mut s, _) = step(s, cast_copy, &reg);

    // Resolving Copy Spell must NOT push an empty ChooseTargets deadlock.
    (s, _) = pass(s, &reg);
    let (mut s, yld) = pass(s, &reg);
    assert!(
        s.pending_choice.is_none(),
        "no ChooseTargets prompt when copier has zero legal targets"
    );
    let EngineYield::PendingDecision { legal_actions: acts, .. } = yld else {
        panic!("expected normal priority decision");
    };
    assert!(!acts.is_empty(), "game must not deadlock with empty legal actions");

    // P1's copy resolves first and fizzles under CR 608.2b because P1's bear is not an opponent's creature.
    (s, _) = pass(s, &reg);
    (s, _) = pass(s, &reg);
    assert!(
        s.objects.get(p1_bear).is_some_and(|o| o.zone.is_battlefield()),
        "copy fizzled under P1's control; P1's bear survived the copy"
    );

    // P0's original spell still resolves and destroys P1's bear.
    (s, _) = pass(s, &reg);
    (s, _) = pass(s, &reg);
    assert!(
        s.objects.get(p1_bear).is_none(),
        "original spell destroyed P1's bear"
    );
}

#[test]
fn copied_counterspell_cannot_target_itself_cr_115_5() {
    let mut reg = CardRegistry::new();
    let bolt = register_bolt(&mut reg);
    let counter = register_counterspell(&mut reg);
    let copy_spell = register_copy_spell(&mut reg, false);

    let mut s = setup_main(0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Red, 1, 0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Blue, 1, 0);
    s.player_mut(1).mana_pool.add_mana(ManaColor::Blue, 1, 0);

    let p0_bolt = add_obj(&mut s, &reg, 0, bolt, Zone::Hand(0));
    let p0_copy = add_obj(&mut s, &reg, 0, copy_spell, Zone::Hand(0));
    let p1_cs = add_obj(&mut s, &reg, 1, counter, Zone::Hand(1));

    // P0 casts Bolt at P1; P1 responds with Counterspell; P0 responds with Copy Spell targeting Counterspell.
    let a_bolt = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::CastSpell { object_id, targets, .. }
                    if *object_id == p0_bolt
                        && targets.targets.first() == Some(&TargetChoice::Player(1))
            )
        })
        .expect("cast bolt");
    let (s, _) = step(s, a_bolt, &reg);
    let (s, _) = pass(s, &reg);

    let a_cs = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == p1_cs))
        .expect("cast counterspell");
    let (s, _) = step(s, a_cs, &reg);
    let (s, _) = pass(s, &reg);

    let cs_stack_id = s.stack.last().unwrap().id;
    let a_copy = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::CastSpell { object_id, targets, .. }
                    if *object_id == p0_copy
                        && targets.targets.first() == Some(&TargetChoice::Object(cs_stack_id))
            )
        })
        .expect("P0 can copy P1's Counterspell");
    let (mut s, _) = step(s, a_copy, &reg);

    // Resolve Copy Spell -> P0 chooses targets for copied Counterspell.
    (s, _) = pass(s, &reg);
    let (s, yld) = pass(s, &reg);
    let copy_id = s.stack.last().expect("copied Counterspell on stack").id;
    assert_eq!(s.stack.last().unwrap().controller, 0);

    let EngineYield::PendingDecision { legal_actions: acts, .. } = yld else {
        panic!("expected ChooseTargets decision");
    };
    assert!(!acts.is_empty());
    for a in &acts {
        if let Action::SubmitResolutionChoice {
            response: ChoiceResponse::ChooseTargets { selection },
            ..
        } = a
        {
            assert_ne!(
                selection.targets.first(),
                Some(&TargetChoice::Object(copy_id)),
                "CR 115.5: copied Counterspell must not be allowed to target itself"
            );
        }
    }
}

#[test]
fn copying_opponents_permanent_spell_enters_under_copiers_control() {
    let mut reg = CardRegistry::new();
    let bear = register_filler(&mut reg);
    let copy_spell = register_copy_spell(&mut reg, false);

    let mut s = setup_main(0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Green, 2, 0);
    s.player_mut(1).mana_pool.add_mana(ManaColor::Blue, 1, 0);

    let p0_bear = add_obj(&mut s, &reg, 0, bear, Zone::Hand(0));
    let p1_copy = add_obj(&mut s, &reg, 1, copy_spell, Zone::Hand(1));

    let cast_bear = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == p0_bear))
        .expect("P0 can cast creature");
    let (s, _) = step(s, cast_bear, &reg);
    let (s, _) = pass(s, &reg);

    let cast_copy = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == p1_copy))
        .expect("P1 can copy P0's creature spell");
    let (mut s, _) = step(s, cast_copy, &reg);

    // Resolve Copy Spell, then copied creature, then original creature.
    for _ in 0..6 {
        (s, _) = pass(s, &reg);
    }
    assert!(s.stack_is_empty());
    let p0_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.card_id == bear && o.controller == 0)
        .count();
    let p1_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.card_id == bear && o.controller == 1)
        .count();
    assert_eq!(p0_bf, 1, "P0 controls original creature");
    assert_eq!(p1_bf, 1, "P1 controls copied creature");
}

fn register_etb_copier_creature(reg: &mut CardRegistry) -> CardId {
    fn on_etb(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
        let Some(TargetChoice::Object(id)) = trig.targets.targets.first() else {
            return Vec::new();
        };
        vec![Effect::CopySpell { target: *id }]
    }
    let name = reg.interner_mut().intern("Dualcaster Test Mage");
    let chars = Characteristics {
        name,
        mana_cost: Some(ManaCost::parse("{R}").unwrap()),
        colors: ColorSet::red(),
        types: TypeLine::CREATURE.into(),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        keywords: vec![KeywordAbility::Flash],
        ..Default::default()
    };
    reg.register(CardDefinition::new(name, chars).with_triggered_ability(
        TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfEntersBattlefield,
            intervening_if: None,
            effect: on_etb,
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: vec![TargetRequirement {
                filter: TargetFilter::Spell(ObjectFilter::new()),
                count: TargetCount::Exactly(1),
                controller: None,
            }],
        },
    ))
}

#[test]
fn copying_opponents_spell_via_triggered_ability_gives_copy_to_trigger_controller() {
    let mut reg = CardRegistry::new();
    let filler = register_filler(&mut reg);
    let draw_two = register_draw_two(&mut reg);
    let etb_copier = register_etb_copier_creature(&mut reg);

    let mut s = setup_main(0);
    fill_libraries(&mut s, &reg, filler, 5);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Blue, 1, 0);
    s.player_mut(1).mana_pool.add_mana(ManaColor::Red, 1, 0);

    let p0_draw = add_obj(&mut s, &reg, 0, draw_two, Zone::Hand(0));
    let p1_mage = add_obj(&mut s, &reg, 1, etb_copier, Zone::Hand(1));

    // P0 casts Draw Two and passes priority to P1.
    let cast_draw = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == p0_draw))
        .expect("P0 can cast Draw Two");
    let (s, _) = step(s, cast_draw, &reg);
    let draw_stack_id = s.stack.last().unwrap().id;
    let (s, _) = pass(s, &reg);

    // P1 flashes in the Dualcaster-shaped creature.
    let cast_mage = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == p1_mage))
        .expect("P1 can flash in copier creature");
    let (mut s, _) = step(s, cast_mage, &reg);

    // Resolve creature -> ETB trigger prompts P1 to target P0's Draw Two.
    (s, _) = pass(s, &reg);
    let (s, yld) = pass(s, &reg);
    let EngineYield::PendingDecision { legal_actions: acts, .. } = yld else {
        panic!("expected ChooseTargets for ETB trigger");
    };
    let pick_draw = acts
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::ChooseTargets { selection },
                    ..
                } if selection.targets.first() == Some(&TargetChoice::Object(draw_stack_id))
            )
        })
        .expect("ETB trigger can target P0's Draw Two");
    let (mut s, _) = step(s, pick_draw, &reg);

    // Resolve ETB trigger -> copy sits on stack controlled & owned by P1.
    (s, _) = pass(s, &reg);
    (s, _) = pass(s, &reg);
    let top = s.stack.last().expect("copy on stack");
    assert_eq!(top.controller, 1, "CR 707.10: triggered-ability controller controls copy");
    let top_obj = s.objects.get(top.id).expect("copy arena object");
    assert_eq!(top_obj.controller, 1);
    assert_eq!(top_obj.owner, 1, "CR 112.2: triggered-ability controller owns copy");

    // Resolve copy -> P1 draws 2; P0 has not drawn yet.
    (s, _) = pass(s, &reg);
    (s, _) = pass(s, &reg);
    assert_eq!(s.objects.count_in_zone(Zone::Hand(1)), 2);
    assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 0);
}

#[test]
fn meletis_charlatan_copy_spell_for_gives_copy_to_spells_controller() {
    let mut reg = CardRegistry::new();
    let bolt = register_bolt(&mut reg);
    let charlatan = arcana_cards::ths::meletis_charlatan::register(&mut reg);

    let mut s = setup_main(0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Red, 1, 0);
    s.player_mut(1).mana_pool.add_mana(ManaColor::Blue, 3, 0);

    let p0_bolt = add_obj(&mut s, &reg, 0, bolt, Zone::Hand(0));
    let p1_charlatan = add_obj(&mut s, &reg, 1, charlatan, Zone::Battlefield);

    // P0 casts Face Bolt at P1 and passes priority.
    let cast_bolt = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::CastSpell { object_id, targets, .. }
                    if *object_id == p0_bolt
                        && targets.targets.first() == Some(&TargetChoice::Player(1))
            )
        })
        .expect("P0 can bolt P1");
    let (s, _) = step(s, cast_bolt, &reg);
    let (s, _) = pass(s, &reg);

    // P1 activates Meletis Charlatan targeting P0's Bolt.
    let act = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == p1_charlatan))
        .expect("P1 can activate Meletis Charlatan");
    let (mut s, _) = step(s, act, &reg);

    // Resolve Meletis Charlatan's ability -> P0 (the spell's controller, NOT P1)
    // gets the copy and chooses new targets.
    (s, _) = pass(s, &reg);
    let (s, yld) = pass(s, &reg);
    let pending = s.pending_choice.as_ref().expect("ChooseTargets pending");
    assert_eq!(
        pending.choosing_player, 0,
        "Meletis Charlatan must give the copy and retarget prompt to the spell's controller (P0)"
    );
    let copy_entry = s.stack.last().expect("copy on stack");
    assert_eq!(copy_entry.controller, 0);
    let copy_obj = s.objects.get(copy_entry.id).expect("copy arena object");
    assert_eq!(copy_obj.controller, 0);
    assert_eq!(copy_obj.owner, 0);

    // P0 keeps targeting P1 with the copy -> both Bolts resolve against P1 (20 -> 14).
    let EngineYield::PendingDecision { legal_actions: acts, .. } = yld else {
        panic!("expected ChooseTargets");
    };
    let pick_p1 = acts
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::ChooseTargets { selection },
                    ..
                } if selection.targets.first() == Some(&TargetChoice::Player(1))
            )
        })
        .expect("P0 can target P1");
    let (mut s, _) = step(s, pick_p1, &reg);
    for _ in 0..4 {
        (s, _) = pass(s, &reg);
    }
    assert!(s.stack_is_empty());
    assert_eq!(s.player(1).life, 14);
    assert_eq!(s.player(0).life, 20);
}
