//! Who comes into a fight, and how one opens (`docs/rules/monsters.md`
//! section 3).
//!
//! Groups come in when provoked, when they can start a fight, or when
//! close enough to reinforce one. Only the accepted combat membership persists.

use super::monster::aim;
use super::monster::special;
use super::*;
use crate::game::world::navigation::walking_distance;

use super::monster::sight::{
    ENGAGEMENT_RANGE, Eyesight, InPartyView, MakesOutParty, Reinforcement,
};
use crate::game::actors::{Level, Places};
use crate::game::npcs::Embodies;
use crate::game::party::body::PartyBody;
use crate::game::party::roster::Party;
use crate::game::world::hostility::{Allegiances, Sides, Stand};
use crate::game::world::identify::Leader;
use crate::game::world::obstacles::WorldObstacles;
use avian3d::prelude::Position;
use bevy::ecs::{entity::EntityHashSet, system::InMut};

/// While a fight runs, a group of a faction turns hostile when its leader
/// sees the leader of another group of its faction that is hostile and
/// fighting (retail `AlertSameFactionGroups`). An NPC's group, an unaligned
/// one and one hostile already are not stirred.
fn alert_factions(
    sides: Sides,
    groups: Query<(Entity, &Leader, &LevelOwned)>,
    bodies: Query<(&Vitals, Allegiances, Has<Combatant>), With<Monster>>,
    eyesight: Eyesight,
    level: PlayedLevel,
    mut commands: Commands,
) {
    let Some(root) = level.entity() else { return };
    let leaders = || {
        groups.iter().filter_map(|(group, leader, owner)| {
            let body = leader.member();
            let (vitals, side, fighting) = bodies.get(body).ok()?;
            (owner.0 == root && !vitals.is_dead()).then_some((body, group, side, fighting))
        })
    };
    for (leader, group, side, _) in leaders() {
        let Some(allegiance) = sides.species(&side) else { continue };
        let stirred = allegiance.npc.is_none()
            && allegiance.faction != crate::game::factions::UNALIGNED
            && sides.own(&side) != Stance::Hostile
            && leaders().any(|(theirs, other, their_side, fighting)| {
                other != group
                    && fighting
                    && sides.own(&their_side) == Stance::Hostile
                    && sides
                        .species(&their_side)
                        .is_some_and(|kind| kind.faction == allegiance.faction)
                    && eyesight.sees(leader, theirs)
            });
        if stirred {
            commands.trigger(Stand { group, stance: Some(Stance::Hostile) });
        }
    }
}

/// A group not hostile whose kind has a hostility radius turns hostile when
/// one of its fighters makes out the party and the nearest is within the
/// radius.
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
        let mut fighters =
            monsters.iter_many(members.iter()).matched().filter(FighterItem::present);
        let Some(first) = fighters.next() else { continue };
        let Some(radius) = sides.hostility_radius(&first.side) else { continue };
        if sides.own(&first.side) == Stance::Hostile {
            continue;
        }
        let party = places.of(*party);
        let (near, sees) =
            std::iter::once(first).chain(fighters).fold((false, false), |(near, sees), fighter| {
                (
                    near || places.of(fighter.entity).gap(&party) <= radius,
                    sees || making_out.contains(fighter.entity),
                )
            });
        if near && sees {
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
    let fighting = world.contains_resource::<Battle>();
    world.run_system_cached_with(admit_groups, (&mut joined, fighting))?;
    if !joined.is_empty() {
        world.run_system_cached_with(open_battle, joined)?;
    }
    Ok(())
}

#[derive(bevy::ecs::query::QueryFilter)]
struct Eligible {
    fit: (With<Monster>, Without<Embodies>, Without<Combatant>),
}

