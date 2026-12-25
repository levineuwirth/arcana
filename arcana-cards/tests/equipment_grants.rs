// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! What "equipped creature has ..." gives, and to whom.
//!
//! It is a static ability (CR 604.1): it applies as soon as the Equipment is
//! on a creature, never uses the stack, and follows the Equipment. A keyword
//! it grants is an ability like any other (CR 613.1f).

use arcana_core::actions::Action;
use arcana_core::combat::{AttackerDeclaration, CombatState, DefendingEntity};
use arcana_core::effects::{Effect, KeywordAbility::{self, *}};
use arcana_core::engine::step;
use arcana_core::events::MoveCause;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CounterKind, PlayerId};
use arcana_core::zones::Zone;

const CARDS: [(&str, &[KeywordAbility]); 8] = [
    ("Basilisk Collar", &[Deathtouch, Lifelink]),
    ("Lightning Greaves", &[Haste, Shroud]),
    ("Whispersilk Cloak", &[Shroud]),
    ("Sword of Vengeance", &[FirstStrike, Vigilance, Trample, Haste]),
    ("Haunted Cloak", &[Vigilance, Trample, Haste]),
    ("Chariot of Victory", &[FirstStrike, Trample, Haste]),
    ("Peregrine Mask", &[Defender, Flying, FirstStrike]),
    ("Power Fist", &[Trample]),
];
static ALL: [KeywordAbility; 9] =
    [Deathtouch, Lifelink, Haste, Shroud, FirstStrike, Vigilance, Trample, Defender, Flying];

/// Put a card onto the battlefield from its owner's hand.
fn enter(s: &mut GameState, reg: &CardRegistry, p: PlayerId, name: &str) -> ObjectId {
    let card = reg.card_id_by_name(name).unwrap_or_else(|| panic!("no card named {name}"));
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, p, Zone::Hand(p), card, chars));
    s.move_object_to_zone(id, Zone::Battlefield, MoveCause::SpellResolution).expect("entered")
}

fn attach(s: &mut GameState, equipment: ObjectId, to: ObjectId) {
    Effect::Attach { equipment_or_aura: equipment, target: to }.execute(s);
}

fn has(s: &GameState, id: ObjectId) -> Vec<&'static KeywordAbility> {
    ALL.iter().filter(|k| s.has_keyword(id, k)).collect()
}

#[test]
fn the_equipped_creature_has_what_the_card_says_and_no_other_does() {
    let reg = arcana_cards::build_catalog();
    for (name, keywords) in CARDS {
        let mut s = GameState::new(2, 0);
        let [a, b] = [0, 0].map(|p| enter(&mut s, &reg, p, "Grizzly Bears"));
        let e = enter(&mut s, &reg, 0, name);
        let want: Vec<_> = ALL.iter().filter(|k| keywords.contains(k)).collect();
        let unblockable = name == "Whispersilk Cloak";
        let power = if name == "Sword of Vengeance" { 4 } else { 2 };
        let check = |s: &GameState, on: ObjectId, off: ObjectId| {
            assert_eq!(has(s, on), want, "{name}");
            assert_eq!(s.cant_be_blocked(on), unblockable, "{name}");
            assert_eq!((s.computed_power(on), s.computed_toughness(on)), (Some(power), Some(2)), "{name}");
            assert!(has(s, off).is_empty() && !s.cant_be_blocked(off), "{name}");
            assert_eq!(s.computed_power(off), Some(2), "{name}");
        };
        assert!(has(&s, a).is_empty(), "{name} is on nothing yet");
        attach(&mut s, e, a);
        check(&s, a, b);
        attach(&mut s, e, b);
        check(&s, b, a);
        s.move_object_to_zone(e, Zone::Graveyard(0), MoveCause::SpellResolution);
        assert!(has(&s, b).is_empty() && !s.cant_be_blocked(b), "{name}");
        assert_eq!(s.computed_power(b), Some(2), "{name}");
        // None of them says "when this Equipment enters".
        assert!(reg.get_by_str(name).unwrap().triggered_abilities.is_empty(), "{name}");
    }
}

/// Player 0's Grizzly Bears wears `name` and hits player 1.
fn hit_with(reg: &CardRegistry, name: &str) -> (GameState, ObjectId) {
    let mut s = GameState::new(2, 0);
    let bears = enter(&mut s, reg, 0, "Grizzly Bears");
    let e = enter(&mut s, reg, 0, name);
    attach(&mut s, e, bears);
    s.objects.get_mut(bears).unwrap().status.summoning_sick = false;
    s.turn.active_player = 0;
    s.turn.phase = Phase::Combat;
    s.turn.step = Step::DeclareAttackers;
    s.combat = Some(CombatState::new());
    s.enter_declare_attackers();
    let attack = Action::DeclareAttackers { attackers: vec![AttackerDeclaration {
        attacker: bears, defending: DefendingEntity::Player(1) }] };
    assert!(legal_actions(&s, reg).contains(&attack));
    s = step(s, attack, reg).0;
    for _ in 0..30 {
        if s.turn.phase != Phase::Combat { return (s, bears); }
        let actions = legal_actions(&s, reg);
        let next = actions.iter().find(|a| a.is_pass())
            .or_else(|| actions.iter().find(|a| !a.is_concede())).expect("a decision").clone();
        s = step(s, next, reg).0;
    }
    panic!("combat did not end");
}

#[test]
fn damage_from_the_equipped_creature_counts() {
    let reg = arcana_cards::build_catalog();
    // Lifelink: its controller gains as much (CR 702.15b).
    let (s, _) = hit_with(&reg, "Basilisk Collar");
    assert_eq!((s.player(0).life, s.player(1).life), (22, 18));
    // Power Fist: that many +1/+1 counters on the creature, not the Equipment.
    let (s, bears) = hit_with(&reg, "Power Fist");
    assert_eq!(s.player(1).life, 18);
    assert_eq!(s.objects.get(bears).unwrap().counters.get(&CounterKind::PlusOnePlusOne), Some(&2));
}
