// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5nx: the engine takes a delayed ability's source from what is resolving.
//!
//! A delayed triggered ability made by a spell is that spell's, and one made
//! by an ability is its source's; its controller is whoever controlled the
//! spell or the ability as it resolved (CR 603.7d, 603.7e). About a hundred
//! card files write the object the delayed action is done to in the effect's
//! `source` slot ("sacrifice it at the beginning of the next end step"), and
//! the tokens of `CreateTokenSacEot` were their own delayed sources. The
//! engine now reads the source from the resolving stack entry and keeps the
//! slot's object as what the action is done to. Each kind is played here: a
//! spell, a triggered and an activated ability, tokens, a card the ability
//! watched die, and the files that schedule a delayed effect of their own.
//! What a delayed ability is an ability of is still known when it goes on
//! the stack, after the spell has resolved or the permanent has left.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::effects::Effect;
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::mana::ManaCostComponent as Pip;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{Color, CounterKind, ManaColor, PlayerId};
use arcana_core::view::object_view;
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

fn on_battlefield(s: &GameState, id: ObjectId) -> bool {
    s.objects.get(id).is_some_and(|o| o.zone.is_battlefield())
}

fn mana(s: &mut GameState, player: PlayerId, colors: &[ManaColor]) {
    for c in colors { s.player_mut(player).mana_pool.add(ManaUnit::plain(*c, NULL_OBJECT_ID)); }
}

/// The delayed abilities waiting: (source, controller, what each acts on).
fn waiting(s: &GameState) -> Vec<(ObjectId, PlayerId, Option<ObjectId>)> {
    s.delayed_triggers.iter().map(|t| (t.source, t.controller, t.affected)).collect()
}