#[derive(bevy::ecs::query::QueryData)]
struct Fighter {
    entity: Entity,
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

/// A visible hostile opens combat if it can attack, close or cast. In an
/// existing fight it instead needs a walkable approach or to be plainly in
/// reach; a neutral body can reinforce. Admission is per group.
fn admit_groups(
    (InMut(joined), In(fighting)): (InMut<EntityHashSet>, In<bool>),
    sides: Sides,
    groups: Query<(Entity, &GroupMembers, &LevelOwned, Option<&Leader>), With<MonsterGroup>>,
    monsters: Query<Fighter, Eligible>,
    (making_out, reinforcing): (Query<(), With<MakesOutParty>>, Reinforcement),
    bodies: Query<(
        &Monster,
        &crate::game::actors::arm::Arms,
        &crate::game::actors::Nature,
        Has<crate::game::actors::CanFight>,
        Has<InPartyView>,
        Option<&crate::game::world::navigation::Walker>,
    )>,
    content: Res<crate::game::data::Catalogs>,
    spells: super::monster::spell::Spells,
    special: special::Specials,
    perception: aim::Perception,
    aiming: aim::Aiming,
    party: Single<(Entity, &PartyRoster), With<Party>>,
    members_alive: Query<&Vitals>,
    level: PlayedLevel,
    places: Places,
    (navigation, archipelagos): (
        Option<Single<&crate::game::world::navigation::LevelNavigation>>,
        Query<&bevy_landmass::Archipelago3d>,
    ),
    mut commands: Commands,
) {
    let Some(root) = level.entity() else { return };
    let (party, roster) = *party;
    let living =
        || roster.iter().filter(|&member| !members_alive.get(member).expect("a member").is_dead());
    if !fighting && living().next().is_none() {
        return;
    }
    let party_place = places.of(party);
    let in_reach = |leader| {
        let (monster, arms, nature, ..) = bodies.get(leader).expect("a fighter is a monster");
        let reach = (arms.longest().map_or(0.0, |reach| reach.metres())
            + nature.stride.unwrap_or(0.0))
        .max(ENGAGEMENT_RANGE + ENGAGEMENT_FLOOR);
        let place = places.of(leader);
        place.gap(&party_place) <= reach
            && navigation
                .as_ref()
                .and_then(|navigation| {
                    archipelagos.get(navigation.archipelago_for(monster.body.radius)).ok()
                })
                .and_then(|nav| walking_distance(nav, place.feet, party_place.feet))
                .is_some_and(|walked| walked <= reach)
    };
    let near_in_view = |fighter| {
        let (monster, _, _, _, in_view, _) = bodies.get(fighter).expect("a fighter is a monster");
        in_view
            && !content.species[monster.species].temper.camouflaged
            && places.of(fighter).gap(&party_place)
                <= crate::content::species::Reach::Extreme.metres()
    };
    let can_open = |fighter| {
        let (_, arms, _, fit, _, walker) = bodies.get(fighter).expect("a fighter is a monster");
        fit && (arms.longest().is_some_and(|reach| {
            places.of(fighter).gap(&party_place) <= reach.metres()
                || (reach <= crate::content::species::Reach::Short
                    && walker.is_some_and(|walker| walker.speed > 0.0))
        }) || {
            let views = perception.view(fighter, std::iter::once(fighter).chain(living()));
            spells.offers(fighter, &views, &aiming).any(|(_, spell, _)| spell.aimed_at_enemies())
                || special.can_breathe(fighter, &views, &aiming)
        })
    };
    for (group, members, owner, leader) in &groups {
        if owner.0 != root {
            continue;
        }
        let candidates: Vec<_> = monsters
            .iter_many(members.iter())
            .matched()
            .filter(|m| !joined.contains(&m.entity) && m.present())
            .collect();
        let Some(first) = candidates.first() else { continue };
        let fighters = || candidates.iter().map(|m| m.entity);
        let sees_party = || fighters().any(|m| making_out.contains(m));
        let enters = match (sides.own(&first.side), fighting) {
            (Stance::Hostile, false) => sees_party() && fighters().any(can_open),
            (Stance::Hostile, true) => {
                let leader = leader
                    .map(Leader::member)
                    .filter(|&leader| fighters().any(|m| m == leader))
                    .unwrap_or(first.entity);
                (sees_party() && in_reach(leader)) || fighters().any(near_in_view)
            }
            (Stance::Neutral, true) => fighters().any(|m| reinforcing.contains(m, &sides)),
            _ => false,
        };
        if enters {
            if candidates.iter().any(|m| {
                sides.own(&m.side) == Stance::Neutral && sides.hostility_radius(&m.side).is_some()
            }) {
                commands.trigger(Stand { group, stance: Some(Stance::Hostile) });
            }
            joined.extend(fighters());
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
    monsters: Query<(&Monster, &Vitals, &Level)>,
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
    content: Res<crate::game::data::Catalogs>,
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
    let members: Vec<_> = members.iter_many(roster.iter()).matched().collect();
    let mut seen = false;
    let mut nearest = None;
    for &entity in &joined {
        let feet = places.of(entity).feet;
        if !seen {
            let (monster, vitals, level) = monsters.get(entity).unwrap();
            seen = view.sees(
                members.iter().copied(),
                shadow_hound,
                (monster, vitals),
                (*level, content.species[monster.species].camouflage),
                feet,
                false,
                &obstacles,
            );
        }
        let distance = feet.distance(eye);
        if nearest.is_none_or(|(_, best): (_, f32)| distance.total_cmp(&best).is_lt()) {
            nearest = Some((entity, distance));
        }
    }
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
    let nearest = nearest.map(|(monster, _)| monster);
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
