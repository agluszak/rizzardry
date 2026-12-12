//! Who comes into a fight, and how one opens (`docs/rules/monsters.md`
//! section 3).
//!
//! While a fight runs, a hostile group fighting turns hostile the other
//! groups of its faction whose leader sees its leader ([`alert_factions`]).
//! A group may turn hostile by its kind's radius ([`turn_by_radius`]). Then
//! groups outside the fight come in by four rules: provoked
//! ([`come_in_provoked`]), opening a fight ([`look_to_open`]), or joining a
//! running one ([`join`]); those coming in are told of together ([`tell`]),
//! and join the fight or open one ([`open_battle`]). NPC bodies keep to
//! their roles.

use super::monster::aim;
use super::monster::slot::{self, Slots};
use super::monster::special;
use super::*;
use crate::game::world::navigation::walking_distance;
use crate::game::world::population::CastChance;

use super::monster::sight::{ENGAGEMENT_RANGE, Eyesight, InPartyView, MakesOutParty, Reinforces};
use crate::game::actors::fitness::Present;
use crate::game::actors::{Level, Places};
use crate::game::npcs::Embodies;
use crate::game::party::body::PartyBody;
use crate::game::party::roster::Party;
use crate::game::world::hostility::{Allegiance, Stand};
use crate::game::world::identify::Leads;
use crate::game::world::obstacles::WorldObstacles;
use crate::game::world::population::Camouflage;
use avian3d::prelude::Position;

/// Monsters coming into the fight, in placement order.
#[derive(Message)]
pub(super) struct Engaged(pub(super) Vec<Entity>);

