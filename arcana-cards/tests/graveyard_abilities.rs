// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5ov: "Return this card from your graveyard" is an ability of the card
//! in the graveyard.
//!
//! It is registered there (`ActivationZone::Graveyard`), so it is offered
//! while the card is in its owner's graveyard and not while it is on the
//! battlefield, at the printed cost and only when the text lets it be
//! activated. Each card is played here through its resolution.

use std::sync::OnceLock;

use arcana_core::actions::{Action, AdditionalCostPayment, ChoiceResponse};
use arcana_core::effects::{CommodityToken, Effect, KeywordAbility};
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::mana::ManaCostComponent as Pip;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{ActivationZone, CardRegistry};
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
            // A creature that attacks each combat if able leaves no other choice.
            .or_else(|| legal.iter().find(|a| matches!(a, Action::DeclareAttackers { .. })))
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

/// The one card named `name` on the battlefield: a new object, not `old`.
fn back_as_a_new_object(s: &GameState, name: &str, old: ObjectId) -> ObjectId {
    let back = named_in(s, Zone::Battlefield, name);
    assert_eq!(back.len(), 1, "{name} is on the battlefield: it is in {:?}", zone_of(s, name));
    assert_ne!(back[0], old, "{name} came back as a new object");
    back[0]
}

// ---- abilities and what a permanent holds ------------------------------------------

/// Player 0 activates the ability of `source`, at `target` if it has one,
/// and it resolves.
fn activate(s: GameState, source: ObjectId, target: Option<ObjectId>) -> GameState {
    resolve(act(s, "the ability", |a| matches!(a, Action::ActivateAbility { source: from, targets, .. }
        if *from == source && match target {
            Some(t) => aims_at(&targets.targets, t),
            None => targets.targets.is_empty(),
        })))
}

const B: ManaColor = ManaColor::Black;
const C: ManaColor = ManaColor::Colorless;
const G: ManaColor = ManaColor::Green;

fn tapped(s: &GameState, id: ObjectId) -> bool { s.objects.get(id).unwrap().is_tapped() }
fn named(s: &GameState, id: ObjectId, counter: &str) -> u32 {
    s.objects.get(id).unwrap().count_counters(CounterKind::Named(sym(counter)))
}

/// Player 0 attacks player 1 with `attacker` alone; what that triggers is on
/// the stack or asking for its target.
fn attack_with(s: GameState, attacker: ObjectId) -> GameState {
    let s = until(s, "got to the declaration of attackers", |s| s.turn.step == Step::DeclareAttackers);
    ordered(act(s, "the attack", |a| matches!(a, Action::DeclareAttackers { attackers }
        if attackers.len() == 1 && attackers[0].attacker == attacker)))
}

// ---- the ability in the graveyard ---------------------------------------------

const R: ManaColor = ManaColor::Red;

/// The mana of `name`'s ability in the graveyard, pip by pip.
fn ability_mana(name: &str) -> Vec<ManaColor> {
    let card = reg().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let ability = reg().get(card).unwrap().activated_abilities.iter()
        .find(|a| a.activation_zone == ActivationZone::Graveyard)
        .unwrap_or_else(|| panic!("{name} has no ability in the graveyard"));
    ability.cost.mana_cost.components.iter().flat_map(|pip| match pip {
        Pip::Generic(n) => vec![C; *n as usize],
        Pip::Colored(Color::White) => vec![ManaColor::White],
        Pip::Colored(Color::Blue) => vec![ManaColor::Blue],
        Pip::Colored(Color::Black) => vec![B],
        Pip::Colored(Color::Red) => vec![R],
        Pip::Colored(Color::Green) => vec![G],
        other => panic!("{name}: a {other:?} in the cost"),
    }).collect()
}

/// `name` in player 0's `zone`, with exactly the mana of its ability in the pool.
fn with_its_mana(s: &mut GameState, zone: Zone, name: &str) -> ObjectId {
    let id = put(s, 0, zone, name);
    mana(s, 0, &ability_mana(name));
    id
}

/// Is an ability of `id` among what the player with priority may do?
fn offered(s: &GameState, id: ObjectId) -> bool {
    legal_actions(s, reg()).iter().any(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == id))
}

