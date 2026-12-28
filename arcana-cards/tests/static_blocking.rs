// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! "This creature can't block" and "can't be blocked" as printed statics
//! (A1.5mq).
//!
//! The cards in `static_blocking.tsv` print one of the two sentences with no
//! condition and no duration, and left it out under a note that the engine
//! had no static for it. It has: a printed static (`with_static`), installed
//! as the permanent enters by any route, and lost with the permanent's
//! abilities. Each row says which restriction (`cb` can't block, `cbb` can't
//! be blocked, `cb+cbb` both, `cab` can't attack or block, `ca` can't attack)
//! and where it is printed:
//!
//! - `self`: on the creature;
//! - `back`, `front`: on one face of a two-faced card, `faces` on both;
//! - `modal front`: on the front face of a modal double-faced card, which is
//!   cast as one face or the other;
//! - `attached`: on the creature an Aura or Equipment is attached to. The
//!   fourth column is what the same sentence also gives that creature: a
//!   change to power and toughness, `shroud`, the `planeswalker` type,
//!   `Spirit` as its only creature type, or `Turtle 0/1` for that as its
//!   only creature type with those as its power and toughness;
//! - `token`: on a token the card makes, named in the fourth column.
//!
//! Half of the rows are cards that installed the restriction from an enters
//! trigger (part B of the sweep). The table puts each card on the battlefield
//! with its printed statics and no trigger, so those rows fail on the old
//! files.
//!
//! The table test reads from the game who can't be blocked, can't block and
//! can't attack. It must be what the row says and nothing more. The tests
//! after it are the cards that restrict a group, and some cards played
//! through a combat.

use std::sync::OnceLock;

use arcana_core::actions::{Action, CastModifier};
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::{ManaCost, ManaCostComponent as Pip, ManaUnit};
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{ActivationContext, CardRegistry};
use arcana_core::script;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetCount, TargetFilter, TargetRequirement, TargetSelection};
use arcana_core::triggers::PendingTrigger;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{Color, CounterKind, ManaColor, PlayerId, SubtypeSet, TypeLine};
use arcana_core::zones::Zone;

const LIST: &str = include_str!("static_blocking.tsv");

/// (can't be blocked, can't block, can't attack)
type Held = (bool, bool, bool);
const FREE: Held = (false, false, false);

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

/// `name` on the battlefield with its printed statics, as the engine installs
/// them on every way in.
fn enter(s: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let id = put(s, player, Zone::Battlefield, name);
    s.install_printed_statics(id);
    id
}

/// The main phase of `me`, who has Grizzly Bears, as the other player has.
/// Each has three cards to draw.
fn board(me: PlayerId) -> (GameState, ObjectId, ObjectId) {
    let mut s = GameState::new(2, 1);
    s.turn.active_player = me;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(me);
    for p in 0..2 {
        for _ in 0..3 { put(&mut s, p, Zone::Library(p), "Forest"); }
    }
    let mine = put(&mut s, me, Zone::Battlefield, "Grizzly Bears");
    let theirs = put(&mut s, 1 - me, Zone::Battlefield, "Grizzly Bears");
    (s, mine, theirs)
}

fn held(s: &GameState, id: ObjectId) -> Held {
    (s.cant_be_blocked(id), s.cant_block(id), s.cant_attack(id))
}

fn printed(kind: &str) -> Held {
    match kind {
        "cb" => (false, true, false),
        "cbb" => (true, false, false),
        "cb+cbb" => (true, true, false),
        "cab" => (false, true, true),
        "ca" => (false, false, true),
        other => panic!("no such restriction: {other}"),
    }
}

fn lose_abilities(s: &mut GameState, id: ObjectId) {
    Effect::InstallContinuousEffect {
        effect: ContinuousEffect::lose_all_abilities(id, id, Duration::EndOfTurn),
    }.execute(s);
}

fn sym(word: &str) -> arcana_core::types::SmallString {
    reg().interner().lookup(word).unwrap_or_else(|| panic!("no card names {word}"))
}

fn add_subtype(s: &mut GameState, id: ObjectId, word: &str) {
    let mut set = SubtypeSet::default();
    set.0.insert(sym(word));
    Effect::InstallContinuousEffect {
        effect: ContinuousEffect::add_subtypes(id, id, set, Duration::Permanent),
    }.execute(s);
}

// ---------------------------------------------------------------------------
// The table
// ---------------------------------------------------------------------------

fn rows(on: &[&str]) -> Vec<(&'static str, &'static str, &'static str, Option<&'static str>)> {
    LIST.lines().map(|l| {
        let row: Vec<&str> = l.split('\t').collect();
        (row[0], row[1], row[2], row.get(3).copied())
    }).filter(|r| on.contains(&r.2)).collect()
}

#[test]
fn the_list_is_whole() {
    assert_eq!(LIST.lines().count(), 231);
    let count = |on: &str| rows(&[on]).len();
    assert_eq!([count("self"), count("token"), count("attached"), count("back"), count("front"), count("faces"),
        count("modal front")], [118, 32, 73, 4, 1, 2, 1]);
}

