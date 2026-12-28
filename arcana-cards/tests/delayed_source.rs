// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5ns, part 2: a delayed ability's source is the card that made it.
//!
//! "Whenever this creature blocks a creature, return that creature to its
//! owner's hand at end of combat" makes a delayed triggered ability at end
//! of combat. Its source is the blocker and its controller the blocker's
//! controller (CR 603.7e), and it acts on the attacker: another object, and
//! usually another player's. The card files used to put the attacker in the
//! delayed ability's source slot. Here each card that says "that creature …
//! at end of combat" is played through a combat: the delayed ability and the
//! stack object are read for whose they are, and the board for what they do
//! and when.

use std::sync::OnceLock;

use arcana_core::actions::{Action, ChoiceResponse};
use arcana_core::combat::{AttackerDeclaration, BlockerDeclaration, DefendingEntity};
use arcana_core::effects::Effect;
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::TargetChoice;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, ManaColor, PlayerId};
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

/// The active player attacks the other with `attackers`, and what that
/// triggers resolves.
fn attack(s: GameState, attackers: &[ObjectId]) -> GameState {
    resolve(declare(s, attackers))
}

/// The active player attacks the other with `attackers`: what that triggers
/// is on the stack or waiting to be ordered.
fn declare(mut s: GameState, attackers: &[ObjectId]) -> GameState {
    let me = s.turn.active_player;
    let attackers: Vec<AttackerDeclaration> = attackers.iter()
        .map(|a| AttackerDeclaration { attacker: *a, defending: DefendingEntity::Player(1 - me) }).collect();
    for _ in 0..20 {
        if legal_actions(&s, reg()).iter().any(|a| matches!(a, Action::DeclareAttackers { .. })) {
            return step(s, Action::DeclareAttackers { attackers }, reg()).0;
        }
        s = act(s, "a pass", |a| a.is_pass());
    }
    panic!("never got to attack: {:?}", s.turn.step);
}

/// The defending player makes these blocks (blocker, attacker), and what
/// that triggers resolves.
fn blocks(mut s: GameState, pairs: &[(ObjectId, ObjectId)]) -> GameState {
    for _ in 0..20 {
        if legal_actions(&s, reg()).iter().any(|a| matches!(a, Action::DeclareBlockers { .. })) {
            let blockers = pairs.iter()
                .map(|(blocker, attacker)| BlockerDeclaration { blocker: *blocker, blocking: *attacker }).collect();
            return resolve(step(s, Action::DeclareBlockers { blockers }, reg()).0);
        }
        s = act(s, "a pass", |a| a.is_pass());
    }
    panic!("never got to block: {:?}", s.turn.step);
}

fn block(s: GameState, blocker: ObjectId, attacker: ObjectId) -> GameState {
    blocks(s, &[(blocker, attacker)])
}

/// Combat damage has been dealt and the end of combat step has not begun.
fn damage_dealt(s: GameState) -> GameState {
    until(s, "got to combat damage", |s| s.turn.step == Step::CombatDamageRegular)
}

/// The end of combat step has begun: what triggers then is on the stack.
fn end_of_combat_begins(s: GameState) -> GameState {
    ordered(until(s, "got to the end of combat", |s| s.turn.step == Step::EndCombat))
}

