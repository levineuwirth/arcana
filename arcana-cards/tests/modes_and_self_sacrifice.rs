// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Two families of triggered abilities that card files approximated
//! (A1.5iv): a trigger that chooses other than exactly one mode, and
//! "sacrifice this. If you do, …".
//!
//! A trigger's modes are chosen one at a time as it goes on the stack, so
//! "one or both" and "up to one" are written as one mode for each set the
//! text allows. "If you do" is read as the trigger resolves: what follows
//! happens only when the permanent is still its controller's to sacrifice,
//! and for "you may" only when the player says yes.
//!
//! Each test plays the trigger through the engine.

use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine;
use arcana_core::events::DamageTarget;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{Characteristics, GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ColorSet, ManaColor, PlayerId, PtValue, TypeLine};
use arcana_core::zones::Zone;

fn registry() -> CardRegistry {
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    reg
}

/// Player 0's main phase, empty libraries.
fn bare() -> GameState {
    let mut s = GameState::new(2, 7);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    s
}

/// Player 0's main phase, five cards in each library.
fn table() -> GameState {
    let mut s = bare();
    for p in [0u8, 1] {
        for _ in 0..5 { plain(&mut s, p, Zone::Library(p), TypeLine::CREATURE); }
    }
    s
}

fn card(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card = reg.card_id_by_name(name).unwrap_or_else(|| panic!("{name} is registered"));
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    if let Zone::Library(p) = zone {
        s.player_mut(p).library_top_to_bottom.push(id);
    }
    id
}

/// A card of no registered name: a 2/9 creature, or a bare permanent of `types`.
fn plain(s: &mut GameState, owner: PlayerId, zone: Zone, types: u16) -> ObjectId {
    let id = s.allocate_object_id();
    let creature = types == TypeLine::CREATURE;
    s.objects.insert(GameObject::new(id, owner, zone, 0, Characteristics {
        types: TypeLine(types),
        colors: ColorSet::colorless(),
        power: creature.then_some(PtValue::Fixed(2)),
        toughness: creature.then_some(PtValue::Fixed(9)),
        ..Default::default()
    }));
    if let Zone::Library(p) = zone {
        s.player_mut(p).library_top_to_bottom.push(id);
    }
    id
}

fn here(s: &GameState, id: ObjectId) -> bool {
    s.objects.get(id).is_some_and(|o| o.zone.is_battlefield())
}

fn creatures(s: &GameState, p: PlayerId) -> u32 {
    script::count_matching(s, &ObjectFilter::creature().controlled_by(ControllerConstraint::You), p)
}

/// Player 0 casts `name` from hand with mana to spare. The spell is on the
/// stack when this returns.
fn cast(s: GameState, reg: &CardRegistry, name: &str) -> GameState {
    cast_as(s, reg, 0, name)
}

/// The same for player `p`, who has priority.
fn cast_as(mut s: GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> GameState {
    let spell = card(&mut s, reg, p, name, Zone::Hand(p));
    for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red,
                  ManaColor::Green, ManaColor::Colorless] {
        for _ in 0..8 {
            s.player_mut(p).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID));
        }
    }
    let cast = legal_actions(&s, reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell))
        .unwrap_or_else(|| panic!("{name} can be cast"));
    engine::step(s, cast, reg).0
}

/// How the questions on the way are answered.
#[derive(Default)]
struct Plan<'a> {
    /// The text of the mode to choose, for a trigger that asks.
    mode: Option<&'a str>,
    /// The targets to choose, in order, when a trigger asks for targets.
    targets: &'a [ObjectId],
    /// The answer to "you may".
    yes: bool,
    /// Before this permanent's trigger resolves, another player takes it, and
    /// what it enchants, which "enchant creature you control" asks for.
    stolen: Option<ObjectId>,
}

/// What was asked on the way.
#[derive(Default, Debug)]
struct Asked {
    modes: Vec<String>,
    may: u32,
    /// Every object that was a legal target at a targets question.
    offered: Vec<ObjectId>,
}

