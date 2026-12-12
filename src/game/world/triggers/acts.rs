//! Changes to a device's prop and controls.

use super::{
    Committed, Device, DialState, Doing, DoorState, LevelState, TriggerEffect, TriggerState,
};
use crate::content::level::Animation;
use crate::game::world::level::{LevelOwned, PlayedLevel};
use crate::game::world::props::{Prop, PropMotion};
use bevy::prelude::*;

/// The dial moves on a slot, back to the first after the last, and the
/// numbered variable of the slot it left is cleared and the next one's
/// set.
pub(super) fn dial(
    In((device, doing)): In<(Entity, Doing)>,
    mut dials: Query<(&Device, &Prop, &mut DialState, &mut PropMotion, &LevelOwned)>,
    definitions: PlayedLevel,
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

#[derive(Clone, Copy)]
pub(in crate::game::world) enum Motion {
    Door { open_only: bool },
    Animate(Animation),
}

/// Change the same prop and door state whether it was used as a door or
/// asked to play its animation.
pub(in crate::game::world) fn move_prop(
    In((device, doing, action)): In<(Entity, Doing, Motion)>,
    mut props: Query<(
        &Prop,
        &LevelOwned,
        &mut PropMotion,
        &mut TriggerState,
        Option<&mut DoorState>,
    )>,
    definitions: PlayedLevel,
    mut effects: MessageWriter<TriggerEffect>,
    mut commands: Commands,
) {
    let Ok((prop, owner, mut motion, mut state, mut door)) = props.get_mut(device) else {
        return doing.decline(&mut effects);
    };
    let model = prop.model(owner, &definitions);
    match action {
        Motion::Door { open_only } => {
            let Some(door) = door.as_deref_mut() else { return doing.decline(&mut effects) };
            if door.locked {
                effects.write(TriggerEffect::Locked);
                return doing.decline(&mut effects);
            }
            let open = open_only || !door.open;
            if motion.frame != motion.target || door.open == open {
                return doing.decline(&mut effects);
            }
            door.open = open;
            motion.target = if open { model.map_or(0.0, |p| p.last_frame() as f32) } else { 0.0 };
        }
        Motion::Animate(animation) => {
            let Some(model) = model else { return doing.decline(&mut effects) };
            PropMotion::activate(motion, model, animation);
            if let Some(mut door) = door {
                door.open = !door.open;
            }
        }
    }
    state.awaits_animation = true;
    commands.trigger(Committed { device, doing });
}
