// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5oj: what happens to a card once it is back.
//!
//! "Return target creature card from your graveyard to the battlefield. It
//! gains haste", "exile target creature, then return it. If it's a Spirit,
//! put a +1/+1 counter on it": the sentence after the return is about the
//! permanent the card has become, a new object (CR 400.7) that the same
//! effect can find (CR 400.7j). An effect or a condition written with the id
//! the card had before finds that permanent now, when the spell or ability
//! resolving is the one that moved it and it is on the battlefield. Each
//! card is played here through its resolution.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::mana::ManaCostComponent as Pip;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{Color, CounterKind, ManaColor, PlayerId, TypeLine};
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

// ---- once it is back -----------------------------------------------------------

fn has(s: &GameState, id: ObjectId, keyword: KeywordAbility) -> bool { s.has_keyword(id, &keyword) }

/// The next turn begins. Nothing that was waiting for an end step happens:
/// as if whatever would end the permanent's stay had been stopped, so that
/// what it gained can be read a turn later.
fn next_turn(mut s: GameState) -> GameState {
    s.delayed_triggers.clear();
    let turn = s.turn.turn_number;
    until(s, "got to the next turn", |s| s.turn.turn_number > turn && s.turn.step == Step::Upkeep)
}

/// Player 0 casts `name` at each of `targets`, and it resolves.
fn cast_at(mut s: GameState, name: &str, targets: &[ObjectId]) -> GameState {
    let card = put(&mut s, 0, Zone::Hand(0), name);
    pay_for(&mut s, 0, name);
    resolve(act(s, name, |a| matches!(a, Action::CastSpell { object_id, targets: chosen, .. }
        if *object_id == card && targets.iter().all(|id| chosen.targets.iter()
            .any(|t| aims_at(std::slice::from_ref(t), *id))))))
}

/// Somebody is asked something, or something is on the stack.
fn something_happens(s: GameState, what: &str) -> GameState {
    until(s, what, |s| s.pending_choice.is_some() || !s.stack.is_empty())
}

// ---- exiled, then returned -------------------------------------------------------

/// Justiciar's Portal: "Exile target creature you control, then return that
/// card to the battlefield under its owner's control. It gains first strike
/// until end of turn."
#[test]
fn justiciar_s_portal_gives_the_returned_creature_first_strike() {
    let mut s = board();
    let bear = put(&mut s, 0, Zone::Battlefield, "Runeclaw Bear");
    let s = resolve(cast(s, "Justiciar's Portal", Some(bear)).0);
    let back = returned_at_once(&s, "Runeclaw Bear", bear);
    assert!(has(&s, back, KeywordAbility::FirstStrike));
    let s = next_turn(s);
    assert!(!has(&s, back, KeywordAbility::FirstStrike), "until end of turn");
}

/// A token that is exiled does not come back (CR 111.8): nothing is found
/// for it, and nothing gains first strike.
#[test]
fn a_token_is_not_found() {
    let mut s = board();
    let token = put(&mut s, 0, Zone::Battlefield, "Runeclaw Bear");
    s.objects.get_mut(token).unwrap().is_token = true;
    let crow = put(&mut s, 0, Zone::Battlefield, "Storm Crow");
    let s = resolve(cast(s, "Justiciar's Portal", Some(token)).0);
    assert!(s.stack.is_empty() && s.pending_choice.is_none());
    let there: Vec<ObjectId> = s.objects.objects_in_zone(Zone::Battlefield).map(|o| o.id).collect();
    assert_eq!(there, vec![crow], "the token is gone");
    assert!(!has(&s, crow, KeywordAbility::FirstStrike));
}

/// Essence Flux: "If it's a Spirit, put a +1/+1 counter on it."
#[test]
fn essence_flux_puts_its_counter_on_a_spirit() {
    for (name, counters) in [("Mausoleum Wanderer", 1), ("Runeclaw Bear", 0)] {
        let mut s = board();
        let it = put(&mut s, 0, Zone::Battlefield, name);
        let s = resolve(cast(s, "Essence Flux", Some(it)).0);
        let back = returned_at_once(&s, name, it);
        assert_eq!(plus(&s, back), counters, "{name}");
    }
}

