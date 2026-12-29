// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5nu: "Exile the top card of your library. You may play that card" lets
//! a land be played too (CR 601.1a), for as long as the card says.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use arcana_core::actions::{Action, CastModifier, ChoiceKind, ChoiceResponse};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine;
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId, PlayUntil, NULL_OBJECT_ID};
use arcana_core::registry::{ActivationContext, CardDefinition, CardRegistry};
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetSelection};
use arcana_core::triggers::{PendingTrigger, TriggeredAbilityDef};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;

const TURN: PlayUntil = PlayUntil::EndOfTurn;
const NEXT: PlayUntil = PlayUntil::EndOfYourNextTurn;
const UPKEEP: PlayUntil = PlayUntil::YourNextUpkeep;
const END: PlayUntil = PlayUntil::YourNextEndStep;

/// The cards of the sweep: how many cards each exiles, and until when they
/// may be played. Waltz of Rage does it from a delayed trigger, and is played
/// below.
const PLAYS: [(&str, u32, PlayUntil); 58] = [
    ("A-Ardent Dustspeaker", 2, TURN), ("Abbot of Keral Keep", 1, TURN), ("Act on Impulse", 3, TURN),
    ("Aerial Caravan", 1, TURN), ("Annie Flash, the Veteran", 2, TURN),
    ("Araña, Heart of the Spider", 1, TURN), ("Ardent Dustspeaker", 2, TURN),
    ("Bell Borca, Spectral Sergeant", 1, TURN), ("Birgi, God of Storytelling", 2, TURN),
    ("Bonehoard Dracosaur", 2, TURN), ("Chandra, Heart of Fire", 3, TURN), ("Chaos Channeler", 1, TURN),
    ("Charforger", 1, TURN), ("Count on Luck", 1, TURN), ("Diversion Specialist", 1, TURN),
    ("Emberheart Challenger", 1, TURN), ("Endrider Spikespitter", 1, TURN), ("Flame Channeler", 1, TURN),
    ("Grotag Night-Runner", 1, TURN), ("Gwen Stacy", 1, TURN), ("Harnesser of Storms", 1, TURN),
    ("Hedron Detonator", 1, TURN), ("Hidetsugu, Devouring Chaos", 1, TURN), ("Irascible Wolverine", 1, TURN),
    ("Ire Shaman", 1, TURN), ("Jewel Mine Overseer", 1, TURN), ("Kami of Celebration", 1, TURN),
    ("Kellan, Planar Trailblazer", 1, TURN), ("Meria, Scholar of Antiquity", 1, TURN),
    ("Moria Marauder", 1, TURN), ("Parapet Thrasher", 1, TURN), ("Professional Face-Breaker", 1, TURN),
    ("Prophetic Flamespeaker", 1, TURN), ("Scion of Opulence", 1, TURN), ("Stromkirk Occultist", 1, TURN),
    ("Syr Carah, the Bold", 1, TURN), ("Tempered in Solitude", 1, TURN), ("The Powerful Dragon", 1, TURN),
    ("Tuskeri Firewalker", 1, TURN), ("Urabrask, Heretic Praetor", 1, TURN), ("Alania's Pathmaker", 1, NEXT),
    ("Armory Paladin", 1, NEXT), ("Captive Weird", 1, NEXT), ("Cleon, Merry Champion", 1, NEXT),
    ("Clockwork Percussionist", 1, NEXT), ("Equilibrium Adept", 1, NEXT), ("Gila Courser", 1, NEXT),
    ("Kulrath Zealot", 1, NEXT), ("Prosper, Tome-Bound", 1, NEXT), ("Reckless Impulse", 2, NEXT),
    ("Sizzling Changeling", 1, NEXT), ("Stella Lee, Wild Card", 1, NEXT), ("The Legend of Roku", 3, NEXT),
    ("Wrenn's Resolve", 2, NEXT), ("Elkin Bottle", 1, UPKEEP), ("Dragonhawk, Fate's Tempest", 1, END),
    ("Yasmin Khan", 1, END), ("Flameskull", 1, NEXT),
];

