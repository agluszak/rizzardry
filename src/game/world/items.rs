//! Items lying in the world. Each is an item entity with a position under its
//! level, until the party takes it (retail `W8WorldItem`, `ItemManager.cpp`).

use bevy::prelude::*;

use crate::content::items::{ItemCatalog, ItemDefinition, ItemId, QuantityKind};
use crate::content::level::ItemPlacement;
use crate::game::items::{Bag, Give, Hidden, Items, Lying, Place, Put, Throw, make, roll_amount};
use crate::game::party::roster::Party;
use crate::game::rng::GameRng;

/// Lay an item at a point of a level, unseen if it is hidden.
pub fn lay(commands: &mut Commands, level: Entity, (at, hidden): (Vec3, bool), item: Entity) {
    commands.trigger(Put { item, at: Place::Ground { level, at } });
    if hidden {
        commands.entity(item).insert(Hidden);
    }
}

/// The Bag of Items that holds what a monster leaves when it is more than
/// one item (retail `DropMonsterLoot`'s default container).
const BAG_OF_ITEMS: ItemId = ItemId(0x23c);

/// Lay what a monster left where it fell (retail `DropMonsterLoot`): one
/// item by itself, several in a Bag of Items. Retail settles them on the
/// ground; they rest a quarter metre above the monster's feet, as dropped
/// items do.
pub fn drop_loot(
    commands: &mut Commands,
    level: Entity,
    feet: Vec3,
    found: &[ItemId],
    (catalog, rng): (&ItemCatalog, &mut GameRng),
) {
    if !found.is_empty() {
        info!("loot: {} item(s) at {feet:.1}", found.len());
    }
    let at = (feet + Vec3::Y * CLEARANCE, false);
    let mut rolled = |commands: &mut Commands, id: ItemId| {
        let definition = &catalog[id];
        make(commands, definition, roll_amount(definition, rng, false), false)
    };
    match found {
        [] => {}
        &[id] => {
            let item = rolled(commands, id);
            lay(commands, level, at, item);
        }
        _ => {
            let bag = make(commands, &catalog[BAG_OF_ITEMS], 1, false);
            lay(commands, level, at, bag);
            for &id in found {
                let item = rolled(commands, id);
                commands.trigger(Put { item, at: Place::Container(bag) });
            }
        }
    }
}

/// Retail takes an item from at most this far from the eye
/// (`PickNearestItemUnderCursor(..., 5000.0)`), in metres.
pub const REACH: f32 = 10.0;

/// The item an authored placement describes, lying where it was placed: a
/// bag of the kind that holds things is placed empty.
pub fn place_item(
    commands: &mut Commands,
    level: Entity,
    placement: &ItemPlacement,
    definition: &ItemDefinition,
) {
    let amount = match definition.quantity {
        QuantityKind::None => 1,
        QuantityKind::Stack => placement.stack,
        _ => placement.uses,
    };
    let item = make(commands, definition, u16::from(amount), placement.identified);
    lay(commands, level, (placement.position, placement.hidden), item);
}

/// Item gestures carry the player's order. The item and hand are checked
/// after each gesture commits, not predicted in a second inventory.
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub enum ItemGesture {
    Take(Entity),
    Drop(Dir3),
}

pub fn handle_gestures(mut requests: MessageReader<ItemGesture>, mut commands: Commands) {
    for &gesture in requests.read() {
        commands.run_system_cached_with(handle_gesture, gesture);
    }
}

fn handle_gesture(
    In(gesture): In<ItemGesture>,
    freedom: crate::game::freedom::Freedom,
    party: Single<(Entity, &avian3d::prelude::Position), With<Party>>,
    held: Items,
    lying: Query<(super::ActorPose, Has<Bag>), (With<Lying>, Without<Hidden>)>,
    obstacles: super::obstacles::WorldObstacles,
    mut commands: Commands,
) {
    if !freedom.free() {
        return;
    }
    let (party, position) = *party;
    let eye = crate::game::party::body::PartyBody::eye(position);
    match gesture {
        ItemGesture::Take(item) if held.held(party).is_none() => {
            let Ok((at, bag)) = lying.get(item) else { return };
            if eye.distance(at.translation()) > REACH {
                return;
            }
            if !bag {
                commands.trigger(Put { item, at: Place::Hand });
            } else if held.stowed(item).is_empty() {
                commands.entity(item).despawn();
            } else {
                for &inside in held.stowed(item) {
                    commands.trigger(Give { told: true, ..Give::to_pool(inside) });
                }
            }
        }
        ItemGesture::Drop(aim) if held.held(party).is_some() => {
            if let Some(ground) = landing(eye, aim, &obstacles) {
                commands.trigger(Throw { at: ground + Vec3::Y * CLEARANCE });
            }
        }
        _ => {}
    }
}

/// The ground a throw from `eye` along `aim` comes down on, if any.
fn landing(eye: Vec3, aim: Dir3, obstacles: &super::obstacles::WorldObstacles) -> Option<Vec3> {
    let reach = obstacles.first_hit(eye, aim, THROW).map_or(THROW, |hit| hit.distance);
    let above = eye + aim * (reach - CLEARANCE).max(0.0);
    let ground = obstacles.first_hit(above, Dir3::NEG_Y, 100.0)?;
    Some(above - Vec3::Y * ground.distance)
}

/// Retail throws a dropped item at most 2500 units, stops it 125 short of
/// what it hits, and rests it 125 above the ground below (`DropHeldItem`).
const THROW: f32 = 5.0;
/// How far above the ground an item rests.
pub const CLEARANCE: f32 = 0.25;
