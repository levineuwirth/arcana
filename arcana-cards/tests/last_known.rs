// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! What an ability asks about a permanent that has left is answered as it last
//! existed (CR 608.2h; A1.5el): its counters, its power and toughness, and who
//! controlled it. So is what it was when it deals damage afterwards (A1.5ep).
//! A trigger judges it the same way (A1.5fi, A1.5fe), a copy of it is a copy
//! of what it was (A1.5ez), and "that card" is found where it went (A1.5ed).

use arcana_core::actions::Action;
use arcana_core::engine;
use arcana_core::effects::{Effect, KeywordAbility, ProtectionQuality};
use arcana_core::combat::{AttackerDeclaration, DefendingEntity};
use arcana_core::events::{DamageTarget, GameEvent, MoveCause};
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectFilter, TargetChoice, TargetFilter};
use arcana_core::triggers::{PendingTrigger, TriggerCondition};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{Color, ColorSet, CounterKind, ManaColor, PlayerId, PtValue, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

const INSTANT: &str = "Test Instant";
const CREATURE: &str = "Test Creature";
const BEAR: &str = "Test Bear";
const GIANT: &str = "Test Giant";
const LEGEND: &str = "Test Legend";

fn registry() -> CardRegistry {
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    let instant = reg.interner_mut().intern(INSTANT);
    reg.register(CardDefinition::new(instant, Characteristics {
        name: instant,
        mana_cost: Some(ManaCost::parse("{0}").unwrap()),
        types: TypeLine::INSTANT.into(),
        ..Default::default()
    }).with_spell_ability(SpellAbilityDef {
        text: INSTANT.into(), target_requirements: Vec::new(), modal: None, effect: |_, _, _| Vec::new(),
    }));
    for (name, pt) in [(CREATURE, 1), (BEAR, 2), (GIANT, 4), (LEGEND, 4)] {
        let legendary = if name == LEGEND { SupertypeSet::LEGENDARY } else { 0 };
        let name = reg.interner_mut().intern(name);
        reg.register(CardDefinition::new(name, Characteristics {
            name,
            supertypes: SupertypeSet(legendary),
            mana_cost: Some(ManaCost::parse("{0}").unwrap()),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(pt)),
            toughness: Some(PtValue::Fixed(pt)),
            ..Default::default()
        }));
    }
    reg
}

