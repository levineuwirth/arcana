// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Which cards in a graveyard a card's own words let it choose.
//!
//! A "permanent card" is one that could be put onto the battlefield, so not
//! an instant or a sorcery (CR 110.4a, A1.5jh).

use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::CardRegistry;
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetFilter, TargetRequirement};
use arcana_core::types::PlayerId;
use arcana_core::zones::Zone;

fn put(s: &mut GameState, reg: &CardRegistry, owner: PlayerId, zone: Zone, name: &str) -> ObjectId {
    let card = reg.card_id_by_name(name).unwrap_or_else(|| panic!("no card named {name}"));
    let id = s.allocate_object_id();
    let chars = reg.get(card).unwrap().initial_characteristics().clone();
    s.objects.insert(GameObject::new(id, owner, zone, card, chars));
    id
}

/// What `name` says about each card in a graveyard that it targets.
fn graveyard_requirements(reg: &CardRegistry, name: &str) -> Vec<TargetRequirement> {
    let def = reg.get_by_str(name).unwrap_or_else(|| panic!("no card named {name}"));
    def.spell_ability.iter().flat_map(|a| &a.target_requirements)
        .chain(def.activated_abilities.iter().flat_map(|a| &a.target_requirements))
        .chain(def.triggered_abilities.iter().flat_map(|a| &a.target_requirements))
        .filter(|r| matches!(&r.filter, TargetFilter::Card { zone: Zone::Graveyard(_), .. }))
        .cloned().collect()
}

fn may_target(reg: &CardRegistry, name: &str, s: &GameState, id: ObjectId) -> bool {
    let reqs = graveyard_requirements(reg, name);
    assert!(!reqs.is_empty(), "{name} targets a card in a graveyard");
    reqs[0].matches_choice(&TargetChoice::Object(id), s, NULL_OBJECT_ID, 0)
}

#[test]
fn a_permanent_card_is_not_an_instant_or_a_sorcery() {
    let reg = arcana_cards::build_catalog();
    let mut s = GameState::new(2, 0);
    let mine = Zone::Graveyard(0);
    let [bear, land, growth, wrath, swap] = ["Grizzly Bears", "Forest", "Giant Growth", "Wrath of God", "Crib Swap"]
        .map(|n| put(&mut s, &reg, 0, mine, n));
    for name in ["Nature's Spiral", "Fungal Rebirth", "Obzedat's Aid", "Dundoolin Weaver", "Salvager of Ruin"] {
        assert!(may_target(&reg, name, &s, bear) && may_target(&reg, name, &s, land), "{name}");
        assert!(!may_target(&reg, name, &s, growth) && !may_target(&reg, name, &s, wrath), "{name}");
    }
    // "Target card" is any card.
    assert!(may_target(&reg, "Regrowth", &s, growth) && may_target(&reg, "Regrowth", &s, bear));
    // Crib Swap is an instant and every creature type, Dragon among them:
    // a Dragon card, but not a Dragon permanent card.
    assert!(!may_target(&reg, "Bladewing the Risen", &s, swap));
}

/// "A Goblin card" is any card with that type, a kindred instant too; "a
/// Goblin permanent card" is not.
#[test]
fn a_subtype_alone_does_not_ask_for_a_permanent_card() {
    let reg = arcana_cards::build_catalog();
    let mut s = GameState::new(2, 0);
    let goblins = script::subtype_filter(&reg, "Goblin");
    for zone in [Zone::Graveyard(0), Zone::Library(0), Zone::Hand(0)] {
        let tarfire = put(&mut s, &reg, 0, zone, "Tarfire");
        let guide = put(&mut s, &reg, 0, zone, "Goblin Guide");
        let matches = |f: &arcana_core::targets::ObjectFilter, id| f.matches(s.objects.get(id).unwrap(), &s, 0);
        assert!(matches(&goblins, tarfire) && matches(&goblins, guide));
        let permanents = goblins.clone().permanent_card();
        assert!(!matches(&permanents, tarfire) && matches(&permanents, guide));
    }
}
