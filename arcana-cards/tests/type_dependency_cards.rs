// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! A1.5iy: "each land is a Swamp" is asked after everything that makes
//! something a land has been applied, whichever came first (CR 613.8). Each
//! board here is reached in both orders and comes out the same, but for the
//! last, where the order of two Songs of the Dryads decides.

use std::sync::OnceLock;

use arcana_core::actions::Action;
use arcana_core::engine::{instantiate_card_object, step};
use arcana_core::legal_actions::legal_actions;
use arcana_core::mana::ManaUnit;
use arcana_core::objects::{ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::{ObjectOrPlayer, TargetChoice};
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{ManaColor, PlayerId};
use arcana_core::zones::Zone;

fn catalog() -> &'static CardRegistry {
    static CATALOG: OnceLock<CardRegistry> = OnceLock::new();
    CATALOG.get_or_init(arcana_cards::build_catalog)
}

struct Game { s: GameState }

/// What a permanent is: land, creature, which of the subtypes the tests name,
/// and its size.
type Is = (bool, bool, Vec<&'static str>, Option<(i32, i32)>);

impl Game {
    /// Player 0's main phase.
    fn new() -> Self {
        let mut s = GameState::new(2, 1);
        s.turn.turn_number = 3;
        s.turn.phase = Phase::PreCombatMain;
        s.turn.step = Step::Main;
        s.priority.give_to(0);
        Game { s }
    }

    fn put(&mut self, player: PlayerId, zone: Zone, name: &str) -> ObjectId {
        let card = catalog().card_id_by_name(name).unwrap_or_else(|| panic!("{name} is registered"));
        let id = self.s.allocate_object_id();
        self.s.objects.insert(instantiate_card_object(catalog(), id, player, zone, card));
        self.s.objects.get_mut(id).unwrap().status.summoning_sick = false;
        id
    }

    fn act(&mut self, what: &str, is: impl Fn(&Action) -> bool) {
        let action = legal_actions(&self.s, catalog()).into_iter().find(is).unwrap_or_else(|| panic!("{what} is legal"));
        self.s = step(self.s.clone(), action, catalog()).0;
    }

    fn resolve(&mut self) {
        while !self.s.stack.is_empty() { self.act("a pass", Action::is_pass); }
    }

    /// `player` casts `name`, at `target` if it has one, and it resolves.
    fn cast(&mut self, player: PlayerId, name: &str, target: Option<ObjectId>) {
        let card = self.put(player, Zone::Hand(player), name);
        for color in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green, ManaColor::Colorless] {
            for _ in 0..3 { self.s.player_mut(player).mana_pool.add(ManaUnit::plain(color, NULL_OBJECT_ID)); }
        }
        if player != 0 { self.act("a pass", Action::is_pass); }
        self.act(name, |a| matches!(a, Action::CastSpell { object_id, targets, .. }
            if *object_id == card && targets.targets.first().and_then(object) == target));
        self.resolve();
    }

    fn play(&mut self, name: &str) {
        let card = self.put(0, Zone::Hand(0), name);
        self.act(name, |a| matches!(a, Action::PlayLand { object_id, .. } if *object_id == card));
    }

    fn crew(&mut self, vehicle: ObjectId) {
        self.act("crewing", |a| matches!(a, Action::ActivateAbility { source, .. } if *source == vehicle));
        self.resolve();
    }

    fn is(&self, id: ObjectId) -> Is {
        let c = self.s.characteristics_view(id).unwrap();
        let has = |n: &&str| catalog().interner().lookup(n).is_some_and(|n| c.subtypes.0.contains(&n));
        (c.types.is_land(), c.types.is_creature(), ["Forest", "Swamp", "Ooze", "Bear"].into_iter().filter(has).collect(),
            self.s.computed_power(id).zip(self.s.computed_toughness(id)))
    }
}

fn object(t: &TargetChoice) -> Option<ObjectId> {
    match t {
        TargetChoice::Object(id) | TargetChoice::ObjectOrPlayer(ObjectOrPlayer::Object(id)) => Some(*id),
        _ => None,
    }
}

const SONG: &str = "Song of the Dryads";

