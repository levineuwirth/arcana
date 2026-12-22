// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! End-to-end integration tests for Reality Fracture (`fra`) Wave 4 cards,
//! pinning the 3 audit fixes and the trickiest set mechanics:
//! - Edgar, Moonlit Sovereign (end-step intervening-if survives stack LKI release)
//! - Gardenize (PreCombatMain mana trigger uses CR 608.2h LKI if removed in response)
//! - Puppet Crafting (enchants Changeling artifacts + non-Aura enchantments, refuses Auras, animates 5/5 Construct)
//! - Arni, Humble Scribe (untaps on another nontoken creature ETB, not on tokens — confirms allowlist FP)
//! - Ajani Resolute (starting loyalty 2, lifegain +1 loyalty, -4 token with lifegain trigger, -10 persistent emblem)
//! - Color-OR hosers (`Terminal Criticism` avoids conjunctive A1.5ay) & A1.5cz (`Restore with Empathy` your-graveyard only)
//! - Planeswalker check-land (`Theorix Annex`) & modal ETB choose-two (`Craftwork Crusher`)

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetSelection};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{
    CardId, ColorSet, CounterKind, ManaColor, PlayerId, PtValue, SubtypeSet, TypeLine,
};
use arcana_core::zones::Zone;

fn setup_main_phase(active: PlayerId) -> GameState {
    let mut s = GameState::new(2, 42);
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

fn advance_until_step(mut s: GameState, reg: &CardRegistry, target_step: Step) -> GameState {
    for _ in 0..40 {
        if s.turn.step == target_step && s.priority.player == 0 {
            return s;
        }
        let legal = legal_actions(&s, reg);
        let act = if legal.contains(&Action::PassPriority) {
            Action::PassPriority
        } else {
            legal
                .into_iter()
                .find(|a| !matches!(a, Action::Concede))
                .expect("non-concede legal action")
        };
        let (ns, _) = engine::step(s, act, reg);
        s = ns;
    }
    panic!("did not reach {:?}, currently at {:?}", target_step, s.turn.step);
}

fn register_creature(
    reg: &mut CardRegistry,
    name: &str,
    cost: &str,
    colors: ColorSet,
    types: TypeLine,
    p: i32,
    t: i32,
    keywords: Vec<KeywordAbility>,
) -> CardId {
    let nm = reg.interner_mut().intern(name);
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse(cost).unwrap()),
        colors,
        types,
        power: Some(PtValue::Fixed(p)),
        toughness: Some(PtValue::Fixed(t)),
        keywords,
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars))
}

fn register_life_instant(reg: &mut CardRegistry, name: &str, amount: u32) -> CardId {
    let nm = reg.interner_mut().intern(name);
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse("{W}").unwrap()),
        colors: ColorSet::white(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(
        CardDefinition::new(nm, chars).with_spell_ability(SpellAbilityDef {
            text: format!("Gain {amount} life."),
            target_requirements: Vec::new(),
            modal: None,
            effect: if amount == 1 {
                |_, e, _| vec![Effect::GainLife { player: e.controller, amount: 1 }]
            } else {
                |_, e, _| vec![Effect::GainLife { player: e.controller, amount: 3 }]
            },
        }),
    )
}

fn register_dummy_artifact(reg: &mut CardRegistry, name: &str) -> CardId {
    let nm = reg.interner_mut().intern(name);
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse("{1}").unwrap()),
        colors: ColorSet::colorless(),
        types: TypeLine::ARTIFACT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars))
}

fn register_dummy_aura(reg: &mut CardRegistry, name: &str) -> CardId {
    let nm = reg.interner_mut().intern(name);
    let aura = reg.interner_mut().intern("Aura");
    let mut subtypes = SubtypeSet::default();
    subtypes.0.insert(aura);
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse("{W}").unwrap()),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        subtypes,
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars))
}