/// Plays until the stack is empty and nobody is being asked anything.
fn play(mut s: GameState, reg: &CardRegistry, plan: &Plan) -> (GameState, Asked) {
    let mut asked = Asked::default();
    let mut stolen = false;
    for _ in 0..300 {
        if let (Some(id), false) = (plan.stolen, stolen) {
            if s.pending_choice.is_none() && s.stack.iter().any(|e| e.source == id) {
                let host = s.objects.get(id).unwrap().attached_to;
                for id in std::iter::once(id).chain(host) { s.objects.get_mut(id).unwrap().controller = 1; }
                stolen = true;
            }
        }
        let options = legal_actions(&s, reg);
        let next = match s.pending_choice.as_ref().map(|c| (c.id, c.kind.clone())) {
            None if s.stack.iter().next().is_none() => return (s, asked),
            None => options.into_iter().find(Action::is_pass).expect("a pass"),
            Some((id, ChoiceKind::ChooseTriggerMode { modes, .. })) => {
                asked.modes = modes.iter().map(|(_, text)| text.clone()).collect();
                let want = plan.mode.unwrap_or_else(|| panic!("asked for a mode: {:?}", asked.modes));
                let (mode, _) = modes.iter().find(|(_, text)| text == want)
                    .unwrap_or_else(|| panic!("\"{want}\" is on offer among {:?}", asked.modes));
                Action::SubmitResolutionChoice { id, response: ChoiceResponse::ChooseTriggerMode { mode: *mode } }
            }
            Some((_, ChoiceKind::ChooseTargets { .. })) => {
                let chosen = |a: &Action| match a {
                    Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. } =>
                        Some(selection.targets.iter().filter_map(|t| match t {
                            TargetChoice::Object(id) => Some(*id),
                            _ => None,
                        }).collect::<Vec<_>>()),
                    _ => None,
                };
                for a in &options {
                    asked.offered.extend(chosen(a).unwrap_or_default());
                }
                options.into_iter().find(|a| plan.targets.is_empty() || chosen(a).as_deref() == Some(plan.targets))
                    .unwrap_or_else(|| panic!("targets {:?} are legal", plan.targets))
            }
            Some((id, ChoiceKind::YesNo { .. })) => {
                asked.may += 1;
                Action::SubmitResolutionChoice { id, response: ChoiceResponse::YesNo { answer: plan.yes } }
            }
            Some(_) => options.into_iter().next().expect("an answer"),
        };
        s = engine::step(s, next, reg).0;
    }
    panic!("the stack did not empty");
}

// --- Triggers that choose other than one mode -----------------------------

/// "Choose one or both —": each half alone and both together are on offer,
/// and each destroys what it names and nothing else.
#[test]
fn invasion_of_fiora_destroys_the_creatures_chosen() {
    let reg = registry();
    let (legendary, plainly) = ("Destroy all legendary creatures.", "Destroy all nonlegendary creatures.");
    let both = format!("{legendary} {plainly}");
    for (mode, kills_legend, kills_others) in [(legendary, true, false), (plainly, false, true), (both.as_str(), true, true)] {
        let mut s = table();
        let legend = card(&mut s, &reg, 1, "Isamaru, Hound of Konda", Zone::Battlefield);
        let bears = card(&mut s, &reg, 1, "Grizzly Bears", Zone::Battlefield);
        let mine = plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE);
        let (s, asked) = play(cast(s, &reg, "Invasion of Fiora"), &reg, &Plan { mode: Some(mode), ..Default::default() });
        assert_eq!(asked.modes, vec![legendary.to_string(), plainly.to_string(), both.clone()]);
        assert_eq!([here(&s, legend), here(&s, bears), here(&s, mine)],
            [!kills_legend, !kills_others, !kills_others], "{mode}");
    }
}

