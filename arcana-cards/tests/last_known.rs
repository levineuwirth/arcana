// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! What an ability asks about a permanent that has left is answered as it last
//! existed (CR 608.2h; A1.5el): its counters, its power and toughness, and who
//! controlled it. So is what it was when it deals damage afterwards (A1.5ep).

use arcana_core::actions::Action;
use arcana_core::engine;
use arcana_core::effects::{KeywordAbility, ProtectionQuality};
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
