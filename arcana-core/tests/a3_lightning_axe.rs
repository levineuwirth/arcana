// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A3, Lightning Axe and mandatory additional spell costs (P1 / A1.5y):
//! "As an additional cost to cast this spell, discard a card or pay {5}.
//! Lightning Axe deals 5 damage to target creature."
//!
//! Tests cover the seven Lightning Axe invariants from the A3 scoping pass
//! plus the general [`SpellAdditionalCost`] shapes (discard, sacrifice,
//! pay life, exile from graveyard, conjunctive disjointness, flashback,
//! cost modifiers, and multi-face isolation).

use arcana_core::actions::{
    Action, AdditionalCostPayment, CastModifier, ChoiceKind, ChoiceResponse, CostReductions,
    ManaPaymentPlan,
};
use arcana_core::effects::{Effect, KeywordAbility};
use arcana_core::engine::step;
use arcana_core::events::MoveCause;
use arcana_core::layers::{ContinuousEffect, Duration};
use arcana_core::legal_actions::{is_mana_activation, legal_actions};
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::{
    CardDefinition, CardFace, CardRegistry, SpellAbilityDef, SpellAdditionalCost,
};
use arcana_core::render::render_action;
use arcana_core::stack::StackEntry;
use arcana_core::state::GameState;
use arcana_core::targets::{
    ControllerConstraint, ObjectFilter, ObjectOrPlayer, TargetChoice, TargetSelection,
};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ColorSet, ManaColor, PlayerId, PtValue, TypeLine};
use arcana_core::zones::Zone;

const AXE: &str = "Lightning Axe";
const BOLT: &str = "Lightning Bolt";
const FIERY: &str = "Fiery Temper";
const QUELLER: &str = "Spell Queller";
const BEARS: &str = "Grizzly Bears";
const DRAGON: &str = "Shivan Dragon";
const MOUNTAIN: &str = "Mountain";
const PLATEAU: &str = "Plateau";

fn registry() -> CardRegistry {
    let mut r = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut r);
    r
}

fn table(p: PlayerId) -> GameState {
    let mut s = GameState::new(2, 20261214);
    s.turn.active_player = p;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(p);
    s
}

fn add(s: &mut GameState, r: &CardRegistry, p: PlayerId, name: &str, zone: Zone) -> ObjectId {
    let card = r.card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(
        id,
        p,
        zone,
        card,
        r.get(card).unwrap().initial_characteristics().clone(),
    ));
    id
}

fn enter(s: &mut GameState, r: &CardRegistry, p: PlayerId, name: &str) -> ObjectId {
    let id = add(s, r, p, name, Zone::Hand(p));
    let id = s
        .move_object_to_zone(id, Zone::Battlefield, MoveCause::SpellResolution)
        .expect("entered");
    s.trigger_event_cursor = s.event_log.len();
    s.objects.get_mut(id).unwrap().status.summoning_sick = false;
    id
}

fn float(s: &mut GameState, p: PlayerId, color: ManaColor, n: u32) {
    s.player_mut(p).mana_pool.add_mana(color, n, 0);
}

fn pass_until_stack_empty(mut s: GameState, r: &CardRegistry) -> GameState {
    for _ in 0..64 {
        if s.stack_is_empty() && s.pending_choice.is_none() {
            return s;
        }
        let acts = legal_actions(&s, r);
        let pass = acts
            .into_iter()
            .find(|a| matches!(a, Action::PassPriority))
            .expect("PassPriority legal while resolving stack");
        s = step(s, pass, r).0;
    }
    panic!("stack did not empty");
}

fn axe_casts(s: &GameState, r: &CardRegistry, axe_id: ObjectId) -> Vec<Action> {
    legal_actions(s, r)
        .into_iter()
        .filter(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == axe_id))
        .collect()
}

/// 1. With one other card in hand and `{5}{R}` floating, Lightning Axe offers
///    exactly two casts (discard that card for `{R}`, or pay `{5}{R}`); with
///    an empty rest-of-hand, only `{5}{R}` is offered (unpaid `{R}` is
///    absent), and resolving it deals 5 lethal damage to a 5/5 creature.
#[test]
fn one_other_card_offers_two_choices_and_empty_hand_requires_pay_five() {
    let r = registry();
    let mut s = table(0);
    let axe = add(&mut s, &r, 0, AXE, Zone::Hand(0));
    let mtn = add(&mut s, &r, 0, MOUNTAIN, Zone::Hand(0));
    let dragon = enter(&mut s, &r, 1, DRAGON); // 5/5 creature
    float(&mut s, 0, ManaColor::Red, 6);

    let casts = axe_casts(&s, &r, axe);
    assert_eq!(casts.len(), 2, "expected discard branch + pay-{{5}} branch: {casts:?}");

    let discard_cast = casts
        .iter()
        .find(|a| {
            matches!(
                a,
                Action::CastSpell { additional_costs, mana_payment, .. }
                    if additional_costs == &vec![AdditionalCostPayment::Discard(mtn)]
                        && mana_payment.assignments.len() == 1
            )
        })
        .expect("discard-card cast for {R} must be offered")
        .clone();
    let pay5_cast = casts
        .iter()
        .find(|a| {
            matches!(
                a,
                Action::CastSpell { additional_costs, mana_payment, .. }
                    if additional_costs.is_empty()
                        && mana_payment.assignments.len() == 6
            )
        })
        .expect("pay-{5} cast for {5}{R} must be offered")
        .clone();

    // Rendering distinguishes the two branches for CLI/web UI.
    let discard_label = render_action(&discard_cast, &s, &r);
    let pay5_label = render_action(&pay5_cast, &s, &r);
    assert!(discard_label.contains("discard Mountain"), "got {discard_label}");
    assert_ne!(discard_label, pay5_label);

    // Stepping the discard branch spends {R}, puts Mountain in graveyard,
    // and deals 5 lethal damage to Shivan Dragon on resolution.
    let (s_disc, _) = step(s.clone(), discard_cast, &r);
    assert_eq!(s_disc.player(0).mana_pool.total(), 5, "discard branch spends {{R}}");
    assert_eq!(
        s_disc.objects.objects_in_zone(Zone::Graveyard(0)).count(),
        1,
        "discarded Mountain moved to graveyard"
    );
    let s_disc = pass_until_stack_empty(s_disc, &r);
    assert!(
        s_disc.objects.objects_in_zone(Zone::Battlefield).all(|o| o.id != dragon),
        "5 damage kills 5/5 Shivan Dragon"
    );

    // Stepping the pay-{5} branch spends all 6 mana and keeps Mountain in hand.
    let (s_pay5, _) = step(s.clone(), pay5_cast, &r);
    assert_eq!(s_pay5.player(0).mana_pool.total(), 0, "pay-{{5}} branch spends {{5}}{{R}}");
    assert!(
        s_pay5.objects.objects_in_zone(Zone::Hand(0)).any(|o| o.id == mtn),
        "Mountain stays in hand on pay-{{5}} branch"
    );

    // With no other card in hand and only {R} floating, NO cast is legal
    // (unpaid {R} cast must be absent).
    let mut s_empty = table(0);
    let axe2 = add(&mut s_empty, &r, 0, AXE, Zone::Hand(0));
    let _bears = enter(&mut s_empty, &r, 1, BEARS);
    float(&mut s_empty, 0, ManaColor::Red, 1);
    assert!(
        axe_casts(&s_empty, &r, axe2).is_empty(),
        "cannot cast Lightning Axe for {{R}} alone with no other card in hand"
    );

    // Adding {5} more mana enables only the {5}{R} branch.
    float(&mut s_empty, 0, ManaColor::Red, 5);
    let empty_casts = axe_casts(&s_empty, &r, axe2);
    assert_eq!(empty_casts.len(), 1, "only pay-{{5}} branch with empty rest-of-hand");
    assert!(matches!(
        &empty_casts[0],
        Action::CastSpell { additional_costs, mana_payment, .. }
            if additional_costs.is_empty() && mana_payment.assignments.len() == 6
    ));
}

