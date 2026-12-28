// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5nl: "When you cast this spell" is the spell's own casting, seen from
//! the stack.
//!
//! A card that writes it as "whenever you cast a spell" from the stack
//! triggers again for the next spell its controller casts in response; one
//! that writes it for the battlefield triggers for a second copy, or for
//! every spell and never its own; and one that writes it as an enters trigger
//! misses a countered spell and fires for a creature that was never cast.
//! Each card of the table triggers once when it is cast, with the spell still
//! on the stack beneath, and not again.

use std::sync::OnceLock;

use arcana_core::actions::{Action, AdditionalCostPayment, ChoiceResponse};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::{ManaCostComponent as Pip, ManaUnit};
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

fn put(s: &mut GameState, player: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let id = s.allocate_object_id();
    let card = reg().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    s.objects.insert(instantiate_card_object(reg(), id, player, zone, card));
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

/// The main phase of `me`. Each player has five Forests in the library.
fn board(me: PlayerId) -> GameState {
    let mut s = GameState::new(2, 1);
    s.turn.active_player = me;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(me);
    for p in 0..2 {
        for _ in 0..5 { put(&mut s, p, Zone::Library(p), "Forest"); }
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

fn pass(s: GameState) -> GameState { act(s, "a pass", |a| a.is_pass()) }

fn says(a: &Action, yes: bool) -> bool {
    matches!(a, Action::SubmitResolutionChoice { response, .. } if matches!(response,
        ChoiceResponse::YesNo { answer } | ChoiceResponse::PayOrDecline { pay: answer }
        | ChoiceResponse::OptionalCost { pay: answer } if *answer == yes))
}

/// The targets an answer chooses, if it chooses targets.
fn chosen(a: &Action) -> Option<&[TargetChoice]> {
    match a {
        Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. } =>
            Some(&selection.targets),
        _ => None,
    }
}

/// Whoever is asked for targets chooses exactly `targets`.
fn aim(s: GameState, targets: &[TargetChoice]) -> GameState {
    act(s, "those targets", |a| chosen(a) == Some(targets))
}

/// Players pass, and whoever is asked says `yes`, until the stack holds only
/// `until` entries and nobody is asked anything.
fn settle(mut s: GameState, yes: bool, until: usize) -> GameState {
    for _ in 0..40 {
        if s.stack.len() <= until && s.pending_choice.is_none() { return s; }
        s = if legal_actions(&s, reg()).iter().any(|a| says(a, yes)) {
            act(s, "an answer", |a| says(a, yes))
        } else if s.pending_choice.is_some() {
            act(s, "a choice", |a| !a.is_pass() && !matches!(a, Action::Concede))
        } else {
            pass(s)
        };
    }
    panic!("never settled: {:?}", s.stack);
}

fn float(s: &mut GameState, me: PlayerId, color: ManaColor, n: u32) {
    for _ in 0..n { s.player_mut(me).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID)); }
}

/// Exactly the mana of `name`'s printed cost (X is 0), in the pool of `me`.
fn pay_for(s: &mut GameState, me: PlayerId, name: &str) {
    let card = reg().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let cost = reg().get(card).unwrap().base_characteristics.mana_cost.clone().unwrap_or_default();
    for pip in &cost.components {
        let (color, n) = match pip {
            Pip::Generic(n) => (ManaColor::Colorless, n.to_owned()),
            Pip::Colorless => (ManaColor::Colorless, 1),
            Pip::Colored(Color::Black) => (ManaColor::Black, 1),
            Pip::Colored(Color::Blue) => (ManaColor::Blue, 1),
            Pip::Colored(Color::White) => (ManaColor::White, 1),
            Pip::Colored(Color::Red) => (ManaColor::Red, 1),
            Pip::Colored(Color::Green) => (ManaColor::Green, 1),
            Pip::X => continue,
            Pip::Hybrid(Color::Black, _) => (ManaColor::Black, 1),
            other => panic!("{name}: not paid for here: {other:?}"),
        };
        float(s, me, color, n);
    }
}