/// The upkeep of `whose` turn, player 0 to act.
fn upkeep(mut s: GameState, whose: PlayerId) -> GameState {
    s.turn.active_player = whose;
    s.turn.phase = Phase::Beginning;
    s.turn.step = Step::Upkeep;
    s.priority.give_to(0);
    s
}

fn finality(s: &GameState, id: ObjectId) -> u32 { named(s, id, "finality") }

/// Whoever is asked something takes the first answer, until nobody is asked.
fn answered(mut s: GameState) -> GameState {
    for _ in 0..10 {
        if s.pending_choice.is_none() { return resolve(s); }
        s = act(s, "an answer", |a| matches!(a, Action::SubmitResolutionChoice { .. }));
    }
    panic!("still asked: {:?}", s.pending_choice.map(|c| c.kind));
}

/// The cards whose ability was registered on the battlefield or in the hand,
/// or returned nothing: offered in the graveyard for the printed mana, never
/// on the battlefield.
#[test]
fn the_ability_is_offered_in_the_graveyard_and_not_on_the_battlefield() {
    for (name, to_the_battlefield) in [
        ("Durable Coilbug", false), ("Sanitarium Skeleton", false), ("Merchant of Many Hats", false),
        ("Jungle Creeper", false), ("Tunnel Rats", true), ("Persistent Specimen", true),
        ("Death Tyrant", true), ("Teacher's Pest", true),
    ] {
        let mut s = board();
        let on = with_its_mana(&mut s, Zone::Battlefield, name);
        assert!(!offered(&s, on), "{name}: nothing to activate on the battlefield");

        let mut s = board();
        let card = with_its_mana(&mut s, Zone::Graveyard(0), name);
        assert!(offered(&s, card), "{name}: offered in the graveyard");
        let s = activate(s, card, None);
        if to_the_battlefield {
            assert!(tapped(&s, back_as_a_new_object(&s, name, card)), "{name}: tapped");
        } else {
            assert_eq!(zone_of(&s, name), Zone::Hand(0), "{name}");
        }

        // Another player's graveyard is not yours.
        let mut s = board();
        let theirs = put(&mut s, 1, Zone::Graveyard(1), name);
        mana(&mut s, 0, &ability_mana(name));
        assert!(!offered(&s, theirs), "{name}: not from an opponent's graveyard");
    }
}

/// Ghoulsteed: "{2}{B}, Discard two cards: Return this card from your
/// graveyard to the battlefield tapped."
#[test]
fn ghoulsteed_asks_for_two_discards() {
    let mut s = board();
    let steed = with_its_mana(&mut s, Zone::Graveyard(0), "Ghoulsteed");
    put(&mut s, 0, Zone::Hand(0), "Forest");
    assert!(!offered(&s, steed), "one card in hand is not two");
    put(&mut s, 0, Zone::Hand(0), "Runeclaw Bear");
    let s = activate(s, steed, None);
    assert!(tapped(&s, back_as_a_new_object(&s, "Ghoulsteed", steed)));
    assert_eq!(s.objects.count_in_zone(Zone::Hand(0)), 0, "both cards were discarded");
    assert_eq!(zone_of(&s, "Runeclaw Bear"), Zone::Graveyard(0));
}

/// Fleshless Gladiator: "Corrupted — {2}{B}: Return this card from your
/// graveyard to the battlefield tapped. You lose 1 life. Activate only if an
/// opponent has three or more poison counters."
#[test]
fn fleshless_gladiator_needs_three_poison_and_costs_a_life() {
    let mut s = board();
    let gladiator = with_its_mana(&mut s, Zone::Graveyard(0), "Fleshless Gladiator");
    s.player_mut(1).poison_counters = 2;
    assert!(!offered(&s, gladiator), "two poison counters are not three");
    s.player_mut(1).poison_counters = 3;
    let life = s.players[0].life;
    let s = activate(s, gladiator, None);
    assert!(tapped(&s, back_as_a_new_object(&s, "Fleshless Gladiator", gladiator)));
    assert_eq!(s.players[0].life, life - 1);
}

