// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A permanent is what effects have made it, not what is printed on it
//! (CR 613.1; audit L2-6, A1.5hd). Each test asks one question both ways: of
//! a permanent that has become the thing, and of one that has stopped being
//! it, as under Song of the Dryads ("is a colorless Forest land").
//!
//! The cards here are made for the test.

use arcana_core::actions::Action;
use arcana_core::combat::{CombatPhase, CombatState, DefendingEntity};
use arcana_core::effects::KeywordAbility as K;
use arcana_core::engine::step;
use arcana_core::layers::{ContinuousEffect as CE, Duration};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaCost;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::{CardDefinition, CardRegistry};
use arcana_core::sba::{apply_state_based_actions, pending_state_based_action_kind};
use arcana_core::state::GameState;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ColorSet, CounterKind, PlayerId, PtValue, SupertypeSet, TypeLine};
use arcana_core::zones::Zone;

const ALWAYS: Duration = Duration::Permanent;

struct Table { reg: CardRegistry, s: GameState }

/// Player 0's main phase, with priority and no mana.
fn table() -> Table {
    let mut s = GameState::new(2, 7);
    s.turn.turn_number = 3;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(0);
    Table { reg: CardRegistry::new(), s }
}

impl Table {
    fn put(&mut self, p: PlayerId, zone: Zone, name: &str, types: u16, edit: impl FnOnce(&mut Characteristics)) -> ObjectId {
        let creature = types & TypeLine::CREATURE != 0;
        let mut chars = Characteristics {
            name: self.reg.interner_mut().intern(name),
            types: TypeLine(types),
            power: creature.then_some(PtValue::Fixed(2)),
            toughness: creature.then_some(PtValue::Fixed(2)),
            ..Default::default()
        };
        edit(&mut chars);
        let card = self.reg.card_id_by_name(name)
            .unwrap_or_else(|| self.reg.register(CardDefinition::new(chars.name, chars)));
        let chars = self.reg.get(card).unwrap().initial_characteristics().clone();
        let id = self.s.allocate_object_id();
        self.s.objects.insert(GameObject::new(id, p, zone, card, chars));
        id
    }
    /// A permanent of player `p`, there since before this turn.
    fn permanent(&mut self, p: PlayerId, types: u16, edit: impl FnOnce(&mut Characteristics)) -> ObjectId {
        let name = format!("Thing {}", self.reg.len());
        self.put(p, Zone::Battlefield, &name, types, edit)
    }
    fn becomes(&mut self, id: ObjectId, types: u16) {
        self.s.add_continuous_effect(CE::set_card_types(id, id, TypeLine(types), ALWAYS));
    }
    /// Can player 0 cast an instant with this cost and keyword, and does it
    /// reach the stack?
    fn casts(&mut self, cost: &str, keyword: K) -> bool {
        let spell = self.put(0, Zone::Hand(0), "The spell", TypeLine::INSTANT, |c| {
            c.mana_cost = Some(ManaCost::parse(cost).unwrap());
            c.keywords = vec![keyword];
        });
        let cast = legal_actions(&self.s, &self.reg).into_iter()
            .find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell));
        let Some(cast) = cast else { return false };
        let after = step(self.s.clone(), cast.clone(), &self.reg).0;
        assert_eq!(after.stack.len(), 1, "an offered cast puts the spell on the stack: {cast:?}");
        true
    }
    fn on_battlefield(&self, id: ObjectId) -> bool {
        self.s.objects.get(id).is_some_and(|o| o.zone.is_battlefield())
    }
}

/// CR 702.51a: a creature pays for a colored mana of a color it is.
#[test]
fn a_creature_convokes_with_the_color_it_is_now() {
    for (printed, now, blue) in [
        (ColorSet::red(), ColorSet::blue(), true),
        (ColorSet::blue(), ColorSet::red(), false),
    ] {
        let mut t = table();
        let bear = t.permanent(0, TypeLine::CREATURE, |c| c.colors = printed);
        t.s.add_continuous_effect(CE::set_color(bear, bear, now, ALWAYS));
        assert_eq!(t.casts("{U}", K::Convoke), blue, "printed {printed:?}, now {now:?}");
    }
}

/// CR 702.126a: an artifact pays.
#[test]
fn what_is_an_artifact_now_improvises() {
    for (printed, now) in [(TypeLine::ENCHANTMENT, TypeLine::ARTIFACT), (TypeLine::ARTIFACT, TypeLine::LAND)] {
        let mut t = table();
        let thing = t.permanent(0, printed, |_| {});
        t.becomes(thing, now);
        assert_eq!(t.casts("{1}", K::Improvise), now == TypeLine::ARTIFACT, "printed {printed}, now {now}");
    }
}

