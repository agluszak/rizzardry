//! Random encounters (retail `MonGen.cpp`): a level's generators call up
//! groups from their tables now and then, out of the party's sight, within
//! a budget that grows with time away and shrinks as the party kills them;
//! those left alone long enough, and far enough off, are retired.

use avian3d::prelude::Position;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use super::identify::{EscortOf, Escorts, GroupMembers};
use super::level::LevelOwned;
use super::navigation::{LevelNavigation, Walker, WalkerMotionConfig, feet};
use super::obstacles::WorldObstacles;
use super::population::{self, Monster, MonsterBodies, Unborn};
use super::{ActorPose, STEP_HEIGHT};
use crate::content::items::Dice;
use crate::content::level::{EncounterLimits, EncounterTable, EncounterTime, Encounters};
use crate::content::monster::MonsterBody;
use crate::content::species::Species;
use crate::game::data::Catalogs;
use crate::game::difficulty::Difficulty;
use crate::game::party::body::PartyBody;
use crate::game::rng::GameRng;
use crate::game::time::GameClock;
use crate::game::world::level::InPlay;

/// Past ten hours away the encounters about are rolled afresh rather than
/// aged (retail `W8_ENCOUNTER_STALE_SECONDS`).
const STALE_SECONDS: u64 = 36_000;
/// A generator only calls up an encounter between these distances from the
/// party (retail 35000 and 200000 units).
const NEAREST: f32 = 70.0;
const FARTHEST: f32 = 400.0;
/// Nor while another monster stands within this of the spot, each way
/// (retail's 5000-unit box).
const OCCUPIED: f32 = 10.0;
/// An encounter is retired only this far from the party (retail 50000
/// units).
const RETIRED_BEYOND: f32 = 100.0;
/// Retail scales an encounter's lingering by its default sight factor.
const LINGER_SCALE: f32 = 12.0;
/// How far below a spot the ground may lie (retail's 2500 units).
const GROUND_BELOW: f32 = 5.0;

/// What is left of the level's encounter budget. Its bounds are authored.
#[derive(Component, Debug)]
pub struct EncounterBudget(i32);

/// A level's arrival, settled once its ground is in place.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrival {
    First,
    Returned { away: u64 },
}

/// A generator's own state: whether it runs, and its timer, in gameplay
/// seconds (retail `MonGen::m_pTimer`, which runs on the pausable game
/// timer).
#[derive(Component, Clone, Debug, PartialEq)]
pub struct EncounterGenerator {
    pub enabled: bool,
    pub timer: Timer,
    interval: f32,
    definition: usize,
    table_override: Option<usize>,
}

impl EncounterGenerator {
    pub(crate) fn authored<'a>(
        &self,
        encounters: &'a Encounters,
    ) -> &'a crate::content::level::Generator {
        &encounters.generators[self.definition]
    }
    fn table_index(&self, encounters: &Encounters) -> usize {
        self.table_override.or(self.authored(encounters).table).expect("a generator has a table")
    }

    pub(crate) fn table<'a>(&self, encounters: &'a Encounters) -> &'a EncounterTable {
        &encounters.tables[self.table_index(encounters)]
    }

    pub(crate) fn draw_from(&mut self, encounters: &Encounters, table: usize) {
        self.table_override = (Some(table) != self.authored(encounters).table).then_some(table);
    }
}

fn clamp(budget: i32, limits: &EncounterLimits) -> i32 {
    budget.max(limits.smallest_budget).min(limits.largest_budget)
}

fn capacity(budget: i32, limits: &EncounterLimits) -> i32 {
    budget.max(limits.fewest).min(limits.most)
}