/// "... to the battlefield with a finality counter on it. Activate only if
/// ... and only as a sorcery."
#[test]
fn a_finality_counter_comes_with_the_card() {
    // Relentless X-ATM092: "{8}: ... tapped with a finality counter on it."
    // No timing is printed: any time you have priority.
    let mut s = upkeep(board(), 1);
    let robot = with_its_mana(&mut s, Zone::Graveyard(0), "Relentless X-ATM092");
    let s = activate(s, robot, None);
    let back = back_as_a_new_object(&s, "Relentless X-ATM092", robot);
    assert!(tapped(&s, back), "X-ATM092 tapped");
    assert_eq!(finality(&s, back), 1, "X-ATM092");

    // Uchbenbak: eight or more permanent cards in your graveyard, itself among them.
    let mut s = board();
    let uchbenbak = with_its_mana(&mut s, Zone::Graveyard(0), "Uchbenbak, the Great Mistake");
    for _ in 0..6 { put(&mut s, 0, Zone::Graveyard(0), "Forest"); }
    put(&mut s, 0, Zone::Graveyard(0), "Shock");
    assert!(!offered(&s, uchbenbak), "seven permanent cards and an instant are not eight");
    put(&mut s, 0, Zone::Graveyard(0), "Forest");
    assert!(!offered(&upkeep(s.clone(), 0), uchbenbak), "only as a sorcery");
    let s = activate(s, uchbenbak, None);
    let back = back_as_a_new_object(&s, "Uchbenbak, the Great Mistake", uchbenbak);
    assert_eq!(finality(&s, back), 1, "Uchbenbak");
    assert!(!tapped(&s, back), "Uchbenbak untapped");

    // Delirium: four or more card types among cards in your graveyard.
    for name in ["Balustrade Wurm", "Resurrected Cultist"] {
        let mut s = board();
        let card = with_its_mana(&mut s, Zone::Graveyard(0), name);
        put(&mut s, 0, Zone::Graveyard(0), "Forest");
        put(&mut s, 0, Zone::Graveyard(0), "Shock");
        assert!(!offered(&s, card), "{name}: creature, land and instant are three types");
        put(&mut s, 0, Zone::Graveyard(0), "Divination");
        assert!(!offered(&upkeep(s.clone(), 0), card), "{name}: only as a sorcery");
        let s = activate(s, card, None);
        assert_eq!(finality(&s, back_as_a_new_object(&s, name, card)), 1, "{name}");
    }
}

/// Nim Devourer: "{B}{B}: Return this card from your graveyard to the
/// battlefield, then sacrifice a creature. Activate only during your upkeep."
#[test]
fn nim_devourer_returns_in_your_upkeep_and_a_creature_is_sacrificed() {
    let mut s = board();
    let devourer = with_its_mana(&mut s, Zone::Graveyard(0), "Nim Devourer");
    let bear = put(&mut s, 0, Zone::Battlefield, "Runeclaw Bear");
    assert!(!offered(&s, devourer), "not in a main phase");
    assert!(!offered(&upkeep(s.clone(), 1), devourer), "not in an opponent's upkeep");
    let s = answered(activate(upkeep(s, 0), devourer, None));
    // It came back, and one of the two creatures was sacrificed.
    let left = named_in(&s, Zone::Battlefield, "Nim Devourer").len() + named_in(&s, Zone::Battlefield, "Runeclaw Bear").len();
    assert_eq!(left, 1, "one creature was sacrificed");
    let now = [Zone::Battlefield, Zone::Graveyard(0)].into_iter()
        .flat_map(|z| named_in(&s, z, "Nim Devourer")).collect::<Vec<_>>();
    assert!(now.len() == 1 && now[0] != devourer, "the Devourer moved: it is a new object");
    assert!(zone_of(&s, "Runeclaw Bear") == Zone::Graveyard(0) || s.objects.get(bear).is_some());

    // With no other creature it is the Devourer that is sacrificed.
    let mut s = upkeep(board(), 0);
    let devourer = with_its_mana(&mut s, Zone::Graveyard(0), "Nim Devourer");
    let s = answered(activate(s, devourer, None));
    assert_eq!(zone_of(&s, "Nim Devourer"), Zone::Graveyard(0));
    assert_ne!(named_in(&s, Zone::Graveyard(0), "Nim Devourer"), [devourer], "it left the graveyard and came back to it");
}