fn register_dummy_pw(reg: &mut CardRegistry, name: &str, colors: ColorSet) -> CardId {
    let nm = reg.interner_mut().intern(name);
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse("{2}{R}").unwrap()),
        colors,
        types: TypeLine::PLANESWALKER.into(),
        loyalty: Some(3),
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars))
}

#[test]
fn edgar_moonlit_sovereign_end_step_checks_full_turn_spell_log() {
    let mut reg = CardRegistry::new();
    let edgar = arcana_cards::fra::edgar_moonlit_sovereign::register(&mut reg);
    let life_spell = register_life_instant(&mut reg, "Test Balm", 1);

    // Case 1: P0 casts a spell in Main phase, it resolves & stack empties (LKI released),
    // then P0 advances to End step -> Edgar must NOT trigger.
    let mut s = setup_main_phase(0);
    let edgar_id = put_card(&mut s, &reg, 0, Zone::Battlefield, edgar);
    let spell_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), life_spell);
    add_mana(&mut s, 0, ManaColor::White, 1);

    let cast = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell_hand))
        .expect("castable spell");
    let (s, _) = engine::step(s, cast, &reg);
    let s = pass_both(s, &reg); // resolves, stack empties, held LKI released
    assert!(s.stack_is_empty());

    let s = advance_until_step(s, &reg, Step::End);
    assert!(
        s.stack_is_empty(),
        "Edgar must NOT trigger on End step after P0 cast a spell earlier this turn"
    );
    assert_eq!(
        s.objects.get(edgar_id).unwrap().count_counters(CounterKind::PlusOnePlusOne),
        0
    );

    // Case 2: Fresh turn with zero spells cast by P0 -> Edgar triggers at End step for +2 counters.
    let mut s = setup_main_phase(0);
    let edgar_id = put_card(&mut s, &reg, 0, Zone::Battlefield, edgar);
    let s = advance_until_step(s, &reg, Step::End);
    assert_eq!(s.stack_size(), 1, "Edgar end-step trigger on stack");
    let s = pass_both(s, &reg);
    assert_eq!(
        s.objects.get(edgar_id).unwrap().count_counters(CounterKind::PlusOnePlusOne),
        2
    );
}

#[test]
fn gardenize_adds_mana_using_lki_if_removed_before_resolution() {
    let mut reg = CardRegistry::new();
    let gardenize = arcana_cards::fra::gardenize::register(&mut reg);

    // Set up Gardenize in Upkeep with 2 charge counters, advance into PreCombatMain so its
    // trigger goes on the stack, then remove Gardenize before the trigger resolves.
    let mut s = GameState::new(2, 43);
    s.turn.active_player = 0;
    s.turn.phase = Phase::Beginning;
    s.turn.step = Step::Draw;
    s.priority.give_to(0);
    let g_id = put_card(&mut s, &reg, 0, Zone::Battlefield, gardenize);
    s.objects.get_mut(g_id).unwrap().add_counters(CounterKind::Charge, 2);

    // Pass both players in Draw to enter PreCombatMain -> Gardenize triggers.
    let mut s = pass_both(s, &reg);
    assert_eq!(s.turn.phase, Phase::PreCombatMain);
    assert_eq!(s.stack_size(), 1, "Gardenize PreCombatMain trigger on stack");

    // Destroy Gardenize while its trigger is still on the stack.
    Effect::DestroyPermanent { target: g_id }.execute(&mut s);
    assert!(s.objects.get(g_id).is_none(), "Gardenize left battlefield (re-id'd)");

    let s = pass_both(s, &reg);
    assert_eq!(
        s.player(0).mana_pool.count_color(ManaColor::Green),
        2,
        "Gardenize must read its last-known 2 charge counters via CR 608.2h LKI"
    );
}

