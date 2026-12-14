//! Showing and animating monster models.
//!
//! Each [`Monster`] gets its model's cycles as children, one visible at a
//! time. Instances share immutable morph meshes and own their playback weights;
//! lighting and texture animation live on their materials.

use crate::game::world::bidden::{Cycle, Played};
use std::time::Duration;

use super::surfaces::ActorLight;
use bevy::camera::visibility::NoAutoAabb;
use bevy::mesh::morph::{MeshMorphWeights, MorphWeights};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::time::Stopwatch;

use avian3d::prelude::LinearVelocity;

use super::environment::LightingSample;
use crate::content::monster::MonsterModel;
use crate::game::world::navigation::Walker;
use crate::game::world::population::Monster;
use crate::presentation::screen_art::visible_if;

/// The cycle a dying monster plays.
const DIE: &str = "DIE";

/// Seconds into its first cycle a monster starts at. Retail starts each
/// idle at a random frame; here it varies by actor.
fn first_phase(actor: Entity) -> f32 {
    (actor.to_bits() % 97) as f32 * 0.37
}

/// Optional visual content retained while its model loads and plays. It is
/// never used to size an actor's gameplay body.
#[derive(Component, Debug)]
pub struct MonsterVisual(pub Handle<MonsterModel>);

pub fn request_monster_visuals(
    mut commands: Commands,
    actors: Query<(Entity, &Monster), Without<MonsterVisual>>,
    content: If<Res<crate::game::data::Catalogs>>,
    assets: Res<AssetServer>,
) {
    let catalog = &content.species;
    for (entity, monster) in &actors {
        let kind = &catalog[monster.species];
        let model = assets.load(crate::content::paths::monster(&kind.model));
        commands.entity(entity).insert(MonsterVisual(model));
    }
}

/// The playback of one actor's built model.
#[derive(Component, Debug)]
pub struct MonsterPlayback {
    /// The cycle shown, and how long it has played.
    playing: Option<(String, Stopwatch)>,
}

#[derive(Component, Debug)]
pub struct ModelCycle(String);

pub fn build_monster_instances(
    mut commands: Commands,
    actors: Query<(Entity, &Monster, &MonsterVisual, Option<&Walker>, Option<&Children>)>,
    built: Query<(), With<MonsterPlayback>>,
    models: Res<Assets<MonsterModel>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    for (actor, monster, visual, walker, children) in &actors {
        if children.is_some_and(|children| children.iter().any(|child| built.contains(child))) {
            continue;
        }
        let Some(model) = models.get(&visual.0) else { continue };
        // Retail models face -Z; after the Z mirror that is +Z, so turn them
        // to face the actor's forward (-Z). Feet are at the model's origin.
        let model_root = commands
            .spawn((
                MonsterPlayback { playing: None },
                Transform {
                    translation: Vec3::NEG_Y * walker.map_or(0.0, Walker::float_height),
                    rotation: Quat::from_rotation_y(std::f32::consts::PI),
                    scale: Vec3::splat(monster.body.scale),
                },
                Visibility::default(),
                ChildOf(actor),
            ))
            .id();
        let mut instances = HashMap::new();
        for (name, cycle) in &model.cycles {
            let cycle_root = commands
                .spawn((
                    ModelCycle(name.clone()),
                    MorphWeights::new(
                        vec![0.0; cycle.frame_count],
                        cycle.parts.first().map(|p| p.mesh.clone()),
                    )
                    .expect("loader validated morph count"),
                    Transform::default(),
                    Visibility::Hidden,
                    ChildOf(model_root),
                ))
                .id();
            for part in &cycle.parts {
                let Some(surface) =
                    part.surface.lit_instance(actor, &mut instances, &mut materials)
                else {
                    continue;
                };
                commands.spawn((
                    Mesh3d(part.mesh.clone()),
                    MeshMorphWeights::Reference(cycle_root),
                    part.bounds,
                    NoAutoAabb,
                    surface,
                    ChildOf(cycle_root),
                ));
            }
        }
        commands.entity(actor).insert((
            LightingSample::monster(),
            ActorLight::default(),
            Visibility::default(),
        ));
    }
}

