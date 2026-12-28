// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Protection from a color, on the cards that print it or give it.
//!
//! The cards in `color_protection.tsv` left the protection out under a note
//! that the engine had no keyword for it. It has
//! `KeywordAbility::Protection(ProtectionQuality::Color(..))`. Each row names
//! the colors and where the protection comes from:
//!
//! - `printed`: the creature's own keyword line;
//! - `self`: an activated ability gives it to the creature until end of turn;
//! - `target`: an activated ability gives it to a target until end of turn;
//! - `token`: a token the card makes has it;
//! - `becomes`: a trigger turns the card into a creature that has it;
//! - `loses`: the card's ability takes it away from a target.
//!
//! For every row the test takes the creature that should have the protection
//! and asks the game three questions for each of the five colors: can a
//! creature of that color block it, can a spell of that color target it, and
//! does a source of that color deal damage to it. The answer must be no for
//! the colors of the row and yes for the others.
//!
//! Five more cards have no fixed color: two Auras give the color chosen as
//! they enter, and three read the colors of another object. They have a test
//! each after the table, as have the lines these cards print beside the
//! protection.
//!
//! Sixteen more give protection from a color chosen as their spell or
//! ability resolves. They are played through the game's own moves, so that
//! the question is asked, and asked of the right player.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{ActivationContext, CardRegistry, EntersWithSpec};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice, TargetRequirement, TargetSelection};
use arcana_core::triggers::PendingTrigger;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{Color, ColorSet, CounterKind, ManaColor, PlayerId};
use arcana_core::zones::Zone;

const LIST: &str = include_str!("color_protection.tsv");
const COLORS: [&str; 5] = ["white", "blue", "black", "red", "green"];

fn reg() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn color(word: &str) -> ColorSet {
    match word {
        "white" => ColorSet::white(),
        "blue" => ColorSet::blue(),
        "black" => ColorSet::black(),
        "red" => ColorSet::red(),
        "green" => ColorSet::green(),
        other => panic!("no such color: {other}"),
    }
}

fn put(s: &mut GameState, player: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let id = s.allocate_object_id();
    let card = reg().card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    s.objects.insert(instantiate_card_object(reg(), id, player, zone, card));
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    if zone == Zone::Battlefield { s.install_printed_statics(id); }
    id
}

/// Grizzly Bears of another color, in `zone`.
fn bears(s: &mut GameState, player: PlayerId, zone: Zone, word: &str) -> ObjectId {
    let id = put(s, player, zone, "Grizzly Bears");
    s.objects.get_mut(id).unwrap().characteristics.colors = color(word);
    id
}

/// The first main phase of player 0, who has Grizzly Bears.
fn board() -> (GameState, ObjectId) {
    let mut s = GameState::new(2, 1);
    s.turn.active_player = 0;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    let mine = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    (s, mine)
}

/// The colors that can't block `id`, can't target it and can't damage it.
/// The three must agree, or the answer says which did not.
fn kept_out(s: &mut GameState, id: ObjectId) -> Result<Vec<&'static str>, String> {
    let mut out = Vec::new();
    for word in COLORS {
        let blocker = bears(s, 1, Zone::Battlefield, word);
        // Flying and shadow would keep the Bears from blocking by themselves.
        for evasion in [KeywordAbility::Flying, KeywordAbility::Shadow] {
            if s.has_keyword(id, &evasion) {
                s.objects.get_mut(blocker).unwrap().characteristics.keywords.push(evasion);
            }
        }
        let spell = bears(s, 1, Zone::Stack, word);
        let blocked = s.blocker_eligible(blocker, id);
        let targeted = TargetRequirement::target_creature()
            .matches_choice(&TargetChoice::Object(id), s, spell, 1);
        let before = s.objects.get(id).unwrap().damage_marked;
        s.deal_damage(blocker, DamageTarget::Object(id), 1, false);
        let damaged = s.objects.get(id).unwrap().damage_marked == before + 1;
        s.objects.get_mut(id).unwrap().damage_marked = before;
        for extra in [blocker, spell] { s.objects.remove(extra); }
        match (blocked, targeted, damaged) {
            (false, false, false) => out.push(word),
            (true, true, true) => {}
            _ => return Err(format!(
                "{word}: blocked {blocked}, targeted {targeted}, damaged {damaged}")),
        }
    }
    Ok(out)
}