/// `me` casts `name` from hand with exactly its mana, by the first cast `want`
/// allows, once they have priority. Gives the spell's id on the stack. What
/// the cast triggered is on the stack above it, or its controller is being
/// asked for the targets.
fn cast(mut s: GameState, me: PlayerId, name: &str, want: impl Fn(&Action) -> bool) -> (GameState, ObjectId) {
    let card = put(&mut s, me, Zone::Hand(me), name);
    pay_for(&mut s, me, name);
    let is_cast = |a: &Action| matches!(a, Action::CastSpell { object_id, .. } if *object_id == card) && want(a);
    let offered: Vec<Action> = legal_actions(&s, reg()).into_iter()
        .filter(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == card)).collect();
    assert!(offered.is_empty() || offered.iter().any(&want), "{name}: none of these casts is wanted: {offered:?}");
    if offered.is_empty() { s = pass(s); }
    let before: Vec<ObjectId> = s.stack.iter().map(|e| e.id).collect();
    let s = act(s, name, is_cast);
    let spell = s.stack.iter().find(|e| e.is_spell() && !before.contains(&e.id)).expect("the spell").id;
    (s, spell)
}

fn at(target: ObjectId) -> impl Fn(&Action) -> bool {
    move |a| matches!(a, Action::CastSpell { targets, .. } if targets.targets == [TargetChoice::Object(target)])
}

/// A spell with "any target", at a player.
fn at_player(p: PlayerId) -> impl Fn(&Action) -> bool {
    move |a| matches!(a, Action::CastSpell { targets, .. }
        if targets.targets == [TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(p))])
}

fn kicked(a: &Action) -> bool {
    matches!(a, Action::CastSpell { additional_costs, .. } if additional_costs.contains(&AdditionalCostPayment::Kicker))
}

fn any(_: &Action) -> bool { true }

/// The cards or tokens named `name` in `zone`.
fn of(s: &GameState, zone: Zone, name: &str) -> Vec<ObjectId> {
    let name = reg().interner().lookup(name).unwrap_or_else(|| panic!("no card names {name}"));
    s.objects.objects_in_zone(zone).filter(|o| o.characteristics.name == name).map(|o| o.id).collect()
}

fn hand(s: &GameState, p: PlayerId) -> usize { s.zone_count(Zone::Hand(p)) }

/// The triggered abilities of `source` on the stack.
fn triggers(s: &GameState, source: ObjectId) -> usize {
    s.stack.iter().filter(|e| e.is_triggered() && e.source == source).count()
}

fn on_stack(s: &GameState, spell: ObjectId) -> bool { s.stack.iter().any(|e| e.id == spell) }

/// A board for `me` with a Grizzly Bears, a Hill Giant and a Forest on the
/// other side and a Grizzly Bears card in the graveyard of `me`.
fn table(me: PlayerId) -> (GameState, ObjectId, ObjectId) {
    let mut s = board(me);
    let bears = put(&mut s, 1 - me, Zone::Battlefield, "Grizzly Bears");
    let giant = put(&mut s, 1 - me, Zone::Battlefield, "Hill Giant");
    put(&mut s, 1 - me, Zone::Battlefield, "Forest");
    put(&mut s, me, Zone::Graveyard(me), "Grizzly Bears");
    (s, bears, giant)
}

/// The cast of a card of the table: an Aura goes on the caster's own creature,
/// Scourge of the Skyclaves is kicked.
fn cast_from_the_table(s: GameState, me: PlayerId, name: &str) -> (GameState, ObjectId) {
    let mut s = s;
    if name == "Scourge of the Skyclaves" {
        float(&mut s, me, ManaColor::Black, 1);
        float(&mut s, me, ManaColor::Colorless, 4);
        return cast(s, me, name, kicked);
    }
    if AURAS.contains(&name) {
        let mine = put(&mut s, me, Zone::Battlefield, "Runeclaw Bear");
        return cast(s, me, name, at(mine));
    }
    cast(s, me, name, any)
}

