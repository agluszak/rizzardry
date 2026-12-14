//! Showing items lying in the world: their models turning in place, lit as
//! retail lights them (`ActivateItem`, `W8Item::UpdateAnimation`).

use super::environment::LightingSample;
use super::surfaces::ActorLight;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;

use crate::content::items::ItemModel;
use crate::game::items::{Hidden, Items, Lying};

/// Retail turns a lying item a sixteenth of a turn every 50 ms (the main
/// screen's world update); here it turns smoothly at that rate.
const TURN_PER_SECOND: f32 = std::f32::consts::PI / 16.0 / 0.05;

/// The shown model of a lying item.
#[derive(Component, Debug)]
pub struct ItemShown(Handle<ItemModel>);

/// Start loading each visible item's model; a model that fails to load
/// shows retail's question mark.
pub fn show_world_items(
    mut commands: Commands,
    lying: Query<(Entity, Option<&ItemShown>), (With<Lying>, Without<Hidden>)>,
    items: Items,
    _content: If<Res<crate::game::data::Catalogs>>,
    assets: Res<AssetServer>,
) {
    for (entity, shown) in &lying {
        let model = match shown {
            None => items.definition(entity).map(|d| d.model.as_str()),
            Some(shown) if assets.get_load_state(&shown.0).is_some_and(|s| s.is_failed()) => {
                Some("data/items3d/questionmark.itm")
            }
            Some(_) => None,
        };
        if let Some(model) = model {
            commands
                .entity(entity)
                .insert(ItemShown(assets.load(crate::content::paths::retail(model))));
        }
    }
}

/// An item taken up, or thrown into hiding, is no longer shown in the world:
/// its model and its light go.
pub(super) fn hide_taken_items(
    taken: On<Remove<Lying>>,
    visuals: Query<(), With<ItemVisual>>,
    children: Query<&Children>,
    mut commands: Commands,
) {
    let item = taken.entity;
    for visual in children.get(item).into_iter().flat_map(|children| children.iter()) {
        if visuals.contains(visual) {
            commands.entity(visual).try_despawn();
        }
    }
    commands.entity(item).try_remove::<(ItemShown, LightingSample, ActorLight, Visibility)>();
}

/// Cosmetic pose belongs to the visual child, never the world-placement root.
#[derive(Component, Debug)]
pub struct ItemVisual;

pub(super) fn build_world_items(
    mut commands: Commands,
    items: Query<(Entity, &ItemShown, Option<&Children>), With<Lying>>,
    visuals: Query<(), With<ItemVisual>>,
    models: Res<Assets<ItemModel>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    for (entity, shown, children) in &items {
        if children.is_some_and(|children| children.iter().any(|child| visuals.contains(child))) {
            continue;
        }
        let Some(model) = models.get(&shown.0) else { continue };
        commands.entity(entity).insert((
            Visibility::default(),
            LightingSample::item(),
            ActorLight::default(),
        ));
        let root = commands
            .spawn((
                ItemVisual,
                Transform::from_rotation(Quat::from_rotation_y(
                    ((entity.to_bits() % 360) as f32).to_radians(),
                )),
                Visibility::default(),
                ChildOf(entity),
            ))
            .id();
        let mut instances = HashMap::new();
        for part in &model.parts {
            let Some(surface) = part.surface.lit_instance(entity, &mut instances, &mut materials)
            else {
                continue;
            };
            commands.spawn((Mesh3d(part.mesh.clone()), surface, ChildOf(root)));
        }
    }
}

pub fn turn_world_items(time: Res<Time>, mut items: Query<&mut Transform, With<ItemVisual>>) {
    for mut transform in &mut items {
        transform.rotate_y(-TURN_PER_SECOND * time.delta_secs());
    }
}