/// The end of combat step has begun and what triggered then has resolved.
fn end_of_combat(s: GameState) -> GameState {
    let s = resolve(end_of_combat_begins(s));
    assert!(s.stack.is_empty() && s.pending_choice.is_none(), "the end of combat step settled");
    assert_eq!(s.turn.step, Step::EndCombat);
    s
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

fn on_battlefield(s: &GameState, id: ObjectId) -> bool {
    s.objects.get(id).is_some_and(|o| o.zone.is_battlefield())
}

/// The permanent leaves the battlefield and comes straight back: a new object.
fn flicker(s: &mut GameState, id: ObjectId, name: &str) -> ObjectId {
    Effect::ExilePermanent { target: id }.execute(s);
    let exiled = named_in(s, Zone::Exile, name);
    assert_eq!(exiled.len(), 1, "{name} was exiled");
    Effect::ReturnFromExileToBattlefield { target: exiled[0] }.execute(s);
    let back = named_in(s, Zone::Battlefield, name);
    assert_eq!(back.len(), 1, "{name} came back");
    assert_ne!(back[0], id, "as a new object");
    back[0]
}

fn mana(s: &mut GameState, player: PlayerId, colors: &[ManaColor]) {
    for c in colors { s.player_mut(player).mana_pool.add(ManaUnit::plain(*c, NULL_OBJECT_ID)); }
}

/// The delayed abilities waiting: (source, controller, what each acts on).
fn waiting(s: &GameState) -> Vec<(ObjectId, PlayerId, Option<ObjectId>)> {
    s.delayed_triggers.iter().map(|t| (t.source, t.controller, t.affected)).collect()
}

/// The abilities on the stack: (source, controller).
fn on_the_stack(s: &GameState) -> Vec<(ObjectId, PlayerId)> {
    s.stack.iter().map(|e| (e.source, e.controller)).collect()
}

/// The stand-in on the other side: a 1/6 blue Crab, which is not a Wall and
/// not black, green or white, and lives through any of these creatures.
const CRAB: &str = "Fortress Crab";
/// The stand-in that can block a creature with flying: a 2/4 green Spider
/// with reach.
const SPIDER: &str = "Giant Spider";

/// `card` fights `other`: `card` attacks for player 0 and `other` blocks for
/// player 1, or `other` attacks for player 0 and `card` blocks for player 1.
/// Returns the state after the block's triggers, and both ids.
fn fight(card: &str, other: &str, card_attacks: bool) -> (GameState, ObjectId, ObjectId) {
    let mut s = board();
    let (attacker, blocker) = if card_attacks { (card, other) } else { (other, card) };
    let a = put(&mut s, 0, Zone::Battlefield, attacker);
    let b = put(&mut s, 1, Zone::Battlefield, blocker);
    let s = block(attack(s, &[a]), b, a);
    if card_attacks { (s, a, b) } else { (s, b, a) }
}

// ---- whose the delayed ability is ------------------------------------------

/// The six files that put the other creature in the delayed ability's source
/// slot, each against a creature of the other player's. The delayed ability
/// is the card's and its controller's, it goes on the stack as theirs at end
/// of combat, and it acts on the other creature, which stays through combat
/// damage.
#[test]
fn the_delayed_ability_is_the_cards_and_its_controllers() {
    for (card, card_attacks, against, ends_in) in [
        ("Kaijin of the Vanishing Touch", false, CRAB, Zone::Hand(0)),
        ("Aether Membrane", false, CRAB, Zone::Hand(0)),
        ("Wall of Tears", false, CRAB, Zone::Hand(0)),
        ("Basalt Golem", true, CRAB, Zone::Graveyard(1)),
        ("Venomous Dragonfly", true, SPIDER, Zone::Graveyard(1)),
        ("Venomous Dragonfly", false, CRAB, Zone::Graveyard(0)),
        ("Cockatrice", true, SPIDER, Zone::Graveyard(1)),
        ("Cockatrice", false, CRAB, Zone::Graveyard(0)),
    ] {
        let (s, it, other) = fight(card, against, card_attacks);
        let its_controller: PlayerId = if card_attacks { 0 } else { 1 };
        assert_ne!(s.objects.get(other).unwrap().controller, its_controller, "the other player's creature");
        assert_eq!(waiting(&s), vec![(it, its_controller, Some(other))],
            "{card}: its own delayed ability, its controller's, about the other creature");

        let s = damage_dealt(s);
        assert!(on_battlefield(&s, other), "{card}: nothing happens to the other creature before end of combat");
        let s = end_of_combat_begins(s);
        assert_eq!(on_the_stack(&s), vec![(it, its_controller)], "{card}: on the stack as its ability");
        let s = end_of_combat(s);
        assert_eq!(zone_of(&s, against), ends_in, "{card}");
        assert!(waiting(&s).is_empty(), "{card}: once");
    }
}

/// The delayed ability goes on being the card's after the card has left:
/// Kaijin blocks and is destroyed, and the creature it blocked still goes
/// back to its owner's hand, by an ability of Kaijin's controller.
#[test]
fn the_delayed_ability_outlives_the_card_that_made_it() {
    let (mut s, kaijin, crab) = fight("Kaijin of the Vanishing Touch", CRAB, false);
    Effect::DestroyPermanent { target: kaijin }.execute(&mut s);
    assert_eq!(zone_of(&s, "Kaijin of the Vanishing Touch"), Zone::Graveyard(1));
    let s = end_of_combat_begins(s);
    assert_eq!(on_the_stack(&s), vec![(kaijin, 1)], "still Kaijin's, and its controller's");
    let s = end_of_combat(s);
    assert!(!on_battlefield(&s, crab));
    assert_eq!(zone_of(&s, CRAB), Zone::Hand(0));
}

/// The other creature is followed by what it is, not by its name: one that
/// left the battlefield and came back is a new object and is not touched.
#[test]
fn a_creature_that_left_and_came_back_is_not_the_one_it_was_about() {
    for card in ["Venomous Dragonfly", "Kaijin of the Vanishing Touch", "Sawtooth Ogre", "Tolarian Entrancer"] {
        // The Dragonfly and Kaijin block; the Ogre and the Entrancer attack.
        let card_attacks = matches!(card, "Sawtooth Ogre" | "Tolarian Entrancer");
        let (mut s, _, other) = fight(card, CRAB, card_attacks);
        assert_eq!(waiting(&s).len(), 1, "{card}");
        let back = flicker(&mut s, other, CRAB);
        let owner = s.objects.get(back).unwrap().owner;
        let s = end_of_combat(s);
        let crab = s.objects.get(back).expect("the Crab that came back is still there");
        assert!(crab.zone.is_battlefield(), "{card}: the new Crab stays");
        assert_eq!((crab.controller, crab.damage_marked), (owner, 0), "{card}: and is not taken or damaged");
    }
}

/// Scrappy Bruiser's delayed return is the Bruiser's, about the creature it
/// targeted.
#[test]
fn scrappy_bruisers_delayed_return_is_its_own() {
    let mut s = board();
    let bruiser = put(&mut s, 0, Zone::Battlefield, "Scrappy Bruiser");
    let bears = put(&mut s, 0, Zone::Battlefield, "Grizzly Bears");
    let s = attack(s, &[bruiser, bears]);
    let s = resolve(act(s, "the Bears as the target", |a| chosen(a) == Some(&[TargetChoice::Object(bears)])));
    assert_eq!(waiting(&s), vec![(bruiser, 0, Some(bears))]);
    assert_eq!(zone_of(&end_of_combat(s), "Grizzly Bears"), Zone::Hand(0));
}

fn chosen(a: &Action) -> Option<&[TargetChoice]> {
    match a {
        Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. } =>
            Some(&selection.targets),
        _ => None,
    }
}

