// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! "Whenever another ... dies", "leaves the battlefield", "attacks", and
//! "whenever you sacrifice another ...": the cards whose printed text leaves
//! the card itself out. another_enters.rs holds the arrivals. The lists were
//! taken from the printed text; Kothophed's "owned by another player" is not
//! about Kothophed and is not here, and Electric Seaweed is left out because its
//! trigger is granted as it enters, not printed in the registry. Angelic
//! Sleuth's condition is a function rather than a filter, and is tested in
//! `if_it_happened.rs`.

use arcana_core::combat::DefendingEntity;
use arcana_core::events::{GameEvent, MoveCause};
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::triggers::TriggerCondition;
use arcana_core::types::CardId;
use arcana_core::zones::Zone;

const DIES: &[&str] = &[
    "Aang, A Lot to Learn", "Agent Venom", "Algae Gharial", "Anafenza, Unyielding Lineage",
    "Athreos, God of Passage", "Bereaved Survivor", "Bhaal, Lord of Murder",
    "Boggart Cursecrafter", "Boggart Shenanigans", "Brenard, Ginger Sculptor", "Catacomb Sifter",
    "Charforger", "Daxos, Blessed by the Sun", "Deathbringer Thoctar", "Deathgreeter",
    "Demon of Dark Schemes", "Desperate Farmer", "Diregraf Captain",
    "Elas il-Kor, Sadistic Pilgrim", "Elenda, the Dusk Rose",
    "Eloise, Nephalia Sleuth", "Erebos, Bleak-Hearted", "Exuberant Fuseling", "Fleshmad Steed",
    "Forgehammer Centurion", "G'raha Tia", "Galvanic Juggernaut", "Garna, Bloodfist of Keld",
    "Gavony Unhallowed", "Gimli, Mournful Avenger", "Gorma, the Gullet",
    "Grakmaw, Skyclave Ravager", "Grim Haruspex", "Guardian Kirin", "Haruspex",
    "Harvester of Souls", "Havengul Vampire", "Heirloom Auntie", "High-Society Hunter",
    "Hissing Iguanar", "Hofri Ghostforge", "Judge Magister Gabranth", "Koh, the Face Stealer",
    "Koll, the Forgemaster", "Kresh the Bloodbraided", "Liesa, Forgotten Archangel",
    "Liliana, Heretical Healer", "Long Feng, Grand Secretariat", "Magnetic Mine",
    "Marionette Apprentice", "Mausoleum Harpy", "Meren of Clan Nel Toth", "Missy",
    "Morbid Opportunist", "Murder of Crows", "Necrosquito", "Nether Traitor",
    "Nightmare Shepherd", "Ogre Slumlord", "Ondu Knotmaster", "Orca, Siege Demon",
    "Overgrowth Elemental", "Pelt Collector", "Pitiless Plunderer", "Plague Belcher",
    "Planar Void", "Poison-Tip Archer", "Prowess of the Fair", "Rage Thrower",
    "Ratadrabik of Urborg", "Reaper of the Wilds", "Requiem Angel", "Rienne, Angel of Rebirth",
    "Rising Populace", "Rockslide Elemental", "Rot Shambler", "Sanguinary Priest",
    "Scavenger Drake", "Sek'Kuar, Deathkeeper", "Sengir Connoisseur", "Sephiroth, Fabled SOLDIER",
    "Shadewing Laureate", "Siege Veteran", "Sifter of Skulls", "Silumgar Scavenger",
    "Skemfar Avenger", "South Wind Avatar", "Spinner of Souls", "Spiteful Prankster",
    "Stalking Vengeance", "Swarm of Bloodflies", "Syr Ginger, the Meal Ender",
    "Syr Konrad, the Grim", "Syr Vondam, Sunstar Exemplar", "Syrix, Carrier of the Flame",
    "Taborax, Hope's Demise", "Tegwyll, Duke of Splendor", "Teysa, Orzhov Scion",
    "Thijarian Witness", "Thraben Sentry", "Timothar, Baron of Bats", "Uglúk of the White Hand",
    "Unruly Mob", "Vengeful Townsfolk", "Venom, Eddie Brock", "Venomcrawler", "Village Cannibals",
    "Vindictive Vampire", "Vogar, Necropolis Tyrant", "Voracious Vermin",
    "Vraan, Executioner Thane", "Yomiji, Who Bars the Way", "Yuna, Grand Summoner",
    "Zask, Skittering Swarmlord", "Éomer, Marshal of Rohan",
];