#[test]
fn a_creature_that_prints_it_is_held_and_nothing_else_is() {
    let mut wrong = Vec::new();
    for (name, kind, _, _) in rows(&["self"]) {
        for me in 0..2 {
            let (mut s, mine, theirs) = board(me);
            let card = enter(&mut s, me, name);
            let got = [card, mine, theirs].map(|id| held(&s, id));
            if got != [printed(kind), FREE, FREE] {
                wrong.push(format!("{name}, seat {me}: itself, mine, theirs {got:?}"));
            }
            // The other player takes it: the sentence is about the creature.
            Effect::ChangeControl { target: card, new_controller: 1 - me }.execute(&mut s);
            if held(&s, card) != printed(kind) { wrong.push(format!("{name}, seat {me}: under the other player")); }
            // It loses its abilities, and this one with them (CR 613.1f).
            lose_abilities(&mut s, card);
            if held(&s, card) != FREE { wrong.push(format!("{name}, seat {me}: with no abilities {:?}", held(&s, card))); }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

#[test]
fn a_face_that_prints_it_is_held_while_it_shows() {
    let mut wrong = Vec::new();
    for (name, kind, on, _) in rows(&["back", "front", "faces"]) {
        let (mut s, mine, theirs) = board(0);
        let card = enter(&mut s, 0, name);
        let front = held(&s, card);
        Effect::Transform { target: card }.execute(&mut s);
        assert_eq!(s.objects.get(card).unwrap().visible_face, 1, "{name} turned over");
        let back = held(&s, card);
        Effect::Transform { target: card }.execute(&mut s);
        let again = held(&s, card);
        let p = printed(kind);
        let want = match on {
            "back" => [FREE, p, FREE],
            "front" => [p, FREE, p],
            _ => [p, p, p],
        };
        if [front, back, again] != want {
            wrong.push(format!("{name}: front, back, front again {:?}, printed {want:?}", [front, back, again]));
        }
        if [mine, theirs].map(|id| held(&s, id)) != [FREE, FREE] { wrong.push(format!("{name}: somebody else")); }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// A card that enters the battlefield with its back face up has the back
/// face's static from the start.
#[test]
fn a_card_that_enters_transformed_has_the_back_face_static() {
    let (mut s, _, _) = board(0);
    let cathar = put(&mut s, 0, Zone::Battlefield, "Loyal Cathar");
    s = cast(s, 0, "Murder", "{1}{B}{B}", &[TargetChoice::Object(cathar)]);
    let back = sym("Unhallowed Cathar");
    let returned: Vec<ObjectId> = s.objects.objects_in_zone(Zone::Battlefield)
        .filter(|o| o.characteristics.name == back).map(|o| o.id).collect();
    assert_eq!(returned.len(), 1, "it died and came back transformed");
    assert_eq!(held(&s, returned[0]), printed("cb"));
}

#[test]
fn an_attached_static_follows_what_it_is_attached_to() {
    let mut wrong = Vec::new();
    for (name, kind, _, also) in rows(&["attached"]) {
        let (mut s, mine, theirs) = board(0);
        let card = enter(&mut s, 0, name);
        let alone = [mine, theirs].map(|id| held(&s, id));
        // Convulsing Licid and Gnarled Scarhide become Auras by abilities the
        // engine does not have: put them on a creature by hand.
        let attach = |s: &mut GameState, to: ObjectId| {
            Effect::Attach { equipment_or_aura: card, target: to }.execute(s);
            if s.objects.get(card).unwrap().attached_to != Some(to) {
                s.objects.get_mut(card).unwrap().attached_to = Some(to);
            }
        };
        attach(&mut s, theirs);
        let on_theirs = [mine, theirs].map(|id| held(&s, id));
        attach(&mut s, mine);
        let on_mine = [mine, theirs].map(|id| held(&s, id));
        let p = printed(kind);
        let got = [alone, on_theirs, on_mine];
        if got != [[FREE, FREE], [FREE, p], [p, FREE]] {
            wrong.push(format!("{name}: mine and theirs, unattached, on theirs, on mine {got:?}"));
        }
        // What the same sentence also gives the creature it is on, and no other.
        let Some(also) = also else { continue; };
        let has = |s: &GameState, id: ObjectId| {
            let c = s.compute_characteristics(id).expect("on the battlefield");
            match also {
                "shroud" => c.keywords.contains(&KeywordAbility::Shroud),
                "planeswalker" => c.types.0 & TypeLine::PLANESWALKER != 0,
                "Spirit" => c.subtypes.0.iter().copied().collect::<Vec<_>>() == vec![sym("Spirit")],
                "Turtle 0/1" => c.subtypes.0.iter().copied().collect::<Vec<_>>() == vec![sym("Turtle")]
                    && (script::power_of(s, id), script::toughness_of(s, id)) == (0, 1),
                pt => {
                    let (p, t) = pt.split_once('/').unwrap_or_else(|| panic!("{name}: {pt}"));
                    let (p, t): (i32, i32) = (p.parse().expect("power"), t.parse().expect("toughness"));
                    (script::power_of(s, id), script::toughness_of(s, id)) == (2 + p, 2 + t)
                }
            }
        };
        if !has(&s, mine) || has(&s, theirs) {
            wrong.push(format!("{name}: {also} on mine {}, on theirs {}", has(&s, mine), has(&s, theirs)));
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

fn is_player(filter: &TargetFilter) -> bool {
    matches!(filter, TargetFilter::Player | TargetFilter::PlayerIs(_))
}

/// One target for each clause: the other player, or their creature.
fn targets(clauses: &[TargetRequirement], theirs: ObjectId) -> TargetSelection {
    let mut selection = TargetSelection::default();
    for clause in clauses {
        let player = match &clause.filter {
            TargetFilter::OtherThan { filter, .. } => is_player(filter),
            filter => is_player(filter),
        };
        let choice = if player { TargetChoice::Player(1) } else { TargetChoice::Object(theirs) };
        let n = match &clause.count { TargetCount::Exactly(n) => *n, _ => 1 };
        selection.targets.extend(std::iter::repeat(choice).take(n as usize));
        selection.clause_lengths.push(n);
    }
    selection
}

/// The effects of `e` with every choice taken both ways.
fn leaves(e: &Effect, out: &mut Vec<Effect>) {
    let both = |a: &Effect, b: Option<&Effect>, out: &mut Vec<Effect>| {
        leaves(a, out);
        if let Some(b) = b { leaves(b, out); }
    };
    match e {
        Effect::Sequence(all) => all.iter().for_each(|e| leaves(e, out)),
        Effect::May { then, otherwise, .. } => both(then, otherwise.as_deref(), out),
        Effect::OptionalPayment { then, else_effect, .. } => both(then, else_effect.as_deref(), out),
        Effect::Conditional { then, otherwise, .. } => both(then, otherwise.as_deref(), out),
        e => out.push(e.clone()),
    }
}

/// Every ability of `name` is asked for its effects, and the tokens among
/// them are made. Returns the game and the tokens.
fn tokens_of(name: &str) -> (GameState, Vec<ObjectId>) {
    let r = reg();
    let (mut s, _, theirs) = board(0);
    let card = r.card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let def = r.get(card).unwrap();
    let source = put(&mut s, 0, Zone::Battlefield, name);
    let before: Vec<ObjectId> = s.objects.objects_in_zone(Zone::Battlefield).map(|o| o.id).collect();
    let mut effects = Vec::new();
    let other = def.alternate_face.clone().and_then(|mut f| f.face_mut().spell_ability.take());
    for spell in def.spell_ability.iter().chain(other.iter()).filter(|a| a.modal.is_none()) {
        let entry = StackEntry::new_spell(source, 0, card, def.base_characteristics.clone(),
            targets(&spell.target_requirements, theirs), Vec::new(), Some(1));
        effects.extend((spell.effect)(&s, &entry, r));
    }
    for a in &def.triggered_abilities {
        let trigger = PendingTrigger {
            source, trigger_id: a.id, controller: 0,
            // Two of the cards make their token for the player they damaged.
            trigger_event: GameEvent::DamageDealt {
                source, target: DamageTarget::Player(1), amount: 1, is_combat: true,
            },
            targets: targets(&a.target_requirements, theirs),
            effect_override: None, intervening_if: None, affected: None,
        };
        effects.extend((a.effect)(&s, &trigger, r));
    }
    for (i, a) in def.activated_abilities.iter().enumerate() {
        let ctx = ActivationContext {
            source, controller: 0, ability_index: i,
            targets: targets(&a.target_requirements, theirs),
            x_value: Some(1), card_id: card, sacrificed: Vec::new(), exiled: Vec::new(),
        };
        effects.extend((a.effect)(&s, &ctx, r));
    }
    let mut found = Vec::new();
    effects.iter().for_each(|e| leaves(e, &mut found));
    for e in found.iter().filter(|e| matches!(e, Effect::CreateToken { .. } | Effect::CreateTokenTapped { .. })) {
        e.execute(&mut s);
    }
    let made = s.objects.objects_in_zone(Zone::Battlefield)
        .filter(|o| o.is_token && !before.contains(&o.id)).map(|o| o.id).collect();
    (s, made)
}

#[test]
fn a_token_that_prints_it_is_held() {
    let mut wrong = Vec::new();
    for (name, kind, _, token) in rows(&["token"]) {
        let token = sym(token.expect("the token's name"));
        let (mut s, made) = tokens_of(name);
        let (named, others): (Vec<ObjectId>, Vec<ObjectId>) = made.iter()
            .partition(|id| s.objects.get(**id).unwrap().characteristics.name == token);
        if named.is_empty() { wrong.push(format!("{name}: made no such token ({} others)", others.len())); }
        for id in &named {
            if held(&s, *id) != printed(kind) { wrong.push(format!("{name}: its token {:?}", held(&s, *id))); }
        }
        for id in &others {
            if held(&s, *id) != FREE { wrong.push(format!("{name}: another token {:?}", held(&s, *id))); }
        }
        // A token that loses its abilities may block.
        if let Some(id) = named.first() {
            lose_abilities(&mut s, *id);
            if held(&s, *id) != FREE { wrong.push(format!("{name}: its token with no abilities")); }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

// ---------------------------------------------------------------------------
// Groups
// ---------------------------------------------------------------------------

fn counter(s: &mut GameState, id: ObjectId, kind: CounterKind) {
    Effect::AddCounters { target: id, kind, count: 1 }.execute(s);
}

/// The card leaves the battlefield and its static goes with it.
fn gone(s: &mut GameState, card: ObjectId, all: &[ObjectId]) {
    Effect::DestroyPermanent { target: card }.execute(s);
    assert!(s.objects.get(card).is_none_or(|o| !o.zone.is_battlefield()), "the card left");
    for id in all { assert_eq!(held(s, *id), FREE, "nothing is held once the card has gone"); }
}

#[test]
fn spitting_dilophosaurus_holds_their_creatures_with_a_minus_counter() {
    for me in 0..2 {
        let (mut s, mine, theirs) = board(me);
        let clean = put(&mut s, 1 - me, Zone::Battlefield, "Hill Giant");
        let big = put(&mut s, me, Zone::Battlefield, "Hill Giant");
        let dino = enter(&mut s, me, "Spitting Dilophosaurus");
        assert_eq!([mine, theirs].map(|id| held(&s, id)), [FREE, FREE], "seat {me}: no counters yet");
        counter(&mut s, theirs, CounterKind::MinusOneMinusOne);
        counter(&mut s, big, CounterKind::MinusOneMinusOne);
        assert_eq!([theirs, clean, big, mine, dino].map(|id| held(&s, id)),
            [printed("cb"), FREE, FREE, FREE, FREE], "seat {me}");
        // A +1/+1 counter is not a -1/-1 counter.
        counter(&mut s, clean, CounterKind::PlusOnePlusOne);
        assert_eq!(held(&s, clean), FREE, "seat {me}");
        gone(&mut s, dino, &[theirs, clean, big, mine]);
    }
}

#[test]
fn kulrath_knight_holds_their_creatures_with_any_counter() {
    for me in 0..2 {
        let (mut s, mine, theirs) = board(me);
        let clean = put(&mut s, 1 - me, Zone::Battlefield, "Hill Giant");
        let knight = enter(&mut s, me, "Kulrath Knight");
        counter(&mut s, theirs, CounterKind::PlusOnePlusOne);
        counter(&mut s, mine, CounterKind::PlusOnePlusOne);
        assert_eq!([theirs, clean, mine, knight].map(|id| held(&s, id)),
            [(false, true, true), FREE, FREE, FREE], "seat {me}");
        gone(&mut s, knight, &[theirs, clean, mine]);
    }
}

#[test]
fn gwafa_hazid_holds_every_creature_with_a_bribery_counter() {
    for me in 0..2 {
        let (mut s, mine, theirs) = board(me);
        let clean = put(&mut s, 1 - me, Zone::Battlefield, "Hill Giant");
        let gwafa = enter(&mut s, me, "Gwafa Hazid, Profiteer");
        counter(&mut s, theirs, CounterKind::Named(sym("bribery")));
        counter(&mut s, mine, CounterKind::Named(sym("bribery")));
        counter(&mut s, clean, CounterKind::PlusOnePlusOne);
        assert_eq!([theirs, mine, clean, gwafa].map(|id| held(&s, id)),
            [(false, true, true), (false, true, true), FREE, FREE], "seat {me}");
        gone(&mut s, gwafa, &[theirs, mine, clean]);
    }
}

#[test]
fn doomed_artisan_holds_its_controllers_sculptures() {
    for me in 0..2 {
        let (mut s, mine, theirs) = board(me);
        let artisan = enter(&mut s, me, "Doomed Artisan");
        add_subtype(&mut s, mine, "Sculpture");
        add_subtype(&mut s, theirs, "Sculpture");
        assert_eq!([mine, theirs, artisan].map(|id| held(&s, id)), [(false, true, true), FREE, FREE], "seat {me}");
        // The Sculpture goes to the other player, and is theirs to use.
        Effect::ChangeControl { target: mine, new_controller: 1 - me }.execute(&mut s);
        assert_eq!(held(&s, mine), FREE, "seat {me}");
    }
}

#[test]
fn bothersome_quasit_holds_their_goaded_creatures() {
    for me in 0..2 {
        let (mut s, mine, theirs) = board(me);
        let calm = put(&mut s, 1 - me, Zone::Battlefield, "Hill Giant");
        let quasit = enter(&mut s, me, "Bothersome Quasit");
        assert_eq!(held(&s, theirs), FREE, "seat {me}: not goaded yet");
        Effect::Goad { target: theirs, goader: me, duration: Duration::UntilYourNextTurn(me) }.execute(&mut s);
        Effect::Goad { target: mine, goader: 1 - me, duration: Duration::UntilYourNextTurn(1 - me) }.execute(&mut s);
        assert_eq!([theirs, calm, mine, quasit].map(|id| held(&s, id)),
            [printed("cb"), FREE, FREE, FREE], "seat {me}");
        gone(&mut s, quasit, &[theirs, calm, mine]);
    }
}

#[test]
fn siege_elemental_holds_untapped_creatures() {
    let (mut s, mine, theirs) = board(0);
    let siege = enter(&mut s, 0, "Siege Elemental");
    assert_eq!([mine, theirs, siege].map(|id| held(&s, id)), [printed("cb"); 3]);
    // The sentence is about untapped creatures. A tapped one is still kept
    // from blocking by the rule, since "Tapped creatures can block" is not
    // written.
    s.objects.get_mut(theirs).unwrap().status.tapped = true;
    assert_eq!(held(&s, theirs), FREE);
    gone(&mut s, siege, &[mine]);
}

#[test]
fn varchild_holds_their_survivors_from_blocking() {
    for me in 0..2 {
        let (mut s, mine, theirs) = board(me);
        let other = put(&mut s, 1 - me, Zone::Battlefield, "Hill Giant");
        let varchild = enter(&mut s, me, "Varchild, Betrayer of Kjeldor");
        add_subtype(&mut s, mine, "Survivor");
        add_subtype(&mut s, theirs, "Survivor");
        // They may still attack: "can't attack you" is not written.
        assert_eq!([theirs, other, mine, varchild].map(|id| held(&s, id)),
            [printed("cb"), FREE, FREE, FREE], "seat {me}");
    }
}

// ---------------------------------------------------------------------------
/// Every creature, and one that comes later; none once the enchantment is gone.
#[test]
fn bedlam_holds_every_creature_from_blocking() {
    for me in 0..2 {
        let (mut s, mine, theirs) = board(me);
        let bedlam = enter(&mut s, me, "Bedlam");
        let later = put(&mut s, 1 - me, Zone::Battlefield, "Savannah Lions");
        assert_eq!([mine, theirs, later].map(|id| held(&s, id)), [printed("cb"); 3], "seat {me}");
        gone(&mut s, bedlam, &[mine, theirs, later]);
    }
}

/// "White creatures and blue creatures can't block": one ability, two colors,
/// whoever controls them. A green creature blocks.
#[test]
fn magistrates_veto_holds_white_and_blue_creatures() {
    for me in 0..2 {
        let (mut s, mine, theirs) = board(me);
        let veto = enter(&mut s, me, "Magistrate's Veto");
        let white = put(&mut s, me, Zone::Battlefield, "Savannah Lions");
        let blue = put(&mut s, 1 - me, Zone::Battlefield, "Merfolk of the Pearl Trident");
        assert_eq!([white, blue, mine, theirs].map(|id| held(&s, id)), [printed("cb"), printed("cb"), FREE, FREE], "seat {me}");
        gone(&mut s, veto, &[white, blue, mine, theirs]);
    }
}

/// "Black creatures can't attack or block", whoever controls them.
#[test]
fn light_of_day_holds_black_creatures() {
    for me in 0..2 {
        let (mut s, mine, theirs) = board(me);
        let light = enter(&mut s, me, "Light of Day");
        let black = [me, 1 - me].map(|p| put(&mut s, p, Zone::Battlefield, "Walking Corpse"));
        assert_eq!([black[0], black[1], mine, theirs].map(|id| held(&s, id)), [printed("cab"), printed("cab"), FREE, FREE], "seat {me}");
        gone(&mut s, light, &[black[0], black[1], mine, theirs]);
    }
}

/// "Creatures without flying can't attack", whoever controls them.
#[test]
fn moat_holds_creatures_without_flying_from_attacking() {
    for me in 0..2 {
        let (mut s, mine, theirs) = board(me);
        let moat = enter(&mut s, me, "Moat");
        let drakes = [me, 1 - me].map(|p| put(&mut s, p, Zone::Battlefield, "Wind Drake"));
        assert_eq!([mine, theirs, drakes[0], drakes[1]].map(|id| held(&s, id)), [printed("ca"), printed("ca"), FREE, FREE], "seat {me}");
        gone(&mut s, moat, &[mine, theirs, drakes[0], drakes[1]]);
    }
}

/// "Creatures without flying or islandwalk can't attack": either keyword
/// frees a creature, and the Leviathan has islandwalk itself.
#[test]
fn stormtide_leviathan_holds_creatures_without_flying_or_islandwalk() {
    for me in 0..2 {
        let (mut s, mine, theirs) = board(me);
        let leviathan = enter(&mut s, me, "Stormtide Leviathan");
        let drake = put(&mut s, 1 - me, Zone::Battlefield, "Wind Drake");
        let walker = put(&mut s, 1 - me, Zone::Battlefield, "Segovian Leviathan");
        assert_eq!([mine, theirs, drake, walker, leviathan].map(|id| held(&s, id)),
            [printed("ca"), printed("ca"), FREE, FREE, FREE], "seat {me}");
        gone(&mut s, leviathan, &[mine, theirs, drake, walker]);
    }
}

/// "Non-Eye creatures you control can't attack": its controller's, and not
/// the Eye. A creature that changes sides is judged by who controls it now.
#[test]
fn an_evil_eye_holds_its_controllers_other_creatures() {
    for name in ["Evil Eye of Orms-by-Gore", "Evil Eye of Urborg"] {
        for me in 0..2 {
            let (mut s, mine, theirs) = board(me);
            let eye = enter(&mut s, me, name);
            assert_eq!([mine, theirs, eye].map(|id| held(&s, id)), [printed("ca"), FREE, FREE], "{name}, seat {me}");
            add_subtype(&mut s, mine, "Eye");
            assert_eq!(held(&s, mine), FREE, "{name}, seat {me}: an Eye attacks");
            Effect::ChangeControl { target: theirs, new_controller: me }.execute(&mut s);
            assert_eq!(held(&s, theirs), printed("ca"), "{name}, seat {me}: taken");
            gone(&mut s, eye, &[mine, theirs]);
        }
    }
}

/// "Creatures can't attack": every one, the Peacekeeper too.
#[test]
fn peacekeeper_holds_every_creature_from_attacking() {
    for me in 0..2 {
        let (mut s, mine, theirs) = board(me);
        let keeper = enter(&mut s, me, "Peacekeeper");
        assert_eq!([mine, theirs, keeper].map(|id| held(&s, id)), [printed("ca"); 3], "seat {me}");
        gone(&mut s, keeper, &[mine, theirs]);
    }
}

// Played through
// ---------------------------------------------------------------------------

fn act(s: GameState, what: &str, want: impl Fn(&Action) -> bool) -> GameState {
    let legal = legal_actions(&s, reg());
    let action = legal.iter().find(|a| want(a))
        .unwrap_or_else(|| panic!("no {what}; pending {:?}; legal {legal:?}", s.pending_choice.as_ref().map(|c| &c.kind)))
        .clone();
    step(s, action, reg()).0
}

/// Exactly the mana of `cost`, in the pool of `me`.
fn pay_for(s: &mut GameState, me: PlayerId, cost: &str) {
    for pip in &ManaCost::parse(cost).expect("a cost").components {
        let (color, n) = match pip {
            Pip::Generic(n) => (ManaColor::Colorless, *n),
            Pip::Colored(Color::Black) => (ManaColor::Black, 1),
            Pip::Colored(Color::Blue) => (ManaColor::Blue, 1),
            Pip::Colored(Color::White) => (ManaColor::White, 1),
            Pip::Colored(Color::Red) => (ManaColor::Red, 1),
            other => panic!("not paid for here: {other:?}"),
        };
        for _ in 0..n { s.player_mut(me).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID)); }
    }
}

/// Players pass until the stack is empty or somebody is asked something.
fn resolve(mut s: GameState) -> GameState {
    for _ in 0..20 {
        if s.stack.is_empty() || s.pending_choice.is_some() { return s; }
        s = act(s, "a pass", |a| a.is_pass());
    }
    panic!("the stack never emptied: {:?}", s.stack);
}

/// `me` casts `name` from hand at `at`: the spell is on the stack.
fn cast_only(mut s: GameState, me: PlayerId, name: &str, cost: &str, at: &[TargetChoice]) -> GameState {
    let spell = put(&mut s, me, Zone::Hand(me), name);
    pay_for(&mut s, me, cost);
    act(s, "the spell", |a| matches!(a, Action::CastSpell { object_id, targets, .. }
        if *object_id == spell && targets.targets == at))
}

/// `me` casts `name` from hand at `at`, and it and what it triggers resolve.
fn cast(s: GameState, me: PlayerId, name: &str, cost: &str, at: &[TargetChoice]) -> GameState {
    let s = resolve(cast_only(s, me, name, cost, at));
    assert!(s.stack.is_empty() && s.pending_choice.is_none(), "{name} resolved");
    s
}

/// Players pass until the permanent `name` is on the battlefield: its spell
/// has resolved and nothing after it has.
fn until_entered(mut s: GameState, name: &str) -> GameState {
    for _ in 0..4 {
        if !named(&s, name).is_empty() { return s; }
        s = act(s, "a pass", |a| a.is_pass());
    }
    panic!("{name} never entered: {:?}", s.stack);
}

fn named(s: &GameState, name: &str) -> Vec<ObjectId> {
    let name = sym(name);
    s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.characteristics.name == name).map(|o| o.id).collect()
}

/// The active player attacks the other with `attacker`.
fn attack(mut s: GameState, attacker: ObjectId) -> GameState {
    let me = s.turn.active_player;
    let want = vec![AttackerDeclaration { attacker, defending: DefendingEntity::Player(1 - me) }];
    for _ in 0..20 {
        if legal_actions(&s, reg()).iter().any(|a| matches!(a, Action::DeclareAttackers { .. })) {
            return act(s, "the attack", |a| matches!(a, Action::DeclareAttackers { attackers } if *attackers == want));
        }
        s = act(s, "a pass", |a| a.is_pass());
    }
    panic!("never got to attack: {:?}", s.turn.step);
}

/// The creatures the active player is offered as attackers.
fn attackers_offered(mut s: GameState) -> Vec<ObjectId> {
    for _ in 0..20 {
        let offered: Vec<Vec<ObjectId>> = legal_actions(&s, reg()).into_iter().filter_map(|a| match a {
            Action::DeclareAttackers { attackers } => Some(attackers.iter().map(|a| a.attacker).collect()),
            _ => None,
        }).collect();
        if !offered.is_empty() {
            let mut ids: Vec<ObjectId> = offered.into_iter().flatten().collect();
            ids.sort();
            ids.dedup();
            return ids;
        }
        s = act(s, "a pass", |a| a.is_pass());
    }
    panic!("never got to attack: {:?}", s.turn.step);
}

/// The creatures the defending player is offered as blockers of anything.
fn blockers_offered(mut s: GameState) -> Vec<ObjectId> {
    for _ in 0..20 {
        let offered: Vec<Vec<ObjectId>> = legal_actions(&s, reg()).into_iter().filter_map(|a| match a {
            Action::DeclareBlockers { blockers } => Some(blockers.iter().map(|b| b.blocker).collect()),
            _ => None,
        }).collect();
        if !offered.is_empty() {
            let mut ids: Vec<ObjectId> = offered.into_iter().flatten().collect();
            ids.sort();
            ids.dedup();
            return ids;
        }
        s = act(s, "a pass", |a| a.is_pass());
    }
    panic!("never got to block: {:?}", s.turn.step);
}

/// The game goes on, nobody attacking or blocking, until the next turn has
/// begun.
fn next_turn(mut s: GameState) -> GameState {
    let turn = s.turn.turn_number;
    for _ in 0..60 {
        if s.turn.turn_number != turn { return s; }
        let legal = legal_actions(&s, reg());
        let action = legal.iter().find(|a| a.is_pass())
            .or_else(|| legal.iter().find(|a| matches!(a, Action::DeclareAttackers { attackers } if attackers.is_empty())))
            .or_else(|| legal.iter().find(|a| matches!(a, Action::DeclareBlockers { blockers } if blockers.is_empty())))
            .unwrap_or_else(|| panic!("nothing to do in {:?}: {legal:?}", s.turn.step))
            .clone();
        s = step(s, action, reg()).0;
    }
    panic!("the turn never ended: {:?}", s.turn.step);
}

/// Cast from hand, with no trigger on the stack for it: the creature is held
/// from the moment it is on the battlefield, and next turn the defending
/// player is not offered it.
#[test]
fn a_cast_creature_that_cannot_block_is_not_offered_as_a_blocker() {
    let (s, mine, theirs) = board(0);
    let s = cast(s, 0, "Vampire Interloper", "{1}{B}", &[]);
    let interloper = named(&s, "Vampire Interloper")[0];
    assert_eq!(held(&s, interloper), printed("cb"));
    let s = next_turn(s);
    assert_eq!(s.turn.active_player, 1);
    assert_eq!(blockers_offered(attack(s, theirs)), vec![mine]);
}

/// The token of a creature cast from hand: made by the trigger, held as it
/// enters.
#[test]
fn a_token_made_in_play_is_not_offered_as_a_blocker() {
    let (s, mine, theirs) = board(0);
    let s = cast(s, 0, "Voracious Vermin", "{2}{B}", &[]);
    let rats = named(&s, "Rat");
    assert_eq!(rats.len(), 1, "the enters trigger made a Rat");
    assert_eq!(held(&s, rats[0]), printed("cb"));
    let vermin = named(&s, "Voracious Vermin")[0];
    let s = next_turn(s);
    let mut want = vec![mine, vermin];
    want.sort();
    assert_eq!(blockers_offered(attack(s, theirs)), want);
}

#[test]
fn a_creature_that_cannot_be_blocked_is_offered_no_blocker() {
    let (mut s, _, _) = board(0);
    let infiltrator = enter(&mut s, 0, "Dimir Infiltrator");
    assert_eq!(blockers_offered(attack(s, infiltrator)), Vec::<ObjectId>::new());
    // The same attack by a creature with no such sentence is offered one.
    let (s, mine, theirs) = board(0);
    assert_eq!(blockers_offered(attack(s, mine)), vec![theirs]);
}

/// An Aura cast on a creature: no trigger installs anything, and the
/// creature can't be blocked while the Aura is on it.
#[test]
fn an_aura_cast_on_a_creature_makes_it_unblockable() {
    let (s, mine, _) = board(0);
    let mut s = cast(s, 0, "Aether Tunnel", "{1}{U}", &[TargetChoice::Object(mine)]);
    let tunnel = named(&s, "Aether Tunnel")[0];
    assert_eq!(held(&s, mine), printed("cbb"));
    Effect::DestroyPermanent { target: tunnel }.execute(&mut s);
    assert_eq!(held(&s, mine), FREE);
}

/// Pious Interdiction prints an enters trigger of its own (gain 2 life), and
/// the trigger stays. The restriction is not part of it: the creature is held
/// while the trigger is still on the stack.
#[test]
fn an_aura_holds_its_creature_before_its_enters_trigger_resolves() {
    let (s, mine, theirs) = board(0);
    let s = until_entered(cast_only(s, 0, "Pious Interdiction", "{3}{W}", &[TargetChoice::Object(theirs)]), "Pious Interdiction");
    assert_eq!(s.stack.len(), 1, "its enters trigger is on the stack");
    assert_eq!(s.player(0).life, 20, "which has not resolved");
    assert_eq!([mine, theirs].map(|id| held(&s, id)), [FREE, printed("cab")]);
    let s = resolve(s);
    assert_eq!(s.player(0).life, 22, "the trigger gains 2 life");
    assert_eq!([mine, theirs].map(|id| held(&s, id)), [FREE, printed("cab")]);
}

/// Keymaster Rogue's enters trigger returns a creature and no longer makes
/// the Rogue unblockable: it is, from the moment it is on the battlefield.
#[test]
fn keymaster_rogue_is_unblockable_before_its_enters_trigger_resolves() {
    let (s, mine, _) = board(0);
    let s = until_entered(cast_only(s, 0, "Keymaster Rogue", "{3}{U}", &[]), "Keymaster Rogue");
    let rogue = named(&s, "Keymaster Rogue")[0];
    assert_eq!(s.stack.len(), 1, "its enters trigger is on the stack");
    assert_eq!(held(&s, rogue), printed("cbb"));
    let s = resolve(s);
    assert!(s.stack.is_empty() && s.pending_choice.is_none(), "the trigger resolved");
    assert!(s.objects.get(mine).is_none_or(|o| !o.zone.is_battlefield()), "the trigger returned the other creature");
    assert_eq!(s.objects.objects_in_zone(Zone::Hand(0)).count(), 1, "to its owner's hand");
    assert_eq!(held(&s, rogue), printed("cbb"));
}

/// Norman Osborn prints the sentence and Green Goblin, the other face of the
/// modal double-faced card, does not: cast as Green Goblin, the permanent
/// never shows the face that has it.
#[test]
fn norman_osborn_is_unblockable_and_green_goblin_is_not() {
    assert_eq!(rows(&["modal front"]).iter().map(|r| (r.0, r.1)).collect::<Vec<_>>(), vec![("Norman Osborn", "cbb")]);
    let (s, _, _) = board(0);
    let s = cast(s, 0, "Norman Osborn", "{1}{U}", &[]);
    assert_eq!(held(&s, named(&s, "Norman Osborn")[0]), printed("cbb"));

    let (mut s, _, _) = board(0);
    let card = put(&mut s, 0, Zone::Hand(0), "Norman Osborn");
    pay_for(&mut s, 0, "{1}{U}{B}{R}");
    let s = resolve(act(s, "Green Goblin", |a| matches!(a,
        Action::CastSpell { object_id, cast_modifier: CastModifier::MdfcBack, .. } if *object_id == card)));
    assert!(named(&s, "Norman Osborn").is_empty());
    assert_eq!(held(&s, named(&s, "Green Goblin")[0]), FREE);
}

/// Faith's Fetters' enters trigger gains 4 life and nothing more: the
/// permanent is held while the trigger is on the stack.
#[test]
fn faiths_fetters_holds_its_permanent_and_its_trigger_gains_life() {
    let (s, mine, theirs) = board(0);
    let s = until_entered(cast_only(s, 0, "Faith's Fetters", "{3}{W}", &[TargetChoice::Object(theirs)]), "Faith's Fetters");
    assert_eq!((s.stack.len(), s.player(0).life), (1, 20), "its enters trigger is on the stack");
    assert_eq!([mine, theirs].map(|id| held(&s, id)), [FREE, printed("cab")]);
    let s = resolve(s);
    assert_eq!(s.player(0).life, 24);
    assert_eq!([mine, theirs].map(|id| held(&s, id)), [FREE, printed("cab")]);
}

/// Hobble's enters trigger draws a card and nothing more: the creature is
/// held from attacking while the trigger is on the stack, and it may block.
#[test]
fn hobble_holds_its_creature_and_its_trigger_draws() {
    let (s, mine, theirs) = board(0);
    let s = until_entered(cast_only(s, 0, "Hobble", "{2}{W}", &[TargetChoice::Object(theirs)]), "Hobble");
    let hand = |s: &GameState| s.objects.objects_in_zone(Zone::Hand(0)).count();
    assert_eq!((s.stack.len(), hand(&s)), (1, 0), "its enters trigger is on the stack");
    assert_eq!([mine, theirs].map(|id| held(&s, id)), [FREE, printed("ca")]);
    let s = resolve(s);
    assert_eq!(hand(&s), 1, "the trigger draws a card");
    assert_eq!([mine, theirs].map(|id| held(&s, id)), [FREE, printed("ca")]);
}

/// Manacles of Decay keeps its enters trigger for the two abilities it
/// hands out; "can't attack" does not wait for it.
#[test]
fn manacles_of_decay_holds_its_creature_before_its_enters_trigger_resolves() {
    let (s, mine, theirs) = board(0);
    let s = until_entered(cast_only(s, 0, "Manacles of Decay", "{1}{W}", &[TargetChoice::Object(mine)]), "Manacles of Decay");
    assert_eq!(s.stack.len(), 1, "its enters trigger is on the stack");
    assert_eq!([mine, theirs].map(|id| held(&s, id)), [printed("ca"), FREE]);
    let activations = |s: &GameState| legal_actions(s, reg()).iter()
        .filter(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == mine)).count();
    let mut s = resolve(s);
    for color in [ManaColor::Black, ManaColor::Red] { s.player_mut(0).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID)); }
    assert_eq!(activations(&s), 2, "the trigger handed out both abilities");
    assert_eq!(held(&s, mine), printed("ca"));
}

/// Retro-Mutation cast on a creature: a 0/1 Turtle that can't attack, from
/// the moment the Aura is on it, and itself again when the Aura is gone.
#[test]
fn retro_mutation_makes_a_turtle_that_cannot_attack() {
    let (s, _, theirs) = board(0);
    let mut s = cast(s, 0, "Retro-Mutation", "{2}{U}", &[TargetChoice::Object(theirs)]);
    let read = |s: &GameState| {
        let c = s.compute_characteristics(theirs).expect("on the battlefield");
        let mut types: Vec<_> = c.subtypes.0.iter().copied().collect();
        types.sort();
        (types, script::power_of(s, theirs), script::toughness_of(s, theirs), held(s, theirs))
    };
    assert_eq!(read(&s), (vec![sym("Turtle")], 0, 1, printed("ca")));
    let aura = named(&s, "Retro-Mutation")[0];
    Effect::DestroyPermanent { target: aura }.execute(&mut s);
    assert_eq!(read(&s), (vec![sym("Bear")], 2, 2, FREE));
}

/// With Moat out the active player is offered the creature with flying as
/// an attacker and not the one without.
#[test]
fn a_creature_that_cannot_attack_is_not_offered_as_an_attacker() {
    let (mut s, mine, _) = board(0);
    let drake = put(&mut s, 0, Zone::Battlefield, "Wind Drake");
    let mut both = vec![mine, drake];
    both.sort();
    assert_eq!(attackers_offered(s.clone()), both);
    enter(&mut s, 1, "Moat");
    assert_eq!(attackers_offered(s), vec![drake]);
}
