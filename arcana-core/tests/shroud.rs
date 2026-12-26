// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5ac: shroud. "This permanent can't be the target of spells or
//! abilities" (CR 702.18a), its controller's included. Before, nothing in
//! the engine read `KeywordAbility::Shroud`, so a shrouded creature was
//! as good a target as any.

use arcana_core::actions::Action;
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::layers::Duration;
use arcana_core::engine::step;
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::GameObject;
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice, TargetSelection};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, ManaColor, PlayerId};
use arcana_core::zones::Zone;
use arcana_core::{EngineYield, ObjectId};

struct Cards {
    reg: CardRegistry,
    insect: CardId,
    bears: CardId,
    growth: CardId,
    bolt: CardId,
    greaves: CardId,
    plaguecrafter: CardId,
    wrath: CardId,
}

fn cards() -> Cards {
    let mut reg = CardRegistry::new();
    Cards {
        insect: arcana_cards::mmq::deadly_insect::register(&mut reg),
        bears: arcana_cards::lea::grizzly_bears::register(&mut reg),
        growth: arcana_cards::fdn::giant_growth::register(&mut reg),
        bolt: arcana_cards::lea::lightning_bolt::register(&mut reg),
        greaves: arcana_cards::soc::lightning_greaves::register(&mut reg),
        plaguecrafter: arcana_cards::rvr::plaguecrafter::register(&mut reg),
        wrath: arcana_cards::cmm::wrath_of_god::register(&mut reg),
        reg,
    }
}

fn add(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, card: CardId, zone: Zone) -> ObjectId {
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    if let Zone::Library(p) = zone { s.player_mut(p).library_top_to_bottom.push(id); }
    id
}

/// Player `active`'s main phase, with priority.
fn table(active: PlayerId) -> GameState {
    let mut s = GameState::new(2, 0);
    s.turn.active_player = active;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(active);
    s
}

fn objects(sel: &TargetSelection) -> Vec<ObjectId> {
    sel.targets.iter().filter_map(|t| match t {
        TargetChoice::Object(o) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(o)) => Some(*o),
        _ => None,
    }).collect()
}

/// Every object that some offered cast of `spell` targets.
fn cast_targets(s: &GameState, reg: &CardRegistry, spell: ObjectId) -> Vec<ObjectId> {
    let mut out: Vec<ObjectId> = legal_actions(s, reg).iter().filter_map(|a| match a {
        Action::CastSpell { object_id, targets, .. } if *object_id == spell => Some(objects(targets)),
        _ => None,
    }).flatten().collect();
    out.sort();
    out.dedup();
    out
}

/// Every object that some offered activation of `source` targets.
fn activation_targets(s: &GameState, reg: &CardRegistry, source: ObjectId) -> Vec<ObjectId> {
    let mut out: Vec<ObjectId> = legal_actions(s, reg).iter().filter_map(|a| match a {
        Action::ActivateAbility { source: src, targets, .. } if *src == source => Some(objects(targets)),
        _ => None,
    }).flatten().collect();
    out.sort();
    out.dedup();
    out
}

fn settle(mut s: GameState, mut y: EngineYield, reg: &CardRegistry) -> GameState {
    for _ in 0..100 {
        if s.stack_is_empty() && s.pending_choice.is_none() { return s; }
        let EngineYield::PendingDecision { legal_actions, .. } = &y else { return s };
        let a = legal_actions.iter().find(|a| a.is_pass()).cloned()
            .or_else(|| legal_actions.iter().find(|a| !matches!(a, Action::Concede)).cloned())
            .expect("an action");
        (s, y) = step(s, a, reg);
    }
    panic!("the stack did not settle");
}

/// How many cards `card` are in `zone`. A card that changes zones is a new
/// object (CR 400.7), so the tests count cards and do not follow ids.
fn count(s: &GameState, card: CardId, zone: Zone) -> usize {
    s.objects.iter().filter(|o| o.card_id == card && o.zone == zone).count()
}

fn cast(s: GameState, reg: &CardRegistry, spell: ObjectId) -> GameState {
    let cast = legal_actions(&s, reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell))
        .expect("the spell is castable");
    let (s, y) = step(s, cast, reg);
    settle(s, y, reg)
}

fn cast_at(s: GameState, reg: &CardRegistry, spell: ObjectId, target: ObjectId) -> (GameState, EngineYield) {
    let cast = legal_actions(&s, reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == spell && objects(targets) == vec![target]))
        .expect("the cast at that target is offered");
    step(s, cast, reg)
}

