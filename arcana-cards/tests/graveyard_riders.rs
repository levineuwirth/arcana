// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5ou: a card returned from a graveyard "tapped", "under your control" or
//! "with a counter on it" enters that way.
//!
//! The return itself says it (`Effect::ReturnFromGraveyardAs`; "tapped and
//! attacking" is `Effect::PutOntoBattlefieldTappedAttacking`), so the card is
//! never on the battlefield untapped, under its owner's control or without
//! the counter. Each card is played here through its resolution.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::effects::{CommodityToken, Effect, KeywordAbility};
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

fn plus(s: &GameState, id: ObjectId) -> u32 {
    s.objects.get(id).unwrap().count_counters(CounterKind::PlusOnePlusOne)
}


fn end_step_begins(s: GameState) -> GameState {
    ordered(until(s, "got to the end step", |s| s.turn.step == Step::End))
}


/// Player 0 casts `name` at each of `targets`, and it resolves.
fn cast_at(mut s: GameState, name: &str, targets: &[ObjectId]) -> GameState {
    let card = put(&mut s, 0, Zone::Hand(0), name);
    pay_for(&mut s, 0, name);
    resolve(act(s, name, |a| matches!(a, Action::CastSpell { object_id, targets: chosen, .. }
        if *object_id == card && targets.iter().all(|id| chosen.targets.iter()
            .any(|t| aims_at(std::slice::from_ref(t), *id))))))
}


// ---- what the returned card is as it enters ------------------------------------

const B: ManaColor = ManaColor::Black;
const C: ManaColor = ManaColor::Colorless;
const G: ManaColor = ManaColor::Green;

fn tapped(s: &GameState, id: ObjectId) -> bool { s.objects.get(id).unwrap().is_tapped() }
fn controller(s: &GameState, id: ObjectId) -> PlayerId { s.objects.get(id).unwrap().controller }
fn owner(s: &GameState, id: ObjectId) -> PlayerId { s.objects.get(id).unwrap().owner }
fn named(s: &GameState, id: ObjectId, counter: &str) -> u32 {
    s.objects.get(id).unwrap().count_counters(CounterKind::Named(sym(counter)))
}

/// Player 0 activates ability `index` of `source`, at `target` if it has one,
/// and it resolves.
fn activate_nth(s: GameState, source: ObjectId, index: usize, target: Option<ObjectId>) -> GameState {
    resolve(act(s, "the ability", |a| matches!(a, Action::ActivateAbility { source: from, ability_index, targets, .. }
        if *from == source && *ability_index == index && match target {
            Some(t) => aims_at(&targets.targets, t),
            None => targets.targets.is_empty(),
        })))
}

/// Player 0 attacks player 1 with `attacker` alone; what that triggers is on
/// the stack or asking for its target.
fn attack_with(s: GameState, attacker: ObjectId) -> GameState {
    let s = until(s, "got to the declaration of attackers", |s| s.turn.step == Step::DeclareAttackers);
    ordered(act(s, "the attack", |a| matches!(a, Action::DeclareAttackers { attackers }
        if attackers.len() == 1 && attackers[0].attacker == attacker)))
}

/// The one asked whether to pay an optional cost answers, and the rest resolves.
fn pay(s: GameState, yes: bool) -> GameState {
    resolve(act(s, "an answer about the cost", |a| matches!(a,
        Action::SubmitResolutionChoice { response: ChoiceResponse::OptionalCost { pay }, .. } if *pay == yes)))
}

fn attacking(s: &GameState, id: ObjectId) -> bool {
    s.combat.as_ref().is_some_and(|c| c.attackers.iter().any(|a| a.object_id == id))
}

/// A spell or an ability that names the card in your own graveyard.
#[test]
fn a_card_returned_tapped_enters_tapped() {
    let mut s = board();
    let bear = put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    let s = resolve(cast(s, "Helping Hand", Some(bear)).0);
    assert!(tapped(&s, back_as_a_new_object(&s, "Runeclaw Bear", bear)), "Helping Hand");

    let mut s = board();
    let gravewaker = put(&mut s, 0, Zone::Battlefield, "Gravewaker");
    let bear = put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    mana(&mut s, 0, &[C, C, C, C, C, B, B]);
    let s = activate(s, gravewaker, Some(bear));
    assert!(tapped(&s, back_as_a_new_object(&s, "Runeclaw Bear", bear)), "Gravewaker");
    assert!(!tapped(&s, gravewaker), "Gravewaker itself stays untapped");
}

