// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5oi: what a returned card is as it enters.
//!
//! "Return it to the battlefield tapped", "transformed", "with a +1/+1
//! counter on it", "under your control" say what holds as the card enters.
//! They were written as a plain return followed by an effect on the id the
//! card had before it moved, which finds nothing (CR 400.7), or were left
//! out. The return says them now: `ReturnFromExileAs` for a card in exile,
//! `ReturnFromGraveyardAs` for one in a graveyard, and at the beginning of
//! the next end step a delayed ability about the card this resolution
//! exiled. Each card is played here through its resolution.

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

// ---- helpers of this file ----------------------------------------------------

/// Player 0 activates the ability of `source`, at `target` if it has one,
/// and it resolves.
fn activate(s: GameState, source: ObjectId, target: Option<ObjectId>) -> GameState {
    resolve(act(s, "the ability", |a| matches!(a, Action::ActivateAbility { source: from, targets, .. }
        if *from == source && match target {
            Some(t) => aims_at(&targets.targets, t),
            None => targets.targets.is_empty(),
        })))
}

/// A card owned by `owner` that `controller` has on the battlefield.
fn borrowed(s: &mut GameState, owner: PlayerId, controller: PlayerId, name: &str) -> ObjectId {
    let id = put(s, owner, Zone::Battlefield, name);
    s.objects.get_mut(id).unwrap().controller = controller;
    id
}

fn plus(s: &GameState, id: ObjectId) -> u32 {
    s.objects.get(id).unwrap().count_counters(CounterKind::PlusOnePlusOne)
}

fn finality(s: &GameState, id: ObjectId) -> u32 {
    s.objects.get(id).unwrap().count_counters(CounterKind::Named(sym("finality")))
}

/// (owner, controller, tapped) of a permanent.
fn held(s: &GameState, id: ObjectId) -> (PlayerId, PlayerId, bool) {
    let o = s.objects.get(id).unwrap();
    assert_eq!(o.zone, Zone::Battlefield);
    (o.owner, o.controller, o.is_tapped())
}

fn end_step_begins(s: GameState) -> GameState {
    ordered(until(s, "got to the end step", |s| s.turn.step == Step::End))
}

/// The card named `name` is in exile, one delayed ability of player 0 waits
/// and is about that card; at the beginning of this turn's end step it
/// resolves. Gives the state then.
fn waits_then_returns(s: GameState, name: &str) -> GameState {
    assert!(s.stack.is_empty() && s.pending_choice.is_none(), "{name}: resolved");
    let exiled = named_in(&s, Zone::Exile, name);
    assert_eq!(exiled.len(), 1, "{name} is in exile: it is in {:?}", zone_of(&s, name));
    let made = waiting(&s);
    assert_eq!(made.len(), 1, "{name}: one delayed ability");
    assert_eq!((made[0].1, made[0].2), (0, Some(exiled[0])), "{name}: player 0's, about the card in exile");
    let turn = s.turn.turn_number;
    let s = resolve(end_step_begins(s));
    assert_eq!((s.turn.turn_number, s.turn.step), (turn, Step::End), "{name}: this turn's end step");
    assert!(waiting(&s).is_empty(), "{name}: the delayed ability is spent");
    s
}

// ---- from exile, as the spell or ability resolves -------------------------------

/// Eldrazi Displacer: "then return it to the battlefield tapped under its
/// owner's control". A creature player 0 had borrowed goes back to its
/// owner, tapped.
#[test]
fn eldrazi_displacer_returns_the_creature_tapped_to_its_owner() {
    let mut s = board();
    let displacer = put(&mut s, 0, Zone::Battlefield, "Eldrazi Displacer");
    let bears = borrowed(&mut s, 1, 0, "Grizzly Bears");
    mana(&mut s, 0, &[ManaColor::Colorless; 3]);
    let s = activate(s, displacer, Some(bears));
    let back = returned_at_once(&s, "Grizzly Bears", bears);
    assert_eq!(held(&s, back), (1, 1, true));
    assert_eq!(plus(&s, back), 0);
}

