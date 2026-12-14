//! Hypnotic Lure and Summon Elemental (`docs/rules/casting.md` section 8): once
//! the cast comes off, a lure stands at the spot and holds the monsters that
//! fail to resist it, or an elemental answers the summoner. The cast is paid
//! for and rolled as any other ([`super::casting`]); the arithmetic of what it
//! then does is [`super::workings`].
use super::casting::{MagicNews, Report};
use super::may::Refusal;
use super::reach::Aim;
use super::workings::{self, Response};
use super::{Outcome, Strength};
use crate::content::characters::{Realm, Skill};
use crate::content::monster::MonsterBody;
use crate::content::species::MonsterKind;
use crate::game::characters::Vitals;
use crate::game::data::Catalogs;
use crate::game::world::level::InPlay;
use crate::game::{
    actors::{CanFight, Resistances, Skills},
    characters::{Calling, Condition, Conditions},
    combat::{Battle, Combatant},
    rng::GameRng,
    time::{AGING_TICK_MS, GameClock},
    world::{
        hostility::{SetStance, Sides, Stance, StandingBody},
        identify::{GroupMember, GroupMembers},
        level::LevelOwned,
        navigation::{LevelNavigation, WalkerMotionConfig},
        obstacles::WorldObstacles,
        population::{self, Monster, MonsterBodies},
        triggers::LevelState,
    },
};
use bevy::{ecs::relationship::RelationshipTarget, prelude::*};
use bevy_landmass::AgentTarget3d;

#[derive(Component)]
#[relationship(relationship_target = Elementals)]
pub struct SummonedBy(pub Entity);
#[derive(Component)]
#[relationship_target(relationship = SummonedBy)]
pub struct Elementals(Vec<Entity>);
/// A Hypnotic Lure standing at its spot until it expires, calling the
/// monsters of its level as it is set ([`calls`]) at the strength of its
/// cast.
#[derive(Component)]
pub struct Lure {
    expires: u64,
    against: u32,
}
/// A lured monster's hold. Losing it, however the lure goes, frees a
/// monster outside the fight to walk where it would.
#[derive(Component, Clone, Copy)]
#[relationship(relationship_target = LureTargets)]
#[component(on_remove = release_lured)]
pub struct LureInfluence {
    #[relationship]
    pub lure: Entity,
    pub response: Response,
}
#[derive(Component)]
#[relationship_target(relationship = LureInfluence)]
pub struct LureTargets(Vec<Entity>);

fn release_lured(
    mut world: bevy::ecs::world::DeferredWorld,
    context: bevy::ecs::lifecycle::HookContext,
) {
    if world.get::<Combatant>(context.entity).is_none()
        && let Some(mut target) = world.get_mut::<AgentTarget3d>(context.entity)
    {
        *target = AgentTarget3d::None;
    }
}

/// Where a point spell may be cast: a spot within the spell's reach and an
/// eye's height of the caster's eye that the caster sees.
fn spot(aim: Aim, eye: Vec3, reach: f32, obstacles: &WorldObstacles) -> Result<Vec3, Refusal> {
    match aim {
        Aim::Point(at)
            if eye.distance(at) <= reach + crate::content::EYE_HEIGHT
                && obstacles.clear(eye, at) =>
        {
            Ok(at)
        }
        _ => Err(Refusal::NoTarget),
    }
}

/// Point spells need a visible spot. Summoning also requires that the
/// caster's previous elemental is gone.
pub(super) fn mark(
    In((caster, aim, reach, summoning)): In<(Entity, Aim, f32, bool)>,
    elementals: Query<&Elementals>,
    alive: Query<&Vitals>,
    places: crate::game::actors::Places,
    obstacles: WorldObstacles,
) -> Result<Vec3, Refusal> {
    if summoning
        && elementals.get(caster).is_ok_and(|summoned| {
            summoned.iter().any(|elemental| alive.get(elemental).is_ok_and(|v| !v.is_dead()))
        })
    {
        return Err(Refusal::NoTarget);
    }
    spot(aim, places.of(caster).eye, reach, &obstacles)
}