/// "{3}: Return this card from your graveyard to the battlefield tapped."
#[test]
fn a_card_that_returns_itself_tapped_enters_tapped() {
    let mut s = board();
    let temple = put(&mut s, 0, Zone::Graveyard(0), "Drownyard Temple");
    mana(&mut s, 0, &[C, C, C]);
    let s = activate(s, temple, None);
    assert!(tapped(&s, back_as_a_new_object(&s, "Drownyard Temple", temple)), "Drownyard Temple");

    // Tenacious Dead: "When this creature dies, you may pay {1}{B}. If you do,
    // return it to the battlefield tapped under its owner's control."
    let mut s = board();
    let dead = put(&mut s, 0, Zone::Battlefield, "Tenacious Dead");
    mana(&mut s, 0, &[C, B]);
    let s = pay(murder(s, dead), true);
    assert!(tapped(&s, back_as_a_new_object(&s, "Tenacious Dead", dead)), "Tenacious Dead");
}

/// Prized Amalgam: "return this card from your graveyard to the battlefield
/// tapped at the beginning of the next end step."
#[test]
fn prized_amalgam_waits_for_the_end_step_and_enters_tapped() {
    let mut s = board();
    let amalgam = put(&mut s, 0, Zone::Graveyard(0), "Prized Amalgam");
    let bear = put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    let s = resolve(cast(s, "Helping Hand", Some(bear)).0);
    assert_eq!(zone_of(&s, "Prized Amalgam"), Zone::Graveyard(0), "it waits in the graveyard");
    assert_eq!(waiting(&s).len(), 1, "one delayed ability waits: {:?}", waiting(&s));
    let s = resolve(end_step_begins(s));
    assert!(tapped(&s, back_as_a_new_object(&s, "Prized Amalgam", amalgam)), "Prized Amalgam");
}

/// "Until end of turn, target creature gains 'When this creature dies, return
/// it to the battlefield tapped under its owner's control.'"
#[test]
fn a_granted_return_puts_the_creature_back_tapped() {
    for (spell, counters, treasure) in [
        ("Undying Malice", 1, 0), ("Feign Death", 1, 0), ("Supernatural Stamina", 0, 0),
        ("Abnormal Endurance", 0, 0), ("Return to Action", 0, 0), ("Pain 101", 0, 0),
        ("Fake Your Own Death", 0, 1),
    ] {
        let mut s = board();
        let bear = put(&mut s, 0, Zone::Battlefield, "Runeclaw Bear");
        let s = resolve(cast(s, spell, Some(bear)).0);
        assert_eq!(zone_of(&s, "Runeclaw Bear"), Zone::Battlefield, "{spell}: nothing has died yet");
        let s = murder(s, bear);
        let back = back_as_a_new_object(&s, "Runeclaw Bear", bear);
        assert!(tapped(&s, back), "{spell}: tapped");
        assert_eq!(plus(&s, back), counters, "{spell}: +1/+1 counters");
        let treasures = s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token).count();
        assert_eq!(treasures, treasure, "{spell}: Treasure tokens");
    }
}

/// Ojer Axonil, Deepest Might: "When Ojer Axonil dies, return it to the
/// battlefield tapped and transformed under its owner's control."
#[test]
fn ojer_axonil_comes_back_tapped_as_its_temple() {
    let mut s = board();
    let ojer = put(&mut s, 0, Zone::Battlefield, "Ojer Axonil, Deepest Might");
    let s = murder(s, ojer);
    let back = s.objects.objects_in_zone(Zone::Battlefield).find(|o| o.owner == 0).expect("the card is back").id;
    assert_ne!(back, ojer, "a new object");
    assert!(tapped(&s, back), "tapped");
    assert!(s.objects.get(back).unwrap().characteristics.types.is_land(), "transformed: Temple of Power, a land");
}

