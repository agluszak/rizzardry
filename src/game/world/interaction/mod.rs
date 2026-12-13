//! Locks and traps on devices, and the short-lived interaction in which the
//! party works on one or looks through a container (decomp
//! `MainGameScreen.cpp` lock and trap panels, `Traps.cpp`).
//!
//! The device owns what is settled: whether its lock or trap still stands,
//! the trap's type once rolled, and its contents. A [`DeviceInteraction`]
//! entity owns the attempt in progress: who holds which tumbler, which trap
//! components are disarmed and what each member's inspection made of them.
//! It is related to its device ([`AttemptOn`]), so it ends with the device or
//! its level, and every request names the attempt it was made for, so a
//! request left over from an attempt that has ended changes nothing.
//! Leaving the interaction forgets those, as retail's panels do. What the
//! party does to the attempt is a [`DeviceAction`] at it. Its observer
//! validates the actor and commits costs and consequences at once;
//! retail's progress bars and tumbler animations are presentation and do
//! not delay the outcome.
//!
//! Knock-Knock, Divine Trap and tools share source validation and payment. Traps
//! whose missile, poison, hearing or summoning prerequisites remain unported
//! are refused before spending RNG or changing the device.

use bevy::prelude::*;

use super::level::{LevelOwned, PlayedLevel};
use super::triggers::{Device, DoorState};
use crate::content::characters::{Attribute, Skill};
use crate::content::level::{Lock, TRAP_TYPES};
use crate::game::actors::{Abilities, Attributes, CanAct, Skills};
use crate::game::characters::{Calling, Practise, Vitals, skill_available};
use crate::game::combat::Battle;
use crate::game::data::Catalogs;
use crate::game::difficulty::Difficulty;
use crate::game::magic::Outcome;
use crate::game::magic::casting::{MagicNews, Report};
use crate::game::magic::may::Refusal;
use crate::game::magic::reach::Aim;
use crate::game::magic::workings;
use crate::game::rng::GameRng;
use crate::game::time::GameClock;

/// The parts a trap is built from; each type uses a few of them.
pub const COMPONENTS: usize = 8;

/// A kind of trap: its row in `assets/tables/traps.ron`.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrapKind {
    /// The spell it discharges at the party when it is sprung.
    pub spell: crate::content::spells::SpellId,
    /// How hard its kind is.
    pub grade: u32,
    /// The components it is built from, counted from 0.
    parts: Vec<usize>,
}

impl TrapKind {
    /// Whether it is built with a component.
    pub fn has(&self, component: usize) -> bool {
        self.parts.contains(&component)
    }
}

static TRAPS: std::sync::LazyLock<Vec<TrapKind>> = std::sync::LazyLock::new(|| {
    let kinds: Vec<TrapKind> = ron::from_str(include_str!("../../../../assets/tables/traps.ron"))
        .expect("assets/tables/traps.ron is a table of traps");
    assert_eq!(kinds.len(), TRAP_TYPES, "a row for each kind of trap a level can name");
    kinds
});

/// A kind of trap by the number a level's record gives it.
pub fn trap_kind(kind: u8) -> &'static TrapKind {
    &TRAPS[usize::from(kind)]
}

/// The skill a trap of each authored grade asks for (retail `g_table2`).
const GRADE_SKILL: [i32; 11] = [10, 25, 35, 40, 50, 60, 70, 80, 90, 100, 110];

/// The party remarks on a trap again once this much game time has passed
/// since it last faced it (retail: 0x3840 seconds).
const REMARK_AGAIN_MS: u64 = 4 * crate::game::time::HOUR_MS;

/// Forcing a lock costs this much stamina and needs at least as much
/// (retail `FatigueCharacter(slot, 0x50)`).
const FORCE_STAMINA: u32 = 80;
/// Strength above this adds to the chance to force a lock.
const FORCE_STRENGTH: u32 = 50;

/// The lock or trap still standing on a device; removed once it is picked,
/// forced or disarmed. Its authored kind and grade stay in the definition.
#[derive(Component, Clone, Debug, PartialEq)]
pub struct Guarded {
    /// The trap rolled on first encounter, if none was authored.
    rolled_trap: Option<u8>,
    /// Game time the party last faced it.
    pub faced_at: Option<u64>,
    /// Remaining practice opportunities; leaving the panel does not reset them.
    pub practice_left: u8,
}

