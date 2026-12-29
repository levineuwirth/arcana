// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5is: "whenever this creature deals damage" is that creature's damage.
//!
//! A damage trigger's source filter is matched against whatever dealt the
//! damage, and nothing tied it to the ability's own permanent. A card that
//! left the filter empty, or wrote "a creature you control", triggered when
//! another creature connected; one that named itself triggered for a second
//! copy. `ObjectFilter::this_object()` is the ability's own source, and under
//! the attached-creature wrapper the creature the Equipment is on.
//!
//! A1.5iv: who is dealt the damage. "Deals damage to an opponent" and
//! "deals damage to you" were both written `TargetFilter::Player`, any
//! player, so the trigger went on the stack for the wrong player's damage;
//! they are `TargetFilter::PlayerIs(..)`. And a source that is "an instant
//! or sorcery spell" was written as a filter requiring both types, which
//! matched nothing.

use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse};
use arcana_core::effects::Effect;
use arcana_core::engine;
use arcana_core::events::{DamageTarget, GameEvent, MoveCause};
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::record::Catchup;
use arcana_core::registry::CardRegistry;
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{ControllerConstraint, ObjectFilter, TargetChoice, TargetFilter, TargetSelection};
use arcana_core::triggers::{PendingTrigger, TriggerCondition};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ColorSet, CounterKind, PlayerId, PtValue, TypeLine};
use arcana_core::zones::Zone;

fn registry() -> CardRegistry {
    let mut reg = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut reg);
    reg
}

fn table() -> GameState {
    let mut s = GameState::new(2, 7);
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    s
}

fn put(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, name: &str) -> ObjectId {
    put_in(s, reg, owner, name, Zone::Battlefield)
}

fn put_in(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card = reg.card_id_by_name(name).unwrap_or_else(|| panic!("{name} is registered"));
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    id
}

/// A card of no registered name: a 2/9 creature, or a bare permanent or
/// spell of `types`.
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

/// Something of each kind for each player, so a trigger that needs a target
/// or a card to move has one.
fn furnish(s: &mut GameState) {
    for p in [0u8, 1] {
        for types in [TypeLine::LAND, TypeLine::ARTIFACT, TypeLine::ENCHANTMENT] {
            plain(s, p, Zone::Battlefield, types);
        }
        for _ in 0..5 { plain(s, p, Zone::Library(p), TypeLine::CREATURE); }
        for zone in [Zone::Hand(p), Zone::Graveyard(p)] {
            plain(s, p, zone, TypeLine::CREATURE);
            plain(s, p, zone, TypeLine::CREATURE);
        }
    }
}

/// Deals 2 combat damage from `dealer` and gives the triggers their turn.
/// Returns the sources of what went on the stack, and whether somebody was
/// asked to choose for a trigger on its way there.
fn after(mut s: GameState, reg: &CardRegistry, dealer: ObjectId, to: DamageTarget) -> (Vec<ObjectId>, bool) {
    s.deal_damage(dealer, to, 2, true);
    let pass = legal_actions(&s, reg).into_iter().find(Action::is_pass).expect("a pass");
    let (s, _) = engine::step(s, pass, reg);
    (s.stack.iter().map(|e| e.source).collect(), s.pending_choice.is_some())
}

/// Did `source`'s trigger answer the damage?
fn woke(reg: &CardRegistry, s: &GameState, source: ObjectId, dealer: ObjectId, to: DamageTarget) -> bool {
    let (stack, asked) = after(s.clone(), reg, dealer, to);
    stack.contains(&source) || asked
}

/// The damage a card's own trigger watches for: to the opponent, or to the
/// opponent's creature when it asks for a creature.
fn victim(reg: &CardRegistry, name: &str, foe: ObjectId) -> DamageTarget {
    let def = reg.get(reg.card_id_by_name(name).unwrap()).unwrap();
    let to_creature = def.triggered_abilities.iter().any(|a| matches!(&a.trigger_condition,
        TriggerCondition::DamageDealt { source_filter, target_filter: TargetFilter::Creature, .. }
            if source_filter.only_source));
    if to_creature { DamageTarget::Object(foe) } else { DamageTarget::Player(1) }
}

/// The census's own witness and the cards the field decks hold: each
/// answers its own damage, and not another creature's of the same player.
#[test]
fn a_creature_s_damage_trigger_is_for_its_own_damage() {
    let reg = registry();
    for name in [
        // the three shapes the cards had: no constraint, "a creature you
        // control", "a creature"
        "Cephalid Constable", "Thieving Magpie", "Ragavan, Nimble Pilferer",
        "Sturmgeist", "Lowland Basilisk",
        // held by the archived field decks
        "Rankle, Master of Pranks", "Drana, Liberator of Malakir", "Longtusk Cub",
        "Dragonlord Ojutai", "Hypnotic Specter", "Stinkweed Imp", "Trygon Predator",
        "Cold-Eyed Selkie", "Ninja of the Deep Hours", "Thada Adel, Acquisitor",
    ] {
        let mut s = table();
        furnish(&mut s);
        let me = put(&mut s, &reg, 0, name);
        let ally = plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE);
        let foe = plain(&mut s, 1, Zone::Battlefield, TypeLine::CREATURE);
        let to = victim(&reg, name, foe);
        assert!(woke(&reg, &s, me, me, to), "{name} dealt it");
        assert!(!woke(&reg, &s, me, ally, to), "{name} did not deal it; its controller's other creature did");
        assert!(!woke(&reg, &s, me, foe, DamageTarget::Player(0)), "{name}: an opponent's creature dealt it");
    }
}

