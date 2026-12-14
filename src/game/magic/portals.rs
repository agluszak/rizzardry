//! Each caster owns their saved location; return uses ordinary level entry.
use super::Outcome;
use super::casting::{MagicNews, Report};
use super::may::Refusal;
use crate::game::party::body::{PartyBody, PartyMovement, PartyStart};
use crate::game::world::level::InPlay;
use crate::game::world::level::{Destination, Entry, Level};
use crate::game::world::triggers::LevelState;
use avian3d::prelude::{LinearVelocity, Position};
use bevy::prelude::*;

/// A historical location, not another authority for the party's current pose.
/// Remains on the caster across travel and recasting replaces it.
#[derive(Component, Clone, Copy, Debug)]
pub struct Portal {
    pub level: Entity,
    pub eye: Vec3,
    pub yaw: f32,
    pub pitch: f32,
}

/// Set Portal saves where the party stands on its caster, once it comes
/// off; a fizzle or backfire does nothing.
pub(super) fn set(
    In(report): In<Report>,
    mut commands: Commands,
    party: Single<(&PartyBody, &Position)>,
    level: Single<Entity, With<InPlay>>,
    mut news: MessageWriter<MagicNews>,
) {
    let caster = report.caster;
    let outcome = report.outcome;
    news.write(MagicNews::Done(report));
    if outcome != Outcome::Cast {
        return;
    }
    let (body, at) = *party;
    commands.entity(caster).insert(Portal {
        level: *level,
        eye: PartyBody::eye(at),
        yaw: body.yaw,
        pitch: body.pitch,
    });
}

pub(super) fn destination(world: &World, caster: Entity) -> Result<Portal, Refusal> {
    let portal = world.get::<Portal>(caster).copied().ok_or(Refusal::NoTarget)?;
    world.get::<Level>(portal.level).map(|_| portal).ok_or(Refusal::NoTarget)
}

/// Return to Portal takes the party back to its caster's portal, entering
/// the saved level as any travel does when it is another; a fizzle or
/// backfire does nothing.
pub(super) fn go_back(
    In((portal, report)): In<(Portal, Report)>,
    mut commands: Commands,
    mut party: Single<(
        &mut PartyBody,
        &mut Position,
        &mut Transform,
        Option<&mut LinearVelocity>,
        &mut PartyMovement,
    )>,
    mut level: Single<(Entity, &mut LevelState), With<InPlay>>,
    destinations: Query<&Level, bevy::ecs::query::Allow<bevy::ecs::entity_disabling::Disabled>>,
    mut news: MessageWriter<MagicNews>,
) -> Result {
    let outcome = report.outcome;
    news.write(MagicNews::Done(report));
    if outcome != Outcome::Cast {
        return Ok(());
    }
    let (body, at, transform, velocity, movement) = &mut *party;
    let (level, state) = &mut *level;
    if portal.level != *level {
        commands.spawn(Destination::new(
            destinations.get(portal.level)?.clone(),
            PartyStart {
                eye: Some(portal.eye),
                yaw: Some(portal.yaw),
                pitch: portal.pitch,
                ..default()
            },
            Entry::Travel,
        ));
    } else {
        body.stand(at, transform, portal.eye, portal.yaw);
        body.pitch = portal.pitch;
        if let Some(velocity) = velocity {
            velocity.0 = Vec3::ZERO;
        }
        state.arrive(portal.eye);
    }
    **movement = default();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::spells::SpellId;
    use crate::game::world::level::SetAside;

    #[test]
    fn return_uses_the_retained_level_instead_of_loading_its_path() {
        let mut world = World::new();
        world.init_resource::<Messages<MagicNews>>();
        let here = world.spawn((InPlay, LevelState::default())).id();
        let there = world
            .spawn((
                Level {
                    path: "not-an-asset".into(),
                    definition: Handle::default(),
                    messages: None,
                    info: None,
                },
                SetAside { at_ms: 0 },
                bevy::ecs::entity_disabling::Disabled,
            ))
            .id();
        let portal = Portal { level: there, eye: Vec3::ONE, yaw: 2., pitch: 0. };
        let caster = world
            .spawn((portal, PartyBody::default(), Position::default(), PartyMovement::default()))
            .id();
        let report = Report {
            caster,
            spell: SpellId::RETURN_TO_PORTAL,
            power: 1,
            item: None,
            outcome: Outcome::Cast,
            effect: None,
        };
        let saved = destination(&world, caster).unwrap();
        let returned: Result = world.run_system_cached_with(go_back, (saved, report)).unwrap();
        returned.unwrap();
        let (level, entry) = world.query::<(&Level, &Destination)>().single(&world).unwrap();
        assert_eq!(level.path, "not-an-asset");
        assert_eq!(entry.start.eye, Some(Vec3::ONE));
        assert!(world.get::<InPlay>(here).is_some());
        assert!(world.get::<SetAside>(there).is_some());
    }
}
