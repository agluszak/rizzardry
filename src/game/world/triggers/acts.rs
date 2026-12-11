//! What a device's use does, one act each (retail `Trigger::RunAction`).
//! An act that comes off is [`Committed`]; one that does not declines, and
//! the player hears that nothing happened.

use bevy::prelude::*;

use super::walk::{ActiveDamageZone, WalkVolume};
use super::{
    Activate, Committed, Device, DialState, Doing, DoorState, LevelState, LightActivation,
    PartyMove, PendingPartyMove, Reach, Recipients, TriggerEffect, TriggerState,
};
use crate::content::level::{Animation, Arrival, StateChange};
use crate::game::rng::GameRng;
use crate::game::world::level::LevelOwned;
use crate::game::world::level::OwnedDefinitions;
use crate::game::world::particles::Emitter;
use crate::game::world::props::{Prop, PropMotion};

pub(super) fn idle(
    In((device, doing, play_sound)): In<(Entity, Doing, bool)>,
    devices: Query<(&Device, &LevelOwned, Option<&Reach>)>,
    definitions: OwnedDefinitions,
    mut effects: MessageWriter<TriggerEffect>,
) {
    if play_sound
        && let Ok((device, owner, reach)) = devices.get(device)
        && let Ok(definition) = device.authored(owner, &definitions)
        && let Some(sound) = &definition.sound
    {
        let at = definition.place.or(reach.map(|reach| reach.0));
        effects.write(TriggerEffect::Sound { path: sound.path.clone(), volume: sound.volume, at });
    }
    doing.decline(&mut effects);
}

/// It answers, without committing.
pub(super) fn sway(
    In((device, doing)): In<(Entity, Doing)>,
    owners: Query<&LevelOwned>,
    mut levels: Query<&mut LevelState>,
) {
    if let Ok(mut level) = owners.get(device).and_then(|owner| levels.get_mut(owner.0)) {
        level.camera_sway = doing.by.source() > 0;
    }
}

/// A place that hurts starts hurting; a device that is not a place does
/// nothing more.
pub(super) fn zone(
    In((device, doing)): In<(Entity, Doing)>,
    places: Query<(), With<WalkVolume>>,
    mut commands: Commands,
) {
    if places.contains(device) {
        commands.entity(device).insert(ActiveDamageZone::new());
    }
    commands.trigger(Committed { device, doing });
}

/// The dial moves on a slot, back to the first after the last, and the
/// numbered variable of the slot it left is cleared and the next one's
/// set.
pub(super) fn dial(
    In((device, doing)): In<(Entity, Doing)>,
    mut dials: Query<(&Device, &Prop, &mut DialState, &mut PropMotion, &LevelOwned)>,
    definitions: OwnedDefinitions,
    mut levels: Query<&mut LevelState>,
    mut effects: MessageWriter<TriggerEffect>,
    mut commands: Commands,
) {
    let Ok((device_def, prop, mut dial, mut motion, owner)) = dials.get_mut(device) else {
        return doing.decline(&mut effects);
    };
    let Some(model) = prop.model(owner, &definitions) else {
        return doing.decline(&mut effects);
    };
    let old = dial.position;
    let slots = &model.slots;
    let next = if slots.len() < 3 {
        0
    } else {
        let next = (old + 1) % (slots.len() - 1);
        motion.frame = f32::from(slots[next]);
        motion.target = f32::from(slots[next + 1]);
        next
    };
    if old != next {
        dial.position = next;
    }
    if let Ok(definition) = device_def.authored(owner, &definitions)
        && let Some((name, _)) = &definition.state_change
        && let Ok(mut level) = levels.get_mut(owner.0)
    {
        level.set_variable(&name.numbered(old), false);
        level.set_variable(&name.numbered(next), true);
    }
    commands.trigger(Committed { device, doing });
}

/// A locked door says so; one moving, or already as asked, does nothing.
pub(super) fn door(
    In((device, doing, open_only)): In<(Entity, Doing, bool)>,
    mut doors: Query<(&Prop, &LevelOwned, &mut DoorState, &mut PropMotion, &mut TriggerState)>,
    definitions: OwnedDefinitions,
    mut effects: MessageWriter<TriggerEffect>,
    mut commands: Commands,
) {
    let Ok((prop, owner, mut door, mut motion, mut state)) = doors.get_mut(device) else {
        return doing.decline(&mut effects);
    };
    if door.locked {
        effects.write(TriggerEffect::Locked);
        return doing.decline(&mut effects);
    }
    let open = open_only || !door.open;
    if motion.frame != motion.target || door.open == open {
        return doing.decline(&mut effects);
    }
    door.open = open;
    motion.target = if open {
        prop.model(owner, &definitions).map_or(0.0, |p| p.last_frame() as f32)
    } else {
        0.0
    };
    state.awaits_animation = true;
    commands.trigger(Committed { device, doing });
}