/// The abilities on the stack: (source, controller).
fn on_the_stack(s: &GameState) -> Vec<(ObjectId, PlayerId)> {
    s.stack.iter().map(|e| (e.source, e.controller)).collect()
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

/// The next upkeep has begun: what triggers then is on the stack.
fn upkeep_begins(s: GameState) -> GameState {
    let turn = s.turn.turn_number;
    ordered(until(s, "got to the next upkeep", |s| s.turn.turn_number > turn && s.turn.step == Step::Upkeep))
}

/// The name the players are shown for `id`, an object or one that is
/// remembered; empty when nothing is known of it.
fn shown_as(s: &GameState, id: ObjectId) -> String {
    object_view(s, reg(), id).name
}

fn sacrifices(s: &GameState) -> usize {
    s.event_log.iter().filter(|e| matches!(e, GameEvent::Sacrifice { .. })).count()
}

// ---- whose the delayed ability is ------------------------------------------

/// A spell: Fatal Frenzy's "sacrifice it at the beginning of the next end
/// step" is the spell's delayed ability, about the creature. The spell has
/// long resolved when it triggers, and is still what the ability is shown as.
#[test]
fn a_spells_delayed_ability_is_the_spells() {
    let mut s = board();
    let giant = put(&mut s, 0, Zone::Battlefield, "Hill Giant");
    let (s, spell) = cast(s, "Fatal Frenzy", Some(giant));
    let s = resolve(s);
    assert_eq!(waiting(&s), vec![(spell, 0, Some(giant))], "the spell's, its controller's, about the Giant");
    assert!(s.objects.get(spell).is_none(), "the spell is in the graveyard, a new object");

    let s = end_step_begins(s);
    assert_eq!(on_the_stack(&s), vec![(spell, 0)]);
    assert_eq!(shown_as(&s, spell), "Fatal Frenzy");
    let s = resolve(s);
    assert!(!on_battlefield(&s, giant) && sacrifices(&s) == 1, "the Giant was sacrificed");

    // Once the delayed ability is gone, so is what was remembered for it.
    let s = upkeep_begins(s);
    assert!(s.lki(spell).is_none() && shown_as(&s, spell).is_empty());
}

/// A triggered ability: Flickerwisp's delayed return is Flickerwisp's and
/// its controller's, about another player's permanent, and still is when
/// Flickerwisp has died before the end step.
#[test]
fn a_triggered_abilitys_delayed_ability_is_its_sources() {
    for wisp_dies in [false, true] {
        let mut s = board();
        let giant = put(&mut s, 1, Zone::Battlefield, "Hill Giant");
        let s = resolve(cast(s, "Flickerwisp", None).0);
        let s = if s.pending_choice.is_some() {
            resolve(act(s, "the Giant as the target", |a| matches!(a, Action::SubmitResolutionChoice {
                response: ChoiceResponse::ChooseTargets { selection }, .. } if aims_at(&selection.targets, giant))))
        } else { s };
        let wisp = named_in(&s, Zone::Battlefield, "Flickerwisp")[0];
        assert_eq!(zone_of(&s, "Hill Giant"), Zone::Exile);
        assert!(matches!(waiting(&s)[..], [(source, 0, Some(_))] if source == wisp),
            "Flickerwisp's, its controller's: {:?}", waiting(&s));

        let s = if wisp_dies { murder(s, wisp) } else { s };
        assert_eq!(on_battlefield(&s, wisp), !wisp_dies);
        let s = end_step_begins(s);
        assert_eq!(on_the_stack(&s), vec![(wisp, 0)]);
        assert_eq!(shown_as(&s, wisp), "Flickerwisp", "died first: {wisp_dies}");
    }
}

/// An activated ability: Stone Giant's "destroy that creature at the
/// beginning of the next end step" is Stone Giant's.
#[test]
fn an_activated_abilitys_delayed_ability_is_its_sources() {
    let mut s = board();
    let giant = put(&mut s, 0, Zone::Battlefield, "Stone Giant");
    let bears = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    let s = resolve(act(s, "the ability at the Bears", |a| matches!(a,
        Action::ActivateAbility { source, targets, .. } if *source == giant && aims_at(&targets.targets, bears))));
    assert_eq!(waiting(&s), vec![(giant, 0, Some(bears))]);
    let s = end_step_begins(s);
    assert_eq!(on_the_stack(&s), vec![(giant, 0)]);
    let s = resolve(s);
    assert!(!on_battlefield(&s, bears) && on_battlefield(&s, giant), "the Bears were destroyed");
}

/// Tokens to be sacrificed at the next end step: Thatcher Revolt's three
/// delayed abilities are the spell's, one about each Human. They are alike,
/// so nobody is asked to order them.
#[test]
fn the_tokens_delayed_sacrifices_are_the_spells() {
    let (s, spell) = cast(board(), "Thatcher Revolt", None);
    let s = resolve(s);
    let humans = named_in(&s, Zone::Battlefield, "Human");
    assert_eq!(humans.len(), 3);
    let mut about: Vec<ObjectId> = waiting(&s).into_iter().map(|(source, controller, affected)| {
        assert_eq!((source, controller), (spell, 0), "the spell's and its controller's");
        affected.expect("about a token")
    }).collect();
    about.sort();
    assert_eq!(about, humans, "one about each Human");

    let s = until(s, "got to the end step", |s| s.turn.step == Step::End);
    assert!(!legal_actions(&s, reg()).iter().any(first_trigger), "three abilities that look the same");
    assert_eq!(on_the_stack(&s), vec![(spell, 0); 3]);
    assert_eq!(shown_as(&s, spell), "Thatcher Revolt");
    let s = resolve(s);
    assert!(named_in(&s, Zone::Battlefield, "Human").is_empty() && sacrifices(&s) == 3);
}

/// A card the ability watched die: Liesa's "return that card to its owner's
/// hand at the beginning of the next end step" is Liesa's, about the card in
/// the graveyard, not the dead creature's.
#[test]
fn a_delayed_ability_about_a_card_that_died_is_the_watchers() {
    let mut s = board();
    let liesa = put(&mut s, 0, Zone::Battlefield, "Liesa, Forgotten Archangel");
    let bears = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    let s = murder(s, bears);
    let card = named_in(&s, Zone::Graveyard(0), "Grizzly Bears")[0];
    assert_eq!(waiting(&s), vec![(liesa, 0, Some(card))]);
    let s = end_step_begins(s);
    assert_eq!(on_the_stack(&s), vec![(liesa, 0)]);
    assert_eq!(zone_of(&resolve(s), "Grizzly Bears"), Zone::Hand(0));
}

// ---- the files that schedule a delayed effect of their own -----------------

/// Systems Override: the spell's delayed ability takes the ten charge
/// counters off the Spacecraft again.
#[test]
fn systems_override_removes_the_counters_as_the_spell() {
    let mut s = board();
    let craft = put(&mut s, 1, Zone::Battlefield, "Thaumaton Torpedo");
    s.objects.get_mut(craft).unwrap().characteristics.subtypes.0.insert(sym("Spacecraft"));
    let (s, spell) = cast(s, "Systems Override", Some(craft));
    let s = resolve(s);
    let charge = |s: &GameState| s.objects.get(craft).unwrap().count_counters(CounterKind::Charge);
    assert_eq!((charge(&s), s.objects.get(craft).unwrap().controller), (10, 0));
    assert!(waiting(&s).contains(&(spell, 0, Some(craft))), "the spell's, about the Spacecraft: {:?}", waiting(&s));
    let s = end_step_begins(s);
    assert!(on_the_stack(&s).contains(&(spell, 0)));
    assert_eq!(charge(&resolve(s)), 0);
}

/// Marchesa, the Black Rose and Lifeline: the permanent's delayed ability,
/// about the card in the graveyard. Marchesa returns it under her
/// controller's control, Lifeline under its owner's.
#[test]
fn marchesa_and_lifeline_return_the_card_as_their_own_ability() {
    for (card, owner) in [("Marchesa, the Black Rose", 0), ("Lifeline", 1)] {
        let mut s = board();
        let it = put(&mut s, 0, Zone::Battlefield, card);
        put(&mut s, 0, Zone::Battlefield, "Hill Giant");
        let bears = put(&mut s, owner, Zone::Battlefield, "Grizzly Bears");
        Effect::AddCounters { target: bears, kind: CounterKind::PlusOnePlusOne, count: 1 }.execute(&mut s);
        let s = murder(s, bears);
        let died = named_in(&s, Zone::Graveyard(owner), "Grizzly Bears")[0];
        assert_eq!(waiting(&s), vec![(it, 0, Some(died))], "{card}'s, about the card");
        let s = end_step_begins(s);
        assert_eq!(on_the_stack(&s), vec![(it, 0)], "{card}");
        let s = resolve(s);
        let back = named_in(&s, Zone::Battlefield, "Grizzly Bears");
        assert_eq!(back.len(), 1, "{card}: the Bears are back");
        assert_eq!(s.objects.get(back[0]).unwrap().controller, owner, "{card}");
    }
}

/// Phytotitan: its own delayed ability, about the card it became, still
/// shown as Phytotitan's at the next upkeep. It returns tapped.
#[test]
fn phytotitan_returns_tapped_as_its_own_ability() {
    let mut s = board();
    let titan = put(&mut s, 0, Zone::Battlefield, "Phytotitan");
    let s = murder(s, titan);
    let card = named_in(&s, Zone::Graveyard(0), "Phytotitan")[0];
    assert_eq!(waiting(&s), vec![(titan, 0, Some(card))]);
    let s = upkeep_begins(s);
    assert_eq!(on_the_stack(&s), vec![(titan, 0)]);
    assert_eq!(shown_as(&s, titan), "Phytotitan");
    let s = resolve(s);
    let back = named_in(&s, Zone::Battlefield, "Phytotitan");
    assert_eq!(back.len(), 1);
    assert!(s.objects.get(back[0]).unwrap().status.tapped, "tapped");
}

/// Quenchable Fire at a planeswalker: the spell's delayed ability, about the
/// planeswalker, and the three more damage is the spell's.
#[test]
fn quenchable_fire_burns_the_planeswalker_again_as_the_spell() {
    let mut s = board();
    let ugin = put(&mut s, 1, Zone::Battlefield, "Ugin, the Spirit Dragon");
    let loyalty = |s: &GameState| s.objects.get(ugin).unwrap().count_counters(CounterKind::Loyalty);
    let short = 7 - loyalty(&s);
    s.objects.get_mut(ugin).unwrap().add_counters(CounterKind::Loyalty, short);
    let (s, spell) = cast(s, "Quenchable Fire", Some(ugin));
    let s = resolve(s);
    assert_eq!(loyalty(&s), 4);
    assert_eq!(waiting(&s), vec![(spell, 0, Some(ugin))], "the spell's, about the planeswalker");

    let s = resolve(upkeep_begins(s));
    let s = resolve(act(s, "its controller not paying", |a| matches!(a,
        Action::SubmitResolutionChoice { response: ChoiceResponse::OptionalCost { pay: false }, .. })));
    assert_eq!(loyalty(&s), 1);
    let by_the_spell = s.event_log.iter().filter(|e| matches!(e, GameEvent::DamageDealt {
        source, target: DamageTarget::Object(hit), amount: 3, .. } if *source == spell && *hit == ugin)).count();
    assert_eq!(by_the_spell, 2, "both times the spell's damage");
}