/// Whoever is asked for a trigger's targets takes the first choice offered.
fn choose_first(mut s: GameState) -> GameState {
    for _ in 0..4 {
        if s.pending_choice.is_none() { break; }
        s = act(s, "a choice", |a| !a.is_pass() && !matches!(a, Action::Concede));
    }
    s
}

const AURAS: &[&str] = &[
    "Supernatural Rescue", "Taught by Bruce Tarl", "Taught by Narset", "Taught by Serra",
    "Taught by Surrak", "Taught by Vito",
];

/// Every card this item wrote or moved.
const CARDS: &[&str] = &[
    // Written in full.
    "Nulldrifter", "Petrifying Meddler", "Scourge of the Skyclaves", "Supernatural Rescue",
    "The Beast, Deathless Prince", "Artisan of Kozilek", "Bearer of Silence",
    "Taught by Bruce Tarl", "Taught by Narset", "Taught by Serra", "Taught by Surrak", "Taught by Vito",
    // Moved from "whenever you cast a spell".
    "Mockery of Nature", "Vexing Scuttler", "Elder Deep-Fiend", "Wretched Gryff", "Jeskai Baller",
    "Kozilek, Compleated", "Devourer of Destiny", "Eldrazi Repurposer",
    "Spawn-Gang Commander", "Titans' Vanguard", "Writhing Chrysalis", "Demigod of Revenge",
    "Ulamog, the Infinite Gyre", "Emrakul and Chatterfang", "Kallist Rhoka", "The Water Maro",
    "World Breaker", "Emrakul, the Aeons Torn",
];

// ---------------------------------------------------------------------------
// The table
// ---------------------------------------------------------------------------

