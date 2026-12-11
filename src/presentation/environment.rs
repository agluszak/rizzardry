//! Fog, clear colour and sky light from the level environment and the time
//! of day.

use avian3d::prelude::{SpatialQuery, SpatialQueryFilter};
use bevy::prelude::*;

use crate::content::level::LevelGeometry;
use crate::game::time::GameClock;
use bevy::asset::LoadState;

use crate::game::actors::Laid;
use crate::game::party::body::PartyBody;
use crate::game::world::level::{Destination, Level, LevelEntities};
use crate::game::world::props::Prop;
use crate::game::world::props::PropPart;
use crate::presentation::billboards::FaceCamera;
use crate::presentation::party_view::PartyCamera;

/// The party's torch, as every lit view reads it: the Light spell's
/// [`spell_light`] at the party's eye.
#[derive(bevy::ecs::system::SystemParam)]
pub struct PartyTorch<'w, 's> {
    party: Option<Single<'w, 's, (Entity, &'static avian3d::prelude::Position), With<PartyBody>>>,
    laid: Laid<'w, 's>,
}

impl PartyTorch<'_, '_> {
    pub fn light(&self) -> Option<crate::content::level::PointLightSource> {
        let &(party, at) = self.party.as_deref()?;
        let light = self.laid.get(party, crate::content::spells::SpellId::LIGHT)?;
        Some(spell_light(PartyBody::eye(at), light))
    }
}

/// The sky's light on a level now, by the time of day's phase.
pub(super) fn sky_now(level: &LevelGeometry, clock: &GameClock) -> Vec3 {
    level.environment.as_ref().map_or(Vec3::ZERO, |e| e.sky_light(clock.phase()))
}

/// Retail camera light: warm, 4000 retail units, twice adjusted power plus two.
fn spell_light(
    eye: Vec3,
    effect: crate::game::actors::Enchantment,
) -> crate::content::level::PointLightSource {
    let amount = effect.adjusted(effect.power) * 2;
    crate::content::level::PointLightSource {
        name: String::new(),
        runtime: true,
        enabled: true,
        position: eye,
        colour: Vec3::new(1.0, 0.85, 0.39) * (amount as f32 + 2.0),
        range: 4000.0 / crate::content::UNITS_PER_METRE,
    }
}

/// Current fixed lighting sampled for actor materials. Meshes own no
/// rest-pose point-light term; this calculation also needs no signed inverse.
pub(super) fn actor_light(
    lighting: &crate::content::level::LevelLighting,
    state: Option<&crate::game::world::triggers::LightActivation>,
    at: Vec3,
) -> Vec3 {
    lighting.offset
        + lighting
            .lights
            .iter()
            .filter(|light| {
                state.map_or(light.enabled, |state| state.light_enabled(&light.name, light.enabled))
            })
            .map(|light| light.at(at))
            .sum::<Vec3>()
}

/// Presentation owns the optional render payload for an active level.
#[derive(Component, Debug)]
pub struct LevelAppearance(pub Handle<LevelGeometry>);

/// Keep the same appearance handle from preparation through play.
pub fn request_appearance(
    mut commands: Commands,
    levels: Query<(Entity, AnyOf<(&Destination, &Level)>), Without<LevelAppearance>>,
    assets: Res<AssetServer>,
) {
    for (entity, (entry, level)) in &levels {
        let path = level.map(|level| &level.path).or_else(|| entry.map(|entry| &entry.level.path));
        if let Some(path) = path {
            commands
                .entity(entity)
                .insert(LevelAppearance(assets.load(crate::content::paths::retail(path))));
        }
    }
}

/// The render inputs applied to this camera. A replacement camera needs its
/// own fog setup even when the level and daylight phase have not changed.
#[derive(Component)]
pub struct AppliedEnvironment(AssetId<LevelGeometry>, u8);

/// Apply the environment when the level or the time-of-day phase changes:
/// linear fog toward the phase's fog colour (which is also the clear
/// colour), the far clip at the view distance, and vertex colours relit
/// with the phase's sky light.
pub fn apply_environment(
    clock: Res<GameClock>,
    level: Single<Ref<LevelAppearance>, With<Level>>,
    geometry: Res<Assets<LevelGeometry>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut clear: ResMut<ClearColor>,
    camera: Single<(Entity, &mut Projection, Option<&AppliedEnvironment>), With<PartyCamera>>,
    mut commands: Commands,
) {
    let Some(level_geometry) = geometry.get(&level.0) else { return };
    let (camera, mut projection, applied) = camera.into_inner();
    let phase = clock.phase();
    if applied.is_some_and(|applied| applied.0 == level.0.id() && applied.1 == phase)
        && !level.is_changed()
        && !geometry.is_changed()
    {
        return;
    }
    commands.entity(camera).insert(AppliedEnvironment(level.0.id(), phase));
    let Some(environment) = &level_geometry.environment else {
        commands.entity(camera).remove::<DistanceFog>();
        return;
    };

    let fog = environment.fog_colours[phase as usize];
    clear.0 = Color::srgb(fog.x, fog.y, fog.z);
    let far = environment.view_distance;
    if let Some(perspective) = super::water_view::perspective_mut(&mut projection) {
        perspective.far = far;
    }
    if environment.fog_enabled {
        commands.entity(camera).insert(DistanceFog {
            color: Color::srgb(fog.x, fog.y, fog.z),
            falloff: FogFalloff::Linear {
                start: far * environment.fog_range.0,
                end: far * environment.fog_range.1,
            },
            ..default()
        });
    } else {
        commands.entity(camera).remove::<DistanceFog>();
    }

    let sky = environment.sky_light(phase);
    for part in level_geometry.parts.iter().chain(
        level_geometry.props.iter().flat_map(|prop| &prop.parts).flat_map(|part| &part.meshes),
    ) {
        if let Some(mut mesh) = meshes.get_mut(&part.mesh) {
            mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, part.lighting.colours(sky));
        }
    }
}