/// A level's generators, as authored, made with the level and kept with
/// it. A level whose generation is held off (retail `g_generator_save_flag`)
/// has none.
pub fn spawn_generators(
    commands: &mut Commands,
    level: Entity,
    encounters: &Encounters,
    rng: &mut GameRng,
) {
    let budget = EncounterBudget(clamp(encounters.budget, &encounters.limits));
    commands.entity(level).insert((budget, Arrival::First));
    let generators = if encounters.held { &[][..] } else { &encounters.generators[..] };
    for (index, definition) in generators.iter().enumerate() {
        if definition.table.is_none() {
            continue;
        }
        let interval = interval(encounters, definition);
        let duration = jittered(interval, rng);
        let mut timer = Timer::from_seconds(duration, TimerMode::Once);
        timer.set_elapsed(std::time::Duration::from_secs_f32(
            definition.progress.max(0.0) * duration,
        ));
        commands.spawn((
            Name::new(definition.name.clone()),
            EncounterGenerator {
                enabled: definition.enabled && !definition.disabled,
                timer,
                interval,
                definition: index,
                table_override: None,
            },
            LevelOwned(level),
        ));
    }
}

/// The party comes back to a level: its encounters owe the time away, added
/// to any not yet settled.
pub fn age_encounters(
    woke: On<super::level::Woke>,
    arrivals: Query<&Arrival>,
    mut commands: Commands,
) {
    let away = woke.away_ms / 1000;
    let arrival = match arrivals.get(woke.level) {
        Ok(Arrival::First) => Arrival::First,
        Ok(Arrival::Returned { away: pending }) => Arrival::Returned { away: pending + away },
        Err(_) => Arrival::Returned { away },
    };
    commands.entity(woke.level).insert(arrival);
}

fn interval(encounters: &Encounters, generator: &crate::content::level::Generator) -> f32 {
    if generator.uses_defaults {
        f32::from(encounters.default_interval.max(0))
    } else {
        f32::from(generator.interval)
    }
}

/// An interval jittered by up to a fifth either way (retail `MonGen::Reset`).
fn jittered(interval: f32, rng: &mut GameRng) -> f32 {
    let jitter = interval * 0.2;
    rng.below(jitter as u32 * 2 + 1) as f32 + interval - jitter
}

/// Retail's rarity classes.
fn rarity_class(rarity: f32) -> u8 {
    match rarity {
        r if r <= 3.0 => 3,
        r if r <= 10.0 => 7,
        r if r <= 30.0 => 20,
        _ => 70,
    }
}

/// Which of a table's entries comes now, chosen among those that suit (retail
/// `SelectEncounterCandidates`): a rarity class is drawn; entries of that
/// class, within half the party's level of a challenge and scaled less
/// common the further off, at a fitting time of day; failing any, any
/// entry of the class at a fitting time.
fn choose_entry<'a>(
    table: &'a EncounterTable,
    party_level: f32,
    night: bool,
    rng: &mut GameRng,
) -> Option<&'a crate::content::level::EncounterEntry> {
    let drawn = rarity_class(rng.below(100) as f32);
    let party_level = (party_level + 0.49).floor();
    let timely = |time: EncounterTime| match time {
        EncounterTime::Always => true,
        EncounterTime::Night => night,
        EncounterTime::Day => !night,
    };
    let mut candidates = Vec::new();
    let mut preferred = false;
    for entry in table.entries.iter().filter(|entry| timely(entry.time)) {
        let off = (1.0 - f32::from(entry.challenge) / party_level).abs();
        if off < 0.5 && rarity_class(f32::from(entry.rarity) * (1.0 - off * 1.8)) == drawn {
            if !preferred {
                candidates.clear();
                preferred = true;
            }
            candidates.push(entry);
        } else if !preferred && entry.rarity == drawn {
            candidates.push(entry);
        }
    }
    match candidates[..] {
        [] => None,
        [only] => Some(only),
        _ => Some(candidates[rng.below(candidates.len() as u32) as usize]),
    }
}

