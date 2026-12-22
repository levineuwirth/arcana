// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! "Whenever another ... enters": the cards whose printed text leaves their
//! own entry out, and which once answered it because an arrival's filter could
//! not say so. The list was taken from the printed text. "This creature or
//! another" and "Anje and/or one or more other Vampires" are not on it. City of
//! Traitors says "when you play another land". Twilight Diviner's condition is a
//! function rather than a filter, and is tested in `token_copies.rs`.

use arcana_core::events::{GameEvent, MoveCause};
use arcana_core::objects::{GameObject, ObjectId};
use arcana_core::registry::CardRegistry;
use arcana_core::state::GameState;
use arcana_core::triggers::TriggerCondition;
use arcana_core::types::CardId;
use arcana_core::zones::Zone;

const ANOTHER: &[&str] = &[
    "Agate Instigator", "Altar of the Brood", "Amareth, the Lustrous", "Arcbound Condor",
    "Arcbound Crusher", "Assquatch", "Aunt May", "Auriok Champion", "Avatar Enthusiasts",
    "Ayula, Queen Among Bears", "Baboon Spirit", "Be'lakor, the Dark Master", "Beast-Kin Ranger",
    "Belligerent Yearling", "Bess, Soul Nourisher", "Binding Mummy", "Boltwing Marauder",
    "Boss's Chauffeur", "Bramble Sovereign", "Bristlebane Battler", "Bronzebeak Moa",
    "Cadric, Soul Kindler", "Canoptek Spyder", "Captain America, Team Leader",
    "Captain of the Mists", "Champion of Lambholt", "Champion of the Parish",
    "Champion of the Perished", "City of Traitors", "Cleric of Life's Bond", "Corpse Knight",
    "Court Street Denizen", "Crossroads Watcher", "Dawnhart Disciple",
    "Daxos, Blessed by the Sun", "Dazzling Angel", "Decorated Champion", "Deeproot Elite",
    "Devilish Valet", "Distinguished Conjurer", "Earth King's Lieutenant", "East Wind Avatar",
    "Elas il-Kor, Sadistic Pilgrim", "Eldrazi Mimic", "Elvish Vanguard", "Elvish Warmaster",
    "Emcee", "Emiel the Blessed", "Emperor Apatzec Intli IV", "Enduring Courage",
    "Enduring Innocence", "Essence Warden", "Evolving Adaptive", "Flame-Kin War Scout",
    "Flayer Drone", "Flying Octobot", "Foundry Street Denizen", "Gala Greeters",
    "Galadriel, Light of Valinor", "Garruk's Packleader", "General Kreat, the Boltbringer",
    "Gimli of the Glittering Caves", "Glaring Fleshraker", "Glassdust Hulk", "Glaze Fiend",
    "Goldnight Commander", "Good-Fortune Unicorn", "Griffin Protector", "Guide of Souls",
    "Haberthrasher", "Halana, Kessig Ranger", "Hamletback Goliath", "Healer of the Pride",
    "Herd Gnarr", "Hinterland Sanctifier", "Honored Dreyleader", "Iceberg Cancrix",
    "Impassioned Orator", "Inalla, Archmage Ritualist", "Inspiring Commander",
    "Invasion of Theros", "Isamaru and Yoshimaru", "Isu the Abominable", "Ivy Lane Denizen",
    "Jackknight", "Juniper Order Ranger", "Kavu Monarch", "Kinsbaile Aspirant", "Knightfisher",
    "Kodama of the East Tree", "Kruin Striker", "Kyler, Sigardian Emissary",
    "Lathliss, Dragon Queen", "Leaf-Leap Guide", "Legolas Greenleaf", "Lifecreed Duo",
    "Lita, Little Orphan Amphibian", "Llanowar Stalker", "Lonis, Cryptozoologist",
    "Loporrit Scout", "Lord Skitter, Sewer King", "Lunarch Veteran", "Madame Null, Power Broker",
    "Mandible Justiciar", "Marauding Raptor", "Marketwatch Phantom", "Marwyn, the Nurturer",
    "Mausoleum Wanderer", "Mentor of the Meek", "Metastatic Evangel", "Midnight Guard",
    "Mighty Mutanimals", "Miirym, Sentinel Wyrm", "Mirrorworks", "Mogg Bombers",
    "Molten Gatekeeper", "Momo, Friendly Flier", "Mummy Paramount", "Mutant Town Musicians",
    "Neighborhood Guardian", "Obyra, Dreaming Duelist", "Ogre Battledriver",
    "Olivia, Mobilized for War", "Orc Sureshot", "Orchard Warden", "Oreplate Pangolin",
    "Paleoloth", "Park Bleater", "Pelt Collector", "Perimeter Enforcer", "Poisonbelly Ogre",
    "Primal Forcemage", "Prosperous Innkeeper", "Prowl, Stoic Strategist",
    "Prowler, Clawed Thief", "Purphoros, God of the Forge", "Railway Brawler",
    "Rampaging Ferocidon", "Raphael, Most Attitude", "Rapid Augmenter", "Reaper King",
    "Reluctant Dounguard", "Righteous Valkyrie", "Riku of Two Reflections", "River Sneak",
    "Rocksteady, Mutant Marauder", "Rook Turret", "Sage's Row Denizen", "Saltskitter",
    "Samwise Gamgee", "Sanctifier of Souls", "Selvala, Heart of the Wilds", "Serra Redeemer",
    "Shadow Alley Denizen", "Shelinda, Yevon Acolyte", "Shocking Sharpshooter",
    "Skyknight Squire", "Slash, Reptile Rampager", "Sludge Strider", "Snarling Gorehound",
    "Soul Warden", "Soul of the Harvest", "Soul's Attendant", "Soultether Golem",
    "Sunstrike Legionnaire", "Surge Conductor", "Surrak and Goreclaw", "Suture Priest",
    "Tainted Observer", "Terror of the Peaks", "Thalia's Lieutenant", "The Knight of Weeks",
    "The Neutrinos", "Timid Drake", "Towashi Songshaper", "Trostani, Selesnya's Voice",
    "Valley Mightcaller", "Valley Questcaller",
    "Vial Smasher, Gleeful Grenadier", "Vicious Clown", "Virulent Emissary", "Wartime Protestors",
    "Watcher of the Spheres", "Wayward Servant", "Welcoming Vampire", "Wildborn Preserver",
    "Wingmantle Chaplain", "Wingnut, Bat on the Belfry", "Wirewood Hivemaster",
    "Wispdrinker Vampire", "Wolverine Riders", "Wretched Anurid", "Yorvo, Lord of Garenbrig",
    "Yoshimaru, Ever Faithful", "Youthful Valkyrie", "Zhalfirin Lancer",
];

