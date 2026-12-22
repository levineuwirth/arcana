// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Three engine repairs from the 2026-12-22 code audit, each a place where
//! one path had drifted from the path beside it.
//!
//! * A modal card cast from exile, by an impulse permission or for its
//!   madness cost (A1.5df), names its mode like any other cast.
//! * The cleanup-step discard is the discard every other path makes, so a
//!   card with madness is exiled there too.
//! * A caller of `create_token` finishes every token a multiplier adds, not
//!   only the first.
use arcana_core::actions::{Action, CastModifier, ChoiceAction};
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::{CommodityToken, Effect, KeywordAbility as K, TokenDefinition};
use arcana_core::engine::step;
use arcana_core::events::MoveCause;
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{
    ColorSet, CounterKind, ManaColor, PlayerId, PtValue, SubtypeSet, SupertypeSet, TypeLine,
};
use arcana_core::zones::Zone;

const BEARS: &str = "Grizzly Bears";
const SLAGSTORM: &str = "Slagstorm";

fn registry() -> CardRegistry {
    let mut r = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut r);
    r
}

/// `you` to act at the start of `phase`, with ten Mountains in each library.
fn table(r: &CardRegistry, you: PlayerId, phase: Phase, step: Step) -> GameState {
    let mut s = GameState::new(2, 20261222);
    s.turn.active_player = you;
    s.turn.turn_number = 2;
    s.turn.phase = phase;
    s.turn.step = step;
    s.priority.give_to(you);
    for p in [0, 1] {
        for _ in 0..10 { add(&mut s, r, p, "Mountain", Zone::Library(p)); }
    }
    s
}

fn add(s: &mut GameState, r: &CardRegistry, p: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card = r.card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, p, zone, card,
        r.get(card).unwrap().initial_characteristics().clone()));
    if let Zone::Library(owner) = zone {
        s.player_mut(owner).library_top_to_bottom.insert(0, id);
    }
    id
}

fn act(s: GameState, r: &CardRegistry, pick: impl Fn(&Action) -> bool) -> GameState {
    let legal = legal_actions(&s, r);
    let chosen = legal.iter().find(|a| pick(a))
        .unwrap_or_else(|| panic!("no such action at {:?}: {legal:?}", s.turn.step)).clone();
    step(s, chosen, r).0
}

fn pass(s: GameState, r: &CardRegistry) -> GameState { act(s, r, Action::is_pass) }

fn in_zone(s: &GameState, zone: Zone) -> Vec<&GameObject> {
    s.objects.iter().filter(|o| o.zone == zone).collect()
}

fn tokens(s: &GameState) -> Vec<&GameObject> {
    let mut t: Vec<&GameObject> = in_zone(s, Zone::Battlefield).into_iter().filter(|o| o.is_token).collect();
    t.sort_by_key(|o| o.id);
    t
}

/// The casts of `card` on offer, one entry per distinct mode choice.
fn casts_by_mode(s: &GameState, r: &CardRegistry, card: ObjectId, how: CastModifier) -> Vec<Action> {
    let mut seen = Vec::new();
    legal_actions(s, r).into_iter().filter(|a| match a {
        Action::CastSpell { object_id, modes, cast_modifier, .. }
            if *object_id == card && *cast_modifier == how =>
        {
            let key = format!("{modes:?}");
            if seen.contains(&key) { false } else { seen.push(key); true }
        }
        _ => false,
    }).collect()
}

/// Every offered cast names one mode, and taking it puts the spell on the
/// stack out of exile.
fn each_mode_casts(s: &GameState, r: &CardRegistry, card: ObjectId, how: CastModifier) {
    let casts = casts_by_mode(s, r, card, how);
    assert_eq!(casts.len(), 2, "Slagstorm's two modes are each offered: {casts:?}");
    for cast in casts {
        let Action::CastSpell { modes, .. } = &cast else { unreachable!() };
        assert_eq!(modes.len(), 1, "an offered cast of a modal spell names its mode");
        let after = step(s.clone(), cast.clone(), r).0;
        assert!(!after.stack_is_empty(), "the offered cast put the spell on the stack: {cast:?}");
        assert!(in_zone(&after, Zone::Exile).is_empty(), "the card left exile");
    }
}