#[test]
fn puppet_crafting_enchants_changeling_artifact_and_refuses_auras() {
    let mut reg = CardRegistry::new();
    let pc = arcana_cards::fra::puppet_crafting::register(&mut reg);
    let changeling_art = register_creature(
        &mut reg,
        "Universal Automaton",
        "{1}",
        ColorSet::colorless(),
        TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
        1,
        1,
        vec![KeywordAbility::Changeling],
    );
    let plain_art = register_dummy_artifact(&mut reg, "Relic");
    let other_aura = register_dummy_aura(&mut reg, "Some Aura");

    let mut s = setup_main_phase(0);
    let ch_id = put_card(&mut s, &reg, 0, Zone::Battlefield, changeling_art);
    let art_id = put_card(&mut s, &reg, 0, Zone::Battlefield, plain_art);
    let aura_id = put_card(&mut s, &reg, 0, Zone::Battlefield, other_aura);
    let pc_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), pc);
    add_mana(&mut s, 0, ManaColor::Green, 2);

    let casts: Vec<ObjectId> = legal_actions(&s, &reg)
        .into_iter()
        .filter_map(|a| match a {
            Action::CastSpell { object_id, targets, .. } if object_id == pc_hand => {
                match targets.targets.first() {
                    Some(TargetChoice::Object(t)) => Some(*t),
                    _ => None,
                }
            }
            _ => None,
        })
        .collect();
    assert!(casts.contains(&ch_id), "Puppet Crafting must be able to enchant a Changeling artifact");
    assert!(casts.contains(&art_id), "Puppet Crafting must be able to enchant a plain artifact");
    assert!(!casts.contains(&aura_id), "Puppet Crafting must NOT enchant a non-artifact Aura");

    // Cast on plain artifact -> becomes a 5/5 Construct creature.
    let cast_art = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == pc_hand && targets.targets == vec![TargetChoice::Object(art_id)]))
        .unwrap();
    let (s, _) = engine::step(s, cast_art, &reg);
    let s = pass_both(s, &reg);
    let view = s.characteristics_view(art_id).expect("enchanted artifact view");
    assert!(view.types.is_creature(), "enchanted artifact became a creature");
    assert_eq!(view.power, Some(PtValue::Fixed(5)));
    assert_eq!(view.toughness, Some(PtValue::Fixed(5)));
}