impl Guarded {
    fn trap(&self, lock: Lock) -> Option<(u8, u8)> {
        match lock {
            Lock::Trap { difficulty, kind } => Some((kind.or(self.rolled_trap)?, difficulty)),
            _ => None,
        }
    }

    pub fn new(lock: Lock) -> Self {
        let practice_left = match lock {
            Lock::Trap { .. } => 0,
            Lock::Pickable { difficulty } => difficulty.clamp(2, 8) * 3,
        };
        Guarded { rolled_trap: None, faced_at: None, practice_left }
    }
}

/// Read a device's immutable lock definition beside its mutable barrier.
#[derive(bevy::ecs::system::SystemParam)]
pub struct Locks<'w, 's> {
    devices: Query<'w, 's, (&'static Device, &'static LevelOwned)>,
    levels: PlayedLevel<'w, 's>,
}

impl Locks<'_, '_> {
    fn lock(&self, entity: Entity) -> Option<Lock> {
        let (device, owner) = self.devices.get(entity).ok()?;
        device.authored(owner, &self.levels).ok()?.lock
    }

    pub fn trap(&self, entity: Entity, guard: &Guarded) -> Option<(u8, u8)> {
        guard.trap(self.lock(entity)?)
    }
}

/// The interaction under way with one device, on an entity of its own: the
/// attempt. While it lasts the party stays put; it ends when the party
/// leaves it, the device opens or goes, the party travels or a fight begins.
/// There is at most one.
#[derive(Component, Debug)]
#[require(Name::new("Device attempt"))]
pub struct DeviceInteraction {
    pub work: Work,
}

/// The device an attempt works on.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[relationship(relationship_target = DeviceAttempt)]
pub struct AttemptOn(pub Entity);

/// The attempt under way on a device, despawned with it.
#[derive(Component, Debug)]
#[relationship_target(relationship = AttemptOn, linked_spawn)]
pub struct DeviceAttempt(Entity);

/// The attempt under way and its device, if any.
pub fn current(world: &World) -> Option<(Entity, Entity)> {
    let mut attempts =
        world.try_query_filtered::<(Entity, &AttemptOn), With<DeviceInteraction>>()?;
    attempts.iter(world).next().map(|(attempt, on)| (attempt, on.0))
}

#[derive(Debug)]
pub enum Work {
    Picking(Picking),
    Disarming(Disarming),
    /// Looking through a container's contents (retail's item picker).
    Looting,
}

/// A pin has one owner and one hold policy, never parallel state arrays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tumbler {
    Down,
    Held(Entity),
    Sealed(Entity),
}
impl Tumbler {
    pub fn raised(self) -> bool {
        self != Self::Down
    }
}

/// A lock being picked: each tumbler stays up while the member who set it
/// keeps working. A different member's first pick drops them.
#[derive(Debug, Clone, PartialEq)]
pub struct Picking {
    pub tumblers: Vec<Tumbler>,
}

impl Picking {
    fn new(difficulty: u8) -> Self {
        let tumblers = usize::from(difficulty).clamp(2, 8);
        Picking { tumblers: vec![Tumbler::Down; tumblers] }
    }
}

/// A trap being disarmed.
#[derive(Debug, Clone, PartialEq)]
pub struct Disarming {
    pub disarmed: [bool; COMPONENTS],
    pub divine_power: u32,
    /// What each member's inspection made of each component.
    pub observations: Vec<(Entity, [Observation; COMPONENTS])>,
}

impl Disarming {
    pub fn inspection_chance(&self, skill: Option<u32>, grade: u8, difficulty: Difficulty) -> u32 {
        trap_chance(skill.map(|s| s + self.divine_power * 6), grade, difficulty) as u32
    }
    pub fn disarm_chance(&self, skill: Option<u32>, grade: u8, difficulty: Difficulty) -> u32 {
        let chance =
            trap_chance(skill.map(|s| s + self.divine_power.div_ceil(2) * 6), grade, difficulty)
                as u32;
        chance * chance / 100
    }