/// Lilysplash Mentor and Planar Incision: "with a +1/+1 counter on it".
#[test]
fn the_returned_card_enters_with_its_counter() {
    let mut s = board();
    let mentor = put(&mut s, 0, Zone::Battlefield, "Lilysplash Mentor");
    let bears = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    mana(&mut s, 0, &[ManaColor::Colorless, ManaColor::Green, ManaColor::Blue]);
    let s = activate(s, mentor, Some(bears));
    let back = returned_at_once(&s, "Grizzly Bears", bears);
    assert_eq!((held(&s, back), plus(&s, back)), ((0, 0, false), 1), "Lilysplash Mentor");

    let mut s = board();
    let bears = borrowed(&mut s, 1, 0, "Grizzly Bears");
    let s = resolve(cast(s, "Planar Incision", Some(bears)).0);
    let back = returned_at_once(&s, "Grizzly Bears", bears);
    assert_eq!((held(&s, back), plus(&s, back)), ((1, 1, false), 1), "Planar Incision: its owner's, with the counter");
}

/// Sheoldred and Urabrask: "then return it to the battlefield transformed
/// under its owner's control". The card comes back as a new object with its
/// back face up.
#[test]
fn the_praetors_return_transformed() {
    for (name, back_name, cost) in [
        ("Sheoldred", "The True Scriptures", vec![ManaColor::Colorless, ManaColor::Colorless, ManaColor::Colorless, ManaColor::Colorless, ManaColor::Black]),
        ("Urabrask", "The Great Work", vec![ManaColor::Red]),
    ] {
        let mut s = board();
        let praetor = put(&mut s, 0, Zone::Battlefield, name);
        for _ in 0..8 { put(&mut s, 1, Zone::Graveyard(1), "Forest"); }
        mana(&mut s, 0, &cost);
        let s = act(s, "the ability", |a| matches!(a, Action::ActivateAbility { source, .. } if *source == praetor));
        let before = s.event_log.len();
        let s = resolve(s);
        assert!(s.objects.get(praetor).is_none(), "{name}: the old object is gone");
        let entered: Vec<ObjectId> = s.event_log[before..].iter().filter_map(|e| match e {
            GameEvent::ZoneChange { from: Zone::Exile, to: Zone::Battlefield, new_id, .. } => Some(*new_id),
            _ => None,
        }).collect();
        assert_eq!(entered.len(), 1, "{name}: one return from exile");
        let it = s.objects.get(entered[0]).unwrap_or_else(|| panic!("{name}: the returned permanent is gone"));
        assert_eq!((it.zone, it.visible_face, it.characteristics.name, it.controller),
            (Zone::Battlefield, 1, sym(back_name), 0), "{name}");
        assert!(named_in(&s, Zone::Battlefield, name).is_empty(), "{name}: no front face left");
    }
}

/// "Under your control": a permanent player 0 controlled but does not own
/// stays with player 0 (Ruin Ghost, Slip On the Ring, Conjurer's Closet).
#[test]
fn under_your_control_is_the_controller_of_the_spell_or_ability() {
    let mut s = board();
    let ghost = put(&mut s, 0, Zone::Battlefield, "Ruin Ghost");
    let land = borrowed(&mut s, 1, 0, "Mountain");
    mana(&mut s, 0, &[ManaColor::White]);
    let s = activate(s, ghost, Some(land));
    let back = returned_at_once(&s, "Mountain", land);
    assert_eq!(held(&s, back), (1, 0, false), "Ruin Ghost");

    let mut s = board();
    let bears = borrowed(&mut s, 1, 0, "Grizzly Bears");
    let s = resolve(cast(s, "Slip On the Ring", Some(bears)).0);
    let back = returned_at_once(&s, "Grizzly Bears", bears);
    assert_eq!(held(&s, back), (1, 0, false), "Slip On the Ring");

    let mut s = board();
    put(&mut s, 0, Zone::Battlefield, "Conjurer's Closet");
    let bears = borrowed(&mut s, 1, 0, "Grizzly Bears");
    let s = until(s, "got to the end step's trigger", |s| s.pending_choice.is_some()
        || (s.turn.step == Step::End && !s.stack.is_empty()));
    let s = aimed(s, &[bears]);
    assert_eq!(s.turn.step, Step::End);
    let back = returned_at_once(&s, "Grizzly Bears", bears);
    assert_eq!(held(&s, back), (1, 0, false), "Conjurer's Closet");
}