/// "Choose one of them. You may play that card." Feldon asks for as many as
/// the damage he is dealt, and is played below.
const CHOOSES: [(&str, u32, PlayUntil); 4] = [
    ("Fireglass Mentor", 2, TURN), ("Jaya, Fiery Negotiator", 2, TURN), ("Magmatic Channeler", 2, TURN),
    ("Strongbox Raider", 2, NEXT),
];

fn registry() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn add(s: &mut GameState, name: &str, zone: Zone) -> ObjectId {
    let r = registry();
    let card = r.card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let owner = match zone { Zone::Library(p) | Zone::Graveyard(p) | Zone::Hand(p) => p, _ => 0 };
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, owner, zone, card, r.get(card).unwrap().initial_characteristics().clone()));
    if zone == Zone::Battlefield {
        s.after_enter_battlefield(id);
        s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    }
    id
}

/// Player 0's first main phase, with mana for any card here and `top` on top
/// of their library.
fn table(top: &[&str]) -> GameState {
    let mut s = GameState::new(2, 7);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    let rest = ["Runeclaw Bear"; 8];
    for (p, cards) in [(0, [top, &rest].concat()), (1, rest.to_vec())] {
        for card in cards {
            let id = add(&mut s, card, Zone::Library(p));
            s.player_mut(p).library_top_to_bottom.push(id);
        }
    }
    fill(&mut s, 0);
    s
}

fn fill(s: &mut GameState, p: PlayerId) {
    for c in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green] {
        s.player_mut(p).mana_pool.add_mana(c, 3, NULL_OBJECT_ID);
    }
}

fn step(s: GameState, a: Action) -> GameState { engine::step(s, a, registry()).0 }

/// Pass, or give the first answer, until `until` holds.
fn go_on(mut s: GameState, until: impl Fn(&GameState) -> bool) -> GameState {
    for _ in 0..400 {
        if until(&s) { return s }
        let legal = legal_actions(&s, registry());
        let a = legal.iter().find(|a| a.is_pass()).unwrap_or(&legal[0]).clone();
        s = step(s, a);
    }
    panic!("it never came")
}

fn resolve(s: GameState, a: Action) -> GameState {
    go_on(step(s, a), |s| s.stack_is_empty() && s.pending_choice.is_none())
}

fn cast(s: GameState, card: ObjectId, at: Option<ObjectId>) -> GameState {
    let a = legal_actions(&s, registry()).into_iter().find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
        if *object_id == card && targets.targets.first() == at.map(TargetChoice::Object).as_ref())).expect("it is castable");
    resolve(s, a)
}

/// The next first main phase, with its player to act and mana to spend.
fn next_main(s: &GameState) -> GameState {
    let turn = s.turn.turn_number;
    let mut s = go_on(s.clone(), |s| s.turn.turn_number > turn && s.turn.phase == Phase::PreCombatMain
        && s.stack_is_empty() && s.priority_player() == s.active_player());
    let p = s.active_player();
    fill(&mut s, p);
    s
}

fn names(s: &GameState, zone: Zone) -> Vec<&'static str> {
    let mut n: Vec<_> = s.objects_in_zone(zone)
        .map(|o| registry().interner().resolve(o.characteristics.name).unwrap()).collect();
    n.sort_unstable();
    n
}

/// The plays of exiled cards offered now, with what each plays.
fn plays(s: &GameState) -> Vec<(&'static str, Action)> {
    let mut found: Vec<_> = legal_actions(s, registry()).into_iter().filter_map(|a| {
        let (Action::PlayLand { object_id, .. } | Action::CastSpell { object_id, .. }) = &a else { return None };
        let o = s.objects.get(*object_id).filter(|o| o.zone == Zone::Exile)?;
        Some((registry().interner().resolve(o.characteristics.name).unwrap(), a))
    }).collect();
    found.sort_by_key(|(name, _)| *name);
    found.dedup_by_key(|(name, _)| *name);
    found
}

