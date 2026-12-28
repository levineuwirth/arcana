// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! "Sacrifice a creature" and "tap an untapped creature you control" can be
//! paid with the card itself; "sacrifice another creature" cannot. The lists
//! were taken from the printed text.

use arcana_core::actions::{Action, AdditionalCostPayment};
use arcana_core::engine::{step, EngineYield};
use arcana_core::legal_actions::legal_actions;
use arcana_core::objects::{Characteristics, GameObject, ObjectId};
use arcana_core::registry::{
    ActivatedAbilityDef, ActivationCost, ActivationZone, CardDefinition, CardRegistry,
};
use arcana_core::script;
use arcana_core::state::GameState;
use arcana_core::targets::ObjectFilter;
use arcana_core::turn::{Phase, Step};
use arcana_core::types::{CardId, ManaColor, PtValue, TypeLine};
use arcana_core::zones::Zone;

/// Cards with a cost that says "another" or "other".
const ANOTHER: &[&str] = &[
    "Ahn-Crop Invader", "Ahriman", "Akul the Unrepentant", "Anje, Maid of Dishonor",
    "Aron, Benalia's Ruin", "Ayara, First of Locthwain", "Ayara, Widow of the Realm",
    "Ayli, Eternal Pilgrim", "Baron Bertram Graywater", "Barrage Tyrant", "Black Oak of Odunos",
    "Bloated Processor", "Body Dropper", "Bogardan Dragonheart", "Boneyard Desecrator",
    "Bontu the Glorified", "Broadside Bombardiers", "Butcher of the Horde", "Cartel Aristocrat", "Catapult Fodder",
    "Chained Brute", "Chronomancer", "Cleaver Skaab", "Commissar Severina Raine", "Corpse Blockade",
    "Demon of Fate's Design", "Denethor, Ruling Steward", "Dina, Soul Steeper",
    "Diversion Specialist", "Dreadmalkin", "Eater of Hope", "Ecstatic Awakener",
    "Elder Arthur Maxson", "Elite Headhunter", "Ellie, Vengeful Hunter", "Erebos, Bleak-Hearted",
    "Evereth, Viceroy of Plunder", "Fell Shepherd", "Fiend Artisan", "Filigree Vector",
    "Flesh Carver", "Fleshtaker", "Gas Guzzler", "Gluttonous Troll", "Grimgrin, Corpse-Born",
    "Gríma Wormtongue", "Hobblefiend", "Ice Cream Kitty", "Immersturm Predator", "Impelled Giant",
    "Izoni, Thousand-Eyed", "Jarad, Golgari Lich Lord", "Jerren, Corrupted Bishop",
    "June, Bounty Hunter", "Junkyard Genius", "Kalitas, Traitor of Ghet",
    "Keskit, the Flesh Sculptor", "Kheru Bloodsucker", "Knight of the Last Breath",
    "Koma, Cosmos Serpent", "Kumena, Tyrant of Orazca",
    "Lord of the Forsaken", "Metalhead", "Mold Folk", "Mondrak, Glory Dominus",
    "Nita, Forum Conciliator", "Nyxborn Behemoth", "Old Flitterfang", "Phyrexian Warhorse",
    "Pious Evangel", "Popular Egotist", "Prossh, Skyraider of Kher", "Rakdos, the Muscle",
    "Ranger's Hawk", "Ravenous Harpy", "Razaketh, the Foulblooded", "Reaper of Flight Moonsilver",
    "Sanguine Spy", "Saradoc, Master of Buckland", "Sawblade Skinripper", "Scourge of Skola Vale",
    "Sepulcher Ghoul", "Shadow Stinger", "Shadow-Rite Priest", "Shadowheart, Dark Justiciar",
    "Shilgengar, Sire of Famine", "Sivriss, Nightmare Speaker", "Skoa, Embermage",
    "Skullport Merchant", "Skyclave Shadowcat", "Slaughter-Priest of Mogis",
    "Slobad, Actually Just Fine", "Sure-Footed Infiltrator", "Technodrome",
    "The Multifaceted Phyrexian", "Thopter Squadron", "Threefold Thunderhulk",
    "Tom, Bert, and William", "Tymaret, the Murder King", "Tyvar, the Pummeler",
    "Unrooted Ancestor", "Vampire Warlord", "Varolz, the Scar-Striped", "Veteran Warleader",
    "Voldaren Pariah", "Wight of the Reliquary", "Woe Strider", "Xavier Sal, Infested Captain",
    "Yahenni, Undying Partisan", "Yawgmoth, Thran Physician", "Zahur, Glory's Past",
    "Zimone and Dina", "Zopandrel, Hunger Dominus",
];

