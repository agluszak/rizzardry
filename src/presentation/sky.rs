//! The sky camera: it sits at the sky world's origin and turns with the
//! party camera, so the sky has no parallax (Whizzardry `world.cpp`). It
//! draws first and clears the frame; the party camera draws the level over
//! it.

use bevy::camera::visibility::RenderLayers;
use bevy::math::Affine2;
use bevy::prelude::*;

use crate::content::level::LevelGeometry;
use crate::game::time::GameClock;
use crate::game::world::level::Level;
use crate::presentation::billboards::FaceCamera;
use crate::presentation::party_view::PartyCamera;

#[derive(Component, Debug)]
pub struct SkyCamera;

pub fn follow_with_sky_camera(
    mut commands: Commands,
    party: Single<(Entity, &Projection), (With<PartyCamera>, Without<SkyCamera>)>,
    mut transforms: ParamSet<(
        bevy::transform::helper::TransformHelper,
        Query<(&mut Transform, &mut Projection), With<SkyCamera>>,
    )>,
) {
    let (party, party_projection) = *party;
    // Read the current local hierarchy before engine propagation, not last
    // frame's GlobalTransform. The sky then propagates in the same engine pass.
    let Ok(current) = transforms.p0().compute_global_transform(party) else { return };
    let rotation = current.rotation();
    let mut sky = transforms.p1();
    match sky.single_mut() {
        Ok((mut transform, mut projection)) => {
            if transform.rotation != rotation {
                transform.rotation = rotation;
            }
            let mut next = party_projection.clone();
            if let Some(perspective) = super::water_view::perspective_mut(&mut next) {
                perspective.near = 0.1;
                perspective.far = 10_000.0;
            }
            if projection.get_clip_from_view() != next.get_clip_from_view() {
                *projection = next;
            }
        }
        Err(_) => {
            let mut projection = party_projection.clone();
            if let Some(perspective) = super::water_view::perspective_mut(&mut projection) {
                perspective.near = 0.1;
                perspective.far = 10_000.0;
            }
            commands.spawn((
                Name::new("Sky camera"),
                SkyCamera,
                Camera3d::default(),
                Camera { order: -1, ..default() },
                projection,
                Transform::from_rotation(rotation),
                RenderLayers::layer(SKY_LAYER),
            ));
        }
    }
}

/// Retail gives every `CloudsN` prop one shared material: brightness
/// `b = 1 - |t - noon| / noon`, alpha `0.75 b + 0.25`, and textures
/// scrolling along U at 0.002 per second.
#[derive(Component, Debug)]
pub struct Cloud;

pub fn shade_clouds(
    time: Res<Time<Virtual>>,
    clock: Res<GameClock>,
    clouds: Query<&MeshMaterial3d<StandardMaterial>, With<Cloud>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    const NOON_MS: f32 = (crate::game::time::DAY_MS / 2) as f32;
    let t = clock.time_of_day() as f32;
    let brightness = 1.0 - (t - NOON_MS).abs() / NOON_MS;
    let offset = (time.elapsed_secs() * 0.002).fract();
    let colour = Color::linear_rgba(brightness, brightness, brightness, 0.75 * brightness + 0.25);
    let uv = Affine2::from_translation(Vec2::new(offset, 0.0));
    for material in &clouds {
        if let Some(mut material) = materials.get_mut(&material.0) {
            material.base_color = colour;
            material.uv_transform = uv;
        }
    }
}

/// A sky body's authored position, and which one it is.
#[derive(Component, Debug)]
pub struct Celestial {
    pub sun: bool,
    pub authored: Vec3,
}

/// Move the Sun by day and the Moon by night around the midpoint of their
/// authored positions (Whizzardry `AdvanceEnvironmentTime`); the body not
/// in the sky waits at the centre.
pub fn orbit_sun_and_moon(clock: Res<GameClock>, mut bodies: Query<(&Celestial, &mut Transform)>) {
    let (mut sun, mut moon) = (None, None);
    for (body, _) in &bodies {
        if body.sun { sun = Some(body.authored) } else { moon = Some(body.authored) }
    }
    let (Some(sun), Some(moon)) = (sun, moon) else { return };
    let centre = (sun + moon) / 2.0;
    let radius = sun.distance(moon) / 2.0;
    let millis = clock.time_of_day();
    let t = millis as f32;
    let day = (crate::game::time::DAWN_MS + 1..=crate::game::time::DUSK_MS).contains(&millis);
    use crate::game::time::{DAWN_MS, DAY_MS, DUSK_MS};
    let degrees = if day {
        (t - DAWN_MS as f32) * 80.0 * 1.634e-8
    } else if t <= DAWN_MS as f32 {
        (t + (DAY_MS - DUSK_MS) as f32) * 80.0 * 3.968e-8
    } else {
        (t - DUSK_MS as f32) * 80.0 * 3.968e-8
    };
    // A rotation about Z keeps its sense under the Z mirror.
    let orbit = centre + Quat::from_rotation_z((degrees - 40.0).to_radians()) * Vec3::Y * radius;
    for (body, transform) in &mut bodies {
        transform
            .map_unchanged(|transform| &mut transform.translation)
            .set_if_neq(if body.sun == day { orbit } else { centre });
    }
}

