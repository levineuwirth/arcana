// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Goad, by the cards (CR 701.15). A spell or ability that goads does so
//! until its controller's next turn (701.15a); an Aura or Equipment whose
//! creature "is goaded" goads for its own controller while attached
//! (701.15b); and "attacks each combat if able" with no "other than you" is
//! not goad.

use std::sync::OnceLock;

use arcana_core::actions::Action;
use arcana_core::combat::{CombatPhase, CombatState, DefendingEntity};
use arcana_core::effects::Effect;
use arcana_core::events::{DamageTarget, GameEvent};
use arcana_core::layers::Duration;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::{ActivationContext, CardRegistry};
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetSelection};
use arcana_core::triggers::PendingTrigger;
use arcana_core::types::{CardId, PlayerId, PtValue, TypeLine};
use arcana_core::zones::Zone;

fn catalog() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

fn card(name: &str) -> CardId {
    let reg = catalog();
    reg.iter().find(|(_, d)| reg.interner().resolve(d.name) == Some(name))
        .unwrap_or_else(|| panic!("{name} is registered")).0
}

fn put(s: &mut GameState, player: PlayerId, cid: CardId, chars: Characteristics) -> ObjectId {
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, player, Zone::Battlefield, cid, chars));
    s.after_enter_battlefield(id);
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    id
}

fn put_card(s: &mut GameState, player: PlayerId, name: &str) -> ObjectId {
    let cid = card(name);
    let chars = catalog().get(cid).unwrap().base_characteristics.clone();
    put(s, player, cid, chars)
}

fn creature(s: &mut GameState, player: PlayerId) -> ObjectId {
    put(s, player, 0, Characteristics {
        types: TypeLine::CREATURE.into(),
        power: Some(PtValue::Fixed(2)),
        toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    })
}

fn attach(s: &mut GameState, attachment: ObjectId, host: ObjectId) {
    s.objects.get_mut(attachment).unwrap().attached_to = Some(host);
    s.objects.get_mut(host).unwrap().attachments.push(attachment);
}

/// Where `attacker` attacks in the declarations player 0 may make, and
/// whether one of them leaves it home.
fn choices(s: &mut GameState, attacker: ObjectId) -> (Vec<DefendingEntity>, bool) {
    s.combat = Some(CombatState { phase: CombatPhase::DeclareAttackers, ..CombatState::new() });
    let mut at = Vec::new();
    let mut home = false;
    for action in legal_actions(s, catalog()) {
        let Action::DeclareAttackers { attackers } = action else { continue };
        match attackers.iter().find(|d| d.attacker == attacker) {
            Some(d) => at.push(d.defending),
            None => home = true,
        }
    }
    at.sort_by_key(|d| format!("{d:?}"));
    at.dedup();
    (at, home)
}

/// Every Aura and Equipment that says its creature "is goaded".
const ATTACHED: [&str; 12] = [
    "Acquired Mutation", "Bloodthirsty Blade", "Coercive Impetus", "Eye of Nidhogg",
    "Ghoulish Impetus", "Incriminating Impetus", "Martial Impetus", "Parasitic Impetus",
    "Predatory Impetus", "Psychic Impetus", "Redemption Arc", "Shiny Impetus",
];

/// On an opponent's creature, the Aura's controller is the goader. With two
/// players that is the only player the creature can attack, so it does;
/// with three it attacks the third.
#[test]
fn an_attached_goad_is_its_controllers() {
    for name in ATTACHED {
        let mut s = GameState::new(2, 7);
        let host = creature(&mut s, 0);
        let aura = put_card(&mut s, 1, name);
        assert!(s.goaders_of(host).is_empty(), "{name}: nothing while unattached");
        attach(&mut s, aura, host);
        assert_eq!(s.goaders_of(host), vec![1], "{name}");
        assert_eq!(choices(&mut s, host), (vec![DefendingEntity::Player(1)], false),
            "{name}: with two players it attacks the goader");

        let mut s = GameState::new(3, 7);
        let host = creature(&mut s, 0);
        let aura = put_card(&mut s, 1, name);
        attach(&mut s, aura, host);
        assert_eq!(choices(&mut s, host), (vec![DefendingEntity::Player(2)], false),
            "{name}: with three it attacks the other player");

        // Off the creature, the goad is gone with it.
        s.objects.get_mut(aura).unwrap().attached_to = None;
        s.objects.get_mut(host).unwrap().attachments.clear();
        assert!(s.goaders_of(host).is_empty(), "{name}: not once it is unattached");
    }
}