// ---- "blocks or becomes blocked by a ... creature" -------------------------

/// Each card destroys the printed kind of creature and no other, in both
/// directions it can fight, at end of combat and not before.
#[test]
fn only_the_printed_kind_of_creature_is_destroyed() {
    const WALL: &str = "Wall of Stone";          // 0/8 red Wall, blocks only
    const FLYING_WALL: &str = "Wall of Air";     // 1/5 blue Wall with flying
    const BLACK: &str = "Zombie Goliath";        // 4/3 black
    const GREEN: &str = "Giant Spider";          // 2/4 green
    const WHITE: &str = "Siege Mastodon";        // 3/5 white
    const RED: &str = "Hill Giant";              // 3/3 red
    for (card, other, card_attacks, destroyed) in [
        ("Thicket Basilisk", CRAB, true, true), ("Thicket Basilisk", CRAB, false, true),
        ("Thicket Basilisk", WALL, true, false),
        ("Rock Basilisk", CRAB, true, true), ("Rock Basilisk", CRAB, false, true),
        ("Rock Basilisk", WALL, true, false),
        ("Cockatrice", FLYING_WALL, true, false),
        ("Dread Specter", CRAB, true, true), ("Dread Specter", CRAB, false, true),
        ("Dread Specter", BLACK, true, false), ("Dread Specter", BLACK, false, false),
        ("Deathgazer", CRAB, true, true), ("Deathgazer", CRAB, false, true),
        ("Deathgazer", BLACK, true, false), ("Deathgazer", BLACK, false, false),
        ("Gorgon Recluse", CRAB, true, true), ("Gorgon Recluse", CRAB, false, true),
        ("Gorgon Recluse", BLACK, true, false), ("Gorgon Recluse", BLACK, false, false),
        ("Abomination", GREEN, true, true), ("Abomination", GREEN, false, true),
        ("Abomination", WHITE, true, true), ("Abomination", WHITE, false, true),
        ("Abomination", RED, true, false), ("Abomination", RED, false, false),
        ("Abomination", CRAB, true, false),
        ("Tangle Asp", CRAB, true, true), ("Tangle Asp", CRAB, false, true),
        ("Tangle Asp", WALL, true, true),
        // Infernal Medusa: any creature it blocks, a non-Wall that blocks it.
        ("Infernal Medusa", CRAB, false, true), ("Infernal Medusa", CRAB, true, true),
        ("Infernal Medusa", WALL, true, false),
        // Battering Ram: a Wall that blocks it, and nothing when it blocks.
        ("Battering Ram", WALL, true, true), ("Battering Ram", CRAB, true, false),
        ("Battering Ram", CRAB, false, false),
    ] {
        let how = if card_attacks { "is blocked by" } else { "blocks" };
        let (s, it, other) = fight(card, other, card_attacks);
        let its_controller: PlayerId = if card_attacks { 0 } else { 1 };
        if !destroyed {
            assert!(waiting(&s).is_empty(), "{card} {how} {other:?}: no delayed ability");
            continue;
        }
        assert_eq!(waiting(&s), vec![(it, its_controller, Some(other))], "{card} {how} its kind");
        let s = damage_dealt(s);
        assert!(on_battlefield(&s, other), "{card} {how}: not destroyed before end of combat");
        let s = end_of_combat(s);
        assert!(!on_battlefield(&s, other), "{card} {how}: destroyed at end of combat");
    }
}