/// A filter by the card's own name let a second copy's damage through, so
/// one hit woke both.
#[test]
fn a_second_copy_answers_only_its_own_damage() {
    let reg = registry();
    for name in ["Grim Flayer", "Liliana's Reaver", "Slith Firewalker"] {
        let mut s = table();
        furnish(&mut s);
        let me = put(&mut s, &reg, 0, name);
        let twin = put(&mut s, &reg, 0, name);
        let (stack, asked) = after(s, &reg, twin, DamageTarget::Player(1));
        assert!(!asked, "{name}");
        assert_eq!(stack, vec![twin], "{name}: the copy that connected, and not the other");
        let _ = me;
    }
}

/// "Whenever equipped creature deals combat damage to a player": the
/// creature the Equipment is on, and nobody while it lies unattached.
#[test]
fn an_equipment_answers_the_creature_it_is_on() {
    let reg = registry();
    for name in ["Mask of Memory", "Fishing Gear", "Mystery Key", "Worldslayer",
                 "Dream-Thief's Bandana", "The Key to the Vault"] {
        let mut s = table();
        furnish(&mut s);
        let gear = put(&mut s, &reg, 0, name);
        let host = plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE);
        let other = plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE);
        let to = DamageTarget::Player(1);
        assert!(!woke(&reg, &s, gear, host, to), "{name} is on nothing");
        s.objects.get_mut(gear).unwrap().attached_to = Some(host);
        s.objects.get_mut(host).unwrap().attachments.push(gear);
        assert!(woke(&reg, &s, gear, host, to), "{name}: the equipped creature connected");
        assert!(!woke(&reg, &s, gear, other, to), "{name}: another creature connected");
    }
}

/// A back face's "whenever this creature deals combat damage" is the
/// transformed permanent's own.
#[test]
fn a_back_face_answers_its_own_damage() {
    let reg = registry();
    for name in ["Lambholt Elder", "Shrill Howler", "Startled Awake"] {
        let mut s = table();
        furnish(&mut s);
        let me = put(&mut s, &reg, 0, name);
        s.objects.get_mut(me).unwrap().visible_face = 1;
        let ally = plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE);
        let to = DamageTarget::Player(1);
        assert!(woke(&reg, &s, me, me, to), "{name}, transformed, dealt it");
        assert!(!woke(&reg, &s, me, ally, to), "{name}: another creature dealt it");
    }
}

/// "Whenever Syr Carah or an instant or sorcery spell you control deals
/// damage to a player": two sources, and no third.
#[test]
fn syr_carah_counts_her_own_damage_and_her_controller_s_spells() {
    let reg = registry();
    let mut s = table();
    furnish(&mut s);
    let carah = put(&mut s, &reg, 0, "Syr Carah, the Bold");
    let ally = plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE);
    let my_bolt = plain(&mut s, 0, Zone::Stack, TypeLine::INSTANT);
    let my_sweep = plain(&mut s, 0, Zone::Stack, TypeLine::SORCERY);
    let their_bolt = plain(&mut s, 1, Zone::Stack, TypeLine::INSTANT);
    let to = DamageTarget::Player(1);
    assert!(woke(&reg, &s, carah, carah, to), "her own");
    assert!(woke(&reg, &s, carah, my_bolt, to), "an instant her controller cast");
    assert!(woke(&reg, &s, carah, my_sweep, to), "a sorcery her controller cast");
    assert!(!woke(&reg, &s, carah, ally, to), "another creature of her controller's");
    assert!(!woke(&reg, &s, carah, their_bolt, DamageTarget::Player(0)), "an opponent's instant");
    // One hit is one trigger: her own damage is not also a spell's.
    assert_eq!(after(s, &reg, carah, to).0, vec![carah]);
}

/// The sweep took the first of Risona's two triggers and left the second:
/// "whenever combat damage is dealt to you" has no source to name.
#[test]
fn damage_dealt_to_you_is_any_source_s() {
    let reg = registry();
    let mut s = table();
    furnish(&mut s);
    let risona = put(&mut s, &reg, 0, "Risona, Asari Commander");
    let foe = plain(&mut s, 1, Zone::Battlefield, TypeLine::CREATURE);
    assert!(woke(&reg, &s, risona, foe, DamageTarget::Player(0)));
}

