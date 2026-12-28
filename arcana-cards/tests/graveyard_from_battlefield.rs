// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5mm: "When this is put into a graveyard from the battlefield" on a
//! permanent that is not a creature.
//!
//! The engine announces a death for creatures and planeswalkers only, so an
//! artifact, enchantment or land that wrote the sentence as "when this dies"
//! never triggered, and the Auras that return to their owner's hand left the
//! sentence out. Each card of the table below triggers once when it is
//! destroyed or sacrificed, and when what it enchants goes first; it does not
//! trigger when it is exiled or returned to a hand; and what it prints then
//! happens.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::effects::Effect;
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::events::{GameEvent, MoveCause};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::{ManaCost, ManaCostComponent as Pip, ManaUnit};
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::TargetChoice;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{Color, ManaColor, PlayerId, TypeLine};
use arcana_core::zones::Zone;

fn reg() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn put(s: &mut GameState, player: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let id = s.allocate_object_id();
    let card = reg().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    s.objects.insert(instantiate_card_object(reg(), id, player, zone, card));
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

/// `name` on the battlefield with its printed statics and without its enters
/// trigger, so a card that prints "enters or is put into a graveyard" has
/// done nothing yet.
fn enter(s: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let id = put(s, player, Zone::Battlefield, name);
    s.install_printed_statics(id);
    id
}

/// The main phase of `me`. Each player's library is three Forests, a Plains
/// and a Forest, from the top.
fn board(me: PlayerId) -> GameState {
    let mut s = GameState::new(2, 1);
    s.turn.active_player = me;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(me);
    for p in 0..2 {
        for land in ["Forest", "Forest", "Forest", "Plains", "Forest"] { put(&mut s, p, Zone::Library(p), land); }
    }
    s
}

fn attach(s: &mut GameState, aura: ObjectId, to: ObjectId) {
    Effect::Attach { equipment_or_aura: aura, target: to }.execute(s);
    assert_eq!(s.objects.get(aura).unwrap().attached_to, Some(to), "attached");
}

fn act(s: GameState, what: &str, want: impl Fn(&Action) -> bool) -> GameState {
    let legal = legal_actions(&s, reg());
    let action = legal.iter().find(|a| want(a))
        .unwrap_or_else(|| panic!("no {what}; pending {:?}; legal {legal:?}", s.pending_choice.as_ref().map(|c| &c.kind)))
        .clone();
    step(s, action, reg()).0
}

fn pass(s: GameState) -> GameState { act(s, "a pass", |a| a.is_pass()) }

fn says(a: &Action, yes: bool) -> bool {
    matches!(a, Action::SubmitResolutionChoice { response: ChoiceResponse::YesNo { answer }, .. } if *answer == yes)
}

/// Players pass, say yes to a "may" and answer anything else they are asked
/// with the first answer, until the stack is empty and nobody is asked
/// anything.
fn settle(mut s: GameState) -> GameState {
    for _ in 0..40 {
        if s.stack.is_empty() && s.pending_choice.is_none() { return s; }
        s = if legal_actions(&s, reg()).iter().any(|a| says(a, true)) {
            act(s, "a yes", |a| says(a, true))
        } else if s.pending_choice.is_some() {
            act(s, "an answer", |a| !a.is_pass() && !matches!(a, Action::Concede))
        } else {
            pass(s)
        };
    }
    panic!("never settled: {:?}", s.stack);
}

/// Exactly the mana of `cost`, in the pool of `me`.
fn pay_for(s: &mut GameState, me: PlayerId, cost: &str) {
    for pip in &ManaCost::parse(cost).expect("a cost").components {
        let (color, n) = match pip {
            Pip::Generic(n) => (ManaColor::Colorless, *n),
            Pip::Colored(Color::Black) => (ManaColor::Black, 1),
            Pip::Colored(Color::Blue) => (ManaColor::Blue, 1),
            Pip::Colored(Color::White) => (ManaColor::White, 1),
            Pip::Colored(Color::Red) => (ManaColor::Red, 1),
            Pip::Colored(Color::Green) => (ManaColor::Green, 1),
            other => panic!("not paid for here: {other:?}"),
        };
        for _ in 0..n { s.player_mut(me).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID)); }
    }
}