#[test]
fn arni_humble_scribe_untaps_on_nontoken_creature_not_token() {
    let mut reg = CardRegistry::new();
    let arni = arcana_cards::fra::arni_humble_scribe::register(&mut reg);
    let bear = register_creature(
        &mut reg,
        "Bear",
        "{1}{G}",
        ColorSet::green(),
        TypeLine::CREATURE.into(),
        2,
        2,
        vec![],
    );
    // Real spell that creates a 1/1 Soldier token so engine::step resolves it
    // and runs full trigger collection after the token enters the battlefield.
    let make_token = {
        let nm = reg.interner_mut().intern("Test Make Soldier");
        let _soldier = reg.interner_mut().intern("Soldier");
        let chars = Characteristics {
            name: nm,
            mana_cost: Some(ManaCost::parse("{W}").unwrap()),
            colors: ColorSet::white(),
            types: TypeLine::SORCERY.into(),
            ..Default::default()
        };
        reg.register(
            CardDefinition::new(nm, chars).with_spell_ability(SpellAbilityDef {
                text: "Create a 1/1 white Soldier creature token.".into(),
                target_requirements: Vec::new(),
                modal: None,
                effect: |_, e, r| {
                    let soldier = r.interner().lookup("Soldier").unwrap();
                    let mut subs = SubtypeSet::default();
                    subs.0.insert(soldier);
                    vec![Effect::CreateToken {
                        controller: e.controller,
                        token: arcana_core::effects::TokenDefinition {
                            name: soldier,
                            colors: ColorSet::white(),
                            types: TypeLine::CREATURE.into(),
                            subtypes: subs,
                            power: Some(PtValue::Fixed(1)),
                            toughness: Some(PtValue::Fixed(1)),
                            keywords: vec![],
                            abilities: vec![],
                        },
                    }]
                },
            }),
        )
    };

    let mut s = setup_main_phase(0);
    let arni_id = put_card(&mut s, &reg, 0, Zone::Battlefield, arni);
    s.objects.get_mut(arni_id).unwrap().status.summoning_sick = false;
    put_card(&mut s, &reg, 0, Zone::Library(0), bear);
    let bear_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), bear);
    let tok_spell_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), make_token);

    // Activate Arni's {T}: Draw, then discard.
    let tap_arni = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == arni_id))
        .expect("Arni loot activatable");
    let (s, _) = engine::step(s, tap_arni, &reg);
    assert!(s.objects.get(arni_id).unwrap().is_tapped());
    let mut s = pass_both(s, &reg);
    // Discard the drawn card so bear_hand and tok_spell_hand stay in hand.
    if let Some(pc) = s.pending_choice.clone() {
        let discard_id = s
            .objects
            .objects_in_zone(Zone::Hand(0))
            .find(|o| o.id != bear_hand && o.id != tok_spell_hand)
            .unwrap()
            .id;
        let (ns, _) = engine::step(
            s,
            Action::SubmitResolutionChoice {
                id: pc.id,
                response: ChoiceResponse::PickCards { picked: vec![discard_id] },
            },
            &reg,
        );
        s = ns;
    }

    // Cast & resolve a token-creating spell through engine::step so triggers are
    // actually collected. Arni must NOT trigger or untap on a token entering!
    add_mana(&mut s, 0, ManaColor::White, 1);
    let cast_tok = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == tok_spell_hand))
        .expect("token spell castable");
    let (s, _) = engine::step(s, cast_tok, &reg);
    let mut s = pass_both(s, &reg); // resolves token spell + collects any ETB triggers
    assert_eq!(
        s.objects
            .objects_in_zone(Zone::Battlefield)
            .filter(|o| o.is_token && o.controller == 0)
            .count(),
        1,
        "Soldier token entered the battlefield"
    );
    assert!(s.stack_is_empty(), "token ETB must not trigger Arni");
    assert!(s.objects.get(arni_id).unwrap().is_tapped(), "token ETB must NOT untap Arni");

    // Cast a nontoken creature -> triggers Arni and untaps it!
    add_mana(&mut s, 0, ManaColor::Green, 2);
    let cast_bear = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == bear_hand))
        .unwrap();
    let (s, _) = engine::step(s, cast_bear, &reg);
    let s = pass_both(s, &reg); // bear enters -> triggers Arni
    assert_eq!(s.stack_size(), 1, "Arni untap trigger on stack");
    let s = pass_both(s, &reg);
    assert!(!s.objects.get(arni_id).unwrap().is_tapped(), "nontoken creature ETB untapped Arni");
}

