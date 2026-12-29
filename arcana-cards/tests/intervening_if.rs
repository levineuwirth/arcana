// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! CR 603.4: a triggered ability with an intervening "if" clause is checked as
//! it triggers and again as it resolves (A1.5ea), and what only looks like
//! such a clause is checked once.

use arcana_core::actions::{Action, AdditionalCostPayment, ChoiceResponse};
use arcana_core::conditions;
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::combat::{AttackerDeclaration, BlockerDeclaration, DefendingEntity};
use arcana_core::engine;
use arcana_core::events::{DamageTarget, MoveCause};
use arcana_core::layers::Duration;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::stack::{StackEntry, StackEntryKind};
use arcana_core::state::GameState;
use arcana_core::targets::ControllerConstraint;
use arcana_core::triggers::{
    DelayedTrigger, PendingTrigger, TriggerCondition, TriggerFrequency, TriggerMode,
    TriggeredAbilityDef, GRANTED_TRIGGER_ID_BASE,
};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ColorSet, CounterKind, ManaColor, PlayerId, PtValue, TypeLine};
use arcana_core::zones::Zone;

const INSTANT: &str = "Test Instant";
const DRAW: [&str; 4] = ["Draw One", "Draw Two", "Draw Three", "Draw Four"];
const GAIN: &str = "Gain Five";
const PING: &str = "Your First Permanent Deals Three";
const SCORCH: [&str; 2] = ["Scorch Two", "Scorch Three"];
const RED: &str = "Test Red Instant";
const GRANT: &str = "Grant The Ability";
const CREATURE: &str = "Test Creature";
const PRINTED: &str = "Printed Ability";
const MODAL: &str = "Modal Ability";
const ONCE: &str = "Trigger-Time Ability";

fn draws(entry: &StackEntry, count: u32) -> Vec<Effect> {
    vec![Effect::DrawCards { player: entry.controller, count }]
}

fn draw_one(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::DrawCards { player: trig.controller, count: 1 }]
}

fn nothing_triggered(_: &GameState, _: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> { Vec::new() }

fn twenty_five_life(s: &GameState, _: ObjectId, you: PlayerId, _: &CardRegistry) -> bool {
    conditions::life_at_least(s, you, 25)
}

/// "Whenever you gain life, if you have 25 or more life, draw a card."
fn ability(id: u32) -> TriggeredAbilityDef {
    TriggeredAbilityDef {
        id,
        trigger_condition: TriggerCondition::LifeGained { player: ControllerConstraint::You },
        intervening_if: Some(twenty_five_life),
        effect: draw_one,
        trigger_zones: vec![Zone::Battlefield],
        frequency: TriggerFrequency::EachTime,
        target_requirements: Vec::new(),
    }
}

fn grant(s: &GameState, _: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
    s.objects.objects_in_zone(Zone::Battlefield).map(|o| Effect::GrantTriggeredAbility {
        target: o.id, ability: Box::new(ability(GRANTED_TRIGGER_ID_BASE + 1)), duration: Duration::EndOfTurn,
    }).collect()
}

/// Damage to each creature, from nothing in particular.
fn scorch(s: &GameState, amount: u32) -> Vec<Effect> {
    s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_creature())
        .map(|o| Effect::DealDamage { source: NULL_OBJECT_ID, target: DamageTarget::Object(o.id), amount })
        .collect()
}

fn registry() -> CardRegistry {
    let mut reg = CardRegistry::new();
    for register in [
        arcana_cards::afc::desert::register,
        arcana_cards::akh::supply_caravan::register,
        arcana_cards::bbd::aurora_champion::register,
        arcana_cards::bbd::bull_rush_bruiser::register,
        arcana_cards::bbd::genesis_chamber::register,
        arcana_cards::bbd::sickle_dancer::register,
        arcana_cards::bfz::dominator_drone::register,
        arcana_cards::c15::kor_sanctifiers::register,
        arcana_cards::c18::blinkmoth_urn::register,
        arcana_cards::chk::gutwrencher_oni::register,
        arcana_cards::clb::scouting_hawk::register,
        arcana_cards::clb::vrock::register,
        arcana_cards::clu::colossal_majesty::register,
        arcana_cards::clu::thunder_drake::register,
        arcana_cards::clu::turret_ogre::register,
        arcana_cards::ddf::kor_aeronaut::register,
        arcana_cards::ddp::heartstabber_mosquito::register,
        arcana_cards::dft::ticket_tortoise::register,
        arcana_cards::dmu::battlewing_mystic::register,
        arcana_cards::dmu::bog_badger::register,
        arcana_cards::dmu::cleaving_skyrider::register,
        arcana_cards::dmu::elvish_hydromancer::register,
        arcana_cards::dmu::juniper_order_rootweaver::register,
        arcana_cards::dmu::phyrexian_warhorse::register,
        arcana_cards::dom::excavation_elephant::register,
        arcana_cards::dom::ghitu_chronicler::register,
        arcana_cards::dom::keldon_overseer::register,
        arcana_cards::dom::sergeant_at_arms::register,
        arcana_cards::dst::nim_abomination::register,
        arcana_cards::dtk::sabertooth_outrider::register,
        arcana_cards::ecc::oft_nabbed_goat::register,
        arcana_cards::eld::wildwood_tracker::register,
        arcana_cards::eoc::sprouting_goblin::register,
        arcana_cards::fdn::erudite_wizard::register,
        arcana_cards::fra::edgar_moonlit_sovereign::register,
        arcana_cards::gn2::consul_s_lieutenant::register,
        arcana_cards::grn::runaway_steam_kin::register,
        arcana_cards::inr::apothecary_geist::register,
        arcana_cards::inv::tolarian_emissary::register,
        arcana_cards::lcc::zacama_primal_calamity::register,
        arcana_cards::lcc::zegana_utopian_speaker::register,
        arcana_cards::lci::geological_appraiser::register,
        arcana_cards::lea::plains::register,
        arcana_cards::m20::agent_of_treachery::register,
        arcana_cards::m21::griffin_aerie::register,
        arcana_cards::mid::celestus_sanctifier::register,
        arcana_cards::mid::dawnhart_wardens::register,
        arcana_cards::mid::duelcraft_trainer::register,
        arcana_cards::mid::sigardian_savior::register,
        arcana_cards::mkc::keeper_of_the_accord::register,
        arcana_cards::ogw::linvala_the_preserver::register,
        arcana_cards::ori::scab_clan_berserker::register,
        arcana_cards::otc::sand_scout::register,
        arcana_cards::otj::annie_flash_the_veteran::register,
        arcana_cards::pca::farsight_mask::register,
        arcana_cards::rix::fathom_fleet_boarder::register,
        arcana_cards::s2xm::vengevine::register,
        arcana_cards::soc::claim_jumper::register,
        arcana_cards::soc::monologue_tax::register,
        arcana_cards::sok::burning_eye_zubera::register,
        arcana_cards::sok::rushing_tide_zubera::register,
        arcana_cards::spm::lady_octopus_inspired_inventor::register,
        arcana_cards::stx::promising_duskmage::register,
        arcana_cards::tmc::krang_the_all_powerful::register,
        arcana_cards::tpr::kezzerdrix::register,
        arcana_cards::tsb::whirling_dervish::register,
        arcana_cards::tsr::deadly_grub::register,
        arcana_cards::tsr::dunerider_outlaw::register,
        arcana_cards::who::davros_dalek_creator::register,
        arcana_cards::zen::tempest_owl::register,
        arcana_cards::znc::sygg_river_cutthroat::register,
        arcana_cards::znr::expedition_diviner::register,
    ] {
        register(&mut reg);
    }
    type Resolve = fn(&GameState, &StackEntry, &CardRegistry) -> Vec<Effect>;
    let spells: [(&str, Resolve); 11] = [
        (INSTANT, |_, _, _| Vec::new()),
        (DRAW[0], |_, e, _| draws(e, 1)),
        (DRAW[1], |_, e, _| draws(e, 2)),
        (DRAW[2], |_, e, _| draws(e, 3)),
        (DRAW[3], |_, e, _| draws(e, 4)),
        (GAIN, |_, e, _| vec![Effect::GainLife { player: e.controller, amount: 5 }]),
        (GRANT, grant),
        (PING, |s, e, _| {
            let source = s.objects.objects_in_zone(Zone::Battlefield)
                .find(|o| o.controller == e.controller).expect("a source").id;
            let target = DamageTarget::Player(1 - e.controller);
            vec![Effect::DealDamage { source, target, amount: 3 }]
        }),
        (SCORCH[0], |s, _, _| scorch(s, 2)),
        (SCORCH[1], |s, _, _| scorch(s, 3)),
        (RED, |_, _, _| Vec::new()),
    ];
    for (name, effect) in spells {
        let name_sym = reg.interner_mut().intern(name);
        reg.register(CardDefinition::new(name_sym, Characteristics {
            name: name_sym,
            mana_cost: Some(ManaCost::parse("{0}").unwrap()),
            colors: if name == RED { ColorSet::red() } else { ColorSet::new() },
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        }).with_spell_ability(SpellAbilityDef {
            text: name.into(), target_requirements: Vec::new(), modal: None, effect,
        }));
    }
    for name in [CREATURE, PRINTED, MODAL, ONCE] {
        let name_sym = reg.interner_mut().intern(name);
        let card = CardDefinition::new(name_sym, Characteristics {
            name: name_sym,
            mana_cost: Some(ManaCost::parse("{0}").unwrap()),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            ..Default::default()
        });
        let mode = |description: &str| TriggerMode {
            description: description.into(), target_requirements: Vec::new(), effect: draw_one,
        };
        reg.register(match name {
            PRINTED => card.with_triggered_ability(ability(1)),
            ONCE => card.with_triggered_ability(ability(1)).with_trigger_time_condition(1),
            MODAL => card
                .with_triggered_ability(TriggeredAbilityDef { effect: nothing_triggered, ..ability(1) })
                .with_trigger_modes(1, vec![mode("one"), mode("other")]),
            _ => card,
        });
    }
    reg
}