/// Every card whose Oracle text says "goad target creature", "goad it" or
/// "goad each …" in an ability the card file gives it. Slicer, Hired
/// Muscle is left out: its file is being rewritten.
const GOADS: [&str; 30] = [
    "Alela, Cunning Conqueror", "Bhaal, Lord of Murder", "Bjorna, Nightfall Alchemist",
    "Bloodboil Sorcerer", "Bohn, Beguiling Balladeer", "Bothersome Quasit", "Coveted Peacock",
    "Firkraag, Cunning Instigator", "Frenzied Gorespawn", "Geode Rager", "Glóin, Dwarf Emissary",
    "Goblin Racketeer", "Grenzo, Havoc Raiser", "Havoc Eater", "Jeering Homunculus",
    "Kaima, the Fractured Calm", "Komainu Battle Armor", "Laurine, the Diversion",
    "Maeve, Insidious Singer", "Marisi, Breaker of the Coil", "Nelly Borca, Impulsive Accuser",
    "Oceanus Dragon", "Red Death, Shipwrecker", "Renegade Silent", "Sly Instigator",
    "Sontaran General", "Taunting Kobold", "The Five Stages of Grief", "The Master, Mesmerist",
    "Vengeful Ancestor",
];

/// Every `Effect::Goad` the abilities of `name` produce for player 0, asked
/// with a creature of player 1's as the target and with the events a goad
/// trigger reads. The source is on the battlefield; an Aura of player 0's
/// is on the creature, for Kaima.
fn goads_of(name: &str) -> Vec<(PlayerId, Duration)> {
    let reg = catalog();
    let mut s = GameState::new(2, 7);
    let source = put_card(&mut s, 0, name);
    let victim = creature(&mut s, 1);
    let aura = put_card(&mut s, 0, "Pacifism");
    attach(&mut s, aura, victim);
    let def = reg.get(card(name)).unwrap();

    let selections = [
        vec![TargetChoice::Object(victim)],
        vec![TargetChoice::Player(1)],
    ];
    let events = [
        GameEvent::CreatureAttacks { attacker: source, defending: DefendingEntity::Player(1) },
        GameEvent::DamageDealt {
            source, target: DamageTarget::Player(1), amount: 1, is_combat: true,
        },
    ];
    let mut effects: Vec<Effect> = Vec::new();
    let mut ask = |f: &dyn Fn() -> Vec<Effect>| {
        effects.extend(std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_default());
    };
    for targets in &selections {
        let targets = TargetSelection { targets: targets.clone(), ..Default::default() };
        for t in &def.triggered_abilities {
            for event in &events {
                let pending = PendingTrigger {
                    source, trigger_id: t.id, controller: 0, trigger_event: event.clone(),
                    targets: targets.clone(),
                    effect_override: None, intervening_if: None, affected: None,
                };
                ask(&|| (t.effect)(&s, &pending, reg));
            }
        }
        for (i, a) in def.activated_abilities.iter().enumerate() {
            let ctx = ActivationContext {
                source, controller: 0, ability_index: i, targets: targets.clone(),
                x_value: Some(1), card_id: card(name), sacrificed: Vec::new(), exiled: Vec::new(),
            };
            ask(&|| (a.effect)(&s, &ctx, reg));
        }
    }
    let mut goads = Vec::new();
    for effect in &effects {
        effect.walk(&mut |e| {
            if let Effect::Goad { goader, duration, .. } = e { goads.push((*goader, *duration)); }
        });
    }
    goads
}