fn put(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let card = reg.card_id_by_name(name).expect("a registered card");
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

/// Player 0's main phase, libraries stocked.
fn table(reg: &CardRegistry) -> GameState {
    let mut s = GameState::new(2, 7);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    for p in [0, 1] { for _ in 0..10 { put(&mut s, reg, p, Zone::Library(p), CREATURE); } }
    s.priority.give_to(0);
    s
}

/// `name` enters the battlefield under `p`'s control.
fn enters(s: &mut GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> ObjectId {
    let id = put(s, reg, p, Zone::Hand(p), name);
    s.move_object_to_zone(id, Zone::Battlefield, MoveCause::SpellResolution).expect("it enters")
}

fn dies(s: &mut GameState, id: ObjectId) {
    let owner = s.objects.get(id).expect("on the battlefield").owner;
    s.move_object_to_zone(id, Zone::Graveyard(owner), MoveCause::StateBasedAction);
}

/// `p` casts `name`, which is now on the stack.
fn announce(mut s: GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> GameState {
    s.priority.give_to(p);
    let id = put(&mut s, reg, p, Zone::Hand(p), name);
    let action = legal_actions(&s, reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == id))
        .unwrap_or_else(|| panic!("{name} is castable"));
    engine::step(s, action, reg).0
}

/// `p` casts `name`, and the stack empties.
fn cast(s: GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> GameState {
    resolve_all(announce(s, reg, p, name), reg)
}

fn resolve_all(s: GameState, reg: &CardRegistry) -> GameState {
    pass_until(s, reg, |s| s.stack_is_empty() && s.pending_choice.is_none())
}


/// Pass, or take the first action where there is no passing, until `stop`.
fn pass_until(mut s: GameState, reg: &CardRegistry, stop: impl Fn(&GameState) -> bool) -> GameState {
    for _ in 0..200 {
        if stop(&s) { return s; }
        let acts = legal_actions(&s, reg);
        // A target is the opponent if it may be, and otherwise some object.
        let naming = |what: &str| acts.iter().find(|a| format!("{a:?}").contains(what));
        let act = acts.iter().find(|a| a.is_pass())
            .or_else(|| naming("Player(1)")).or_else(|| naming("Object("))
            .or_else(|| acts.first()).expect("an action").clone();
        (s, _) = engine::step(s, act, reg);
    }
    panic!("never reached");
}

fn pump(s: &mut GameState, target: ObjectId, power: i32, toughness: i32) {
    s.add_continuous_effect(ContinuousEffect::pump(target, target, power, toughness, Duration::EndOfTurn));
}

/// What a payoff can change: for each player life, hand and library, and the
/// tokens, counters, damage and total power and toughness on the battlefield.
fn seen(s: &GameState) -> String {
    let players: Vec<_> = [0, 1].map(|p| (s.player(p).life, script::hand_size(s, p),
        s.player(p).library_top_to_bottom.len())).to_vec();
    let board: Vec<_> = s.objects.objects_in_zone(Zone::Battlefield).collect();
    let sum = |f: &dyn Fn(&GameObject) -> i32| board.iter().map(|o| f(o)).sum::<i32>();
    format!("{players:?} {} {} {} {} {}", board.iter().filter(|o| o.is_token).count(),
        sum(&|o| o.count_counters(CounterKind::PlusOnePlusOne) as i32
            - o.count_counters(CounterKind::MinusOneMinusOne) as i32),
        sum(&|o| s.computed_power(o.id).unwrap_or(0)),
        sum(&|o| s.computed_toughness(o.id).unwrap_or(0)), sum(&|o| o.damage_marked as i32))
}

/// `name` dies with two creatures of each player looking on, after `prepare`.
fn after_death(reg: &CardRegistry, name: &str, prepare: impl Fn(&mut GameState, ObjectId)) -> String {
    let mut s = table(reg);
    for (p, card) in [(0, LEGEND), (0, GIANT), (1, GIANT), (1, GIANT)] {
        put(&mut s, reg, p, Zone::Battlefield, card);
    }
    let id = put(&mut s, reg, 0, Zone::Battlefield, name);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Black, 6, 0);
    prepare(&mut s, id);
    dies(&mut s, id);
    seen(&cast(s, reg, 0, INSTANT))
}

/// Every card that pays for the counters it had pays more for three than for
/// one.
#[test]
fn counters_on_the_dead_are_counted() {
    use CounterKind::{MinusOneMinusOne as MINUS, PlusOnePlusOne as PLUS};
    let mut reg = registry();
    let [age, oil, possession] = ["age", "oil", "possession"]
        .map(|n| CounterKind::Named(reg.interner_mut().intern(n)));
    let mut silent = Vec::new();
    for (names, kind) in [
        (&["Toothy, Imaginary Friend", "Omarthis, Ghostfire Initiate", "Marketback Walker",
            "Servant of the Scale", "Dockworker Drone", "Aerith Gainsborough", "Vogar, Necropolis Tyrant",
            "Bloodtracker", "Hooded Hydra", "Chasm Skulker", "Kinsbaile Borderguard", "Boss's Chauffeur",
            "Iron Apprentice", "Thought Gorger", "Selfless Police Captain", "Star Pupil", "Bone Devourer",
            "Big Mother Mouser", "Parish-Blade Trainee", "Grakmaw, Skyclave Ravager",
            "Scolding Administrator"][..], PLUS),
        (&["Soulstinger", "Dusk Urchins", "Grief Tyrant", "Oft-Nabbed Goat"], MINUS),
        (&["Arctic Nishoba", "Jötun Owl Keeper", "Vexing Sphinx", "Revered Unicorn"], age),
        (&["Watchful Blisterzoa"], oil),
        (&["Unwilling Vessel"], possession),
    ] {
        for name in names {
            let with = |n| after_death(&reg, name, |s, id|
                s.objects.get_mut(id).unwrap().add_counters(kind.clone(), n));
            if with(1) == with(3) { silent.push(*name); }
        }
    }
    assert!(silent.is_empty(), "{silent:?}");
}

/// Every card that pays for the power or toughness it had sees a pump. (Left
/// out for the boards they need: Attendant of Vraska, Dinosaur Egg.)
#[test]
fn the_power_of_the_dead_counts_effects() {
    let reg = registry();
    let mut silent = Vec::new();
    for name in [
        "Heartfire Hero", "Thought Sponge", "Nadier, Agent of the Duskenel", "Orca, Siege Demon",
        "Balduvian Berserker", "Infernal Phantom", "Juri, Master of the Revue",
        "Evereth, Viceroy of Plunder", "Elenda's Hierophant", "Elenda, the Dusk Rose",
        "Rapacious Guest", "Goblin Fireleaper", "Bottle Golems", "Nested Shambler", "Conclave Mentor",
        "Bloated Processor", "Furnace Gremlin", "Mortis Dogs", "Cacophony Scamp", "Ukkima, Stalking Shadow",
        "Paladin of Atonement", "Termagant Swarm", "Raffine's Silencer", "Goldvein Hydra", "Lifeblood Hydra",
        "Packsong Pup", "Dreadhorde Butcher", "Flaming Tyrannosaurus", "Faerie Bladecrafter",
        "Fireblade Charger",
    ] {
        let with = |n| after_death(&reg, name, |s, id| pump(s, id, n, n));
        if with(1) == with(3) { silent.push(name); }
    }
    assert!(silent.is_empty(), "{silent:?}");
}

/// "Whenever another creature dies", its controller, power and counters are
/// those it had, also for a creature someone had taken.
#[test]
fn another_creature_is_remembered_too() {
    let reg = registry();
    for stolen in [false, true] {
        for (watcher, lost) in [("Massacre Wurm", 2), ("Patron of the Nezumi", 1), ("Assault Intercessor", 2),
            ("Gimli, Counter of Kills", 1), ("Shriek, Treblemaker", 1)]
        {
            let mut s = table(&reg);
            put(&mut s, &reg, 0, Zone::Battlefield, watcher);
            let victim = put(&mut s, &reg, if stolen { 0 } else { 1 }, Zone::Battlefield, BEAR);
            s.objects.get_mut(victim).unwrap().controller = 1;
            dies(&mut s, victim);
            let s = cast(s, &reg, 0, INSTANT);
            assert_eq!(s.player(1).life, 20 - lost, "{watcher}: its controller, stolen: {stolen}");
        }
    }

    // Your own creature: a 2/2 with two counters, and a +1/+0. The watcher
    // has one counter already, which keeps Reyhan (0/0) alive.
    let mine = |watcher: &str| {
        let mut s = table(&reg);
        let watcher = put(&mut s, &reg, 0, Zone::Battlefield, watcher);
        s.objects.get_mut(watcher).unwrap().add_counters(CounterKind::PlusOnePlusOne, 1);
        let victim = put(&mut s, &reg, 0, Zone::Battlefield, BEAR);
        s.objects.get_mut(victim).unwrap().add_counters(CounterKind::PlusOnePlusOne, 2);
        pump(&mut s, victim, 1, 0);
        dies(&mut s, victim);
        let s = cast(s, &reg, 0, INSTANT);
        (s.player(1).life, s.objects.get(watcher).unwrap().count_counters(CounterKind::PlusOnePlusOne))
    };
    assert_eq!(mine("Stalking Vengeance").0, 15, "damage equal to its power");
    assert_eq!(mine("Kresh the Bloodbraided").1, 1 + 5, "counters equal to its power");
    for watcher in ["Reyhan, Last of the Abzan", "Host of the Hereafter"] {
        assert_eq!(mine(watcher).1, 1 + 2, "{watcher}: the counters it had");
    }
}

/// "Sacrifice this creature: it deals damage equal to its power", and "draw a
/// card, then one for each quest counter on it".
#[test]
fn a_source_sacrificed_to_pay_is_read_as_it_was() {
    let reg = registry();
    let activate = |name: &str, prepare: &dyn Fn(&mut GameState, ObjectId)| {
        let mut s = table(&reg);
        let id = put(&mut s, &reg, 0, Zone::Battlefield, name);
        s.objects.get_mut(id).unwrap().status.summoning_sick = false;
        s.player_mut(0).mana_pool.add_mana(ManaColor::Colorless, 6, 0);
        prepare(&mut s, id);
        let act = legal_actions(&s, &reg).into_iter().find(|a| matches!(a,
            Action::ActivateAbility { source, targets, .. } if *source == id
                && (targets.targets.is_empty() || format!("{targets:?}").contains("Player(1)")))).expect("its ability");
        let (s, _) = engine::step(s, act, &reg);
        assert!(s.objects.get(id).is_none(), "{name} is sacrificed");
        resolve_all(s, &reg)
    };
    let s = activate("Ghitu Fire-Eater", &|s, id| pump(s, id, 3, 0));
    assert_eq!(s.player(1).life, 15, "a 2/2 with +3/+0");
    let s = activate("ED-E, Lonesome Eyebot", &|s, id|
        s.objects.get_mut(id).unwrap().add_counters(CounterKind::Quest, 2));
    assert_eq!(script::hand_size(&s, 0), 3);
}

/// What has left does not fight (CR 701.14b), and a target that has left does
/// nothing (CR 608.2b), though its power is remembered.
#[test]
fn the_dead_do_not_fight() {
    let reg = registry();
    let mut s = table(&reg);
    let foe = put(&mut s, &reg, 1, Zone::Battlefield, "Mycoid Shepherd");
    let brawler = enters(&mut s, &reg, 0, "Pheres-Band Brawler");
    let mut s = pass_until(announce(s, &reg, 1, INSTANT), &reg, |s| s.pending_choice.is_none()
        && s.stack.iter().any(|e| e.source == brawler));
    assert_eq!(s.stack.last().unwrap().targets.targets.first(), Some(&TargetChoice::Object(foe)));
    dies(&mut s, brawler);
    let s = resolve_all(s, &reg);
    assert_eq!(s.objects.get(foe).unwrap().damage_marked, 0);

    for dead in [false, true] {
        let mut s = table(&reg);
        let biter = put(&mut s, &reg, 0, Zone::Battlefield, GIANT);
        let foe = put(&mut s, &reg, 1, Zone::Battlefield, "Mycoid Shepherd");
        pump(&mut s, foe, 0, 9);
        s.player_mut(0).mana_pool.add_mana(ManaColor::Green, 2, 0);
        let mut s = announce(s, &reg, 0, "Rabid Bite");
        if dead { dies(&mut s, biter); }
        let s = resolve_all(s, &reg);
        assert_eq!(s.objects.get(foe).unwrap().damage_marked, if dead { 0 } else { 4 });
    }
}

/// "Put a counter on this, then … for each": one that has left gets no
/// counter, and the rest are still counted.
#[test]
fn a_counter_not_placed_is_not_counted() {
    for (leaves, soldiers) in [(false, 3), (true, 2)] {
        let mut reg = registry();
        let muster = CounterKind::Named(reg.interner_mut().intern("muster"));
        let mut s = table(&reg);
        let legion = put(&mut s, &reg, 1, Zone::Battlefield, "Assemble the Legion");
        s.objects.get_mut(legion).unwrap().add_counters(muster, 2);
        let mut s = pass_until(s, &reg, |s| s.stack.iter().any(|e| e.source == legion));
        if leaves { dies(&mut s, legion); }
        let s = resolve_all(s, &reg);
        assert_eq!(s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token).count(), soldiers, "leaves: {leaves}");
    }
}

/// `source` is red and has `keywords`, by effects that end as it leaves.
fn grant(s: &mut GameState, source: ObjectId, keywords: &[KeywordAbility]) {
    for k in keywords {
        s.add_continuous_effect(ContinuousEffect::grant_keyword(source, source, k.clone(), Duration::EndOfTurn));
    }
    s.add_continuous_effect(ContinuousEffect::set_color(source, source, ColorSet::red(), Duration::EndOfTurn));
}

/// Damage from a source that has left has the keywords it had, and lifelink
/// is for whoever controlled it (CR 702.2b, 702.15b, 702.80a, 702.90b).
#[test]
fn damage_from_the_dead_keeps_its_keywords() {
    let reg = registry();
    for leaves in [false, true] {
        let hit = |keywords: &[KeywordAbility], player: bool| {
            let mut s = table(&reg);
            let foe = put(&mut s, &reg, 1, Zone::Battlefield, GIANT);
            let source = put(&mut s, &reg, 0, Zone::Battlefield, BEAR);
            grant(&mut s, source, keywords);
            s.objects.get_mut(source).unwrap().controller = 1;
            if leaves { dies(&mut s, source); }
            let target = if player { DamageTarget::Player(0) } else { DamageTarget::Object(foe) };
            s.deal_damage(source, target, 2, false);
            let foe = s.objects.get(foe).unwrap();
            (foe.damage_marked, foe.count_counters(CounterKind::MinusOneMinusOne), foe.has_deathtouch_damage,
                s.player(0).life, s.player(1).life, s.player(0).poison_counters)
        };
        use KeywordAbility::{Deathtouch, Infect, Lifelink, Wither};
        assert_eq!(hit(&[], false), (2, 0, false, 20, 20, 0), "leaves: {leaves}");
        assert_eq!(hit(&[Deathtouch], false), (2, 0, true, 20, 20, 0), "leaves: {leaves}");
        assert_eq!(hit(&[Wither], false), (0, 2, false, 20, 20, 0), "leaves: {leaves}");
        assert_eq!(hit(&[Lifelink], false), (2, 0, false, 20, 22, 0), "its controller, leaves: {leaves}");
        assert_eq!(hit(&[Infect], true), (0, 0, false, 20, 20, 2), "leaves: {leaves}");
    }
}

/// Protection, prevention, doubling and "whenever a red source deals damage"
/// ask what a source that has left was.
#[test]
fn damage_from_the_dead_is_from_a_red_creature() {
    let reg = registry();
    for leaves in [false, true] {
        // `other` is a permanent of player 0 that watches the source.
        let hit = |other: Option<&str>, shield: bool| {
            let mut s = table(&reg);
            if let Some(other) = other {
                enters(&mut s, &reg, 0, other);
                s = cast(s, &reg, 0, INSTANT);
            }
            let foe = put(&mut s, &reg, 1, Zone::Battlefield, GIANT);
            if shield {
                s.objects.get_mut(foe).unwrap().characteristics.keywords
                    .push(KeywordAbility::Protection(ProtectionQuality::Color(Color::Red)));
            }
            let source = put(&mut s, &reg, 0, Zone::Battlefield, BEAR);
            grant(&mut s, source, &[]);
            if leaves { dies(&mut s, source); }
            s.deal_damage(source, DamageTarget::Object(foe), 1, false);
            s.deal_damage(source, DamageTarget::Player(0), 3, false);
            let red = TriggerCondition::DamageDealt {
                source_filter: ObjectFilter::creature().with_colors(ColorSet::red()),
                target_filter: TargetFilter::Player, combat_only: false,
            };
            let event = GameEvent::DamageDealt {
                source, target: DamageTarget::Player(0), amount: 3, is_combat: false,
            };
            assert!(red.matches(&event, foe, 1, &s), "leaves: {leaves}");
            (s.objects.get(foe).unwrap().damage_marked, s.player(0).life)
        };
        assert_eq!(hit(None, false), (1, 17), "leaves: {leaves}");
        assert_eq!(hit(None, true), (0, 17), "protection from red, leaves: {leaves}");
        assert_eq!(hit(Some("Sphere of Law"), false), (1, 19), "leaves: {leaves}");
        assert_eq!(hit(Some("Gratuitous Violence"), false), (2, 14), "leaves: {leaves}");
    }
}

/// The same through a card: "Sacrifice this creature: it deals damage equal to
/// its power to any target".
#[test]
fn a_sacrificed_lifelinker_gains_life() {
    let reg = registry();
    let mut s = table(&reg);
    let id = put(&mut s, &reg, 0, Zone::Battlefield, "Ghitu Fire-Eater");
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    grant(&mut s, id, &[KeywordAbility::Lifelink]);
    let act = legal_actions(&s, &reg).into_iter().find(|a| matches!(a,
        Action::ActivateAbility { source, targets, .. } if *source == id
            && format!("{targets:?}").contains("Player(1)"))).expect("its ability");
    let (s, _) = engine::step(s, act, &reg);
    assert!(s.objects.get(id).is_none(), "sacrificed");
    let s = resolve_all(s, &reg);
    assert_eq!((s.player(0).life, s.player(1).life), (22, 18));
}

/// `name` has `n` counters of `kind`, and its ability goes on the stack: the
/// last of its triggers whose condition is `trigger`, or else its first
/// ability that can be activated. If it `leaves`, it is exiled in response.
fn in_response(reg: &CardRegistry, name: &str, trigger: Option<&str>,
    kind: CounterKind, n: u32, mana: &[(ManaColor, u32)], leaves: bool) -> GameState {
    let mut s = table(reg);
    for (p, card) in [(0, LEGEND), (0, CREATURE), (0, "Llanowar Elves"), (0, "Eight-and-a-Half-Tails"),
        (1, GIANT), (1, "Savannah Lions"), (1, "Centaur Courser")] {
        put(&mut s, reg, p, Zone::Battlefield, card);
    }
    let id = put(&mut s, reg, 0, Zone::Battlefield, name);
    let card = s.objects.get(id).unwrap().card_id;
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    s.objects.get_mut(id).unwrap().add_counters(kind, n);
    for (color, k) in mana { s.player_mut(0).mana_pool.add_mana(*color, *k, 0); }
    if let Some(cond) = trigger {
        let ability = reg.get(card).unwrap().triggered_abilities.iter()
            .filter(|t| format!("{:?}", t.trigger_condition).starts_with(cond)).last()
            .unwrap_or_else(|| panic!("{name} has a {cond} trigger"));
        s.pending_trigger_queue.push_back(PendingTrigger {
            source: id, trigger_id: ability.id, controller: 0,
            // It attacks alone, for "whenever a creature you control attacks
            // alone"; the other triggers here do not read the event.
            trigger_event: GameEvent::AttacksDeclared { attackers: vec![AttackerDeclaration {
                attacker: id, defending: DefendingEntity::Player(1) }] },
            targets: Default::default(), effect_override: None,
            intervening_if: ability.intervening_if, affected: None,
        });
        // Casting the instant puts the trigger on the stack above it.
        s = announce(s, reg, 0, INSTANT);
    } else {
        // Aimed at the opponent if it may be, and never at itself.
        let acts: Vec<_> = legal_actions(&s, reg).into_iter().filter(|a| matches!(a,
            Action::ActivateAbility { source, targets, .. } if *source == id
                && !targets.targets.contains(&TargetChoice::Object(id)))).collect();
        let act = acts.iter().find(|a| format!("{a:?}").contains("Player(1)"))
            .or_else(|| acts.first()).unwrap_or_else(|| panic!("{name} can be activated")).clone();
        s = engine::step(s, act, reg).0;
    }
    s = pass_until(s, reg, |s| s.pending_choice.is_none());
    assert!(!s.stack_is_empty(), "{name}'s ability waits on the stack");
    if leaves {
        s.move_object_to_zone(id, Zone::Exile, MoveCause::AbilityResolution).expect("it is exiled");
    }
    resolve_all(s, reg)
}

/// A card removed in response to its own ability is read as it last was: the
/// ability counts the counters it had (A1.5eq). One that puts a counter on
/// itself first does not count that one, as it is not put there, but does
/// when it stays. (Left out
/// for the boards they need: Bloodthirsty Ogre, Daru Stinger, Kjeldoran
/// Javelineer.)
#[test]
fn own_counters_are_counted_when_removed_in_response() {
    use CounterKind::{Charge as CHARGE, PlusOnePlusOne as PLUS};
    let mut reg = registry();
    let [infection, devotion] = ["infection", "devotion"]
        .map(|n| CounterKind::Named(reg.interner_mut().intern(n)));
    let (green, mut silent) = ([(ManaColor::Green, 6)], Vec::new());
    for (name, trigger, kind, mana, [a, b]) in [
        ("Diseased Vermin", Some("StepBegins"), infection.clone(), &[][..], [1, 3]),
        ("Lightning Reaver", Some("StepBegins"), CHARGE, &[], [1, 3]),
        ("Necroplasm", Some("StepBegins"), PLUS, &[], [1, 3]),
        ("Walking Archive", Some("StepBegins"), PLUS, &[], [1, 3]),
        ("Fell Beast of Mordor", Some("SelfAttacks"), PLUS, &[], [1, 3]),
        ("Surrakar Spellblade", Some("DamageDealt"), CHARGE, &[], [1, 3]),
        ("Bess, Soul Nourisher", Some("SelfAttacks"), PLUS, &[], [1, 3]),
        ("Goblin Razerunners", Some("StepBegins"), PLUS, &[], [1, 3]),
        ("Preyseizer Dragon", Some("SelfAttacks"), PLUS, &[], [1, 3]),
        ("Ribtruss Roaster", Some("StepBegins"), PLUS, &[], [1, 3]),
        ("Pious Kitsune", Some("StepBegins"), devotion.clone(), &[], [1, 3]),
        ("Savanti Romero, Time's Exile", Some("PhaseBegins"), PLUS, &[], [1, 3]),
        // Four searches; three would, if the fourth were put on it.
        ("Ayara's Oathsworn", Some("DamageDealt"), PLUS, &[], [3, 4]),
        ("Canopy Crawler", None, PLUS, &[], [1, 3]),
        ("Haldir, Lórien Lieutenant", None, PLUS, &green[..], [1, 3]),
        ("Molten Hydra", None, PLUS, &[], [1, 3]),
        ("Hei Bai, Spirit of Balance", Some("SelfLeavesBattlefield"), PLUS, &[], [1, 3]),
        ("Maga, Traitor to Mortals", Some("SelfEntersBattlefield"), PLUS, &[], [1, 3]),
    ] {
        let with = |n| seen(&in_response(&reg, name, trigger, kind.clone(), n, mana, true));
        if with(a) == with(b) { silent.push(name); }
    }
    // Three counters, and a fourth only if it stays.
    let mut wrong = Vec::new();
    for (leaves, more) in [(true, 0), (false, 1)] {
        let run = |name, trigger, kind| in_response(&reg, name, Some(trigger), kind, 3, &[], leaves);
        let mut check = |what: &str, got: i64, want: i64|
            if got != want { wrong.push(format!("{what}, leaves: {leaves}: {got}, not {want}")); };
        check("Pious Kitsune", run("Pious Kitsune", "StepBegins", devotion.clone()).player(0).life.into(), 23 + more);
        check("Savanti Romero", run("Savanti Romero, Time's Exile", "PhaseBegins", PLUS).player(0).life.into(), 17 - more);
        // Four counters search; three do only if the fourth is put on it.
        let s = run("Ayara's Oathsworn", "DamageDealt", PLUS);
        check("Ayara's Oathsworn", script::hand_size(&s, 0) as i64, more);
        // Spider-Man Noir's lone attacker is itself: surveil 3, or 4.
        let s = run("Spider-Man Noir", "AttacksAlone", PLUS);
        let surveiled: i64 = s.event_log.iter()
            .map(|e| match e { GameEvent::Surveil { count, .. } => *count as i64, _ => 0 }).sum();
        check("Spider-Man Noir", surveiled, 3 + more);
    }
    assert!(silent.is_empty() && wrong.is_empty(), "{silent:?} {wrong:?}");
}

// ---- what a trigger, a copy and "that card" know of the departed ------------

fn name_of(reg: &CardRegistry, o: &GameObject) -> String {
    reg.interner().resolve(o.characteristics.name).unwrap_or("?").to_string()
}

/// The names in `zone`, sorted; a token's is marked.
fn names_in(s: &GameState, reg: &CardRegistry, zone: Zone) -> Vec<String> {
    let mut names: Vec<_> = s.objects.objects_in_zone(zone)
        .map(|o| format!("{}{}", name_of(reg, o), if o.is_token { " token" } else { "" })).collect();
    names.sort();
    names
}

/// The one permanent called `name`.
fn on_battlefield<'a>(s: &'a GameState, reg: &CardRegistry, name: &str) -> Option<&'a GameObject> {
    s.objects.objects_in_zone(Zone::Battlefield).find(|o| name_of(reg, o) == name)
}