/// Blocked by several creatures: each of the printed kind gets a delayed
/// ability and is destroyed, whatever the order of the blockers, and one
/// that is not the printed kind is left alone.
#[test]
fn each_blocker_of_the_printed_kind_is_destroyed() {
    let mut s = board();
    let specter = put(&mut s, 0, Zone::Battlefield, "Dread Specter");
    let black = put(&mut s, 1, Zone::Battlefield, "Zombie Goliath");
    let crab = put(&mut s, 1, Zone::Battlefield, CRAB);
    let giant = put(&mut s, 1, Zone::Battlefield, "Hill Giant");
    let s = blocks(attack(s, &[specter]), &[(black, specter), (crab, specter), (giant, specter)]);
    assert_eq!(waiting(&s), vec![(specter, 0, Some(crab)), (specter, 0, Some(giant))],
        "one for each nonblack blocker, none for the black one");
    let s = end_of_combat(s);
    assert!(!on_battlefield(&s, crab) && !on_battlefield(&s, giant), "both nonblack blockers are destroyed");
    assert!(on_battlefield(&s, black), "the black one is not");
}

// ---- "deals damage to a creature" ------------------------------------------

/// The creature dealt the damage is destroyed at end of combat by the
/// damaging creature's delayed ability.
#[test]
fn a_damaged_creature_is_destroyed_at_end_of_combat() {
    for card in ["Lowland Basilisk", "Ohran Viper", "Stone-Tongue Basilisk"] {
        for card_attacks in [true, false] {
            let (s, it, other) = fight(card, CRAB, card_attacks);
            assert!(waiting(&s).is_empty(), "{card}: nothing until it deals damage");
            let s = resolve(damage_dealt(s));
            let its_controller: PlayerId = if card_attacks { 0 } else { 1 };
            assert_eq!(waiting(&s), vec![(it, its_controller, Some(other))], "{card}: about the creature it damaged");
            assert!(on_battlefield(&s, other), "{card}: not before end of combat");
            assert!(!on_battlefield(&end_of_combat(s), other), "{card}: destroyed at end of combat");
        }
    }
}

