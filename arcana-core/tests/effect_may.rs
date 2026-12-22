// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Unit and integration tests for `Effect::May` (CR 608.2d costless optional
//! actions, CR 701.17b mill impossibility, CR 400.7 moved-source relinking,
//! park-between-choices for multi-step branches, `ForEach::retargeted`,
//! `for_player`, and `view::decision_prompt`).

use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse};
use arcana_core::effects::{DiscardChoice, Effect};
use arcana_core::engine;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetRequirement};
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, ColorSet, ManaColor, PlayerId, PtValue, TypeLine};
use arcana_core::view::decision_prompt;
use arcana_core::zones::Zone;

fn setup_main(active: PlayerId) -> GameState {
    let mut s = GameState::new(2, 7);
    s.turn.active_player = active;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(active);
    s
}

fn add_mana(s: &mut GameState, player: PlayerId, color: ManaColor, count: usize) {
    for _ in 0..count {
        s.player_mut(player)
            .mana_pool
            .add(ManaUnit::plain(color, NULL_OBJECT_ID));
    }
}

fn put_card(
    s: &mut GameState,
    reg: &CardRegistry,
    owner: PlayerId,
    zone: Zone,
    card_id: CardId,
) -> ObjectId {
    let id = s.allocate_object_id();
    let def = reg.get(card_id).expect("registered card");
    let obj = GameObject::new(id, owner, zone, card_id, def.initial_characteristics().clone());
    s.objects.insert(obj);
    if zone == Zone::Battlefield {
        s.after_enter_battlefield(id);
    } else if let Zone::Library(p) = zone {
        s.player_mut(p).library_top_to_bottom.push(id);
    }
    id
}

fn pass_both(mut s: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..2 {
        let (ns, _) = engine::step(s, Action::PassPriority, reg);
        s = ns;
        if s.pending_choice.is_some() {
            break;
        }
    }
    s
}

fn answer_yes_no(s: GameState, reg: &CardRegistry, answer: bool) -> GameState {
    let act = legal_actions(&s, reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::YesNo { answer: a },
                    ..
                } if *a == answer
            )
        })
        .expect("legal YesNo action");
    let (ns, _) = engine::step(s, act, reg);
    ns
}

fn register_spell(
    reg: &mut CardRegistry,
    name: &str,
    cost: &str,
    reqs: Vec<TargetRequirement>,
    effect: fn(&GameState, &arcana_core::stack::StackEntry, &CardRegistry) -> Vec<Effect>,
) -> CardId {
    let nm = reg.interner_mut().intern(name);
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse(cost).unwrap()),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars).with_spell_ability(SpellAbilityDef {
        text: name.into(),
        target_requirements: reqs,
        modal: None,
        effect,
    }))
}

fn register_vanilla(reg: &mut CardRegistry, name: &str, p: i32, t: i32) -> CardId {
    let nm = reg.interner_mut().intern(name);
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse("{1}{G}").unwrap()),
        colors: ColorSet::green(),
        types: TypeLine::CREATURE.into(),
        power: Some(PtValue::Fixed(p)),
        toughness: Some(PtValue::Fixed(t)),
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars))
}

