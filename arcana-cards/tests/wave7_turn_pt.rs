// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! End-to-end integration tests for Wave 7 (PRs #59-#61 turn-history, CR 603.4
//! intervening-if, and layer-aware P/T filter wave):
//! - Decommission (CR 608.2c self-destruction Revolt: +3 life when your own
//!   non-indestructible artifact is destroyed, 0 life when indestructible or
//!   when destroying an opponent's artifact without prior Revolt — pins the
//!   Wave 7 audit fix)
//! - Raid persistence across empty stacks (attacker dies in combat -> postcombat
//!   Mardu Warshrieker adds {R}{W}{B}, Firecannon Blast deals 6, Repeating
//!   Barrage activates from graveyard)
//! - Revolt & entered-this-turn persistence (Escape Tunnel sacrifice -> Renegade
//!   Rallier returns MV<=2 permanent; Kinbinding dynamic +X/+X survives
//!   creature departure and includes its own Kithkin token)
//! - Garruk's Uprising (A1.5cy layer-aware power >= 4 ETB + A1.5ea CR 603.4
//!   intervening-if resolution recheck when pumped creature is removed in
//!   response + static anthem raising a 3/3 to 4/4 on entry)
//! - Layer-aware P/T spells (Valorous Stance Mode 1, Swat, Wrangle responding to
//!   Giant Growth +3/+3 and Vengeful Rebel -3/-3)
//! - Second-draw ordinal triggers (A1.5ea `your_nth_draw::<2>` on Thopter
//!   Fabricator & Mantle of Tides firing exactly once on a 3-card draw)

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine;
use arcana_core::legal_actions::legal_actions;
use arcana_core::events::MoveCause;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::mana::{ManaCost, ManaUnit};
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::record::Catchup;
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetChoice, TargetRequirement};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{
    CardId, ColorSet, ManaColor, PlayerId, PtValue, SubtypeSet, SupertypeSet, TypeLine,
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

fn pass_until_stack_empty(mut s: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..40 {
        if s.stack_is_empty() && s.pending_choice.is_none() {
            break;
        }
        assert!(
            s.pending_choice.is_none(),
            "unexpected pending choice while draining stack: {:?}",
            s.pending_choice
        );
        let (ns, _) = engine::step(s, Action::PassPriority, reg);
        s = ns;
    }
    assert!(s.stack_is_empty(), "stack did not empty");
    s
}

fn register_creature(
    reg: &mut CardRegistry,
    name: &str,
    cost: &str,
    colors: ColorSet,
    types: TypeLine,
    p: i32,
    t: i32,
) -> CardId {
    let nm = reg.interner_mut().intern(name);
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse(cost).unwrap()),
        colors,
        types,
        power: Some(PtValue::Fixed(p)),
        toughness: Some(PtValue::Fixed(t)),
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars))
}

fn register_artifact(reg: &mut CardRegistry, name: &str, indestructible: bool) -> CardId {
    let nm = reg.interner_mut().intern(name);
    let mut chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse("{1}").unwrap()),
        types: TypeLine::ARTIFACT.into(),
        ..Default::default()
    };
    if indestructible {
        chars.keywords.push(KeywordAbility::Indestructible);
    }
    reg.register(CardDefinition::new(nm, chars))
}

fn register_basic_forest(reg: &mut CardRegistry) -> CardId {
    let nm = reg.interner_mut().intern("Forest");
    let subtypes = SubtypeSet::from_names(reg.interner_mut(), ["Forest"]);
    let chars = Characteristics {
        name: nm,
        types: TypeLine::LAND.into(),
        supertypes: SupertypeSet(SupertypeSet::BASIC),
        subtypes,
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars))
}

fn register_anthem(reg: &mut CardRegistry) -> CardId {
    let nm = reg.interner_mut().intern("Test Anthem");
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse("{1}{W}{W}").unwrap()),
        colors: ColorSet::white(),
        types: TypeLine::ENCHANTMENT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars).with_static(vec![
        ContinuousEffect::filtered_pump(
            NULL_OBJECT_ID,
            ObjectFilter::creature().controlled_by(ControllerConstraint::You),
            1,
            1,
            Duration::WhileSourceOnBattlefield,
        ),
    ]))
}

fn register_giant_growth(reg: &mut CardRegistry) -> CardId {
    let nm = reg.interner_mut().intern("Giant Growth");
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse("{G}").unwrap()),
        colors: ColorSet::green(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars).with_spell_ability(SpellAbilityDef {
        text: "Target creature gets +3/+3 until end of turn.".into(),
        target_requirements: vec![TargetRequirement::target_creature()],
        modal: None,
        effect: |_, entry, _| {
            let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
                return Vec::new();
            };
            vec![Effect::Pump {
                target: *id,
                power: 3,
                toughness: 3,
                duration: arcana_core::layers::Duration::EndOfTurn,
                keywords: Vec::new(),
            }]
        },
    }))
}

fn register_draw_three(reg: &mut CardRegistry) -> CardId {
    let nm = reg.interner_mut().intern("Draw Three");
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse("{U}").unwrap()),
        colors: ColorSet::blue(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars).with_spell_ability(SpellAbilityDef {
        text: "Draw three cards.".into(),
        target_requirements: Vec::new(),
        modal: None,
        effect: |_, entry, _| {
            vec![Effect::DrawCards {
                player: entry.controller,
                count: 3,
            }]
        },
    }))
}

fn register_murder(reg: &mut CardRegistry) -> CardId {
    let nm = reg.interner_mut().intern("Murder");
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse("{B}").unwrap()),
        colors: ColorSet::black(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars).with_spell_ability(SpellAbilityDef {
        text: "Destroy target creature.".into(),
        target_requirements: vec![TargetRequirement::target_creature()],
        modal: None,
        effect: |_, entry, _| {
            let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
                return Vec::new();
            };
            vec![Effect::DestroyPermanent { target: *id }]
        },
    }))
}