#[test]
fn ajani_resolute_starting_loyalty_lifegain_and_emblem() {
    let mut reg = CardRegistry::new();
    let ajani = arcana_cards::fra::ajani_resolute::register(&mut reg);
    let balm = register_life_instant(&mut reg, "Test Balm", 3);
    let bear = register_creature(
        &mut reg,
        "Bear",
        "{1}{G}",
        ColorSet::green(),
        TypeLine::CREATURE.into(),
        2,
        2,
        vec![],
    );

    let mut s = setup_main_phase(0);
    let ajani_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), ajani);
    let balm_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), balm);
    let bear_id = put_card(&mut s, &reg, 0, Zone::Battlefield, bear);
    add_mana(&mut s, 0, ManaColor::White, 4);

    let cast_ajani = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == ajani_hand))
        .unwrap();
    let (s, _) = engine::step(s, cast_ajani, &reg);
    let s = pass_both(s, &reg);
    let ajani_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| o.card_id == ajani)
        .unwrap()
        .id;
    assert_eq!(
        s.objects.get(ajani_bf).unwrap().count_counters(CounterKind::Loyalty),
        2,
        "Ajani Resolute starts at 2 loyalty"
    );

    // Gain life -> Ajani's trigger adds 1 loyalty counter (2 -> 3).
    let cast_balm = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == balm_hand))
        .unwrap();
    let (s, _) = engine::step(s, cast_balm, &reg);
    let s = pass_both(s, &reg); // Balm resolves -> triggers Ajani
    let mut s = pass_both(s, &reg); // Ajani trigger resolves
    assert_eq!(
        s.objects.get(ajani_bf).unwrap().count_counters(CounterKind::Loyalty),
        3
    );

    // Bump loyalty to 10 and activate -10 emblem -> Ajani dies to 0 loyalty, Bear gets +2/+2!
    s.objects.get_mut(ajani_bf).unwrap().add_counters(CounterKind::Loyalty, 7);
    let ult = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::ActivateAbility { source, ability_index: 2, .. } if *source == ajani_bf))
        .expect("-10 emblem activatable at 10 loyalty");
    let (s, _) = engine::step(s, ult, &reg);
    let s = pass_both(s, &reg);
    assert!(s.objects.get(ajani_bf).is_none(), "Ajani died at 0 loyalty");
    let bear_view = s.characteristics_view(bear_id).unwrap();
    assert_eq!(bear_view.power, Some(PtValue::Fixed(4)));
    assert_eq!(bear_view.toughness, Some(PtValue::Fixed(4)));
}

#[test]
fn color_or_hoser_and_your_graveyard_target_constraints() {
    let mut reg = CardRegistry::new();
    let term_crit = arcana_cards::fra::terminal_criticism::register(&mut reg);
    let restore = arcana_cards::fra::restore_with_empathy::register(&mut reg);
    let blue_bear = register_creature(
        &mut reg,
        "Blue Bear",
        "{1}{U}",
        ColorSet::blue(),
        TypeLine::CREATURE.into(),
        2,
        2,
        vec![],
    );
    let green_bear = register_creature(
        &mut reg,
        "Green Bear",
        "{1}{G}",
        ColorSet::green(),
        TypeLine::CREATURE.into(),
        2,
        2,
        vec![],
    );
    let red_pw = register_dummy_pw(&mut reg, "Red Walker", ColorSet::red());

    // Terminal Criticism ("blue or red creature or planeswalker") hits blue creature and red PW,
    // not green creature (verifies color-OR custom filter beats conjunctive A1.5ay).
    let mut s = setup_main_phase(0);
    let blue_id = put_card(&mut s, &reg, 1, Zone::Battlefield, blue_bear);
    let green_id = put_card(&mut s, &reg, 1, Zone::Battlefield, green_bear);
    let pw_id = put_card(&mut s, &reg, 1, Zone::Battlefield, red_pw);
    let tc_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), term_crit);
    add_mana(&mut s, 0, ManaColor::Black, 2);

    let targets: Vec<ObjectId> = legal_actions(&s, &reg)
        .into_iter()
        .filter_map(|a| match a {
            Action::CastSpell { object_id, targets, .. } if object_id == tc_hand => {
                match targets.targets.first() {
                    Some(TargetChoice::Object(t)) => Some(*t),
                    _ => None,
                }
            }
            _ => None,
        })
        .collect();
    assert!(targets.contains(&blue_id), "must target mono-blue creature");
    assert!(targets.contains(&pw_id), "must target mono-red planeswalker");
    assert!(!targets.contains(&green_id), "must NOT target mono-green creature");

    // Restore with Empathy ({2}{G}, "permanent card from your graveyard") must only
    // target P0's graveyard, never P1's (A1.5cz).
    let mut s = setup_main_phase(0);
    let my_gy = put_card(&mut s, &reg, 0, Zone::Graveyard(0), blue_bear);
    let opp_gy = put_card(&mut s, &reg, 1, Zone::Graveyard(1), green_bear);
    let res_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), restore);
    add_mana(&mut s, 0, ManaColor::Green, 3);

    let gy_targets: Vec<ObjectId> = legal_actions(&s, &reg)
        .into_iter()
        .filter_map(|a| match a {
            Action::CastSpell { object_id, targets, .. } if object_id == res_hand => {
                match targets.targets.first() {
                    Some(TargetChoice::Object(t)) => Some(*t),
                    _ => None,
                }
            }
            _ => None,
        })
        .collect();
    assert!(gy_targets.contains(&my_gy), "must target own graveyard creature");
    assert!(!gy_targets.contains(&opp_gy), "must NOT target opponent graveyard creature");
}