/// CR 701.15a: "Until the next turn of the controller of that spell or
/// ability, that creature is goaded." Not until end of turn.
#[test]
fn a_goad_lasts_until_the_goaders_next_turn() {
    let mut wrong = Vec::new();
    for name in GOADS {
        let goads = goads_of(name);
        if goads.is_empty() {
            wrong.push(format!("{name}: no goad"));
        }
        for (goader, duration) in goads {
            if goader != 0 || duration != Duration::UntilYourNextTurn(0) {
                wrong.push(format!("{name}: goaded by {goader} for {duration:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// "It's goaded for the rest of the game": no turn ends it.
#[test]
fn jon_irenicus_goads_for_the_rest_of_the_game() {
    let reg = catalog();
    let mut s = GameState::new(2, 7);
    let jon = put_card(&mut s, 0, "Jon Irenicus, Shattered One");
    let gift = creature(&mut s, 0);
    let def = reg.get(card("Jon Irenicus, Shattered One")).unwrap();
    let pending = PendingTrigger {
        source: jon, trigger_id: 1, controller: 0,
        trigger_event: GameEvent::CreatureAttacks { attacker: jon, defending: DefendingEntity::Player(1) },
        targets: TargetSelection {
            targets: vec![TargetChoice::Player(1), TargetChoice::Object(gift)],
            ..Default::default()
        },
        effect_override: None, intervening_if: None, affected: None,
    };
    let effects = (def.triggered_abilities[0].effect)(&s, &pending, reg);
    assert!(effects.iter().any(|e| matches!(e,
        Effect::Goad { target, goader: 0, duration: Duration::Permanent } if *target == gift)),
        "{effects:?}");
}

/// The four cards that used goad for an attack requirement with no goader:
/// the creature has to attack, and may attack the player whose card it is.
#[test]
fn an_attack_requirement_with_no_goader_is_not_goad() {
    for name in ["Dulcet Sirens", "The Akroan War", "Trench Behemoth", "Boros Battleshaper"] {
        assert!(goads_of(name).is_empty(), "{name} goads");
    }

    // The Akroan War, chapter II: "Until your next turn, creatures your
    // opponents control attack each combat if able." Player 1's Saga, so
    // player 0's creatures, the one that comes later too (CR 611.2c).
    let reg = catalog();
    let mut s = GameState::new(2, 7);
    let saga = put_card(&mut s, 1, "The Akroan War");
    let here = creature(&mut s, 0);
    let def = reg.get(card("The Akroan War")).unwrap();
    let chapter_ii = def.triggered_abilities.iter().find(|t| t.id == 3).unwrap();
    let pending = PendingTrigger {
        source: saga, trigger_id: 3, controller: 1,
        trigger_event: GameEvent::CreatureAttacks { attacker: saga, defending: DefendingEntity::Player(0) },
        targets: TargetSelection::default(),
        effect_override: None, intervening_if: None, affected: None,
    };
    for effect in (chapter_ii.effect)(&s, &pending, reg) { effect.execute(&mut s); }
    let later = creature(&mut s, 0);
    let theirs = creature(&mut s, 1);
    for id in [here, later] {
        assert!(s.must_attack(id), "an opponent's creature has to attack");
        assert!(s.goaders_of(id).is_empty(), "and is not goaded");
        assert_eq!(choices(&mut s, id), (vec![DefendingEntity::Player(1)], false));
    }
    assert!(!s.must_attack(theirs), "the Saga's controller's own need not");
}

/// The Aura is destroyed, as it would be in response. Returns the id it had
/// on the battlefield, which is what the ability on the stack still holds.
fn destroyed_in_response(s: &mut GameState, aura: ObjectId, host: ObjectId) -> ObjectId {
    Effect::DestroyPermanent { target: aura }.execute(s);
    assert!(s.objects.get(aura).is_none_or(|o| o.zone != Zone::Battlefield), "the Aura has left");
    assert!(s.objects.get(host).is_some_and(|o| o.zone == Zone::Battlefield && o.attached_to.is_none()
        && o.attachments.is_empty()), "the creature stays, with nothing on it");
    aura
}

/// CR 608.2h: an ability that needs information from its source, which has
/// left, uses what was last known of it. Redemption Arc's "{1}{W}: Exile
/// enchanted creature" exiles the creature the Aura was on when the Aura is
/// destroyed in response.
#[test]
fn redemption_arc_exiles_the_creature_it_was_on() {
    let reg = catalog();
    let mut s = GameState::new(2, 7);
    let host = creature(&mut s, 0);
    let arc = put_card(&mut s, 1, "Redemption Arc");
    attach(&mut s, arc, host);
    let def = reg.get(card("Redemption Arc")).unwrap();
    assert_eq!(def.activated_abilities.len(), 1, "the exile is the Aura's own ability");
    let ctx = ActivationContext {
        source: arc, controller: 1, ability_index: 0, targets: TargetSelection::default(),
        x_value: None, card_id: card("Redemption Arc"), sacrificed: Vec::new(), exiled: Vec::new(),
    };

    let arc = destroyed_in_response(&mut s, arc, host);
    let effects = (def.activated_abilities[0].effect)(&s, &ctx, reg);
    assert!(!effects.is_empty(), "the ability still finds the creature");
    for effect in effects { effect.execute(&mut s); }
    assert!(s.objects.get(host).is_none_or(|o| o.zone != Zone::Battlefield),
        "the creature {host} is exiled though the Aura {arc} was gone");
    assert!(s.objects.iter().any(|o| matches!(o.zone, Zone::Exile)), "and it is in exile");
}

/// The same for Incriminating Impetus's "When this Aura enters, suspect
/// enchanted creature": the creature is suspected though the Aura left
/// with the trigger on the stack.
#[test]
fn incriminating_impetus_suspects_the_creature_it_was_on() {
    let reg = catalog();
    let mut s = GameState::new(2, 7);
    let host = creature(&mut s, 0);
    let impetus = put_card(&mut s, 1, "Incriminating Impetus");
    attach(&mut s, impetus, host);
    let def = reg.get(card("Incriminating Impetus")).unwrap();
    let enters = def.triggered_abilities.iter().find(|t| t.id == 1).unwrap();
    let pending = PendingTrigger {
        source: impetus, trigger_id: 1, controller: 1,
        trigger_event: GameEvent::CreatureAttacks {
            attacker: impetus, defending: DefendingEntity::Player(0),
        },
        targets: TargetSelection::default(),
        effect_override: None, intervening_if: None, affected: None,
    };

    destroyed_in_response(&mut s, impetus, host);
    let effects = (enters.effect)(&s, &pending, reg);
    assert!(!effects.is_empty(), "the trigger still finds the creature");
    for effect in effects { effect.execute(&mut s); }
    assert!(s.objects.get(host).unwrap().status.suspected, "the creature is suspected");
    assert!(s.goaders_of(host).is_empty(), "and no longer goaded: the Aura is gone");
}
