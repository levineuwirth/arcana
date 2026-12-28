// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5dp and A1.5dq: what an ability sees of a departure.
//!
//! An Aura or Equipment that watches its host sees it leave, whichever of the
//! two leaves first, and its effects find the host's card and its own where
//! they went. Before, the move cleared the link ahead of trigger collection
//! and no "when enchanted creature dies" ability ever triggered. A card
//! discarded from a hand, on the other hand, does not see its own discard with
//! an ability that works on the battlefield.

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::effects::Effect;
use arcana_core::engine;
use arcana_core::events::DamageTarget;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::TargetChoice;
use arcana_core::triggers::{
    PendingTrigger, TriggerCondition, TriggerFrequency, TriggeredAbilityDef,
};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, ColorSet, CounterKind, PlayerId, PtValue, TypeLine};
use arcana_core::zones::Zone;

const VANILLA: &str = "Test Host";
const WATCHER: &str = "Test Watcher";

fn registry() -> CardRegistry {
    let mut reg = CardRegistry::new();
    for register in [
        arcana_cards::afc::curator_of_mysteries::register,
        arcana_cards::ala::banewasp_affliction::register,
        arcana_cards::bro::draconic_destiny::register,
        arcana_cards::cns::guardian_zendikon::register,
        arcana_cards::ema::elephant_guide::register,
        arcana_cards::frf::fruit_of_the_first_tree::register,
        arcana_cards::gtc::dying_wish::register,
        arcana_cards::m20::unholy_indenture::register,
        arcana_cards::ori::murder_investigation::register,
        arcana_cards::s40k::nurgle_s_rot::register,
        arcana_cards::soc::angelic_destiny::register,
        arcana_cards::vis::death_watch::register,
    ] {
        register(&mut reg);
    }
    // A 3/2, and an Equipment that gains 1 life when its host dies, is tapped
    // or is dealt damage.
    let name = reg.interner_mut().intern(VANILLA);
    reg.register(CardDefinition::new(name, Characteristics {
        name,
        types: TypeLine::CREATURE.into(),
        colors: ColorSet::green(),
        power: Some(PtValue::Fixed(3)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    }));
    let name = reg.interner_mut().intern(WATCHER);
    let watch = |id, condition| TriggeredAbilityDef {
        id,
        trigger_condition: TriggerCondition::AttachedCreatureDoes { condition: Box::new(condition) },
        intervening_if: None,
        effect: gain_one,
        trigger_zones: vec![Zone::Battlefield],
        frequency: TriggerFrequency::EachTime,
        target_requirements: Vec::new(),
    };
    reg.register(CardDefinition::new(name, Characteristics {
        name,
        types: TypeLine::ARTIFACT.into(),
        colors: ColorSet::colorless(),
        ..Default::default()
    })
        .with_triggered_ability(watch(1, TriggerCondition::SelfDies))
        .with_triggered_ability(watch(2, TriggerCondition::SelfBecomesTapped))
        .with_triggered_ability(watch(3, TriggerCondition::SelfIsDealtDamage { combat_only: false })));
    reg
}

fn gain_one(_: &GameState, trig: &PendingTrigger, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::GainLife { player: trig.controller, amount: 1 }]
}

fn card(reg: &CardRegistry, name: &str) -> CardId {
    reg.card_id_by_name(name).expect("a registered card")
}

fn put(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let card = card(reg, name);
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

fn attach(s: &mut GameState, attachment: ObjectId, host: ObjectId) {
    s.objects.get_mut(attachment).unwrap().attach_to(host);
    s.objects.get_mut(host).unwrap().attachments.push(attachment);
}

fn table() -> GameState {
    let mut s = GameState::new(2, 7);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    s
}

/// Player 0 casts a free sorcery with this effect, and everything resolves.
fn resolve(
    mut s: GameState,
    reg: &mut CardRegistry,
    name: &str,
    effect: fn(&GameState, &StackEntry, &CardRegistry) -> Vec<Effect>,
) -> GameState {
    let sym = reg.interner_mut().intern(name);
    reg.register(CardDefinition::new(sym, Characteristics {
        name: sym,
        mana_cost: Some(ManaCost::parse("{0}").unwrap()),
        types: TypeLine::SORCERY.into(),
        ..Default::default()
    }).with_spell_ability(SpellAbilityDef {
        text: name.into(), target_requirements: Vec::new(), modal: None, effect,
    }));
    let spell = put(&mut s, reg, 0, Zone::Hand(0), name);
    let cast = legal_actions(&s, reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell))
        .expect("castable");
    (s, _) = engine::step(s, cast, reg);
    settle(s, reg)
}