/// Fake Your Own Death and Undying Malice on one creature: each of the two
/// abilities it gained resolves as itself. The first to resolve returns the
/// card; the other finds nothing to return, and Fake Your Own Death's makes
/// its Treasure either way: one Treasure, whichever was granted first.
#[test]
fn two_granted_returns_on_one_creature_each_resolve_as_themselves() {
    for spells in [["Fake Your Own Death", "Undying Malice"], ["Undying Malice", "Fake Your Own Death"]] {
        let mut s = board();
        let bear = put(&mut s, 0, Zone::Battlefield, "Runeclaw Bear");
        for spell in spells { s = resolve(cast(s, spell, Some(bear)).0); }
        let s = murder(s, bear);
        let back = back_as_a_new_object(&s, "Runeclaw Bear", bear);
        assert!(tapped(&s, back), "{spells:?}: tapped");
        let treasures = s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token).count();
        assert_eq!(treasures, 1, "{spells:?}: one Treasure, from Fake Your Own Death's ability");
        // The triggers went on the stack in the order granted, so the last
        // granted resolved first and returned the card.
        assert_eq!(plus(&s, back), u32::from(spells[1] == "Undying Malice"), "{spells:?}: +1/+1 counters");
    }
}

/// Fungal Fortitude: "When enchanted creature dies, return it to the
/// battlefield tapped under its owner's control."
#[test]
fn fungal_fortitude_returns_its_creature_tapped_to_its_owner() {
    let mut s = board();
    let bear = put(&mut s, 1, Zone::Battlefield, "Runeclaw Bear");
    let s = resolve(cast(s, "Fungal Fortitude", Some(bear)).0);
    let s = murder(s, bear);
    let back = back_as_a_new_object(&s, "Runeclaw Bear", bear);
    assert!(tapped(&s, back), "tapped");
    assert_eq!(controller(&s, back), 1, "under its owner's control");
}

/// "Return all land cards from your graveyard to the battlefield tapped."
#[test]
fn every_land_card_comes_back_tapped() {
    fn check(what: &str, s: &GameState, lands: [ObjectId; 2]) {
        let back = named_in(s, Zone::Battlefield, "Forest");
        assert_eq!(back.len(), 2, "{what}: both Forests are back");
        assert!(back.iter().all(|id| !lands.contains(id) && tapped(s, *id)), "{what}: as new objects, tapped");
        assert_eq!(named_in(s, Zone::Graveyard(1), "Forest").len(), 1, "{what}: not the opponent's land");
        assert_eq!(zone_of(s, "Runeclaw Bear"), Zone::Graveyard(0), "{what}: lands only");
    }
    fn graveyards(s: &mut GameState) -> [ObjectId; 2] {
        put(s, 1, Zone::Graveyard(1), "Forest");
        put(s, 0, Zone::Graveyard(0), "Runeclaw Bear");
        [put(s, 0, Zone::Graveyard(0), "Forest"), put(s, 0, Zone::Graveyard(0), "Forest")]
    }

    let mut s = board();
    let shaper = put(&mut s, 0, Zone::Battlefield, "World Shaper");
    let lands = graveyards(&mut s);
    check("World Shaper", &murder(s, shaper), lands);

    let mut s = board();
    let analyst = put(&mut s, 0, Zone::Battlefield, "Aftermath Analyst");
    let lands = graveyards(&mut s);
    mana(&mut s, 0, &[C, C, C, G]);
    check("Aftermath Analyst", &activate(s, analyst, None), lands);
}