#[test]
fn may_accept_and_decline_with_otherwise_and_trailing_effect() {
    let mut reg = CardRegistry::new();
    let filler = register_vanilla(&mut reg, "Bear", 2, 2);
    let spell = register_spell(&mut reg, "May Draw Or Lose", "{U}", vec![], |_, entry, _| {
        vec![
            Effect::May {
                player: entry.controller,
                then: Box::new(Effect::DrawCards {
                    player: entry.controller,
                    count: 1,
                }),
                otherwise: Some(Box::new(Effect::LoseLife {
                    player: entry.controller,
                    amount: 2,
                })),
            },
            Effect::GainLife {
                player: entry.controller,
                amount: 3,
            },
        ]
    });

    // Accept: draws 1, skips LoseLife(2), then runs trailing GainLife(3) -> 23 life.
    {
        let mut s = setup_main(0);
        let sp = put_card(&mut s, &reg, 0, Zone::Hand(0), spell);
        put_card(&mut s, &reg, 0, Zone::Library(0), filler);
        add_mana(&mut s, 0, ManaColor::Blue, 1);
        let cast = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == sp))
            .unwrap();
        let (s, _) = engine::step(s, cast, &reg);
        let s = pass_both(s, &reg);
        assert!(matches!(
            s.pending_choice.as_ref().map(|p| &p.kind),
            Some(ChoiceKind::YesNo { .. })
        ));
        // Trailing GainLife(3) must NOT have executed yet while parked!
        assert_eq!(s.player(0).life, 20);
        assert_eq!(
            decision_prompt(&s, &reg, 0).as_deref(),
            Some("Use optional effect of May Draw Or Lose?")
        );
        assert_eq!(decision_prompt(&s, &reg, 1), None);

        let s = answer_yes_no(s, &reg, true);
        assert!(s.pending_choice.is_none());
        assert!(s.stack_is_empty());
        assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 1);
        assert_eq!(s.player(0).life, 23);
    }

    // Decline: draws 0, runs LoseLife(2), then trailing GainLife(3) -> 21 life.
    {
        let mut s = setup_main(0);
        let sp = put_card(&mut s, &reg, 0, Zone::Hand(0), spell);
        put_card(&mut s, &reg, 0, Zone::Library(0), filler);
        add_mana(&mut s, 0, ManaColor::Blue, 1);
        let cast = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == sp))
            .unwrap();
        let (s, _) = engine::step(s, cast, &reg);
        let s = pass_both(s, &reg);
        let s = answer_yes_no(s, &reg, false);
        assert!(s.pending_choice.is_none());
        assert!(s.stack_is_empty());
        assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 0);
        assert_eq!(s.player(0).life, 21);
    }
}

#[test]
fn may_multi_step_loot_parks_for_discard_over_updated_hand() {
    let mut reg = CardRegistry::new();
    let filler = register_vanilla(&mut reg, "Bear", 2, 2);
    // "You may draw a card. If you do, discard a card. Then gain 1 life."
    let looter = register_spell(&mut reg, "May Loot", "{U}", vec![], |_, entry, _| {
        vec![
            Effect::May {
                player: entry.controller,
                then: Box::new(Effect::Sequence(vec![
                    Effect::DrawCards {
                        player: entry.controller,
                        count: 1,
                    },
                    Effect::Discard {
                        player: entry.controller,
                        count: 1,
                        choice: DiscardChoice::ControllerChooses,
                    },
                ])),
                otherwise: None,
            },
            Effect::GainLife {
                player: entry.controller,
                amount: 1,
            },
        ]
    });

    // Accept: draws top card, parks on PickCards discard containing that newly drawn card, then gains 1 life.
    {
        let mut s = setup_main(0);
        let sp = put_card(&mut s, &reg, 0, Zone::Hand(0), looter);
        let in_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), filler);
        let _top = put_card(&mut s, &reg, 0, Zone::Library(0), filler);
        add_mana(&mut s, 0, ManaColor::Blue, 1);
        let cast = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == sp))
            .unwrap();
        let (s, _) = engine::step(s, cast, &reg);
        let s = pass_both(s, &reg);
        let s = answer_yes_no(s, &reg, true);

        // Must now be parked on PickCards over BOTH cards in hand (including the newly drawn Bear,
        // which got a fresh ObjectId per CR 400.7 when moving from Library -> Hand)!
        assert_eq!(s.player(0).life, 20, "trailing GainLife waits for discard");
        let hand_ids: Vec<ObjectId> = s
            .objects
            .iter()
            .filter(|o| o.zone == Zone::Hand(0))
            .map(|o| o.id)
            .collect();
        assert_eq!(hand_ids.len(), 2, "hand must contain both original and newly drawn card");
        let drawn_in_hand = hand_ids
            .into_iter()
            .find(|&id| id != in_hand)
            .expect("newly drawn card in hand");
        let discard_drawn = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::PickCards { picked },
                    ..
                } if picked == &[drawn_in_hand]
            ))
            .expect("newly drawn card must be a legal discard choice");
        let (s, _) = engine::step(s, discard_drawn, &reg);
        assert!(s.pending_choice.is_none());
        assert_eq!(s.objects.get(in_hand).map(|o| o.zone), Some(Zone::Hand(0)));
        assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 1);
        assert_eq!(s.player(0).life, 21);
    }

    // Decline: neither draws nor discards, still gains 1 life.
    {
        let mut s = setup_main(0);
        let sp = put_card(&mut s, &reg, 0, Zone::Hand(0), looter);
        let in_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), filler);
        let top = put_card(&mut s, &reg, 0, Zone::Library(0), filler);
        add_mana(&mut s, 0, ManaColor::Blue, 1);
        let cast = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == sp))
            .unwrap();
        let (s, _) = engine::step(s, cast, &reg);
        let s = pass_both(s, &reg);
        let s = answer_yes_no(s, &reg, false);
        assert!(s.pending_choice.is_none());
        assert_eq!(s.objects.get(in_hand).map(|o| o.zone), Some(Zone::Hand(0)));
        assert_eq!(s.objects.get(top).map(|o| o.zone), Some(Zone::Library(0)));
        assert_eq!(s.player(0).life, 21);
    }
}