fn settle(mut s: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..60 {
        if s.stack_is_empty() && s.pending_choice.is_none() { return s; }
        let acts = legal_actions(&s, reg);
        let a = acts.iter().find(|a| a.is_pass())
            .or_else(|| acts.iter().find(|a| targets_player_1(a)))
            .or_else(|| acts.iter().find(|a| !matches!(a, Action::Concede))).unwrap().clone();
        (s, _) = engine::step(s, a, reg);
    }
    panic!("the stack did not settle");
}

/// Whether this answers a trigger's "target player" with player 1.
fn targets_player_1(a: &Action) -> bool {
    matches!(a, Action::SubmitResolutionChoice {
        response: ChoiceResponse::ChooseTargets { selection }, .. }
        if matches!(selection.targets[..], [TargetChoice::Player(1)]))
}

fn named(s: &GameState, reg: &CardRegistry, name: &str) -> ObjectId {
    let card = card(reg, name);
    let mut found = s.objects.iter().filter(|o| o.card_id == card).map(|o| o.id);
    let id = found.next().expect("the card");
    assert!(found.next().is_none(), "one {name}");
    id
}

fn zone(s: &GameState, reg: &CardRegistry, name: &str) -> Zone {
    s.objects.get(named(s, reg, name)).unwrap().zone
}

fn on_battlefield(s: &GameState, reg: &CardRegistry, name: &str) -> ObjectId {
    let card = card(reg, name);
    s.objects.iter().find(|o| o.card_id == card && o.zone.is_battlefield()).expect("on the battlefield").id
}

fn destroy_host(s: &GameState, _: &StackEntry, reg: &CardRegistry) -> Vec<Effect> {
    vec![Effect::DestroyPermanent { target: on_battlefield(s, reg, VANILLA) }]
}

/// An Aura of player 0's on a creature of player 1's.
fn enchanted(reg: &CardRegistry, aura: &str) -> GameState {
    let mut s = table();
    let host = put(&mut s, reg, 1, Zone::Battlefield, VANILLA);
    let aura = put(&mut s, reg, 0, Zone::Battlefield, aura);
    attach(&mut s, aura, host);
    s
}

fn tokens(s: &GameState, controller: PlayerId) -> usize {
    s.objects.iter().filter(|o| o.is_token && o.zone.is_battlefield() && o.controller == controller).count()
}

#[test]
fn an_aura_sees_its_creature_die() {
    let mut reg = registry();
    let s = enchanted(&reg, "Elephant Guide");
    let s = resolve(s, &mut reg, "Kill", destroy_host);
    assert_eq!(zone(&s, &reg, VANILLA), Zone::Graveyard(1));
    assert_eq!(zone(&s, &reg, "Elephant Guide"), Zone::Graveyard(0));
    assert_eq!((tokens(&s, 0), tokens(&s, 1)), (1, 0), "the Aura's controller gets the Elephant");
}

