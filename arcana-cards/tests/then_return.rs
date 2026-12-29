// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5oa: "exile it, then return it" returns the card as the spell or
//! ability resolves.
//!
//! Thirteen cards that print "then return" were written as a return at the
//! beginning of the next end step, because a return in the same resolution
//! could not find the card by the id it had before exile. The engine finds
//! it now (CR 400.7j, `moved_this_resolution.rs`), and the files say what
//! the cards say. Each is played here through its resolution. Impounding
//! Lot-Bot, which exiles until it leaves the battlefield (CR 610.3), is
//! played too.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::mana::ManaCostComponent as Pip;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{Color, CounterKind, ManaColor, PlayerId};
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


fn yes_or_no(s: GameState, yes: bool) -> GameState {
    resolve(act(s, "a yes or no", |a| matches!(a,
        Action::SubmitResolutionChoice { response: ChoiceResponse::YesNo { answer }, .. } if *answer == yes)))
}

/// The card is back as a new object, nothing is in exile, and no delayed
/// ability is waiting for an end step.
fn returned_at_once(s: &GameState, name: &str, old: ObjectId) -> ObjectId {
    assert!(s.stack.is_empty() && s.pending_choice.is_none(), "{name}: resolved");
    assert!(s.objects.objects_in_zone(Zone::Exile).next().is_none(), "{name}: nothing is in exile");
    assert!(waiting(s).is_empty(), "{name}: nothing waits for the end step");
    back_as_a_new_object(s, name, old)
}

// ---- the spells -------------------------------------------------------------

/// Each one-target spell exiles the creature and returns it as it resolves,
/// in the turn's first main phase.
#[test]
fn the_spells_return_the_card_as_they_resolve() {
    for spell in ["Cloudshift", "Justiciar's Portal", "Flicker of Fate", "Splash Portal", "Essence Flux",
                  "Now You See Me . . .", "Brokers' Safeguard"] {
        let mut s = board();
        let bears = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
        s.objects.get_mut(bears).unwrap().status.tapped = true;
        let s = resolve(cast(s, spell, Some(bears)).0);
        assert_eq!(s.turn.step, Step::Main, "{spell}");
        let back = returned_at_once(&s, "Grizzly Bears", bears);
        let back = s.objects.get(back).unwrap();
        assert!(!back.status.tapped && back.controller == 0, "{spell}: a new permanent, untapped");
    }
}

/// "Under your control" and "under its owner's control" part ways for a
/// creature you control and another player owns.
#[test]
fn a_borrowed_creature_returns_to_the_player_the_card_names() {
    for (spell, to) in [("Cloudshift", 0), ("Essence Flux", 1), ("Flicker of Fate", 1)] {
        let mut s = board();
        let bears = put(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
        s.objects.get_mut(bears).unwrap().controller = 0;
        let s = resolve(cast(s, spell, Some(bears)).0);
        let back = returned_at_once(&s, "Grizzly Bears", bears);
        let back = s.objects.get(back).unwrap();
        assert_eq!((back.owner, back.controller), (1, to), "{spell}");
    }
}

/// Ghostly Flicker and Displace exile two and return both.
#[test]
fn two_targets_both_return() {
    for (spell, to) in [("Ghostly Flicker", 0), ("Displace", 1)] {
        let mut s = board();
        let bears = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
        let giant = put(&mut s, 1, Zone::Battlefield, "Hill Giant");
        s.objects.get_mut(giant).unwrap().controller = 0;
        let card = put(&mut s, 0, Zone::Hand(0), spell);
        pay_for(&mut s, 0, spell);
        let s = resolve(act(s, spell, |a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == card && targets.targets.len() == 2
                && [bears, giant].iter().all(|id| targets.targets.contains(&TargetChoice::Object(*id))))));
        returned_at_once(&s, "Grizzly Bears", bears);
        let back = returned_at_once(&s, "Hill Giant", giant);
        assert_eq!(s.objects.get(back).unwrap().controller, to, "{spell}: the borrowed Giant");
    }
}