/// 2. Lightning Axe cannot discard itself — neither in legal_actions nor
///    if submitted directly to the engine.
#[test]
fn lightning_axe_cannot_discard_itself() {
    let r = registry();
    let mut s = table(0);
    let axe = add(&mut s, &r, 0, AXE, Zone::Hand(0));
    let bears = enter(&mut s, &r, 1, BEARS);
    float(&mut s, 0, ManaColor::Red, 6);

    for cast in axe_casts(&s, &r, axe) {
        if let Action::CastSpell { additional_costs, .. } = cast {
            assert!(
                !additional_costs.contains(&AdditionalCostPayment::Discard(axe)),
                "Lightning Axe must never offer discarding itself"
            );
        }
    }

    // Belt-and-suspenders engine guard: a bogus self-discard packet is ignored.
    let bogus = Action::CastSpell {
        object_id: axe,
        targets: TargetSelection {
            targets: vec![TargetChoice::Object(bears)],
            clause_lengths: vec![1],
        },
        modes: Vec::new(),
        mana_payment: ManaPaymentPlan::empty(),
        additional_costs: vec![AdditionalCostPayment::Discard(axe)],
        x_value: None,
        cast_modifier: CastModifier::None,
        cost_reductions: CostReductions::default(),
    };
    let (after, _) = step(s, bogus, &r);
    assert!(after.stack_is_empty(), "bogus self-discard cast must not reach stack");
    assert!(
        after.objects.objects_in_zone(Zone::Hand(0)).any(|o| o.id == axe),
        "Lightning Axe remains in hand"
    );
}

/// 3. Discarding a card with Madness (Fiery Temper) to Lightning Axe sends
///    it to exile with `madness_pending = true` and immediately opens its
///    Madness cast window.
#[test]
fn discarding_madness_card_opens_madness_cast() {
    let r = registry();
    let mut s = table(0);
    let axe = add(&mut s, &r, 0, AXE, Zone::Hand(0));
    let fiery = add(&mut s, &r, 0, FIERY, Zone::Hand(0));
    let bears = enter(&mut s, &r, 1, BEARS);
    float(&mut s, 0, ManaColor::Red, 2); // {R} for Axe + {R} for Fiery Temper madness

    let cast_axe = axe_casts(&s, &r, axe)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::CastSpell { additional_costs, .. }
                    if additional_costs == &vec![AdditionalCostPayment::Discard(fiery)]
            )
        })
        .expect("Lightning Axe discarding Fiery Temper must be legal");

    let (s, _) = step(s, cast_axe, &r);
    assert_eq!(s.stack.len(), 1, "Lightning Axe is on the stack");

    let exiled_fiery = s
        .objects
        .objects_in_zone(Zone::Exile)
        .find(|o| r.card_id_by_name(FIERY) == Some(o.card_id))
        .expect("Fiery Temper went to exile via Madness replacement");
    assert!(exiled_fiery.madness_pending, "madness_pending must be set");
    assert!(
        s.objects.objects_in_zone(Zone::Graveyard(0)).next().is_none(),
        "Fiery Temper did not go to graveyard"
    );

    // Madness cast of Fiery Temper targeting opponent (player 1) is now legal.
    let madness_cast = legal_actions(&s, &r)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::CastSpell { object_id, cast_modifier: CastModifier::Madness, targets, .. }
                    if *object_id == exiled_fiery.id
                        && matches!(
                            targets.targets.as_slice(),
                            [TargetChoice::Player(1)]
                                | [TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Player(1))]
                        )
            )
        })
        .expect("Madness cast of Fiery Temper must be legal immediately");

    let (s, _) = step(s, madness_cast, &r);
    assert_eq!(s.stack.len(), 2, "Fiery Temper stacked on top of Lightning Axe");
    let s = pass_until_stack_empty(s, &r);
    assert_eq!(s.player(1).life, 17, "Fiery Temper dealt 3 to opponent");
    assert!(
        s.objects.objects_in_zone(Zone::Battlefield).all(|o| o.id != bears),
        "Lightning Axe killed Grizzly Bears"
    );
}

/// 4 & 5. Paying the `{5}` branch is NOT marked `kicked`, and Lightning Axe's
///        mana value remains 1 (not 6) both off and on the stack, so Spell
///        Queller (MV <= 4) can still exile it.
#[test]
fn pay_five_branch_is_not_kicked_and_mana_value_remains_one() {
    let r = registry();
    let mut s = table(0);
    let axe = add(&mut s, &r, 0, AXE, Zone::Hand(0));
    let _bears = enter(&mut s, &r, 1, BEARS);
    let queller = add(&mut s, &r, 1, QUELLER, Zone::Hand(1));
    float(&mut s, 0, ManaColor::Red, 6);
    float(&mut s, 1, ManaColor::White, 1);
    float(&mut s, 1, ManaColor::Blue, 1);
    float(&mut s, 1, ManaColor::Colorless, 1);

    // MV in hand is 1.
    assert_eq!(
        s.objects.get(axe).unwrap().characteristics.mana_cost.as_ref().unwrap().mana_value(),
        1
    );

    let pay5 = axe_casts(&s, &r, axe).into_iter().next().expect("pay-{5} cast legal");
    let (s, _) = step(s, pay5, &r);

    assert_eq!(s.stack.len(), 1);
    let axe_stack_id = {
        let entry = &s.stack[0];
        assert!(!entry.kicked, "pay-{{5}} mandatory branch must NOT set entry.kicked");
        assert_eq!(entry.mana_spent, 6, "6 mana spent");
        let stack_obj = s.objects.get(entry.id).expect("spell object on stack");
        assert_eq!(
            stack_obj.characteristics.mana_cost.as_ref().unwrap().mana_value(),
            1,
            "mana value on the stack remains 1 (CR 202.3)"
        );
        entry.id
    };

    // Pass priority to player 1; Spell Queller flashes in and legally targets
    // Lightning Axe (proving MV <= 4 holds even on the {5}{R} branch).
    let (s, _) = step(s, Action::PassPriority, &r);
    let cast_queller = legal_actions(&s, &r)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == queller))
        .expect("player 1 can flash in Spell Queller");
    let (s, _) = step(s, cast_queller, &r);
    let (s, _) = step(s, Action::PassPriority, &r); // p1 passes
    let (s, _) = step(s, Action::PassPriority, &r); // p0 passes -> Queller resolves & ETB triggers

    let pick_axe = legal_actions(&s, &r)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::ChooseTargets { selection },
                    ..
                } if selection.targets == vec![TargetChoice::Object(axe_stack_id)]
            )
        })
        .expect("Spell Queller ETB must be able to target Lightning Axe (MV 1 <= 4)");
    let (s, _) = step(s, pick_axe, &r);
    let s = pass_until_stack_empty(s, &r);
    assert!(
        s.objects.objects_in_zone(Zone::Exile).any(|o| r.card_id_by_name(AXE) == Some(o.card_id)),
        "Spell Queller exiled Lightning Axe"
    );
}