/// Cards whose damage trigger names no source and is right to: the text
/// says who is dealt the damage, or stands in for a loss of life.
const ANY_SOURCE: &[&str] = &[
    "Aegar, the Freezing Flame",   // "a creature or planeswalker an opponent controls is dealt excess damage"
    "Azor's Elocutors",            // "a source deals damage to you"
    "Chandra's Spitfire",          // "an opponent is dealt noncombat damage"
    "Exquisite Blood",             // "an opponent loses life", read off damage
    "Ill-Tempered Loner",          // "this creature is dealt damage"
    "Kazarov, Sengir Pureblood",   // "a creature an opponent controls is dealt damage"
    "Mindblade Render",            // "your opponents are dealt combat damage"; the Warrior clause is a GAP
    "Mindcrank",                   // "an opponent loses life", read off damage
    "Pain Magnification",          // "an opponent is dealt 3 or more damage by a single source"
    "Risona, Asari Commander",     // its second trigger, "combat damage is dealt to you"
    "Sonic the Hedgehog",          // "a creature you control with flash or haste is dealt damage"
    "Toralf, God of Fury",         // "a creature or planeswalker an opponent controls is dealt excess noncombat damage"
    "War Elemental",               // "an opponent is dealt damage"
    "Wildfire Elemental",          // "an opponent is dealt noncombat damage"
    "Wrathful Raptors",            // "a Dinosaur you control is dealt damage"
    "Wrathful Red Dragon",         // "a Dragon you control is dealt damage"
];

/// The ratchet. A damage trigger that names no source fires for every
/// source, which is what "whenever this creature deals damage" was written
/// as 330 times; one that names its own card fires for a second copy. A new
/// card that means its own damage says `ObjectFilter::this_object()`; one
/// that means any source goes on the list above with the words that say so.
#[test]
fn no_damage_trigger_is_open_to_every_source_by_accident() {
    let reg = registry();
    let (mut open, mut by_name) = (Vec::new(), Vec::new());
    for (_, def) in reg.iter() {
        let name = reg.interner().resolve(def.name).unwrap_or("?").to_string();
        for ability in &def.triggered_abilities {
            let condition = match &ability.trigger_condition {
                TriggerCondition::AttachedCreatureDoes { condition } => condition.as_ref(),
                other => other,
            };
            let TriggerCondition::DamageDealt { source_filter, .. } = condition else { continue };
            if source_filter.is_unconstrained() { open.push(name.clone()); }
            if source_filter.name == Some(def.name) { by_name.push(name.clone()); }
        }
    }
    open.sort();
    open.dedup();
    let mut listed: Vec<String> = ANY_SOURCE.iter().map(|n| n.to_string()).collect();
    listed.sort();
    assert_eq!(open, listed, "damage triggers that name no source, against the list of those meant to");
    assert!(by_name.is_empty(), "matched by the card's own name, so another copy answers too: {by_name:?}");
}

/// The player a card's damage triggers ask to be dealt the damage, when
/// every one of them asks for the same one.
fn asks_for(reg: &CardRegistry, name: &str) -> Option<ControllerConstraint> {
    let def = reg.get(reg.card_id_by_name(name)?)?;
    let mut asked = def.triggered_abilities.iter().filter_map(|a| match &a.trigger_condition {
        TriggerCondition::DamageDealt { target_filter, .. } => Some(match target_filter {
            TargetFilter::PlayerIs(who) => Some(*who),
            _ => None,
        }),
        _ => None,
    });
    let first = asked.next()??;
    asked.all(|other| other == Some(first)).then_some(first)
}

/// Every kind of source a damage trigger names, for each player: the card
/// itself, a creature, an artifact creature, a red instant on the stack.
/// Each player also gets a planeswalker and a battle, for the triggers that
/// target one.
fn dealers(s: &mut GameState, me: ObjectId) -> Vec<ObjectId> {
    let mut all = vec![me];
    for p in [0u8, 1] {
        all.push(plain(s, p, Zone::Battlefield, TypeLine::CREATURE));
        let golem = plain(s, p, Zone::Battlefield, TypeLine::CREATURE);
        s.objects.get_mut(golem).unwrap().characteristics.types = TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE);
        all.push(golem);
        let bolt = plain(s, p, Zone::Stack, TypeLine::INSTANT);
        s.objects.get_mut(bolt).unwrap().characteristics.colors = ColorSet::red();
        all.push(bolt);
        for (types, counters) in [(TypeLine::PLANESWALKER, CounterKind::Loyalty), (TypeLine::BATTLE, CounterKind::Defense)] {
            let id = plain(s, p, Zone::Battlefield, types);
            s.objects.get_mut(id).unwrap().add_counters(counters, 3);
        }
    }
    all
}

/// Where a card's damage trigger works from: the battlefield, or the
/// graveyard for one that brings the card back.
fn home(reg: &CardRegistry, name: &str) -> Zone {
    let def = reg.get(reg.card_id_by_name(name).unwrap()).unwrap();
    let from_graveyard = def.triggered_abilities.iter().any(|a| {
        matches!(a.trigger_condition, TriggerCondition::DamageDealt { .. })
            && !a.trigger_zones.contains(&Zone::Battlefield)
    });
    if from_graveyard { Zone::Graveyard(0) } else { Zone::Battlefield }
}

/// Cards that say "an opponent" or "you" and cannot answer on a bare table,
/// with why. The check that they stay quiet for the other player still
/// runs on them.
const NEEDS_MORE: &[(&str, &str)] = &[
    ("Vengeful Pharaoh", "targets an attacking creature"),
    ("The Rani", "watches a goaded creature"),
    ("Firkraag, Cunning Instigator", "watches a creature that had to attack"),
];