/// Resolve everything, answering each yes-or-no with `yes`.
fn resolve_answering(mut s: GameState, reg: &CardRegistry, yes: bool) -> GameState {
    for _ in 0..200 {
        if s.stack_is_empty() && s.pending_choice.is_none() { return s; }
        let acts = legal_actions(&s, reg);
        let naming = |what: &str| acts.iter().find(|a| format!("{a:?}").contains(what));
        let act = naming(&format!("OptionalCost {{ pay: {yes} }}"))
            .or_else(|| naming(&format!("YesNo {{ answer: {yes} }}")))
            .or_else(|| acts.iter().find(|a| a.is_pass()))
            .or_else(|| naming("Player(1)")).or_else(|| naming("Object("))
            .or_else(|| acts.first()).expect("an action").clone();
        (s, _) = engine::step(s, act, reg);
    }
    panic!("never resolved");
}

/// `watcher` is on player 0's battlefield; `victim`, prepared, dies under
/// `owner`; everything resolves with each question answered `yes`.
fn after_a_death(
    reg: &CardRegistry, watcher: &str, owner: PlayerId, victim: &str, yes: bool,
    prepare: impl Fn(&mut GameState, ObjectId),
) -> GameState {
    let mut s = table(reg);
    enters(&mut s, reg, 0, watcher);
    put(&mut s, reg, 0, Zone::Battlefield, GIANT);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Black, 6, 0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::White, 2, 0);
    let x = put(&mut s, reg, owner, Zone::Battlefield, victim);
    prepare(&mut s, x);
    dies(&mut s, x);
    resolve_answering(announce(s, reg, 0, INSTANT), reg, yes)
}

