// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5jy: soulshift as CR 702.46a has it. "When this permanent is put
//! into a graveyard from the battlefield, you may return target Spirit
//! card with mana value N or less from your graveyard to your hand."
//!
//! Before, the trigger went on the stack with no target and its
//! controller picked a card as it resolved, from the graveyard of the
//! dead card's owner and among cards with Spirit printed on them; and a
//! permanent with two instances triggered once (CR 702.46b).

use arcana_core::actions::{Action, ChoiceKind, ChoiceResponse};
use arcana_core::effects::Effect;
use arcana_core::engine::step;
use arcana_core::events::MoveCause;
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
    grafter: CardId,
    garami: CardId,
    sailor: CardId,
    eagle: CardId,
    mascot: CardId,
    cub: CardId,
    murder: CardId,
}

fn cards() -> Cards {
    let mut reg = CardRegistry::new();
    Cards {
        // Burr Grafter: 2/2 Spirit, soulshift 3, mana value 4.
        grafter: arcana_cards::chk::burr_grafter::register(&mut reg),
        // Forked-Branch Garami: "Soulshift 4, soulshift 4".
        garami: arcana_cards::bok::forked_branch_garami::register(&mut reg),
        // Spectral Sailor: Spirit, mana value 1.
        sailor: arcana_cards::fdn::spectral_sailor::register(&mut reg),
        // Empyrean Eagle: Bird Spirit, mana value 3.
        eagle: arcana_cards::m20::empyrean_eagle::register(&mut reg),
        // Three Tree Mascot: Shapeshifter with changeling, mana value 2.
        mascot: arcana_cards::fdn::three_tree_mascot::register(&mut reg),
        // Bear Cub: Bear, mana value 2.
        cub: arcana_cards::fdn::bear_cub::register(&mut reg),
        murder: arcana_cards::isd::murder::register(&mut reg),
        reg,
    }
}

fn add(s: &mut GameState, c: &Cards, owner: PlayerId, card: CardId, zone: Zone) -> ObjectId {
    let id = s.allocate_object_id();
    let chars = c.reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    id
}

/// Player 0's main phase, with priority and mana for a Murder.
fn table() -> GameState {
    let mut s = GameState::new(2, 0);
    s.turn.active_player = 0;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    s.player_mut(0).mana_pool.add_mana(ManaColor::Black, 3, 0);
    s
}

fn objects(sel: &TargetSelection) -> Vec<ObjectId> {
    sel.targets.iter().filter_map(|t| match t {
        TargetChoice::Object(o) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(o)) => Some(*o),
        _ => None,
    }).collect()
}

/// Player 0 casts Murder on `victim` and both players pass until it has
/// resolved. What the engine asks next is in the yield.
fn kill(mut s: GameState, c: &Cards, victim: ObjectId) -> (GameState, EngineYield) {
    let spell = add(&mut s, c, 0, c.murder, Zone::Hand(0));
    let cast = legal_actions(&s, &c.reg).into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == spell && objects(targets) == vec![victim]))
        .expect("Murder can be cast at the creature");
    let (mut s, mut y) = step(s, cast, &c.reg);
    for _ in 0..10 {
        if !s.objects.objects_in_zone(Zone::Stack).any(|o| o.card_id == c.murder) { return (s, y); }
        (s, y) = step(s, Action::PassPriority, &c.reg);
    }
    panic!("Murder did not resolve");
}

/// The targets on offer for the trigger being put on the stack, and who is
/// asked. Empty when no target is being asked for.
fn offered(s: &GameState, y: &EngineYield) -> (Option<PlayerId>, Vec<ObjectId>) {
    let asked = s.pending_choice.as_ref()
        .filter(|pc| matches!(pc.kind, ChoiceKind::ChooseTargets { .. }))
        .map(|pc| pc.choosing_player);
    let EngineYield::PendingDecision { legal_actions, .. } = y else { return (asked, Vec::new()) };
    let mut out: Vec<ObjectId> = legal_actions.iter().filter_map(|a| match a {
        Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. } =>
            Some(objects(selection)),
        _ => None,
    }).flatten().collect();
    out.sort();
    out.dedup();
    (asked, out)
}

