// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5nx: an effect finds the card an earlier part of the same resolution
//! moved.
//!
//! "If an effect causes an object to move to a public zone, other parts of
//! that effect can find that object" (CR 400.7j). A card that changes zones
//! is a new object with a new id (CR 400.7), and the card files name the
//! card by the id it had before: "exile target creature, then return it"
//! exiled it for good, "return it at the beginning of the next end step"
//! returned nothing, and "return target creature card to the battlefield.
//! Sacrifice it at the beginning of the next end step" kept the creature.
//! The engine now finds the object the card became, for the effects that
//! move or return a card and for the delayed actions, while the spell or
//! ability that moved it is still resolving. Each form is played here.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::events::GameEvent;
use arcana_core::mana::ManaCostComponent as Pip;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{Color, ManaColor, PlayerId};
use arcana_core::zones::Zone;

fn reg() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn sym(word: &str) -> arcana_core::types::SmallString {
    reg().interner().lookup(word).unwrap_or_else(|| panic!("nothing is named {word}"))
}

fn put(s: &mut GameState, player: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let id = s.allocate_object_id();
    let card = reg().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    s.objects.insert(instantiate_card_object(reg(), id, player, zone, card));
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

/// Player 0's first main phase. Each player has cards to draw.
fn board() -> GameState {
    let mut s = GameState::new(2, 1);
    s.turn.active_player = 0;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for p in 0..2 {
        for _ in 0..3 { put(&mut s, p, Zone::Library(p), "Forest"); }
    }
    s
}

fn act(s: GameState, what: &str, want: impl Fn(&Action) -> bool) -> GameState {
    let legal = legal_actions(&s, reg());
    let action = legal.iter().find(|a| want(a))
        .unwrap_or_else(|| panic!("no {what}; pending {:?}; legal {legal:?}", s.pending_choice.as_ref().map(|c| &c.kind)))
        .clone();
    step(s, action, reg()).0
}

/// Is this the answer that puts the first waiting trigger on the stack next?
fn first_trigger(a: &Action) -> bool {
    matches!(a, Action::SubmitResolutionChoice { response: ChoiceResponse::NextTrigger { pick: 0 }, .. })
}

/// Whoever has several triggers waiting puts them on the stack in the order
/// they are listed.
fn ordered(mut s: GameState) -> GameState {
    while legal_actions(&s, reg()).iter().any(first_trigger) {
        s = act(s, "the first trigger", first_trigger);
    }
    s
}

/// Players pass until the stack is empty or somebody is asked something
/// other than the order of their triggers.
fn resolve(mut s: GameState) -> GameState {
    for _ in 0..40 {
        s = ordered(s);
        if s.stack.is_empty() || s.pending_choice.is_some() { return s; }
        s = act(s, "a pass", |a| a.is_pass());
    }
    panic!("the stack never emptied: {:?}", s.stack);
}

/// The game goes on, nobody attacking or blocking, until `done`.
fn until(mut s: GameState, what: &str, done: impl Fn(&GameState) -> bool) -> GameState {
    for _ in 0..80 {
        if done(&s) { return s; }
        let legal = legal_actions(&s, reg());
        let action = legal.iter().find(|a| a.is_pass())
            .or_else(|| legal.iter().find(|a| first_trigger(a)))
            .or_else(|| legal.iter().find(|a| matches!(a, Action::DeclareAttackers { attackers } if attackers.is_empty())))
            .or_else(|| legal.iter().find(|a| matches!(a, Action::DeclareBlockers { blockers } if blockers.is_empty())))
            .or_else(|| legal.iter().find(|a| matches!(a, Action::AssignCombatDamage { .. })))
            .unwrap_or_else(|| panic!("nothing to do in {:?}: {legal:?}", s.turn.step))
            .clone();
        s = step(s, action, reg()).0;
    }
    panic!("never {what}: {:?}", s.turn.step);
}

const ZONES: [Zone; 8] = [
    Zone::Battlefield, Zone::Hand(0), Zone::Hand(1), Zone::Graveyard(0), Zone::Graveyard(1),
    Zone::Library(0), Zone::Library(1), Zone::Exile,
];

fn named_in(s: &GameState, zone: Zone, name: &str) -> Vec<ObjectId> {
    let name = sym(name);
    s.objects.objects_in_zone(zone).filter(|o| o.characteristics.name == name).map(|o| o.id).collect()
}

/// The zone the one card named `name` is in.
fn zone_of(s: &GameState, name: &str) -> Zone {
    let found: Vec<Zone> = ZONES.into_iter().filter(|z| !named_in(s, *z, name).is_empty()).collect();
    assert_eq!(found.len(), 1, "{name} is in {found:?}");
    found[0]
}

fn mana(s: &mut GameState, player: PlayerId, colors: &[ManaColor]) {
    for c in colors { s.player_mut(player).mana_pool.add(ManaUnit::plain(*c, NULL_OBJECT_ID)); }
}

/// The delayed abilities waiting: (source, controller, what each acts on).
fn waiting(s: &GameState) -> Vec<(ObjectId, PlayerId, Option<ObjectId>)> {
    s.delayed_triggers.iter().map(|t| (t.source, t.controller, t.affected)).collect()
}

// ---- casting ---------------------------------------------------------------

/// Exactly the mana of `name`'s printed cost, in the pool of `me`.
fn pay_for(s: &mut GameState, me: PlayerId, name: &str) {
    let card = reg().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let cost = reg().get(card).unwrap().base_characteristics.mana_cost.clone().unwrap_or_default();
    for pip in &cost.components {
        let (color, n) = match pip {
            Pip::Generic(n) => (ManaColor::Colorless, n.to_owned()),
            Pip::Colored(Color::White) => (ManaColor::White, 1),
            Pip::Colored(Color::Blue) => (ManaColor::Blue, 1),
            Pip::Colored(Color::Black) => (ManaColor::Black, 1),
            Pip::Colored(Color::Red) => (ManaColor::Red, 1),
            Pip::Colored(Color::Green) => (ManaColor::Green, 1),
            other => panic!("{name}: a {other:?} in the cost"),
        };
        mana(s, me, &vec![color; n as usize]);
    }
}

/// Does this cast or activation aim at `id` alone?
fn aims_at(targets: &[TargetChoice], id: ObjectId) -> bool {
    matches!(targets, [TargetChoice::Object(t)] | [TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(t))] if *t == id)
}