/// On to the next end step, and what triggers there resolved.
fn to_the_end_step(s: GameState, reg: &CardRegistry) -> GameState {
    let s = pass_until(s, reg, |s| s.turn.step == Step::End);
    pass_until(s, reg, |s| s.stack_is_empty() && s.pending_choice.is_none())
}

fn flying(s: &mut GameState, id: ObjectId) {
    s.add_continuous_effect(ContinuousEffect::grant_keyword(id, id, KeywordAbility::Flying, Duration::EndOfTurn));
}

fn no_abilities(s: &mut GameState, id: ObjectId) {
    s.add_continuous_effect(ContinuousEffect::lose_all_abilities(id, id, Duration::EndOfTurn));
}

/// A trigger that watches for a kind of permanent leaving judges it as it
/// last existed (CR 603.10a): with the flying it had been given, without the
/// flying it had lost, with the type an effect had added.
#[test]
fn a_trigger_reads_the_dead_as_they_last_were() {
    let reg = registry();
    // Jackdaw Savior returns a creature card when another of yours with
    // flying dies; Luminous Broodmoth returns one that died without.
    for (victim, change, had_flying) in [
        ("Craw Wurm", None, false),
        ("Craw Wurm", Some(flying as fn(&mut GameState, ObjectId)), true),
        ("Wind Drake", None, true),
        ("Wind Drake", Some(no_abilities as fn(&mut GameState, ObjectId)), false),
    ] {
        let prepare = |s: &mut GameState, id: ObjectId| if let Some(f) = change { f(s, id) };
        let mut s = table(&reg);
        put(&mut s, &reg, 0, Zone::Battlefield, "Jackdaw Savior");
        put(&mut s, &reg, 0, Zone::Graveyard(0), BEAR);
        let x = put(&mut s, &reg, 0, Zone::Battlefield, victim);
        prepare(&mut s, x);
        dies(&mut s, x);
        let s = cast(s, &reg, 0, INSTANT);
        assert_eq!(on_battlefield(&s, &reg, BEAR).is_some(), had_flying,
            "Jackdaw Savior, {victim}, changed {}", change.is_some());

        let s = after_a_death(&reg, "Luminous Broodmoth", 0, victim, true, prepare);
        assert_eq!(on_battlefield(&s, &reg, victim).is_some(), !had_flying,
            "Luminous Broodmoth, {victim}, changed {}", change.is_some());
    }
    // Disciple of the Vault sees an artifact go, also a creature made one.
    for artifact in [false, true] {
        let s = after_a_death(&reg, "Disciple of the Vault", 0, BEAR, true, |s, id| if artifact {
            s.add_continuous_effect(ContinuousEffect::add_type(id, id, TypeLine::ARTIFACT.into(), Duration::EndOfTurn));
        });
        assert_eq!(s.player(1).life, if artifact { 19 } else { 20 });
    }
}