/// A modal card exiled with permission to play it is cast like any other:
/// its controller chooses a mode (CR 601.2b). The impulse route offered
/// the cast with no mode, which the cast handler refuses without a word,
/// so the same dead action was offered again.
#[test]
fn a_modal_card_is_cast_from_impulse_exile() {
    let r = registry();
    let mut s = table(&r, 0, Phase::PreCombatMain, Step::Main);
    let slag = add(&mut s, &r, 0, SLAGSTORM, Zone::Exile);
    s.objects.get_mut(slag).unwrap().impulse_play_pending = true;
    s.player_mut(0).mana_pool.add_mana(ManaColor::Red, 3, 0);
    each_mode_casts(&s, &r, slag, CastModifier::ImpulsePlay);
}

/// The same for a modal card cast for its madness cost (A1.5df). No card
/// in the catalog has both today, so the keyword is put on the object.
#[test]
fn a_modal_card_is_cast_for_its_madness_cost() {
    let r = registry();
    let mut s = table(&r, 0, Phase::PreCombatMain, Step::Main);
    let slag = add(&mut s, &r, 0, SLAGSTORM, Zone::Exile);
    {
        let o = s.objects.get_mut(slag).unwrap();
        o.madness_pending = true;
        o.characteristics.keywords.push(K::Madness(ManaCost::parse("{1}{R}").expect("valid cost")));
    }
    s.player_mut(0).mana_pool.add_mana(ManaColor::Red, 2, 0);
    each_mode_casts(&s, &r, slag, CastModifier::Madness);
}

/// A card with madness that is discarded goes to exile instead of the
/// graveyard (CR 702.35a), whatever discards it; the engine's model is
/// `GameState::discard_object`, which always elects the exile. The
/// cleanup-step discard (CR 514.1) moved the card itself.
#[test]
fn a_madness_card_discarded_at_cleanup_is_exiled_like_any_other_discard() {
    let r = registry();
    let mut s = table(&r, 0, Phase::Ending, Step::End);
    for _ in 0..7 { add(&mut s, &r, 0, "Mountain", Zone::Hand(0)); }
    let mad = add(&mut s, &r, 0, BEARS, Zone::Hand(0));
    s.objects.get_mut(mad).unwrap().characteristics.keywords
        .push(K::Madness(ManaCost::parse("{1}{R}").expect("valid cost")));

    // Control: the discard every effect uses exiles this card.
    let mut control = s.clone();
    control.discard_object(0, mad, MoveCause::Cost);
    assert_eq!(in_zone(&control, Zone::Graveyard(0)).len(), 0, "control: not in the graveyard");
    assert!(in_zone(&control, Zone::Exile).iter().any(|o| o.madness_pending), "control: exiled, madness pending");

    let s = pass(pass(s, &r), &r); // through the end step
    assert_eq!(s.turn.step, Step::Cleanup);
    let s = act(s, &r, |a| matches!(a, Action::MakeChoice(ChoiceAction::ChooseObject(id)) if *id == mad));
    assert_eq!(in_zone(&s, Zone::Hand(0)).len(), 7, "one card was discarded");
    assert_eq!(in_zone(&s, Zone::Graveyard(0)).len(), 0, "the madness card is not in the graveyard");
    assert!(in_zone(&s, Zone::Exile).iter().any(|o| o.madness_pending),
        "the madness card is in exile, castable for its madness cost");
}