/// "Whenever a goaded creature deals combat damage to one of your
/// opponents, investigate." The table above has no goaded creature, so The
/// Rani is in [`NEEDS_MORE`]; here one is goaded (CR 701.15b), by either
/// player.
#[test]
fn the_rani_watches_a_goaded_creature_s_damage_to_an_opponent() {
    use arcana_core::layers::{ContinuousEffect, Duration};
    let reg = registry();
    for goader in [0u8, 1] {
        let mut s = table();
        let rani = put(&mut s, &reg, 0, "The Rani");
        let dealer = plain(&mut s, 1, Zone::Battlefield, TypeLine::CREATURE);
        assert!(!woke(&reg, &s, rani, dealer, DamageTarget::Player(1)),
            "a creature that isn't goaded doesn't wake her");

        s.add_continuous_effect(ContinuousEffect::goad(
            dealer, dealer, goader, Duration::UntilYourNextTurn(goader)));
        assert!(woke(&reg, &s, rani, dealer, DamageTarget::Player(1)),
            "goaded by player {goader}, its damage to her opponent does");
        assert!(!woke(&reg, &s, rani, dealer, DamageTarget::Player(0)),
            "goaded by player {goader}, its damage to her controller doesn't");
    }
}

/// The registry's own list: every card whose damage triggers all name the
/// damaged player answers that player's damage, from some source, and
/// answers nobody else's from any.
#[test]
fn a_trigger_for_one_player_s_damage_is_quiet_for_the_other_s() {
    let reg = registry();
    let mut names: Vec<String> = reg.iter()
        .map(|(_, def)| reg.interner().resolve(def.name).unwrap_or("?").to_string())
        .filter(|name| asks_for(&reg, name).is_some())
        .collect();
    names.sort();
    names.dedup();
    let (mut silent, mut loud) = (Vec::new(), Vec::new());
    for name in &names {
        let (right, wrong) = match asks_for(&reg, name).unwrap() {
            ControllerConstraint::You => (0u8, 1u8),
            _ => (1, 0),
        };
        let mut s = table();
        furnish(&mut s);
        let me = put_in(&mut s, &reg, 0, name, home(&reg, name));
        let all = dealers(&mut s, me);
        let answers = |to: u8| all.iter().any(|d| woke(&reg, &s, me, *d, DamageTarget::Player(to)));
        if !answers(right) && !NEEDS_MORE.iter().any(|(n, _)| n == name) { silent.push(name.clone()); }
        if answers(wrong) { loud.push(name.clone()); }
    }
    assert!(names.len() >= 70, "the registry names the damaged player on {} cards", names.len());
    assert!(loud.is_empty(), "answered damage to the player the text does not name: {loud:?}");
    assert!(silent.is_empty(), "did not answer damage to the player the text names: {silent:?}");
}

/// The cards the census read by hand, by name, so the list above cannot
/// empty without notice: four "an opponent" and three "you".
#[test]
fn opponent_and_you_are_read_off_the_card() {
    let reg = registry();
    for name in ["Thieving Magpie", "Coastal Piracy", "Questing Beast", "Exquisite Blood"] {
        assert_eq!(asks_for(&reg, name), Some(ControllerConstraint::Opponent), "{name}");
    }
    for name in ["Azor's Elocutors", "Teysa, Envoy of Ghosts", "Farsight Mask"] {
        assert_eq!(asks_for(&reg, name), Some(ControllerConstraint::You), "{name}");
    }
    // "A player" is still any player.
    assert_eq!(asks_for(&reg, "Ragavan, Nimble Pilferer"), None);
}

/// A trigger an emblem carries is not among the card's own, so the registry
/// loop above does not reach it. Lolth's emblem: "whenever an opponent is
/// dealt combat damage by one or more creatures you control".
#[test]
fn lolth_s_emblem_watches_damage_to_an_opponent() {
    let reg = registry();
    let mut s = table();
    let lolth = put(&mut s, &reg, 0, "Lolth, Spider Queen");
    let card = reg.card_id_by_name("Lolth, Spider Queen").unwrap();
    let def = reg.get(card).unwrap();
    let emblem = def.activated_abilities.iter().enumerate().find_map(|(i, a)| {
        let ctx = arcana_core::registry::ActivationContext {
            source: lolth, controller: 0, ability_index: i, targets: TargetSelection::default(),
            x_value: None, card_id: card, sacrificed: Vec::new(), exiled: Vec::new(),
        };
        (a.effect)(&s, &ctx, &reg).into_iter().find_map(|e| match e {
            Effect::CreateEmblem { emblem, .. } => Some(emblem),
            _ => None,
        })
    }).expect("Lolth makes an emblem");
    let TriggerCondition::DamageDealt { target_filter, .. } = &emblem.abilities[0].trigger_condition else {
        panic!("the emblem's trigger is a damage trigger");
    };
    assert!(target_filter.matches(&TargetChoice::Player(1), &s, lolth, 0), "an opponent");
    assert!(!target_filter.matches(&TargetChoice::Player(0), &s, lolth, 0), "its controller");
}