fn put(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let card = reg.card_id_by_name(name).expect("a registered card");
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

/// Player 0's main phase, libraries stocked.
fn table(reg: &CardRegistry) -> GameState {
    let mut s = GameState::new(2, 7);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    for p in [0, 1] { for _ in 0..10 { put(&mut s, reg, p, Zone::Library(p), CREATURE); } }
    s.priority.give_to(0);
    s
}

/// `name` enters the battlefield under `p`'s control.
fn enters(s: &mut GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> ObjectId {
    let id = put(s, reg, p, Zone::Hand(p), name);
    s.move_object_to_zone(id, Zone::Battlefield, MoveCause::SpellResolution).expect("it enters")
}

fn dies(s: &mut GameState, id: ObjectId) {
    let owner = s.objects.get(id).expect("on the battlefield").owner;
    s.move_object_to_zone(id, Zone::Graveyard(owner), MoveCause::StateBasedAction);
}

/// `p` casts `name`, which is now on the stack.
fn announce(mut s: GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> GameState {
    s.priority.give_to(p);
    let id = put(&mut s, reg, p, Zone::Hand(p), name);
    let action = legal_actions(&s, reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id))
        .unwrap_or_else(|| panic!("{name} is castable"));
    engine::step(s, action, reg).0
}

/// `p` casts `name`, and the stack empties.
fn cast(s: GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> GameState {
    resolve_all(announce(s, reg, p, name), reg)
}

fn resolve_all(s: GameState, reg: &CardRegistry) -> GameState {
    pass_until(s, reg, |s| s.stack_is_empty() && s.pending_choice.is_none())
}

fn ability_waits(s: &GameState) -> bool {
    s.pending_choice.is_none()
        && s.stack.iter().any(|e| matches!(e.kind, StackEntryKind::TriggeredAbility { .. }))
}

/// Pass until a triggered ability is on the stack.
fn until_triggered(s: GameState, reg: &CardRegistry) -> GameState { pass_until(s, reg, ability_waits) }

/// Pass, or take the first action where there is no passing, until `stop`.
fn pass_until(mut s: GameState, reg: &CardRegistry, stop: impl Fn(&GameState) -> bool) -> GameState {
    for _ in 0..200 {
        if stop(&s) { return s; }
        let acts = legal_actions(&s, reg);
        let act = acts.iter().find(|a| a.is_pass())
            .or_else(|| acts.first()).expect("an action").clone();
        (s, _) = engine::step(s, act, reg);
    }
    panic!("never reached");
}

fn hand(s: &GameState, p: PlayerId) -> u32 { script::hand_size(s, p) }

/// However an ability with an intervening "if" comes to be, it does nothing
/// when the condition has stopped being true by the time it resolves.
#[test]
fn every_kind_of_ability_checks_its_condition_again() {
    for kind in [PRINTED, MODAL, GRANT, "delayed", ONCE] {
        for still_true in [true, false] {
            let reg = registry();
            let mut s = table(&reg);
            let source = enters(&mut s, &reg, 0, if reg.card_id_by_name(kind).is_some() && kind != GRANT { kind } else { CREATURE });
            if kind == GRANT { s = cast(s, &reg, 0, GRANT); }
            if kind == "delayed" {
                s.delayed_triggers.push(DelayedTrigger {
                    intervening_if: Some(twenty_five_life),
                    ..DelayedTrigger::one_shot(source, 0,
                        TriggerCondition::LifeGained { player: ControllerConstraint::You }, draw_one)
                });
            }
            let mut s = until_triggered(announce(s, &reg, 0, GAIN), &reg);
            assert_eq!(s.player(0).life, 25, "{kind}");
            let before = hand(&s, 0);
            if !still_true { s.player_mut(0).life = 24; }
            let s = resolve_all(s, &reg);
            let drawn = u32::from(still_true || kind == ONCE);
            assert_eq!(hand(&s, 0) - before, drawn, "{kind}, still true: {still_true}");
        }
    }
}

/// Edgar, Moonlit Sovereign: "At the beginning of your end step, if you didn't
/// cast a spell this turn, …". An instant cast in response undoes it.
#[test]
fn a_spell_cast_in_response_stops_edgar() {
    for (respond, counters) in [(false, 2), (true, 0)] {
        let reg = registry();
        let mut s = table(&reg);
        let edgar = put(&mut s, &reg, 0, Zone::Battlefield, "Edgar, Moonlit Sovereign");
        let mut s = until_triggered(s, &reg);
        assert_eq!(s.turn.step, Step::End);
        if respond { s = announce(s, &reg, 0, INSTANT); }
        let s = resolve_all(s, &reg);
        let on_it: u32 = s.objects.get(edgar).unwrap().count_counters(CounterKind::PlusOnePlusOne);
        assert_eq!(on_it, counters, "responded: {respond}");
    }
}

fn counters(s: &GameState, id: ObjectId) -> u32 {
    s.objects.get(id).unwrap().count_counters(CounterKind::PlusOnePlusOne)
}

/// "Whenever you draw your second card each turn" is about one draw, whether
/// the cards come one at a time or together.
#[test]
fn the_second_draw_triggers_once() {
    for spells in [&[0, 0][..], &[1], &[2], &[3], &[0, 1], &[0, 3], &[1, 1]] {
        let reg = registry();
        let mut s = table(&reg);
        let wizard = put(&mut s, &reg, 0, Zone::Battlefield, "Erudite Wizard");
        let krang = put(&mut s, &reg, 1, Zone::Battlefield, "Krang, the All-Powerful");
        for &n in spells { s = cast(s, &reg, 0, DRAW[n]); }
        assert_eq!(counters(&s, wizard), 1, "{spells:?}");
        assert_eq!(counters(&s, krang), 1, "any player's second card, {spells:?}");
    }
    let reg = registry();
    let mut s = table(&reg);
    let wizard = put(&mut s, &reg, 0, Zone::Battlefield, "Erudite Wizard");
    let s = cast(s, &reg, 0, DRAW[0]);
    let s = cast(s, &reg, 1, DRAW[2]);
    assert_eq!(counters(&s, wizard), 0, "one card, and the opponent's are not yours");
}

/// Lady Octopus: "your first or second card each turn", each for itself.
#[test]
fn the_first_and_second_draws_both_trigger() {
    for (n, expected) in [(0, 1), (1, 2), (3, 2)] {
        let mut reg = registry();
        let kind = CounterKind::Named(reg.interner_mut().intern("ingenuity"));
        let mut s = table(&reg);
        let lady = put(&mut s, &reg, 0, Zone::Battlefield, "Lady Octopus, Inspired Inventor");
        let s = cast(s, &reg, 0, DRAW[n]);
        assert_eq!(s.objects.get(lady).unwrap().count_counters(kind), expected, "{} cards", n + 1);
    }
}

/// "Whenever you cast your second spell each turn": a third spell in response
/// changes nothing, and triggers nothing.
#[test]
fn a_third_spell_in_response_leaves_the_second_alone() {
    let reg = registry();
    let mut s = table(&reg);
    let drake = put(&mut s, &reg, 0, Zone::Battlefield, "Thunder Drake");
    let s = cast(s, &reg, 0, INSTANT);
    let s = cast(s, &reg, 1, INSTANT);
    assert_eq!(counters(&s, drake), 0);
    let s = announce(s, &reg, 0, INSTANT);
    assert!(ability_waits(&s));
    let s = resolve_all(announce(s, &reg, 0, INSTANT), &reg);
    assert_eq!(counters(&s, drake), 1);
}

/// Monologue Tax watches an opponent's second spell, not yours.
#[test]
fn an_opponents_second_spell_is_theirs_alone() {
    let reg = registry();
    let mut s = table(&reg);
    put(&mut s, &reg, 0, Zone::Battlefield, "Monologue Tax");
    let mut made = Vec::new();
    for p in [0, 1, 0, 1, 1] {
        s = cast(s, &reg, p, INSTANT);
        made.push(s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token).count());
    }
    assert_eq!(made, [0, 0, 0, 1, 1]);
}

/// Vengevine counts creature spells, as they were cast.
#[test]
fn vengevine_returns_on_the_second_creature_spell() {
    for (spells, returns) in [
        (&[CREATURE, CREATURE][..], true),
        (&[CREATURE, INSTANT, CREATURE], true),
        (&[CREATURE, INSTANT], false),
        (&[INSTANT, CREATURE], false),
    ] {
        let reg = registry();
        let mut s = table(&reg);
        put(&mut s, &reg, 0, Zone::Graveyard(0), "Vengevine");
        for name in spells { s = cast(s, &reg, 0, name); }
        let card = reg.card_id_by_name("Vengevine").unwrap();
        let back = s.objects.objects_in_zone(Zone::Battlefield).any(|o| o.card_id == card);
        assert_eq!(back, returns, "{spells:?}");
    }
}

/// "If you control another Spirit": with the source gone, the other one is
/// still another; with the other gone, the source is not.
#[test]
fn another_does_not_count_the_source() {
    for (source_dies, other_dies, gained) in
        [(false, false, 3), (true, false, 3), (false, true, 0), (true, true, 0)]
    {
        let reg = registry();
        let mut s = table(&reg);
        let other = put(&mut s, &reg, 0, Zone::Battlefield, "Apothecary Geist");
        let source = enters(&mut s, &reg, 0, "Apothecary Geist");
        let mut s = until_triggered(announce(s, &reg, 1, INSTANT), &reg);
        if source_dies { dies(&mut s, source); }
        if other_dies { dies(&mut s, other); }
        let s = resolve_all(s, &reg);
        assert_eq!(s.player(0).life, 20 + gained, "source dies: {source_dies}, other dies: {other_dies}");
    }
}

/// Dominator Drone asks for another colorless creature, so it is not enough
/// alone, and neither is a colored one.
#[test]
fn a_lone_dominator_drone_drains_nobody() {
    for (other, life) in [(None, 20), (Some("Thunder Drake"), 20), (Some(CREATURE), 18)] {
        let reg = registry();
        let mut s = table(&reg);
        if let Some(other) = other { put(&mut s, &reg, 0, Zone::Battlefield, other); }
        enters(&mut s, &reg, 0, "Dominator Drone");
        let s = cast(s, &reg, 0, INSTANT);
        assert_eq!(s.player(1).life, life, "{other:?}");
    }
}

/// "When this dies, if it had a -1/-1 counter on it": the counters it died
/// with, read as it triggers and as it resolves.
#[test]
fn a_dead_source_is_asked_about_the_counters_it_had() {
    for (name, kind) in [("Oft-Nabbed Goat", CounterKind::MinusOneMinusOne), ("Deadly Grub", CounterKind::Time),
        ("Promising Duskmage", CounterKind::PlusOnePlusOne)] {
        for with in [true, false] {
            let reg = registry();
            let mut s = table(&reg);
            let id = put(&mut s, &reg, 0, Zone::Battlefield, name);
            if with { s.objects.get_mut(id).unwrap().add_counters(kind.clone(), 1); }
            s = announce(s, &reg, 1, INSTANT);
            dies(&mut s, id);
            let before = hand(&s, 0);
            let s = resolve_all(s, &reg);
            let tokens = s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token).count();
            match name {
                "Deadly Grub" => assert_eq!(tokens, usize::from(!with), "{name}, with: {with}"),
                _ => assert_eq!(hand(&s, 0) > before || s.player(1).life < 20, with, "{name}, with: {with}"),
            }
        }
    }
}

/// Nim Abomination: "if this creature is untapped" of a creature that left
/// untapped, or was tapped in response.
#[test]
fn an_untapped_source_is_read_as_it_left() {
    for (what, lost) in [("stays", 3), ("is tapped", 0), ("leaves untapped", 3), ("leaves tapped", 0)] {
        let reg = registry();
        let mut s = table(&reg);
        let nim = put(&mut s, &reg, 0, Zone::Battlefield, "Nim Abomination");
        let mut s = until_triggered(s, &reg);
        if what.ends_with(" tapped") { s.objects.get_mut(nim).unwrap().status.tapped = true; }
        if what.starts_with("leaves") { dies(&mut s, nim); }
        let s = resolve_all(s, &reg);
        assert_eq!(s.player(0).life, 20 - lost, "it {what}");
    }
}

/// Every mark names a triggered ability of its card that has a condition.
#[test]
fn each_trigger_time_mark_names_a_condition() {
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    let mut marks = 0;
    for (_, def) in reg.iter() {
        for id in &def.trigger_time_conditions {
            marks += 1;
            assert!(def.triggered_abilities.iter().any(|t| t.id == *id && t.intervening_if.is_some()),
                "{:?}: {id}", reg.interner().resolve(def.name));
        }
    }
    assert!(marks >= 18, "{marks}");
}

/// Expedition Diviner has its dies-trigger "as long as you control another
/// Wizard": looked at as it dies, and not after.
#[test]
fn an_ability_had_as_it_died_stays() {
    for (wizard, drawn) in [(true, 1), (false, 0)] {
        let reg = registry();
        let mut s = table(&reg);
        let other = put(&mut s, &reg, 0, Zone::Battlefield, if wizard { "Erudite Wizard" } else { CREATURE });
        let diviner = put(&mut s, &reg, 0, Zone::Battlefield, "Expedition Diviner");
        s = announce(s, &reg, 1, INSTANT);
        dies(&mut s, diviner);
        let before = hand(&s, 0);
        if wizard { s = until_triggered(s, &reg); }
        dies(&mut s, other);
        let s = resolve_all(s, &reg);
        assert_eq!(hand(&s, 0) - before, drawn, "another Wizard: {wizard}");
    }
}

/// Gutwrencher Oni: "discard a card if you don't control an Ogre" has no
/// intervening "if". It triggers with an Ogre out and looks as it resolves.
#[test]
fn an_if_at_the_end_is_checked_on_resolution_only() {
    for ogre_leaves in [false, true] {
        let reg = registry();
        let mut s = table(&reg);
        let oni = put(&mut s, &reg, 1, Zone::Battlefield, "Gutwrencher Oni");
        put(&mut s, &reg, 1, Zone::Hand(1), CREATURE);
        let is_ogre = script::subtype_filter(&reg, "Ogre").matches(s.objects.get(oni).unwrap(), &s, 1);
        assert!(!is_ogre, "a Demon Spirit");
        let ogre = put(&mut s, &reg, 1, Zone::Battlefield, "Turret Ogre");
        let mut s = until_triggered(s, &reg);
        assert_eq!((s.turn.active_player, s.turn.step), (1, Step::Upkeep));
        if ogre_leaves { dies(&mut s, ogre); }
        let s = resolve_all(s, &reg);
        assert_eq!(hand(&s, 1), u32::from(!ogre_leaves));
    }
}

/// Colossal Majesty: "if you control a creature with power 4 or greater".
#[test]
fn the_creature_must_still_be_there() {
    for (leaves, drawn) in [(false, 1), (true, 0)] {
        let reg = registry();
        let mut s = table(&reg);
        put(&mut s, &reg, 1, Zone::Battlefield, "Colossal Majesty");
        let big = put(&mut s, &reg, 1, Zone::Battlefield, "Edgar, Moonlit Sovereign");
        let mut s = until_triggered(s, &reg);
        assert_eq!((s.turn.active_player, s.turn.step), (1, Step::Upkeep));
        if leaves { dies(&mut s, big); }
        let before = hand(&s, 1);
        let s = resolve_all(s, &reg);
        assert_eq!(hand(&s, 1) - before, drawn, "leaves: {leaves}");
    }
}

// --- Conditions about the board: true or not as the ability triggers, and
// --- undone or not before it resolves.

/// What the ability's controller and board come to, so that "it did something"
/// is one number that moved.
type Read = fn(&GameState, ObjectId) -> i32;
type Arrange = fn(&mut GameState, &CardRegistry, ObjectId);

/// How the ability comes to trigger.
#[derive(Clone, Copy, Debug)]
enum When { Attacks, Enters, Goes(Step, PlayerId) }

struct Case {
    card: &'static str,
    /// Who controls it.
    p: PlayerId,
    when: When,
    met: Arrange,
    unmet: Arrange,
    undo: Arrange,
    read: Read,
    change: i32,
}

fn tokens(s: &GameState, _: ObjectId) -> i32 {
    s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token).count() as i32
}
fn power(s: &GameState, id: ObjectId) -> i32 { script::power_of(s, id) }
fn life(s: &GameState, id: ObjectId) -> i32 { s.player(s.object_or_lki(id).unwrap().controller).life }
fn cards(s: &GameState, id: ObjectId) -> i32 { hand(s, s.object_or_lki(id).unwrap().controller) as i32 }
fn with_keyword(s: &GameState, keyword: KeywordAbility) -> i32 {
    let filter = arcana_core::targets::ObjectFilter::creature().with_keyword(keyword);
    script::count_matching(s, &filter, 0) as i32
}
fn first_strikers(s: &GameState, _: ObjectId) -> i32 { with_keyword(s, KeywordAbility::FirstStrike) }
fn double_strikers(s: &GameState, _: ObjectId) -> i32 { with_keyword(s, KeywordAbility::DoubleStrike) }
fn tapped_creatures(s: &GameState, _: ObjectId) -> i32 {
    s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_creature() && o.is_tapped()).count() as i32
}
fn count_named(s: &GameState, reg: &CardRegistry, name: &str) -> usize {
    let card = reg.card_id_by_name(name).unwrap();
    s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.card_id == card).count()
}
fn lands(s: &GameState, id: ObjectId) -> i32 {
    let p = s.object_or_lki(id).unwrap().controller;
    s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_land() && o.controller == p).count() as i32
}