/// `me` casts `name` from hand at `at`, once they have priority, and players
/// pass until it has resolved: what it triggered is on the stack.
fn cast(mut s: GameState, me: PlayerId, name: &str, cost: &str, at: ObjectId) -> GameState {
    let spell = put(&mut s, me, Zone::Hand(me), name);
    pay_for(&mut s, me, cost);
    let is_cast = |a: &Action| matches!(a, Action::CastSpell { object_id, targets, .. }
        if *object_id == spell && targets.targets == [TargetChoice::Object(at)]);
    // The other player has priority: they pass it.
    if !legal_actions(&s, reg()).iter().any(is_cast) { s = pass(s); }
    s = act(s, "the spell", is_cast);
    // The card is a new object on the stack.
    let on_stack = s.stack.last().expect("the spell").id;
    for _ in 0..4 {
        if !s.stack.iter().any(|e| e.id == on_stack) { return s; }
        s = pass(s);
    }
    panic!("{name} never resolved: {:?}", s.stack);
}

/// The cards or tokens named `name` in `zone`.
fn of(s: &GameState, zone: Zone, name: &str) -> Vec<ObjectId> {
    let name = reg().interner().lookup(name).unwrap_or_else(|| panic!("no card names {name}"));
    s.objects.objects_in_zone(zone).filter(|o| o.characteristics.name == name).map(|o| o.id).collect()
}

fn library(s: &GameState, p: PlayerId) -> usize { s.player(p).library_top_to_bottom.len() }

/// The triggered abilities of `source` on the stack.
fn triggers(s: &GameState, source: ObjectId) -> usize {
    s.stack.iter().filter(|e| e.is_triggered() && e.source == source).count()
}

// ---------------------------------------------------------------------------
// The table
// ---------------------------------------------------------------------------

/// What the card is put onto.
#[derive(Clone, Copy, PartialEq)]
enum On { Nothing, Creature, Artifact }