// ---- from exile, at the beginning of the next end step ------------------------------

/// Mystifying Maze and Nezahal: "return it to the battlefield tapped under
/// its owner's control at the beginning of the next end step".
#[test]
fn the_card_returns_tapped_at_the_end_step() {
    let mut s = board();
    let maze = put(&mut s, 0, Zone::Battlefield, "Mystifying Maze");
    let bears = put(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
    mana(&mut s, 0, &[ManaColor::Colorless; 4]);
    let s = activate(s, maze, Some(bears));
    assert_eq!(waiting(&s)[0].0, maze, "the delayed ability is the Maze's");
    let s = waits_then_returns(s, "Grizzly Bears");
    let back = back_as_a_new_object(&s, "Grizzly Bears", bears);
    assert_eq!(held(&s, back), (1, 1, true), "Mystifying Maze");

    let mut s = board();
    let nezahal = put(&mut s, 0, Zone::Battlefield, "Nezahal, Primal Tide");
    for _ in 0..3 { put(&mut s, 0, Zone::Hand(0), "Forest"); }
    let s = activate(s, nezahal, None);
    let s = waits_then_returns(s, "Nezahal, Primal Tide");
    let back = back_as_a_new_object(&s, "Nezahal, Primal Tide", nezahal);
    assert_eq!(held(&s, back), (0, 0, true), "Nezahal");
}

/// Long Road Home and Otherworldly Journey: "return that card to the
/// battlefield under its owner's control with a +1/+1 counter on it".
#[test]
fn the_card_returns_with_a_counter_at_the_end_step() {
    for spell in ["Long Road Home", "Otherworldly Journey"] {
        let mut s = board();
        let bears = borrowed(&mut s, 1, 0, "Grizzly Bears");
        let s = resolve(cast(s, spell, Some(bears)).0);
        let s = waits_then_returns(s, "Grizzly Bears");
        let back = back_as_a_new_object(&s, "Grizzly Bears", bears);
        assert_eq!((held(&s, back), plus(&s, back)), ((1, 1, false), 1), "{spell}");
    }
}

/// Venser and Argent Sphinx: "return it to the battlefield under your
/// control at the beginning of the next end step".
#[test]
fn the_card_returns_under_your_control_at_the_end_step() {
    let mut s = board();
    let venser = put(&mut s, 0, Zone::Battlefield, "Venser, the Sojourner");
    s.objects.get_mut(venser).unwrap().add_counters(CounterKind::Loyalty, 3);
    let bears = borrowed(&mut s, 0, 1, "Grizzly Bears");
    let s = activate(s, venser, Some(bears));
    let s = waits_then_returns(s, "Grizzly Bears");
    let back = back_as_a_new_object(&s, "Grizzly Bears", bears);
    assert_eq!(held(&s, back), (0, 0, false), "Venser");

    let mut s = board();
    let sphinx = borrowed(&mut s, 1, 0, "Argent Sphinx");
    for _ in 0..3 { put(&mut s, 0, Zone::Battlefield, "Ornithopter"); }
    mana(&mut s, 0, &[ManaColor::Blue]);
    let s = activate(s, sphinx, None);
    let s = waits_then_returns(s, "Argent Sphinx");
    let back = back_as_a_new_object(&s, "Argent Sphinx", sphinx);
    assert_eq!(held(&s, back), (1, 0, false), "Argent Sphinx");
}

// ---- from a graveyard ---------------------------------------------------------------------

/// Reassembling Skeleton returns tapped; Razorlash Transmogrant with a
/// +1/+1 counter; Retrofitted Transmogrant tapped with two. Each is
/// activated from its owner's graveyard.
#[test]
fn a_card_returns_itself_from_the_graveyard_as_it_says() {
    for (name, cost, tapped, counters) in [
        ("Reassembling Skeleton", vec![ManaColor::Colorless, ManaColor::Black], true, 0),
        ("Razorlash Transmogrant", vec![ManaColor::Colorless, ManaColor::Colorless, ManaColor::Colorless, ManaColor::Colorless, ManaColor::Black, ManaColor::Black], false, 1),
        ("Retrofitted Transmogrant", vec![ManaColor::Colorless, ManaColor::Colorless, ManaColor::Colorless, ManaColor::Black], true, 2),
    ] {
        let mut s = board();
        let card = put(&mut s, 0, Zone::Graveyard(0), name);
        mana(&mut s, 0, &cost);
        let s = activate(s, card, None);
        assert!(s.objects.objects_in_zone(Zone::Exile).next().is_none(), "{name}: nothing is exiled");
        let back = back_as_a_new_object(&s, name, card);
        assert_eq!((held(&s, back), plus(&s, back)), ((0, 0, tapped), counters), "{name}");
    }
}

/// Splendid Reclamation: every land card comes back tapped, and nothing
/// else comes back.
#[test]
fn splendid_reclamation_returns_the_lands_tapped() {
    let mut s = board();
    put(&mut s, 0, Zone::Graveyard(0), "Mountain");
    put(&mut s, 0, Zone::Graveyard(0), "Island");
    put(&mut s, 0, Zone::Graveyard(0), "Grizzly Bears");
    put(&mut s, 1, Zone::Graveyard(1), "Swamp");
    let s = resolve(cast(s, "Splendid Reclamation", None).0);
    for land in ["Mountain", "Island"] {
        let back = named_in(&s, Zone::Battlefield, land);
        assert_eq!(back.len(), 1, "{land} is back");
        assert_eq!(held(&s, back[0]), (0, 0, true), "{land}");
    }
    assert_eq!(zone_of(&s, "Grizzly Bears"), Zone::Graveyard(0));
    assert_eq!(zone_of(&s, "Swamp"), Zone::Graveyard(1), "another player's land stays");
}

/// Coffin Queen, Agadeem Occultist and Coalstoke Gearhulk put a card from
/// another player's graveyard onto the battlefield under your control.
#[test]
fn a_card_from_another_graveyard_enters_under_your_control() {
    let mut s = board();
    let queen = put(&mut s, 0, Zone::Battlefield, "Coffin Queen");
    let bears = put(&mut s, 1, Zone::Graveyard(1), "Grizzly Bears");
    mana(&mut s, 0, &[ManaColor::Colorless, ManaColor::Colorless, ManaColor::Black]);
    let s = activate(s, queen, Some(bears));
    let back = back_as_a_new_object(&s, "Grizzly Bears", bears);
    assert_eq!(held(&s, back), (1, 0, false), "Coffin Queen");

    let mut s = board();
    let occultist = put(&mut s, 0, Zone::Battlefield, "Agadeem Occultist");
    let elves = put(&mut s, 1, Zone::Graveyard(1), "Llanowar Elves");
    let s = activate(s, occultist, Some(elves));
    let back = back_as_a_new_object(&s, "Llanowar Elves", elves);
    assert_eq!(held(&s, back), (1, 0, false), "Agadeem Occultist");

    let mut s = board();
    let bears = put(&mut s, 1, Zone::Graveyard(1), "Grizzly Bears");
    let s = aimed(resolve(cast(s, "Coalstoke Gearhulk", None).0), &[bears]);
    let back = back_as_a_new_object(&s, "Grizzly Bears", bears);
    assert_eq!((held(&s, back), finality(&s, back)), ((1, 0, false), 1), "Coalstoke Gearhulk");
}

/// Zareth San: "you may put target permanent card from that player's
/// graveyard onto the battlefield under your control", on combat damage.
#[test]
fn zareth_san_takes_a_card_from_the_damaged_players_graveyard() {
    let mut s = board();
    let zareth = put(&mut s, 0, Zone::Battlefield, "Zareth San, the Trickster");
    let bears = put(&mut s, 1, Zone::Graveyard(1), "Grizzly Bears");
    let s = until(s, "got to the attack", |s| s.turn.step == Step::DeclareAttackers);
    let s = act(s, "the attack", |a| matches!(a, Action::DeclareAttackers { attackers }
        if attackers.len() == 1 && attackers[0].attacker == zareth));
    let s = until(s, "dealt its damage", |s| s.pending_choice.is_some() || !s.stack.is_empty());
    let mut s = aimed(s, &[bears]);
    if s.pending_choice.is_some() { s = yes_or_no(s, true); }
    let back = back_as_a_new_object(&s, "Grizzly Bears", bears);
    assert_eq!(held(&s, back), (1, 0, false));
}

/// Recommission: "If a creature enters this way, it enters with an
/// additional +1/+1 counter on it." An artifact that is no creature gets none.
#[test]
fn recommission_gives_its_counter_to_a_creature_only() {
    for (card, counters) in [("Grizzly Bears", 1), ("Sol Ring", 0)] {
        let mut s = board();
        let dead = put(&mut s, 0, Zone::Graveyard(0), card);
        let s = resolve(cast(s, "Recommission", Some(dead)).0);
        let back = back_as_a_new_object(&s, card, dead);
        assert_eq!((held(&s, back), plus(&s, back)), ((0, 0, false), counters), "{card}");
    }
}

/// Otherworldly Escort returns itself with four charge counters when it
/// dies.
#[test]
fn otherworldly_escort_returns_with_its_charge_counters() {
    let mut s = board();
    let escort = put(&mut s, 0, Zone::Battlefield, "Otherworldly Escort");
    let s = murder(s, escort);
    let back = named_in(&s, Zone::Battlefield, "Otherworldly Escort");
    assert_eq!(back.len(), 1, "it is in {:?}", zone_of(&s, "Otherworldly Escort"));
    assert_eq!(s.objects.get(back[0]).unwrap().count_counters(CounterKind::Charge), 4);
}

/// Yuna at your end step and Admiral Brass at the beginning of combat
/// return a card "with a finality counter on it".
#[test]
fn a_finality_counter_comes_with_the_returned_card() {
    let mut s = board();
    put(&mut s, 0, Zone::Battlefield, "Yuna, Hope of Spira");
    let card = put(&mut s, 0, Zone::Graveyard(0), "Honor of the Pure");
    let s = until(s, "got to the end step's trigger", |s| s.pending_choice.is_some()
        || (s.turn.step == Step::End && !s.stack.is_empty()));
    let s = aimed(s, &[card]);
    let back = back_as_a_new_object(&s, "Honor of the Pure", card);
    assert_eq!(finality(&s, back), 1, "Yuna");

    let mut s = board();
    put(&mut s, 0, Zone::Battlefield, "Admiral Brass, Unsinkable");
    let pirate = put(&mut s, 0, Zone::Graveyard(0), "Fathom Fleet Captain");
    let s = until(s, "got to the beginning of combat's trigger", |s| s.pending_choice.is_some() || !s.stack.is_empty());
    let mut s = aimed(s, &[pirate]);
    if s.pending_choice.is_some() { s = yes_or_no(s, true); }
    let back = back_as_a_new_object(&s, "Fathom Fleet Captain", pirate);
    assert_eq!(finality(&s, back), 1, "Admiral Brass");
}

/// Sand Golem, discarded by an opponent's spell: "return this card from your
/// graveyard to the battlefield with a +1/+1 counter on it at the beginning
/// of the next end step". It waits in the graveyard until then.
#[test]
fn sand_golem_returns_with_a_counter_at_the_end_step() {
    let mut s = board();
    let golem = put(&mut s, 1, Zone::Hand(1), "Sand Golem");
    let rot = put(&mut s, 0, Zone::Hand(0), "Mind Rot");
    pay_for(&mut s, 0, "Mind Rot");
    let s = resolve(act(s, "Mind Rot at player 1", |a| matches!(a, Action::CastSpell { object_id, targets, .. }
        if *object_id == rot && matches!(targets.targets[..], [TargetChoice::Player(1)]))));
    let s = resolve(act(s, "the discard", |a| matches!(a, Action::SubmitResolutionChoice {
        response: ChoiceResponse::PickCards { picked }, .. } if picked[..] == [golem])));
    assert!(s.stack.is_empty() && s.pending_choice.is_none(), "pending {:?}", s.pending_choice.as_ref().map(|c| &c.kind));
    let dead = named_in(&s, Zone::Graveyard(1), "Sand Golem");
    assert_eq!(dead.len(), 1, "discarded, and still in the graveyard: it is in {:?}", zone_of(&s, "Sand Golem"));
    assert_ne!(dead[0], golem);
    let made = waiting(&s);
    assert_eq!(made.len(), 1, "one delayed ability");
    assert_eq!((made[0].1, made[0].2), (1, Some(dead[0])), "its owner's, about the card in the graveyard");
    let turn = s.turn.turn_number;
    let s = resolve(end_step_begins(s));
    assert_eq!((s.turn.turn_number, s.turn.step), (turn, Step::End));
    let back = back_as_a_new_object(&s, "Sand Golem", dead[0]);
    assert_eq!((held(&s, back), plus(&s, back)), ((1, 1, false), 1));
}

/// Wolfbat, on its owner's second draw of the turn: pay {B} and it returns
/// with a finality counter; decline and it stays in the graveyard.
#[test]
fn wolfbat_returns_with_a_finality_counter_if_paid_for() {
    for pay in [true, false] {
        let mut s = board();
        let bat = put(&mut s, 0, Zone::Graveyard(0), "Wolfbat");
        let (mut s, _) = cast(s, "Divination", None);
        mana(&mut s, 0, &[ManaColor::Black]);
        let s = resolve(s);
        assert!(s.pending_choice.is_some(), "asked whether to pay");
        let s = resolve(act(s, "the answer", |a| matches!(a, Action::SubmitResolutionChoice { response, .. }
            if matches!(response, ChoiceResponse::PayOrDecline { pay: p } | ChoiceResponse::OptionalCost { pay: p }
                | ChoiceResponse::YesNo { answer: p } if *p == pay))));
        if pay {
            let back = back_as_a_new_object(&s, "Wolfbat", bat);
            assert_eq!((held(&s, back), finality(&s, back)), ((0, 0, false), 1));
        } else {
            assert_eq!(zone_of(&s, "Wolfbat"), Zone::Graveyard(0));
        }
    }
}

/// Rydia's Summon returns a Saga card "with a finality counter on it".
#[test]
fn rydia_returns_a_saga_with_a_finality_counter() {
    let mut s = board();
    let rydia = put(&mut s, 0, Zone::Battlefield, "Rydia, Summoner of Mist");
    let saga = put(&mut s, 0, Zone::Graveyard(0), "The Eldest Reborn");
    let s = activate(s, rydia, Some(saga));
    let back = named_in(&s, Zone::Battlefield, "The Eldest Reborn");
    assert_eq!(back.len(), 1, "it is in {:?}", zone_of(&s, "The Eldest Reborn"));
    assert_ne!(back[0], saga);
    assert_eq!(finality(&s, back[0]), 1);
}

/// The Revelations of Ezio, chapter III: "Return target Assassin creature
/// card from your graveyard to the battlefield with an additional +1/+1
/// counter on it."
#[test]
fn the_revelations_of_ezio_returns_an_assassin_with_a_counter() {
    let mut s = board();
    let saga = put(&mut s, 0, Zone::Battlefield, "The Revelations of Ezio");
    s.objects.get_mut(saga).unwrap().add_counters(CounterKind::Lore, 2);
    let assassin = put(&mut s, 0, Zone::Graveyard(0), "Royal Assassin");
    s.place_counters(arcana_core::replacement::CounterTarget::Object(saga), CounterKind::Lore, 1);
    let s = until(s, "got to chapter III", |s| s.pending_choice.is_some() || !s.stack.is_empty());
    let s = aimed(ordered(s), &[assassin]);
    let s = resolve(s);
    let back = back_as_a_new_object(&s, "Royal Assassin", assassin);
    assert_eq!((held(&s, back), plus(&s, back)), ((0, 0, false), 1));
}