#[test]
fn may_for_each_retargeted_and_nested_may_park_in_order() {
    let mut reg = CardRegistry::new();
    let bear = register_vanilla(&mut reg, "Bear", 2, 2);
    // "For each creature opponent controls, you may tap it."
    let tap_each = register_spell(&mut reg, "May Tap Each", "{U}", vec![], |state, entry, _| {
        let mut targets: Vec<ObjectId> = state
            .objects
            .iter()
            .filter(|o| o.zone == Zone::Battlefield && o.controller != entry.controller)
            .map(|o| o.id)
            .collect();
        targets.sort();
        vec![Effect::ForEach {
            targets,
            effect: Box::new(Effect::May {
                player: entry.controller,
                then: Box::new(Effect::Tap {
                    target: NULL_OBJECT_ID,
                }),
                otherwise: None,
            }),
        }]
    });

    let mut s = setup_main(0);
    let c1 = put_card(&mut s, &reg, 1, Zone::Battlefield, bear);
    let c2 = put_card(&mut s, &reg, 1, Zone::Battlefield, bear);
    let sp = put_card(&mut s, &reg, 0, Zone::Hand(0), tap_each);
    add_mana(&mut s, 0, ManaColor::Blue, 1);

    let cast = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == sp))
        .unwrap();
    let (s, _) = engine::step(s, cast, &reg);
    let s = pass_both(s, &reg);
    // First creature: Yes -> taps c1, then immediately prompts for c2.
    let s = answer_yes_no(s, &reg, true);
    assert!(s.objects.get(c1).unwrap().status.tapped);
    assert!(!s.objects.get(c2).unwrap().status.tapped);
    assert!(s.pending_choice.is_some());
    // Second creature: No -> leaves c2 untapped and finishes.
    let s = answer_yes_no(s, &reg, false);
    assert!(s.pending_choice.is_none());
    assert!(s.objects.get(c1).unwrap().status.tapped);
    assert!(!s.objects.get(c2).unwrap().status.tapped);

    // Nested May inside May: Yes -> prompts inner May -> Yes -> gains 5 life.
    let nested = register_spell(&mut reg, "Nested May", "{U}", vec![], |_, entry, _| {
        vec![Effect::May {
            player: entry.controller,
            then: Box::new(Effect::May {
                player: entry.controller,
                then: Box::new(Effect::GainLife {
                    player: entry.controller,
                    amount: 5,
                }),
                otherwise: Some(Box::new(Effect::LoseLife {
                    player: entry.controller,
                    amount: 1,
                })),
            }),
            otherwise: None,
        }]
    });
    let mut s = setup_main(0);
    let sp = put_card(&mut s, &reg, 0, Zone::Hand(0), nested);
    add_mana(&mut s, 0, ManaColor::Blue, 1);
    let cast = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == sp))
        .unwrap();
    let (s, _) = engine::step(s, cast, &reg);
    let s = pass_both(s, &reg);
    let s = answer_yes_no(s, &reg, true); // outer Yes -> inner YesNo must now be pending
    assert!(s.pending_choice.is_some());
    assert_eq!(s.player(0).life, 20);
    let s = answer_yes_no(s, &reg, false); // inner No -> runs inner otherwise (-1 life)
    assert!(s.pending_choice.is_none());
    assert_eq!(s.player(0).life, 19);
}