fn nothing(_: &mut GameState, _: &CardRegistry, _: ObjectId) {}
fn puts(s: &mut GameState, reg: &CardRegistry, p: PlayerId, names: &[&str]) {
    for name in names { put(s, reg, p, Zone::Battlefield, name); }
}
/// Everything but the source dies.
fn others_die(s: &mut GameState, _: &CardRegistry, source: ObjectId) {
    let ids: Vec<_> = s.objects.objects_in_zone(Zone::Battlefield).map(|o| o.id).filter(|&id| id != source).collect();
    for id in ids { dies(s, id); }
}
fn their_land(s: &mut GameState, reg: &CardRegistry, _: ObjectId) { puts(s, reg, 1, &["Plains"]) }
fn a_land_each(s: &mut GameState, reg: &CardRegistry, _: ObjectId) {
    for p in [0, 1] { puts(s, reg, p, &["Plains"]); }
}
fn my_land(s: &mut GameState, reg: &CardRegistry, _: ObjectId) { puts(s, reg, 0, &["Plains"]) }
fn my_warrior(s: &mut GameState, reg: &CardRegistry, _: ObjectId) { puts(s, reg, 0, &["Wildwood Tracker"]) }
fn their_warrior(s: &mut GameState, reg: &CardRegistry, _: ObjectId) { puts(s, reg, 1, &["Wildwood Tracker"]) }
fn mixed_powers(s: &mut GameState, reg: &CardRegistry, _: ObjectId) {
    puts(s, reg, 0, &[CREATURE, "Edgar, Moonlit Sovereign"]);
}
fn alike_powers(s: &mut GameState, reg: &CardRegistry, _: ObjectId) { puts(s, reg, 0, &[CREATURE, CREATURE]) }
fn taken(s: &mut GameState, reg: &CardRegistry, n: usize) {
    for _ in 0..n {
        let id = put(s, reg, 1, Zone::Battlefield, "Plains");
        s.objects.get_mut(id).unwrap().controller = 0;
    }
}