/// Drive a game to the exact moment Spell Queller has just died and its
/// leaves-the-battlefield trigger is asking player 0 `CastWithoutPaying`
/// for the exiled Lightning Axe.
fn setup_spell_queller_ltb_with_axe(
    r: &CardRegistry,
    extra_hand_cards: &[&str],
    untapped_mountains: usize,
) -> (GameState, ObjectId) {
    let mut s = table(0);
    let axe = add(&mut s, r, 0, AXE, Zone::Hand(0));
    let bolt = add(&mut s, r, 0, BOLT, Zone::Hand(0));
    let bears = enter(&mut s, r, 1, BEARS);
    let queller_hand = add(&mut s, r, 1, QUELLER, Zone::Hand(1));
    for _ in 0..untapped_mountains {
        enter(&mut s, r, 0, MOUNTAIN);
    }
    float(&mut s, 0, ManaColor::Red, 7); // {5}{R} for Axe + {R} for Bolt later
    float(&mut s, 1, ManaColor::White, 1);
    float(&mut s, 1, ManaColor::Blue, 1);
    float(&mut s, 1, ManaColor::Colorless, 1);

    // P0 casts Lightning Axe via {5}{R} (keeps Bolt in hand).
    let pay5 = axe_casts(&s, r, axe)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { additional_costs, .. } if additional_costs.is_empty()))
        .expect("pay-{5} cast legal");
    let (s, _) = step(s, pay5, r);
    let axe_on_stack = s.stack[0].id;

    // P0 passes -> P1 flashes Spell Queller -> resolves -> exiles Lightning Axe.
    let (s, _) = step(s, Action::PassPriority, r);
    let cast_q = legal_actions(&s, r)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == queller_hand))
        .expect("Spell Queller castable");
    let (s, _) = step(s, cast_q, r);
    let (s, _) = step(s, Action::PassPriority, r);
    let (s, _) = step(s, Action::PassPriority, r);
    let target_axe = legal_actions(&s, r)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::ChooseTargets { selection },
                    ..
                } if selection.targets == vec![TargetChoice::Object(axe_on_stack)]
            )
        })
        .expect("Queller targets Axe");
    let (s, _) = step(s, target_axe, r);
    let mut s = pass_until_stack_empty(s, r);

    // Add any extra hand cards P0 should hold when Queller dies.
    for &name in extra_hand_cards {
        add(&mut s, r, 0, name, Zone::Hand(0));
    }

    // P0 bolts Spell Queller (2/3 -> dies to 3 damage). Bolt leaves P0's hand
    // and consumes the remaining {R}, leaving 0 floating mana.
    let queller_bf = s
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| r.card_id_by_name(QUELLER) == Some(o.card_id))
        .expect("Spell Queller on battlefield")
        .id;
    let bolt_q = legal_actions(&s, r)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::CastSpell { object_id, targets, .. }
                    if *object_id == bolt
                        && matches!(
                            targets.targets.as_slice(),
                            [TargetChoice::Object(id)]
                                | [TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id))]
                                if *id == queller_bf
                        )
            )
        })
        .expect("Bolt targeting Spell Queller");
    let (mut s, _) = step(s, bolt_q, r);
    for _ in 0..16 {
        if s.pending_choice.is_some() || s.stack_is_empty() {
            break;
        }
        let pass = legal_actions(&s, r)
            .into_iter()
            .find(|a| matches!(a, Action::PassPriority))
            .expect("PassPriority while resolving Bolt and Queller LTB");
        s = step(s, pass, r).0;
    }
    assert_eq!(s.player(0).mana_pool.total(), 0, "pool starts empty on LTB");
    (s, bears)
}

/// 6. Cast from Spell Queller's exile (`WithoutPayingManaCost`):
///    (a) With empty hand and no mana sources, Spell Queller offers no free
///        cast (Lightning Axe remains in exile, `casts_without_paying` empty).
///    (b) With 1 card in hand and 0 mana, the free discard branch (`{0}` +
///        discard) is offered and resolves.
///    (c) With empty hand and 5 untapped Mountains, Spell Queller posts the
///        offer and the mana window opens (`free_cast_can_owe_mana`), tapping
///        5 Mountains unlocks the `{5}` free cast, and resolving it kills
///        Grizzly Bears with `!kicked`.
#[test]
fn spell_queller_free_cast_still_enforces_mandatory_additional_cost() {
    let r = registry();

    // (a) Empty hand, no untapped lands -> no unpaid free cast offered at all.
    let (s_a, _) = setup_spell_queller_ltb_with_axe(&r, &[], 0);
    assert!(
        s_a.pending_choice.is_none(),
        "empty hand + 0 mana + 0 lands must not offer an unpaid cast: {:?}",
        s_a.pending_choice
    );
    let exiled_axe = s_a
        .objects
        .objects_in_zone(Zone::Exile)
        .find(|o| r.card_id_by_name(AXE) == Some(o.card_id))
        .expect("Lightning Axe remains in exile")
        .id;
    assert!(
        arcana_core::legal_actions::casts_without_paying(&s_a, &r, 0, exiled_axe).is_empty(),
        "casts_without_paying must be empty with empty hand and 0 mana"
    );

    // (b) 1 card in hand, 0 mana -> free cast via discard ({0} mana) works.
    let (s_b, bears_b) = setup_spell_queller_ltb_with_axe(&r, &[MOUNTAIN], 0);
    assert!(matches!(
        s_b.pending_choice.as_ref().map(|pc| &pc.kind),
        Some(ChoiceKind::CastWithoutPaying { .. })
    ));
    let mtn_in_hand = s_b
        .objects
        .objects_in_zone(Zone::Hand(0))
        .next()
        .expect("Mountain in hand")
        .id;
    let free_discard = legal_actions(&s_b, &r)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::CastWithoutPaying { cast: Some(inner) },
                    ..
                } if matches!(
                    inner.as_ref(),
                    Action::CastSpell { additional_costs, mana_payment, .. }
                        if additional_costs == &vec![AdditionalCostPayment::Discard(mtn_in_hand)]
                            && mana_payment.assignments.is_empty()
                )
            )
        })
        .expect("free cast via discard ({0} mana) must be offered");
    let (s_b, _) = step(s_b, free_discard, &r);
    assert_eq!(s_b.stack.len(), 1, "Lightning Axe on stack");
    assert!(s_b.objects.objects_in_zone(Zone::Hand(0)).next().is_none(), "Mountain discarded");
    let s_b = pass_until_stack_empty(s_b, &r);
    assert!(
        s_b.objects.objects_in_zone(Zone::Battlefield).all(|o| o.id != bears_b),
        "free-cast Lightning Axe killed Grizzly Bears"
    );

    // (c) Empty hand, 5 untapped Mountains -> offer posts and mana window opens;
    //     tapping 5 Mountains unlocks the {5} branch of the free cast.
    let (mut s_c, bears_c) = setup_spell_queller_ltb_with_axe(&r, &[], 5);
    assert!(
        matches!(
            s_c.pending_choice.as_ref().map(|pc| &pc.kind),
            Some(ChoiceKind::CastWithoutPaying { .. })
        ),
        "expected CastWithoutPaying with 5 untapped Mountains, got {:?}",
        s_c.pending_choice
    );
    assert!(
        legal_actions(&s_c, &r).iter().any(|a| is_mana_activation(&s_c, a, &r)),
        "free_cast_can_owe_mana must open the mana-tapping window for Lightning Axe's {{5}}"
    );
    for _ in 0..5 {
        let tap = legal_actions(&s_c, &r)
            .into_iter()
            .find(|a| is_mana_activation(&s_c, a, &r))
            .expect("untapped Mountain mana ability");
        s_c = step(s_c, tap, &r).0;
    }
    assert_eq!(s_c.player(0).mana_pool.total(), 5);

    let free_pay5 = legal_actions(&s_c, &r)
        .into_iter()
        .find(|a| {
            matches!(
                a,
                Action::SubmitResolutionChoice {
                    response: ChoiceResponse::CastWithoutPaying { cast: Some(inner) },
                    ..
                } if matches!(
                    inner.as_ref(),
                    Action::CastSpell { additional_costs, mana_payment, .. }
                        if additional_costs.is_empty() && mana_payment.assignments.len() == 5
                )
            )
        })
        .expect("free cast paying {{5}} must be legal after tapping 5 Mountains");
    let (s_c, _) = step(s_c, free_pay5, &r);
    assert_eq!(s_c.player(0).mana_pool.total(), 0, "all 5 mana spent");
    assert_eq!(s_c.stack.len(), 1);
    assert!(!s_c.stack[0].kicked, "free-cast pay-{{5}} is not kicked");
    let s_c = pass_until_stack_empty(s_c, &r);
    assert!(
        s_c.objects.objects_in_zone(Zone::Battlefield).all(|o| o.id != bears_c),
        "free-cast pay-{{5}} Lightning Axe killed Grizzly Bears"
    );
}