#[test]
fn may_for_player_via_choose_player_then_swaps_chooser_and_branches() {
    let mut reg = CardRegistry::new();
    let bear = register_vanilla(&mut reg, "Bear", 2, 2);
    // "Choose an opponent. That player may draw a card; if they don't, they lose 2 life."
    let sp_cid = register_spell(&mut reg, "Choose May", "{U}", vec![], |_, entry, _| {
        vec![Effect::ChoosePlayerThen {
            chooser: entry.controller,
            opponents_only: true,
            then: Box::new(Effect::May {
                player: entry.controller,
                then: Box::new(Effect::DrawCards {
                    player: entry.controller,
                    count: 1,
                }),
                otherwise: Some(Box::new(Effect::LoseLife {
                    player: entry.controller,
                    amount: 2,
                })),
            }),
        }]
    });

    // P0 casts Choose May, picks P1; P1 (NOT P0) gets the YesNo prompt!
    // P1 answers No -> P1 loses 2 life (P0 stays at 20).
    let mut s = setup_main(0);
    let sp = put_card(&mut s, &reg, 0, Zone::Hand(0), sp_cid);
    put_card(&mut s, &reg, 1, Zone::Library(1), bear);
    add_mana(&mut s, 0, ManaColor::Blue, 1);
    let cast = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == sp))
        .unwrap();
    let (s, _) = engine::step(s, cast, &reg);
    let s = pass_both(s, &reg);
    let pick_p1 = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::PickPlayer { picked: 1 },
                    ..
                }
            )
        })
        .expect("P0 picks P1");
    let (s, _) = engine::step(s, pick_p1, &reg);
    assert_eq!(
        s.pending_choice.as_ref().map(|p| p.choosing_player),
        Some(1),
        "for_player must reassign Effect::May's chooser to chosen player 1"
    );
    let s = answer_yes_no(s, &reg, false);
    assert_eq!(s.player(0).life, 20);
    assert_eq!(s.player(1).life, 18);
    assert_eq!(s.objects.count_in_zone(Zone::Hand(1)), 0);
}