    pub fn observed(&self, member: Entity) -> Option<&[Observation; COMPONENTS]> {
        self.observations.iter().find(|(m, _)| *m == member).map(|(_, seen)| seen)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Observation {
    Absent,
    Present,
    Unknown,
}

/// What came of facing or working on a device, for presentation.
#[derive(Message, Clone, Debug, PartialEq)]
pub enum LockNews {
    /// The device is locked: the lock panel opens.
    Locked,
    /// A trap stands in the way; `remark` when the party comments on it.
    Trapped {
        remark: bool,
    },
    /// Neither while fighting.
    NotInCombat,
    /// A tumbler went up; `dropped` when others fell meanwhile.
    Tumbler {
        dropped: bool,
    },
    Picked,
    Forced {
        member: Entity,
    },
    NotForced {
        member: Entity,
    },
    Inspected,
    ComponentDisarmed {
        component: usize,
    },
    Disarmed {
        trap: u8,
    },
    /// The device stays guarded because discharge cannot yet be resolved.
    UnsupportedTrap,
    Sprung {
        trap: u8,
        destroyed: bool,
    },
}

/// Why magic cannot be aimed at an attempt, or a trap not be worked on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unable {
    /// No such interaction, or not this kind of work.
    NotNow,
    UnsupportedTrap,
}

/// The Locks & Traps level of a member who can act, if they have the skill
/// to use: one whose calling opens it to them, or who has a level in it
/// (retail `GetPartySlotLocksTrapsLevel`).
pub fn lock_skill(
    calling: &Calling,
    abilities: &Abilities,
    skills: &Skills,
    can_act: bool,
) -> Option<u32> {
    let skill = Skill::LocksAndTraps;
    let level = skills[skill];
    (can_act && (skill_available(calling, abilities, skill) || level > 0)).then_some(level)
}

/// A member's chance in 100 to inspect a trap, or to disarm one of its
/// components before squaring (retail `GetTrapInteractionChance`).
pub fn trap_chance(skill: Option<u32>, difficulty: u8, setting: Difficulty) -> i32 {
    let skill = skill.map_or(-1, |s| s as i32) - GRADE_SKILL[usize::from(difficulty.min(10))];
    (skill * 3 / 2 + (11 - setting as i32) * 10).clamp(0, 99)
}

/// The chance in 100 of a member who can act to force a lock with this many
/// tumblers, if they have the stamina and strength to try (retail `W8LockInteraction::AttemptForce`).
pub fn force_chance(
    strength: u32,
    vitals: &Vitals,
    tumblers: usize,
    setting: Difficulty,
) -> Option<u32> {
    if vitals.stamina.current < FORCE_STAMINA || strength <= FORCE_STRENGTH {
        return None;
    }
    let divisor = (setting as usize + tumblers - 1).clamp(2, 8);
    Some((strength - FORCE_STRENGTH) >> (divisor - 2))
}

/// A device's lock or trap stops its use.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Confront {
    #[event_target]
    pub device: Entity,
}

/// A device's lock or trap stops its use: start working on it (retail
/// `OpenLockInteraction`, `OpenTrapInteraction`), unless something is being
/// worked on already, or in a fight. Facing a trap rolls its type the first
/// time.
fn confront(
    confront: On<Confront>,
    mut guarded: Query<&mut Guarded>,
    locks: Locks,
    attempts: Query<(), With<DeviceInteraction>>,
    battle: Option<Res<Battle>>,
    clock: Res<GameClock>,
    mut rng: ResMut<GameRng>,
    mut news: MessageWriter<LockNews>,
    mut commands: Commands,
) -> Result {
    let mut guarded = guarded.get_mut(confront.device)?;
    if !attempts.is_empty() {
        return Ok(());
    }
    if battle.is_some() {
        news.write(LockNews::NotInCombat);
        return Ok(());
    }
    let lock = locks.lock(confront.device).ok_or("a guarded device has a lock")?;
    let work = match lock {
        Lock::Pickable { difficulty } => {
            news.write(LockNews::Locked);
            Work::Picking(Picking::new(difficulty))
        }
        Lock::Trap { difficulty, kind } => {
            let remark = guarded.faced_at.is_none_or(|at| clock.ms - at > REMARK_AGAIN_MS);
            guarded.faced_at = Some(clock.ms);
            if kind.is_none() && guarded.rolled_trap.is_none() {
                guarded.rolled_trap = Some(roll_trap(difficulty, &mut rng));
            }
            news.write(LockNews::Trapped { remark });
            Work::Disarming(Disarming {
                disarmed: [false; COMPONENTS],
                divine_power: 0,
                observations: vec![],
            })
        }
    };
    commands.spawn((DeviceInteraction { work }, AttemptOn(confront.device)));
    Ok(())
}