/// Pins the Wave 7 audit fix on `Decommission` (CR 608.2c):
/// 1. Destroying your OWN non-indestructible artifact satisfies Revolt during
///    resolution and grants +3 life.
/// 2. Targeting your OWN indestructible artifact does not destroy it, so Revolt
///    stays false and you gain 0 life.
/// 3. Destroying an opponent's artifact without prior Revolt grants 0 life.
#[test]
fn decommission_self_destruction_triggers_revolt_unless_indestructible() {
    let mut reg = CardRegistry::new();
    let decom = arcana_cards::aer::decommission::register(&mut reg);
    let bauble = register_artifact(&mut reg, "Bauble", false);
    let relic = register_artifact(&mut reg, "Darksteel Relic", true);

    // Case 1: destroy own non-indestructible artifact -> +3 life.
    {
        let mut s = setup_main_phase(0);
        let my_art = put_card(&mut s, &reg, 0, Zone::Battlefield, bauble);
        let d_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), decom);
        add_mana(&mut s, 0, ManaColor::White, 3);
        let cast = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| {
                matches!(
                    a,
                    Action::CastSpell { object_id, targets, .. }
                    if *object_id == d_hand && targets.targets == vec![TargetChoice::Object(my_art)]
                )
            })
            .expect("Decommission targeting own artifact");
        let (s, _) = engine::step(s, cast, &reg);
        let s = pass_until_stack_empty(s, &reg);
        assert!(
            !s.objects.get(my_art).is_some_and(|o| o.zone == Zone::Battlefield),
            "own artifact should be destroyed"
        );
        assert_eq!(
            s.player(0).life,
            23,
            "CR 608.2c: destroying own artifact must turn on Revolt life gain (+3)"
        );
    }

    // Case 2: target own indestructible artifact -> survives, 0 life gained.
    {
        let mut s = setup_main_phase(0);
        let my_relic = put_card(&mut s, &reg, 0, Zone::Battlefield, relic);
        let d_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), decom);
        add_mana(&mut s, 0, ManaColor::White, 3);
        let cast = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| {
                matches!(
                    a,
                    Action::CastSpell { object_id, targets, .. }
                    if *object_id == d_hand && targets.targets == vec![TargetChoice::Object(my_relic)]
                )
            })
            .expect("Decommission targeting own indestructible artifact");
        let (s, _) = engine::step(s, cast, &reg);
        let s = pass_until_stack_empty(s, &reg);
        assert_eq!(
            s.objects.get(my_relic).map(|o| o.zone),
            Some(Zone::Battlefield),
            "indestructible artifact must survive"
        );
        assert_eq!(
            s.player(0).life,
            20,
            "indestructible target never left battlefield, so Revolt must stay false"
        );
    }

    // Case 3: destroy opponent's artifact without prior Revolt -> 0 life gained.
    {
        let mut s = setup_main_phase(0);
        let opp_art = put_card(&mut s, &reg, 1, Zone::Battlefield, bauble);
        let d_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), decom);
        add_mana(&mut s, 0, ManaColor::White, 3);
        let cast = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| {
                matches!(
                    a,
                    Action::CastSpell { object_id, targets, .. }
                    if *object_id == d_hand && targets.targets == vec![TargetChoice::Object(opp_art)]
                )
            })
            .expect("Decommission targeting opponent's artifact");
        let (s, _) = engine::step(s, cast, &reg);
        let s = pass_until_stack_empty(s, &reg);
        assert_eq!(
            s.player(0).life,
            20,
            "opponent's artifact leaving must not trigger your Revolt"
        );
    }
}