/// How many come, the group dice leaned on by how strong they are for the
/// party and the difficulty (retail `RollEncounterGroupSize`): strong ones
/// toward the fewer half on Normal (fewest on Novice, as rolled on
/// Expert); others, when the dice's middle is under one, toward the more
/// half on Normal (most on Expert, as rolled on Novice).
fn group_size(kind: &Species, party_level: f32, difficulty: Difficulty, rng: &mut GameRng) -> u32 {
    let dice: Dice = kind.group_size;
    let fewest = (dice.base + dice.count).max(0) as u32;
    let most = dice.maximum();
    let middle = (fewest + most) as f32 * 0.5;
    let mut rolled = rng.roll(dice);
    if f32::from(kind.display_level) / party_level >= 1.2 {
        match difficulty {
            Difficulty::Novice => return fewest,
            Difficulty::Expert => return rolled,
            Difficulty::Normal => {}
        }
        while rolled as f32 > middle {
            rolled = rng.roll(dice);
        }
        return rolled;
    }
    // Retail really compares the middle here, not the strength.
    if middle > 0.8 {
        return rolled;
    }
    match difficulty {
        Difficulty::Expert => return most,
        Difficulty::Novice => return rolled,
        Difficulty::Normal => {}
    }
    while (rolled as f32) < middle {
        rolled = rng.roll(dice);
    }
    rolled
}

/// Place one group facing the party. If there is no ground under a scatter
/// candidate, use the last supported spot (or the generator itself).
fn spawn_group(
    commands: &mut Commands,
    root: Entity,
    (id, count, kind, definition): (u32, u32, &Species, &MonsterBody),
    (at, toward): (Vec3, Vec3),
    content: &Catalogs,
    navigation: &LevelNavigation,
    configs: &mut Assets<WalkerMotionConfig>,
    obstacles: &WorldObstacles,
    // What its leader follows; an escort's follows nothing of its own.
    script: Option<&str>,
    rng: &mut GameRng,
) -> Option<Entity> {
    let mut members = population::roll_group((id, count), (kind, definition), rng);
    if members.is_empty() {
        return None;
    }
    members[0].script = script.map(str::to_owned);
    let yaw = crate::game::party::body::yaw_toward(toward - at);
    let spots = population::scatter(
        (at, yaw, 2.0 * members[0].monster.body.radius),
        members.len(),
        rng,
        |spot| obstacles.ground_below(spot, GROUND_BELOW),
        |_| true,
        |_, _| true,
    );
    for (i, member) in members.iter_mut().enumerate() {
        member.feet = spots.get(i).or(spots.last()).copied().unwrap_or(at);
        member.yaw = yaw;
    }
    if kind.unborn {
        commands.spawn((
            super::identify::MonsterGroup::default(),
            LevelOwned(root),
            Unborn(members),
        ));
        return None;
    }
    Some(population::spawn_group(
        commands,
        root,
        members,
        None,
        content,
        (navigation, configs),
        |_| {},
    ))
}

/// A random encounter about, on its main group, since when (game seconds).
/// One wiped out is written off and no longer counts, though its escorts
/// may live on.
#[derive(Component, Clone, Copy, Debug)]
pub struct Encounter {
    pub spawned: u64,
}

pub(crate) fn plugin(app: &mut App) {
    app.add_systems(
        FixedPostUpdate,
        (write_off_wiped_out, poll_generators)
            .chain()
            .after(avian3d::prelude::PhysicsSystems::Writeback)
            .after(crate::game::time::pass_time)
            .run_if(super::level::level_active)
            .run_if(resource_exists::<crate::game::data::Catalogs>),
    );
}

/// An encounter leaves the level: its group, its escorts ([`Escorts`]) and
/// all their members.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Retire {
    #[event_target]
    pub group: Entity,
}

pub fn retire(
    retire: On<Retire>,
    groups: Query<(Option<&GroupMembers>, Option<&Escorts>)>,
    mut commands: Commands,
) -> Result {
    let (members, escorts) = groups.get(retire.group)?;
    let escort_members = escorts
        .into_iter()
        .flat_map(Escorts::iter)
        .map(|group| (group, groups.get(group).ok().and_then(|(members, _)| members)));
    for (group, members) in std::iter::once((retire.group, members)).chain(escort_members) {
        for member in members.into_iter().flat_map(GroupMembers::iter) {
            commands.entity(member).try_despawn();
        }
        commands.entity(group).try_despawn();
    }
    Ok(())
}