/// 7. CR 601.2f cost modifiers apply to the combined (base + additional
///    mana) cost: a `{1}` reduction lowers `{5}{R}` to `{4}{R}` while
///    leaving `{R}` at `{R}`; a `{1}` tax raises them to `{6}{R}` and
///    `{1}{R}` + discard.
#[test]
fn cost_modifiers_apply_after_additional_mana_cost() {
    let r = registry();

    // Cost reduction of {1} on instants.
    let mut s = table(0);
    let axe = add(&mut s, &r, 0, AXE, Zone::Hand(0));
    let bears = enter(&mut s, &r, 1, BEARS);
    let instant_filter = ObjectFilter {
        types: Some(TypeLine::INSTANT.into()),
        ..Default::default()
    };
    s.add_continuous_effect(ContinuousEffect::spell_cost_modifier(
        bears,
        instant_filter.clone(),
        ControllerConstraint::Any,
        -1,
        Duration::WhileSourceOnBattlefield,
    ));
    float(&mut s, 0, ManaColor::Red, 5); // {4}{R} suffices!
    let casts = axe_casts(&s, &r, axe);
    assert_eq!(casts.len(), 1, "{{4}}{{R}} pays Lightning Axe under -1 reducer");
    assert!(matches!(
        &casts[0],
        Action::CastSpell { mana_payment, additional_costs, .. }
            if additional_costs.is_empty() && mana_payment.assignments.len() == 5
    ));

    // Cost increase of {1} (Thalia-style).
    let mut s_tax = table(0);
    let axe_t = add(&mut s_tax, &r, 0, AXE, Zone::Hand(0));
    let mtn_t = add(&mut s_tax, &r, 0, MOUNTAIN, Zone::Hand(0));
    let src_t = enter(&mut s_tax, &r, 1, BEARS);
    s_tax.add_continuous_effect(ContinuousEffect::spell_cost_modifier(
        src_t,
        instant_filter,
        ControllerConstraint::Any,
        1,
        Duration::WhileSourceOnBattlefield,
    ));
    float(&mut s_tax, 0, ManaColor::Red, 1);
    assert!(
        axe_casts(&s_tax, &r, axe_t).is_empty(),
        "{{R}} + discard is insufficient under +1 tax (needs {{1}}{{R}})"
    );
    float(&mut s_tax, 0, ManaColor::Red, 1);
    let taxed_casts = axe_casts(&s_tax, &r, axe_t);
    assert_eq!(taxed_casts.len(), 1);
    assert!(matches!(
        &taxed_casts[0],
        Action::CastSpell { mana_payment, additional_costs, .. }
            if additional_costs == &vec![AdditionalCostPayment::Discard(mtn_t)]
                && mana_payment.assignments.len() == 2
    ));
}

fn draw_one(_: &GameState, entry: &StackEntry, _: &CardRegistry) -> Vec<Effect> {
    vec![Effect::DrawCards { player: entry.controller, count: 1 }]
}

