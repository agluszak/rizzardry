//! Places the party walks into: entering one sets its device going, and one
//! that hurts hurts whoever stays in it.

use avian3d::prelude::Position;
use bevy::prelude::*;

use super::{Activate, By, Device, HurtParty, LevelState};
use crate::content::items::Dice;
use crate::game::party::body::PartyBody;
use crate::game::world::level::{InPlay, PlayedLevel};

/// How often a place that hurts hurts (retail `Trigger::Run` action 0x23's
/// half-second pulses).
const DAMAGE_ZONE_PERIOD: f32 = 0.5;
/// What it hurts each living member by (retail `TriggerTimedEvent`, 0x23).
const DAMAGE_ZONE_DICE: Dice = Dice { count: 1, sides: 6, base: 2 };

/// A place hurting whoever stays in it, until the party leaves.
#[derive(Component, Debug)]
pub(crate) struct ActiveDamageZone(Timer);

impl ActiveDamageZone {
    pub(super) fn new() -> Self {
        Self(Timer::from_seconds(DAMAGE_ZONE_PERIOD, TimerMode::Repeating))
    }
}

/// The party's eye this step against the last: places it has entered set
/// their devices going, in the level's order; places that hurt hurt while
/// it stays and stop once it leaves.
pub(crate) fn walk(
    time: Res<Time>,
    party: Single<&Position, With<PartyBody>>,
    level: Single<(Entity, &mut LevelState), With<InPlay>>,
    levels: PlayedLevel,
    volumes: Query<&Device>,
    mut zones: Query<&mut ActiveDamageZone>,
    mut commands: Commands,
) {
    let (entity, mut level) = level.into_inner();
    let Some(definition) = levels.of(entity) else { return };
    let eye = PartyBody::eye(*party);
    let previous = level.previous_eye;
    if previous != Some(eye) {
        level.previous_eye = Some(eye);
    }
    for &device in &level.walk_volumes {
        let Ok(volume) = volumes.get(device) else { continue };
        let place = volume.in_definition(definition).expect("a walking trigger has a definition");
        let centre = place.place.expect("a walking trigger has a place");
        let within = |eye: Vec3| (place.range.0..place.range.1).contains(&eye.distance(centre));
        let inside = within(eye);
        if let Ok(mut zone) = zones.get_mut(device) {
            if !inside {
                commands.entity(device).remove::<ActiveDamageZone>();
            } else if zone.0.tick(time.delta()).just_finished() {
                commands.trigger(HurtParty(DAMAGE_ZONE_DICE));
            }
        }
        if inside && previous.is_some_and(|eye| !within(eye)) {
            commands.trigger(Activate { device, by: By::Walking });
        }
    }
}
