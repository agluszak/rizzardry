//! Usable level props: doors, lids, levers and lifts that move along their
//! authored paths.

use bevy::prelude::*;

use avian3d::prelude::*;

use super::level::LevelOwned;
use super::navigation::links::DoorLink;
use crate::content::level::{Animation, CollisionMesh, PropModel};

/// A placed prop. Its parts are children carrying [`PropPart`]; what it is
/// comes from its level; only the moving frame and target are state.
#[derive(Component, Debug)]
pub struct Prop {
    /// Its place among the level's props (`LevelDefinition::props`), which
    /// identifies it within the level.
    pub definition: usize,
}

/// One rigid part of a placed prop.
#[derive(Component, Debug)]
pub struct PropPart {
    /// Its place among its prop's parts (`PropModel::parts`).
    pub part: usize,
}

impl Prop {
    /// Its authored model, from its level's definition.
    pub fn model<'a>(
        &self,
        owner: &LevelOwned,
        definitions: &'a super::level::PlayedLevel,
    ) -> Option<&'a PropModel> {
        definitions.of(owner.0)?.props.get(self.definition)
    }
}

/// A solid collider of a collision mesh, cleaned up with `extra` flags.
pub fn trimesh(
    mesh: &CollisionMesh,
    extra: TrimeshFlags,
) -> Result<Collider, impl std::fmt::Debug> {
    Collider::try_trimesh_with_config(
        mesh.vertices.clone(),
        mesh.triangles.clone(),
        TrimeshFlags::MERGE_DUPLICATE_VERTICES | TrimeshFlags::DELETE_DEGENERATE_TRIANGLES | extra,
    )
}

/// Make `entity` the level's prop number `index`, at rest at its first frame, with its
/// moving parts and their colliders; a door also gets its doorway, from its
/// closed shape (each part at its first pose), for walkers' links while it
/// is open.
pub fn build_prop(entity: &mut EntityCommands, index: usize, prop: &PropModel, door: bool) {
    entity.insert((
        Name::new(prop.name.clone()),
        Prop { definition: index },
        PropMotion { last: prop.last_frame() as f32, ..default() },
        Transform::default(),
    ));
    let mut bounds: Option<(Vec3, Vec3)> = None;
    entity.with_children(|parts| {
        for (part_index, part) in prop.parts.iter().enumerate() {
            let at = part.keys.first().copied().unwrap_or(part.transform);
            if door {
                for &vertex in &part.collision.vertices {
                    let p = at.transform_point(vertex);
                    bounds = Some(bounds.map_or((p, p), |(min, max)| (min.min(p), max.max(p))));
                }
            }
            let mut part_entity = parts.spawn((PropPart { part: part_index }, at));
            // Only a camera-facing walk-through sprite has no fixed shape.
            if prop.face_camera && !prop.collidable {
                continue;
            }
            let collider = match trimesh(&part.collision, TrimeshFlags::empty()) {
                Ok(collider) => collider,
                Err(error) if prop.collidable => {
                    panic!("solid prop {} has no collider: {error:?}", prop.name)
                }
                Err(error) => {
                    warn!("walk-through prop {} has no collider: {error:?}", prop.name);
                    continue;
                }
            };
            // Parts with a path can move (doors, lifts).
            let body = if part.keys.is_empty() { RigidBody::Static } else { RigidBody::Kinematic };
            part_entity.insert((body, collider));
            // Props the party walks through can still be used; they are not
            // scenery that blocks sight or items.
            if prop.collidable {
                part_entity.insert(super::obstacles::scenery());
            } else {
                part_entity.insert(Sensor);
            }
        }
    });
    if let Some((min, max)) = bounds {
        entity.insert(DoorLink::from_bounds(min, max));
    }
}

/// Where a prop is along its path and where it is heading.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct PropMotion {
    pub frame: f32,
    pub target: f32,
    pub last: f32,
}

impl PropMotion {
    pub fn is_moving(&self) -> bool {
        self.frame != self.target
    }

    pub fn activate(mut motion: Mut<Self>, prop: &PropModel, animation: Animation) {
        let playing = motion.is_moving();
        let last = motion.last;
        match animation {
            Animation::Toggle if playing => motion.target = motion.frame,
            Animation::Toggle | Animation::Start if !playing => {
                if prop.wraps {
                    motion.frame = 0.0;
                    motion.target = last;
                } else {
                    motion.target = if motion.frame >= last { 0.0 } else { last };
                }
            }
            Animation::Stop if playing => motion.target = motion.frame,
            _ => {}
        }
    }
}

/// The pose at a fractional `frame` along `keys`.
pub fn pose(keys: &[Transform], frame: f32) -> Transform {
    let last = keys.len() - 1;
    let frame = frame.clamp(0.0, last as f32);
    let index = frame as usize;
    let t = frame - index as f32;
    if index >= last || t == 0.0 {
        return keys[index.min(last)];
    }
    let (a, b) = (keys[index], keys[index + 1]);
    Transform {
        translation: a.translation.lerp(b.translation, t),
        rotation: a.rotation.slerp(b.rotation, t),
        scale: a.scale.lerp(b.scale, t),
    }
}

/// Move props toward their target frame on the simulation step, carrying
/// their parts (and the parts' colliders) along the authored paths.
pub(super) fn animate_props(
    time: Res<Time>,
    mut props: Query<(&Prop, &LevelOwned, &mut PropMotion, &Children)>,
    definitions: super::level::PlayedLevel,
    mut parts: Query<(&PropPart, &mut Transform)>,
) {
    let seconds = time.delta_secs();
    if seconds == 0.0 {
        return;
    }
    for (prop, owner, mut motion, children) in &mut props {
        if !motion.is_moving() {
            continue;
        }
        let Some(model) = prop.model(owner, &definitions) else { continue };
        let step = model.frames_per_second * seconds;
        let frame = if motion.target > motion.frame {
            (motion.frame + step).min(motion.target)
        } else {
            (motion.frame - step).max(motion.target)
        };
        if frame != motion.frame {
            motion.frame = frame;
        }
        for child in children {
            if let Ok((part, mut transform)) = parts.get_mut(*child) {
                let keys = &model.parts[part.part].keys;
                if !keys.is_empty() {
                    transform.set_if_neq(pose(keys, frame));
                }
            }
        }
    }
}