/// A card without madness still goes to the graveyard at cleanup.
#[test]
fn an_ordinary_card_discarded_at_cleanup_goes_to_the_graveyard() {
    let r = registry();
    let mut s = table(&r, 0, Phase::Ending, Step::End);
    for _ in 0..7 { add(&mut s, &r, 0, "Mountain", Zone::Hand(0)); }
    let bears = add(&mut s, &r, 0, BEARS, Zone::Hand(0));
    let s = pass(pass(s, &r), &r);
    assert_eq!(s.turn.step, Step::Cleanup);
    let s = act(s, &r, |a| matches!(a, Action::MakeChoice(ChoiceAction::ChooseObject(id)) if *id == bears));
    assert_eq!(in_zone(&s, Zone::Graveyard(0)).len(), 1);
    assert!(in_zone(&s, Zone::Exile).is_empty());
}

/// Seat 0 at `phase` with Parallel Lives in force: an effect that would
/// create a token under their control creates two (CR 614.1).
fn doubled(r: &CardRegistry, phase: Phase) -> GameState {
    let mut s = table(r, 0, phase, Step::Main);
    // Parallel Lives installs its doubling when its enters trigger resolves.
    let lives = add(&mut s, r, 0, "Parallel Lives", Zone::Hand(0));
    s.move_object_to_zone(lives, Zone::Battlefield, MoveCause::SpellResolution).expect("entered");
    let mut s = pass(s, r);
    for _ in 0..4 {
        if s.stack_is_empty() { break; }
        s = pass(s, r);
    }
    assert!(s.stack_is_empty());
    assert_eq!(s.priority_player(), 0);
    s
}

fn spirit(r: &CardRegistry) -> TokenDefinition {
    TokenDefinition {
        name: r.interner().lookup("Spirit").expect("interned"),
        colors: ColorSet::white(),
        types: TypeLine::CREATURE.into(),
        subtypes: SubtypeSet::default(),
        power: Some(PtValue::Fixed(1)),
        toughness: Some(PtValue::Fixed(1)),
        keywords: vec![],
        abilities: vec![],
    }
}

/// Both Treasures a doubler makes are Treasures: each has the mana ability
/// and the marker its name is read from.
#[test]
fn every_treasure_a_doubler_makes_is_a_treasure() {
    let r = registry();
    let mut s = doubled(&r, Phase::PreCombatMain);
    Effect::CreateCommodityToken { controller: 0, kind: CommodityToken::Treasure, count: 1 }.execute(&mut s);
    let made = tokens(&s);
    assert_eq!(made.len(), 2, "the doubler made a second Treasure");
    for t in made {
        assert!(!t.intrinsic_activated_abilities.is_empty(),
            "token {} has the Treasure's mana ability", t.id);
        assert!(t.commodity.is_some(), "token {} is named as a Treasure", t.id);
    }
}

/// Seat 0 under Parallel Lives with a Grizzly Bears declared as an
/// attacker; the Bears' id comes back with the state.
fn doubled_in_combat(r: &CardRegistry) -> (GameState, ObjectId) {
    let mut s = doubled(r, Phase::PreCombatMain);
    let bears = add(&mut s, r, 0, BEARS, Zone::Hand(0));
    let bears = s.move_object_to_zone(bears, Zone::Battlefield, MoveCause::SpellResolution).expect("entered");
    s.objects.get_mut(bears).unwrap().status.summoning_sick = false;
    s.trigger_event_cursor = s.event_log.len();
    let want = vec![AttackerDeclaration { attacker: bears, defending: DefendingEntity::Player(1) }];
    let s = pass(pass(s, r), r); // to the beginning of combat
    let s = pass(pass(s, r), r); // to the attack declaration
    let s = act(s, r, |a| matches!(a, Action::DeclareAttackers { attackers } if *attackers == want));
    (s, bears)
}

fn assert_each_tapped_and_attacking(s: &GameState, made: &[ObjectId]) {
    let combat = s.combat.as_ref().expect("in combat");
    for id in made {
        assert!(s.objects.get(*id).unwrap().is_tapped(), "token {id} is tapped");
        assert!(combat.attackers.iter().any(|a| a.object_id == *id && a.defending_player == 1),
            "token {id} is attacking");
    }
}