/// What the ability does when it resolves.
#[derive(Clone, Copy, Debug)]
enum Pays {
    /// The card returns to its owner's hand.
    Hand,
    Draws(usize),
    /// Draws a card and loses 1 life.
    DrawsAndLoses,
    /// So many tokens of the name.
    Makes(&'static str, usize),
    /// Finds a Plains, onto the battlefield tapped.
    Plains,
    /// Finds a basic land, into the hand.
    Finds,
    /// Discovers: the creature card on top of the library leaves it.
    Discovers,
    /// Asks whether to pay.
    Asks,
}

const CARDS: &[(&str, On, Pays)] = &[
    // Written as "when this dies", which no artifact, enchantment or land does.
    ("Ichor Wellspring", On::Nothing, Pays::Draws(1)),
    ("Mycosynth Wellspring", On::Nothing, Pays::Finds),
    ("Flagstones of Trokair", On::Nothing, Pays::Plains),
    ("Hatching Plans", On::Nothing, Pays::Draws(3)),
    ("Mephitic Draught", On::Nothing, Pays::DrawsAndLoses),
    ("Prized Statue", On::Nothing, Pays::Makes("Treasure", 1)),
    ("Glistening Oil", On::Creature, Pays::Hand),
    ("Eye of Nidhogg", On::Creature, Pays::Hand),
    ("Gods' Eye, Gate to the Reikai", On::Nothing, Pays::Makes("Spirit", 1)),
    ("Dunes of the Dead", On::Nothing, Pays::Makes("Zombie", 1)),
    ("Servo Schematic", On::Nothing, Pays::Makes("Servo", 1)),
    ("Nimblewright Schematic", On::Nothing, Pays::Makes("Construct", 1)),
    // The sentence was left out.
    ("Rancor", On::Creature, Pays::Hand),
    ("Brilliant Halo", On::Creature, Pays::Hand),
    ("Cessation", On::Creature, Pays::Hand),
    ("Despondency", On::Creature, Pays::Hand),
    ("Fallen Ideal", On::Creature, Pays::Hand),
    ("Fiery Mantle", On::Creature, Pays::Hand),
    ("Launch", On::Creature, Pays::Hand),
    ("Sluggishness", On::Creature, Pays::Hand),
    ("Sleeper's Guile", On::Creature, Pays::Hand),
    ("Undying Rage", On::Creature, Pays::Hand),
    ("Aspect of Mongoose", On::Creature, Pays::Hand),
    ("Giant Inheritance", On::Creature, Pays::Hand),
    ("Audacity", On::Creature, Pays::Draws(1)),
    ("Demonic Ruckus", On::Creature, Pays::Draws(1)),
    ("Reach for the Sky", On::Creature, Pays::Draws(1)),
    ("Mantle of the Wolf", On::Creature, Pays::Makes("Wolf", 2)),
    ("Zoetic Glyph", On::Artifact, Pays::Discovers),
    // Written for any way off the battlefield.
    ("Bitter Chill", On::Creature, Pays::Asks),
    // Written by hand, and right.
    ("Chromatic Star", On::Nothing, Pays::Draws(1)),
    ("Nutrient Block", On::Nothing, Pays::Draws(1)),
    ("Fire Nation Warship", On::Nothing, Pays::Makes("Clue", 1)),
];

/// How a permanent leaves.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Leaves { Destroyed, Sacrificed, Exiled, Returned }

fn leave(s: &mut GameState, id: ObjectId, how: Leaves) {
    match how {
        Leaves::Destroyed => Effect::DestroyPermanent { target: id },
        Leaves::Sacrificed => Effect::SacrificePermanent { target: id },
        Leaves::Exiled => Effect::ExilePermanent { target: id },
        Leaves::Returned => Effect::ReturnToHand { target: id },
    }.execute(s);
    assert!(s.objects.get(id).is_none(), "{how:?}: it left the battlefield");
}

/// The card under the control of `me`, on what it goes on, which is theirs
/// too. A creature card tops the library of `me` for the card that discovers.
fn with(me: PlayerId, name: &str, on: On, pays: Pays) -> (GameState, ObjectId, Option<ObjectId>) {
    let mut s = board(me);
    if matches!(pays, Pays::Discovers) {
        let bears = put(&mut s, me, Zone::Library(me), "Grizzly Bears");
        let library = &mut s.player_mut(me).library_top_to_bottom;
        library.retain(|id| *id != bears);
        library.insert(0, bears);
    }
    let host = match on {
        On::Nothing => None,
        On::Creature => Some(put(&mut s, me, Zone::Battlefield, "Hill Giant")),
        On::Artifact => Some(put(&mut s, me, Zone::Battlefield, "Sol Ring")),
    };
    let card = enter(&mut s, me, name);
    if let Some(host) = host { attach(&mut s, card, host); }
    (s, card, host)
}

/// What `pays` promises, between the ability going on the stack and the
/// stack emptying.
fn paid(name: &str, me: PlayerId, pays: Pays, before: &GameState, after: &GameState) -> Result<(), String> {
    let drawn = library(before, me) - library(after, me);
    let hand = after.zone_count(Zone::Hand(me)) as i64 - before.zone_count(Zone::Hand(me)) as i64;
    let ok = match pays {
        Pays::Hand => of(after, Zone::Hand(me), name).len() == 1 && of(after, Zone::Graveyard(me), name).is_empty(),
        Pays::Draws(n) => drawn == n && hand == n as i64,
        Pays::DrawsAndLoses => drawn == 1 && after.player(me).life == before.player(me).life - 1,
        Pays::Makes(token, n) => of(after, Zone::Battlefield, token).len() == n,
        Pays::Plains => {
            let plains = of(after, Zone::Battlefield, "Plains");
            plains.len() == 1 && after.objects.get(plains[0]).is_some_and(|o| o.is_tapped() && o.controller == me)
        }
        Pays::Finds => drawn == 1 && hand == 1,
        Pays::Discovers => of(after, Zone::Library(me), "Grizzly Bears").is_empty()
            && of(before, Zone::Library(me), "Grizzly Bears").len() == 1,
        Pays::Asks => unreachable!("read where it is asked"),
    };
    if ok { Ok(()) } else { Err(format!("{name}, seat {me}: not {pays:?} (drawn {drawn}, hand {hand:+})")) }
}

/// Each card of the table, destroyed or sacrificed by itself: one trigger,
/// and what it prints happens.
#[test]
fn it_triggers_once_when_it_is_put_into_a_graveyard() {
    let mut wrong = Vec::new();
    for &(name, on, pays) in CARDS {
        for me in 0..2 {
            for how in [Leaves::Destroyed, Leaves::Sacrificed] {
                // Nutrient Block is indestructible.
                if name == "Nutrient Block" && how == Leaves::Destroyed { continue; }
                let (mut s, card, _) = with(me, name, on, pays);
                leave(&mut s, card, how);
                let s = pass(s);
                if triggers(&s, card) != 1 || s.stack.len() != 1 {
                    wrong.push(format!("{name}, seat {me}, {how:?}: {} triggers of its own, {} on the stack", triggers(&s, card), s.stack.len()));
                    continue;
                }
                if s.stack[0].controller != me { wrong.push(format!("{name}, seat {me}: controlled by {}", s.stack[0].controller)); }
                if matches!(pays, Pays::Asks) {
                    let mut asked = s;
                    for _ in 0..4 {
                        if asked.pending_choice.is_some() { break; }
                        asked = pass(asked);
                    }
                    if asked.pending_choice.is_none() { wrong.push(format!("{name}, seat {me}, {how:?}: nobody is asked")); }
                    continue;
                }
                let after = settle(s.clone());
                if let Err(e) = paid(name, me, pays, &s, &after) { wrong.push(format!("{e}, {how:?}")); }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// Exiled, or returned to its owner's hand, no card of the table triggers.
#[test]
fn it_does_not_trigger_when_it_is_exiled_or_returned_to_a_hand() {
    let mut wrong = Vec::new();
    for &(name, on, pays) in CARDS {
        for me in 0..2 {
            for how in [Leaves::Exiled, Leaves::Returned] {
                let (mut s, card, _) = with(me, name, on, pays);
                leave(&mut s, card, how);
                let s = pass(s);
                if !s.stack.is_empty() || s.pending_choice.is_some() {
                    wrong.push(format!("{name}, seat {me}, {how:?}: {} on the stack", s.stack.len()));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// An Aura of the table whose creature or artifact is destroyed follows it
/// as a state-based action, and triggers then.
#[test]
fn an_aura_triggers_when_what_it_enchants_goes_first() {
    let mut wrong = Vec::new();
    for &(name, on, pays) in CARDS {
        if on == On::Nothing { continue; }
        for me in 0..2 {
            let (mut s, card, host) = with(me, name, on, pays);
            leave(&mut s, host.expect("it is on something"), Leaves::Destroyed);
            let s = pass(s);
            if !of(&s, Zone::Battlefield, name).is_empty() { wrong.push(format!("{name}, seat {me}: still on the battlefield")); continue; }
            if triggers(&s, card) != 1 || s.stack.len() != 1 {
                wrong.push(format!("{name}, seat {me}: {} triggers of its own, {} on the stack", triggers(&s, card), s.stack.len()));
                continue;
            }
            if matches!(pays, Pays::Asks) { continue; }
            let after = settle(s.clone());
            if let Err(e) = paid(name, me, pays, &s, &after) { wrong.push(e); }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

// ---------------------------------------------------------------------------
// Played through
// ---------------------------------------------------------------------------

/// Rancor is cast on a creature and the creature is murdered: Rancor goes to
/// the graveyard with it and returns to its owner's hand.
#[test]
fn the_host_dies_and_rancor_returns() {
    let mut s = board(0);
    let giant = put(&mut s, 0, Zone::Battlefield, "Hill Giant");
    let s = settle(cast(s, 0, "Rancor", "{G}", giant));
    assert_eq!(s.objects.get(of(&s, Zone::Battlefield, "Rancor")[0]).unwrap().attached_to, Some(giant));
    let s = cast(s, 1, "Murder", "{1}{B}{B}", giant);
    assert_eq!((of(&s, Zone::Graveyard(0), "Rancor").len(), s.stack.len()), (1, 1), "Rancor is in the graveyard, its trigger on the stack");
    let s = settle(s);
    assert_eq!(of(&s, Zone::Hand(0), "Rancor").len(), 1);
    assert_eq!((of(&s, Zone::Graveyard(0), "Rancor").len(), of(&s, Zone::Graveyard(0), "Hill Giant").len()), (0, 1));
}

/// Rancor is destroyed by itself and returns; the creature stays.
#[test]
fn rancor_destroyed_alone_returns() {
    let mut s = board(0);
    let giant = put(&mut s, 0, Zone::Battlefield, "Hill Giant");
    let s = settle(cast(s, 0, "Rancor", "{G}", giant));
    let rancor = of(&s, Zone::Battlefield, "Rancor")[0];
    let s = cast(s, 1, "Disenchant", "{1}{W}", rancor);
    assert_eq!(triggers(&s, rancor), 1);
    let s = settle(s);
    assert_eq!(of(&s, Zone::Hand(0), "Rancor").len(), 1);
    assert!(s.objects.get(giant).is_some_and(|o| o.zone.is_battlefield()));
}

/// The Aura's controller controls the trigger, and the card goes to its
/// owner's hand: player 1's Rancor that player 0 controls.
#[test]
fn it_returns_to_its_owners_hand_when_another_player_controlled_it() {
    let mut s = board(0);
    let giant = put(&mut s, 0, Zone::Battlefield, "Hill Giant");
    let rancor = enter(&mut s, 1, "Rancor");
    attach(&mut s, rancor, giant);
    Effect::ChangeControl { target: rancor, new_controller: 0 }.execute(&mut s);
    let held = s.objects.get(rancor).unwrap();
    assert_eq!((held.owner, held.controller), (1, 0));
    let s = cast(s, 1, "Disenchant", "{1}{W}", rancor);
    assert_eq!(of(&s, Zone::Graveyard(1), "Rancor").len(), 1, "in its owner's graveyard");
    assert_eq!((triggers(&s, rancor), s.stack[0].controller), (1, 0), "the trigger is its controller's");
    let s = settle(s);
    assert_eq!((of(&s, Zone::Hand(1), "Rancor").len(), of(&s, Zone::Hand(0), "Rancor").len()), (1, 0));
}

/// Exiled or returned by a spell, neither Rancor nor Ichor Wellspring
/// triggers.
#[test]
fn exiled_or_bounced_by_a_spell_nothing_triggers() {
    for (spell, cost, to) in [("Utter End", "{2}{W}{B}", Zone::Exile), ("Boomerang", "{U}{U}", Zone::Hand(0))] {
        let mut s = board(0);
        let giant = put(&mut s, 0, Zone::Battlefield, "Hill Giant");
        let rancor = enter(&mut s, 0, "Rancor");
        attach(&mut s, rancor, giant);
        let well = enter(&mut s, 0, "Ichor Wellspring");
        let drawn = library(&s, 0);
        for card in [rancor, well] {
            s = cast(s, 1, spell, cost, card);
            assert!(s.stack.is_empty() && s.pending_choice.is_none(), "{spell}: nothing triggered");
        }
        assert_eq!((of(&s, to, "Rancor").len(), of(&s, to, "Ichor Wellspring").len()), (1, 1), "{spell}");
        assert_eq!(library(&s, 0), drawn, "{spell}: no card drawn");
    }
}

/// Ichor Wellspring made a creature dies, which the engine announces as a
/// death too: it triggers once.
#[test]
fn an_animated_artifact_that_dies_triggers_once() {
    let mut s = board(0);
    let well = enter(&mut s, 0, "Ichor Wellspring");
    let s = settle(cast(s, 0, "Ensoul Artifact", "{1}{U}", well));
    let types = s.compute_characteristics(well).expect("on the battlefield").types.0;
    assert!(types & TypeLine::CREATURE != 0 && types & TypeLine::ARTIFACT != 0, "an artifact creature");
    let drawn = library(&s, 0);
    let s = cast(s, 1, "Murder", "{1}{B}{B}", well);
    assert!(s.event_log.iter().any(|e| matches!(e, GameEvent::Dies { object_id } if *object_id == well)), "it died");
    assert_eq!((triggers(&s, well), s.stack.len()), (1, 1), "one trigger");
    let s = settle(s);
    assert_eq!(drawn - library(&s, 0), 1, "one card");
}

/// The card leaves the graveyard while the trigger is on the stack: it stays
/// where it went. Back in the graveyard it is a new object, and stays too.
#[test]
fn a_card_that_has_left_the_graveyard_stays_where_it_is() {
    for back in [false, true] {
        let mut s = board(0);
        let giant = put(&mut s, 0, Zone::Battlefield, "Hill Giant");
        let rancor = enter(&mut s, 0, "Rancor");
        attach(&mut s, rancor, giant);
        let mut s = cast(s, 1, "Disenchant", "{1}{W}", rancor);
        assert_eq!(triggers(&s, rancor), 1);
        Effect::ExileFromGraveyard { target: of(&s, Zone::Graveyard(0), "Rancor")[0] }.execute(&mut s);
        let mut at = Zone::Exile;
        if back {
            at = Zone::Graveyard(0);
            s.move_object_to_zone(of(&s, Zone::Exile, "Rancor")[0], at, MoveCause::AbilityResolution);
        }
        assert_eq!(of(&s, at, "Rancor").len(), 1);
        let s = settle(s);
        assert_eq!((of(&s, at, "Rancor").len(), of(&s, Zone::Hand(0), "Rancor").len()), (1, 0), "back in the graveyard: {back}");
    }
}

/// "You may search": Flagstones of Trokair and Mycosynth Wellspring ask, and a
/// player who says no keeps the library as it was.
#[test]
fn a_declined_search_does_not_touch_the_library() {
    for name in ["Flagstones of Trokair", "Mycosynth Wellspring"] {
        let mut s = board(0);
        let card = enter(&mut s, 0, name);
        leave(&mut s, card, Leaves::Destroyed);
        let mut s = pass(s);
        assert_eq!(triggers(&s, card), 1, "{name}");
        for _ in 0..4 {
            if s.pending_choice.is_some() { break; }
            s = pass(s);
        }
        let order = s.player(0).library_top_to_bottom.clone();
        let s = settle(act(s, "a no", |a| says(a, false)));
        assert_eq!(s.player(0).library_top_to_bottom, order, "{name}: not searched, not shuffled");
        assert_eq!((s.zone_count(Zone::Hand(0)), of(&s, Zone::Battlefield, "Plains").len()), (0, 0), "{name}");
    }
}

/// Chromatic Star sacrificed for mana draws its card.
#[test]
fn chromatic_star_sacrificed_for_mana_draws() {
    let mut s = board(0);
    let star = enter(&mut s, 0, "Chromatic Star");
    pay_for(&mut s, 0, "{1}");
    let drawn = library(&s, 0);
    let s = act(s, "its mana ability", |a| matches!(a, Action::ActivateAbility { source, ability_index: 0, .. } if *source == star));
    assert_eq!(of(&s, Zone::Graveyard(0), "Chromatic Star").len(), 1);
    let s = if s.stack.is_empty() { pass(s) } else { s };
    assert_eq!(triggers(&s, star), 1);
    assert_eq!(drawn - library(&settle(s), 0), 1);
}

// ---------------------------------------------------------------------------
// "When enchanted artifact is put into a graveyard"
// ---------------------------------------------------------------------------

/// Three Auras watch the artifact they are on, which is no creature: they
/// trigger when it is destroyed, and not when it is exiled, nor when the
/// Aura is destroyed.
#[test]
fn an_aura_sees_its_artifact_put_into_a_graveyard() {
    for name in ["Viridian Harvest", "Gremlin Infestation", "Tezzeret's Touch"] {
        for me in 0..2 {
            let on = || {
                let mut s = board(me);
                let ring = put(&mut s, me, Zone::Battlefield, "Sol Ring");
                let aura = enter(&mut s, me, name);
                attach(&mut s, aura, ring);
                (s, aura, ring)
            };
            let (mut s, aura, ring) = on();
            leave(&mut s, ring, Leaves::Destroyed);
            let s = pass(s);
            assert_eq!((triggers(&s, aura), s.stack.len()), (1, 1), "{name}, seat {me}");
            let life = s.player(me).life;
            let s = settle(s);
            match name {
                "Viridian Harvest" => assert_eq!(s.player(me).life, life + 6),
                "Gremlin Infestation" => assert_eq!(of(&s, Zone::Battlefield, "Gremlin").len(), 1),
                _ => assert_eq!((of(&s, Zone::Hand(me), "Sol Ring").len(), of(&s, Zone::Graveyard(me), "Sol Ring").len()), (1, 0)),
            }
            for (what, how) in [(ring, Leaves::Exiled), (ring, Leaves::Returned), (aura, Leaves::Destroyed)] {
                let (mut s, aura, ring) = on();
                leave(&mut s, if what == ring { ring } else { aura }, how);
                let s = pass(s);
                assert!(s.stack.is_empty(), "{name}, seat {me}: {how:?} triggers nothing");
            }
        }
    }
}

/// Genju of the Spires on a land that is destroyed: the Aura follows it, and
/// its controller may return it from the graveyard. The land exiled, or the
/// Aura destroyed, triggers nothing.
#[test]
fn genju_of_the_spires_may_return_after_its_land() {
    const GENJU: &str = "Genju of the Spires";
    let on = |owner: PlayerId| {
        let mut s = board(0);
        let land = put(&mut s, 0, Zone::Battlefield, "Mountain");
        let genju = enter(&mut s, owner, GENJU);
        attach(&mut s, genju, land);
        Effect::ChangeControl { target: genju, new_controller: 0 }.execute(&mut s);
        (s, genju, land)
    };
    for answer in [true, false] {
        let (mut s, genju, land) = on(0);
        leave(&mut s, land, Leaves::Destroyed);
        let mut s = pass(s);
        assert_eq!((triggers(&s, genju), s.stack.len()), (1, 1));
        assert_eq!(of(&s, Zone::Graveyard(0), GENJU).len(), 1, "it followed its land");
        for _ in 0..4 {
            if s.pending_choice.is_some() { break; }
            s = pass(s);
        }
        let s = settle(act(s, "the answer", |a| says(a, answer)));
        assert_eq!((of(&s, Zone::Hand(0), GENJU).len(), of(&s, Zone::Graveyard(0), GENJU).len()),
            (usize::from(answer), usize::from(!answer)), "answered {answer}");
    }
    // "From your graveyard": another player's Genju went to theirs, and stays.
    let (mut s, genju, land) = on(1);
    leave(&mut s, land, Leaves::Destroyed);
    let s = pass(s);
    assert_eq!((triggers(&s, genju), s.stack[0].controller), (1, 0));
    let mut s = s;
    for _ in 0..4 {
        if s.stack.is_empty() { break; }
        assert!(s.pending_choice.is_none(), "nobody is asked");
        s = pass(s);
    }
    assert_eq!((of(&s, Zone::Graveyard(1), GENJU).len(), of(&s, Zone::Hand(1), GENJU).len()), (1, 0));
    for (which, how) in [(1, Leaves::Exiled), (1, Leaves::Returned), (0, Leaves::Destroyed)] {
        let (mut s, genju, land) = on(0);
        leave(&mut s, [genju, land][which], how);
        assert!(pass(s).stack.is_empty(), "{how:?} of {}", ["the Aura", "the land"][which]);
    }
}