/// Cast, each card has one trigger of its own, and the spell is still on the
/// stack. A spell its controller casts in response adds none.
fn once_for_its_own_cast(cards: &[&str]) {
    let mut wrong = Vec::new();
    for name in cards {
        for me in 0..2 {
            let (s, _, _) = table(me);
            let (s, spell) = cast_from_the_table(s, me, name);
            let s = choose_first(s);
            let first = (triggers(&s, spell), on_stack(&s, spell));
            // A Shock at the other player, in response.
            let (s, _) = cast(s, me, "Shock", at_player(1 - me));
            let s = choose_first(s);
            let after = triggers(&s, spell);
            if first != (1, true) || after != 1 {
                wrong.push(format!("{name} cast by {me}: {} of its own with the spell on the stack {}, {after} after a Shock in response", first.0, first.1));
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn a_card_written_in_full_triggers_once_for_its_own_cast() { once_for_its_own_cast(&CARDS[..12]); }

#[test]
fn a_card_moved_from_whenever_you_cast_triggers_once_for_its_own_cast() { once_for_its_own_cast(&CARDS[12..]); }

/// A copy already on the battlefield does not answer the casting of another,
/// nor of any other spell.
#[test]
fn a_copy_on_the_battlefield_does_not_trigger() {
    let mut wrong = Vec::new();
    for name in &CARDS[12..] {
        for other in [*name, "Shock"] {
            let (mut s, _, _) = table(0);
            let there = put(&mut s, 0, Zone::Battlefield, name);
            let (s, _) = if other == "Shock" {
                cast(s, 0, "Shock", at_player(1))
            } else {
                cast_from_the_table(s, 0, name)
            };
            let s = choose_first(s);
            // Kallist Rhoka has prowess, which a Shock does trigger.
            let prowess = usize::from(*name == "Kallist Rhoka" && other == "Shock");
            if triggers(&s, there) != prowess {
                wrong.push(format!("{name} on the battlefield: {} triggers when {other} is cast", triggers(&s, there)));
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// Put onto the battlefield without being cast, a card of those written in
/// full does none of what its cast trigger does: nobody draws, nothing is
/// tapped or changes sides, no life is lost.
#[test]
fn put_onto_the_battlefield_without_being_cast_it_does_nothing() {
    for name in &CARDS[..12] {
        let (mut s, bears, giant) = table(0);
        float(&mut s, 0, ManaColor::Colorless, 2);
        let card = put(&mut s, 0, Zone::Graveyard(0), name);
        let before = (hand(&s, 0), s.player(0).life, s.player(1).life);
        Effect::ReturnFromGraveyardToBattlefield { target: card }.execute(&mut s);
        let s = settle(pass(s), true, 0);
        assert_eq!((hand(&s, 0), s.player(0).life, s.player(1).life), before, "{name}");
        for theirs in [bears, giant] {
            let o = s.objects.get(theirs).unwrap_or_else(|| panic!("{name}: their creature is gone"));
            assert_eq!((o.controller, o.status.tapped, o.zone), (1, false, Zone::Battlefield), "{name}");
        }
        assert_eq!(of(&s, Zone::Graveyard(0), "Grizzly Bears").len(), 1, "{name}: the card in the graveyard");
    }
}

// ---------------------------------------------------------------------------
// A countered spell
// ---------------------------------------------------------------------------

/// The other player counters `spell` with the trigger on the stack above it.
fn counter(s: GameState, me: PlayerId, spell: ObjectId) -> GameState {
    let s = pass(s);
    let (s, _) = cast(s, 1 - me, "Counterspell", at(spell));
    s
}

/// Nulldrifter is countered in response to its trigger: its controller still
/// draws two cards.
#[test]
fn a_countered_nulldrifter_still_draws() {
    let (s, _, _) = table(0);
    let (s, spell) = cast(s, 0, "Nulldrifter", any);
    assert_eq!(triggers(&s, spell), 1);
    let s = settle(counter(s, 0, spell), true, 0);
    assert_eq!((of(&s, Zone::Graveyard(0), "Nulldrifter").len(), of(&s, Zone::Battlefield, "Nulldrifter").len()), (1, 0));
    assert_eq!(hand(&s, 0), 2, "two cards");
}

/// The same for Petrifying Meddler, whose trigger has a target, and for Taught
/// by Surrak, an Aura.
#[test]
fn a_countered_meddler_still_taps_and_a_countered_aura_still_draws() {
    let (s, bears, _) = table(0);
    let (s, spell) = cast(s, 0, "Petrifying Meddler", any);
    let s = aim(s, &[TargetChoice::Object(bears)]);
    let s = settle(counter(s, 0, spell), true, 0);
    assert_eq!(of(&s, Zone::Graveyard(0), "Petrifying Meddler").len(), 1);
    let o = s.objects.get(bears).unwrap();
    assert_eq!((o.status.tapped, o.counters.get(&CounterKind::Stun).copied()), (true, Some(1)));

    let (mut s, _, _) = table(0);
    let mine = put(&mut s, 0, Zone::Battlefield, "Runeclaw Bear");
    let (s, spell) = cast(s, 0, "Taught by Surrak", at(mine));
    let s = settle(counter(s, 0, spell), true, 0);
    assert_eq!((of(&s, Zone::Graveyard(0), "Taught by Surrak").len(), hand(&s, 0)), (1, 1));
}

// ---------------------------------------------------------------------------
// What each one does
// ---------------------------------------------------------------------------

/// Nulldrifter's two cards are drawn before the creature resolves.
#[test]
fn nulldrifter_draws_two_with_the_spell_still_on_the_stack() {
    let (s, _, _) = table(0);
    let (s, spell) = cast(s, 0, "Nulldrifter", any);
    let s = settle(s, true, 1);
    assert!(on_stack(&s, spell));
    assert_eq!(hand(&s, 0), 2);
}

/// Each "Taught by" Aura draws its card when cast, and only then.
#[test]
fn a_taught_by_aura_draws_when_cast() {
    for name in &AURAS[1..] {
        let (mut s, _, _) = table(0);
        let mine = put(&mut s, 0, Zone::Battlefield, "Runeclaw Bear");
        let (s, spell) = cast(s, 0, name, at(mine));
        let s = settle(s, true, 1);
        assert!(on_stack(&s, spell), "{name}");
        assert_eq!(hand(&s, 0), 1, "{name}: drawn on the cast");
        let s = settle(s, true, 0);
        assert_eq!((hand(&s, 0), of(&s, Zone::Battlefield, name).len()), (1, 1), "{name}: nothing more on entering");
    }
}

/// Petrifying Meddler taps and stuns up to one target creature.
#[test]
fn petrifying_meddler_taps_and_stuns_up_to_one() {
    let (s, bears, _) = table(0);
    let (s, spell) = cast(s, 0, "Petrifying Meddler", any);
    let s = settle(aim(s, &[TargetChoice::Object(bears)]), true, 1);
    assert!(on_stack(&s, spell));
    let o = s.objects.get(bears).unwrap();
    assert_eq!((o.status.tapped, o.counters.get(&CounterKind::Stun).copied()), (true, Some(1)));

    // "Up to one": none.
    let (s, bears, giant) = table(0);
    let (s, _) = cast(s, 0, "Petrifying Meddler", any);
    let s = settle(aim(s, &[]), true, 0);
    assert!(!s.objects.get(bears).unwrap().status.tapped && !s.objects.get(giant).unwrap().status.tapped);
}

/// Supernatural Rescue taps up to two creatures its caster does not control,
/// and cannot aim at the caster's own.
#[test]
fn supernatural_rescue_taps_two_of_the_other_players_creatures() {
    let (mut s, bears, giant) = table(0);
    let mine = put(&mut s, 0, Zone::Battlefield, "Runeclaw Bear");
    let (s, spell) = cast(s, 0, "Supernatural Rescue", at(mine));
    assert!(!legal_actions(&s, reg()).iter().any(|a| chosen(a).is_some_and(|t| t.contains(&TargetChoice::Object(mine)))),
        "its caster's creature is no target");
    let both = [TargetChoice::Object(bears), TargetChoice::Object(giant)];
    let s = act(s, "both", |a| chosen(a).is_some_and(|t| t.len() == 2 && both.iter().all(|x| t.contains(x))));
    let s = settle(s, true, 1);
    assert!(on_stack(&s, spell));
    assert!(s.objects.get(bears).unwrap().status.tapped && s.objects.get(giant).unwrap().status.tapped);
    assert!(!s.objects.get(mine).unwrap().status.tapped);
}

/// Scourge of the Skyclaves, kicked: each player loses half their life,
/// rounded up, and still does when the Scourge is countered in response.
/// Not kicked, it has no trigger.
#[test]
fn scourge_of_the_skyclaves_halves_life_when_kicked() {
    for countered in [false, true] {
        let (mut s, _, _) = table(0);
        s.player_mut(1).life = 7;
        let (s, spell) = cast_from_the_table(s, 0, "Scourge of the Skyclaves");
        assert_eq!(triggers(&s, spell), 1);
        let s = if countered { settle(counter(s, 0, spell), true, 0) } else { settle(s, true, 1) };
        assert_eq!((s.player(0).life, s.player(1).life), (10, 3), "countered: {countered}");
    }
    let (s, _, _) = table(0);
    let (s, spell) = cast(s, 0, "Scourge of the Skyclaves", |a| !kicked(a));
    assert_eq!((triggers(&s, spell), s.pending_choice.is_some()), (0, false), "not kicked");
    let s = settle(s, true, 0);
    assert_eq!((s.player(0).life, s.player(1).life), (20, 20));
}

/// The Beast, Deathless Prince takes a creature for the turn: untapped, with
/// menace and haste, and back with its controller after the cleanup step.
#[test]
fn the_beast_takes_a_creature_until_end_of_turn() {
    let (mut s, bears, _) = table(0);
    s.objects.get_mut(bears).unwrap().status.tapped = true;
    let (s, spell) = cast(s, 0, "The Beast, Deathless Prince", any);
    let s = settle(aim(s, &[TargetChoice::Object(bears)]), true, 1);
    assert!(on_stack(&s, spell));
    let o = s.objects.get(bears).unwrap();
    assert_eq!((o.controller, o.status.tapped), (0, false));
    assert!(s.has_keyword(bears, &KeywordAbility::Menace) && s.has_keyword(bears, &KeywordAbility::Haste));
    let mut s = settle(s, true, 0);
    // Through the turn, attacking with nothing.
    for _ in 0..40 {
        if s.turn.active_player == 1 { break; }
        let stay_home = |a: &Action| matches!(a, Action::DeclareAttackers { attackers } if attackers.is_empty());
        s = if legal_actions(&s, reg()).iter().any(stay_home) { act(s, "no attack", stay_home) } else { settle(pass(s), true, 0) };
    }
    assert_eq!(s.turn.active_player, 1, "the next turn");
    assert_eq!(s.objects.get(bears).unwrap().controller, 1);
    assert!(!s.has_keyword(bears, &KeywordAbility::Haste));
}

/// Artisan of Kozilek: its controller may return the creature card, and with
/// none in the graveyard there is no trigger.
#[test]
fn artisan_of_kozilek_may_return_a_creature_card() {
    for yes in [true, false] {
        let (s, _, _) = table(0);
        let card = of(&s, Zone::Graveyard(0), "Grizzly Bears")[0];
        let (s, spell) = cast(s, 0, "Artisan of Kozilek", any);
        let s = aim(s, &[TargetChoice::Object(card)]);
        assert_eq!(triggers(&s, spell), 1);
        let s = settle(s, yes, 1);
        assert!(on_stack(&s, spell));
        let mine = |s: &GameState, zone| of(s, zone, "Grizzly Bears").iter()
            .filter(|id| s.objects.get(**id).unwrap().owner == 0).count();
        assert_eq!((mine(&s, Zone::Battlefield), mine(&s, Zone::Graveyard(0))),
            (usize::from(yes), usize::from(!yes)), "answered {yes}");
    }
    let mut s = board(0);
    put(&mut s, 0, Zone::Graveyard(0), "Shock");
    let (s, spell) = cast(s, 0, "Artisan of Kozilek", any);
    assert_eq!((triggers(&s, spell), s.pending_choice.is_some()), (0, false), "no creature card to target");
}

/// Bearer of Silence: {1}{C} paid, the target opponent sacrifices a creature;
/// declined, nothing; and colored mana does not pay for {C}.
#[test]
fn bearer_of_silence_may_pay_for_a_sacrifice() {
    for (extra, yes, left) in [
        (ManaColor::Colorless, true, 0),
        (ManaColor::Colorless, false, 1),
        (ManaColor::Black, true, 1),
    ] {
        let mut s = board(0);
        put(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
        let (mut s, spell) = cast(s, 0, "Bearer of Silence", any);
        float(&mut s, 0, extra, 2);
        let s = choose_first(s);
        assert_eq!(triggers(&s, spell), 1);
        let s = settle(s, yes, 1);
        assert!(on_stack(&s, spell));
        assert_eq!(of(&s, Zone::Battlefield, "Grizzly Bears").len(), left, "{extra:?} floating, answered {yes}");
    }
}

/// The Water Maro's token copy is made when the spell is cast, not later. (The
/// copy is still legendary, which the file states as a gap, so nothing is
/// asserted past the cast.)
#[test]
fn the_water_maro_makes_its_copy_when_cast() {
    let (s, _, _) = table(0);
    let (s, spell) = cast(s, 0, "The Water Maro", any);
    let s = settle(s, true, 1);
    assert!(on_stack(&s, spell));
    let copies = of(&s, Zone::Battlefield, "The Water Maro");
    assert_eq!(copies.len(), 1, "a token copy, with the spell still on the stack");
    assert!(s.objects.get(copies[0]).unwrap().is_token);
}