/// Displace says "up to two": one target is a legal cast.
#[test]
fn displace_with_one_target() {
    let mut s = board();
    let bears = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    let card = put(&mut s, 0, Zone::Hand(0), "Displace");
    pay_for(&mut s, 0, "Displace");
    let s = resolve(act(s, "Displace at one", |a| matches!(a, Action::CastSpell { object_id, targets, .. }
        if *object_id == card && aims_at(&targets.targets, bears))));
    returned_at_once(&s, "Grizzly Bears", bears);
}

/// Two creatures returned by one spell each see the other enter: two
/// Distinguished Conjurers gain their controller 1 life each.
#[test]
fn two_returned_creatures_see_each_other_enter() {
    let mut s = board();
    let one = put(&mut s, 0, Zone::Battlefield, "Distinguished Conjurer");
    let two = put(&mut s, 0, Zone::Battlefield, "Distinguished Conjurer");
    let life = s.player(0).life;
    let card = put(&mut s, 0, Zone::Hand(0), "Displace");
    pay_for(&mut s, 0, "Displace");
    let s = resolve(act(s, "Displace at both", |a| matches!(a, Action::CastSpell { object_id, targets, .. }
        if *object_id == card && targets.targets.len() == 2
            && [one, two].iter().all(|id| targets.targets.contains(&TargetChoice::Object(*id))))));
    assert_eq!(named_in(&s, Zone::Battlefield, "Distinguished Conjurer").len(), 2);
    assert_eq!(s.player(0).life, life + 2);
}

// ---- the abilities ----------------------------------------------------------