/// Player 0 casts `name` from hand, at `target` if it has one. Gives the
/// spell's id on the stack.
fn cast(mut s: GameState, name: &str, target: Option<ObjectId>) -> (GameState, ObjectId) {
    let card = put(&mut s, 0, Zone::Hand(0), name);
    pay_for(&mut s, 0, name);
    let before: Vec<ObjectId> = s.stack.iter().map(|e| e.id).collect();
    let s = act(s, name, |a| matches!(a, Action::CastSpell { object_id, targets, .. }
        if *object_id == card && target.is_none_or(|t| aims_at(&targets.targets, t))));
    let spell = s.stack.iter().find(|e| e.is_spell() && !before.contains(&e.id)).expect("the spell").id;
    (s, spell)
}

/// Player 0 destroys `victim` with a Murder, and what that triggers resolves.
fn murder(s: GameState, victim: ObjectId) -> GameState {
    resolve(cast(s, "Murder", Some(victim)).0)
}

/// The end step has begun: what triggers then is on the stack.
fn end_step_begins(s: GameState) -> GameState {
    ordered(until(s, "got to the end step", |s| s.turn.step == Step::End))
}

fn sacrifices(s: &GameState) -> usize {
    s.event_log.iter().filter(|e| matches!(e, GameEvent::Sacrifice { .. })).count()
}


/// The one asked for a target, by what triggered, takes `targets`, and the
/// ability resolves.
fn aimed(s: GameState, targets: &[ObjectId]) -> GameState {
    if s.pending_choice.is_none() { return s; }
    resolve(act(s, "the targets", |a| matches!(a, Action::SubmitResolutionChoice {
        response: ChoiceResponse::ChooseTargets { selection }, .. }
        if selection.targets.len() == targets.len()
            && targets.iter().all(|id| selection.targets.iter().any(|t| aims_at(std::slice::from_ref(t), *id))))))
}

/// The one card named `name` on the battlefield: a new object, not `old`.
fn back_as_a_new_object(s: &GameState, name: &str, old: ObjectId) -> ObjectId {
    let back = named_in(s, Zone::Battlefield, name);
    assert_eq!(back.len(), 1, "{name} is on the battlefield: it is in {:?}", zone_of(s, name));
    assert_ne!(back[0], old, "{name} came back as a new object");
    back[0]
}

// ---- "exile it, then return it" --------------------------------------------

/// Felidar Guardian's "exile another target permanent you control, then
/// return that card to the battlefield" returns the card as it resolves.
#[test]
fn a_card_exiled_by_a_triggered_ability_returns_at_once() {
    let mut s = board();
    let bears = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    let s = aimed(resolve(cast(s, "Felidar Guardian", None).0), &[bears]);
    assert!(s.stack.is_empty() && s.pending_choice.is_none());
    let back = back_as_a_new_object(&s, "Grizzly Bears", bears);
    assert_eq!(s.objects.get(back).unwrap().controller, 0);
    assert!(s.objects.objects_in_zone(Zone::Exile).next().is_none(), "nothing is left in exile");
}