/// 8. General [`SpellAdditionalCost`] shapes beyond Lightning Axe:
///    - plain `Discard` enforced on both hand cast and Flashback
///    - `Sacrifice` restricts to caster-controlled matching permanents
///    - `PayLife` gates on `life >= amount` (CR 119.4)
///    - `ExileFromGraveyard` excludes the spell card itself on Flashback
///    - conjunctive clauses enforce object disjointness
///    - multi-face cards enforce main-face additional costs on main face only
#[test]
fn general_mandatory_additional_costs_and_edge_cases() {
    let mut r = registry();

    // (a) Plain discard + Flashback.
    let disc_fb_name = r.interner_mut().intern("Test Thrill");
    r.register(
        CardDefinition::new(
            disc_fb_name,
            Characteristics {
                name: disc_fb_name,
                mana_cost: Some(ManaCost::parse("{R}").unwrap()),
                colors: ColorSet::red(),
                types: TypeLine::INSTANT.into(),
                keywords: vec![KeywordAbility::Flashback(ManaCost::parse("{R}").unwrap())],
                ..Default::default()
            },
        )
        .with_additional_cost(SpellAdditionalCost::discard(1))
        .with_spell_ability(SpellAbilityDef {
            text: "Discard a card; draw a card.".into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: draw_one,
        }),
    );

    // (b) Sacrifice a creature.
    let sac_name = r.interner_mut().intern("Test Village Rites");
    r.register(
        CardDefinition::new(
            sac_name,
            Characteristics {
                name: sac_name,
                mana_cost: Some(ManaCost::parse("{B}").unwrap()),
                colors: ColorSet::black(),
                types: TypeLine::INSTANT.into(),
                ..Default::default()
            },
        )
        .with_additional_cost(SpellAdditionalCost::sacrifice(ObjectFilter::creature(), 1))
        .with_spell_ability(SpellAbilityDef {
            text: "Sacrifice a creature; draw a card.".into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: draw_one,
        }),
    );

    // (c) Pay 5 life.
    let life_name = r.interner_mut().intern("Test Life Cost");
    r.register(
        CardDefinition::new(
            life_name,
            Characteristics {
                name: life_name,
                mana_cost: Some(ManaCost::parse("{B}").unwrap()),
                colors: ColorSet::black(),
                types: TypeLine::SORCERY.into(),
                ..Default::default()
            },
        )
        .with_additional_cost(SpellAdditionalCost::pay_life(5))
        .with_spell_ability(SpellAbilityDef {
            text: "Pay 5 life; draw a card.".into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: draw_one,
        }),
    );

    // (d) Exile a card from graveyard + Flashback (cannot exile self).
    let exile_fb_name = r.interner_mut().intern("Test Yard Exile");
    r.register(
        CardDefinition::new(
            exile_fb_name,
            Characteristics {
                name: exile_fb_name,
                mana_cost: Some(ManaCost::parse("{B}").unwrap()),
                colors: ColorSet::black(),
                types: TypeLine::SORCERY.into(),
                keywords: vec![KeywordAbility::Flashback(ManaCost::parse("{B}").unwrap())],
                ..Default::default()
            },
        )
        .with_additional_cost(SpellAdditionalCost::exile_from_graveyard(
            ObjectFilter::default(),
            1,
        ))
        .with_spell_ability(SpellAbilityDef {
            text: "Exile a card from your graveyard; draw a card.".into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: draw_one,
        }),
    );

    // (e) Conjunctive: sacrifice a creature AND sacrifice an artifact.
    let conj_name = r.interner_mut().intern("Test Conjunctive Sac");
    r.register(
        CardDefinition::new(
            conj_name,
            Characteristics {
                name: conj_name,
                mana_cost: Some(ManaCost::parse("{1}").unwrap()),
                colors: ColorSet::new(),
                types: TypeLine::SORCERY.into(),
                ..Default::default()
            },
        )
        .with_additional_cost(SpellAdditionalCost::sacrifice(ObjectFilter::creature(), 1))
        .with_additional_cost(SpellAdditionalCost::sacrifice(
            ObjectFilter { types: Some(TypeLine::ARTIFACT.into()), ..Default::default() },
            1,
        ))
        .with_spell_ability(SpellAbilityDef {
            text: "Sacrifice a creature and an artifact; draw a card.".into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: draw_one,
        }),
    );

    let art_creat_name = r.interner_mut().intern("Test Artifact Creature");
    r.register(CardDefinition::new(
        art_creat_name,
        Characteristics {
            name: art_creat_name,
            mana_cost: Some(ManaCost::parse("{1}").unwrap()),
            colors: ColorSet::new(),
            types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            ..Default::default()
        },
    ));

    // (f) Split card: main (left) face has mandatory discard; right face does NOT.
    let left_name = r.interner_mut().intern("Test Left");
    let right_name = r.interner_mut().intern("Test Right");
    r.register(
        CardDefinition::new(
            left_name,
            Characteristics {
                name: left_name,
                mana_cost: Some(ManaCost::parse("{R}").unwrap()),
                colors: ColorSet::red(),
                types: TypeLine::INSTANT.into(),
                ..Default::default()
            },
        )
        .with_additional_cost(SpellAdditionalCost::discard(1))
        .with_spell_ability(SpellAbilityDef {
            text: "Discard a card; draw a card.".into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: draw_one,
        })
        .with_split_right(CardFace {
            name: right_name,
            characteristics: Characteristics {
                name: right_name,
                mana_cost: Some(ManaCost::parse("{U}").unwrap()),
                colors: ColorSet::blue(),
                types: TypeLine::INSTANT.into(),
                ..Default::default()
            },
            spell_ability: Some(SpellAbilityDef {
                text: "Draw a card.".into(),
                target_requirements: Vec::new(),
                modal: None,
                effect: draw_one,
            }),
        }),
    );

    // Test (a): Flashback enforces mandatory discard.
    let mut s = table(0);
    let fb = add(&mut s, &r, 0, "Test Thrill", Zone::Graveyard(0));
    float(&mut s, 0, ManaColor::Red, 1);
    assert!(axe_casts(&s, &r, fb).is_empty(), "flashback blocked with empty hand");
    let mtn = add(&mut s, &r, 0, MOUNTAIN, Zone::Hand(0));
    let fb_casts = axe_casts(&s, &r, fb);
    assert_eq!(fb_casts.len(), 1);
    assert!(matches!(
        &fb_casts[0],
        Action::CastSpell {
            cast_modifier: CastModifier::Flashback,
            additional_costs,
            ..
        } if additional_costs == &vec![AdditionalCostPayment::Discard(mtn)]
    ));

    // Test (b): Sacrifice only offers own creature, never opponent's.
    let mut s = table(0);
    let sac = add(&mut s, &r, 0, "Test Village Rites", Zone::Hand(0));
    let _opp_bears = enter(&mut s, &r, 1, BEARS);
    float(&mut s, 0, ManaColor::Black, 1);
    assert!(axe_casts(&s, &r, sac).is_empty(), "cannot sacrifice opponent's creature");
    let own_bears = enter(&mut s, &r, 0, BEARS);
    let sac_casts = axe_casts(&s, &r, sac);
    assert_eq!(sac_casts.len(), 1);
    assert!(matches!(
        &sac_casts[0],
        Action::CastSpell { additional_costs, .. }
            if additional_costs == &vec![AdditionalCostPayment::Sacrifice(own_bears)]
    ));
    let (s, _) = step(s, sac_casts[0].clone(), &r);
    assert!(
        s.objects.objects_in_zone(Zone::Battlefield).all(|o| o.id != own_bears),
        "own creature sacrificed as cost"
    );

    // Test (c): PayLife gates at life >= 5.
    let mut s = table(0);
    let life_spell = add(&mut s, &r, 0, "Test Life Cost", Zone::Hand(0));
    float(&mut s, 0, ManaColor::Black, 1);
    s.player_mut(0).life = 4;
    assert!(axe_casts(&s, &r, life_spell).is_empty(), "cannot pay 5 life at 4 life");
    s.player_mut(0).life = 5;
    let life_casts = axe_casts(&s, &r, life_spell);
    assert_eq!(life_casts.len(), 1);
    let (s, _) = step(s, life_casts[0].clone(), &r);
    assert_eq!(s.player(0).life, 0, "5 life paid");

    // Test (d): ExileFromGraveyard cannot exile the spell card itself on Flashback.
    let mut s = table(0);
    let exf = add(&mut s, &r, 0, "Test Yard Exile", Zone::Graveyard(0));
    float(&mut s, 0, ManaColor::Black, 1);
    assert!(axe_casts(&s, &r, exf).is_empty(), "cannot exile self from yard on flashback");
    let fodder = add(&mut s, &r, 0, MOUNTAIN, Zone::Graveyard(0));
    let exf_casts = axe_casts(&s, &r, exf);
    assert_eq!(exf_casts.len(), 1);
    assert!(matches!(
        &exf_casts[0],
        Action::CastSpell { additional_costs, .. }
            if additional_costs == &vec![AdditionalCostPayment::ExileFromGraveyard(vec![fodder])]
    ));

    // Test (e): Conjunctive sacrifice enforces object disjointness.
    let mut s = table(0);
    let conj = add(&mut s, &r, 0, "Test Conjunctive Sac", Zone::Hand(0));
    let _art_creat = enter(&mut s, &r, 0, "Test Artifact Creature");
    float(&mut s, 0, ManaColor::Colorless, 1);
    assert!(
        axe_casts(&s, &r, conj).is_empty(),
        "one artifact creature cannot satisfy both sacrifice-a-creature and sacrifice-an-artifact"
    );
    let _bears = enter(&mut s, &r, 0, BEARS);
    assert_eq!(
        axe_casts(&s, &r, conj).len(),
        1,
        "artifact creature + Grizzly Bears satisfies both clauses disjointly"
    );

    // Test (f): Split card right face does NOT inherit left face's mandatory discard.
    let mut s = table(0);
    let split = add(&mut s, &r, 0, "Test Left", Zone::Hand(0));
    float(&mut s, 0, ManaColor::Red, 1);
    float(&mut s, 0, ManaColor::Blue, 1);
    let split_casts = axe_casts(&s, &r, split);
    assert_eq!(split_casts.len(), 1, "only right face castable with empty rest-of-hand");
    assert!(matches!(
        &split_casts[0],
        Action::CastSpell { cast_modifier: CastModifier::SplitRight, additional_costs, .. }
            if additional_costs.is_empty()
    ));
}