#[test]
fn may_relinks_moved_source_on_dies_trigger_cr_400_7() {
    let mut reg = CardRegistry::new();
    let phoenix_nm = reg.interner_mut().intern("May Phoenix");
    let phoenix = reg.register(
        CardDefinition::new(
            phoenix_nm,
            Characteristics {
                name: phoenix_nm,
                mana_cost: Some(ManaCost::parse("{1}{R}").unwrap()),
                colors: ColorSet::red(),
                types: TypeLine::CREATURE.into(),
                power: Some(PtValue::Fixed(2)),
                toughness: Some(PtValue::Fixed(2)),
                ..Default::default()
            },
        )
        .with_triggered_ability(TriggeredAbilityDef {
            id: 1,
            trigger_condition: TriggerCondition::SelfDies,
            intervening_if: None,
            effect: |_, trig: &PendingTrigger, _| {
                vec![Effect::May {
                    player: trig.controller,
                    then: Box::new(Effect::ReturnFromGraveyardToBattlefield {
                        target: trig.source,
                    }),
                    otherwise: None,
                }]
            },
            trigger_zones: vec![Zone::Battlefield],
            frequency: TriggerFrequency::EachTime,
            target_requirements: Vec::new(),
        }),
    );
    let murder = register_spell(
        &mut reg,
        "Murder",
        "{B}",
        vec![TargetRequirement::target_creature()],
        |_, entry, _| {
            let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
                return Vec::new();
            };
            vec![Effect::DestroyPermanent { target: *id }]
        },
    );

    // Accept: relinked graveyard id returns May Phoenix to battlefield, and decision_prompt names it via LKI!
    {
        let mut s = setup_main(0);
        let ph = put_card(&mut s, &reg, 0, Zone::Battlefield, phoenix);
        let m = put_card(&mut s, &reg, 0, Zone::Hand(0), murder);
        add_mana(&mut s, 0, ManaColor::Black, 1);
        let cast = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, targets, .. } if *object_id == m && targets.targets == vec![TargetChoice::Object(ph)]))
            .unwrap();
        let (s, _) = engine::step(s, cast, &reg);
        let s = pass_both(s, &reg); // Murder resolves -> May Phoenix dies -> dies trigger stacks
        let s = pass_both(s, &reg); // dies trigger resolves -> prompts YesNo
        assert_eq!(
            decision_prompt(&s, &reg, 0).as_deref(),
            Some("Use optional effect of May Phoenix?"),
            "decision_prompt must resolve source name through LKI after source died"
        );
        let s = answer_yes_no(s, &reg, true);
        assert!(
            s.objects
                .iter()
                .any(|o| o.card_id == phoenix && o.zone == Zone::Battlefield),
            "CR 400.7: relink_moved_card must rewrite target inside Effect::May so Yes returns May Phoenix"
        );
    }

    // Decline: stays in graveyard.
    {
        let mut s = setup_main(0);
        let ph = put_card(&mut s, &reg, 0, Zone::Battlefield, phoenix);
        let m = put_card(&mut s, &reg, 0, Zone::Hand(0), murder);
        add_mana(&mut s, 0, ManaColor::Black, 1);
        let cast = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, targets, .. } if *object_id == m && targets.targets == vec![TargetChoice::Object(ph)]))
            .unwrap();
        let (s, _) = engine::step(s, cast, &reg);
        let s = pass_both(s, &reg);
        let s = pass_both(s, &reg);
        let s = answer_yes_no(s, &reg, false);
        assert!(s
            .objects
            .iter()
            .any(|o| o.card_id == phoenix && o.zone == Zone::Graveyard(0)));
    }
}