fn offered(s: &GameState) -> Vec<&'static str> { plays(s).into_iter().map(|(name, _)| name).collect() }

/// This turn, the opponent's, the next one and the one after the opponent's
/// next: what may be played from exile in each main phase.
fn offered_over_four_turns(s: GameState) -> [Vec<&'static str>; 4] {
    let mut at = vec![s];
    for _ in 0..3 { let next = next_main(at.last().unwrap()); at.push(next); }
    let mut all = at.iter().map(offered);
    std::array::from_fn(|_| all.next().unwrap())
}

/// Player 0 to act in this step of turn `turn`, with mana to spend.
fn at(s: &GameState, turn: u32, step: Step) -> GameState {
    let mut s = go_on(s.clone(), |s| s.turn.turn_number == turn && s.turn.step == step
        && s.stack_is_empty() && s.priority_player() == 0);
    fill(&mut s, 0);
    s
}

/// The steps in which player 0 may play an exiled card, of the upkeep, the
/// main phase and the end step of this turn and the next `turns`.
fn played_in(s: &GameState, turns: u32) -> Vec<(u32, Step)> {
    let now = s.turn.turn_number;
    let mut found = Vec::new();
    let mut s = s.clone();
    let steps = [Step::Upkeep, Step::Main, Step::End];
    let from = steps.iter().position(|step| *step == s.turn.step).unwrap();
    for (turn, step) in (now..=now + turns).flat_map(|turn| steps.map(|step| (turn, step))).skip(from) {
        s = at(&s, turn, step);
        if !offered(&s).is_empty() { found.push((turn - now, step)); }
    }
    found
}

fn activation(s: &GameState, card: ObjectId, place: usize) -> Action {
    legal_actions(s, registry()).into_iter().find(|a| matches!(a, Action::ActivateAbility { source, ability_index, .. }
        if (*source, *ability_index) == (card, place))).expect("it can be activated")
}

fn activate(s: GameState, card: ObjectId) -> GameState {
    let a = activation(&s, card, 0);
    resolve(s, a)
}

/// At "choose one of them", asked about `of` cards: what each choice leads to.
fn each_choice(s: GameState, of: usize) -> Vec<(&'static str, GameState)> {
    let s = go_on(s, |s| s.pending_choice.is_some());
    let asked = s.pending_choice.as_ref().unwrap();
    let ChoiceKind::PickCards { candidates, min: 1, max: 1 } = &asked.kind else { panic!("asked {:?}", asked.kind) };
    assert_eq!((asked.choosing_player, candidates.len()), (0, of));
    let mut all: Vec<_> = legal_actions(&s, registry()).into_iter().filter_map(|a| {
        let Action::SubmitResolutionChoice { response: ChoiceResponse::PickCards { picked }, .. } = &a else { return None };
        let name = s.objects.get(picked[0]).unwrap().characteristics.name;
        Some((registry().interner().resolve(name).unwrap(), resolve(s.clone(), a)))
    }).collect();
    all.sort_by_key(|(name, _)| *name);
    all
}