/// Splash Portal: "If that creature is a Bird, Frog, Otter, or Rat, draw a
/// card."
#[test]
fn splash_portal_draws_for_a_bird_or_a_rat() {
    for (name, drawn) in [("Storm Crow", 1), ("Typhoid Rats", 1), ("Runeclaw Bear", 0)] {
        let mut s = board();
        let it = put(&mut s, 0, Zone::Battlefield, name);
        let s = resolve(cast(s, "Splash Portal", Some(it)).0);
        returned_at_once(&s, name, it);
        assert_eq!(s.objects.objects_in_zone(Zone::Hand(0)).count(), drawn, "{name}");
    }
}

/// Footsteps of the Goryo will sacrifice the creature it returned at the
/// end step. A Cloudshift in between is another resolution: the Bear it
/// returns is a new object that the sacrifice does not find.
#[test]
fn a_card_that_came_back_in_another_resolution_is_not_found() {
    let mut s = board();
    let card = put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    let s = resolve(cast(s, "Footsteps of the Goryo", Some(card)).0);
    let first = back_as_a_new_object(&s, "Runeclaw Bear", card);
    assert_eq!(waiting(&s).len(), 1, "the sacrifice waits");

    // Left alone, it is sacrificed.
    let left = resolve(end_step_begins(s.clone()));
    assert_eq!(zone_of(&left, "Runeclaw Bear"), Zone::Graveyard(0));

    let s = resolve(cast(s, "Cloudshift", Some(first)).0);
    let second = back_as_a_new_object(&s, "Runeclaw Bear", first);
    let s = resolve(end_step_begins(s));
    assert!(waiting(&s).is_empty(), "the sacrifice has resolved");
    assert_eq!(named_in(&s, Zone::Battlefield, "Runeclaw Bear"), vec![second]);
}

// ---- returned from a graveyard: it gains ----------------------------------------

/// Unearth: "Return this card from your graveyard to the battlefield. It
/// gains haste. Exile it at the beginning of the next end step". The haste
/// has no duration: it would still be there a turn later.
#[test]
fn an_unearthed_creature_has_haste_until_it_is_exiled() {
    use ManaColor::{Black, Colorless as C, Green, Red};
    let costs: [(&str, Vec<ManaColor>); 6] = [
        ("Mishra's Juggernaut", vec![C, C, C, C, C, Red]),
        ("Reconstructed Thopter", vec![C, C]),
        ("Simian Simulacrum", vec![C, C, Green, Green]),
        ("Hexmark Destroyer", vec![C, C, C, C, Black, Black]),
        ("Royal Warden", vec![C, C, C, Black]),
        ("Shambling Remains", vec![Black, Red]),
    ];
    for (name, cost) in costs {
        let mut s = board();
        let card = put(&mut s, 0, Zone::Graveyard(0), name);
        mana(&mut s, 0, &cost);
        let mut s = activate(s, card, None);
        let back = back_as_a_new_object(&s, name, card);
        // What it does as it enters, at itself.
        if s.pending_choice.is_some() { s = aimed(s, &[back]); }
        assert!(has(&s, back, KeywordAbility::Haste), "{name}");

        let exiled = resolve(end_step_begins(s.clone()));
        assert_eq!(zone_of(&exiled, name), Zone::Exile, "{name}: at the end step");
        let later = next_turn(s);
        assert!(has(&later, back, KeywordAbility::Haste), "{name}: no duration");
    }
}