/// A1.5ee Raid persistence across empty stacks:
/// Player 0's 1/1 attacks and dies to Player 1's 2/2 blocker in combat; by
/// postcombat main the attacker is dead and the stack has been empty.
/// Mardu Warshrieker still adds {R}{W}{B}, Firecannon Blast still deals 6,
/// and Repeating Barrage's graveyard ability is activatable.
#[test]
fn raid_persists_after_attacker_dies_and_stack_empties() {
    let mut reg = CardRegistry::new();
    let warshrieker = arcana_cards::ktk::mardu_warshrieker::register(&mut reg);
    let firecannon = arcana_cards::xln::firecannon_blast::register(&mut reg);
    let barrage = arcana_cards::xln::repeating_barrage::register(&mut reg);
    let squire = register_creature(&mut reg, "Squire", "{W}", ColorSet::white(), TypeLine::CREATURE.into(), 1, 1);
    let bear = register_creature(&mut reg, "Bear", "{1}{G}", ColorSet::green(), TypeLine::CREATURE.into(), 2, 2);
    let giant = register_creature(&mut reg, "Hill Giant", "{3}{R}", ColorSet::red(), TypeLine::CREATURE.into(), 3, 6);

    let mut s = setup_main_phase(0);
    let atk = put_card(&mut s, &reg, 0, Zone::Battlefield, squire);
    s.objects.get_mut(atk).unwrap().status.summoning_sick = false;
    let blk = put_card(&mut s, &reg, 1, Zone::Battlefield, bear);
    s.objects.get_mut(blk).unwrap().status.summoning_sick = false;
    let opp_giant = put_card(&mut s, &reg, 1, Zone::Battlefield, giant);
    let mw_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), warshrieker);
    let fc_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), firecannon);
    let rb_gy = put_card(&mut s, &reg, 0, Zone::Graveyard(0), barrage);

    // Before attacking, Repeating Barrage graveyard ability must NOT be legal.
    add_mana(&mut s, 0, ManaColor::Red, 5);
    assert!(
        !legal_actions(&s, &reg)
            .iter()
            .any(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == rb_gy)),
        "Repeating Barrage should not be activatable before attacking"
    );

    // Advance into combat: declare atk attacking player 1, blk blocking atk -> atk dies.
    s = pass_both(s, &reg); // BeginCombat
    s = pass_both(s, &reg); // DeclareAttackers
    let declare_atk = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::DeclareAttackers { attackers } if attackers.len() == 1 && attackers[0].attacker == atk))
        .expect("declare 1/1 attacker");
    let (mut s, _) = engine::step(s, declare_atk, &reg);
    s = pass_both(s, &reg); // DeclareBlockers
    let declare_blk = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::DeclareBlockers { blockers } if blockers.len() == 1 && blockers[0].blocker == blk))
        .expect("declare 2/2 blocker");
    let (mut s, _) = engine::step(s, declare_blk, &reg);
    // Advance through CombatDamage, EndCombat into PostCombatMain.
    for _ in 0..12 {
        if s.turn.phase == Phase::PostCombatMain && s.turn.step == Step::Main {
            break;
        }
        let (ns, _) = engine::step(s, Action::PassPriority, &reg);
        s = ns;
    }
    assert_eq!(s.turn.phase, Phase::PostCombatMain);
    assert!(
        !s.objects.get(atk).is_some_and(|o| o.zone == Zone::Battlefield),
        "attacker should have died in combat"
    );
    assert!(s.stack_is_empty());

    // 1) Mardu Warshrieker ETB Raid still triggers and adds {R}{W}{B}.
    add_mana(&mut s, 0, ManaColor::Red, 4);
    let cast_mw = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == mw_hand))
        .expect("cast Mardu Warshrieker");
    let (s, _) = engine::step(s, cast_mw, &reg);
    let mut s = pass_until_stack_empty(s, &reg);
    assert_eq!(
        s.player(0).mana_pool.total(),
        3,
        "Mardu Warshrieker Raid should add {{R}}{{W}}{{B}} even after attacker died"
    );

    // 2) Firecannon Blast deals 6 (killing the 3/6 Giant) instead of 3.
    add_mana(&mut s, 0, ManaColor::Red, 3);
    let cast_fc = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::CastSpell { object_id, targets, .. }
                if *object_id == fc_hand && targets.targets == vec![TargetChoice::Object(opp_giant)]
            )
        })
        .expect("cast Firecannon Blast targeting 3/6 Giant");
    let (s, _) = engine::step(s, cast_fc, &reg);
    let mut s = pass_until_stack_empty(s, &reg);
    assert!(
        !s.objects.get(opp_giant).is_some_and(|o| o.zone == Zone::Battlefield),
        "Firecannon Blast with Raid should deal 6 damage and kill the 3/6 Giant"
    );

    // 3) Repeating Barrage graveyard ability costs {3}{R}{R}: 4 mana is not enough,
    // 5 mana ({3}{R}{R}) is legal and consumes all 5 mana, returning it to hand.
    s.player_mut(0).mana_pool.clear();
    add_mana(&mut s, 0, ManaColor::Red, 4);
    assert!(
        !legal_actions(&s, &reg)
            .iter()
            .any(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == rb_gy)),
        "Repeating Barrage graveyard activation must require {{3}}{{R}}{{R}} (4 red mana is not enough)"
    );
    add_mana(&mut s, 0, ManaColor::Red, 1);
    let act_rb = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == rb_gy))
        .expect("Repeating Barrage graveyard activation should be legal with 5 red mana after Raid");
    let (s, _) = engine::step(s, act_rb, &reg);
    assert_eq!(
        s.player(0).mana_pool.total(),
        0,
        "Repeating Barrage activation must spend all 5 mana ({{3}}{{R}}{{R}})"
    );
    let s = pass_until_stack_empty(s, &reg);
    assert!(
        s.objects
            .iter()
            .any(|o| o.card_id == barrage && o.zone == Zone::Hand(0)),
        "Repeating Barrage should return from graveyard to hand"
    );
}