/// Cards whose chosen sacrifices and taps never say it.
const PLAIN: &[&str] = &[
    "A-Cauldron Familiar", "A-Sprouting Goblin", "A-Uurg, Spawn of Turg",
    "Aboshan, Cephalid Emperor", "Airdrop Condor", "Alquist Proft, Master Sleuth",
    "Altar Golem", "Ambush Commander", "Apothecary White", "Arachnus Spinner", "Arcbound Ravager",
    "Ashnod's Altar", "Asmoranomardicadaistinaculdacar", "Atog", "Audacious Reshapers",
    "Auratog", "Baloth Prime",
    "Banquet Guests", "Baylen, the Haymaker", "Belisarius Cawl", "Benthicore",
    "Biolume Egg", "Birchlore Rangers", "Bjorna, Nightfall Alchemist", "Black Carriage",
    "Blighted Shaman", "Blood Aspirant", "Bloodboil Sorcerer", "Bloodsoaked Altar", "Bog Glider",
    "Bog Naughty", "Boiling Rock Rioter", "Bosco, Just a Bear", "Bramblesnap",
    "Breya's Apprentice", "Breya, Etherium Shaper", "Brine Shaman", "Brood Butcher",
    "Cabal Patriarch", "Captivating Vampire", "Caregiver", "Carnage Altar", "Carrion Feeder",
    "Cateran Overlord", "Cauldron Familiar", "Cephalid Scout", "Chittering Witch",
    "Citanul Stalwart", "Claws of Gix", "Clickslither", "Cloudgoat Ranger", "Coffin Puppets",
    "Crackleburr", "Crookclaw Elder", "Cryptbreaker", "Dark-Dweller Oracle", "Deathless Ancient", "Deathless Behemoth",
    "Deathspore Thallid", "Defiant Salvager", "Devouring Strossus", "Devouring Swarm",
    "Dimir House Guard", "Dreamwinder", "Drowner of Hope", "Dust Bowl", "Dutiful Griffin",
    "Earthquake Dragon", "Ebon Praetor", "Eladamri, Korvecdal", "Eldrazi Ravager",
    "Elvish Farmer", "Elvish Reclaimer", "Ertai, the Corrupted", "Evendo Brushrazer",
    "Extricator of Sin", "Extruder",
    "Fain, the Broker", "Faith Healer", "Falkenrath Aristocrat", "Falkenrath Forebear",
    "Falkenrath Pit Fighter", "Fallen Angel", "Farid, Enterprising Salvager",
    "Feasting Troll King", "Fiend of the Shadows", "Flamewright", "Flesh-Eater Imp",
    "Fodder Cannon", "Fungus Elemental", "Furgul, Quag Nurturer", "Gallows at Willow Hill",
    "Gateway Shade", "Gatherer of Graces", "General Kudro of Drannith", "Ghave, Guru of Spores",
    "Ghost Council of Orzhova", "Gibbering Barricade", "Gilded Goose", "Gilt-Leaf Archdruid",
    "Glimmer Bairn", "Glóin, Dwarf Emissary", "Goblin Razerunners", "Goblin Trashmaster",
    "Goldfury Strider", "Golgari Guildmage", "Gollum, Patient Plotter", "Grafted Butcher",
    "Grand Architect", "Greta, Sweettooth Scourge", "Grim Backwoods", "Gruul Guildmage",
    "Guardian of Cloverdell", "Gyome, Master Chef", "Hazel of the Rootbloom", "He Who Hungers",
    "Hearthcage Giant", "Hedron Detonator", "Herald of Anguish", "Hidetsugu, Devouring Chaos",
    "High Market", "High Perfect Morcant", "Iizuka the Ruthless", "Imskir Iron-Eater",
    "Inalla, Archmage Ritualist", "Indulgent Aristocrat", "Intruding Soulrager",
    "Izoni, Center of the Web", "Jan Jansen, Chaos Crafter", "Jason Bright, Glowing Prophet",
    "Jaspera Sentinel", "Jolene, Plundering Pugilist", "Keeper of the Nine Gales",
    "Keldon Necropolis", "Kellogg, Dangerous Mind", "Kels, Fight Fixer", "Kithkeeper",
    "Knight of the Reliquary", "Knight-Captain of Eos", "Korozda Guildmage",
    "Krark-Clan Ironworks", "Krenko, Baron of Tin Street", "Krovikan Horror",
    "Kykar, Wind's Fury", "Kyscu Drake", "Larder Zombie", "Lathril, Blade of the Elves",
    "Laurine, the Diversion", "Lithatog", "Lobelia, Defender of Bag End", "Lochmere Serpent",
    "Lodestone Myr", "Lord Dregg, Insect Invader", "Lunarch Mantle", "Magda, Brazen Outlaw",
    "Marrow-Gnawer", "Marsh Flitter", "Maw of the Obzedat", "Maximus, Knight Apparent", "Megatog",
    "Meria, Scholar of Antiquity", "Metalwork Colossus", "Miren, the Moaning Well",
    "Mothdust Changeling", "Mycologist", "Nemata, Grove Guardian", "Nemata, Primeval Warden",
    "Nim Shambler", "Olivia, Opulent Outlaw", "Orcish Vandal", "Osgir, the Reconstructor",
    "Pallid Mycoderm", "Pashalik Mons", "Pentavus",
    "Pep, Raucous Raider", "Peregrin Took", "Persistent Petitioners", "Phantatog",
    "Phyrexia's Core", "Phyrexian Altar", "Phyrexian Plaguelord", "Phyrexian Tower",
    "Phyrexian Vault", "Pia Nalaar", "Pia and Kiran Nalaar", "Piper of the Swarm",
    "Portcullis Vine", "Professional Face-Breaker", "Prosperity Tycoon", "Psychotrope Thallid",
    "Purple Pentapus", "Quina, Qu Gourmet", "Ragost, Deft Gastronaut",
    "Rat King, Pale Piper", "Rat King, Verminister", "Rath's Edge", "Ravenous Demon",
    "Ravenous Intruder", "Ravenous Squirrel", "Redrock Sentinel", "Rhys the Exiled",
    "Ripchain Razorkin", "Root-Kin Ally", "Rune-Brand Juggler", "Rust Monster", "Ruthless Knave",
    "Sage of the Maze", "Sai, Master Thopterist", "Samwise Gamgee", "Sandstone Deadfall",
    "Sarcatog", "Saruli Caretaker", "Savage Thallid", "Savvy Hunter", "Scarecrone",
    "Scavenger Grounds", "Scion of Opulence", "Scorched Rusalka", "Scrapyard Recombiner",
    "Seaside Haven", "Seething Pathblazer", "Seismic Monstrosaur", "Sephiroth, Fallen Hero",
    "Shacklegeist", "Shadowborn Apostle", "Shao Jun", "Shattergang Brothers", "Shieldmage Elder",
    "Shimmer Dragon", "Siege-Gang Commander", "Siege-Gang Lieutenant",
    "Silvar, Devourer of the Free", "Skeletal Kathari", "Skeletal Vampire", "Skirk Fire Marshal",
    "Skirk Prospector", "Skirsdag Cultist", "Skull Catapult", "Skystrike Officer", "Slag Strider",
    "Slimefoot and Squee", "Sling-Gang Lieutenant", "Sloppity Bilepiper", "Sophia, Dogged Detective",
    "Spawn-Gang Commander", "Spitting Spider", "Springleaf Drum", "Sprouting Goblin",
    "Squirrel Wrangler", "Stormwatch Eagle", "Sunstone",
    "Sweettooth Witch", "Templar Knight", "Tempting Witch",
    "Teysa, Orzhov Scion", "Thalia's Geistcaller", "Thallid Devourer", "Thallid Germinator",
    "Thaumatog", "The Archimandrite", "The Big Idea", "The Cabbage Merchant",
    "The Caffeinated Runner", "The Cinematic Phoenix", "The Cookout Creator", "The Crafter",
    "The Massive Zatcatl", "Thelonite Druid", "Thermopod", "Thopter Foundry",
    "Thoughtpicker Witch", "Throne of Geth", "Tomb Tyrant",
    "Towering Titan", "Toxrill, the Corrosive", "Tradewind Rider", "Transmogrant Altar",
    "Trap Digger", "Trenching Steed", "Troubled Healer", "Turntimber Sower", "Uktabi Kong",
    "Uktabi Wildcats", "Undercity Informer", "Unshakable Tail", "Utopia Mycon", "Uurg, Spawn of Turg", "Valleymaker",
    "Vampiric Rites", "Veko, Death's Doorkeeper", "Vish Kal, Blood Arbiter",
    "Vitaspore Thallid", "Vodalian Hexcatcher", "Vodalian War Machine", "Voidmage Prodigy",
    "Wake of Vultures", "Wall of Mulch", "Warden of the Inner Sky", "Warehouse Thief", "Whirler Rogue",
    "Wick, the Whorled Mind", "Wicked Wolf", "Witch's Cauldron", "Witch's Oven", "World Breaker",
    "Zada's Commando", "Zombie Trailblazer", "Zuran Orb",
];