/// The played level's generators, on the fixed step once physics has placed
/// its ground. An arrival is settled first: the budget at its most on a first
/// visit, grown by the time away on a return, and after more than ten hours
/// away every encounter retired and every generator given a forced try in a
/// shuffled order (retail `RollRandomEncounters`), its timer kept. Otherwise
/// a generator whose timer runs out tries, and its timer starts again
/// whether or not it called anything up.
fn poll_generators(
    mut commands: Commands,
    budgets: Single<(Entity, &mut EncounterBudget, Option<&Arrival>), With<InPlay>>,
    mut generators: Query<(Entity, &mut EncounterGenerator, &LevelOwned)>,
    mut encounters: Query<(Entity, &mut Encounter, &LevelOwned)>,
    _party: Single<(), With<PartyBody>>,
    time: Res<Time<Fixed>>,
    level_data: super::level::PlayedLevel,
    mut rng: ResMut<GameRng>,
) {
    let (root, mut budget, arrival) = budgets.into_inner();
    let Some(level) = level_data.of(root) else { return };
    let limits = &level.encounters.limits;
    let mut forced = false;
    if let Some(arrival) = arrival {
        let elapsed = match *arrival {
            Arrival::First => {
                budget.0 = limits.largest_budget;
                STALE_SECONDS + 1
            }
            Arrival::Returned { away } => {
                if limits.period > 0 {
                    budget.0 += (away / limits.period as u64) as i32;
                }
                away
            }
        };
        budget.0 = clamp(budget.0, limits);
        commands.entity(root).remove::<Arrival>();
        forced = elapsed > STALE_SECONDS;
        debug!(level = ?root, budget = budget.0, forced, "settled encounter arrival");
        for (entity, mut encounter, owner) in &mut encounters {
            if owner.0 != root {
                continue;
            }
            if forced {
                commands.trigger(Retire { group: entity });
            } else {
                encounter.spawned += elapsed;
            }
        }
    }
    if forced {
        let mut order: Vec<_> = generators
            .iter()
            .filter(|(_, _, owner)| owner.0 == root)
            .map(|(entity, _, _)| entity)
            .collect();
        let count = order.len() as u32;
        if count > 1 {
            for _ in 0..count {
                let (first, second) = (rng.below(count) as usize, rng.below(count) as usize);
                order.swap(first, second);
            }
        }
        for entity in order {
            commands.run_system_cached_with(admit_and_retire, (entity, true));
        }
    } else {
        for (entity, mut generator, owner) in &mut generators {
            if owner.0 == root && generator.timer.tick(time.delta()).is_finished() {
                generator.timer =
                    Timer::from_seconds(jittered(generator.interval, &mut rng), TimerMode::Once);
                commands.run_system_cached_with(admit_and_retire, (entity, false));
            }
        }
    }
}

/// Who stands where in a level: its encounters, its groups and its
/// monsters.
#[derive(SystemParam)]
struct Population<'w, 's> {
    encounters: Query<
        'w,
        's,
        (Entity, &'static Encounter, &'static LevelOwned, Option<&'static GroupMembers>),
    >,
    monsters: Query<
        'w,
        's,
        (
            &'static Monster,
            &'static crate::game::characters::Vitals,
            ActorPose,
            Option<&'static Walker>,
            &'static LevelOwned,
        ),
    >,
}

impl Population<'_, '_> {
    fn count(&self, root: Entity) -> i32 {
        self.encounters.iter().filter(|(_, _, owner, _)| owner.0 == root).count() as i32
    }