/// A1.5ee Revolt & entered-this-turn persistence:
/// - Escape Tunnel sacrifices itself to fetch a basic Forest tapped; after the
///   stack empties, Renegade Rallier triggers Revolt and returns a MV<=2 Bear
///   from graveyard to battlefield.
/// - Kinbinding grants +X/+X for every creature that entered under your control
///   this turn (including Renegade Rallier, the returned Bear, AND the 1/1
///   Kithkin token Kinbinding creates at beginning of combat) and retains the
///   count even after one of those entering creatures is destroyed.
#[test]
fn revolt_and_kinbinding_persist_after_departures() {
    let mut reg = CardRegistry::new();
    let escape = arcana_cards::tmt::escape_tunnel::register(&mut reg);
    let rallier = arcana_cards::aer::renegade_rallier::register(&mut reg);
    let kinbinding = arcana_cards::ecl::kinbinding::register(&mut reg);
    let forest = register_basic_forest(&mut reg);
    let bear = register_creature(&mut reg, "Grizzly Bears", "{1}{G}", ColorSet::green(), TypeLine::CREATURE.into(), 2, 2);
    let murder = register_murder(&mut reg);

    let mut s = setup_main_phase(0);
    let et_bf = put_card(&mut s, &reg, 0, Zone::Battlefield, escape);
    let forest_lib = put_card(&mut s, &reg, 0, Zone::Library(0), forest);
    let bear_gy = put_card(&mut s, &reg, 0, Zone::Graveyard(0), bear);
    let rr_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), rallier);
    let _kb_bf = put_card(&mut s, &reg, 0, Zone::Battlefield, kinbinding);
    let m_hand = put_card(&mut s, &reg, 1, Zone::Hand(1), murder);

    // 1) Activate Escape Tunnel Ability 0 (tutor basic land tapped) -> satisfies Revolt.
    let fetch = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::ActivateAbility { source, ability_index: 0, .. } if *source == et_bf))
        .expect("Escape Tunnel basic-land fetch");
    let (s, _) = engine::step(s, fetch, &reg);
    let s = pass_both(s, &reg);
    assert!(s.pending_choice.is_some(), "Escape Tunnel should prompt PickCards");
    let pick_forest = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(
            a,
            Action::SubmitResolutionChoice { response: ChoiceResponse::PickCards { picked }, .. }
            if picked == &[forest_lib]
        ))
        .expect("PickCards choosing Forest");
    let (s, _) = engine::step(s, pick_forest, &reg);
    let mut s = pass_until_stack_empty(s, &reg);
    assert!(
        s.objects
            .iter()
            .any(|o| o.card_id == forest && o.zone == Zone::Battlefield && o.status.tapped),
        "Escape Tunnel should put basic Forest onto battlefield tapped"
    );

    // 2) Cast Renegade Rallier -> Revolt ETB returns Grizzly Bears (MV 2) from GY.
    add_mana(&mut s, 0, ManaColor::Green, 2);
    add_mana(&mut s, 0, ManaColor::White, 1);
    let cast_rr = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == rr_hand))
        .expect("cast Renegade Rallier");
    let (s, _) = engine::step(s, cast_rr, &reg);
    let s = pass_both(s, &reg); // Rallier resolves -> ETB trigger asks for target
    assert!(s.pending_choice.is_some(), "Renegade Rallier Revolt ETB should ask for target");
    let pick_bear = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(
            a,
            Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. }
            if selection.targets == [TargetChoice::Object(bear_gy)]
        ))
        .expect("ChooseTargets picking Grizzly Bears in GY");
    let (s, _) = engine::step(s, pick_bear, &reg);
    let s = pass_until_stack_empty(s, &reg);

    let bear_bf = s
        .objects
        .iter()
        .find(|o| o.card_id == bear && o.zone == Zone::Battlefield)
        .expect("Grizzly Bears should have returned to battlefield")
        .id;
    let rr_bf = s
        .objects
        .iter()
        .find(|o| o.card_id == rallier && o.zone == Zone::Battlefield)
        .expect("Renegade Rallier on battlefield")
        .id;

    // 2 creatures entered under P0's control this turn (Rallier + returned Bear) -> Kinbinding gives +2/+2.
    assert_eq!(script::power_of(&s, rr_bf), 5); // 3 + 2
    assert_eq!(script::toughness_of(&s, rr_bf), 4); // 2 + 2

    // 3) Advance to Beginning of Combat -> Kinbinding creates a 1/1 Kithkin token (3rd creature entered -> +3/+3).
    let s = pass_both(s, &reg); // enters BeginCombat, Kinbinding trigger stacks
    let s = pass_until_stack_empty(s, &reg);
    assert_eq!(script::power_of(&s, rr_bf), 6); // 3 + 3
    assert_eq!(script::power_of(&s, bear_bf), 5); // 2 + 3

    // 4) Opponent casts Murder on Grizzly Bears -> stack empties, but Bear STILL entered this turn,
    // so Kinbinding MUST keep giving +3/+3 (not drop to +2/+2)!
    let (mut s, _) = engine::step(s, Action::PassPriority, &reg);
    add_mana(&mut s, 1, ManaColor::Black, 1);
    let cast_m = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::CastSpell { object_id, targets, .. }
                if *object_id == m_hand && targets.targets == vec![TargetChoice::Object(bear_bf)]
            )
        })
        .expect("opponent casts Murder on Grizzly Bears");
    let (s, _) = engine::step(s, cast_m, &reg);
    let s = pass_until_stack_empty(s, &reg);
    assert!(
        !s.objects.get(bear_bf).is_some_and(|o| o.zone == Zone::Battlefield),
        "Bear should be dead"
    );
    assert_eq!(
        script::power_of(&s, rr_bf),
        6,
        "A1.5ee: Kinbinding must still count Bear after it died and stack emptied"
    );
}