/// Heckle taps its target, Hero Worship untaps its own, and "both" takes a
/// target for each.
#[test]
fn flash_thompson_taps_untaps_or_both() {
    let reg = registry();
    let (heckle, worship) = ("Heckle — Tap target creature.", "Hero Worship — Untap target creature.");
    let both = format!("{heckle} {worship}");
    let tapped = |s: &GameState, id: ObjectId| s.objects.get(id).unwrap().status.tapped;
    for (mode, two, expect) in [(heckle, false, [true, true]), (worship, false, [false, true]), (both.as_str(), true, [true, false])] {
        let mut s = table();
        let a = plain(&mut s, 1, Zone::Battlefield, TypeLine::CREATURE);
        let b = plain(&mut s, 1, Zone::Battlefield, TypeLine::CREATURE);
        s.objects.get_mut(b).unwrap().status.tapped = true;
        let targets = if two { vec![a, b] } else { vec![a] };
        let (s, asked) = play(cast(s, &reg, "Flash Thompson, Spider-Fan"), &reg,
            &Plan { mode: Some(mode), targets: &targets, ..Default::default() });
        assert_eq!(asked.modes.len(), 3, "{:?}", asked.modes);
        assert_eq!([tapped(&s, a), tapped(&s, b)], expect, "{mode}");
    }
}

/// "Choose up to one —": with no spell of an opponent's to return, the
/// permanent mode and choosing none are on offer.
#[test]
fn hullbreaker_horror_returns_a_permanent_or_nothing() {
    let reg = registry();
    let permanent = "Return target nonland permanent to its owner's hand.";
    for (mode, returned) in [(permanent, true), ("Choose no mode.", false)] {
        let mut s = table();
        card(&mut s, &reg, 0, "Hullbreaker Horror", Zone::Battlefield);
        let theirs = plain(&mut s, 1, Zone::Battlefield, TypeLine::CREATURE);
        let hand = s.zone_count(Zone::Hand(1));
        let (s, asked) = play(cast(s, &reg, "Grizzly Bears"), &reg,
            &Plan { mode: Some(mode), targets: &[theirs], ..Default::default() });
        assert_eq!(asked.modes, vec![permanent.to_string(), "Choose no mode.".to_string()]);
        assert_eq!((here(&s, theirs), s.zone_count(Zone::Hand(1))),
            (!returned, hand + usize::from(returned)), "{mode}");
    }
    let horror = reg.get(reg.card_id_by_name("Hullbreaker Horror").unwrap()).unwrap();
    assert_eq!(horror.trigger_modes[0].1[0].description, "Return target spell you don't control to its owner's hand.");
}

/// With an opponent's spell on the stack the spell mode is on offer too. It
/// returns that spell to its owner's hand, and the Horror's controller's own
/// spell is no target for it.
#[test]
fn hullbreaker_horror_returns_an_opponents_spell() {
    let reg = registry();
    let mut s = table();
    card(&mut s, &reg, 1, "Hullbreaker Horror", Zone::Battlefield);
    let (hand, mine, library) = (s.zone_count(Zone::Hand(0)), creatures(&s, 0), script::library_size(&s, 1));
    // Player 0's Bears wait on the stack; player 1 answers with Opt.
    let s = pass(cast(s, &reg, "Grizzly Bears"), &reg);
    let (s, asked) = play(cast_as(s, &reg, 1, "Opt"), &reg,
        &Plan { mode: Some("Return target spell you don't control to its owner's hand."), ..Default::default() });
    assert_eq!(asked.modes.len(), 3, "{:?}", asked.modes);
    assert_eq!(asked.offered.len(), 1, "one spell is a legal target, and Opt is not it");
    assert_eq!((s.zone_count(Zone::Hand(0)), creatures(&s, 0)), (hand + 1, mine), "the Bears are back in hand");
    assert_eq!(script::library_size(&s, 1), library - 1, "Opt resolved and drew");
}

