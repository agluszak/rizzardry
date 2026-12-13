//! Who comes into a fight, and how one opens (`docs/rules/monsters.md`
//! section 3).
//!
//! Groups come in when provoked, when they can start a fight, or when
//! close enough to reinforce one. Only the accepted combat membership persists.

use super::monster::aim;
use super::monster::slot::{self, Slots};
use super::monster::special;
use super::*;
use crate::game::world::navigation::walking_distance;
use crate::game::world::population::CastChance;

use super::monster::sight::{ENGAGEMENT_RANGE, Eyesight, InPartyView, MakesOutParty, Reinforces};
use crate::game::actors::{Level, Places};
use crate::game::npcs::Embodies;
use crate::game::party::body::PartyBody;
use crate::game::party::roster::Party;
use crate::game::world::hostility::{Allegiance, Allegiances, Sides, Stand};
use crate::game::world::identify::Leads;
use crate::game::world::obstacles::WorldObstacles;
use crate::game::world::population::Camouflage;
use avian3d::prelude::Position;
use bevy::ecs::{entity::EntityHashSet, system::InMut};

/// While a fight runs, a group of a faction turns hostile when its leader
/// sees the leader of another group of its faction that is hostile and
/// fighting (retail `AlertSameFactionGroups`). An NPC's group, an unaligned
/// one and one hostile already are not stirred.
fn alert_factions(
    sides: Sides,
    leading: Query<
        (Entity, &Leads, (&Allegiance, &Vitals, Allegiances), Has<Combatant>, &LevelOwned),
        With<Monster>,
    >,
    eyesight: Eyesight,
    level: PlayedLevel,
    mut commands: Commands,
) {
    let Some(root) = level.entity() else { return };
    let leaders = || {
        leading
            .iter()
            .filter(|&(_, _, (_, vitals, _), _, owner)| owner.0 == root && !vitals.is_dead())
    };
    for (leader, &Leads(group), (allegiance, _, side), _, _) in leaders() {
        let stirred = !allegiance.npc
            && allegiance.faction != crate::game::factions::UNALIGNED
            && sides.own(&side) != Stance::Hostile
            && leaders().any(
                |(theirs, &Leads(other), (their_allegiance, _, their_side), fighting, _)| {
                    other != group
                        && fighting
                        && sides.own(&their_side) == Stance::Hostile
                        && their_allegiance.faction == allegiance.faction
                        && eyesight.sees(leader, theirs)
                },
            );
        if stirred {
            commands.trigger(Stand { group, stance: Some(Stance::Hostile) });
        }
    }
}

/// A group not hostile whose kind has a hostility radius turns hostile when
/// one of its fighters makes out the party and the nearest is within the
/// radius.
#[allow(clippy::type_complexity)]
fn turn_by_radius(
    sides: Sides,
    groups: Query<(Entity, &GroupMembers, &LevelOwned), With<MonsterGroup>>,
    monsters: Query<Fighter, Eligible>,
    making_out: Query<(), With<MakesOutParty>>,
    party: Single<Entity, With<Party>>,
    places: Places,
    level: PlayedLevel,
    mut commands: Commands,
) {
    let Some(root) = level.entity() else { return };
    for (group, members, owner) in &groups {
        if owner.0 != root {
            continue;
        }
        let fighters = || monsters.iter_many(members.iter()).matched().filter(FighterItem::present);
        let Some(first) = fighters().next() else { continue };
        let Some(radius) = first.allegiance.hostility_radius() else { continue };
        let nearest =
            fighters().map(|m| places.gap(m.entity, *party)).fold(f32::INFINITY, f32::min);
        let sees = fighters().any(|m| making_out.contains(m.entity));
        if sides.own(&first.side) != Stance::Hostile && sees && nearest <= radius {
            commands.trigger(Stand { group, stance: Some(Stance::Hostile) });
        }
    }
}

/// Choose who comes in, retain their order, and immediately admit them.
pub(super) fn engage(world: &mut World) -> Result {
    if world.contains_resource::<Battle>() {
        world.run_system_cached(alert_factions)?;
    }
    world.run_system_cached(turn_by_radius)?;
    let mut joined = EntityHashSet::default();
    world.run_system_cached_with(come_in_provoked, &mut joined)?;
    if world.contains_resource::<Battle>() {
        world.run_system_cached_with(join, &mut joined)?;
    } else {
        world.run_system_cached_with(look_to_open, &mut joined)?;
    }
    if !joined.is_empty() {
        world.run_system_cached_with(open_battle, joined)?;
    }
    Ok(())
}