/// Destroyed by one effect, in either order, the Aura still sees it
/// (CR 603.10a).
#[test]
fn an_aura_destroyed_with_its_creature_sees_it_die() {
    for aura_first in [false, true] {
        let mut reg = registry();
        let mut s = table();
        let (aura, host);
        if aura_first {
            aura = put(&mut s, &reg, 0, Zone::Battlefield, "Elephant Guide");
            host = put(&mut s, &reg, 1, Zone::Battlefield, VANILLA);
        } else {
            host = put(&mut s, &reg, 1, Zone::Battlefield, VANILLA);
            aura = put(&mut s, &reg, 0, Zone::Battlefield, "Elephant Guide");
        }
        attach(&mut s, aura, host);
        let s = resolve(s, &mut reg, "Wrath", |s, _, _| {
            let mut targets: Vec<_> = s.objects.iter()
                .filter(|o| o.zone.is_battlefield()).map(|o| o.id).collect();
            targets.sort();
            vec![Effect::ForEach { targets, effect: Box::new(Effect::DestroyPermanent { target: 0 }) }]
        });
        assert_eq!(zone(&s, &reg, VANILLA), Zone::Graveyard(1));
        assert_eq!(tokens(&s, 0), 1, "aura first: {aura_first}");
    }
}

/// An Aura already gone when its creature dies sees nothing.
#[test]
fn an_aura_that_left_earlier_sees_nothing() {
    let mut reg = registry();
    let s = enchanted(&reg, "Elephant Guide");
    let s = resolve(s, &mut reg, "Disenchant it", |s, _, reg|
        vec![Effect::DestroyPermanent { target: on_battlefield(s, reg, "Elephant Guide") }]);
    let s = resolve(s, &mut reg, "Kill", destroy_host);
    assert_eq!(zone(&s, &reg, VANILLA), Zone::Graveyard(1));
    assert_eq!(tokens(&s, 0), 0);
}

#[test]
fn an_equipment_that_stays_sees_its_creature_die() {
    let mut reg = registry();
    let s = enchanted(&reg, WATCHER);
    let s = resolve(s, &mut reg, "Kill", destroy_host);
    assert_eq!(zone(&s, &reg, WATCHER), Zone::Battlefield);
    assert_eq!(s.player(0).life, 21);
}

/// Only a departure is looked back on: an Equipment destroyed before its
/// creature is tapped in the same resolution does not see the tap, and one
/// destroyed after it does.
#[test]
fn a_departed_equipment_sees_only_what_came_before() {
    for (gone_first, life) in [(true, 20), (false, 21)] {
        let mut reg = registry();
        let s = enchanted(&reg, WATCHER);
        let f: fn(&GameState, &StackEntry, &CardRegistry) -> Vec<Effect> = if gone_first {
            |s, _, reg| vec![
                Effect::DestroyPermanent { target: on_battlefield(s, reg, WATCHER) },
                Effect::Tap { target: on_battlefield(s, reg, VANILLA) }]
        } else {
            |s, _, reg| vec![
                Effect::Tap { target: on_battlefield(s, reg, VANILLA) },
                Effect::DestroyPermanent { target: on_battlefield(s, reg, WATCHER) }]
        };
        let s = resolve(s, &mut reg, "Both", f);
        assert_eq!(zone(&s, &reg, WATCHER), Zone::Graveyard(0));
        assert_eq!(s.player(0).life, life, "gone first: {gone_first}");
    }
}

/// A creature that dies of damage is seen both to be dealt it and to die.
#[test]
fn an_equipment_sees_the_damage_that_kills_its_creature() {
    let mut reg = registry();
    let s = enchanted(&reg, WATCHER);
    let s = resolve(s, &mut reg, "Bolt", |s, e, reg| vec![Effect::DealDamage {
        source: e.source, target: DamageTarget::Object(on_battlefield(s, reg, VANILLA)), amount: 3 }]);
    assert_eq!(zone(&s, &reg, VANILLA), Zone::Graveyard(1));
    assert_eq!(s.player(0).life, 22);
}

#[test]
fn an_aura_returns_itself_to_hand() {
    for aura in ["Angelic Destiny", "Draconic Destiny", "Nurgle's Rot"] {
        let mut reg = registry();
        let s = enchanted(&reg, aura);
        let s = resolve(s, &mut reg, "Kill", destroy_host);
        assert_eq!(zone(&s, &reg, aura), Zone::Hand(0), "{aura}");
        assert_eq!(zone(&s, &reg, VANILLA), Zone::Graveyard(1));
    }
}

