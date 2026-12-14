//! Walking into positioned triggers, and moving the party where triggers
//! send it: teleports, travel and camera paths.

use avian3d::prelude::*;
use bevy::prelude::*;

use super::body::PartyBody;
use crate::content::level::Arrival;
use crate::game::world::level::{InPlay, PlayedLevel, Travel, ask_travel};
use crate::game::world::props::pose;
use crate::game::world::triggers::{LevelState, PartyMove};

/// The party's eye flying along a camera path; input and physics wait
/// until it lands (retail `UpdateCameraPathState`).
#[derive(Component, Debug)]
#[require(RigidBodyDisabled)]
pub struct PathFlight {
    path: usize,
    frame: f32,
}

/// Teleport the party within the level, travel to another level's entrance,
/// or start flying it along a camera path.
pub fn move_party(
    mut commands: Commands,
    party: Single<(Entity, &mut PartyBody, &mut Position, &mut Transform, Has<PathFlight>)>,
    levels: Single<(Entity, &mut LevelState, &PartyMove), With<InPlay>>,
    level: PlayedLevel,
    mut travel: MessageWriter<Travel>,
) {
    let (origin, mut state, pending) = levels.into_inner();
    commands.entity(origin).remove::<PartyMove>();
    let (entity, mut body, mut position, mut transform, flying) = party.into_inner();
    match pending {
        PartyMove::Teleport(Arrival::Here { eye, yaw }) => {
            // Same-level destinations place the eye at the trigger, unprobed.
            body.stand(&mut position, &mut transform, *eye, *yaw);
            info!("teleport to {eye:.2}");
            state.arrive(*eye);
        }
        PartyMove::Teleport(Arrival::Entrance { entrance, ask: false }) => {
            travel.write(Travel { entrance: entrance.clone() });
        }
        // Retail asks first; until answered the party stays where it is.
        PartyMove::Teleport(Arrival::Entrance { entrance, ask: true }) => {
            let entrance = entrance.clone();
            commands.queue(move |world: &mut World| {
                ask_travel(world, origin, entrance);
            });
        }
        // Retail ignores starting a path that is already playing; the eye
        // flying through its trigger runs it again.
        PartyMove::Fly(_) if flying => {}
        PartyMove::Fly(path) => {
            let path = *path;
            let camera =
                &level.of(origin).expect("camera path belongs to the played level").camera_paths
                    [path];
            info!("flying camera path {}", camera.name);
            commands.entity(entity).insert(PathFlight { path, frame: 0.0 });
        }
    }
}

/// Carry the flying party along its path at the path's keys per second,
/// looking where the path looks; land it at the end.
pub fn fly_party(
    mut commands: Commands,
    time: Res<Time>,
    level: PlayedLevel,
    party: Single<(
        Entity,
        &mut PathFlight,
        &mut PartyBody,
        &mut Position,
        &mut Transform,
        &mut LinearVelocity,
    )>,
) {
    let (entity, mut flight, mut body, mut position, mut transform, mut velocity) =
        party.into_inner();
    let path =
        &level.definition().expect("flight belongs to the played level").camera_paths[flight.path];
    let last = (path.keys.len() - 1) as f32;
    flight.frame = (flight.frame + path.keys_per_second * time.delta_secs()).min(last);
    let key = pose(&path.keys, flight.frame);
    (body.yaw, body.pitch, _) = key.rotation.to_euler(EulerRot::YXZ);
    let centre = PartyBody::centre(key.translation);
    position.reborrow().map_unchanged(|position| &mut position.0).set_if_neq(centre);
    transform.reborrow().map_unchanged(|transform| &mut transform.translation).set_if_neq(centre);
    velocity.reborrow().map_unchanged(|velocity| &mut velocity.0).set_if_neq(Vec3::ZERO);
    if flight.frame >= last {
        body.pitch = 0.0;
        commands.entity(entity).remove_with_requires::<PathFlight>();
    }
}