/// A creature dealt lethal damage has left by the time the damage is read,
/// and was still a creature dealt damage (A1.5fe).
#[test]
fn lethal_damage_is_still_damage_to_a_creature() {
    let reg = registry();
    let plus = |s: &GameState, name: &str| on_battlefield(s, &reg, name).unwrap()
        .count_counters(CounterKind::PlusOnePlusOne);
    for lethal in [false, true] {
        // "Deals combat damage to a creature"; "a creature an opponent
        // controls is dealt damage", which a creature of yours is not.
        for (watcher, victim_of, counters) in [("Mirri the Cursed", 1, 1), ("Kazarov, Sengir Pureblood", 1, 1),
            ("Kazarov, Sengir Pureblood", 0, 0)]
        {
            let mut s = table(&reg);
            let w = put(&mut s, &reg, 0, Zone::Battlefield, watcher);
            let victim = put(&mut s, &reg, victim_of, Zone::Battlefield, BEAR);
            if !lethal { pump(&mut s, victim, 0, 9); }
            s.deal_damage(w, DamageTarget::Object(victim), 2, true);
            let s = cast(s, &reg, 0, INSTANT);
            assert_eq!(s.objects.get(victim).is_none(), lethal);
            assert_eq!(plus(&s, watcher), counters, "{watcher}, lethal {lethal}, player {victim_of}'s");
        }
    }
    // Quilled Greatwurm watches "during your turn": a blocker of yours that
    // kills its attacker in the opponent's turn does not count.
    for turn_of in [0, 1] {
        let mut s = table(&reg);
        s.turn.active_player = turn_of;
        let wurm = put(&mut s, &reg, 0, Zone::Battlefield, "Quilled Greatwurm");
        let victim = put(&mut s, &reg, 1, Zone::Battlefield, BEAR);
        s.deal_damage(wurm, DamageTarget::Object(victim), 7, true);
        let s = announce(s, &reg, 0, INSTANT);
        assert_eq!(s.stack.iter().any(|e| e.source == wurm), turn_of == 0, "player {turn_of}'s turn");
    }
}