/// "It gains haste", with no duration, on a card another card returns.
#[test]
fn a_returned_creature_gains_haste_for_as_long_as_it_stays() {
    fn check(what: &str, s: GameState, name: &str, card: ObjectId) {
        let back = back_as_a_new_object(&s, name, card);
        assert!(has(&s, back, KeywordAbility::Haste), "{what}");
        let later = next_turn(s);
        assert!(has(&later, back, KeywordAbility::Haste), "{what}: no duration");
    }

    let mut s = board();
    let bear = put(&mut s, 1, Zone::Graveyard(1), "Runeclaw Bear");
    let s = resolve(cast(s, "Gruesome Encore", Some(bear)).0);
    check("Gruesome Encore", s, "Runeclaw Bear", bear);

    let mut s = board();
    let bear = put(&mut s, 1, Zone::Graveyard(1), "Runeclaw Bear");
    let s = aimed(resolve(cast(s, "Puppeteer Clique", None).0), &[bear]);
    check("Puppeteer Clique", s, "Runeclaw Bear", bear);

    let mut s = board();
    let thopter = put(&mut s, 0, Zone::Graveyard(0), "Ornithopter");
    let s = aimed(resolve(cast(s, "Kami of Industry", None).0), &[thopter]);
    check("Kami of Industry", s, "Ornithopter", thopter);

    let mut s = board();
    let necromancer = put(&mut s, 0, Zone::Battlefield, "Apprentice Necromancer");
    let bear = put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    mana(&mut s, 0, &[ManaColor::Black]);
    let s = activate(s, necromancer, Some(bear));
    check("Apprentice Necromancer", s, "Runeclaw Bear", bear);

    let mut s = board();
    put(&mut s, 0, Zone::Battlefield, "Moira and Teshar");
    let bear = put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    let s = resolve(aimed(ordered(cast(s, "Memnite", None).0), &[bear]));
    check("Moira and Teshar", s, "Runeclaw Bear", bear);

    let mut s = board();
    let ayara = put(&mut s, 0, Zone::Battlefield, "Ayara, Widow of the Realm");
    Effect::Transform { target: ayara }.execute(&mut s);
    let bear = put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    let s = aimed(something_happens(s, "got to the beginning of combat's trigger"), &[bear]);
    check("Ayara, Furnace Queen", s, "Runeclaw Bear", bear);
}

/// Greasefang: "return target Vehicle card from your graveyard to the
/// battlefield. It gains haste. Return it to its owner's hand at the
/// beginning of your next end step."
#[test]
fn greasefang_s_vehicle_has_haste_and_goes_back_to_hand() {
    let mut s = board();
    put(&mut s, 0, Zone::Battlefield, "Greasefang, Okiba Boss");
    let copter = put(&mut s, 0, Zone::Graveyard(0), "Smuggler's Copter");
    let s = aimed(something_happens(s, "got to the beginning of combat's trigger"), &[copter]);
    let back = back_as_a_new_object(&s, "Smuggler's Copter", copter);
    assert!(has(&s, back, KeywordAbility::Haste));
    let turn = s.turn.turn_number;
    let home = resolve(end_step_begins(s.clone()));
    assert_eq!((home.turn.turn_number, zone_of(&home, "Smuggler's Copter")), (turn, Zone::Hand(0)));
    assert!(has(&next_turn(s), back, KeywordAbility::Haste), "no duration");
}

/// Coalstoke Gearhulk: "That creature gains menace, deathtouch, and haste."
#[test]
fn coalstoke_gearhulk_s_creature_gains_all_three() {
    let all = [KeywordAbility::Menace, KeywordAbility::Deathtouch, KeywordAbility::Haste];
    let mut s = board();
    let bear = put(&mut s, 1, Zone::Graveyard(1), "Runeclaw Bear");
    let s = aimed(resolve(cast(s, "Coalstoke Gearhulk", None).0), &[bear]);
    let back = back_as_a_new_object(&s, "Runeclaw Bear", bear);
    for keyword in &all { assert!(has(&s, back, keyword.clone()), "{keyword:?}"); }
    let later = next_turn(s);
    for keyword in &all { assert!(has(&later, back, keyword.clone()), "{keyword:?}: no duration"); }
}