/// While a fight runs, a group of a faction turns hostile when its leader
/// sees the leader of another group of its faction that is hostile and
/// fighting (retail `AlertSameFactionGroups`). An NPC's group, an unaligned
/// one and one hostile already are not stirred.
pub(super) fn alert_factions(
    leading: Query<
        (Entity, &Leads, (&Allegiance, &Vitals, &Side), Has<Combatant>, &LevelOwned),
        With<Monster>,
    >,
    eyesight: Eyesight,
    level: PlayedLevel,
    mut commands: Commands,
) {
    let Some(root) = level.entity() else { return };
    let leaders: Vec<(Entity, Entity, &Allegiance, bool, bool)> = leading
        .iter()
        .filter(|&(_, _, (_, vitals, _), _, owner)| owner.0 == root && !vitals.is_dead())
        .map(|(leader, &Leads(group), (allegiance, _, side), fighting, _)| {
            (group, leader, allegiance, side.own() == Stance::Hostile, fighting)
        })
        .collect();
    for &(group, leader, allegiance, hostile, _) in &leaders {
        let stirred = !allegiance.npc
            && allegiance.faction != crate::game::factions::UNALIGNED
            && !hostile
            && leaders.iter().any(|&(other, theirs, their_allegiance, their_hostile, fighting)| {
                other != group
                    && their_allegiance.faction == allegiance.faction
                    && fighting
                    && their_hostile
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
#[allow(clippy::type_complexity)]
pub(super) fn turn_by_radius(
    groups: Query<(Entity, &GroupMembers, &LevelOwned), With<MonsterGroup>>,
    monsters: Query<
        (Entity, &Allegiance, &Side),
        (With<Present>, Without<Embodies>, Without<Combatant>, Without<ComingIn>),
    >,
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
        let fighters = || monsters.iter_many(members.iter()).matched();
        let Some((_, allegiance, side)) = fighters().next() else { continue };
        let Some(radius) = allegiance.hostility_radius() else { continue };
        let nearest = fighters().map(|(m, ..)| places.gap(m, *party)).fold(f32::INFINITY, f32::min);
        let sees = fighters().any(|(m, ..)| making_out.contains(m));
        if side.own() != Stance::Hostile && sees && nearest <= radius {
            commands.trigger(Stand { group, stance: Some(Stance::Hostile) });
        }
    }
}

/// A group the party has just acted against comes in at once, however far.
#[allow(clippy::type_complexity)]
pub(super) fn come_in_provoked(
    groups: Query<(Entity, &GroupMembers), (With<MonsterGroup>, With<hostility::Provoked>)>,
    monsters: Query<
        (Entity, &Allegiance, &Side),
        (With<Present>, Without<Embodies>, Without<Combatant>, Without<ComingIn>),
    >,
    mut commands: Commands,
) {
    for (group, members) in &groups {
        commands.entity(group).remove::<hostility::Provoked>();
        for (fighter, _, side) in monsters.iter_many(members.iter()).matched() {
            if side.own() == Stance::Hostile {
                commands.entity(fighter).insert(ComingIn);
            }
        }
    }
}

/// With no fight on, a hostile group one of whose fighters makes out the
/// party looks at it: each fighter as it would deliberate, at itself and
/// the living members, weighing its slots at enemies that may be cast, if
/// it casts, and its breath if it is ready.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn look_to_open(
    groups: Query<(&GroupMembers, &LevelOwned), With<MonsterGroup>>,
    monsters: Query<
        (Entity, &Allegiance, &Side),
        (With<Present>, Without<Embodies>, Without<Combatant>, Without<ComingIn>),
    >,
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
    mut commands: Commands,
) {
    let Some(root) = level.entity() else { return };
    let living: Vec<Entity> = roster
        .iter()
        .filter(|&member| !members_alive.get(member).expect("a member").is_dead())
        .collect();
    if living.is_empty() {
        return;
    }
    for (members, owner) in &groups {
        if owner.0 != root {
            continue;
        }
        let fighters = || monsters.iter_many(members.iter()).matched();
        if !fighters().next().is_some_and(|(.., side)| side.own() == Stance::Hostile)
            || !fighters().any(|(m, ..)| making_out.contains(m))
        {
            continue;
        }
        let can_act = |(fighter, ..): (Entity, &Allegiance, &Side)| {
            let (monster, reach, vitals, fit) =
                bodies.get(fighter).expect("a fighter is a monster");
            let close = reach.longest().is_some_and(|r| r <= crate::content::species::Reach::Short);
            fit && (reach.reaches(places.gap(fighter, *party))
                || (close && monster.body.speed > 0.0)
                || casters.get(fighter).is_ok_and(|(chance, owned, ready, conditions, keeps)| {
                    let bodies = std::iter::once(fighter).chain(living.iter().copied());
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
            for (fighter, ..) in fighters() {
                commands.entity(fighter).insert(ComingIn);
            }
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
pub(super) fn join(
    groups: Query<(&GroupMembers, &LevelOwned), With<MonsterGroup>>,
    monsters: Query<
        (Entity, &Allegiance, &Side),
        (With<Present>, Without<Embodies>, Without<Combatant>, Without<ComingIn>),
    >,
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
    for (members, owner) in &groups {
        if owner.0 != root {
            continue;
        }
        let fighters = || monsters.iter_many(members.iter()).matched();
        let Some((first, _, side)) = fighters().next() else { continue };
        let fighting = || fighters().map(|(m, ..)| m);
        let enters = match side.own() {
            Stance::Hostile => {
                let leader = fighting().find(|&m| leading.contains(m)).unwrap_or(first);
                (fighting().any(|m| making_out.contains(m)) && leader_in_reach(leader))
                    || fighting().any(near_in_view)
            }
            Stance::Neutral => fighting().any(|m| reinforcing.contains(m)),
            Stance::Friendly => false,
        };
        if enters {
            for fighter in fighting() {
                commands.entity(fighter).insert(ComingIn);
            }
        }
    }
}

/// What is added to the engagement range for a leader's reach (retail's
/// 15 m).
const ENGAGEMENT_FLOOR: f32 = 15.0;

/// On a monster coming into the fight, until it is told of.
#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct ComingIn;

/// A neutral group whose kind has a hostility radius turns hostile as it
/// comes in.
fn turn_as_it_comes(
    coming: On<Add<ComingIn>>,
    monsters: Query<(&Allegiance, &GroupMember, &Side)>,
    mut commands: Commands,
) -> Result {
    let monster = coming.entity;
    let (allegiance, &GroupMember(group), side) = monsters.get(monster)?;
    if side.own() == Stance::Neutral && allegiance.hostility_radius().is_some() {
        commands.trigger(Stand { group, stance: Some(Stance::Hostile) });
    }
    Ok(())
}

/// Those coming in are told of together, in the order of their places in the
/// level.
pub(super) fn tell(
    coming: Query<(Entity, &Monster), With<ComingIn>>,
    mut engaged: MessageWriter<Engaged>,
    mut commands: Commands,
) {
    let mut joined: Vec<(i32, Entity)> =
        coming.iter().map(|(monster, kind)| (kind.location, monster)).collect();
    for &(_, monster) in &joined {
        commands.entity(monster).remove::<ComingIn>();
    }
    if joined.is_empty() {
        return;
    }
    joined.sort();
    engaged.write(Engaged(joined.into_iter().map(|(_, monster)| monster).collect()));
}

pub(super) fn plugin(app: &mut App) {
    app.add_observer(turn_as_it_comes);
}

/// Those who came in join the fight under way, or open one: the party may
/// be surprised, a camp is broken up, and the party looks for whoever came
/// (retail `StartCombat`).
pub(super) fn open_battle(
    mut commands: Commands,
    mut engaged: MessageReader<Engaged>,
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
    watch: Query<&crate::game::actors::Attributes, With<crate::game::actors::Lucid>>,
    level: PlayedLevel,
    obstacles: WorldObstacles,
    mut recognition: GroupRecognition,
    mut news: MessageWriter<CombatNews>,
    mut rng: ResMut<GameRng>,
) {
    let Some(Engaged(joined)) = engaged.read().last() else { return };
    if let Some(battle) = battle.map(Single::into_inner) {
        for &monster in joined {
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
        watch.iter_many(roster.iter()).matched(),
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
    for &monster in joined {
        commands.entity(monster).insert(Combatant(battle));
    }
    recognition.detect(eye, forward, Some(joined), shadow_hound, searching, &mut rng);
    news.write(CombatNews::Began { nearest });
    if let Some(cause) = opening {
        news.write(CombatNews::Surprised(cause));
    }
}