/// Risona's second trigger is "combat damage is dealt to you"; its first is
/// its own damage to any player. An opponent's creature hitting the
/// opponent's own face is neither.
#[test]
fn risona_loses_its_counter_only_to_damage_dealt_to_its_controller() {
    let reg = registry();
    let mut s = table();
    furnish(&mut s);
    let risona = put(&mut s, &reg, 0, "Risona, Asari Commander");
    let ally = plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE);
    let foe = plain(&mut s, 1, Zone::Battlefield, TypeLine::CREATURE);
    assert!(woke(&reg, &s, risona, foe, DamageTarget::Player(0)), "damage to its controller");
    assert!(!woke(&reg, &s, risona, foe, DamageTarget::Player(1)));
    assert!(!woke(&reg, &s, risona, ally, DamageTarget::Player(1)));
}

/// "That player mills a card" is the player Reef Pirates damaged, not the
/// Pirates' controller.
#[test]
fn reef_pirates_mills_the_player_it_damaged() {
    let reg = registry();
    let mut s = table();
    furnish(&mut s);
    let pirates = put(&mut s, &reg, 0, "Reef Pirates");
    let def = reg.get(reg.card_id_by_name("Reef Pirates").unwrap()).unwrap();
    let trig = PendingTrigger {
        source: pirates,
        trigger_id: def.triggered_abilities[0].id,
        controller: 0,
        trigger_event: GameEvent::DamageDealt {
            source: pirates, target: DamageTarget::Player(1), amount: 2, is_combat: true,
        },
        targets: TargetSelection::default(),
        effect_override: None,
        intervening_if: None,
        affected: None,
    };
    let effects = (def.triggered_abilities[0].effect)(&s, &trig, &reg);
    assert!(matches!(effects[..], [Effect::Mill { player: 1, count: 1 }]), "{effects:?}");
}

/// "An instant or sorcery spell you control deals damage": an instant does,
/// and a sorcery, and not the opponent's, and not a creature.
#[test]
fn an_instant_or_sorcery_you_control_is_either_one() {
    let reg = registry();
    for (name, to_creature) in [("Satyr Firedancer", false), ("Blaze Commando", false), ("Imodane, the Pyrohammer", true)] {
        let mut s = table();
        furnish(&mut s);
        let me = put(&mut s, &reg, 0, name);
        let ally = plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE);
        let foe = plain(&mut s, 1, Zone::Battlefield, TypeLine::CREATURE);
        let to = if to_creature { DamageTarget::Object(foe) } else { DamageTarget::Player(1) };
        for types in [TypeLine::INSTANT, TypeLine::SORCERY] {
            let mine = plain(&mut s, 0, Zone::Stack, types);
            let theirs = plain(&mut s, 1, Zone::Stack, types);
            assert!(woke(&reg, &s, me, mine, to), "{name}: its controller's spell dealt it");
            assert!(!woke(&reg, &s, me, theirs, to), "{name}: an opponent's spell dealt it");
        }
        assert!(!woke(&reg, &s, me, ally, to), "{name}: a creature dealt it");
    }
}

fn enters(source: ObjectId) -> PendingTrigger {
    PendingTrigger {
        source,
        trigger_id: 1,
        controller: 0,
        trigger_event: GameEvent::TurnEnds { player: 0 },
        targets: TargetSelection::default(),
        effect_override: None,
        intervening_if: None,
        affected: None,
    }
}

/// The filter a card's first triggered ability searches with.
fn search_filter(reg: &CardRegistry, s: &GameState, name: &str, me: ObjectId) -> ObjectFilter {
    let def = reg.get(reg.card_id_by_name(name).unwrap()).unwrap();
    let effects = (def.triggered_abilities[0].effect)(s, &enters(me), reg);
    match effects.into_iter().next() {
        Some(Effect::TutorToHand { filter, .. }) => filter,
        other => panic!("{name} searches: {other:?}"),
    }
}

