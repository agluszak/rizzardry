//! A fountain owns its supply. Drinking releases a deed; healing and cleansing
//! are ordinary effects, settled by the same rules as spells.

use bevy::prelude::*;

use crate::content::level::{Fountain, Restores};
use crate::game::characters::Vitals;
use crate::game::hits::definitions::Rows;
use crate::game::hits::effects::Strike;
use crate::game::magic::Strength;
use crate::game::party::roster::PartyRoster;
use crate::game::time::GameClock;

use super::triggers::{Doing, TriggerEffect};

/// A limited fountain's current batch, starting with its first drink.
#[derive(Component, Debug, Default)]
pub(crate) struct Supply {
    batch: Option<Batch>,
}

#[derive(Debug)]
struct Batch {
    left: Option<u32>,
    refills_at: Option<u64>,
}

/// What a fountain gives, as one of its device's uses: the party drinks,
/// unless it has run dry.
pub(super) fn drink(
    In((device, doing, water, at)): In<(Entity, Doing, Fountain, Option<Vec3>)>,
    mut fountains: Query<&mut Supply>,
    clock: Res<GameClock>,
    roster: Single<&PartyRoster>,
    bodies: Query<&Vitals>,
    mut outcomes: MessageWriter<TriggerEffect>,
    mut commands: Commands,
) -> Result {
    let mut supply = fountains.get_mut(device)?;
    if supply.batch.as_ref().and_then(|b| b.refills_at).is_some_and(|at| at <= clock.ms) {
        supply.batch = None;
    }
    let batch = supply.batch.get_or_insert(Batch { left: water.uses, refills_at: None });
    if let Some(left) = &mut batch.left {
        if *left == 0 {
            doing.decline(&mut outcomes);
            return Ok(());
        }
        *left -= 1;
        if batch.refills_at.is_none() {
            batch.refills_at = water.refills_after.map(|after| clock.ms + after);
        }
    }
    let power = match water.restores {
        Restores::Restoration if water.amount > 7 => 1,
        Restores::Restoration => water.amount,
        _ => 0,
    };
    let value = if water.restores == Restores::Restoration { power } else { water.amount };
    let strike =
        Strike::new(Rows::Fountain(water.restores, value), Strength { power, ..default() }, None);
    let drinkers = roster
        .iter()
        .filter(|&entity| bodies.get(entity).is_ok_and(|body| !body.is_dead()))
        .collect();
    commands.queue(move |world: &mut World| {
        crate::game::hits::resolve(world, strike, drinkers).map(drop)
    });
    outcomes.write(TriggerEffect::FountainUsed { at });
    super::triggers::commit(&mut commands, device, doing);
    Ok(())
}