/// What the abilities of a card do when each is resolved for player 0.
fn effects_of(def: &CardDefinition) -> Vec<Effect> {
    let r = registry();
    let card = r.card_id_by_name(r.interner().resolve(def.name).unwrap()).unwrap();
    let mut s = table(&[]);
    let source = s.allocate_object_id();
    s.objects.insert(GameObject::new(source, 0, Zone::Battlefield, card, def.base_characteristics.clone()));
    let none = TargetSelection::new;
    let mut did = Vec::new();
    for a in def.spell_ability.iter().filter(|a| a.modal.is_none()) {
        let entry = StackEntry::new_spell(source, 0, card, def.base_characteristics.clone(), none(), Vec::new(), None);
        did.extend((a.effect)(&s, &entry, r));
    }
    let triggered = |a: &TriggeredAbilityDef| {
        let trigger = PendingTrigger {
            source, trigger_id: a.id, controller: 0, trigger_event: GameEvent::PhaseBegins { phase: Phase::PreCombatMain },
            targets: none(), effect_override: None, intervening_if: None, affected: None,
        };
        (a.effect)(&s, &trigger, r)
    };
    did.extend(def.triggered_abilities.iter().flat_map(&triggered));
    for (ability_index, a) in def.activated_abilities.iter().enumerate() {
        let ctx = ActivationContext {
            source, controller: 0, ability_index, targets: none(), x_value: None, card_id: card, sacrificed: Vec::new(), exiled: Vec::new(),
        };
        did.extend((a.effect)(&s, &ctx, r));
    }
    // Kellan gains the ability from another one.
    let gained: Vec<_> = did.iter().filter_map(|e| match e {
        Effect::GrantTriggeredAbility { ability, .. } => Some(triggered(ability)),
        _ => None,
    }).flatten().collect();
    did.extend(gained);
    did
}

