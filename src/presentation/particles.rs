//! A level's particle systems as the player sees them: births on their
//! emitters' schedules, each particle's motion and expiry, and its sprite.
//! The game keeps only whether each emitter emits ([`Emitter`]); retail
//! likewise counts births and moves particles in its renderer
//! (`stParticle::Update`). A spent emission limit stops births
//! (`ActivateParticle`), and the view reports it to the game, which switches
//! the emitter off (`SubmitToRenderer`).
use super::{PresentationRng, billboards::FaceCamera, environment::LevelAppearance};
use crate::{
    content::{level::LevelGeometry, particles::*},
    game::{
        party::body::PartyBody,
        world::{
            level::{LevelOwned, PlayedLevel},
            obstacles::WorldObstacles,
            particles::Emitter,
        },
    },
};
use bevy::prelude::*;
use rand::Rng;
use std::{cmp::Reverse, collections::BinaryHeap, time::Duration};

/// An emitter's births so far this visit (retail `emission_count`,
/// `last_emission_tick`).
#[derive(Component, Debug, Default)]
pub struct Emission {
    last: Option<Duration>,
    emitted: u32,
}

/// One particle of an emitter, its child.
#[derive(Component, Debug)]
#[require(Visibility)]
pub struct Particle {
    pub born: Duration,
    integrated: Duration,
    pub velocity: Vec3,
    pub flutter_angle: f32,
}

#[derive(Component)]
struct ParticleSprite;
#[derive(Resource)]
struct ParticleMesh(Handle<Mesh>);
pub(super) fn plugin(app: &mut App) {
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(Rectangle::new(1.0, 1.0));
    // Sprites inherit visibility through their particle from the emitter.
    app.register_required_components::<Emitter, Visibility>();
    app.register_required_components::<Emitter, Emission>();
    app.insert_resource(ParticleMesh(mesh)).add_systems(
        Update,
        (
            move_particles,
            // Settled before a departing level is set aside.
            emit_particles.before(crate::game::GameplaySet::LevelActivation),
            sync_sprites,
        )
            .chain(),
    );
}

fn expired(lifetime: &ParticleLifetime, age: Duration) -> bool {
    match lifetime {
        ParticleLifetime::Timed(limit) => age > *limit,
        ParticleLifetime::TextureOnce(limit) => age >= *limit,
        ParticleLifetime::TextureLoop => false,
    }
}

fn emitter_pose(config: &ParticleConfig, eye: Option<Vec3>) -> Transform {
    let mut transform = config.transform;
    if config.follows_eye {
        transform.translation += eye.unwrap_or_default();
    }
    transform
}

fn inside(bounds: &ParticleBounds, point: Vec3, pose: (Vec3, Quat)) -> bool {
    let (origin, inverse) = pose;
    let local = || inverse * (point - origin);
    match bounds {
        ParticleBounds::None => true,
        ParticleBounds::Box { minimum, maximum } => {
            let local = local();
            local.cmpge(*minimum).all() && local.cmple(*maximum).all()
        }
        ParticleBounds::Sphere { centre, radius } => local().distance(*centre) <= *radius,
    }
}

/// An emitter's authored definition, through its level.
fn config<'a>(
    definitions: &'a PlayedLevel,
    owner: &LevelOwned,
    emitter: &Emitter,
) -> Option<&'a ParticleConfig> {
    definitions.of(owner.0)?.particles.get(emitter.definition())
}

fn move_particles(
    time: Res<Time<Virtual>>,
    definitions: PlayedLevel,
    emitters: Query<(&LevelOwned, &Emitter)>,
    party: Option<Single<&avian3d::prelude::Position, With<PartyBody>>>,
    mut particles: Query<(Entity, &ChildOf, &mut Particle, &mut Transform)>,
    obstacles: WorldObstacles,
    mut commands: Commands,
) {
    let eye = party.map(|party| PartyBody::eye(*party));
    let now = time.elapsed();
    let mut resolved = bevy::ecs::entity::EntityHashMap::default();
    for (entity, parent, mut particle, mut transform) in &mut particles {
        let Some((definition, bounds_pose)) =
            resolved.entry(parent.parent()).or_insert_with(|| {
                let (owner, emitter) = emitters.get(parent.parent()).ok()?;
                Some((config(&definitions, owner, emitter), None))
            })
        else {
            continue;
        };
        let Some(config) = *definition else {
            commands.entity(entity).despawn();
            continue;
        };
        let age = now - particle.born;
        if expired(&config.lifetime, age) {
            commands.entity(entity).despawn();
            continue;
        }
        let elapsed = (now - particle.integrated).as_secs_f32();
        if elapsed != 0.0 {
            particle.integrated = now;
            particle.velocity += config.acceleration * elapsed;
        }
        let next = transform.translation + particle.velocity * elapsed;
        let blocked = config.stops_at_scenery && !obstacles.clear(transform.translation, next);
        let unbounded = matches!(config.bounds, ParticleBounds::None);
        if blocked
            || (!unbounded && {
                let pose = bounds_pose.get_or_insert_with(|| {
                    let pose = emitter_pose(config, eye);
                    (pose.translation, pose.rotation.inverse())
                });
                !inside(&config.bounds, next, *pose)
            })
        {
            commands.entity(entity).despawn();
        } else if transform.translation != next {
            transform.translation = next;
        }
    }
}