/// A token that is a copy of what has left copies it as it last existed (CR
/// 608.2h): its printed values, not its pump. A token multiplier doubles a
/// copy as it does any token.
#[test]
fn the_dead_are_copied_as_they_were() {
    let reg = registry();
    // Chronozoa, with no time counter on it, leaves two of itself.
    let mut s = table(&reg);
    let zoa = put(&mut s, &reg, 0, Zone::Battlefield, "Chronozoa");
    pump(&mut s, zoa, 2, 2);
    dies(&mut s, zoa);
    let s = cast(s, &reg, 0, INSTANT);
    let copies: Vec<_> = s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token).collect();
    assert_eq!(copies.len(), 2);
    for c in copies {
        assert_eq!((name_of(&reg, c).as_str(), c.controller), ("Chronozoa", 0));
        assert_eq!((s.computed_power(c.id), s.computed_toughness(c.id)), (Some(3), Some(3)));
        assert!(s.has_keyword(c.id, &KeywordAbility::Flying));
    }

    // Hofri Ghostforge exiles the card and keeps a copy.
    let s = after_a_death(&reg, "Hofri Ghostforge", 0, BEAR, true, |_, _| {});
    assert!(on_battlefield(&s, &reg, BEAR).is_some_and(|o| o.is_token));
    assert_eq!(names_in(&s, &reg, Zone::Exile), [BEAR]);

    // A permanent that is still there is copied as before; Doubling Season
    // makes it two.
    for (doubled, tokens) in [(false, 1), (true, 2)] {
        let mut s = table(&reg);
        if doubled { enters(&mut s, &reg, 0, "Doubling Season"); }
        let mut s = cast(s, &reg, 0, INSTANT);
        let bear = put(&mut s, &reg, 0, Zone::Battlefield, BEAR);
        Effect::CopyPermanent { target: bear }.execute(&mut s);
        assert_eq!(s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token).count(), tokens);
    }
}

/// "Return that card", "exile it": the card another permanent's ability
/// watched go is found in the graveyard it went to (CR 400.7; A1.5ed).
#[test]
fn that_card_is_found_where_it_went() {
    let reg = registry();
    let plain = |_: &mut GameState, _: ObjectId| {};
    let hand = |s: &GameState, p: PlayerId| names_in(s, &reg, Zone::Hand(p));

    // To its owner's hand: a legendary permanent for Yomiji, no other.
    let s = after_a_death(&reg, "Yomiji, Who Bars the Way", 1, LEGEND, true, plain);
    assert_eq!(hand(&s, 1), [LEGEND]);
    let s = after_a_death(&reg, "Yomiji, Who Bars the Way", 1, BEAR, true, plain);
    assert_eq!((hand(&s, 1).len(), names_in(&s, &reg, Zone::Graveyard(1))), (0, vec![BEAR.to_string()]));

    // To the top of the library, and into exile.
    let s = after_a_death(&reg, "Mortuary", 0, BEAR, true, plain);
    let top = *s.player(0).library_top_to_bottom.first().unwrap();
    assert_eq!(name_of(&reg, s.objects.get(top).unwrap()), BEAR);
    let s = after_a_death(&reg, "Planar Void", 1, BEAR, true, plain);
    assert_eq!(names_in(&s, &reg, Zone::Exile), [BEAR, INSTANT]);
    let s = after_a_death(&reg, "Patron of the Vein", 1, BEAR, true, plain);
    assert!(names_in(&s, &reg, Zone::Exile).contains(&BEAR.to_string()));

    // Unless the opponent pays: Athreos returns it to hand, Prince of
    // Thralls takes it.
    for pays in [false, true] {
        let s = after_a_death(&reg, "Athreos, God of Passage", 0, BEAR, pays, plain);
        assert_eq!((hand(&s, 0).len(), s.player(1).life), if pays { (0, 17) } else { (1, 20) });
        let s = after_a_death(&reg, "Prince of Thralls", 1, BEAR, pays, plain);
        assert_eq!((on_battlefield(&s, &reg, BEAR).map(|o| (o.controller, o.owner)), s.player(1).life),
            if pays { (None, 17) } else { (Some((0, 1)), 20) });
    }

    // If you pay, or if you choose to: under your control.
    let weakened = |s: &mut GameState, id: ObjectId| {
        s.objects.get_mut(id).unwrap().add_counters(CounterKind::MinusOneMinusOne, 1);
    };
    for (watcher, prepare) in [("Lim-Dûl the Necromancer", plain as fn(&mut GameState, ObjectId)),
        ("Necroskitter", weakened), ("The Reaper, King No More", weakened)]
    {
        for yes in [false, true] {
            let s = after_a_death(&reg, watcher, 1, GIANT, yes, prepare);
            let taken = s.objects.objects_in_zone(Zone::Battlefield)
                .any(|o| o.owner == 1 && o.controller == 0);
            assert_eq!(taken, yes, "{watcher}");
            assert_eq!(names_in(&s, &reg, Zone::Graveyard(1)).len(), if yes { 0 } else { 1 }, "{watcher}");
        }
    }
    // Necroskitter wants the counter the creature had.
    let s = after_a_death(&reg, "Necroskitter", 1, GIANT, true, plain);
    assert_eq!(names_in(&s, &reg, Zone::Graveyard(1)), [GIANT]);
}