#[test]
fn every_swept_card_says_play_and_until_when() {
    let mut wrong = Vec::new();
    assert_eq!(PLAYS.iter().map(|(name, ..)| name).collect::<BTreeSet<_>>().len(), PLAYS.len());
    for (name, count, until) in PLAYS {
        let def = registry().get_by_str(name).unwrap_or_else(|| panic!("unregistered: {name}"));
        let did: Vec<_> = effects_of(def).into_iter().filter_map(|e| match e {
            Effect::ExileTopMayPlay { player: 0, count, until } => Some((count, Some(until))),
            Effect::ImpulseExile { count, .. } => Some((count, None)),
            _ => None,
        }).collect();
        // Syr Carah's one ability is two here, for her own damage and a spell's.
        if did.is_empty() || did.iter().any(|d| *d != (count, Some(until))) { wrong.push(format!("{name}: {did:?}, printed {count}, {until:?}")); }
    }
    for (name, printed, lasts) in CHOOSES {
        let did = effects_of(registry().get_by_str(name).unwrap());
        if !did.iter().any(|e| matches!(e, Effect::ExileTopChooseOneToPlay { player: 0, count, until }
            if (*count, *until) == (printed, lasts))) { wrong.push(format!("{name}: {did:?}, printed {printed}, {lasts:?}")); }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Cast, with two lands and a spell among what they exile.
#[test]
fn a_spell_exiles_lands_to_play() {
    for (card, exiled, next_turn) in [
        ("Act on Impulse", vec!["Forest", "Grizzly Bears", "Island"], false),
        ("Reckless Impulse", vec!["Forest", "Grizzly Bears"], true),
        ("Wrenn's Resolve", vec!["Forest", "Grizzly Bears"], true),
    ] {
        let mut s = table(&["Grizzly Bears", "Forest", "Island"]);
        let spell = add(&mut s, card, Zone::Hand(0));
        let s = cast(s, spell, None);
        assert_eq!(names(&s, Zone::Exile), exiled, "{card}");
        let later = if next_turn { exiled.clone() } else { Vec::new() };
        assert_eq!(offered_over_four_turns(s.clone()), [exiled.clone(), vec![], later, vec![]], "{card}");
        // One land a turn, wherever it comes from.
        for s in [Some(s.clone()), next_turn.then(|| next_main(&next_main(&s)))].into_iter().flatten() {
            let (_, forest) = plays(&s).into_iter().find(|(name, _)| *name == "Forest").unwrap();
            let after = resolve(s, forest);
            assert!(names(&after, Zone::Battlefield).contains(&"Forest"), "{card}");
            assert_eq!(offered(&after), ["Grizzly Bears"], "{card}: one land a turn");
        }
    }
}

/// An upkeep trigger: its card is for that turn, and the next upkeep has
/// another.
#[test]
fn count_on_luck_exiles_a_land_for_the_turn() {
    let mut s = table(&["Forest"]);
    add(&mut s, "Count on Luck", Zone::Battlefield);
    let mine = next_main(&next_main(&s));
    assert_eq!((names(&mine, Zone::Exile), offered(&mine)), (vec!["Forest"], vec!["Forest"]));
    let mine = next_main(&next_main(&mine));
    assert_eq!((names(&mine, Zone::Exile), offered(&mine)), (vec!["Forest", "Runeclaw Bear"], vec!["Runeclaw Bear"]));
}

/// Exiled in the end step, when "this turn" is as good as over.
#[test]
fn prosper_exiles_a_card_for_the_next_turn() {
    for top in ["Forest", "Grizzly Bears"] {
        let mut s = table(&[top]);
        add(&mut s, "Prosper, Tome-Bound", Zone::Battlefield);
        let theirs = next_main(&s);
        assert_eq!((names(&theirs, Zone::Exile), offered(&theirs)), (vec![top], vec![]));
        let mine = next_main(&theirs);
        assert_eq!(offered(&mine), [top]);
        // By the turn after that there is another card, and not this one.
        assert_eq!(offered(&next_main(&next_main(&mine))), ["Runeclaw Bear"]);
    }
}

/// A trigger made for the turn, for each of your creatures that dies.
#[test]
fn waltz_of_rage_exiles_cards_until_the_next_turn_ends() {
    let mut s = table(&["Forest", "Grizzly Bears"]);
    let dancer = add(&mut s, "Colossal Dreadmaw", Zone::Battlefield);
    for _ in 0..2 { add(&mut s, "Runeclaw Bear", Zone::Battlefield); }
    let waltz = add(&mut s, "Waltz of Rage", Zone::Hand(0));
    let s = cast(s, waltz, Some(dancer));
    let both = ["Forest", "Grizzly Bears"];
    assert_eq!(names(&s, Zone::Exile), both);
    assert_eq!(offered_over_four_turns(s), [both.to_vec(), vec![], both.to_vec(), vec![]]);
}

/// "Until the beginning of your next upkeep": through the opponent's turn,
/// and gone before anyone could act in that upkeep. Used in your upkeep, it is
/// for the next one.
#[test]
fn elkin_bottle_exiles_a_card_until_the_next_upkeep() {
    let mut s = table(&["Shock", "Shock", "Shock"]);
    let bottle = add(&mut s, "Elkin Bottle", Zone::Battlefield);
    let used = activate(s.clone(), bottle);
    assert_eq!(names(&used, Zone::Exile), ["Shock"]);
    let turn = [(0, Step::Main), (0, Step::End), (1, Step::Upkeep), (1, Step::Main), (1, Step::End)];
    assert_eq!(played_in(&used, 3), turn);
    let used = activate(at(&s, s.turn.turn_number + 2, Step::Upkeep), bottle);
    assert_eq!(played_in(&used, 2), [&[(0, Step::Upkeep)], &turn[..]].concat());
}

/// "Until your next end step": this turn's when it is still to come, and the
/// next turn's from the end step on or from an opponent's turn.
#[test]
fn yasmin_khan_exiles_a_card_until_the_next_end_step() {
    let mut s = table(&["Shock", "Shock", "Shock"]);
    let yasmin = add(&mut s, "Yasmin Khan", Zone::Battlefield);
    let now = s.turn.turn_number;
    assert_eq!(played_in(&activate(s.clone(), yasmin), 2), [(0, Step::Main)]);
    let ending = activate(at(&s, now, Step::End), yasmin);
    assert_eq!(played_in(&ending, 2),
        [(0, Step::End), (1, Step::Upkeep), (1, Step::Main), (1, Step::End), (2, Step::Upkeep), (2, Step::Main)]);
    let theirs = activate(at(&s, now + 1, Step::End), yasmin);
    assert_eq!(played_in(&theirs, 3), [(0, Step::End), (1, Step::Upkeep), (1, Step::Main)]);
}

/// A card for each creature with power 4 or greater, itself among them, to
/// play until the end step.
#[test]
fn dragonhawk_exiles_cards_until_the_end_step() {
    let mut s = table(&["Forest", "Shock"]);
    add(&mut s, "Colossal Dreadmaw", Zone::Battlefield);
    let hawk = add(&mut s, "Dragonhawk, Fate's Tempest", Zone::Hand(0));
    let s = cast(s, hawk, None);
    assert_eq!((names(&s, Zone::Exile), offered(&s)), (vec!["Forest", "Shock"], vec!["Forest", "Shock"]));
    assert_eq!(played_in(&s, 2), [(0, Step::Main)]);
}

/// "Choose one of them": either of the two, and the other can't be played.
#[test]
fn only_the_chosen_card_is_played() {
    for (card, place) in [("Magmatic Channeler", 0), ("Jaya, Fiery Negotiator", 1)] {
        let mut s = table(&["Forest", "Shock"]);
        let source = add(&mut s, card, Zone::Battlefield);
        add(&mut s, "Runeclaw Bear", Zone::Hand(0));
        let a = activation(&s, source, place);
        let choices = each_choice(step(s, a), 2);
        assert_eq!(choices.iter().map(|(name, _)| *name).collect::<Vec<_>>(), ["Forest", "Shock"], "{card}");
        for (chosen, s) in choices {
            assert_eq!(names(&s, Zone::Exile), ["Forest", "Shock"], "{card}");
            assert_eq!(offered_over_four_turns(s), [vec![chosen], vec![], vec![], vec![]], "{card}");
        }
    }
}

/// One card for each damage, to the end of the next turn. With one card there
/// is nothing to choose.
#[test]
fn feldon_exiles_a_card_for_each_damage() {
    for damage in [1, 3] {
        let mut s = table(&["Forest", "Grizzly Bears", "Shock"]);
        let feldon = add(&mut s, "Feldon, Ronom Excavator", Zone::Battlefield);
        s.deal_damage(feldon, DamageTarget::Object(feldon), damage, false);
        let s = go_on(s, |s| !s.stack_is_empty());
        let choices = if damage == 1 { vec![("Forest", resolve(s, Action::PassPriority))] } else { each_choice(s, 3) };
        assert_eq!(choices.len(), damage as usize);
        for (chosen, s) in choices {
            assert_eq!(names(&s, Zone::Exile).len(), damage as usize);
            assert_eq!(offered_over_four_turns(s), [vec![chosen], vec![], vec![chosen], vec![]]);
        }
    }
}

/// In the second main phase, if an opponent lost life.
#[test]
fn fireglass_mentor_exiles_two_cards_and_one_is_played() {
    for lost in [0, 1] {
        let mut s = table(&["Forest", "Grizzly Bears"]);
        add(&mut s, "Fireglass Mentor", Zone::Battlefield);
        if lost > 0 { Effect::LoseLife { player: 1, amount: lost }.execute(&mut s); }
        if lost == 0 {
            assert!(names(&next_main(&s), Zone::Exile).is_empty());
            continue;
        }
        for (chosen, mut s) in each_choice(s, 2) {
            assert_eq!(s.turn.phase, Phase::PostCombatMain);
            fill(&mut s, 0);
            assert_eq!(offered(&s), [chosen]);
            assert_eq!(offered(&next_main(&next_main(&s))), [""; 0]);
        }
    }
}

/// "You may play one of those cards": either, and then not the other, whether
/// the one is a land or a spell. Another Witness's cards are another matter.
#[test]
fn unlucky_witness_lets_one_of_two_cards_be_played() {
    let mut s = table(&["Forest", "Grizzly Bears", "Island", "Shock"]);
    let witnesses = [(); 2].map(|_| add(&mut s, "Unlucky Witness", Zone::Battlefield));
    let mut dies = |s: GameState, i: usize| {
        let mut s = s;
        Effect::DestroyPermanent { target: witnesses[i] }.execute(&mut s);
        go_on(go_on(s, |s| !s.stack_is_empty()), |s| s.stack_is_empty())
    };
    let first = dies(s, 0);
    let both = ["Forest", "Grizzly Bears"];
    assert_eq!((names(&first, Zone::Exile), offered(&first)), (both.to_vec(), both.to_vec()));
    assert_eq!(played_in(&first, 2), [(0, Step::Main)]);
    for (name, a) in plays(&first) {
        let after = resolve(first.clone(), a);
        assert!(names(&after, Zone::Battlefield).contains(&name));
        assert_eq!((names(&after, Zone::Exile).len(), offered(&after)), (1, vec![]), "after {name}");
    }
    let second = dies(first, 1);
    assert_eq!(offered(&second), ["Forest", "Grizzly Bears", "Island", "Shock"]);
    for (played, left) in [("Grizzly Bears", ["Island", "Shock"]), ("Shock", both)] {
        let (_, a) = plays(&second).into_iter().find(|(name, _)| *name == played).unwrap();
        assert_eq!(offered(&resolve(second.clone(), a)), left, "after {played}");
    }
}

/// X is the life opponents lost this turn. One of the cards is exiled and may
/// be played; the others go to the bottom unplayed.
#[test]
fn florian_exiles_one_of_the_cards_he_looks_at() {
    let top = ["Forest", "Grizzly Bears", "Island", "Shock"];
    let mut s = table(&top);
    add(&mut s, "Florian, Voldaren Scion", Zone::Battlefield);
    let quiet = next_main(&s);
    assert!(names(&quiet, Zone::Exile).is_empty(), "nobody lost life");
    let library = s.player(0).library_top_to_bottom.clone();
    Effect::LoseLife { player: 1, amount: 3 }.execute(&mut s);
    let choices = each_choice(s, 3);
    assert_eq!(choices.iter().map(|(name, _)| *name).collect::<Vec<_>>(), top[..3]);
    for (chosen, mut s) in choices {
        assert_eq!((s.turn.phase, names(&s, Zone::Exile)), (Phase::PostCombatMain, vec![chosen]));
        let now = &s.player(0).library_top_to_bottom;
        assert_eq!((now[0], now.len()), (library[3], library.len() - 1), "the fourth card is on top");
        let mut bottom: Vec<_> = now[now.len() - 2..].iter()
            .map(|id| registry().interner().resolve(s.objects.get(*id).unwrap().characteristics.name).unwrap()).collect();
        bottom.sort_unstable();
        assert_eq!(bottom, top[..3].iter().copied().filter(|name| *name != chosen).collect::<Vec<_>>());
        fill(&mut s, 0);
        assert_eq!(offered(&s), [chosen]);
        assert_eq!(offered(&next_main(&next_main(&s))), [""; 0]);
    }
}

#[test]
fn haste_magic_exiles_a_card_until_the_next_end_step() {
    let mut s = table(&["Forest"]);
    let bear = add(&mut s, "Grizzly Bears", Zone::Battlefield);
    let spells = [add(&mut s, "Haste Magic", Zone::Hand(0)), add(&mut s, "Haste Magic", Zone::Hand(0))];
    let first = cast(s, spells[0], Some(bear));
    assert_eq!((first.computed_power(bear), first.has_keyword(bear, &KeywordAbility::Haste)), (Some(5), true));
    assert_eq!((names(&first, Zone::Exile), played_in(&first, 2)), (vec!["Forest"], vec![(0, Step::Main)]));
    // In the opponent's turn, it lasts through yours.
    let theirs = at(&first, first.turn.turn_number + 1, Step::Main);
    let second = cast(theirs, spells[1], Some(bear));
    assert_eq!(played_in(&second, 3), [(1, Step::Main)]);
}

/// The Adventure, and the counter for a spell of any color but green alone.
#[test]
fn questing_druid_seeks_two_cards_and_grows() {
    let mut s = table(&["Forest", "Grizzly Bears"]);
    let card = add(&mut s, "Questing Druid", Zone::Hand(0));
    let theirs = at(&s, s.turn.turn_number + 1, Step::Main);
    let seek = legal_actions(&theirs, registry()).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, cast_modifier: CastModifier::Adventure, .. } if *object_id == card)).unwrap();
    let mine = next_main(&resolve(theirs, seek));
    // The Druid itself is on an adventure for as long as it takes.
    assert_eq!(offered(&mine), ["Forest", "Grizzly Bears", "Questing Druid"]);
    assert_eq!(offered(&next_main(&next_main(&mine))), ["Questing Druid"]);

    let mut s = table(&[]);
    let druid = add(&mut s, "Questing Druid", Zone::Battlefield);
    let mut size = 1;
    for (spell, grows) in [("Llanowar Elves", 0), ("Shadow Urchin", 1), ("Memnite", 0), ("Qasali Pridemage", 1)] {
        fill(&mut s, 0);
        let spell_id = add(&mut s, spell, Zone::Hand(0));
        s = cast(s, spell_id, None);
        size += grows;
        assert_eq!(s.computed_power(druid), Some(size), "{spell}");
    }
}

