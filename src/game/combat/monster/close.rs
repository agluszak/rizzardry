//! Moving in a fight (`docs/rules/monsters.md` section 6): how far one moves
//! in an action, whether it charges, where a flight heads and when a walk to
//! strike has arrived.

use bevy::prelude::*;

use crate::content::species::Reach;

/// Metres per unit of a species' `combat_move_range` (retail `SetUpMonsterTurn`).
pub const METRES_PER_MOVE_RANGE: f32 = 20.0;

/// Stop this far inside an attack's reach (retail `Combat.cpp:2486-2551`).
const ARRIVAL_MARGIN: f32 = 0.3;

/// A monster moves by its stride, half again on a charge, modified by
/// Haste or Slow (retail `SetUpMonsterTurn`).
pub fn distance(stride: f32, haste: f32, slowed: bool, charge: bool) -> f32 {
    let budget = if charge { stride * 1.5 } else { stride };
    if haste > 0.0 {
        budget + stride * haste
    } else if slowed {
        budget * 0.5
    } else {
        budget
    }
}

/// Whether it has reached its target: its reach less 0.3 m covers the gap.
pub fn arrived(reach: Reach, gap: f32) -> bool {
    gap <= reach.metres() - ARRIVAL_MARGIN
}

/// Whether a walker `gap` from its foe still needs to close to attack range.
pub fn needs_approach(walks: bool, reach: Reach, gap: f32) -> bool {
    walks && !arrived(reach, gap)
}

/// Where a monster running from the party heads: straight away from the
/// party's eye over the ground, as far as its move takes it.
pub fn withdraws_to(feet: Vec3, party_eye: Vec3, metres: f32) -> Vec3 {
    let away = (feet - party_eye).with_y(0.0).normalize_or(Vec3::X);
    feet + away * metres
}