/// Rat King, Verminister: "Return target creature card and all other cards
/// with the same name as that card from your graveyard to the battlefield
/// tapped."
#[test]
fn rat_king_returns_every_card_with_the_name_tapped() {
    let mut s = board();
    let king = put(&mut s, 0, Zone::Battlefield, "Rat King, Verminister");
    for _ in 0..3 { put(&mut s, 0, Zone::Battlefield, "Typhoid Rats"); }
    let bear = put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    put(&mut s, 1, Zone::Graveyard(1), "Runeclaw Bear");
    put(&mut s, 0, Zone::Graveyard(0), "Grizzly Bears");
    let mut s = act(s, "the ability", |a| matches!(a, Action::ActivateAbility { source, targets, .. }
        if *source == king && aims_at(&targets.targets, bear)));
    // The three Rats to sacrifice, if the cost asks which.
    for _ in 0..4 {
        if s.pending_choice.is_none() { break; }
        s = act(s, "an answer about the cost", |a| matches!(a, Action::SubmitResolutionChoice { .. }));
    }
    let s = resolve(s);
    let back = named_in(&s, Zone::Battlefield, "Runeclaw Bear");
    assert_eq!(back.len(), 2, "both of your Runeclaw Bears are back");
    assert!(back.iter().all(|id| tapped(&s, *id) && controller(&s, *id) == 0), "tapped, yours");
    assert_eq!(named_in(&s, Zone::Graveyard(1), "Runeclaw Bear").len(), 1, "not the opponent's");
    assert_eq!(zone_of(&s, "Grizzly Bears"), Zone::Graveyard(0), "another name stays");
}

/// Pull Through the Weft: "Return up to two target nonland permanent cards
/// from your graveyard to your hand, then return up to two target land cards
/// from your graveyard to the battlefield tapped."
#[test]
fn pull_through_the_weft_sends_each_group_where_it_says() {
    let mut s = board();
    let bear = put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    let forest = put(&mut s, 0, Zone::Graveyard(0), "Forest");
    let s = cast_at(s, "Pull Through the Weft", &[bear, forest]);
    assert_eq!(zone_of(&s, "Runeclaw Bear"), Zone::Hand(0), "the creature card goes to hand");
    let back = named_in(&s, Zone::Battlefield, "Forest");
    assert_eq!(back.len(), 1, "the land is on the battlefield");
    assert!(back[0] != forest && tapped(&s, back[0]), "as a new object, tapped");
}

/// "Put target creature card from an opponent's graveyard onto the
/// battlefield under your control."
#[test]
fn a_card_put_under_your_control_enters_under_your_control() {
    fn check(what: &str, s: &GameState, bear: ObjectId) -> ObjectId {
        let back = back_as_a_new_object(s, "Runeclaw Bear", bear);
        assert_eq!(controller(s, back), 0, "{what}: under your control");
        assert_eq!(owner(s, back), 1, "{what}: its owner has not changed");
        back
    }

    for spell in ["Gruesome Encore", "Vat Emergence", "Macabre Mockery", "Nurgle's Conscription"] {
        let mut s = board();
        let bear = put(&mut s, 1, Zone::Graveyard(1), "Runeclaw Bear");
        let s = resolve(cast(s, spell, Some(bear)).0);
        let back = check(spell, &s, bear);
        assert_eq!(tapped(&s, back), spell == "Nurgle's Conscription", "{spell}: tapped only if it says so");
    }

    let mut s = board();
    let bear = put(&mut s, 1, Zone::Graveyard(1), "Runeclaw Bear");
    let s = aimed(resolve(cast(s, "Puppeteer Clique", None).0), &[bear]);
    check("Puppeteer Clique", &s, bear);
}

/// Macabre Mockery: "It gets +2/+0 and gains haste until end of turn.
/// Sacrifice it at the beginning of the next end step."
#[test]
fn macabre_mockery_s_creature_is_a_hasty_4_2_and_is_sacrificed() {
    let mut s = board();
    let bear = put(&mut s, 1, Zone::Graveyard(1), "Runeclaw Bear");
    let s = resolve(cast(s, "Macabre Mockery", Some(bear)).0);
    let back = back_as_a_new_object(&s, "Runeclaw Bear", bear);
    assert_eq!(arcana_core::script::power_of(&s, back), 4, "+2/+0");
    assert!(s.has_keyword(back, &KeywordAbility::Haste), "haste");
    let s = resolve(end_step_begins(s));
    assert_eq!(zone_of(&s, "Runeclaw Bear"), Zone::Graveyard(1), "sacrificed, to its owner's graveyard");
}