// ---- damage and control at end of combat -----------------------------------

fn damage_to(s: &GameState, from: ObjectId, to: ObjectId, combat: bool) -> Vec<u32> {
    s.event_log.iter().filter_map(|e| match e {
        GameEvent::DamageDealt { source, target: DamageTarget::Object(t), amount, is_combat }
            if *source == from && *t == to && *is_combat == combat => Some(*amount),
        _ => None,
    }).collect()
}

/// Sawtooth Ogre deals its 1 damage at end of combat, and it is the Ogre
/// that deals it.
#[test]
fn sawtooth_ogre_deals_its_damage_at_end_of_combat() {
    for ogre_attacks in [true, false] {
        let (s, ogre, crab) = fight("Sawtooth Ogre", CRAB, ogre_attacks);
        let controller: PlayerId = if ogre_attacks { 0 } else { 1 };
        assert_eq!(waiting(&s), vec![(ogre, controller, Some(crab))]);
        let s = damage_dealt(s);
        assert_eq!((damage_to(&s, ogre, crab, true), damage_to(&s, ogre, crab, false)), (vec![3], vec![]),
            "combat damage only, so far");
        let s = end_of_combat(s);
        assert_eq!(damage_to(&s, ogre, crab, false), vec![1], "1 damage from the Ogre at end of combat");
        assert_eq!(s.objects.get(crab).unwrap().damage_marked, 4);
    }
}

/// Tolarian Entrancer's controller gains control of the blocker at end of
/// combat, after the Entrancer itself has died to it.
#[test]
fn tolarian_entrancer_takes_the_blocker_at_end_of_combat() {
    let (s, entrancer, crab) = fight("Tolarian Entrancer", CRAB, true);
    assert_eq!(waiting(&s), vec![(entrancer, 0, Some(crab))]);
    let s = damage_dealt(s);
    assert_eq!(s.objects.get(crab).unwrap().controller, 1, "not before end of combat");
    assert!(!on_battlefield(&s, entrancer), "a 1/1 blocked by a 1/6");
    let s = end_of_combat(s);
    assert_eq!(s.objects.get(crab).unwrap().controller, 0);
}

// ---- activated abilities ---------------------------------------------------

/// The targets offered for `id`'s ability number `index`.
fn offered(s: &GameState, id: ObjectId, index: usize) -> Vec<TargetChoice> {
    legal_actions(s, reg()).iter().filter_map(|a| match a {
        Action::ActivateAbility { source, ability_index, targets, .. } if *source == id && *ability_index == index =>
            Some(targets.targets.clone()),
        _ => None,
    }).flatten().collect()
}

/// `id`'s controller activates its ability number `index` at `target`, and
/// it resolves.
fn activate(s: GameState, id: ObjectId, index: usize, target: ObjectId) -> GameState {
    resolve(act(s, "the ability at that target", |a| matches!(a,
        Action::ActivateAbility { source, ability_index, targets, .. }
            if *source == id && *ability_index == index && targets.targets == [TargetChoice::Object(target)])))
}

/// Silent Assassin: a blocking creature only, destroyed at end of combat by
/// the Assassin's delayed ability.
#[test]
fn silent_assassin_destroys_a_blocking_creature_at_end_of_combat() {
    let mut s = board();
    let assassin = put(&mut s, 0, Zone::Battlefield, "Silent Assassin");
    let giant = put(&mut s, 0, Zone::Battlefield, "Hill Giant");
    let crab = put(&mut s, 1, Zone::Battlefield, CRAB);
    let idle = put(&mut s, 1, Zone::Battlefield, "Grizzly Bears");
    mana(&mut s, 0, &[ManaColor::Colorless, ManaColor::Colorless, ManaColor::Colorless, ManaColor::Black]);
    assert!(offered(&s, assassin, 0).is_empty(), "nothing is blocking before combat");
    let mut s = block(attack(s, &[giant]), crab, giant);
    mana(&mut s, 0, &[ManaColor::Colorless, ManaColor::Colorless, ManaColor::Colorless, ManaColor::Black]);
    assert_eq!(s.priority.player, 0, "player 0 can act after blockers");
    assert_eq!(offered(&s, assassin, 0), vec![TargetChoice::Object(crab)], "the blocker, not {idle} or {giant}");
    let s = activate(s, assassin, 0, crab);
    assert_eq!(waiting(&s), vec![(assassin, 0, Some(crab))]);
    let s = damage_dealt(s);
    assert!(on_battlefield(&s, crab), "not before end of combat");
    assert!(!on_battlefield(&end_of_combat(s), crab));
}