/// The cycle an actor should be playing: its death, which plays once and stays
/// on its last frame; otherwise WALK while moving and IDLE when still.
fn wanted_cycle(
    vitals: &crate::game::characters::Vitals,
    velocity: Option<&LinearVelocity>,
) -> &'static str {
    if vitals.is_dead() {
        DIE
    } else if velocity.is_some_and(|v| v.0.with_y(0.0).length() > 0.3) {
        "WALK"
    } else {
        "IDLE"
    }
}

/// Show each actor's wanted cycle at its current frame. A different cycle
/// restarts playback; the same one continues it. A cycle the game asked for
/// plays once, and the game is told when it has been played out.
pub fn animate_monsters(
    mut commands: Commands,
    time: Res<Time<Virtual>>,
    actors: Query<(
        (Entity, &crate::game::characters::Vitals, Option<&Cycle>),
        &MonsterVisual,
        Option<&LinearVelocity>,
        &Children,
    )>,
    models: Res<Assets<MonsterModel>>,
    mut roots: Query<(&mut MonsterPlayback, &Children)>,
    mut cycles: Query<(&ModelCycle, &mut MorphWeights, &mut Visibility)>,
) {
    let delta = time.delta();
    let model_assets_changed = models.is_changed();
    for ((actor, vitals, asked), visual, velocity, roots_of_actor) in &actors {
        let mut built = roots.iter_many_mut(roots_of_actor.iter()).matched();
        let Some((mut playback, children)) = built.fetch_next() else { continue };
        let Some(model) = models.get(&visual.0) else { continue };
        // What the game asked for, unless the actor has died or its model
        // has no such cycle, which is over as soon as asked.
        let requested = asked.filter(|_| !vitals.is_dead()).map(|cycle| cycle.name.as_str());
        let asked = requested.and_then(|name| model.cycles.get(name).map(|cycle| (name, cycle)));
        if requested.is_some() && asked.is_none() {
            commands.trigger(Played { body: actor });
        }
        let wanted = asked.map_or_else(|| wanted_cycle(vitals, velocity), |(name, _)| name);
        let once = wanted == DIE || asked.is_some();
        let current = playback.playing.as_ref().is_some_and(|(playing, _)| playing == wanted);
        let Some((name, cycle)) = asked.or_else(|| {
            model
                .cycles
                .get(wanted)
                .map(|cycle| (wanted, cycle))
                .or_else(|| model.cycles.get("IDLE").map(|cycle| ("IDLE", cycle)))
        }) else {
            continue;
        };
        // The previous tick already applied a completed one-shot's final pose.
        // Derive this from its clock rather than storing another completion flag.
        if current
            && once
            && playback.playing.as_ref().is_some_and(|(_, played)| {
                played.elapsed_secs() * cycle.frames_per_second >= cycle.frame_count as f32 - 1.0
            })
        {
            if asked.is_some() {
                commands.trigger(Played { body: actor });
            }
            continue;
        }
        if current && delta.is_zero() && !model_assets_changed && !playback.is_added() {
            continue;
        }
        if !current {
            // The first cycle starts part-way in.
            let mut played = Stopwatch::new();
            if playback.playing.is_none() {
                played.set_elapsed(Duration::from_secs_f32(first_phase(actor)));
            }
            playback.playing = Some((wanted.to_owned(), played));
        }
        let Some((_, played)) = &mut playback.playing else { continue };
        let frames = cycle.frame_count as f32;
        let elapsed = played.tick(delta).elapsed_secs() * cycle.frames_per_second;
        let frame = if once { elapsed.min(frames - 1.0) } else { elapsed % frames };
        for child in children.iter() {
            let Ok((cycle_name, mut weights, mut visibility)) = cycles.get_mut(child) else {
                continue;
            };
            let active = cycle_name.0 == name;
            visibility.set_if_neq(visible_if(active));
            if active {
                cycle.write_weights(frame, weights.weights_mut());
            }
        }
    }
}