/// An Aura whose creature dies: "return that card to the battlefield under
/// your control."
#[test]
fn an_aura_returns_the_dead_creature_under_your_control() {
    for (aura, counters) in [("Necrogen Communion", 0), ("Unholy Indenture", 1), ("Shade's Form", 0)] {
        let mut s = board();
        let bear = put(&mut s, 1, Zone::Battlefield, "Runeclaw Bear");
        // Necrogen Communion enchants a creature you control: the opponent's
        // card, which you control for now.
        if aura == "Necrogen Communion" { s.objects.get_mut(bear).unwrap().controller = 0; }
        let s = resolve(cast(s, aura, Some(bear)).0);
        let s = murder(s, bear);
        let back = back_as_a_new_object(&s, "Runeclaw Bear", bear);
        assert_eq!(controller(&s, back), 0, "{aura}: under your control");
        assert_eq!(owner(&s, back), 1, "{aura}: its owner has not changed");
        assert_eq!(plus(&s, back), counters, "{aura}: +1/+1 counters");
    }
}

/// Liliana Vess, −8: "Put all creature cards from all graveyards onto the
/// battlefield under your control."
#[test]
fn liliana_vess_takes_every_creature_card_in_every_graveyard() {
    let mut s = board();
    let liliana = put(&mut s, 0, Zone::Battlefield, "Liliana Vess");
    s.objects.get_mut(liliana).unwrap().add_counters(CounterKind::Loyalty, 8);
    for p in 0..2 {
        put(&mut s, p, Zone::Graveyard(p), "Runeclaw Bear");
        put(&mut s, p, Zone::Graveyard(p), "Typhoid Rats");
        put(&mut s, p, Zone::Graveyard(p), "Forest");
    }
    let s = activate_nth(s, liliana, 2, None);
    let creatures: Vec<ObjectId> = ["Runeclaw Bear", "Typhoid Rats"].into_iter()
        .flat_map(|name| named_in(&s, Zone::Battlefield, name)).collect();
    assert_eq!(creatures.len(), 4, "all four creature cards");
    assert!(creatures.iter().all(|id| controller(&s, *id) == 0), "under your control");
    assert_eq!(creatures.iter().filter(|id| owner(&s, **id) == 1).count(), 2, "two of them the opponent's");
    assert!(named_in(&s, Zone::Battlefield, "Forest").is_empty(), "creature cards only");
}

/// Aberrant Return: "Put one, two, or three target creature cards from
/// graveyards onto the battlefield under your control. Each of them enters
/// with an additional -1/-1 counter on it."
#[test]
fn aberrant_return_s_creatures_are_yours_with_a_minus_counter() {
    let mut s = board();
    let mine = put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    let theirs = put(&mut s, 1, Zone::Graveyard(1), "Runeclaw Bear");
    let s = cast_at(s, "Aberrant Return", &[mine, theirs]);
    let back = named_in(&s, Zone::Battlefield, "Runeclaw Bear");
    assert_eq!(back.len(), 2, "both are back");
    for id in back {
        assert_eq!(controller(&s, id), 0, "under your control");
        assert_eq!(s.objects.get(id).unwrap().count_counters(CounterKind::MinusOneMinusOne), 1, "one -1/-1 counter");
    }
}

/// "Return target creature card from your graveyard to the battlefield with
/// a ... counter on it."
#[test]
fn a_card_returned_with_a_counter_enters_with_it() {
    let mut s = board();
    let bear = put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    let s = resolve(cast(s, "Persist", Some(bear)).0);
    let back = back_as_a_new_object(&s, "Runeclaw Bear", bear);
    assert_eq!(s.objects.get(back).unwrap().count_counters(CounterKind::MinusOneMinusOne), 1, "Persist");

    let mut s = board();
    let bear = put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    let s = resolve(cast(s, "Evil Reawakened", Some(bear)).0);
    assert_eq!(plus(&s, back_as_a_new_object(&s, "Runeclaw Bear", bear)), 2, "Evil Reawakened");

    let mut s = board();
    let bear = put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    let s = resolve(cast(s, "Makeshift Mannequin", Some(bear)).0);
    assert_eq!(named(&s, back_as_a_new_object(&s, "Runeclaw Bear", bear), "mannequin"), 1, "Makeshift Mannequin");

    let mut s = board();
    let viper = put(&mut s, 0, Zone::Battlefield, "Soulcoil Viper");
    let bear = put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    mana(&mut s, 0, &[B]);
    let s = activate(s, viper, Some(bear));
    assert_eq!(named(&s, back_as_a_new_object(&s, "Runeclaw Bear", bear), "finality"), 1, "Soulcoil Viper");
}