const TURN_END: When = When::Goes(Step::End, 0);
const NEXT_UPKEEP: When = When::Goes(Step::Upkeep, 1);
const COMBAT: When = When::Goes(Step::BeginCombat, 0);

const CASES: [Case; 19] = [
    Case { card: "Agent of Treachery", p: 0, when: TURN_END, met: |s, r, _| taken(s, r, 3),
        unmet: |s, r, _| { taken(s, r, 2); puts(s, r, 0, &["Plains"]); puts(s, r, 1, &["Plains"]) },
        undo: others_die, read: cards, change: 3 },
    // What it does is in the next test.
    Case { card: "Aurora Champion", p: 0, when: When::Attacks, met: my_warrior, unmet: their_warrior,
        undo: others_die, read: |_, _| 0, change: 0 },
    Case { card: "Bull-Rush Bruiser", p: 0, when: When::Attacks, met: my_warrior, unmet: their_warrior,
        undo: others_die, read: first_strikers, change: 1 },
    Case { card: "Sickle Dancer", p: 0, when: When::Attacks, met: my_warrior, unmet: their_warrior,
        undo: others_die, read: power, change: 1 },
    Case { card: "Wildwood Tracker", p: 0, when: When::Attacks,
        met: |s, r, _| puts(s, r, 0, &[CREATURE]), unmet: |s, r, _| puts(s, r, 0, &["Sickle Dancer"]),
        undo: others_die, read: power, change: 1 },
    Case { card: "Sabertooth Outrider", p: 0, when: When::Attacks,
        met: |s, r, _| puts(s, r, 0, &["Edgar, Moonlit Sovereign"]), unmet: alike_powers,
        undo: others_die, read: first_strikers, change: 1 },
    Case { card: "Dawnhart Wardens", p: 0, when: COMBAT, met: mixed_powers, unmet: alike_powers,
        undo: others_die, read: power, change: 1 },
    Case { card: "Duelcraft Trainer", p: 0, when: COMBAT, met: mixed_powers, unmet: alike_powers,
        undo: others_die, read: double_strikers, change: 1 },
    Case { card: "Kezzerdrix", p: 1, when: NEXT_UPKEEP, met: |s, r, _| puts(s, r, 0, &["Plains"]),
        unmet: |s, r, _| puts(s, r, 0, &[CREATURE]), undo: |s, r, _| puts(s, r, 0, &[CREATURE]),
        read: life, change: -4 },
    // Its other ability asks about lands, and each player has one.
    Case { card: "Keeper of the Accord", p: 1, when: TURN_END,
        met: |s, r, id| { a_land_each(s, r, id); puts(s, r, 0, &[CREATURE, CREATURE]) },
        unmet: |s, r, id| { a_land_each(s, r, id); puts(s, r, 0, &[CREATURE]) },
        undo: |s, r, _| puts(s, r, 1, &[CREATURE]), read: tokens, change: 1 },
    Case { card: "Keeper of the Accord", p: 1, when: TURN_END, met: my_land, unmet: a_land_each,
        undo: their_land, read: lands, change: 1 },
    Case { card: "Linvala, the Preserver", p: 0, when: When::Enters, met: |s, _, _| s.player_mut(1).life = 21,
        unmet: nothing, undo: |s, _, _| s.player_mut(1).life = 20, read: life, change: 5 },
    Case { card: "Linvala, the Preserver", p: 0, when: When::Enters,
        met: |s, r, _| puts(s, r, 1, &[CREATURE, CREATURE]), unmet: |s, r, _| puts(s, r, 1, &[CREATURE]),
        undo: |s, r, _| puts(s, r, 0, &[CREATURE]), read: tokens, change: 1 },
    Case { card: "Sand Scout", p: 0, when: When::Enters, met: their_land, unmet: a_land_each, undo: my_land,
        read: lands, change: 1 },
    Case { card: "Scouting Hawk", p: 0, when: When::Enters, met: their_land, unmet: a_land_each, undo: my_land,
        read: lands, change: 1 },
    Case { card: "Claim Jumper", p: 0, when: When::Enters, met: their_land, unmet: a_land_each, undo: my_land,
        read: lands, change: 1 },
    Case { card: "Ticket Tortoise", p: 0, when: When::Enters, met: their_land, unmet: a_land_each, undo: my_land,
        read: tokens, change: 1 },
    Case { card: "Zegana, Utopian Speaker", p: 0, when: When::Enters,
        met: |s, r, _| { let id = put(s, r, 0, Zone::Battlefield, CREATURE); s.objects.get_mut(id).unwrap().add_counters(CounterKind::PlusOnePlusOne, 1) },
        unmet: |s, r, _| puts(s, r, 0, &[CREATURE]), undo: others_die, read: cards, change: 1 },
    Case { card: "Supply Caravan", p: 0, when: When::Enters,
        met: |s, r, _| { let id = put(s, r, 0, Zone::Battlefield, CREATURE); s.objects.get_mut(id).unwrap().status.tapped = true },
        unmet: |s, r, _| puts(s, r, 0, &[CREATURE]), undo: others_die, read: tokens, change: 1 },
];