/// A Hypnotic Lure, once paid for and rolled, short of a fizzle, stands at
/// its spot for the turns the spell lasts.
pub(super) fn lure(
    In((at, report, strength)): In<(Vec3, Report, Strength)>,
    mut commands: Commands,
    level: Single<Entity, With<InPlay>>,
    spells: Res<Catalogs>,
    clock: Res<GameClock>,
    mut rng: ResMut<GameRng>,
    mut news: MessageWriter<MagicNews>,
) {
    let (outcome, spell) = (report.outcome, &spells.spells[report.spell]);
    news.write(MagicNews::Done(report));
    if outcome == Outcome::Fizzled {
        return;
    }
    let turns = crate::game::hits::definitions::duration(
        &mut rng,
        spell.duration_base,
        spell.duration_per_power,
        strength,
    );
    let expires = workings::lure_ends(clock.ms, turns, AGING_TICK_MS);
    commands.spawn((
        Lure { expires, against: strength.against },
        Transform::from_translation(at),
        LevelOwned(*level),
    ));
}

/// A monster is tempted by a lure, at the strength of its cast.
/// A lure set takes the place of any before it, and puts to the test, in the
/// order of their places in the level, each hostile monster not resisting a
/// lure already, able to fight and not blind, within the far clip of its
/// spot on every axis, with a clear line to it.
pub fn calls(
    set: On<Add<Lure>>,
    sides: Sides,
    lures: Query<(&Lure, &Transform, &LevelOwned)>,
    others: Query<Entity, With<Lure>>,
    minds: Query<(
        StandingBody,
        Has<CanFight>,
        &Conditions,
        &crate::game::actors::Level,
        &Resistances,
        Option<&crate::game::actors::Kind>,
        Option<&GroupMember>,
    )>,
    groups: Query<&GroupMembers>,
    battle: Option<Res<Battle>>,
    mut rng: ResMut<GameRng>,
    level: crate::game::world::level::PlayedLevel,
    monsters: Query<(
        Entity,
        &Monster,
        &LevelOwned,
        crate::game::world::ActorPose,
        Option<&LureInfluence>,
    )>,
    obstacles: WorldObstacles,
    mut commands: Commands,
) -> Result {
    let lure = set.entity;
    let (&Lure { against, .. }, spot, &LevelOwned(root)) = lures.get(lure)?;
    let at = spot.translation;
    let far = level.of(root).ok_or("the lure's level is loaded")?.view_distance();
    let mut candidates = Vec::new();
    for (entity, monster, owner, pose, influence) in &monsters {
        if owner.0 != root || influence.is_some_and(|held| held.response == Response::Resisted) {
            continue;
        }
        let (standing, can_fight, conditions, level, resistances, species, member) =
            minds.get(entity)?;
        let here = pose.translation();
        if can_fight
            && !conditions.has(Condition::Blind)
            && (here - at).abs().max_element() <= far
            && standing.stance(&sides) == Stance::Hostile
            && obstacles.clear(monster.eye(here), at)
        {
            candidates.push((
                (monster.placement.is_none(), monster.placement, entity),
                level.0,
                resistances.realms[Realm::Mental],
                species,
                member,
            ));
        }
    }
    candidates.sort_unstable_by_key(|&(key, ..)| key);
    // Inspect old influence before its deferred despawn.
    for old in others.iter().filter(|&old| old != lure) {
        commands.entity(old).despawn();
    }
    for ((_, _, monster), level, mental, species, member) in candidates {
        let response = workings::lure_response(
            &mut rng,
            (level, mental),
            species.is_some_and(|kind| kind.0 == MonsterKind::Undead),
            against,
        );
        let group = battle.is_none().then(|| member.and_then(|m| groups.get(m.0).ok())).flatten();
        for body in
            group.into_iter().flat_map(GroupMembers::iter).chain(group.is_none().then_some(monster))
        {
            commands.entity(body).insert(LureInfluence { lure, response });
        }
    }
    Ok(())
}

