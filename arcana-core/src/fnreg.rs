//! Named-function registry — the serialization story for behavior.
//!
//! `GameState` must be a plain serializable value (snapshot/resume,
//! RL checkpointing), but a handful of state-resident structures carry
//! *behavior*: dynamic P/T computations, custom filters, replacement
//! gates, delayed-trigger effects. Storing bare `fn` pointers in state
//! makes those fields impossible to round-trip through serde.
//!
//! The fix is indirection by **stable name**: state stores a [`FnKey`]
//! (a `Cow<'static, str>` like
//! `"arcana_cards::isd::wreath_of_geists::creatures_in_your_graveyard"`),
//! and the actual pointer lives in a [`FnCatalog`] — an immutable,
//! `Arc`-shared set of per-signature tables built at card-registration
//! time and attached to every `GameState`.
//!
//! Design constraints this satisfies:
//! - **No rehydration walk.** Deserialized states need exactly one
//!   fix-up call ([`crate::state::GameState::attach_fn_catalog`]); a
//!   forgotten attach or an unregistered key is a loud panic naming
//!   the key, never a silent no-op (the ForEach lesson).
//! - **No registry threading.** Evaluation sites
//!   (`compute_characteristics`, replacement interception, trigger
//!   condition matching) are `&GameState` methods with hundreds of
//!   callers and no `&CardRegistry` in scope; the catalog rides on the
//!   state instead. Clone cost is one `Arc` bump — safe on the
//!   self-play hot path.
//! - **No global state.** The catalog is owned by [`CardRegistry`] and
//!   attached per-state, per the same reasoning as the string interner
//!   (see `types.rs` — parallel self-play forbids process globals).
//! - **Stable, debuggable keys.** Keys come exclusively from
//!   [`fn_key!`], which bakes in `module_path!()` — collision-free
//!   across 21k card files and stable across catalog rebuilds (unlike
//!   interner handles or registration-order ids).
//!
//! [`CardRegistry`]: crate::registry::CardRegistry

use std::borrow::Cow;
use std::sync::Arc;

use serde::{Serialize, Deserialize};

use crate::collections::HashMap;
use crate::objects::{Characteristics, GameObject, ObjectId};
use crate::types::PlayerId;

/// Stable, human-readable identity of a registered named function.
///
/// The serialized form is the string itself. Construct via [`fn_key!`]
/// (never by hand) so the key always matches what registration stored:
/// `concat!(module_path!(), "::", stringify!(fn_name))`. Card and core
/// code holds `Cow::Borrowed` keys (zero-alloc clone); only
/// deserialized states carry `Cow::Owned`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FnKey(pub Cow<'static, str>);

impl std::fmt::Display for FnKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Build a [`FnKey`] for a function item visible in the current module.
///
/// Expands to `"<module_path>::<name>"` of the *invoking* module, which
/// is exactly the key the paired `register_*_fns!` invocation stores.
/// The `let _ = &$f;` guard makes a typo'd or moved function a compile
/// error at the key site, not a runtime lookup miss.
///
/// For shared helpers defined in another module (e.g.
/// `arcana_core::conditions`), do NOT pass a path here — the key would
/// not match the defining module. Use the exported key constants next
/// to those helpers instead.
#[macro_export]
macro_rules! fn_key {
    ($f:ident) => {{
        let _ = &$f;
        $crate::fnreg::FnKey(::std::borrow::Cow::Borrowed(
            concat!(module_path!(), "::", stringify!($f)),
        ))
    }};
}

// =============================================================================
// Signatures
// =============================================================================

use crate::state::GameState;

/// Dynamic P/T computation (CDA base P/T, dynamic pumps).
/// See `ContinuousEffectKind::{SetBasePtFromCda, AttachedCreatureGetsPtDynamic,
/// FilteredPumpDynamic}`.
pub type PtComputeFn = fn(&GameState, ObjectId) -> (i32, i32);

/// Object predicate (`ObjectFilter::custom`, `TargetFilter::Custom`).
pub type ObjectPredFn = fn(&GameObject, &GameState) -> bool;

/// Replacement-effect activity gate (`ReplacementEffect::state_gate`):
/// (state, source, controller) → is the effect currently "on"?
pub type StateGateFn = fn(&GameState, ObjectId, PlayerId) -> bool;