/// Queen's Bay Paladin: "return up to one target Vampire card from your
/// graveyard to the battlefield with a finality counter on it. You lose life
/// equal to its mana value."
#[test]
fn queen_s_bay_paladin_s_vampire_has_a_finality_counter_and_costs_its_mana_value() {
    let mut s = board();
    let nighthawk = put(&mut s, 0, Zone::Graveyard(0), "Vampire Nighthawk");
    let life = s.players[0].life;
    let s = aimed(resolve(cast(s, "Queen's Bay Paladin", None).0), &[nighthawk]);
    assert_eq!(named(&s, back_as_a_new_object(&s, "Vampire Nighthawk", nighthawk), "finality"), 1, "a finality counter");
    assert_eq!(s.players[0].life, life - 3, "three life for a mana value of 3");
}

/// Shilgengar, Sire of Famine: "Return each creature card from your graveyard
/// to the battlefield with a finality counter on it. Those creatures are
/// Vampires in addition to their other types."
#[test]
fn shilgengar_returns_each_creature_card_as_a_vampire_with_a_finality_counter() {
    let mut s = board();
    let shilgengar = put(&mut s, 0, Zone::Battlefield, "Shilgengar, Sire of Famine");
    Effect::CreateCommodityToken { controller: 0, kind: CommodityToken::Blood, count: 6 }.execute(&mut s);
    put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    put(&mut s, 0, Zone::Graveyard(0), "Typhoid Rats");
    put(&mut s, 0, Zone::Graveyard(0), "Forest");
    put(&mut s, 1, Zone::Graveyard(1), "Grizzly Bears");
    mana(&mut s, 0, &[B, B, B]);
    let mut s = act(s, "the ability", |a| matches!(a, Action::ActivateAbility { source, ability_index: 1, .. } if *source == shilgengar));
    for _ in 0..7 {
        if s.pending_choice.is_none() { break; }
        s = act(s, "an answer about the cost", |a| matches!(a, Action::SubmitResolutionChoice { .. }));
    }
    let s = resolve(s);
    for name in ["Runeclaw Bear", "Typhoid Rats"] {
        let back = named_in(&s, Zone::Battlefield, name);
        assert_eq!(back.len(), 1, "{name} is back");
        assert_eq!(named(&s, back[0], "finality"), 1, "{name}: a finality counter");
        assert!(s.has_subtype_now(back[0], sym("Vampire")), "{name}: a Vampire");
    }
    assert!(named_in(&s, Zone::Battlefield, "Forest").is_empty(), "creature cards only");
    assert_eq!(zone_of(&s, "Grizzly Bears"), Zone::Graveyard(1), "your graveyard only");
}

/// Olivia, Crimson Bride: "Whenever Olivia attacks, return target creature
/// card from your graveyard to the battlefield tapped and attacking."
#[test]
fn a_card_returned_tapped_and_attacking_is_both() {
    let mut s = board();
    let olivia = put(&mut s, 0, Zone::Battlefield, "Olivia, Crimson Bride");
    let bear = put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    let s = aimed(attack_with(s, olivia), &[bear]);
    let back = back_as_a_new_object(&s, "Runeclaw Bear", bear);
    assert!(tapped(&s, back) && attacking(&s, back), "Olivia: tapped and attacking");

    // Alesha, Who Smiles at Death: "you may pay {W/B}{W/B}. If you do, return
    // target creature card with power 2 or less from your graveyard to the
    // battlefield tapped and attacking."
    let mut s = board();
    let alesha = put(&mut s, 0, Zone::Battlefield, "Alesha, Who Smiles at Death");
    let bear = put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    // The mana is there when the ability asks for it: a pool empties as a step ends.
    let mut s = until(s, "got to the declaration of attackers", |s| s.turn.step == Step::DeclareAttackers);
    mana(&mut s, 0, &[B, B]);
    let s = pay(aimed(attack_with(s, alesha), &[bear]), true);
    let back = back_as_a_new_object(&s, "Runeclaw Bear", bear);
    assert!(tapped(&s, back) && attacking(&s, back), "Alesha: tapped and attacking");
}