/// The prop plays; a door's prop playing opens or shuts it.
pub(in crate::game::world) fn animate(
    In((device, doing, animation)): In<(Entity, Doing, Animation)>,
    mut props: Query<(
        &Prop,
        &LevelOwned,
        &mut PropMotion,
        &mut TriggerState,
        Option<&mut DoorState>,
    )>,
    definitions: OwnedDefinitions,
    mut effects: MessageWriter<TriggerEffect>,
    mut commands: Commands,
) {
    let Ok((prop, owner, motion, mut state, door)) = props.get_mut(device) else {
        return doing.decline(&mut effects);
    };
    let Some(model) = prop.model(owner, &definitions) else {
        return doing.decline(&mut effects);
    };
    PropMotion::activate(motion, model, animation);
    if let Some(mut door) = door {
        door.open = !door.open;
    }
    state.awaits_animation = true;
    commands.trigger(Committed { device, doing });
}

/// The recipients run, a link deeper, with the source passed on.
pub(super) fn relay(
    In((device, doing, source)): In<(Entity, Doing, i32)>,
    recipients: Query<&Recipients>,
    mut effects: MessageWriter<TriggerEffect>,
    mut commands: Commands,
) {
    let Ok(Recipients(linked)) = recipients.get(device) else {
        return doing.decline(&mut effects);
    };
    for &recipient in linked {
        commands.trigger(Activate { device: recipient, by: doing.by.linked(source) });
    }
    commands.trigger(Committed { device, doing });
}

/// The recipients are switched on, off, or over.
pub(super) fn set_devices(
    In((device, doing, change)): In<(Entity, Doing, StateChange)>,
    recipients: Query<&Recipients>,
    mut states: Query<&mut TriggerState>,
    mut effects: MessageWriter<TriggerEffect>,
    mut commands: Commands,
) {
    let Ok(Recipients(linked)) = recipients.get(device) else {
        return doing.decline(&mut effects);
    };
    for &recipient in linked {
        if let Ok(mut state) = states.get_mut(recipient) {
            let on = change.apply(state.on);
            if state.on != on {
                state.on = on;
            }
        }
    }
    commands.trigger(Committed { device, doing });
}

pub(super) fn lights(
    In((device, doing, sources, change)): In<(Entity, Doing, Vec<(String, bool)>, StateChange)>,
    owners: Query<&LevelOwned>,
    mut levels: Query<&mut LightActivation>,
    mut effects: MessageWriter<TriggerEffect>,
    mut commands: Commands,
) {
    let level = owners.get(device).and_then(|owner| levels.get_mut(owner.0));
    let (Ok(mut lights), false) = (level, sources.is_empty()) else {
        return doing.decline(&mut effects);
    };
    for (name, initial) in sources {
        let next = change.apply(lights.light_enabled(&name, initial));
        lights.lights.insert(name.to_uppercase(), next);
    }
    commands.trigger(Committed { device, doing });
}

pub(super) fn particles(
    In((device, doing, sources, change)): In<(Entity, Doing, Vec<usize>, StateChange)>,
    owners: Query<&LevelOwned>,
    mut emitters: Query<(&mut Emitter, &LevelOwned)>,
    mut effects: MessageWriter<TriggerEffect>,
    mut commands: Commands,
) -> Result {
    let &LevelOwned(level) = owners.get(device)?;
    let mut any = false;
    for (mut emitter, owner) in &mut emitters {
        if owner.0 == level && sources.contains(&emitter.definition()) {
            let on = change.apply(emitter.emitting());
            emitter.set_active(on);
            any = true;
        }
    }
    if !any {
        doing.decline(&mut effects);
        return Ok(());
    }
    commands.trigger(Committed { device, doing });
    Ok(())
}

pub(super) fn ambient_sounds(
    In((device, doing, names, change)): In<(Entity, Doing, Vec<String>, StateChange)>,
    owners: Query<&LevelOwned>,
    mut levels: Query<&mut LevelState>,
    mut effects: MessageWriter<TriggerEffect>,
    mut commands: Commands,
) {
    let level = owners.get(device).and_then(|owner| levels.get_mut(owner.0));
    let (Ok(mut level), false) = (level, names.is_empty()) else {
        return doing.decline(&mut effects);
    };
    for name in names {
        let next = change.apply(level.ambient_sound_enabled(&name));
        level.ambient_sounds.insert(name.to_uppercase(), next);
    }
    commands.trigger(Committed { device, doing });
}

/// The party is to be moved, once the devices are done.
pub(super) fn move_party(
    In((device, doing, movement)): In<(Entity, Doing, PartyMove)>,
    owners: Query<&LevelOwned>,
    mut commands: Commands,
) -> Result {
    let &LevelOwned(level) = owners.get(device)?;
    commands.entity(level).insert(PendingPartyMove(movement));
    commands.trigger(Committed { device, doing });
    Ok(())
}

/// One of several places, chosen as it runs. The original takes the wall
/// clock's remainder; the game's random numbers stand in.
pub(super) fn random_teleport(
    In((device, doing, arrivals)): In<(Entity, Doing, Vec<Arrival>)>,
    owners: Query<&LevelOwned>,
    mut rng: ResMut<GameRng>,
    mut effects: MessageWriter<TriggerEffect>,
    mut commands: Commands,
) {
    let (Ok(&LevelOwned(level)), false) = (owners.get(device), arrivals.is_empty()) else {
        return doing.decline(&mut effects);
    };
    let arrival = arrivals[rng.below(arrivals.len() as u32) as usize].clone();
    commands.entity(level).insert(PendingPartyMove(PartyMove::Teleport(arrival)));
    commands.trigger(Committed { device, doing });
}
