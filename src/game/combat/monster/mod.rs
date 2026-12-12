//! Choose a monster's action at its combat moment.
//!
//! - [`conduct`]: run, withdraw, hold back, or fight on (4)
//! - [`special`]: a breath or a summoning (4, 7)
//! - [`slot`]: its spell slots, as entities (5)
//! - [`aim`]: whom a slot could be cast at, and whether it is worth it (5)
//! - [`spell`]: whether it casts, which spell and how hard (5)
//! - [`guard`]: guarding a fellow, holding back warily (4)
//! - [`close`]: reaching, closing in, withdrawing when it can strike nobody,
//!   and how far a move goes (4, 6)
//! - [`noticing`]: whether a watcher makes out someone watched (2)

pub mod aim;
pub mod close;
pub mod conduct;
pub mod guard;
pub mod noticing;
pub mod sight;
pub mod slot;
pub mod special;
pub mod spell;

use bevy::prelude::*;

use self::conduct::Conduct;
use super::action::{Acts, Attempt};
use super::{Battle, Combatants};
use crate::game::world::population::Temper;
use crate::game::{characters::Vitals, rng::GameRng};

/// A monster with no orders decides what to do with its moment.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Deliberates {
    #[event_target]
    pub monster: Entity,
}

/// Resolve conduct, special attacks, spells and ordinary actions in order.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn deliberate(
    deliberates: On<Deliberates>,
    fight: Single<Option<&Combatants>, With<Battle>>,
    bodies: Query<&Vitals>,
    monsters: Query<(
        crate::game::world::hostility::Allegiances,
        &Temper,
        &crate::game::actors::arm::Arms,
        Has<super::turn::Fleeing>,
        Has<crate::game::npcs::Embodies>,
    )>,
    mut rng: ResMut<GameRng>,
    party: Single<Entity, With<crate::game::party::roster::Party>>,
    places: crate::game::actors::Places,
    perception: aim::Perception,
    aiming: aim::Aiming,
    special: special::Specials,
    spells: spell::Spells,
    guards: guard::Guards,
    mut commands: Commands,
) -> Result {
    let monster = deliberates.monster;
    let gap = places.gap(monster, *party);
    let (standing, temper, reach, fleeing, npc) = monsters.get(monster)?;
    let (conduct, runs_on) = conduct::conduct(
        (standing.standing(), bodies.get(monster)?, temper),
        (gap, fleeing, npc),
        &mut rng,
    );
    if runs_on != fleeing {
        if runs_on {
            commands.entity(monster).insert(super::turn::Fleeing);
        } else {
            commands.entity(monster).remove::<super::turn::Fleeing>();
        }
    }
    let action = match conduct {
        Conduct::Fight => {
            let living = fight
                .map_or(&[][..], Combatants::entities)
                .iter()
                .copied()
                .filter(|&body| bodies.get(body).is_ok_and(|vitals| !vitals.is_dead()));
            let views = perception.view(monster, living);
            let closes =
                !temper.0.prefers_range && reach.longest().is_some() && !reach.reaches(gap);
            let chosen = if closes {
                None
            } else {
                special
                    .choose(monster, gap, &views, &aiming, &mut rng)
                    .or_else(|| spells.choose(monster, gap, &views, &aiming, &mut rng))
            };
            match chosen {
                Some(action) => action,
                None => guards.choose(monster, gap, &views, &mut rng)?,
            }
        }
        Conduct::Hold => Attempt::Hold,
        _ => Attempt::Retreat(conduct),
    };
    commands.trigger(Acts { actor: monster, action });
    Ok(())
}

pub fn plugin(app: &mut App) {
    // A monster's spell slots are set aside with it.
    crate::game::world::aside::follows::<slot::SlotOf>(app);
    app.add_observer(deliberate).add_systems(
        crate::game::actors::Settle,
        (special::ready, super::breath::ready, close::moves, close::charging)
            .in_set(crate::game::actors::Written),
    );
}