/// Neither an opponent's spell nor its controller's own may target a
/// creature with shroud printed on it; a creature beside it still may be.
#[test]
fn a_shrouded_creature_is_no_target_for_either_player() {
    let c = cards();
    for caster in 0..2 {
        let mut s = table(caster);
        s.player_mut(caster).mana_pool.add_mana(ManaColor::Green, 1, 0);
        s.player_mut(caster).mana_pool.add_mana(ManaColor::Red, 1, 0);
        let insect = add(&mut s, &c.reg, 0, c.insect, Zone::Battlefield);
        let bears = add(&mut s, &c.reg, 0, c.bears, Zone::Battlefield);
        let growth = add(&mut s, &c.reg, caster, c.growth, Zone::Hand(caster));
        let bolt = add(&mut s, &c.reg, caster, c.bolt, Zone::Hand(caster));
        assert!(s.has_keyword(insect, &KeywordAbility::Shroud), "the insect has shroud");
        assert_eq!(cast_targets(&s, &c.reg, growth), vec![bears],
            "player {caster}'s Giant Growth has the bears as its only target");
        assert_eq!(cast_targets(&s, &c.reg, bolt), vec![bears],
            "player {caster}'s Lightning Bolt has the bears as its only creature target");
    }
}

/// With the shrouded creature alone on the battlefield a creature spell
/// with one target cannot be cast at all (CR 601.2c).
#[test]
fn a_spell_with_only_a_shrouded_target_is_not_castable() {
    let c = cards();
    let mut s = table(0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Green, 1, 0);
    add(&mut s, &c.reg, 0, c.insect, Zone::Battlefield);
    let growth = add(&mut s, &c.reg, 0, c.growth, Zone::Hand(0));
    assert!(!legal_actions(&s, &c.reg).iter().any(|a|
        matches!(a, Action::CastSpell { object_id, .. } if *object_id == growth)),
        "Giant Growth has no legal target");
}

/// Shroud granted by a static ability counts, and it stops an activated
/// ability as it stops a spell: once Lightning Greaves is on one creature,
/// neither its own equip ability nor a spell may target that creature.
#[test]
fn granted_shroud_stops_spells_and_abilities() {
    let c = cards();
    let mut s = table(0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Green, 3, 0);
    let first = add(&mut s, &c.reg, 0, c.bears, Zone::Battlefield);
    let second = add(&mut s, &c.reg, 0, c.bears, Zone::Battlefield);
    let in_hand = add(&mut s, &c.reg, 0, c.greaves, Zone::Hand(0));
    let growth = add(&mut s, &c.reg, 0, c.growth, Zone::Hand(0));
    // Cast, so that the Greaves' static abilities are installed as they enter.
    let s = cast(s, &c.reg, in_hand);
    let greaves = s.objects.iter().find(|o| o.card_id == c.greaves && o.zone.is_battlefield())
        .expect("the Greaves resolved").id;
    assert_eq!(activation_targets(&s, &c.reg, greaves), vec![first, second],
        "the unattached Greaves may be equipped to either creature");

    let equip = legal_actions(&s, &c.reg).into_iter()
        .find(|a| matches!(a, Action::ActivateAbility { source, targets, .. }
            if *source == greaves && objects(targets) == vec![first]))
        .expect("equip the first creature");
    let (s, y) = step(s, equip, &c.reg);
    let s = settle(s, y, &c.reg);
    assert_eq!(s.objects.get(greaves).unwrap().attached_to, Some(first), "the Greaves are attached");
    assert!(s.has_keyword(first, &KeywordAbility::Shroud), "the equipped creature has shroud");

    assert_eq!(activation_targets(&s, &c.reg, greaves), vec![second],
        "equip may no longer target the shrouded creature");
    assert_eq!(cast_targets(&s, &c.reg, growth), vec![second],
        "nor may a spell of its controller");
}