/// A1.5cy + A1.5ea on Garruk's Uprising:
/// 1. Controlling a 2/2 pumped to 5/5 by Giant Growth triggers Garruk's Uprising ETB.
/// 2. If the opponent destroys that 5/5 in response to the ETB trigger, CR 603.4
///    intervening-if recheck prevents the draw.
/// 3. With Glorious Anthem (+1/+1) in play, a printed 3/3 enters as a 4/4 and
///    triggers Garruk's Uprising's second ability to draw a card.
#[test]
fn garruks_uprising_intervening_if_and_computed_power_four() {
    let mut reg = CardRegistry::new();
    let uprising = arcana_cards::ecc::garruk_s_uprising::register(&mut reg);
    let anthem = register_anthem(&mut reg);
    let growth = register_giant_growth(&mut reg);
    let murder = register_murder(&mut reg);
    let bear = register_creature(&mut reg, "Bear", "{1}{G}", ColorSet::green(), TypeLine::CREATURE.into(), 2, 2);
    let centaur = register_creature(&mut reg, "Centaur", "{2}{G}", ColorSet::green(), TypeLine::CREATURE.into(), 3, 3);

    // Part A: pumped 2/2 -> 5/5 triggers Uprising ETB, then Murder in response causes CR 603.4 recheck to fizzle draw.
    {
        let mut s = setup_main_phase(0);
        let bear_bf = put_card(&mut s, &reg, 0, Zone::Battlefield, bear);
        let gg_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), growth);
        let gu_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), uprising);
        let _lib = put_card(&mut s, &reg, 0, Zone::Library(0), bear);
        let m_hand = put_card(&mut s, &reg, 1, Zone::Hand(1), murder);
        add_mana(&mut s, 0, ManaColor::Green, 4);
        add_mana(&mut s, 1, ManaColor::Black, 1);

        // Pump Bear to 5/5.
        let cast_gg = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| {
                matches!(
                    a,
                    Action::CastSpell { object_id, targets, .. }
                    if *object_id == gg_hand && targets.targets == vec![TargetChoice::Object(bear_bf)]
                )
            })
            .expect("cast Giant Growth");
        let (s, _) = engine::step(s, cast_gg, &reg);
        let s = pass_until_stack_empty(s, &reg);
        assert_eq!(script::power_of(&s, bear_bf), 5);

        // Cast Garruk's Uprising -> resolves -> ETB trigger goes on stack!
        let cast_gu = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == gu_hand))
            .expect("cast Garruk's Uprising");
        let (s, _) = engine::step(s, cast_gu, &reg);
        let s = pass_both(s, &reg); // Uprising resolves, ETB trigger stacks
        assert_eq!(
            s.stack.len(),
            1,
            "A1.5cy: Garruk's Uprising ETB must trigger for a 2/2 pumped to 5/5"
        );

        // P0 passes; P1 casts Murder on the 5/5 Bear in response!
        let (s, _) = engine::step(s, Action::PassPriority, &reg);
        let cast_m = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| {
                matches!(
                    a,
                    Action::CastSpell { object_id, targets, .. }
                    if *object_id == m_hand && targets.targets == vec![TargetChoice::Object(bear_bf)]
                )
            })
            .expect("P1 casts Murder in response to Uprising ETB");
        let (s, _) = engine::step(s, cast_m, &reg);
        let s = pass_until_stack_empty(s, &reg);

        let p0_hand = s.objects.iter().filter(|o| o.zone == Zone::Hand(0)).count();
        assert_eq!(
            p0_hand, 0,
            "A1.5ea: CR 603.4 intervening-if recheck must prevent draw after 5/5 is destroyed in response"
        );
    }

    // Part B: Glorious Anthem makes a printed 3/3 enter as a 4/4 -> triggers Uprising's draw!
    {
        let mut s = setup_main_phase(0);
        put_card(&mut s, &reg, 0, Zone::Battlefield, uprising);
        put_card(&mut s, &reg, 0, Zone::Battlefield, anthem);
        let centaur_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), centaur);
        put_card(&mut s, &reg, 0, Zone::Library(0), bear);
        add_mana(&mut s, 0, ManaColor::Green, 3);

        let cast_c = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == centaur_hand))
            .expect("cast 3/3 Centaur");
        let (s, _) = engine::step(s, cast_c, &reg);
        let s = pass_until_stack_empty(s, &reg);

        let p0_hand = s.objects.iter().filter(|o| o.zone == Zone::Hand(0)).count();
        assert_eq!(
            p0_hand, 1,
            "A1.5cy: printed 3/3 entering as 4/4 under Glorious Anthem must trigger Garruk's Uprising"
        );
    }
}