/// CR 704.5i, 704.5v: loyalty and defense 0 matter to a planeswalker and to
/// a battle, not to one that has become a land. Vampire Hexmage can remove
/// the counters from it.
#[test]
fn a_land_that_was_a_planeswalker_or_a_battle_stays() {
    for (printed, counter) in [
        (TypeLine::PLANESWALKER, CounterKind::Loyalty),
        (TypeLine::BATTLE, CounterKind::Defense),
    ] {
        let mut t = table();
        let land = t.permanent(0, printed, |_| {});
        t.becomes(land, TypeLine::LAND);
        // What has become one, with no counters, goes.
        let other = t.permanent(0, TypeLine::ARTIFACT, |_| {});
        t.becomes(other, printed);
        t.s.objects.get_mut(land).unwrap().add_counters(counter, 1);
        t.s.objects.get_mut(land).unwrap().remove_counters(counter, 1);
        apply_state_based_actions(&mut t.s);
        assert!(t.on_battlefield(land), "type {printed}: it is a land now");
        assert!(!t.on_battlefield(other), "type {printed}: it is one now, with none of its counters");
        assert_eq!(pending_state_based_action_kind(&t.s), None);
    }
}

/// CR 508.1b: a battle can be attacked, one that has become a land can't.
#[test]
fn what_is_a_battle_now_can_be_attacked() {
    for (printed, now) in [
        (TypeLine::BATTLE, TypeLine::BATTLE),
        (TypeLine::BATTLE, TypeLine::LAND),
        (TypeLine::ARTIFACT, TypeLine::BATTLE),
    ] {
        let mut t = table();
        t.permanent(0, TypeLine::CREATURE, |c| c.keywords = vec![K::Haste]);
        let thing = t.permanent(1, printed, |_| {});
        t.s.objects.get_mut(thing).unwrap().add_counters(CounterKind::Defense, 3);
        t.becomes(thing, now);
        t.s.combat = Some(CombatState { phase: CombatPhase::DeclareAttackers, ..CombatState::new() });
        let attacked = legal_actions(&t.s, &t.reg).iter().any(|a| matches!(a,
            Action::DeclareAttackers { attackers }
                if attackers.iter().any(|d| d.defending == DefendingEntity::Battle(thing))));
        assert_eq!(attacked, now == TypeLine::BATTLE, "printed {printed}, now {now}");
    }
}

/// CR 704.5j: In Bolas's Clutches makes a permanent legendary, and then it
/// can't be there twice.
#[test]
fn a_permanent_made_legendary_meets_the_legend_rule() {
    for made_legendary in 0..=2 {
        let mut t = table();
        for i in 0..2 {
            let twin = t.put(0, Zone::Battlefield, "The twin", TypeLine::CREATURE, |_| {});
            if i < made_legendary {
                t.s.add_continuous_effect(CE::add_supertypes(
                    twin, twin, SupertypeSet(SupertypeSet::LEGENDARY), ALWAYS));
            }
        }
        let named = pending_state_based_action_kind(&t.s);
        apply_state_based_actions(&mut t.s);
        assert_eq!(t.s.pending_choice.is_some(), made_legendary == 2, "{made_legendary} of 2 are legendary");
        assert_eq!(named.is_some(), made_legendary == 2, "{made_legendary} of 2 are legendary: {named:?}");
    }
}

/// CR 301.6, 704.5n: a Fortification is on a land.
#[test]
fn a_fortification_stays_on_what_is_a_land_now() {
    for (printed, now) in [(TypeLine::ARTIFACT, TypeLine::LAND), (TypeLine::LAND, TypeLine::ARTIFACT)] {
        let mut t = table();
        let host = t.permanent(0, printed, |_| {});
        t.becomes(host, now);
        let fort = t.permanent(0, TypeLine::ARTIFACT, |c| c.is_fortification = true);
        t.s.objects.get_mut(fort).unwrap().attached_to = Some(host);
        t.s.objects.get_mut(host).unwrap().attachments.push(fort);
        apply_state_based_actions(&mut t.s);
        assert_eq!(t.s.objects.get(fort).unwrap().attached_to.is_some(), now == TypeLine::LAND,
            "printed {printed}, now {now}");
    }
}