/// "A or B" written as a filter requiring both types found nothing: no
/// card is an instant and a sorcery, and few are an artifact and a
/// creature.
#[test]
fn a_filter_for_one_type_or_another_finds_each() {
    let reg = registry();
    let mut s = table();
    let card = |s: &mut GameState, zone: Zone, types: u16| plain(s, 0, zone, types);
    let (instant, sorcery, land) = (
        card(&mut s, Zone::Library(0), TypeLine::INSTANT),
        card(&mut s, Zone::Library(0), TypeLine::SORCERY),
        card(&mut s, Zone::Library(0), TypeLine::LAND),
    );
    let finds = |s: &GameState, f: &ObjectFilter, id: ObjectId| {
        f.matches_with_source(s.objects.get(id).unwrap(), s, arcana_core::objects::NULL_OBJECT_ID, 0)
    };

    let seeker = put(&mut s, &reg, 0, "Spellseeker");
    let f = search_filter(&reg, &s, "Spellseeker", seeker);
    assert!(finds(&s, &f, instant) && finds(&s, &f, sorcery) && !finds(&s, &f, land));

    let sumala = put(&mut s, &reg, 0, "Sumala Woodshaper");
    let f = search_filter(&reg, &s, "Sumala Woodshaper", sumala);
    let creature = card(&mut s, Zone::Library(0), TypeLine::CREATURE);
    let enchantment = card(&mut s, Zone::Library(0), TypeLine::ENCHANTMENT);
    assert!(finds(&s, &f, creature) && finds(&s, &f, enchantment) && !finds(&s, &f, land));

    // Targets: a card in the graveyard, a permanent.
    let targets = |s: &GameState, name: &str, me: ObjectId, id: ObjectId| {
        let def = reg.get(reg.card_id_by_name(name).unwrap()).unwrap();
        def.triggered_abilities[0].target_requirements[0].filter
            .matches(&TargetChoice::Object(id), s, me, 0)
    };
    let salvager = put(&mut s, &reg, 0, "Salvager of Secrets");
    let scavenger = put(&mut s, &reg, 0, "Dukhara Scavenger");
    let dead = |s: &mut GameState, types: u16| card(s, Zone::Graveyard(0), types);
    let (i, so, a, c, l) = (
        dead(&mut s, TypeLine::INSTANT), dead(&mut s, TypeLine::SORCERY), dead(&mut s, TypeLine::ARTIFACT),
        dead(&mut s, TypeLine::CREATURE), dead(&mut s, TypeLine::LAND),
    );
    assert!(targets(&s, "Salvager of Secrets", salvager, i) && targets(&s, "Salvager of Secrets", salvager, so));
    assert!(!targets(&s, "Salvager of Secrets", salvager, c));
    assert!(targets(&s, "Dukhara Scavenger", scavenger, a) && targets(&s, "Dukhara Scavenger", scavenger, c));
    assert!(!targets(&s, "Dukhara Scavenger", scavenger, l));

    // Earth Kingdom Jailer: an opponent's artifact, creature or enchantment
    // of mana value 3 or more.
    let jailer = put(&mut s, &reg, 0, "Earth Kingdom Jailer");
    for (types, wanted) in [(TypeLine::ARTIFACT, true), (TypeLine::CREATURE, true), (TypeLine::ENCHANTMENT, true), (TypeLine::LAND, false)] {
        let id = plain(&mut s, 1, Zone::Battlefield, types);
        s.objects.get_mut(id).unwrap().characteristics.mana_cost =
            Some(arcana_core::mana::ManaCost::parse("{3}").unwrap());
        assert_eq!(targets(&s, "Earth Kingdom Jailer", jailer, id), wanted, "type bits {types}");
    }

    // Slobad pays with an artifact or a creature.
    let def = reg.get(reg.card_id_by_name("Slobad, Actually Just Fine").unwrap()).unwrap();
    let cost = def.activated_abilities.iter().find_map(|a| a.cost.sacrifice_other.clone()).expect("a sacrifice cost");
    let (rock, bear) = (plain(&mut s, 0, Zone::Battlefield, TypeLine::ARTIFACT), plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE));
    let slobad = put(&mut s, &reg, 0, "Slobad, Actually Just Fine");
    let pays = |id: ObjectId| cost.matches_with_source(s.objects.get(id).unwrap(), &s, slobad, 0);
    assert!(pays(rock) && pays(bear) && !pays(slobad));
}

/// A1.5iv (8). A trigger a card grants, or puts on a token, is kept on the
/// object that has it and is not in the registry's lists, so the census
/// above never read these. Each card's abilities are run with `target` as
/// their target and only the grants and tokens among their effects are
/// applied; returns the objects that then hold a damage trigger.
fn holders(s: &mut GameState, reg: &CardRegistry, name: &str, me: ObjectId, target: ObjectId) -> Vec<ObjectId> {
    let card = reg.card_id_by_name(name).unwrap();
    let def = reg.get(card).unwrap();
    let targets = TargetSelection { targets: vec![TargetChoice::Object(target)], ..Default::default() };
    let mut effects = Vec::new();
    for (i, a) in def.activated_abilities.iter().enumerate() {
        let ctx = arcana_core::registry::ActivationContext {
            source: me, controller: 0, ability_index: i, targets: targets.clone(),
            x_value: None, card_id: card, sacrificed: Vec::new(), exiled: Vec::new(),
        };
        effects.extend((a.effect)(s, &ctx, reg));
    }
    for a in &def.triggered_abilities {
        let trig = PendingTrigger { trigger_id: a.id, targets: targets.clone(), ..enters(me) };
        effects.extend((a.effect)(s, &trig, reg));
    }
    for e in effects {
        if matches!(e, Effect::GrantTriggeredAbility { .. } | Effect::CreateToken { .. }) {
            e.execute(s);
        }
    }
    let mut held: Vec<ObjectId> = s.objects.iter()
        .filter(|o| o.granted_triggered_abilities.iter()
            .any(|g| matches!(g.def.trigger_condition, TriggerCondition::DamageDealt { .. })))
        .map(|o| o.id)
        .collect();
    held.sort();
    held
}