/// Both tokens of a "create a token that's tapped and attacking" effect
/// are tapped and attacking.
#[test]
fn every_token_a_doubler_makes_enters_tapped_and_attacking() {
    let r = registry();
    let (mut s, _) = doubled_in_combat(&r);
    Effect::CreateTokenTappedAttacking { controller: 0, token: spirit(&r) }.execute(&mut s);
    let made: Vec<ObjectId> = tokens(&s).iter().map(|t| t.id).collect();
    assert_eq!(made.len(), 2);
    assert_each_tapped_and_attacking(&s, &made);
}

/// Both tokens of the same effect with "exile it at end of combat" attack,
/// and both are exiled when the combat ends.
#[test]
fn every_token_a_doubler_makes_is_exiled_at_end_of_combat() {
    let r = registry();
    let (mut s, bears) = doubled_in_combat(&r);
    Effect::CreateTokenTappedAttackingExileEoc {
        source: bears, controller: 0, token: spirit(&r), supertypes: SupertypeSet(0),
    }.execute(&mut s);
    let made: Vec<ObjectId> = tokens(&s).iter().map(|t| t.id).collect();
    assert_eq!(made.len(), 2);
    assert_each_tapped_and_attacking(&s, &made);
    for _ in 0..24 {
        if s.turn.phase == Phase::PostCombatMain { break; }
        // The defender declares no blocks; everything else is a pass.
        s = act(s, &r, |a| a.is_pass()
            || matches!(a, Action::DeclareBlockers { blockers } if blockers.is_empty()));
    }
    assert_eq!(s.turn.phase, Phase::PostCombatMain, "the combat is over, at {:?}", s.turn.step);
    assert_eq!(s.turn.turn_number, 2);
    assert!(tokens(&s).is_empty(), "both tokens were exiled at end of combat");
}

/// Both tokens of a "sacrifice it at the beginning of the next end step"
/// effect are sacrificed then.
#[test]
fn every_token_a_doubler_makes_is_sacrificed_at_the_end_step() {
    let r = registry();
    let mut s = doubled(&r, Phase::PostCombatMain);
    Effect::CreateTokenSacEot { controller: 0, token: spirit(&r) }.execute(&mut s);
    assert_eq!(tokens(&s).len(), 2);
    for _ in 0..12 {
        if tokens(&s).is_empty() || s.turn.turn_number != 2 { break; }
        s = pass(s, &r);
    }
    assert_eq!(s.turn.turn_number, 2, "still the turn the tokens were made in, at {:?}", s.turn.step);
    assert!(tokens(&s).is_empty(), "both tokens were sacrificed at the end step");
}

/// Both Incubator tokens of "incubate 2" have their two counters.
#[test]
fn every_incubator_a_doubler_makes_has_its_counters() {
    let r = registry();
    let mut s = doubled(&r, Phase::PreCombatMain);
    Effect::Incubate { controller: 0, n: 2 }.execute(&mut s);
    let made = tokens(&s);
    assert_eq!(made.len(), 2);
    for t in made {
        assert_eq!(t.count_counters(CounterKind::PlusOnePlusOne), 2, "token {} has its counters", t.id);
    }
}

/// Amass puts its counters on one Army, so of two Army tokens made under a
/// doubler one is grown and the other is not. This one held before the
/// repair and is here so the repair cannot change it.
#[test]
fn amass_under_a_doubler_still_grows_one_army() {
    let r = registry();
    let mut s = doubled(&r, Phase::PreCombatMain);
    Effect::Amass {
        controller: 0,
        count: 2,
        army_subtype: r.interner().lookup("Army").expect("interned"),
        race_subtype: r.interner().lookup("Zombie").expect("interned"),
    }.execute(&mut s);
    let mut counters: Vec<u32> = tokens(&s).iter()
        .map(|t| t.count_counters(CounterKind::PlusOnePlusOne)).collect();
    counters.sort();
    assert_eq!(counters, vec![0, 2]);
}