/// Optional sky content belongs to presentation, including its loading lifetime.
#[derive(Component, Debug)]
pub struct LevelSky(Handle<LevelGeometry>);

#[derive(Component)]
struct SkyRoot {
    _geometry: Handle<LevelGeometry>,
}

/// Request an active level's sky as it becomes active; [`build_sky`] waits
/// for it.
pub fn request_skies(
    add: On<Add<Level>>,
    mut commands: Commands,
    levels: Query<&Level>,
    assets: Res<AssetServer>,
) -> Result {
    let level = levels.get(add.entity)?;
    let sky = level
        .info
        .and_then(crate::content::levels::LevelInfo::sky_path)
        .map(|path| assets.load(crate::content::paths::retail(&path)));
    if let Some(sky) = sky {
        commands.entity(add.entity).insert(LevelSky(sky));
    }
    Ok(())
}

/// The render layer sky worlds are drawn on, by their own camera.
pub const SKY_LAYER: usize = 1;

/// Build the level's sky world under its root, on the sky's render layer,
/// once it has loaded. Cosmetic: the level is played without waiting.
pub fn build_sky(
    mut commands: Commands,
    levels: Query<(Entity, &LevelSky)>,
    geometry: Res<Assets<LevelGeometry>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    for (root, level) in &levels {
        let Some(sky) = geometry.get(&level.0) else { continue };
        commands.entity(root).remove::<LevelSky>();
        info!("sky ready: {} parts, {} props", sky.parts.len(), sky.props.len());
        let layer = RenderLayers::layer(SKY_LAYER);
        let sky_root = commands
            .spawn((
                Name::new("Sky"),
                SkyRoot { _geometry: level.0.clone() },
                Transform::default(),
                Visibility::default(),
                ChildOf(root),
            ))
            .id();
        for part in &sky.parts {
            commands.spawn((
                Mesh3d(part.mesh.clone()),
                part.surface.render(),
                layer.clone(),
                ChildOf(sky_root),
            ));
        }
        for prop in &sky.props {
            let name = prop.name.to_lowercase();
            let cloud = name.starts_with("clouds");
            let celestial = match name.as_str() {
                "sun" => Some(true),
                "moon" => Some(false),
                _ => None,
            };
            for part in &prop.parts {
                let part_entity = commands
                    .spawn((
                        Name::new(prop.name.clone()),
                        part.transform,
                        Visibility::default(),
                        ChildOf(sky_root),
                    ))
                    .id();
                if prop.face_camera {
                    commands.entity(part_entity).insert(FaceCamera);
                }
                if let Some(sun) = celestial {
                    commands
                        .entity(part_entity)
                        .insert(Celestial { sun, authored: part.transform.translation });
                }
                for mesh in &part.meshes {
                    let mut entity = commands.spawn((
                        Mesh3d(mesh.mesh.clone()),
                        layer.clone(),
                        ChildOf(part_entity),
                    ));
                    if cloud {
                        // Clouds share retail's animated cloud material; keep
                        // each one's texture.
                        let texture = materials
                            .get(&mesh.surface.material)
                            .and_then(|m| m.base_color_texture.clone());
                        let material = materials.add(StandardMaterial {
                            base_color_texture: texture,
                            unlit: true,
                            double_sided: true,
                            cull_mode: None,
                            alpha_mode: AlphaMode::Blend,
                            ..default()
                        });
                        entity.insert((
                            MeshMaterial3d(material),
                            mesh.surface.animation.clone(),
                            Cloud,
                        ));
                    } else {
                        entity.insert(mesh.surface.render());
                    }
                }
            }
        }
    }
}