#[derive(bevy::ecs::query::QueryFilter)]
struct Eligible {
    fit: (With<Allegiance>, Without<Embodies>, Without<Combatant>),
}

#[derive(bevy::ecs::query::QueryData)]
struct Fighter {
    entity: Entity,
    allegiance: &'static Allegiance,
    side: Allegiances,
    vitals: &'static Vitals,
    conditions: &'static crate::game::characters::Conditions,
}

impl FighterItem<'_, '_> {
    fn present(&self) -> bool {
        self.conditions.present(self.vitals)
    }
}

/// A group the party has just acted against comes in at once, however far.
fn come_in_provoked(
    InMut(joined): InMut<EntityHashSet>,
    sides: Sides,
    groups: Query<(Entity, &GroupMembers), With<hostility::Provoked>>,
    monsters: Query<Fighter, Eligible>,
    mut commands: Commands,
) {
    for (group, members) in &groups {
        commands.entity(group).remove::<hostility::Provoked>();
        joined.extend(
            monsters
                .iter_many(members.iter())
                .matched()
                .filter(|m| m.present() && sides.own(&m.side) == Stance::Hostile)
                .map(|m| m.entity),
        );
    }
}

/// With no fight on, a hostile group one of whose fighters makes out the
/// party looks at it: each fighter as it would deliberate, at itself and
/// the living members, weighing its slots at enemies that may be cast, if
/// it casts, and its breath if it is ready.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn look_to_open(
    InMut(joined): InMut<EntityHashSet>,
    sides: Sides,
    groups: Query<(&GroupMembers, &LevelOwned), With<MonsterGroup>>,
    monsters: Query<Fighter, Eligible>,
    making_out: Query<(), With<MakesOutParty>>,
    casters: Query<(
        &CastChance,
        &Slots,
        Option<(&crate::game::world::population::Special, Option<&super::turn::SpecialCooldown>)>,
        &crate::game::characters::Conditions,
        Has<crate::game::actors::KeepsAlchemy>,
    )>,
    content: Res<crate::game::data::Catalogs>,
    roster: Single<&PartyRoster, With<Party>>,
    members_alive: Query<&Vitals>,
    level: PlayedLevel,
    perception: aim::Perception,
    aiming: aim::Aiming,
    bodies: Query<(
        &Monster,
        &crate::game::actors::arm::Arms,
        &Vitals,
        Has<crate::game::actors::CanFight>,
    )>,
    party: Single<Entity, With<Party>>,
    places: Places,
) {
    let Some(root) = level.entity() else { return };
    let living =
        || roster.iter().filter(|&member| !members_alive.get(member).expect("a member").is_dead());
    if living().next().is_none() {
        return;
    }
    for (members, owner) in &groups {
        if owner.0 != root {
            continue;
        }
        let fighters = || {
            monsters
                .iter_many(members.iter())
                .matched()
                .filter(|m| m.present() && !joined.contains(&m.entity))
        };
        if !fighters().next().is_some_and(|m| sides.own(&m.side) == Stance::Hostile)
            || !fighters().any(|m| making_out.contains(m.entity))
        {
            continue;
        }
        let can_act = |m: FighterItem| {
            let fighter = m.entity;
            let (monster, reach, vitals, fit) =
                bodies.get(fighter).expect("a fighter is a monster");
            let close = reach.longest().is_some_and(|r| r <= crate::content::species::Reach::Short);
            fit && (reach.reaches(places.gap(fighter, *party))
                || (close && monster.body.speed > 0.0)
                || casters.get(fighter).is_ok_and(|(chance, owned, ready, conditions, keeps)| {
                    let bodies = std::iter::once(fighter).chain(living());
                    let views = perception.view(fighter, bodies);
                    owned.0.iter().any(|&(id, _)| {
                        let Some(spell) = content.spells.get(id) else { return false };
                        chance.0 != 0
                            && spell.aimed_at_enemies()
                            && !crate::game::magic::castable::silenced(spell, conditions, keeps)
                            && !aiming.aims(spell, false, fighter, &views).is_empty()
                    }) || ready.is_some_and(|(attack, cooldown)| {
                        special::ready(attack, cooldown, vitals, conditions)
                            && !special::summons(&attack.0)
                            && content
                                .spells
                                .get(crate::content::spells::SpellId::SPECIAL_ATTACK_CONE)
                                .is_some_and(|spell| {
                                    slot::aimed(spell)
                                        && !aiming.aims(spell, true, fighter, &views).is_empty()
                                })
                    })
                }))
        };
        if fighters().any(can_act) {
            joined.extend(
                monsters
                    .iter_many(members.iter())
                    .matched()
                    .filter(FighterItem::present)
                    .map(|m| m.entity),
            );
        }
    }
}