/// "Activate only during your upkeep": not in a main phase, where sorcery
/// timing had put these, and not in another player's upkeep.
#[test]
fn an_upkeep_ability_is_offered_in_your_upkeep_alone() {
    type Setup = fn(&mut GameState);
    let nothing: Setup = |_| {};
    let a_card_in_hand: Setup = |s| { put(s, 0, Zone::Hand(0), "Forest"); };
    let three_artifacts: Setup = |s| { for _ in 0..3 { put(s, 0, Zone::Battlefield, "Ornithopter"); } };
    let lands_with_a_swamp: Setup = |s| { for land in ["Swamp", "Forest"] { put(s, 0, Zone::Battlefield, land); } };
    for (name, setup, to_the_battlefield) in [
        ("Eternal Dragon", nothing, false), ("Undead Gladiator", a_card_in_hand, false),
        ("Firemane Angel", nothing, true), ("Shard Phoenix", nothing, false),
        ("Kuldotha Phoenix", three_artifacts, true), ("Coffin Puppets", lands_with_a_swamp, true),
    ] {
        let mut s = board();
        let card = with_its_mana(&mut s, Zone::Graveyard(0), name);
        setup(&mut s);
        assert!(!offered(&s, card), "{name}: not in a main phase");
        assert!(!offered(&upkeep(s.clone(), 1), card), "{name}: not in an opponent's upkeep");
        let s = upkeep(s, 0);
        assert!(offered(&s, card), "{name}: in your upkeep");
        let s = activate(s, card, None);
        if to_the_battlefield {
            back_as_a_new_object(&s, name, card);
        } else {
            assert_eq!(zone_of(&s, name), Zone::Hand(0), "{name}");
        }
    }

    // The other half of the two that print a second condition.
    let mut s = upkeep(board(), 0);
    let phoenix = with_its_mana(&mut s, Zone::Graveyard(0), "Kuldotha Phoenix");
    for _ in 0..2 { put(&mut s, 0, Zone::Battlefield, "Ornithopter"); }
    assert!(!offered(&s, phoenix), "Kuldotha Phoenix: two artifacts are not three");
    let mut s = upkeep(board(), 0);
    let puppets = with_its_mana(&mut s, Zone::Graveyard(0), "Coffin Puppets");
    for _ in 0..2 { put(&mut s, 0, Zone::Battlefield, "Forest"); }
    assert!(!offered(&s, puppets), "Coffin Puppets: no Swamp");
}

/// Coffin Puppets: "Sacrifice two lands: ..."
#[test]
fn coffin_puppets_takes_two_lands() {
    let mut s = upkeep(board(), 0);
    let puppets = put(&mut s, 0, Zone::Graveyard(0), "Coffin Puppets");
    put(&mut s, 0, Zone::Battlefield, "Swamp");
    put(&mut s, 0, Zone::Battlefield, "Forest");
    let s = activate(s, puppets, None);
    back_as_a_new_object(&s, "Coffin Puppets", puppets);
    assert_eq!(s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_land()).count(), 0, "both lands were sacrificed");
}