/// Event predicate (`TriggerCondition::Custom`).
pub type EventPredFn = fn(&crate::events::GameEvent, &GameState, ObjectId) -> bool;

/// Whole-state predicate (`Condition::Custom`).
pub type StatePredFn = fn(&GameState) -> bool;

/// Replacement-event predicate (`ReplacementCondition::Custom`).
pub type ReplPredFn = fn(&crate::replacement::ReplacementEvent, &GameState) -> bool;

/// Replacement-event transform (`ReplacementKind::Custom`).
pub type ReplMapFn =
    fn(&crate::replacement::ReplacementEvent, &GameState) -> Option<crate::replacement::ReplacementEvent>;

/// In-flight characteristics mutation (`ContinuousEffectKind::Custom`).
pub type CharModFn = fn(ObjectId, &mut Characteristics, &GameState);

// Reused existing signatures:
//   crate::triggers::EffectFn         — trigger/delayed-trigger effect producer
//   crate::triggers::InterveningIfFn  — CR 603.4 intervening-if predicate
//   crate::registry::ActivatedEffectFn — activated-ability effect producer

// =============================================================================
// Tables
// =============================================================================

/// One `FxHashMap` per function signature. Populated by core builtins
/// ([`FnTables::core_builtins`]) plus card registration
/// (`CardRegistry::register_*_fn`). Immutable once games start.
#[derive(Clone, Debug)]
pub struct FnTables {
    pub(crate) pt_compute: HashMap<FnKey, PtComputeFn>,
    pub(crate) object_pred: HashMap<FnKey, ObjectPredFn>,
    pub(crate) state_gate: HashMap<FnKey, StateGateFn>,
    pub(crate) event_pred: HashMap<FnKey, EventPredFn>,
    pub(crate) state_pred: HashMap<FnKey, StatePredFn>,
    pub(crate) repl_pred: HashMap<FnKey, ReplPredFn>,
    pub(crate) repl_map: HashMap<FnKey, ReplMapFn>,
    pub(crate) char_mod: HashMap<FnKey, CharModFn>,
    pub(crate) trigger_effect: HashMap<FnKey, crate::triggers::EffectFn>,
    pub(crate) intervening_if: HashMap<FnKey, crate::triggers::InterveningIfFn>,
    pub(crate) activated_effect: HashMap<FnKey, crate::registry::ActivatedEffectFn>,
}

impl Default for FnTables {
    /// Core builtins only — everything arcana-core itself stores into
    /// state. This (not an empty table set) is the default so that
    /// registry-free unit tests and `new_game_from_characteristics`
    /// games can still resolve core-installed functions.
    fn default() -> Self {
        Self::core_builtins()
    }
}

macro_rules! table_insert {
    ($table:expr, $key:expr, $f:expr, $what:literal) => {{
        let key = $key;
        let f = $f;
        match $table.get(&key) {
            // `fn_addr_eq` is best-effort (codegen may duplicate or
            // merge functions), but module-path-qualified keys make
            // both failure modes practically unreachable: a key can
            // only repeat from the same module, where the fn item —
            // and codegen unit — is the same.
            Some(existing) if std::ptr::fn_addr_eq(*existing, f) => {
                // idempotent re-registration
            }
            Some(_) => panic!(
                "fn registry: {} key '{}' already registered with a DIFFERENT \
                 function — two functions produced the same key (copy-paste of a \
                 register line across files?)",
                $what, key
            ),
            None => {
                $table.insert(key, f);
            }
        }
    }};
}

impl FnTables {
    /// Empty tables — internal; external callers get builtins via
    /// `Default` or a populated set via `CardRegistry`.
    fn empty() -> Self {
        Self {
            pt_compute: HashMap::default(),
            object_pred: HashMap::default(),
            state_gate: HashMap::default(),
            event_pred: HashMap::default(),
            state_pred: HashMap::default(),
            repl_pred: HashMap::default(),
            repl_map: HashMap::default(),
            char_mod: HashMap::default(),
            trigger_effect: HashMap::default(),
            intervening_if: HashMap::default(),
            activated_effect: HashMap::default(),
        }
    }

    /// Every named function arcana-core itself stores into game state,
    /// keyed exactly as [`fn_key!`] would key them at their definition
    /// sites. Grown incrementally as migration steps land; each entry
    /// is added in the step that converts its storing field to
    /// [`FnKey`].
    pub(crate) fn core_builtins() -> Self {
        // Builtins are registered by later migration steps (delayed
        // triggers, keyword machinery, commodity tokens, shared
        // condition gates). Infrastructure step: none yet.
        Self::empty()
    }
}