/// Abilities [`table`] does not offer: they are activated from the graveyard or
/// on the card's other face, or want a target or a condition it does not have.
const NOT_OFFERED: &[&str] = &[
    "Brine Shaman/1", "Broadside Bombardiers/0", "Catapult Fodder/0", "Deathless Ancient/0",
    "Eldrazi Ravager/0", "Ertai, the Corrupted/0", "Extricator of Sin/0", "Falkenrath Pit Fighter/0",
    "General Kudro of Drannith/0", "Goblin Trashmaster/0", "Gollum, Patient Plotter/0",
    "Grafted Butcher/0", "Jerren, Corrupted Bishop/1", "Metalwork Colossus/0",
    "Nita, Forum Conciliator/0", "Purple Pentapus/0",
    "Shieldmage Elder/1", "The Cinematic Phoenix/1", "Turntimber Sower/0",
    "Tymaret, the Murder King/1", "Vodalian Hexcatcher/0", "Voidmage Prodigy/0",
    "Zombie Trailblazer/0",
];

fn registry() -> CardRegistry {
    let mut r = CardRegistry::new();
    arcana_cards::register_all::register_all(&mut r);
    r
}

fn add(s: &mut GameState, r: &CardRegistry, owner: u8, card: CardId, zone: Zone) -> ObjectId {
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, owner, zone, card,
        r.get(card).unwrap().initial_characteristics().clone()));
    if zone.is_battlefield() { s.objects.get_mut(id).unwrap().status.summoning_sick = false; }
    id
}