/// The other cards the link reaches, whose files were right as written.
#[test]
fn cards_that_waited_for_the_link_do_what_they_say() {
    let reg = registry();
    let plain = |_: &mut GameState, _: ObjectId| {};
    let artifact = |s: &mut GameState, id: ObjectId| {
        s.add_continuous_effect(ContinuousEffect::add_type(id, id, TypeLine::ARTIFACT.into(), Duration::EndOfTurn));
    };
    let hand = |s: &GameState, p: PlayerId| names_in(s, &reg, Zone::Hand(p));

    for yes in [false, true] {
        // You may pay {1}{W}: to your hand.
        let s = after_a_death(&reg, "Sigil of the New Dawn", 0, BEAR, yes, plain);
        assert_eq!(hand(&s, 0).contains(&BEAR.to_string()), yes);
        // A nontoken artifact of yours, unless the opponent takes 3.
        let s = after_a_death(&reg, "Pia's Revolution", 0, BEAR, yes, artifact);
        assert_eq!((hand(&s, 0).contains(&BEAR.to_string()), s.player(1).life), if yes { (false, 17) } else { (true, 20) });
    }

    // Exiled: any nontoken creature for Koh, an opponent's for Mari.
    for watcher in ["Koh, the Face Stealer", "Mari, the Killing Quill"] {
        let s = after_a_death(&reg, watcher, 1, BEAR, true, plain);
        assert!(names_in(&s, &reg, Zone::Exile).contains(&BEAR.to_string()), "{watcher}");
    }

    // Tiana: an Equipment of yours, to hand at the next end step.
    let s = after_a_death(&reg, "Tiana, Ship's Caretaker", 0, "Bonesplitter", true, plain);
    assert!(!hand(&s, 0).contains(&"Bonesplitter".to_string()));
    assert!(hand(&to_the_end_step(s, &reg), 0).contains(&"Bonesplitter".to_string()));

    // Undead Alchemist: a creature card milled from an opponent's library is
    // exiled and replaced by a Zombie.
    let mut s = table(&reg);
    put(&mut s, &reg, 0, Zone::Battlefield, "Undead Alchemist");
    let milled = put(&mut s, &reg, 1, Zone::Library(1), BEAR);
    s.move_object_to_zone(milled, Zone::Graveyard(1), MoveCause::SpellResolution);
    let s = cast(s, &reg, 0, INSTANT);
    assert_eq!(names_in(&s, &reg, Zone::Exile), [BEAR]);
    assert!(on_battlefield(&s, &reg, "Zombie").is_some_and(|o| o.is_token && o.controller == 0));

    // Genestealer Patriarch: a copy of the infected creature that died.
    let infection = CounterKind::Named(reg.interner().lookup("infection").expect("interned"));
    let s = after_a_death(&reg, "Genestealer Patriarch", 1, BEAR, true,
        |s, id| s.objects.get_mut(id).unwrap().add_counters(infection.clone(), 1));
    assert!(on_battlefield(&s, &reg, BEAR).is_some_and(|o| o.is_token && o.controller == 0));
}

/// The cards the link reaches say more than "return it", and each says it.
#[test]
fn a_returned_card_meets_what_its_card_asks() {
    let reg = registry();
    let plain = |_: &mut GameState, _: ObjectId| {};
    let hand = |s: &GameState, p: PlayerId| names_in(s, &reg, Zone::Hand(p));

    // At the beginning of the next end step, not before.
    for (watcher, to_hand) in [("Liesa, Forgotten Archangel", true), ("Lifeline", false)] {
        let s = after_a_death(&reg, watcher, 0, BEAR, true, plain);
        assert_eq!(names_in(&s, &reg, Zone::Graveyard(0)), [BEAR, INSTANT], "{watcher}");
        let s = to_the_end_step(s, &reg);
        assert_eq!(hand(&s, 0).contains(&BEAR.to_string()), to_hand, "{watcher}");
        assert_eq!(on_battlefield(&s, &reg, BEAR).is_some(), !to_hand, "{watcher}");
    }

    // Rienne: a multicolored creature, as it last was.
    for gold in [false, true] {
        let s = after_a_death(&reg, "Rienne, Angel of Rebirth", 0, BEAR, true, |s, id| if gold {
            let colors = ColorSet::red() | ColorSet::green();
            s.add_continuous_effect(ContinuousEffect::set_color(id, id, colors, Duration::EndOfTurn));
        });
        assert_eq!(hand(&to_the_end_step(s, &reg), 0).contains(&BEAR.to_string()), gold);
    }

    // Koll: if it was enchanted or equipped.
    for equipped in [false, true] {
        let s = after_a_death(&reg, "Koll, the Forgemaster", 0, BEAR, true, |s, id| if equipped {
            let blade = put(s, &reg, 0, Zone::Battlefield, "Bonesplitter");
            s.objects.get_mut(blade).unwrap().attached_to = Some(id);
            s.objects.get_mut(id).unwrap().attachments.push(blade);
        });
        assert_eq!(hand(&s, 0).contains(&BEAR.to_string()), equipped);
    }

    // Luminous Broodmoth: with a flying counter, and then no more.
    let mut s = after_a_death(&reg, "Luminous Broodmoth", 0, BEAR, true, plain);
    let back = on_battlefield(&s, &reg, BEAR).expect("returned");
    assert_eq!((back.controller, back.counters.len()), (0, 1));
    let back = back.id;
    dies(&mut s, back);
    let s = cast(s, &reg, 0, INSTANT);
    assert!(on_battlefield(&s, &reg, BEAR).is_none());

    // Disa: a Lhurgoyf card from anywhere other than the battlefield.
    for from_battlefield in [false, true] {
        let mut s = table(&reg);
        put(&mut s, &reg, 0, Zone::Battlefield, "Disa the Restless");
        let zone = if from_battlefield { Zone::Battlefield } else { Zone::Hand(0) };
        let goyf = put(&mut s, &reg, 0, zone, "Tarmogoyf");
        s.move_object_to_zone(goyf, Zone::Graveyard(0), MoveCause::StateBasedAction);
        let s = cast(s, &reg, 0, INSTANT);
        assert_eq!(on_battlefield(&s, &reg, "Tarmogoyf").is_some(), !from_battlefield);
    }
}

