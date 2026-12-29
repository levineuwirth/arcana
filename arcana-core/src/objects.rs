// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Game objects: `ObjectId`, `ObjectArena`, `GameObject`, `Characteristics`.
//!
//! Addendum Section 4.2 / Listing 2, Phase 1 Task #4. Depends on tasks 1–3
//! (types, mana, zones).
//!
//! Every in-game entity — cards, tokens, copies on the stack, emblems — is
//! a [`GameObject`] living in an [`ObjectArena`] and keyed by a [`ObjectId`].
//! This design gives O(1) lookup/removal without the pointer indirection a
//! tree of `Rc`s would require, and it keeps `GameState` trivially cloneable
//! (the spec's first design principle).
//!
//! The arena currently uses `crate::collections::HashMap`. The spec (Section
//! 4.2) notes it can be swapped to `im::HashMap` (HAMT) later to reduce
//! clone cost from O(n) to O(log n). That migration is behind a feature
//! flag we'll add when profiling shows clone is the bottleneck.

use serde::{Serialize, Deserialize};
use crate::collections::HashMap;

use crate::mana::ManaCost;
use crate::types::*;
use crate::zones::{Zone, ZoneKind};

// Convenience re-exports so generated card files that write
// `use arcana_core::objects::ObjectFilter` (a common drift —
// `ObjectFilter` lives in `crate::targets`) still compile.
// These are aliases for the canonical paths; either path works.
pub use crate::targets::{ObjectFilter, ControllerConstraint};

pub type ObjectId = u32;

/// Sentinel for "no object" — never assigned by the arena. Used by tests
/// and as a placeholder for the pre-game state. Real object ids start at 1.
pub const NULL_OBJECT_ID: ObjectId = 0;

/// Stands in, at resolution, for a target occurrence that has become
/// illegal (A1.5aw; CR 608.2b), preserving the other target positions.
/// No object has this id. Operations that accept absent objects, notably
/// damage sources, must reject it explicitly. Total information helpers
/// can still turn a missing lookup into a value (the A1.5bo limitation).
/// Distinct from [`NULL_OBJECT_ID`], the for-each placeholder that
/// iteration fills in.
pub const ILLEGAL_TARGET_ID: ObjectId = ObjectId::MAX - 1;
/// The player counterpart of [`ILLEGAL_TARGET_ID`]: no seat has it.
pub const ILLEGAL_TARGET_PLAYER: crate::types::PlayerId = crate::types::PlayerId::MAX;

// =============================================================================
// ObjectArena
// =============================================================================

/// Every walk of the arena goes in ascending id order, whichever method
/// starts it (P.3). An object gets its id as it is made and a new one each
/// time it changes zones (CR 400.7), so that is the order in which things
/// got where they are. What a walk decides (the order targets are listed in,
/// or triggers put on the stack) must not depend on a hash.
///
/// An object stays in one slot for as long as it is here, and a slot is used
/// again once its object is gone. `slot_of` finds one object by its id: a
/// plain table with an entry for every id so far, because looking one
/// object up is what the engine does most (ids are given out in turn, so it
/// is a few kilobytes in a long game). The lists hold every id in order, and
/// each zone's, with the slot beside it, so a walk looks nothing up and
/// asking for a zone does not visit the objects of the others. All of it
/// follows every write through the arena's own mutators;
/// [`ObjectArena::get_mut`] must not change an object's zone or id.
///
/// Every mutating method counts the arena's version up before it writes,
/// except [`Self::tap`] and [`Self::untap`], which count only the tap
/// version, and only when the object's tapped status changes. An arena
/// made, cloned or deserialized takes a lineage no other arena has
/// ([`crate::char_cache::tick`]), so equal lineage and version mean equal
/// contents (the characteristics cache's key, [`crate::char_cache`]).
pub struct ObjectArena {
    slots: Vec<Option<GameObject>>,
    free: Vec<u32>,
    /// By id, [`NO_SLOT`] for an id with no object here.
    slot_of: Vec<u32>,
    order: Vec<Listed>,
    zones: HashMap<Zone, Vec<Listed>>,
    arrivals: Vec<ObjectId>,
    lineage: u64,
    version: u64,
    tap_version: u64,
}

const NO_SLOT: u32 = u32::MAX;

/// An object in one of the arena's lists: its id, and the slot it is in.
#[derive(Clone, Copy)]
struct Listed { id: ObjectId, slot: u32 }

impl Default for ObjectArena {
    fn default() -> Self {
        ObjectArena {
            slots: Vec::new(), free: Vec::new(), slot_of: Vec::new(),
            order: Vec::new(), zones: HashMap::default(), arrivals: Vec::new(),
            lineage: crate::char_cache::tick(), version: 0, tap_version: 0,
        }
    }
}

/// A clone takes a lineage of its own: its writes count from the same
/// version as the original's.
impl Clone for ObjectArena {
    fn clone(&self) -> Self {
        ObjectArena {
            slots: self.slots.clone(), free: self.free.clone(), slot_of: self.slot_of.clone(),
            order: self.order.clone(), zones: self.zones.clone(), arrivals: self.arrivals.clone(),
            lineage: crate::char_cache::tick(), version: self.version, tap_version: self.tap_version,
        }
    }
}

/// The objects alone, in id order: which slots they are in, and the empty
/// list of a zone that once held an object, would tell apart two arenas with
/// the same objects.
impl std::fmt::Debug for ObjectArena {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        struct InOrder<'a>(&'a ObjectArena);
        impl std::fmt::Debug for InOrder<'_> {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_map().entries(self.0.iter().map(|o| (o.id, o))).finish()
            }
        }
        f.debug_struct("ObjectArena").field("objects", &InOrder(self)).finish()
    }
}

impl Serialize for ObjectArena {
    fn serialize<S: serde::Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        struct InOrder<'a>(&'a ObjectArena);
        impl Serialize for InOrder<'_> {
            fn serialize<S: serde::Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
                ser.collect_map(self.0.iter().map(|o| (o.id, o)))
            }
        }
        #[derive(Serialize)]
        #[serde(rename = "ObjectArena")]
        struct Repr<'a> { objects: InOrder<'a> }
        Repr { objects: InOrder(self) }.serialize(ser)
    }
}

impl<'de> Deserialize<'de> for ObjectArena {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename = "ObjectArena")]
        struct Repr { objects: HashMap<ObjectId, GameObject> }
        let mut objects: Vec<GameObject> = Repr::deserialize(de)?.objects.into_values().collect();
        objects.sort_unstable_by_key(|o| o.id);
        let mut arena = ObjectArena::default();
        for obj in objects { arena.insert(obj); }
        Ok(arena)
    }
}

fn list(ids: &mut Vec<Listed>, one: Listed) {
    let at = ids.partition_point(|x| x.id < one.id);
    ids.insert(at, one);
}

fn unlist(ids: &mut Vec<Listed>, id: ObjectId) {
    let at = ids.binary_search_by_key(&id, |x| x.id).expect("ObjectArena: a list lost an object");
    ids.remove(at);
}

fn file_id(zones: &mut HashMap<Zone, Vec<Listed>>, zone: Zone, one: Listed) {
    list(zones.entry(zone).or_default(), one);
}

fn unfile_id(zones: &mut HashMap<Zone, Vec<Listed>>, zone: Zone, id: ObjectId) {
    unlist(zones.get_mut(&zone).expect("ObjectArena: zone index has no list for a filed object"), id);
}

impl ObjectArena {
    pub fn new() -> Self { Self::default() }

    pub fn len(&self) -> usize { self.order.len() }
    pub fn is_empty(&self) -> bool { self.order.is_empty() }
    pub fn contains(&self, id: ObjectId) -> bool { self.slot(id).is_some() }

    #[inline]
    fn slot(&self, id: ObjectId) -> Option<usize> {
        self.slot_of.get(id as usize).filter(|&&n| n != NO_SLOT).map(|&n| n as usize)
    }

    /// [`Self::get_mut`] without counting a version up.
    fn object_mut(&mut self, id: ObjectId) -> Option<&mut GameObject> {
        let slot = self.slot(id)?;
        self.slots[slot].as_mut()
    }

    pub fn get(&self, id: ObjectId) -> Option<&GameObject> {
        self.slot(id).and_then(|n| self.slots[n].as_ref())
    }
    /// A mutable borrow of one object. Never change its `zone` or `id`
    /// through it: use [`Self::set_zone`], or [`Self::remove`] and
    /// [`Self::insert`], which keep the zone index. Debug builds check the
    /// index against the objects on every read of it.
    pub fn get_mut(&mut self, id: ObjectId) -> Option<&mut GameObject> {
        self.version += 1;
        self.object_mut(id)
    }

    /// Tap `id` if it is untapped; `true` if it changed. Stamps only the
    /// tap version: use this, not [`Self::get_mut`], for a tap alone.
    pub fn tap(&mut self, id: ObjectId) -> bool {
        let changed = self.object_mut(id).is_some_and(|o| o.tap());
        if changed { self.tap_version += 1; }
        changed
    }

    /// Untap `id` if it is tapped; `true` if it changed. Stamps only the
    /// tap version.
    pub fn untap(&mut self, id: ObjectId) -> bool {
        let changed = self.object_mut(id).is_some_and(|o| o.untap());
        if changed { self.tap_version += 1; }
        changed
    }