/// A target that gains shroud after it was chosen is illegal as the spell
/// resolves; with no legal target left the spell does nothing and goes to
/// the graveyard (CR 608.2b).
#[test]
fn a_target_that_gains_shroud_before_resolution_is_untouched() {
    let c = cards();
    let mut s = table(0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Red, 1, 0);
    let bears = add(&mut s, &c.reg, 1, c.bears, Zone::Battlefield);
    let bolt = add(&mut s, &c.reg, 0, c.bolt, Zone::Hand(0));
    let (mut s, y) = cast_at(s, &c.reg, bolt, bears);
    assert!(!s.stack_is_empty(), "the Bolt is on the stack");
    Effect::GrantKeyword { target: bears, keyword: KeywordAbility::Shroud, duration: Duration::EndOfTurn }
        .execute(&mut s);
    let s = settle(s, y, &c.reg);
    let b = s.objects.get(bears).expect("the bears are still the same object");
    assert!(b.zone.is_battlefield(), "the bears are still on the battlefield");
    assert_eq!(b.damage_marked, 0, "and took no damage");
    assert_eq!(count(&s, c.bolt, Zone::Graveyard(0)), 1, "the Bolt left the stack for the graveyard");
}

/// Without the shroud the same Bolt kills the bears: the test above is
/// not passing for another reason.
#[test]
fn the_same_bolt_kills_an_unshrouded_target() {
    let c = cards();
    let mut s = table(0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Red, 1, 0);
    let bears = add(&mut s, &c.reg, 1, c.bears, Zone::Battlefield);
    let bolt = add(&mut s, &c.reg, 0, c.bolt, Zone::Hand(0));
    let (s, y) = cast_at(s, &c.reg, bolt, bears);
    let s = settle(s, y, &c.reg);
    assert_eq!(count(&s, c.bears, Zone::Battlefield), 0);
    assert_eq!(count(&s, c.bears, Zone::Graveyard(1)), 1);
}

/// Shroud stops targets only. A player told to sacrifice a creature of
/// their choice may choose, and must give up, a shrouded one: Plaguecrafter
/// targets nothing (CR 702.18a, 115.10a).
#[test]
fn a_shrouded_creature_can_be_chosen_and_sacrificed() {
    let c = cards();
    let mut s = table(1);
    s.player_mut(1).mana_pool.add_mana(ManaColor::Black, 3, 0);
    add(&mut s, &c.reg, 0, c.insect, Zone::Battlefield);
    let crafter = add(&mut s, &c.reg, 1, c.plaguecrafter, Zone::Hand(1));
    let s = cast(s, &c.reg, crafter);
    assert_eq!(count(&s, c.insect, Zone::Battlefield), 0);
    assert_eq!(count(&s, c.insect, Zone::Graveyard(0)), 1,
        "the shrouded insect was its controller's only creature and was sacrificed");
}

/// An effect that names no target reaches a shrouded creature: Wrath of
/// God destroys it.
#[test]
fn an_untargeted_sweep_destroys_a_shrouded_creature() {
    let c = cards();
    let mut s = table(1);
    s.player_mut(1).mana_pool.add_mana(ManaColor::White, 4, 0);
    add(&mut s, &c.reg, 0, c.insect, Zone::Battlefield);
    let wrath = add(&mut s, &c.reg, 1, c.wrath, Zone::Hand(1));
    let s = cast(s, &c.reg, wrath);
    assert_eq!(count(&s, c.insect, Zone::Battlefield), 0);
    assert_eq!(count(&s, c.insect, Zone::Graveyard(0)), 1);
}

/// A shrouded card is shrouded only as a permanent (CR 113.6): in a
/// graveyard it is a legal target like any other card. The unit test in
/// `targets.rs` covers the stack.
#[test]
fn shroud_works_only_on_the_battlefield() {
    use arcana_core::targets::TargetRequirement;
    let c = cards();
    let mut s = table(0);
    let dead = add(&mut s, &c.reg, 1, c.insect, Zone::Graveyard(1));
    let live = add(&mut s, &c.reg, 1, c.insect, Zone::Battlefield);
    let req = TargetRequirement::target_creature();
    for p in 0..2 {
        assert!(!req.matches_choice(&TargetChoice::Object(live), &s, arcana_core::objects::NULL_OBJECT_ID, p));
    }
    let card = TargetRequirement {
        filter: arcana_core::targets::TargetFilter::Card {
            zone: Zone::Graveyard(1),
            filter: arcana_core::targets::ObjectFilter::creature(),
        },
        ..TargetRequirement::target_creature()
    };
    assert!(card.matches_choice(&TargetChoice::Object(dead), &s, arcana_core::objects::NULL_OBJECT_ID, 0),
        "a creature card in a graveyard has no shroud to stop a target");
}