/// Cards whose text cannot be met do nothing, rather than return every
/// creature that dies. Each is a gap its file states.
#[test]
fn a_card_that_cannot_keep_its_condition_returns_nothing() {
    let reg = registry();
    for (watcher, owner, victim) in [("Dread Slaver", 1, BEAR),
        ("Vraska, the Silencer", 1, BEAR), ("Ratadrabik of Urborg", 0, LEGEND),
        ("Sacred Ground", 0, "Forest"), ("Thijarian Witness", 1, BEAR)]
    {
        let s = after_a_death(&reg, watcher, owner, victim, true, |_, _| {});
        assert!(names_in(&s, &reg, Zone::Graveyard(owner)).contains(&victim.to_string()), "{watcher}");
        assert!(on_battlefield(&s, &reg, victim).is_none(), "{watcher}");
        assert!(names_in(&s, &reg, Zone::Exile).is_empty(), "{watcher}");
    }
}

/// A1.5ji: what a returned card then "is" and "has" comes with the return,
/// since the card is a new object on the battlefield (CR 400.7). Valkyrie's
/// Call returns a non-Angel as an Angel with flying and a +1/+1 counter, and
/// Infernal Vessel returns itself as a Demon with two. Each reads the dead
/// creature as it last was, so neither returns it a second time.
#[test]
fn a_returned_card_is_what_its_return_says_and_returns_once() {
    let reg = registry();
    let dies_again = |mut s: GameState, id: ObjectId| {
        dies(&mut s, id);
        resolve_answering(announce(s, &reg, 0, INSTANT), &reg, true)
    };
    let has = |s: &GameState, id: ObjectId, kind: &str| {
        s.compute_characteristics(id).unwrap().subtypes.contains_name(reg.interner(), kind)
    };

    let s = after_a_death(&reg, "Valkyrie's Call", 0, BEAR, true, |_, _| {});
    let bear = on_battlefield(&s, &reg, BEAR).expect("the Bear returns").id;
    assert!(has(&s, bear, "Angel"));
    assert!(s.has_keyword(bear, &KeywordAbility::Flying));
    assert_eq!(s.objects.get(bear).unwrap().count_counters(CounterKind::PlusOnePlusOne), 1);
    assert_eq!(s.computed_power(bear), Some(3));
    let s = dies_again(s, bear);
    assert!(on_battlefield(&s, &reg, BEAR).is_none(), "an Angel does not return");
    assert!(names_in(&s, &reg, Zone::Graveyard(0)).contains(&BEAR.to_string()));

    // A creature that is an Angel by an effect when it dies was no non-Angel.
    let s = after_a_death(&reg, "Valkyrie's Call", 0, BEAR, true, |s, x| {
        let mut angel = arcana_core::types::SubtypeSet::default();
        angel.0.insert(reg.interner().lookup("Angel").unwrap());
        s.add_continuous_effect(ContinuousEffect::add_subtypes(x, x, angel, Duration::EndOfTurn));
    });
    assert!(on_battlefield(&s, &reg, BEAR).is_none(), "it died an Angel");

    let mut s = table(&reg);
    let vessel = put(&mut s, &reg, 0, Zone::Battlefield, "Infernal Vessel");
    let s = dies_again(s, vessel);
    let vessel = on_battlefield(&s, &reg, "Infernal Vessel").expect("the Vessel returns").id;
    assert!(has(&s, vessel, "Demon") && has(&s, vessel, "Cleric"));
    assert_eq!(s.objects.get(vessel).unwrap().count_counters(CounterKind::PlusOnePlusOne), 2);
    assert_eq!((s.computed_power(vessel), s.computed_toughness(vessel)), (Some(4), Some(3)));
    let s = dies_again(s, vessel);
    assert!(on_battlefield(&s, &reg, "Infernal Vessel").is_none(), "a Demon does not return");
    assert!(s.continuous_effects.iter().all(|e| e.source != vessel), "its Demon type left with it");
}

/// "This deals damage equal to its power to target creature. That creature
/// deals damage equal to its power to this" is two damage events and not a
/// fight: the first is dealt from the power the source last had (CR 608.2h),
/// where a fighter that has left deals none (CR 701.14b; A1.5eu).
#[test]
fn two_damage_sentences_are_not_a_fight() {
    let reg = registry();
    for name in ["Karplusan Yeti", "Tracker", "Tahngarth, Talruum Hero"] {
        for (dead, pumped) in [(false, 0), (true, 0), (true, 2)] {
            let mut s = table(&reg);
            let source = put(&mut s, &reg, 0, Zone::Battlefield, name);
            let foe = put(&mut s, &reg, 1, Zone::Battlefield, BEAR);
            pump(&mut s, foe, 0, 20);
            pump(&mut s, source, pumped, 20);
            s.player_mut(0).mana_pool.add_mana(ManaColor::Green, 2, 0);
            s.player_mut(0).mana_pool.add_mana(ManaColor::Red, 2, 0);
            let power = s.computed_power(source).unwrap() as u32;
            let act = legal_actions(&s, &reg).into_iter()
                .find(|a| matches!(a, Action::ActivateAbility { source: by, targets, .. }
                    if *by == source && targets.targets.first() == Some(&TargetChoice::Object(foe))))
                .unwrap_or_else(|| panic!("{name} taps"));
            let (mut s, _) = engine::step(s, act, &reg);
            if dead { dies(&mut s, source); }
            let s = resolve_all(s, &reg);
            assert_eq!(s.objects.get(foe).unwrap().damage_marked, power, "{name}, dead {dead}");
            assert_eq!(s.objects.get(source).map(|o| o.damage_marked), (!dead).then_some(2), "{name}");
        }
    }
    // Horrific Assault: one creature deals damage and takes none.
    let mut s = table(&reg);
    let mine = put(&mut s, &reg, 0, Zone::Battlefield, GIANT);
    let foe = put(&mut s, &reg, 1, Zone::Battlefield, GIANT);
    pump(&mut s, foe, 0, 9);
    pump(&mut s, mine, 0, 9);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Green, 1, 0);
    let s = cast(s, &reg, 0, "Horrific Assault");
    assert_eq!((s.objects.get(foe).unwrap().damage_marked, s.objects.get(mine).unwrap().damage_marked), (4, 0));
}