fn target(s: GameState, y: &EngineYield, c: &Cards, want: ObjectId) -> (GameState, EngineYield) {
    let EngineYield::PendingDecision { legal_actions, .. } = y else { panic!("a decision") };
    let a = legal_actions.iter().find(|a| matches!(a,
        Action::SubmitResolutionChoice { response: ChoiceResponse::ChooseTargets { selection }, .. }
            if objects(selection) == vec![want])).cloned().expect("that target is offered");
    step(s, a, &c.reg)
}

/// Pass until the trigger asks its yes-or-no, answer it, and pass until
/// the stack is empty. Returns whether the question was asked.
fn resolve(mut s: GameState, mut y: EngineYield, c: &Cards, answer: bool) -> (GameState, bool) {
    let mut asked = false;
    for _ in 0..40 {
        if s.stack_is_empty() && s.pending_choice.is_none() { return (s, asked); }
        let EngineYield::PendingDecision { legal_actions, .. } = &y else { return (s, asked) };
        let yes_no = legal_actions.iter().find(|a| matches!(a,
            Action::SubmitResolutionChoice { response: ChoiceResponse::YesNo { answer: x }, .. } if *x == answer));
        let a = match yes_no {
            Some(a) => { asked = true; a.clone() }
            None => legal_actions.iter().find(|a| a.is_pass()).cloned().expect("a pass"),
        };
        (s, y) = step(s, a, &c.reg);
    }
    panic!("the stack did not settle");
}

fn count(s: &GameState, card: CardId, zone: Zone) -> usize {
    s.objects.objects_in_zone(zone).filter(|o| o.card_id == card).count()
}

/// The target is chosen as the trigger goes on the stack, among the
/// Spirit cards of mana value N or less in its controller's graveyard;
/// the return is asked as it resolves.
#[test]
fn the_target_is_chosen_on_the_stack_and_the_return_is_optional() {
    for answer in [true, false] {
        let c = cards();
        let mut s = table();
        let grafter = add(&mut s, &c, 0, c.grafter, Zone::Battlefield);
        let sailor = add(&mut s, &c, 0, c.sailor, Zone::Graveyard(0));
        let eagle = add(&mut s, &c, 0, c.eagle, Zone::Graveyard(0));
        add(&mut s, &c, 0, c.cub, Zone::Graveyard(0));
        add(&mut s, &c, 1, c.sailor, Zone::Graveyard(1));
        let (s, y) = kill(s, &c, grafter);
        // Burr Grafter itself is a Spirit, but its mana value is 4.
        assert_eq!(offered(&s, &y), (Some(0), vec![sailor, eagle]),
            "the two Spirits of mana value 3 or less in player 0's graveyard");
        let (s, y) = target(s, &y, &c, sailor);
        assert_eq!(s.stack.len(), 1, "the trigger is on the stack");
        assert_eq!(objects(&s.stack[0].targets), vec![sailor], "with its target");
        assert_eq!(count(&s, c.sailor, Zone::Graveyard(0)), 1, "nothing has moved yet");
        let (s, asked) = resolve(s, y, &c, answer);
        assert!(asked, "its controller is asked whether to return the card");
        assert_eq!(count(&s, c.sailor, Zone::Hand(0)), usize::from(answer));
        assert_eq!(count(&s, c.sailor, Zone::Graveyard(0)), usize::from(!answer));
        assert_eq!(count(&s, c.eagle, Zone::Graveyard(0)), 1);
    }
}

/// A card with changeling is a Spirit in the graveyard (CR 702.73a); a
/// Bear is not.
#[test]
fn a_changeling_card_is_a_legal_target() {
    let c = cards();
    let mut s = table();
    let grafter = add(&mut s, &c, 0, c.grafter, Zone::Battlefield);
    let mascot = add(&mut s, &c, 0, c.mascot, Zone::Graveyard(0));
    add(&mut s, &c, 0, c.cub, Zone::Graveyard(0));
    let (s, y) = kill(s, &c, grafter);
    assert_eq!(offered(&s, &y), (Some(0), vec![mascot]));
    let (s, y) = target(s, &y, &c, mascot);
    let (s, _) = resolve(s, y, &c, true);
    assert_eq!(count(&s, c.mascot, Zone::Hand(0)), 1);
}