/// "Gains 'whenever this creature deals combat damage to a player, …'" is
/// the damage of the creature that gained it: it answers its own, and not
/// another creature's of the same player.
#[test]
fn a_granted_damage_trigger_is_for_its_holder_s_damage() {
    let reg = registry();
    let (mut silent, mut loud) = (Vec::new(), Vec::new());
    for name in [
        "Kellan, Planar Trailblazer", "Dropkick Bomber", "Captain Howler, Sea Scourge",
        "Dictation Quillograph", "Sparkshaper Visionary", "Sygg, Wanderwine Wisdom",
        "The Pride of Hull Clade", "Carnage, Crimson Chaos", "Family's Favor",
        // on a token
        "Vraska, Swarm's Eminence", "Serpent Generator",
    ] {
        let mut s = table();
        furnish(&mut s);
        let me = put(&mut s, &reg, 0, name);
        let other = plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE);
        let walker = plain(&mut s, 1, Zone::Battlefield, TypeLine::PLANESWALKER);
        s.objects.get_mut(walker).unwrap().add_counters(CounterKind::Loyalty, 9);
        // Sparkshaper Visionary animates its controller's planeswalkers.
        let own_walker = plain(&mut s, 0, Zone::Battlefield, TypeLine::PLANESWALKER);
        s.objects.get_mut(own_walker).unwrap().add_counters(CounterKind::Loyalty, 9);
        let target = plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE);
        let held = holders(&mut s, &reg, name, me, target);
        assert!(!held.is_empty(), "{name} grants a damage trigger");
        let holder = held[0];
        let to_walker = s.objects.get(holder).unwrap().granted_triggered_abilities.iter().any(|g| matches!(
            &g.def.trigger_condition,
            TriggerCondition::DamageDealt { target_filter: TargetFilter::Permanent(_), .. }));
        let to = if to_walker { DamageTarget::Object(walker) } else { DamageTarget::Player(1) };
        if !woke(&reg, &s, holder, holder, to) { silent.push(name); }
        if woke(&reg, &s, holder, other, to) { loud.push(name); }
    }
    assert!(silent.is_empty(), "the holder dealt the damage and its trigger did not answer: {silent:?}");
    assert!(loud.is_empty(), "answered another creature's damage: {loud:?}");
}

/// Serpent Generator's Snakes were matched by name, so one Snake's bite
/// poisoned once for every Snake on the battlefield.
#[test]
fn one_snake_s_bite_is_one_trigger() {
    let reg = registry();
    let mut s = table();
    let me = put(&mut s, &reg, 0, "Serpent Generator");
    let spare = plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE);
    holders(&mut s, &reg, "Serpent Generator", me, spare);
    let snakes = holders(&mut s, &reg, "Serpent Generator", me, spare);
    assert_eq!(snakes.len(), 2, "two activations, two Snakes");
    let (stack, _) = after(s, &reg, snakes[0], DamageTarget::Player(1));
    assert_eq!(stack, vec![snakes[0]]);
}

// What three of these triggers do once they are on the stack (A1.5iv).

/// `dealer` deals 2 combat damage to player 1 and the triggers go on the
/// stack, or stop at a question on their way there.
fn connect(mut s: GameState, reg: &CardRegistry, dealer: ObjectId) -> GameState {
    s.deal_damage(dealer, DamageTarget::Player(1), 2, true);
    let pass = legal_actions(&s, reg).into_iter().find(Action::is_pass).expect("a pass");
    engine::step(s, pass, reg).0
}

/// Plays the stack out: every question gets its first answer, and both
/// players pass otherwise.
fn settle(mut s: GameState, reg: &CardRegistry) -> GameState {
    for _ in 0..200 {
        if s.stack.iter().next().is_none() && s.pending_choice.is_none() {
            return s;
        }
        let mut options = legal_actions(&s, reg).into_iter();
        let next = if s.pending_choice.is_some() { options.next() } else { options.find(Action::is_pass) };
        s = engine::step(s, next.expect("something to do"), reg).0;
    }
    panic!("the stack did not empty");
}

fn equip(s: &mut GameState, gear: ObjectId, host: ObjectId) {
    s.objects.get_mut(gear).unwrap().attached_to = Some(host);
    s.objects.get_mut(host).unwrap().attachments.push(gear);
}

/// Each player's hand, library, life and creatures.
fn tally(s: &GameState) -> [[i32; 4]; 2] {
    [0u8, 1].map(|p| [
        script::hand_size(s, p) as i32,
        script::library_size(s, p) as i32,
        script::life(s, p),
        script::count_matching(s, &ObjectFilter::creature().controlled_by(ControllerConstraint::You), p) as i32,
    ])
}