/// Ruin Ghost's "exile target land you control, then return it" does, for an
/// activated ability.
#[test]
fn a_card_exiled_by_an_activated_ability_returns_at_once() {
    let mut s = board();
    let ghost = put(&mut s, 0, Zone::Battlefield, "Ruin Ghost");
    let land = put(&mut s, 0, Zone::Battlefield, "Plains");
    mana(&mut s, 0, &[ManaColor::White]);
    let s = resolve(act(s, "the ability at the Plains", |a| matches!(a,
        Action::ActivateAbility { source, targets, .. } if *source == ghost && aims_at(&targets.targets, land))));
    back_as_a_new_object(&s, "Plains", land);
}

/// Several targets: each "exile it, then return it" finds its own card. Don &
/// Leo exile an artifact and a creature and return both.
#[test]
fn each_of_two_exiled_cards_returns_at_once() {
    let mut s = board();
    put(&mut s, 0, Zone::Battlefield, "Don & Leo, Problem Solvers");
    let torpedo = put(&mut s, 0, Zone::Battlefield, "Thaumaton Torpedo");
    let bears = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    let s = until(s, "got to the end step's trigger", |s| s.pending_choice.is_some()
        || (s.turn.step == Step::End && !s.stack.is_empty()));
    let s = resolve(aimed(s, &[torpedo, bears]));
    assert_eq!(s.turn.step, Step::End);
    back_as_a_new_object(&s, "Thaumaton Torpedo", torpedo);
    back_as_a_new_object(&s, "Grizzly Bears", bears);
}

/// A token that has left the battlefield cannot come back (CR 111.8): the
/// Guardian exiles it and nothing returns.
#[test]
fn an_exiled_token_does_not_come_back() {
    let mut s = board();
    let token = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    s.objects.get_mut(token).unwrap().is_token = true;
    let s = aimed(resolve(cast(s, "Felidar Guardian", None).0), &[token]);
    assert!(s.stack.is_empty() && s.pending_choice.is_none());
    for zone in ZONES {
        assert!(named_in(&s, zone, "Grizzly Bears").is_empty(), "the token is gone, not in {zone:?}");
    }
}

// ---- "return it at the beginning of the next end step" ---------------------

/// Flickerwisp's delayed return finds the card in exile and returns it under
/// its owner's control, also when Flickerwisp has died before the end step.
#[test]
fn the_end_step_return_finds_the_card_in_exile() {
    for wisp_dies in [false, true] {
        let mut s = board();
        let giant = put(&mut s, 1, Zone::Battlefield, "Hill Giant");
        let s = aimed(resolve(cast(s, "Flickerwisp", None).0), &[giant]);
        let wisp = named_in(&s, Zone::Battlefield, "Flickerwisp")[0];
        let exiled = named_in(&s, Zone::Exile, "Hill Giant");
        assert_eq!(exiled.len(), 1);
        assert_eq!(waiting(&s), vec![(wisp, 0, Some(exiled[0]))], "about the card in exile");

        let s = if wisp_dies { murder(s, wisp) } else { s };
        let s = resolve(end_step_begins(s));
        let back = back_as_a_new_object(&s, "Hill Giant", giant);
        assert_eq!(s.objects.get(back).unwrap().controller, 1, "under its owner's control (died first: {wisp_dies})");
    }
}

/// Several targets: Ghostly Flicker's two delayed returns are each about its
/// own card, and both come back.
#[test]
fn each_of_two_exiled_cards_returns_at_the_end_step() {
    let mut s = board();
    let bears = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    let giant = put(&mut s, 0, Zone::Battlefield, "Hill Giant");
    let card = put(&mut s, 0, Zone::Hand(0), "Ghostly Flicker");
    pay_for(&mut s, 0, "Ghostly Flicker");
    let s = act(s, "Ghostly Flicker at both", |a| matches!(a, Action::CastSpell { object_id, targets, .. }
        if *object_id == card && targets.targets.len() == 2
            && [bears, giant].iter().all(|id| targets.targets.contains(&TargetChoice::Object(*id)))));
    let spell = s.stack.iter().find(|e| e.is_spell()).expect("the spell").id;
    let s = resolve(s);
    let mut exiled = [named_in(&s, Zone::Exile, "Grizzly Bears"), named_in(&s, Zone::Exile, "Hill Giant")].concat();
    assert_eq!(exiled.len(), 2, "both are in exile");
    let mut about: Vec<ObjectId> = waiting(&s).into_iter().map(|(source, controller, affected)| {
        assert_eq!((source, controller), (spell, 0));
        affected.expect("about a card")
    }).collect();
    (exiled.sort(), about.sort());
    assert_eq!(about, exiled, "one delayed return about each card");

    let s = resolve(end_step_begins(s));
    back_as_a_new_object(&s, "Grizzly Bears", bears);
    back_as_a_new_object(&s, "Hill Giant", giant);
}