/// Blight 1 as it attacks: any creature you control, chosen as the ability
/// resolves. Whichever dies with counters on it exiles as many cards.
#[test]
fn shadow_urchin_exiles_a_card_for_each_counter() {
    let top = ["Forest", "Grizzly Bears", "Island", "Shock"];
    let mut s = table(&top);
    let [urchin, small, plain] = ["Shadow Urchin", "Memnite", "Memnite"].map(|name| add(&mut s, name, Zone::Battlefield));
    let theirs = add(&mut s, "Memnite", Zone::Battlefield);
    let o = s.objects.get_mut(theirs).unwrap();
    (o.owner, o.controller) = (1, 1);
    for id in [small, theirs] { s.objects.get_mut(id).unwrap().add_counters(CounterKind::Charge, 2); }

    let alone = |a: &Action| matches!(a, Action::DeclareAttackers { attackers } if attackers.len() == 1 && attackers[0].attacker == urchin);
    let there = go_on(s.clone(), |s| legal_actions(s, registry()).iter().any(alone));
    let a = legal_actions(&there, registry()).into_iter().find(alone).unwrap();
    let there = go_on(step(there, a), |s| s.pending_choice.is_some());
    assert!(there.currently_resolving.is_some(), "chosen as it resolves, not as a target");
    let answers: Vec<_> = legal_actions(&there, registry()).into_iter().filter(|a| matches!(a, Action::SubmitResolutionChoice { .. })).collect();
    assert_eq!(answers.len(), 3, "yours only");
    let minus = |s: &GameState, id| s.objects.get(id).map_or(0, |o| o.count_counters(CounterKind::MinusOneMinusOne));
    for (a, (chosen, exiled)) in answers.into_iter().zip([(urchin, 0), (small, 3), (plain, 1)]) {
        let after = resolve(there.clone(), a);
        assert_eq!(minus(&after, urchin), u32::from(chosen == urchin));
        assert_eq!(names(&after, Zone::Exile), top[..exiled]);
        assert_eq!(names(&after, Zone::Battlefield).len(), if chosen == urchin { 4 } else { 3 });
        let mut after = go_on(after, |s| s.turn.phase == Phase::PostCombatMain);
        fill(&mut after, 0);
        assert_eq!(offered(&after), top[..exiled], "until the end step");
        assert_eq!(offered(&next_main(&next_main(&after))), [""; 0]);
    }

    // Destroyed: with counters, without, the opponent's, and itself.
    s.objects.get_mut(urchin).unwrap().add_counters(CounterKind::PlusOnePlusOne, 4);
    for (id, exiled) in [(small, 2), (plain, 0), (theirs, 0), (urchin, 4)] {
        let mut s = s.clone();
        Effect::DestroyPermanent { target: id }.execute(&mut s);
        let after = go_on(step(s, Action::PassPriority), |s| s.stack_is_empty());
        assert!(!after.objects.get(id).is_some_and(|o| o.zone.is_battlefield()));
        assert_eq!(names(&after, Zone::Exile), top[..exiled]);
    }
}