/// With no legal target the trigger is not put on the stack (CR 603.3d).
#[test]
fn no_legal_spirit_no_trigger() {
    let c = cards();
    let mut s = table();
    let grafter = add(&mut s, &c, 0, c.grafter, Zone::Battlefield);
    add(&mut s, &c, 0, c.cub, Zone::Graveyard(0));
    add(&mut s, &c, 1, c.sailor, Zone::Graveyard(1));
    let (s, y) = kill(s, &c, grafter);
    assert_eq!(offered(&s, &y), (None, Vec::new()));
    assert!(s.stack_is_empty());
    assert!(s.pending_choice.is_none());
}

/// A target that has left the graveyard is illegal as the trigger
/// resolves: nothing is asked and nothing returns (CR 608.2b).
#[test]
fn the_trigger_does_nothing_if_its_target_has_left_the_graveyard() {
    let c = cards();
    let mut s = table();
    let grafter = add(&mut s, &c, 0, c.grafter, Zone::Battlefield);
    let sailor = add(&mut s, &c, 0, c.sailor, Zone::Graveyard(0));
    let eagle = add(&mut s, &c, 0, c.eagle, Zone::Graveyard(0));
    let (s, y) = kill(s, &c, grafter);
    let (mut s, y) = target(s, &y, &c, sailor);
    s.move_object_to_zone(sailor, Zone::Exile, MoveCause::SpellResolution).expect("exiled");
    let (s, asked) = resolve(s, y, &c, true);
    assert!(!asked, "the return is not offered");
    assert_eq!(count(&s, c.sailor, Zone::Hand(0)), 0);
    assert_eq!(count(&s, c.sailor, Zone::Exile), 1);
    assert!(s.objects.get(eagle).is_some_and(|o| o.zone == Zone::Graveyard(0)),
        "and no other Spirit is taken in its place");
}

/// The player who controlled the creature as it died controls the trigger
/// and returns a Spirit from their own graveyard (CR 603.3a).
#[test]
fn a_stolen_creatures_soulshift_is_its_last_controllers() {
    let c = cards();
    let mut s = table();
    let grafter = add(&mut s, &c, 0, c.grafter, Zone::Battlefield);
    add(&mut s, &c, 0, c.sailor, Zone::Graveyard(0));
    let theirs = add(&mut s, &c, 1, c.eagle, Zone::Graveyard(1));
    Effect::ChangeControl { target: grafter, new_controller: 1 }.execute(&mut s);
    let (s, y) = kill(s, &c, grafter);
    assert_eq!(count(&s, c.grafter, Zone::Graveyard(0)), 1, "the card is in its owner's graveyard");
    assert_eq!(offered(&s, &y), (Some(1), vec![theirs]),
        "player 1 is asked, and only the Spirit in player 1's graveyard is legal");
    let (s, y) = target(s, &y, &c, theirs);
    let (s, _) = resolve(s, y, &c, true);
    assert_eq!(count(&s, c.eagle, Zone::Hand(1)), 1);
    assert_eq!(count(&s, c.sailor, Zone::Graveyard(0)), 1);
}

/// Forked-Branch Garami has soulshift 4 twice, and each instance triggers
/// (CR 702.46b): two triggers, two targets, two returns.
#[test]
fn garamis_two_instances_are_two_triggers() {
    let c = cards();
    let mut s = table();
    let garami = add(&mut s, &c, 0, c.garami, Zone::Battlefield);
    let sailor = add(&mut s, &c, 0, c.sailor, Zone::Graveyard(0));
    let eagle = add(&mut s, &c, 0, c.eagle, Zone::Graveyard(0));
    let (s, y) = kill(s, &c, garami);
    let (s, y) = target(s, &y, &c, sailor);
    assert_eq!(offered(&s, &y).0, Some(0), "the second trigger asks for its target");
    let (s, y) = target(s, &y, &c, eagle);
    assert_eq!(s.stack.len(), 2, "one trigger for each instance");
    let (s, _) = resolve(s, y, &c, true);
    assert_eq!(count(&s, c.sailor, Zone::Hand(0)), 1);
    assert_eq!(count(&s, c.eagle, Zone::Hand(0)), 1);
}