    fn occupied(&self, root: Entity, spot: Vec3) -> bool {
        self.monsters.iter().any(|(_, vitals, pose, walker, owner)| {
            owner.0 == root
                && !vitals.is_dead()
                && (feet(pose.translation(), walker) - spot).abs().max_element() <= OCCUPIED
        })
    }
}

/// Whether a generator may call up an encounter now (retail
/// `MonGen::CanGenerateEncounter`), in retail's order: nothing holds
/// generation off (a fight, a conversation) and it is enabled; unless
/// forced, its spot is 70 to 400 m from the party and out of its sight; and
/// at the limit, the overdue far from the party are retired first.
fn admit_and_retire(
    In((entity, forced)): In<(Entity, bool)>,
    mut commands: Commands,
    generators: Query<(&EncounterGenerator, &LevelOwned)>,
    budgets: Query<&EncounterBudget>,
    level_data: super::level::PlayedLevel,
    position: Single<&Position, With<PartyBody>>,
    talking: Query<(), With<crate::game::npcs::conversation::Conversation>>,
    battle: Option<Res<crate::game::combat::Battle>>,
    population: Population,
    obstacles: WorldObstacles,
    clock: Res<GameClock>,
) -> Result {
    let (generator, owner) = generators.get(entity)?;
    if battle.is_some() || !talking.is_empty() || !generator.enabled {
        return Ok(());
    }
    let Some(level) = level_data.of(owner.0) else { return Ok(()) };
    let encounters = &level.encounters;
    let definition = generator.authored(encounters);
    let at = definition.position;
    if !forced {
        let eye = PartyBody::eye(*position);
        if !(NEAREST..=FARTHEST).contains(&eye.distance(at))
            || obstacles.clear(eye, at + Vec3::Y * STEP_HEIGHT)
        {
            return Ok(());
        }
    }
    let room = capacity(budgets.get(owner.0)?.0, &encounters.limits);
    let full = population.count(owner.0) >= room;
    let party_feet = PartyBody::feet(*position);
    let mut retired = false;
    if full {
        let now_s = clock.ms / 1000;
        let lingers = encounters.limits.lingers as f32 * LINGER_SCALE;
        for (entity, encounter, group_owner, members) in &population.encounters {
            if group_owner.0 != owner.0 || (now_s - encounter.spawned) as f32 <= lingers {
                continue;
            }
            let at = members.into_iter().flat_map(|m| m.iter()).find_map(|m| {
                let (_, _, pose, walker, _) = population.monsters.get(m).ok()?;
                Some(feet(pose.translation(), walker))
            });
            if at.is_none_or(|at| at.distance(party_feet) > RETIRED_BEYOND) {
                commands.trigger(Retire { group: entity });
                retired = true;
            }
        }
    }
    if full && !retired {
        return Ok(());
    }
    commands.run_system_cached_with(
        spawn_encounter,
        EncounterTry {
            root: owner.0,
            at,
            party_feet,
            tables: encounters.tables.clone(),
            table: generator.table_override.or(definition.table).expect("a generator has a table"),
            room_after_retire: retired.then_some(room),
            chance: (!forced).then_some(if definition.uses_defaults {
                encounters.default_chance as i32
            } else {
                definition.chance as i32
            }),
            harasses: definition.harasses,
        },
    );
    Ok(())
}

/// The resolved generator attempt carried across deferred retirement.
struct EncounterTry {
    root: Entity,
    at: Vec3,
    party_feet: Vec3,
    tables: std::sync::Arc<[EncounterTable]>,
    table: usize,
    room_after_retire: Option<i32>,
    chance: Option<i32>,
    harasses: bool,
}

/// One encounter from a generator (retail `MonGen::GenerateEncounter`), if
/// there is room for it and, unless forced, no monster stands near its spot
/// and its chance comes up: an entry suiting now from its table, as many as
/// the encounter's size, and its companions at their chances as its escorts.
/// A harassing generator never generates here: the possession facts it waits
/// on are not kept yet.
fn spawn_encounter(
    In(attempt): In<EncounterTry>,
    mut commands: Commands,
    levels: Query<(&LevelNavigation, &MonsterBodies)>,
    population: Population,
    roster: Single<&crate::game::party::roster::PartyRoster, With<PartyBody>>,
    characters: Query<(&crate::game::characters::Calling, Has<crate::game::npcs::CompanionOf>)>,
    obstacles: WorldObstacles,
    definitions: Res<Assets<MonsterBody>>,
    mut configs: ResMut<Assets<WalkerMotionConfig>>,
    clock: Res<GameClock>,
    difficulty: Res<Difficulty>,
    mut rng: ResMut<GameRng>,
    content: Res<crate::game::data::Catalogs>,
) -> Result {
    let EncounterTry { root, at, party_feet, tables, table, room_after_retire, chance, harasses } =
        attempt;
    if room_after_retire.is_some_and(|room| population.count(root) >= room)
        || chance.is_some_and(|chance| population.occupied(root, at) || rng.below(100) as i32 >= chance)
        // Harassment's possession gate is not implemented yet.
        || harasses
    {
        return Ok(());
    }
    let (navigation, bodies) = levels.get(root)?;
    let party_level = crate::game::party::mean_level(roster.iter().map(|member| {
        let (calling, companion) = characters.get(member).unwrap();
        (calling.level(), companion)
    }));
    let Some(chosen) = choose_entry(&tables[table], party_level, !clock.is_day(), &mut rng) else {
        return Ok(());
    };
    let species = &content.species;
    let id = chosen.species;
    let kind = &species[id];
    // One whose body is not ready yet does not come.
    let Some(body) = bodies.get(id, &definitions) else { return Ok(()) };
    let mut escorts = [None; 2];
    for (escort, (id, chance)) in escorts.iter_mut().zip(kind.companions.into_iter().flatten()) {
        let Some(body) = bodies.get(id, &definitions) else { return Ok(()) };
        *escort = Some((id, chance, body));
    }
    let count = group_size(kind, party_level, *difficulty, &mut rng);
    let mut spawn = |members, script: Option<&str>, leader, rng: &mut GameRng| {
        let group = spawn_group(
            &mut commands,
            root,
            members,
            (at, party_feet),
            &content,
            navigation,
            &mut configs,
            &obstacles,
            script,
            rng,
        )?;
        if let Some(leader) = leader {
            commands.entity(group).insert(EscortOf(leader));
        } else {
            commands.entity(group).insert(Encounter { spawned: clock.ms / 1000 });
        }
        Some(group)
    };
    let Some(leader) = spawn((id, count, kind, body), Some(&chosen.script), None, &mut rng) else {
        return Ok(());
    };
    for (id, chance, body) in escorts.into_iter().flatten() {
        if rng.below(100) < u32::from(chance) {
            let kind = &species[id];
            let count = rng.roll(kind.group_size);
            spawn((id, count, kind, body), None, Some(leader), &mut rng);
        }
    }
    debug!(level = ?root, group = ?leader, "generated encounter");
    Ok(())
}

/// An encounter wiped out is written off, and in a fight it costs the
/// budget one (retail `UnregisterActiveEncounterGroup`).
pub fn write_off_wiped_out(
    mut commands: Commands,
    definitions: super::level::PlayedLevel,
    levels: Single<(Entity, &mut EncounterBudget), With<InPlay>>,
    groups: Query<(Entity, &LevelOwned, Option<&GroupMembers>), With<Encounter>>,
    monsters: Query<&crate::game::characters::Vitals, With<Monster>>,
    battle: Option<Res<crate::game::combat::Battle>>,
) {
    let (root, mut budget) = levels.into_inner();
    let Some(level) = definitions.of(root) else { return };
    let limits = &level.encounters.limits;
    for (entity, owner, members) in &groups {
        if owner.0 != root {
            continue;
        }
        let gone = members.is_none_or(|members| {
            members.iter().all(|member| monsters.get(member).is_ok_and(|vitals| vitals.is_dead()))
        });
        if gone {
            commands.entity(entity).remove::<Encounter>();
            if battle.is_some() {
                budget.0 -= 1;
                budget.0 = clamp(budget.0, limits);
            }
        }
    }
}
