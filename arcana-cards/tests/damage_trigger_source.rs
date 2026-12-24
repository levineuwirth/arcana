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

use arcana_core::actions::Action;
use arcana_core::engine;
use arcana_core::events::DamageTarget;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::TargetFilter;
use arcana_core::triggers::TriggerCondition;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ColorSet, PlayerId, PtValue, TypeLine};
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
    let card = reg.card_id_by_name(name).unwrap_or_else(|| panic!("{name} is registered"));
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, Zone::Battlefield, card, chars));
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