/// Dwarven Sea Clan deals its 2 damage at end of combat, and it is the Sea
/// Clan that deals it. (Its ability is still held to sorcery timing, when
/// nothing is attacking or blocking: the file's remaining gap.)
#[test]
fn dwarven_sea_clan_deals_its_damage_at_end_of_combat() {
    let mut s = board();
    let clan = put(&mut s, 0, Zone::Battlefield, "Dwarven Sea Clan");
    let giant = put(&mut s, 0, Zone::Battlefield, "Hill Giant");
    let crab = put(&mut s, 1, Zone::Battlefield, CRAB);
    let s = activate(s, clan, 0, crab);
    assert_eq!(waiting(&s), vec![(clan, 0, Some(crab))]);
    let s = damage_dealt(attack(s, &[giant]));
    assert!(damage_to(&s, clan, crab, false).is_empty(), "not before end of combat");
    let s = end_of_combat_begins(s);
    assert_eq!(on_the_stack(&s), vec![(clan, 0)]);
    let s = end_of_combat(s);
    assert_eq!(damage_to(&s, clan, crab, false), vec![2], "2 damage from the Sea Clan");
    assert_eq!(s.objects.get(crab).unwrap().damage_marked, 2);
}

/// Goblin Sappers: the first ability destroys the creature and the Sappers at
/// end of combat, the second the creature only.
#[test]
fn goblin_sappers_destroys_at_end_of_combat() {
    for (index, cost, sappers_stay) in [(0, 2, false), (1, 4, true)] {
        let mut s = board();
        let sappers = put(&mut s, 0, Zone::Battlefield, "Goblin Sappers");
        let crab = put(&mut s, 0, Zone::Battlefield, CRAB);
        mana(&mut s, 0, &vec![ManaColor::Red; cost]);
        let s = activate(s, sappers, index, crab);
        assert_eq!(waiting(&s), vec![(sappers, 0, Some(crab))], "the Sappers' delayed ability about the creature");
        let s = damage_dealt(attack(s, &[crab]));
        assert!(on_battlefield(&s, crab) && on_battlefield(&s, sappers), "not before end of combat");
        let s = end_of_combat(s);
        assert!(!on_battlefield(&s, crab), "ability {index}: the creature is destroyed");
        assert_eq!(on_battlefield(&s, sappers), sappers_stay, "ability {index}: the Sappers");
    }
}

/// Contempt: the creature and the Aura go back at end of combat, by one
/// delayed ability of the Aura's.
#[test]
fn contempt_returns_the_creature_and_itself_at_end_of_combat() {
    let mut s = board();
    let crab = put(&mut s, 0, Zone::Battlefield, CRAB);
    let contempt = put(&mut s, 0, Zone::Battlefield, "Contempt");
    Effect::Attach { equipment_or_aura: contempt, target: crab }.execute(&mut s);
    assert_eq!(s.objects.get(contempt).unwrap().attached_to, Some(crab));
    let s = attack(s, &[crab]);
    assert_eq!(waiting(&s), vec![(contempt, 0, Some(crab))], "one delayed ability, the Aura's");
    let s = damage_dealt(s);
    assert!(on_battlefield(&s, crab) && on_battlefield(&s, contempt), "not before end of combat");
    let s = end_of_combat(s);
    assert_eq!((zone_of(&s, CRAB), zone_of(&s, "Contempt")), (Zone::Hand(0), Zone::Hand(0)));
}

// ---- a token that is sacrificed at end of combat ---------------------------