// =============================================================================
// Catalog
// =============================================================================

/// Cheap-clone shared handle to the function tables. Lives on
/// `GameState` (skipped by serde); cloning a state bumps one `Arc`.
///
/// Every accessor panics on a missing key. That is deliberate: a miss
/// means either a card function was never registered (fix: add the
/// `register_*_fns!` line in that card's `register()`), or a
/// deserialized state was used without
/// [`GameState::attach_fn_catalog`](crate::state::GameState::attach_fn_catalog).
/// Both are programming errors; limping on silently would be the
/// silent-no-op bug class this design exists to kill.
#[derive(Clone, Debug)]
pub struct FnCatalog(Arc<FnTables>);

impl Default for FnCatalog {
    fn default() -> Self {
        FnCatalog(Arc::new(FnTables::default()))
    }
}

macro_rules! catalog_accessor {
    ($name:ident, $table:ident, $fnty:ty, $what:literal) => {
        #[doc = concat!("Resolve a ", $what, " function by key. Panics on a missing key — see type docs.")]
        pub fn $name(&self, key: &FnKey) -> $fnty {
            *self.0.$table.get(key).unwrap_or_else(|| {
                panic!(
                    "fn registry: no {} function registered under key '{}'. \
                     Either the defining card never registered it (add the \
                     register_*_fns! line in its register()), or this GameState \
                     was deserialized without attach_fn_catalog(&registry).",
                    $what, key
                )
            })
        }
    };
}

impl FnCatalog {
    pub(crate) fn from_tables(tables: Arc<FnTables>) -> Self {
        FnCatalog(tables)
    }

    catalog_accessor!(pt_compute, pt_compute, PtComputeFn, "dynamic-P/T");
    catalog_accessor!(object_pred, object_pred, ObjectPredFn, "object-predicate");
    catalog_accessor!(state_gate, state_gate, StateGateFn, "state-gate");
    catalog_accessor!(event_pred, event_pred, EventPredFn, "event-predicate");
    catalog_accessor!(state_pred, state_pred, StatePredFn, "state-predicate");
    catalog_accessor!(repl_pred, repl_pred, ReplPredFn, "replacement-predicate");
    catalog_accessor!(repl_map, repl_map, ReplMapFn, "replacement-transform");
    catalog_accessor!(char_mod, char_mod, CharModFn, "characteristics-modifier");
    catalog_accessor!(trigger_effect, trigger_effect, crate::triggers::EffectFn, "trigger-effect");
    catalog_accessor!(intervening_if, intervening_if, crate::triggers::InterveningIfFn, "intervening-if");
    catalog_accessor!(activated_effect, activated_effect, crate::registry::ActivatedEffectFn, "activated-effect");

    /// Builder for tests that construct `GameState` directly (no
    /// `CardRegistry`) but need extra functions beyond the core
    /// builtins.
    pub fn builder() -> FnCatalogBuilder {
        FnCatalogBuilder { tables: FnTables::default() }
    }
}

/// See [`FnCatalog::builder`].
pub struct FnCatalogBuilder {
    tables: FnTables,
}

macro_rules! builder_method {
    ($name:ident, $table:ident, $fnty:ty, $what:literal) => {
        #[doc = concat!("Register a ", $what, " function under `key`.")]
        pub fn $name(mut self, key: FnKey, f: $fnty) -> Self {
            table_insert!(self.tables.$table, key, f, $what);
            self
        }
    };
}

impl FnCatalogBuilder {
    builder_method!(pt_compute, pt_compute, PtComputeFn, "dynamic-P/T");
    builder_method!(object_pred, object_pred, ObjectPredFn, "object-predicate");
    builder_method!(state_gate, state_gate, StateGateFn, "state-gate");
    builder_method!(event_pred, event_pred, EventPredFn, "event-predicate");
    builder_method!(state_pred, state_pred, StatePredFn, "state-predicate");
    builder_method!(repl_pred, repl_pred, ReplPredFn, "replacement-predicate");
    builder_method!(repl_map, repl_map, ReplMapFn, "replacement-transform");
    builder_method!(char_mod, char_mod, CharModFn, "characteristics-modifier");
    builder_method!(trigger_effect, trigger_effect, crate::triggers::EffectFn, "trigger-effect");
    builder_method!(intervening_if, intervening_if, crate::triggers::InterveningIfFn, "intervening-if");
    builder_method!(activated_effect, activated_effect, crate::registry::ActivatedEffectFn, "activated-effect");