/// Into a running fight a hostile group comes when one of its fighters
/// makes out the party and its leader (or its first fighter) is in reach of
/// it: its longest reach and a stride, 65 m at the least, both as the crow
/// flies and by the way it would walk over the navmesh for its size (retail
/// `FindNavigatorPathDistance`); or when one of its fighters in the party's
/// view, not of a kind that keeps hidden, stands within extreme reach
/// (`MonsterGroupHasRenderableMember`). A neutral group comes when one of
/// its fighters stands with the fight (`ShouldMonsterGroupEnterCombat`).
#[allow(clippy::type_complexity)]
fn join(
    InMut(joined): InMut<EntityHashSet>,
    sides: Sides,
    groups: Query<(Entity, &GroupMembers, &LevelOwned), With<MonsterGroup>>,
    monsters: Query<Fighter, Eligible>,
    leading: Query<(), With<Leads>>,
    bodies: Query<(&Monster, &crate::game::actors::Nature, &crate::game::actors::arm::Arms)>,
    making_out: Query<(), With<MakesOutParty>>,
    in_view: Query<(), With<InPartyView>>,
    reinforcing: Query<(), With<Reinforces>>,
    hiding: Query<&crate::game::world::population::Temper>,
    party: Single<Entity, With<Party>>,
    places: Places,
    level: PlayedLevel,
    (navigation, archipelagos): (
        Option<Single<&crate::game::world::navigation::LevelNavigation>>,
        Query<&bevy_landmass::Archipelago3d>,
    ),
    mut commands: Commands,
) {
    let Some(root) = level.entity() else { return };
    let leader_in_reach = |leader| {
        let (monster, nature, reach) = bodies.get(leader).expect("a fighter is a monster");
        let reach =
            reach.longest().map_or(0.0, |reach| reach.metres()) + nature.stride.unwrap_or(0.0);
        let reach = reach.max(ENGAGEMENT_RANGE + ENGAGEMENT_FLOOR);
        let archipelago = navigation.as_ref().and_then(|navigation| {
            archipelagos.get(navigation.archipelago_for(monster.body.radius)).ok()
        });
        let (from, to) = (places.of(leader).feet, places.of(*party).feet);
        places.gap(leader, *party) <= reach
            && archipelago
                .and_then(|archipelago| walking_distance(archipelago, from, to))
                .is_some_and(|walked| walked <= reach)
    };
    let near_in_view = |m: Entity| {
        in_view.contains(m)
            && !hiding.get(m).expect("a fighter has a temper").0.camouflaged
            && places.gap(m, *party) <= crate::content::species::Reach::Extreme.metres()
    };
    for (group, members, owner) in &groups {
        if owner.0 != root {
            continue;
        }
        let fighters = || {
            monsters
                .iter_many(members.iter())
                .matched()
                .filter(|m| m.present() && !joined.contains(&m.entity))
        };
        let Some(first) = fighters().next() else { continue };
        let fighting = || fighters().map(|m| m.entity);
        let side = sides.own(&first.side);
        let enters = match side {
            Stance::Hostile => {
                let leader = fighting().find(|&m| leading.contains(m)).unwrap_or(first.entity);
                (fighting().any(|m| making_out.contains(m)) && leader_in_reach(leader))
                    || fighting().any(near_in_view)
            }
            Stance::Neutral => fighting().any(|m| reinforcing.contains(m)),
            Stance::Friendly => false,
        };
        if enters {
            if fighters().any(|m| {
                sides.own(&m.side) == Stance::Neutral && m.allegiance.hostility_radius().is_some()
            }) {
                commands.trigger(Stand { group, stance: Some(Stance::Hostile) });
            }
            joined.extend(
                monsters
                    .iter_many(members.iter())
                    .matched()
                    .filter(FighterItem::present)
                    .map(|m| m.entity),
            );
        }
    }
}