/// "Activate only if ...": each printed condition gates the ability.
#[test]
fn a_printed_condition_gates_the_ability() {
    // Bloodsoaked Champion: "Raid — ... Activate only if you attacked this turn."
    let mut s = board();
    let champion = put(&mut s, 0, Zone::Graveyard(0), "Bloodsoaked Champion");
    let bear = put(&mut s, 0, Zone::Battlefield, "Runeclaw Bear");
    mana(&mut s, 0, &ability_mana("Bloodsoaked Champion"));
    assert!(!offered(&s, champion), "Bloodsoaked Champion: you have not attacked");
    let mut s = until(attack_with(s, bear), "got to the second main phase", |s| s.turn.phase == Phase::PostCombatMain);
    mana(&mut s, 0, &ability_mana("Bloodsoaked Champion"));
    let s = activate(s, champion, None);
    back_as_a_new_object(&s, "Bloodsoaked Champion", champion);

    // Feasting Troll King: "Sacrifice three Foods: ... Activate only during your turn."
    let mut s = board();
    let king = put(&mut s, 0, Zone::Graveyard(0), "Feasting Troll King");
    Effect::CreateCommodityToken { controller: 0, kind: CommodityToken::Food, count: 3 }.execute(&mut s);
    let mut theirs = s.clone();
    theirs.turn.active_player = 1;
    assert!(!offered(&theirs, king), "Feasting Troll King: not in an opponent's turn");
    // No timing beyond the turn: in your upkeep too.
    let s = activate(upkeep(s, 0), king, None);
    back_as_a_new_object(&s, "Feasting Troll King", king);

    // Cleaving Reaper: "Pay 3 life: ... Activate only if you had an Angel or
    // Berserker enter the battlefield under your control this turn."
    let mut s = board();
    let reaper = put(&mut s, 0, Zone::Graveyard(0), "Cleaving Reaper");
    put(&mut s, 0, Zone::Battlefield, "Runeclaw Bear");
    assert!(!offered(&s, reaper), "Cleaving Reaper: no Angel or Berserker entered");
    let s = resolve(cast(s, "Serra Angel", None).0);
    let life = s.players[0].life;
    let s = activate(s, reaper, None);
    assert_eq!(zone_of(&s, "Cleaving Reaper"), Zone::Hand(0));
    assert_eq!(s.players[0].life, life - 3);

    // Vivien's Jaguar: "... Activate only if you control a Vivien planeswalker."
    let mut s = board();
    let jaguar = with_its_mana(&mut s, Zone::Graveyard(0), "Vivien's Jaguar");
    assert!(!offered(&s, jaguar), "Vivien's Jaguar: no Vivien");
    put(&mut s, 0, Zone::Battlefield, "Vivien Reid");
    let s = activate(s, jaguar, None);
    assert_eq!(zone_of(&s, "Vivien's Jaguar"), Zone::Hand(0));

    // Gutterbones: "... Activate only during your turn and only if an opponent
    // lost life this turn." No sorcery timing: in your upkeep too.
    let mut s = upkeep(board(), 0);
    let bones = with_its_mana(&mut s, Zone::Graveyard(0), "Gutterbones");
    assert!(!offered(&s, bones), "Gutterbones: no opponent lost life");
    Effect::LoseLife { player: 1, amount: 1 }.execute(&mut s);
    assert!(!offered(&upkeep(s.clone(), 1), bones), "Gutterbones: not in an opponent's turn");
    let s = activate(s, bones, None);
    assert_eq!(zone_of(&s, "Gutterbones"), Zone::Hand(0));
}

/// "Exile ... from your graveyard" as part of the cost.
#[test]
fn a_card_exiled_from_the_graveyard_pays_for_the_return() {
    // Bin Chicken: "{3}{B}{B}, Exile an artifact card from your graveyard: ..."
    let mut s = board();
    let chicken = with_its_mana(&mut s, Zone::Graveyard(0), "Bin Chicken");
    put(&mut s, 0, Zone::Graveyard(0), "Forest");
    assert!(!offered(&s, chicken), "Bin Chicken: no artifact card to exile");
    put(&mut s, 0, Zone::Graveyard(0), "Ornithopter");
    let s = answered(activate(s, chicken, None));
    back_as_a_new_object(&s, "Bin Chicken", chicken);
    assert_eq!(zone_of(&s, "Ornithopter"), Zone::Exile);

    // Postmortem Professor: "{1}{B}, Exile an instant or sorcery card from
    // your graveyard: ..."
    for paid_with in ["Shock", "Divination"] {
        let mut s = board();
        let professor = with_its_mana(&mut s, Zone::Graveyard(0), "Postmortem Professor");
        put(&mut s, 0, Zone::Graveyard(0), "Ornithopter");
        assert!(!offered(&s, professor), "Postmortem Professor: no instant or sorcery card to exile");
        put(&mut s, 0, Zone::Graveyard(0), paid_with);
        let s = activate(s, professor, None);
        back_as_a_new_object(&s, "Postmortem Professor", professor);
        assert_eq!(zone_of(&s, paid_with), Zone::Exile);
        assert_eq!(zone_of(&s, "Ornithopter"), Zone::Graveyard(0));
    }

    // Salvage Titan: "Exile three artifact cards from your graveyard: Return
    // this card from your graveyard to your hand."
    let mut s = board();
    let titan = put(&mut s, 0, Zone::Graveyard(0), "Salvage Titan");
    let thopters: Vec<ObjectId> = (0..3).map(|_| put(&mut s, 0, Zone::Graveyard(0), "Ornithopter")).collect();
    let s = resolve(act(s, "the ability, paid with the three Ornithopters", |a| matches!(a,
        Action::ActivateAbility { source, additional_costs, .. } if *source == titan
            && matches!(additional_costs.as_slice(), [AdditionalCostPayment::ExileFromGraveyard(cards)]
                if thopters.iter().all(|t| cards.contains(t))))));
    assert_eq!(zone_of(&s, "Salvage Titan"), Zone::Hand(0));
    assert_eq!(named_in(&s, Zone::Exile, "Ornithopter").len(), 3);
    // The Titan is an artifact card too. Exiled for its own cost, it is not returned.
    let mut s = board();
    let titan = put(&mut s, 0, Zone::Graveyard(0), "Salvage Titan");
    for _ in 0..2 { put(&mut s, 0, Zone::Graveyard(0), "Ornithopter"); }
    let s = activate(s, titan, None);
    assert_eq!(zone_of(&s, "Salvage Titan"), Zone::Exile);
}