const LEAVES: &[&str] = &[
    "Aang, at the Crossroads", "Dour Port-Mage", "Extractor Demon",
    "Flaming Fist Officer", "Genku, Future Shaper", "Nikara, Lair Scavenger",
    "Ninth Bridge Patrol", "Sally Sparrow", "Suki, Courageous Rescuer", "Super Shredder",
    "Syr Konrad, the Grim", "Tokka & Rahzar, Unsupervised",
];

const SACRIFICED: &[&str] = &[
    "Ashad, the Lone Cyberman", "Bloodbriar", "Body Dropper", "Fleshtaker", "Forge Boss",
    "Furnace Celebration", "Giant Fly", "Gixian Infiltrator", "Lightless Evangel",
    "Mazirek, Kraul Death Priest", "Pirate Peddlers", "Rakdos, the Muscle", "Sorcerer's Broom",
    "Szarel, Genesis Shepherd", "Writhing Chrysalis", "Zhao, Ruthless Admiral",
    "Zodiark, Umbral God",
];

const ATTACKS: &[&str] = &[
    "Arahbo, Roar of the World", "Glory Bearers", "Slaughter Singer", "Stonehoof Chieftain",
];

fn permanent(s: &mut GameState, r: &CardRegistry, card: CardId) -> ObjectId {
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, 0, Zone::Battlefield, card,
        r.get(card).unwrap().initial_characteristics().clone()));
    id
}

/// The filter of a condition of this kind that leaves its source out, and the
/// event of `id` that it watches for.
fn watched(c: &TriggerCondition, id: ObjectId, kind: &str) -> Option<(ObjectFilter, GameEvent)> {
    let (filter, event) = match (kind, c) {
        ("dies" | "leaves", TriggerCondition::ZoneChange { filter, to, .. }) if !to.is_battlefield() =>
            (filter, GameEvent::ZoneChange {
                object_id: id, from: Zone::Battlefield, to: *to, new_id: id + 1000, cause: MoveCause::StateBasedAction }),
        ("sacrificed", TriggerCondition::Sacrificed { filter }) =>
            (filter, GameEvent::Sacrifice { player: 0, object_id: id }),
        ("attacks", TriggerCondition::CreatureAttacks { filter }) =>
            (filter, GameEvent::CreatureAttacks { attacker: id, defending: DefendingEntity::Player(1) }),
        _ => return None,
    };
    filter.exclude_source.then(|| (filter.clone(), event))
}

#[test]
fn another_leaves_out_the_source_and_nothing_else() {
    let mut r = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut r);
    let mut wrong = Vec::new();
    for (kind, names) in [("dies", DIES), ("leaves", LEAVES), ("sacrificed", SACRIFICED), ("attacks", ATTACKS)] {
        let mut sees_its_like = 0;
        for name in names {
            let card = r.card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
            let mut s = GameState::new(2, 0);
            let (source, twin) = (permanent(&mut s, &r, card), permanent(&mut s, &r, card));
            let mut watches = 0;
            for a in &r.get(card).unwrap().triggered_abilities {
                let Some((mut rest, own)) = watched(&a.trigger_condition, source, kind) else { continue };
                let (_, other) = watched(&a.trigger_condition, twin, kind).unwrap();
                watches += 1;
                if a.trigger_condition.matches(&own, source, 0, &s) { wrong.push(format!("{name} {kind}: itself")); }
                rest.exclude_source = false;
                let takes = rest.matches_with_source(s.objects.get(source).unwrap(), &s, source, 0);
                if a.trigger_condition.matches(&other, source, 0, &s) != takes {
                    wrong.push(format!("{name} {kind}: another copy"));
                }
                sees_its_like += takes as usize;
            }
            if watches == 0 { wrong.push(format!("{name} {kind}: nothing leaves the source out")); }
        }
        println!("{kind}: {} cards, {sees_its_like} triggers that would take in the card itself", names.len());
        assert!(sees_its_like > names.len() / 2, "{kind}: the filters still match something");
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