    /// The arena's lineage and the version every write but a tap or untap
    /// counts up.
    pub fn version(&self) -> (u64, u64) { (self.lineage, self.version) }

    /// The version [`Self::tap`] and [`Self::untap`] move.
    pub fn tap_version(&self) -> u64 { self.tap_version }

    /// Move an object to `zone` in place, keeping its id and every other
    /// field (no CR 400.7 reset: that is
    /// [`crate::state::GameState::move_object_to_zone`]'s job).
    pub fn set_zone(&mut self, id: ObjectId, zone: Zone) {
        self.version += 1;
        let slot = self.slot(id).unwrap_or_else(|| panic!("ObjectArena::set_zone: no object {id}"));
        let obj = self.slots[slot].as_mut().expect("ObjectArena: an id leads to an empty slot");
        if obj.zone != zone {
            unfile_id(&mut self.zones, obj.zone, id);
            obj.zone = zone;
            file_id(&mut self.zones, zone, Listed { id, slot: slot as u32 });
        }
    }

    /// Insert an object. Returns its id for convenience; panics if an object
    /// with the same id already exists (a bug — ids should be monotonic).
    pub fn insert(&mut self, obj: GameObject) -> ObjectId {
        self.version += 1;
        let id = obj.id;
        let zone = obj.zone;
        if self.contains(id) {
            panic!("ObjectArena: duplicate ObjectId {id} inserted");
        }
        let slot = self.free.pop().unwrap_or_else(|| {
            self.slots.push(None);
            (self.slots.len() - 1) as u32
        });
        self.slots[slot as usize] = Some(obj);
        if self.slot_of.len() <= id as usize { self.slot_of.resize(id as usize + 1, NO_SLOT); }
        self.slot_of[id as usize] = slot;
        list(&mut self.order, Listed { id, slot });
        file_id(&mut self.zones, zone, Listed { id, slot });
        self.arrivals.push(id);
        id
    }

    /// The ids inserted since the last call, in the order they came; one may
    /// be gone again. Every object is here once before anything is taken:
    /// an arena read from a file lists all of its own.
    pub(crate) fn take_arrivals(&mut self) -> Vec<ObjectId> { std::mem::take(&mut self.arrivals) }

    pub fn remove(&mut self, id: ObjectId) -> Option<GameObject> {
        self.version += 1;
        let slot = self.slot(id)?;
        let obj = self.slots[slot].take().expect("ObjectArena: an id leads to an empty slot");
        self.slot_of[id as usize] = NO_SLOT;
        self.free.push(slot as u32);
        unlist(&mut self.order, id);
        unfile_id(&mut self.zones, obj.zone, id);
        Some(obj)
    }

    /// Every object, in id order.
    pub fn iter(&self) -> impl Iterator<Item = &GameObject> + '_ {
        self.listed(&self.order)
    }

    /// The objects of one of the lists.
    fn listed<'a>(&'a self, list: &'a [Listed]) -> impl Iterator<Item = &'a GameObject> + 'a {
        list.iter().map(|x| self.slots[x.slot as usize].as_ref().expect("ObjectArena: a list names an empty slot"))
    }

    /// Run `f` on every object, in id order, re-filing in the zone index any
    /// object whose zone `f` changed. `f` must not change an object's id
    /// (the arena finds it by that): re-id through [`Self::remove`] and
    /// [`Self::insert`].
    pub fn for_each_mut(&mut self, mut f: impl FnMut(&mut GameObject)) {
        self.version += 1;
        for &one in &self.order {
            let obj = self.slots[one.slot as usize].as_mut().expect("ObjectArena: a list names an empty slot");
            let zone = obj.zone;
            f(obj);
            assert_eq!(obj.id, one.id, "ObjectArena::for_each_mut: an object's id changed");
            if obj.zone != zone {
                unfile_id(&mut self.zones, zone, one.id);
                file_id(&mut self.zones, obj.zone, one);
            }
        }
    }

    /// Every id, ascending.
    pub fn ids(&self) -> impl Iterator<Item = ObjectId> + '_ {
        self.order.iter().map(|x| x.id)
    }

    /// The index's list for `zone`, checked in debug builds against the
    /// objects.
    fn zone_list(&self, zone: Zone) -> &[Listed] {
        let list = self.zones.get(&zone).map_or(&[][..], |v| v.as_slice());
        crate::diag::index_read(list.len());
        debug_assert!(
            list.is_sorted_by(|a, b| a.id < b.id)
                && list.iter().zip(self.listed(list)).all(|(x, o)| o.id == x.id && o.zone == zone)
                && self.iter().filter(|o| o.zone == zone).count() == list.len(),
            "ObjectArena: zone index for {zone:?} disagrees with the objects",
        );
        list
    }

    /// All objects currently in `zone`, in id order.
    pub fn objects_in_zone(&self, zone: Zone) -> impl Iterator<Item = &GameObject> + '_ {
        self.listed(self.zone_list(zone))
    }

    /// All objects in any zone of kind `kind` (e.g. "any graveyard"), in id
    /// order whichever player's zone each is in.
    pub fn objects_in_zone_kind(&self, kind: ZoneKind) -> impl Iterator<Item = &GameObject> + '_ {
        self.iter().filter(move |o| o.zone.kind() == kind)
    }

    /// All objects controlled by `player`, in id order.
    pub fn objects_controlled_by(&self, player: PlayerId) -> impl Iterator<Item = &GameObject> + '_ {
        self.iter().filter(move |o| o.controller == player)
    }

    /// Does `f` hold for any object in `zone`?
    pub fn any_in_zone(&self, zone: Zone, mut f: impl FnMut(&GameObject) -> bool) -> bool {
        self.objects_in_zone(zone).any(|o| f(o))
    }

    pub fn count_in_zone(&self, zone: Zone) -> usize {
        self.zone_list(zone).len()
    }

    /// The ids in a zone, ascending: those of [`Self::objects_in_zone`], for
    /// a caller that changes the state as it goes.
    pub fn ids_in_zone_sorted(&self, zone: Zone) -> Vec<ObjectId> {
        self.zone_list(zone).iter().map(|x| x.id).collect()
    }
}

// =============================================================================
// GameObject
// =============================================================================

/// How long a card may be played from exile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlayUntil {
    /// "You may play that card this turn."
    EndOfTurn,
    /// "Until the end of your next turn, you may play that card."
    EndOfYourNextTurn,
    /// "Until the beginning of your next upkeep, you may play that card."
    YourNextUpkeep,
    /// "Until your next end step, you may play it": this turn's, if it is
    /// yours and its end step is still to come.
    YourNextEndStep,
}

/// Leave for a card's owner to play it from exile. It is played by the usual
/// rules: at a time its type allows, for its costs, and a land for one of the
/// turn's land plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PlayFromExile {
    /// "Play" is to cast it, or to play it as a land (CR 601.1a); "cast" is
    /// not to play a land.
    pub lands: bool,
    pub until: PlayUntil,
    /// The number of the turn it was given in.
    pub since: u32,
    /// "You may play one of those cards": the cards with the same mark share
    /// one play, and playing one ends the leave for the others. The mark is
    /// the first of them, which no other group has.
    #[serde(default)]
    pub one_of: Option<ObjectId>,
}

impl PlayFromExile {
    /// "You may play that card", said in turn number `since`.
    pub fn new(until: PlayUntil, since: u32) -> Self {
        PlayFromExile { lands: true, until, since, one_of: None }
    }

    /// Does it end with turn number `turn`? `own` says that turn is the
    /// owner's.
    pub fn ends_with(self, turn: u32, own: bool) -> bool {
        match self.until {
            PlayUntil::EndOfTurn => true,
            PlayUntil::EndOfYourNextTurn => own && turn > self.since,
            PlayUntil::YourNextUpkeep | PlayUntil::YourNextEndStep => false,
        }
    }