fn vanilla(s: &mut GameState, owner: u8, zone: Zone) -> ObjectId {
    let id = s.allocate_object_id();
    s.objects.insert(GameObject::new(id, owner, zone, 0, Characteristics {
        types: TypeLine::CREATURE.into(), power: Some(PtValue::Fixed(2)), toughness: Some(PtValue::Fixed(2)),
        ..Default::default() }));
    id
}

/// Player `p`'s main phase with mana of every kind, libraries, and for each player
/// something to target; the card under test has no company of its own kind.
fn table(r: &CardRegistry, p: u8) -> GameState {
    let mut s = GameState::new(2, 0);
    s.turn.active_player = p;
    s.turn.phase = Phase::PreCombatMain;
    s.turn.step = Step::Main;
    s.priority.give_to(p);
    let filler = r.card_id_by_name("Grizzly Bears").unwrap();
    for q in [0, 1] {
        for _ in 0..8 {
            let id = add(&mut s, r, q, filler, Zone::Library(q));
            s.player_mut(q).library_top_to_bottom.push(id);
        }
        add(&mut s, r, q, filler, Zone::Graveyard(q));
    }
    vanilla(&mut s, 1 - p, Zone::Battlefield);
    for c in [ManaColor::White, ManaColor::Blue, ManaColor::Black, ManaColor::Red, ManaColor::Green, ManaColor::Colorless] {
        s.player_mut(p).mana_pool.add_mana(c, 2, 0);
    }
    s
}

