// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Which cards in a graveyard a card's own words let it choose.
//!
//! A "permanent card" is one that could be put onto the battlefield, so not
//! an instant or a sorcery (CR 110.4a, A1.5jh).
//!
//! A target is legal only if it is what the ability names (CR 115.1), and
//! "your graveyard" is one player's: each player has their own (CR 404.1). A
//! card in a graveyard has no controller, so its owner stands in, and every
//! requirement states whose graveyard it means (A1.5cz).

use arcana_core::objects::{GameObject, ObjectId, NULL_OBJECT_ID};
use arcana_core::registry::{AlternateFace, CardDefinition, CardRegistry, SpellAbilityDef};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::{TargetChoice, TargetCount, TargetFilter, TargetRequirement};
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

/// Every target requirement the registry holds for a card.
fn requirements(def: &CardDefinition) -> Vec<&TargetRequirement> {
    fn spell(a: &SpellAbilityDef) -> impl Iterator<Item = &TargetRequirement> {
        a.target_requirements.iter().chain(a.modal.iter().flat_map(|m| &m.clauses)
            .flat_map(|c| &c.target_requirements))
    }
    let back = def.alternate_face.as_ref().and_then(|f| match f {
        AlternateFace::Adventure(f) | AlternateFace::Mdfc(f) | AlternateFace::Split(f)
            | AlternateFace::Transform(f) => f.spell_ability.as_ref(),
    });
    def.spell_ability.iter().chain(back).flat_map(spell)
        .chain(def.activated_abilities.iter().flat_map(|a| &a.target_requirements))
        .chain(def.triggered_abilities.iter().flat_map(|a| &a.target_requirements))
        .chain(def.trigger_modes.iter().flat_map(|(_, modes)| modes)
            .flat_map(|m| &m.target_requirements))
        .collect()
}

/// `Zone::Graveyard(0)` names a kind of zone and not player 0's, so a
/// requirement that says nothing more reaches every graveyard. It has to say
/// `You`, `Opponent` or `Any`, itself or in its filter.
#[test]
fn every_graveyard_target_says_whose() {
    let reg = arcana_cards::build_catalog();
    let (mut said, mut silent) = (0, Vec::new());
    for (_, def) in reg.iter() {
        for r in requirements(def) {
            // `owned_by` wraps a filter, and says whose itself.
            let (mut inner, mut owned) = (&r.filter, false);
            while let TargetFilter::OwnedBy { filter, .. } = inner { (inner, owned) = (&**filter, true) }
            let TargetFilter::Card { zone: Zone::Graveyard(_), filter } = inner else { continue };
            if owned || r.controller.is_some() || filter.controller.is_some() { said += 1 }
            else { silent.push(reg.interner().resolve(def.name).unwrap_or("?").to_string()) }
        }
    }
    silent.dedup();
    assert!(silent.is_empty(), "{} cards target a graveyard and do not say whose: {silent:?}", silent.len());
    assert!(said > 700, "the walk still finds them: {said}");
}

/// "Up to N target cards from a single graveyard": the requirement says so,
/// and any one graveyard will do. With their old one, cards of any graveyard,
/// these nine took cards out of two at once.
#[test]
fn a_single_graveyard_is_asked_for() {
    let reg = arcana_cards::build_catalog();
    let mut s = GameState::new(2, 0);
    let cards = [0, 1].map(|p| put(&mut s, &reg, p, Zone::Graveyard(p), "Giant Growth"));
    let held = put(&mut s, &reg, 1, Zone::Hand(1), "Giant Growth");
    for (name, most) in [
        ("Arashin Sunshield", 2), ("Carrion Beetles", 3), ("Decompose", 3), ("Digsite Conservator", 4),
        ("Famished Ghoul", 2), ("Feral Deathgorger", 2), ("Griffnaut Tracker", 2), ("Rag Dealer", 3),
        ("Soul-Shackled Zombie", 2),
    ] {
        let def = reg.get_by_str(name).unwrap_or_else(|| panic!("no card named {name}"));
        let asked: Vec<_> = requirements(def).into_iter()
            .filter(|r| matches!(r.filter, TargetFilter::SingleGraveyard(_))).collect();
        let [r] = asked[..] else { panic!("{name} asks for a single graveyard once, not {} times", asked.len()) };
        assert!(matches!(r.count, TargetCount::UpTo(n) if n == most), "{name}: {:?}", r.count);
        let may = |id| r.matches_choice(&TargetChoice::Object(id), &s, NULL_OBJECT_ID, 0);
        assert!(cards.iter().all(|&id| may(id)) && !may(held), "{name}");
        assert!(graveyard_requirements(&reg, name).is_empty(), "{name} has no other graveyard target");
    }
}

#[test]
fn your_graveyard_is_yours_and_an_opponents_is_theirs() {
    let reg = arcana_cards::build_catalog();
    let mut s = GameState::new(2, 0);
    let mine = put(&mut s, &reg, 0, Zone::Graveyard(0), "Grizzly Bears");
    let theirs = put(&mut s, &reg, 1, Zone::Graveyard(1), "Grizzly Bears");
    for (name, whose) in [
        ("Zombify", [true, false]), ("Regrowth", [true, false]), ("Fungal Rebirth", [true, false]),
        ("Obzedat's Aid", [true, false]), ("Bringer of the White Dawn", [true, false]),
        ("Jailbreak", [false, true]), ("Ink-Eyes, Servant of Oni", [false, true]),
        ("Scavenging Ooze", [true, true]), ("Soul of Windgrace", [true, true]),
    ] {
        // The type is not at issue here: any requirement that is about one.
        let r = &graveyard_requirements(&reg, name)[0];
        let ask = |id: ObjectId| {
            let TargetFilter::Card { filter, .. } = &r.filter else { unreachable!() };
            let owner = s.objects.get(id).unwrap().owner;
            [&r.controller, &filter.controller].into_iter().flatten().all(|c| c.matches(owner, 0))
        };
        assert_eq!([ask(mine), ask(theirs)], whose, "{name}");
    }
    // And through the rule itself.
    assert!(may_target(&reg, "Zombify", &s, mine) && !may_target(&reg, "Zombify", &s, theirs));
    assert!(may_target(&reg, "Scavenging Ooze", &s, mine) && may_target(&reg, "Scavenging Ooze", &s, theirs));
}