fn sacrificed(s: &GameState) -> Vec<ObjectId> {
    s.event_log.iter().filter_map(|e| match e {
        GameEvent::Sacrifice { object_id, .. } => Some(*object_id),
        _ => None,
    }).collect()
}

/// The one token named `name` on the battlefield.
fn token(s: &GameState, name: &str) -> ObjectId {
    let found = named_in(s, Zone::Battlefield, name);
    assert_eq!(found.len(), 1, "one {name}: {found:?}");
    found[0]
}

fn is_attacking(s: &GameState, id: ObjectId) -> bool {
    s.combat.as_ref().is_some_and(|c| c.is_attacker(id))
}

/// Gemini Engine's Twin: attacking and untapped, as big as the Engine is,
/// and sacrificed at end of combat by the Engine's delayed ability.
#[test]
fn gemini_engines_twin_is_sacrificed_at_end_of_combat() {
    let mut s = board();
    let engine = put(&mut s, 0, Zone::Battlefield, "Gemini Engine");
    Effect::AddCounters { target: engine, kind: CounterKind::PlusOnePlusOne, count: 2 }.execute(&mut s);
    let s = attack(s, &[engine]);
    let twin = token(&s, "Twin");
    let t = s.objects.get(twin).unwrap();
    assert!(is_attacking(&s, twin) && !t.status.tapped, "attacking, and not tapped");
    assert_eq!((script::power_of(&s, twin), script::toughness_of(&s, twin)), (5, 6), "the Engine's 3/4 with two counters");
    assert_eq!(waiting(&s), vec![(engine, 0, Some(twin))], "the Engine's delayed ability about the Twin");
    let s = damage_dealt(s);
    assert!(on_battlefield(&s, twin), "it deals its damage first");
    let s = end_of_combat(s);
    assert!(!on_battlefield(&s, twin));
    assert_eq!(sacrificed(&s), vec![twin]);
}

/// Kavaron Harrier: the Robot only for {2}, tapped and attacking, sacrificed
/// at end of combat.
#[test]
fn kavaron_harriers_robot_costs_two_and_is_sacrificed_at_end_of_combat() {
    for pays in [true, false] {
        let mut s = board();
        let harrier = put(&mut s, 0, Zone::Battlefield, "Kavaron Harrier");
        let mut s = declare(s, &[harrier]);
        if pays { mana(&mut s, 0, &[ManaColor::Colorless, ManaColor::Colorless]); }
        let s = resolve(s);
        let s = resolve(act(s, "the choice to pay", |a| matches!(a, Action::SubmitResolutionChoice {
            response: ChoiceResponse::PayOrDecline { pay } | ChoiceResponse::OptionalCost { pay }, .. } if *pay == pays)));
        if !pays {
            assert!(named_in(&s, Zone::Battlefield, "Robot").is_empty() && waiting(&s).is_empty(), "no {{2}}, no Robot");
            continue;
        }
        let robot = token(&s, "Robot");
        assert!(is_attacking(&s, robot) && s.objects.get(robot).unwrap().status.tapped, "tapped and attacking");
        assert_eq!(waiting(&s), vec![(harrier, 0, Some(robot))]);
        let s = end_of_combat(damage_dealt(s));
        assert_eq!(sacrificed(&s), vec![robot]);
    }
}

/// Mordor Trebuchet's Ballistic Boulder is sacrificed at end of combat.
#[test]
fn mordor_trebuchets_boulder_is_sacrificed_at_end_of_combat() {
    let mut s = board();
    let trebuchet = put(&mut s, 0, Zone::Battlefield, "Mordor Trebuchet");
    let goblin = put(&mut s, 0, Zone::Battlefield, "Mons's Goblin Raiders");
    let s = attack(s, &[goblin]);
    let boulder = token(&s, "Ballistic Boulder");
    assert!(is_attacking(&s, boulder) && s.objects.get(boulder).unwrap().status.tapped, "tapped and attacking");
    assert_eq!(waiting(&s), vec![(trebuchet, 0, Some(boulder))]);
    let s = end_of_combat(damage_dealt(s));
    assert_eq!(sacrificed(&s), vec![boulder]);
}