fn rows(how: &[&str]) -> Vec<(&'static str, &'static str, Vec<&'static str>)> {
    LIST.lines().map(|l| {
        let row: Vec<&str> = l.split('\t').collect();
        (row[0], row[1], row[2].split(',').collect::<Vec<_>>())
    }).filter(|r| how.contains(&r.1)).collect()
}

/// In the order of `COLORS`, as `kept_out` answers.
fn sorted(colors: &[&'static str]) -> Vec<&'static str> {
    COLORS.into_iter().filter(|c| colors.contains(c)).collect()
}

/// The effects of the activated ability of `source` that speaks of
/// protection, aimed at `target`.
fn protection_ability(s: &GameState, source: ObjectId, target: ObjectId) -> Vec<Effect> {
    let card = s.objects.get(source).unwrap().card_id;
    let def = reg().get(card).unwrap();
    let (i, ability) = def.activated_abilities.iter().enumerate()
        .find(|(_, a)| a.text.contains("protection from"))
        .unwrap_or_else(|| panic!("no protection ability on {card:?}"));
    let mut targets = TargetSelection::default();
    for clause in &ability.target_requirements {
        let object = TargetChoice::Object(target);
        let choice = if clause.matches_choice(&object, s, source, 0) { object } else { TargetChoice::Player(1) };
        targets.targets.push(choice);
        targets.clause_lengths.push(1);
    }
    let ctx = ActivationContext {
        source, controller: 0, ability_index: i, targets,
        x_value: None, card_id: card, sacrificed: Vec::new(), exiled: Vec::new(),
    };
    (ability.effect)(s, &ctx, reg())
}

#[test]
fn the_list_is_whole() {
    assert_eq!(LIST.lines().count(), 83);
    let count = |how: &str| rows(&[how]).len();
    assert_eq!(
        [count("printed"), count("self"), count("target"), count("token"), count("becomes"), count("loses")],
        [71, 3, 5, 2, 1, 1]);
    for (name, _, colors) in rows(&["printed", "self", "target", "token", "becomes", "loses"]) {
        assert!(colors.iter().all(|c| COLORS.contains(c)), "{name}: {colors:?}");
    }
}

#[test]
fn a_creature_that_prints_it_is_kept_from_that_color_and_no_other() {
    let mut wrong = Vec::new();
    for (name, _, colors) in rows(&["printed"]) {
        let (mut s, mine) = board();
        let card = put(&mut s, 0, Zone::Battlefield, name);
        match kept_out(&mut s, card) {
            Ok(got) if got == sorted(&colors) => {}
            other => wrong.push(format!("{name}: {other:?}, printed {colors:?}")),
        }
        // Nobody else has it.
        if kept_out(&mut s, mine) != Ok(Vec::new()) { wrong.push(format!("{name}: my Grizzly Bears too")); }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

#[test]
fn an_ability_gives_it_until_end_of_turn() {
    let mut wrong = Vec::new();
    for (name, how, colors) in rows(&["self", "target"]) {
        let (mut s, mine) = board();
        let card = put(&mut s, 0, Zone::Battlefield, name);
        // Goblin Wizard's target is a Goblin: itself. The others can aim at
        // my green Grizzly Bears.
        let aim = if how == "self" || name == "Goblin Wizard" { card } else { mine };
        let printed: Vec<&str> = rows(&["printed"]).into_iter()
            .filter(|r| r.0 == name && aim == card).flat_map(|r| r.2).collect();
        if kept_out(&mut s, aim) != Ok(sorted(&printed)) { wrong.push(format!("{name}: before the ability")); }
        for e in protection_ability(&s, card, aim) { e.execute(&mut s); }
        let mut both = printed.clone();
        both.extend(colors.iter().copied());
        match kept_out(&mut s, aim) {
            Ok(got) if got == sorted(&both) => {}
            other => wrong.push(format!("{name}: {other:?}, gives {colors:?}")),
        }
        if aim != mine && kept_out(&mut s, mine) != Ok(Vec::new()) { wrong.push(format!("{name}: my Grizzly Bears too")); }
        s.expire_end_of_turn_effects();
        if kept_out(&mut s, aim) != Ok(sorted(&printed)) { wrong.push(format!("{name}: after the turn")); }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

#[test]
fn a_token_made_with_it_has_it() {
    for (name, _, colors) in rows(&["token"]) {
        let (mut s, _) = board();
        let card = put(&mut s, 0, Zone::Battlefield, name);
        let id = s.objects.get(card).unwrap().card_id;
        let def = reg().get(id).unwrap();
        let mut targets = TargetSelection::default();
        targets.targets.push(TargetChoice::Player(1));
        targets.clause_lengths.push(1);
        let mut effects = Vec::new();
        for a in &def.triggered_abilities {
            let trigger = PendingTrigger {
                source: card, trigger_id: a.id, controller: 0,
                trigger_event: GameEvent::TurnBegins { player: 0, turn_number: 1 },
                targets: targets.clone(),
                effect_override: None, intervening_if: None, affected: None,
            };
            effects.extend((a.effect)(&s, &trigger, reg()));
        }
        for (i, a) in def.activated_abilities.iter().enumerate() {
            let ctx = ActivationContext {
                source: card, controller: 0, ability_index: i, targets: TargetSelection::default(),
                x_value: None, card_id: id, sacrificed: Vec::new(), exiled: Vec::new(),
            };
            effects.extend((a.effect)(&s, &ctx, reg()));
        }
        for e in effects.iter().filter(|e| matches!(e, Effect::CreateToken { .. })) { e.execute(&mut s); }
        let made: Vec<ObjectId> = s.objects.objects_in_zone(Zone::Battlefield)
            .filter(|o| o.is_token).map(|o| o.id).collect();
        let with: Vec<ObjectId> = made.iter().copied()
            .filter(|t| kept_out(&mut s, *t) == Ok(sorted(&colors))).collect();
        // Hunted Horror makes two Centaurs. Rasputin makes a Knight, and a
        // Goblin for each opponent that has no protection.
        let want = if name == "Hunted Horror" { 2 } else { 1 };
        assert_eq!(with.len(), want, "{name}: tokens with protection from {colors:?}, of {}", made.len());
        for t in made.iter().filter(|t| !with.contains(t)) {
            assert_eq!(kept_out(&mut s, *t), Ok(Vec::new()), "{name}: its other token");
        }
        assert_eq!(kept_out(&mut s, card), Ok(Vec::new()), "{name} itself");
    }
}

#[test]
fn opal_guardian_becomes_a_creature_with_it() {
    for (name, _, colors) in rows(&["becomes"]) {
        let (mut s, _) = board();
        let card = put(&mut s, 0, Zone::Battlefield, name);
        let id = s.objects.get(card).unwrap().card_id;
        let def = reg().get(id).unwrap();
        let a = &def.triggered_abilities[0];
        let trigger = PendingTrigger {
            source: card, trigger_id: a.id, controller: 0,
            trigger_event: GameEvent::TurnBegins { player: 0, turn_number: 1 },
            targets: TargetSelection::default(),
            effect_override: None, intervening_if: None, affected: None,
        };
        for e in (a.effect)(&s, &trigger, reg()) { e.execute(&mut s); }
        assert!(s.compute_characteristics(card).unwrap().types.is_creature(), "{name} is a creature");
        assert_eq!(kept_out(&mut s, card), Ok(sorted(&colors)), "{name}");
    }
}

#[test]
fn cephalid_snitch_takes_it_away_until_end_of_turn() {
    for (name, _, colors) in rows(&["loses"]) {
        let (mut s, _) = board();
        let card = put(&mut s, 0, Zone::Battlefield, name);
        // White Knight prints protection from black, Auriok Champion from
        // black and from red.
        for (victim, left) in [("White Knight", vec![]), ("Auriok Champion", vec!["red"])] {
            let victim = put(&mut s, 1, Zone::Battlefield, victim);
            let had = kept_out(&mut s, victim).unwrap();
            assert!(colors.iter().all(|c| had.contains(c)), "{had:?}");
            for e in protection_ability(&s, card, victim) { e.execute(&mut s); }
            assert_eq!(kept_out(&mut s, victim), Ok(left), "{name}: what is left");
            s.expire_end_of_turn_effects();
            assert_eq!(kept_out(&mut s, victim), Ok(had), "{name}: after the turn");
        }
    }
}

// ---------------------------------------------------------------------------
// What the same cards print beside it, written in the same change
// ---------------------------------------------------------------------------

#[test]
fn five_of_them_cant_be_countered() {
    for name in ["Akroma, Angel of Fury", "Great Sable Stag", "Mistcutter Hydra", "Scragnoth", "Shifting Ceratops"] {
        let (mut s, mine) = board();
        let spell = put(&mut s, 0, Zone::Stack, name);
        assert!(s.compute_characteristics(spell).unwrap().cant_be_countered, "{name}");
        assert!(!s.compute_characteristics(mine).unwrap().cant_be_countered);
    }
}

#[test]
fn the_counters_two_of_them_enter_with() {
    let enters = |name: &str| reg().get(reg().card_id_by_name(name).unwrap()).unwrap().enters_with.clone();
    assert!(matches!(enters("Phantom Centaur")[..],
        [EntersWithSpec::Counters { kind: CounterKind::PlusOnePlusOne, count: 3 }]));
    assert!(matches!(enters("Mistcutter Hydra")[..],
        [EntersWithSpec::CountersFromX { kind: CounterKind::PlusOnePlusOne }]));
}

#[test]
fn archon_of_absolution_taxes_attacks_on_its_controller() {
    let (mut s, _) = board();
    assert_eq!([s.attack_tax_total(0), s.attack_tax_total(1)], [0, 0]);
    let archon = put(&mut s, 0, Zone::Battlefield, "Archon of Absolution");
    assert_eq!([s.attack_tax_total(0), s.attack_tax_total(1)], [1, 0]);
    Effect::ChangeControl { target: archon, new_controller: 1 }.execute(&mut s);
    assert_eq!([s.attack_tax_total(0), s.attack_tax_total(1)], [0, 1]);
}

#[test]
fn master_of_waves_raises_elementals_you_control() {
    let (mut s, mine) = board();
    let master = put(&mut s, 0, Zone::Battlefield, "Master of Waves");
    let def = reg().get(s.objects.get(master).unwrap().card_id).unwrap();
    let a = &def.triggered_abilities[0];
    let trigger = PendingTrigger {
        source: master, trigger_id: a.id, controller: 0,
        trigger_event: GameEvent::TurnBegins { player: 0, turn_number: 1 },
        targets: TargetSelection::default(),
        effect_override: None, intervening_if: None, affected: None,
    };
    for e in (a.effect)(&s, &trigger, reg()) { e.execute(&mut s); }
    let tokens: Vec<ObjectId> = s.objects.objects_in_zone(Zone::Battlefield)
        .filter(|o| o.is_token).map(|o| o.id).collect();
    // Devotion to blue is one, for the Master's own {U}.
    assert_eq!(tokens.len(), 1);
    let size = |s: &GameState, id| (script::power_of(s, id), script::toughness_of(s, id));
    assert_eq!(size(&s, tokens[0]), (2, 1), "a 1/0 Elemental under the Master");
    assert_eq!([size(&s, master), size(&s, mine)], [(2, 1), (2, 2)], "nothing else is raised");
    // The other player's Elemental is not.
    Effect::ChangeControl { target: tokens[0], new_controller: 1 }.execute(&mut s);
    assert_eq!(size(&s, tokens[0]), (1, 0));
}

#[test]
fn two_of_them_change_while_attacking() {
    let (mut s, _) = board();
    for p in 0..2 {
        for _ in 0..3 {
            let id = put(&mut s, p, Zone::Library(p), "Forest");
            s.player_mut(p).library_top_to_bottom.push(id);
        }
    }
    let spirit = put(&mut s, 0, Zone::Battlefield, "Spirit of the Night");
    let berserker = put(&mut s, 0, Zone::Battlefield, "Unchained Berserker");
    let shape = |s: &GameState| (s.has_keyword(spirit, &KeywordAbility::FirstStrike), script::power_of(s, berserker));
    assert_eq!(shape(&s), (false, 1));
    let want: Vec<AttackerDeclaration> = [spirit, berserker].into_iter()
        .map(|attacker| AttackerDeclaration { attacker, defending: DefendingEntity::Player(1) }).collect();
    let mut attacked = false;
    for _ in 0..20 {
        let legal = legal_actions(&s, reg());
        let declare = legal.iter().find(|a| matches!(a, Action::DeclareAttackers { attackers }
            if attackers.len() == 2 && want.iter().all(|w| attackers.contains(w))));
        attacked = declare.is_some();
        let action = declare.or_else(|| legal.iter().find(|a| a.is_pass()))
            .unwrap_or_else(|| panic!("nothing to do in {:?}", s.turn.step)).clone();
        s = step(s, action, reg()).0;
        if attacked { break; }
    }
    assert!(attacked, "never got to attack");
    assert_eq!(shape(&s), (true, 3), "attacking");
}

#[test]
fn crusading_knight_counts_the_swamps_of_its_opponents() {
    let (mut s, mine) = board();
    let knight = put(&mut s, 0, Zone::Battlefield, "Crusading Knight");
    let size = |s: &GameState, id| (script::power_of(s, id), script::toughness_of(s, id));
    assert_eq!(size(&s, knight), (2, 2));
    put(&mut s, 0, Zone::Battlefield, "Swamp");
    assert_eq!(size(&s, knight), (2, 2), "my own Swamp is not counted");
    put(&mut s, 1, Zone::Battlefield, "Swamp");
    put(&mut s, 1, Zone::Battlefield, "Swamp");
    put(&mut s, 1, Zone::Battlefield, "Forest");
    assert_eq!([size(&s, knight), size(&s, mine)], [(4, 4), (2, 2)]);
}

// ---------------------------------------------------------------------------
// A color that is not printed: chosen as an Aura enters, or read from
// another object
// ---------------------------------------------------------------------------

/// Player 0 casts `aura` on their Grizzly Bears, paying `white` white mana,
/// and answers `word` when asked for a color. Returns the game, the Bears
/// and the Aura.
fn enchant_and_choose(aura: &str, white: usize, word: &'static str) -> (GameState, ObjectId, ObjectId) {
    let (mut s, mine) = board();
    for p in 0..2 {
        for _ in 0..3 {
            let id = put(&mut s, p, Zone::Library(p), "Forest");
            s.player_mut(p).library_top_to_bottom.push(id);
        }
    }
    let card = put(&mut s, 0, Zone::Hand(0), aura);
    for _ in 0..white {
        s.player_mut(0).mana_pool.add(ManaUnit::plain(ManaColor::White, NULL_OBJECT_ID));
    }
    let want = Color::all().into_iter().find(|c| color(word) == ColorSet::from(*c)).unwrap();
    let mut answered = false;
    for _ in 0..30 {
        if answered && s.stack_size() == 0 && s.pending_choice.is_none() { break; }
        let legal = legal_actions(&s, reg());
        let action = legal.iter().find(|a| matches!(a, Action::SubmitResolutionChoice {
                response: ChoiceResponse::ChooseColor { color }, .. } if *color == want))
            .inspect(|_| answered = true)
            .or_else(|| legal.iter().find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
                if *object_id == card && targets.targets == vec![TargetChoice::Object(mine)])))
            .or_else(|| legal.iter().find(|a| a.is_pass()))
            .unwrap_or_else(|| panic!("{aura}: nothing to do; legal {legal:?}"))
            .clone();
        s = step(s, action, reg()).0;
    }
    assert!(answered, "{aura}: never asked for a color");
    (s, mine, card)
}

#[test]
fn an_aura_gives_the_color_chosen_as_it_enters_and_stays_on() {
    for (aura, white) in [("Flickering Ward", 1), ("Pentarch Ward", 3)] {
        // White is the Aura's own color: "This effect doesn't remove this Aura."
        for word in ["white", "black"] {
            let hand = if aura == "Pentarch Ward" { 1 } else { 0 };
            let (mut s, mine, card) = enchant_and_choose(aura, white, word);
            assert_eq!(kept_out(&mut s, mine), Ok(vec![word]), "{aura}, {word}");
            // The permanent is a new object (CR 400.7), so look for it.
            let _ = card;
            let on: Vec<ObjectId> = s.objects.objects_in_zone(Zone::Battlefield)
                .filter(|o| o.attached_to == Some(mine)).map(|o| o.id).collect();
            assert_eq!(on.len(), 1, "{aura} stays on");
            let card = on[0];
            assert_eq!(script::hand_size(&s, 0), hand, "{aura}: cards drawn");
            // It leaves, and the protection with it.
            Effect::ReturnToHand { target: card }.execute(&mut s);
            assert_eq!(kept_out(&mut s, mine), Ok(Vec::new()), "{aura} gone");
        }
    }
}

#[test]
fn samite_elder_gives_the_colors_of_its_target_to_my_creatures() {
    let (mut s, mine) = board();
    let elder = put(&mut s, 0, Zone::Battlefield, "Samite Elder");
    let theirs = put(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
    let model = bears(&mut s, 0, Zone::Battlefield, "blue");
    s.objects.get_mut(model).unwrap().characteristics.colors = color("blue") | color("red");
    for e in protection_ability(&s, elder, model) { e.execute(&mut s); }
    for id in [elder, mine, model] {
        assert_eq!(kept_out(&mut s, id), Ok(vec!["blue", "red"]));
    }
    assert_eq!(kept_out(&mut s, theirs), Ok(Vec::new()), "not the other player's");
    s.expire_end_of_turn_effects();
    assert_eq!(kept_out(&mut s, mine), Ok(Vec::new()), "after the turn");
    // A colorless target gives nothing.
    s.objects.get_mut(model).unwrap().characteristics.colors = ColorSet::default();
    assert!(protection_ability(&s, elder, model).is_empty());
}

#[test]
fn eowyn_gives_my_legends_the_colors_of_the_creature_she_exiles() {
    let (mut s, mine) = board();
    let eowyn = put(&mut s, 0, Zone::Battlefield, "Éowyn, Fearless Knight");
    let tivadar = put(&mut s, 0, Zone::Battlefield, "Tivadar of Thorn");
    let victim = bears(&mut s, 1, Zone::Battlefield, "black");
    s.objects.get_mut(victim).unwrap().characteristics.colors = color("black") | color("green");
    let def = reg().get(s.objects.get(eowyn).unwrap().card_id).unwrap();
    let a = &def.triggered_abilities[0];
    let mut targets = TargetSelection::default();
    targets.targets.push(TargetChoice::Object(victim));
    targets.clause_lengths.push(1);
    let trigger = PendingTrigger {
        source: eowyn, trigger_id: a.id, controller: 0,
        trigger_event: GameEvent::TurnBegins { player: 0, turn_number: 1 },
        targets, effect_override: None, intervening_if: None, affected: None,
    };
    for e in (a.effect)(&s, &trigger, reg()) { e.execute(&mut s); }
    assert!(!s.objects.get(victim).is_some_and(|o| o.zone == Zone::Battlefield), "exiled");
    assert_eq!(kept_out(&mut s, eowyn), Ok(vec!["black", "green"]));
    // Tivadar prints protection from red.
    assert_eq!(kept_out(&mut s, tivadar), Ok(vec!["black", "red", "green"]));
    assert_eq!(kept_out(&mut s, mine), Ok(Vec::new()), "Grizzly Bears are no legend");
    s.expire_end_of_turn_effects();
    assert_eq!(kept_out(&mut s, eowyn), Ok(Vec::new()), "after the turn");
}

#[test]
fn opal_titan_takes_the_colors_of_the_spell_that_woke_it() {
    let (mut s, _) = board();
    let titan = put(&mut s, 0, Zone::Battlefield, "Opal Titan");
    let spell = bears(&mut s, 1, Zone::Stack, "blue");
    s.objects.get_mut(spell).unwrap().characteristics.colors = color("blue") | color("black");
    let def = reg().get(s.objects.get(titan).unwrap().card_id).unwrap();
    let a = &def.triggered_abilities[0];
    let trigger = PendingTrigger {
        source: titan, trigger_id: a.id, controller: 0,
        trigger_event: GameEvent::SpellCast {
            object_id: spell, card_id: s.objects.get(spell).unwrap().card_id, controller: 1,
            targets: TargetSelection::default(), mana_spent: 2,
        },
        targets: TargetSelection::default(),
        effect_override: None, intervening_if: None, affected: None,
    };
    for e in (a.effect)(&s, &trigger, reg()) { e.execute(&mut s); }
    assert!(s.compute_characteristics(titan).unwrap().types.is_creature());
    assert_eq!(kept_out(&mut s, titan), Ok(vec!["blue", "black"]));
}

// ---------------------------------------------------------------------------
// A color chosen as the spell or ability resolves
// ---------------------------------------------------------------------------

/// Who gets the protection, and so who is targeted: the card itself, the
/// Grizzly Bears of its controller, or those of the other player.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Gets { Itself, Mine, Theirs }

/// The sixteen cards, who gets the protection, and who is asked for the
/// color: player 0 controls the card, player 1 is the other. The two that
/// leave the choice to the target's controller are here twice.
const CHOSEN: [(&str, Gets, PlayerId); 18] = [
    ("Mother of Runes", Gets::Mine, 0),
    ("Benevolent Bodyguard", Gets::Mine, 0),
    ("Armored Guardian", Gets::Mine, 0),
    ("Moonlit Strider", Gets::Mine, 0),
    ("Alseid of Life's Bounty", Gets::Mine, 0),
    ("Feat of Resistance", Gets::Mine, 0),
    // "Target creature ... the color of your choice": the player who
    // activated it chooses, whoever controls the target.
    ("Stormscape Master", Gets::Theirs, 0),
    ("Thornscape Master", Gets::Theirs, 0),
    // "... the color of its controller's choice".
    ("Wishmonger", Gets::Theirs, 1),
    ("Wishmonger", Gets::Mine, 0),
    ("Pale Wayfarer", Gets::Theirs, 1),
    ("Pale Wayfarer", Gets::Mine, 0),
    ("Jareth, Leonine Titan", Gets::Itself, 0),
    ("Radiant, Serra Archangel", Gets::Itself, 0),
    ("Rappelling Scouts", Gets::Itself, 0),
    ("Resilient Wanderer", Gets::Itself, 0),
    ("Knight of Dawn", Gets::Itself, 0),
    ("Pristine Skywise", Gets::Itself, 0),
];

/// Player 0 uses `name` through the game's own moves and the player who is
/// asked answers `word`. Returns the game, the card, the two Grizzly Bears
/// (player 0's, then player 1's) and the player who was asked.
fn use_and_choose(name: &str, gets: Gets, word: &'static str) -> (GameState, ObjectId, [ObjectId; 2], PlayerId) {
    let (mut s, mine) = board();
    let theirs = put(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
    let spell = name == "Feat of Resistance";
    let card = put(&mut s, 0, if spell { Zone::Hand(0) } else { Zone::Battlefield }, name);
    for _ in 0..4 {
        s.player_mut(0).mana_pool.add(ManaUnit::plain(ManaColor::White, NULL_OBJECT_ID));
    }
    // What the costs and the trigger need.
    let mut bolt = None;
    match name {
        "Radiant, Serra Archangel" => {
            let flyer = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
            s.objects.get_mut(flyer).unwrap().characteristics.keywords.push(KeywordAbility::Flying);
        }
        "Resilient Wanderer" => { put(&mut s, 0, Zone::Hand(0), "Forest"); }
        "Pristine Skywise" => {
            bolt = Some(put(&mut s, 0, Zone::Hand(0), "Lightning Bolt"));
            s.player_mut(0).mana_pool.add(ManaUnit::plain(ManaColor::Red, NULL_OBJECT_ID));
            s.objects.get_mut(card).unwrap().status.tapped = true;
        }
        _ => {}
    }
    let target = match gets { Gets::Itself => None, Gets::Mine => Some(mine), Gets::Theirs => Some(theirs) };
    let aimed = |t: &TargetSelection| t.targets == target.map(TargetChoice::Object).into_iter().collect::<Vec<_>>();
    let ability = reg().get(s.objects.get(card).unwrap().card_id).unwrap()
        .activated_abilities.iter().position(|a| a.text.contains("protection from the color"));
    let want = Color::all().into_iter().find(|c| color(word) == ColorSet::from(*c)).unwrap();
    let (mut begun, mut asked) = (false, None);
    for _ in 0..30 {
        if asked.is_some() && s.stack_size() == 0 && s.pending_choice.is_none() { break; }
        if let Some(choice) = &s.pending_choice {
            assert!(begun, "{name}: asked before anything was done");
            asked = Some(choice.choosing_player);
        }
        let legal = legal_actions(&s, reg());
        let first = if begun { None } else {
            legal.iter().find(|a| match a {
                Action::ActivateAbility { source, ability_index, targets, .. } =>
                    *source == card && Some(*ability_index) == ability && aimed(targets),
                Action::CastSpell { object_id, targets, .. } if spell => *object_id == card && aimed(targets),
                Action::CastSpell { object_id, targets, .. } =>
                    Some(*object_id) == bolt
                        && targets.targets == vec![TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(1))],
                _ => false,
            })
        };
        let action = match first {
            Some(a) => { begun = true; a.clone() }
            None => legal.iter().find(|a| matches!(a, Action::SubmitResolutionChoice {
                    response: ChoiceResponse::ChooseColor { color }, .. } if *color == want))
                .or_else(|| legal.iter().find(|a| a.is_pass()))
                .unwrap_or_else(|| panic!("{name}: nothing to do; legal {legal:?}"))
                .clone(),
        };
        assert!(begun, "{name}: the game does not offer it; legal {legal:?}");
        s = step(s, action, reg()).0;
    }
    let asked = asked.unwrap_or_else(|| panic!("{name}: nobody was asked for a color"));
    (s, card, [mine, theirs], asked)
}

#[test]
fn a_color_chosen_as_it_resolves_protects_until_end_of_turn() {
    for (i, (name, gets, chooser)) in CHOSEN.into_iter().enumerate() {
        let word = COLORS[i % 5];
        let (mut s, card, [mine, theirs], asked) = use_and_choose(name, gets, word);
        assert_eq!(asked, chooser, "{name}: who chooses the color");
        let (has, other) = match gets {
            Gets::Itself => (card, mine),
            Gets::Mine => (mine, theirs),
            Gets::Theirs => (theirs, mine),
        };
        assert_eq!(kept_out(&mut s, has), Ok(vec![word]), "{name}, {gets:?}");
        assert_eq!(kept_out(&mut s, other), Ok(Vec::new()), "{name}: nobody else");
        s.expire_end_of_turn_effects();
        assert_eq!(kept_out(&mut s, has), Ok(Vec::new()), "{name}: after the turn");
    }
}

#[test]
fn the_cards_that_choose_a_color_keep_their_other_text() {
    // Feat of Resistance puts its counter on.
    let (s, _, [mine, _], _) = use_and_choose("Feat of Resistance", Gets::Mine, "red");
    assert_eq!(s.objects.get(mine).unwrap().counters.get(&CounterKind::PlusOnePlusOne).copied(), Some(1));
    // Pristine Skywise untaps, and the spell that set it off still resolves.
    let (s, skywise, _, _) = use_and_choose("Pristine Skywise", Gets::Itself, "red");
    assert!(!s.objects.get(skywise).unwrap().status.tapped);
    assert_eq!(s.player(1).life, 17);
    // The three that are sacrificed for it are gone, and Radiant tapped
    // another flyer, not herself.
    for name in ["Benevolent Bodyguard", "Moonlit Strider", "Alseid of Life's Bounty"] {
        let (s, card, _, _) = use_and_choose(name, Gets::Mine, "blue");
        assert!(!s.objects.get(card).is_some_and(|o| o.zone == Zone::Battlefield), "{name}");
    }
    let (s, radiant, _, _) = use_and_choose("Radiant, Serra Archangel", Gets::Itself, "blue");
    assert!(!s.objects.get(radiant).unwrap().status.tapped);
    let tapped = s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.status.tapped).count();
    assert_eq!(tapped, 1, "one creature tapped for Radiant");
}
