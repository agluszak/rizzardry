//! How a monster decides (`docs/rules/monsters.md`). Each decision is a
//! function of the monster's body, of the plain data of its kind (its
//! temper, its special attack, its spells) and of what it makes out
//! ([`sight::Sight`]); one that rolls takes the random-number generator; none
//! changes anything. [`deliberate`], the observer of [`Deliberates`], begins a
//! deliberation, whose steps decide in the order of section 4, each saying
//! which comes next by an event;
//! the observers of [`super::turn`], [`super::engage`] and
//! [`super::round_end`] make happen what they decide.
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

/// How far the party is from the monster deliberating, at its moment.
#[derive(Component, Clone, Copy, Debug)]
pub struct PartyGap(pub f32);

/// Whether the monster closes in rather than consider its special attack or
/// a spell: it prefers blows, has some, and none reaches the party.
#[derive(Component, Clone, Copy, Debug)]
pub struct ClosesIn(pub bool);

/// A monster deliberates at its moment, considering the fight's combatants,
/// with the party as far off as it is and its eyes making it out or not.
/// It views each living combatant, and the deliberation is begun; once its
/// conduct is known, it goes on. Each step decides the next; what it comes
/// to is an action ([`super::action`]), and it is gone.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn deliberate(
    deliberates: On<Deliberates>,
    fight: Single<Option<&Combatants>, With<Battle>>,
    bodies: Query<&Vitals>,
    monsters: Query<(
        &crate::game::world::hostility::Standing,
        &Temper,
        &crate::game::actors::arm::Furthest,
        Has<super::turn::Fleeing>,
        Has<crate::game::npcs::Embodies>,
    )>,
    mut rng: ResMut<GameRng>,
    party: Single<Entity, With<crate::game::party::roster::Party>>,
    places: crate::game::actors::Places,
    perception: aim::Perception,
    mut commands: Commands,
) -> Result {
    let monster = deliberates.monster;
    let gap = places.gap(monster, *party);
    let (standing, temper, reach, fleeing, npc) = monsters.get(monster)?;
    let (conduct, runs_on) =
        conduct::conduct((standing, bodies.get(monster)?, temper), (gap, fleeing, npc), &mut rng);
    if runs_on != fleeing {
        if runs_on {
            commands.entity(monster).insert(super::turn::Fleeing);
        } else {
            commands.entity(monster).remove::<super::turn::Fleeing>();
        }
    }
    if conduct == Conduct::Fight {
        let living = fight
            .map_or(&[][..], Combatants::entities)
            .iter()
            .copied()
            .filter(|&body| bodies.get(body).is_ok_and(|vitals| !vitals.is_dead()));
        let views = perception.view(monster, living);
        let closes = !temper.0.prefers_range && reach.0.is_some() && !reach.reaches(gap);
        let deliberation =
            commands.spawn((PartyGap(gap), aim::Considers(monster), views, ClosesIn(closes))).id();
        commands.trigger(special::WeighsSpecial { deliberation });
    } else {
        let action =
            if conduct == Conduct::Hold { Attempt::Hold } else { Attempt::Retreat(conduct) };
        commands.trigger(Acts { actor: monster, action });
    }
    Ok(())
}

pub fn plugin(app: &mut App) {
    // A monster's spell slots are set aside with it.
    crate::game::world::aside::follows::<slot::SlotOf>(app);
    app.add_observer(deliberate)
        .add_observer(aim::weigh)
        .add_observer(guard::strike_or_guard)
        .add_plugins((special::plugin, spell::plugin))
        .add_systems(
            crate::game::actors::Settle,
            (special::ready, super::breath::ready, close::moves, close::charging)
                .in_set(crate::game::actors::Written),
        );
}