#[test]
fn may_mill_respects_cr_701_17b_insufficient_library() {
    let mut reg = CardRegistry::new();
    let bear = register_vanilla(&mut reg, "Bear", 2, 2);
    let may_mill = register_spell(&mut reg, "May Mill Two", "{U}", vec![], |_, entry, _| {
        vec![Effect::May {
            player: entry.controller,
            then: Box::new(Effect::Mill {
                player: entry.controller,
                count: 2,
            }),
            otherwise: Some(Box::new(Effect::GainLife {
                player: entry.controller,
                amount: 1,
            })),
        }]
    });

    // Only 1 card in library: CR 701.17b forbids choosing to mill 2 -> no prompt, card stays in library, `otherwise` runs.
    {
        let mut s = setup_main(0);
        let sp = put_card(&mut s, &reg, 0, Zone::Hand(0), may_mill);
        let last = put_card(&mut s, &reg, 0, Zone::Library(0), bear);
        add_mana(&mut s, 0, ManaColor::Blue, 1);
        let cast = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == sp))
            .unwrap();
        let (s, _) = engine::step(s, cast, &reg);
        let s = pass_both(s, &reg);
        assert!(
            s.pending_choice.is_none(),
            "CR 701.17b: must not offer YesNo to mill 2 with only 1 card in library"
        );
        assert_eq!(s.objects.get(last).map(|o| o.zone), Some(Zone::Library(0)));
        assert_eq!(s.player(0).life, 21, "otherwise branch runs when mill is impossible");
    }

    // Exactly 2 cards in library: YesNo IS offered, and answering Yes mills both.
    {
        let mut s = setup_main(0);
        let sp = put_card(&mut s, &reg, 0, Zone::Hand(0), may_mill);
        put_card(&mut s, &reg, 0, Zone::Library(0), bear);
        put_card(&mut s, &reg, 0, Zone::Library(0), bear);
        add_mana(&mut s, 0, ManaColor::Blue, 1);
        let cast = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == sp))
            .unwrap();
        let (s, _) = engine::step(s, cast, &reg);
        let s = pass_both(s, &reg);
        assert!(s.pending_choice.is_some());
        let s = answer_yes_no(s, &reg, true);
        assert_eq!(s.objects.count_in_zone(Zone::Library(0)), 0);
        assert_eq!(s.player(0).life, 20);
    }
}

#[test]
fn may_fizzles_without_prompting_when_target_leaves_before_resolution() {
    let mut reg = CardRegistry::new();
    let bear = register_vanilla(&mut reg, "Bear", 2, 2);
    let may_destroy = register_spell(
        &mut reg,
        "May Destroy",
        "{U}",
        vec![TargetRequirement::target_creature()],
        |_, entry, _| {
            let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
                return Vec::new();
            };
            vec![Effect::May {
                player: entry.controller,
                then: Box::new(Effect::DestroyPermanent { target: *id }),
                otherwise: None,
            }]
        },
    );
    let murder = register_spell(
        &mut reg,
        "Murder",
        "{B}",
        vec![TargetRequirement::target_creature()],
        |_, entry, _| {
            let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
                return Vec::new();
            };
            vec![Effect::DestroyPermanent { target: *id }]
        },
    );

    let mut s = setup_main(0);
    let b = put_card(&mut s, &reg, 1, Zone::Battlefield, bear);
    let sp = put_card(&mut s, &reg, 0, Zone::Hand(0), may_destroy);
    let m = put_card(&mut s, &reg, 1, Zone::Hand(1), murder);
    add_mana(&mut s, 0, ManaColor::Blue, 1);
    add_mana(&mut s, 1, ManaColor::Black, 1);

    let cast_sp = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, targets, .. } if *object_id == sp && targets.targets == vec![TargetChoice::Object(b)]))
        .unwrap();
    let (s, _) = engine::step(s, cast_sp, &reg);
    let (s, _) = engine::step(s, Action::PassPriority, &reg);
    let cast_m = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, targets, .. } if *object_id == m && targets.targets == vec![TargetChoice::Object(b)]))
        .unwrap();
    let (s, _) = engine::step(s, cast_m, &reg);
    let s = pass_both(s, &reg); // Murder resolves -> Bear dies
    let s = pass_both(s, &reg); // May Destroy fizzles (CR 608.2b) -> no YesNo!
    assert!(
        s.pending_choice.is_none(),
        "CR 608.2b: fizzled spell must not prompt Effect::May"
    );
    assert!(s.stack_is_empty());
}

#[test]
fn may_for_eliminated_player_noops_cleanly() {
    let mut s = setup_main(0);
    s.player_mut(1).has_lost = true;
    Effect::May {
        player: 1,
        then: Box::new(Effect::GainLife {
            player: 1,
            amount: 5,
        }),
        otherwise: None,
    }
    .execute(&mut s);
    assert!(s.pending_choice.is_none());
    assert!(s.pending_choice_follow_up.is_none());
}