/// Nephalia Smuggler returns the card under your control, Distinguished
/// Conjurer under its owner's, and the Conjurer sees it enter.
#[test]
fn the_activated_abilities_return_the_card_as_they_resolve() {
    for (name, cost, to, gain) in [
        ("Nephalia Smuggler", vec![ManaColor::Colorless, ManaColor::Colorless, ManaColor::Colorless, ManaColor::Blue], 0, 0),
        ("Distinguished Conjurer", vec![ManaColor::Colorless, ManaColor::Colorless, ManaColor::Colorless, ManaColor::Colorless, ManaColor::White], 1, 0),
    ] {
        let mut s = board();
        let it = put(&mut s, 0, Zone::Battlefield, name);
        let bears = put(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
        s.objects.get_mut(bears).unwrap().controller = 0;
        mana(&mut s, 0, &cost);
        let life = s.player(0).life;
        let s = resolve(act(s, "the ability at the Bears", |a| matches!(a,
            Action::ActivateAbility { source, targets, .. } if *source == it && aims_at(&targets.targets, bears))));
        let back = returned_at_once(&s, "Grizzly Bears", bears);
        assert_eq!(s.objects.get(back).unwrap().controller, to, "{name}");
        // The Bears came back under another player's control: no life.
        assert_eq!(s.player(0).life, life + gain, "{name}");
    }
}

/// Distinguished Conjurer flickering a creature of its controller's gains
/// that player 1 life as the creature enters.
#[test]
fn distinguished_conjurer_sees_the_creature_it_returned() {
    let mut s = board();
    let conjurer = put(&mut s, 0, Zone::Battlefield, "Distinguished Conjurer");
    let bears = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    mana(&mut s, 0, &[ManaColor::Colorless, ManaColor::Colorless, ManaColor::Colorless, ManaColor::Colorless, ManaColor::White]);
    let life = s.player(0).life;
    let s = resolve(act(s, "the ability at the Bears", |a| matches!(a,
        Action::ActivateAbility { source, targets, .. } if *source == conjurer && aims_at(&targets.targets, bears))));
    returned_at_once(&s, "Grizzly Bears", bears);
    assert_eq!(s.player(0).life, life + 1);
}

/// Soulherder asks as its ability resolves. Yes: the creature is exiled and
/// returned in that end step, and Soulherder gets its counter for the exile.
/// No: nothing moves.
#[test]
fn soulherder_asks_then_returns_the_card_in_the_same_end_step() {
    for yes in [true, false] {
        let mut s = board();
        let herder = put(&mut s, 0, Zone::Battlefield, "Soulherder");
        let bears = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
        let s = until(s, "got to the end step's trigger", |s| s.pending_choice.is_some()
            || (s.turn.step == Step::End && !s.stack.is_empty()));
        let s = aimed(s, &[bears]);
        assert!(s.pending_choice.is_some(), "asked whether to exile it");
        let s = yes_or_no(s, yes);
        assert_eq!(s.turn.step, Step::End);
        let counters = s.objects.get(herder).unwrap().count_counters(CounterKind::PlusOnePlusOne);
        if yes {
            returned_at_once(&s, "Grizzly Bears", bears);
            assert_eq!(counters, 1);
        } else {
            assert!(s.objects.get(bears).is_some_and(|o| o.zone == Zone::Battlefield), "the Bears stayed");
            assert_eq!(counters, 0);
        }
    }
}

/// Xho Cai's flurry: the second spell of the turn exiles the target and
/// returns it at once, with the spell that triggered it still on the stack.
#[test]
fn xho_cai_returns_the_card_on_the_second_spell() {
    let mut s = board();
    put(&mut s, 0, Zone::Battlefield, "Xho Cai, Flickering Talon");
    let giant = put(&mut s, 0, Zone::Battlefield, "Hill Giant");
    // The ability triggers on every spell and does nothing but on the
    // second, so the first asks for its target too; none is given.
    let s = resolve(aimed(ordered(cast(s, "Grizzly Bears", None).0), &[]));
    assert!(named_in(&s, Zone::Battlefield, "Hill Giant") == vec![giant], "nothing on the first spell");
    let (s, second) = cast(s, "Grizzly Bears", None);
    let s = act(ordered(s), "the Giant as the target", |a| matches!(a, Action::SubmitResolutionChoice {
        response: ChoiceResponse::ChooseTargets { selection }, .. } if aims_at(&selection.targets, giant)));
    let mut s = ordered(s);
    while s.stack.len() > 1 { s = act(s, "a pass", |a| a.is_pass()); }
    assert!(s.stack.iter().any(|e| e.id == second), "the second spell is still on the stack");
    back_as_a_new_object(&s, "Hill Giant", giant);
    assert!(s.objects.objects_in_zone(Zone::Exile).next().is_none() && waiting(&s).is_empty());
}

// ---- Impounding Lot-Bot -----------------------------------------------------

/// Impounding Lot-Bot asks; on a yes the artifact is exiled until the Lot-Bot
/// leaves the battlefield, and returns then under its owner's control. On a
/// no it stays.
#[test]
fn impounding_lot_bot_exiles_until_it_leaves() {
    for yes in [true, false] {
        let mut s = board();
        let torpedo = put(&mut s, 1, Zone::Battlefield, "Thaumaton Torpedo");
        let s = aimed(resolve(cast(s, "Impounding Lot-Bot", None).0), &[torpedo]);
        assert!(s.pending_choice.is_some(), "asked");
        let s = yes_or_no(s, yes);
        let bot = named_in(&s, Zone::Battlefield, "Impounding Lot-Bot")[0];
        if !yes {
            assert!(s.objects.get(torpedo).is_some_and(|o| o.zone == Zone::Battlefield));
            continue;
        }
        assert_eq!(zone_of(&s, "Thaumaton Torpedo"), Zone::Exile);
        assert!(waiting(&s).is_empty(), "no delayed ability: the exile has a duration");
        // It is still in exile after an end step has come and gone.
        let turn = s.turn.turn_number;
        let s = until(s, "got to the next turn's main phase", |s| s.turn.turn_number > turn
            && s.turn.step == Step::Main && s.turn.phase == Phase::PreCombatMain);
        assert_eq!(zone_of(&s, "Thaumaton Torpedo"), Zone::Exile);
        // Player 1's turn: player 0 is given priority to cast the Murder.
        let mut s = s;
        s.priority.give_to(0);
        s.turn.active_player = 0;
        let s = murder(s, bot);
        let back = back_as_a_new_object(&s, "Thaumaton Torpedo", torpedo);
        assert_eq!(s.objects.get(back).unwrap().controller, 1);
    }
}