/// Razorlash Transmogrant: "{4}{B}{B}: ... with a +1/+1 counter on it. This
/// ability costs {4} less to activate if an opponent controls four or more
/// nonbasic lands."
#[test]
fn razorlash_transmogrant_costs_four_less_against_four_nonbasic_lands() {
    let mut s = board();
    let zombie = put(&mut s, 0, Zone::Graveyard(0), "Razorlash Transmogrant");
    mana(&mut s, 0, &[B, B]);
    for _ in 0..4 { put(&mut s, 1, Zone::Battlefield, "Forest"); }
    for _ in 0..3 { put(&mut s, 1, Zone::Battlefield, "Wasteland"); }
    for _ in 0..4 { put(&mut s, 0, Zone::Battlefield, "Wasteland"); }
    assert!(!offered(&s, zombie), "three nonbasic lands, four basic ones, and your own: the full cost");
    put(&mut s, 1, Zone::Battlefield, "Wasteland");
    let s = activate(s, zombie, None);
    let back = back_as_a_new_object(&s, "Razorlash Transmogrant", zombie);
    assert_eq!(s.objects.get(back).unwrap().count_counters(CounterKind::PlusOnePlusOne), 1);
}

/// "... to the battlefield transformed. Activate only as a sorcery."
#[test]
fn a_card_returned_transformed_is_its_back_face() {
    // Garland, Knight of Cornelia comes back as Chaos, the Endless.
    let mut s = board();
    let garland = with_its_mana(&mut s, Zone::Graveyard(0), "Garland, Knight of Cornelia");
    assert!(!offered(&upkeep(s.clone(), 0), garland), "Garland: only as a sorcery");
    let s = activate(s, garland, None);
    let chaos = back_as_a_new_object(&s, "Chaos, the Endless", garland);
    assert_eq!(s.objects.get(chaos).unwrap().visible_face, 1);
    assert_eq!(arcana_core::script::power_of(&s, chaos), 5);
    assert!(s.has_keyword(chaos, &KeywordAbility::Flying));
    // "Whenever you cast a noncreature spell, surveil 1" is Garland's.
    let (s, _) = cast(s, "Shock", Some(chaos));
    assert_eq!(s.stack.len(), 1, "Chaos has no trigger for the spell: {:?}", s.stack);

    // Startled Awake, a sorcery, comes back as Persistent Nightmare.
    let mut s = board();
    let awake = with_its_mana(&mut s, Zone::Graveyard(0), "Startled Awake");
    assert!(!offered(&upkeep(s.clone(), 0), awake), "Startled Awake: only as a sorcery");
    let s = activate(s, awake, None);
    let nightmare = back_as_a_new_object(&s, "Persistent Nightmare", awake);
    assert!(s.is_creature_now(nightmare));
    assert_eq!(arcana_core::script::power_of(&s, nightmare), 1);
}