/// The level's meshes have been attached.
#[derive(Component, Debug)]
pub struct LevelVisuals;

/// Give an active level its looks: the static geometry under its root, each
/// prop part's meshes under the part, and sprites turning to the view.
pub fn attach_level_visuals(
    mut commands: Commands,
    levels: Query<
        (Entity, &LevelAppearance, Option<&LevelEntities>),
        (With<Level>, Without<LevelVisuals>),
    >,
    geometry: Res<Assets<LevelGeometry>>,
    source_materials: Res<Assets<StandardMaterial>>,
    mut materials: ResMut<Assets<super::lighting::SceneMaterial>>,
    lights: Res<super::lighting::SceneLights>,
    assets: Res<AssetServer>,
    props: Query<(&Prop, &Children)>,
    parts: Query<&PropPart>,
) {
    for (root, level, children) in &levels {
        let Some(geometry) = geometry.get(&level.0) else {
            if let Some(LoadState::Failed(error)) = assets.get_load_state(&level.0) {
                panic!("the level's appearance failed to load: {error}");
            }
            continue;
        };
        // Do not mark a partially attached scene complete while material
        // definitions are still arriving; retry attachment as one operation.
        if geometry
            .parts
            .iter()
            .chain(geometry.props.iter().flat_map(|prop| &prop.parts).flat_map(|part| &part.meshes))
            .any(|part| source_materials.get(&part.surface.material).is_none())
        {
            continue;
        }
        commands.entity(root).insert((LevelVisuals, Visibility::default()));
        let mut instances = bevy::platform::collections::HashMap::new();
        for part in &geometry.parts {
            if let Some(surface) = part.surface.dynamic_instance(
                true,
                &lights.0,
                &mut instances,
                &source_materials,
                &mut materials,
            ) {
                commands.spawn((Mesh3d(part.mesh.clone()), surface, ChildOf(root)));
            }
        }
        for &child in children.into_iter().flat_map(LevelEntities::entities) {
            let Ok((prop, prop_parts)) = props.get(child) else { continue };
            let Some(model) = geometry.props.get(prop.definition) else { continue };
            commands.entity(child).insert(Visibility::default());
            for &entity in prop_parts {
                let Some(part) = parts.get(entity).ok().and_then(|p| model.parts.get(p.part))
                else {
                    continue;
                };
                commands.entity(entity).insert(Visibility::default());
                // Gameplay owns the part's authored pose, including rotation.
                // Billboard only its visual child, cancelling that rotation.
                let visual = if model.face_camera {
                    commands
                        .spawn((
                            FaceCamera,
                            Transform::default(),
                            Visibility::default(),
                            ChildOf(entity),
                        ))
                        .id()
                } else {
                    entity
                };
                for mesh in &part.meshes {
                    if let Some(surface) = mesh.surface.dynamic_instance(
                        false,
                        &lights.0,
                        &mut instances,
                        &source_materials,
                        &mut materials,
                    ) {
                        commands.spawn((Mesh3d(mesh.mesh.clone()), surface, ChildOf(visual)));
                    }
                }
            }
        }
    }
}