/// Retail `SelectTrapType`: draw types until one's grade lies within four
/// below the authored grade (at least 1).
fn roll_trap(difficulty: u8, rng: &mut GameRng) -> u8 {
    let budget = u32::from(difficulty).max(1);
    loop {
        let trap = rng.below(TRAP_TYPES as u32) as u8;
        let grade = trap_kind(trap).grade;
        if grade <= budget && grade + 4 >= budget {
            return trap;
        }
    }
}

#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct DeviceAction {
    #[event_target]
    pub attempt: Entity,
    pub action: Action,
}

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Pick { actor: Entity, tumbler: usize },
    Force(Entity),
    Inspect { actor: Entity, component: Option<usize> },
    Spring(Option<Entity>),
    ReleasePins(Entity),
    Leave,
}

/// Whether a trap may be worked on: it still stands, and its discharge can
/// be resolved. One that cannot stays guarded: nothing that could set it off
/// is attempted.
fn ready(trap: u8, content: &Catalogs, news: &mut MessageWriter<LockNews>) -> bool {
    crate::game::magic::traps::validate(trap, content)
        .inspect_err(|_| {
            news.write(LockNews::UnsupportedTrap);
        })
        .is_ok()
}

fn work(
    request: On<DeviceAction>,
    mut attempts: Query<(&mut DeviceInteraction, &AttemptOn)>,
    mut guards: Query<&mut Guarded>,
    locks: Locks,
    mut members: Query<(&Calling, &Abilities, &Skills, &Attributes, &mut Vitals, Has<CanAct>)>,
    party: Query<(), With<crate::game::party::roster::PartyMember>>,
    entering: Query<(), With<super::level::Destination>>,
    battle: Option<Res<Battle>>,
    (content, setting): (Option<Res<Catalogs>>, Res<Difficulty>),
    mut rng: ResMut<GameRng>,
    mut news: MessageWriter<LockNews>,
    mut commands: Commands,
) -> Result {
    let DeviceAction { attempt, action } = *request;
    if matches!(action, Action::Leave) {
        commands.entity(attempt).try_despawn();
        return Ok(());
    }
    let (mut interaction, &AttemptOn(device)) = attempts.get_mut(attempt)?;
    if !entering.is_empty() || battle.is_some() {
        return Ok(());
    }
    let skill = |actor| {
        let (calling, abilities, skills, _, _, can_act) = members.get(actor).ok()?;
        lock_skill(calling, abilities, skills, can_act)
    };
    let mut guarded_trap = || {
        let (kind, grade) = locks.trap(device, guards.get(device).ok()?)?;
        ready(kind, content.as_deref()?, &mut news).then_some((kind, grade))
    };
    match (action, &mut interaction.work) {
        (Action::Pick { actor, tumbler }, Work::Picking(picking)) => {
            let Some(skill) = skill(actor) else { return Ok(()) };
            if picking.tumblers.get(tumbler).is_none_or(|pin| pin.raised()) {
                return Ok(());
            }
            for pin in &mut picking.tumblers {
                if matches!(*pin, Tumbler::Held(holder) if holder != actor) {
                    *pin = Tumbler::Down;
                }
            }
            let penalty = 5 * *setting as u32;
            let chance = (skill + 5).max(penalty) - penalty;
            let mut dropped = false;
            for held in &mut picking.tumblers {
                if *held == Tumbler::Held(actor) && chance <= rng.below(100) {
                    *held = Tumbler::Down;
                    dropped = true;
                }
            }
            picking.tumblers[tumbler] = Tumbler::Held(actor);
            // The device's practice is finite; leaving the panel does not renew it.
            if rng.below(5) == 0
                && let Ok(mut guarded) = guards.get_mut(device)
                && guarded.practice_left > 0
            {
                guarded.practice_left -= 1;
                commands.trigger(Practise { member: actor, skill: Skill::LocksAndTraps, usage: 1 });
            }
            news.write(LockNews::Tumbler { dropped });
            if picking.tumblers.iter().all(|pin| pin.raised()) {
                news.write(LockNews::Picked);
                overcome(attempt, device, &mut commands);
            }
        }
        (Action::Force(member), Work::Picking(picking)) => {
            let (_, _, _, a, mut vitals, can_act) = members.get_mut(member)?;
            let Some(chance) =
                force_chance(a[Attribute::Strength], &vitals, picking.tumblers.len(), *setting)
                    .filter(|_| can_act)
            else {
                return Ok(());
            };
            vitals.tire(FORCE_STAMINA);
            if rng.below(100) < chance {
                news.write(LockNews::Forced { member });
                overcome(attempt, device, &mut commands);
            } else {
                news.write(LockNews::NotForced { member });
            }
        }
        (Action::Inspect { actor, component }, Work::Disarming(trap)) => {
            let Some((kind_id, grade)) = guarded_trap() else { return Ok(()) };
            let kind = trap_kind(kind_id);
            let Some(skill) = skill(actor) else { return Ok(()) };
            if let Some(component) = component {
                if component >= COMPONENTS || trap.disarmed[component] {
                    return Ok(());
                }
                if !kind.has(component)
                    || rng.below(100) >= trap.disarm_chance(Some(skill), grade, *setting)
                {
                    commands.run_system_cached_with(sprung, (attempt, Some(actor)));
                    return Ok(());
                }
                trap.disarmed[component] = true;
                commands.trigger(Practise { member: actor, skill: Skill::LocksAndTraps, usage: 1 });
                news.write(LockNews::ComponentDisarmed { component });
                if (0..COMPONENTS).all(|part| !kind.has(part) || trap.disarmed[part]) {
                    news.write(LockNews::Disarmed { trap: kind_id });
                    overcome(attempt, device, &mut commands);
                }
            } else {
                let chance = trap.inspection_chance(Some(skill), grade, *setting);
                if rng.below(100) >= chance {
                    commands.run_system_cached_with(sprung, (attempt, Some(actor)));
                    return Ok(());
                }
                commands.trigger(Practise { member: actor, skill: Skill::LocksAndTraps, usage: 1 });
                let seen = std::array::from_fn(|column| {
                    if rng.below(100) >= chance {
                        Observation::Unknown
                    } else if kind.has(column) {
                        Observation::Present
                    } else {
                        Observation::Absent
                    }
                });
                match trap.observations.iter_mut().find(|(member, _)| *member == actor) {
                    Some((_, previous)) => *previous = seen,
                    None => trap.observations.push((actor, seen)),
                }
                news.write(LockNews::Inspected);
            }
        }
        (Action::Spring(actor), Work::Disarming(_)) => {
            if guarded_trap().is_some() {
                commands.run_system_cached_with(sprung, (attempt, actor));
            }
        }
        (Action::ReleasePins(actor), Work::Picking(picking)) if party.contains(actor) => {
            for pin in &mut picking.tumblers {
                if *pin == Tumbler::Sealed(actor) {
                    *pin = Tumbler::Down;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Knock-Knock and Divine Trap are cast at the attempt under way, on a
/// device still guarded: a lock being picked, or a trap the game resolves.
pub(crate) fn mark(
    In(aim): In<Aim>,
    attempts: Query<(&DeviceInteraction, &AttemptOn)>,
    guarded: Query<&Guarded>,
    locks: Locks,
    content: Res<Catalogs>,
) -> Result<Entity, Refusal> {
    let Aim::Device(on) = aim else { return Err(Refusal::NoTarget) };
    let (attempt, device) = attempts.get(on).map_err(|_| Refusal::NoTarget)?;
    let guard = guarded.get(device.0).map_err(|_| Refusal::NoTarget)?;
    match &attempt.work {
        Work::Picking(_) => Ok(on),
        Work::Disarming(_) => {
            let (kind, _) = locks.trap(device.0, guard).ok_or(Refusal::NoTarget)?;
            crate::game::magic::traps::validate(kind, &content)
                .map_err(|_| Refusal::Unsupported)?;
            Ok(on)
        }
        Work::Looting => Err(Refusal::NoTarget),
    }
}

/// A cast aimed at the attempt under way, paid for and rolled as any other,
/// does what it is for: Knock-Knock reaches a few tumblers at random and
/// seals each it moves, or drops them on a backfire (the reaching is
/// [`workings::knock`]); Divine Trap helps those who look the trap over; any
/// other disarms the trap or sets it off on its caster. A fizzle does
/// nothing.
pub(crate) fn cast_at(
    In((attempt, report, strength, divine)): In<(
        Entity,
        Report,
        crate::game::magic::Strength,
        bool,
    )>,
    mut attempts: Query<(&mut DeviceInteraction, &AttemptOn)>,
    guards: Query<&Guarded>,
    locks: Locks,
    mut rng: ResMut<GameRng>,
    (mut news, mut told): (MessageWriter<LockNews>, MessageWriter<MagicNews>),
    mut commands: Commands,
) -> Result {
    let caster = report.caster;
    let (outcome, level) = (report.outcome, workings::level(strength));
    told.write(MagicNews::Done(report));
    let (mut interaction, &AttemptOn(device)) = attempts.get_mut(attempt)?;
    if outcome == Outcome::Fizzled {
        return Ok(());
    }
    match &mut interaction.work {
        Work::Disarming(trap) if divine => trap.divine_power = level,
        Work::Picking(picking) => {
            let mut dropped = false;
            for tumbler in workings::knock(&mut rng, picking.tumblers.len(), level) {
                let pin = &mut picking.tumblers[tumbler];
                if outcome == Outcome::Backfired {
                    dropped |= pin.raised();
                    *pin = Tumbler::Down;
                } else {
                    *pin = Tumbler::Sealed(caster);
                }
            }
            news.write(LockNews::Tumbler { dropped });
            if picking.tumblers.iter().all(|pin| pin.raised()) {
                news.write(LockNews::Picked);
                overcome(attempt, device, &mut commands);
            }
        }
        Work::Disarming(_) => {
            let Some((trap, grade)) = locks.trap(device, guards.get(device)?) else {
                return Ok(());
            };
            if workings::disarms(&mut rng, level, grade, outcome) {
                news.write(LockNews::Disarmed { trap });
                overcome(attempt, device, &mut commands);
            } else {
                commands.run_system_cached_with(sprung, (attempt, Some(caster)));
            }
        }
        Work::Looting => {}
    }
    Ok(())
}

/// A trap goes off: it discharges at the living of the party, and the
/// attempt ends. A discharge that destroys the trap leaves the device open.
fn sprung(
    In((attempt, by)): In<(Entity, Option<Entity>)>,
    attempts: Query<(&DeviceInteraction, &AttemptOn)>,
    guards: Query<&Guarded>,
    locks: Locks,
    roster: Single<&crate::game::party::roster::PartyRoster>,
    vitals: Query<&Vitals>,
    content: Res<Catalogs>,
    mut rng: ResMut<GameRng>,
    mut news: MessageWriter<LockNews>,
    mut commands: Commands,
) -> Result {
    // Only a trap being disarmed is sprung by the attempt.
    let (DeviceInteraction { work: Work::Disarming(_) }, &AttemptOn(device)) =
        attempts.get(attempt)?
    else {
        return Ok(());
    };
    let Some((trap, grade)) = locks.trap(device, guards.get(device)?) else { return Ok(()) };
    let living =
        roster.iter().filter(|&member| vitals.get(member).is_ok_and(|v| !v.is_dead())).collect();
    let (destroyed, strike, victims) =
        crate::game::magic::traps::discharge((trap, grade), (living, by), &content, &mut rng);
    crate::game::magic::landed::instant(&mut commands, strike, victims);
    news.write(LockNews::Sprung { trap, destroyed });
    if destroyed {
        overcome(attempt, device, &mut commands);
    } else {
        commands.entity(attempt).despawn();
    }
    Ok(())
}

/// Clear the barrier before running the device again.
fn overcome(attempt: Entity, device: Entity, commands: &mut Commands) {
    commands.queue(move |world: &mut World| {
        if let Some(&AttemptOn(on)) = world.get::<AttemptOn>(attempt)
            && on == device
        {
            world.despawn(attempt);
            world.entity_mut(device).remove::<Guarded>();
            if let Some(mut door) = world.get_mut::<DoorState>(device) {
                door.locked = false;
            }
            world.trigger(super::triggers::Activate { device, by: super::triggers::By::Level });
        }
    });
}

/// The device attempt magic may be aimed at now: the one under way, unless
/// the party is looting what it opened. `requested` is the attempt the
/// caller means; it is refused when another, or none, is under way.
pub fn magic_attempt(world: &World, requested: Option<Entity>) -> Result<Option<Entity>, Unable> {
    match current(world) {
        Some((attempt, _)) => {
            let looting = matches!(
                world.get::<DeviceInteraction>(attempt).map(|i| &i.work),
                Some(Work::Looting)
            );
            if looting || requested.is_some_and(|requested| requested != attempt) {
                return Err(Unable::NotNow);
            }
            Ok(Some(attempt))
        }
        None if requested.is_some() => Err(Unable::NotNow),
        None => Ok(None),
    }
}

/// Travel and fights end the attempt under way (its device's own end takes
/// the attempt with it through [`DeviceAttempt`]).
pub fn end_attempts(
    _: On<Add<(super::level::Destination, Battle)>>,
    attempts: Query<Entity, With<DeviceInteraction>>,
    mut commands: Commands,
) {
    for attempt in &attempts {
        commands.entity(attempt).despawn();
    }
}

pub fn plugin(app: &mut App) {
    app.add_observer(confront).add_observer(work).add_observer(super::containers::take);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::characters::{Gender, Profession, Race};
    use crate::game::world::triggers::{Activate, By};

    /// A lock of two tumblers, picked by one skilled enough never to drop a
    /// pin: the first leaves it locked, the second opens it, and the device
    /// runs.
    #[test]
    fn a_lock_opens_once_every_tumbler_is_up_and_its_device_runs() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<GameRng>()
            .init_resource::<Difficulty>()
            .init_resource::<Catalogs>()
            .init_resource::<Assets<crate::content::level::LevelDefinition>>()
            .add_message::<LockNews>()
            .add_message::<MagicNews>()
            .init_resource::<Ran>()
            .add_observer(|run: On<Activate>, mut ran: ResMut<Ran>| ran.0.push(*run.event()))
            .add_plugins((plugin, crate::game::actors::plugin));
        let world = app.world_mut();
        let thief =
            crate::game::characters::born("Thief", Race::Human, Gender::Male, Profession::Rogue);
        let member = world.spawn(thief).id();
        world.get_mut::<crate::game::characters::Training>(member).unwrap().0
            [Skill::LocksAndTraps] = 100;
        crate::game::party::roster::test_party(world, &[member]);
        world.run_schedule(crate::game::actors::Settle);
        let lock = Lock::Pickable { difficulty: 2 };
        let door = world.spawn(Guarded::new(lock)).id();
        let attempt = world
            .spawn((DeviceInteraction { work: Work::Picking(Picking::new(2)) }, AttemptOn(door)))
            .id();
        world.flush();
        world.trigger(DeviceAction { attempt, action: Action::Pick { actor: member, tumbler: 0 } });
        world.flush();
        assert!(world.get::<Guarded>(door).is_some(), "one pin up of two");
        world.trigger(DeviceAction { attempt, action: Action::Pick { actor: member, tumbler: 1 } });
        world.flush();
        assert!(world.get::<Guarded>(door).is_none());
        assert!(world.get_entity(attempt).is_err(), "the attempt is over");
        let ran = &world.resource::<Ran>().0;
        assert!(matches!(ran.as_slice(), [run] if run.device == door && run.by == By::Level));
    }

    #[derive(Resource, Default)]
    struct Ran(Vec<Activate>);
}
