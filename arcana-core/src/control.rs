// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
//! Who controls each permanent (CR 110.2, 613.1b).
//!
//! A permanent is controlled by the player under whose control it entered,
//! unless a control-changing effect says otherwise. Those effects are
//! continuous effects in layer 2 and live in
//! [`GameState::continuous_effects`] with every other one:
//! [`ContinuousEffectKind::AttachedControl`] for the static ability "You
//! control enchanted creature", and [`ContinuousEffectKind::ControlTarget`]
//! for what a resolving spell or ability gives.
//!
//! [`GameObject::controller`] stays the stored answer that everything reads.
//! [`GameState::refresh_control`] works it out again from the list whenever
//! a layer 2 effect is added, removed or given a new timestamp, or its
//! source is attached to something else, so control follows the static
//! ability itself and nothing uses the stack. Whatever changes the static
//! abilities a permanent has must install or remove them through
//! [`GameState::install_printed_statics`] and
//! [`GameState::remove_continuous_effects`]; control then follows.
//!
//! [`GameObject::controller`]: crate::objects::GameObject::controller

use crate::events::GameEvent;
use crate::layers::{ContinuousEffect, ContinuousEffectKind, Duration, Layer};
use crate::objects::ObjectId;
use crate::state::GameState;
use crate::types::PlayerId;

/// One layer 2 effect as [`GameState::refresh_control`] applies it.
#[derive(Clone, Copy)]
struct Control {
    /// The permanent whose controller it sets.
    target: ObjectId,
    gives_to: GivesTo,
}

#[derive(Clone, Copy)]
enum GivesTo {
    Player(PlayerId),
    /// "You": whoever controls this permanent, the effect's source.
    ControllerOf(ObjectId),
}

impl GameState {
    /// CR 800.4b: an object can't enter or change to a departed player's
    /// control. The seat stays in the array after its player has lost.
    pub(crate) fn can_receive_control(&self, p: PlayerId) -> bool {
        self.players.get(p as usize).is_some_and(|p| p.is_alive())
    }

    /// Give control of `target` to `to`, and say who had it. `None`, and
    /// nothing happens, if they have it already, can't have it, or `target`
    /// is gone.
    ///
    /// The one place control changes on the battlefield. The permanent is
    /// newly controlled, as one that has just entered is: until its
    /// controller begins a turn with it, it can't attack or pay a {T} cost
    /// as a creature without haste (CR 302.6, A1.5cx). An effect that ends
    /// and gives it back comes through here too, since its owner has not had
    /// it continuously either.
    fn set_controller(&mut self, target: ObjectId, to: PlayerId) -> Option<PlayerId> {
        if !self.can_receive_control(to) { return None; }
        let obj = self.objects.get_mut(target)?;
        let old = obj.controller;
        if old == to { return None; }
        obj.controller = to;
        obj.status.summoning_sick = true;
        self.emit(GameEvent::ControlChanged { object_id: target, old, new_ctrl: to });
        Some(old)
    }

    /// The resolving spell or ability `source` gives `player` control of
    /// `target` for `duration`. `false`, and nothing is added, if they can't
    /// have it or it is gone. The effect is added even if they control it
    /// already, because an older effect that gave it to them may end first.
    pub(crate) fn give_control(
        &mut self, source: ObjectId, target: ObjectId, player: PlayerId, duration: Duration,
    ) -> bool {
        if !self.can_receive_control(player) { return false; }
        match self.objects.get(target) {
            None => return false,
            // Control effects sort out permanents; anything else has one
            // controller and no list.
            Some(o) if !o.zone.is_battlefield() => {
                self.set_controller(target, player);
                return true;
            }
            Some(_) => {}
        }
        self.add_continuous_effect(ContinuousEffect {
            source,
            layer: Layer::L2Control,
            timestamp: 0,
            duration,
            dependency: None,
            printed: None,
            kind: ContinuousEffectKind::ControlTarget { target, player },
        });
        true
    }

    /// End the control of `target` that the spell or ability `source` gave.
    pub(crate) fn end_control(&mut self, source: ObjectId, target: ObjectId) {
        self.remove_continuous_effects(|e| e.source == source
            && matches!(e.kind, ContinuousEffectKind::ControlTarget { target: t, .. } if t == target));
    }

    /// `target` has left the battlefield: what a spell or ability said about
    /// who controls it is over with it.
    pub(crate) fn forget_control_of(&mut self, target: ObjectId) {
        self.remove_continuous_effects(|e| matches!(e.kind,
            ContinuousEffectKind::ControlTarget { target: t, .. } if t == target));
    }

    /// `source` is attached to something else, or to nothing, or shows its
    /// other face: if it has a control-changing ability, work control out
    /// again.
    pub(crate) fn refresh_control_from(&mut self, source: ObjectId) {
        if self.continuous_effects.iter()
            .any(|e| e.source == source && e.layer == Layer::L2Control)
        {
            self.refresh_control();
        }
    }