#[test]
fn theorix_annex_checkland_and_craftwork_crusher_choose_two() {
    let mut reg = CardRegistry::new();
    let annex = arcana_cards::fra::theorix_annex::register(&mut reg);
    let crusher = arcana_cards::fra::craftwork_crusher::register(&mut reg);
    let red_pw = register_dummy_pw(&mut reg, "Red Walker", ColorSet::red());
    let art = register_dummy_artifact(&mut reg, "Relic");

    // Theorix Annex without a planeswalker -> enters tapped.
    let mut s = setup_main_phase(0);
    let land_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), annex);
    let play = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::PlayLand { object_id, .. } if *object_id == land_hand))
        .unwrap();
    let (s, _) = engine::step(s, play, &reg);
    let bf = s.objects.objects_in_zone(Zone::Battlefield).find(|o| o.card_id == annex).unwrap();
    assert!(bf.is_tapped(), "Theorix Annex enters tapped without a planeswalker");

    // Theorix Annex with a planeswalker -> enters untapped.
    let mut s = setup_main_phase(0);
    put_card(&mut s, &reg, 0, Zone::Battlefield, red_pw);
    let land_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), annex);
    let play = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::PlayLand { object_id, .. } if *object_id == land_hand))
        .unwrap();
    let (s, _) = engine::step(s, play, &reg);
    let bf = s.objects.objects_in_zone(Zone::Battlefield).find(|o| o.card_id == annex).unwrap();
    assert!(!bf.is_tapped(), "Theorix Annex enters untapped with a planeswalker");

    // Craftwork Crusher ({3}{R}{R}{G}{G}) enters -> offers 3 pairwise mode choices;
    // pick mode 0 (4 damage to target creature/PW + create 2/2 Cadet token).
    let mut s = setup_main_phase(0);
    let _ = art;
    let pw_id = put_card(&mut s, &reg, 1, Zone::Battlefield, red_pw);
    let crusher_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), crusher);
    add_mana(&mut s, 0, ManaColor::Green, 5);
    add_mana(&mut s, 0, ManaColor::Red, 2);

    let cast = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == crusher_hand))
        .unwrap();
    let (s, _) = engine::step(s, cast, &reg);
    let s = pass_both(s, &reg); // resolves -> pending mode choice for ETB trigger
    let pc = s.pending_choice.as_ref().expect("Crusher ETB mode choice").clone();
    let (s, _) = engine::step(
        s,
        Action::SubmitResolutionChoice {
            id: pc.id,
            response: ChoiceResponse::ChooseTriggerMode { mode: 0 },
        },
        &reg,
    );
    let pc = s.pending_choice.as_ref().expect("Crusher ETB targets for mode 0").clone();
    let mut sel = TargetSelection::new();
    sel.targets.push(TargetChoice::Object(pw_id));
    let (s, _) = engine::step(
        s,
        Action::SubmitResolutionChoice {
            id: pc.id,
            response: ChoiceResponse::ChooseTargets { selection: sel },
        },
        &reg,
    );
    let s = pass_both(s, &reg);
    assert!(s.objects.get(pw_id).is_none(), "opponent planeswalker destroyed by 4 damage");
    let cadet_count = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .filter(|o| o.is_token && o.controller == 0)
        .count();
    assert_eq!(cadet_count, 1, "2/2 Cadet token created by mode 0");
}