/// Take the action `want` describes, passing until there is one.
fn act(mut s: GameState, reg: &CardRegistry, want: impl Fn(&Action) -> bool) -> GameState {
    for _ in 0..40 {
        let acts = legal_actions(&s, reg);
        if let Some(a) = acts.iter().find(|a| want(a)) { return engine::step(s, a.clone(), reg).0; }
        let pass = acts.iter().find(|a| a.is_pass()).unwrap_or_else(|| panic!("no pass in {acts:?}"));
        s = engine::step(s, pass.clone(), reg).0;
    }
    panic!("never offered");
}

/// Player 0 attacks with exactly `with`.
fn attack(s: GameState, reg: &CardRegistry, with: &[ObjectId]) -> GameState {
    act(s, reg, |a| matches!(a, Action::DeclareAttackers { attackers } if attackers.len() == with.len()
        && with.iter().all(|&w| attackers.contains(&AttackerDeclaration { attacker: w, defending: DefendingEntity::Player(1) }))))
}

/// Resolve everything, saying yes to each "you may" and taking the most that a
/// search or an "up to" allows.
fn accept_all(s: GameState, reg: &CardRegistry) -> GameState { decide_until(s, reg, true, |s| s.stack_is_empty()) }

/// Go on until `stop` with nothing left to choose, answering each "you may".
fn decide_until(mut s: GameState, reg: &CardRegistry, yes: bool, stop: impl Fn(&GameState) -> bool) -> GameState {
    for _ in 0..60 {
        if s.pending_choice.is_none() && stop(&s) { return s; }
        let acts = legal_actions(&s, reg);
        let act = acts.iter()
            .find(|a| matches!(a, Action::SubmitResolutionChoice { response: ChoiceResponse::YesNo { answer }, .. } if *answer == yes))
            .or_else(|| acts.iter().find(|a| a.is_pass()))
            // The longest answer names the most cards.
            .or_else(|| acts.iter().max_by_key(|a| format!("{a:?}").len()))
            .expect("an action").clone();
        s = engine::step(s, act, reg).0;
    }
    panic!("never finished");
}

/// Go on until the ability triggers, or its moment has passed.
fn reach(c: &Case, mut s: GameState, reg: &CardRegistry, id: ObjectId) -> (GameState, ObjectId, bool) {
    let mut id = id;
    match c.when {
        When::Attacks => s = attack(s, reg, &[id]),
        When::Enters => {
            id = s.move_object_to_zone(id, Zone::Battlefield, MoveCause::SpellResolution).unwrap();
            s = announce(s, reg, 1 - c.p, INSTANT);
        }
        When::Goes(..) => {}
    }
    let s = pass_until(s, reg, |s| ability_waits(s) || match c.when {
        When::Goes(step, p) => s.pending_choice.is_none() && s.turn.active_player == p && s.turn.step == step,
        _ => s.pending_choice.is_none(),
    });
    let waits = ability_waits(&s);
    (s, id, waits)
}

#[test]
fn a_condition_about_the_board_is_asked_twice() {
    for c in &CASES {
        let reg = registry();
        for met in [true, false] {
            for undone in [false, true] {
                if !met && undone { continue; }
                let what = format!("{} {:?}, met: {met}, undone: {undone}", c.card, c.when);
                let mut s = table(&reg);
                for p in [0, 1] { put(&mut s, &reg, p, Zone::Library(p), "Plains"); put(&mut s, &reg, p, Zone::Library(p), "Desert"); }
                let from = if matches!(c.when, When::Enters) { Zone::Hand(c.p) } else { Zone::Battlefield };
                let id = put(&mut s, &reg, c.p, from, c.card);
                (if met { c.met } else { c.unmet })(&mut s, &reg, id);
                let (mut s, id, waits) = reach(c, s, &reg, id);
                assert_eq!(waits, met, "{what}: triggers");
                if !met { continue; }
                if undone { (c.undo)(&mut s, &reg, id); }
                let start = (c.read)(&s, id);
                let s = accept_all(s, &reg);
                assert_eq!((c.read)(&s, id) - start, if undone { 0 } else { c.change }, "{what}");
            }
        }
    }
}

/// Aurora Champion taps what it targets.
#[test]
fn aurora_champion_taps_a_creature() {
    let reg = registry();
    let mut s = table(&reg);
    let champion = put(&mut s, &reg, 0, Zone::Battlefield, "Aurora Champion");
    puts(&mut s, &reg, 0, &["Sickle Dancer"]);
    let target = put(&mut s, &reg, 1, Zone::Battlefield, CREATURE);
    let mut s = attack(s, &reg, &[champion]);
    assert_eq!(tapped_creatures(&s, champion), 1);
    let pick = format!("Object({target})");
    let choice = legal_actions(&s, &reg).into_iter().find(|a| format!("{a:?}").contains(&pick)).expect("the target is offered");
    s = engine::step(s, choice, &reg).0;
    let s = resolve_all(s, &reg);
    assert!(s.objects.get(target).unwrap().is_tapped());
}

