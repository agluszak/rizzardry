//! A level's devices, made as it is: what each is and does, read from the
//! level's definition once.

use bevy::prelude::*;

use super::{Device, DeviceNames, DialState, DoorState, LevelState, LightActivation, Recipients};
use crate::content::items::LootTables;
use crate::content::level::{LevelDefinition, TriggerAction};
use crate::game::world::containers::Container;
use crate::game::world::fountains::Supply;
use crate::game::world::interaction::Guarded;
use crate::game::world::level::LevelOwned;

/// Make the level's devices: on their props, or standing alone at their
/// places. Every device is given an entity before any is linked.
pub fn spawn_devices(
    commands: &mut Commands,
    level: Entity,
    geometry: &LevelDefinition,
    tables: &LootTables,
    info: Option<&'static crate::content::levels::LevelInfo>,
    speaker: impl Fn(usize) -> Option<crate::game::npcs::NpcSpeaker>,
) {
    super::super::particles::spawn_emitters(commands, level, geometry);
    let mut attached = vec![None; geometry.triggers.len()];
    for (index, prop) in geometry.props.iter().enumerate() {
        let mut entity = commands.spawn(LevelOwned(level));
        let door = prop.trigger.is_some_and(|trigger| geometry.triggers[trigger].door.is_some());
        super::super::props::build_prop(&mut entity, index, prop, door);
        if let Some(trigger) = prop.trigger {
            assert!(
                attached[trigger].replace((entity.id(), prop)).is_none(),
                "a trigger belongs to one prop"
            );
        }
    }
    let devices: Vec<Entity> = attached
        .iter()
        .map(|prop| prop.map_or_else(|| commands.spawn(LevelOwned(level)).id(), |(prop, _)| prop))
        .collect();
    let normalized: Vec<_> =
        geometry.triggers.iter().map(|trigger| trigger.name.to_ascii_lowercase()).collect();
    let names = DeviceNames(normalized.iter().cloned().zip(devices.iter().copied()).collect());
    let gate = crate::game::npcs::devices::Gate::on_level(info);
    let mut state = LevelState { camera_sway: geometry.camera_sway, ..default() };
    for (index, definition) in geometry.triggers.iter().enumerate() {
        let mut device = commands.entity(devices[index]);
        device.insert(Device(index));
        if let Some(speaker) = speaker(index) {
            device.insert(speaker);
        }
        let name = &normalized[index];
        if names.0.get(name) == Some(&device.id())
            && let Some(gate) = gate(name)
        {
            device.insert(gate);
        }
        if !definition.recipients.is_empty() {
            device.insert(Recipients(definition.recipients.iter().map(|&i| devices[i]).collect()));
        }
        if let (Some((name, _)), Some(value)) = (&definition.state_change, definition.initial_state)
        {
            state.variables.entry(name.clone()).or_insert(i32::from(value));
        }
        let prop = attached[index].map(|(_, prop)| prop);
        let actions = std::iter::once(&definition.initial)
            .chain(definition.alternate.iter())
            .chain(definition.fallback.iter())
            .map(|chosen| &chosen.action);
        let (mut door, mut dial, mut fountain) = (definition.door.is_some(), false, false);
        for action in actions {
            match action {
                TriggerAction::OpenDoor | TriggerAction::ToggleDoor => door = true,
                TriggerAction::Dial => dial = true,
                TriggerAction::Fountain(_) => fountain = true,
                _ => {}
            }
        }
        if door {
            let locked = definition.door.is_some_and(|d| d.locked);
            device.insert(DoorState { open: false, locked });
        }
        if dial {
            let variable = definition.state_change.as_ref().map(|(name, _)| name);
            // A dial's slots each have a variable of their own, the first
            // set.
            if let (Some(name), Some(prop)) = (variable, prop) {
                for position in 0..prop.slots.len() {
                    let made = state.variables.entry(name.numbered(position));
                    made.or_insert(i32::from(position == 0));
                }
            }
            device.insert(DialState::default());
        }
        if fountain {
            device.insert(Supply::default());
        }
        if let Some(name) = &definition.loot_table {
            let table = tables.0.iter().position(|t| t.name.eq_ignore_ascii_case(name));
            // Retail itself has two containers naming tables that do not
            // exist (camp's AWAYCAMPCHEST, Rapax's CONSTABLE CHEST); they
            // hold nothing rather than failing their levels.
            if table.is_none() {
                warn!("trigger {}: no loot table {name}; it holds nothing", definition.name);
            }
            device.insert(Container(table));
        }
        if let Some(lock) = definition.lock {
            device.insert(Guarded::new(lock));
        }
        if definition.place.is_some() {
            state.walk_volumes.push(device.id());
        }
    }
    commands.entity(level).insert((state, LightActivation::default(), names));
}