fn permanent(s: &mut GameState, r: &CardRegistry, card: CardId) -> ObjectId {
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, 0, Zone::Battlefield, card,
        r.get(card).unwrap().initial_characteristics().clone()));
    id
}

fn entry(s: &mut GameState, new_id: ObjectId) -> GameEvent {
    GameEvent::ZoneChange {
        object_id: s.allocate_object_id(), from: Zone::Hand(0), to: Zone::Battlefield,
        new_id, cause: MoveCause::SpellResolution,
    }
}

#[test]
fn another_leaves_out_the_source_and_nothing_else() {
    let mut r = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut r);
    let (mut wrong, mut sees_its_like) = (Vec::new(), 0);
    for name in ANOTHER {
        let card = r.card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
        let mut s = GameState::new(2, 0);
        let (source, twin) = (permanent(&mut s, &r, card), permanent(&mut s, &r, card));
        let (own, other) = (entry(&mut s, source), entry(&mut s, twin));
        let mut watches = 0;
        for a in &r.get(card).unwrap().triggered_abilities {
            let TriggerCondition::ZoneChange { filter, to: Zone::Battlefield, .. } = &a.trigger_condition
                else { continue };
            if !filter.exclude_source { continue; }
            watches += 1;
            if a.trigger_condition.matches(&own, source, 0, &s) { wrong.push(format!("{name}: its own entry")); }
            // Another copy is another permanent, if the rest of the text
            // takes in the card at all.
            let mut rest = filter.clone();
            rest.exclude_source = false;
            let takes = rest.matches_with_source(s.objects.get(source).unwrap(), &s, source, 0);
            if a.trigger_condition.matches(&other, source, 0, &s) != takes {
                wrong.push(format!("{name}: another copy's entry"));
            }
            sees_its_like += takes as usize;
        }
        if watches == 0 { wrong.push(format!("{name}: no entry trigger leaves the source out")); }
    }
    println!("{} cards, {sees_its_like} triggers that would take in the card itself", ANOTHER.len());
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(sees_its_like > ANOTHER.len() / 2, "the filters still match something: {sees_its_like}");
}