    pub fn build(self) -> FnCatalog {
        FnCatalog(Arc::new(self.tables))
    }
}

// =============================================================================
// Registration side (used by CardRegistry)
// =============================================================================

macro_rules! registry_register {
    ($name:ident, $table:ident, $fnty:ty, $what:literal) => {
        #[doc = concat!(
            "Register a ", $what, " function under `key`. Idempotent for an \
             identical `(key, fn)` pair; panics if `key` is already bound to a \
             different function. Card code should go through the paired \
             `register_*_fns!` macro rather than call this directly."
        )]
        pub fn $name(&mut self, key: FnKey, f: $fnty) {
            let tables = Arc::make_mut(&mut self.fns);
            table_insert!(tables.$table, key, f, $what);
        }
    };
}

impl crate::registry::CardRegistry {
    registry_register!(register_pt_fn, pt_compute, PtComputeFn, "dynamic-P/T");
    registry_register!(register_object_pred_fn, object_pred, ObjectPredFn, "object-predicate");
    registry_register!(register_state_gate_fn, state_gate, StateGateFn, "state-gate");
    registry_register!(register_event_pred_fn, event_pred, EventPredFn, "event-predicate");
    registry_register!(register_state_pred_fn, state_pred, StatePredFn, "state-predicate");
    registry_register!(register_repl_pred_fn, repl_pred, ReplPredFn, "replacement-predicate");
    registry_register!(register_repl_map_fn, repl_map, ReplMapFn, "replacement-transform");
    registry_register!(register_char_mod_fn, char_mod, CharModFn, "characteristics-modifier");
    registry_register!(register_trigger_effect_fn, trigger_effect, crate::triggers::EffectFn, "trigger-effect");
    registry_register!(register_intervening_if_fn, intervening_if, crate::triggers::InterveningIfFn, "intervening-if");
    registry_register!(register_activated_effect_fn, activated_effect, crate::registry::ActivatedEffectFn, "activated-effect");
}

// Per-table convenience macros card files use:
// `register_pt_fns!(reg, f1, f2, …)` expands to one
// `reg.register_pt_fn(fn_key!(f1), f1)` per function, keyed by the
// *invoking* module's path — matching the `fn_key!` the card's effect
// code uses at the install site. Written out longhand (a
// macro-generating macro would need the unstable `$$` metavariable
// syntax).

/// Register dynamic-P/T `fn(&GameState, ObjectId) -> (i32, i32)` functions.
#[macro_export]
macro_rules! register_pt_fns {
    ($reg:expr $(, $f:ident)+ $(,)?) => {
        $( $reg.register_pt_fn($crate::fn_key!($f), $f); )+
    };
}

/// Register object-predicate `fn(&GameObject, &GameState) -> bool` functions.
#[macro_export]
macro_rules! register_object_pred_fns {
    ($reg:expr $(, $f:ident)+ $(,)?) => {
        $( $reg.register_object_pred_fn($crate::fn_key!($f), $f); )+
    };
}

/// Register state-gate `fn(&GameState, ObjectId, PlayerId) -> bool` functions.
#[macro_export]
macro_rules! register_state_gate_fns {
    ($reg:expr $(, $f:ident)+ $(,)?) => {
        $( $reg.register_state_gate_fn($crate::fn_key!($f), $f); )+
    };
}

/// Register event-predicate `fn(&GameEvent, &GameState, ObjectId) -> bool` functions.
#[macro_export]
macro_rules! register_event_pred_fns {
    ($reg:expr $(, $f:ident)+ $(,)?) => {
        $( $reg.register_event_pred_fn($crate::fn_key!($f), $f); )+
    };
}

/// Register state-predicate `fn(&GameState) -> bool` functions.
#[macro_export]
macro_rules! register_state_pred_fns {
    ($reg:expr $(, $f:ident)+ $(,)?) => {
        $( $reg.register_state_pred_fn($crate::fn_key!($f), $f); )+
    };
}