/// Summon Elemental, once paid for and rolled, short of a fizzle: an
/// elemental answers the summoner at the spot, its element
/// weighted by the summoner's realm skills (none of fire under water), its
/// tier by the power, friendly unless the summoning backfired.
pub(super) fn summon(
    In((at, report, strength)): In<(Vec3, Report, Strength)>,
    mut commands: Commands,
    realm_skills: Query<&Skills, With<Calling>>,
    level: Single<(Entity, &LevelState, &MonsterBodies, &LevelNavigation), With<InPlay>>,
    battle: Single<Entity, With<Battle>>,
    mut laying: crate::game::actors::Laying,
    (spells, body_assets, mut configs): (
        Res<Catalogs>,
        Res<Assets<MonsterBody>>,
        ResMut<Assets<WalkerMotionConfig>>,
    ),
    clock: Res<GameClock>,
    mut rng: ResMut<GameRng>,
    mut news: MessageWriter<MagicNews>,
) {
    let caster = report.caster;
    let outcome = report.outcome;
    news.write(MagicNews::Done(report));
    if outcome == Outcome::Fizzled {
        return;
    }
    let skills = realm_skills.get(caster).ok().map(|skills| {
        [Skill::FireMagic, Skill::WaterMagic, Skill::AirMagic, Skill::EarthMagic]
            .map(|skill| skills[skill])
    });
    let (root, state, level_bodies, navigation) = *level;
    let summoned = workings::summon(&mut rng, skills, state.camera_sway, outcome, strength);
    let battle = *battle;
    let kind = &spells.species[summoned.species];
    let body = level_bodies.get(summoned.species, &body_assets).unwrap();
    let member = population::Newborn::rolled(summoned.species, (at, 0.0), (kind, body), &mut rng);
    let stance = if summoned.backfired { Stance::Hostile } else { Stance::Friendly };
    // The buff's duration is drawn before the elemental is made, as the
    // original draws it.
    let buff = summoned
        .buffed
        .then(|| {
            let element = workings::element(summoned.element);
            spells.spells.0.iter().find(|candidate| {
                crate::game::hits::definitions::row(candidate)
                    .is_some_and(|row| row.buffs_elemental == Some(element))
            })
        })
        .flatten()
        .map(|buff| {
            let turns = crate::game::hits::definitions::duration(
                &mut rng,
                buff.duration_base,
                buff.duration_per_power,
                strength,
            );
            let laid = crate::game::actors::Enchantment {
                spell: buff.id,
                power: strength.power,
                boost: 0,
            };
            (laid, turns)
        });
    let group = population::spawn_group(
        &mut commands,
        root,
        [member],
        Some(SetStance { stance, at: clock.ms }),
        &spells,
        (navigation, &mut configs),
        |elemental| {
            elemental.insert((Combatant(battle), SummonedBy(caster), ChildOf(battle)));
            if let Some((buff, turns)) = buff {
                laying.lay(elemental.id(), buff, turns, None);
            }
        },
    );
    commands.entity(group).insert(ChildOf(battle));
}

/// Lures last their turns, then go, and with them their hold.
pub fn expire_lures(mut commands: Commands, lures: Query<(Entity, &Lure)>, clock: Res<GameClock>) {
    for (entity, lure) in &lures {
        if lure.expires <= clock.ms {
            commands.entity(entity).despawn();
        }
    }
}

/// A controlled monster outside the fight that can see walks to its lure
/// while it is more than five metres off, and faces it.
pub fn follow_lures(
    lures: Query<&Transform, With<Lure>>,
    mut followers: Query<
        (
            &LureInfluence,
            (&crate::game::characters::Conditions, Has<crate::game::actors::CanFight>),
            Option<&mut AgentTarget3d>,
            Option<&avian3d::prelude::Position>,
            &mut Transform,
            Option<&mut avian3d::prelude::Rotation>,
        ),
        (Without<Combatant>, Without<Lure>),
    >,
) {
    for (influence, (conditions, can_fight), walking, position, transform, rotation) in
        &mut followers
    {
        let follows = influence.response == Response::Controlled
            && can_fight
            && !conditions.has(Condition::Blind);
        let delta = follows.then(|| {
            let target = lures.get(influence.lure).unwrap().translation;
            target - position.map_or(transform.translation, |p| p.0)
        });
        if let Some(mut walking) = walking {
            let next = if delta.is_some_and(|delta| delta.length() > workings::LURE_HELD_AT) {
                AgentTarget3d::Entity(influence.lure)
            } else {
                AgentTarget3d::None
            };
            walking.set_if_neq(next);
        }
        if let Some(facing) = delta.and_then(crate::game::world::facing_delta) {
            if let Some(mut rotation) = rotation {
                rotation.set_if_neq(avian3d::prelude::Rotation(facing));
            }
            transform.map_unchanged(|transform| &mut transform.rotation).set_if_neq(facing);
        }
    }
}