/// Wildwood Tracker's other half: "or blocks".
#[test]
fn wildwood_tracker_grows_as_it_blocks() {
    for (friend, grown) in [(CREATURE, 2), ("Sickle Dancer", 1)] {
        let reg = registry();
        let mut s = table(&reg);
        let attacker = put(&mut s, &reg, 0, Zone::Battlefield, "Kezzerdrix");
        let tracker = put(&mut s, &reg, 1, Zone::Battlefield, "Wildwood Tracker");
        puts(&mut s, &reg, 1, &[friend]);
        let s = attack(s, &reg, &[attacker]);
        let s = act(s, &reg, |a| matches!(a, Action::DeclareBlockers { blockers }
            if *blockers == [BlockerDeclaration { blocker: tracker, blocking: attacker }]));
        let s = resolve_all(s, &reg);
        assert_eq!(power(&s, tracker), grown, "beside {friend}");
    }
}

// --- Conditions about the source.

/// Genesis Chamber, Blinkmoth Urn and Farsight Mask: "if this artifact is
/// untapped", as it triggers and as it resolves.
#[test]
fn a_tapped_artifact_does_nothing() {
    for card in ["Genesis Chamber", "Blinkmoth Urn", "Farsight Mask"] {
        for tapped in ["never", "before", "in response"] {
            let reg = registry();
            let mut s = table(&reg);
            // The Urn waits for the next first main phase, player 1's.
            let id = put(&mut s, &reg, 0, Zone::Battlefield, card);
            puts(&mut s, &reg, 1, &["Genesis Chamber"][..usize::from(card == "Blinkmoth Urn")]);
            if tapped == "before" { s.objects.get_mut(id).unwrap().status.tapped = true; }
            let hand_before = hand(&s, 0);
            match card {
                "Genesis Chamber" => {
                    enters(&mut s, &reg, 1, CREATURE);
                    s = announce(s, &reg, 1, INSTANT);
                }
                "Farsight Mask" => {
                    puts(&mut s, &reg, 1, &[CREATURE]);
                    s = announce(s, &reg, 1, PING);
                }
                _ => {}
            }
            let mut s = pass_until(s, &reg, |s| ability_waits(s)
                || s.pending_choice.is_none() && s.stack_is_empty() && (card != "Blinkmoth Urn"
                    || s.turn.active_player == 1 && s.turn.phase == Phase::PreCombatMain));
            assert_eq!(ability_waits(&s), tapped != "before", "{card}, tapped {tapped}");
            if tapped == "in response" { s.objects.get_mut(id).unwrap().status.tapped = true; }
            let s = accept_all(s, &reg);
            let did = match card {
                "Genesis Chamber" => {
                    assert!(s.objects.objects_in_zone(Zone::Battlefield).all(|o| !o.is_token || o.controller == 1));
                    tokens(&s, id)
                }
                "Farsight Mask" => (hand(&s, 0) - hand_before) as i32,
                _ => s.player(1).mana_pool.len() as i32,
            };
            assert_eq!(did, i32::from(tapped == "never"), "{card}, tapped {tapped}");
        }
    }
}

/// "You may draw a card" can be declined.
#[test]
fn farsight_mask_and_sygg_may_decline() {
    for card in ["Farsight Mask", "Sygg, River Cutthroat"] {
        for yes in [true, false] {
            let reg = registry();
            let mut s = table(&reg);
            put(&mut s, &reg, 0, Zone::Battlefield, card);
            puts(&mut s, &reg, 1, &[CREATURE]);
            let s = announce(s, &reg, if card == "Farsight Mask" { 1 } else { 0 }, PING);
            let s = until_triggered(s, &reg);
            let before = hand(&s, 0);
            let s = decide_until(s, &reg, yes, |s| s.stack_is_empty());
            assert_eq!(hand(&s, 0) - before, u32::from(yes), "{card}");
        }
    }
}

/// Consul's Lieutenant pumps the other attackers, once it is renowned.
#[test]
fn a_renowned_lieutenant_leads_the_others() {
    for renowned in [true, false] {
        let reg = registry();
        let mut s = table(&reg);
        let lieutenant = put(&mut s, &reg, 0, Zone::Battlefield, "Consul's Lieutenant");
        let attacker = put(&mut s, &reg, 0, Zone::Battlefield, CREATURE);
        let home = put(&mut s, &reg, 0, Zone::Battlefield, CREATURE);
        s.objects.get_mut(lieutenant).unwrap().status.renowned = renowned;
        let s = attack(s, &reg, &[lieutenant, attacker]);
        assert_eq!(ability_waits(&s), renowned);
        let s = resolve_all(s, &reg);
        assert_eq!([lieutenant, attacker, home].map(|id| power(&s, id)), [2, 1 + i32::from(renowned), 1]);
    }
}

/// Scab-Clan Berserker becomes renowned by its own damage, and is asked after.
#[test]
fn the_berserker_burns_once_renowned() {
    let reg = registry();
    let mut s = table(&reg);
    let berserker = put(&mut s, &reg, 0, Zone::Battlefield, "Scab-Clan Berserker");
    let s = cast(s, &reg, 1, INSTANT);
    assert_eq!(s.player(1).life, 20, "not yet");
    let s = attack(s, &reg, &[berserker]);
    let s = pass_until(s, &reg, |s| s.turn.phase == Phase::PostCombatMain && s.stack_is_empty());
    assert!(s.objects.get(berserker).unwrap().status.renowned);
    assert_eq!(s.player(1).life, 18);
    let s = cast(s, &reg, 0, INSTANT);
    assert_eq!(s.player(1).life, 18, "its controller's spell");
    let s = cast(s, &reg, 1, INSTANT);
    assert_eq!(s.player(1).life, 16);
}

/// Runaway Steam-Kin stops at three, also when the third came in response.
#[test]
fn the_steam_kin_stops_at_three() {
    for (has, spell, response, ends) in [(2, RED, 0, 3), (3, RED, 0, 3), (2, RED, 1, 3), (2, INSTANT, 0, 2)] {
        let reg = registry();
        let mut s = table(&reg);
        let kin = put(&mut s, &reg, 0, Zone::Battlefield, "Runaway Steam-Kin");
        s.objects.get_mut(kin).unwrap().add_counters(CounterKind::PlusOnePlusOne, has);
        let mut s = announce(s, &reg, 0, spell);
        assert_eq!(ability_waits(&s), has < 3 && spell == RED);
        if response > 0 { s.objects.get_mut(kin).unwrap().add_counters(CounterKind::PlusOnePlusOne, response); }
        let s = resolve_all(s, &reg);
        assert_eq!(counters(&s, kin), ends, "{has} counters, {spell}, {response} in response");
    }
}

/// "When this creature enters, if you cast it".
#[test]
fn put_onto_the_battlefield_is_not_cast() {
    for card in ["Annie Flash, the Veteran", "Geological Appraiser", "Sigardian Savior", "Zacama, Primal Calamity"] {
        for was_cast in [true, false] {
            let reg = registry();
            let mut s = table(&reg);
            let dead = put(&mut s, &reg, 0, Zone::Graveyard(0), CREATURE);
            let land = put(&mut s, &reg, 0, Zone::Battlefield, "Plains");
            s.objects.get_mut(land).unwrap().status.tapped = true;
            let s = if was_cast {
                for color in [ManaColor::White, ManaColor::Red, ManaColor::Green] {
                    s.player_mut(0).mana_pool.add_mana(color, 9, NULL_OBJECT_ID);
                }
                decide_until(announce(s, &reg, 0, card), &reg, true, ability_waits)
            } else {
                enters(&mut s, &reg, 0, card);
                let s = announce(s, &reg, 1, INSTANT);
                assert!(s.pending_choice.is_none() && !ability_waits(&s), "{card} was not cast");
                s
            };
            let s = accept_all(s, &reg);
            let returned = s.objects.get(dead).is_none_or(|o| o.zone == Zone::Battlefield);
            match card {
                "Geological Appraiser" => {}
                "Zacama, Primal Calamity" => assert_eq!(!s.objects.get(land).unwrap().is_tapped(), was_cast),
                _ => {
                    assert_eq!(returned, was_cast, "{card}");
                    let back = s.objects.objects_in_zone(Zone::Battlefield)
                        .find(|o| Some(o.card_id) == reg.card_id_by_name(CREATURE));
                    assert_eq!(back.is_some_and(|o| o.is_tapped()), was_cast && card.starts_with("Annie"));
                }
            }
        }
    }
}