/// "Choose any number —": the eight sets of Rankle's three modes are each
/// on offer as the trigger goes on the stack, and the one chosen does what
/// its text says to both players and nothing else.
#[test]
fn rankle_does_the_modes_chosen_and_no_others() {
    let reg = registry();
    let card = reg.card_id_by_name("Rankle, Master of Pranks").unwrap();
    let said: Vec<String> = reg.get(card).unwrap().trigger_modes.first()
        .map(|(_, modes)| modes.iter().map(|m| m.description.clone()).collect())
        .unwrap_or_default();
    let reads = |text: &str| [
        text.contains("discards a card"),
        text.contains("loses 1 life and draws a card"),
        text.contains("sacrifices a creature"),
    ];
    let sets: std::collections::BTreeSet<[bool; 3]> = said.iter().map(|text| reads(text)).collect();
    assert_eq!((said.len(), sets.len()), (8, 8), "any number of three modes is eight sets: {said:?}");
    for (mode, text) in said.iter().enumerate() {
        let [discard, drain, edict] = reads(text).map(i32::from);
        let mut s = table();
        furnish(&mut s);
        let rankle = put(&mut s, &reg, 0, "Rankle, Master of Pranks");
        for p in [0u8, 1] { plain(&mut s, p, Zone::Battlefield, TypeLine::CREATURE); }
        let s = connect(s, &reg, rankle);
        let before = tally(&s);
        let asked = s.pending_choice.clone().expect("Rankle's controller is asked for modes");
        assert_eq!(asked.choosing_player, 0);
        assert!(matches!(&asked.kind, ChoiceKind::ChooseTriggerMode { modes, .. } if modes.len() == 8), "{:?}", asked.kind);
        let reply = Action::SubmitResolutionChoice { id: asked.id, response: ChoiceResponse::ChooseTriggerMode { mode } };
        let s = settle(engine::step(s, reply, &reg).0, &reg);
        for (p, [hand, library, life, creatures]) in before.into_iter().enumerate() {
            assert_eq!(tally(&s)[p], [hand + drain - discard, library - drain, life - drain, creatures - edict],
                "player {p} after \"{text}\"");
        }
    }
}

/// "…sacrifice this Equipment. If you do, draw three cards": a Key that has
/// left, or that another player controls by then, draws nothing.
#[test]
fn mystery_key_draws_three_only_if_it_is_sacrificed() {
    let reg = registry();
    for (case, drawn) in [("stays", 3), ("leaves in response", 0), ("changes hands in response", 0)] {
        let mut s = table();
        furnish(&mut s);
        let key = put(&mut s, &reg, 0, "Mystery Key");
        let host = plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE);
        equip(&mut s, key, host);
        let mut s = connect(s, &reg, host);
        assert_eq!(s.stack.iter().map(|e| e.source).collect::<Vec<_>>(), vec![key], "{case}");
        let hand = script::hand_size(&s, 0);
        match case {
            "leaves in response" => { s.move_object_to_zone(key, Zone::Graveyard(0), MoveCause::SpellResolution); }
            "changes hands in response" => s.objects.get_mut(key).unwrap().controller = 1,
            _ => {}
        }
        let s = settle(s, &reg);
        assert_eq!(script::hand_size(&s, 0), hand + drawn, "{case}");
        let still_there = s.objects.get(key).is_some_and(|o| o.zone.is_battlefield());
        assert_eq!(still_there, case == "changes hands in response", "{case}");
    }
}

/// "…destroy all permanents other than this Equipment": lands, the equipped
/// creature and both players' permanents go; Worldslayer stays.
#[test]
fn worldslayer_leaves_only_itself() {
    let reg = registry();
    let mut s = table();
    furnish(&mut s);
    let sword = put(&mut s, &reg, 0, "Worldslayer");
    let host = plain(&mut s, 0, Zone::Battlefield, TypeLine::CREATURE);
    plain(&mut s, 1, Zone::Battlefield, TypeLine::CREATURE);
    equip(&mut s, sword, host);
    assert_eq!(s.objects.objects_in_zone(Zone::Battlefield).count(), 9);
    let s = settle(connect(s, &reg, host), &reg);
    let left: Vec<ObjectId> = s.objects.objects_in_zone(Zone::Battlefield).map(|o| o.id).collect();
    assert_eq!(left, vec![sword]);
}

/// Chaos: Vincent's combat damage to one opponent is dealt again to each
/// other opponent when its power is 7 or greater as the ability resolves,
/// and to nobody at 6. Three players, Vincent's controller first.
#[test]
fn vincent_at_seven_power_hits_each_other_opponent() {
    let reg = registry();
    // Its other trigger adds a +1/+1 counter for the same damage, so power
    // is 4 or 8 before and at most 5 or 9 by the time Chaos resolves.
    for (counters, to_the_third) in [(1, 0), (5, 2)] {
        let mut s = GameState::new(3, 7);
        s.turn.phase = Phase::PreCombatMain;
        s.turn.step = Step::Main;
        s.priority.give_to(0);
        let vincent = put(&mut s, &reg, 0, "Vincent, Vengeful Atoner");
        s.objects.get_mut(vincent).unwrap().add_counters(CounterKind::PlusOnePlusOne, counters);
        let s = connect(s, &reg, vincent);
        // Its controller chooses the order: here the counter trigger first.
        let first = Catchup::new(false).missing(&s).expect("two different abilities");
        let (s, _) = engine::step(s, first, &reg);
        let stacked = s.stack.iter().filter(|e| e.source == vincent).count();
        assert_eq!(stacked, 2, "the counter trigger and Chaos");
        let life = [0u8, 1, 2].map(|p| script::life(&s, p));
        let s = settle(s, &reg);
        assert_eq!([0u8, 1, 2].map(|p| script::life(&s, p)), [life[0], life[1], life[2] - to_the_third],
            "{counters} counters");
    }
}