/// 9. Dual-land fallback in `can_cast_without_paying` checks total mana:
///    - Lightning Axe under Spell Queller with empty hand + Plateau + Mountain
///      (2 mana < 5) is NOT offered.
///    - With Plateau + 4 Mountains (5 mana), it IS offered and castable.
///    - A colored mandatory additional cost `{W}` with 1 untapped Plateau
///      (default `{R}`, second ability `{W}`) IS offered; `{1}{W}` with 1
///      Plateau is NOT offered.
#[test]
fn spell_queller_dual_land_checks_total_mana() {
    let mut r = registry();

    // Lightning Axe under Spell Queller with 2 lands (Plateau + Mountain) -> NOT offered.
    let (mut s_short, _) = setup_spell_queller_ltb_with_axe(&r, &[], 0);
    let exiled_axe = s_short
        .objects
        .objects_in_zone(Zone::Exile)
        .find(|o| r.card_id_by_name(AXE) == Some(o.card_id))
        .expect("Axe in exile")
        .id;
    enter(&mut s_short, &r, 0, PLATEAU);
    enter(&mut s_short, &r, 0, MOUNTAIN);
    assert!(
        !arcana_core::legal_actions::can_cast_without_paying(&s_short, &r, 0, exiled_axe),
        "2 lands (including a dual) cannot cover Lightning Axe's {{5}}"
    );

    // End-to-end through Spell Queller LTB with Plateau + Mountain: no prompt posted.
    let mut s_quell = table(0);
    let axe = add(&mut s_quell, &r, 0, AXE, Zone::Hand(0));
    let bolt = add(&mut s_quell, &r, 0, BOLT, Zone::Hand(0));
    let _bears = enter(&mut s_quell, &r, 1, BEARS);
    let queller_hand = add(&mut s_quell, &r, 1, QUELLER, Zone::Hand(1));
    enter(&mut s_quell, &r, 0, PLATEAU);
    enter(&mut s_quell, &r, 0, MOUNTAIN);
    float(&mut s_quell, 0, ManaColor::Red, 7);
    float(&mut s_quell, 1, ManaColor::White, 1);
    float(&mut s_quell, 1, ManaColor::Blue, 1);
    float(&mut s_quell, 1, ManaColor::Colorless, 1);
    let pay5 = axe_casts(&s_quell, &r, axe)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { additional_costs, .. } if additional_costs.is_empty()))
        .unwrap();
    let (s_quell, _) = step(s_quell, pay5, &r);
    let axe_on_stack = s_quell.stack[0].id;
    let (s_quell, _) = step(s_quell, Action::PassPriority, &r);
    let cast_q = legal_actions(&s_quell, &r)
        .into_iter()
        .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == queller_hand))
        .unwrap();
    let (s_quell, _) = step(s_quell, cast_q, &r);
    let (s_quell, _) = step(s_quell, Action::PassPriority, &r);
    let (s_quell, _) = step(s_quell, Action::PassPriority, &r);
    let target_axe = legal_actions(&s_quell, &r)
        .into_iter()
        .find(|a| matches!(
            a,
            Action::SubmitResolutionChoice {
                response: ChoiceResponse::ChooseTargets { selection },
                ..
            } if selection.targets == vec![TargetChoice::Object(axe_on_stack)]
        ))
        .unwrap();
    let (s_quell, _) = step(s_quell, target_axe, &r);
    let s_quell = pass_until_stack_empty(s_quell, &r);
    let queller_bf = s_quell
        .objects
        .objects_in_zone(Zone::Battlefield)
        .find(|o| r.card_id_by_name(QUELLER) == Some(o.card_id))
        .unwrap()
        .id;
    let bolt_q = legal_actions(&s_quell, &r)
        .into_iter()
        .find(|a| matches!(
            a,
            Action::CastSpell { object_id, targets, .. }
                if *object_id == bolt
                    && matches!(
                        targets.targets.as_slice(),
                        [TargetChoice::Object(id)]
                            | [TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id))]
                            if *id == queller_bf
                    )
        ))
        .unwrap();
    let (mut s_quell, _) = step(s_quell, bolt_q, &r);
    for _ in 0..16 {
        if s_quell.pending_choice.is_some() || s_quell.stack_is_empty() {
            break;
        }
        let pass = legal_actions(&s_quell, &r)
            .into_iter()
            .find(|a| matches!(a, Action::PassPriority))
            .unwrap();
        s_quell = step(s_quell, pass, &r).0;
    }
    assert!(
        s_quell.pending_choice.is_none(),
        "Spell Queller must NOT offer Lightning Axe with only Plateau + Mountain: {:?}",
        s_quell.pending_choice
    );

    // Adding 3 more Mountains (Plateau + 4 Mountains = 5 mana) makes it castable.
    for _ in 0..3 {
        enter(&mut s_short, &r, 0, MOUNTAIN);
    }
    assert!(
        arcana_core::legal_actions::can_cast_without_paying(&s_short, &r, 0, exiled_axe),
        "5 lands (Plateau + 4 Mountains) covers Lightning Axe's {{5}}"
    );

    // Colored mandatory additional cost `{W}` vs `{1}{W}` with 1 untapped Plateau
    // (whose default mana ability is `{R}` and second ability is `{W}`).
    let white_1 = r.interner_mut().intern("Test White Additional 1");
    r.register(
        CardDefinition::new(
            white_1,
            Characteristics {
                name: white_1,
                mana_cost: Some(ManaCost::parse("{R}").unwrap()),
                colors: ColorSet::red(),
                types: TypeLine::INSTANT.into(),
                ..Default::default()
            },
        )
        .with_additional_cost(SpellAdditionalCost::pay_mana(ManaCost::parse("{W}").unwrap()))
        .with_spell_ability(SpellAbilityDef {
            text: "Pay {W}; draw a card.".into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: draw_one,
        }),
    );
    let white_2 = r.interner_mut().intern("Test White Additional 2");
    r.register(
        CardDefinition::new(
            white_2,
            Characteristics {
                name: white_2,
                mana_cost: Some(ManaCost::parse("{R}").unwrap()),
                colors: ColorSet::red(),
                types: TypeLine::INSTANT.into(),
                ..Default::default()
            },
        )
        .with_additional_cost(SpellAdditionalCost::pay_mana(ManaCost::parse("{1}{W}").unwrap()))
        .with_spell_ability(SpellAbilityDef {
            text: "Pay {1}{W}; draw a card.".into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: draw_one,
        }),
    );
    let mut s_dual = table(0);
    enter(&mut s_dual, &r, 0, PLATEAU);
    let w1_ex = add(&mut s_dual, &r, 0, "Test White Additional 1", Zone::Exile);
    let w2_ex = add(&mut s_dual, &r, 0, "Test White Additional 2", Zone::Exile);
    assert!(
        arcana_core::legal_actions::can_cast_without_paying(&s_dual, &r, 0, w1_ex),
        "1 Plateau can tap for {{W}} via its second mana ability"
    );
    assert!(
        !arcana_core::legal_actions::can_cast_without_paying(&s_dual, &r, 0, w2_ex),
        "1 Plateau cannot cover {{1}}{{W}} (total mana 1 < 2)"
    );
}