/// The Auras: "{N}: Return this card from your graveyard to your hand."
#[test]
fn an_aura_in_the_graveyard_returns_to_hand() {
    for name in ["Vineweft", "Talons of Wildwood", "Convenient Target", "Bestial Bloodline"] {
        let mut s = board();
        let aura = with_its_mana(&mut s, Zone::Graveyard(0), name);
        let s = activate(s, aura, None);
        assert_eq!(zone_of(&s, name), Zone::Hand(0), "{name}");
    }
}

/// Cult Conscript returns itself: not another card with its name, and nobody
/// is asked which.
#[test]
fn cult_conscript_returns_this_card() {
    let mut s = board();
    let first = put(&mut s, 0, Zone::Graveyard(0), "Cult Conscript");
    let second = put(&mut s, 0, Zone::Graveyard(0), "Cult Conscript");
    let theirs = put(&mut s, 1, Zone::Graveyard(1), "Cult Conscript");
    let bear = put(&mut s, 0, Zone::Battlefield, "Runeclaw Bear");
    let mut s = murder(s, bear);
    mana(&mut s, 0, &ability_mana("Cult Conscript"));
    let s = act(s, "the second Conscript's ability", |a| matches!(a, Action::ActivateAbility { source, .. } if *source == second));
    let s = resolve(s);
    assert!(s.pending_choice.is_none(), "nobody chooses a card: {:?}", s.pending_choice.as_ref().map(|c| &c.kind));
    assert_eq!(named_in(&s, Zone::Battlefield, "Cult Conscript").len(), 1);
    assert_eq!(named_in(&s, Zone::Graveyard(0), "Cult Conscript"), [first], "the first one stays");
    assert_eq!(named_in(&s, Zone::Graveyard(1), "Cult Conscript"), [theirs]);
}

/// Nemesis Phoenix: "{2}{R}: Return this card from your graveyard to the
/// battlefield tapped and attacking. Activate only during the declare
/// attackers step and only if you're attacking two or more opponents."
#[test]
fn nemesis_phoenix_joins_an_attack_on_two_opponents() {
    // Against one opponent it is never offered: not in a main phase, where
    // sorcery timing had put it, and not while attacking the one opponent.
    let mut s = board();
    let phoenix = with_its_mana(&mut s, Zone::Graveyard(0), "Nemesis Phoenix");
    let bear = put(&mut s, 0, Zone::Battlefield, "Runeclaw Bear");
    assert!(!offered(&s, phoenix), "not in a main phase");
    let mut s = attack_with(s, bear);
    mana(&mut s, 0, &ability_mana("Nemesis Phoenix"));
    assert!(!offered(&s, phoenix), "one opponent is not two");

    let mut s = GameState::new(3, 1);
    s.turn.active_player = 0;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    for p in 0..3 {
        for _ in 0..3 { put(&mut s, p, Zone::Library(p), "Forest"); }
    }
    let phoenix = put(&mut s, 0, Zone::Graveyard(0), "Nemesis Phoenix");
    let bears = [put(&mut s, 0, Zone::Battlefield, "Runeclaw Bear"), put(&mut s, 0, Zone::Battlefield, "Runeclaw Bear")];
    let s = until(s, "got to the declaration of attackers", |s| s.turn.step == Step::DeclareAttackers);
    let on = |a: &[AttackerDeclaration], bear: ObjectId, player: PlayerId| a.iter()
        .any(|d| d.attacker == bear && d.defending == DefendingEntity::Player(player));
    let mut s = ordered(act(s, "an attack on both opponents", |a| matches!(a, Action::DeclareAttackers { attackers }
        if attackers.len() == 2 && on(attackers, bears[0], 1) && on(attackers, bears[1], 2))));
    mana(&mut s, 0, &ability_mana("Nemesis Phoenix"));
    let s = activate(s, phoenix, None);
    let back = back_as_a_new_object(&s, "Nemesis Phoenix", phoenix);
    assert!(tapped(&s, back), "tapped");
    assert!(s.combat.as_ref().is_some_and(|c| c.attackers.iter().any(|a| a.object_id == back)), "attacking");
}