/// An Aura finds itself in a graveyard, not in exile (CR 400.7).
#[test]
fn an_exiled_aura_does_not_return() {
    let mut reg = registry();
    let s = enchanted(&reg, "Angelic Destiny");
    let s = resolve(s, &mut reg, "Kill and exile", |s, _, reg| vec![
        Effect::DestroyPermanent { target: on_battlefield(s, reg, VANILLA) },
        Effect::ExilePermanent { target: on_battlefield(s, reg, "Angelic Destiny") }]);
    assert_eq!(zone(&s, &reg, "Angelic Destiny"), Zone::Exile);
}

#[test]
fn an_aura_returns_the_dead_card() {
    let mut reg = registry();
    let mut s = enchanted(&reg, "Guardian Zendikon");
    // "Enchant land": the host is a land that is a creature.
    let host = on_battlefield(&s, &reg, VANILLA);
    s.objects.get_mut(host).unwrap().characteristics.types = TypeLine(TypeLine::LAND | TypeLine::CREATURE);
    let s = resolve(s, &mut reg, "Kill", destroy_host);
    assert_eq!(zone(&s, &reg, VANILLA), Zone::Hand(1));
    assert_eq!(zone(&s, &reg, "Guardian Zendikon"), Zone::Graveyard(0));

    let mut reg = registry();
    let s = enchanted(&reg, "Unholy Indenture");
    let s = resolve(s, &mut reg, "Kill", destroy_host);
    assert_eq!(zone(&s, &reg, VANILLA), Zone::Battlefield);
    let back = s.objects.get(named(&s, &reg, VANILLA)).unwrap();
    assert_eq!(back.counters.get(&CounterKind::PlusOnePlusOne).copied(), Some(1));
}

/// The dead creature's size is read as it last was, counters included.
#[test]
fn an_aura_reads_the_dead_creatures_size() {
    // (Aura, player 0's life, player 1's life, player 0's tokens) for a 3/2
    // with two +1/+1 counters. Two of them say "enchant creature you
    // control": there player 0 controls player 1's creature.
    for (aura, yours, mine, theirs, soldiers) in [
        ("Death Watch", false, 24, 15, 0),
        ("Dying Wish", true, 25, 15, 0),
        ("Banewasp Affliction", false, 20, 16, 0),
        ("Fruit of the First Tree", false, 24, 20, 0),
        ("Murder Investigation", true, 20, 20, 5),
    ] {
        let mut reg = registry();
        let mut s = enchanted(&reg, aura);
        for _ in 0..8 { put(&mut s, &reg, 0, Zone::Library(0), VANILLA); }
        let host = on_battlefield(&s, &reg, VANILLA);
        s.objects.get_mut(host).unwrap().counters.insert(CounterKind::PlusOnePlusOne, 2);
        if yours { s.objects.get_mut(host).unwrap().controller = 0; }
        let s = resolve(s, &mut reg, "Kill", destroy_host);
        assert_eq!((s.player(0).life, s.player(1).life, tokens(&s, 0)), (mine, theirs, soldiers), "{aura}");
    }
}

/// Curator of Mysteries: "Whenever you cycle or discard another card, scry 1."
#[test]
fn a_discarded_card_does_not_see_its_own_discard() {
    for (in_play, scries) in [(false, 0), (true, 1)] {
        let reg = registry();
        let mut s = table();
        for _ in 0..4 { put(&mut s, &reg, 0, Zone::Library(0), VANILLA); }
        if in_play { put(&mut s, &reg, 0, Zone::Battlefield, "Curator of Mysteries"); }
        let curator = put(&mut s, &reg, 0, Zone::Hand(0), "Curator of Mysteries");
        s.player_mut(0).mana_pool.add_mana(arcana_core::types::ManaColor::Blue, 1, 0);
        let cycle = legal_actions(&s, &reg).into_iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == curator))
            .expect("cycling");
        let (s, _) = engine::step(s, cycle, &reg);
        assert_eq!(s.stack.len(), 1 + scries, "the cycling ability and {scries} scry triggers");
    }
}