fn emit_particles(
    time: Res<Time<Virtual>>,
    definitions: PlayedLevel,
    mut emitters: Query<(Entity, &LevelOwned, &mut Emitter, &mut Emission, Option<&Children>)>,
    particles: Query<&Particle>,
    party: Option<Single<&avian3d::prelude::Position, With<PartyBody>>>,
    mut rng: ResMut<PresentationRng>,
    mut commands: Commands,
) {
    let eye = party.map(|party| PartyBody::eye(*party));
    let now = time.elapsed();
    for (entity, owner, mut emitter, mut emission, produced) in &mut emitters {
        let Some(config) = config(&definitions, owner, &emitter) else { continue };
        if !emitter.emitting() || matches!(config.emission, ParticleEmission::None) {
            emission.last = None;
            continue;
        }
        let spent = |emission: &Emission| {
            config.emission_limit != 0 && emission.emitted >= config.emission_limit
        };
        // Its births spent, it is switched off (retail `SubmitToRenderer`).
        if spent(&emission) {
            emitter.set_active(false);
            continue;
        }
        // Turned on: its schedule starts now (retail `SetActive`).
        let Some(last) = emission.last else {
            emission.last = Some(now);
            continue;
        };
        let elapsed = now - last;
        if elapsed.is_zero() || elapsed < config.interval {
            continue;
        }
        let mut pose = None;
        let due = match config.emission {
            ParticleEmission::Single => 1,
            _ => ((elapsed.as_nanos() - 1) / config.interval.as_nanos().max(1)) as u64,
        };
        let mut occupied = None;
        for _ in 0..due {
            // A spent limit stops births (retail `ActivateParticle`).
            if spent(&emission) {
                emission.last = Some(now);
                break;
            }
            let born = match config.emission {
                ParticleEmission::CatchUp { .. } => emission.last.unwrap() + config.interval,
                ParticleEmission::Single | ParticleEmission::None => now,
            };
            if expired(&config.lifetime, now - born) {
                emission.last = Some(born);
                emission.emitted += 1;
                continue;
            }
            let (count, oldest) = occupied.get_or_insert_with(|| {
                let existing =
                    produced.into_iter().flat_map(|children| children.iter()).filter_map(
                        |entity| particles.get(entity).ok().map(|p| Reverse((p.born, entity))),
                    );
                if config.replace_when_full {
                    let oldest: BinaryHeap<_> = existing.collect();
                    (oldest.len(), Some(oldest))
                } else {
                    (existing.count(), None)
                }
            });
            if *count >= config.capacity as usize {
                let Some(Reverse((_, victim))) = oldest.as_mut().and_then(BinaryHeap::pop) else {
                    emission.last = Some(now);
                    break;
                };
                commands.entity(victim).despawn();
                *count -= 1;
            }
            let transform = pose.get_or_insert_with(|| emitter_pose(config, eye));
            let rng = &mut rng.0;
            let mut velocity = match config.direction {
                ParticleDirection::Stationary => Vec3::ZERO,
                ParticleDirection::Fixed(direction) => direction,
                ParticleDirection::Forward => transform.rotation * Vec3::NEG_Z,
                ParticleDirection::Cone { yaw, pitch } => {
                    transform.rotation
                        * Quat::from_rotation_y((rng.random::<f32>() - 0.5) * yaw)
                        * Quat::from_rotation_x((rng.random::<f32>() - 0.5) * pitch)
                        * Vec3::NEG_Z
                }
                ParticleDirection::Random => Vec3::new(
                    rng.random::<f32>() - 0.5,
                    rng.random::<f32>() - 0.5,
                    rng.random::<f32>() - 0.5,
                )
                .normalize_or(Vec3::Y),
            } * match config.speed {
                ParticleSpeed::Zero => 0.0,
                ParticleSpeed::Fixed(speed) => speed,
                ParticleSpeed::Random { minimum, maximum } => {
                    minimum + (maximum - minimum) * rng.random::<f32>()
                }
            };
            let mut position = transform.translation;
            let lag = if let ParticleEmission::CatchUp { minimum, maximum } = config.emission {
                position += transform.rotation
                    * (minimum
                        + (maximum - minimum)
                            * Vec3::new(rng.random(), rng.random(), rng.random()));
                emission.last = Some(born);
                (now - born).as_secs_f32()
            } else {
                emission.last = Some(now);
                0.0
            };
            velocity += config.acceleration * lag;
            position += velocity * lag;
            let particle = commands
                .spawn((
                    Particle {
                        born,
                        integrated: now,
                        velocity,
                        flutter_angle: rng.random::<f32>() * std::f32::consts::TAU,
                    },
                    Transform::from_translation(position),
                    ChildOf(entity),
                ))
                .id();
            emission.emitted += 1;
            *count += 1;
            if let Some(oldest) = oldest {
                oldest.push(Reverse((born, particle)));
            }
        }
        // The final birth spends it in the same update (retail
        // `SubmitToRenderer` checks right after `Update`).
        if spent(&emission) {
            emitter.set_active(false);
        }
    }
}
/// A sprite is a particle's child because billboarding, flutter and size
/// must not change its physical path. Use the same render asset for its
/// initialization and all later updates, without a second hierarchy scan.
fn sync_sprites(
    time: Res<Time<Virtual>>,
    geometry: Res<Assets<LevelGeometry>>,
    levels: Query<&LevelAppearance>,
    definitions: PlayedLevel,
    emitters: Query<(&LevelOwned, &Emitter)>,
    particles: Query<(Entity, &ChildOf, &Particle, Option<&Children>)>,
    mut sprites: Query<(&MeshMaterial3d<StandardMaterial>, &mut Transform), With<ParticleSprite>>,
    mesh: Res<ParticleMesh>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut commands: Commands,
) {
    let now = time.elapsed();
    let mut emitters_visuals = bevy::ecs::entity::EntityHashMap::default();
    for (entity, parent, particle, children) in &particles {
        let inputs = emitters_visuals.entry(parent.parent()).or_insert_with(|| {
            let (owner, emitter) = emitters.get(parent.parent()).ok()?;
            let level = geometry.get(&levels.get(owner.0).ok()?.0)?;
            let visual = level.particles.get(emitter.definition())?;
            let config = config(&definitions, owner, emitter)?;
            let alpha = materials.get(&visual.material).map_or(1.0, |base| base.base_color.alpha());
            let flutter = config.flutter.and_then(|(amplitude, period)| {
                if period.is_zero() {
                    return None;
                }
                let period = period.as_secs_f32();
                let phase = (now.as_secs_f32() % period) / period * std::f32::consts::TAU;
                Some((amplitude, phase.sin()))
            });
            Some((visual, config, alpha, flutter, Vec3::splat(config.size)))
        });
        let Some((visual, config, alpha, flutter, scale)) = *inputs else { continue };
        let sprite = children.into_iter().flatten().copied().find(|&child| sprites.contains(child));
        let age = now - particle.born;
        let fade = if age.is_zero() {
            1.0
        } else {
            match config.lifetime {
                ParticleLifetime::Timed(life) => {
                    ((life.as_secs_f64() - age.as_secs_f64()) * 2.0).clamp(0.0, 1.0) as f32
                }
                _ => 1.0,
            }
        };
        let frame = visual.animation.frame_at(age.as_secs_f32());
        let texture = visual.animation.frames.get(frame);
        let alpha = alpha * fade;
        let mut offset = Vec3::ZERO;
        if let Some((amplitude, sin)) = flutter
            && particle.velocity.y < 0.0
        {
            let amount = particle.velocity.y.max(-2.0) * -0.001 * amplitude * sin;
            offset = Quat::from_rotation_y(particle.flutter_angle) * Vec3::new(amount, 0.0, 0.0);
        }
        let paint = |material: &mut StandardMaterial| {
            material.base_color.set_alpha(alpha);
            if let Some(texture) = texture {
                material.base_color_texture = Some(texture.clone());
            }
        };
        if let Some(sprite) = sprite {
            let Ok((material, mut transform)) = sprites.get_mut(sprite) else { continue };
            if transform.translation != offset || transform.scale != scale {
                transform.translation = offset;
                transform.scale = scale;
            }
            if materials.get(&material.0).is_some_and(|current| {
                current.base_color.alpha() != alpha
                    || texture.is_some_and(|t| current.base_color_texture.as_ref() != Some(t))
            }) && let Some(mut current) = materials.get_mut(&material.0)
            {
                paint(&mut current);
            }
        } else {
            let Some(mut material) = materials.get(&visual.material).cloned() else { continue };
            material.cull_mode = None;
            if material.alpha_mode == AlphaMode::Opaque {
                material.alpha_mode = AlphaMode::Blend;
            }
            paint(&mut material);
            commands.spawn((
                ParticleSprite,
                FaceCamera,
                Mesh3d(mesh.0.clone()),
                MeshMaterial3d(materials.add(material)),
                Transform::from_translation(offset).with_scale(scale),
                ChildOf(entity),
            ));
        }
    }
}