/// Satsuki's death returns a Saga she controls, or a Saga card from her
/// controller's graveyard and not from another player's, or nothing.
#[test]
fn satsuki_returns_a_saga_from_the_battlefield_or_her_graveyard() {
    let reg = registry();
    let first = "Return target Saga or enchantment creature you control to its owner's hand.";
    let second = "Return target Saga card from your graveyard to your hand.";
    for mode in [first, second, "Choose no mode."] {
        let mut s = table();
        let satsuki = card(&mut s, &reg, 0, "Satsuki, the Living Lore", Zone::Battlefield);
        let in_play = card(&mut s, &reg, 0, "History of Benalia", Zone::Battlefield);
        let buried = card(&mut s, &reg, 0, "The Eldest Reborn", Zone::Graveyard(0));
        let theirs = card(&mut s, &reg, 1, "History of Benalia", Zone::Graveyard(1));
        let changeling = card(&mut s, &reg, 0, "Universal Automaton", Zone::Graveyard(0));
        let hand = s.zone_count(Zone::Hand(0));
        Effect::DestroyPermanent { target: satsuki }.execute(&mut s);
        let targets = [if mode == first { in_play } else { buried }];
        let (s, asked) = play(pass(s, &reg), &reg, &Plan { mode: Some(mode), targets: &targets, ..Default::default() });
        assert_eq!(asked.modes, vec![first.to_string(), second.to_string(), "Choose no mode.".to_string()]);
        assert!(!asked.offered.contains(&theirs), "{mode}: another player's graveyard is not yours");
        assert!(!asked.offered.contains(&changeling), "{mode}: a changeling creature card is no Saga card");
        assert_eq!(s.zone_count(Zone::Hand(0)), hand + usize::from(mode != "Choose no mode."), "{mode}");
        assert_eq!(here(&s, in_play), mode != first, "{mode}");
        assert_eq!(s.zone_count(Zone::Graveyard(0)), 2 + usize::from(mode != second),
            "{mode}: Satsuki, the Automaton, and the Saga card");
    }
}

/// Storvald's two triggers each offer 7/7, 1/1, or both with a target each.
#[test]
fn storvald_sets_seven_seven_one_one_or_both() {
    let reg = registry();
    let seven = "Target creature has base power and toughness 7/7 until end of turn.";
    let one = "Target creature has base power and toughness 1/1 until end of turn.";
    let both = format!("{seven} {one}");
    for (mode, two, expect) in [(seven, false, [7, 2]), (one, false, [1, 2]), (both.as_str(), true, [7, 1])] {
        let mut s = table();
        let a = plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE);
        let b = plain(&mut s, 1, Zone::Battlefield, TypeLine::CREATURE);
        let targets = if two { vec![a, b] } else { vec![a] };
        let (s, asked) = play(cast(s, &reg, "Storvald, Frost Giant Jarl"), &reg,
            &Plan { mode: Some(mode), targets: &targets, ..Default::default() });
        assert_eq!(asked.modes, vec![seven.to_string(), one.to_string(), both.clone()]);
        assert_eq!([script::power_of(&s, a), script::power_of(&s, b)], expect, "{mode}");
    }
    // The attack trigger, played with both.
    let mut s = table();
    s.turn.phase = Phase::Combat;
    s.turn.step = Step::BeginCombat;
    let jarl = card(&mut s, &reg, 0, "Storvald, Frost Giant Jarl", Zone::Battlefield);
    let a = plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE);
    let b = plain(&mut s, 1, Zone::Battlefield, TypeLine::CREATURE);
    let s = pass(pass(s, &reg), &reg);
    let attack = legal_actions(&s, &reg).into_iter()
        .find(|act| matches!(act, Action::DeclareAttackers { attackers }
            if attackers.len() == 1 && attackers[0].attacker == jarl))
        .expect("Storvald can attack alone");
    let (s, asked) = play(engine::step(s, attack, &reg).0, &reg,
        &Plan { mode: Some(&both), targets: &[a, b], ..Default::default() });
    assert_eq!(asked.modes, vec![seven.to_string(), one.to_string(), both.clone()], "on the attack");
    assert_eq!([script::power_of(&s, a), script::power_of(&s, b)], [7, 1], "on the attack");

    let storvald = reg.get(reg.card_id_by_name("Storvald, Frost Giant Jarl").unwrap()).unwrap();
    let mut with_modes: Vec<_> = storvald.trigger_modes.iter().map(|(id, modes)| (*id, modes.len())).collect();
    with_modes.sort();
    assert_eq!(with_modes, vec![(1, 3), (2, 3)], "enters and attacks");
}