/// With a duration: Bond of Revival's haste lasts "until your next turn",
/// Rydia's "until end of turn".
#[test]
fn haste_with_a_duration_ends_when_it_says() {
    let mut s = board();
    let bear = put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    let s = resolve(cast(s, "Bond of Revival", Some(bear)).0);
    let back = back_as_a_new_object(&s, "Runeclaw Bear", bear);
    assert!(has(&s, back, KeywordAbility::Haste));
    let s = next_turn(s);
    assert!(s.turn.active_player == 1 && has(&s, back, KeywordAbility::Haste), "in the other player's turn");
    let s = next_turn(s);
    assert!(s.turn.active_player == 0 && !has(&s, back, KeywordAbility::Haste), "until your next turn");

    let mut s = board();
    let rydia = put(&mut s, 0, Zone::Battlefield, "Rydia, Summoner of Mist");
    let saga = put(&mut s, 0, Zone::Graveyard(0), "The Eldest Reborn");
    let s = activate(s, rydia, Some(saga));
    let back = back_as_a_new_object(&s, "The Eldest Reborn", saga);
    assert!(has(&s, back, KeywordAbility::Haste), "Rydia");
}

/// Admiral Brass: "It has base power and toughness 4/4. It gains haste
/// until end of turn."
#[test]
fn admiral_brass_s_pirate_is_a_4_4_with_haste_this_turn() {
    use arcana_core::script::{power_of, toughness_of};
    let mut s = board();
    put(&mut s, 0, Zone::Battlefield, "Admiral Brass, Unsinkable");
    let pirate = put(&mut s, 0, Zone::Graveyard(0), "Fathom Fleet Captain");
    let mut s = aimed(something_happens(s, "got to the beginning of combat's trigger"), &[pirate]);
    if s.pending_choice.is_some() { s = yes_or_no(s, true); }
    let back = back_as_a_new_object(&s, "Fathom Fleet Captain", pirate);
    assert_eq!((power_of(&s, back), toughness_of(&s, back)), (4, 4));
    assert!(has(&s, back, KeywordAbility::Haste));
    let s = next_turn(s);
    assert_eq!((power_of(&s, back), toughness_of(&s, back)), (4, 4), "it stays a 4/4");
    assert!(!has(&s, back, KeywordAbility::Haste), "until end of turn");
}

/// Carnage: "It gains "This creature attacks each combat if able" and
/// "When this creature deals combat damage to a player, sacrifice it.""
#[test]
fn carnage_s_creature_gains_both_abilities() {
    use arcana_core::layers::ContinuousEffectKind;
    let mut s = board();
    let bear = put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    let s = aimed(resolve(cast(s, "Carnage, Crimson Chaos", None).0), &[bear]);
    let back = back_as_a_new_object(&s, "Runeclaw Bear", bear);
    assert_eq!(s.objects.get(back).unwrap().granted_triggered_abilities.len(), 1, "the sacrifice trigger");
    let must: Vec<ObjectId> = s.continuous_effects.iter().filter_map(|e| match e.kind {
        ContinuousEffectKind::MustAttack { target } => Some(target),
        _ => None,
    }).collect();
    assert_eq!(must, vec![back], "it attacks each combat if able");
}

// ---- returned from a graveyard: a counter is put on it ---------------------------

/// Miraculous Recovery: "Put a +1/+1 counter on it."
#[test]
fn miraculous_recovery_puts_a_counter_on_the_creature() {
    let mut s = board();
    let bear = put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    let s = resolve(cast(s, "Miraculous Recovery", Some(bear)).0);
    let back = back_as_a_new_object(&s, "Runeclaw Bear", bear);
    assert_eq!(plus(&s, back), 1);
}

/// Scout for Survivors: "Put a +1/+1 counter on each of them."
#[test]
fn scout_for_survivors_puts_a_counter_on_each() {
    let mut s = board();
    let names = ["Memnite", "Ornithopter", "Runeclaw Bear"];
    let cards = names.map(|name| put(&mut s, 0, Zone::Graveyard(0), name));
    let s = cast_at(s, "Scout for Survivors", &cards);
    for (name, card) in names.into_iter().zip(cards) {
        assert_eq!(plus(&s, back_as_a_new_object(&s, name, card)), 1, "{name}");
    }
}