    /// Work out who controls each permanent a layer 2 effect applies to, and
    /// each one such an effect has just stopped applying to, and make the
    /// changes. A permanent whose controller comes out the same is not
    /// touched: no event, and it is not newly controlled.
    ///
    /// While permanents are leaving together ([`Self::departing_together`])
    /// this waits for the last of them. An Aura and the creature it is on
    /// die at the same time, so the creature dies under the control the Aura
    /// gave, whichever is moved first (CR 603.10a, 704.3).
    pub(crate) fn refresh_control(&mut self) {
        if !self.staged_departures.is_empty() {
            self.control_is_stale = true;
            return;
        }
        self.control_is_stale = false;
        let mut now = self.controllers_in_layer_2();
        for &(id, _) in &now {
            if let Some(o) = self.objects.get_mut(id) {
                if o.base_controller.is_none() {
                    o.base_controller = Some(o.controller);
                }
            }
        }
        // What no effect applies to any more goes back to the player under
        // whose control it entered (CR 110.2), who need not be its owner.
        let mut back: Vec<(ObjectId, PlayerId)> = self.objects.iter()
            .filter(|o| o.zone.is_battlefield() && !now.iter().any(|&(id, _)| id == o.id))
            .filter_map(|o| Some((o.id, o.base_controller?)))
            .collect();
        for &(id, _) in &back {
            self.objects.get_mut(id).expect("on the battlefield").base_controller = None;
        }
        now.append(&mut back);
        now.sort_unstable();
        for (id, player) in now {
            self.set_controller(id, player);
        }
    }

    /// Layer 2 (CR 613.1b): the controller of every permanent some live
    /// control-changing effect applies to.
    ///
    /// Effects apply in timestamp order (CR 613.7), so the newest wins,
    /// except that one waits for any effect it depends on (CR 613.8): "You
    /// control enchanted creature" depends on an effect that would give its
    /// Aura to someone else, since that changes who "you" is. The order is
    /// looked at again after each effect (CR 613.8c), and effects that
    /// depend on each other in a loop go by timestamp (CR 613.8b).
    ///
    /// An Aura that has lost its abilities still gives control, since it
    /// loses them only in layer 6 (CR 613.6).
    fn controllers_in_layer_2(&self) -> Vec<(ObjectId, PlayerId)> {
        let on_battlefield = |id: ObjectId|
            self.objects.get(id).filter(|o| o.zone.is_battlefield());
        let mut waiting: Vec<Control> = self.continuous_effects.control_changing()
            .filter(|e| e.duration_is_live(self))
            .filter_map(|e| {
                let (target, gives_to) = match e.kind {
                    ContinuousEffectKind::AttachedControl =>
                        (on_battlefield(e.source)?.attached_to?, GivesTo::ControllerOf(e.source)),
                    ContinuousEffectKind::ControlTarget { target, player } => {
                        if !self.can_receive_control(player) { return None; }
                        (target, GivesTo::Player(player))
                    }
                    _ => return None,
                };
                on_battlefield(target)?;
                Some(Control { target, gives_to })
            })
            .collect();
        // Who controls what so far. A permanent starts under the player it
        // has with no control-changing effect at all.
        let mut so_far: Vec<(ObjectId, PlayerId)> = Vec::new();
        let controller = |so_far: &[(ObjectId, PlayerId)], id: ObjectId| -> PlayerId {
            so_far.iter().find(|(i, _)| *i == id).map(|&(_, p)| p).unwrap_or_else(|| {
                let o = self.objects.get(id).expect("on the battlefield");
                o.base_controller.unwrap_or(o.controller)
            })
        };
        while !waiting.is_empty() {
            let result = |e: &Control| match e.gives_to {
                GivesTo::Player(p) => p,
                GivesTo::ControllerOf(source) => controller(&so_far, source),
            };
            let depends_on = |a: usize, b: usize| matches!(waiting[a].gives_to,
                GivesTo::ControllerOf(source) if waiting[b].target == source
                    && result(&waiting[b]) != controller(&so_far, source));
            // Everything each one waits for, directly or not.
            let waits_for: Vec<Vec<bool>> = (0..waiting.len()).map(|i| {
                let mut reached = vec![false; waiting.len()];
                let mut open = vec![i];
                while let Some(a) = open.pop() {
                    for b in 0..waiting.len() {
                        if depends_on(a, b) && !reached[b] {
                            reached[b] = true;
                            open.push(b);
                        }
                    }
                }
                reached
            }).collect();
            // The first in timestamp order that waits for nothing, or only
            // for effects that wait for it in turn.
            let next = (0..waiting.len())
                .find(|&i| (0..waiting.len()).all(|b| !waits_for[i][b] || waits_for[b][i]))
                .expect("a dependency that never ends is a loop");
            let gives = result(&waiting[next]);
            let Control { target, .. } = waiting.remove(next);
            match so_far.iter_mut().find(|(id, _)| *id == target) {
                Some(entry) => entry.1 = gives,
                None => so_far.push((target, gives)),
            }
        }
        so_far
    }
}