// --- Conditions about the turn.

/// Four is the damage dealt this turn, not the damage it died of.
#[test]
fn a_zubera_counts_all_the_damage_of_the_turn() {
    for (card, change) in [("Rushing-Tide Zubera", 3), ("Burning-Eye Zubera", 0)] {
        for (spells, enough) in [(&[SCORCH[1]][..], false), (&[SCORCH[0], SCORCH[0]], true)] {
            let reg = registry();
            let mut s = table(&reg);
            put(&mut s, &reg, 0, Zone::Battlefield, card);
            for name in &spells[..spells.len() - 1] { s = cast(s, &reg, 1, name); }
            let s = announce(s, &reg, 1, spells[spells.len() - 1]);
            let s = pass_until(s, &reg, |s| ability_waits(s) || s.stack_is_empty() && s.pending_choice.is_none());
            assert_eq!(count_named(&s, &reg, card), 0, "it died");
            assert_eq!(ability_waits(&s), enough, "{card}, {spells:?}");
            let (hand_before, life_before) = (hand(&s, 0), s.player(0).life + s.player(1).life);
            let s = resolve_all(s, &reg);
            assert_eq!(hand(&s, 0) - hand_before, if enough { change } else { 0 });
            if change == 0 { assert_eq!(life_before - s.player(0).life - s.player(1).life, if enough { 3 } else { 0 }); }
        }
    }
}

/// End-step abilities that ask what happened this turn, and forget it by the
/// next one.
#[test]
fn an_end_step_ability_asks_about_this_turn() {
    let vrock = |s: &GameState, _: ObjectId| 20 - s.player(1).life;
    let on_it = |s: &GameState, id: ObjectId| counters(s, id) as i32;
    let cases: [(&str, &[&str], Read, i32); 6] = [
        ("Griffin Aerie", &[GAIN], tokens, 1),
        ("Dunerider Outlaw", &[PING], on_it, 1),
        ("Whirling Dervish", &[PING], on_it, 1),
        ("Sygg, River Cutthroat", &[PING], cards, 1),
        ("Vrock", &["dies"], vrock, 3),
        ("Davros, Dalek Creator", &[PING], tokens, 1),
    ];
    for (card, happens, read, change) in cases {
        for it_happened in [true, false] {
            let reg = registry();
            let mut s = table(&reg);
            let id = put(&mut s, &reg, 0, Zone::Battlefield, card);
            let other = put(&mut s, &reg, 0, Zone::Battlefield, CREATURE);
            if it_happened {
                for name in happens {
                    if *name == "dies" { dies(&mut s, other); } else { s = cast(s, &reg, 0, name); }
                }
            }
            let s = pass_until(s, &reg, |s| s.turn.step == Step::End && s.pending_choice.is_none());
            let always = card.starts_with("Davros");
            assert_eq!(ability_waits(&s), it_happened || always, "{card}, {it_happened}");
            let before = read(&s, id);
            let s = accept_all(s, &reg);
            assert_eq!(read(&s, id) - before, if it_happened { change } else { 0 }, "{card}, {it_happened}");
            // Every end step comes round again, with nothing done in it.
            if !always {
                let s = pass_until(s, &reg, |s| s.turn.active_player == 1);
                let s = pass_until(s, &reg, |s| s.turn.step == Step::End && s.pending_choice.is_none());
                assert!(!ability_waits(&s), "{card}: nothing happened in the next turn");
            }
        }
    }
}

/// Davros: a player who lost 3 or more life chooses which way it goes.
#[test]
fn davros_offers_the_loser_a_choice() {
    for (choice, drawn, discarded) in [(0, 1, 0), (1, 0, 1)] {
        let reg = registry();
        let mut s = table(&reg);
        put(&mut s, &reg, 0, Zone::Battlefield, "Davros, Dalek Creator");
        put(&mut s, &reg, 1, Zone::Hand(1), CREATURE);
        let s = cast(s, &reg, 0, PING);
        let s = until_triggered(s, &reg);
        let (mine, theirs) = (hand(&s, 0), hand(&s, 1));
        let s = pass_until(s, &reg, |s| s.pending_choice.is_some());
        assert_eq!(s.pending_choice.as_ref().unwrap().choosing_player, 1, "the opponent chooses");
        let pick = legal_actions(&s, &reg)[choice].clone();
        let s = resolve_all(engine::step(s, pick, &reg).0, &reg);
        assert_eq!((hand(&s, 0) - mine, theirs - hand(&s, 1)), (drawn, discarded));
    }
}

/// Fathom Fleet Boarder: "unless you control another Pirate" is asked only as
/// it resolves, and the Boarder itself is no other Pirate.
#[test]
fn a_lone_boarder_costs_two_life() {
    for (other, source_dies, lost) in [(false, false, 2), (true, false, 0), (true, true, 0), (false, true, 2)] {
        let reg = registry();
        let mut s = table(&reg);
        if other { puts(&mut s, &reg, 0, &["Fathom Fleet Boarder"]); }
        let id = enters(&mut s, &reg, 0, "Fathom Fleet Boarder");
        let mut s = until_triggered(announce(s, &reg, 1, INSTANT), &reg);
        if source_dies { dies(&mut s, id); }
        let s = resolve_all(s, &reg);
        assert_eq!(s.player(0).life, 20 - lost, "another: {other}, source dies: {source_dies}");
    }
}

/// Celestus Sanctifier brings day only where there was neither.
#[test]
fn the_sanctifier_leaves_the_night_alone() {
    use arcana_core::turn::DayNight;
    for (was, becomes) in [(DayNight::Neither, DayNight::Day), (DayNight::Night, DayNight::Night)] {
        let reg = registry();
        let mut s = table(&reg);
        s.day_night = was;
        enters(&mut s, &reg, 0, "Celestus Sanctifier");
        let s = cast(s, &reg, 1, INSTANT);
        assert_eq!(s.day_night, becomes);
    }
}

/// Zegana's other line: a creature of yours with a +1/+1 counter has trample.
#[test]
fn zegana_gives_trample_to_creatures_with_counters() {
    let reg = registry();
    let mut s = table(&reg);
    let mine = put(&mut s, &reg, 0, Zone::Battlefield, CREATURE);
    let bare = put(&mut s, &reg, 0, Zone::Battlefield, CREATURE);
    let theirs = put(&mut s, &reg, 1, Zone::Battlefield, CREATURE);
    for id in [mine, theirs] { s.objects.get_mut(id).unwrap().add_counters(CounterKind::PlusOnePlusOne, 1); }
    let zegana = enters(&mut s, &reg, 0, "Zegana, Utopian Speaker");
    let s = cast(s, &reg, 1, INSTANT);
    let tramples = |id| s.has_keyword(id, &KeywordAbility::Trample);
    assert_eq!([mine, bare, theirs, zegana].map(tramples), [true, false, false, false]);
}

/// A creature cast with or without its kicker, and what its ability changes.
struct Kicked {
    card: &'static str,
    read: fn(&GameState, &CardRegistry) -> i32,
    /// `read` once the unkicked and the kicked spell have resolved.
    after: [i32; 2],
}

fn on_the_table(s: &GameState, reg: &CardRegistry, name: &str) -> i32 { count_named(s, reg, name) as i32 }
fn urns(s: &GameState, reg: &CardRegistry) -> i32 { on_the_table(s, reg, "Blinkmoth Urn") }
fn aeries(s: &GameState, reg: &CardRegistry) -> i32 { on_the_table(s, reg, "Griffin Aerie") }
fn my_hand(s: &GameState, _: &CardRegistry) -> i32 { hand(s, 0) as i32 }
fn my_tokens(s: &GameState, _: &CardRegistry) -> i32 {
    s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token && o.controller == 0).count() as i32
}
fn all_with(s: &GameState, keyword: KeywordAbility) -> i32 { with_keyword(s, keyword) }