/// Smile at Death, in your upkeep: "Put a +1/+1 counter on each of those
/// creatures."
#[test]
fn smile_at_death_puts_a_counter_on_each() {
    let mut s = board();
    put(&mut s, 0, Zone::Battlefield, "Smile at Death");
    let bear = put(&mut s, 0, Zone::Graveyard(0), "Runeclaw Bear");
    let crow = put(&mut s, 0, Zone::Graveyard(0), "Storm Crow");
    let s = until(s, "got to player 0's next upkeep", |s| s.turn.turn_number == 3
        && (s.pending_choice.is_some() || !s.stack.is_empty()));
    let s = aimed(s, &[bear, crow]);
    for (name, card) in [("Runeclaw Bear", bear), ("Storm Crow", crow)] {
        assert_eq!(plus(&s, back_as_a_new_object(&s, name, card)), 1, "{name}");
    }
}

/// Okiba Salvage: "Then put two +1/+1 counters on that permanent if you
/// control an artifact and an enchantment." A returned artifact creature is
/// an artifact you control by then.
#[test]
fn okiba_salvage_counts_what_you_control_once_the_card_is_back() {
    let cases: [(&str, &[&str], u32); 5] = [
        ("Memnite", &["Honor of the Pure"], 2),
        ("Memnite", &[], 0),
        ("Runeclaw Bear", &["Honor of the Pure", "Memnite"], 2),
        ("Runeclaw Bear", &["Honor of the Pure"], 0),
        ("Runeclaw Bear", &[], 0),
    ];
    for (name, others, counters) in cases {
        let mut s = board();
        for other in others { put(&mut s, 0, Zone::Battlefield, other); }
        let card = put(&mut s, 0, Zone::Graveyard(0), name);
        let s = resolve(cast(s, "Okiba Salvage", Some(card)).0);
        assert_eq!(plus(&s, back_as_a_new_object(&s, name, card)), counters, "{name} with {others:?}");
    }
}

// ---- what the engine cannot do is not done to the returned card instead --------

/// Invoke Justice distributes four counters among a player's creatures and
/// Vehicles, which no effect does: they are not put on the returned card.
/// The Night of the Doctor puts a keyword counter of your choice on the
/// creature, which no counter is: it does not gain lifelink in its place.
#[test]
fn an_unwritten_rider_does_nothing_to_the_returned_card() {
    let mut s = board();
    let honor = put(&mut s, 0, Zone::Graveyard(0), "Honor of the Pure");
    let card = put(&mut s, 0, Zone::Hand(0), "Invoke Justice");
    pay_for(&mut s, 0, "Invoke Justice");
    let s = resolve(act(s, "Invoke Justice", |a| matches!(a, Action::CastSpell { object_id, targets, .. }
        if *object_id == card && targets.targets.first().is_some_and(|t| aims_at(std::slice::from_ref(t), honor)))));
    assert_eq!(plus(&s, back_as_a_new_object(&s, "Honor of the Pure", honor)), 0, "Invoke Justice");

    let mut s = board();
    let saga = put(&mut s, 0, Zone::Battlefield, "The Night of the Doctor");
    s.objects.get_mut(saga).unwrap().add_counters(CounterKind::Lore, 1);
    let hound = put(&mut s, 0, Zone::Graveyard(0), "Isamaru, Hound of Konda");
    s.place_counters(arcana_core::replacement::CounterTarget::Object(saga), CounterKind::Lore, 1);
    let s = something_happens(s, "got to chapter II");
    let s = resolve(aimed(ordered(s), &[hound]));
    let back = back_as_a_new_object(&s, "Isamaru, Hound of Konda", hound);
    assert!(!has(&s, back, KeywordAbility::Lifelink), "The Night of the Doctor");
}

/// Vengeful Strangler returns "transformed ... attached to target creature
/// or planeswalker an opponent controls", which no return does. It comes
/// back as the creature it was, and stays.
#[test]
fn vengeful_strangler_comes_back_as_a_creature() {
    let mut s = board();
    let strangler = put(&mut s, 0, Zone::Battlefield, "Vengeful Strangler");
    let s = murder(s, strangler);
    let back = back_as_a_new_object(&s, "Vengeful Strangler", strangler);
    assert!(s.objects.get(back).unwrap().characteristics.types.has(TypeLine::CREATURE));
}