/// What is added to the engagement range for a leader's reach (retail's
/// 15 m).
const ENGAGEMENT_FLOOR: f32 = 15.0;

/// Those who came in join the fight under way, or open one: the party may
/// be surprised, a camp is broken up, and the party looks for whoever came
/// (retail `StartCombat`).
fn open_battle(
    In(coming): In<EntityHashSet>,
    mut commands: Commands,
    battle: Option<Single<Entity, With<Battle>>>,
    camp: Option<Res<crate::game::camp::Camp>>,
    search: Res<crate::game::world::search::Search>,
    monsters: Query<(&Monster, &Vitals, &Level, Option<&Camouflage>)>,
    (laid, places): (crate::game::actors::Laid, Places),
    party: Single<(
        &Position,
        &PartyBody,
        Entity,
        &PartyRoster,
        &crate::game::party::body::PartyMovement,
    )>,
    members: Query<
        (
            &crate::game::actors::Traits,
            &crate::game::characters::Conditions,
            &crate::game::actors::Attributes,
            &crate::game::actors::Skills,
        ),
        With<crate::game::actors::CanFight>,
    >,
    watch: Query<(&crate::game::actors::Attributes, &Vitals, &crate::game::characters::Conditions)>,
    level: PlayedLevel,
    obstacles: WorldObstacles,
    mut recognition: GroupRecognition,
    mut news: MessageWriter<CombatNews>,
    mut rng: ResMut<GameRng>,
) {
    let mut joined: Vec<_> = coming.into_iter().collect();
    joined.sort_by_key(|&monster| {
        let placement = monsters.get(monster).unwrap().0.placement;
        (placement.is_none(), placement, monster)
    });
    if let Some(battle) = battle.map(Single::into_inner) {
        for &monster in &joined {
            commands.entity(monster).insert(Combatant(battle));
        }
        return;
    }
    let (Some(far), Some(root)) = (level.view_distance(), level.entity()) else { return };
    info!("combat: {} monsters", joined.len());
    let (position, body, the_party, roster, movement) = *party;
    let (eye, forward) = (PartyBody::eye(position), body.forward());
    let shadow_hound = laid.bonus(the_party).warns;
    let searching = search.on(false);
    let view = crate::game::world::perception::View { eye, forward, far, searching };
    let members = || members.iter_many(roster.iter()).matched();
    let seen = joined.iter().any(|&entity| {
        let (monster, vitals, level, camouflage) = monsters.get(entity).unwrap();
        view.sees(
            members(),
            shadow_hound,
            (monster, vitals),
            (*level, camouflage.copied()),
            places.of(entity).feet,
            false,
            &obstacles,
        )
    });
    let opening = opening_surprise(
        seen,
        shadow_hound,
        camp.is_some(),
        movement.running,
        searching,
        watch
            .iter_many(roster.iter())
            .matched()
            .filter_map(|(a, vitals, conditions)| conditions.lucid(vitals).then_some(a)),
        &mut rng,
    );
    // The nearest of them, which the view may turn to (retail `StartCombat`
    // hands it to `PointCameraAtMonster`); the party's facing is the
    // player's.
    let nearest = joined
        .iter()
        .map(|&m| (m, places.of(m).feet))
        .min_by(|a, b| a.1.distance(eye).total_cmp(&b.1.distance(eye)))
        .map(|(m, _)| m);
    let battle = commands
        .spawn((Name::new("Battle"), Battle { opening, ..default() }, LevelOwned(root)))
        .id();
    for &monster in &joined {
        commands.entity(monster).insert(Combatant(battle));
    }
    recognition.detect(eye, forward, Some(&joined), shadow_hound, searching, &mut rng);
    news.write(CombatNews::Began { nearest });
    if let Some(cause) = opening {
        news.write(CombatNews::Surprised(cause));
    }
}
