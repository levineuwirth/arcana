// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Continuous effects and the CR 613 layer system.
//!
//! Addendum Section 11 / Phase 1 Task #17. Depends on tasks 4
//! (objects), 6 (state), 13 (effects).
//!
//! # Model (CR 613)
//!
//! Continuous effects — pump spells, anthems, control-changers, static
//! abilities — apply in a canonical order. For each object, the
//! engine computes its current characteristics by walking seven
//! layers in sequence:
//!
//! ```text
//!   1. Copy effects
//!   2. Control-changing effects
//!   3. Text-changing effects
//!   4. Type-changing effects
//!   5. Color-changing effects
//!   6. Ability-adding / -removing effects
//!   7. Power/toughness:
//!      7a. Characteristic-defining abilities
//!      7b. Set-to-specific-value effects
//!      7c. Modify-by-delta effects
//!      7d. +1/+1 and -1/-1 counters
//!      7e. Switch-power-and-toughness effects
//! ```
//!
//! Within each layer, effects are sorted by **timestamp** (the order
//! they were created), except that one that **depends** on another waits
//! for it (CR 613.8). Three kinds of dependency are built: control effects
//! (layer 2, `control.rs`); in layer 4 an effect on lands, Forests or other
//! permanents of a type, which waits for what gives or takes that type, and
//! a printed ability, which waits for what would end it by setting its
//! land's type (CR 305.7); and in layer 6 the first of these for creatures
//! "with flanking" or another keyword.
//!
//! # Scope
//!
//! - [`GameState::compute_characteristics`] walks the layer pipeline
//!   and returns the computed characteristics of a single object.
//!   This is **the** authoritative answer to "what is this object
//!   right now?" — the stubs here replaced in Phase 1 Task #17 are
//!   now wired through to it.
//! - [`GameState::add_continuous_effect`] assigns a monotonic
//!   timestamp and pushes the effect.
//! - [`GameState::expire_end_of_turn_effects`] /
//!   [`GameState::expire_effects_from_source`] are the cleanup hooks
//!   that the engine invokes at step/zone transitions.
//! - Layer 7d (counter math) is applied inline by reading the
//!   object's own `CounterMap` — no `ContinuousEffect` entry is
//!   needed.
//!
//! # Fn-pointer policy
//!
//! [`ContinuousEffectKind`] is a sum of the common cases
//! (pump/set-PT/anthem/grant-keyword) plus a `Custom` variant whose
//! fn pointer is the escape hatch. Concrete variants don't need
//! fn pointers; they match cleanly. Serde can roundtrip everything
//! except `Custom` (same `ConditionFnId` migration as elsewhere).

use serde::{Deserialize, Serialize};

use crate::effects::{KeywordAbility, KeywordKind};
use crate::objects::{Characteristics, ObjectId};
use crate::state::GameState;
use crate::types::*;

// =============================================================================
// Layer + Duration
// =============================================================================

/// The 7 layers (with sublayers for 7a-7e). Ordering is the
/// application order (CR 613.1): variants earlier in the enum apply
/// first.
#[derive(Clone, Copy, Debug, PartialOrd, Ord, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Layer {
    L1Copy,
    L2Control,
    L3Text,
    L4Type,
    L5Color,
    L6Ability,
    L7aPTCharacteristicDefining,
    L7bPTSetting,
    L7cPTModifying,
    L7dPTCounters,
    L7ePTSwitching,
}

impl Layer {
    /// All layers in application order.
    pub const fn all_in_order() -> [Layer; 11] {
        [
            Layer::L1Copy,
            Layer::L2Control,
            Layer::L3Text,
            Layer::L4Type,
            Layer::L5Color,
            Layer::L6Ability,
            Layer::L7aPTCharacteristicDefining,
            Layer::L7bPTSetting,
            Layer::L7cPTModifying,
            Layer::L7dPTCounters,
            Layer::L7ePTSwitching,
        ]
    }
}

/// How long a continuous effect lasts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Duration {
    EndOfTurn,
    UntilYourNextTurn(crate::types::PlayerId),
    /// "Until your next upkeep" (Halfdane's copy, Erhnam Djinn's
    /// forestwalk grant): expires when that player's upkeep begins.
    UntilNextUpkeepOf(crate::types::PlayerId),
    /// FACE-GATED static (transforming DFC back-face statics —
    /// Belenon War Anthem): live only while the source shows `face`
    /// AND is on the battlefield. A LIVE check, not removal — the
    /// effect dims when the permanent transforms away and lights
    /// back up when it returns; removed for real when the source
    /// leaves the battlefield.
    WhileSourceShowsFace(u8),
    WhileSourceOnBattlefield,
    /// "During your turn" — a static that is LIVE only while the
    /// source is on the battlefield AND its controller is the active
    /// player (street_riot: "During your turn, creatures you control
    /// get +1/+0"; raph's bravado). A LIVE check like
    /// [`Self::WhileSourceShowsFace`]: dims off-turn and relights
    /// on-turn; removed for real when the source leaves the
    /// battlefield (via [`GameState::expire_effects_from_source`]).
    WhileControllerTurn,
    /// "As long as this creature is equipped" — LIVE only while an Equipment
    /// is attached to the source, on the battlefield. A live check, as
    /// [`Self::WhileControllerTurn`] is, so it ends the moment the Equipment
    /// moves or leaves. For a static about other permanents that are equipped,
    /// use [`crate::targets::ObjectFilter::equipped`].
    WhileSourceEquipped,
    WhileCondition(crate::types::ConditionId),
    WhileExiled(ObjectId),
    Permanent,
    /// Apply once and discard. Should never appear in `continuous_effects`
    /// at rest.
    Instant,
}

impl Duration {
    /// Does an effect of this duration last only while its source stays on
    /// the battlefield? Such an effect is a static ability's, in whatever
    /// way it was installed, and is its source's controller's at every
    /// moment; any other is the effect of a spell or ability that has
    /// resolved ([`GameState::effect_controller`]).
    pub fn follows_source(self) -> bool {
        matches!(self,
            Duration::WhileSourceOnBattlefield
            | Duration::WhileSourceShowsFace(_)
            | Duration::WhileControllerTurn
            | Duration::WhileSourceEquipped)
    }
}

// =============================================================================
// ContinuousEffect
// =============================================================================

// TODO(serialize): `ContinuousEffectKind::Custom` carries a bare fn
// pointer. Migrate per addendum Section 12 in Phase 3.
/// A continuous effect in mid-flight. Applied to every object by the
/// [`GameState::compute_characteristics`] pipeline, filtered by
/// [`ContinuousEffectKind::applies_to`].
#[derive(Clone, Debug)]
pub struct ContinuousEffect {
    pub source: ObjectId,
    pub layer: Layer,
    /// Monotonic timestamp from [`GameState::next_timestamp`]. Within
    /// a layer, lower timestamps apply first.
    pub timestamp: u64,
    pub duration: Duration,
    /// The spell or ability that made this effect as it resolved, by its
    /// entry on the stack ([`GameState::currently_resolving`]). The effects
    /// of one apply together within a layer: "becomes a Forest land" is two,
    /// one for the card type and one for the land type, and nothing goes
    /// between them. `None` for an effect made otherwise, which stands
    /// alone, and for a printed static, whose tag says it.
    pub made_by: Option<ObjectId>,
    /// `Some` for an effect of a printed static ability, installed by the
    /// engine as its source entered the battlefield (A1.5br). `None` for
    /// every effect a spell or ability created.
    pub printed: Option<PrintedStatic>,
    pub kind: ContinuousEffectKind,
}

/// The identity of an installed printed static ability: with the effect's
/// `source`, its position in the source's definition. Every part of one
/// static carries the same tag, so the parts are added, suppressed and
/// removed together, and installing a tag that is present does nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrintedStatic {
    /// Position of the static ability in the source's definition.
    pub index: u16,
    /// The earliest layer any part of the static applies in. A static that
    /// starts applying before layer 6 keeps applying after its source has
    /// lost its abilities there (CR 613.6).
    pub first_layer: Layer,
    /// The static has more than one part. Its parts share the set of
    /// objects fixed where the first one is applied (CR 613.6).
    pub grouped: bool,
}

/// A printed static ability (CR 604): the continuous effects it generates
/// while its permanent is on the battlefield, and, for a part that defines
/// the card's own power and toughness, in every other zone as well
/// ([`pt_cda_off_battlefield`]). Built at registration with
/// [`crate::objects::NULL_OBJECT_ID`] as each part's source; the engine
/// points the parts at the permanent as it enters
/// ([`GameState::install_printed_statics`]). Use kinds that read their
/// source live (the filtered, attached, self and conditional kinds), never
/// one that names a fixed object or player, and a source-bound duration.
/// One definition is one ability: an ability whose effect spans layers
/// lists every part here, so the parts stay one group.
#[derive(Clone, Debug)]
pub struct StaticAbilityDef {
    pub parts: Vec<ContinuousEffect>,
    /// Printed static replacement effects (A1.5ec — Hardened Scales, Doubling
    /// Season, Rest in Peace, Boon Reflection, Authority of the Consuls, etc.)
    /// installed synchronously as the permanent enters the battlefield.
    pub replacements: Vec<crate::replacement::ReplacementEffect>,
}

/// Append one printed static ability to a characteristics block.
pub fn push_static_ability(chars: &mut Characteristics, def: StaticAbilityDef) {
    let mut defs: Vec<StaticAbilityDef> = chars.static_abilities.as_deref()
        .cloned().unwrap_or_default();
    defs.push(def);
    chars.static_abilities = Some(defs.into());
}

/// The parts of `obj`'s printed statics that define its own power and
/// toughness while it is off the battlefield, where no static is installed.
/// A characteristic-defining ability works in every zone (CR 604.3), and a
/// printed Layer 7a part that sets its source's base power and toughness is
/// one, so the pipeline applies these to a card in a hand, library,
/// graveyard or exile and to a spell on the stack. Only a card printed with
/// a `*` is asked, and only the parts that last while the source is on the
/// battlefield or shows the face the card shows now: a part bound to the
/// controller's turn states a condition, and a condition is not
/// characteristic-defining (CR 604.3a).
pub(crate) fn pt_cda_off_battlefield(
    obj: &crate::objects::GameObject,
) -> impl Iterator<Item = &ContinuousEffect> {
    let chars = &obj.characteristics;
    let star = |v: Option<PtValue>| matches!(v, Some(PtValue::Star | PtValue::StarPlus(_)));
    let asked = !obj.zone.is_battlefield() && (star(chars.power) || star(chars.toughness));
    let face = obj.visible_face;
    chars.static_abilities.as_deref()
        .filter(|_| asked)
        .into_iter()
        .flatten()
        .flat_map(|def| def.parts.iter())
        .filter(move |part| part.layer == Layer::L7aPTCharacteristicDefining
            && part.kind.sets_own_base_pt()
            && match part.duration {
                Duration::WhileSourceOnBattlefield => true,
                Duration::WhileSourceShowsFace(f) => f == face,
                _ => false,
            })
}

impl StaticAbilityDef {
    pub fn new(parts: Vec<ContinuousEffect>) -> Self {
        debug_assert!(parts.iter().all(|p| matches!(p.duration,
            Duration::WhileSourceOnBattlefield
            | Duration::WhileSourceShowsFace(_)
            | Duration::WhileControllerTurn
            | Duration::WhileSourceEquipped)),
            "a printed static lasts while its source is on the battlefield");
        Self { parts, replacements: Vec::new() }
    }

    /// Build a printed static ability carrying one or more replacement effects
    /// (A1.5ec). Every replacement must last while its source is on the
    /// battlefield (optionally gated to one face of a transforming DFC).
    pub fn from_replacements(replacements: Vec<crate::replacement::ReplacementEffect>) -> Self {
        debug_assert!(replacements.iter().all(|r| matches!(
            r.duration,
            crate::replacement::ReplacementDuration::WhileSourceOnBattlefield
                | crate::replacement::ReplacementDuration::WhileSourceShowsFace(_)
        )),
            "a printed replacement static lasts while its source is on the battlefield");
        Self { parts: Vec::new(), replacements }
    }
}

impl ContinuousEffect {
    /// This effect with the [`crate::objects::NULL_OBJECT_ID`] placeholder
    /// replaced by `id`, as its source and as its target: how an effect
    /// written for "the card this returns" is pointed at the permanent the
    /// card becomes ([`crate::effects::Effect::ReturnFromGraveyardAs`]).
    /// A real id is left alone.
    pub(crate) fn for_object(mut self, id: ObjectId) -> Self {
        use crate::objects::NULL_OBJECT_ID;
        if self.source == NULL_OBJECT_ID {
            self.source = id;
        }
        if let Some(target) = self.kind.target_mut() {
            if *target == NULL_OBJECT_ID {
                *target = id;
            }
        }
        self
    }
}

impl ContinuousEffect {
    /// A source-only effect whose applicability follows live game state.
    pub fn conditional_self(source: ObjectId, condition: SourceCondition,
                            modification: SelfModification, duration: Duration) -> Self {
        let layer = match &modification {
            SelfModification::ModifyPt { .. } => Layer::L7cPTModifying,
            SelfModification::RemoveTypes { .. }
            | SelfModification::AddSubtypes(_) => Layer::L4Type,
            SelfModification::CantAttackOrBlock
            | SelfModification::CantBeBlocked
            | SelfModification::MustAttack
            | SelfModification::DontUntap
            | SelfModification::GrantKeyword(_) => Layer::L6Ability,
        };
        Self { source, layer, timestamp: 0, duration, made_by: None, printed: None,
            kind: ContinuousEffectKind::ConditionalSelf { condition, modification } }
    }

    /// Build a standard pump effect ("+P/+T to target"), layer 7c.
    pub fn pump(source: ObjectId, target: ObjectId, power: i32, toughness: i32,
                duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L7cPTModifying,
            timestamp: 0, // overwritten by `add_continuous_effect`
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::PumpTarget { target, power, toughness },
        }
    }

    /// Build a "creatures you control get +P/+T" anthem, layer 7c.
    pub fn anthem(source: ObjectId, controller: PlayerId, power: i32, toughness: i32,
                  duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L7cPTModifying,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AnthemForController {
                controller, power, toughness,
            },
        }
    }

    /// Build a "target becomes P/T" effect, layer 7b.
    pub fn set_pt(source: ObjectId, target: ObjectId, power: i32, toughness: i32,
                  duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L7bPTSetting,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::SetPt { target, power, toughness },
        }
    }

    /// Build a "target gets [keyword]" grant effect, layer 6.
    pub fn grant_keyword(source: ObjectId, target: ObjectId,
                         keyword: KeywordAbility,
                         duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::GrantKeywordTarget { target, keyword },
        }
    }

    /// Build a "creatures you control have [keyword]" controller-wide
    /// keyword anthem, layer 6 — the keyword analogue of
    /// [`Self::anthem`]. Used by Class level statics ("Creatures you
    /// control have menace") and lord effects; pair with
    /// [`Duration::WhileSourceOnBattlefield`] so it auto-expires when
    /// the source leaves play (and, for Classes, only ever installed
    /// once the level-up that grants it resolves).
    pub fn keyword_anthem(source: ObjectId, controller: PlayerId,
                          keyword: KeywordAbility,
                          duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::GrantKeywordToController { controller, keyword },
        }
    }

    /// Build a "target is goaded by `goader`" effect (CR 701.15). Lives
    /// at Layer 6 alongside ability-granting effects. A spell or ability
    /// that goads does so until its controller's next turn (701.15a):
    /// [`Duration::UntilYourNextTurn`] of `goader`.
    pub fn goad(source: ObjectId, target: ObjectId, goader: PlayerId,
                duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::Goaded { target, goader },
        }
    }

    /// Build an Equipment-style "equipped creature gets +P/+T" effect,
    /// layer 7c. The buff follows `source`'s attachment — whichever
    /// creature `source` is currently attached to receives the pump.
    /// Typically paired with [`Duration::WhileSourceOnBattlefield`]
    /// so the effect auto-expires when the Equipment leaves play.
    pub fn attached_pt(source: ObjectId, power: i32, toughness: i32,
                       duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L7cPTModifying,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureGetsPt { power, toughness },
        }
    }

    /// Build an Equipment/Aura "equipped creature gets +X/+Y for each
    /// …" effect, layer 7c — the dynamic sibling of
    /// [`Self::attached_pt`]. `compute` receives the game state and
    /// the SOURCE (the Equipment/Aura, so its controller and
    /// attachment are readable) and returns the (power, toughness)
    /// delta, re-evaluated every layer application. Pair with
    /// [`Duration::WhileSourceOnBattlefield`]. READ RULE: `compute` reads
    /// only what [`crate::char_cache`]'s card-function read rule allows.
    pub fn attached_pt_dynamic(source: ObjectId,
                               compute: fn(&GameState, ObjectId) -> (i32, i32),
                               duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L7cPTModifying,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureGetsPtDynamic { compute },
        }
    }

    /// Build a "+P/+T for each [filter] permanent" attached pump
    /// (Blanchwood Armor). `filter` is matched from the host's
    /// controller's perspective at apply time.
    pub fn attached_pt_per_match(source: ObjectId,
                                 filter: crate::targets::ObjectFilter,
                                 per_power: i32, per_toughness: i32,
                                 duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L7cPTModifying,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureGetsPtPerMatch {
                filter, per_power, per_toughness },
        }
    }

    /// Build an "equipped/enchanted creature has [keyword]" effect —
    /// the keyword sibling of [`Self::attached_pt`]: whatever creature
    /// `source` is currently attached to gains the keyword (Layer 6).
    /// Inert while unattached; pair with
    /// [`Duration::WhileSourceOnBattlefield`].
    pub fn attached_keyword(source: ObjectId, keyword: KeywordAbility,
                            duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureGainsKeyword { keyword },
        }
    }

    /// Build an "equipped/enchanted creature has protection from [quality]"
    /// effect with an explicit attachment [`ProtectionExemption`]
    /// ("This effect doesn't remove this Aura" / "doesn't remove Auras" /
    /// "doesn't remove Auras and Equipment you control that are already
    /// attached to it"). Layer 6; follows `source.attached_to` dynamically.
    pub fn attached_protection(
        source: ObjectId,
        quality: crate::effects::ProtectionQuality,
        exemption: ProtectionExemption,
        duration: Duration,
    ) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureGainsProtection {
                quality,
                exemption,
            },
        }
    }

    /// Build a "target creature loses [keyword]" effect (Layer 6
    /// removal). Within-layer timestamps settle removal-vs-grant
    /// races (CR 613.7). Typically `Duration::EndOfTurn`.
    pub fn remove_keyword(source: ObjectId, target: ObjectId,
                          keyword: KeywordAbility,
                          duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::RemoveKeywordTarget { target, keyword },
        }
    }

    /// Build an "equipped creature loses [keyword]" effect — the
    /// removal sibling of [`Self::attached_keyword`]; follows the
    /// attachment, inert while unattached.
    pub fn attached_loses_keyword(source: ObjectId, keyword: KeywordAbility,
                                  duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureLosesKeyword { keyword },
        }
    }

    /// Build an "equipped/enchanted creature is a [subtype] in
    /// addition to its other types" effect (Layer 4, additive) —
    /// follows the attachment like [`Self::attached_pt`]. Pair with
    /// [`Duration::WhileSourceOnBattlefield`]. Subtype-reading
    /// `ObjectFilter` predicates are layer-aware, so tribal counts
    /// and lords see the granted subtype.
    pub fn attached_subtypes(source: ObjectId,
                             subtypes: crate::types::SubtypeSet,
                             duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L4Type,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureAddSubtypes { subtypes },
        }
    }

    /// Build a "TARGET creature becomes a [subtype] in addition to
    /// its other types" effect (Layer 4, additive) — the targeted
    /// sibling of [`Self::attached_subtypes`].
    pub fn add_subtypes(source: ObjectId, target: ObjectId,
                        subtypes: crate::types::SubtypeSet,
                        duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L4Type,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AddSubtypesTarget { target, subtypes },
        }
    }

    /// Build a "TARGET creature becomes a [creature type]" effect with no
    /// "in addition" (Layer 4, SETS): the creature types it had are
    /// replaced, its other subtypes stay (CR 205.1a).
    pub fn set_creature_types(source: ObjectId, target: ObjectId,
                              subtypes: crate::types::SubtypeSet,
                              duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L4Type,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::SetCreatureTypesTarget { target, subtypes },
        }
    }

    /// Build an "enchanted creature … becomes a [creature type]" effect
    /// with no "in addition" (Layer 4, SETS) — the attached sibling of
    /// [`Self::set_creature_types`]. Follows the attachment; pair with
    /// [`Duration::WhileSourceOnBattlefield`].
    pub fn attached_set_creature_types(source: ObjectId,
                                       subtypes: crate::types::SubtypeSet,
                                       duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L4Type,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureSetCreatureTypes { subtypes },
        }
    }

    /// Build a "TARGET land becomes a [land type]" effect with no "in
    /// addition" (Layer 4, SETS): the land types it had are replaced, and
    /// it loses its printed abilities (CR 305.7).
    pub fn set_land_types(source: ObjectId, target: ObjectId,
                          subtypes: crate::types::SubtypeSet,
                          duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L4Type,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::SetLandTypesTarget { target, subtypes },
        }
    }

    /// Build an "enchanted land is a [land type]" effect with no "in
    /// addition" (Layer 4, SETS) — the attached sibling of
    /// [`Self::set_land_types`]. Follows the attachment.
    pub fn attached_set_land_types(source: ObjectId,
                                   subtypes: crate::types::SubtypeSet,
                                   duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L4Type,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureSetLandTypes { subtypes },
        }
    }

    /// Build a "TARGET … becomes a [type] creature" effect for a text that
    /// has it lose its other card types (Layer 4, SETS): the card types
    /// become `types`, and the subtypes of a card type it loses go with
    /// it (CR 205.1a). Pair with [`Self::set_creature_types`].
    pub fn set_card_types(source: ObjectId, target: ObjectId,
                          types: crate::types::TypeLine,
                          duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L4Type,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::SetCardTypesTarget { target, types },
        }
    }

    /// Build an "enchanted creature … is a [type] creature (it loses all
    /// other card types)" effect (Layer 4, SETS) — the attached sibling
    /// of [`Self::set_card_types`]. Follows the attachment.
    pub fn attached_set_card_types(source: ObjectId,
                                   types: crate::types::TypeLine,
                                   duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L4Type,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureSetCardTypes { types },
        }
    }

    /// Build an "enchanted creature … becomes [color]" effect with no "in
    /// addition" (Layer 5, SETS — unlike [`Self::attached_colors`]): the
    /// colors it had are replaced (CR 105.3). Follows the attachment.
    pub fn attached_set_colors(source: ObjectId,
                               colors: crate::types::ColorSet,
                               duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L5Color,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureSetColors { colors },
        }
    }

    /// Build a "target becomes [supertype] in addition" effect
    /// (Layer 4, additive) — "becomes legendary".
    pub fn add_supertypes(source: ObjectId, target: ObjectId,
                          supertypes: crate::types::SupertypeSet,
                          duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L4Type,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AddSupertypesTarget { target, supertypes },
        }
    }

    /// Build an "equipped creature is an artifact in addition to its
    /// other types" effect (Layer 4) — attached CARD-TYPE add
    /// (Silverskin Armor).
    pub fn attached_types(source: ObjectId, types: crate::types::TypeLine,
                          duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L4Type,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureAddTypes { types },
        }
    }

    /// Build an "equipped creature is every creature type" effect
    /// (Layer 4 changeling templating — Runed Stalactite).
    pub fn attached_every_creature_type(source: ObjectId,
                                        duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L4Type,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureEveryCreatureType,
        }
    }

    /// Build an "… and is [color] in addition to its other colors"
    /// effect (Layer 5, ADDITIVE — unlike `SetColor`). Follows the
    /// attachment; pair with [`Duration::WhileSourceOnBattlefield`].
    pub fn attached_colors(source: ObjectId,
                           colors: crate::types::ColorSet,
                           duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L5Color,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureAddColors { colors },
        }
    }

    /// Build an "enchanted/equipped creature can't attack" marker
    /// (Pacifism's attack half). Follows `source.attached_to`; pair
    /// with [`Duration::WhileSourceOnBattlefield`]. Layer is irrelevant
    /// (markers don't enter the characteristic pipeline) but recorded
    /// as L6 for consistency with the other attached-grant effects.
    pub fn attached_cant_attack(source: ObjectId, duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureCantAttack,
        }
    }

    /// Build an "enchanted/equipped creature is goaded" marker (CR
    /// 701.15b: the Impetus Auras, Bloodthirsty Blade). Follows
    /// `source.attached_to`; the goading player is `source`'s controller,
    /// whoever that is now, and not the creature's. It lasts while the
    /// Aura or Equipment is attached, not until anyone's next turn: pair
    /// with [`Duration::WhileSourceOnBattlefield`].
    pub fn attached_goad(source: ObjectId, duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureGoaded,
        }
    }

    /// Build an "enchanted/equipped creature can't block" marker
    /// (Pacifism's block half). Sibling of [`Self::attached_cant_attack`].
    pub fn attached_cant_block(source: ObjectId, duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureCantBlock,
        }
    }

    /// Build an "enchanted/equipped creature has '\[cost\]: \[effect\]'"
    /// grant. The `ability`'s cost and effect run against the HOST when
    /// the host's controller activates it. Pair with
    /// [`Duration::WhileSourceOnBattlefield`].
    pub fn attached_activated(source: ObjectId,
                              ability: crate::registry::ActivatedAbilityDef,
                              duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureGrantsActivated { ability },
        }
    }

    /// Build a "[filter] permanents have '\[cost\]: \[effect\]'" grant
    /// (Rishkar, Peema Renegade: "each creature you control with a
    /// counter on it has '{T}: Add {G}.'"). The `ability`'s cost and
    /// effect run against each matching permanent when its controller
    /// activates it. Nothing is installed on the permanents: the grant
    /// is read from this one effect each time abilities are listed.
    pub fn filtered_grant_activated(source: ObjectId,
                                    filter: crate::targets::ObjectFilter,
                                    ability: crate::registry::ActivatedAbilityDef,
                                    duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::FilteredGrantsActivated {
                filter, ability: Box::new(ability),
            },
        }
    }

    /// Build an "enchanted/equipped creature doesn't untap" marker
    /// (Glimmerdust Nap). Follows `source.attached_to`.
    pub fn attached_dont_untap(source: ObjectId, duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureDontUntap,
        }
    }

    /// Build "you control enchanted [permanent]" (Control Magic), layer 2.
    /// A printed static: it applies while the Aura is on the battlefield,
    /// with nothing on the stack, and ends as the Aura leaves.
    pub fn attached_control(source: ObjectId, duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L2Control,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedControl,
        }
    }

    /// Build an "enchanted/equipped creature can't be blocked" marker
    /// (Aqueous Form). Follows `source.attached_to`.
    pub fn attached_cant_be_blocked(source: ObjectId, duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureCantBeBlocked,
        }
    }

    /// Build an "enchanted creature has base P/T X/Y" / "becomes an
    /// X/Y creature" effect (Layer 7b, SETS base P/T). Follows
    /// `source.attached_to`. Pair with [`Duration::WhileSourceOnBattlefield`].
    pub fn attached_set_pt(source: ObjectId, power: i32, toughness: i32,
                           duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L7bPTSetting,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureSetsPt { power, toughness },
        }
    }

    /// Build a GLOBAL filtered pump ("[filter] creatures get +P/+T"),
    /// layer 7c. Filter is matched against BASE characteristics from
    /// the source controller's perspective.
    pub fn filtered_pump(source: ObjectId,
                         filter: crate::targets::ObjectFilter,
                         power: i32, toughness: i32,
                         duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L7cPTModifying,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::FilteredPump { filter, power, toughness },
        }
    }

    /// Build a GLOBAL DYNAMIC filtered pump ("[filter] creatures get
    /// +X/+X, where X is …"), layer 7c — the global sibling of
    /// [`Self::attached_pt_dynamic`] and the dynamic sibling of
    /// [`Self::filtered_pump`]. `filter` selects WHICH creatures get the
    /// buff (matched against BASE characteristics from the source
    /// controller's perspective); `compute` receives the game state and
    /// the SOURCE and returns the (power, toughness) delta applied to
    /// each, re-evaluated every layer application. RECURSION RULE:
    /// `compute` must read game-state SCALARS (cards drawn this turn,
    /// hand size, a cast count) or count via BASE characteristics — never
    /// a layer-computed P/T of a creature this effect buffs.
    /// (knowledge_is_power: +X/+X where X = cards drawn; meishin: -X/-0
    /// where X = your hand size; commander's insignia: +1/+1 per cast.)
    /// READ RULE: `compute` reads only what [`crate::char_cache`]'s card-function read rule allows.
    pub fn filtered_pump_dynamic(source: ObjectId,
                                 filter: crate::targets::ObjectFilter,
                                 compute: fn(&GameState, ObjectId) -> (i32, i32),
                                 duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L7cPTModifying,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::FilteredPumpDynamic { filter, compute },
        }
    }

    /// Build a GLOBAL PER-MATCH filtered pump ("[filter] creatures get
    /// +`per_power`/+`per_toughness` for each [count_filter] permanent"),
    /// layer 7c — the global sibling of [`Self::attached_pt_per_match`].
    /// `filter` selects which creatures get buffed; `count_filter` is the
    /// thing counted (e.g. Gates you control). BOTH are matched against
    /// BASE characteristics from the source controller's perspective —
    /// the count is recursion-proof by construction (it never re-enters
    /// the layer system, unlike `script::count_matching`). (hold_the_gates:
    /// +0/+1 for each Gate you control.)
    pub fn filtered_pump_per_match(source: ObjectId,
                                   filter: crate::targets::ObjectFilter,
                                   count_filter: crate::targets::ObjectFilter,
                                   per_power: i32, per_toughness: i32,
                                   duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L7cPTModifying,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::FilteredPumpPerMatch {
                filter, count_filter, per_power, per_toughness },
        }
    }

    /// Build a SELF characteristic-defining P/T ability (CR 604.3 / Layer
    /// 7a): "[this creature]'s power and toughness are each equal to …" /
    /// "*/* where * is …" (Tarmogoyf, Nightmare, Lhurgoyf, Mortivore,
    /// Veteran Warleader). `compute(state, source)` returns the (power,
    /// toughness) the `*` resolves to, re-evaluated every layer pass. The
    /// effect SETS the source's base P/T at 7a (resolving the `Star`), so
    /// later +N/+N pumps (7c) and counters (7d) add on top, and a 7b
    /// "becomes 1/1" (Humility) still overrides it. Install via a
    /// `SelfEntersBattlefield` trigger with `Duration::WhileSourceOnBattlefield`
    /// (the value is only needed while on the battlefield). RECURSION RULE:
    /// `compute` must read BASE characteristics / state scalars / zone
    /// counts — NEVER a layer-computed P/T (it would re-enter Layer 7).
    /// READ RULE: and only what [`crate::char_cache`]'s card-function read rule allows.
    pub fn self_pt_cda(source: ObjectId,
                       compute: fn(&GameState, ObjectId) -> (i32, i32),
                       duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L7aPTCharacteristicDefining,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::SetBasePtFromCda { compute },
        }
    }

    /// Build a SELF CDA whose `*` is the COUNT of a `count_filter` (Layer
    /// 7a) — "[this]'s power and toughness are each equal to the number of
    /// [filter]" (Lumra: Forests+Plains you control; Kodama: Forests;
    /// Multani: lands you control + in your graveyard via a fn variant).
    /// The filter is built in `register()` (so it can carry interned
    /// SUBTYPE symbols the no-registry `compute` fn can't resolve) and
    /// counted at apply via `matches_base` — recursion-proof, no registry
    /// needed. SETS base P/T at 7a (pumps/counters stack on top). Pair with
    /// `Duration::WhileSourceOnBattlefield`.
    pub fn self_pt_from_match(source: ObjectId,
                              count_filter: crate::targets::ObjectFilter,
                              duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L7aPTCharacteristicDefining,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::SetBasePtFromMatch { count_filter },
        }
    }

    /// Build an ASYMMETRIC self CDA (Layer 7a) where ONE axis is the count
    /// of `count_filter` and the OTHER is a fixed value — the missing case
    /// for "0/*" / "*/N" CDAs whose `*` is a SUBTYPE count (Traproot Kami
    /// 0/* = Forests; Uchuulon */4 = Crabs/Oozes/Horrors; Wintermoor 2/* =
    /// Knights; Namor */4 = Merfolk). `self_pt_from_match` is symmetric (no
    /// good for `*/N`) and `self_pt_cda`'s compute has no registry to name
    /// subtypes — this carries the interner-built filter AND the asymmetry.
    /// `count_is_power`: the count fills power (toughness = `other_fixed`)
    /// when true, else toughness (power = `other_fixed`). Counted via
    /// `matches_base` — recursion-proof.
    pub fn self_pt_from_match_asym(source: ObjectId,
                                   count_filter: crate::targets::ObjectFilter,
                                   count_is_power: bool,
                                   other_fixed: i32,
                                   duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L7aPTCharacteristicDefining,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::SetBasePtFromMatchAsym {
                count_filter, count_is_power, other_fixed },
        }
    }

    /// Build a SELF `*` (Layer 7a) that is a sum: `base` plus each of
    /// `terms`, for power and toughness alike. Use it where one filter
    /// cannot count the value: a number added to a count (Angry Mob, `2+*`),
    /// two counts added (Dauntless Dourbark: Forests plus Treefolk, a Forest
    /// Treefolk twice), one count over "and/or" (Katilda: Spirits and/or
    /// enchantments, each permanent once), counters on the source (Mwonvuli
    /// Ooze: 1 plus twice its age counters). With no terms it is the number
    /// alone, for the turns a `*` reads a fixed value. Pair with
    /// `Duration::WhileSourceOnBattlefield`; a later effect of the same
    /// source with a narrower duration overrides it while it lasts.
    pub fn self_pt_from_sum(source: ObjectId, base: i32, terms: Vec<StarTerm>,
                            duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L7aPTCharacteristicDefining,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::SetBasePtFromSum { base, terms },
        }
    }

    /// Build a GLOBAL filtered keyword grant ("all [filter] have
    /// [keyword]"), layer 6.
    pub fn filtered_keyword(source: ObjectId,
                            filter: crate::targets::ObjectFilter,
                            keyword: KeywordAbility,
                            duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::FilteredGrantKeyword { filter, keyword },
        }
    }

    /// Build a "[filter] creatures can't attack" restriction.
    pub fn filtered_cant_attack(source: ObjectId,
                                filter: crate::targets::ObjectFilter,
                                duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::FilteredCantAttack { filter },
        }
    }

    /// Build a "[filter] creatures can't block" restriction.
    pub fn filtered_cant_block(source: ObjectId,
                               filter: crate::targets::ObjectFilter,
                               duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::FilteredCantBlock { filter },
        }
    }

    /// Build a STATIC "[filter] creatures have '<triggered
    /// ability>'" grant (Background statics). The def's `id` should
    /// use the granted range
    /// (`crate::triggers::GRANTED_TRIGGER_ID_BASE + n`); its effect
    /// fn dispatches via the pending trigger's effect_override.
    pub fn filtered_grant_triggered(
        source: ObjectId,
        filter: crate::targets::ObjectFilter,
        ability: crate::triggers::TriggeredAbilityDef,
        duration: Duration,
    ) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::FilteredGrantTriggeredAbility {
                filter, ability: Box::new(ability),
            },
        }
    }

    /// "Enchanted/equipped permanent has '[triggered ability]'" (Curious
    /// Obsession). The ability belongs to whatever the source is attached
    /// to, for as long as it is attached: the grant has the source's
    /// lifetime and timestamp, and ends on detachment (A1.5br). Give the
    /// ability an id in the granted range.
    pub fn attached_grant_triggered(
        source: ObjectId,
        ability: crate::triggers::TriggeredAbilityDef,
        duration: Duration,
    ) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttachedCreatureGrantsTriggered {
                ability: Box::new(ability),
            },
        }
    }

    /// Build a "[this] doesn't untap during its controller's untap
    /// step" restriction.
    pub fn dont_untap(source: ObjectId, target: ObjectId,
                      duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::DontUntapTarget { target },
        }
    }

    /// Build a "[filter] don't untap during their controllers' untap
    /// steps" restriction (Crackdown / Choke / Winter Orb class).
    pub fn filtered_dont_untap(source: ObjectId,
                               filter: crate::targets::ObjectFilter,
                               duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::FilteredDontUntap { filter },
        }
    }

    /// Build "untap [filter] during each other player's untap step"
    /// (Seedborn Muse, Drumbellower). The filter names its controller:
    /// `.controlled_by(You)` for "you control", `this_object()` for "this".
    pub fn untap_in_others_untap_step(source: ObjectId,
                                      filter: crate::targets::ObjectFilter,
                                      duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::FilteredUntapInOthersUntapStep { filter },
        }
    }

    /// Build a "players can't untap more than `max` [filter] during
    /// their untap steps" cap (Damping Field / Smoke class).
    pub fn untap_cap(source: ObjectId,
                     filter: crate::targets::ObjectFilter,
                     max: u32,
                     duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::UntapCap { filter, max },
        }
    }

    /// Build a spell cost modifier ("[filter] spells cost {N}
    /// more/less" — positive delta = tax, negative = reduction).
    pub fn spell_cost_modifier(source: ObjectId,
                               spell_filter: crate::targets::ObjectFilter,
                               caster: crate::targets::ControllerConstraint,
                               generic_delta: i32,
                               duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::SpellCostModifier {
                spell_filter, caster, generic_delta,
            },
        }
    }

    /// "Activated abilities of [filter] permanents cost {N} more/less to
    /// activate" (Training Grounds).
    pub fn ability_cost_modifier(source: ObjectId,
                                 source_filter: crate::targets::ObjectFilter,
                                 generic_delta: i32,
                                 duration: Duration) -> Self {
        Self::ability_cost_modifier_for(
            source, AbilityScope::Permanents, source_filter, generic_delta, duration)
    }

    /// [`Self::ability_cost_modifier`] for abilities other than those of
    /// permanents: "abilities you activate", "cycling abilities you activate".
    pub fn ability_cost_modifier_for(source: ObjectId,
                                 scope: AbilityScope,
                                 source_filter: crate::targets::ObjectFilter,
                                 generic_delta: i32,
                                 duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AbilityCostModifier {
                scope, source_filter, generic_delta,
            },
        }
    }

    /// Build a "[filter] creatures can't be blocked by more than
    /// `max` creature(s)" cap (Familiar Ground).
    pub fn filtered_max_blockers(source: ObjectId,
                                 filter: crate::targets::ObjectFilter,
                                 max: u32,
                                 duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::FilteredMaxBlockers { filter, max },
        }
    }

    /// Build a maximum-hand-size modifier for the source's controller —
    /// `MaxHandSizeMod::NoMaximum` (Reliquary Tower), `SetTo(n)`, or
    /// `Delta(n)`. Usually installed with `Duration::WhileSourceOnBattlefield`.
    pub fn max_hand_size(source: ObjectId,
                         modifier: MaxHandSizeMod,
                         duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::MaxHandSize { modifier },
        }
    }

    /// Build a "you may cast [matching] spells as though they had flash"
    /// timing permission for the source's controller (Vedalken Orrery /
    /// Leyline of Anticipation = `ObjectFilter::default()` matching every
    /// spell; type-narrowed for "cast creature spells as though …").
    pub fn cast_as_though_flash(source: ObjectId,
                                spell_filter: crate::targets::ObjectFilter,
                                duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::CastAsThoughFlash { spell_filter, player: None },
        }
    }

    /// The same permission granted to `player` by a resolved ability, so it
    /// lasts for its duration whether or not the source stays (Teferi,
    /// Time Raveler's +1: sorceries, until `player`'s next turn).
    pub fn cast_as_though_flash_for(source: ObjectId,
                                    player: crate::types::PlayerId,
                                    spell_filter: crate::targets::ObjectFilter,
                                    duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::CastAsThoughFlash { spell_filter, player: Some(player) },
        }
    }

    /// Build a "each [player] can't cast more than `max` [spell_filter]
    /// spell(s) each turn" restriction (Rule of Law = any spell / `Any`
    /// player / max 1; Deafening Silence narrows the filter to
    /// noncreature). Enforced in `legal_actions`.
    pub fn spell_cast_limit(source: ObjectId,
                            spell_filter: crate::targets::ObjectFilter,
                            player: crate::targets::ControllerConstraint,
                            max: u32,
                            duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::SpellCastLimit { spell_filter, player, max },
        }
    }

    /// Build a "you may play the top card of your library" permission for
    /// the source's controller (Future Sight / Oracle of Mul Daya).
    pub fn play_from_top_of_library(source: ObjectId, duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::PlayFromTopOfLibrary,
        }
    }

    /// Build a GLOBAL "[filter] creatures lose [keyword]" removal
    /// (Gravity Sphere) — the filtered sibling of
    /// [`Self::remove_keyword`].
    pub fn filtered_remove_keyword(source: ObjectId,
                                   filter: crate::targets::ObjectFilter,
                                   keyword: KeywordAbility,
                                   duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::FilteredRemoveKeyword { filter, keyword },
        }
    }

    /// Build a Ghostly Prison / Propaganda attack tax protecting the
    /// source's controller.
    pub fn attack_tax(source: ObjectId, generic: u32,
                      duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AttackTax { generic },
        }
    }

    /// Build a "target can't attack" effect (Pacifism-style).
    pub fn cant_attack(source: ObjectId, target: ObjectId,
                       duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::CantAttack { target },
        }
    }

    /// "Target attacks each combat if able" (CR 508.1a). Mirror of
    /// [`Self::cant_attack`]; consumed by `legal_actions` attacker enumeration.
    pub fn must_attack(source: ObjectId, target: ObjectId,
                       duration: Duration) -> Self {
        Self {
            source, layer: Layer::L6Ability, timestamp: 0, duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::MustAttack { target },
        }
    }

    /// "[filter] creatures attack each combat if able" — board-wide must-attack.
    pub fn filtered_must_attack(source: ObjectId,
                                filter: crate::targets::ObjectFilter,
                                duration: Duration) -> Self {
        Self {
            source, layer: Layer::L6Ability, timestamp: 0, duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::FilteredMustAttack { filter },
        }
    }

    /// Build a "target can't be blocked" effect. Mirror of
    /// [`Self::cant_attack`]; consumed by `combat::block_constraints`
    /// (sets the attacker's max blockers to 0). Typically installed
    /// with [`Duration::EndOfTurn`] for "~ can't be blocked this turn".
    pub fn cant_be_blocked(source: ObjectId, target: ObjectId,
                           duration: Duration) -> Self {
        Self {
            source,
            layer: Layer::L6Ability,
            timestamp: 0,
            duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::CantBeBlocked { target },
        }
    }

    /// "Target creature can't block [this turn]", Layer 6. Mirror of
    /// [`Self::cant_attack`]; consumed by `combat::blocker_eligible`.
    pub fn cant_block(source: ObjectId, target: ObjectId,
                      duration: Duration) -> Self {
        Self {
            source, layer: Layer::L6Ability, timestamp: 0, duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::CantBlock { target },
        }
    }

    /// "Target creature assigns combat damage equal to its toughness rather
    /// than its power."
    pub fn assigns_toughness(source: ObjectId, target: ObjectId, duration: Duration) -> Self {
        Self {
            source, layer: Layer::L6Ability, timestamp: 0, duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AssignsToughness { target },
        }
    }

    /// "Each [filter] assigns combat damage equal to its toughness rather than
    /// its power." For "this creature assigns", the filter is only the source.
    pub fn filtered_assigns_toughness(source: ObjectId, filter: crate::targets::ObjectFilter, duration: Duration) -> Self {
        Self {
            source, layer: Layer::L6Ability, timestamp: 0, duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::FilteredAssignsToughness { filter },
        }
    }

    /// "Target loses all abilities", Layer 6.
    pub fn lose_all_abilities(source: ObjectId, target: ObjectId,
                              duration: Duration) -> Self {
        Self {
            source, layer: Layer::L6Ability, timestamp: 0, duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::LoseAllAbilities { target },
        }
    }

    /// "[filter] permanents lose all abilities" (Layer 6) — the board-wide
    /// sibling of [`Self::lose_all_abilities`]. Strips keyword abilities from
    /// every battlefield object matching `filter` (base-characteristics,
    /// recursion-proof). Registry-defined activated/triggered abilities
    /// dispatch off card_id and aren't reachable here (documented partial,
    /// same as the single-target form).
    pub fn filtered_lose_abilities(source: ObjectId,
                                   filter: crate::targets::ObjectFilter,
                                   duration: Duration) -> Self {
        Self {
            source, layer: Layer::L6Ability, timestamp: 0, duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::FilteredLoseAllAbilities { filter },
        }
    }

    /// "[filter] permanents have base power and toughness N/M" (Layer 7b) —
    /// the board-wide sibling of `SetPt`. Sets (not adds) base P/T on every
    /// battlefield object matching `filter`; Layer 7c pumps and 7d counters
    /// stack on top per CR 613.
    pub fn filtered_set_base_pt(source: ObjectId,
                                filter: crate::targets::ObjectFilter,
                                power: i32, toughness: i32,
                                duration: Duration) -> Self {
        Self {
            source, layer: Layer::L7bPTSetting, timestamp: 0, duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::FilteredSetBasePt { filter, power, toughness },
        }
    }

    /// "Target becomes a/an [types] in addition", Layer 4.
    pub fn add_type(source: ObjectId, target: ObjectId,
                    types: crate::types::TypeLine, duration: Duration) -> Self {
        Self {
            source, layer: Layer::L4Type, timestamp: 0, duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AddType { target, types },
        }
    }

    /// Board-wide "[filter] permanents are [types] in addition", Layer 4
    /// (Living Lands / Nature's Revolt — pair with `filtered_set_base_pt`
    /// for the 1/1 body).
    pub fn filtered_add_type(source: ObjectId,
                             filter: crate::targets::ObjectFilter,
                             types: crate::types::TypeLine,
                             duration: Duration) -> Self {
        Self {
            source, layer: Layer::L4Type, timestamp: 0, duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::FilteredAddType { filter, types },
        }
    }

    /// Board-wide "[filter] permanents are [subtypes] in addition to
    /// their other types", Layer 4 (Urborg, Tomb of Yawgmoth).
    pub fn filtered_add_subtypes(source: ObjectId,
                                 filter: crate::targets::ObjectFilter,
                                 subtypes: crate::types::SubtypeSet,
                                 duration: Duration) -> Self {
        Self {
            source, layer: Layer::L4Type, timestamp: 0, duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::FilteredAddSubtypes { filter, subtypes },
        }
    }

    /// "Target becomes [colors]", Layer 5 (replaces the color set).
    pub fn set_color(source: ObjectId, target: ObjectId,
                     colors: crate::types::ColorSet, duration: Duration) -> Self {
        Self {
            source, layer: Layer::L5Color, timestamp: 0, duration,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::SetColor { target, colors },
        }
    }
}

/// The concrete kind of continuous effect. Most cards fit one of the
/// named variants; `Custom` is the escape hatch for exotic effects
/// that don't fit the common shapes.
/// Attachment exemption carried by a protection-granting continuous effect
/// (CR 702.16c / "This effect doesn't remove …").
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum ProtectionExemption {
    /// No attachment exemption — ordinary protection detaches any matching
    /// Aura or Equipment.
    #[default]
    None,
    /// "This effect doesn't remove this Aura." Exempts only the effect's own
    /// `source` Aura (White/Blue/Black/Red/Green Ward, Cho-Manno's Blessing,
    /// Ward of Lights, Floating Shield).
    SourceAura,
    /// "This effect doesn't remove Auras." Exempts every Aura permanent
    /// (Spectra Ward), while still detaching matching non-Aura attachments
    /// such as colored Equipment.
    AllAuras,
    /// "This effect doesn't remove Auras and Equipment you control that are
    /// already attached to it." Exempts the specific `exempt_ids` that were
    /// already attached and controlled by the Aura's controller when the grant
    /// took effect (Benevolent Blessing), provided they remain controlled by
    /// the Aura's controller.
    AlreadyAttachedControlled {
        controller: PlayerId,
        exempt_ids: Vec<ObjectId>,
    },
}

/// One part of the sum a printed `*` stands for
/// ([`ContinuousEffectKind::SetBasePtFromSum`]).
#[derive(Clone, Debug)]
pub enum StarTerm {
    /// The permanents that match any one of these filters, each counted
    /// once: "permanents you control that are Spirits and/or enchantments"
    /// is one term of two filters. Two terms count a permanent that matches
    /// both twice: "the number of Forests you control plus the number of
    /// Treefolk you control".
    Matching(Vec<crate::targets::ObjectFilter>),
    /// The counters of one kind on the source, `each` times over.
    CountersOnSource { kind: CounterKind, each: i32 },
}

/// Whose activated abilities a cost change reaches, before its filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AbilityScope {
    /// "Activated abilities of creatures you control": of permanents, so not
    /// the cycling of a creature card in a hand (CR 109.2).
    Permanents,
    /// "Abilities you activate", "activated abilities": wherever they are.
    AnyZone,
    /// "Cycling abilities you activate" (Fluctuator), typecycling included
    /// (CR 702.29f).
    Cycling,
}

// TODO(serialize): `Custom` carries a bare fn pointer.
#[derive(Clone, Debug)]
pub enum ContinuousEffectKind {
    /// Conditional printed self effect; state-only conditions do not recurse
    /// through characteristic computation. Installed with a source lifetime.
    ConditionalSelf { condition: SourceCondition, modification: SelfModification },
    /// "Target object gets +P/+T until end of turn" (Giant Growth).
    PumpTarget { target: ObjectId, power: i32, toughness: i32 },
    /// "Creatures you control get +P/+T" (Crusade, Glorious Anthem).
    AnthemForController { controller: PlayerId, power: i32, toughness: i32 },
    /// "Target object becomes P/T" (Humility-style 1/1).
    SetPt { target: ObjectId, power: i32, toughness: i32 },
    /// "Target gains [keyword] until end of turn" (Swiftfoot Boots).
    GrantKeywordTarget { target: ObjectId, keyword: KeywordAbility },
    /// "Creatures you control have [keyword]" (lord effects, Class
    /// level statics like "Creatures you control have menace"). The
    /// keyword analogue of [`Self::AnthemForController`].
    GrantKeywordToController { controller: PlayerId, keyword: KeywordAbility },
    /// CR 701.15 — Goad. "That creature attacks each combat if able
    /// and attacks a player other than `goader` if able." Doesn't
    /// modify characteristics; consumed by the legal-action enumerator.
    Goaded { target: ObjectId, goader: PlayerId },
    /// "Target creature can't attack" (Pacifism-style). Doesn't
    /// modify characteristics; consumed by [`crate::legal_actions`].
    CantAttack { target: ObjectId },
    /// "Target creature attacks each combat if able" (CR 508.1a — Juggernaut /
    /// Ulamog's Crusher self-must-attack). A combat REQUIREMENT, not a
    /// characteristic change; consumed by [`crate::legal_actions`] (the
    /// attacker enumerator filters to declarations that include every able
    /// must-attack creature). Mirror of [`Self::CantAttack`].
    MustAttack { target: ObjectId },
    /// "[filter] creatures attack each combat if able" (board-wide must-attack —
    /// Grizzled Anglerfish "{6}: opponents' creatures attack", Instigator).
    /// Filtered sibling of [`Self::MustAttack`].
    FilteredMustAttack { filter: crate::targets::ObjectFilter },
    /// "Target creature can't be blocked [this turn]." Doesn't modify
    /// characteristics; consumed by [`crate::combat`]'s
    /// `block_constraints` (caps the attacker's blockers at 0).
    CantBeBlocked { target: ObjectId },
    /// "Target creature can't block [this turn]" (Goblin Diplomats,
    /// Dragon Hatchling-style). Mirror of [`Self::CantAttack`];
    /// consumed by [`crate::combat::GameState::blocker_eligible`].
    /// Doesn't modify characteristics.
    CantBlock { target: ObjectId },
    /// "Target creature assigns combat damage equal to its toughness rather
    /// than its power" (Bill the Pony). Doesn't modify characteristics;
    /// read by [`GameState::combat_damage_assigned`](crate::state::GameState).
    AssignsToughness { target: ObjectId },
    /// Layer 6 — "Target loses all abilities" (Ovinize / Humility-style,
    /// the per-target form). Clears the in-flight `keywords`. NOTE:
    /// registry-defined activated/triggered abilities are dispatched
    /// off `card_id`, not these characteristics, so this clears
    /// KEYWORD abilities (flying, etc.) but not registry abilities —
    /// a documented partial until abilities migrate into characteristics.
    LoseAllAbilities { target: ObjectId },
    /// Board-wide "[filter] permanents lose all abilities" (Layer 6).
    FilteredLoseAllAbilities { filter: crate::targets::ObjectFilter },
    /// Board-wide "[filter] permanents have base power/toughness N/M"
    /// (Layer 7b) — sets, doesn't add.
    FilteredSetBasePt {
        filter: crate::targets::ObjectFilter,
        power: i32,
        toughness: i32,
    },
    /// Layer 4 — "Target is a/an [types] in addition to its other
    /// types" (Ardenvale Tactician's land animation, "becomes an
    /// artifact", "is also a creature"). ORs `types` into the
    /// in-flight type line (additive — does not remove existing types).
    AddType { target: ObjectId, types: crate::types::TypeLine },
    /// Layer 4 — board-wide "[filter] permanents are [types] in addition
    /// to their other types" (the filtered sibling of [`Self::AddType`]).
    /// "All lands are 1/1 creatures" / "Lands you control are creatures"
    /// = `FilteredAddType { types: CREATURE }` paired with a
    /// [`Self::FilteredSetBasePt`] `1/1` (CR 613: L4 type-add before L7b
    /// P/T-set). ORs `types` into each matching permanent's type line.
    FilteredAddType {
        filter: crate::targets::ObjectFilter,
        types: crate::types::TypeLine,
    },
    /// Layer 4 — board-wide "[filter] permanents are [subtypes] in
    /// addition to their other types" (Urborg, Tomb of Yawgmoth: "Each
    /// land is a Swamp in addition to its other land types"). The
    /// filtered sibling of [`Self::AddSubtypesTarget`]; adds `subtypes`
    /// to each matching permanent's subtypes and removes none. A land
    /// that gains a basic land type this way has that type's mana
    /// ability (CR 305.6), which [`crate::legal_actions`] derives from
    /// the computed subtypes.
    FilteredAddSubtypes {
        filter: crate::targets::ObjectFilter,
        subtypes: crate::types::SubtypeSet,
    },
    /// Layer 5 — "Target becomes [colors]" (becomes black, etc.).
    /// REPLACES the in-flight color set (CR 613.3e: a "becomes" color
    /// effect sets, it doesn't add — use the full intended set, e.g.
    /// black+green for "becomes black and green").
    SetColor { target: ObjectId, colors: crate::types::ColorSet },
    /// CR 702.6 — "Equipped creature gets +P/+T" (Bonesplitter,
    /// Sword of Fire and Ice, etc.). The buff applies to whatever
    /// creature the effect's source (the Equipment) is currently
    /// attached to, looked up dynamically at apply-time via
    /// `state.objects.get(source).attached_to`. When the Equipment
    /// is unattached, the effect is inert. Paired with
    /// [`Duration::WhileSourceOnBattlefield`] the effect auto-
    /// expires when the Equipment leaves play.
    AttachedCreatureGetsPt { power: i32, toughness: i32 },
    /// "Equipped/enchanted creature has [keyword]" — the Layer-6
    /// sibling of [`Self::AttachedCreatureGetsPt`]; follows
    /// `source.attached_to` dynamically, inert while unattached.
    AttachedCreatureGainsKeyword { keyword: KeywordAbility },
    /// "Equipped/enchanted creature has protection from [quality]" with an
    /// explicit CR 702.16c attachment [`ProtectionExemption`] ("This effect
    /// doesn't remove …"). Layer 6; follows `source.attached_to` dynamically.
    AttachedCreatureGainsProtection {
        quality: crate::effects::ProtectionQuality,
        exemption: ProtectionExemption,
    },
    /// Layer 6 — "Target creature loses [keyword] [until end of
    /// turn]" (Radjan Spirit, Crash Landing prep, Cephalid Snitch's
    /// protection strip). REMOVAL: within-layer timestamp order (CR
    /// 613.7) decides against later grants — a grant installed after
    /// this removal re-adds the keyword, one installed before stays
    /// removed.
    RemoveKeywordTarget { target: ObjectId, keyword: KeywordAbility },
    /// Layer 6 — "Equipped creature loses [keyword]" (Colossus Hammer
    /// "loses flying", Executioner's Hood kin). The removal sibling of
    /// [`Self::AttachedCreatureGainsKeyword`]; follows `attached_to`.
    AttachedCreatureLosesKeyword { keyword: KeywordAbility },
    /// Layer 4 — "Equipped/enchanted creature is a [subtype] in
    /// addition to its other types" (Raven Wings "is a Bird", Angelic
    /// Armaments "is an Angel"). ADDITIVE; follows `attached_to` like
    /// the other Attached* kinds. ("Is EVERY creature type" — Runed
    /// Stalactite — is [`Self::AttachedCreatureEveryCreatureType`].)
    AttachedCreatureAddSubtypes { subtypes: crate::types::SubtypeSet },
    /// Layer 4 — "TARGET creature becomes a [subtype] in addition to
    /// its other types" (Vault 87's Mutant, Xu-Ifit's Skeleton): the
    /// targeted sibling of [`Self::AttachedCreatureAddSubtypes`].
    AddSubtypesTarget { target: ObjectId, subtypes: crate::types::SubtypeSet },
    /// Layer 4 — "TARGET creature becomes a [creature type]" with no "in
    /// addition" (Omnibian's Frog, Mild-Mannered Librarian's Werewolf).
    /// SETS: the new creature types replace the ones it had, and its other
    /// subtypes stay (CR 205.1a). An object that was every creature type
    /// is the named ones only.
    SetCreatureTypesTarget { target: ObjectId, subtypes: crate::types::SubtypeSet },
    /// Layer 4 — "Enchanted creature … becomes a [creature type]" (Eaten
    /// by Piranhas' Skeleton): the attached sibling of
    /// [`Self::SetCreatureTypesTarget`]; follows `attached_to`.
    AttachedCreatureSetCreatureTypes { subtypes: crate::types::SubtypeSet },
    /// Layer 4 — "TARGET land becomes an Island" with no "in addition"
    /// (Tidal Warrior). SETS: the new land types replace the ones it had,
    /// and its other subtypes, card types and supertypes stay (CR 305.7).
    /// The land has the mana ability of each basic land type it has now
    /// ([`crate::legal_actions::basic_land_type_abilities`]), and loses its
    /// printed abilities ([`GameState::has_printed_abilities`]).
    SetLandTypesTarget { target: ObjectId, subtypes: crate::types::SubtypeSet },
    /// Layer 4 — "Enchanted land is an Island" (Spreading Seas): the
    /// attached sibling of [`Self::SetLandTypesTarget`].
    AttachedCreatureSetLandTypes { subtypes: crate::types::SubtypeSet },
    /// Layer 4 — "TARGET … becomes a [type] creature" where the text has
    /// it lose its other card types. SETS the card types to `types`: an
    /// instant or sorcery type it had stays, the supertypes stay, and the
    /// subtypes that go with no card type it now has are lost (CR 205.1a).
    /// For "in addition", "still a land" and "becomes an artifact
    /// creature", which retain (CR 205.1b), use [`Self::AddType`].
    SetCardTypesTarget { target: ObjectId, types: crate::types::TypeLine },
    /// Layer 4 — "Enchanted creature … is a Frog creature. (It loses all
    /// other card types and creature types.)" (Frogify): the attached
    /// sibling of [`Self::SetCardTypesTarget`].
    AttachedCreatureSetCardTypes { types: crate::types::TypeLine },
    /// Layer 4 — "TARGET permanent becomes legendary in addition to
    /// its other supertypes" (Origin of Spider-Man's chapter; the
    /// supertype sibling of [`Self::AddSubtypesTarget`]). ADDITIVE.
    AddSupertypesTarget {
        target: ObjectId,
        supertypes: crate::types::SupertypeSet,
    },
    /// Layer 4 — "Equipped creature is an artifact in addition to its
    /// other types" (Silverskin Armor): attached CARD-TYPE add, the
    /// attached sibling of [`Self::AddType`].
    AttachedCreatureAddTypes { types: crate::types::TypeLine },
    /// Layer 4 — "Equipped creature is every creature type"
    /// (Runed Stalactite, Amorphous Axe — changeling templating).
    /// Sets [`crate::objects::Characteristics::every_creature_type`];
    /// layer-aware subtype predicates then treat the creature as
    /// having every subtype (type constraints on filters keep
    /// land/Equipment subtype filters honest in practice).
    AttachedCreatureEveryCreatureType,
    /// Layer 5 — "… and is [color] in addition to its other colors"
    /// (Angelic Armaments' white half). ADDITIVE — contrast
    /// [`Self::SetColor`], which replaces per CR 613.3e.
    AttachedCreatureAddColors { colors: crate::types::ColorSet },
    /// Layer 5 — "Enchanted creature … becomes [color]" with no "in
    /// addition" (Eaten by Piranhas' black): the attached sibling of
    /// [`Self::SetColor`]. SETS: the new colors replace all it had
    /// (CR 105.3).
    AttachedCreatureSetColors { colors: crate::types::ColorSet },
    /// MARKER — "Enchanted/equipped creature can't attack" (Pacifism's
    /// attack half, Faith's Fetters, Bound in Silence). Follows
    /// `source.attached_to` dynamically (the dynamic sibling of
    /// [`Self::CantAttack`], whose `target` is fixed at install time);
    /// consumed by [`GameState::cant_attack`]. Inert while unattached.
    AttachedCreatureCantAttack,
    /// MARKER — "Enchanted/equipped creature is goaded" (CR 701.15b; the
    /// Impetus Auras, Bloodthirsty Blade). Dynamic sibling of
    /// [`Self::Goaded`]: follows `source.attached_to`, and the goading
    /// player is `source`'s controller. Read by
    /// [`GameState::goaders_of`]. Inert while unattached.
    AttachedCreatureGoaded,
    /// MARKER — "Enchanted/equipped creature can't block" (Pacifism's
    /// block half, Pillory of the Sleepless). Dynamic sibling of
    /// [`Self::CantBlock`]; follows `source.attached_to`; consumed by
    /// [`GameState::cant_block`]. Inert while unattached.
    AttachedCreatureCantBlock,
    /// MARKER — "Enchanted/equipped creature has '\[cost\]: \[effect\]'"
    /// (Evanescent Intellect, Squirrel Nest, Murderous Betrayal). Grants
    /// the held [`ActivatedAbilityDef`] to `source.attached_to`; gathered
    /// by [`GameState::granted_activated_for`] and chained into the
    /// host's activated-ability enumeration (the cost — e.g. `{T}` —
    /// applies to the HOST). Inert while unattached; auto-expires when
    /// the Aura/Equipment leaves (the effect is dropped from
    /// `continuous_effects`).
    AttachedCreatureGrantsActivated {
        ability: crate::registry::ActivatedAbilityDef,
    },
    /// MARKER — "[filter] permanents have '\[cost\]: \[effect\]'"
    /// (Rishkar, Peema Renegade). Grants the held [`ActivatedAbilityDef`]
    /// to every battlefield permanent matching `filter`, read from the
    /// source's controller's side and against the permanent's computed
    /// characteristics, so "creature" means a creature now. Gathered by
    /// [`GameState::granted_activated_for`] beside the attachment grants;
    /// the cost applies to the permanent that has the ability. A
    /// permanent stops having it the moment it stops matching, the
    /// source leaves or loses its abilities, or a later "loses all
    /// abilities" takes it away. The ability is boxed so that this
    /// variant does not set the size of every continuous effect.
    FilteredGrantsActivated {
        filter: crate::targets::ObjectFilter,
        ability: Box<crate::registry::ActivatedAbilityDef>,
    },
    /// MARKER — "Enchanted/equipped creature doesn't untap during its
    /// controller's untap step" (Glimmerdust Nap, Ice Over, Encrust).
    /// Dynamic sibling of [`Self::DontUntapTarget`]; follows
    /// `source.attached_to`; consumed by [`GameState::skips_untap`].
    AttachedCreatureDontUntap,
    /// MARKER — "Enchanted/equipped creature can't be blocked"
    /// (Aqueous Form, Aether Tunnel, Cloak of Mists). Dynamic sibling
    /// of [`Self::CantBeBlocked`]; follows `source.attached_to`;
    /// consumed by [`GameState::cant_be_blocked`].
    AttachedCreatureCantBeBlocked,
    /// Layer 2 — "You control enchanted creature" (Control Magic, Steal
    /// Artifact): the controller of the source controls what it is attached
    /// to. Follows `source.attached_to` and the source's own controller. A
    /// marker to the characteristics pipeline, since a controller is not a
    /// characteristic: [`GameState::refresh_control`] applies it.
    AttachedControl,
    /// Layer 2 — "Gain control of target creature": `player` controls
    /// `target`. What [`crate::effects::Effect::ChangeControl`] and
    /// [`crate::effects::Effect::ChangeControlEot`] add; a printed static
    /// uses [`Self::AttachedControl`]. Applied by
    /// [`GameState::refresh_control`], as that one is.
    ControlTarget { target: ObjectId, player: PlayerId },
    /// Layer 7b — "Enchanted creature has base power and toughness
    /// X/Y" / Zendikon-style "becomes an X/Y creature" (Ensoul
    /// Artifact, Lignify, Guardian Zendikon). SETS base P/T (contrast
    /// the ADDITIVE [`Self::AttachedCreatureGetsPt`]); the targeted
    /// sibling of [`Self::SetPt`]. Follows `source.attached_to`.
    AttachedCreatureSetsPt { power: i32, toughness: i32 },
    /// "Equipped/enchanted creature gets +X/+Y where X/Y depend on
    /// board state" (Blackblade Reforged "+1/+1 for each land you
    /// control", Empyrial Armor "+1/+1 for each card in your hand").
    /// The dynamic sibling of [`Self::AttachedCreatureGetsPt`]:
    /// follows `source.attached_to`, and `compute` is called at
    /// apply-time with the SOURCE (the Equipment/Aura) so it can read
    /// the source's controller and count whatever the card names.
    AttachedCreatureGetsPtDynamic {
        compute: fn(&GameState, ObjectId) -> (i32, i32),
    },
    /// "Enchanted/equipped creature gets +`per_power`/+`per_toughness`
    /// for each [filter] permanent" — Blanchwood Armor ("+1/+1 for each
    /// Forest you control"), Aspect of Wolf, Nightmare. The
    /// registry-free counterpart of [`Self::AttachedCreatureGetsPtDynamic`]
    /// for the common board-count case: `filter` is matched against the
    /// battlefield from the SOURCE's controller's perspective (so
    /// `controlled_by(You)` resolves correctly), the count multiplies
    /// the per-match P/T, and the total is added to the host. Follows
    /// `source.attached_to`. Layer 7c, additive.
    AttachedCreatureGetsPtPerMatch {
        filter: crate::targets::ObjectFilter,
        per_power: i32,
        per_toughness: i32,
    },
    /// Layer 7c — GLOBAL FILTERED pump: "[filter] creatures get
    /// +P/+T" beyond the controller-anthem ("creatures with flying
    /// you control get +1/+1", "all Goblins get +1/+0", "white
    /// creatures get -1/-1"). Applicability reads the in-flight
    /// characteristics from the source controller's perspective,
    /// without starting another characteristic computation.
    FilteredPump {
        filter: crate::targets::ObjectFilter,
        power: i32,
        toughness: i32,
    },
    /// Layer 7c — GLOBAL DYNAMIC filtered pump: "[filter] creatures get
    /// +X/+X, where X is …" (knowledge_is_power, meishin). `filter`
    /// selects the buffed creatures (BASE-characteristics match);
    /// `compute(state, source)` yields the per-creature delta. The
    /// dynamic sibling of [`Self::FilteredPump`] / global sibling of
    /// [`Self::AttachedCreatureGetsPtDynamic`]. `compute` must read
    /// state scalars / base counts — a layer-computed read recurses.
    FilteredPumpDynamic {
        filter: crate::targets::ObjectFilter,
        compute: fn(&GameState, ObjectId) -> (i32, i32),
    },
    /// Layer 7c — GLOBAL PER-MATCH filtered pump: "[filter] creatures
    /// get +`per_power`/+`per_toughness` for each [count_filter]
    /// permanent" (hold_the_gates). Both filters match against BASE
    /// characteristics from the source controller's perspective; the
    /// count is taken with `matches_base`, so it NEVER re-enters the
    /// layer system (recursion-proof by construction).
    FilteredPumpPerMatch {
        filter: crate::targets::ObjectFilter,
        count_filter: crate::targets::ObjectFilter,
        per_power: i32,
        per_toughness: i32,
    },
    /// Layer 7a — a SELF characteristic-defining P/T ability: the
    /// source's `*`/`*+N` base P/T resolves to `compute(state, source)`.
    /// SETS (not adds) the in-flight P/T to the computed Fixed values, so
    /// 7c pumps / 7d counters stack on top and a 7b "becomes N/N" still
    /// wins. `compute` must read base characteristics only (Layer-7
    /// recursion guard). Applies only to its own source.
    SetBasePtFromCda { compute: fn(&GameState, ObjectId) -> (i32, i32) },
    /// Layer 7a — a SELF CDA whose `*` is the COUNT of `count_filter`
    /// (matched via `matches_base` from the source's controller's
    /// perspective). SETS the in-flight P/T to (count, count). The filter
    /// variant of [`Self::SetBasePtFromCda`] for the common "equal to the
    /// number of [filter]" case — carries interned subtype symbols the
    /// no-registry compute fn can't, and the base-count never re-enters
    /// Layer 7 (recursion-proof). Applies only to its own source.
    SetBasePtFromMatch { count_filter: crate::targets::ObjectFilter },
    /// Layer 7a — ASYMMETRIC self CDA: one axis = count of `count_filter`
    /// (via `matches_base`), the other = `other_fixed`. `count_is_power`
    /// routes the count to power (else toughness). The asymmetric sibling
    /// of [`Self::SetBasePtFromMatch`] for "0/*" / "*/N" subtype-count CDAs
    /// the symmetric variant and the registry-less compute fn can't express.
    SetBasePtFromMatchAsym {
        count_filter: crate::targets::ObjectFilter,
        count_is_power: bool,
        other_fixed: i32,
    },
    /// Layer 7a — a SELF `*` that is a sum: `base` plus each of `terms`
    /// (A1.5gb). SETS the in-flight power and toughness to that one number.
    /// For what one filter cannot count: a number added ("2 plus the number
    /// of Swamps"), two counts added, a count over "and/or", counters on
    /// the source. The terms carry interned names, which the registry-less
    /// compute fn of [`Self::SetBasePtFromCda`] cannot; the counts read
    /// Layers 1–6 and never enter Layer 7. Applies only to its own source.
    SetBasePtFromSum { base: i32, terms: Vec<StarTerm> },
    /// Layer 6 — global filtered keyword grant ("all Zombies have
    /// menace", "creatures with power 2 or less have shroud"). Same
    /// in-flight-characteristics filter posture as
    /// [`Self::FilteredPump`].
    FilteredGrantKeyword {
        filter: crate::targets::ObjectFilter,
        keyword: KeywordAbility,
    },
    /// Marker — "[filter] creatures can't attack" (Moat templating
    /// via without-flying filters; Peacekeeper-class with default
    /// filter). Consumed by [`GameState::cant_attack`].
    FilteredCantAttack { filter: crate::targets::ObjectFilter },
    /// Marker — "[filter] creatures can't block" (Goblin War Drums
    /// kin, "creatures with power 2 or less can't block"). Consumed
    /// by [`GameState::cant_block`].
    FilteredCantBlock { filter: crate::targets::ObjectFilter },
    /// "Each creature you control assigns combat damage equal to its toughness
    /// rather than its power" (Huatli, the Sun's Heart). [`Self::AssignsToughness`]
    /// for every creature that matches.
    FilteredAssignsToughness { filter: crate::targets::ObjectFilter },
    /// "Enchanted/equipped permanent has '[triggered ability]'": a marker
    /// read by the engine's trigger collection, which offers `ability` to
    /// the permanent the source is attached to. Inert while unattached.
    AttachedCreatureGrantsTriggered {
        ability: Box<crate::triggers::TriggeredAbilityDef>,
    },
    /// Marker — STATIC ability grant to a filtered class: "[filter]
    /// creatures have '<triggered ability>'" (Backgrounds' "Commander
    /// creatures you own have …", Aether Charge-kin). Consumed by the
    /// trigger-collection scan in `engine::collect_pending_triggers`:
    /// each battlefield object matching `filter` (base
    /// characteristics, source-controller perspective) gets the
    /// ability checked against every event while this effect is
    /// live; fires carry the def's effect fn via
    /// `PendingTrigger::effect_override` (no registry entry exists
    /// for granted ids — same dispatch as delayed triggers).
    FilteredGrantTriggeredAbility {
        filter: crate::targets::ObjectFilter,
        ability: Box<crate::triggers::TriggeredAbilityDef>,
    },
    /// Marker — "[this permanent] doesn't untap during its
    /// controller's untap step" (tapped-for-good costs, Exhaust-kin).
    /// Consumed by [`GameState::skips_untap`] in the untap step.
    DontUntapTarget { target: ObjectId },
    /// Marker — "[filter] don't untap during their controllers'
    /// untap steps" (Crackdown, Choke's Islands, Winter Orb / Stasis
    /// templating with broad filters). Filter is matched on BASE
    /// characteristics from the source controller's perspective.
    FilteredDontUntap { filter: crate::targets::ObjectFilter },
    /// Marker — "Untap [filter] during each other player's untap step"
    /// (Seedborn Muse; `this_object()` for Bender's Waterskin). It is part
    /// of that step's turn-based action, not a trigger (CR 502.3).
    /// Consumed by [`GameState::untaps_in_others_untap_step`].
    FilteredUntapInOthersUntapStep { filter: crate::targets::ObjectFilter },
    /// Marker — "players can't untap more than `max` [filter] during
    /// their untap steps" (Damping Field, Smoke, Mungha Wurm).
    /// Enforced in the untap step in deterministic ascending-id order
    /// (the player-choice ordering is a documented stand-in).
    UntapCap { filter: crate::targets::ObjectFilter, max: u32 },
    /// Marker — SPELL cost modifier: "[filter] spells [cast by
    /// caster] cost {N} more/less to cast" (Chill +1 on red spells,
    /// Sphere of Resistance +1 all, Arcane Melee -2 on instants/
    /// sorceries, Thalia-class taxes). `generic_delta` adjusts the
    /// GENERIC component only (colored pips never change; floor 0 —
    /// CR 601.2f). The spell filter matches the CAST FACE's
    /// characteristics; `caster` resolves against the modifier
    /// source's controller. Consumed by
    /// [`GameState::spell_cost_delta`] at cast-cost computation.
    SpellCostModifier {
        spell_filter: crate::targets::ObjectFilter,
        caster: crate::targets::ControllerConstraint,
        generic_delta: i32,
    },
    /// Marker — ACTIVATED-ABILITY cost modifier: "activated abilities
    /// of [filter] permanents [you control] cost {N} less to
    /// activate" (Training Grounds, Heartstone class). The filter
    /// matches the ability's SOURCE. Consumed by
    /// [`GameState::ability_cost_delta`].
    AbilityCostModifier {
        scope: AbilityScope,
        source_filter: crate::targets::ObjectFilter,
        generic_delta: i32,
    },
    /// Marker — "each [filter] creature can't be blocked by more
    /// than `max` creature(s)" (Familiar Ground class). Consumed by
    /// [`crate::combat`]'s `block_constraints` (sets max_blockers).
    FilteredMaxBlockers { filter: crate::targets::ObjectFilter, max: u32 },
    /// Layer 6 — GLOBAL filtered keyword removal: "[filter] creatures
    /// lose [keyword]" (Gravity Sphere "all creatures lose flying",
    /// Mystic Decree). The filtered sibling of
    /// [`Self::RemoveKeywordTarget`]; same base-characteristics
    /// filter posture as [`Self::FilteredPump`].
    FilteredRemoveKeyword {
        filter: crate::targets::ObjectFilter,
        keyword: KeywordAbility,
    },
    /// Marker — Ghostly Prison / Propaganda: "creatures can't attack
    /// [the source's controller] unless their controller pays
    /// {generic} for each attacking creature". Consumed by
    /// [`GameState::attack_tax_total`]; payment is taken from the
    /// attacker's FLOATED mana pool at declaration. No float, no
    /// attack, and nothing floats there now that pools empty as each
    /// step ends: see `apply_declared_attackers` (A1.5cf).
    AttackTax { generic: u32 },
    /// Marker — modifies the SOURCE controller's maximum hand size
    /// (CR 402.2 / 514.1): Reliquary Tower / Thought Vessel
    /// (`NoMaximum`), Library of Leng-ish / "maximum hand size is N"
    /// (`SetTo`), and "+N maximum hand size" (`Delta`). The affected
    /// player is the source's CURRENT controller (so it follows control
    /// changes). Consumed by [`GameState::effective_max_hand_size`] at
    /// the cleanup discard, not by the layer-apply loop.
    MaxHandSize { modifier: MaxHandSizeMod },
    /// Marker — "You may cast [spells matching `spell_filter`] as though
    /// they had flash" (CR 702.8 timing permission: Vedalken Orrery /
    /// Leyline of Anticipation with an all-matching filter, "cast
    /// creature spells as though they had flash" with a type filter).
    /// The permission applies to `player` when set (a resolved ability's
    /// grant, which outlasts its source: Teferi, Time Raveler's +1), and
    /// otherwise to the SOURCE's current controller (a static).
    /// Consumed by `legal_actions` (folds into the instant-speed check),
    /// not by the layer-apply loop.
    CastAsThoughFlash {
        spell_filter: crate::targets::ObjectFilter,
        player: Option<crate::types::PlayerId>,
    },
    /// Marker — "Each [player] can't cast more than `max` [spell_filter]
    /// spell(s) each turn" (Rule of Law / Eidolon of Rhetoric / Arcane
    /// Laboratory = any spell, max 1; Deafening Silence = noncreature;
    /// Ethersworn Canonist = artifact). Enforced in `legal_actions`
    /// against the per-caster this-turn cast count. `player` selects
    /// WHICH players are limited (`Any` = every player).
    SpellCastLimit {
        spell_filter: crate::targets::ObjectFilter,
        player: crate::targets::ControllerConstraint,
        max: u32,
    },
    /// Marker — "You may play the top card of your library" (CR 601.3e:
    /// Future Sight, Oracle of Mul Daya's land half, Vance's Blasting
    /// Cannons). The affected player is the source's CURRENT controller.
    /// `legal_actions` offers the top card as a land play (if a land) or
    /// a `CastModifier::TopOfLibrary` cast (if a nonland spell). The top
    /// card is implicitly visible to its controller for this decision.
    PlayFromTopOfLibrary,
    /// Custom. Called with the object id under consideration, its
    /// in-flight characteristics, and the game state, from which it reads
    /// only what [`crate::char_cache`]'s card-function read rule allows.
    Custom(fn(ObjectId, &mut Characteristics, &GameState)),
}

/// Conditions whose inputs are independent of the characteristic pipeline.
/// Keeping these typed avoids a predicate recursively asking for its own P/T.
#[derive(Clone, Debug)]
pub enum SourceCondition {
    /// Always true while `source` is on the battlefield — lets unconditional
    /// self-statics ("~ can't be blocked", "~ attacks each combat if able",
    /// "~ doesn't untap during your untap step") use `.with_static` +
    /// `NULL_OBJECT_ID` without an ETB trigger.
    Always,
    ControllerHandSizeAtLeast(u32),
    Attacking,
    ControllerDevotionBelow { colors: ColorSet, threshold: u32 },
    /// True while `source`'s controller controls at least `min` battlefield
    /// permanents matching `filter` (Metalcraft:
    /// `ObjectFilter::permanent().with_types(TypeLine::ARTIFACT.into()), min: 3`;
    /// threshold/type-presence statics). Always scoped to `source`'s
    /// controller regardless of `filter.controller`.
    ControllerControlsAtLeast {
        filter: crate::targets::ObjectFilter,
        min: u32,
    },
    /// True while `source` has at least `min` counters of `kind` on it:
    /// "as long as this creature has three or more +1/+1 counters on it".
    CountersAtLeast { kind: crate::types::CounterKind, min: u32 },
}

impl SourceCondition {
    pub fn matches(&self, state: &GameState, source: ObjectId) -> bool {
        self.matches_in_layer(state, source, Layer::L7cPTModifying)
    }

    /// Evaluate the condition while applying an effect in `effect_layer`.
    /// For [`Self::ControllerControlsAtLeast`], the board count is capped
    /// strictly below `effect_layer` so cross-layer cycles are impossible.
    pub(crate) fn matches_in_layer(
        &self,
        state: &GameState,
        source: ObjectId,
        effect_layer: Layer,
    ) -> bool {
        let Some(obj) = state.objects.get(source).filter(|o| o.zone.is_battlefield())
            else { return false; };
        match self {
            Self::Always => true,
            Self::ControllerHandSizeAtLeast(n) =>
                state.objects.count_in_zone(crate::zones::Zone::Hand(obj.controller)) >= *n as usize,
            Self::Attacking => state.combat.as_ref().is_some_and(|c| c.is_attacker(source)),
            Self::ControllerDevotionBelow { colors, threshold } =>
                crate::script::devotion(state, obj.controller, *colors) < *threshold,
            Self::ControllerControlsAtLeast { filter, min } => {
                let mut scoped = filter.clone();
                scoped.controller = Some(crate::targets::ControllerConstraint::You);
                let max_allowed = if effect_layer >= Layer::L7aPTCharacteristicDefining {
                    Some(Layer::L6Ability)
                } else if effect_layer >= Layer::L6Ability {
                    Some(Layer::L5Color)
                } else {
                    None
                };
                state.count_matching_pre_pt_through(&scoped, source, obj.controller, max_allowed)
                    >= *min as usize
            }
            Self::CountersAtLeast { kind, min } => obj.count_counters(*kind) >= *min,
        }
    }
}

#[derive(Clone, Debug)]
pub enum SelfModification {
    ModifyPt { power: i32, toughness: i32 },
    /// Remove the named card types and their associated subtype symbols.
    RemoveTypes { types: TypeLine, subtypes: SubtypeSet },
    /// "…and is a Knight in addition to its other types": add the subtypes
    /// in Layer 4 while the condition holds.
    AddSubtypes(SubtypeSet),
    CantAttackOrBlock,
    /// "~ can't be blocked" (unconditional via `SourceCondition::Always` or
    /// gated by a `SourceCondition`).
    CantBeBlocked,
    /// "~ attacks each combat if able."
    MustAttack,
    /// "~ doesn't untap during your untap step."
    DontUntap,
    /// Grant `keyword` to `source` in Layer 6 while the condition holds
    /// (e.g. Etched Champion's Metalcraft protection from each color).
    GrantKeyword(KeywordAbility),
}

/// How a [`ContinuousEffectKind::MaxHandSize`] effect changes its
/// controller's maximum hand size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaxHandSizeMod {
    /// "You have no maximum hand size." (Reliquary Tower, Thought
    /// Vessel, Spellbook, Venser's Journal.) Overrides everything.
    NoMaximum,
    /// "Your maximum hand size is N." Overrides the format base; the
    /// most permissive `SetTo` wins if several apply.
    SetTo(u32),
    /// "Your maximum hand size is increased/reduced by N." Additive on
    /// top of the (possibly `SetTo`-overridden) base.
    Delta(i32),
}

impl ContinuousEffect {
    /// Do the two come from one ability: one printed static, or one spell or
    /// ability that resolved?
    fn of_one_ability(&self, other: &Self) -> bool {
        match (self.printed, other.printed) {
            (Some(a), Some(b)) => self.source == other.source && a.index == b.index,
            (None, None) => self.made_by.is_some() && self.made_by == other.made_by,
            _ => false,
        }
    }

    /// Is this effect currently LIVE? `WhileSourceShowsFace` dims
    /// while the source shows a different face (and while off the
    /// battlefield); every other duration is live until removed by
    /// its expiry hook.
    pub fn is_live(&self, state: &GameState) -> bool {
        self.duration_is_live(state) && !self.suppressed_by_ability_loss(state)
    }

    /// Has this printed static's source lost the ability that generates
    /// it? True while a "loses all abilities" effect is aimed at the
    /// source, unless the static started applying in a layer before the
    /// one where abilities are removed: such an effect goes on applying
    /// to the same objects in its later layers (CR 613.6). The tag stays
    /// installed, so when the loss ends this same static resumes. Only
    /// loss aimed at the source counts; a filtered loss
    /// ([`ContinuousEffectKind::FilteredLoseAllAbilities`]) does not
    /// suppress statics yet.
    ///
    /// The same goes for a source that has lost its printed abilities in
    /// layer 4 ([`GameState::has_printed_abilities`]), unless the static
    /// started in an earlier layer or earlier in that one.
    pub fn suppressed_by_ability_loss(&self, state: &GameState) -> bool {
        self.printed.is_some_and(|tag| state.continuous_effects.may_end_statics()
            && (tag.first_layer >= Layer::L6Ability && state.has_lost_all_abilities(self.source)
                || state.ended_in_layer_4(self, tag)))
    }

    /// Liveness by duration alone. The layer pipeline filters on this and
    /// asks about ability loss only for the printed statics it is about to
    /// apply; everything else calls [`Self::is_live`].
    #[inline]
    pub(crate) fn duration_is_live(&self, state: &GameState) -> bool {
        match self.duration {
            Duration::WhileSourceShowsFace(face) => {
                state.objects.get(self.source).is_some_and(|o|
                    o.zone.is_battlefield() && o.visible_face == face)
            }
            Duration::WhileControllerTurn => {
                state.objects.get(self.source).is_some_and(|o|
                    o.zone.is_battlefield()
                        && o.controller == state.active_player())
            }
            Duration::WhileSourceEquipped => {
                state.objects.get(self.source).is_some_and(|o|
                    o.zone.is_battlefield()
                        && crate::targets::AttachedFilter::Equipment.is_on(o, state))
            }
            _ => true,
        }
    }
}

impl ContinuousEffectKind {
    /// Does this kind set its own source's base power and toughness, as a
    /// printed `*` does (the `self_pt_*` builders)?
    pub fn sets_own_base_pt(&self) -> bool {
        matches!(self,
            Self::SetBasePtFromCda { .. }
            | Self::SetBasePtFromMatch { .. }
            | Self::SetBasePtFromMatchAsym { .. }
            | Self::SetBasePtFromSum { .. })
    }

    /// A marker changes no characteristic: its own scanner reads it (the
    /// combat restrictions, cost modifiers, granted abilities and the
    /// rest), and the layer pipeline passes over it. Keep this list in
    /// step with the marker arms of `applies_to_in_layer` and `apply`.
    pub fn is_marker(&self) -> bool {
        matches!(self,
            Self::FilteredCantAttack { .. }
            | Self::FilteredMustAttack { .. }
            | Self::FilteredCantBlock { .. }
            | Self::FilteredAssignsToughness { .. }
            | Self::AttachedCreatureCantAttack | Self::AttachedCreatureGoaded
            | Self::AttachedCreatureCantBlock
            | Self::AttachedCreatureDontUntap
            | Self::AttachedCreatureCantBeBlocked
            | Self::AttachedControl
            | Self::ControlTarget { .. }
            | Self::AttachedCreatureGrantsActivated { .. }
            | Self::FilteredGrantsActivated { .. }
            | Self::AttachedCreatureGrantsTriggered { .. }
            | Self::FilteredGrantTriggeredAbility { .. }
            | Self::DontUntapTarget { .. }
            | Self::FilteredDontUntap { .. }
            | Self::FilteredUntapInOthersUntapStep { .. }
            | Self::UntapCap { .. }
            | Self::FilteredMaxBlockers { .. }
            | Self::SpellCostModifier { .. }
            | Self::AbilityCostModifier { .. }
            | Self::AttackTax { .. }
            | Self::MaxHandSize { .. }
            | Self::CastAsThoughFlash { .. }
            | Self::SpellCastLimit { .. }
            | Self::PlayFromTopOfLibrary)
    }

    /// Does this effect variant apply to `object_id`? `source` is the
    /// installer (the permanent that produced the effect) — needed by
    /// variants whose target depends on live state referencing the
    /// source, such as
    /// [`ContinuousEffectKind::AttachedCreatureGetsPt`].
    pub fn applies_to(
        &self,
        object_id: ObjectId,
        source: ObjectId,
        state: &GameState,
    ) -> bool {
        let Some(obj) = state.objects.get(object_id) else { return false; };
        let layer = match self {
            Self::ConditionalSelf {
                modification: SelfModification::RemoveTypes { .. } | SelfModification::AddSubtypes(_),
                ..
            } => Layer::L4Type,
            Self::ConditionalSelf {
                modification: SelfModification::CantAttackOrBlock
                    | SelfModification::CantBeBlocked
                    | SelfModification::MustAttack
                    | SelfModification::DontUntap
                    | SelfModification::GrantKeyword(_),
                ..
            } => Layer::L6Ability,
            _ => Layer::L7cPTModifying,
        };
        self.applies_to_in_layer(object_id, source, None, &obj.characteristics, state, layer)
    }

    /// Which objects [`Self::applies_to_in_layer`] can answer `true` for,
    /// whatever the in-flight characteristics: none (the markers), only one
    /// known object (a target, the source itself, or what the source is
    /// attached to), or any. Exhaustive, so a new kind must be classed here;
    /// `Any` is always a safe answer.
    pub(crate) fn reach(&self, source: ObjectId, state: &GameState) -> Reach {
        match self {
            Self::ConditionalSelf { .. }
            | Self::SetBasePtFromCda { .. }
            | Self::SetBasePtFromMatch { .. }
            | Self::SetBasePtFromMatchAsym { .. }
            | Self::SetBasePtFromSum { .. } => Reach::Only(source),
            Self::PumpTarget { target, .. }
            | Self::SetPt { target, .. }
            | Self::GrantKeywordTarget { target, .. }
            | Self::Goaded { target, .. }
            | Self::CantAttack { target }
            | Self::MustAttack { target }
            | Self::CantBeBlocked { target }
            | Self::CantBlock { target }
            | Self::AssignsToughness { target }
            | Self::LoseAllAbilities { target }
            | Self::AddType { target, .. }
            | Self::RemoveKeywordTarget { target, .. }
            | Self::AddSubtypesTarget { target, .. } | Self::SetCreatureTypesTarget { target, .. }
            | Self::SetLandTypesTarget { target, .. } | Self::SetCardTypesTarget { target, .. }
            | Self::AddSupertypesTarget { target, .. }
            | Self::SetColor { target, .. } => Reach::Only(*target),
            Self::AttachedCreatureGetsPt { .. }
            | Self::AttachedCreatureGainsKeyword { .. }
            | Self::AttachedCreatureGainsProtection { .. }
            | Self::AttachedCreatureGetsPtDynamic { .. }
            | Self::AttachedCreatureGetsPtPerMatch { .. }
            | Self::AttachedCreatureAddSubtypes { .. } | Self::AttachedCreatureSetCreatureTypes { .. }
            | Self::AttachedCreatureSetLandTypes { .. } | Self::AttachedCreatureSetCardTypes { .. }
            | Self::AttachedCreatureAddColors { .. } | Self::AttachedCreatureSetColors { .. }
            | Self::AttachedCreatureAddTypes { .. }
            | Self::AttachedCreatureEveryCreatureType
            | Self::AttachedCreatureSetsPt { .. }
            | Self::AttachedCreatureLosesKeyword { .. } => {
                match state.objects.get(source).and_then(|src| src.attached_to) {
                    Some(host) => Reach::Only(host),
                    None => Reach::None,
                }
            }
            Self::AnthemForController { .. }
            | Self::GrantKeywordToController { .. }
            | Self::FilteredPump { .. }
            | Self::FilteredPumpDynamic { .. }
            | Self::FilteredPumpPerMatch { .. }
            | Self::FilteredRemoveKeyword { .. }
            | Self::FilteredLoseAllAbilities { .. }
            | Self::FilteredSetBasePt { .. }
            | Self::FilteredAddType { .. }
            | Self::FilteredAddSubtypes { .. }
            | Self::FilteredGrantKeyword { .. }
            | Self::Custom(_) => Reach::Any,
            Self::FilteredCantAttack { .. }
            | Self::FilteredMustAttack { .. }
            | Self::FilteredCantBlock { .. }
            | Self::FilteredAssignsToughness { .. }
            | Self::AttachedCreatureCantAttack | Self::AttachedCreatureGoaded
            | Self::AttachedCreatureCantBlock
            | Self::AttachedCreatureDontUntap
            | Self::AttachedCreatureCantBeBlocked
            | Self::AttachedControl
            | Self::ControlTarget { .. }
            | Self::AttachedCreatureGrantsActivated { .. }
            | Self::FilteredGrantsActivated { .. }
            | Self::AttachedCreatureGrantsTriggered { .. }
            | Self::FilteredGrantTriggeredAbility { .. }
            | Self::DontUntapTarget { .. }
            | Self::FilteredDontUntap { .. }
            | Self::FilteredUntapInOthersUntapStep { .. }
            | Self::UntapCap { .. }
            | Self::FilteredMaxBlockers { .. }
            | Self::SpellCostModifier { .. }
            | Self::AbilityCostModifier { .. }
            | Self::AttackTax { .. }
            | Self::MaxHandSize { .. }
            | Self::CastAsThoughFlash { .. }
            | Self::SpellCastLimit { .. }
            | Self::PlayFromTopOfLibrary => Reach::None,
        }
    }

    /// `kept` is the effect's own controller where it keeps one
    /// ([`EffectList::kept_controller`]); without it the source's controller
    /// is asked.
    fn applies_to_in_layer(
        &self, object_id: ObjectId, source: ObjectId, kept: Option<PlayerId>,
        chars: &Characteristics, state: &GameState,
        effect_layer: Layer,
    ) -> bool {
        match self {
            Self::ConditionalSelf { condition, .. } =>
                object_id == source && condition.matches_in_layer(state, source, effect_layer),
            Self::PumpTarget { target, .. }
            | Self::SetPt { target, .. }
            | Self::GrantKeywordTarget { target, .. }
            | Self::Goaded { target, .. }
            | Self::CantAttack { target }
            | Self::MustAttack { target }
            | Self::CantBeBlocked { target }
            | Self::CantBlock { target }
            | Self::AssignsToughness { target }
            | Self::LoseAllAbilities { target }
            | Self::AddType { target, .. }
            | Self::RemoveKeywordTarget { target, .. }
            | Self::AddSubtypesTarget { target, .. } | Self::SetCreatureTypesTarget { target, .. }
            | Self::SetLandTypesTarget { target, .. } | Self::SetCardTypesTarget { target, .. }
            | Self::AddSupertypesTarget { target, .. }
            | Self::SetColor { target, .. } => *target == object_id,
            Self::AnthemForController { controller, .. }
            | Self::GrantKeywordToController { controller, .. } => {
                state.objects.get(object_id).is_some_and(|o|
                    chars.types.is_creature()
                    && o.zone.is_battlefield()
                    && o.controller == *controller)
            }
            Self::AttachedCreatureGetsPt { .. }
            | Self::AttachedCreatureGainsKeyword { .. }
            | Self::AttachedCreatureGainsProtection { .. }
            | Self::AttachedCreatureGetsPtDynamic { .. }
            | Self::AttachedCreatureGetsPtPerMatch { .. }
            | Self::AttachedCreatureAddSubtypes { .. } | Self::AttachedCreatureSetCreatureTypes { .. }
            | Self::AttachedCreatureSetLandTypes { .. } | Self::AttachedCreatureSetCardTypes { .. }
            | Self::AttachedCreatureAddColors { .. } | Self::AttachedCreatureSetColors { .. }
            | Self::AttachedCreatureAddTypes { .. }
            | Self::AttachedCreatureEveryCreatureType
            | Self::AttachedCreatureSetsPt { .. }
            | Self::AttachedCreatureLosesKeyword { .. } => {
                state.objects.get(source)
                    .and_then(|src| src.attached_to)
                    == Some(object_id)
            }
            // Self characteristic-defining ability — applies only to its
            // own source (CR 604.3).
            Self::SetBasePtFromCda { .. }
            | Self::SetBasePtFromMatch { .. }
            | Self::SetBasePtFromMatchAsym { .. }
            | Self::SetBasePtFromSum { .. } => object_id == source,
            Self::FilteredPump { filter, .. }
            | Self::FilteredPumpDynamic { filter, .. }
            | Self::FilteredPumpPerMatch { filter, .. }
            | Self::FilteredRemoveKeyword { filter, .. }
            | Self::FilteredLoseAllAbilities { filter }
            | Self::FilteredSetBasePt { filter, .. }
            | Self::FilteredAddType { filter, .. }
            | Self::FilteredAddSubtypes { filter, .. }
            | Self::FilteredGrantKeyword { filter, .. } => {
                // Battlefield-only, in-flight filter from
                // the effect's controller's perspective.
                let Some(src_ctrl) = kept
                    .or_else(|| state.objects.get(source).map(|s| s.controller))
                    else { return false; };
                state.objects.get(object_id).is_some_and(|o|
                    o.zone.is_battlefield()
                        && filter.matches_in_layer(o, chars, state, source, src_ctrl))
            }
            // Markers: consumed by their scanners, never applied to
            // characteristics.
            Self::FilteredCantAttack { .. }
            | Self::FilteredMustAttack { .. }
            | Self::FilteredCantBlock { .. }
            | Self::FilteredAssignsToughness { .. }
            | Self::AttachedCreatureCantAttack | Self::AttachedCreatureGoaded
            | Self::AttachedCreatureCantBlock
            | Self::AttachedCreatureDontUntap
            | Self::AttachedCreatureCantBeBlocked
            | Self::AttachedControl
            | Self::ControlTarget { .. }
            | Self::AttachedCreatureGrantsActivated { .. }
            | Self::FilteredGrantsActivated { .. }
            | Self::AttachedCreatureGrantsTriggered { .. }
            | Self::FilteredGrantTriggeredAbility { .. }
            | Self::DontUntapTarget { .. }
            | Self::FilteredDontUntap { .. }
            | Self::FilteredUntapInOthersUntapStep { .. }
            | Self::UntapCap { .. }
            | Self::FilteredMaxBlockers { .. }
            | Self::SpellCostModifier { .. }
            | Self::AbilityCostModifier { .. }
            | Self::AttackTax { .. }
            | Self::MaxHandSize { .. }
            | Self::CastAsThoughFlash { .. }
            | Self::SpellCastLimit { .. }
            | Self::PlayFromTopOfLibrary => false,
            Self::Custom(_) => true, // Custom fn decides internally
        }
    }

    /// What an effect of layer 4 or 6 asks of an object before it applies.
    /// One that doesn't apply in the layers, as a restriction doesn't, asks
    /// when all of them are done.
    fn asks(&self) -> Traits {
        match self {
            Self::FilteredAddType { filter, .. }
            | Self::FilteredAddSubtypes { filter, .. }
            | Self::FilteredGrantKeyword { filter, .. }
            | Self::FilteredRemoveKeyword { filter, .. }
            | Self::FilteredLoseAllAbilities { filter } => filter.asks(),
            _ => Traits::default(),
        }
    }

    /// What an effect of layer 4 or 6 can change of an object. A kind that
    /// layer 4 doesn't know is taken to change every type.
    fn changes(&self, layer: Layer) -> Traits {
        let none = Traits::default();
        if layer == Layer::L6Ability { return Traits { keywords: self.may_write_keywords(), ..none }; }
        match self {
            Self::AddType { types, .. }
            | Self::FilteredAddType { types, .. }
            | Self::AttachedCreatureAddTypes { types } => Traits { types: types.0, ..none },
            Self::AddSubtypesTarget { .. }
            | Self::AttachedCreatureAddSubtypes { .. }
            | Self::FilteredAddSubtypes { .. }
            | Self::SetCreatureTypesTarget { .. }
            | Self::AttachedCreatureSetCreatureTypes { .. }
            | Self::AttachedCreatureEveryCreatureType
            | Self::SetLandTypesTarget { .. }
            | Self::AttachedCreatureSetLandTypes { .. }
            | Self::ConditionalSelf { modification: SelfModification::AddSubtypes(_), .. } =>
                Traits { subtypes: true, ..none },
            Self::AddSupertypesTarget { .. } => Traits { supertypes: true, ..none },
            _ => Traits { types: u16::MAX, subtypes: true, supertypes: true, keywords: false },
        }
    }

    /// Does it take the printed abilities of what it applies to, or can it
    /// ([`GameState::has_printed_abilities`])? An effect that sets land types
    /// does, if that is a land (CR 305.7).
    pub(crate) fn takes_printed_abilities(&self) -> bool {
        matches!(self, Self::SetLandTypesTarget { .. } | Self::AttachedCreatureSetLandTypes { .. })
    }

    /// Can [`Self::apply`] change an object's keywords? `true` for the arms
    /// that write `keywords` and for `Custom`, whose function may write any
    /// field. Exhaustive, so a new kind must be classed here. With no such
    /// effect in the list, every object's computed keywords are its printed
    /// ones (the keyword shortcut, D42).
    pub fn may_write_keywords(&self) -> bool {
        match self {
            Self::GrantKeywordTarget { .. }
            | Self::GrantKeywordToController { .. }
            | Self::LoseAllAbilities { .. }
            | Self::FilteredLoseAllAbilities { .. }
            | Self::AttachedCreatureGainsKeyword { .. }
            | Self::AttachedCreatureGainsProtection { .. }
            | Self::RemoveKeywordTarget { .. }
            | Self::AttachedCreatureLosesKeyword { .. }
            | Self::FilteredGrantKeyword { .. }
            | Self::FilteredRemoveKeyword { .. }
            | Self::ConditionalSelf { modification: SelfModification::GrantKeyword(_), .. }
            | Self::AttachedCreatureSetLandTypes { .. } | Self::SetLandTypesTarget { .. }
            | Self::Custom(_) => true,
            Self::ConditionalSelf { .. }
            | Self::PumpTarget { .. }
            | Self::AnthemForController { .. }
            | Self::SetPt { .. }
            | Self::Goaded { .. }
            | Self::CantAttack { .. }
            | Self::MustAttack { .. }
            | Self::FilteredMustAttack { .. }
            | Self::CantBeBlocked { .. }
            | Self::CantBlock { .. }
            | Self::AssignsToughness { .. }
            | Self::FilteredSetBasePt { .. }
            | Self::AddType { .. }
            | Self::FilteredAddType { .. }
            | Self::FilteredAddSubtypes { .. }
            | Self::SetColor { .. }
            | Self::AttachedCreatureGetsPt { .. }
            | Self::AttachedCreatureAddSubtypes { .. } | Self::AttachedCreatureSetCreatureTypes { .. }
            | Self::AttachedCreatureSetCardTypes { .. }
            | Self::AddSubtypesTarget { .. } | Self::SetCreatureTypesTarget { .. }
            | Self::SetCardTypesTarget { .. }
            | Self::AddSupertypesTarget { .. }
            | Self::AttachedCreatureAddTypes { .. }
            | Self::AttachedCreatureEveryCreatureType
            | Self::AttachedCreatureAddColors { .. } | Self::AttachedCreatureSetColors { .. }
            | Self::AttachedCreatureCantAttack | Self::AttachedCreatureGoaded
            | Self::AttachedCreatureCantBlock
            | Self::AttachedCreatureGrantsActivated { .. }
            | Self::FilteredGrantsActivated { .. }
            | Self::AttachedCreatureDontUntap
            | Self::AttachedCreatureCantBeBlocked
            | Self::AttachedControl
            | Self::ControlTarget { .. }
            | Self::AttachedCreatureSetsPt { .. }
            | Self::AttachedCreatureGetsPtDynamic { .. }
            | Self::AttachedCreatureGetsPtPerMatch { .. }
            | Self::FilteredPump { .. }
            | Self::FilteredPumpDynamic { .. }
            | Self::FilteredPumpPerMatch { .. }
            | Self::SetBasePtFromCda { .. }
            | Self::SetBasePtFromMatch { .. }
            | Self::SetBasePtFromMatchAsym { .. }
            | Self::SetBasePtFromSum { .. }
            | Self::FilteredCantAttack { .. }
            | Self::FilteredCantBlock { .. }
            | Self::FilteredAssignsToughness { .. }
            | Self::AttachedCreatureGrantsTriggered { .. }
            | Self::FilteredGrantTriggeredAbility { .. }
            | Self::DontUntapTarget { .. }
            | Self::FilteredDontUntap { .. }
            | Self::FilteredUntapInOthersUntapStep { .. }
            | Self::UntapCap { .. }
            | Self::SpellCostModifier { .. }
            | Self::AbilityCostModifier { .. }
            | Self::FilteredMaxBlockers { .. }
            | Self::AttackTax { .. }
            | Self::MaxHandSize { .. }
            | Self::CastAsThoughFlash { .. }
            | Self::SpellCastLimit { .. }
            | Self::PlayFromTopOfLibrary => false,
        }
    }

    /// The one object this kind names as its target, for the kinds that
    /// name one. Exhaustive, so a new kind must be classed here: an effect
    /// written against the [`crate::objects::NULL_OBJECT_ID`] placeholder is
    /// pointed at a real object through this
    /// ([`ContinuousEffect::for_object`]).
    pub(crate) fn target_mut(&mut self) -> Option<&mut ObjectId> {
        match self {
            Self::PumpTarget { target, .. }
            | Self::SetPt { target, .. }
            | Self::GrantKeywordTarget { target, .. }
            | Self::Goaded { target, .. }
            | Self::CantAttack { target, .. }
            | Self::MustAttack { target, .. }
            | Self::CantBeBlocked { target, .. }
            | Self::CantBlock { target, .. }
            | Self::AssignsToughness { target, .. }
            | Self::LoseAllAbilities { target, .. }
            | Self::AddType { target, .. }
            | Self::SetColor { target, .. }
            | Self::RemoveKeywordTarget { target, .. }
            | Self::AddSubtypesTarget { target, .. }
            | Self::SetCreatureTypesTarget { target, .. }
            | Self::SetLandTypesTarget { target, .. }
            | Self::SetCardTypesTarget { target, .. }
            | Self::AddSupertypesTarget { target, .. }
            | Self::ControlTarget { target, .. }
            | Self::DontUntapTarget { target, .. } => Some(target),
            Self::ConditionalSelf { .. }
            | Self::AnthemForController { .. }
            | Self::GrantKeywordToController { .. }
            | Self::FilteredMustAttack { .. }
            | Self::FilteredLoseAllAbilities { .. }
            | Self::FilteredSetBasePt { .. }
            | Self::FilteredAddType { .. }
            | Self::FilteredAddSubtypes { .. }
            | Self::AttachedCreatureGetsPt { .. }
            | Self::AttachedCreatureGainsKeyword { .. }
            | Self::AttachedCreatureGainsProtection { .. }
            | Self::AttachedCreatureLosesKeyword { .. }
            | Self::AttachedCreatureAddSubtypes { .. }
            | Self::AttachedCreatureSetCreatureTypes { .. }
            | Self::AttachedCreatureSetLandTypes { .. }
            | Self::AttachedCreatureSetCardTypes { .. }
            | Self::AttachedCreatureAddTypes { .. }
            | Self::AttachedCreatureEveryCreatureType
            | Self::AttachedCreatureAddColors { .. }
            | Self::AttachedCreatureSetColors { .. }
            | Self::AttachedCreatureCantAttack | Self::AttachedCreatureGoaded
            | Self::AttachedCreatureCantBlock
            | Self::AttachedCreatureGrantsActivated { .. }
            | Self::FilteredGrantsActivated { .. }
            | Self::AttachedCreatureDontUntap
            | Self::AttachedCreatureCantBeBlocked
            | Self::AttachedControl
            | Self::AttachedCreatureSetsPt { .. }
            | Self::AttachedCreatureGetsPtDynamic { .. }
            | Self::AttachedCreatureGetsPtPerMatch { .. }
            | Self::FilteredPump { .. }
            | Self::FilteredPumpDynamic { .. }
            | Self::FilteredPumpPerMatch { .. }
            | Self::SetBasePtFromCda { .. }
            | Self::SetBasePtFromMatch { .. }
            | Self::SetBasePtFromMatchAsym { .. }
            | Self::SetBasePtFromSum { .. }
            | Self::FilteredGrantKeyword { .. }
            | Self::FilteredCantAttack { .. }
            | Self::FilteredCantBlock { .. }
            | Self::FilteredAssignsToughness { .. }
            | Self::AttachedCreatureGrantsTriggered { .. }
            | Self::FilteredGrantTriggeredAbility { .. }
            | Self::FilteredDontUntap { .. }
            | Self::FilteredUntapInOthersUntapStep { .. }
            | Self::UntapCap { .. }
            | Self::SpellCostModifier { .. }
            | Self::AbilityCostModifier { .. }
            | Self::FilteredMaxBlockers { .. }
            | Self::FilteredRemoveKeyword { .. }
            | Self::AttackTax { .. }
            | Self::MaxHandSize { .. }
            | Self::CastAsThoughFlash { .. }
            | Self::SpellCastLimit { .. }
            | Self::PlayFromTopOfLibrary
            | Self::Custom(..) => None,
        }
    }

    /// Can [`Self::apply`] change an object's subtypes: give it one it does
    /// not have, or take one it was printed with? `true` for the arms that
    /// add or set subtypes, for the ones that set card types (a subtype
    /// goes with its card type) and for `Custom`, whose function may write
    /// any field. A filter that reads subtypes takes the printed ones
    /// while no such effect is in the list. Exhaustive, so a new kind must be
    /// classed here. With no such effect and no copy effect in the list, no
    /// permanent has a basic land type it was not printed with, so none
    /// has the mana ability such a type gives (CR 305.6), and
    /// [`crate::legal_actions::basic_land_type_abilities`] skips the layer
    /// pipeline.
    pub fn may_add_subtypes(&self) -> bool {
        match self {
            Self::AttachedCreatureAddSubtypes { .. } | Self::AttachedCreatureSetCreatureTypes { .. }
            | Self::AttachedCreatureSetLandTypes { .. } | Self::AttachedCreatureSetCardTypes { .. }
            | Self::AddSubtypesTarget { .. } | Self::SetCreatureTypesTarget { .. }
            | Self::SetLandTypesTarget { .. } | Self::SetCardTypesTarget { .. }
            | Self::FilteredAddSubtypes { .. }
            | Self::ConditionalSelf { modification: SelfModification::AddSubtypes(_), .. }
            | Self::Custom(_) => true,
            Self::AbilityCostModifier { .. }
            | Self::AddSupertypesTarget { .. }
            | Self::AddType { .. }
            | Self::AnthemForController { .. }
            | Self::AttachedCreatureAddColors { .. } | Self::AttachedCreatureSetColors { .. }
            | Self::AttachedCreatureAddTypes { .. }
            | Self::AttachedCreatureCantAttack | Self::AttachedCreatureGoaded
            | Self::AttachedCreatureCantBeBlocked
            | Self::AttachedControl
            | Self::ControlTarget { .. }
            | Self::AttachedCreatureCantBlock
            | Self::AttachedCreatureDontUntap
            | Self::AttachedCreatureEveryCreatureType
            | Self::AttachedCreatureGainsKeyword { .. }
            | Self::AttachedCreatureGainsProtection { .. }
            | Self::AttachedCreatureGetsPt { .. }
            | Self::AttachedCreatureGetsPtDynamic { .. }
            | Self::AttachedCreatureGetsPtPerMatch { .. }
            | Self::AttachedCreatureGrantsActivated { .. }
            | Self::AttachedCreatureGrantsTriggered { .. }
            | Self::AttachedCreatureLosesKeyword { .. }
            | Self::AttachedCreatureSetsPt { .. }
            | Self::AttackTax { .. }
            | Self::CantAttack { .. }
            | Self::CantBeBlocked { .. }
            | Self::CantBlock { .. }
            | Self::AssignsToughness { .. }
            | Self::CastAsThoughFlash { .. }
            | Self::ConditionalSelf { .. }
            | Self::DontUntapTarget { .. }
            | Self::FilteredAddType { .. }
            | Self::FilteredCantAttack { .. }
            | Self::FilteredCantBlock { .. }
            | Self::FilteredAssignsToughness { .. }
            | Self::FilteredDontUntap { .. }
            | Self::FilteredUntapInOthersUntapStep { .. }
            | Self::FilteredGrantKeyword { .. }
            | Self::FilteredGrantTriggeredAbility { .. }
            | Self::FilteredGrantsActivated { .. }
            | Self::FilteredLoseAllAbilities { .. }
            | Self::FilteredMaxBlockers { .. }
            | Self::FilteredMustAttack { .. }
            | Self::FilteredPump { .. }
            | Self::FilteredPumpDynamic { .. }
            | Self::FilteredPumpPerMatch { .. }
            | Self::FilteredRemoveKeyword { .. }
            | Self::FilteredSetBasePt { .. }
            | Self::Goaded { .. }
            | Self::GrantKeywordTarget { .. }
            | Self::GrantKeywordToController { .. }
            | Self::LoseAllAbilities { .. }
            | Self::MaxHandSize { .. }
            | Self::MustAttack { .. }
            | Self::PlayFromTopOfLibrary
            | Self::PumpTarget { .. }
            | Self::RemoveKeywordTarget { .. }
            | Self::SetBasePtFromCda { .. }
            | Self::SetBasePtFromMatch { .. }
            | Self::SetBasePtFromMatchAsym { .. }
            | Self::SetBasePtFromSum { .. }
            | Self::SetColor { .. }
            | Self::SetPt { .. }
            | Self::SpellCastLimit { .. }
            | Self::SpellCostModifier { .. }
            | Self::UntapCap { .. } => false,
        }
    }

    /// Apply this effect to `chars` (the in-flight characteristics
    /// of `object_id`). `source` is the installer (the permanent
    /// that produced the effect) — needed by variants whose value is
    /// computed relative to the source, such as
    /// [`Self::AttachedCreatureGetsPtDynamic`]. `kept` is the effect's own
    /// controller where it keeps one ([`EffectList::kept_controller`]).
    pub fn apply(
        &self,
        object_id: ObjectId,
        source: ObjectId,
        kept: Option<PlayerId>,
        chars: &mut Characteristics,
        state: &GameState,
    ) {
        match self {
            Self::ConditionalSelf { modification, .. } => match modification {
                SelfModification::ModifyPt { power, toughness } => add_to_pt(chars, *power, *toughness),
                SelfModification::RemoveTypes { types, subtypes } => {
                    chars.types.0 &= !types.0;
                    chars.subtypes.0.retain(|subtype| !subtypes.contains(*subtype));
                }
                SelfModification::AddSubtypes(subtypes) => {
                    for subtype in subtypes.0.iter() { chars.subtypes.0.insert(*subtype); }
                }
                SelfModification::CantAttackOrBlock
                | SelfModification::CantBeBlocked
                | SelfModification::MustAttack
                | SelfModification::DontUntap => {}
                SelfModification::GrantKeyword(kw) => gain_keyword_from(chars, kw, source, state),
            },
            Self::PumpTarget { power, toughness, .. }
            | Self::AnthemForController { power, toughness, .. }
            | Self::AttachedCreatureGetsPt { power, toughness } => {
                add_to_pt(chars, *power, *toughness);
            }
            Self::AttachedCreatureGetsPtDynamic { compute } => {
                let (power, toughness) = compute(state, source);
                add_to_pt(chars, power, toughness);
            }
            Self::AttachedCreatureGetsPtPerMatch { filter, per_power, per_toughness } => {
                let who = state.objects.get(source).map(|s| s.controller).unwrap_or(0);
                // Layer 1–6 count — respects type/subtype/color/keyword changes
                // (crewed Vehicles, Urborg) while staying recursion-proof at Layer 7.
                let n = state.count_matching_pre_pt(filter, source, who) as i32;
                add_to_pt(chars, per_power * n, per_toughness * n);
            }
            Self::AttachedCreatureAddSubtypes { subtypes }
            | Self::AddSubtypesTarget { subtypes, .. }
            | Self::FilteredAddSubtypes { subtypes, .. } => {
                chars.subtypes.0.extend(subtypes.0.iter().copied());
            }
            Self::AttachedCreatureSetCreatureTypes { subtypes }
            | Self::SetCreatureTypesTarget { subtypes, .. } => {
                chars.subtypes.set_creature_types(subtypes);
                chars.every_creature_type = false;
            }
            Self::AttachedCreatureSetLandTypes { subtypes }
            | Self::SetLandTypesTarget { subtypes, .. } => {
                chars.subtypes.set_land_types(subtypes);
                if chars.types.is_land() { chars.lose_printed_abilities(); }
            }
            Self::AttachedCreatureSetCardTypes { types }
            | Self::SetCardTypesTarget { types, .. } => {
                use crate::types::TypeLine;
                let spell = chars.types.0 & (TypeLine::INSTANT | TypeLine::SORCERY);
                chars.types = TypeLine(types.0 | spell);
                chars.subtypes.keep_those_of(chars.types);
                if chars.types.0 & (TypeLine::CREATURE | TypeLine::KINDRED) == 0 {
                    chars.every_creature_type = false;
                }
            }
            Self::AttachedCreatureAddTypes { types } => {
                chars.types = crate::types::TypeLine(chars.types.0 | types.0);
            }
            Self::AddSupertypesTarget { supertypes, .. } => {
                chars.supertypes = crate::types::SupertypeSet(
                    chars.supertypes.0 | supertypes.0);
            }
            Self::AttachedCreatureEveryCreatureType => {
                chars.every_creature_type = true;
            }
            Self::RemoveKeywordTarget { keyword, .. }
            | Self::AttachedCreatureLosesKeyword { keyword } => {
                chars.keywords.retain(|k| k != keyword);
            }
            Self::FilteredPump { power, toughness, .. } => {
                add_to_pt(chars, *power, *toughness);
            }
            Self::FilteredPumpDynamic { compute, .. } => {
                let (power, toughness) = compute(state, source);
                add_to_pt(chars, power, toughness);
            }
            Self::SetBasePtFromCda { compute } => {
                // CR 604.3 / Layer 7a — resolve the `*` to a Fixed value
                // (SET, not add) so 7c pumps / 7d counters stack on top.
                let (power, toughness) = compute(state, source);
                chars.power = Some(PtValue::Fixed(power));
                chars.toughness = Some(PtValue::Fixed(toughness));
            }
            Self::SetBasePtFromMatch { count_filter } => {
                let who = state.objects.get(source)
                    .map(|s| s.controller).unwrap_or(0);
                // Layer 1–6 count — recursion-proof at Layer 7a while seeing
                // animated lands and crewed Vehicles (A1.5cm).
                let n = state.count_matching_pre_pt(count_filter, source, who) as i32;
                chars.power = Some(PtValue::Fixed(n));
                chars.toughness = Some(PtValue::Fixed(n));
            }
            Self::SetBasePtFromMatchAsym { count_filter, count_is_power, other_fixed } => {
                let who = state.objects.get(source)
                    .map(|s| s.controller).unwrap_or(0);
                let n = state.count_matching_pre_pt(count_filter, source, who) as i32;
                let (p, t) = if *count_is_power { (n, *other_fixed) }
                             else { (*other_fixed, n) };
                chars.power = Some(PtValue::Fixed(p));
                chars.toughness = Some(PtValue::Fixed(t));
            }
            Self::SetBasePtFromSum { base, terms } => {
                let n = state.star_sum(*base, terms, source);
                chars.power = Some(PtValue::Fixed(n));
                chars.toughness = Some(PtValue::Fixed(n));
            }
            Self::FilteredPumpPerMatch {
                count_filter, per_power, per_toughness, ..
            } => {
                let who = kept
                    .or_else(|| state.objects.get(source).map(|s| s.controller))
                    .unwrap_or(0);
                // Layer 1–6 count — recursion-proof at Layer 7c while seeing
                // animated lands, crewed Vehicles, and subtype grants (A1.5cm).
                let n = state.count_matching_pre_pt(count_filter, source, who) as i32;
                add_to_pt(chars, per_power * n, per_toughness * n);
            }
            Self::FilteredGrantKeyword { keyword, .. } => gain_keyword_from(chars, keyword, source, state),
            Self::FilteredRemoveKeyword { keyword, .. } => {
                chars.keywords.retain(|k| k != keyword);
            }
            Self::FilteredCantAttack { .. }
            | Self::FilteredMustAttack { .. }
            | Self::FilteredCantBlock { .. }
            | Self::FilteredAssignsToughness { .. }
            | Self::AttachedCreatureCantAttack | Self::AttachedCreatureGoaded
            | Self::AttachedCreatureCantBlock
            | Self::AttachedCreatureDontUntap
            | Self::AttachedCreatureCantBeBlocked
            | Self::AttachedControl
            | Self::ControlTarget { .. }
            | Self::AttachedCreatureGrantsActivated { .. }
            | Self::FilteredGrantsActivated { .. }
            | Self::AttachedCreatureGrantsTriggered { .. }
            | Self::FilteredGrantTriggeredAbility { .. }
            | Self::DontUntapTarget { .. }
            | Self::FilteredDontUntap { .. }
            | Self::FilteredUntapInOthersUntapStep { .. }
            | Self::UntapCap { .. }
            | Self::FilteredMaxBlockers { .. }
            | Self::SpellCostModifier { .. }
            | Self::AbilityCostModifier { .. }
            | Self::AttackTax { .. }
            | Self::MaxHandSize { .. }
            | Self::CastAsThoughFlash { .. }
            | Self::SpellCastLimit { .. }
            | Self::PlayFromTopOfLibrary => {} // markers
            Self::AttachedCreatureAddColors { colors } => {
                chars.colors = crate::types::ColorSet(chars.colors.0 | colors.0);
            }
            Self::AttachedCreatureSetColors { colors } => { chars.colors = *colors; }
            Self::SetPt { power, toughness, .. }
            | Self::AttachedCreatureSetsPt { power, toughness } => {
                chars.power = Some(PtValue::Fixed(*power));
                chars.toughness = Some(PtValue::Fixed(*toughness));
            }
            Self::GrantKeywordTarget { keyword, .. }
            | Self::GrantKeywordToController { keyword, .. } => gain_keyword(chars, keyword),
            Self::AttachedCreatureGainsKeyword { keyword } => gain_keyword_from(chars, keyword, source, state),
            Self::AttachedCreatureGainsProtection { quality, .. } =>
                gain_keyword_from(chars, &KeywordAbility::Protection(quality.clone()), source, state),
            Self::Goaded { .. }
            | Self::CantAttack { .. }
            | Self::MustAttack { .. }
            | Self::CantBeBlocked { .. }
            | Self::CantBlock { .. }
            | Self::AssignsToughness { .. } => {
                // No characteristic modification — these are
                // combat-time modifiers consumed by `legal_actions`
                // (attack) / `combat` (block).
            }
            Self::LoseAllAbilities { .. }
            | Self::FilteredLoseAllAbilities { .. } => {
                // Layer 6 — strip keyword abilities. Registry-defined
                // activated/triggered abilities dispatch off card_id and
                // aren't reachable here (documented partial).
                chars.keywords.clear();
            }
            Self::FilteredSetBasePt { power, toughness, .. } => {
                // Layer 7b — SET base P/T (7c pumps / 7d counters stack on top).
                chars.power = Some(PtValue::Fixed(*power));
                chars.toughness = Some(PtValue::Fixed(*toughness));
            }
            Self::AddType { types, .. }
            | Self::FilteredAddType { types, .. } => {
                // Layer 4 — additive: OR the new type bits in.
                chars.types.0 |= types.0;
            }
            Self::SetColor { colors, .. } => {
                // Layer 5 — "becomes [colors]" replaces the color set.
                chars.colors = *colors;
            }
            Self::Custom(f) => f(object_id, chars, state),
        }
    }
}

/// The objects an effect kind can apply to: see [`ContinuousEffectKind::reach`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reach {
    None,
    Only(ObjectId),
    Any,
}

impl Reach {
    fn may_be(self, id: ObjectId) -> bool { self == Reach::Any || self == Reach::Only(id) }
}

/// A keyword gained from an effect. An object has most keywords once
/// however many effects grant them. Those of which each instance triggers
/// separately are counted: ward (CR 702.21a), flanking (702.25b), battle cry
/// (702.91b) and prowess (702.108b); and so is toxic, whose values are added
/// up (702.164b). No registered card grants another keyword that would be.
fn gain_keyword(chars: &mut Characteristics, keyword: &KeywordAbility) {
    use KeywordAbility as K;
    let counted = matches!(keyword, K::Ward(_) | K::Flanking | K::BattleCry | K::Prowess | K::Toxic(_));
    if counted || !chars.keywords.contains(keyword) {
        chars.keywords.push(keyword.clone());
    }
}

/// `quality` as a static ability of `source` grants it: "the chosen color" is
/// the color chosen as `source` entered, and nothing if none was.
fn quality_granted_by(
    quality: &crate::effects::ProtectionQuality, source: ObjectId, state: &GameState,
) -> Option<crate::effects::ProtectionQuality> {
    use crate::effects::ProtectionQuality as Q;
    match quality {
        Q::ChosenColor => state.objects.get(source)?.chosen_color.map(Q::Color),
        other => Some(other.clone()),
    }
}

/// [`gain_keyword`] for a keyword that a static ability of `source` grants.
fn gain_keyword_from(chars: &mut Characteristics, keyword: &KeywordAbility, source: ObjectId, state: &GameState) {
    match keyword {
        KeywordAbility::Protection(quality) => {
            if let Some(quality) = quality_granted_by(quality, source, state) {
                gain_keyword(chars, &KeywordAbility::Protection(quality));
            }
        }
        other => gain_keyword(chars, other),
    }
}

/// What of an object an effect asks, or can change: its card types (as
/// [`TypeLine`] bits), subtypes, supertypes and keywords.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Traits {
    pub types: u16,
    pub subtypes: bool,
    pub supertypes: bool,
    pub keywords: bool,
}

impl Traits {
    fn with(self, o: Self) -> Self {
        Traits { types: self.types | o.types, subtypes: self.subtypes | o.subtypes,
            supertypes: self.supertypes | o.supertypes, keywords: self.keywords | o.keywords }
    }

    fn meet(self, o: Self) -> bool {
        self.types & o.types != 0 || self.subtypes && o.subtypes
            || self.supertypes && o.supertypes || self.keywords && o.keywords
    }
}

/// Can one of these effects, all of `layer` and in timestamp order, change
/// what another ability asked before it? If not, that order stands on every
/// board: whatever an ability could wait for has come first.
fn may_wait(here: &[&ContinuousEffect], layer: Layer) -> bool {
    let mut later = Traits::default();
    here.iter().enumerate().rev().any(|(i, a)| {
        let asks = a.kind.asks();
        let waits = asks.meet(later) && here[i + 1..].iter()
            .any(|b| asks.meet(b.kind.changes(layer)) && !a.of_one_ability(b));
        later = later.with(a.kind.changes(layer));
        waits
    })
}

/// One ability's effects of a layer, by their places in the list. They apply
/// as one step.
struct Step<'a> {
    effects: Vec<(u32, &'a ContinuousEffect)>,
    asks: Traits,
    changes: Traits,
    /// The permanent this is a printed ability of, if the ability starts in
    /// layer 4 and so ends when that permanent loses it there.
    printed_on: Option<ObjectId>,
    takes_abilities: bool,
}

impl<'a> Step<'a> {
    fn of(i: u32, e: &'a ContinuousEffect) -> Self {
        let mut step = Step { effects: Vec::new(), asks: Traits::default(), changes: Traits::default(),
            printed_on: e.printed.filter(|tag| tag.first_layer == Layer::L4Type).map(|_| e.source),
            takes_abilities: false };
        step.add(i, e);
        step
    }

    fn add(&mut self, i: u32, e: &'a ContinuousEffect) {
        self.takes_abilities |= e.kind.takes_printed_abilities();
        self.effects.push((i, e));
        self.asks = self.asks.with(e.kind.asks());
        self.changes = self.changes.with(e.kind.changes(e.layer));
    }
}

/// Where one comes from an effect by going to what it waits for, and on.
#[derive(PartialEq)]
enum Waits {
    /// Nowhere: it waits for nothing.
    ForNothing,
    /// To one that waits for nothing and so goes first.
    ForAnother,
    /// Round and round.
    InLoops,
}

/// Of `n` effects in timestamp order, the one that applies next (CR 613.8b):
/// the first that waits for nothing, or only for effects that wait for it in
/// turn. `depends_on(a, b)` says whether `a` waits for `b` as things are now;
/// ask again after each effect (CR 613.8c).
pub(crate) fn next_by_dependency(n: usize, depends_on: impl Fn(usize, usize) -> bool) -> usize {
    // Marks what `a` waits for, directly or not, until one waits for nothing.
    fn follow(a: usize, reached: &mut [bool], depends_on: &impl Fn(usize, usize) -> bool) -> Waits {
        let mut waits = Waits::ForNothing;
        for b in 0..reached.len() {
            if (reached[b] && waits != Waits::ForNothing) || !depends_on(a, b) { continue; }
            waits = Waits::InLoops;
            if !std::mem::replace(&mut reached[b], true) && follow(b, reached, depends_on) != Waits::InLoops {
                return Waits::ForAnother;
            }
        }
        waits
    }
    let from = |i: usize| {
        let mut reached = vec![false; n];
        (follow(i, &mut reached, &depends_on), reached)
    };
    (0..n).find(|&i| match from(i) {
        (Waits::ForNothing, _) => true,
        (Waits::ForAnother, _) => false,
        (Waits::InLoops, reached) => (0..n).all(|b| !reached[b] || from(b).1[i]),
    }).expect("a dependency that never ends is a loop")
}

/// An object part way through the layers.
#[derive(Clone)]
struct InFlight {
    id: ObjectId,
    chars: Characteristics,
    /// The printed statics of several parts that have come to it, by source
    /// and place there, and whether each applied (CR 613.6).
    groups: Vec<((ObjectId, u16), bool)>,
}

/// Add a P/T delta to fixed-value characteristics. Leaves
/// `PtValue::Star`/`StarPlus` alone (those are CDA territory, Layer 7a).
fn add_to_pt(chars: &mut Characteristics, p: i32, t: i32) {
    if p != 0 {
        if let Some(PtValue::Fixed(n)) = chars.power.as_mut() { *n += p; }
    }
    if t != 0 {
        if let Some(PtValue::Fixed(n)) = chars.toughness.as_mut() { *n += t; }
    }
}

// =============================================================================
// DelayedTrigger re-export
// =============================================================================

// DelayedTrigger is defined canonically in `triggers.rs` now that it
// carries effect fn pointers. Re-export here for backwards-compat with
// callers that imported via `layers::DelayedTrigger`.
pub use crate::triggers::DelayedTrigger;

// =============================================================================
// The effect list
// =============================================================================

/// The continuous effects in force ([`GameState::continuous_effects`]), in
/// the order they were added, with what the layer pipeline derives from the
/// list alone. Reads see a slice; every write goes through [`Self::modify`]
/// (or a method built on it), which derives the rest again, so the derived
/// data never describes another list. A clone shares the derived data.
///
/// Beside the effects it keeps the controller of each one a resolving
/// spell or ability created ([`GameState::effect_controller`]), by the
/// effect's timestamp, which no two of those share.
#[derive(Clone, Default)]
pub struct EffectList {
    effects: Vec<ContinuousEffect>,
    kept: Vec<(u64, PlayerId)>,
    prepared: std::sync::Arc<Prepared>,
}

/// What [`EffectList`] derives from its effects.
#[derive(Default)]
struct Prepared {
    /// Indices of the effects outside layer 7d, grouped by layer in
    /// application order ([`Layer::all_in_order`]) and within a layer by
    /// timestamp, ties in list order: the order the pipeline applies them.
    by_layer: Vec<u32>,
    /// `by_layer[starts[i]..starts[i + 1]]` holds the effects of the `i`th
    /// layer in application order.
    starts: [u32; 12],
    /// Indices of the [`ContinuousEffectKind::LoseAllAbilities`] effects,
    /// in list order.
    ability_loss: Vec<u32>,
    /// Is there a copy or type-changing effect, live or not?
    may_change_types: bool,
    /// Is there a copy effect or one that can add a subtype
    /// ([`ContinuousEffectKind::may_add_subtypes`]), live or not?
    may_add_subtypes: bool,
    /// Is there an effect that can write keywords, live or not
    /// ([`ContinuousEffectKind::may_write_keywords`])?
    may_write_keywords: bool,
    /// Is a permanent remembered that left without its printed abilities?
    /// What took them may have gone with it. The list is told, and keeps
    /// it from one derivation to the next.
    left_without_abilities: bool,
    /// Is there an effect that can take printed abilities, live or not
    /// ([`ContinuousEffectKind::takes_printed_abilities`]), or has the list
    /// been told of a permanent that left without its own?
    may_take_printed_abilities: bool,
    /// Can a printed static have ended with its source's abilities: the flag
    /// above, or is there a "loses all abilities" effect aimed at an object?
    may_end_statics: bool,
    /// The layers, as bits by place, in which an effect may wait for another
    /// ([`may_wait`]), live or not. Their order depends on the board.
    may_wait: u16,
    /// A version no other list shares unless cloned from this one
    /// ([`crate::char_cache::tick`]); zero for the empty default.
    version: u64,
    /// What beyond the objects the list's kinds can read, live or not.
    reads: CacheReads,
}

/// What the effect list's kinds can read beyond the effect list, the
/// objects (tapped status aside) and the active player: the inputs the
/// characteristics cache ([`crate::char_cache`]) adds to its key, or
/// declines to cache under.
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct CacheReads {
    /// Tapped status: a filter's `tapped`.
    pub tapped: bool,
    /// Combat: a filter's `combat_status`, an attacking condition.
    pub combat: bool,
    /// A card-supplied function (a `compute` fn, `Custom`, a filter's
    /// `custom`), which may read whatever [`crate::char_cache`]'s
    /// card-function read rule allows. Implies `tapped` and `combat`.
    pub opaque: bool,
}

impl CacheReads {
    fn add_filter(&mut self, f: &crate::targets::ObjectFilter) {
        self.tapped |= f.tapped.is_some();
        self.combat |= f.combat_status.is_some();
        self.opaque |= f.custom.is_some();
    }

    fn of(kind: &ContinuousEffectKind) -> Self {
        use ContinuousEffectKind as K;
        let mut r = CacheReads::default();
        // The pipeline never applies a marker (`applies_to_in_layer` is
        // false for every one), so its filter reads nothing there.
        if kind.is_marker() { return r; }
        match kind {
            K::ConditionalSelf { condition, .. } => {
                match condition {
                    SourceCondition::Attacking => r.combat = true,
                    SourceCondition::ControllerControlsAtLeast { filter, .. } => r.add_filter(filter),
                    SourceCondition::Always
                    | SourceCondition::ControllerHandSizeAtLeast(_)
                    | SourceCondition::ControllerDevotionBelow { .. }
                    | SourceCondition::CountersAtLeast { .. } => {}
                }
            }
            K::AttachedCreatureGetsPtDynamic { .. } | K::SetBasePtFromCda { .. } | K::Custom(_) => {
                r.opaque = true;
            }
            K::FilteredPumpDynamic { filter, .. } => {
                r.opaque = true;
                r.add_filter(filter);
            }
            K::FilteredMustAttack { filter } | K::FilteredLoseAllAbilities { filter }
            | K::FilteredSetBasePt { filter, .. } | K::FilteredAddType { filter, .. }
            | K::FilteredAddSubtypes { filter, .. }
            | K::FilteredGrantsActivated { filter, .. } | K::AttachedCreatureGetsPtPerMatch { filter, .. }
            | K::FilteredPump { filter, .. } | K::FilteredGrantKeyword { filter, .. }
            | K::FilteredCantAttack { filter } | K::FilteredCantBlock { filter }
            | K::FilteredAssignsToughness { filter }
            | K::FilteredGrantTriggeredAbility { filter, .. } | K::FilteredDontUntap { filter }
            | K::FilteredUntapInOthersUntapStep { filter }
            | K::UntapCap { filter, .. } | K::FilteredMaxBlockers { filter, .. }
            | K::FilteredRemoveKeyword { filter, .. }
            | K::SpellCostModifier { spell_filter: filter, .. }
            | K::AbilityCostModifier { source_filter: filter, .. }
            | K::CastAsThoughFlash { spell_filter: filter, .. }
            | K::SpellCastLimit { spell_filter: filter, .. } => r.add_filter(filter),
            K::FilteredPumpPerMatch { filter, count_filter, .. } => {
                r.add_filter(filter);
                r.add_filter(count_filter);
            }
            K::SetBasePtFromMatch { count_filter } | K::SetBasePtFromMatchAsym { count_filter, .. } => {
                r.add_filter(count_filter);
            }
            // Counters are the object's own, read with it.
            K::SetBasePtFromSum { terms, .. } => {
                for term in terms {
                    match term {
                        StarTerm::Matching(filters) => filters.iter().for_each(|f| r.add_filter(f)),
                        StarTerm::CountersOnSource { .. } => {}
                    }
                }
            }
            K::PumpTarget { .. } | K::AnthemForController { .. } | K::SetPt { .. }
            | K::GrantKeywordTarget { .. } | K::GrantKeywordToController { .. } | K::Goaded { .. }
            | K::CantAttack { .. } | K::MustAttack { .. } | K::CantBeBlocked { .. }
            | K::CantBlock { .. } | K::AssignsToughness { .. } | K::LoseAllAbilities { .. } | K::AddType { .. }
            | K::SetColor { .. } | K::AttachedCreatureGetsPt { .. }
            | K::AttachedCreatureGainsKeyword { .. }
            | K::AttachedCreatureGainsProtection { .. }
            | K::RemoveKeywordTarget { .. }
            | K::AttachedCreatureLosesKeyword { .. } | K::AttachedCreatureAddSubtypes { .. } | K::AttachedCreatureSetCreatureTypes { .. }
            | K::AttachedCreatureSetLandTypes { .. } | K::AttachedCreatureSetCardTypes { .. }
            | K::AddSubtypesTarget { .. } | K::SetCreatureTypesTarget { .. }
            | K::SetLandTypesTarget { .. } | K::SetCardTypesTarget { .. } | K::AddSupertypesTarget { .. }
            | K::AttachedCreatureAddTypes { .. } | K::AttachedCreatureEveryCreatureType
            | K::AttachedCreatureAddColors { .. } | K::AttachedCreatureSetColors { .. } | K::AttachedCreatureCantAttack | K::AttachedCreatureGoaded
            | K::AttachedCreatureCantBlock | K::AttachedCreatureGrantsActivated { .. }
            | K::AttachedCreatureDontUntap | K::AttachedCreatureCantBeBlocked
            | K::AttachedControl | K::ControlTarget { .. }
            | K::AttachedCreatureSetsPt { .. } | K::AttachedCreatureGrantsTriggered { .. }
            | K::DontUntapTarget { .. } | K::AttackTax { .. } | K::MaxHandSize { .. }
            | K::PlayFromTopOfLibrary => {}
        }
        if r.opaque { r.tapped = true; r.combat = true; }
        r
    }

    fn or(self, o: Self) -> Self {
        CacheReads { tapped: self.tapped | o.tapped, combat: self.combat | o.combat,
                     opaque: self.opaque | o.opaque }
    }
}

impl Prepared {
    fn of(effects: &[ContinuousEffect], left_without_abilities: bool) -> Self {
        let n = u32::try_from(effects.len()).expect("EffectList: more effects than u32 indices");
        let mut by_layer = Vec::with_capacity(effects.len());
        let mut starts = [0u32; 12];
        for (li, &layer) in Layer::all_in_order().iter().enumerate() {
            starts[li] = by_layer.len() as u32;
            if layer == Layer::L7dPTCounters { continue; }
            let from = by_layer.len();
            by_layer.extend((0..n)
                .filter(|&i| effects[i as usize].layer == layer));
            // Stable, so equal timestamps keep list order.
            by_layer[from..].sort_by_key(|&i| effects[i as usize].timestamp);
        }
        starts[11] = by_layer.len() as u32;
        let in_layer = |li: usize| &by_layer[starts[li] as usize..starts[li + 1] as usize];
        let may_wait = |li: usize, layer: Layer| matches!(layer, Layer::L4Type | Layer::L6Ability) && {
            let here = in_layer(li);
            may_wait(&here.iter().map(|&i| &effects[i as usize]).collect::<Vec<_>>(), layer)
        };
        let in_layer_4 = || in_layer(L4).iter().map(|&i| &effects[i as usize]);
        let takes_abilities = in_layer_4().any(|e| e.kind.takes_printed_abilities());
        // A printed ability of layer 4 waits for what would end it, and so
        // even for what came before it.
        let may_end = |layer: Layer| takes_abilities && layer == Layer::L4Type
            && in_layer_4().any(|e| e.printed.is_some_and(|tag| tag.first_layer == layer));
        let may_wait = Layer::all_in_order().iter().enumerate()
            .filter(|(li, &layer)| may_end(layer) || may_wait(*li, layer)).fold(0, |bits, (li, _)| bits | 1 << li);
        let ability_loss: Vec<u32> = (0..n)
            .filter(|&i| matches!(effects[i as usize].kind,
                ContinuousEffectKind::LoseAllAbilities { .. }))
            .collect();
        let may_take_printed_abilities = takes_abilities || left_without_abilities;
        Prepared {
            by_layer,
            starts,
            may_end_statics: may_take_printed_abilities || !ability_loss.is_empty(),
            ability_loss,
            may_change_types: effects.iter()
                .any(|e| matches!(e.layer, Layer::L1Copy | Layer::L4Type)),
            may_add_subtypes: effects.iter()
                .any(|e| e.layer == Layer::L1Copy || e.kind.may_add_subtypes()),
            may_write_keywords: effects.iter().any(|e| e.kind.may_write_keywords()),
            left_without_abilities,
            may_take_printed_abilities,
            may_wait,
            version: crate::char_cache::tick(),
            reads: effects.iter().fold(CacheReads::default(), |r, e| r.or(CacheReads::of(&e.kind))),
        }
    }
}

/// The place of layer 4 among all of them ([`Layer::all_in_order`]).
const L4: usize = 3;
const _: () = assert!(matches!(Layer::all_in_order()[L4], Layer::L4Type));

/// Derives an [`EffectList`]'s data again when dropped, so the derived data
/// follows the list even when a change unwinds part way. With
/// `unless_len`, a list still that long is taken as unchanged: right only
/// for a change that can only remove.
struct Rederive<'a> {
    list: &'a mut EffectList,
    unless_len: Option<usize>,
}

impl Drop for Rederive<'_> {
    fn drop(&mut self) {
        if self.unless_len == Some(self.list.effects.len()) { return; }
        self.list.prepared = std::sync::Arc::new(Prepared::of(
            &self.list.effects, self.list.prepared.left_without_abilities));
    }
}

impl EffectList {
    /// Change the list in any way; the derived data follows.
    pub fn modify<R>(&mut self, f: impl FnOnce(&mut Vec<ContinuousEffect>) -> R) -> R {
        let g = Rederive { list: self, unless_len: None };
        f(&mut g.list.effects)
    }

    pub fn push(&mut self, effect: ContinuousEffect) {
        self.modify(|v| v.push(effect));
    }

    /// Add `effect` as `controller`'s: the effect of a spell or ability
    /// that player controlled as it resolved.
    pub(crate) fn push_for(&mut self, effect: ContinuousEffect, controller: PlayerId) {
        self.kept.push((effect.timestamp, controller));
        self.push(effect);
    }

    /// The controller kept for `effect`, if it was added with one.
    #[inline]
    pub(crate) fn kept_controller(&self, effect: &ContinuousEffect) -> Option<PlayerId> {
        if self.kept.is_empty() || effect.printed.is_some() { return None; }
        self.kept.iter().find(|(t, _)| *t == effect.timestamp).map(|&(_, who)| who)
    }

    /// Keep only the effects `keep` accepts. Removing none leaves the list
    /// as it was, so its derived data (and version) stay.
    pub fn retain(&mut self, keep: impl FnMut(&ContinuousEffect) -> bool) {
        let len = self.effects.len();
        let g = Rederive { list: self, unless_len: Some(len) };
        g.list.effects.retain(keep);
        if !g.list.kept.is_empty() && g.list.effects.len() != len {
            let effects = &g.list.effects;
            g.list.kept.retain(|(t, _)|
                effects.iter().any(|e| e.printed.is_none() && e.timestamp == *t));
        }
    }

    /// The places in the list of the `li`th layer's effects, by timestamp,
    /// live or not; empty for layer 7d.
    fn by_timestamp(&self, li: usize) -> &[u32] {
        let p = &*self.prepared;
        &p.by_layer[p.starts[li] as usize..p.starts[li + 1] as usize]
    }

    /// The effects of the `li`th layer by timestamp, live or not.
    fn layer(&self, li: usize) -> impl Iterator<Item = &ContinuousEffect> + '_ {
        self.by_timestamp(li).iter().map(move |&i| &self.effects[i as usize])
    }

    /// The control-changing effects (layer 2), live or not, in timestamp
    /// order.
    pub(crate) fn control_changing(&self) -> impl Iterator<Item = &ContinuousEffect> + '_ {
        const L2: usize = 1;
        debug_assert_eq!(Layer::all_in_order()[L2], Layer::L2Control);
        self.layer(L2)
    }

    /// The "loses all abilities" effects, live or not, in list order.
    fn ability_loss(&self) -> impl Iterator<Item = &ContinuousEffect> + '_ {
        self.prepared.ability_loss.iter().map(move |&i| &self.effects[i as usize])
    }

    fn may_change_types(&self) -> bool { self.prepared.may_change_types }

    fn may_add_subtypes(&self) -> bool { self.prepared.may_add_subtypes }

    fn may_write_keywords(&self) -> bool { self.prepared.may_write_keywords }

    #[inline]
    fn may_take_printed_abilities(&self) -> bool { self.prepared.may_take_printed_abilities }

    #[inline]
    fn may_end_statics(&self) -> bool { self.prepared.may_end_statics }

    /// Is a permanent remembered that left without its printed abilities?
    pub(crate) fn left_without_abilities(&self) -> bool { self.prepared.left_without_abilities }

    pub(crate) fn set_left_without_abilities(&mut self, left: bool) {
        if self.left_without_abilities() == left { return; }
        self.prepared = std::sync::Arc::new(Prepared::of(&self.effects, left));
    }

    fn may_wait(&self, li: usize) -> bool { self.prepared.may_wait & 1 << li != 0 }

    /// Is any Layer 1 (copy) or Layer 5 (color) effect present?
    fn may_change_colors(&self) -> bool {
        let p = &*self.prepared;
        p.starts[1] > p.starts[0] || p.starts[5] > p.starts[4]
    }

    /// Moves on every write ([`Self::modify`]); a clone keeps it.
    pub(crate) fn version(&self) -> u64 { self.prepared.version }

    pub(crate) fn cache_reads(&self) -> CacheReads { self.prepared.reads }
}

impl std::ops::Deref for EffectList {
    type Target = [ContinuousEffect];
    fn deref(&self) -> &[ContinuousEffect] { &self.effects }
}

impl<'a> IntoIterator for &'a EffectList {
    type Item = &'a ContinuousEffect;
    type IntoIter = std::slice::Iter<'a, ContinuousEffect>;
    fn into_iter(self) -> Self::IntoIter { self.effects.iter() }
}

/// The effects alone, as a `Vec` prints: the derived data adds nothing.
impl std::fmt::Debug for EffectList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.effects.fmt(f)
    }
}

// =============================================================================
// Characteristics views
// =============================================================================

/// An object's computed characteristics as [`GameState::characteristics_view`]
/// gives them: its printed ones, borrowed, when the pipeline would leave
/// them unchanged, or a computed result shared with the characteristics
/// cache ([`crate::char_cache`]) and the memo ([`crate::exact`]), so a
/// query that reads a field or two copies nothing.
#[derive(Clone, Debug)]
pub enum CharsView<'a> {
    Printed(&'a Characteristics),
    Computed(std::sync::Arc<Characteristics>),
}

thread_local! {
    /// Objects currently executing Layer 7 on this thread (outermost first).
    /// Any re-entrant query for an object already in this stack — and any
    /// Layer 1–6 query while any Layer-7 evaluation is active — stops at
    /// `Layer::L6Ability` without touching `char_cache` or `exact::memo`,
    /// preventing self/mutual stack overflows and `O(N!)` nested Layer-7
    /// blowups (A1.5cm).
    static IN_LAYER_7: std::cell::RefCell<Vec<ObjectId>> = const { std::cell::RefCell::new(Vec::new()) };
    /// True while enumerating or rechecking targets for an activated or
    /// triggered ABILITY (so `ProtectionQuality::ColoredSpells` does not
    /// block abilities of colored cards even when their source is off the
    /// battlefield, e.g. Channel/Cycling).
    static TARGETING_IS_ABILITY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Scope targeting protection checks as ability-sourced (`is_ability = true`)
/// or spell-sourced (`is_ability = false`), unwind-safe.
pub(crate) fn with_ability_targeting<R>(is_ability: bool, f: impl FnOnce() -> R) -> R {
    struct Guard(bool);
    impl Drop for Guard {
        fn drop(&mut self) {
            TARGETING_IS_ABILITY.with(|c| c.set(self.0));
        }
    }
    let prev = TARGETING_IS_ABILITY.with(|c| c.replace(is_ability));
    let _g = Guard(prev);
    f()
}

struct Layer7Guard;

impl Layer7Guard {
    fn enter(id: ObjectId) -> Self {
        IN_LAYER_7.with(|s| s.borrow_mut().push(id));
        Self
    }
}

impl Drop for Layer7Guard {
    fn drop(&mut self) {
        IN_LAYER_7.with(|s| {
            s.borrow_mut().pop();
        });
    }
}

fn in_layer_7_for(id: ObjectId) -> bool {
    IN_LAYER_7.with(|s| s.borrow().contains(&id))
}

fn in_any_layer_7() -> bool {
    IN_LAYER_7.with(|s| !s.borrow().is_empty())
}

impl CharsView<'_> {
    /// The characteristics, owned: a copy unless this view holds the only
    /// reference to a computed result.
    pub fn into_owned(self) -> Characteristics {
        match self {
            CharsView::Printed(c) => c.clone(),
            CharsView::Computed(c) => std::sync::Arc::unwrap_or_clone(c),
        }
    }
}

impl std::ops::Deref for CharsView<'_> {
    type Target = Characteristics;
    fn deref(&self) -> &Characteristics {
        match self {
            CharsView::Printed(c) => c,
            CharsView::Computed(c) => c,
        }
    }
}

// =============================================================================
// GameState integration — the layer pipeline
// =============================================================================

impl GameState {
    /// Allocate a fresh monotonic timestamp. Called by
    /// [`Self::add_continuous_effect`] and by any other code that
    /// needs to stamp events for CR 613 ordering.
    pub fn next_timestamp(&mut self) -> u64 {
        let t = self.timestamp_counter;
        self.timestamp_counter = self.timestamp_counter
            .checked_add(1)
            .expect("timestamp_counter overflow");
        t
    }

    /// Register a continuous effect. Overwrites `effect.timestamp`
    /// with a fresh value so callers don't need to manage it.
    pub fn add_continuous_effect(&mut self, mut effect: ContinuousEffect) {
        // A1.5ax: an effect bound to its source is never installed once
        // the source has left the battlefield, as `add_replacement_effect`
        // already holds (A1.5ab). Statics are installed by entry
        // triggers, so a permanent removed in response to its own
        // trigger would otherwise leave a source-blind kind (an anthem,
        // a keyword grant) applying for the rest of the game. Durations
        // that outlive the source are untouched.
        if matches!(effect.duration, Duration::WhileSourceOnBattlefield)
            && !self.objects.get(effect.source).is_some_and(|o| o.zone.is_battlefield())
        {
            return;
        }
        effect.timestamp = self.next_timestamp();
        effect.made_by = self.currently_resolving.filter(|_| effect.printed.is_none());
        let changes_control = effect.layer == Layer::L2Control;
        // The effect of a resolving spell or ability is that spell's or
        // ability's controller's from here on (A1.5lz). An emblem's effect
        // is a static ability's: the emblem stays where it is, and is
        // asked.
        let from_emblem = self.objects.get(effect.source).is_some_and(|o| o.zone.is_command());
        match self.currently_resolving_controller {
            Some(who) if effect.printed.is_none()
                && !effect.duration.follows_source() && !from_emblem =>
                self.continuous_effects.push_for(effect, who),
            _ => self.continuous_effects.push(effect),
        }
        if changes_control { self.refresh_control(); }
    }

    /// The player whose effect `effect` is: "you" in its text, and the
    /// player its filters are read for.
    ///
    /// A static ability's effect is its source's controller's at every
    /// moment (CR 611.3a), and so is any effect that lasts only while its
    /// source is on the battlefield, and an emblem's (CR 114.4). The effect
    /// of a spell or ability that
    /// has resolved is the player's who controlled that spell or ability as
    /// it resolved: the spell has since left the stack as a new object (CR
    /// 400.7), and the permanent whose ability it was may have left or
    /// changed hands, so the source cannot be asked (A1.5lz). An effect
    /// added outside any resolution, as tests add them, falls back to its
    /// source's controller.
    pub fn effect_controller(&self, effect: &ContinuousEffect) -> Option<PlayerId> {
        self.continuous_effects.kept_controller(effect)
            .or_else(|| self.objects.get(effect.source).map(|s| s.controller))
    }

    /// Is a live "loses all abilities" effect aimed at `id`
    /// ([`ContinuousEffectKind::LoseAllAbilities`])? Reads no
    /// characteristics, so the layer pipeline can ask it.
    pub fn has_lost_all_abilities(&self, id: ObjectId) -> bool {
        self.ability_loss_timestamp(id).is_some()
    }

    /// The latest timestamp of a live "loses all abilities" effect aimed
    /// at `id`, if any. An ability granted to `id` by an effect with a
    /// later timestamp survives the loss (CR 613.7a).
    pub fn ability_loss_timestamp(&self, id: ObjectId) -> Option<u64> {
        self.continuous_effects.ability_loss().filter_map(|e| match e.kind {
            ContinuousEffectKind::LoseAllAbilities { target }
                if target == id && e.duration_is_live(self) => Some(e.timestamp),
            _ => None,
        }).max()
    }

    /// Does `id` still have its printed abilities: those of its card, or of
    /// its token's definition? A land whose land types an effect sets has
    /// lost them (CR 305.7). What another effect granted it is not among
    /// them and stays. A permanent that has left is asked as it last was
    /// (CR 603.10).
    ///
    /// Everything that reads a printed ability asks this. "Loses all
    /// abilities" takes them too, but is asked apart
    /// ([`Self::has_lost_all_abilities`]), and not everywhere.
    #[inline]
    pub fn has_printed_abilities(&self, id: ObjectId) -> bool {
        !self.may_take_printed_abilities() || !self.lost_printed_abilities(id)
    }

    /// Can anything have lost its printed abilities? If not, all have them.
    #[inline]
    pub(crate) fn may_take_printed_abilities(&self) -> bool {
        self.continuous_effects.may_take_printed_abilities()
    }

    #[cold]
    #[inline(never)]
    fn lost_printed_abilities(&self, id: ObjectId) -> bool {
        if !self.objects.get(id).is_some_and(|o| o.zone.is_battlefield()) {
            return self.last_known_characteristics(id).is_some_and(|c| c.lost_printed_abilities);
        }
        self.may_take_abilities_of(id) && self.characteristics_view(id).is_some_and(|c| c.lost_printed_abilities)
    }

    /// Is one of the effects that take printed abilities aimed at `id`?
    fn may_take_abilities_of(&self, id: ObjectId) -> bool {
        self.continuous_effects.layer(L4).any(|e| e.kind.takes_printed_abilities()
            && e.kind.reach(e.source, self).may_be(id))
    }

    /// Has the printed static that `e` is a part of ended in layer 4, since
    /// its source lost its printed abilities there? One that started before
    /// goes on (CR 613.6): in an earlier layer, or in this one if it did not
    /// wait for what ended it ([`Self::order_by_dependency`]).
    #[inline]
    fn ended_in_layer_4(&self, e: &ContinuousEffect, tag: PrintedStatic) -> bool {
        self.may_take_printed_abilities() && tag.first_layer >= Layer::L4Type && self.ended(e, tag)
    }

    #[cold]
    #[inline(never)]
    fn ended(&self, e: &ContinuousEffect, tag: PrintedStatic) -> bool {
        if !self.may_take_abilities_of(e.source) { return false; }
        if tag.first_layer > Layer::L4Type {
            return self.compute_characteristics_through(e.source, Layer::L4Type)
                .is_some_and(|c| c.lost_printed_abilities);
        }
        let started = |&i: &u32| {
            let other = &self.continuous_effects[i as usize];
            other.source == e.source && other.printed.is_some_and(|t| t.index == tag.index)
        };
        !crate::char_cache::order(self, L4, || self.order_by_dependency(L4)).iter().any(started)
    }

    /// Is `e`, about to apply in `layer`, a printed static whose source has
    /// lost it ([`ContinuousEffect::suppressed_by_ability_loss`])? `without`
    /// is [`Self::sources_without_abilities`], gathered the first time it is
    /// needed. Layer 4 itself is not asked: its order has left out what ends
    /// there ([`Self::order_by_dependency`]).
    #[inline]
    fn is_suppressed(&self, e: &ContinuousEffect, layer: Layer, without: &mut Option<Vec<ObjectId>>) -> bool {
        let Some(tag) = e.printed else { return false };
        if !self.continuous_effects.may_end_statics() { return false; }
        if tag.first_layer >= Layer::L6Ability {
            return without.get_or_insert_with(|| self.sources_without_abilities()).contains(&e.source);
        }
        layer > Layer::L4Type && self.ended_in_layer_4(e, tag)
    }

    /// The sources whose printed statics that start in layer 6 or later are
    /// gone: every object a live "loses all abilities" effect is aimed at,
    /// and those that lost their printed abilities in layer 4.
    fn sources_without_abilities(&self) -> Vec<ObjectId> {
        let mut without: Vec<ObjectId> = self.continuous_effects.ability_loss().filter_map(|e| match e.kind {
            ContinuousEffectKind::LoseAllAbilities { target }
                if e.duration_is_live(self) => Some(target),
            _ => None,
        }).collect();
        if self.may_take_printed_abilities() { self.add_ended_sources(&mut without); }
        without
    }

    #[cold]
    #[inline(never)]
    fn add_ended_sources(&self, without: &mut Vec<ObjectId>) {
        for e in &self.continuous_effects {
            if e.printed.is_some_and(|tag| tag.first_layer >= Layer::L6Ability && !without.contains(&e.source)
                && self.ended_in_layer_4(e, tag))
            {
                without.push(e.source);
            }
        }
    }

    /// Install the printed static abilities of the permanent `id`
    /// (A1.5br). The engine calls this as a permanent enters the
    /// battlefield, on every entry route, so its statics exist before
    /// state-based actions are checked and before any player has priority;
    /// no trigger is involved. Each static is tagged by this source and its
    /// position ([`PrintedStatic`]) and takes the permanent's timestamp
    /// (CR 613.7a). Installing a tag that is present does nothing, so the
    /// call is safe to repeat and never refreshes a timestamp. A face-down
    /// permanent's replaced characteristics carry no statics, so nothing
    /// is installed for it.
    pub fn install_printed_statics(&mut self, id: ObjectId) {
        let Some(obj) = self.objects.get(id) else { return; };
        if !obj.zone.is_battlefield() { return; }
        let Some(defs) = obj.characteristics.static_abilities.clone() else { return; };
        let timestamp = obj.timestamp;
        let mut added = Vec::new();
        for (index, def) in defs.iter().enumerate() {
            let index = index as u16;
            if self.continuous_effects.iter().any(|e| e.source == id
                && e.printed.is_some_and(|tag| tag.index == index))
            {
                continue;
            }
            let Some(first_layer) = def.parts.iter().map(|p| p.layer).min()
                else { continue; };
            let tag = PrintedStatic { index, first_layer, grouped: def.parts.len() > 1 };
            for part in &def.parts {
                let mut effect = part.clone();
                effect.source = id;
                effect.timestamp = timestamp;
                effect.printed = Some(tag);
                added.push(effect);
            }
        }
        if !added.is_empty() {
            let changes_control = added.iter().any(|e| e.layer == Layer::L2Control);
            self.continuous_effects.modify(|v| v.extend(added));
            if changes_control { self.refresh_control(); }
        }
    }

    /// Install the printed static replacement effects of the permanent `id`
    /// (A1.5ec). Called at the end of [`Self::after_enter_battlefield_with_options`]
    /// (or after a simultaneous batch finishes entering) and after
    /// [`crate::effects::Effect::Transform`] swaps faces, so each replacement is
    /// active before SBAs, ETB triggers, or priority while not prematurely
    /// modifying its own or a co-entrant's entry (CR 614.12). Idempotent per
    /// `(id, visible_face, static_def_index, replacement_index)` tag.
    pub fn install_printed_replacements(&mut self, id: ObjectId) {
        let Some(obj) = self.objects.get(id) else { return; };
        if !obj.zone.is_battlefield() { return; }
        let face = obj.visible_face;
        let current_defs = obj.characteristics.static_abilities.clone();
        // If the permanent entered directly back-face-up (`visible_face == 1`),
        // any `WhileSourceShowsFace(_)` replacements registered on the front
        // face's `CardDefinition` live in `default_face_characteristics`.
        let front_face_gated = if face == 1 {
            obj.default_face_characteristics
                .as_ref()
                .and_then(|c| c.static_abilities.clone())
        } else {
            None
        };
        let mut install = |source_face: u8,
                           defs: Option<std::sync::Arc<Vec<StaticAbilityDef>>>,
                           face_gated_only: bool| {
            let Some(defs) = defs else { return; };
            for (def_idx, def) in defs.iter().enumerate() {
                for (rep_idx, rep) in def.replacements.iter().enumerate() {
                    if face_gated_only
                        && !matches!(
                            rep.duration,
                            crate::replacement::ReplacementDuration::WhileSourceShowsFace(_)
                        )
                    {
                        continue;
                    }
                    let tag = (id, source_face, def_idx as u16, rep_idx as u16);
                    if self.printed_replacement_tags.values().any(|&t| t == tag) {
                        continue;
                    }
                    let mut effect = rep.clone();
                    effect.source = id;
                    if let Some(eff_id) = self.add_replacement_effect_returning_id(effect) {
                        self.printed_replacement_tags.insert(eff_id, tag);
                    }
                }
            }
        };
        install(face, current_defs, false);
        install(0, front_face_gated, true);
    }

    /// Give the permanent `id` a new timestamp from the shared clock, and
    /// with it its installed printed statics, whose effects take their
    /// object's timestamp (CR 613.7a). Called when a permanent enters the
    /// battlefield (CR 613.7d) and when an Aura or Equipment becomes
    /// attached (CR 613.7e); never by a control change or by installing
    /// statics again.
    pub fn stamp_object(&mut self, id: ObjectId, timestamp: Option<u64>) {
        if self.objects.get(id).is_none() { return; }
        let timestamp = timestamp.unwrap_or_else(|| self.next_timestamp());
        if let Some(obj) = self.objects.get_mut(id) {
            obj.timestamp = timestamp;
        }
        if !self.continuous_effects.iter().any(|e| e.source == id && e.printed.is_some()) {
            return;
        }
        self.continuous_effects.modify(|effects| {
            for e in effects.iter_mut() {
                if e.source == id && e.printed.is_some() {
                    e.timestamp = timestamp;
                }
            }
        });
    }

    /// Remove every continuous effect matching `pred`. Returns the
    /// number removed.
    pub fn remove_continuous_effects<F>(&mut self, pred: F) -> usize
    where F: FnMut(&ContinuousEffect) -> bool,
    {
        let before = self.continuous_effects.len();
        let mut pred = pred;
        let mut changes_control = false;
        // `pred(e)` returns true for "remove".
        self.continuous_effects.retain(|e| {
            let remove = pred(e);
            changes_control |= remove && e.layer == Layer::L2Control;
            !remove
        });
        if changes_control { self.refresh_control(); }
        before - self.continuous_effects.len()
    }

    /// Expire all `Duration::EndOfTurn` continuous effects. Called by
    /// the engine at the cleanup step (CR 514.2).
    pub fn expire_end_of_turn_effects(&mut self) {
        self.remove_continuous_effects(|e|
            matches!(e.duration, Duration::EndOfTurn));
    }

    /// Expire "until your next turn" effects as `player`'s turn
    /// begins (engine turn-start hook). Without this they lasted
    /// forever — Goblin Racketeer's goad never lapsed.
    pub fn expire_until_next_turn_effects(&mut self, player: crate::types::PlayerId) {
        self.remove_continuous_effects(|e|
            matches!(e.duration, Duration::UntilYourNextTurn(p) if p == player));
    }

    /// Expire "until your next upkeep" effects as `player`'s upkeep
    /// begins (engine upkeep-tick hook).
    pub fn expire_until_next_upkeep_effects(&mut self, player: crate::types::PlayerId) {
        self.remove_continuous_effects(|e|
            matches!(e.duration, Duration::UntilNextUpkeepOf(p) if p == player));
    }

    /// Expire continuous effects sourced from `source_id` whose
    /// `duration == WhileSourceOnBattlefield`. Called when an object
    /// leaves the battlefield (engine hook).
    pub fn expire_effects_from_source(&mut self, source_id: ObjectId) {
        self.remove_continuous_effects(|e|
            e.source == source_id
            && matches!(e.duration,
                Duration::WhileSourceOnBattlefield
                | Duration::WhileSourceShowsFace(_)
                | Duration::WhileControllerTurn
                | Duration::WhileSourceEquipped));
    }

    /// Is `object_id` a creature right now, by its computed
    /// characteristics (CR 613)? A permanent can become a creature (an
    /// animated land, a crewed Vehicle) or stop being one through a
    /// continuous effect, which its printed characteristics never show;
    /// combat and the creature SBAs ask this, never the printed types
    /// (A1.5x). With no copy or type-changing effect in play, the printed
    /// types are the computed ones, so the layer pipeline is skipped.
    pub fn is_creature_now(&self, object_id: ObjectId) -> bool {
        let Some(obj) = self.objects.get(object_id) else { return false };
        if !self.may_change_types() {
            return obj.is_creature();
        }
        self.characteristics_view_through_l6(object_id)
            .is_some_and(|c| c.types.is_creature())
    }

    /// Does `object_id` have `subtype` right now, by its computed
    /// characteristics? A subtype an effect gave it counts and one an
    /// effect took away does not. Printed when nothing can change it
    /// ([`Self::characteristics_view`]).
    pub fn has_subtype_now(&self, object_id: ObjectId, subtype: crate::types::SmallString) -> bool {
        self.characteristics_view(object_id).is_some_and(|c| c.subtypes.contains(subtype))
    }

    /// `obj`'s card types right now: the printed ones when nothing in play
    /// can change types.
    pub(crate) fn types_now(&self, obj: &crate::objects::GameObject) -> crate::types::TypeLine {
        if !self.may_change_types() { return obj.characteristics.types; }
        self.characteristics_view(obj.id).map_or(obj.characteristics.types, |c| c.types)
    }

    /// Is `object_id` a planeswalker right now after copy and type-changing
    /// effects? Fast-pathed to printed types when no type-changing effect is
    /// in play, matching [`Self::is_creature_now`].
    pub fn is_planeswalker_now(&self, object_id: ObjectId) -> bool {
        let Some(obj) = self.objects.get(object_id) else { return false };
        if !self.may_change_types() {
            return obj.is_planeswalker();
        }
        self.characteristics_view_through_l6(object_id)
            .is_some_and(|c| c.types.is_planeswalker())
    }

    /// `object_id`'s characteristics view when it is a creature right now,
    /// as [`Self::is_creature_now`] decides it; `None` otherwise. A caller
    /// that reads several of a creature's characteristics (its toughness,
    /// its keywords) reads them all from this one view instead of running
    /// the layer pipeline once per read: [`Self::computed_toughness`] and
    /// [`Self::has_keyword`] return what this view holds.
    pub fn creature_view(&self, object_id: ObjectId) -> Option<CharsView<'_>> {
        let obj = self.objects.get(object_id)?;
        if !self.may_change_types() && !obj.is_creature() {
            return None;
        }
        self.characteristics_view(object_id)
            .filter(|c| c.types.is_creature())
    }

    /// Is a copy or type-changing effect in play? Without one, every
    /// object's computed types are its printed types.
    pub(crate) fn may_change_types(&self) -> bool {
        self.continuous_effects.may_change_types()
    }

    /// Is a copy effect, or one that can add a subtype, in play? Without
    /// one, no object has a subtype it was not printed with.
    pub(crate) fn may_add_subtypes(&self) -> bool {
        self.continuous_effects.may_add_subtypes()
    }

    /// Would the layer pipeline return `object_id`'s printed characteristics
    /// unchanged? It does when nothing it applies can touch them: no live
    /// effect outside layer 7d whose [`ContinuousEffectKind::reach`] can
    /// include the object, no net +1/+1 or -1/-1 counters (layer 7d folds
    /// their difference, and adds nothing when it is zero), no printed
    /// Changeling still to set the every-creature-type flag (CR 702.73a),
    /// and no printed `*` to resolve off the battlefield
    /// ([`pt_cda_off_battlefield`]).
    fn printed_is_final(&self, object_id: ObjectId, obj: &crate::objects::GameObject) -> bool {
        let chars = &obj.characteristics;
        if !chars.every_creature_type
            && chars.keywords.contains(&KeywordAbility::Changeling) { return false; }
        if obj.count_counters(CounterKind::PlusOnePlusOne)
            != obj.count_counters(CounterKind::MinusOneMinusOne) { return false; }
        if pt_cda_off_battlefield(obj).next().is_some() { return false; }
        let mut visited = 0;
        let untouched = self.continuous_effects.iter().all(|e| {
            visited += 1;
            e.layer == Layer::L7dPTCounters
                || match e.kind.reach(e.source, self) {
                    Reach::None => true,
                    Reach::Only(id) if id != object_id => true,
                    _ => !e.duration_is_live(self),
                }
        });
        crate::diag::effects_scanned(visited);
        untouched
    }

    /// Like [`Self::printed_is_final`], restricted to `Layers 1..=max_layer`
    /// (`max_layer <= Layer::L6Ability`): skips Layer 7 and counters so a
    /// pre-P/T query avoids cloning/running the pipeline for objects untouched
    /// by any live effect through `max_layer`.
    fn printed_is_final_through(
        &self,
        object_id: ObjectId,
        obj: &crate::objects::GameObject,
        max_layer: Layer,
    ) -> bool {
        let chars = &obj.characteristics;
        if !chars.every_creature_type
            && chars.keywords.contains(&KeywordAbility::Changeling)
        {
            return false;
        }
        let mut visited = 0;
        let untouched = self.continuous_effects.iter().all(|e| {
            visited += 1;
            e.layer > max_layer
                || match e.kind.reach(e.source, self) {
                    Reach::None => true,
                    Reach::Only(id) if id != object_id => true,
                    _ => !e.duration_is_live(self),
                }
        });
        crate::diag::effects_scanned(visited);
        untouched
    }

    /// `object_id`'s computed characteristics for Layer 1–6 properties (types,
    /// supertypes, subtypes, colors, keywords). Outside Layer-7 evaluation
    /// this delegates to [`Self::characteristics_view`] so `char_cache` and
    /// `exact::memo` stay warm; while ANY Layer-7 evaluation is active on this
    /// thread (e.g. a card-supplied `SetBasePtFromCda` calling
    /// `script::count_matching`), it stops at `Layer::L6Ability` without
    /// writing to caches — preventing both self/mutual stack overflows and
    /// `O(N!)` nested Layer-7 blowups (A1.5cm).
    pub(crate) fn characteristics_view_through_l6(
        &self,
        object_id: ObjectId,
    ) -> Option<CharsView<'_>> {
        if !in_any_layer_7() {
            return self.characteristics_view(object_id);
        }
        let obj = self.objects.get(object_id)?;
        if self.printed_is_final_through(object_id, obj, Layer::L6Ability) {
            return Some(CharsView::Printed(&obj.characteristics));
        }
        self.compute_characteristics_through(object_id, Layer::L6Ability)
            .map(|c| CharsView::Computed(std::sync::Arc::new(c)))
    }

    /// `object_id`'s computed characteristics, borrowed from the object when
    /// the pipeline would leave its printed ones unchanged
    /// ([`Self::printed_is_final`]), computed as
    /// [`Self::compute_characteristics`] does otherwise. For callers that
    /// read a field or two, so a board of plain permanents is not cloned
    /// whole for each question. `None` if the object isn't in the arena.
    pub fn characteristics_view(&self, object_id: ObjectId) -> Option<CharsView<'_>> {
        let obj = self.objects.get(object_id)?;
        crate::diag::char_query(self.continuous_effects.len());
        if self.printed_is_final(object_id, obj) {
            crate::exact::count(|n| n.printed_views += 1);
            return Some(CharsView::Printed(&obj.characteristics));
        }
        self.computed_shared(object_id, obj).map(CharsView::Computed)
    }

    /// The characteristics a power or toughness filter reads for `object_id`:
    /// what it has now, with every effect and counter (CR 613), or what it
    /// had as it left the battlefield (CR 608.2h). `None` if neither is
    /// known, and during Layer 7 evaluation, where asking for another
    /// creature's power would start its Layer 7 inside this one.
    pub(crate) fn pt_view(&self, object_id: ObjectId) -> Option<CharsView<'_>> {
        if in_any_layer_7() { return None; }
        self.characteristics_view(object_id)
            .or_else(|| self.last_known_characteristics(object_id).map(CharsView::Printed))
    }

    /// The characteristics of `source` as it deals damage: its current ones,
    /// or, if it has left, those it last had (CR 608.2h, 113.7a). A card that
    /// left another zone than the battlefield has its printed ones. `None` for
    /// an id nothing is known of.
    pub(crate) fn damage_source_view(&self, source: ObjectId) -> Option<CharsView<'_>> {
        self.characteristics_view(source).or_else(|| {
            self.last_known_characteristics(source)
                .or_else(|| self.lki(source).map(|o| &o.characteristics))
                .map(CharsView::Printed)
        })
    }

    /// Run the CR 613 layer pipeline for `object_id` and return its
    /// current computed characteristics. Returns `None` if the object
    /// isn't in the arena.
    pub fn compute_characteristics(&self, object_id: ObjectId) -> Option<Characteristics> {
        let obj = self.objects.get(object_id)?;
        self.computed_shared(object_id, obj).map(std::sync::Arc::unwrap_or_clone)
    }

    /// [`Self::compute_characteristics`], shared with the memo and the
    /// characteristics cache rather than copied out of them. `obj` is the
    /// object `object_id` names.
    fn computed_shared(&self, object_id: ObjectId, obj: &crate::objects::GameObject)
        -> Option<std::sync::Arc<Characteristics>>
    {
        // Re-entrancy guard (A1.5cm): if `object_id` is already inside Layer-7
        // evaluation further out on this thread (self or mutual CDA recursion),
        // answer with Layers 1–6 only and bypass caches so no truncated result
        // can poison `char_cache` or `exact::memo`.
        if in_layer_7_for(object_id) {
            return self
                .compute_characteristics_through(object_id, Layer::L6Ability)
                .map(std::sync::Arc::new);
        }
        if let Some(c) = crate::exact::memo_get(self, object_id) {
            crate::exact::count(|n| n.memo_hits += 1);
            return Some(c);
        }
        let noted = crate::exact::memo_begin(self, object_id);
        let c = if self.off_battlefield_star_reads_past_the_cache_key(obj) {
            crate::char_cache::uncached(|| self.compute_characteristics_partitioned(object_id))
        } else {
            crate::char_cache::cached(self, object_id,
                || self.compute_characteristics_partitioned(object_id))
        };
        if noted { crate::exact::memo_end(self, object_id, c.as_ref()); }
        c
    }

    /// Does `obj` carry a printed `*` that applies off the battlefield
    /// ([`pt_cda_off_battlefield`]) and reads something the characteristics
    /// cache's key leaves out? The key is built from what the installed
    /// effects read ([`CacheReads`]); such a `*` is not in the list, so a
    /// read of its own (tapped status, combat, what a card-supplied
    /// function may read) is in the key only if a listed effect reads it
    /// too. When none does, the result is computed fresh.
    fn off_battlefield_star_reads_past_the_cache_key(&self, obj: &crate::objects::GameObject) -> bool {
        let mut parts = pt_cda_off_battlefield(obj).peekable();
        if parts.peek().is_none() { return false; }
        let own = parts.fold(CacheReads::default(), |r, part| r.or(CacheReads::of(&part.kind)));
        let listed = self.continuous_effects.cache_reads();
        (own.tapped && !listed.tapped)
            || (own.combat && !listed.combat)
            || (own.opaque && !listed.opaque)
    }

    /// The CR 613 pipeline over the effect list as [`EffectList`] partitions
    /// it by layer, once per change to the list (D42 Depth 0 did it once per
    /// call): each layer sees the same live effects in the same timestamp
    /// order as a per-layer filter of the whole list would give.
    fn compute_characteristics_partitioned(&self, object_id: ObjectId) -> Option<Characteristics> {
        self.compute_characteristics_through(object_id, Layer::L7ePTSwitching)
    }

    /// Count battlefield permanents matching `filter` using only the layers
    /// `filter` actually reads (at most Layers 1–6), never entering Layer 7.
    /// Per-filter relevance gating + per-object `printed_is_final_through`
    /// ensures a keyword anthem or unrelated static incurs zero pipeline runs
    /// for a type-only count (`Crusader of Odric`), and a single crewed Vehicle
    /// runs Layers 1–4 only for that Vehicle (A1.5cm).
    pub(crate) fn count_matching_pre_pt(
        &self,
        filter: &crate::targets::ObjectFilter,
        source: ObjectId,
        controller: PlayerId,
    ) -> usize {
        self.count_matching_pre_pt_through(filter, source, controller, Some(Layer::L6Ability))
    }

    /// Like [`Self::count_matching_pre_pt`], capping evaluated layers at
    /// `max_allowed` (`None` = base characteristics only). Used by
    /// `SourceCondition::ControllerControlsAtLeast` so a Layer-N condition
    /// only ever inspects layers `< N`.
    pub(crate) fn count_matching_pre_pt_through(
        &self,
        filter: &crate::targets::ObjectFilter,
        source: ObjectId,
        controller: PlayerId,
        max_allowed: Option<Layer>,
    ) -> usize {
        self.matching_pre_pt_through(filter, source, controller, max_allowed).count()
    }

    /// What a printed `*` that is a sum stands for: `base` plus each term
    /// ([`ContinuousEffectKind::SetBasePtFromSum`]), read through Layer 6.
    fn star_sum(&self, base: i32, terms: &[StarTerm], source: ObjectId) -> i32 {
        let Some(obj) = self.objects.get(source) else { return base; };
        let who = obj.controller;
        let cap = Some(Layer::L6Ability);
        terms.iter().fold(base, |n, term| n + match term {
            StarTerm::Matching(filters) => match filters.as_slice() {
                [one] => self.count_matching_pre_pt(one, source, who) as i32,
                // "And/or": a permanent two of the filters match is one permanent.
                many => {
                    let mut ids: Vec<ObjectId> = many.iter()
                        .flat_map(|f| self.matching_pre_pt_through(f, source, who, cap))
                        .collect();
                    ids.sort_unstable();
                    ids.dedup();
                    ids.len() as i32
                }
            },
            StarTerm::CountersOnSource { kind, each } => each * obj.count_counters(*kind) as i32,
        })
    }

    /// The battlefield permanents [`Self::count_matching_pre_pt_through`]
    /// counts.
    fn matching_pre_pt_through<'a>(
        &'a self,
        filter: &'a crate::targets::ObjectFilter,
        source: ObjectId,
        controller: PlayerId,
        max_allowed: Option<Layer>,
    ) -> impl Iterator<Item = ObjectId> + 'a {
        let checks_types = filter.types.is_some()
            || filter.types_any.is_some()
            || filter.not_types.is_some()
            || filter.supertypes.is_some()
            || filter.not_supertypes.is_some();
        let checks_subtypes = filter.subtypes.is_some()
            || filter.subtypes_any.is_some()
            || filter.not_subtypes.is_some();
        let checks_colors = filter.colors.is_some() || filter.not_colors.is_some();
        let checks_keywords = filter.keywords.is_some()
            || filter.keywords_any.is_some()
            || filter.not_keywords.is_some()
            || filter.keyword_kind.is_some();

        let raw_needed: Option<Layer> = if checks_keywords && self.continuous_effects.may_write_keywords() {
            Some(Layer::L6Ability)
        } else if checks_colors && self.continuous_effects.may_change_colors() {
            Some(Layer::L5Color)
        } else if (checks_types && self.may_change_types())
            || (checks_subtypes && self.may_add_subtypes())
        {
            Some(Layer::L4Type)
        } else {
            None
        };
        let max_needed: Option<Layer> = match (raw_needed, max_allowed) {
            (Some(n), Some(cap)) => Some(n.min(cap)),
            _ => None,
        };

        self.objects
            .objects_in_zone(crate::zones::Zone::Battlefield)
            .filter(move |o| {
                // Cheap object-level rejection before any layer pipeline work.
                if let Some(ctrl) = &filter.controller {
                    if !ctrl.matches(o.controller, controller) {
                        return false;
                    }
                }
                if filter.exclude_source && (source == crate::objects::NULL_OBJECT_ID || o.id == source) {
                    return false;
                }
                if filter.only_source && (source == crate::objects::NULL_OBJECT_ID || o.id != source) {
                    return false;
                }
                let unflagged_changeling = checks_subtypes
                    && !o.characteristics.every_creature_type
                    && o.characteristics.keywords.contains(&KeywordAbility::Changeling);
                let run_layer = match max_needed {
                    Some(max_l) if !self.printed_is_final_through(o.id, o, max_l) => Some(max_l),
                    _ if unflagged_changeling
                        && max_allowed.is_some_and(|cap| cap >= Layer::L4Type) =>
                        Some(Layer::L4Type),
                    _ => None,
                };
                if let Some(max_l) = run_layer {
                    self.compute_characteristics_through(o.id, max_l)
                        .is_some_and(|c| filter.matches_in_layer(o, &c, self, source, controller))
                } else {
                    filter.matches_base_with_source(o, self, source, controller)
                }
            })
            .map(|o| o.id)
    }

    /// Does `e` apply to the object as it is so far? CR 613.6: a static
    /// whose effect spans layers applies, in each later layer, to the objects
    /// it applied to in its first. The later parts do not ask their filter
    /// again, which the earlier part may have changed: `object.groups` has
    /// what the first part found. If this is the first, its group comes back
    /// too, to be added there. A marker part is not applied here, so it fixes
    /// no set.
    #[inline]
    fn applies_now(&self, e: &ContinuousEffect, object: &InFlight) -> (bool, Option<(ObjectId, u16)>) {
        let group = e.printed.filter(|tag| tag.grouped && !e.kind.is_marker())
            .map(|tag| (e.source, tag.index));
        if let Some((_, applied)) = object.groups.iter().find(|(g, _)| Some(*g) == group) {
            return (*applied, None);
        }
        let kept = self.continuous_effects.kept_controller(e);
        (e.kind.applies_to_in_layer(object.id, e.source, kept, &object.chars, self, e.layer), group)
    }

    /// Apply `e` to the object if it applies. That is asked of the
    /// object after earlier layers and after what came before in this one: an
    /// effect may have given it the keyword the next one asks for.
    #[inline]
    fn apply_to(&self, e: &ContinuousEffect, object: &mut InFlight) {
        let (applies, asked) = self.applies_now(e, object);
        object.groups.extend(asked.map(|group| (group, applies)));
        if applies {
            let kept = self.continuous_effects.kept_controller(e);
            e.kind.apply(object.id, e.source, kept, &mut object.chars, self);
        }
    }

    /// The places in the list of the live effects of the `li`th layer, in the
    /// order they apply: by timestamp, but an ability waits for any that
    /// would change what it applies to (CR 613.8a), on whatever permanent
    /// that is. So the order is the board's, and the same for each of them.
    /// What one ability does is one step, whatever effects it is made of. In
    /// layer 4 a printed ability also waits for any effect that would end it
    /// by taking its permanent's abilities, and is left out once it has ended.
    fn order_by_dependency(&self, li: usize) -> std::sync::Arc<[u32]> {
        let list = &self.continuous_effects;
        // Each ability by its effects, where the first of them stands.
        let mut waiting: Vec<Step> = Vec::new();
        // Whether an ability has ended in layer 4 is what this finds out.
        let live = |e: &ContinuousEffect| if li == L4 { e.duration_is_live(self) } else { e.is_live(self) };
        for (i, e) in list.by_timestamp(li).iter().map(|&i| (i, &list[i as usize])).filter(|(_, e)| live(e)) {
            match waiting.iter_mut().find(|step| step.effects[0].1.of_one_ability(e)) {
                Some(step) => step.add(i, e),
                None => waiting.push(Step::of(i, e)),
            }
        }
        // The permanents on which one of them can change what another asks:
        // no other says anything about what waits for what.
        let reached: Vec<Reach> = waiting.iter().enumerate()
            .filter(|(b, step)| waiting.iter().enumerate().any(|(a, s)| a != *b && s.asks.meet(step.changes)))
            .flat_map(|(_, step)| step.effects.iter().map(|(_, e)| e.kind.reach(e.source, self)))
            .collect();
        // And those whose own ability one of them can end.
        let taken: Vec<Reach> = waiting.iter().filter(|step| step.takes_abilities)
            .flat_map(|step| step.effects.iter().map(|(_, e)| e.kind.reach(e.source, self)))
            .collect();
        let may_end = |id: ObjectId| waiting.iter().any(|step| step.printed_on == Some(id))
            && taken.iter().any(|r| r.may_be(id));
        let before = Layer::all_in_order()[li - 1];
        let mut board: Vec<InFlight> = self.objects.objects_in_zone(crate::zones::Zone::Battlefield)
            .filter(|o| reached.iter().any(|r| r.may_be(o.id)) || may_end(o.id))
            .filter_map(|o| self.in_flight_through(o.id, before)).collect();
        let run = |step: &Step, object: &mut InFlight| for (_, e) in &step.effects { self.apply_to(e, object); };
        let mut order = Vec::new();
        while !waiting.is_empty() {
            let next = next_by_dependency(waiting.len(), |a, b| {
                let (asks, changes) = (&waiting[a], &waiting[b]);
                let meets = asks.asks.meet(changes.changes);
                a != b && (meets || changes.takes_abilities && asks.printed_on.is_some()) && board.iter().any(|object| {
                    let ends = changes.takes_abilities && asks.printed_on == Some(object.id);
                    if !(meets || ends) || !changes.effects.iter().any(|(_, e)| self.applies_now(e, object).0) { return false; }
                    let mut after = object.clone();
                    run(changes, &mut after);
                    ends && after.chars.lost_printed_abilities
                        || asks.effects.iter().any(|(_, e)| self.applies_now(e, &after).0 != self.applies_now(e, object).0)
                })
            });
            let step = waiting.remove(next);
            for object in &mut board { run(&step, object); }
            order.extend(step.effects.iter().map(|(i, _)| *i));
            if step.takes_abilities {
                waiting.retain(|s| !board.iter().any(|o| s.printed_on == Some(o.id) && o.chars.lost_printed_abilities));
            }
        }
        order.into()
    }

    /// Run the partitioned CR 613 pipeline up through `max_layer` (inclusive).
    pub(crate) fn compute_characteristics_through(
        &self,
        object_id: ObjectId,
        max_layer: Layer,
    ) -> Option<Characteristics> {
        self.in_flight_through(object_id, max_layer).map(|object| object.chars)
    }

    /// The object as it is after `max_layer`.
    fn in_flight_through(&self, object_id: ObjectId, max_layer: Layer) -> Option<InFlight> {
        crate::exact::count(|n| n.pipelines += 1);
        let obj = self.objects.get(object_id)?;
        crate::diag::char_call(self.continuous_effects.len());
        let mut chars = obj.characteristics.clone();

        // CR 702.73a — Changeling is a characteristic-defining
        // ability: a printed Changeling keyword means "this is every
        // creature type" in every zone, before any layer applies.
        if chars.keywords.contains(&crate::effects::KeywordAbility::Changeling) {
            chars.every_creature_type = true;
        }

        // Sources whose printed statics are suppressed (A1.5br).
        let mut without_abilities: Option<Vec<ObjectId>> = None;
        let mut object = InFlight { id: object_id, chars, groups: Vec::new() };
        let mut _layer7_guard: Option<Layer7Guard> = None;

        // The effects of each layer in the order the pipeline applies them
        // (timestamp order, ties in list order) come from the list
        // ([`EffectList`]), derived once per change to it rather than per
        // object, or from the board where one may wait for another
        // ([`Self::order_by_dependency`]). No effect with a filter reaches
        // an object off the battlefield, so the timestamps do for it.
        // Liveness is asked here. `duration_is_live` reads the
        // object table and the active player, never `chars`, so asking it
        // as each layer comes answers as asking it of all effects first.
        for (li, &layer) in Layer::all_in_order().iter().enumerate() {
            if layer > max_layer {
                break;
            }
            if layer >= Layer::L7aPTCharacteristicDefining && _layer7_guard.is_none() {
                _layer7_guard = Some(Layer7Guard::enter(object_id));
            }
            if layer == Layer::L7dPTCounters {
                // Inline: fold the object's own +1/+1 and -1/-1
                // counters. Each pair contributes (+1, +1) / (-1, -1)
                // to P and T respectively.
                let plus = obj.count_counters(CounterKind::PlusOnePlusOne) as i32;
                let minus = obj.count_counters(CounterKind::MinusOneMinusOne) as i32;
                let delta = plus - minus;
                add_to_pt(&mut object.chars, delta, delta);
                continue;
            }
            if layer == Layer::L7aPTCharacteristicDefining {
                // A printed `*` off the battlefield, where nothing is
                // installed (CR 604.3). No list effect sets the base power
                // of a card there, so the order within the layer is moot.
                for part in pt_cda_off_battlefield(obj) {
                    part.kind.apply(object_id, object_id, None, &mut object.chars, self);
                }
            }
            let waited = (self.continuous_effects.may_wait(li) && obj.zone.is_battlefield())
                .then(|| crate::char_cache::order(self, li, || self.order_by_dependency(li)));
            let by_timestamp = self.continuous_effects.by_timestamp(li);
            for &i in waited.as_deref().unwrap_or(by_timestamp) {
                let e = &self.continuous_effects[i as usize];
                if !e.duration_is_live(self) || self.is_suppressed(e, layer, &mut without_abilities) { continue; }
                self.apply_to(e, &mut object);
            }
        }

        Some(object)
    }

    // --- Replaced stubs: computed P/T / lethal damage ---------------------

    /// Effective power for `object_id`, accounting for the full layer
    /// system (CR 613), in whatever zone it is. Returns `None` when the
    /// object has no base power (not a creature), doesn't exist, or its
    /// base P is a `*` nothing resolves: a card whose definition carries
    /// no printed static for it, or one that sets it another way and is
    /// off the battlefield.
    pub fn computed_power(&self, object_id: ObjectId) -> Option<i32> {
        let chars = self.characteristics_view(object_id)?;
        match chars.power? {
            PtValue::Fixed(n) => Some(n),
            // A `*` left standing after Layer 7a.
            _ => None,
        }
    }

    /// Effective toughness for `object_id`. See [`Self::computed_power`].
    pub fn computed_toughness(&self, object_id: ObjectId) -> Option<i32> {
        let chars = self.characteristics_view(object_id)?;
        match chars.toughness? {
            PtValue::Fixed(n) => Some(n),
            _ => None,
        }
    }

    /// CR 704.5g predicate using computed toughness. Returns `false`
    /// when toughness is 0 or negative — that's CR 704.5f territory,
    /// handled by a separate SBA.
    pub fn has_lethal_damage(&self, object_id: ObjectId) -> bool {
        let Some(t) = self.computed_toughness(object_id) else { return false; };
        if t <= 0 { return false; }
        self.objects.get(object_id)
            .is_some_and(|o| (o.damage_marked as i32) >= t)
    }

    // --- Keyword queries --------------------------------------------------

    /// Every keyword on `object_id` after the layer system — base
    /// keywords plus anything granted by Layer 6 continuous effects.
    /// Returns an empty vector if the object doesn't exist.
    pub fn effective_keywords(&self, object_id: ObjectId) -> Vec<KeywordAbility> {
        if let Some(k) = self.printed_keywords_if_final(object_id) {
            return k.to_vec();
        }
        match self.characteristics_view_through_l6(object_id) {
            Some(c) => c.keywords.clone(),
            None => Vec::new(),
        }
    }

    /// Does `object_id` have the given keyword (base or granted)?
    pub fn has_keyword(&self, object_id: ObjectId, kw: &KeywordAbility) -> bool {
        self.any_keyword(object_id, |k| k == kw)
    }

    /// Does `object_id` have a keyword of this kind (base or granted),
    /// whatever its number or cost?
    pub fn has_keyword_kind(&self, object_id: ObjectId, kind: KeywordKind) -> bool {
        self.any_keyword(object_id, |k| kind.includes(k))
    }

    fn any_keyword(&self, object_id: ObjectId, is: impl Fn(&KeywordAbility) -> bool) -> bool {
        if let Some(k) = self.printed_keywords_if_final(object_id) {
            return k.iter().any(is);
        }
        self.characteristics_view_through_l6(object_id)
            .is_some_and(|c| c.keywords.iter().any(is))
    }

    /// The keyword shortcut (D42): with no effect in the list that can write
    /// keywords ([`ContinuousEffectKind::may_write_keywords`]),
    /// the pipeline starts from the printed characteristics and leaves their
    /// keywords as they are, so the computed keywords are the printed ones
    /// (none for an object not in the arena). `None` when that does not hold.
    fn printed_keywords_if_final(&self, object_id: ObjectId) -> Option<&[KeywordAbility]> {
        if self.continuous_effects.may_write_keywords() {
            return None;
        }
        crate::exact::count(|n| n.keyword_shortcuts += 1);
        Some(self.objects.get(object_id)
            .map(|o| o.characteristics.keywords.as_slice())
            .unwrap_or(&[]))
    }

    /// The players who have goaded `object_id`, each once and in seat
    /// order; empty when it isn't goaded. A creature can be goaded by
    /// several players (CR 701.15c), and a player goading it again adds
    /// nothing (701.15d). An Aura or Equipment that says its creature "is
    /// goaded" makes its own controller one of them while it is attached.
    pub fn goaders_of(&self, object_id: ObjectId) -> Vec<PlayerId> {
        let mut goaders: Vec<PlayerId> = self.continuous_effects.iter()
            .filter_map(|e| match &e.kind {
                ContinuousEffectKind::Goaded { target, goader }
                    if *target == object_id => Some(*goader),
                ContinuousEffectKind::AttachedCreatureGoaded
                    if e.is_live(self)
                        && self.objects.get(e.source)
                            .and_then(|s| s.attached_to) == Some(object_id) =>
                    self.effect_controller(e),
                _ => None,
            })
            .collect();
        goaders.sort_unstable();
        goaders.dedup();
        goaders
    }

    /// Does `object_id` have an active "can't attack" restriction?
    pub fn cant_attack(&self, object_id: ObjectId) -> bool {
        self.continuous_effects.iter().any(|e| match &e.kind {
            ContinuousEffectKind::ConditionalSelf { condition,
                modification: SelfModification::CantAttackOrBlock } =>
                e.source == object_id && e.is_live(self) && condition.matches(self, e.source),
            ContinuousEffectKind::CantAttack { target } =>
                *target == object_id && e.is_live(self),
            ContinuousEffectKind::AttachedCreatureCantAttack =>
                e.is_live(self)
                    && self.objects.get(e.source)
                        .and_then(|s| s.attached_to) == Some(object_id),
            ContinuousEffectKind::FilteredCantAttack { filter } => {
                e.is_live(self)
                    && self.effect_controller(e)
                        .zip(self.objects.get(object_id))
                        .is_some_and(|(ctrl, o)|
                            filter.matches_with_source(o, self, e.source, ctrl))
            }
            _ => false,
        })
    }

    /// CR 508.1a — does `object_id` have a "must attack if able" requirement?
    /// Sources: [`ContinuousEffectKind::MustAttack`] (self, Juggernaut-style),
    /// [`ContinuousEffectKind::FilteredMustAttack`] (board-wide), and Goad
    /// (CR 701.15b — a goaded creature attacks if able). Consumed by the
    /// attacker enumerator. Whether the requirement can actually be met is the
    /// enumerator's concern ("able" = has a legal defender).
    pub fn must_attack(&self, object_id: ObjectId) -> bool {
        if !self.goaders_of(object_id).is_empty() { return true; }
        self.continuous_effects.iter().any(|e| match &e.kind {
            ContinuousEffectKind::ConditionalSelf {
                condition,
                modification: SelfModification::MustAttack,
            } => e.source == object_id && e.is_live(self) && condition.matches(self, e.source),
            ContinuousEffectKind::MustAttack { target } =>
                *target == object_id && e.is_live(self),
            ContinuousEffectKind::FilteredMustAttack { filter } => {
                e.is_live(self)
                    && self.effect_controller(e)
                        .zip(self.objects.get(object_id))
                        .is_some_and(|(ctrl, o)|
                            filter.matches_with_source(o, self, e.source, ctrl))
            }
            _ => false,
        })
    }

    /// Does `object_id` skip its controller's untap step? Consumed
    /// by `engine::untap_step` (CR 502.1 "doesn't untap" effects).
    pub fn skips_untap(&self, object_id: ObjectId) -> bool {
        self.continuous_effects.iter().any(|e| match &e.kind {
            ContinuousEffectKind::ConditionalSelf {
                condition,
                modification: SelfModification::DontUntap,
            } => e.source == object_id && e.is_live(self) && condition.matches(self, e.source),
            ContinuousEffectKind::DontUntapTarget { target } =>
                e.is_live(self) && *target == object_id,
            ContinuousEffectKind::AttachedCreatureDontUntap =>
                e.is_live(self)
                    && self.objects.get(e.source)
                        .and_then(|s| s.attached_to) == Some(object_id),
            ContinuousEffectKind::FilteredDontUntap { filter } => {
                e.is_live(self)
                    && self.effect_controller(e)
                        .zip(self.objects.get(object_id))
                        .is_some_and(|(ctrl, o)|
                            filter.matches_with_source(o, self, e.source, ctrl))
            }
            _ => None::<()>.is_some(),
        })
    }

    /// Does a static ability untap `object_id` in the untap step of a
    /// player who is not that ability's controller?
    pub fn untaps_in_others_untap_step(&self, object_id: ObjectId) -> bool {
        self.continuous_effects.iter().any(|e| match &e.kind {
            ContinuousEffectKind::FilteredUntapInOthersUntapStep { filter } => {
                e.is_live(self)
                    && self.effect_controller(e)
                        .filter(|&ctrl| ctrl != self.active_player())
                        .zip(self.objects.get(object_id))
                        .is_some_and(|(ctrl, o)|
                            filter.matches_with_source(o, self, e.source, ctrl))
            }
            _ => false,
        })
    }

    /// Live untap caps: (filter, max, source, source controller) —
    /// "players can't untap more than `max` [filter] during their
    /// untap steps". Consumed by `engine::untap_step`.
    pub fn untap_caps(&self)
        -> Vec<(crate::targets::ObjectFilter, u32, ObjectId, PlayerId)>
    {
        self.continuous_effects.iter().filter_map(|e| match &e.kind {
            ContinuousEffectKind::UntapCap { filter, max }
                if e.is_live(self) =>
                    self.effect_controller(e).map(|ctrl|
                        (filter.clone(), *max, e.source, ctrl)),
            _ => None,
        }).collect()
    }

    /// `player`'s effective maximum hand size (CR 402.2), folding live
    /// [`ContinuousEffectKind::MaxHandSize`] statics over the format
    /// base. `NoMaximum` (Reliquary Tower) wins outright →
    /// [`usize::MAX`]; otherwise the most-permissive `SetTo` overrides
    /// the base and `Delta`s sum on top (clamped ≥ 0). The affected
    /// player is each effect's source's CURRENT controller.
    pub fn effective_max_hand_size(&self, player: PlayerId) -> usize {
        let mut no_max = false;
        let mut set_to: Option<u32> = None;
        let mut delta: i64 = 0;
        for e in &self.continuous_effects {
            let ContinuousEffectKind::MaxHandSize { modifier } = &e.kind else { continue };
            if !e.is_live(self) { continue; }
            let Some(ctrl) = self.effect_controller(e) else { continue };
            if ctrl != player { continue; }
            match modifier {
                MaxHandSizeMod::NoMaximum => no_max = true,
                MaxHandSizeMod::SetTo(n) => set_to = Some(set_to.map_or(*n, |c| c.max(*n))),
                MaxHandSizeMod::Delta(d) => delta += *d as i64,
            }
        }
        if no_max { return usize::MAX; }
        let base = set_to.unwrap_or(self.format.max_hand_size) as i64;
        (base + delta).max(0) as usize
    }

    /// Is there an effect that picks out the spells it lets a player cast or
    /// stops them from casting, live or not? Without one, both
    /// [`Self::can_cast_as_though_flash`] and
    /// [`Self::spell_cast_limit_reached`] are false of every spell.
    pub(crate) fn some_rule_reads_the_spell(&self) -> bool {
        self.continuous_effects.iter().any(|e| matches!(e.kind,
            ContinuousEffectKind::CastAsThoughFlash { .. } | ContinuousEffectKind::SpellCastLimit { .. }))
    }

    /// May `player` cast `spell` as though it had flash (CR 702.8)? True
    /// when a live [`ContinuousEffectKind::CastAsThoughFlash`] effect
    /// whose source `player` controls matches the spell (Vedalken Orrery
    /// = all spells; type-filtered variants narrow it). Folded into the
    /// instant-speed check in `legal_actions`.
    pub fn can_cast_as_though_flash(
        &self, spell: &crate::objects::GameObject, player: PlayerId,
    ) -> bool {
        self.continuous_effects.iter().any(|e| match &e.kind {
            ContinuousEffectKind::CastAsThoughFlash { spell_filter, player: granted }
                if e.is_live(self) =>
            {
                let holder = match granted {
                    Some(p) => Some(*p),
                    None => self.effect_controller(e),
                };
                holder == Some(player) && spell_filter.matches_base_with_source(spell, self, e.source, player)
            }
            _ => false,
        })
    }

    /// Would casting `spell` exceed a per-turn spell-cast limit on
    /// `caster` (Rule of Law-class)? True when a live
    /// [`ContinuousEffectKind::SpellCastLimit`] applies to `caster`, the
    /// spell is subject to its filter, and `caster` has already cast
    /// `max` matching spells this turn. Folded into the cast gate in
    /// `legal_actions`.
    /// CR 601.3e — may `player` cast spells only any time they could cast
    /// a sorcery, because a permanent another player controls says so
    /// (Teferi, Time Raveler)? See
    /// [`crate::objects::CastTimingRestriction`].
    #[inline]
    pub fn casts_restricted_to_sorcery_timing(&self, player: crate::types::PlayerId) -> bool {
        use crate::objects::CastTimingRestriction;
        let says_so = |obj: &crate::objects::GameObject| obj.controller != player
            && obj.characteristics.cast_timing == Some(CastTimingRestriction::OpponentsSorceryTiming);
        self.objects.any_in_zone(crate::zones::Zone::Battlefield, says_so)
            && (!self.may_take_printed_abilities()
                || self.objects.any_in_zone(crate::zones::Zone::Battlefield, |obj|
                    says_so(obj) && self.has_printed_abilities(obj.id)))
    }

    pub fn spell_cast_limit_reached(
        &self, spell: &crate::objects::GameObject, caster: PlayerId,
    ) -> bool {
        self.continuous_effects.iter().any(|e| match &e.kind {
            ContinuousEffectKind::SpellCastLimit { spell_filter, player, max }
                if e.is_live(self) =>
            {
                let Some(src_ctrl) = self.effect_controller(e) else { return false };
                player.matches(caster, src_ctrl)
                    && spell_filter.matches_base_with_source(spell, self, e.source, caster)
                    && crate::script::spells_cast_this_turn_with_source(
                        self, spell_filter, caster, e.source) >= *max
            }
            _ => false,
        })
    }

    /// May `player` play the top card of their library (CR 601.3e —
    /// Future Sight / Oracle of Mul Daya)? True when a live
    /// [`ContinuousEffectKind::PlayFromTopOfLibrary`] effect's source is
    /// controlled by `player`. Consumed by `legal_actions`.
    pub fn can_play_from_top_of_library(&self, player: PlayerId) -> bool {
        self.continuous_effects.iter().any(|e| matches!(
            e.kind, ContinuousEffectKind::PlayFromTopOfLibrary)
            && e.is_live(self)
            && self.effect_controller(e) == Some(player))
    }

    /// Net generic-cost delta for casting a spell whose CAST-FACE
    /// characteristics are `chars`, by `caster` (CR 601.2f — sum of
    /// live SpellCostModifier deltas whose filter matches and whose
    /// caster constraint accepts `caster`). The spell filter is
    /// evaluated against a transient object built from the face
    /// characteristics (the spell may not be a battlefield object).
    pub fn spell_cost_delta(
        &self,
        chars: &crate::objects::Characteristics,
        caster: PlayerId,
    ) -> i32 {
        // Built once a modifier asks: every cast on offer is priced here, and
        // most games have none.
        let probe = std::cell::LazyCell::new(|| crate::objects::GameObject::new(
            crate::objects::NULL_OBJECT_ID, caster,
            crate::zones::Zone::Stack, 0, chars.clone()));
        self.continuous_effects.iter().filter_map(|e| match &e.kind {
            ContinuousEffectKind::SpellCostModifier {
                spell_filter, caster: who, generic_delta,
            } if e.is_live(self) => {
                let src_ctrl = self.effect_controller(e)?;
                (who.matches(caster, src_ctrl)
                    && spell_filter.matches_base_with_source(&probe, self, e.source, src_ctrl))
                    .then_some(*generic_delta)
            }
            _ => None,
        }).sum()
    }

    /// Net generic-cost delta for activating an ability of
    /// `ability_source` (Training Grounds class). `cycling` says that it is
    /// a cycling ability.
    pub fn ability_cost_delta(
        &self,
        ability_source: ObjectId,
        cycling: bool,
    ) -> i32 {
        self.continuous_effects.iter().filter_map(|e| match &e.kind {
            ContinuousEffectKind::AbilityCostModifier {
                scope, source_filter, generic_delta,
            } if e.is_live(self) => {
                let src_ctrl = self.effect_controller(e)?;
                let m = self.objects.get(ability_source).is_some_and(|o|
                    match scope {
                        AbilityScope::Permanents => o.zone.is_battlefield(),
                        AbilityScope::AnyZone => true,
                        AbilityScope::Cycling => cycling,
                    }
                    && source_filter.matches_base_with_source(o, self, e.source, src_ctrl));
                m.then_some(*generic_delta)
            }
            _ => None,
        }).sum()
    }

    /// Total generic attack tax protecting `defender` (Ghostly
    /// Prison / Propaganda class): the sum over live [`
    /// ContinuousEffectKind::AttackTax`] effects whose SOURCE is
    /// controlled by the defender. Paid per attacking creature.
    pub fn attack_tax_total(&self, defender: PlayerId) -> u32 {
        self.continuous_effects.iter().filter_map(|e| match &e.kind {
            ContinuousEffectKind::AttackTax { generic }
                if e.is_live(self)
                    && self.effect_controller(e) == Some(defender) =>
                Some(*generic),
            _ => None,
        }).sum()
    }

    /// The combat damage `object_id` assigns: its power (CR 510.1a), or its
    /// toughness if an effect says so. Zero or less is none.
    pub fn combat_damage_assigned(&self, object_id: ObjectId) -> i32 {
        let toughness = self.continuous_effects.iter().any(|e| match &e.kind {
            ContinuousEffectKind::AssignsToughness { target } => *target == object_id && e.is_live(self),
            ContinuousEffectKind::FilteredAssignsToughness { filter } => e.is_live(self)
                && self.effect_controller(e).zip(self.objects.get(object_id))
                    .is_some_and(|(you, o)| filter.matches_with_source(o, self, e.source, you)),
            _ => false,
        });
        let amount = if toughness { self.computed_toughness(object_id) } else { self.computed_power(object_id) };
        amount.unwrap_or(0)
    }

    /// Does `object_id` have an active "can't be blocked" restriction?
    /// Consumed by [`crate::combat`]'s `block_constraints`.
    pub fn cant_be_blocked(&self, object_id: ObjectId) -> bool {
        self.continuous_effects.iter().any(|e| match &e.kind {
            ContinuousEffectKind::ConditionalSelf {
                condition,
                modification: SelfModification::CantBeBlocked,
            } => e.source == object_id && e.is_live(self) && condition.matches(self, e.source),
            ContinuousEffectKind::CantBeBlocked { target } =>
                *target == object_id && e.is_live(self),
            ContinuousEffectKind::AttachedCreatureCantBeBlocked =>
                e.is_live(self)
                    && self.objects.get(e.source)
                        .and_then(|s| s.attached_to) == Some(object_id),
            _ => false,
        })
    }

    /// Activated abilities granted to `object_id` by continuous effects,
    /// in `continuous_effects` order, one entry per granting effect:
    ///
    /// * [`ContinuousEffectKind::AttachedCreatureGrantsActivated`], from
    ///   an Aura or Equipment attached to it (CR 303.4 / 702.6
    ///   "enchanted creature has '\[cost\]: …'");
    /// * [`ContinuousEffectKind::FilteredGrantsActivated`], from a
    ///   static that names a class of permanents it belongs to
    ///   ("each creature you control with a counter on it has …").
    ///
    /// This one list is what both the legal-action enumerator and
    /// `lookup_activated_ability` read, so the flat ability index means
    /// the same ability when an action is offered and when it is
    /// applied. Two effects granting the same ability give two entries.
    pub fn granted_activated_for(&self, object_id: ObjectId)
        -> Vec<&crate::registry::ActivatedAbilityDef>
    {
        // Computed at most once, and only when a filtered grant gets
        // past its cheap checks.
        let mut computed: Option<Option<Characteristics>> = None;
        self.continuous_effects.iter().filter_map(|e| match &e.kind {
            ContinuousEffectKind::AttachedCreatureGrantsActivated { ability }
                if e.is_live(self)
                    && self.objects.get(e.source)
                        .and_then(|s| s.attached_to) == Some(object_id) =>
                Some(ability),
            ContinuousEffectKind::FilteredGrantsActivated { filter, ability } => {
                let obj = self.objects.get(object_id)?;
                if !obj.zone.is_battlefield() { return None; }
                let src_ctrl = self.effect_controller(e)?;
                // Two of the filter's own conditions, asked first because
                // they need no characteristics. The full match below asks
                // them again, so these can only save work.
                if filter.controller.as_ref()
                    .is_some_and(|c| !c.matches(obj.controller, src_ctrl))
                    || (filter.any_counter && !obj.has_any_counter())
                {
                    return None;
                }
                // The source has lost its abilities (or shows another face).
                if !e.is_live(self) { return None; }
                // A "loses all abilities" aimed at the permanent takes the
                // grant away only if it is the later of the two (CR 613.7).
                if self.ability_loss_timestamp(object_id)
                    .is_some_and(|lost| lost > e.timestamp) { return None; }
                // The grant applies in layer 6, after type-changing
                // effects: match what the permanent is now, not what is
                // printed on it. Called from outside the layer pipeline,
                // so computing here cannot recurse.
                let chars = computed
                    .get_or_insert_with(|| self.compute_characteristics(object_id))
                    .as_ref()?;
                filter.matches_in_layer(obj, chars, self, e.source, src_ctrl)
                    .then_some(&**ability)
            }
            _ => None,
        }).collect()
    }

    /// Does `object_id` have an active "can't block" restriction?
    /// Consumed by [`crate::combat::GameState::blocker_eligible`].
    pub fn cant_block(&self, object_id: ObjectId) -> bool {
        self.continuous_effects.iter().any(|e| match &e.kind {
            ContinuousEffectKind::ConditionalSelf { condition,
                modification: SelfModification::CantAttackOrBlock } =>
                e.source == object_id && e.is_live(self) && condition.matches(self, e.source),
            ContinuousEffectKind::CantBlock { target } =>
                *target == object_id && e.is_live(self),
            ContinuousEffectKind::AttachedCreatureCantBlock =>
                e.is_live(self)
                    && self.objects.get(e.source)
                        .and_then(|s| s.attached_to) == Some(object_id),
            ContinuousEffectKind::FilteredCantBlock { filter } => {
                e.is_live(self)
                    && self.effect_controller(e)
                        .zip(self.objects.get(object_id))
                        .is_some_and(|(ctrl, o)|
                            filter.matches_with_source(o, self, e.source, ctrl))
            }
            _ => false,
        })
    }

    /// Every active Protection quality on `object_id`. Reads from the
    /// post-layer characteristics so granted protections count.
    pub fn protections_on(&self, object_id: ObjectId)
        -> Vec<crate::effects::ProtectionQuality>
    {
        let Some(chars) = self.compute_characteristics(object_id) else {
            return Vec::new();
        };
        chars.keywords.iter().filter_map(|kw| match kw {
            KeywordAbility::Protection(q) => Some(q.clone()),
            _ => None,
        }).collect()
    }

    /// CR 702.16e — does `target` have Protection that matches a source
    /// with `source_chars` (treating the source as a non-spell)?
    pub fn is_protected_from(
        &self,
        target: ObjectId,
        source_chars: &Characteristics,
    ) -> bool {
        self.is_protected_from_source(target, source_chars, false)
    }

    /// CR 702.16 — does `target` have Protection that matches a source
    /// with `source_chars`, given whether the source is a spell (`true` for
    /// spells being cast or on the stack; `false` for permanents/abilities)?
    pub fn is_protected_from_source(
        &self,
        target: ObjectId,
        source_chars: &Characteristics,
        source_is_spell: bool,
    ) -> bool {
        self.protections_on(target).iter()
            .any(|q| q.matches_source_with_spell_flag(source_chars, source_is_spell))
    }

    /// CR 702.16c — would `target` reject being attached by `attacher`?
    /// An attached Aura/Equipment on the battlefield is a permanent, never
    /// a spell, so `ProtectionQuality::ColoredSpells` does not reject it.
    ///
    /// Respects per-grant [`ProtectionExemption`]s ("This effect doesn't
    /// remove this Aura", "doesn't remove Auras", "doesn't remove Auras and
    /// Equipment you control that are already attached to it"): returns `true`
    /// iff at least one active protection on `target` matches `attacher` AND
    /// does not exempt it.
    pub fn is_protected_from_attachment(
        &self,
        target: ObjectId,
        attacher: ObjectId,
    ) -> bool {
        let Some(src_chars) = self.compute_characteristics(attacher) else {
            return false;
        };
        if !self.is_protected_from_source(target, &src_chars, false) {
            return false;
        }
        let l6_idx = Layer::L6Ability as usize;
        debug_assert_eq!(Layer::all_in_order()[l6_idx], Layer::L6Ability);
        // Fast path: if no live Layer-6 effect carries an attachment exemption,
        // the protection matched above has no exemption.
        let has_exempting_grant = self.continuous_effects.layer(l6_idx).any(|e| {
            matches!(
                &e.kind,
                ContinuousEffectKind::AttachedCreatureGainsProtection { exemption, .. }
                    if !matches!(exemption, ProtectionExemption::None)
            ) && e.duration_is_live(self)
        });
        if !has_exempting_grant {
            return true;
        }
        // Slow path: replay `target`'s Layer-6 protection stack in timestamp
        // order so each active grant keeps its own source & exemption.
        let Some(mut chars) = self.compute_characteristics_through(target, Layer::L5Color) else {
            return false;
        };
        let mut active: Vec<(crate::effects::ProtectionQuality, ObjectId, ProtectionExemption)> =
            chars.keywords.iter().filter_map(|kw| match kw {
                KeywordAbility::Protection(q) => Some((
                    q.clone(),
                    crate::objects::NULL_OBJECT_ID,
                    ProtectionExemption::None,
                )),
                _ => None,
            }).collect();
        let mut without_abilities: Option<Vec<ObjectId>> = None;
        for e in self.continuous_effects.layer(l6_idx) {
            if !e.duration_is_live(self) || self.is_suppressed(e, e.layer, &mut without_abilities) {
                continue;
            }
            if !e.kind.applies_to_in_layer(
                target, e.source, self.continuous_effects.kept_controller(e), &chars, self, e.layer)
            {
                continue;
            }
            match &e.kind {
                ContinuousEffectKind::LoseAllAbilities { .. }
                | ContinuousEffectKind::FilteredLoseAllAbilities { .. } => {
                    active.clear();
                }
                ContinuousEffectKind::RemoveKeywordTarget {
                    keyword: KeywordAbility::Protection(q), ..
                }
                | ContinuousEffectKind::FilteredRemoveKeyword {
                    keyword: KeywordAbility::Protection(q), ..
                }
                | ContinuousEffectKind::AttachedCreatureLosesKeyword {
                    keyword: KeywordAbility::Protection(q),
                } => {
                    active.retain(|(pq, _, _)| pq != q);
                }
                ContinuousEffectKind::GrantKeywordTarget {
                    keyword: KeywordAbility::Protection(q), ..
                }
                | ContinuousEffectKind::GrantKeywordToController {
                    keyword: KeywordAbility::Protection(q), ..
                }
                | ContinuousEffectKind::FilteredGrantKeyword {
                    keyword: KeywordAbility::Protection(q), ..
                }
                | ContinuousEffectKind::AttachedCreatureGainsKeyword {
                    keyword: KeywordAbility::Protection(q),
                }
                | ContinuousEffectKind::ConditionalSelf {
                    modification: SelfModification::GrantKeyword(KeywordAbility::Protection(q)),
                    ..
                } => {
                    if let Some(q) = quality_granted_by(q, e.source, self) {
                        active.push((q, e.source, ProtectionExemption::None));
                    }
                }
                ContinuousEffectKind::AttachedCreatureGainsProtection { quality, exemption } => {
                    if let Some(q) = quality_granted_by(quality, e.source, self) {
                        active.push((q, e.source, exemption.clone()));
                    }
                }
                ContinuousEffectKind::Custom(_) => {
                    let before: Vec<crate::effects::ProtectionQuality> = chars.keywords.iter()
                        .filter_map(|kw| match kw {
                            KeywordAbility::Protection(q) => Some(q.clone()),
                            _ => None,
                        })
                        .collect();
                    e.kind.apply(target, e.source, self.continuous_effects.kept_controller(e), &mut chars, self);
                    let after: Vec<crate::effects::ProtectionQuality> = chars.keywords.iter()
                        .filter_map(|kw| match kw {
                            KeywordAbility::Protection(q) => Some(q.clone()),
                            _ => None,
                        })
                        .collect();
                    active.retain(|(pq, _, _)| after.contains(pq));
                    for q in after {
                        if !before.contains(&q) {
                            active.push((q, e.source, ProtectionExemption::None));
                        }
                    }
                    continue;
                }
                _ => {}
            }
            e.kind.apply(target, e.source, self.continuous_effects.kept_controller(e), &mut chars, self);
        }
        active.iter().any(|(q, eff_source, exemption)| {
            q.matches_source_with_spell_flag(&src_chars, false)
                && !self.protection_exempts(exemption, *eff_source, attacher, &src_chars)
        })
    }

    fn protection_exempts(
        &self,
        exemption: &ProtectionExemption,
        effect_source: ObjectId,
        attacher: ObjectId,
        attacher_chars: &Characteristics,
    ) -> bool {
        match exemption {
            ProtectionExemption::None => false,
            ProtectionExemption::SourceAura => attacher == effect_source,
            ProtectionExemption::AllAuras => attacher_chars.is_aura,
            ProtectionExemption::AlreadyAttachedControlled { controller, exempt_ids } => {
                let effective_ctrl = self.objects.get(effect_source)
                    .map(|o| o.controller)
                    .unwrap_or(*controller);
                exempt_ids.contains(&attacher)
                    && self.objects.get(attacher).is_some_and(|o| o.controller == effective_ctrl)
            }
        }
    }

    /// CR 702.16b/e — does Protection on `target` reject being targeted
    /// by `source` object? Distinguishes spells (on the stack or being cast)
    /// from abilities (battlefield permanents or `with_ability_targeting(true)`).
    pub fn is_protected_target_of(
        &self,
        target: ObjectId,
        source: ObjectId,
    ) -> bool {
        let Some(src_obj) = self.objects.get(source) else {
            return false;
        };
        let is_ability = TARGETING_IS_ABILITY.with(|c| c.get());
        let source_is_spell = !is_ability
            && !src_obj.zone.is_battlefield()
            && (src_obj.zone != crate::zones::Zone::Stack
                || self.find_stack_entry(source).is_none_or(|e| e.is_spell()));
        let Some(src_chars) = self.compute_characteristics(source) else {
            return false;
        };
        self.is_protected_from_source(target, &src_chars, source_is_spell)
    }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::Effect;
    use crate::mana::ManaCost;
    use crate::objects::{Characteristics, GameObject};
    use crate::targets::ObjectFilter;
    use crate::zones::Zone;

    fn creature_chars(p: i32, t: i32) -> Characteristics {
        Characteristics {
            mana_cost: Some(ManaCost::parse("{G}").unwrap()),
            colors: ColorSet::green(),
            types: TypeLine::CREATURE.into(),
            power: Some(PtValue::Fixed(p)),
            toughness: Some(PtValue::Fixed(t)),
            ..Default::default()
        }
    }

    fn put_creature(s: &mut GameState, owner: PlayerId, p: i32, t: i32) -> ObjectId {
        let id = s.allocate_object_id();
        let mut obj = GameObject::new(id, owner, Zone::Battlefield, 1, creature_chars(p, t));
        obj.controller = owner;
        s.objects.insert(obj);
        id
    }

    // --- Layer order --------------------------------------------------------

    #[test]
    fn layer_order_is_canonical() {
        let layers = Layer::all_in_order();
        assert_eq!(layers.len(), 11);
        assert_eq!(layers[0], Layer::L1Copy);
        assert_eq!(layers[6], Layer::L7aPTCharacteristicDefining);
        assert_eq!(layers[9], Layer::L7dPTCounters);
        assert_eq!(layers[10], Layer::L7ePTSwitching);
    }

    // --- compute_characteristics baseline ----------------------------------

    #[test]
    fn computes_base_characteristics_unchanged() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        let chars = s.compute_characteristics(c).unwrap();
        assert_eq!(chars.power, Some(PtValue::Fixed(2)));
        assert_eq!(chars.toughness, Some(PtValue::Fixed(2)));
    }

    #[test]
    fn computed_pt_matches_base_with_no_effects() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 3, 4);
        assert_eq!(s.computed_power(c), Some(3));
        assert_eq!(s.computed_toughness(c), Some(4));
    }

    // --- Layer 7c pump ------------------------------------------------------

    #[test]
    fn pump_adds_to_power_and_toughness() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        s.add_continuous_effect(
            ContinuousEffect::pump(999, c, 3, 3, Duration::EndOfTurn));
        assert_eq!(s.computed_power(c), Some(5));
        assert_eq!(s.computed_toughness(c), Some(5));
    }

    #[test]
    fn multiple_pumps_stack() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 1, 1);
        s.add_continuous_effect(
            ContinuousEffect::pump(999, c, 1, 1, Duration::EndOfTurn));
        s.add_continuous_effect(
            ContinuousEffect::pump(999, c, 2, 0, Duration::EndOfTurn));
        assert_eq!(s.computed_power(c), Some(4));
        assert_eq!(s.computed_toughness(c), Some(2));
    }

    #[test]
    fn pump_on_other_object_does_not_leak() {
        let mut s = GameState::new(2, 0);
        let c1 = put_creature(&mut s, 0, 2, 2);
        let c2 = put_creature(&mut s, 0, 2, 2);
        s.add_continuous_effect(
            ContinuousEffect::pump(999, c1, 3, 3, Duration::EndOfTurn));
        assert_eq!(s.computed_power(c1), Some(5));
        assert_eq!(s.computed_power(c2), Some(2));
    }

    // --- Layer 7b set-P/T ---------------------------------------------------

    #[test]
    fn set_pt_overrides_base_value() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 5, 5);
        s.add_continuous_effect(
            ContinuousEffect::set_pt(999, c, 1, 1, Duration::Permanent));
        assert_eq!(s.computed_power(c), Some(1));
        assert_eq!(s.computed_toughness(c), Some(1));
    }

    #[test]
    fn set_pt_then_pump_stacks_correctly() {
        // L7b applies first, so SetPT forces to 1/1, then L7c pump
        // adds +2/+2 → final 3/3.
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 5, 5);
        s.add_continuous_effect(
            ContinuousEffect::set_pt(999, c, 1, 1, Duration::Permanent));
        s.add_continuous_effect(
            ContinuousEffect::pump(999, c, 2, 2, Duration::EndOfTurn));
        assert_eq!(s.computed_power(c), Some(3));
        assert_eq!(s.computed_toughness(c), Some(3));
    }

    // --- Layer 7d counters --------------------------------------------------

    #[test]
    fn plus_one_counters_apply_in_layer_7d() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        s.objects.get_mut(c).unwrap()
            .add_counters(CounterKind::PlusOnePlusOne, 3);
        assert_eq!(s.computed_power(c), Some(5));
        assert_eq!(s.computed_toughness(c), Some(5));
    }

    #[test]
    fn minus_one_counters_reduce_pt() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 3, 3);
        s.objects.get_mut(c).unwrap()
            .add_counters(CounterKind::MinusOneMinusOne, 1);
        assert_eq!(s.computed_power(c), Some(2));
        assert_eq!(s.computed_toughness(c), Some(2));
    }

    #[test]
    fn pump_then_counters_stack() {
        // Pump +1/+1 (L7c) then three +1/+1 counters (L7d).
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 1, 1);
        s.add_continuous_effect(
            ContinuousEffect::pump(999, c, 1, 1, Duration::EndOfTurn));
        s.objects.get_mut(c).unwrap()
            .add_counters(CounterKind::PlusOnePlusOne, 3);
        assert_eq!(s.computed_power(c), Some(5));
    }

    // --- Anthem -------------------------------------------------------------

    #[test]
    fn anthem_buffs_all_controller_creatures() {
        let mut s = GameState::new(2, 0);
        let mine1 = put_creature(&mut s, 0, 1, 1);
        let mine2 = put_creature(&mut s, 0, 2, 2);
        let theirs = put_creature(&mut s, 1, 3, 3);

        s.add_continuous_effect(
            ContinuousEffect::anthem(999, /*ctrl=*/ 0, 1, 1, Duration::Permanent));

        assert_eq!(s.computed_power(mine1), Some(2));
        assert_eq!(s.computed_power(mine2), Some(3));
        assert_eq!(s.computed_power(theirs), Some(3)); // unchanged
    }

    #[test]
    fn attached_cant_attack_block_follow_the_host() {
        // Pacifism: an Aura whose can't-attack/block markers resolve
        // through `source.attached_to`, so the restriction lands on the
        // enchanted creature, not the Aura.
        let mut s = GameState::new(2, 0);
        let creature = put_creature(&mut s, 0, 2, 2);
        let aura = s.allocate_object_id();
        s.objects.insert(GameObject::new(
            aura, 0, Zone::Battlefield, 1, Characteristics {
                types: TypeLine::ENCHANTMENT.into(),
                ..Default::default()
            }));

        s.add_continuous_effect(
            ContinuousEffect::attached_cant_attack(aura, Duration::WhileSourceOnBattlefield));
        s.add_continuous_effect(
            ContinuousEffect::attached_cant_block(aura, Duration::WhileSourceOnBattlefield));

        // Unattached: inert.
        assert!(!s.cant_attack(creature));
        assert!(!s.cant_block(creature));

        // Attach the Aura; the markers now bite the enchanted creature.
        s.objects.get_mut(aura).unwrap().attached_to = Some(creature);
        s.objects.get_mut(creature).unwrap().attachments.push(aura);
        assert!(s.cant_attack(creature), "enchanted creature can't attack");
        assert!(s.cant_block(creature), "enchanted creature can't block");
        // The Aura itself is unaffected.
        assert!(!s.cant_attack(aura));
    }

    /// "Enchanted creature is goaded" (CR 701.15b): goaded by the Aura's
    /// controller while it is attached, whoever controls the creature.
    #[test]
    fn attached_goad_follows_the_host_and_the_auras_controller() {
        let mut s = GameState::new(3, 0);
        let creature = put_creature(&mut s, 0, 2, 2);
        let aura = s.allocate_object_id();
        s.objects.insert(GameObject::new(
            aura, 1, Zone::Battlefield, 1, Characteristics {
                types: TypeLine::ENCHANTMENT.into(), ..Default::default() }));
        s.add_continuous_effect(
            ContinuousEffect::attached_goad(aura, Duration::WhileSourceOnBattlefield));

        // Unattached: inert.
        assert!(s.goaders_of(creature).is_empty());
        assert!(!s.must_attack(creature));

        s.objects.get_mut(aura).unwrap().attached_to = Some(creature);
        s.objects.get_mut(creature).unwrap().attachments.push(aura);
        assert_eq!(s.goaders_of(creature), vec![1], "goaded by the Aura's controller");
        assert!(s.must_attack(creature));
        assert!(s.goaders_of(aura).is_empty(), "the Aura itself isn't");

        // The Aura changes hands: its new controller is the goader.
        s.objects.get_mut(aura).unwrap().controller = 2;
        assert_eq!(s.goaders_of(creature), vec![2]);

        // A spell's goad by the same player adds nothing (701.15d); by
        // another it adds a goader (701.15c).
        s.add_continuous_effect(ContinuousEffect::goad(
            creature, creature, 2, Duration::UntilYourNextTurn(2)));
        assert_eq!(s.goaders_of(creature), vec![2]);
        s.add_continuous_effect(ContinuousEffect::goad(
            creature, creature, 1, Duration::UntilYourNextTurn(1)));
        assert_eq!(s.goaders_of(creature), vec![1, 2]);
    }

    #[test]
    fn aura_grants_protection_via_attached_keyword() {
        // "Enchanted creature has protection from red" — attached_keyword
        // carries the Protection keyword to the host; the existing
        // protection enforcement (is_protected_from) then applies. No
        // new engine surface — pure pack idiom.
        use crate::effects::{KeywordAbility, ProtectionQuality};
        use crate::types::Color;
        let mut s = GameState::new(2, 0);
        let host = put_creature(&mut s, 0, 2, 2);
        let aura = s.allocate_object_id();
        s.objects.insert(GameObject::new(
            aura, 0, Zone::Battlefield, 1, Characteristics {
                types: TypeLine::ENCHANTMENT.into(), ..Default::default() }));
        s.objects.get_mut(aura).unwrap().attached_to = Some(host);
        s.add_continuous_effect(ContinuousEffect::attached_keyword(
            aura, KeywordAbility::Protection(ProtectionQuality::Color(Color::Red)),
            Duration::WhileSourceOnBattlefield));

        let red = Characteristics { colors: ColorSet::red(), ..Default::default() };
        let blue = Characteristics { colors: ColorSet::blue(), ..Default::default() };
        assert!(s.is_protected_from(host, &red), "protected from red source");
        assert!(!s.is_protected_from(host, &blue), "not from blue");
    }

    #[test]
    fn attached_pt_per_match_counts_from_host_controllers_board() {
        // Blanchwood Armor: "+1/+1 for each Forest you control" — modeled
        // as a per-match attached pump counted from the source (aura)
        // controller's perspective.
        use crate::targets::{ControllerConstraint, ObjectFilter};
        let mut s = GameState::new(2, 0);
        let host = put_creature(&mut s, 0, 2, 2);
        // Two more creatures controlled by player 0 (the count target).
        put_creature(&mut s, 0, 1, 1);
        put_creature(&mut s, 0, 1, 1);
        let aura = s.allocate_object_id();
        s.objects.insert(GameObject::new(
            aura, 0, Zone::Battlefield, 1, Characteristics {
                types: TypeLine::ENCHANTMENT.into(), ..Default::default() }));
        s.objects.get_mut(aura).unwrap().attached_to = Some(host);

        // +1/+1 for each creature you control. Host (2/2) + 2 others = 3
        // creatures controlled by player 0 → +3/+3.
        s.add_continuous_effect(ContinuousEffect::attached_pt_per_match(
            aura,
            ObjectFilter::creature().controlled_by(ControllerConstraint::You),
            1, 1, Duration::WhileSourceOnBattlefield));
        assert_eq!(s.computed_power(host), Some(2 + 3));
        assert_eq!(s.computed_toughness(host), Some(2 + 3));
    }

    #[test]
    fn attached_dont_untap_cant_be_blocked_set_pt_follow_the_host() {
        // The Wave-2 easy-win attached markers/effects: each resolves
        // through `source.attached_to` like the cant-attack/block pair.
        let mut s = GameState::new(2, 0);
        let creature = put_creature(&mut s, 0, 3, 3);
        let aura = s.allocate_object_id();
        s.objects.insert(GameObject::new(
            aura, 0, Zone::Battlefield, 1, Characteristics {
                types: TypeLine::ENCHANTMENT.into(),
                ..Default::default()
            }));

        s.add_continuous_effect(
            ContinuousEffect::attached_dont_untap(aura, Duration::WhileSourceOnBattlefield));
        s.add_continuous_effect(
            ContinuousEffect::attached_cant_be_blocked(aura, Duration::WhileSourceOnBattlefield));
        s.add_continuous_effect(
            ContinuousEffect::attached_set_pt(aura, 0, 1, Duration::WhileSourceOnBattlefield));

        // Unattached: inert (P/T unchanged, no restrictions).
        assert!(!s.skips_untap(creature));
        assert!(!s.cant_be_blocked(creature));
        assert_eq!(s.computed_power(creature), Some(3));

        // Attach: all three bite the host.
        s.objects.get_mut(aura).unwrap().attached_to = Some(creature);
        s.objects.get_mut(creature).unwrap().attachments.push(aura);
        assert!(s.skips_untap(creature), "enchanted creature doesn't untap");
        assert!(s.cant_be_blocked(creature), "enchanted creature can't be blocked");
        assert_eq!(s.computed_power(creature), Some(0), "base P/T set to 0/1");
        assert_eq!(s.computed_toughness(creature), Some(1));
        // The Aura itself is unaffected.
        assert!(!s.skips_untap(aura));
    }

    #[test]
    fn lose_all_abilities_clears_keywords() {
        use crate::effects::KeywordAbility;
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        s.objects.get_mut(c).unwrap().characteristics.keywords =
            vec![KeywordAbility::Flying, KeywordAbility::Trample];
        s.add_continuous_effect(
            ContinuousEffect::lose_all_abilities(999, c, Duration::EndOfTurn));
        assert!(s.effective_keywords(c).is_empty(), "all keyword abilities stripped");
    }

    #[test]
    fn add_type_and_set_color_alter_characteristics() {
        use crate::types::{TypeLine, ColorSet};
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2); // green creature
        // "becomes an artifact in addition" — additive type.
        s.add_continuous_effect(
            ContinuousEffect::add_type(999, c, TypeLine::ARTIFACT.into(), Duration::Permanent));
        // "becomes black".
        s.add_continuous_effect(
            ContinuousEffect::set_color(999, c, ColorSet::black(), Duration::Permanent));
        let cc = s.compute_characteristics(c).unwrap();
        assert!(cc.types.is_creature() && cc.types.is_artifact(),
            "artifact added without losing creature");
        assert_eq!(cc.colors, ColorSet::black(), "color set replaced to black");
    }

    #[test]
    fn cant_block_marker_blocks_blocker_eligibility() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 1, 2, 2);
        assert!(!s.cant_block(c));
        s.add_continuous_effect(
            ContinuousEffect::cant_block(999, c, Duration::EndOfTurn));
        assert!(s.cant_block(c), "can't-block marker is queryable by combat");
    }

    #[test]
    fn keyword_anthem_grants_to_all_controller_creatures_only() {
        // "Creatures you control have menace" — the Class level-2 shape.
        let mut s = GameState::new(2, 0);
        let mine1 = put_creature(&mut s, 0, 1, 1);
        let mine2 = put_creature(&mut s, 0, 2, 2);
        let theirs = put_creature(&mut s, 1, 3, 3);
        // A real source on the battlefield: a source-bound effect from a
        // phantom id is refused at installation (A1.5ax).
        let source = put_creature(&mut s, 0, 0, 1);

        s.add_continuous_effect(ContinuousEffect::keyword_anthem(
            source, /*ctrl=*/ 0, KeywordAbility::Menace, Duration::WhileSourceOnBattlefield));

        assert!(s.has_keyword(mine1, &KeywordAbility::Menace));
        assert!(s.has_keyword(mine2, &KeywordAbility::Menace));
        assert!(!s.has_keyword(theirs, &KeywordAbility::Menace)); // opponent's, unchanged
    }

    // --- has_lethal_damage uses the pipeline -------------------------------

    #[test]
    fn lethal_damage_with_pump_needs_more_damage() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        s.objects.get_mut(c).unwrap().mark_damage(2);
        assert!(s.has_lethal_damage(c));

        // Pump +0/+1 → toughness 3, no longer lethal at 2 damage.
        s.add_continuous_effect(
            ContinuousEffect::pump(999, c, 0, 1, Duration::EndOfTurn));
        assert!(!s.has_lethal_damage(c));
    }

    // --- Timestamp ordering within a layer --------------------------------

    #[test]
    fn set_pt_with_later_timestamp_wins_on_same_layer() {
        // Two SetPT effects: latest-timestamp applies last (both are L7b).
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 5, 5);
        s.add_continuous_effect(
            ContinuousEffect::set_pt(1, c, 1, 1, Duration::Permanent));
        s.add_continuous_effect(
            ContinuousEffect::set_pt(2, c, 4, 4, Duration::Permanent));
        assert_eq!(s.computed_power(c), Some(4));
        assert_eq!(s.computed_toughness(c), Some(4));
    }

    #[test]
    fn next_timestamp_is_monotonic() {
        let mut s = GameState::new(2, 0);
        let t1 = s.next_timestamp();
        let t2 = s.next_timestamp();
        let t3 = s.next_timestamp();
        assert!(t1 < t2);
        assert!(t2 < t3);
    }

    // --- Duration / expiry -------------------------------------------------

    #[test]
    fn expire_end_of_turn_removes_eot_effects() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        s.add_continuous_effect(
            ContinuousEffect::pump(999, c, 3, 3, Duration::EndOfTurn));
        s.add_continuous_effect(
            ContinuousEffect::pump(999, c, 1, 1, Duration::Permanent));
        assert_eq!(s.computed_power(c), Some(6)); // 2+3+1

        s.expire_end_of_turn_effects();
        assert_eq!(s.continuous_effects.len(), 1);
        assert_eq!(s.computed_power(c), Some(3)); // 2+1
    }

    #[test]
    fn expire_effects_from_source_respects_while_source_on_battlefield() {
        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, 1, 1);
        let target = put_creature(&mut s, 0, 2, 2);
        s.add_continuous_effect(ContinuousEffect::anthem(
            src, 0, 1, 1, Duration::WhileSourceOnBattlefield));
        assert_eq!(s.computed_power(target), Some(3));

        // Source leaves.
        s.expire_effects_from_source(src);
        assert_eq!(s.computed_power(target), Some(2));
    }

    #[test]
    fn expire_effects_from_source_leaves_others() {
        let mut s = GameState::new(2, 0);
        let src_a = put_creature(&mut s, 0, 1, 1);
        let src_b = put_creature(&mut s, 0, 1, 1);
        let target = put_creature(&mut s, 0, 2, 2);
        s.add_continuous_effect(ContinuousEffect::anthem(
            src_a, 0, 1, 0, Duration::WhileSourceOnBattlefield));
        s.add_continuous_effect(ContinuousEffect::anthem(
            src_b, 0, 0, 1, Duration::WhileSourceOnBattlefield));

        s.expire_effects_from_source(src_a);
        // src_b's anthem still applies.
        assert_eq!(s.computed_power(target), Some(2)); // base, no power
        assert_eq!(s.computed_toughness(target), Some(3)); // +1 from src_b
    }

    // --- Effect::Pump integration ------------------------------------------

    #[test]
    fn effect_pump_pushes_continuous_effect() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        Effect::Pump {
            target: c,
            power: 3,
            toughness: 3,
            duration: Duration::EndOfTurn,
            keywords: vec![],
        }.execute(&mut s);
        // The pump registered a continuous effect; computed P/T reflects it.
        assert_eq!(s.computed_power(c), Some(5));
        assert_eq!(s.computed_toughness(c), Some(5));
    }

    // --- Defensive: missing object, no effects ----------------------------

    #[test]
    fn compute_characteristics_missing_object_returns_none() {
        let s = GameState::new(2, 0);
        assert!(s.compute_characteristics(999).is_none());
    }

    // --- Keyword grants (Layer 6) -----------------------------------------

    #[test]
    fn attached_keyword_follows_the_attachment() {
        let mut s = GameState::new(2, 0);
        let equipment = put_creature(&mut s, 0, 1, 1); // stands in for the Equipment
        let bearer_a = put_creature(&mut s, 0, 2, 2);
        let bearer_b = put_creature(&mut s, 0, 2, 2);
        s.add_continuous_effect(ContinuousEffect::attached_keyword(
            equipment, KeywordAbility::Vigilance,
            Duration::WhileSourceOnBattlefield,
        ));
        // Unattached: inert.
        assert!(!s.has_keyword(bearer_a, &KeywordAbility::Vigilance));
        // Attach to A: A has it, B doesn't.
        s.objects.get_mut(equipment).unwrap().attached_to = Some(bearer_a);
        assert!( s.has_keyword(bearer_a, &KeywordAbility::Vigilance));
        assert!(!s.has_keyword(bearer_b, &KeywordAbility::Vigilance));
        // Move to B: follows dynamically.
        s.objects.get_mut(equipment).unwrap().attached_to = Some(bearer_b);
        assert!(!s.has_keyword(bearer_a, &KeywordAbility::Vigilance));
        assert!( s.has_keyword(bearer_b, &KeywordAbility::Vigilance));
    }

    #[test]
    fn targeted_subtype_add_and_attached_type_add() {
        let mut s = GameState::new(2, 0);
        let equipment = put_creature(&mut s, 0, 0, 0);
        let bearer = put_creature(&mut s, 0, 2, 2);
        let other = put_creature(&mut s, 0, 2, 2);
        // Targeted: `other` becomes subtype-7 ("Mutant").
        s.add_continuous_effect(ContinuousEffect::add_subtypes(
            0, other, {
                let mut set = crate::types::SubtypeSet::new();
                set.0.insert(7);
                set
            }, Duration::Permanent,
        ));
        assert!( s.compute_characteristics(other).unwrap().subtypes.contains(7));
        assert!(!s.compute_characteristics(bearer).unwrap().subtypes.contains(7));
        // Attached card-type add: bearer becomes an ARTIFACT creature.
        s.add_continuous_effect(ContinuousEffect::attached_types(
            equipment, crate::types::TypeLine::ARTIFACT.into(),
            Duration::WhileSourceOnBattlefield,
        ));
        s.objects.get_mut(equipment).unwrap().attached_to = Some(bearer);
        let chars = s.compute_characteristics(bearer).unwrap();
        assert!(chars.types.is_artifact());
        assert!(chars.types.is_creature()); // additive, not replacing
    }

    #[test]
    fn filtered_pump_and_keyword_hit_the_matching_class_only() {
        let mut s = GameState::new(2, 0);
        let anthem_src = put_creature(&mut s, 0, 0, 0);
        let my_flyer = {
            let id = s.allocate_object_id();
            let mut chars = creature_chars(2, 2);
            chars.keywords.push(KeywordAbility::Flying);
            let mut o = GameObject::new(id, 0, Zone::Battlefield, 0, chars);
            o.controller = 0;
            s.objects.insert(o);
            id
        };
        let my_grounded = put_creature(&mut s, 0, 2, 2);
        let their_flyer = {
            let id = s.allocate_object_id();
            let mut chars = creature_chars(2, 2);
            chars.keywords.push(KeywordAbility::Flying);
            let mut o = GameObject::new(id, 1, Zone::Battlefield, 0, chars);
            o.controller = 1;
            s.objects.insert(o);
            id
        };
        // "Creatures with flying you control get +1/+1 and have
        // vigilance" — perspective = the SOURCE's controller (P0).
        let filter = crate::targets::ObjectFilter::creature()
            .with_keyword(KeywordAbility::Flying)
            .controlled_by(crate::targets::ControllerConstraint::You);
        s.add_continuous_effect(ContinuousEffect::filtered_pump(
            anthem_src, filter.clone(), 1, 1,
            Duration::WhileSourceOnBattlefield));
        s.add_continuous_effect(ContinuousEffect::filtered_keyword(
            anthem_src, filter, KeywordAbility::Vigilance,
            Duration::WhileSourceOnBattlefield));
        assert_eq!(s.computed_power(my_flyer), Some(3));
        assert!(s.has_keyword(my_flyer, &KeywordAbility::Vigilance));
        assert_eq!(s.computed_power(my_grounded), Some(2));
        assert_eq!(s.computed_power(their_flyer), Some(2));
        assert!(!s.has_keyword(their_flyer, &KeywordAbility::Vigilance));
    }

    /// "Creatures with toxic get +1/+1", and a count of them, follow a
    /// toxic that comes and goes (A1.5nb).
    #[test]
    fn a_filter_on_a_keyword_kind_follows_the_keyword() {
        let mut s = GameState::new(2, 0);
        let source = put_creature(&mut s, 0, 0, 0);
        let (one, other) = (put_creature(&mut s, 0, 2, 2), put_creature(&mut s, 0, 2, 2));
        let filter = crate::targets::ObjectFilter::creature().with_keyword_kind(KeywordKind::Toxic);
        s.add_continuous_effect(ContinuousEffect::filtered_pump(
            source, filter.clone(), 1, 1, Duration::WhileSourceOnBattlefield));
        let now = |s: &GameState| (s.computed_power(one), s.computed_power(other),
            s.count_matching_pre_pt(&filter, source, 0));
        assert_eq!(now(&s), (Some(2), Some(2), 0));
        s.objects.get_mut(one).unwrap().characteristics.keywords.push(KeywordAbility::Toxic(1));
        assert_eq!(now(&s), (Some(3), Some(2), 1));
        s.add_continuous_effect(ContinuousEffect::grant_keyword(
            source, other, KeywordAbility::Toxic(4), Duration::EndOfTurn));
        assert_eq!(now(&s), (Some(3), Some(3), 2));
        s.add_continuous_effect(ContinuousEffect::lose_all_abilities(source, one, Duration::Permanent));
        assert_eq!(now(&s), (Some(2), Some(3), 1));
        s.continuous_effects.retain(|e| e.duration != Duration::EndOfTurn);
        assert_eq!(now(&s), (Some(2), Some(2), 0));
    }

    #[test]
    fn filtered_lose_abilities_and_set_base_pt() {
        use crate::targets::{ControllerConstraint, ObjectFilter};
        // Poppet Factory: "Creature tokens you control lose all abilities and
        // have base power and toughness 3/3."
        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, 0, 0);
        // A creature token you control: Flying, base 5/5.
        let token = {
            let id = s.allocate_object_id();
            let mut chars = creature_chars(5, 5);
            chars.keywords.push(KeywordAbility::Flying);
            let mut o = GameObject::new(id, 0, Zone::Battlefield, 0, chars);
            o.controller = 0;
            o.is_token = true;
            s.objects.insert(o);
            id
        };
        // A non-token creature you control (must be untouched).
        let nontoken = put_creature(&mut s, 0, 4, 4);
        s.objects.get_mut(nontoken).unwrap()
            .characteristics.keywords.push(KeywordAbility::Trample);

        let tok_filter = ObjectFilter {
            is_token: Some(true),
            ..ObjectFilter::creature().controlled_by(ControllerConstraint::You)
        };
        s.add_continuous_effect(ContinuousEffect::filtered_lose_abilities(
            src, tok_filter.clone(), Duration::WhileSourceOnBattlefield));
        s.add_continuous_effect(ContinuousEffect::filtered_set_base_pt(
            src, tok_filter, 3, 3, Duration::WhileSourceOnBattlefield));

        // Token: abilities stripped, base 3/3.
        assert_eq!(s.computed_power(token), Some(3));
        assert_eq!(s.computed_toughness(token), Some(3));
        assert!(!s.has_keyword(token, &KeywordAbility::Flying));
        // Non-token: untouched.
        assert_eq!(s.computed_power(nontoken), Some(4));
        assert!(s.has_keyword(nontoken, &KeywordAbility::Trample));
    }

    #[test]
    fn spell_and_ability_cost_deltas() {
        use crate::targets::{ControllerConstraint, ObjectFilter};
        let mut s = GameState::new(2, 0);
        let chill = put_creature(&mut s, 0, 0, 4); // stands in for Chill
        // "Red spells cost {1} more to cast" (any caster).
        s.add_continuous_effect(ContinuousEffect::spell_cost_modifier(
            chill,
            ObjectFilter::new().with_colors(crate::types::ColorSet::red()),
            ControllerConstraint::Any, 1,
            Duration::WhileSourceOnBattlefield));
        // "Spells YOU cast cost {2} less" (controller-scoped).
        s.add_continuous_effect(ContinuousEffect::spell_cost_modifier(
            chill, ObjectFilter::default(),
            ControllerConstraint::You, -2,
            Duration::WhileSourceOnBattlefield));
        let red_spell = Characteristics {
            colors: crate::types::ColorSet::red(),
            types: crate::types::TypeLine::INSTANT.into(),
            ..Default::default()
        };
        // P0 (the modifier controller): +1 tax, -2 reduction = -1 net.
        assert_eq!(s.spell_cost_delta(&red_spell, 0), -1);
        // P1: only the unscoped tax applies.
        assert_eq!(s.spell_cost_delta(&red_spell, 1), 1);
        // The generic floor: {R} (no generic) taxed +1 grows a {1};
        // reduced -2 stays {R}.
        let r_cost = crate::mana::ManaCost::parse("{R}").unwrap();
        assert_eq!(r_cost.with_generic_delta(1),
                   crate::mana::ManaCost::parse("{1}{R}").unwrap());
        assert_eq!(r_cost.with_generic_delta(-2), r_cost);

        // Training Grounds: abilities of creatures you control cost
        // {2} less.
        let dork = put_creature(&mut s, 0, 1, 1);
        s.add_continuous_effect(ContinuousEffect::ability_cost_modifier(
            chill,
            ObjectFilter::creature().controlled_by(ControllerConstraint::You),
            -2, Duration::WhileSourceOnBattlefield));
        assert_eq!(s.ability_cost_delta(dork, false), -2);
    }

    #[test]
    fn filtered_max_blockers_and_filtered_keyword_removal() {
        let mut s = GameState::new(2, 0);
        let ground = put_creature(&mut s, 0, 0, 4);
        let mine = put_creature(&mut s, 0, 2, 2);
        let theirs = put_creature(&mut s, 1, 2, 2);
        // Familiar Ground: my creatures can't be blocked by >1.
        s.add_continuous_effect(ContinuousEffect::filtered_max_blockers(
            ground,
            crate::targets::ObjectFilter::creature()
                .controlled_by(crate::targets::ControllerConstraint::You),
            1, Duration::WhileSourceOnBattlefield));
        assert_eq!(s.block_constraints(mine).max_blockers, Some(1));
        assert_eq!(s.block_constraints(theirs).max_blockers, None);

        // Gravity Sphere: all creatures lose flying.
        s.objects.get_mut(theirs).unwrap().characteristics.keywords
            .push(KeywordAbility::Flying);
        assert!(s.has_keyword(theirs, &KeywordAbility::Flying));
        s.add_continuous_effect(ContinuousEffect::filtered_remove_keyword(
            ground, crate::targets::ObjectFilter::creature(),
            KeywordAbility::Flying, Duration::WhileSourceOnBattlefield));
        assert!(!s.has_keyword(theirs, &KeywordAbility::Flying));
    }

    #[test]
    fn filtered_cant_block_and_attack_tax_scanners() {
        let mut s = GameState::new(2, 0);
        let prison = put_creature(&mut s, 0, 0, 4);
        let weenie = put_creature(&mut s, 1, 1, 1);
        let big = put_creature(&mut s, 1, 5, 5);
        // "Creatures with power 2 or less can't block."
        s.add_continuous_effect(ContinuousEffect::filtered_cant_block(
            prison,
            crate::targets::ObjectFilter::creature().with_max_power(2),
            Duration::WhileSourceOnBattlefield));
        assert!( s.cant_block(weenie));
        assert!(!s.cant_block(big));
        // Ghostly Prison protecting P0 (the prison's controller).
        s.add_continuous_effect(ContinuousEffect::attack_tax(
            prison, 2, Duration::WhileSourceOnBattlefield));
        assert_eq!(s.attack_tax_total(0), 2);
        assert_eq!(s.attack_tax_total(1), 0);
    }

    #[test]
    fn filtered_pump_dynamic_scales_only_matching_creatures() {
        // "Creatures you control get +X/+X, where X is the number of
        // creatures you control" (knowledge_is_power class).
        fn per_you_creature(s: &GameState, source: ObjectId) -> (i32, i32) {
            let Some(src) = s.objects.get(source) else { return (0, 0); };
            let n = s.objects.iter()
                .filter(|o| o.zone.is_battlefield() && o.is_creature()
                    && o.controller == src.controller)
                .count() as i32;
            (n, n)
        }
        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, 0, 0);
        let mine = put_creature(&mut s, 0, 2, 2);
        let theirs = put_creature(&mut s, 1, 2, 2);
        let filter = crate::targets::ObjectFilter::creature()
            .controlled_by(crate::targets::ControllerConstraint::You);
        s.add_continuous_effect(ContinuousEffect::filtered_pump_dynamic(
            src, filter, per_you_creature, Duration::WhileSourceOnBattlefield));
        // P0 controls 2 creatures (src + mine) → +2/+2 to mine.
        assert_eq!(s.computed_power(mine), Some(4));
        assert_eq!(s.computed_toughness(mine), Some(4));
        // Opponent's creature is unaffected (filter is controlled_by You).
        assert_eq!(s.computed_power(theirs), Some(2));
        // Board grows → recomputes.
        let _extra = put_creature(&mut s, 0, 1, 1);
        assert_eq!(s.computed_power(mine), Some(5));
    }

    #[test]
    fn filtered_pump_per_match_is_recursion_proof() {
        // STRESS: the buffed creatures THEMSELVES match count_filter, so a
        // layer-aware count would re-enter and overflow; matches_base does not.
        // "Creatures you control get +0/+1 for each creature you control."
        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, 0, 0);
        let a = put_creature(&mut s, 0, 2, 2);
        let _b = put_creature(&mut s, 0, 1, 1);
        let you = crate::targets::ObjectFilter::creature()
            .controlled_by(crate::targets::ControllerConstraint::You);
        s.add_continuous_effect(ContinuousEffect::filtered_pump_per_match(
            src, you.clone(), you, 0, 1, Duration::WhileSourceOnBattlefield));
        // P0 controls 3 creatures → +0/+3 on each of its creatures.
        assert_eq!(s.computed_power(a), Some(2));
        assert_eq!(s.computed_toughness(a), Some(5));
    }

    #[test]
    fn self_pt_cda_resolves_star_and_stacks_with_pumps_and_counters() {
        // "*/* where * = creatures you control" (Veteran Warleader class).
        fn my_creatures(s: &GameState, src: ObjectId) -> (i32, i32) {
            let who = s.objects.get(src).map(|o| o.controller).unwrap_or(0);
            let n = s.objects.iter()
                .filter(|o| o.zone.is_battlefield() && o.is_creature()
                    && o.controller == who)
                .count() as i32;
            (n, n)
        }
        let mut s = GameState::new(2, 0);
        let goyf = {
            let id = s.allocate_object_id();
            let mut chars = creature_chars(0, 0);
            chars.power = Some(PtValue::Star);
            chars.toughness = Some(PtValue::Star);
            let mut o = GameObject::new(id, 0, Zone::Battlefield, 0, chars);
            o.controller = 0;
            s.objects.insert(o);
            id
        };
        // Unresolved `*` before the CDA installs.
        assert_eq!(s.computed_power(goyf), None);
        s.add_continuous_effect(ContinuousEffect::self_pt_cda(
            goyf, my_creatures, Duration::WhileSourceOnBattlefield));
        // Only goyf → */* = 1/1.
        assert_eq!(s.computed_power(goyf), Some(1));
        assert_eq!(s.computed_toughness(goyf), Some(1));
        // Board grows → recomputes (2 creatures).
        let _other = put_creature(&mut s, 0, 2, 2);
        assert_eq!(s.computed_power(goyf), Some(2));
        // +1/+1 counter (7d) stacks on the CDA: 2/2 → 3/3.
        s.objects.get_mut(goyf).unwrap().add_counters(CounterKind::PlusOnePlusOne, 1);
        assert_eq!(s.computed_power(goyf), Some(3));
        // A controller anthem +1/+0 (7c) also stacks. src2 is a 3rd
        // creature, so CDA = 3, +counter = 4, +anthem(+1/+0) = 5/4.
        let src2 = put_creature(&mut s, 0, 0, 0);
        s.add_continuous_effect(ContinuousEffect::filtered_pump(
            src2,
            crate::targets::ObjectFilter::creature()
                .controlled_by(crate::targets::ControllerConstraint::You),
            1, 0, Duration::WhileSourceOnBattlefield));
        assert_eq!(s.computed_power(goyf), Some(5));
        assert_eq!(s.computed_toughness(goyf), Some(4));
    }

    #[test]
    fn self_pt_from_match_counts_base_and_is_recursion_proof() {
        // "*/* = number of creatures you control" — STRESS: goyf itself
        // matches the count_filter, so a layer-aware count would re-enter
        // 7a and overflow; matches_base does not.
        let mut s = GameState::new(2, 0);
        let goyf = {
            let id = s.allocate_object_id();
            let mut chars = creature_chars(0, 0);
            chars.power = Some(PtValue::Star);
            chars.toughness = Some(PtValue::Star);
            let mut o = GameObject::new(id, 0, Zone::Battlefield, 0, chars);
            o.controller = 0;
            s.objects.insert(o);
            id
        };
        let you = crate::targets::ObjectFilter::creature()
            .controlled_by(crate::targets::ControllerConstraint::You);
        s.add_continuous_effect(ContinuousEffect::self_pt_from_match(
            goyf, you, Duration::WhileSourceOnBattlefield));
        assert_eq!(s.computed_power(goyf), Some(1));
        assert_eq!(s.computed_toughness(goyf), Some(1));
        let _other = put_creature(&mut s, 0, 2, 2);
        assert_eq!(s.computed_power(goyf), Some(2));
    }

    /// A `*` that is a sum (A1.5gb): the number, each term added, a
    /// permanent two filters of one term match counted once and one that
    /// two terms match counted twice, counters on the source `each` times.
    #[test]
    fn self_pt_from_sum_adds_a_number_counts_and_counters() {
        use crate::targets::{ControllerConstraint, ObjectFilter};
        let mut s = GameState::new(2, 0);
        let star = |s: &mut GameState| {
            let id = s.allocate_object_id();
            let mut chars = creature_chars(0, 0);
            chars.power = Some(PtValue::StarPlus(1));
            chars.toughness = Some(PtValue::StarPlus(1));
            chars.types = TypeLine(TypeLine::ARTIFACT);
            let mut o = GameObject::new(id, 0, Zone::Battlefield, 0, chars);
            o.controller = 0;
            s.objects.insert(o);
            id
        };
        let yours = |types: u16| ObjectFilter::permanent().with_types(TypeLine(types))
            .controlled_by(ControllerConstraint::You);
        // One term over two filters: your creatures and/or your artifacts.
        let either = star(&mut s);
        s.add_continuous_effect(ContinuousEffect::self_pt_from_sum(either, 1,
            vec![StarTerm::Matching(vec![yours(TypeLine::CREATURE), yours(TypeLine::ARTIFACT)])],
            Duration::WhileSourceOnBattlefield));
        // Two terms: your creatures plus your artifacts.
        let both = star(&mut s);
        s.add_continuous_effect(ContinuousEffect::self_pt_from_sum(both, 1,
            vec![StarTerm::Matching(vec![yours(TypeLine::CREATURE)]), StarTerm::Matching(vec![yours(TypeLine::ARTIFACT)])],
            Duration::WhileSourceOnBattlefield));
        // The two stars are artifacts: 1 + 2.
        assert_eq!((s.computed_power(either), s.computed_toughness(either)), (Some(3), Some(3)));
        assert_eq!((s.computed_power(both), s.computed_toughness(both)), (Some(3), Some(3)));
        // A creature of yours, and one of your opponent's, which is not counted.
        let bear = put_creature(&mut s, 0, 2, 2);
        let _theirs = put_creature(&mut s, 1, 2, 2);
        assert_eq!(s.computed_power(either), Some(4));
        assert_eq!(s.computed_power(both), Some(4));
        // The creature becomes an artifact too: one permanent, in two counts.
        s.add_continuous_effect(ContinuousEffect::add_type(bear, bear, TypeLine(TypeLine::ARTIFACT), Duration::EndOfTurn));
        assert_eq!(s.computed_power(either), Some(4), "and/or counts it once");
        assert_eq!(s.computed_power(both), Some(5), "a sum of two counts has it twice");

        // Counters on the source, three for each; a +1/+1 counter is over the sum.
        let aged = star(&mut s);
        s.add_continuous_effect(ContinuousEffect::self_pt_from_sum(aged, 1,
            vec![StarTerm::CountersOnSource { kind: CounterKind::Charge, each: 3 }],
            Duration::WhileSourceOnBattlefield));
        assert_eq!(s.computed_power(aged), Some(1));
        s.objects.get_mut(aged).unwrap().add_counters(CounterKind::Charge, 2);
        assert_eq!((s.computed_power(aged), s.computed_toughness(aged)), (Some(7), Some(7)));
        s.objects.get_mut(aged).unwrap().add_counters(CounterKind::PlusOnePlusOne, 1);
        assert_eq!(s.computed_power(aged), Some(8));
        // Counters on another permanent are not its own.
        s.objects.get_mut(bear).unwrap().add_counters(CounterKind::Charge, 5);
        assert_eq!(s.computed_power(aged), Some(8));

        // No terms: the number alone. A second effect of the same source,
        // in force during its controller's turn only, is over the first.
        let mob = star(&mut s);
        s.add_continuous_effect(ContinuousEffect::self_pt_from_sum(mob, 2, vec![], Duration::WhileSourceOnBattlefield));
        s.add_continuous_effect(ContinuousEffect::self_pt_from_sum(mob, 2,
            vec![StarTerm::Matching(vec![ObjectFilter::creature().controlled_by(ControllerConstraint::Opponent)])],
            Duration::WhileControllerTurn));
        s.turn.active_player = 0;
        assert_eq!(s.computed_power(mob), Some(3), "its controller's turn");
        s.turn.active_player = 1;
        assert_eq!(s.computed_power(mob), Some(2), "another turn");
    }

    /// A card with a printed `*` in `zone`, owned by `owner`, its statics
    /// `parts`, one ability each.
    fn star_card(s: &mut GameState, owner: PlayerId, zone: Zone,
                 parts: Vec<ContinuousEffect>) -> ObjectId {
        let id = s.allocate_object_id();
        let mut chars = creature_chars(0, 0);
        chars.power = Some(PtValue::Star);
        chars.toughness = Some(PtValue::Star);
        for part in parts {
            push_static_ability(&mut chars, StaticAbilityDef::new(vec![part]));
        }
        let mut o = GameObject::new(id, owner, zone, 0, chars);
        o.controller = owner;
        s.objects.insert(o);
        id
    }

    fn pt(s: &GameState, id: ObjectId) -> (Option<i32>, Option<i32>) {
        (s.computed_power(id), s.computed_toughness(id))
    }

    /// CR 604.3 (A1.5ef): a printed `*` is defined in every zone, from the
    /// card's definition, for its owner; on the battlefield the installed
    /// static defines it, once.
    #[test]
    fn a_printed_star_is_defined_in_every_zone() {
        use crate::objects::NULL_OBJECT_ID;
        use crate::targets::{ControllerConstraint, ObjectFilter};
        let mut s = GameState::new(2, 0);
        let yours = || ContinuousEffect::self_pt_from_match(NULL_OBJECT_ID,
            ObjectFilter::creature().controlled_by(ControllerConstraint::You),
            Duration::WhileSourceOnBattlefield);
        let bear = put_creature(&mut s, 0, 2, 2);
        put_creature(&mut s, 0, 2, 2);
        put_creature(&mut s, 1, 2, 2);
        let zones = [Zone::Hand(0), Zone::Library(0), Zone::Graveyard(0), Zone::Exile, Zone::Stack];
        let cards: Vec<ObjectId> = zones.iter()
            .map(|&z| star_card(&mut s, 0, z, vec![yours()])).collect();
        for (&card, zone) in cards.iter().zip(zones) {
            assert_eq!(pt(&s, card), (Some(2), Some(2)), "{zone:?}");
        }
        // "You" is the card's owner there (CR 109.5).
        let theirs = star_card(&mut s, 1, Zone::Hand(1), vec![yours()]);
        assert_eq!(pt(&s, theirs), (Some(1), Some(1)));
        // It follows the board.
        s.objects.remove(bear);
        for (&card, zone) in cards.iter().zip(zones) {
            assert_eq!(pt(&s, card), (Some(1), Some(1)), "{zone:?} after a creature left");
        }
        assert!(s.continuous_effects.is_empty(), "nothing is installed for a card off the battlefield");

        // On the battlefield the installed static is the one that applies:
        // none until the engine installs it, then the count, itself included.
        let entered = star_card(&mut s, 0, Zone::Battlefield, vec![yours()]);
        assert_eq!(pt(&s, entered), (None, None));
        s.install_printed_statics(entered);
        assert_eq!(pt(&s, entered), (Some(2), Some(2)));
        assert_eq!(pt(&s, cards[0]), (Some(2), Some(2)), "the card in hand counts it too");

        // A +1/+1 counter cannot be on a card in hand, but a Layer 7b effect
        // aimed at one is over its `*`, as on the battlefield.
        s.add_continuous_effect(ContinuousEffect::set_pt(0, cards[0], 7, 7, Duration::EndOfTurn));
        assert_eq!(pt(&s, cards[0]), (Some(7), Some(7)));
    }

    /// Only a part that holds while the card shows its present face, or
    /// while it is on the battlefield, is the card's `*` elsewhere. One
    /// bound to its controller's turn states a condition (CR 604.3a), and
    /// one for the other face is not this face's. A card printed with
    /// numbers is not asked at all.
    #[test]
    fn a_star_off_the_battlefield_takes_only_its_unconditional_parts() {
        use crate::objects::NULL_OBJECT_ID;
        let mut s = GameState::new(2, 0);
        let sum = |n, d| ContinuousEffect::self_pt_from_sum(NULL_OBJECT_ID, n, vec![], d);
        let front = star_card(&mut s, 0, Zone::Hand(0), vec![sum(3, Duration::WhileSourceShowsFace(0))]);
        assert_eq!(pt(&s, front), (Some(3), Some(3)));
        let back = star_card(&mut s, 0, Zone::Hand(0), vec![sum(3, Duration::WhileSourceShowsFace(1))]);
        assert_eq!(pt(&s, back), (None, None));
        // Angry Mob's shape: a number at all times, more on its controller's turn.
        let mob = star_card(&mut s, 0, Zone::Graveyard(0), vec![
            sum(2, Duration::WhileSourceOnBattlefield), sum(9, Duration::WhileControllerTurn)]);
        s.turn.active_player = 0;
        assert_eq!(pt(&s, mob), (Some(2), Some(2)));
        let turn_only = star_card(&mut s, 0, Zone::Graveyard(0), vec![sum(9, Duration::WhileControllerTurn)]);
        assert_eq!(pt(&s, turn_only), (None, None));
        // A card printed 2/2 whose other face has the `*`.
        let numbered = star_card(&mut s, 0, Zone::Hand(0), vec![sum(5, Duration::WhileSourceOnBattlefield)]);
        {
            let o = s.objects.get_mut(numbered).unwrap();
            o.characteristics.power = Some(PtValue::Fixed(2));
            o.characteristics.toughness = Some(PtValue::Fixed(2));
        }
        assert_eq!(pt(&s, numbered), (Some(2), Some(2)));
    }

    #[test]
    fn self_pt_from_match_asym_counts_one_axis_fixes_other() {
        // "0/* = number of creatures you control" (Traproot-class, asymmetric):
        // toughness = the count, power fixed 0.
        let mut s = GameState::new(2, 0);
        let wall = {
            let id = s.allocate_object_id();
            let mut chars = creature_chars(0, 0);
            chars.power = Some(PtValue::Fixed(0));
            chars.toughness = Some(PtValue::Star);
            let mut o = GameObject::new(id, 0, Zone::Battlefield, 0, chars);
            o.controller = 0;
            s.objects.insert(o);
            id
        };
        let you = crate::targets::ObjectFilter::creature()
            .controlled_by(crate::targets::ControllerConstraint::You);
        s.add_continuous_effect(ContinuousEffect::self_pt_from_match_asym(
            wall, you, /*count_is_power=*/ false, /*other_fixed=*/ 0,
            Duration::WhileSourceOnBattlefield));
        // 1 creature (wall) → 0/1; power stays fixed 0.
        assert_eq!(s.computed_power(wall), Some(0));
        assert_eq!(s.computed_toughness(wall), Some(1));
        let _other = put_creature(&mut s, 0, 2, 2);
        assert_eq!(s.computed_power(wall), Some(0));
        assert_eq!(s.computed_toughness(wall), Some(2));
    }

    #[test]
    fn self_pt_cda_is_overridden_by_layer_7b_set() {
        let mut s = GameState::new(2, 0);
        let goyf = {
            let id = s.allocate_object_id();
            let mut chars = creature_chars(0, 0);
            chars.power = Some(PtValue::Star);
            chars.toughness = Some(PtValue::Star);
            let mut o = GameObject::new(id, 0, Zone::Battlefield, 0, chars);
            o.controller = 0;
            s.objects.insert(o);
            id
        };
        s.add_continuous_effect(ContinuousEffect::self_pt_cda(
            goyf, |_, _| (5, 5), Duration::WhileSourceOnBattlefield));
        assert_eq!(s.computed_power(goyf), Some(5));
        // Humility "becomes 1/1" (7b) overrides the 7a CDA.
        let humility = put_creature(&mut s, 0, 0, 0);
        s.add_continuous_effect(ContinuousEffect::set_pt(
            humility, goyf, 1, 1, Duration::WhileSourceOnBattlefield));
        assert_eq!(s.computed_power(goyf), Some(1));
        assert_eq!(s.computed_toughness(goyf), Some(1));
    }

    /// A restriction aimed at one creature is live only while its
    /// duration is, like the attached and filtered forms beside it. The
    /// four single-target arms answered from the target alone (roadmap
    /// A1.5hg).
    #[test]
    fn a_restriction_on_one_creature_dims_with_its_duration() {
        type Make = fn(ObjectId, ObjectId, Duration) -> ContinuousEffect;
        type Ask = fn(&GameState, ObjectId) -> bool;
        let cases: [(&str, Make, Ask); 4] = [
            ("can't attack", ContinuousEffect::cant_attack, GameState::cant_attack),
            ("must attack", ContinuousEffect::must_attack, GameState::must_attack),
            ("can't be blocked", ContinuousEffect::cant_be_blocked, GameState::cant_be_blocked),
            ("can't block", ContinuousEffect::cant_block, GameState::cant_block),
        ];
        for (what, make, ask) in cases {
            let mut s = GameState::new(2, 0);
            let src = put_creature(&mut s, 0, 0, 0);
            let aimed_at = put_creature(&mut s, 1, 2, 2);
            s.add_continuous_effect(make(src, aimed_at, Duration::WhileControllerTurn));
            assert!(ask(&s, aimed_at), "{what}: live on its controller's turn");
            s.turn.active_player = 1;
            assert!(!ask(&s, aimed_at), "{what}: dims on the other player's turn");
            s.turn.active_player = 0;
            assert!(ask(&s, aimed_at), "{what}: and is back on the next");
            // The ordinary durations are untouched.
            let mut s = GameState::new(2, 0);
            let src = put_creature(&mut s, 0, 0, 0);
            let aimed_at = put_creature(&mut s, 1, 2, 2);
            s.add_continuous_effect(make(src, aimed_at, Duration::EndOfTurn));
            s.turn.active_player = 1;
            assert!(ask(&s, aimed_at), "{what}: until end of turn holds on either turn");
        }
    }

    #[test]
    fn while_controller_turn_dims_off_turn() {
        let mut s = GameState::new(2, 0);
        let src = put_creature(&mut s, 0, 0, 0);
        let mine = put_creature(&mut s, 0, 2, 2);
        // "During your turn, creatures you control get +1/+0" (street_riot).
        let you = crate::targets::ObjectFilter::creature()
            .controlled_by(crate::targets::ControllerConstraint::You);
        s.add_continuous_effect(ContinuousEffect::filtered_pump(
            src, you, 1, 0, Duration::WhileControllerTurn));
        // P0's turn (active_player = 0): live.
        assert_eq!(s.computed_power(mine), Some(3));
        // Opponent's turn: dims (not removed).
        s.turn.active_player = 1;
        assert_eq!(s.computed_power(mine), Some(2));
        // Back to P0's turn: relights.
        s.turn.active_player = 0;
        assert_eq!(s.computed_power(mine), Some(3));
    }


    #[test]
    fn while_source_shows_face_dims_with_the_face() {
        let mut s = GameState::new(2, 0);
        let dfc = put_creature(&mut s, 0, 2, 2);
        let c = put_creature(&mut s, 0, 2, 2);
        // Back-face anthem: live only while the source shows face 1.
        s.add_continuous_effect(ContinuousEffect {
            source: dfc,
            layer: Layer::L7cPTModifying,
            timestamp: 0,
            duration: Duration::WhileSourceShowsFace(1),
            made_by: None, printed: None,
            kind: ContinuousEffectKind::AnthemForController {
                controller: 0, power: 1, toughness: 1 },
        });
        // Front face: dim.
        assert_eq!(s.computed_power(c), Some(2));
        // Transformed to the back face: live.
        s.objects.get_mut(dfc).unwrap().visible_face = 1;
        assert_eq!(s.computed_power(c), Some(3));
        // Back to front: dims again (not removed).
        s.objects.get_mut(dfc).unwrap().visible_face = 0;
        assert_eq!(s.computed_power(c), Some(2));
    }

    #[test]
    fn targeted_supertype_add_is_additive() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        s.add_continuous_effect(ContinuousEffect::add_supertypes(
            0, c,
            crate::types::SupertypeSet::new()
                .with(crate::types::SupertypeSet::LEGENDARY),
            Duration::Permanent,
        ));
        let chars = s.compute_characteristics(c).unwrap();
        assert!(chars.supertypes.0 & crate::types::SupertypeSet::LEGENDARY != 0);
        assert!(chars.types.is_creature());
    }

    #[test]
    fn every_creature_type_flag_satisfies_subtype_filters() {
        let mut s = GameState::new(2, 0);
        let stalactite = put_creature(&mut s, 0, 0, 0);
        let bearer = put_creature(&mut s, 0, 2, 2);
        s.add_continuous_effect(ContinuousEffect::attached_every_creature_type(
            stalactite, Duration::WhileSourceOnBattlefield,
        ));
        s.objects.get_mut(stalactite).unwrap().attached_to = Some(bearer);
        assert!(s.compute_characteristics(bearer).unwrap().every_creature_type);
        // Any positive subtype filter matches; exclusions reject.
        let obj = s.objects.get(bearer).unwrap();
        let goblin = crate::targets::ObjectFilter::new().with_subtype_sym(42);
        assert!(goblin.matches(obj, &s, 0));
        let non_goblin = crate::targets::ObjectFilter::new().without_subtype_sym(42);
        assert!(!non_goblin.matches(obj, &s, 0));
    }

    #[test]
    fn changeling_keyword_is_a_cda() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        s.objects.get_mut(c).unwrap().characteristics.keywords
            .push(crate::effects::KeywordAbility::Changeling);
        assert!(s.compute_characteristics(c).unwrap().every_creature_type);
        let obj = s.objects.get(c).unwrap();
        let any_tribe = crate::targets::ObjectFilter::new().with_subtype_sym(13);
        assert!(any_tribe.matches(obj, &s, 0));
    }

    /// The subtypes and colors `id` has now, by name.
    fn types_and_colors(s: &GameState, i: &crate::types::StringInterner, id: ObjectId)
        -> (Vec<String>, crate::types::ColorSet, bool)
    {
        let now = s.compute_characteristics(id).expect("the object is in the arena");
        let mut names: Vec<String> = now.subtypes.iter()
            .map(|t| i.resolve(t).unwrap_or("?").to_string()).collect();
        names.sort_unstable();
        (names, now.colors, now.every_creature_type)
    }

    /// A1.5ir: "becomes a Frog" sets the creature types. The ones it had are
    /// replaced and its other subtypes stay (CR 205.1a), where "is a Frog in
    /// addition to its other types" keeps them all (CR 205.1b). Among
    /// effects of the layer the later one has the last word.
    #[test]
    fn setting_creature_types_replaces_them_and_keeps_the_other_subtypes() {
        use crate::types::{StringInterner, SubtypeSet};
        let mut i = StringInterner::new();
        let board = |i: &mut StringInterner| {
            let mut s = GameState::new(2, 0);
            let c = put_creature(&mut s, 0, 2, 2);
            s.objects.get_mut(c).unwrap().characteristics.subtypes =
                SubtypeSet::from_names(i, ["Human", "Wizard", "Vehicle"]);
            (s, c)
        };
        let frog = SubtypeSet::from_names(&mut i, ["Frog"]);
        let elf = SubtypeSet::from_names(&mut i, ["Elf"]);

        let (mut s, c) = board(&mut i);
        s.add_continuous_effect(ContinuousEffect::set_creature_types(0, c, frog.clone(), Duration::EndOfTurn));
        assert_eq!(types_and_colors(&s, &i, c).0, ["Frog", "Vehicle"]);
        // Printed characteristics are not written.
        assert_eq!(s.objects.get(c).unwrap().characteristics.subtypes.len(), 3);

        let (mut s, c) = board(&mut i);
        s.add_continuous_effect(ContinuousEffect::add_subtypes(0, c, frog.clone(), Duration::EndOfTurn));
        assert_eq!(types_and_colors(&s, &i, c).0, ["Frog", "Human", "Vehicle", "Wizard"], "the additive sibling");

        // Added, then set: the addition is replaced. Set, then added: kept.
        let (mut s, c) = board(&mut i);
        s.add_continuous_effect(ContinuousEffect::add_subtypes(0, c, elf.clone(), Duration::EndOfTurn));
        s.add_continuous_effect(ContinuousEffect::set_creature_types(0, c, frog.clone(), Duration::EndOfTurn));
        assert_eq!(types_and_colors(&s, &i, c).0, ["Frog", "Vehicle"]);
        let (mut s, c) = board(&mut i);
        s.add_continuous_effect(ContinuousEffect::set_creature_types(0, c, frog.clone(), Duration::EndOfTurn));
        s.add_continuous_effect(ContinuousEffect::add_subtypes(0, c, elf.clone(), Duration::EndOfTurn));
        assert_eq!(types_and_colors(&s, &i, c).0, ["Elf", "Frog", "Vehicle"]);

        // A changeling that becomes a Frog is a Frog and no other type.
        let (mut s, c) = board(&mut i);
        s.objects.get_mut(c).unwrap().characteristics.keywords
            .push(crate::effects::KeywordAbility::Changeling);
        assert!(types_and_colors(&s, &i, c).2);
        s.add_continuous_effect(ContinuousEffect::set_creature_types(0, c, frog.clone(), Duration::EndOfTurn));
        let (names, _, every) = types_and_colors(&s, &i, c);
        assert_eq!((names, every), (vec!["Frog".to_string(), "Vehicle".to_string()], false));

        // The effect ends with its duration.
        s.expire_end_of_turn_effects();
        assert!(types_and_colors(&s, &i, c).2);
    }

    /// A1.5ir: "enchanted creature becomes a black Skeleton" sets what the
    /// creature the Aura is on is, and follows the Aura. The additive
    /// siblings, for "in addition", add.
    #[test]
    fn an_aura_sets_the_creature_types_and_colors_of_what_it_is_on() {
        use crate::types::{ColorSet, StringInterner, SubtypeSet};
        let mut i = StringInterner::new();
        let skeleton = SubtypeSet::from_names(&mut i, ["Skeleton"]);
        let board = |i: &mut StringInterner| {
            let mut s = GameState::new(2, 0);
            let aura = put_creature(&mut s, 0, 0, 0);
            let (bear, other) = (put_creature(&mut s, 0, 2, 2), put_creature(&mut s, 0, 2, 2));
            for c in [bear, other] {
                let chars = &mut s.objects.get_mut(c).unwrap().characteristics;
                chars.subtypes = SubtypeSet::from_names(i, ["Bear"]);
                chars.colors = ColorSet::green();
            }
            s.objects.get_mut(aura).unwrap().attached_to = Some(bear);
            (s, aura, bear, other)
        };

        let (mut s, aura, bear, other) = board(&mut i);
        s.add_continuous_effect(ContinuousEffect::attached_set_creature_types(
            aura, skeleton.clone(), Duration::WhileSourceOnBattlefield));
        s.add_continuous_effect(ContinuousEffect::attached_set_colors(
            aura, ColorSet::black(), Duration::WhileSourceOnBattlefield));
        assert_eq!(types_and_colors(&s, &i, bear), (vec!["Skeleton".to_string()], ColorSet::black(), false));
        assert_eq!(types_and_colors(&s, &i, other), (vec!["Bear".to_string()], ColorSet::green(), false));
        s.objects.get_mut(aura).unwrap().attached_to = Some(other);
        assert_eq!(types_and_colors(&s, &i, bear).0, ["Bear"], "it follows the Aura");
        assert_eq!(types_and_colors(&s, &i, other), (vec!["Skeleton".to_string()], ColorSet::black(), false));

        let (mut s, aura, bear, _) = board(&mut i);
        s.add_continuous_effect(ContinuousEffect::attached_subtypes(
            aura, skeleton.clone(), Duration::WhileSourceOnBattlefield));
        s.add_continuous_effect(ContinuousEffect::attached_colors(
            aura, ColorSet::black(), Duration::WhileSourceOnBattlefield));
        assert_eq!(types_and_colors(&s, &i, bear),
            (vec!["Bear".to_string(), "Skeleton".to_string()], ColorSet(ColorSet::BLACK | ColorSet::GREEN), false),
            "the additive siblings");
    }

    /// A1.5iu: "is a Frog creature (it loses all other card types)" sets
    /// the card types: the supertypes stay and the subtypes of a card type
    /// that goes go with it (CR 205.1a). "Is an Island" sets the land types
    /// and nothing else (CR 305.7). The additive sibling keeps everything.
    #[test]
    fn setting_card_types_and_land_types_replaces_them() {
        use crate::types::{StringInterner, SubtypeSet, SupertypeSet, TypeLine};
        let mut i = StringInterner::new();
        // A legendary artifact land creature, and an Aura on it.
        let board = |i: &mut StringInterner| {
            let mut s = GameState::new(2, 0);
            let aura = put_creature(&mut s, 0, 0, 0);
            let (c, other) = (put_creature(&mut s, 0, 2, 2), put_creature(&mut s, 0, 2, 2));
            for c in [c, other] {
                let chars = &mut s.objects.get_mut(c).unwrap().characteristics;
                chars.types = TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE | TypeLine::LAND);
                chars.supertypes = SupertypeSet(SupertypeSet::LEGENDARY);
                chars.subtypes = SubtypeSet::from_names(i, ["Golem", "Equipment", "Forest", "Desert"]);
            }
            s.objects.get_mut(aura).unwrap().attached_to = Some(c);
            (s, aura, c, other)
        };
        let now = |s: &GameState, i: &StringInterner, c| {
            let chars = s.compute_characteristics(c).expect("the object is in the arena");
            (chars.types.0, chars.supertypes.0, types_and_colors(s, i, c).0)
        };
        let all = TypeLine::ARTIFACT | TypeLine::CREATURE | TypeLine::LAND;
        let printed = (all, SupertypeSet::LEGENDARY,
            ["Desert", "Equipment", "Forest", "Golem"].map(String::from).to_vec());
        let names = |n: &[&str]| n.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let island = SubtypeSet::from_names(&mut i, ["Island"]);

        // Card types, on a target and through an Aura.
        let (mut s, aura, c, other) = board(&mut i);
        assert_eq!(now(&s, &i, c), printed);
        s.add_continuous_effect(ContinuousEffect::set_card_types(
            0, c, TypeLine(TypeLine::CREATURE), Duration::EndOfTurn));
        assert_eq!(now(&s, &i, c), (TypeLine::CREATURE, SupertypeSet::LEGENDARY, names(&["Golem"])));
        assert_eq!(now(&s, &i, other), printed);
        s.add_continuous_effect(ContinuousEffect::attached_set_card_types(
            aura, TypeLine(TypeLine::ARTIFACT | TypeLine::CREATURE), Duration::WhileSourceOnBattlefield));
        s.objects.get_mut(aura).unwrap().attached_to = Some(other);
        assert_eq!(now(&s, &i, other), (TypeLine::ARTIFACT | TypeLine::CREATURE,
            SupertypeSet::LEGENDARY, names(&["Equipment", "Golem"])), "it follows the Aura");
        s.expire_end_of_turn_effects();
        assert_eq!(now(&s, &i, c), printed, "the effect ends with its duration");

        // A changeling that stops being a creature is no creature type; an
        // instant that is made a creature is still an instant.
        let (mut s, _, c, _) = board(&mut i);
        s.objects.get_mut(c).unwrap().characteristics.keywords
            .push(crate::effects::KeywordAbility::Changeling);
        assert!(types_and_colors(&s, &i, c).2);
        s.add_continuous_effect(ContinuousEffect::set_card_types(
            0, c, TypeLine(TypeLine::LAND), Duration::EndOfTurn));
        assert_eq!(now(&s, &i, c), (TypeLine::LAND, SupertypeSet::LEGENDARY, names(&["Desert", "Forest"])));
        assert!(!types_and_colors(&s, &i, c).2);
        let (mut s, _, c, _) = board(&mut i);
        s.objects.get_mut(c).unwrap().characteristics.types = TypeLine(TypeLine::INSTANT);
        s.add_continuous_effect(ContinuousEffect::set_card_types(
            0, c, TypeLine(TypeLine::CREATURE), Duration::EndOfTurn));
        assert_eq!(now(&s, &i, c).0, TypeLine::INSTANT | TypeLine::CREATURE);

        // The additive sibling adds and removes nothing.
        let (mut s, _, c, _) = board(&mut i);
        s.objects.get_mut(c).unwrap().characteristics.types = TypeLine(TypeLine::LAND);
        s.add_continuous_effect(ContinuousEffect::add_type(
            0, c, TypeLine(TypeLine::CREATURE), Duration::EndOfTurn));
        assert_eq!(now(&s, &i, c), (TypeLine::LAND | TypeLine::CREATURE, SupertypeSet::LEGENDARY, printed.2.clone()));

        // Land types, on a target and through an Aura.
        let (mut s, aura, c, other) = board(&mut i);
        s.add_continuous_effect(ContinuousEffect::set_land_types(0, other, island.clone(), Duration::EndOfTurn));
        s.add_continuous_effect(ContinuousEffect::attached_set_land_types(
            aura, island.clone(), Duration::WhileSourceOnBattlefield));
        for id in [c, other] {
            assert_eq!(now(&s, &i, id), (all, SupertypeSet::LEGENDARY, names(&["Equipment", "Golem", "Island"])));
        }
        s.add_continuous_effect(ContinuousEffect::add_subtypes(
            0, c, SubtypeSet::from_names(&mut i, ["Swamp"]), Duration::EndOfTurn));
        assert_eq!(now(&s, &i, c).2, ["Equipment", "Golem", "Island", "Swamp"], "added after it was set");
        // Printed characteristics are not written.
        assert_eq!(s.objects.get(c).unwrap().characteristics.subtypes.len(), 4);
    }

    #[test]
    fn until_next_turn_and_upkeep_durations_expire_on_their_hooks() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        s.add_continuous_effect(ContinuousEffect::grant_keyword(
            0, c, KeywordAbility::Flying, Duration::UntilYourNextTurn(1),
        ));
        s.add_continuous_effect(ContinuousEffect::grant_keyword(
            0, c, KeywordAbility::Haste, Duration::UntilNextUpkeepOf(0),
        ));
        assert!(s.has_keyword(c, &KeywordAbility::Flying));
        assert!(s.has_keyword(c, &KeywordAbility::Haste));
        // Player 0's turn/upkeep: only the upkeep-bound effect ends.
        s.expire_until_next_turn_effects(0);
        s.expire_until_next_upkeep_effects(0);
        assert!( s.has_keyword(c, &KeywordAbility::Flying));
        assert!(!s.has_keyword(c, &KeywordAbility::Haste));
        // Player 1's turn begins: the until-your-next-turn effect ends.
        s.expire_until_next_turn_effects(1);
        assert!(!s.has_keyword(c, &KeywordAbility::Flying));
    }

    #[test]
    fn keyword_removal_strips_base_and_races_grants_by_timestamp() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        s.objects.get_mut(c).unwrap().characteristics.keywords
            .push(KeywordAbility::Flying);
        assert!(s.has_keyword(c, &KeywordAbility::Flying));
        // Removal strips the printed keyword.
        s.add_continuous_effect(ContinuousEffect::remove_keyword(
            0, c, KeywordAbility::Flying, Duration::EndOfTurn,
        ));
        assert!(!s.has_keyword(c, &KeywordAbility::Flying));
        // A LATER grant out-timestamps the removal (CR 613.7).
        s.add_continuous_effect(ContinuousEffect::grant_keyword(
            0, c, KeywordAbility::Flying, Duration::EndOfTurn,
        ));
        assert!(s.has_keyword(c, &KeywordAbility::Flying));
    }

    #[test]
    fn attached_loses_keyword_follows_attachment() {
        let mut s = GameState::new(2, 0);
        let hood = put_creature(&mut s, 0, 0, 0); // stands in for the Equipment
        let bearer = put_creature(&mut s, 0, 2, 2);
        s.objects.get_mut(bearer).unwrap().characteristics.keywords
            .push(KeywordAbility::Flying);
        s.add_continuous_effect(ContinuousEffect::attached_loses_keyword(
            hood, KeywordAbility::Flying, Duration::WhileSourceOnBattlefield,
        ));
        // Unattached: inert.
        assert!(s.has_keyword(bearer, &KeywordAbility::Flying));
        // Attached: keyword stripped.
        s.objects.get_mut(hood).unwrap().attached_to = Some(bearer);
        assert!(!s.has_keyword(bearer, &KeywordAbility::Flying));
    }

    #[test]
    fn attached_subtype_and_color_grants_follow_attachment() {
        let mut s = GameState::new(2, 0);
        let armaments = put_creature(&mut s, 0, 0, 0); // stands in for the Equipment
        let bearer = put_creature(&mut s, 0, 2, 2);
        let angel = {
            // Intern via a throwaway interner-free path: build the set
            // directly from a raw symbol id.
            let mut set = crate::types::SubtypeSet::new();
            set.0.insert(7);
            set
        };
        s.add_continuous_effect(ContinuousEffect::attached_subtypes(
            armaments, angel.clone(), Duration::WhileSourceOnBattlefield,
        ));
        s.add_continuous_effect(ContinuousEffect::attached_colors(
            armaments, crate::types::ColorSet::white(),
            Duration::WhileSourceOnBattlefield,
        ));
        // Unattached: inert.
        let chars = s.compute_characteristics(bearer).unwrap();
        assert!(!chars.subtypes.contains(7));
        // Attached: bearer is an Angel and white, additively.
        s.objects.get_mut(armaments).unwrap().attached_to = Some(bearer);
        let chars = s.compute_characteristics(bearer).unwrap();
        assert!(chars.subtypes.contains(7));
        assert!(chars.colors.0 & crate::types::ColorSet::white().0 != 0);
        // Layer-aware ObjectFilter sees the granted subtype.
        let f = crate::targets::ObjectFilter::new().with_subtype_sym(7);
        let obj = s.objects.get(bearer).unwrap();
        assert!(f.matches(obj, &s, 0));
    }

    #[test]
    fn attached_pt_dynamic_recomputes_from_board_state() {
        // "+1/+1 for each creature its controller controls" stand-in.
        fn per_controlled_creature(s: &GameState, source: ObjectId) -> (i32, i32) {
            let Some(src) = s.objects.get(source) else { return (0, 0); };
            let n = s.objects.iter()
                .filter(|o| o.zone.is_battlefield()
                    && o.is_creature()
                    && o.controller == src.controller)
                .count() as i32;
            (n, n)
        }
        let mut s = GameState::new(2, 0);
        let equipment = put_creature(&mut s, 0, 1, 1); // stands in for the Equipment
        let bearer = put_creature(&mut s, 0, 2, 2);
        s.add_continuous_effect(ContinuousEffect::attached_pt_dynamic(
            equipment, per_controlled_creature,
            Duration::WhileSourceOnBattlefield,
        ));
        // Unattached: inert.
        assert_eq!(s.computed_power(bearer), Some(2));
        // Attached: 2 creatures on board → +2/+2.
        s.objects.get_mut(equipment).unwrap().attached_to = Some(bearer);
        assert_eq!(s.computed_power(bearer), Some(4));
        assert_eq!(s.computed_toughness(bearer), Some(4));
        // Board changes re-evaluate: add a third creature → +3/+3.
        let _third = put_creature(&mut s, 0, 1, 1);
        assert_eq!(s.computed_power(bearer), Some(5));
    }

    #[test]
    fn grant_keyword_target_folds_into_effective_keywords() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        s.add_continuous_effect(ContinuousEffect::grant_keyword(
            /*source=*/ 0, c, KeywordAbility::Flying, Duration::EndOfTurn,
        ));
        assert!(s.has_keyword(c, &KeywordAbility::Flying));
        assert_eq!(s.effective_keywords(c), vec![KeywordAbility::Flying]);
    }

    #[test]
    fn grant_keyword_is_idempotent_with_base_keyword() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        // Base creature already has Trample.
        s.objects.get_mut(c).unwrap().characteristics.keywords
            .push(KeywordAbility::Trample);
        s.add_continuous_effect(ContinuousEffect::grant_keyword(
            0, c, KeywordAbility::Trample, Duration::EndOfTurn,
        ));
        let kws = s.effective_keywords(c);
        // Trample appears once, not twice.
        assert_eq!(kws.iter().filter(|k| **k == KeywordAbility::Trample).count(), 1);
    }

    #[test]
    fn has_keyword_reads_base_characteristics() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        s.objects.get_mut(c).unwrap().characteristics.keywords
            .push(KeywordAbility::Vigilance);
        assert!(s.has_keyword(c, &KeywordAbility::Vigilance));
        assert!(!s.has_keyword(c, &KeywordAbility::Flying));
    }

    #[test]
    fn effective_max_hand_size_folds_continuous_effects() {
        let mut s = GameState::new(2, 0);
        // No effects ⇒ format base (7) for everyone.
        assert_eq!(s.effective_max_hand_size(0), 7);
        assert_eq!(s.effective_max_hand_size(1), 7);

        // "You have no maximum hand size" on a source player 0 controls.
        let tower = put_creature(&mut s, 0, 0, 0);
        s.add_continuous_effect(ContinuousEffect::max_hand_size(
            tower, MaxHandSizeMod::NoMaximum, Duration::WhileSourceOnBattlefield));
        assert_eq!(s.effective_max_hand_size(0), usize::MAX,
            "no maximum for the source's controller");
        assert_eq!(s.effective_max_hand_size(1), 7, "opponent unaffected");

        // SetTo overrides the base; a Delta stacks on top.
        let mut s2 = GameState::new(2, 0);
        let a = put_creature(&mut s2, 1, 0, 0);
        s2.add_continuous_effect(ContinuousEffect::max_hand_size(
            a, MaxHandSizeMod::SetTo(8), Duration::WhileSourceOnBattlefield));
        assert_eq!(s2.effective_max_hand_size(1), 8);
        let b = put_creature(&mut s2, 1, 0, 0);
        s2.add_continuous_effect(ContinuousEffect::max_hand_size(
            b, MaxHandSizeMod::Delta(2), Duration::WhileSourceOnBattlefield));
        assert_eq!(s2.effective_max_hand_size(1), 10, "SetTo(8) + Delta(2)");
        assert_eq!(s2.effective_max_hand_size(0), 7, "other player still base");
    }

    #[test]
    fn can_cast_as_though_flash_respects_filter_and_controller() {
        let mut s = GameState::new(2, 0);
        // A sorcery in player 0's hand.
        let sorc_id = s.allocate_object_id();
        let mut chars = Characteristics::default();
        chars.types = crate::types::TypeLine::SORCERY.into();
        s.objects.insert(GameObject::new(sorc_id, 0, Zone::Hand(0), 0, chars));

        // No permission yet.
        {
            let sorc = s.objects.get(sorc_id).unwrap();
            assert!(!s.can_cast_as_though_flash(sorc, 0));
        }
        // Vedalken Orrery: ALL spells, for its controller (player 0).
        let orrery = put_creature(&mut s, 0, 0, 0);
        s.add_continuous_effect(ContinuousEffect::cast_as_though_flash(
            orrery, crate::targets::ObjectFilter::default(),
            Duration::WhileSourceOnBattlefield));
        {
            let sorc = s.objects.get(sorc_id).unwrap();
            assert!(s.can_cast_as_though_flash(sorc, 0), "controller gets flash timing");
            assert!(!s.can_cast_as_though_flash(sorc, 1), "opponent does not");
        }

        // A creature-only permission does NOT cover a sorcery.
        let mut s2 = GameState::new(2, 0);
        let cs = s2.allocate_object_id();
        let mut sc = Characteristics::default();
        sc.types = crate::types::TypeLine::SORCERY.into();
        s2.objects.insert(GameObject::new(cs, 0, Zone::Hand(0), 0, sc));
        let src = put_creature(&mut s2, 0, 0, 0);
        s2.add_continuous_effect(ContinuousEffect::cast_as_though_flash(
            src, crate::targets::ObjectFilter::creature(),
            Duration::WhileSourceOnBattlefield));
        let sorc = s2.objects.get(cs).unwrap();
        assert!(!s2.can_cast_as_though_flash(sorc, 0),
            "creature-only flash permission doesn't cover a sorcery");
    }

    #[test]
    fn spell_cast_limit_blocks_after_the_cap() {
        use crate::targets::{ObjectFilter, ControllerConstraint};
        let mut s = GameState::new(2, 0);
        s.turn_event_log_start = 0;
        // A sorcery player 0 wants to cast.
        let sorc_id = s.allocate_object_id();
        let mut sc = Characteristics::default();
        sc.types = crate::types::TypeLine::SORCERY.into();
        s.objects.insert(GameObject::new(sorc_id, 0, Zone::Hand(0), 0, sc));
        // Rule of Law: each player can't cast more than 1 spell per turn.
        let src = put_creature(&mut s, 0, 0, 0);
        s.add_continuous_effect(ContinuousEffect::spell_cast_limit(
            src, ObjectFilter::default(), ControllerConstraint::Any, 1,
            Duration::WhileSourceOnBattlefield));

        // Nothing cast yet ⇒ not reached for either player.
        {
            let sorc = s.objects.get(sorc_id).unwrap();
            assert!(!s.spell_cast_limit_reached(sorc, 0));
            assert!(!s.spell_cast_limit_reached(sorc, 1));
        }
        // Player 0 casts a spell this turn (record the event).
        s.emit(crate::events::GameEvent::SpellCast {
            object_id: sorc_id, card_id: 0, controller: 0,
            targets: crate::targets::TargetSelection::new(), mana_spent: 0 });
        {
            let sorc = s.objects.get(sorc_id).unwrap();
            assert!(s.spell_cast_limit_reached(sorc, 0),
                "player 0 already cast 1 ⇒ a 2nd is blocked");
            assert!(!s.spell_cast_limit_reached(sorc, 1),
                "player 1 hasn't cast ⇒ unaffected (per-caster count)");
        }
    }

    #[test]
    fn spell_cast_limit_respects_its_filter() {
        use crate::targets::{ObjectFilter, ControllerConstraint};
        let mut s = GameState::new(2, 0);
        s.turn_event_log_start = 0;
        // Deafening Silence: each player can't cast more than 1 NONCREATURE
        // spell per turn. Player 0 has cast one noncreature (the sorcery).
        let sorc_id = s.allocate_object_id();
        let mut sc = Characteristics::default();
        sc.types = crate::types::TypeLine::SORCERY.into();
        s.objects.insert(GameObject::new(sorc_id, 0, Zone::Hand(0), 0, sc));
        let cre_id = s.allocate_object_id();
        let mut cc = Characteristics::default();
        cc.types = crate::types::TypeLine::CREATURE.into();
        s.objects.insert(GameObject::new(cre_id, 0, Zone::Hand(0), 0, cc));
        let src = put_creature(&mut s, 0, 0, 0);
        s.add_continuous_effect(ContinuousEffect::spell_cast_limit(
            src, ObjectFilter::new().without_types(crate::types::TypeLine::CREATURE.into()),
            ControllerConstraint::Any, 1, Duration::WhileSourceOnBattlefield));
        s.emit(crate::events::GameEvent::SpellCast {
            object_id: sorc_id, card_id: 0, controller: 0,
            targets: crate::targets::TargetSelection::new(), mana_spent: 0 });
        // A 2nd noncreature is blocked; a creature spell is still castable.
        assert!(s.spell_cast_limit_reached(s.objects.get(sorc_id).unwrap(), 0));
        assert!(!s.spell_cast_limit_reached(s.objects.get(cre_id).unwrap(), 0),
            "the creature spell isn't subject to the noncreature limit");
    }

    #[test]
    fn filtered_add_type_plus_set_pt_animates_lands() {
        use crate::types::TypeLine;
        let mut s = GameState::new(2, 0);
        let enchantment = put_creature(&mut s, 0, 0, 0); // Living Lands source
        // A vanilla land player 0 controls.
        let land = {
            let id = s.allocate_object_id();
            let mut c = Characteristics::default();
            c.types = TypeLine::LAND.into();
            let mut o = GameObject::new(id, 0, Zone::Battlefield, 0, c);
            o.controller = 0;
            s.objects.insert(o);
            id
        };
        // An opponent's land — must stay untouched (controller-scoped).
        let their_land = {
            let id = s.allocate_object_id();
            let mut c = Characteristics::default();
            c.types = TypeLine::LAND.into();
            let mut o = GameObject::new(id, 1, Zone::Battlefield, 0, c);
            o.controller = 1;
            s.objects.insert(o);
            id
        };
        // "Lands you control are 1/1 creatures" — L4 add-type + L7b set-P/T.
        let lands_you_control = crate::targets::ObjectFilter {
            types: Some(TypeLine::LAND.into()),
            ..Default::default()
        }.controlled_by(crate::targets::ControllerConstraint::You);
        s.add_continuous_effect(ContinuousEffect::filtered_add_type(
            enchantment, lands_you_control.clone(), TypeLine::CREATURE.into(),
            Duration::WhileSourceOnBattlefield));
        s.add_continuous_effect(ContinuousEffect::filtered_set_base_pt(
            enchantment, lands_you_control, 1, 1,
            Duration::WhileSourceOnBattlefield));

        let c = s.compute_characteristics(land).unwrap();
        assert!(c.types.is_creature() && c.types.is_land(),
            "your land is now a creature AND still a land");
        assert_eq!(c.power, Some(PtValue::Fixed(1)));
        assert_eq!(c.toughness, Some(PtValue::Fixed(1)));

        let t = s.compute_characteristics(their_land).unwrap();
        assert!(!t.types.is_creature(), "opponent's land is unaffected");
    }

    /// `creature_view` holds what the three separate reads return: present
    /// exactly when `is_creature_now`, with `computed_toughness`'s toughness
    /// and `has_keyword`'s keywords, on a printed board, under a P/T anthem,
    /// with a granted and a removed keyword, and with lands animated (L4).
    #[test]
    fn creature_view_agrees_with_separate_reads() {
        use crate::types::TypeLine;
        fn agree(s: &GameState, ids: &[ObjectId]) -> usize {
            let mut creatures = 0;
            for &id in ids {
                let v = s.creature_view(id);
                assert_eq!(v.is_some(), s.is_creature_now(id), "object {id}: creature");
                let Some(c) = v else { continue };
                creatures += 1;
                let t = match c.toughness { Some(PtValue::Fixed(n)) => Some(n), _ => None };
                assert_eq!(t, s.computed_toughness(id), "object {id}: toughness");
                for kw in [KeywordAbility::Indestructible, KeywordAbility::Flying] {
                    assert_eq!(c.keywords.contains(&kw), s.has_keyword(id, &kw),
                        "object {id}: {kw:?}");
                }
            }
            creatures
        }
        let mut s = GameState::new(2, 0);
        let bear = put_creature(&mut s, 0, 2, 2);
        let wall = put_creature(&mut s, 1, 0, 4);
        s.objects.get_mut(wall).unwrap().characteristics.keywords
            .push(KeywordAbility::Indestructible);
        let land = {
            let id = s.allocate_object_id();
            let mut c = Characteristics::default();
            c.types = TypeLine::LAND.into();
            let mut o = GameObject::new(id, 0, Zone::Battlefield, 0, c);
            o.controller = 0;
            s.objects.insert(o);
            id
        };
        let ids = [bear, wall, land];
        assert_eq!(agree(&s, &ids), 2, "printed: the land is no creature");
        s.add_continuous_effect(ContinuousEffect::anthem(
            bear, 0, 1, 1, Duration::WhileSourceOnBattlefield));
        s.add_continuous_effect(ContinuousEffect::grant_keyword(
            bear, bear, KeywordAbility::Indestructible, Duration::EndOfTurn));
        s.add_continuous_effect(ContinuousEffect::remove_keyword(
            bear, wall, KeywordAbility::Indestructible, Duration::EndOfTurn));
        assert_eq!(agree(&s, &ids), 2, "anthem and keywords");
        assert!(s.creature_view(bear).unwrap().keywords.contains(&KeywordAbility::Indestructible));
        assert!(!s.creature_view(wall).unwrap().keywords.contains(&KeywordAbility::Indestructible));
        assert_eq!(s.computed_toughness(bear), Some(3));
        let lands_you_control = crate::targets::ObjectFilter {
            types: Some(TypeLine::LAND.into()),
            ..Default::default()
        }.controlled_by(crate::targets::ControllerConstraint::You);
        s.add_continuous_effect(ContinuousEffect::filtered_add_type(
            bear, lands_you_control.clone(), TypeLine::CREATURE.into(),
            Duration::WhileSourceOnBattlefield));
        s.add_continuous_effect(ContinuousEffect::filtered_set_base_pt(
            bear, lands_you_control, 1, 1, Duration::WhileSourceOnBattlefield));
        assert_eq!(agree(&s, &ids), 3, "animated: the land is a creature");
        assert_eq!(s.computed_toughness(land), Some(2), "1/1 base, +1/+1 anthem");
    }

    #[test]
    fn custom_effect_escape_hatch() {
        fn grow(oid: ObjectId, chars: &mut Characteristics, _: &GameState) {
            if oid == 1 { add_to_pt(chars, 2, 2); }
        }
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        assert_eq!(c, 1); // test relies on first allocated id = 1
        s.add_continuous_effect(ContinuousEffect {
            source: 0,
            layer: Layer::L7cPTModifying,
            timestamp: 0,
            duration: Duration::Permanent,
            made_by: None, printed: None,
            kind: ContinuousEffectKind::Custom(grow),
        });
        assert_eq!(s.computed_power(c), Some(4));
    }

    // --- Exact speedups (D42) -------------------------------------------------

    use crate::exact;

    #[test]
    fn printed_view_borrows_exactly_when_the_pipeline_is_a_no_op() {
        use crate::effects::KeywordAbility::Changeling;
        use crate::types::CounterKind::{MinusOneMinusOne, PlusOnePlusOne};
        let mut s = GameState::new(2, 0);
        let plain = put_creature(&mut s, 0, 2, 2);
        let pumped = put_creature(&mut s, 0, 2, 2);
        let enchanted = put_creature(&mut s, 1, 3, 3);
        let even = put_creature(&mut s, 0, 1, 1);
        let countered = put_creature(&mut s, 0, 1, 1);
        let shifter = put_creature(&mut s, 1, 2, 2);
        let aura = put_creature(&mut s, 1, 0, 1);
        s.objects.get_mut(aura).unwrap().attached_to = Some(enchanted);
        s.add_continuous_effect(ContinuousEffect::pump(pumped, pumped, 1, 1, Duration::EndOfTurn));
        s.add_continuous_effect(ContinuousEffect::attached_pt(aura, 2, 0, Duration::Permanent));
        let o = s.objects.get_mut(even).unwrap();
        o.add_counters(PlusOnePlusOne, 1);
        o.add_counters(MinusOneMinusOne, 1);
        s.objects.get_mut(countered).unwrap().add_counters(PlusOnePlusOne, 1);
        s.objects.get_mut(shifter).unwrap().characteristics.keywords = vec![Changeling];
        let ids = [plain, pumped, enchanted, even, countered, shifter, aura];
        // Every view equals the pipeline; the ids it borrowed for.
        let borrowed = |s: &GameState| -> Vec<ObjectId> {
            ids.iter().copied().filter(|&id| {
                let v = s.characteristics_view(id).unwrap();
                assert_eq!(format!("{:?}", &*v), format!("{:?}", s.compute_characteristics(id).unwrap()),
                    "object {id}: the view differs from the pipeline");
                matches!(v, CharsView::Printed(_))
            }).collect()
        };
        // Not the pump's or the aura's object, not net counters, not an unflagged Changeling.
        assert_eq!(borrowed(&s), vec![plain, even, aura]);
        assert_eq!(s.computed_power(pumped), Some(3));
        assert_eq!(s.computed_power(enchanted), Some(5));
        assert_eq!(s.computed_power(countered), Some(2));
        // An effect that can reach any object: nothing borrows.
        s.add_continuous_effect(ContinuousEffect::anthem(plain, 1, 1, 1, Duration::EndOfTurn));
        assert_eq!(borrowed(&s), Vec::<ObjectId>::new());
        assert_eq!(s.computed_power(enchanted), Some(6));
    }

    #[test]
    fn printed_view_reads_a_plain_board_without_the_pipeline() {
        // Twenty plain creatures and a pump on a twenty-first: the twenty
        // read in place. Reverting the view runs twenty pipelines.
        let mut s = GameState::new(2, 0);
        let plain: Vec<ObjectId> = (0..20).map(|_| put_creature(&mut s, 0, 2, 2)).collect();
        let pumped = put_creature(&mut s, 0, 2, 2);
        s.add_continuous_effect(ContinuousEffect::pump(pumped, pumped, 1, 1, Duration::EndOfTurn));
        exact::reset_counts();
        let total: i32 = plain.iter().map(|&id| s.computed_power(id).unwrap()).sum();
        let n = exact::counts();
        assert_eq!(total, 40);
        assert_eq!((n.printed_views, n.pipelines), (20, 0), "{n:?}");
        assert_eq!(s.computed_power(pumped), Some(3));
        assert_eq!(exact::counts().pipelines, 1);
    }

    #[test]
    fn exact_partition_keeps_list_order_at_equal_timestamps() {
        // Two set-P/T effects in one layer at one timestamp: the later in the
        // list wins, because each bucket is filled in list order and sorted
        // stably.
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        s.add_continuous_effect(ContinuousEffect::set_pt(0, c, 1, 1, Duration::Permanent));
        s.add_continuous_effect(ContinuousEffect::set_pt(0, c, 5, 5, Duration::Permanent));
        s.add_continuous_effect(ContinuousEffect::pump(0, c, 1, 0, Duration::Permanent));
        s.continuous_effects.modify(|v| for e in v.iter_mut() { e.timestamp = 7; });
        assert_eq!(s.compute_characteristics(c).unwrap().power, Some(PtValue::Fixed(6)));
        // Reversed list order, the other set wins.
        s.continuous_effects.modify(|v| v.swap(0, 1));
        assert_eq!(s.computed_power(c), Some(2));
    }

    #[test]
    fn the_prepared_order_follows_every_write() {
        // Each write path changes which of two set-P/T effects applies last;
        // the pipeline reads the order `EffectList` derived, so it sees the
        // change only if the write derived it again.
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        let source = put_creature(&mut s, 0, 0, 1);
        let mut printed = ContinuousEffect::set_pt(source, c, 1, 1, Duration::Permanent);
        printed.printed = Some(PrintedStatic { index: 0, first_layer: Layer::L7bPTSetting, grouped: false });
        s.add_continuous_effect(printed);
        s.add_continuous_effect(ContinuousEffect::set_pt(0, c, 5, 5, Duration::Permanent));
        assert_eq!(s.computed_power(c), Some(5), "push: the later set wins");
        // A new timestamp for the source moves its printed static last.
        s.stamp_object(source, None);
        assert_eq!(s.computed_power(c), Some(1), "stamp_object");
        s.add_continuous_effect(ContinuousEffect::set_pt(0, c, 3, 3, Duration::Permanent));
        assert_eq!(s.computed_power(c), Some(3), "push");
        let removed = s.remove_continuous_effects(|e|
            matches!(e.kind, ContinuousEffectKind::SetPt { power: 3, .. }));
        assert_eq!((removed, s.computed_power(c)), (1, Some(1)), "remove");
        s.continuous_effects.retain(|e| e.printed.is_none());
        assert_eq!(s.computed_power(c), Some(5), "retain");
        s.continuous_effects.modify(|v| v.clear());
        assert_eq!(s.computed_power(c), Some(2), "modify");
        // A layer-4 effect turns the type shortcut off; clearing turns it on.
        s.add_continuous_effect(ContinuousEffect::add_type(0, source,
            crate::types::TypeLine(crate::types::TypeLine::ARTIFACT), Duration::Permanent));
        assert!(s.continuous_effects.may_change_types());
        s.continuous_effects.modify(|v| v.clear());
        assert!(!s.continuous_effects.may_change_types());
    }

    /// The keywords of a flanking creature under these layer 6 effects of
    /// one player's, added in this order.
    fn keywords_under(effects: &[(bool, ObjectFilter, KeywordAbility)]) -> Vec<KeywordAbility> {
        let mut s = GameState::new(2, 0);
        let source = put_creature(&mut s, 0, 1, 1);
        let c = put_creature(&mut s, 0, 2, 2);
        s.objects.get_mut(c).unwrap().characteristics.keywords.push(KeywordAbility::Flanking);
        for (gives, filter, keyword) in effects {
            let build = if *gives { ContinuousEffect::filtered_keyword }
                else { ContinuousEffect::filtered_remove_keyword };
            s.add_continuous_effect(build(source, filter.clone(), keyword.clone(), Duration::Permanent));
        }
        s.effective_keywords(c)
    }

    #[test]
    fn a_layer_6_effect_waits_for_what_it_depends_on() {
        use KeywordAbility::{Flanking, Flying, Reach};
        let with = |k| ObjectFilter::creature().with_keyword(k);
        let gives_flying = (true, with(Flanking), Flying);
        let gives_reach = (true, with(Flying), Reach);
        // Reach waits for flying, and flying for the loss of flanking.
        let takes_flanking = (false, ObjectFilter::creature(), Flanking);
        for order in [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
            let effects = order.map(|i| [&gives_flying, &gives_reach, &takes_flanking][i].clone());
            assert_eq!(keywords_under(&effects), [], "{order:?}");
        }
    }

    /// What waits for what is asked again after each effect (CR 613.8c): the
    /// loss waits for reach only once the creature flies.
    #[test]
    fn a_layer_6_dependency_can_start_part_way() {
        use KeywordAbility::{Flanking, Flying, Reach};
        let with = |k| ObjectFilter::creature().with_keyword(k);
        let gives_flying = (true, with(Flanking), Flying);
        let takes_flanking = (false, with(Reach), Flanking);
        let gives_reach = (true, with(Flying), Reach);
        assert_eq!(keywords_under(&[gives_flying.clone(), takes_flanking.clone(), gives_reach.clone()]),
            [Flying, Reach]);
        // First of all, it waits for nothing and finds nothing.
        assert_eq!(keywords_under(&[takes_flanking, gives_flying, gives_reach]),
            [Flanking, Flying, Reach]);
    }

    #[test]
    fn a_layer_6_effect_waits_only_for_what_changes_its_answer() {
        use KeywordAbility::{Flanking, Flying, Reach, Vigilance};
        let creature = ObjectFilter::creature;
        // "Without" asks for a keyword too.
        let gives_reach = (true, creature().without_keyword(Flying), Reach);
        assert_eq!(keywords_under(&[gives_reach, (true, creature(), Flying)]), [Flanking, Flying]);
        // The last one would take the flanking the first asks for, but not
        // from this creature. So the first doesn't wait, and the second
        // takes the flying it gave.
        assert_eq!(keywords_under(&[
            (true, creature().with_keyword(Flanking), Flying),
            (false, creature(), Flying),
            (false, creature().with_keyword(Vigilance), Flanking),
        ]), [Flanking]);
    }

    /// A spell gives first strike and takes double strike, as two effects.
    /// "Creatures with first strike have double strike" came before it and
    /// waits for all it does, not for the first half (CR 613.8b).
    #[test]
    fn the_effects_of_one_spell_apply_together() {
        use KeywordAbility::{DoubleStrike, FirstStrike};
        let double_after = |spells: [ObjectId; 2]| {
            let mut s = GameState::new(2, 0);
            let c = put_creature(&mut s, 0, 2, 2);
            let striking = ObjectFilter::creature().with_keyword(FirstStrike);
            s.add_continuous_effect(ContinuousEffect::filtered_keyword(c, striking, DoubleStrike, Duration::Permanent));
            for (spell, effect) in spells.into_iter().zip([
                ContinuousEffect::grant_keyword(c, c, FirstStrike, Duration::EndOfTurn),
                ContinuousEffect::remove_keyword(c, c, DoubleStrike, Duration::EndOfTurn),
            ]) {
                s.currently_resolving = Some(spell);
                Effect::InstallContinuousEffect { effect }.execute(&mut s);
            }
            s.currently_resolving = None;
            s.effective_keywords(c).contains(&DoubleStrike)
        };
        assert!(double_after([90, 90]));
        assert!(!double_after([90, 91]), "two spells are two steps");
    }

    #[test]
    fn layer_6_effects_that_wait_for_each_other_go_by_timestamp() {
        use KeywordAbility::{Flanking, Flying, Reach, Vigilance};
        let without = |k| ObjectFilter::creature().without_keyword(k);
        let flying = (true, without(Reach), Flying);
        let reach = (true, without(Flying), Reach);
        assert_eq!(keywords_under(&[flying.clone(), reach.clone()]), [Flanking, Flying]);
        assert_eq!(keywords_under(&[reach.clone(), flying]), [Flanking, Reach]);
        // Three in a ring: each waits for the next.
        let flying = (true, without(Vigilance), Flying);
        let vigilance = (true, without(Reach), Vigilance);
        assert_eq!(keywords_under(&[flying, reach, vigilance]), [Flanking, Flying, Vigilance]);
    }

    #[test]
    fn only_a_subtype_or_copy_effect_can_give_a_land_type() {
        // A vehicle or manland becoming a creature changes types and adds
        // no subtype, so the basic land type gate stays off for it.
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        s.add_continuous_effect(ContinuousEffect::add_type(0, c,
            crate::types::TypeLine(crate::types::TypeLine::ARTIFACT), Duration::Permanent));
        assert!(s.may_change_types());
        assert!(!s.may_add_subtypes());
        s.add_continuous_effect(ContinuousEffect::add_subtypes(0, c,
            crate::types::SubtypeSet([7].into_iter().collect()), Duration::Permanent));
        assert!(s.may_add_subtypes());
        s.continuous_effects.modify(|v| v.clear());
        assert!(!s.may_add_subtypes());
        let mut copy = ContinuousEffect::add_type(0, c,
            crate::types::TypeLine(crate::types::TypeLine::ARTIFACT), Duration::Permanent);
        copy.layer = Layer::L1Copy;
        s.add_continuous_effect(copy);
        assert!(s.may_add_subtypes());
    }

    #[test]
    fn a_write_that_changes_nothing_keeps_the_version() {
        // Deriving again gives the list a new version, which misses every
        // cached characteristic; a write that leaves the list as it was
        // keeps the version.
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        s.add_continuous_effect(ContinuousEffect::pump(0, c, 1, 1, Duration::EndOfTurn));
        let v = s.continuous_effects.version();
        s.continuous_effects.retain(|_| true);
        assert_eq!(s.continuous_effects.version(), v, "a retain that removes nothing");
        assert_eq!(s.remove_continuous_effects(|_| false), 0);
        assert_eq!(s.continuous_effects.version(), v, "a removal that matches nothing");
        s.stamp_object(c, None);
        assert_eq!(s.continuous_effects.version(), v, "a stamp of an object with no printed statics");
        assert_eq!(s.computed_power(c), Some(3));
        s.continuous_effects.retain(|_| false);
        assert_ne!(s.continuous_effects.version(), v, "a retain that removes");
        assert_eq!(s.computed_power(c), Some(2));
    }

    #[test]
    fn a_change_that_unwinds_still_derives_again() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        let list = &mut s.continuous_effects;
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            list.modify(|v| {
                v.push(ContinuousEffect::pump(0, c, 1, 1, Duration::EndOfTurn));
                panic!("a change that unwinds part way");
            })
        }));
        assert!(r.is_err());
        assert_eq!(s.computed_power(c), Some(3), "the pushed pump applies");
    }

    #[test]
    fn exact_memo_serves_its_own_state_and_misses_a_clone() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        s.add_continuous_effect(ContinuousEffect::pump(0, c, 1, 1, Duration::EndOfTurn));
        exact::reset_counts();
        exact::with_memo(&s, |s| {
            assert_eq!(s.computed_power(c), Some(3));
            assert_eq!(s.computed_power(c), Some(3));
            assert_eq!(exact::counts().memo_hits, 1, "the second query is served");
            // A clone made and changed inside the memo is another state.
            let mut copy = s.clone();
            copy.add_continuous_effect(ContinuousEffect::pump(0, c, 4, 4, Duration::EndOfTurn));
            assert_eq!(copy.computed_power(c), Some(7), "the clone misses the memo");
            assert_eq!(s.computed_power(c), Some(3));
        });
        assert_eq!(exact::open_frames(), 0);
        let hits = exact::counts().memo_hits;
        assert_eq!(s.computed_power(c), Some(3));
        assert_eq!(exact::counts().memo_hits, hits, "no memo once the closure returns");
    }

    #[test]
    fn exact_memo_answers_nothing_for_an_object_removed_after_it_closes() {
        // The review's witness, through the only API left: cache an object,
        // let the memo close, remove the object; nothing is answered.
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        exact::with_memo(&s, |s| assert!(s.compute_characteristics(c).is_some()));
        s.objects.remove(c);
        assert!(s.compute_characteristics(c).is_none());
        assert_eq!(exact::open_frames(), 0);
    }

    #[test]
    fn exact_memo_nests_a_scope_on_another_state() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        let mut copy = s.clone();
        copy.add_continuous_effect(ContinuousEffect::pump(0, c, 1, 1, Duration::EndOfTurn));
        exact::with_memo(&s, |s| {
            assert_eq!(s.computed_power(c), Some(2));
            exact::with_memo(&copy, |copy| {
                assert_eq!(exact::open_frames(), 2);
                assert_eq!(copy.computed_power(c), Some(3));
                assert_eq!(copy.computed_power(c), Some(3));
                assert_eq!(s.computed_power(c), Some(2));
            });
            assert_eq!(exact::open_frames(), 1);
            assert_eq!(s.computed_power(c), Some(2));
        });
        assert_eq!(exact::open_frames(), 0);
    }

    #[test]
    fn exact_memo_is_gone_after_a_caught_panic() {
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            exact::with_memo(&s, |s| {
                assert_eq!(s.computed_power(c), Some(2));
                panic!("contained");
            })
        }));
        assert!(caught.is_err());
        assert_eq!(exact::open_frames(), 0, "the unwinding drop closed the frame");
    }

    #[test]
    fn exact_keyword_shortcut_falls_back_when_keywords_can_change() {
        use crate::effects::KeywordAbility::{Changeling, Flying, Trample};
        fn give_flying(_: ObjectId, chars: &mut Characteristics, _: &GameState) {
            chars.keywords.push(Flying);
        }
        let mut s = GameState::new(2, 0);
        let c = put_creature(&mut s, 0, 2, 2);
        s.objects.get_mut(c).unwrap().characteristics.keywords = vec![Changeling, Trample];
        let both = |s: &GameState| -> (Vec<KeywordAbility>, u64) {
            exact::reset_counts();
            let k = s.effective_keywords(c);
            let shortcuts = exact::counts().keyword_shortcuts;
            let full = s.compute_characteristics(c).map(|ch| ch.keywords).unwrap_or_default();
            assert_eq!(k, full, "the shortcut answers what the pipeline computes");
            assert_eq!(k.contains(&Flying), s.has_keyword(c, &Flying));
            (k, shortcuts)
        };
        // No effect can write keywords: printed, by the shortcut, Changeling included.
        let (k, n) = both(&s);
        assert_eq!((k, n), (vec![Changeling, Trample], 1));
        // A layer-1 `Custom` can add one: the shortcut steps aside.
        s.add_continuous_effect(ContinuousEffect {
            source: 0, layer: Layer::L1Copy, timestamp: 0, duration: Duration::Permanent,
            made_by: None, printed: None, kind: ContinuousEffectKind::Custom(give_flying),
        });
        let (k, n) = both(&s);
        assert_eq!((k.contains(&Flying), n), (true, 0));
        // A layer-6 grant, on its own.
        s.continuous_effects.modify(|v| v.clear());
        s.add_continuous_effect(ContinuousEffect::grant_keyword(0, c, Flying, Duration::Permanent));
        let (k, n) = both(&s);
        assert_eq!((k.contains(&Flying), n), (true, 0));
        // A pump writes no keyword: the shortcut applies again.
        s.continuous_effects.modify(|v| v.clear());
        s.add_continuous_effect(ContinuousEffect::pump(0, c, 1, 1, Duration::Permanent));
        let (_, n) = both(&s);
        assert_eq!(n, 1);
    }
}