/// What each activation of `source` sacrifices and taps beyond its own
/// "sacrifice this" and {T}.
fn payments(s: &GameState, r: &CardRegistry, source: ObjectId) -> Vec<(Action, usize, Vec<ObjectId>, Vec<ObjectId>)> {
    legal_actions(s, r).into_iter().filter_map(|a| {
        let Action::ActivateAbility { source: of, ability_index, additional_costs, .. } = &a else { return None };
        if *of != source { return None; }
        let (mut sac, mut tap) = (Vec::new(), Vec::new());
        for c in additional_costs {
            match c {
                AdditionalCostPayment::Sacrifice(id) => sac.push(*id),
                AdditionalCostPayment::TapCreatures(ids) => tap.extend(ids),
                _ => {}
            }
        }
        Some((a.clone(), *ability_index, sac, tap))
    }).collect()
}

/// Pass until the stack is empty, answering any choice with its first option.
fn resolve(mut s: GameState, r: &CardRegistry, a: Action) -> GameState {
    let mut y;
    (s, y) = step(s, a, r);
    for _ in 0..60 {
        if s.stack_is_empty() && s.pending_choice.is_none() { break; }
        let EngineYield::PendingDecision { legal_actions, .. } = &y else { break };
        let a = legal_actions.iter().find(|a| a.is_pass()).unwrap_or(&legal_actions[0]).clone();
        (s, y) = step(s, a, r);
    }
    s
}

/// The cost fields of each ability whose card can pay it with itself: the
/// index, whether it sacrifices (or taps), how many, and the filter's verdict.
fn own_costs(s: &GameState, r: &CardRegistry, card: CardId, source: ObjectId, p: u8) -> Vec<(usize, bool, usize, bool)> {
    let obj = s.objects.get(source).unwrap();
    r.get(card).unwrap().activated_abilities.iter().enumerate().flat_map(|(i, a)| {
        let c = &a.cost;
        let fits = |f: &arcana_core::targets::ObjectFilter, consumed: bool| {
            let mut f = f.clone(); let another = f.exclude_source; f.exclude_source = false;
            (f.matches(obj, s, p), another || consumed)
        };
        let mut out = Vec::new();
        if let Some(f) = &c.sacrifice_other {
            let (like, barred) = fits(f, c.sacrifice);
            if like { out.push((i, true, c.sacrifice_other_count.max(1) as usize, !barred)); }
        }
        if let Some(f) = &c.tap_other {
            let (like, barred) = fits(f, c.tap || c.sacrifice);
            if like { out.push((i, false, c.tap_other_count.max(1) as usize, !barred)); }
        }
        out
    }).collect()
}