/// A1.5cy layer-aware P/T targeting on Valorous Stance, Swat, and Wrangle:
/// - 2/2 Bear pumped to 5/5 by Giant Growth becomes legal for Valorous Stance
///   Mode 1 (toughness >= 4) and illegal for Swat (power <= 2) & Wrangle (power <= 4).
/// - 4/4 shrunk to 1/1 by Vengeful Rebel's Revolt ETB (-3/-3) becomes legal for Swat.
#[test]
fn layer_aware_pt_removal_and_modal_spells() {
    let mut reg = CardRegistry::new();
    let stance = arcana_cards::trc::valorous_stance::register(&mut reg);
    let swat = arcana_cards::ons::swat::register(&mut reg);
    let wrangle = arcana_cards::aer::wrangle::register(&mut reg);
    let rebel = arcana_cards::aer::vengeful_rebel::register(&mut reg);
    let growth = register_giant_growth(&mut reg);
    let bear = register_creature(&mut reg, "Bear", "{1}{G}", ColorSet::green(), TypeLine::CREATURE.into(), 2, 2);
    let beast = register_creature(&mut reg, "Beast", "{3}{G}", ColorSet::green(), TypeLine::CREATURE.into(), 4, 4);
    let bauble = register_artifact(&mut reg, "Bauble", false);

    // Part A: 2/2 pumped to 5/5 -> Valorous Stance Mode 1 legal; Swat & Wrangle illegal.
    {
        let mut s = setup_main_phase(0);
        let bear_bf = put_card(&mut s, &reg, 1, Zone::Battlefield, bear);
        let gg_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), growth);
        let vs_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), stance);
        let sw_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), swat);
        let wr_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), wrangle);
        add_mana(&mut s, 0, ManaColor::Green, 1);
        add_mana(&mut s, 0, ManaColor::White, 2);
        add_mana(&mut s, 0, ManaColor::Black, 3);
        add_mana(&mut s, 0, ManaColor::Red, 2);

        // Before pump: Valorous Stance Mode 1 cannot target 2/2; Swat CAN.
        let before = legal_actions(&s, &reg);
        assert!(
            !before.iter().any(|a| matches!(
                a,
                Action::CastSpell { object_id, modes, targets, .. }
                if *object_id == vs_hand && modes.iter().any(|m| m.mode_indices == [1]) && targets.targets == vec![TargetChoice::Object(bear_bf)]
            )),
            "Valorous Stance Mode 1 must not target a 2/2"
        );
        assert!(before.iter().any(|a| matches!(
            a,
            Action::CastSpell { object_id, targets, .. }
            if *object_id == sw_hand && targets.targets == vec![TargetChoice::Object(bear_bf)]
        )));

        // Pump Bear to 5/5.
        let cast_gg = before
            .into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == gg_hand))
            .expect("cast Giant Growth");
        let (s, _) = engine::step(s, cast_gg, &reg);
        let s = pass_until_stack_empty(s, &reg);

        let after = legal_actions(&s, &reg);
        assert!(
            !after.iter().any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == sw_hand)),
            "Swat (power <= 2) must not target a 5/5"
        );
        assert!(
            !after.iter().any(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == wr_hand)),
            "Wrangle (power <= 4) must not target a 5/5"
        );
        let cast_vs = after
            .into_iter()
            .find(|a| matches!(
                a,
                Action::CastSpell { object_id, modes, targets, .. }
                if *object_id == vs_hand && modes.iter().any(|m| m.mode_indices == [1]) && targets.targets == vec![TargetChoice::Object(bear_bf)]
            ))
            .expect("Valorous Stance Mode 1 must target a 5/5");
        let (s, _) = engine::step(s, cast_vs, &reg);
        let s = pass_until_stack_empty(s, &reg);
        assert!(
            !s.objects.get(bear_bf).is_some_and(|o| o.zone == Zone::Battlefield),
            "Valorous Stance Mode 1 should destroy the pumped 5/5"
        );
    }

    // Part B: Vengeful Rebel shrinks opponent's 4/4 Beast to 1/1 -> Swat can now destroy it!
    {
        let mut s = setup_main_phase(0);
        let beast_bf = put_card(&mut s, &reg, 1, Zone::Battlefield, beast);
        let my_art = put_card(&mut s, &reg, 0, Zone::Battlefield, bauble);
        let vr_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), rebel);
        let sw_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), swat);

        // Trigger Revolt by moving own artifact to graveyard.
        s.move_object_to_zone(my_art, Zone::Graveyard(0), MoveCause::Cost);
        add_mana(&mut s, 0, ManaColor::Black, 6);

        let cast_vr = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == vr_hand))
            .expect("cast Vengeful Rebel");
        let (s, _) = engine::step(s, cast_vr, &reg);
        let s = pass_both(s, &reg); // Vengeful Rebel resolves -> Revolt ETB targets Beast
        let pick_beast = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(
                a,
                Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. }
                if selection.targets == [TargetChoice::Object(beast_bf)]
            ))
            .expect("ChooseTargets picking Beast");
        let (s, _) = engine::step(s, pick_beast, &reg);
        let s = pass_until_stack_empty(s, &reg);
        assert_eq!(script::power_of(&s, beast_bf), 1);

        let cast_sw = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(
                a,
                Action::CastSpell { object_id, targets, .. }
                if *object_id == sw_hand && targets.targets == vec![TargetChoice::Object(beast_bf)]
            ))
            .expect("Swat must now target the 4/4 shrunk to 1/1");
        let (s, _) = engine::step(s, cast_sw, &reg);
        let s = pass_until_stack_empty(s, &reg);
        assert!(!s.objects.get(beast_bf).is_some_and(|o| o.zone == Zone::Battlefield));
    }
}

/// A1.5ea `your_nth_draw::<2>` on Thopter Fabricator & Mantle of Tides:
/// Drawing three cards at once triggers each ability EXACTLY ONCE (not 0 times
/// and not twice), creating one 1/1 flying Thopter artifact creature token and
/// attaching Mantle of Tides to give +1/+2 via its printed static.
#[test]
fn second_draw_ordinal_triggers_handle_multi_draw() {
    let mut reg = CardRegistry::new();
    let fabricator = arcana_cards::dft::thopter_fabricator::register(&mut reg);
    let mantle = arcana_cards::eld::mantle_of_tides::register(&mut reg);
    let draw3 = register_draw_three(&mut reg);
    let bear = register_creature(&mut reg, "Bear", "{1}{G}", ColorSet::green(), TypeLine::CREATURE.into(), 2, 2);

    let mut s = setup_main_phase(0);
    let _fab_bf = put_card(&mut s, &reg, 0, Zone::Battlefield, fabricator);
    let mantle_bf = put_card(&mut s, &reg, 0, Zone::Battlefield, mantle);
    let bear_bf = put_card(&mut s, &reg, 0, Zone::Battlefield, bear);
    let d3_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), draw3);
    for _ in 0..4 {
        put_card(&mut s, &reg, 0, Zone::Library(0), bear);
    }
    add_mana(&mut s, 0, ManaColor::Blue, 1);

    let cast_d3 = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == d3_hand))
        .expect("cast Draw Three");
    let (s, _) = engine::step(s, cast_d3, &reg);
    let s = pass_both(s, &reg); // Draw Three resolves -> both triggers fire
    let first = Catchup::new(false).missing(&s).expect("asked for the order of the two");
    let (s, _) = engine::step(s, first, &reg); // Mantle asks for its target as it goes on
    assert!(s.pending_choice.is_some(), "Mantle of Tides should prompt for target creature");
    let pick_bear = legal_actions(&s, &reg)
        .into_iter()
        .find(|a| matches!(
            a,
            Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. }
            if selection.targets == [TargetChoice::Object(bear_bf)]
        ))
        .expect("ChooseTargets picking Bear for Mantle of Tides");
    let (s, _) = engine::step(s, pick_bear, &reg);
    let s = pass_until_stack_empty(s, &reg);

    // Exactly 1 Thopter token created, with Flying and Artifact+Creature types.
    let thopters: Vec<_> = s
        .objects
        .iter()
        .filter(|o| o.is_token && o.zone == Zone::Battlefield)
        .collect();
    assert_eq!(
        thopters.len(),
        1,
        "your_nth_draw::<2> must trigger Thopter Fabricator exactly once on a 3-card draw"
    );
    assert!(thopters[0].characteristics.types.is_artifact());
    assert!(thopters[0].characteristics.types.is_creature());
    assert!(thopters[0]
        .characteristics
        .keywords
        .contains(&KeywordAbility::Flying));

    // Mantle of Tides attached to Bear giving +1/+2 -> 3/4.
    assert_eq!(s.objects.get(mantle_bf).unwrap().attached_to, Some(bear_bf));
    assert_eq!(script::power_of(&s, bear_bf), 3);
    assert_eq!(script::toughness_of(&s, bear_bf), 4);
}