// --- "Sacrifice this. If you do, …" ----------------------------------------

/// Notes a mismatch and carries on, so one run names every card at fault.
macro_rules! note_unless_eq {
    ($wrong:expr, $left:expr, $right:expr, $($what:tt)+) => {
        if $left != $right {
            $wrong.push(format!("{}: {:?}, expected {:?}", format!($($what)+), $left, $right));
        }
    };
}

fn indestructible(s: &mut GameState, id: ObjectId) {
    s.objects.get_mut(id).unwrap().characteristics.keywords.push(KeywordAbility::Indestructible);
}

/// Grave Peril and Flame-Kin War Scout are sacrificed, which indestructible
/// does not stop, and the creature that entered is then dealt with. When
/// another player controls them by then, neither thing happens.
#[test]
fn a_sacrifice_is_not_a_destruction_and_gates_what_follows() {
    let reg = registry();
    let mut wrong: Vec<String> = Vec::new();
    for name in ["Grave Peril", "Flame-Kin War Scout"] {
        for stolen in [false, true] {
            let mut s = table();
            let me = card(&mut s, &reg, 0, name, Zone::Battlefield);
            indestructible(&mut s, me);
            let before = creatures(&s, 0) + creatures(&s, 1);
            let plan = Plan { stolen: stolen.then_some(me), ..Default::default() };
            let (s, _) = play(cast(s, &reg, "Grizzly Bears"), &reg, &plan);
            note_unless_eq!(wrong, here(&s, me), stolen, "{name} still there, stolen {stolen}");
            // The Bears arrived; they survive only when nothing was sacrificed.
            let scout = u32::from(name == "Flame-Kin War Scout");
            let after = if stolen { before + 1 } else { before - scout };
            note_unless_eq!(wrong, creatures(&s, 0) + creatures(&s, 1), after, "{name} creatures left, stolen {stolen}");
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Awaken the Sky Tyrant makes its Dragon and Standstill gives its three
/// cards only when the enchantment is sacrificed.
#[test]
fn no_sacrifice_no_reward() {
    let reg = registry();
    let mut wrong: Vec<String> = Vec::new();
    for stolen in [false, true] {
        let reward = u32::from(!stolen);

        let mut s = table();
        let awaken = card(&mut s, &reg, 0, "Awaken the Sky Tyrant", Zone::Battlefield);
        let foe = plain(&mut s, 1, Zone::Battlefield, TypeLine::CREATURE);
        s.deal_damage(foe, DamageTarget::Player(0), 2, false);
        let (s, _) = play(pass(s, &reg), &reg, &Plan { stolen: stolen.then_some(awaken), ..Default::default() });
        note_unless_eq!(wrong, (here(&s, awaken), creatures(&s, 0)), (stolen, reward), "Awaken the Sky Tyrant, stolen {stolen}");

        let mut s = table();
        let standstill = card(&mut s, &reg, 0, "Standstill", Zone::Battlefield);
        let library = script::library_size(&s, 1);
        let (s, _) = play(cast(s, &reg, "Grizzly Bears"), &reg, &Plan { stolen: stolen.then_some(standstill), ..Default::default() });
        note_unless_eq!(wrong, (here(&s, standstill), script::library_size(&s, 1)), (stolen, library - 3 * reward),
            "Standstill, stolen {stolen}");
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Two creatures die at once: Promise of Bunrei triggers twice, is
/// sacrificed once, and makes four Spirits, not eight.
#[test]
fn promise_of_bunrei_pays_once() {
    let reg = registry();
    let mut s = table();
    let promise = card(&mut s, &reg, 0, "Promise of Bunrei", Zone::Battlefield);
    let doomed = vec![
        plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE),
        plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE),
    ];
    Effect::ForEach {
        targets: doomed,
        effect: Box::new(Effect::DestroyPermanent { target: NULL_OBJECT_ID }),
    }.execute(&mut s);
    let s = pass(s, &reg);
    assert_eq!(s.stack.iter().filter(|e| e.source == promise).count(), 2, "one trigger for each death");
    let (s, _) = play(s, &reg, &Plan::default());
    assert_eq!((here(&s, promise), creatures(&s, 0)), (false, 4));
}

fn pass(s: GameState, reg: &CardRegistry) -> GameState {
    let pass = legal_actions(&s, reg).into_iter().find(Action::is_pass).expect("a pass");
    engine::step(s, pass, reg).0
}

/// "You may sacrifice … If you do": the player is asked once, and the rest
/// happens on yes and not on no. When another player controls the permanent
/// by then, nobody is asked and nothing happens. Wasp of the Bitter End and
/// Mortal Obstinacy destroy their target; Servant of the Stinger and Sanctum
/// of Ugin search; Dreamcatcher draws.
#[test]
fn you_may_sacrifice_is_asked_and_answered() {
    let reg = registry();
    let mut wrong: Vec<String> = Vec::new();
    for (yes, stolen) in [(true, false), (false, false), (true, true)] {
        let gone = yes && !stolen;
        let (gain, may) = (usize::from(gone), u32::from(!stolen));
        let case = format!("yes {yes}, stolen {stolen}");

        // Wasp of the Bitter End, on a Bolas planeswalker spell.
        let mut s = table();
        let wasp = card(&mut s, &reg, 0, "Wasp of the Bitter End", Zone::Battlefield);
        let victim = plain(&mut s, 1, Zone::Battlefield, TypeLine::CREATURE);
        let (s, asked) = play(cast(s, &reg, "Nicol Bolas, Planeswalker"), &reg,
            &Plan { targets: &[victim], yes, stolen: stolen.then_some(wasp), ..Default::default() });
        note_unless_eq!(wrong, (asked.may, here(&s, wasp), here(&s, victim)), (may, !gone, !gone), "Wasp of the Bitter End, {case}");

        // Mortal Obstinacy, on the enchanted creature's combat damage.
        let mut s = table();
        let aura = card(&mut s, &reg, 0, "Mortal Obstinacy", Zone::Battlefield);
        let host = plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE);
        let other = plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE);
        s.objects.get_mut(aura).unwrap().attached_to = Some(host);
        s.objects.get_mut(host).unwrap().attachments.push(aura);
        let victim = plain(&mut s, 1, Zone::Battlefield, TypeLine::ENCHANTMENT);
        let quiet = { let mut q = s.clone(); q.deal_damage(other, DamageTarget::Player(1), 2, true); pass(q, &reg) };
        assert!(quiet.stack.iter().next().is_none() && quiet.pending_choice.is_none(), "another creature's damage");
        s.deal_damage(host, DamageTarget::Player(1), 2, true);
        let (s, asked) = play(pass(s, &reg), &reg,
            &Plan { targets: &[victim], yes, stolen: stolen.then_some(aura), ..Default::default() });
        note_unless_eq!(wrong, (asked.may, here(&s, aura), here(&s, victim)), (may, !gone, !gone), "Mortal Obstinacy, {case}");

        // Servant of the Stinger, on its own combat damage.
        let mut s = table();
        let servant = card(&mut s, &reg, 0, "Servant of the Stinger", Zone::Battlefield);
        let hand = s.zone_count(Zone::Hand(0));
        s.deal_damage(servant, DamageTarget::Player(1), 1, true);
        let (s, asked) = play(pass(s, &reg), &reg, &Plan { yes, stolen: stolen.then_some(servant), ..Default::default() });
        note_unless_eq!(wrong, (asked.may, here(&s, servant), s.zone_count(Zone::Hand(0))), (may, !gone, hand + gain),
            "Servant of the Stinger, {case}");

        // Sanctum of Ugin, on a colorless spell of mana value 7 or more.
        let mut s = table();
        // The library's plain creatures are colorless creature cards.
        let sanctum = card(&mut s, &reg, 0, "Sanctum of Ugin", Zone::Battlefield);
        let (s, asked) = play(cast(s, &reg, "Ulamog's Crusher"), &reg,
            &Plan { yes, stolen: stolen.then_some(sanctum), ..Default::default() });
        note_unless_eq!(wrong, (asked.may, here(&s, sanctum), s.zone_count(Zone::Hand(0))), (may, !gone, gain), "Sanctum of Ugin, {case}");

        // Dreamcatcher, on a Spirit spell (another Dreamcatcher).
        let mut s = table();
        let dreamcatcher = card(&mut s, &reg, 0, "Dreamcatcher", Zone::Battlefield);
        let library = script::library_size(&s, 0);
        let (s, asked) = play(cast(s, &reg, "Dreamcatcher"), &reg,
            &Plan { yes, stolen: stolen.then_some(dreamcatcher), ..Default::default() });
        note_unless_eq!(wrong, (asked.may, here(&s, dreamcatcher), script::library_size(&s, 0)), (may, !gone, library - gain as u32),
            "Dreamcatcher, {case}");
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Dreamcatcher answers its controller's Spirit and Arcane spells only.
#[test]
fn dreamcatcher_answers_its_controllers_spirit_and_arcane_spells() {
    let reg = registry();
    for (caster, spell, asks) in [(0, "Grizzly Bears", 0), (0, "Reach Through Mists", 1), (1, "Dreamcatcher", 0)] {
        let mut s = table();
        s.turn.active_player = caster;
        s.priority.give_to(caster);
        let dreamcatcher = card(&mut s, &reg, 0, "Dreamcatcher", Zone::Battlefield);
        let (s, asked) = play(cast_as(s, &reg, caster, spell), &reg, &Plan::default());
        assert_eq!((asked.may, here(&s, dreamcatcher)), (asks, true), "{spell}, cast by player {caster}");
    }
}

/// Sanctum of Ugin finds a colorless creature card: not a green creature
/// card, and not a colorless land card.
#[test]
fn sanctum_of_ugin_finds_only_a_colorless_creature_card() {
    let reg = registry();
    let devastator = reg.card_id_by_name("Eldrazi Devastator").unwrap();
    for there in [false, true] {
        let mut s = bare();
        card(&mut s, &reg, 0, "Grizzly Bears", Zone::Library(0));
        if there {
            card(&mut s, &reg, 0, "Eldrazi Devastator", Zone::Library(0));
        }
        card(&mut s, &reg, 0, "Sanctum of Ugin", Zone::Library(0));
        let sanctum = card(&mut s, &reg, 0, "Sanctum of Ugin", Zone::Battlefield);
        let (s, asked) = play(cast(s, &reg, "Ulamog's Crusher"), &reg, &Plan { yes: true, ..Default::default() });
        let hand: Vec<_> = s.objects.objects_in_zone(Zone::Hand(0)).map(|o| o.card_id).collect();
        assert_eq!((asked.may, here(&s, sanctum)), (1, false), "a colorless creature card there: {there}");
        assert_eq!(hand, vec![devastator; usize::from(there)], "a colorless creature card there: {there}");
    }
}