#[test]
fn a_card_pays_with_itself_unless_it_says_another() {
    let r = registry();
    let (mut paid, mut kept, mut not_offered) = (0, 0, Vec::new());
    for p in [0, 1] {
        for (names, another) in [(PLAIN, false), (ANOTHER, true)] {
            for name in names {
                let card = r.card_id_by_name(name).unwrap_or_else(|| panic!("unregistered: {name}"));
                let mut s = table(&r, p);
                let source = add(&mut s, &r, p, card, Zone::Battlefield);
                // Copies enough that its largest cost can be paid without it.
                let most = own_costs(&s, &r, card, source, p).iter().map(|c| c.2).max().unwrap_or(0);
                for _ in 0..most { add(&mut s, &r, p, card, Zone::Battlefield); }
                for (i, sacrifices, n, can) in own_costs(&s, &r, card, source, p) {
                    let offers: Vec<_> = payments(&s, &r, source).into_iter().filter(|(_, at, ..)| *at == i).collect();
                    if offers.is_empty() { not_offered.push(format!("{name}/{i}")); continue; }
                    let own_sac = r.get(card).unwrap().activated_abilities[i].cost.sacrifice as usize;
                    let mut with_self = Vec::new();
                    for (a, _, sac, tap) in &offers {
                        let chosen = if sacrifices { &sac[own_sac..] } else { &tap[..] };
                        assert_eq!(chosen.len(), n, "{name}: the whole cost is paid");
                        let mut d = chosen.to_vec(); d.sort(); d.dedup();
                        assert_eq!(d.len(), n, "{name}: nothing pays twice");
                        if chosen.contains(&source) { with_self.push(a.clone()); }
                    }
                    assert_eq!(!with_self.is_empty(), can, "{name}/{i}: pays with itself");
                    if !can { kept += 1; continue; }
                    assert!(!another || name == &"Kumena, Tyrant of Orazca" || name == &"Tymaret, the Murder King", "{name}");
                    paid += 1;
                    // It leaves (or is tapped), and the ability resolves without it.
                    let after = resolve(s.clone(), &r, with_self[0].clone());
                    if sacrifices {
                        assert!(after.objects.get(source).is_none_or(|o| !o.zone.is_battlefield()), "{name} was sacrificed");
                    }
                }
            }
        }
    }
    // 246 since A1.5iv: Slobad's "another artifact or creature" asked for an
    // artifact creature, which Slobad is not, so its cost was never counted.
    // 222 since A1.5md: Rune-Brand Juggler asks for a suspected creature, which
    // it is not here, and Viscerid Drone's two costs, a creature "and a Swamp",
    // are left out; 244 since Koma and Toski's ability is, for its effect.
    // 236 and 248 since A1.5mo: Thelonite Druid, Thoughtpicker Witch, Cleaver
    // Skaab, Dark-Dweller Oracle, Sloppity Bilepiper, Undercity Informer,
    // Warehouse Thief and Cartel Aristocrat have theirs, and Breya's Apprentice
    // one for each of its two modes.
    assert_eq!((paid, kept), (236, 248), "both seats, every cost the card's own type could pay");
    not_offered.sort(); not_offered.dedup();
    assert_eq!(not_offered, NOT_OFFERED);
}

/// Skirk Prospector with no other Goblin gives one red mana and is gone.
#[test]
fn a_lone_prospector_sacrifices_itself_for_mana() {
    let r = registry();
    for p in [0, 1] {
        let mut s = table(&r, p);
        let goblin = add(&mut s, &r, p, r.card_id_by_name("Skirk Prospector").unwrap(), Zone::Battlefield);
        let offers = payments(&s, &r, goblin);
        assert_eq!(offers.iter().map(|o| o.2.clone()).collect::<Vec<_>>(), [vec![goblin]]);
        let before = s.player(p).mana_pool.iter().count();
        let (s, _) = step(s, offers[0].0.clone(), &r);
        assert_eq!(s.player(p).mana_pool.iter().count(), before + 1);
        assert!(s.objects.get(goblin).is_none_or(|o| !o.zone.is_battlefield()));
    }
}

/// Scavenger Grounds needs no second Desert. It taps, is sacrificed, and cannot
/// be tapped for mana as well.
#[test]
fn a_lone_desert_pays_for_scavenger_grounds() {
    let r = registry();
    let mut s = table(&r, 0);
    let desert = add(&mut s, &r, 0, r.card_id_by_name("Scavenger Grounds").unwrap(), Zone::Battlefield);
    let exile: Vec<_> = payments(&s, &r, desert).into_iter().filter(|o| !o.2.is_empty()).collect();
    assert!(!exile.is_empty() && exile.iter().all(|o| o.2 == [desert]));
    let (s, _) = step(s, exile[0].0.clone(), &r);
    assert!(s.objects.get(desert).is_none_or(|o| !o.zone.is_battlefield()));
    assert!(!s.stack_is_empty(), "the ability outlives its source");
}

