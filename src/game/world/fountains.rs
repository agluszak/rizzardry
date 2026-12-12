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

use super::triggers::{Committed, Doing, TriggerEffect};

/// What a fountain has left to give, and where it stands.
#[derive(Component, Debug)]
pub(crate) struct Supply {
    at: Option<Vec3>,
    used: Option<Uses>,
}

impl Supply {
    pub(crate) fn at(at: Option<Vec3>) -> Self {
        Self { at, used: None }
    }
}

#[derive(Debug)]
struct Uses {
    left: Option<u32>,
    refills_at: Option<u64>,
}

/// What a fountain gives, as one of its device's uses: the party drinks,
/// unless it has run dry.
pub(super) fn drink(
    In((device, doing, water)): In<(Entity, Doing, Fountain)>,
    mut fountains: Query<&mut Supply>,
    clock: Res<GameClock>,
    roster: Single<&PartyRoster>,
    bodies: Query<&Vitals>,
    mut outcomes: MessageWriter<TriggerEffect>,
    mut commands: Commands,
) -> Result {
    let mut supply = fountains.get_mut(device)?;
    let now = clock.ms;
    if supply
        .used
        .as_ref()
        .is_some_and(|s| s.left == Some(0) && !s.refills_at.is_some_and(|at| at <= now))
    {
        doing.decline(&mut outcomes);
        return Ok(());
    }
    let used = supply.used.get_or_insert(Uses { left: water.uses, refills_at: None });
    if used.refills_at.is_some_and(|at| at <= now) {
        *used = Uses { left: water.uses, refills_at: None };
    }
    if let Some(left) = &mut used.left {
        if *left == 0 {
            doing.decline(&mut outcomes);
            return Ok(());
        }
        *left -= 1;
        if used.refills_at.is_none() {
            used.refills_at = water.refills_after.map(|after| now + after);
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
    outcomes.write(TriggerEffect::FountainUsed { at: supply.at });
    commands.trigger(Committed { device, doing });
    Ok(())
}