/// Each is cast onto a table with one of player 1's artifacts, enchantments
/// and creatures; player 0 holds two spare cards, and has an artifact, an
/// instant and the creature cards of the game in the graveyard.
const KICKED: [Kicked; 16] = [
    Kicked { card: "Battlewing Mystic", read: |s, _| s.zone_count(Zone::Graveyard(0)) as i32, after: [2, 4] },
    Kicked { card: "Bog Badger", read: |s, _| all_with(s, KeywordAbility::Menace), after: [0, 1] },
    Kicked { card: "Cleaving Skyrider", read: |s, _| s.players.iter().map(|p| p.life).sum(), after: [40, 40] },
    Kicked { card: "Elvish Hydromancer", read: my_tokens, after: [0, 1] },
    Kicked { card: "Excavation Elephant", read: my_hand, after: [2, 3] },
    Kicked { card: "Ghitu Chronicler", read: my_hand, after: [2, 3] },
    Kicked { card: "Heartstabber Mosquito", read: |s, _| creatures(s), after: [2, 1] },
    Kicked { card: "Juniper Order Rootweaver", read: |s, _| all_counters(s), after: [0, 1] },
    Kicked { card: "Keldon Overseer", read: |s, _| all_with(s, KeywordAbility::Haste), after: [1, 2] },
    Kicked { card: "Kor Aeronaut", read: |s, _| all_with(s, KeywordAbility::Flying), after: [1, 2] },
    Kicked { card: "Kor Sanctifiers", read: |s, reg| urns(s, reg) + aeries(s, reg), after: [2, 1] },
    Kicked { card: "Phyrexian Warhorse", read: my_tokens, after: [0, 1] },
    Kicked { card: "Sergeant-at-Arms", read: my_tokens, after: [0, 2] },
    Kicked { card: "Sprouting Goblin", read: my_hand, after: [2, 3] },
    Kicked { card: "Tempest Owl", read: |s, _| s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_tapped()).count() as i32, after: [0, 3] },
    Kicked { card: "Tolarian Emissary", read: aeries, after: [1, 0] },
];

fn creatures(s: &GameState) -> i32 {
    s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_creature()).count() as i32
}
fn all_counters(s: &GameState) -> i32 {
    s.objects.objects_in_zone(Zone::Battlefield).map(|o| o.count_counters(CounterKind::PlusOnePlusOne) as i32).sum()
}

/// Player 0 casts `name` from hand with plenty of mana of every color.
fn cast_kicked(mut s: GameState, reg: &CardRegistry, name: &str, kicked: bool) -> GameState {
    let id = put(&mut s, reg, 0, Zone::Hand(0), name);
    for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green] {
        s.player_mut(0).mana_pool.add_mana(color, 5, 0);
    }
    s.priority.give_to(0);
    act(s, reg, |a| matches!(a, Action::CastSpell { object_id, additional_costs, .. }
        if *object_id == id && additional_costs.contains(&AdditionalCostPayment::Kicker) == kicked))
}

/// "When this creature enters, if it was kicked, …": the permanent knows what
/// was paid for the spell it was (CR 400.7d).
#[test]
fn a_kicked_creature_knows_that_it_was_kicked() {
    let reg = registry();
    for c in &KICKED {
        for kicked in [false, true] {
            let what = format!("{}, kicked: {kicked}", c.card);
            let mut s = table(&reg);
            puts(&mut s, &reg, 1, &["Blinkmoth Urn", "Griffin Aerie"]);
            let theirs = put(&mut s, &reg, 1, Zone::Battlefield, CREATURE);
            for _ in 0..2 { put(&mut s, &reg, 0, Zone::Hand(0), CREATURE); }
            for name in ["Blinkmoth Urn", INSTANT] { put(&mut s, &reg, 0, Zone::Graveyard(0), name); }
            for name in ["Desert", "Plains"] { put(&mut s, &reg, 0, Zone::Library(0), name); }
            let s = cast_kicked(s, &reg, c.card, kicked);
            let s = pass_until(s, &reg, |s| s.pending_choice.is_some() || ability_waits(s) || s.stack_is_empty());
            // Player 1's creature is the only target where it can be.
            let at_theirs = legal_actions(&s, &reg).into_iter().find(|a| c.card != "Tempest Owl" && matches!(a,
                Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. }
                    if selection.targets.len() == 1 && selection.targets[0].object_id() == Some(theirs)));
            let s = match at_theirs { Some(a) => engine::step(s, a, &reg).0, None => s };
            let s = decide_until(s, &reg, true, |s| ability_waits(s) || s.stack_is_empty());
            assert_eq!(ability_waits(&s), kicked, "{what}");
            let s = accept_all(s, &reg);
            assert_eq!((c.read)(&s, &reg), c.after[usize::from(kicked)], "{what}");
        }
    }
}

/// A permanent that was not a kicked spell was not kicked: put onto the
/// battlefield, returned to it, or made as a copy of one that was.
#[test]
fn only_the_kicked_spell_makes_a_kicked_permanent() {
    let reg = registry();
    let name = "Sergeant-at-Arms";
    let mut s = table(&reg);
    enters(&mut s, &reg, 0, name);
    let s = resolve_all(announce(s, &reg, 1, INSTANT), &reg);
    assert_eq!(my_tokens(&s, &reg), 0, "put onto the battlefield");

    let mut s = resolve_all(cast_kicked(table(&reg), &reg, name, true), &reg);
    assert_eq!(my_tokens(&s, &reg), 2);
    let card = reg.card_id_by_name(name).unwrap();
    let id = s.objects.objects_in_zone(Zone::Battlefield).find(|o| o.card_id == card).unwrap().id;
    assert!(s.spell_was_kicked(id));
    let gone = s.move_object_to_zone(id, Zone::Exile, MoveCause::SpellResolution).unwrap();
    let back = s.move_object_to_zone(gone, Zone::Battlefield, MoveCause::SpellResolution).unwrap();
    assert!(!s.spell_was_kicked(back));
    let s = resolve_all(announce(s, &reg, 1, INSTANT), &reg);
    assert_eq!(my_tokens(&s, &reg), 2, "exiled and returned");

    // Elvish Hydromancer may copy itself. The token was not kicked.
    let s = cast_kicked(table(&reg), &reg, "Elvish Hydromancer", true);
    let s = resolve_all(s, &reg);
    assert_eq!(my_tokens(&s, &reg), 1, "one copy, which makes no other");
    assert!(s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token).all(|o| !s.spell_was_kicked(o.id)));
}

/// The condition is asked again as the ability resolves, of the creature as it
/// last was. Cleaving Skyrider counts the attackers there are by then.
#[test]
fn a_dead_kicked_creature_was_still_kicked() {
    let reg = registry();
    let s = cast_kicked(table(&reg), &reg, "Sergeant-at-Arms", true);
    let mut s = until_triggered(s, &reg);
    let id = s.objects.objects_in_zone(Zone::Battlefield).next().unwrap().id;
    dies(&mut s, id);
    assert_eq!(my_tokens(&resolve_all(s, &reg), &reg), 2);

    let mut s = table(&reg);
    let two = [CREATURE; 2].map(|name| put(&mut s, &reg, 0, Zone::Battlefield, name));
    let s = attack(s, &reg, &two);
    let s = cast_kicked(s, &reg, "Cleaving Skyrider", true);
    let life: i32 = s.players.iter().map(|p| p.life).sum();
    let s = pass_until(s, &reg, ability_waits);
    let s = pass_until(s, &reg, |s| s.stack_is_empty());
    let dealt = life - s.players.iter().map(|p| p.life).sum::<i32>()
        + s.objects.objects_in_zone(Zone::Battlefield).map(|o| o.damage_marked as i32).sum::<i32>()
        + 2 * s.objects.iter().filter(|o| matches!(o.zone, Zone::Graveyard(_))).count() as i32;
    assert_eq!(dealt, 2, "two attackers");
}