/// The ability reads a source sacrificed for its own cost as the sacrificed
/// creature, as it last was: a 2/2 with a +1/+1 counter has power 3.
#[test]
fn the_source_counts_as_the_sacrificed_creature() {
    let mut r = CardRegistry::new();
    let name = r.interner_mut().intern("Altar Test Bear");
    let card = r.register(CardDefinition::new(name, Characteristics {
        name, types: TypeLine::CREATURE.into(), power: Some(PtValue::Fixed(2)), toughness: Some(PtValue::Fixed(2)),
        ..Default::default()
    }).with_activated_ability(ActivatedAbilityDef {
        text: "Sacrifice a creature: You gain life equal to the sacrificed creature's power.".into(),
        cost: ActivationCost { sacrifice_other: Some(ObjectFilter::creature()), ..ActivationCost::default() },
        target_requirements: Vec::new(), is_mana_ability: false, is_loyalty_ability: false,
        activation_zone: ActivationZone::Battlefield, is_instant_speed: true, face_gate: None,
        effect: |s, ctx, _| ctx.sacrificed.iter().filter_map(|id| script::last_known_power(s, *id))
            .map(|n| arcana_core::effects::Effect::GainLife { player: ctx.controller, amount: n as u32 }).collect(),
    }));
    for p in [0, 1] {
        let mut s = GameState::new(2, 0);
        s.turn.active_player = p;
        s.turn.phase = Phase::PreCombatMain;
        s.turn.step = Step::Main;
        s.priority.give_to(p);
        let bear = add(&mut s, &r, p, card, Zone::Battlefield);
        s.objects.get_mut(bear).unwrap().add_counters(arcana_core::types::CounterKind::PlusOnePlusOne, 1);
        let before = s.player(p).life;
        let offer = payments(&s, &r, bear).remove(0);
        assert_eq!(offer.2, [bear]);
        assert_eq!(resolve(s, &r, offer.0).player(p).life, before + 3);
    }
}

/// Kumena can be one of the three Merfolk even the turn it arrives: the cost
/// has no {T} (CR 302.6). It can never be the "another" Merfolk.
#[test]
fn a_summoning_sick_source_can_be_tapped_for_its_cost() {
    let r = registry();
    let mut s = table(&r, 0);
    let card = r.card_id_by_name("Kumena, Tyrant of Orazca").unwrap();
    let ids: Vec<_> = (0..3).map(|_| add(&mut s, &r, 0, card, Zone::Battlefield)).collect();
    for id in &ids { s.objects.get_mut(*id).unwrap().status.summoning_sick = true; }
    let offers = payments(&s, &r, ids[0]);
    let of = |i| {
        let mut taps: Vec<_> = offers.iter().filter(|o| o.1 == i).map(|o| o.3.clone()).collect();
        taps.sort();
        taps
    };
    assert_eq!(of(0), [vec![ids[1]], vec![ids[2]]]);
    assert_eq!(of(1).len(), 1);
    assert_eq!(of(1)[0].len(), 3);
    let draw = offers.iter().find(|o| o.1 == 1).unwrap().0.clone();
    let (s, _) = step(s, draw, &r);
    assert!(ids.iter().all(|id| s.objects.get(*id).unwrap().is_tapped()));
}

/// Paying for a spell sacrifices a Goblin only when the lands cannot pay.
#[test]
fn auto_pay_taps_lands_before_it_sacrifices() {
    let r = registry();
    let id = |n| r.card_id_by_name(n).unwrap();
    for goblin_first in [true, false] {
        for (spell, lands, goblins) in [("Skirk Prospector", 1, 0), ("Goblin Instigator", 1, 1)] {
            let mut s = table(&r, 0);
            s.player_mut(0).mana_pool = Default::default();
            let mut names = ["Skirk Prospector", "Mountain"];
            if !goblin_first { names.reverse(); }
            for n in names { add(&mut s, &r, 0, id(n), Zone::Battlefield); }
            let hand = add(&mut s, &r, 0, id(spell), Zone::Hand(0));
            let seq = arcana_core::legal_actions::auto_tap_sequence(&s, &r, 0, hand).unwrap();
            let paid = |land: bool| seq.iter().filter(|a| matches!(a, Action::ActivateAbility { source, .. }
                if s.objects.get(*source).unwrap().characteristics.types.is_land() == land)).count();
            assert_eq!((paid(true), paid(false)), (lands, goblins), "{spell}, goblin first {goblin_first}");
        }
    }
}