/// Sky fades for monsters, and switches immediately for lying items.
#[derive(Component)]
pub(crate) struct LightingSample {
    monster: bool,
    sky: f32,
    at: Option<(Vec3, f32, Vec3)>,
}

impl LightingSample {
    pub fn monster() -> Self {
        Self { monster: true, sky: 0.75, at: None }
    }

    pub fn item() -> Self {
        Self { monster: false, sky: 0.0, at: None }
    }
}

pub(super) fn light_models(
    time: Res<Time>,
    clock: Res<GameClock>,
    torch: PartyTorch,
    hover: Res<super::hover::Hover>,
    level: Single<
        (Entity, &LevelAppearance, Option<Ref<crate::game::world::triggers::LightActivation>>),
        With<crate::game::world::level::InPlay>,
    >,
    geometry: Res<Assets<LevelGeometry>>,
    spatial: SpatialQuery,
    mut models: Query<(
        Entity,
        &GlobalTransform,
        &mut LightingSample,
        &mut super::surfaces::ActorLight,
    )>,
) {
    let (root, appearance, state) = level.into_inner();
    let Some(level) = geometry.get(&appearance.0) else { return };
    let sky = sky_now(level, &clock);
    let torch = torch.light();
    // Lying items pulse green when hovered (retail: 30 steps at 50ms).
    let phase = (time.elapsed_secs() / 1.5).fract();
    let pulse = 0.25 + 0.75 * (1.0 - (2.0 * phase - 1.0).abs());
    for (entity, transform, mut sample, mut light) in &mut models {
        let at = transform.translation();
        let (target, fixed) = match sample.at {
            Some((pos, sky, fixed))
                if pos == at
                    && !geometry.is_changed()
                    && !state.as_ref().is_some_and(|s| s.is_changed()) =>
            {
                (sky, fixed)
            }
            _ => {
                let target = if sunlit(&spatial, root, level, at) {
                    if sample.monster { 0.75 } else { 1.0 }
                } else {
                    0.0
                };
                let fixed = actor_light(&level.lighting, state.as_deref(), at);
                sample.at = Some((at, target, fixed));
                (target, fixed)
            }
        };
        let highlight = if sample.monster {
            let step = 2.0 * time.delta_secs();
            sample.sky += (target - sample.sky).clamp(-step, step);
            Vec3::ZERO
        } else {
            sample.sky = target;
            if hover.entity() == Some(entity) { Vec3::Y * pulse } else { Vec3::ZERO }
        };
        light.set_if_neq(super::surfaces::ActorLight {
            sky: sky * sample.sky,
            fixed: fixed + highlight + torch.as_ref().map_or(Vec3::ZERO, |light| light.at(at)),
        });
    }
}
/// Whether the level's `SUN` light is in sight from `at`, past the level's
/// own geometry. A level without one has no sunlight.
fn sunlit(spatial: &SpatialQuery, level_entity: Entity, level: &LevelGeometry, at: Vec3) -> bool {
    level.lighting.sun.is_some_and(|sun| {
        let Ok(direction) = Dir3::new(sun - at) else { return true };
        spatial
            .cast_ray_predicate(
                at,
                direction,
                at.distance(sun),
                true,
                &SpatialQueryFilter::default(),
                &|hit| hit == level_entity,
            )
            .is_none()
    })
}