/// 10. Equivalence grouping and bounded lazy enumeration:
///     - 4 identical Mountains in hand produce 1 discard option for Lightning Axe.
///     - 24 identical Treasures + 1 newer creature under "sacrifice two" produce
///       only 2 options, keeping the creature reachable.
///     - Tapped vs. untapped copies of a creature stay distinct.
///     - Two identical artifact creatures satisfy conjunctive "sacrifice a
///       creature" + "sacrifice an artifact" cleanly via disjoint IDs.
///     - "Exile 5 cards" from a 40-card graveyard of distinct cards stays bounded
///       at <= 256 without materializing C(40, 5).
#[test]
fn equivalence_dedup_and_bounded_enumeration() {
    let mut r = registry();

    // (a) 4 identical Mountains in hand -> 1 discard option + 1 pay-{5} option.
    let mut s = table(0);
    let axe = add(&mut s, &r, 0, AXE, Zone::Hand(0));
    for _ in 0..4 {
        add(&mut s, &r, 0, MOUNTAIN, Zone::Hand(0));
    }
    let _bears = enter(&mut s, &r, 1, BEARS);
    float(&mut s, 0, ManaColor::Red, 6);
    let casts = axe_casts(&s, &r, axe);
    assert_eq!(casts.len(), 2, "4 Mountains collapse to 1 discard option + 1 pay-{{5}} option");

    // (b) 24 identical Treasures + 1 newer Grizzly Bears under "sacrifice two permanents".
    let sac2_name = r.interner_mut().intern("Test Sac Two");
    r.register(
        CardDefinition::new(
            sac2_name,
            Characteristics {
                name: sac2_name,
                mana_cost: Some(ManaCost::parse("{B}").unwrap()),
                colors: ColorSet::black(),
                types: TypeLine::SORCERY.into(),
                ..Default::default()
            },
        )
        .with_additional_cost(SpellAdditionalCost::sacrifice(ObjectFilter::permanent(), 2))
        .with_spell_ability(SpellAbilityDef {
            text: "Sacrifice two permanents; draw a card.".into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: draw_one,
        }),
    );
    let mut s = table(0);
    let sac2 = add(&mut s, &r, 0, "Test Sac Two", Zone::Hand(0));
    for _ in 0..24 {
        Effect::CreateCommodityToken {
            controller: 0,
            kind: arcana_core::effects::CommodityToken::Treasure,
            count: 1,
        }
        .execute(&mut s);
    }
    let bears = enter(&mut s, &r, 0, BEARS);
    float(&mut s, 0, ManaColor::Black, 1);
    let sac2_casts = axe_casts(&s, &r, sac2);
    assert_eq!(
        sac2_casts.len(),
        2,
        "24 identical Treasures + 1 Bears collapse to 2 choices (Treasure+Bears and Treasure+Treasure)"
    );
    assert!(
        sac2_casts.iter().any(|a| matches!(
            a,
            Action::CastSpell { additional_costs, .. }
                if additional_costs.contains(&AdditionalCostPayment::Sacrifice(bears))
        )),
        "newer Grizzly Bears must remain selectable alongside 24 Treasures"
    );

    // (c) Tapped vs. untapped Grizzly Bears stay distinct for "sacrifice a creature".
    let sac1_name = r.interner_mut().intern("Test Sac One");
    r.register(
        CardDefinition::new(
            sac1_name,
            Characteristics {
                name: sac1_name,
                mana_cost: Some(ManaCost::parse("{B}").unwrap()),
                colors: ColorSet::black(),
                types: TypeLine::SORCERY.into(),
                ..Default::default()
            },
        )
        .with_additional_cost(SpellAdditionalCost::sacrifice(ObjectFilter::creature(), 1))
        .with_spell_ability(SpellAbilityDef {
            text: "Sacrifice a creature; draw a card.".into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: draw_one,
        }),
    );
    let mut s = table(0);
    let sac1 = add(&mut s, &r, 0, "Test Sac One", Zone::Hand(0));
    let b1 = enter(&mut s, &r, 0, BEARS);
    let b2 = enter(&mut s, &r, 0, BEARS);
    float(&mut s, 0, ManaColor::Black, 1);
    assert_eq!(axe_casts(&s, &r, sac1).len(), 1, "two identical untapped Bears collapse to 1");
    s.objects.tap(b2);
    let tap_casts = axe_casts(&s, &r, sac1);
    assert_eq!(tap_casts.len(), 2, "tapped vs untapped Bears stay distinct");
    assert!(tap_casts.iter().any(|a| matches!(a, Action::CastSpell { additional_costs, .. }
        if additional_costs == &vec![AdditionalCostPayment::Sacrifice(b1)])));
    assert!(tap_casts.iter().any(|a| matches!(a, Action::CastSpell { additional_costs, .. }
        if additional_costs == &vec![AdditionalCostPayment::Sacrifice(b2)])));

    // (d) Conjunctive "sacrifice a creature" + "sacrifice an artifact" with TWO
    //     identical artifact creatures succeeds using two distinct IDs.
    let conj_name = r.interner_mut().intern("Test Conjunctive Two Copies");
    r.register(
        CardDefinition::new(
            conj_name,
            Characteristics {
                name: conj_name,
                mana_cost: Some(ManaCost::parse("{1}").unwrap()),
                colors: ColorSet::new(),
                types: TypeLine::SORCERY.into(),
                ..Default::default()
            },
        )
        .with_additional_cost(SpellAdditionalCost::sacrifice(ObjectFilter::creature(), 1))
        .with_additional_cost(SpellAdditionalCost::sacrifice(
            ObjectFilter { types: Some(TypeLine::ARTIFACT.into()), ..Default::default() },
            1,
        ))
        .with_spell_ability(SpellAbilityDef {
            text: "Sacrifice a creature and an artifact; draw a card.".into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: draw_one,
        }),
    );
    let ac_name = r.interner_mut().intern("Test AC Copy");
    r.register(CardDefinition::new(
        ac_name,
        Characteristics {
            name: ac_name,
            mana_cost: Some(ManaCost::parse("{1}").unwrap()),
            colors: ColorSet::new(),
            types: TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE),
            power: Some(PtValue::Fixed(1)),
            toughness: Some(PtValue::Fixed(1)),
            ..Default::default()
        },
    ));
    let mut s = table(0);
    let conj = add(&mut s, &r, 0, "Test Conjunctive Two Copies", Zone::Hand(0));
    let ac1 = enter(&mut s, &r, 0, "Test AC Copy");
    let ac2 = enter(&mut s, &r, 0, "Test AC Copy");
    float(&mut s, 0, ManaColor::Colorless, 1);
    let conj_casts = axe_casts(&s, &r, conj);
    assert_eq!(conj_casts.len(), 1);
    assert!(matches!(
        &conj_casts[0],
        Action::CastSpell { additional_costs, .. }
            if additional_costs == &vec![
                AdditionalCostPayment::Sacrifice(ac1),
                AdditionalCostPayment::Sacrifice(ac2),
            ]
    ));

    // (e) Exile 5 from a 40-card graveyard of distinct cards caps cleanly at 256.
    let ex5_name = r.interner_mut().intern("Test Exile Five");
    r.register(
        CardDefinition::new(
            ex5_name,
            Characteristics {
                name: ex5_name,
                mana_cost: Some(ManaCost::parse("{B}").unwrap()),
                colors: ColorSet::black(),
                types: TypeLine::SORCERY.into(),
                ..Default::default()
            },
        )
        .with_additional_cost(SpellAdditionalCost::exile_from_graveyard(
            ObjectFilter::default(),
            5,
        ))
        .with_spell_ability(SpellAbilityDef {
            text: "Exile five cards from your graveyard; draw a card.".into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: draw_one,
        }),
    );
    let mut s = table(0);
    let ex5 = add(&mut s, &r, 0, "Test Exile Five", Zone::Hand(0));
    for i in 0..40 {
        let cname = r.interner_mut().intern(&format!("Test Distinct Yard Card {i}"));
        let cid = r.register(CardDefinition::new(
            cname,
            Characteristics {
                name: cname,
                mana_cost: Some(ManaCost::parse("{1}").unwrap()),
                colors: ColorSet::new(),
                types: TypeLine::SORCERY.into(),
                ..Default::default()
            },
        ));
        let oid = s.allocate_object_id();
        s.objects.insert(GameObject::new(
            oid,
            0,
            Zone::Graveyard(0),
            cid,
            r.get(cid).unwrap().initial_characteristics().clone(),
        ));
    }
    float(&mut s, 0, ManaColor::Black, 1);
    let ex5_casts = axe_casts(&s, &r, ex5);
    assert_eq!(ex5_casts.len(), 256, "40 distinct cards choosing 5 caps lazily at 256");
}