/// Register replacement-predicate functions.
#[macro_export]
macro_rules! register_repl_pred_fns {
    ($reg:expr $(, $f:ident)+ $(,)?) => {
        $( $reg.register_repl_pred_fn($crate::fn_key!($f), $f); )+
    };
}

/// Register replacement-transform functions.
#[macro_export]
macro_rules! register_repl_map_fns {
    ($reg:expr $(, $f:ident)+ $(,)?) => {
        $( $reg.register_repl_map_fn($crate::fn_key!($f), $f); )+
    };
}

/// Register characteristics-modifier functions.
#[macro_export]
macro_rules! register_char_mod_fns {
    ($reg:expr $(, $f:ident)+ $(,)?) => {
        $( $reg.register_char_mod_fn($crate::fn_key!($f), $f); )+
    };
}

/// Register trigger-effect ([`crate::triggers::EffectFn`]) functions.
#[macro_export]
macro_rules! register_trigger_effect_fns {
    ($reg:expr $(, $f:ident)+ $(,)?) => {
        $( $reg.register_trigger_effect_fn($crate::fn_key!($f), $f); )+
    };
}

/// Register intervening-if ([`crate::triggers::InterveningIfFn`]) functions.
#[macro_export]
macro_rules! register_intervening_if_fns {
    ($reg:expr $(, $f:ident)+ $(,)?) => {
        $( $reg.register_intervening_if_fn($crate::fn_key!($f), $f); )+
    };
}

/// Register activated-effect ([`crate::registry::ActivatedEffectFn`]) functions.
#[macro_export]
macro_rules! register_activated_effect_fns {
    ($reg:expr $(, $f:ident)+ $(,)?) => {
        $( $reg.register_activated_effect_fn($crate::fn_key!($f), $f); )+
    };
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn double_power(_state: &GameState, _id: ObjectId) -> (i32, i32) {
        (2, 2)
    }
    fn other_compute(_state: &GameState, _id: ObjectId) -> (i32, i32) {
        (3, 3)
    }

    #[test]
    fn fn_key_bakes_in_the_defining_module() {
        let key = fn_key!(double_power);
        assert_eq!(key.0, "arcana_core::fnreg::tests::double_power");
    }

    #[test]
    fn fn_key_serde_roundtrips_as_a_plain_string() {
        let key = fn_key!(double_power);
        let json = serde_json::to_string(&key).unwrap();
        assert_eq!(json, "\"arcana_core::fnreg::tests::double_power\"");
        let back: FnKey = serde_json::from_str(&json).unwrap();
        assert_eq!(back, key);
        assert!(matches!(back.0, Cow::Owned(_)));
    }

    #[test]
    fn builder_registration_resolves_and_reregistration_is_idempotent() {
        let catalog = FnCatalog::builder()
            .pt_compute(fn_key!(double_power), double_power)
            .pt_compute(fn_key!(double_power), double_power)
            .build();
        let f = catalog.pt_compute(&fn_key!(double_power));
        let state = GameState::new(2, 7);
        assert_eq!(f(&state, 1), (2, 2));
    }

    #[test]
    #[should_panic(expected = "DIFFERENT function")]
    fn same_key_different_fn_panics() {
        let key = fn_key!(double_power);
        let _ = FnCatalog::builder()
            .pt_compute(key.clone(), double_power)
            .pt_compute(key, other_compute);
    }

    #[test]
    #[should_panic(expected = "no dynamic-P/T function registered under key")]
    fn missing_key_panics_loudly() {
        let catalog = FnCatalog::default();
        let _ = catalog.pt_compute(&FnKey(Cow::Borrowed("nowhere::nothing")));
    }

    #[test]
    fn registry_registration_flows_into_the_attached_catalog() {
        let mut reg = crate::registry::CardRegistry::new();
        register_pt_fns!(reg, double_power);
        let mut state = GameState::new(2, 7);
        state.attach_fn_catalog(&reg);
        let f = state.fns.pt_compute(&fn_key!(double_power));
        assert_eq!(f(&state, 1), (2, 2));
    }

    #[test]
    fn cloning_a_state_shares_the_catalog() {
        let mut reg = crate::registry::CardRegistry::new();
        register_pt_fns!(reg, double_power);
        let mut state = GameState::new(2, 7);
        state.attach_fn_catalog(&reg);
        let clone = state.clone();
        let f = clone.fns.pt_compute(&fn_key!(double_power));
        assert_eq!(f(&clone, 1), (2, 2));
    }
}