fn register_shrink(reg: &mut CardRegistry) -> CardId {
    let nm = reg.interner_mut().intern("Shrink -2/-2");
    let chars = Characteristics {
        name: nm,
        mana_cost: Some(ManaCost::parse("{B}").unwrap()),
        colors: ColorSet::black(),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    };
    reg.register(CardDefinition::new(nm, chars).with_spell_ability(SpellAbilityDef {
        text: "Target creature gets -2/-2 until end of turn.".into(),
        target_requirements: vec![TargetRequirement::target_creature()],
        modal: None,
        effect: |_, entry, _| {
            let Some(TargetChoice::Object(id)) = entry.targets.targets.first() else {
                return Vec::new();
            };
            vec![Effect::Pump {
                target: *id,
                power: -2,
                toughness: -2,
                duration: Duration::EndOfTurn,
                keywords: Vec::new(),
            }]
        },
    }))
}

/// Resolution-time P/T revalidation (CR 608.2b) for the adapter-unsupported
/// PREME cards: Valorous Stance, Escape Tunnel, and Moment of Valor.
/// 1. Valorous Stance Mode 1 (toughness >= 4) fizzles if target shrinks to 2/2 in response.
/// 2. Escape Tunnel Ability 1 (power <= 2) fizzles if target grows to 5/5 in response
///    (and remains blockable in combat).
/// 3. Moment of Valor Mode 1 (power >= 4) fizzles if target shrinks to 2/2 in response,
///    while Mode 0 untaps a tapped creature, gives +1/+0 and indestructible (surviving Murder).
#[test]
fn pt_changes_in_response_fizzle_valorous_stance_escape_tunnel_and_moment_of_valor() {
    let mut reg = CardRegistry::new();
    let stance = arcana_cards::trc::valorous_stance::register(&mut reg);
    let escape = arcana_cards::tmt::escape_tunnel::register(&mut reg);
    let valor = arcana_cards::woe::moment_of_valor::register(&mut reg);
    let growth = register_giant_growth(&mut reg);
    let shrink = register_shrink(&mut reg);
    let murder = register_murder(&mut reg);
    let bear = register_creature(&mut reg, "Bear", "{1}{G}", ColorSet::green(), TypeLine::CREATURE.into(), 2, 2);
    let beast = register_creature(&mut reg, "Beast", "{3}{G}", ColorSet::green(), TypeLine::CREATURE.into(), 4, 4);

    // 1) Valorous Stance Mode 1 (destroy toughness >= 4): target shrunk to 2/2 in response -> fizzles.
    {
        let mut s = setup_main_phase(0);
        let beast_bf = put_card(&mut s, &reg, 1, Zone::Battlefield, beast);
        let vs_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), stance);
        let sh_hand = put_card(&mut s, &reg, 1, Zone::Hand(1), shrink);
        add_mana(&mut s, 0, ManaColor::White, 2);
        add_mana(&mut s, 1, ManaColor::Black, 1);

        let cast_vs = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(
                a,
                Action::CastSpell { object_id, modes, targets, .. }
                if *object_id == vs_hand && modes.iter().any(|m| m.mode_indices == [1]) && targets.targets == vec![TargetChoice::Object(beast_bf)]
            ))
            .expect("cast Valorous Stance Mode 1 on 4/4 Beast");
        let (s, _) = engine::step(s, cast_vs, &reg);
        let (s, _) = engine::step(s, Action::PassPriority, &reg); // P0 passes to P1
        let cast_sh = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(
                a,
                Action::CastSpell { object_id, targets, .. }
                if *object_id == sh_hand && targets.targets == vec![TargetChoice::Object(beast_bf)]
            ))
            .expect("P1 casts Shrink -2/-2 in response");
        let (s, _) = engine::step(s, cast_sh, &reg);
        let s = pass_until_stack_empty(s, &reg);

        assert_eq!(
            s.objects.get(beast_bf).map(|o| o.zone),
            Some(Zone::Battlefield),
            "Valorous Stance Mode 1 must fizzle when target's toughness drops below 4 before resolution"
        );
        assert_eq!(script::toughness_of(&s, beast_bf), 2);
    }

    // 2) Escape Tunnel Ability 1 (power <= 2 can't be blocked): target pumped to 5/5 in response -> fizzles and stays blockable.
    {
        let mut s = setup_main_phase(0);
        let bear_bf = put_card(&mut s, &reg, 0, Zone::Battlefield, bear);
        s.objects.get_mut(bear_bf).unwrap().status.summoning_sick = false;
        let opp_bear = put_card(&mut s, &reg, 1, Zone::Battlefield, bear);
        s.objects.get_mut(opp_bear).unwrap().status.summoning_sick = false;
        let et_bf = put_card(&mut s, &reg, 0, Zone::Battlefield, escape);
        let gg_hand = put_card(&mut s, &reg, 1, Zone::Hand(1), growth);
        add_mana(&mut s, 1, ManaColor::Green, 1);

        let act_et = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(
                a,
                Action::ActivateAbility { source, ability_index: 1, targets, .. }
                if *source == et_bf && targets.targets == vec![TargetChoice::Object(bear_bf)]
            ))
            .expect("activate Escape Tunnel Ability 1 on 2/2 Bear");
        let (s, _) = engine::step(s, act_et, &reg);
        let (s, _) = engine::step(s, Action::PassPriority, &reg); // P0 passes to P1
        let cast_gg = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(
                a,
                Action::CastSpell { object_id, targets, .. }
                if *object_id == gg_hand && targets.targets == vec![TargetChoice::Object(bear_bf)]
            ))
            .expect("P1 casts Giant Growth on P0's 2/2 Bear in response");
        let (s, _) = engine::step(s, cast_gg, &reg);
        let mut s = pass_until_stack_empty(s, &reg);
        assert_eq!(script::power_of(&s, bear_bf), 5);

        // Advance to combat and confirm P1 can still legally block the 5/5 Bear.
        s = pass_both(s, &reg); // BeginCombat
        s = pass_both(s, &reg); // DeclareAttackers
        let declare_atk = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(a, Action::DeclareAttackers { attackers } if attackers.len() == 1 && attackers[0].attacker == bear_bf))
            .expect("declare 5/5 Bear attacker");
        let (mut s, _) = engine::step(s, declare_atk, &reg);
        s = pass_both(s, &reg); // DeclareBlockers
        assert!(
            legal_actions(&s, &reg).iter().any(|a| matches!(
                a,
                Action::DeclareBlockers { blockers }
                if blockers.len() == 1 && blockers[0].blocker == opp_bear && blockers[0].blocking == bear_bf
            )),
            "Escape Tunnel Ability 1 must fizzle when target's power rises above 2 before resolution, leaving it blockable"
        );
    }

    // 3) Moment of Valor Mode 1 (destroy power >= 4) fizzles on Shrink; Mode 0 untaps, +1/+0, indestructible.
    {
        let mut s = setup_main_phase(0);
        let beast_bf = put_card(&mut s, &reg, 1, Zone::Battlefield, beast);
        let mv_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), valor);
        let sh_hand = put_card(&mut s, &reg, 1, Zone::Hand(1), shrink);
        add_mana(&mut s, 0, ManaColor::White, 3);
        add_mana(&mut s, 1, ManaColor::Black, 1);

        let cast_mv = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(
                a,
                Action::CastSpell { object_id, modes, targets, .. }
                if *object_id == mv_hand && modes.iter().any(|m| m.mode_indices == [1]) && targets.targets == vec![TargetChoice::Object(beast_bf)]
            ))
            .expect("cast Moment of Valor Mode 1 on 4/4 Beast");
        let (s, _) = engine::step(s, cast_mv, &reg);
        let (s, _) = engine::step(s, Action::PassPriority, &reg);
        let cast_sh = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(
                a,
                Action::CastSpell { object_id, targets, .. }
                if *object_id == sh_hand && targets.targets == vec![TargetChoice::Object(beast_bf)]
            ))
            .expect("P1 casts Shrink in response");
        let (s, _) = engine::step(s, cast_sh, &reg);
        let s = pass_until_stack_empty(s, &reg);
        assert_eq!(
            s.objects.get(beast_bf).map(|o| o.zone),
            Some(Zone::Battlefield),
            "Moment of Valor Mode 1 must fizzle when target's power drops below 4 before resolution"
        );
    }
    {
        let mut s = setup_main_phase(0);
        let bear_bf = put_card(&mut s, &reg, 0, Zone::Battlefield, bear);
        s.objects.get_mut(bear_bf).unwrap().status.tapped = true;
        let mv_hand = put_card(&mut s, &reg, 0, Zone::Hand(0), valor);
        let m_hand = put_card(&mut s, &reg, 1, Zone::Hand(1), murder);
        add_mana(&mut s, 0, ManaColor::White, 3);
        add_mana(&mut s, 1, ManaColor::Black, 1);

        let cast_mv = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(
                a,
                Action::CastSpell { object_id, modes, targets, .. }
                if *object_id == mv_hand && modes.iter().any(|m| m.mode_indices == [0]) && targets.targets == vec![TargetChoice::Object(bear_bf)]
            ))
            .expect("cast Moment of Valor Mode 0 on tapped Bear");
        let (s, _) = engine::step(s, cast_mv, &reg);
        let s = pass_until_stack_empty(s, &reg);
        assert!(!s.objects.get(bear_bf).unwrap().status.tapped, "Mode 0 must untap target");
        assert_eq!(script::power_of(&s, bear_bf), 3, "Mode 0 must give +1/+0");
        assert_eq!(script::toughness_of(&s, bear_bf), 2);

        // Murder against the indestructible Bear must leave it on the battlefield.
        let (s, _) = engine::step(s, Action::PassPriority, &reg);
        let cast_m = legal_actions(&s, &reg)
            .into_iter()
            .find(|a| matches!(
                a,
                Action::CastSpell { object_id, targets, .. }
                if *object_id == m_hand && targets.targets == vec![TargetChoice::Object(bear_bf)]
            ))
            .expect("P1 casts Murder on indestructible Bear");
        let (s, _) = engine::step(s, cast_m, &reg);
        let s = pass_until_stack_empty(s, &reg);
        assert_eq!(
            s.objects.get(bear_bf).map(|o| o.zone),
            Some(Zone::Battlefield),
            "Moment of Valor Mode 0 indestructible must save Bear from Murder"
        );
    }
}