/// A permanent that exiles itself: Aetherling's "exile this creature. Return
/// it to the battlefield at the beginning of the next end step" returns it.
#[test]
fn a_permanent_that_exiled_itself_returns_at_the_end_step() {
    let mut s = board();
    let aetherling = put(&mut s, 0, Zone::Battlefield, "Aetherling");
    mana(&mut s, 0, &[ManaColor::Blue]);
    let s = resolve(act(s, "the first ability", |a| matches!(a,
        Action::ActivateAbility { source, ability_index: 0, .. } if *source == aetherling)));
    let exiled = named_in(&s, Zone::Exile, "Aetherling");
    assert_eq!(exiled.len(), 1);
    assert_eq!(waiting(&s), vec![(aetherling, 0, Some(exiled[0]))], "its own, about the card in exile");
    let s = resolve(end_step_begins(s));
    back_as_a_new_object(&s, "Aetherling", aetherling);
}

// ---- a card returned to the battlefield ------------------------------------

/// Footsteps of the Goryo: the creature card it returns is found on the
/// battlefield, and that creature is sacrificed at the next end step.
#[test]
fn a_returned_creature_is_sacrificed_at_the_end_step() {
    let mut s = board();
    let card = put(&mut s, 0, Zone::Graveyard(0), "Grizzly Bears");
    let (s, spell) = cast(s, "Footsteps of the Goryo", Some(card));
    let s = resolve(s);
    let bears = back_as_a_new_object(&s, "Grizzly Bears", card);
    assert_eq!(waiting(&s), vec![(spell, 0, Some(bears))], "the spell's, about the creature");
    let s = resolve(end_step_begins(s));
    assert_eq!(zone_of(&s, "Grizzly Bears"), Zone::Graveyard(0));
    assert_eq!(sacrifices(&s), 1);
}

/// Puppeteer Clique: the creature it takes from a graveyard is exiled at the
/// next end step.
#[test]
fn a_returned_creature_is_exiled_at_the_end_step() {
    let mut s = board();
    let card = put(&mut s, 1, Zone::Graveyard(1), "Grizzly Bears");
    let s = aimed(resolve(cast(s, "Puppeteer Clique", None).0), &[card]);
    let clique = named_in(&s, Zone::Battlefield, "Puppeteer Clique")[0];
    let bears = back_as_a_new_object(&s, "Grizzly Bears", card);
    assert_eq!(waiting(&s), vec![(clique, 0, Some(bears))]);
    let s = resolve(end_step_begins(s));
    assert_eq!(zone_of(&s, "Grizzly Bears"), Zone::Exile);
}

// ---- an Aura that returns --------------------------------------------------

/// Glimmerpoint Stag exiles an Aura, and every creature is gone by the end
/// step: the Aura has nothing to enchant and stays in exile (CR 303.4g).
/// With a creature left it leaves exile.
///
/// What it then enchants is its controller's choice (CR 303.4f), which the
/// engine does not offer: the Aura enters attached to nothing and is put
/// into its owner's graveyard. Only that it left exile is asserted.
#[test]
fn a_returning_aura_with_nothing_to_enchant_stays_in_exile() {
    for creature_left in [false, true] {
        let mut s = board();
        let bears = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
        let pacifism = put(&mut s, 1, Zone::Battlefield, "Pacifism");
        s.objects.get_mut(pacifism).unwrap().attached_to = Some(bears);
        s.objects.get_mut(bears).unwrap().attachments.push(pacifism);
        let s = aimed(resolve(cast(s, "Glimmerpoint Stag", None).0), &[pacifism]);
        let stag = named_in(&s, Zone::Battlefield, "Glimmerpoint Stag")[0];
        let exiled = named_in(&s, Zone::Exile, "Pacifism");
        assert_eq!(exiled.len(), 1);
        assert_eq!(waiting(&s), vec![(stag, 0, Some(exiled[0]))]);

        let s = murder(s, bears);
        let s = if creature_left { s } else { murder(s, stag) };
        let s = resolve(end_step_begins(s));
        assert!(s.stack.is_empty() && waiting(&s).is_empty(), "the delayed return resolved");
        if creature_left {
            assert_ne!(zone_of(&s, "Pacifism"), Zone::Exile, "there is a creature to enchant");
        } else {
            assert_eq!(named_in(&s, Zone::Exile, "Pacifism"), exiled, "the same card, still in exile");
        }
    }
}