    /// Does it end as `step` of its owner's turn begins?
    pub fn ends_before(self, step: crate::turn::Step) -> bool {
        match self.until {
            PlayUntil::YourNextUpkeep => step == crate::turn::Step::Upkeep,
            PlayUntil::YourNextEndStep => step == crate::turn::Step::End,
            PlayUntil::EndOfTurn | PlayUntil::EndOfYourNextTurn => false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GameObject {
    pub id: ObjectId,
    pub owner: PlayerId,
    pub controller: PlayerId,
    /// While a control-changing effect applies to this permanent, the player
    /// who controls it without one: whoever's control it entered under
    /// (CR 110.2). It goes back to them when the last such effect ends.
    /// `None` otherwise. Kept by [`crate::state::GameState::refresh_control`].
    #[serde(default)]
    pub(crate) base_controller: Option<PlayerId>,
    pub zone: Zone,
    /// Key into [`crate::registry::CardRegistry`]. The registry holds
    /// the printed card data (spell abilities, triggers, etc.). Real
    /// card definitions live in the `arcana-cards` catalog crate,
    /// which registers them against this same `CardRegistry` type.
    ///
    /// Set once, when the object is made. Turning a face up or down
    /// ([`Self::visible_face`], [`PermanentStatus::face_down`]) changes
    /// `characteristics`, a copy is an object of its own, and a sampled
    /// world replaces the object. Whatever gives an object another card must
    /// [`ObjectArena::remove`] and [`ObjectArena::insert`] it, or
    /// [`GameState::cache_entry_specs`](crate::state::GameState) does not see
    /// the card; debug builds check that on every step.
    pub card_id: CardId,
    /// Current computed characteristics (after the layer system applies, in
    /// the fully-implemented engine). For now, this is the base
    /// characteristics from the card registry, possibly modified.
    pub characteristics: Characteristics,
    pub counters: CounterMap,
    pub attachments: Vec<ObjectId>,
    pub attached_to: Option<ObjectId>,
    pub damage_marked: u32,
    /// CR 702.2b — set to `true` when a creature has been dealt any
    /// nonzero amount of damage by a source with Deathtouch since its
    /// damage was last cleared. Treated as lethal by the SBA regardless
    /// of total damage versus toughness. Cleared at cleanup alongside
    /// [`Self::damage_marked`].
    pub has_deathtouch_damage: bool,
    pub abilities: Vec<AbilityId>,
    pub status: PermanentStatus,
    /// CR 702.34a — Madness replacement marker. Set when the
    /// discard-to-madness-exile replacement routes the card to
    /// [`Zone::Exile`] instead of graveyard; cleared when the card
    /// leaves exile (madness cast succeeds, or some other effect
    /// moves it). While the flag is on, [`crate::legal_actions`]
    /// emits a [`CastModifier::Madness`] cast path for the object
    /// using its [`crate::effects::KeywordAbility::Madness`] cost.
    /// The flag does not migrate across zone-change re-ids — it
    /// only lives during the brief exile window between discard and
    /// cast/cleanup.
    pub madness_pending: bool,
    /// "Exiled until [jailer] leaves the battlefield" linkage
    /// (Oblivion Ring / Banishing Light templating, CR 603.6e one-
    /// ability form). Set on the EXILED object (post-move id) by
    /// [`crate::effects::Effect::ExileUntilSourceLeaves`], pointing
    /// at the jailer's battlefield id. When that permanent leaves the
    /// battlefield, [`crate::state::GameState::move_object_to_zone`]
    /// immediately returns every linked exile object to the
    /// battlefield under its owner's control (CR 610.3 — no stack).
    /// Zone-local: cleared by [`Self::reset_on_zone_change`], so a
    /// card that leaves exile by any other route sheds the link.
    /// The source whose linked ability exiled this card (CR 607): Spell
    /// Queller's exile, which its leave ability reads back. Unlike
    /// [`Self::exiled_with`], it never returns the card on its own when the
    /// source leaves. Zone-local: any later move clears it.
    #[serde(default)]
    pub linked_exile_source: Option<ObjectId>,
    pub exiled_with: Option<ObjectId>,
    /// CR 701.43a — the players who have exerted this permanent and whose
    /// next untap step has not come, one bit per player id: it won't
    /// untap during each of those steps. An exert is the exerting player's
    /// own effect. It ends in that player's next untap step whoever
    /// controls the permanent by then, one player's exert does not replace
    /// another's, and none stops an untap in another player's untap step
    /// or by an effect. A player exerting it again before then adds
    /// nothing (CR 701.43b). Read and written through
    /// [`Self::is_exerted_by`], [`Self::exerting_players`],
    /// [`Self::mark_exerted_by`] and [`Self::end_exert_of`]. A bit set
    /// and not a list, so that a game object stays as small and as cheap
    /// to copy as it was. Zone-local: a permanent that leaves is a new
    /// object.
    #[serde(default)]
    pub exerted_by: u16,
    /// CR 903.3 — the commander DESIGNATION. Never set by the 2-player
    /// engine paths today (commander games are future work); exists so
    /// Background statics ("Commander creatures you own have …") and
    /// [`crate::targets::ObjectFilter::commander_only`] can be wired
    /// faithfully now and light up when the format does. NOT cleared
    /// by zone changes — the designation follows the card everywhere
    /// (`reset_on_zone_change` deliberately leaves it).
    pub is_commander: bool,
    /// CR 712 — which printed face of a multi-face card this object
    /// is currently showing. `0` = front face (default, and the only
    /// state for single-face cards). `1` = back face — set during
    /// cast/play of an MDFC back face or a Transform back (CR 712.4 /
    /// CR 712.5) so activated-ability enumeration and face-gated
    /// characteristics agree about which face is live.
    ///
    /// Preserved across re-ids (zone changes) because
    /// `reset_on_zone_change` does not clear it; the zone-change
    /// machinery in [`crate::state::GameState::swap_to_zone_reid`]
    /// instead applies the CR 712.2b revert when leaving stack or
    /// battlefield, restoring front-face chars from
    /// [`Self::default_face_characteristics`] and zeroing this field.
    pub visible_face: u8,
    /// CR 712.2b — snapshot of the default-face characteristics taken
    /// at the moment an MDFC (or future Transform) back face is
    /// committed onto the object, so the zone-change machinery can
    /// restore them when the object leaves the stack or battlefield.
    /// `None` for single-face cards and for MDFCs that haven't yet
    /// been swapped to the back face. Preserved across re-ids while
    /// the object remains on stack or battlefield; cleared by the
    /// revert when the object moves to any other zone.
    pub default_face_characteristics: Option<Characteristics>,
    /// CR 712 — the back-face characteristics of a transforming
    /// double-faced card (layout "transform"), copied from the card
    /// definition's [`crate::registry::AlternateFace::Transform`] face
    /// when the object is instantiated. `None` for single-face cards,
    /// MDFC (whose back is cast, not transformed-into), tokens, and
    /// copies. [`crate::effects::Effect::Transform`] reads this to swap
    /// the live `characteristics` to the back face; the front-face
    /// snapshot it saves into [`Self::default_face_characteristics`]
    /// drives the swap back (and the CR 712.2b zone-leave revert).
    /// Preserved across re-ids (the field is intrinsic to the card).
    pub back_face_characteristics: Option<Characteristics>,
    /// CR 111 — is this object a token or the result of copying a
    /// permanent? Set by [`crate::effects::Effect::CreateToken`] and
    /// [`crate::effects::Effect::CopyPermanent`]; false for every
    /// normal card. Consulted by:
    /// - [`crate::targets::ObjectFilter::is_token`] for
    ///   "target nontoken" / "target token" filters.
    /// - The CR 704.5d state-based action that removes tokens from
    ///   the arena when they aren't on the battlefield.
    pub is_token: bool,
    /// CR 707.10a / CR 704.5e — is this object a copy of a spell on the
    /// stack? Distinct from `is_token` so CR 704.5d does not delete the copy
    /// while it lives on `Zone::Stack`. When a spell copy resolves to the
    /// battlefield it becomes a token (`is_token = true`, `is_spell_copy = false`,
    /// CR 707.10f); when it leaves the stack for any other zone (hand,
    /// graveyard, exile, library) it ceases to exist immediately.
    pub is_spell_copy: bool,
    /// For commodity tokens (Treasure / Clue / Food / …) minted by
    /// [`crate::effects::Effect::CreateCommodityToken`]: which kind. The token
    /// also has the kind's name and artifact type; "a Treasure" is matched by
    /// the type, not by this mark.
    pub commodity: Option<crate::effects::CommodityToken>,
    /// CR 715 — Adventure exile marker. Set when an Adventure spell
    /// (cast via [`crate::actions::CastModifier::Adventure`]) leaves
    /// the stack via resolution, counter, or fizzle — the card
    /// routes to [`Zone::Exile`] instead of graveyard and this flag
    /// opens the creature-cast window. While flagged,
    /// [`crate::legal_actions`] emits a
    /// [`crate::actions::CastModifier::AdventureCreature`] cast path
    /// for the object using its printed creature-face mana cost.
    /// The flag does not survive the re-id on the exile→stack (and
    /// subsequent stack→battlefield) moves, so the resulting
    /// battlefield creature is an ordinary object with no adventure
    /// residue.
    pub adventure_exile_pending: bool,
    /// Its owner may play it from [`Zone::Exile`], where an effect put it
    /// ([`crate::effects::Effect::ExileTopMayPlay`],
    /// [`crate::effects::Effect::ImpulseExile`]). It is cast as
    /// [`crate::actions::CastModifier::ImpulsePlay`] at its own cost, like
    /// [`Self::adventure_exile_pending`], or played as a land. The turn or the
    /// step it lasts until ends it, and the card stays in exile. Dropped on
    /// re-id, so a card that is played leaves clean.
    pub play_from_exile: Option<PlayFromExile>,
    /// Per-object activated abilities populated at object-creation time
    /// when the card isn't a registry-resident definition. Used by the
    /// token-mint path for commodity tokens (Treasure / Clue / Food /
    /// Powerstone) whose canonical activations need to be enumerated
    /// by [`crate::legal_actions`] alongside the registry-derived ones.
    /// Empty for registry-backed cards; their abilities live on the
    /// [`crate::registry::CardDefinition`] and are looked up by
    /// `card_id`.
    /// Skipped by serde — `ActivatedAbilityDef` carries fn-pointer
    /// effects that aren't serializable, same as `StackEntry::
    /// target_requirements`. A deserialized object comes back with
    /// this empty; commodity-token mid-game serialization is out of
    /// scope for Phase 2.
    #[serde(skip)]
    pub intrinsic_activated_abilities:
        Vec<crate::registry::ActivatedAbilityDef>,
    /// Triggered abilities GRANTED to this object at runtime
    /// (`Effect::GrantTriggeredAbility`) — "until end of turn, whenever
    /// ~ …". Scanned by the engine's trigger collection alongside the
    /// registry abilities; `EndOfTurn`-duration grants are dropped by
    /// `cleanup_step`. Zone-local: cleared on re-id like other granted
    /// state (a creature that leaves the battlefield sheds them).
    /// Skipped by serde — `TriggeredAbilityDef` carries fn-pointer
    /// effects (same rationale as `intrinsic_activated_abilities`).
    #[serde(skip)]
    pub granted_triggered_abilities:
        Vec<crate::triggers::GrantedTrigger>,
    /// CR 702.43a — set of colors of mana spent to cast the spell that
    /// became this permanent. Written by
    /// [`crate::state::GameState::finalize_resolved_spell`] from the
    /// resolving [`crate::stack::StackEntry::colors_spent`] just before
    /// the ETB hook runs, so Sunburst's enters-with-counters branch
    /// reads the right count. Empty (colorless) for permanents that
    /// entered without being cast (tokens, blink, reanimation) — which
    /// is the correct Sunburst result there: no mana was spent.
    /// Cleared by [`Self::reset_on_zone_change`]: a fresh re-id'd
    /// object spent no mana until a cast says otherwise.
    pub colors_paid: ColorSet,
    /// The color chosen for this permanent as it entered ("As this creature
    /// enters, choose a color", [`crate::registry::EntersWithSpec::ChooseColor`]).
    /// Read by [`crate::effects::ProtectionQuality::ChosenColor`], and by an
    /// ability whose cost sacrificed the permanent through its last known
    /// information. Not a copiable value (CR 707.2). Cleared by
    /// [`Self::reset_on_zone_change`]: a new object has a new choice.
    #[serde(default)]
    pub chosen_color: Option<Color>,
    /// This spell was kicked (CR 702.33d). Written when the spell is cast,
    /// beside [`crate::stack::StackEntry::kicked`], so that the fact
    /// outlives the stack entry: a spell that is countered leaves its
    /// object behind as last known information under its stack id, and
    /// "when you cast this spell, if it was kicked" still reads it there.
    /// Read it with [`crate::state::GameState::spell_was_kicked`]. Cleared
    /// by [`Self::reset_on_zone_change`], and written again on the permanent
    /// the spell becomes, whose abilities can ask about it (CR 400.7d). Not
    /// a copiable value: a copy of a kicked permanent was not kicked.
    #[serde(default)]
    pub kicked: bool,
    /// CR 613.7 — this permanent's timestamp, from the shared clock
    /// ([`crate::state::GameState::next_timestamp`]). Given when it enters
    /// the battlefield (613.7d) and again each time an Aura or Equipment
    /// becomes attached (613.7e); a control change or a recheck of its
    /// statics leaves it alone. The effects of its printed static
    /// abilities take this timestamp (613.7a). Zero off the battlefield.
    #[serde(default)]
    pub timestamp: u64,
}

impl GameObject {
    /// Construct a new object. `controller` defaults to `owner`; change it
    /// explicitly for effects that move control (Threaten, Control Magic).
    pub fn new(
        id: ObjectId,
        owner: PlayerId,
        zone: Zone,
        card_id: CardId,
        characteristics: Characteristics,
    ) -> Self {
        Self {
            id,
            owner,
            controller: owner,
            base_controller: None,
            zone,
            card_id,
            characteristics,
            counters: CounterMap::default(),
            attachments: Vec::new(),
            attached_to: None,
            damage_marked: 0,
            has_deathtouch_damage: false,
            abilities: Vec::new(),
            status: PermanentStatus::default(),
            madness_pending: false,
            exiled_with: None,
            linked_exile_source: None,
            exerted_by: 0,
            is_commander: false,
            adventure_exile_pending: false,
            play_from_exile: None,
            visible_face: 0,
            default_face_characteristics: None,
            back_face_characteristics: None,
            is_token: false,
            is_spell_copy: false,
            commodity: None,
            colors_paid: ColorSet::new(),
            chosen_color: None,
            kicked: false,
            timestamp: 0,
            intrinsic_activated_abilities: Vec::new(),
            granted_triggered_abilities: Vec::new(),
        }
    }

    // --- Type-line queries (forwarded to characteristics for ergonomics) ---

    /// Is `player`'s exert of this permanent still pending (CR 701.43a)?
    pub fn is_exerted_by(&self, player: PlayerId) -> bool {
        player < Self::MAX_EXERTING_PLAYERS && self.exerted_by & (1 << player) != 0
    }

    /// The players whose exert of this permanent is still pending, in
    /// player order.
    pub fn exerting_players(&self) -> Vec<PlayerId> {
        (0..Self::MAX_EXERTING_PLAYERS).filter(|p| self.is_exerted_by(*p)).collect()
    }

    /// Record `player`'s exert. Player ids past the mark's width are a
    /// programmer bug: the engine seats far fewer.
    pub fn mark_exerted_by(&mut self, player: PlayerId) {
        assert!(player < Self::MAX_EXERTING_PLAYERS,
            "mark_exerted_by: player {player} is past the exert mark's {} players",
            Self::MAX_EXERTING_PLAYERS);
        self.exerted_by |= 1 << player;
    }

    /// End `player`'s exert, leaving every other player's in place.
    pub fn end_exert_of(&mut self, player: PlayerId) {
        if player < Self::MAX_EXERTING_PLAYERS {
            self.exerted_by &= !(1 << player);
        }
    }

    /// The player ids [`Self::exerted_by`] has a bit for.
    pub const MAX_EXERTING_PLAYERS: PlayerId = 16;

    pub fn is_creature(&self)       -> bool { self.characteristics.types.is_creature() }
    pub fn is_land(&self)           -> bool { self.characteristics.types.is_land() }
    pub fn is_artifact(&self)       -> bool { self.characteristics.types.is_artifact() }
    pub fn is_enchantment(&self)    -> bool { self.characteristics.types.is_enchantment() }
    pub fn is_planeswalker(&self)   -> bool { self.characteristics.types.is_planeswalker() }
    pub fn is_instant(&self)        -> bool { self.characteristics.types.is_instant() }
    pub fn is_sorcery(&self)        -> bool { self.characteristics.types.is_sorcery() }
    pub fn is_spell(&self)          -> bool { self.characteristics.types.is_spell() }

    /// On the battlefield and of a permanent type. Per CR 110.1, "permanent"
    /// refers to cards/tokens on the battlefield specifically.
    pub fn is_permanent_on_battlefield(&self) -> bool {
        self.zone.is_battlefield() && self.characteristics.types.is_permanent()
    }

    // --- Tapped status ------------------------------------------------------

    pub fn is_tapped(&self) -> bool { self.status.tapped }

    /// Tap this object. Returns `true` if the state changed, `false` if it
    /// was already tapped.
    pub fn tap(&mut self) -> bool {
        if self.status.tapped { false } else { self.status.tapped = true; true }
    }

    /// Untap this object. Returns `true` if the state changed.
    pub fn untap(&mut self) -> bool {
        if !self.status.tapped { false } else { self.status.tapped = false; true }
    }

    // --- Counters -----------------------------------------------------------

    pub fn count_counters(&self, kind: CounterKind) -> u32 {
        self.counters.get(&kind).copied().unwrap_or(0)
    }

    pub fn has_counter(&self, kind: CounterKind) -> bool {
        self.count_counters(kind) > 0
    }

    /// Is what this object keeps as counters of `kind` its level as a Class?
    /// A level is a designation and not a counter (CR 717.2b, 717.4), so
    /// nothing that counts, adds, multiplies or removes counters is about it.
    pub fn is_class_level(&self, kind: CounterKind) -> bool {
        kind == CounterKind::Level && self.characteristics.is_class
    }

    /// The level of this object as a Class: 1 if it has none (CR 717.2d).
    pub fn class_level(&self) -> u32 {
        self.count_counters(CounterKind::Level).max(1)
    }

    /// Is there a counter of any kind on this object?
    pub fn has_any_counter(&self) -> bool {
        self.counters.iter().any(|(&kind, &n)| n > 0 && !self.is_class_level(kind))
    }

    /// Add `count` counters of `kind`. No-op if `count == 0`.
    pub fn add_counters(&mut self, kind: CounterKind, count: u32) {
        if count == 0 { return; }
        *self.counters.entry(kind).or_insert(0) += count;
    }

    /// Remove up to `count` counters of `kind`. Returns the number actually
    /// removed, capped at the current count. The entry is evicted when its
    /// count drops to zero. A Class's level stays as it is.
    pub fn remove_counters(&mut self, kind: CounterKind, count: u32) -> u32 {
        if count == 0 || self.is_class_level(kind) { return 0; }
        match self.counters.get_mut(&kind) {
            Some(n) => {
                let removed = (*n).min(count);
                *n -= removed;
                if *n == 0 { self.counters.remove(&kind); }
                removed
            }
            None => 0,
        }
    }

    /// Annihilate matching +1/+1 and -1/-1 counters (CR 704.5p). Returns the
    /// number annihilated of each. Called by the SBA check.
    pub fn annihilate_pt_counters(&mut self) -> u32 {
        let plus  = self.count_counters(CounterKind::PlusOnePlusOne);
        let minus = self.count_counters(CounterKind::MinusOneMinusOne);
        let pairs = plus.min(minus);
        if pairs > 0 {
            self.remove_counters(CounterKind::PlusOnePlusOne, pairs);
            self.remove_counters(CounterKind::MinusOneMinusOne, pairs);
        }
        pairs
    }

    // --- Damage -------------------------------------------------------------

    pub fn mark_damage(&mut self, amount: u32) {
        self.damage_marked = self.damage_marked.saturating_add(amount);
    }

    pub fn clear_damage(&mut self) {
        self.damage_marked = 0;
        self.has_deathtouch_damage = false;
    }

    // --- Raw P/T (counter arithmetic only; NOT the layer-system answer) -----
    //
    // These helpers are deliberately narrow and ugly-named. They apply
    // layer 7d (P/T counters) to the object's stored base characteristics
    // and nothing else. The full answer to "what is this creature's power
    // right now" requires the layer system (CR 613) and access to other
    // objects (Glorious Anthem, Humility, opponent auras, etc.), which is
    // the responsibility of `GameState::computed_power` in `layers.rs`.
    //
    // Use `raw_*_with_counters` only when you explicitly want counter math
    // on an object in isolation — typically in tests or in the SBA when
    // the layer system has already baked its result into `characteristics`.

    /// Base power plus the net of +1/+1 and -1/-1 counters. Returns `None`
    /// if the object has no base power (i.e. isn't a creature) or its base
    /// P uses `*` without a provided `star_value`.
    pub fn raw_power_with_counters(&self, star_value: Option<i32>) -> Option<i32> {
        let base = self.characteristics.power?.resolve(star_value)?;
        Some(base + self.pt_counter_adjustment())
    }

    /// Base toughness plus the net of +1/+1 and -1/-1 counters. See
    /// [`raw_power_with_counters`](Self::raw_power_with_counters) for the
    /// caveats — this is NOT the full layer-system answer.
    pub fn raw_toughness_with_counters(&self, star_value: Option<i32>) -> Option<i32> {
        let base = self.characteristics.toughness?.resolve(star_value)?;
        Some(base + self.pt_counter_adjustment())
    }

    /// Net P/T swing from +1/+1 and -1/-1 counters. Equivalent under
    /// annihilation (either order of arithmetic gives the same sum).
    fn pt_counter_adjustment(&self) -> i32 {
        let plus  = self.count_counters(CounterKind::PlusOnePlusOne) as i32;
        let minus = self.count_counters(CounterKind::MinusOneMinusOne) as i32;
        plus - minus
    }

    /// CR 704.5g predicate using raw (counter-only) toughness. The SBA in
    /// Phase 1 can use this; once the layer system lands, the SBA will
    /// instead call a state-level helper that knows about Humility etc.
    ///
    /// Returns `false` when toughness is 0 or negative — that's CR 704.5f
    /// territory (separate SBA).
    pub fn has_raw_lethal_damage(&self) -> bool {
        match self.raw_toughness_with_counters(None) {
            Some(t) if t > 0 => self.damage_marked as i32 >= t,
            _ => false,
        }
    }

    // --- Attachment ---------------------------------------------------------

    pub fn is_attached(&self) -> bool { self.attached_to.is_some() }

    /// Attach this object to `target`. Does not update `target.attachments`
    /// — that's the caller's responsibility (usually a state-level helper
    /// that maintains both sides of the relationship).
    pub fn attach_to(&mut self, target: ObjectId) {
        self.attached_to = Some(target);
    }

    pub fn detach(&mut self) { self.attached_to = None; }

    /// Show the back face of a transforming double-faced card that is front
    /// face up (CR 712). `false`, and nothing changes, if there is none.
    pub(crate) fn show_back_face(&mut self) -> bool {
        debug_assert_eq!(self.visible_face, 0, "already back face up");
        let Some(back) = self.back_face_characteristics.clone() else { return false };
        let front = std::mem::replace(&mut self.characteristics, back);
        self.default_face_characteristics = Some(front);
        self.visible_face = 1;
        self.status.transformed = true;
        true
    }

    /// Reset per-zone transient fields when this object changes zones
    /// (CR 400.7). Called by the zone-transition helper.
    pub fn reset_on_zone_change(&mut self) {
        self.counters.clear();
        self.attachments.clear();
        self.attached_to = None;
        self.damage_marked = 0;
        self.has_deathtouch_damage = false;
        self.status = PermanentStatus::default();
        // Madness marker is a single-use zone-specific flag (CR
        // 702.34a). It's set in exile when the discard-replacement
        // fires; leaving exile (via madness cast, cleanup, or any
        // other effect) drops the flag. The re-id on zone change
        // then gives the downstream zone a clean object.
        self.madness_pending = false;
        // O-ring linkage is zone-local for the same reason: it's set
        // on the freshly-exiled object AFTER the move, and any later
        // zone change (return, recursion, cast-from-exile) sheds it.
        self.exiled_with = None;
        self.linked_exile_source = None;
        self.exerted_by = 0;
        // Adventure-exile marker is similarly zone-local (CR 715):
        // set when an Adventure spell leaves the stack to exile,
        // cleared the moment the card moves anywhere (creature
        // cast, effect-driven exile, cleanup). Dropping it on re-id
        // keeps the post-exile object from carrying stale adventure
        // residue into the battlefield.
        self.adventure_exile_pending = false;
        // Leave to play it from exile is likewise zone-local: dropping it on
        // re-id keeps a played card from carrying it onward.
        self.play_from_exile = None;
        // Granted triggered abilities are zone-local — a creature that
        // changes zones sheds runtime grants (CR 603.2e / 611.2g).
        self.granted_triggered_abilities.clear();
        // CR 702.43a — "mana spent" is per-cast. A permanent that
        // changes zones and comes back was not cast across that move,
        // so the spent-colors record must not survive the re-id. The
        // cast path re-stamps this in `finalize_resolved_spell`.
        self.colors_paid = ColorSet::new();
        // The color was chosen for the old object (CR 400.7, 607.2d).
        self.chosen_color = None;
        // Kicked is a fact about one spell (CR 702.33d). The entry writes it
        // again on the permanent a kicked spell becomes.
        self.kicked = false;
        // Control-changing effects applied to the old object only.
        self.base_controller = None;
        // A new object has no timestamp until it enters the battlefield.
        self.timestamp = 0;
    }
}

// =============================================================================
// Characteristics
// =============================================================================

/// Computed characteristics of an object. For cards, this is populated from
/// the card registry's `base_characteristics` and then modified by the layer
/// system. For tokens, this is assembled from the `TokenDefinition` when the
/// token is created.
/// A static restriction on when players may cast spells, imposed by a
/// permanent while it is on the battlefield. See
/// [`Characteristics::cast_timing`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CastTimingRestriction {
    /// "Each opponent can cast spells only any time they could cast a
    /// sorcery." (Teferi, Time Raveler.) Opponents of the permanent's
    /// current controller.
    OpponentsSorceryTiming,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Characteristics {
    pub name: SmallString,
    pub mana_cost: Option<ManaCost>,
    pub colors: ColorSet,
    pub types: TypeLine,
    pub subtypes: SubtypeSet,
    pub supertypes: SupertypeSet,
    pub power: Option<PtValue>,      // None for non-creatures
    pub toughness: Option<PtValue>,  // None for non-creatures
    pub loyalty: Option<i32>,        // Some for planeswalkers
    pub abilities_text: Vec<AbilityId>,
    /// Keyword abilities printed on the card (or granted by copy/text-change
    /// effects in higher layers). Keywords granted by Layer 6 continuous
    /// effects (`GrantKeywordTarget`) are folded in during
    /// [`crate::state::GameState::compute_characteristics`] — this base
    /// field holds only the characteristics' inherent set.
    pub keywords: Vec<crate::effects::KeywordAbility>,
    /// CR 704.5n distinguisher — true iff this object's subtypes
    /// include "Aura". Set at [`crate::registry::CardRegistry::register`]
    /// time by looking up the interned "Aura" SmallString in
    /// [`Self::subtypes`]; lets the SBA loop identify Auras without
    /// needing registry/interner access. Layer-effect subtype grants
    /// (rare; no Phase 2 card exercises them) don't yet flip this
    /// flag — that's a separate concern once an actual card forces it.
    #[serde(default)]
    pub is_aura: bool,
    /// CR 704.5r distinguisher — true iff this object's subtypes
    /// include "Fortification". Synthesized alongside [`Self::is_aura`]
    /// so the SBA loop can tell an illegally-attached Fortification
    /// (must be on a land) apart from an illegally-attached Equipment
    /// (must be on a creature) without walking the interner.
    #[serde(default)]
    pub is_fortification: bool,
    /// Do this object's subtypes include "Class"? Set by
    /// [`crate::registry::CardRegistry::register`] like [`Self::is_aura`].
    /// Its level is kept as [`CounterKind::Level`], but is no counter: see
    /// [`GameObject::is_class_level`].
    #[serde(default)]
    pub is_class: bool,
    /// CR 715.2d — a Saga's final chapter number: the greatest among the
    /// chapter abilities this face has. `None` for a face that is no Saga or
    /// has none. Set by [`crate::registry::CardRegistry::register`] on each
    /// face, so that the engine can ask "is this a Saga with a chapter
    /// ability" without the registry: for the lore counter each turn
    /// (CR 715.3c) and the sacrifice (CR 715.4, 704.5s).
    #[serde(default)]
    pub saga_final_chapter: Option<u32>,
    /// CR 702.73a — "this is every creature type" (Changeling CDA;
    /// also set by Layer-4 grants like Runed Stalactite's "equipped
    /// creature is every creature type"). Folded into computed
    /// characteristics by the layer system; a subtype filter reads a
    /// flagged object as having each creature type and no other subtype
    /// it does not itself have.
    #[serde(default)]
    pub every_creature_type: bool,
    /// Has an effect taken the object's printed abilities (CR 305.7: a land
    /// whose land types are set)? Set by the layers, never on a card's own
    /// characteristics; ask [`crate::state::GameState::has_printed_abilities`].
    #[serde(default)]
    pub lost_printed_abilities: bool,
    /// A static restriction on when other players may cast spells while
    /// this permanent is on the battlefield (CR 601.3e) — Teferi, Time
    /// Raveler. Read from game state by every cast path, so the effects
    /// that cast a card mid-resolution observe it too. `None` for the
    /// vast majority. Set through `CardDefinition::with_cast_timing`.
    #[serde(default)]
    pub cast_timing: Option<CastTimingRestriction>,
    /// CR 701.5f — "This spell can't be countered." A static ability of
    /// the spell that functions on the stack; the spell's characteristics
    /// carry the flag onto its [`crate::stack::StackEntry`], where the
    /// counter path reads it (an effect that tries to counter the spell
    /// simply does nothing). Set at register time on cards whose oracle
    /// text says so. Does NOT prevent the CR 608.2b "countered by the
    /// game rules" SBA (all targets illegal) — that isn't a counter
    /// effect. The "spells you control can't be countered" battlefield
    /// static (Vexing Shusher-class) is a separate, future concern.
    #[serde(default)]
    pub cant_be_countered: bool,
    /// The printed static abilities of this object (CR 604), installed by
    /// the engine as the permanent enters the battlefield (A1.5br). They
    /// are part of the copiable values, so a copy of the permanent and a
    /// token made from a definition carry them without a registry lookup;
    /// a face-down permanent's replaced characteristics have none. `None`
    /// for the vast majority. Set through `CardDefinition::with_static`
    /// and `TokenDefinition::with_static`. Skipped by serde: the effects
    /// can carry fn pointers, as `intrinsic_activated_abilities` does.
    /// One thin pointer: every object holds several of these blocks, and
    /// the field's width is paid on each of them (see the br cost probe).
    #[serde(skip)]
    pub static_abilities: Option<std::sync::Arc<Vec<crate::layers::StaticAbilityDef>>>,
    /// The enchant ability of an Aura (CR 702.5a): what it can be attached
    /// to, and so what it stays on (CR 704.5m). Set at register time from
    /// `CardDefinition::with_enchant`, on every face that is an Aura, so that
    /// the check needs no registry; a copy carries it with the rest of the
    /// copiable values. `None` for what is no Aura, and for an Aura face
    /// registered without one, which may then be attached to any permanent.
    /// Skipped by serde and one thin pointer, for the reasons above.
    #[serde(skip)]
    pub enchant: Option<std::sync::Arc<crate::targets::TargetRequirement>>,
}

impl Characteristics {
    /// An effect takes the object's printed abilities: its keywords go, and
    /// the mark tells those who read the others from its definition.
    pub(crate) fn lose_printed_abilities(&mut self) {
        self.keywords.clear();
        self.lost_printed_abilities = true;
    }

    pub fn is_permanent(&self) -> bool { self.types.is_permanent() }
    pub fn is_creature(&self)  -> bool { self.types.is_creature() }
    pub fn is_land(&self)      -> bool { self.types.is_land() }
    pub fn is_instant(&self)   -> bool { self.types.is_instant() }
    pub fn is_sorcery(&self)   -> bool { self.types.is_sorcery() }
    pub fn is_spell(&self)     -> bool { self.types.is_spell() }

    /// Printed mana value (CR 202.3). Zero for cards with no mana cost
    /// (tokens, most lands).
    pub fn mana_value(&self) -> u32 {
        self.mana_cost.as_ref().map_or(0, |c| c.mana_value())
    }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mana::ManaCost;
    use crate::types::{Color, StringInterner};

    fn plain(id: ObjectId, zone: Zone) -> GameObject {
        GameObject::new(id, 0, zone, 1, Characteristics::default())
    }

    #[test]
    fn zone_index_follows_every_arena_mutator() {
        let mut a = ObjectArena::new();
        for (id, zone) in [(5, Zone::Battlefield), (2, Zone::Battlefield), (9, Zone::Hand(0)),
                           (7, Zone::Battlefield), (3, Zone::Hand(0)), (4, Zone::Library(1))] {
            a.insert(plain(id, zone));
        }
        assert_eq!(a.ids_in_zone_sorted(Zone::Battlefield), vec![2, 5, 7]);
        assert_eq!(a.ids_in_zone_sorted(Zone::Hand(0)), vec![3, 9]);
        assert_eq!(a.count_in_zone(Zone::Library(1)), 1);
        assert_eq!(a.count_in_zone(Zone::Exile), 0);
        assert!(a.ids_in_zone_sorted(Zone::Hand(1)).is_empty());

        a.remove(5);
        a.set_zone(9, Zone::Battlefield);
        a.set_zone(2, Zone::Battlefield); // no move
        assert_eq!(a.ids_in_zone_sorted(Zone::Battlefield), vec![2, 7, 9]);
        assert_eq!(a.ids_in_zone_sorted(Zone::Hand(0)), vec![3]);
        assert!(a.any_in_zone(Zone::Battlefield, |o| o.id == 7));
        assert!(!a.any_in_zone(Zone::Battlefield, |o| o.id == 3), "3 is in the hand");
        assert!(!a.any_in_zone(Zone::Exile, |_| true), "nothing is in exile");

        a.for_each_mut(|o| if o.id == 3 { o.zone = Zone::Exile; });
        assert_eq!(a.ids_in_zone_sorted(Zone::Exile), vec![3]);
        assert_eq!(a.count_in_zone(Zone::Hand(0)), 0);

        let mut o = a.remove(7).unwrap();
        o.id = 11;
        o.zone = Zone::Graveyard(0);
        a.insert(o);
        assert_eq!(a.ids_in_zone_sorted(Zone::Battlefield), vec![2, 9]);
        assert_eq!(a.ids_in_zone_sorted(Zone::Graveyard(0)), vec![11]);

        // A clone carries the index; a serde round trip rebuilds it.
        let c = a.clone();
        assert_eq!(c.ids_in_zone_sorted(Zone::Battlefield), vec![2, 9]);
        let back: ObjectArena = serde_json::from_str(&serde_json::to_string(&a).unwrap()).unwrap();
        for zone in [Zone::Battlefield, Zone::Hand(0), Zone::Library(1), Zone::Exile, Zone::Graveyard(0)] {
            assert_eq!(back.ids_in_zone_sorted(zone), a.ids_in_zone_sorted(zone), "{zone:?}");
        }
        // The serialized form is the map alone, as before the index.
        let v: serde_json::Value = serde_json::to_value(&a).unwrap();
        assert_eq!(v.as_object().unwrap().keys().collect::<Vec<_>>(), vec!["objects"]);
    }

    /// Whatever starts a walk, it goes in id order, whatever the order the
    /// objects came in and whatever has happened to them since.
    #[test]
    fn every_walk_goes_in_id_order() {
        let mut a = ObjectArena::new();
        let zones = [Zone::Battlefield, Zone::Graveyard(1), Zone::Hand(0), Zone::Graveyard(0), Zone::Battlefield];
        for n in 0..40 {
            let mut o = plain(1 + n * 17 % 41, zones[n as usize % zones.len()]);
            o.controller = (n % 2) as PlayerId;
            a.insert(o);
        }
        for id in [4, 40, 17] { a.remove(id); }
        for id in [30, 9, 21] { a.set_zone(id, Zone::Battlefield); }
        a.for_each_mut(|o| if o.id % 7 == 0 { o.zone = Zone::Exile; });

        let read: ObjectArena = serde_json::from_str(&serde_json::to_string(&a).unwrap()).unwrap();
        for a in [&a, &a.clone(), &read] {
            let mut all: Vec<ObjectId> = a.slots.iter().flatten().map(|o| o.id).collect();
            all.sort_unstable();
            let ids = |walk: &mut dyn Iterator<Item = &GameObject>| walk.map(|o| o.id).collect::<Vec<_>>();
            let of = |keep: &dyn Fn(&GameObject) -> bool| -> Vec<ObjectId> {
                all.iter().copied().filter(|&id| keep(a.get(id).unwrap())).collect()
            };
            assert_eq!(a.ids().collect::<Vec<_>>(), all);
            assert_eq!(ids(&mut a.iter()), all);
            for zone in [Zone::Battlefield, Zone::Hand(0), Zone::Exile, Zone::Graveyard(0), Zone::Graveyard(1)] {
                let expected = of(&|o| o.zone == zone);
                assert!(expected.len() > 1, "{zone:?} has an order to keep");
                assert_eq!(ids(&mut a.objects_in_zone(zone)), expected, "{zone:?}");
                assert_eq!(a.ids_in_zone_sorted(zone), expected, "{zone:?}");
            }
            assert_eq!(ids(&mut a.objects_in_zone_kind(ZoneKind::Graveyard)), of(&|o| o.zone.is_graveyard()));
            assert_eq!(ids(&mut a.objects_controlled_by(1)), of(&|o| o.controller == 1));
            let mut seen = Vec::new();
            a.clone().for_each_mut(|o| seen.push(o.id));
            assert_eq!(seen, all);
        }
    }

    #[test]
    fn arena_debug_prints_the_objects_alone() {
        let mut a = ObjectArena::new();
        a.insert(plain(1, Zone::Battlefield));
        let mut b = a.clone();
        b.insert(plain(2, Zone::Exile));
        b.remove(2);
        assert_eq!(format!("{a:?}"), format!("{b:?}"));
        assert!(!format!("{a:?}").contains("zones"));
    }

    #[test]
    #[should_panic(expected = "an object's id changed")]
    fn for_each_mut_refuses_a_re_id() {
        let mut a = ObjectArena::new();
        a.insert(plain(1, Zone::Battlefield));
        a.for_each_mut(|o| o.id = 2);
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "zone index for Exile disagrees")]
    fn zone_index_check_catches_a_write_around_the_arena() {
        let mut a = ObjectArena::new();
        a.insert(plain(1, Zone::Battlefield));
        a.get_mut(1).unwrap().zone = Zone::Exile;
        a.count_in_zone(Zone::Exile);
    }

    /// Build a vanilla creature's `Characteristics`, interning "Test Bear"
    /// and its subtype into `interner`. Tests that need to assert on names
    /// should use this directly with their own interner.
    fn vanilla_creature(
        interner: &mut StringInterner,
        power: i32,
        toughness: i32,
    ) -> Characteristics {
        Characteristics {
            name: interner.intern("Test Bear"),
            mana_cost: Some(ManaCost::parse("{1}{G}").unwrap()),
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            subtypes: SubtypeSet::from_names(interner, ["Bear"]),
            supertypes: SupertypeSet::default(),
            power: Some(PtValue::Fixed(power)),
            toughness: Some(PtValue::Fixed(toughness)),
            loyalty: None,
            abilities_text: vec![],
            keywords: vec![],
            is_aura: false,
            is_fortification: false,
            is_class: false,
            saga_final_chapter: None,
            every_creature_type: false,
            lost_printed_abilities: false,
            cant_be_countered: false,
            cast_timing: None,
            static_abilities: None,
            enchant: None,
        }
    }

    /// Convenience: build a creature object with a fresh disposable
    /// interner. The interner is discarded afterwards — fine for tests
    /// that don't assert on names. Tests that *do* want to look up names
    /// on the resulting object should call `vanilla_creature` directly
    /// with their own interner and pass it to `GameObject::new`.
    fn make_creature(id: ObjectId, zone: Zone, power: i32, toughness: i32) -> GameObject {
        let mut interner = StringInterner::new();
        GameObject::new(
            id, /*owner=*/ 0, zone, /*card_id=*/ 1,
            vanilla_creature(&mut interner, power, toughness),
        )
    }

    // --- ObjectArena basics --------------------------------------------------

    #[test]
    fn arena_starts_empty() {
        let a = ObjectArena::new();
        assert!(a.is_empty());
        assert_eq!(a.len(), 0);
    }

    #[test]
    fn arena_insert_and_get() {
        let mut a = ObjectArena::new();
        let obj = make_creature(1, Zone::Battlefield, 2, 2);
        let id = a.insert(obj);
        assert_eq!(id, 1);
        assert_eq!(a.len(), 1);
        assert!(a.contains(1));
        assert_eq!(a.get(1).unwrap().id, 1);
        assert!(a.get(999).is_none());
    }

    #[test]
    fn arena_remove_returns_object_and_decrements_len() {
        let mut a = ObjectArena::new();
        a.insert(make_creature(7, Zone::Battlefield, 2, 2));
        let removed = a.remove(7).expect("should exist");
        assert_eq!(removed.id, 7);
        assert!(!a.contains(7));
        assert_eq!(a.len(), 0);
        assert!(a.remove(7).is_none());
    }

    #[test]
    #[should_panic(expected = "duplicate ObjectId")]
    fn arena_duplicate_insert_panics() {
        let mut a = ObjectArena::new();
        a.insert(make_creature(1, Zone::Battlefield, 2, 2));
        a.insert(make_creature(1, Zone::Hand(0), 3, 3));
    }

    #[test]
    fn arena_get_mut_allows_mutation() {
        let mut a = ObjectArena::new();
        a.insert(make_creature(1, Zone::Battlefield, 2, 2));
        a.get_mut(1).unwrap().tap();
        assert!(a.get(1).unwrap().is_tapped());
    }

    #[test]
    fn arena_iter_returns_all() {
        let mut a = ObjectArena::new();
        a.insert(make_creature(1, Zone::Battlefield, 2, 2));
        a.insert(make_creature(2, Zone::Hand(0), 3, 3));
        a.insert(make_creature(3, Zone::Graveyard(0), 1, 1));
        let ids: crate::collections::HashSet<_> = a.iter().map(|o| o.id).collect();
        assert_eq!(ids, [1, 2, 3].iter().copied().collect());
    }

    #[test]
    fn arena_zone_filters() {
        let mut a = ObjectArena::new();
        a.insert(make_creature(1, Zone::Battlefield, 2, 2));
        a.insert(make_creature(2, Zone::Battlefield, 3, 3));
        a.insert(make_creature(3, Zone::Hand(0), 1, 1));
        a.insert(make_creature(4, Zone::Graveyard(0), 0, 0));
        a.insert(make_creature(5, Zone::Graveyard(1), 0, 0));

        assert_eq!(a.count_in_zone(Zone::Battlefield), 2);
        assert_eq!(a.count_in_zone(Zone::Hand(0)), 1);

        // "any graveyard"
        let in_any_gy: Vec<_> = a.objects_in_zone_kind(ZoneKind::Graveyard)
            .map(|o| o.id).collect();
        assert_eq!(in_any_gy.len(), 2);
    }

    #[test]
    fn arena_controlled_by_filter() {
        let mut a = ObjectArena::new();
        let mut c1 = make_creature(1, Zone::Battlefield, 2, 2);
        c1.controller = 0;
        a.insert(c1);
        let mut c2 = make_creature(2, Zone::Battlefield, 3, 3);
        c2.controller = 1;
        a.insert(c2);

        let p0: Vec<_> = a.objects_controlled_by(0).map(|o| o.id).collect();
        let p1: Vec<_> = a.objects_controlled_by(1).map(|o| o.id).collect();
        assert_eq!(p0, vec![1]);
        assert_eq!(p1, vec![2]);
    }

    #[test]
    fn arena_ids_in_zone_sorted_is_deterministic() {
        let mut a = ObjectArena::new();
        // Insert out of order.
        a.insert(make_creature(3, Zone::Battlefield, 2, 2));
        a.insert(make_creature(1, Zone::Battlefield, 2, 2));
        a.insert(make_creature(2, Zone::Battlefield, 2, 2));
        assert_eq!(a.ids_in_zone_sorted(Zone::Battlefield), vec![1, 2, 3]);
    }

    #[test]
    fn arena_clone_independence() {
        // Every cloned arena should be an independent mutable copy — this is
        // the core invariant that makes tree search work.
        let mut a = ObjectArena::new();
        a.insert(make_creature(1, Zone::Battlefield, 2, 2));
        let mut b = a.clone();
        b.get_mut(1).unwrap().tap();
        assert!(b.get(1).unwrap().is_tapped());
        assert!(!a.get(1).unwrap().is_tapped());
    }

    // --- GameObject: tap/untap ----------------------------------------------

    #[test]
    fn tap_untap_returns_whether_state_changed() {
        let mut obj = make_creature(1, Zone::Battlefield, 2, 2);
        assert!(!obj.is_tapped());
        assert!(obj.tap());        // state changed
        assert!(!obj.tap());       // idempotent
        assert!(obj.is_tapped());

        assert!(obj.untap());      // state changed
        assert!(!obj.untap());     // idempotent
        assert!(!obj.is_tapped());
    }

    // --- GameObject: counters -----------------------------------------------

    #[test]
    fn add_counters_accumulates() {
        let mut obj = make_creature(1, Zone::Battlefield, 2, 2);
        obj.add_counters(CounterKind::PlusOnePlusOne, 1);
        obj.add_counters(CounterKind::PlusOnePlusOne, 2);
        assert_eq!(obj.count_counters(CounterKind::PlusOnePlusOne), 3);
        assert!(obj.has_counter(CounterKind::PlusOnePlusOne));
    }

    #[test]
    fn add_counters_zero_is_noop() {
        let mut obj = make_creature(1, Zone::Battlefield, 2, 2);
        obj.add_counters(CounterKind::Loyalty, 0);
        assert!(!obj.has_counter(CounterKind::Loyalty));
    }

    #[test]
    fn remove_counters_returns_actual_removed() {
        let mut obj = make_creature(1, Zone::Battlefield, 2, 2);
        obj.add_counters(CounterKind::PlusOnePlusOne, 3);
        assert_eq!(obj.remove_counters(CounterKind::PlusOnePlusOne, 2), 2);
        assert_eq!(obj.count_counters(CounterKind::PlusOnePlusOne), 1);

        // Removing more than exist removes all, returns actual count.
        assert_eq!(obj.remove_counters(CounterKind::PlusOnePlusOne, 99), 1);
        assert_eq!(obj.count_counters(CounterKind::PlusOnePlusOne), 0);
        assert!(!obj.has_counter(CounterKind::PlusOnePlusOne));

        // Removing from empty returns 0.
        assert_eq!(obj.remove_counters(CounterKind::PlusOnePlusOne, 1), 0);
    }

    #[test]
    fn annihilate_pt_counters_pairs_them_up() {
        // 3 +1/+1 and 5 -1/-1 → annihilate 3 pairs, leaving 0 and 2.
        let mut obj = make_creature(1, Zone::Battlefield, 2, 2);
        obj.add_counters(CounterKind::PlusOnePlusOne, 3);
        obj.add_counters(CounterKind::MinusOneMinusOne, 5);
        let annihilated = obj.annihilate_pt_counters();
        assert_eq!(annihilated, 3);
        assert_eq!(obj.count_counters(CounterKind::PlusOnePlusOne), 0);
        assert_eq!(obj.count_counters(CounterKind::MinusOneMinusOne), 2);
    }

    #[test]
    fn annihilate_pt_counters_no_op_when_one_side_zero() {
        let mut obj = make_creature(1, Zone::Battlefield, 2, 2);
        obj.add_counters(CounterKind::PlusOnePlusOne, 2);
        assert_eq!(obj.annihilate_pt_counters(), 0);
        assert_eq!(obj.count_counters(CounterKind::PlusOnePlusOne), 2);
    }

    // --- GameObject: damage -------------------------------------------------

    #[test]
    fn mark_damage_accumulates_and_saturates() {
        let mut obj = make_creature(1, Zone::Battlefield, 2, 2);
        obj.mark_damage(2);
        obj.mark_damage(3);
        assert_eq!(obj.damage_marked, 5);
        // Saturation on overflow — shouldn't panic.
        obj.mark_damage(u32::MAX);
        assert_eq!(obj.damage_marked, u32::MAX);
    }

    #[test]
    fn clear_damage_resets() {
        let mut obj = make_creature(1, Zone::Battlefield, 2, 2);
        obj.mark_damage(5);
        obj.clear_damage();
        assert_eq!(obj.damage_marked, 0);
    }

    // --- GameObject: effective P/T -----------------------------------------

    #[test]
    fn raw_pt_with_counters_base_values() {
        let obj = make_creature(1, Zone::Battlefield, 3, 4);
        assert_eq!(obj.raw_power_with_counters(None),     Some(3));
        assert_eq!(obj.raw_toughness_with_counters(None), Some(4));
    }

    #[test]
    fn raw_pt_with_counters_with_plus_counters() {
        let mut obj = make_creature(1, Zone::Battlefield, 2, 2);
        obj.add_counters(CounterKind::PlusOnePlusOne, 3);
        assert_eq!(obj.raw_power_with_counters(None),     Some(5));
        assert_eq!(obj.raw_toughness_with_counters(None), Some(5));
    }

    #[test]
    fn raw_pt_with_counters_with_minus_counters() {
        let mut obj = make_creature(1, Zone::Battlefield, 2, 2);
        obj.add_counters(CounterKind::MinusOneMinusOne, 1);
        assert_eq!(obj.raw_power_with_counters(None),     Some(1));
        assert_eq!(obj.raw_toughness_with_counters(None), Some(1));
    }

    #[test]
    fn raw_pt_with_counters_with_mixed_counters() {
        let mut obj = make_creature(1, Zone::Battlefield, 2, 2);
        obj.add_counters(CounterKind::PlusOnePlusOne, 3);
        obj.add_counters(CounterKind::MinusOneMinusOne, 1);
        // 2 + 3 - 1 = 4. Counters aren't annihilated yet; SBA would do that.
        assert_eq!(obj.raw_power_with_counters(None),     Some(4));
        assert_eq!(obj.raw_toughness_with_counters(None), Some(4));
    }

    #[test]
    fn raw_pt_with_counters_none_for_non_creature() {
        // Sorcery has no power/toughness.
        let chars = Characteristics {
            types: TypeLine::SORCERY.into(),
            ..Default::default()
        };
        let obj = GameObject::new(1, 0, Zone::Hand(0), 1, chars);
        assert_eq!(obj.raw_power_with_counters(None), None);
        assert_eq!(obj.raw_toughness_with_counters(None), None);
    }

    #[test]
    fn raw_pt_with_counters_star_requires_star_value() {
        let chars = Characteristics {
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Star),
            toughness: Some(PtValue::StarPlus(1)),
            ..Default::default()
        };
        let obj = GameObject::new(1, 0, Zone::Battlefield, 1, chars);
        assert_eq!(obj.raw_power_with_counters(None), None);
        assert_eq!(obj.raw_power_with_counters(Some(7)), Some(7));
        assert_eq!(obj.raw_toughness_with_counters(Some(7)), Some(8));
    }

    // --- GameObject: lethal damage ------------------------------------------

    #[test]
    fn raw_lethal_damage_below_toughness_is_not_lethal() {
        let mut obj = make_creature(1, Zone::Battlefield, 3, 3);
        obj.mark_damage(2);
        assert!(!obj.has_raw_lethal_damage());
    }

    #[test]
    fn raw_lethal_damage_equal_to_toughness_is_lethal() {
        let mut obj = make_creature(1, Zone::Battlefield, 3, 3);
        obj.mark_damage(3);
        assert!(obj.has_raw_lethal_damage());
    }

    #[test]
    fn raw_lethal_damage_accounts_for_plus_counters() {
        let mut obj = make_creature(1, Zone::Battlefield, 2, 2);
        obj.add_counters(CounterKind::PlusOnePlusOne, 2); // effective toughness 4
        obj.mark_damage(3);
        assert!(!obj.has_raw_lethal_damage());
        obj.mark_damage(1); // now 4
        assert!(obj.has_raw_lethal_damage());
    }

    #[test]
    fn raw_lethal_damage_false_when_toughness_zero_or_less() {
        // CR 704.5f puts these in graveyard by toughness check, not damage.
        // has_lethal_damage should return false (the other SBA handles it).
        let mut obj = make_creature(1, Zone::Battlefield, 1, 1);
        obj.add_counters(CounterKind::MinusOneMinusOne, 1); // toughness 0
        obj.mark_damage(1);
        assert!(!obj.has_raw_lethal_damage());
    }

    // --- GameObject: attachment / zone change ------------------------------

    #[test]
    fn attach_and_detach() {
        let mut aura = make_creature(1, Zone::Battlefield, 0, 0);
        assert!(!aura.is_attached());
        aura.attach_to(42);
        assert_eq!(aura.attached_to, Some(42));
        assert!(aura.is_attached());
        aura.detach();
        assert!(!aura.is_attached());
    }

    #[test]
    fn reset_on_zone_change_clears_transient_fields() {
        let mut obj = make_creature(1, Zone::Battlefield, 2, 2);
        obj.add_counters(CounterKind::PlusOnePlusOne, 3);
        obj.mark_damage(2);
        obj.tap();
        obj.attach_to(99);
        obj.mark_exerted_by(0);
        obj.reset_on_zone_change();

        assert!(obj.exerting_players().is_empty(), "a permanent that leaves is no longer exerted");
        assert_eq!(obj.count_counters(CounterKind::PlusOnePlusOne), 0);
        assert_eq!(obj.damage_marked, 0);
        assert!(!obj.is_tapped());
        assert!(!obj.is_attached());
    }

    // --- Characteristics helpers --------------------------------------------

    #[test]
    fn characteristics_type_queries() {
        let mut interner = StringInterner::new();
        let c = vanilla_creature(&mut interner, 2, 2);
        assert!(c.is_creature());
        assert!(c.is_permanent());
        assert!(!c.is_spell());
        assert!(!c.is_land());

        let inst = Characteristics {
            types: TypeLine::INSTANT.into(),
            ..Default::default()
        };
        assert!(inst.is_instant());
        assert!(inst.is_spell());
        assert!(!inst.is_permanent());
    }

    #[test]
    fn characteristics_mana_value() {
        let mut interner = StringInterner::new();
        let c = vanilla_creature(&mut interner, 2, 2);
        assert_eq!(c.mana_value(), 2); // {1}{G}

        let no_cost = Characteristics::default();
        assert_eq!(no_cost.mana_value(), 0);
    }

    #[test]
    fn characteristics_subtypes_populated() {
        let mut interner = StringInterner::new();
        let c = vanilla_creature(&mut interner, 2, 2);
        assert!(c.subtypes.contains_name(&interner, "Bear"));
        assert!(!c.subtypes.contains_name(&interner, "Horror"));
    }

    #[test]
    fn characteristics_colors_populated() {
        let mut interner = StringInterner::new();
        let c = vanilla_creature(&mut interner, 2, 2);
        assert!(c.colors.contains(Color::Green));
        assert!(!c.colors.contains(Color::Red));
    }

    // --- Unused import check: silence warning for now ----------------------
    #[allow(dead_code)]
    fn _uses_null_id() { let _ = NULL_OBJECT_ID; }
}