/// 11. Delve + `ExileFromGraveyard` additional cost never reuse the same
///     graveyard card, and off-list self-consumption / overlap packets are
///     rejected BEFORE step 1a mutates any zone or tap state.
#[test]
fn delve_exile_disjoint_and_pre_mutation_guards() {
    let mut r = registry();
    let delve_ex_name = r.interner_mut().intern("Test Delve Yard Exile");
    r.register(
        CardDefinition::new(
            delve_ex_name,
            Characteristics {
                name: delve_ex_name,
                mana_cost: Some(ManaCost::parse("{2}{B}").unwrap()),
                colors: ColorSet::black(),
                types: TypeLine::SORCERY.into(),
                keywords: vec![KeywordAbility::Delve],
                ..Default::default()
            },
        )
        .with_additional_cost(SpellAdditionalCost::exile_from_graveyard(
            ObjectFilter::default(),
            1,
        ))
        .with_spell_ability(SpellAbilityDef {
            text: "Exile a card from your graveyard; delve; draw a card.".into(),
            target_requirements: Vec::new(),
            modal: None,
            effect: draw_one,
        }),
    );

    // 1 card in graveyard + {1}{B} floating (needs 1 mandatory exile + 1 delve exile):
    // impossible because the single graveyard card cannot pay both costs.
    let mut s = table(0);
    let spell = add(&mut s, &r, 0, "Test Delve Yard Exile", Zone::Hand(0));
    let g1 = add(&mut s, &r, 0, MOUNTAIN, Zone::Graveyard(0));
    float(&mut s, 0, ManaColor::Black, 2); // {1}{B}
    assert!(
        axe_casts(&s, &r, spell).is_empty(),
        "single graveyard card cannot pay both ExileFromGraveyard and Delve"
    );

    // Adding a second graveyard card allows casting with disjoint IDs.
    let g2 = add(&mut s, &r, 0, MOUNTAIN, Zone::Graveyard(0));
    let casts = axe_casts(&s, &r, spell);
    assert_eq!(casts.len(), 1);
    if let Action::CastSpell { additional_costs, cost_reductions, .. } = &casts[0] {
        let mand = match &additional_costs[0] {
            AdditionalCostPayment::ExileFromGraveyard(ids) => ids,
            other => panic!("expected ExileFromGraveyard, got {other:?}"),
        };
        let delved = cost_reductions.delve_exiles.as_ref().expect("delve_exiles present");
        assert_eq!(mand.len(), 1);
        assert_eq!(delved.len(), 1);
        assert_ne!(mand[0], delved[0], "mandatory exile and delve exile must be disjoint");
    } else {
        panic!("expected CastSpell");
    }

    // Engine guard 1: off-list packet with overlapping delve + ExileFromGraveyard
    // is rejected BEFORE step 1a exiles g1.
    let overlap_bogus = Action::CastSpell {
        object_id: spell,
        targets: TargetSelection::new(),
        modes: Vec::new(),
        mana_payment: ManaPaymentPlan::empty(),
        additional_costs: vec![AdditionalCostPayment::ExileFromGraveyard(vec![g1])],
        x_value: None,
        cast_modifier: CastModifier::None,
        cost_reductions: CostReductions {
            delve_exiles: Some(vec![g1]),
            convoke_taps: None,
            improvise_taps: None,
        },
    };
    let (after_overlap, _) = step(s.clone(), overlap_bogus, &r);
    assert!(after_overlap.stack_is_empty());
    assert!(
        after_overlap.objects.objects_in_zone(Zone::Graveyard(0)).any(|o| o.id == g1),
        "g1 must stay in graveyard when overlapping delve/exile packet is rejected"
    );

    // Engine guard 2: off-list self-discard packet WITH a delve exile is rejected
    // BEFORE step 1a exiles g2.
    let self_bogus = Action::CastSpell {
        object_id: spell,
        targets: TargetSelection::new(),
        modes: Vec::new(),
        mana_payment: ManaPaymentPlan::empty(),
        additional_costs: vec![AdditionalCostPayment::Discard(spell)],
        x_value: None,
        cast_modifier: CastModifier::None,
        cost_reductions: CostReductions {
            delve_exiles: Some(vec![g2]),
            convoke_taps: None,
            improvise_taps: None,
        },
    };
    let (after_self, _) = step(s, self_bogus, &r);
    assert!(after_self.stack_is_empty());
    assert!(
        after_self.objects.objects_in_zone(Zone::Graveyard(0)).any(|o| o.id == g2),
        "g2 must stay in graveyard when self-consumption packet is rejected"
    );
    assert!(
        after_self.objects.objects_in_zone(Zone::Hand(0)).any(|o| o.id == spell),
        "spell stays in hand"
    );
}