/// "Creatures you control have base power and toughness 6/6 and are Oozes":
/// so is a Vehicle while it is crewed, its size with its type.
#[test]
fn a_crewed_vehicle_is_an_ooze_under_march_of_the_world_ooze() {
    for march_first in [true, false] {
        let mut g = Game::new();
        let (copter, bear) = (g.put(0, Zone::Battlefield, "Smuggler's Copter"), g.put(0, Zone::Battlefield, "Grizzly Bears"));
        let theirs = g.put(1, Zone::Battlefield, "Grizzly Bears");
        if march_first { g.cast(0, "March of the World Ooze", None); }
        g.crew(copter);
        if !march_first { g.cast(0, "March of the World Ooze", None); }
        assert_eq!(g.is(copter), (false, true, vec!["Ooze"], Some((6, 6))), "March first: {march_first}");
        assert_eq!(g.is(bear), (false, true, vec!["Ooze", "Bear"], Some((6, 6))));
        assert_eq!(g.is(theirs), (false, true, vec!["Bear"], Some((2, 2))));
        g.s.expire_end_of_turn_effects();
        assert_eq!(g.is(copter).2, [""; 0], "no creature, no Ooze");
    }
}

/// "Whenever an opponent casts a spell, if it's not their turn, you create a
/// 3/3 green Elephant creature token." It is an Ooze as well.
#[test]
fn march_of_the_world_ooze_makes_an_elephant_off_turn() {
    let mut g = Game::new();
    let bear = g.put(0, Zone::Battlefield, "Grizzly Bears");
    g.cast(0, "March of the World Ooze", None);
    let tokens = |g: &Game| g.s.objects.objects_in_zone(Zone::Battlefield).filter(|o| o.is_token)
        .map(|o| (o.controller, g.is(o.id))).collect::<Vec<_>>();
    g.cast(0, "Giant Growth", Some(bear));
    assert_eq!(tokens(&g), [], "not for your own spell");
    g.cast(1, "Giant Growth", Some(bear));
    assert_eq!(tokens(&g), [(0, (false, true, vec!["Ooze"], Some((6, 6))))]);
}

/// "All lands are 2/2 creatures": so is an artifact that Song of the Dryads
/// has made a land.
#[test]
fn a_permanent_made_a_land_is_a_creature_under_natures_revolt() {
    for (name, size) in [("Nature's Revolt", 2), ("Living Plane", 1)] {
        for all_lands_first in [true, false] {
            let mut g = Game::new();
            let ring = g.put(1, Zone::Battlefield, "Sol Ring");
            if all_lands_first { g.cast(0, name, None); }
            g.cast(0, SONG, Some(ring));
            if !all_lands_first { g.cast(0, name, None); }
            assert_eq!(g.is(ring), (true, true, vec!["Forest"], Some((size, size))), "{name} first: {all_lands_first}");
        }
    }
}

/// "Each land is a Swamp in addition to its other land types." Song of the
/// Dryads makes a creature a Forest land in one step, so Urborg adds to that
/// and is not overwritten by its second half.
#[test]
fn a_permanent_made_a_forest_is_a_swamp_under_urborg() {
    for urborg_first in [true, false] {
        let mut g = Game::new();
        let bear = g.put(1, Zone::Battlefield, "Grizzly Bears");
        if urborg_first { g.play("Urborg, Tomb of Yawgmoth"); }
        g.cast(0, SONG, Some(bear));
        if !urborg_first { g.play("Urborg, Tomb of Yawgmoth"); }
        let (land, creature, subtypes, _) = g.is(bear);
        assert_eq!((land, creature, subtypes), (true, false, vec!["Forest", "Swamp"]), "Urborg first: {urborg_first}");
    }
}

/// What Urborg waits for is asked of everything it applies to. A land that
/// Song of the Dryads makes a Forest was a land before, and still Urborg goes
/// after that if a second Song, on a creature, is the last to come.
#[test]
fn urborg_waits_for_what_happens_to_another_permanent() {
    for creature_last in [true, false] {
        let mut g = Game::new();
        let (bear, plains) = (g.put(1, Zone::Battlefield, "Grizzly Bears"), g.put(1, Zone::Battlefield, "Plains"));
        g.play("Urborg, Tomb of Yawgmoth");
        for on in if creature_last { [plains, bear] } else { [bear, plains] } { g.cast(0, SONG, Some(on)); }
        assert_eq!(g.is(bear).2, ["Forest", "Swamp"]);
        assert_eq!(g.is(plains).2, if creature_last { vec!["Forest", "Swamp"] } else { vec!["Forest"] });
    }
}
