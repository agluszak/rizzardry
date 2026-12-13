//! Resolve the swings of each accepted attack before the next moment.

use bevy::ecs::system::{InMut, SystemParam};
use bevy::prelude::*;

use super::action::Fights;
use super::approach::{CombatMove, MoveGoal};
use super::attack::{self, Surprise};
use super::effort::{Effort, Exerted, Tires};
use super::monster::close;
use super::turn::{
    AttacksLeft, Berserk, Guards, Interceptions, Lightning, Moved, NextMoment, Ordered, Spotted,
    Waited,
};
use super::{Announcement, Battle, CombatNews, Combatants, Round};
use crate::content::characters::{Attribute, Skill, Trait};
use crate::content::items::{AttackEffects, AttackMode};
use crate::game::actors::arm::{Arm, Arms, Grip};
use crate::game::actors::{
    Abilities, Against, Armour, ArmourPart, ArmourParts, Attributes, CanFight, HitPlaces, Laid,
    Laying, Level, Mastery, Nature, Places, Reduction, Skills, Traits, VulnerableFromBehind,
    fatigue, reaches,
};
use crate::game::characters::{
    Calling, Condition, Conditions, Practise, Vitals, scale_by_level, skill_available,
};
use crate::game::difficulty::Difficulty;
use crate::game::hits::definitions::{Blow, Rows};
use crate::game::hits::effects;
use crate::game::hits::{Effect, strike_now};
use crate::game::inventory::WeaponSlot;
use crate::game::items::{Burden, Items, Spend, missile, weapon_skill};
use crate::game::magic::Strength;
use crate::game::npcs::Embodies;
use crate::game::party::formation::Formation;
use crate::game::party::roster::{PartyMember, PartyRoster};
use crate::game::rng::GameRng;
use crate::game::world::hostility::{self, Provocation, Sides, Stance, StandingBody};
use crate::game::world::navigation::Walker;
use crate::game::world::obstacles::WorldObstacles;

/// Set only while an attack's immediate effects are resolving.
#[derive(Component)]
pub(crate) struct Attacking;

#[derive(Clone, Copy)]
struct Attack {
    actor: Entity,
    arm: usize,
    target: Entity,
    mode: AttackMode,
    fury: bool,
}

#[derive(Default)]
struct Tally {
    hits: u32,
    damage: u32,
    effects: Vec<Effect>,
}

/// What became of a swing.
#[derive(Clone, Copy, Debug)]
enum Fate {
    Missed,
    /// It reaches its target with `roll`. It `lands` when the aim is at
    /// least the roll (or it is sure, or a shot that struck), and is `sure`
    /// through armour.
    Reached {
        roll: u32,
        lands: bool,
        sure: bool,
    },
    /// It goes astray onto a bystander, with a fresh roll, and lands.
    Astray {
        victim: Entity,
        roll: u32,
    },
}

/// A swing uses the actor's current allegiance and remaining attacks.
pub(super) fn strikes(
    In((actor, fights)): In<(Entity, Fights)>,
    mut commands: Commands,
    actors: Query<(Has<Berserk>, Has<AttacksLeft>, Has<PartyMember>, &Conditions)>,
) -> Result {
    let (insane, has_attacks, member, conditions) = actors.get(actor)?;
    if !has_attacks {
        commands.run_system_cached_with(super::turn::take_up_attacks, actor);
    }
    let stance = if insane { Stance::Friendly } else { Stance::Hostile };
    let as_actor = if member {
        SearchAs::Member { fellows: insane || conditions.has(Condition::Turncoat) }
    } else {
        SearchAs::Monster
    };
    begin(&mut commands, actor, fights, stance, as_actor);
    Ok(())
}

/// Who chooses the attack, and what to do when there is no target.
#[derive(Clone, Copy)]
pub(super) enum SearchAs {
    Monster,
    Member { fellows: bool },
    Insane { member: bool },
}

#[derive(Clone, Copy)]
struct Way {
    arm: usize,
    target: Entity,
    modes: enumset::EnumSet<AttackMode>,
}

enum Search {
    Strike(Attack),
    Wait,
    Nobody { evaded: bool, nearest: Option<Entity> },
}

fn practise(
    actor: Entity,
    skill: Skill,
    trained: &Query<(&Calling, &Abilities)>,
    commands: &mut Commands,
) {
    let may =
        |(calling, abilities): (&Calling, &Abilities)| skill_available(calling, abilities, skill);
    if trained.get(actor).is_ok_and(may) {
        commands.trigger(Practise { member: actor, skill, usage: 1 });
    }
}

/// Whether one is on the move, its guard down to blows that close in: a
/// member while the party runs, anyone else walking this round.
fn moving(member: bool, walking: bool, round: &Round) -> bool {
    if member { round.pace == Some(super::PartyPace::Run) } else { walking }
}

pub(super) fn begin(
    commands: &mut Commands,
    actor: Entity,
    fights: Fights,
    stance: Stance,
    as_actor: SearchAs,
) {
    commands.run_system_cached(super::turn::pause);
    commands.queue(move |world: &mut World| -> Result {
        let fellows = match as_actor {
            SearchAs::Monster => false,
            SearchAs::Member { fellows } | SearchAs::Insane { member: fellows } => fellows,
        };
        let search = world.run_system_cached_with(seek, (actor, stance, fellows, fights))?;
        match search {
            Search::Strike(_) | Search::Wait => {
                match as_actor {
                    SearchAs::Member { .. } => {
                        let (): () =
                            world.run_system_cached_with(super::other_set::found, actor)?;
                    }
                    SearchAs::Insane { .. } => {
                        world.run_system_cached_with(super::action::turned_berserk, actor)?;
                    }
                    SearchAs::Monster => {}
                }
                let (): () = match search {
                    Search::Strike(attack) => {
                        world.run_system_cached_with(open, (attack, stance))?
                    }
                    _ => world.run_system_cached_with(wait, actor)?,
                };
            }
            Search::Nobody { evaded, nearest } => match as_actor {
                SearchAs::Monster => {
                    let (): () = world.run_system_cached_with(close_in, (actor, nearest))?;
                }
                SearchAs::Member { .. } => {
                    let (): () = world.run_system_cached_with(
                        super::other_set::nobody,
                        (actor, fights, evaded),
                    )?;
                }
                SearchAs::Insane { .. } => {
                    world.run_system_cached_with(super::action::fit_instead, (actor, evaded))?;
                }
            },
        }
        Ok(())
    });
}

/// Search in hand order. Ordered actors prefer healthy targets within the
/// party's reach and then the nearest; monsters weigh each viable mode
/// equally, alongside waiting when allowed. Roll Stealth once per target.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn seek(
    In((actor, seeks, fellows, fights)): In<(Entity, Stance, bool, Fights)>,
    mut commands: Commands,
    actors: Query<(StandingBody, Has<Ordered>)>,
    sides: Sides,
    candidates: Query<(&Vitals, StandingBody, &Skills, &Conditions, Option<&Arms>)>,
    fight: Single<Option<&Combatants>, With<Battle>>,
    roster: Single<&PartyRoster>,
    mut weapons: Query<(Option<&mut AttacksLeft>, &Arms)>,
    npcs: Query<(), With<Embodies>>,
    trained: Query<(&Calling, &Abilities)>,
    places: Places,
    formation: Single<&Formation>,
    obstacles: WorldObstacles,
    mut rng: ResMut<GameRng>,
) -> Result<Search> {
    use crate::game::party::formation::Row;
    let (standing, ordered) = actors.get(actor)?;
    let combatants = fight.map_or(&[][..], Combatants::entities);
    let at = places.of(actor);
    let mut sought = Vec::new();
    let mut nearest = None;
    for other in fellows
        .then(|| roster.iter())
        .into_iter()
        .flatten()
        .chain((!fellows).then_some(combatants).into_iter().flatten().copied())
        .filter(|&entity| entity != actor)
    {
        let (their, theirs, skills, ailing, arms) = candidates.get(other)?;
        if their.is_dead()
            || hostility::between(standing.standing(&sides), theirs.standing(&sides)) != seeks
        {
            continue;
        }
        let stealth = skills[Skill::Stealth];
        let lost = !ordered && roster.contains(&other) && rng.below(100) < stealth * 75 / 100;
        let there = places.of(other);
        let distance = at.feet.distance_squared(there.feet);
        if nearest.is_none_or(|(_, best): (_, f32)| distance.total_cmp(&best).is_lt()) {
            nearest = Some((other, distance));
        }
        let side = at.quadrant(there.feet);
        let reached = arms.and_then(Arms::longest).is_some()
            && (side == Row::Rear
                || (!formation.occupied(side) && formation.occupied(Row::Center)));
        sought.push((other, lost, there, (ailing.worst(), !reached)));
    }
    let nearest = nearest.map(|(target, _)| target);
    let (left, held) = weapons.get_mut(actor)?;
    let Some(mut left) = left else {
        return Ok(Search::Nobody { evaded: false, nearest });
    };
    let mut evaded = Vec::new();
    let mut found = None;
    for slot in [left.due, left.due.other()] {
        if left.left[slot] == 0 {
            continue;
        }
        let mut ways = Vec::new();
        for (arm, weapon) in held.all().iter().enumerate() {
            if weapon.hand != slot {
                continue;
            }
            for &(other, lost, ref there, rating) in &sought {
                if (ordered && npcs.contains(other))
                    || !reaches(&formation, (actor, &at), (other, there), weapon.reach)
                    || (!ordered && !obstacles.clear(at.eye, there.centre))
                {
                    continue;
                }
                if lost {
                    if !evaded.contains(&other) {
                        evaded.push(other);
                    }
                    continue;
                }
                if !weapon.modes.is_empty() {
                    ways.push((
                        Way { arm, target: other, modes: weapon.modes },
                        rating,
                        at.gap(there),
                    ));
                }
            }
        }
        if !ways.is_empty() {
            found = Some((slot, ways));
            break;
        }
    }
    let missed = !evaded.is_empty();
    for member in evaded.into_iter().filter(|_| rng.below(2) == 0) {
        practise(member, Skill::Stealth, &trained, &mut commands);
    }
    let Some((slot, ways)) = found else {
        return Ok(Search::Nobody { evaded: missed, nearest });
    };
    let choice = if ordered {
        let (way, ..) = ways
            .into_iter()
            .min_by(|(_, a, gap), (_, b, other)| a.cmp(b).then_with(|| gap.total_cmp(other)))
            .unwrap();
        let mode = if fights.berserk {
            AttackMode::Berserk
        } else {
            attack::choose_mode(&mut rng, way.modes)
        };
        Some((way, mode))
    } else {
        let waits = fights.waits as usize;
        let count = ways.iter().map(|(way, ..)| way.modes.len()).sum::<usize>();
        let pick = rng.below((count + waits) as u32) as usize;
        pick.checked_sub(waits).and_then(|mut pick| {
            ways.into_iter().find_map(|(way, ..)| {
                let mode = way.modes.iter().nth(pick);
                pick = pick.saturating_sub(way.modes.len());
                Some((way, mode?))
            })
        })
    };
    let Some((Way { arm, target, .. }, mode)) = choice else {
        return Ok(Search::Wait);
    };
    left.due = slot;
    left.left[slot] -= 1;
    Ok(Search::Strike(Attack { actor, arm, target, mode, fury: fights.berserk }))
}

fn wait(In(actor): In<Entity>, mut commands: Commands) {
    commands.entity(actor).insert(Waited);
    super::turn::finish(&mut commands, actor);
    commands.trigger(Exerted { actor, effort: Effort::Wait });
}

/// With nobody to strike, one that walks and has not moved closes in: on
/// the party if it is hostile to it, on the nearest it looks for if it
/// stands with the party; charging when hurt; and acts again at twice the
/// moment now, at most 100 (retail `SetUpMonsterTurn`). Anything else
/// stands.
#[allow(clippy::type_complexity)]
fn close_in(
    In((actor, nearest)): In<(Entity, Option<Entity>)>,
    sides: Sides,
    mut commands: Commands,
    laid: Laid,
    actors: Query<(
        (Has<Moved>, Option<&Walker>, &Nature, &Conditions),
        (&Arms, StandingBody, &Vitals),
    )>,
    living: Query<(), With<Vitals>>,
    places: Places,
    round: Single<&Round, With<Battle>>,
    roster: Single<&PartyRoster>,
    mut news: MessageWriter<CombatNews>,
) -> Result {
    let ((moved, walker, nature, conditions), (furthest, standing, vitals)) = actors.get(actor)?;
    let (Some(walker), Some(stride)) = (walker, nature.stride.filter(|_| !moved)) else {
        super::turn::finish(&mut commands, actor);
        return Ok(());
    };
    let at = places.of(actor);
    let walks = !vitals.is_dead() && walker.speed > 0.0;
    let reach = furthest.longest().unwrap_or(crate::content::species::Reach::Touch);
    let goal = match standing.stance(&sides) {
        Stance::Friendly => nearest.filter(|_| walker.speed > 0.0).map(MoveGoal::Attack),
        Stance::Hostile => roster
            .iter()
            .find(|&member| living.contains(member))
            .filter(|&member| close::needs_approach(walks, reach, at.gap(&places.of(member))))
            .map(|_| MoveGoal::Party),
        Stance::Neutral => None,
    };
    let Some(goal) = goal else {
        super::turn::finish(&mut commands, actor);
        return Ok(());
    };
    // Hurt to 95 percent health or less, the monster charges.
    let charges = vitals.health.current * 100 <= vitals.health.max * 95;
    let budget = close::distance(
        stride,
        laid.for_actor(actor).stride,
        conditions.has(Condition::Slowed),
        charges,
    );
    commands.entity(actor).insert((
        Moved,
        NextMoment((round.moment * 2).min(100)),
        CombatMove { budget, moved: 0.0, goal },
    ));
    news.write(CombatNews::Moves { monster: actor, charge: charges });
    let effort = if charges { Effort::Charge } else { Effort::Approach };
    commands.trigger(Exerted { actor, effort });
    Ok(())
}

/// Open one attack: provoke, check surprise, count swings and announce it.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn open(
    In((with, stance)): In<(Attack, Stance)>,
    mut commands: Commands,
    arms: Query<&Arms>,
    attackers: Query<(&Conditions, Has<Ordered>, Option<&Lightning>)>,
    mut targets: Query<(Option<&mut Spotted>, Option<&Ordered>, &Vitals, &Conditions, &Attributes)>,
    places: Places,
    mut formation: Single<&mut Formation>,
    mut round: Single<&mut Round, With<Battle>>,
    mut rng: ResMut<GameRng>,
    mut news: MessageWriter<CombatNews>,
) -> Result {
    let Attack { actor, target, .. } = with;
    let arm = arms.get(with.actor)?.get(with.arm)?;
    let (conditions, ordered, lightning) = attackers.get(actor)?;
    // An attack at friends is a berserk one.
    if ordered && stance == Stance::Hostile && !conditions.has(Condition::Turncoat) {
        commands.trigger(Provocation { monster: target });
    }
    round.attacked(true);
    let attacker_on = places.of(target).quadrant(places.of(actor).feet);
    let facing = formation.facing(target).unwrap_or(crate::game::party::formation::Row::Front);
    let mut surprise = Surprise { unaware: false, natural: arm.ambushes };
    if arm.reach <= crate::content::species::Reach::Short && facing != attacker_on {
        let (spotted, orders, their, ailing, a) = targets.get_mut(target)?;
        let watching = orders.is_some_and(Ordered::defends)
            && !their.is_dead()
            && their.stamina.current > 0
            && ailing.below(Condition::Webbed)
            && !ailing.has(Condition::Blind);
        let tries = spotted.as_ref().map(|spotted| spotted.0);
        let noticed = match (tries, watching) {
            (Some(tries), true) => {
                if let Some(mut spotted) = spotted {
                    spotted.0 = tries + 1;
                }
                attack::notices(&mut rng, a[Attribute::Senses], tries)
            }
            _ => false,
        };
        if noticed {
            formation.turn(target, attacker_on);
        } else {
            surprise.unaware = facing.opposite() == Some(attacker_on);
        }
    }
    let mut most = (rng.below(arm.swings.most) as i32 + 1 + arm.swings.extra).max(1) as u32;
    if let Some(&Lightning(level)) = lightning.filter(|_| arm.hand == WeaponSlot::Primary) {
        if arm.sword && !conditions.has(Condition::Slowed) {
            most += if rng.below(11) + u32::from(level) < 20 { 3 } else { 4 };
        }
        commands.entity(actor).remove::<Lightning>();
    }
    let how = match arm.word {
        Some((word, named)) => Announcement::Monster { word, mode: with.mode, named },
        None => Announcement::Mode(with.mode),
    };
    news.write(CombatNews::Attack { attacker: actor, target, how, swings: most, surprise });
    if arm.word.is_none() {
        news.write(CombatNews::Swung { sound_class: arm.sound });
    }
    commands.queue(move |world: &mut World| attack(world, with, most, surprise));
    Ok(())
}

fn attack(world: &mut World, attack: Attack, most: u32, mut surprise: Surprise) -> Result {
    let actor = attack.actor;
    world.entity_mut(actor).insert(Attacking);
    let mut tally = Tally::default();
    for _ in 0..most {
        if !world.get::<Vitals>(attack.target).is_some_and(|vitals| !vitals.is_dead())
            || world.get::<CanFight>(actor).is_none()
        {
            break;
        }
        let result = swing(world, attack, &mut surprise, &mut tally)
            .and_then(|()| Ok(world.run_system_cached_with(pay_for_swing, attack)?));
        match result {
            Ok(true) => break,
            Ok(false) => {}
            Err(error) => error!("attack swing: {error}"),
        }
    }
    let result = world.run_system_cached_with(finish_attack, (attack, tally));
    if let Ok(mut actor) = world.get_entity_mut(actor) {
        actor.remove::<Attacking>();
    }
    Ok(result?)
}

/// Each swing observes the previous one's effects before it starts.
fn swing(world: &mut World, attack: Attack, surprise: &mut Surprise, tally: &mut Tally) -> Result {
    let Some((victim, fate, through)) =
        world.run_system_cached_with(aim_swing, (attack, &mut *surprise))?
    else {
        return Ok(());
    };
    let answer = match world.run_system_cached_with(answer, (attack, victim, fate))? {
        Some((actor, Some(strike))) => Some(attack::dealt(strike_now(world, strike, actor)?)),
        Some((_, None)) => Some(attack::Dealt::default()),
        None => None,
    };
    let blow = if let Some(place) = through
        && let Some(strike) =
            world.run_system_cached_with(blow, (attack, victim, fate, place, *surprise))?
    {
        Some(attack::dealt(strike_now(world, strike, victim)?))
    } else {
        None
    };
    tell(world, attack, victim, fate, blow, answer, tally)
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn aim_swing(
    (In(attack), InMut(surprise)): (In<Attack>, InMut<Surprise>),
    mut bodies: ParamSet<(AimSwing, GuardSwing, Query<&mut Vitals>, Contact)>,
    laid: Laid,
    arms: Query<&Arms>,
    round: Single<&Round, With<Battle>>,
    difficulty: Res<Difficulty>,
    places: Places,
    mut rng: ResMut<GameRng>,
    mut news: MessageWriter<CombatNews>,
) -> Result<Option<(Entity, Fate, Option<usize>)>> {
    let arm = arms.get(attack.actor)?.get(attack.arm)?;
    let (aim, fate) = bodies.p0().roll(
        attack,
        surprise,
        arm,
        &laid,
        &round,
        *difficulty,
        &places,
        &mut rng,
        &mut news,
    )?;
    let Some((victim, effort)) =
        bodies.p1().intercept(attack, fate, surprise, &laid, &places, &mut rng, &mut news)?
    else {
        return Ok(None);
    };
    if let Some(stamina) = effort
        && let Ok(mut vitals) = bodies.p2().get_mut(victim)
    {
        vitals.tire(stamina);
    }
    let through = bodies.p3().roll(
        attack,
        victim,
        fate,
        aim,
        *surprise,
        arm,
        &laid,
        &round,
        *difficulty,
        &mut news,
        &mut rng,
    )?;
    Ok(Some((victim, fate, through)))
}

/// A swing's aim (section 4):
///
/// ```text
/// base = arm rating + aim bonus + mode's to-hit + surprise - fatigue
/// aim  = base - 5 * (target's armour - what the blow gets past) + agility
/// ```
///
/// Fatigue tells half as much on a modern arm. What a blow gets past (retail
/// `GetTargetArmorClassModifier`) is what being caught unaware costs one so
/// caught, and 4 of one on the move that keeps its place unless the blow
/// keeps its distance. A blind attacker's aim past 10 is lost, or kept by a
/// share by level for one who fights blind; then the attacker's difficulty.
#[derive(SystemParam)]
struct AimSwing<'w, 's> {
    sides: Sides<'w, 's>,
    attackers: Query<
        'w,
        's,
        (
            &'static Vitals,
            &'static Attributes,
            StandingBody,
            (&'static Traits, Option<&'static Calling>, &'static Mastery),
            &'static Conditions,
        ),
    >,
    targets: Query<
        'w,
        's,
        (
            &'static Armour,
            (&'static ArmourParts, Has<VulnerableFromBehind>),
            (&'static Conditions, &'static Traits),
            &'static Attributes,
            Has<PartyMember>,
            Has<CombatMove>,
        ),
    >,
    vitals: Query<'w, 's, &'static Vitals>,
    fight: Single<'w, 's, Option<&'static Combatants>, With<Battle>>,
    formation: Single<'w, 's, &'static Formation>,
}

impl AimSwing<'_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn roll(
        &self,
        with: Attack,
        surprise: &mut Surprise,
        arm: &Arm,
        laid: &Laid,
        round: &Round,
        difficulty: Difficulty,
        places: &Places,
        rng: &mut GameRng,
        news: &mut MessageWriter<CombatNews>,
    ) -> Result<(i32, Fate)> {
        let Attack { actor, target, .. } = with;
        let (caster_vitals, agility, standing, (traits, calling, mastery), conditions) =
            self.attackers.get(actor)?;
        let blind = conditions.has(Condition::Blind);
        let (armour, unaware, (ailments, their_traits), their_agility, member, walking) =
            self.targets.get(target)?;
        let tired = fatigue(caster_vitals.stamina.spent_percent()) / if arm.modern { 2 } else { 1 };
        let surprised = 10 * i32::from(surprise.unaware) + 10 * i32::from(surprise.natural);
        let base = arm.rating
            + aim_bonus(laid.for_actor(actor).to_hit, conditions)
            + attack::mode_to_hit(with.mode)
            + surprised
            - tired;
        let in_place = moving(member, walking, round) && !ailments.unseats(their_traits.0);
        let past = if surprise.any() { caught_unaware(unaware) } else { 0 }
            + if in_place && !attack::keeps_distance(with.mode) { 4 } else { 0 };
        let agility = attack::agility_difference(agility.agility(), their_agility.agility());
        let aim = base - 5 * (armour.total - past) + agility;
        // A monster Monk ignores blindness for decisions, but its blind aim is still capped.
        let blind_mastery =
            (calling.is_some() && traits.has(Trait::EffectiveWhileBlind)).then_some(mastery.0);
        let capped = |figure| {
            let blinded = attack::blind_cap(figure, blind, blind_mastery);
            difficulty.scale(blinded, standing.stance(&self.sides))
        };
        let aim = capped(aim);
        let fumble_odds = capped(base);
        let combatants = self.fight.map_or(&[][..], Combatants::entities);
        let (from, at) = (places.of(actor), places.of(target));
        let fate = if attack::is_missile(arm.reach) {
            let point = attack::scatter(rng, from.eye, at.centre, aim, blind);
            if attack::strikes(at.centre, point, at.radius, at.half_height) {
                Fate::Reached { roll: rng.below(100) + 1, lands: true, sure: arm.sure_throw }
            } else {
                Fate::Missed
            }
        } else {
            let mut astray = Vec::new();
            for &other in combatants.iter().filter(|&&other| other != target) {
                if !self.vitals.get(other)?.is_dead()
                    && (other == actor
                        || reaches(
                            &self.formation,
                            (actor, &from),
                            (other, &places.of(other)),
                            arm.reach,
                        ))
                {
                    astray.push(other);
                }
            }
            let roll = rng.below(100) + 1;
            let odds = attack::fumble_chance(astray.len(), fumble_odds);
            match attack::verdict(roll, astray.len(), odds) {
                attack::Verdict::Misses => Fate::Missed,
                attack::Verdict::Reaches { sure } => {
                    Fate::Reached { roll, lands: sure || aim >= roll as i32, sure }
                }
                attack::Verdict::Fumbles => {
                    let victim = astray[rng.below(astray.len() as u32) as usize];
                    *surprise = Surprise::default();
                    news.write(CombatNews::Fumble { attacker: actor, victim });
                    Fate::Astray { victim, roll: rng.below(100) + 1 }
                }
            }
        };
        Ok((aim, fate))
    }
}

/// A guard of the one a swing reached may step in to take the blow (section
/// 4): each able guard with the ward within reach of its first arm and
/// interceptions left this round steps in with its pressing against the
/// attacker's, `guard - attacker + 50` held to 5 to 95, the attacker's raised
/// by 10 for an unaware blow and 10 for a natural one; one of those at random
/// takes the blow, tired `below(3) + 2` by it. Whom the swing strikes is then
/// known.
#[derive(SystemParam)]
struct GuardSwing<'w, 's> {
    presses: Query<
        'w,
        's,
        (&'static Attributes, &'static Conditions, &'static Vitals, Option<&'static Arms>),
    >,
    wards: Query<'w, 's, &'static Guards>,
    guards: Query<'w, 's, (&'static Arms, &'static mut Interceptions)>,
}

impl GuardSwing<'_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn intercept(
        &mut self,
        with: Attack,
        fate: Fate,
        surprise: &mut Surprise,
        laid: &Laid,
        places: &Places,
        rng: &mut GameRng,
        news: &mut MessageWriter<CombatNews>,
    ) -> Result<Option<(Entity, Option<u32>)>> {
        let Attack { actor, target, .. } = with;
        let ward = match fate {
            Fate::Missed => return Ok(None),
            Fate::Reached { .. } => target,
            Fate::Astray { victim, .. } => victim,
        };
        let pressure = |body,
                        (attributes, conditions, vitals, own): (
            &Attributes,
            &Conditions,
            &Vitals,
            Option<&Arms>,
        )| {
            let (rating, modern) = own
                .and_then(|arms| arms.all().first())
                .map_or((0, false), |arm| (arm.rating, arm.modern));
            let tired = fatigue(vitals.stamina.spent_percent()) / if modern { 2 } else { 1 };
            attributes[Attribute::Speed] as i32
                + rating
                + aim_bonus(laid.for_actor(body).to_hit, conditions)
                - tired
        };
        let pressed = pressure(actor, self.presses.get(actor)?)
            + 10 * i32::from(surprise.unaware)
            + 10 * i32::from(surprise.natural);
        let at = places.of(ward);
        let mut stepping = Vec::new();
        for &guard in self.wards.get(ward).map_or(&[][..], |ward| ward.entities()) {
            let (reach, made) = self.guards.get(guard)?;
            let input @ (_, conditions, vitals, _) = self.presses.get(guard)?;
            let chance = (pressure(guard, input) - pressed + 50).clamp(5, 95) as u32;
            if !vitals.is_dead()
                && conditions.below(Condition::Blind)
                && reach
                    .guard_reach()
                    .is_some_and(|reach| places.of(guard).gap(&at) <= reach.metres())
                && made.taken < made.allowed
                && rng.below(100) < chance
            {
                stepping.push(guard);
            }
        }
        if !stepping.is_empty() {
            let guard = stepping[rng.below(stepping.len() as u32) as usize];
            self.guards.get_mut(guard)?.1.take();
            let stamina = rng.below(3) + 2;
            *surprise = Surprise::default();
            news.write(CombatNews::Intercepts { guard, ward });
            return Ok(Some((guard, Some(stamina))));
        }
        Ok(Some((ward, None)))
    }
}

fn caught_unaware((parts, vulnerable): (&ArmourParts, bool)) -> i32 {
    parts.0[ArmourPart::Speed].max(0)
        + parts.0[ArmourPart::Shield].max(0)
        + 2 * i32::from(vulnerable)
}

/// What spells and conditions add to aim, five a point.
fn aim_bonus(spells: i32, conditions: &Conditions) -> i32 {
    5 * (spells + conditions.to_hit())
}

/// A near miss can be blocked; a hit rolls its location and penetration.
#[derive(SystemParam)]
struct Contact<'w, 's> {
    sides: Sides<'w, 's>,
    attackers:
        Query<'w, 's, (&'static Conditions, &'static Vitals, &'static Attributes, StandingBody)>,
    victims: Query<
        'w,
        's,
        (
            (&'static HitPlaces, &'static Armour, &'static Against),
            (
                (&'static ArmourParts, Has<VulnerableFromBehind>),
                (&'static Conditions, &'static Traits),
                &'static Attributes,
                Has<PartyMember>,
                Has<CombatMove>,
            ),
        ),
    >,
}

impl Contact<'_, '_> {
    #[allow(clippy::too_many_arguments)]
    fn roll(
        &self,
        with: Attack,
        victim: Entity,
        fate: Fate,
        aim: i32,
        surprise: Surprise,
        arm: &Arm,
        laid: &Laid,
        round: &Round,
        difficulty: Difficulty,
        news: &mut MessageWriter<CombatNews>,
        rng: &mut GameRng,
    ) -> Result<Option<usize>> {
        let actor = with.actor;
        let (roll, sure) = match fate {
            Fate::Reached { roll, lands: true, sure } => (roll, sure),
            Fate::Astray { roll, .. } => (roll, false),
            Fate::Reached { roll, .. } => {
                let ((_, _, _), ((parts, vulnerable), ..)) = self.victims.get(victim)?;
                let within = if vulnerable {
                    10
                } else if surprise.any() {
                    0
                } else {
                    5 * parts.0[ArmourPart::Shield]
                };
                if roll as i32 - aim <= within {
                    let sound_class = arm.sound;
                    news.write(CombatNews::Blocked { victim, sound_class });
                }
                return Ok(None);
            }
            Fate::Missed => return Ok(None),
        };
        let (conditions, vitals, agility, standing) = self.attackers.get(actor)?;
        let (
            (places, armour, against),
            (unaware, (ailments, their_traits), their_agility, member, walking),
        ) = self.victims.get(victim)?;
        let place = attack::lands_at(rng.below(100), places, arm.lands_on_party.as_ref());
        let by = attack::piercing_mode(rng, with.mode, arm.loaded);
        let in_place = moving(member, walking, round) && !ailments.unseats(their_traits.0);
        let past = if surprise.any() { caught_unaware(unaware) } else { 0 }
            + if in_place && !attack::keeps_distance(by) { 4 } else { 0 };
        let at_place = armour.at(&places.places[place.0]) + against.0[by] - 2 * past;
        let tired = if arm.fatigue_pierces { fatigue(vitals.stamina.spent_percent()) } else { 0 };
        let penetration = difficulty.scale(
            arm.rating
                + aim_bonus(laid.for_actor(actor).to_hit, conditions)
                + attack::mode_penetration(by)
                - tired
                - 5 * at_place
                + attack::agility_difference(agility.agility(), their_agility.agility()),
            standing.stance(&self.sides),
        );
        let aside =
            attack::turned_aside(with.mode, laid.for_actor(victim).missiles, rng.below(100));
        Ok((!aside && (sure || penetration >= roll as i32)).then_some(place.0))
    }
}

/// A spell laid on one a close swing lands on may answer it (Razor Cloak,
/// section 7): the spell's dice rolled `count * power` times at the power the
/// cloak had, less the attacker's own reduction, a deed at the attacker if
/// it comes to anything.
#[allow(clippy::type_complexity)]
fn answer(
    In((with, victim, fate)): In<(Attack, Entity, Fate)>,
    arms: Query<&Arms>,
    reductions: Query<&Reduction>,
    mut laying: Laying,
    mut rng: ResMut<GameRng>,
) -> Result<Option<(Entity, Option<effects::Strike>)>> {
    if matches!(fate, Fate::Reached { lands: false, .. } | Fate::Missed) {
        return Ok(None);
    }
    let actor = with.actor;
    if attack::is_missile(arms.get(with.actor)?.get(with.arm)?.reach) {
        return Ok(None);
    }
    let Some((cloak, dice)) = laying.answer_blow(victim) else { return Ok(None) };
    let reduction = reductions.get(actor)?.0;
    let answer = attack::riposte(&mut rng, Some(dice), cloak.power, reduction);
    if answer == 0 {
        return Ok(Some((actor, None)));
    }
    let blow = Blow { damage: answer, effects: AttackEffects::default(), by_monster: false };
    let strike = effects::Strike::new(Rows::Blow(blow), Strength::default(), Some(victim));
    Ok(Some((actor, Some(strike))))
}

/// The blow of a swing that got through (section 5). Its dice are rolled
/// twice for a close blow that is unaware or at one on the move, with the
/// backstab's extra dice for a natural close blow, one more in a berserk
/// mode, one less (if more than one) at one defending a blow not unaware,
/// and one more for each kind the arm slays that the one struck is; raised
/// by the arm's percent, at least one, and cut by the one struck's
/// reduction. One gone astray takes at most a fifth of its victim's health,
/// at least one; otherwise the attacker's training raises the Kill chance (a
/// point per 25 of its critical skill, one more with chance `(skill mod 25) /
/// 25`) and the Knock Out chance (5 scaled by the level of one with the
/// trait), each held to 100. A blow that does damage is a deed of its own.
#[allow(clippy::type_complexity)]
fn blow(
    In((with, victim, fate, place, surprise)): In<(Attack, Entity, Fate, usize, Surprise)>,
    mut commands: Commands,
    arms: Query<&Arms>,
    attackers: Query<(&Mastery, &Traits, &Level)>,
    victims: Query<(&Reduction, &Vitals, Option<&Ordered>, Has<PartyMember>, Has<CombatMove>)>,
    kinds: Query<&crate::game::actors::Kind>,
    round: Single<&Round, With<Battle>>,
    mut rng: ResMut<GameRng>,
    trained: Query<(&Calling, &Abilities)>,
    mut news: MessageWriter<CombatNews>,
) -> Result<Option<effects::Strike>> {
    use crate::content::items::AttackEffect;
    let astray = matches!(fate, Fate::Astray { .. });
    let actor = with.actor;
    let arm = arms.get(with.actor)?.get(with.arm)?;
    news.write(CombatNews::Struck { victim, place, sound_class: arm.sound });
    practise(victim, Skill::IronSkin, &trained, &mut commands);
    let (mastery, traits, level) = attackers.get(actor)?;
    let (reduction, vitals, orders, member, walking) = victims.get(victim)?;

    let close = !attack::keeps_distance(with.mode);
    let on_the_move = moving(member, walking, &round);
    let mut count = if (surprise.unaware || on_the_move) && close { 2 } else { 1 };
    if surprise.natural && close {
        count +=
            attack::backstab_extra(rng.below(100) as i32, scale_by_level(mastery.0, 100.0) as i32);
    }
    if with.mode == AttackMode::Berserk {
        count += 1;
    }
    if count > 1 && orders.is_some_and(Ordered::defends) && !surprise.unaware {
        count -= 1;
    }
    if let Ok(&crate::game::actors::Kind(kind)) = kinds.get(victim) {
        count += arm.slays.iter().flatten().filter(|&&slain| slain == kind).count() as u32;
    }
    let rolled = attack::roll_dice(&mut rng, arm.rolls.of(with.mode), count);
    let mut damage = attack::reduce(attack::damage_of(arm.damage, rolled) as i32, reduction.0);
    let mut carried = arm.effects;
    if astray {
        if damage > 0 {
            damage = damage.min((vitals.health.max / 5).max(1));
        }
    } else {
        if let Some(skill) = arm.critical {
            let kill = &mut carried.chances[AttackEffect::Kill];
            *kill = (*kill + skill / 25 + u32::from(rng.below(25) < skill % 25)).min(100);
        }
        if traits.has(Trait::Knockout) {
            let knock_out = &mut carried.chances[AttackEffect::KnockOut];
            *knock_out = (*knock_out + scale_by_level(mastery.0, 5.0) as u32).min(100);
        }
    }
    if damage == 0 {
        return Ok(None);
    }
    let blow = Blow { damage, effects: carried, by_monster: arm.word.is_some() };
    let strength = attack::effect_strength(level.0);
    let strike = effects::Strike::new(Rows::Blow(blow), strength, Some(actor));
    Ok(Some(strike))
}

/// A settled swing is told (section 7). One gone astray is told on its own
/// as a single hit, whatever its blow did; one that landed on whom it was
/// meant for, or a guard, is a hit of its attack, and what its blow did
/// counts toward the attack's tally. Then Razor Cloak's answer, if one was
/// made, is told on its own.
fn tell(
    world: &mut World,
    with: Attack,
    victim: Entity,
    fate: Fate,
    blew: Option<attack::Dealt>,
    answered: Option<attack::Dealt>,
    tally: &mut Tally,
) -> Result {
    let attacker = with.actor;
    let mut alone = |by, at, done: Option<attack::Dealt>| {
        let damage = done.as_ref().map_or(0, |done| done.damage);
        world.write_message(CombatNews::Result { attacker: by, target: at, hits: 1, damage });
        if let Some(done) = done.filter(|done| !done.rest.is_empty()) {
            world.write_message(CombatNews::Effects(done.rest));
        }
    };
    let trains = blew.is_some() && !matches!(fate, Fate::Astray { .. });
    match fate {
        Fate::Astray { .. } => alone(attacker, victim, blew),
        Fate::Reached { lands: true, .. } => {
            tally.hits += 1;
            if let Some(blew) = blew {
                tally.damage += blew.damage;
                tally.effects.extend(blew.rest);
            }
        }
        _ => {}
    }
    if answered.is_some() {
        alone(victim, attacker, answered);
    }
    if trains {
        let skills = world.get::<Arms>(attacker).ok_or("an armed attacker")?.get(with.arm)?.trains;
        for &skill in skills {
            if let Some(calling) = world.get::<Calling>(attacker)
                && let Some(abilities) = world.get::<Abilities>(attacker)
                && skill_available(calling, abilities, skill)
            {
                world.trigger(Practise { member: attacker, skill, usage: 1 });
            }
        }
        world.flush();
    }
    Ok(())
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn pay_for_swing(
    In(with): In<Attack>,
    laid: Laid,
    mut commands: Commands,
    arms: Query<&Arms>,
    mut turns: Query<&mut AttacksLeft>,
    held: Items,
    attackers: Query<(&Conditions, Option<&Burden>)>,
    mut rng: ResMut<GameRng>,
) -> Result<bool> {
    let actor = with.actor;
    let arm = arms.get(with.actor)?.get(with.arm)?;
    let loaded = arm.loaded.is_some();
    if let Ok((conditions, burden)) = attackers.get(actor)
        && let Some(burden) = burden.filter(|_| arm.grip.is_some())
    {
        let (below, add) = attack::stamina_draw(with.mode, arm.heft);
        let cost = (rng.below(below) + add)
            * if with.fury { 2 } else { 1 }
            * if conditions.has(Condition::Diseased) { 2 } else { 1 };
        let slowed = conditions.has(Condition::Slowed);
        let stamina = burden.load.scale_fatigue(cost, slowed, laid.for_actor(actor).stride > 0.0);
        commands.trigger(Tires { actor, stamina });
    }
    // A monster's natural attack has no grip, and shoots nothing.
    let ranged = arm
        .grip
        .and_then(Grip::weapon)
        .and_then(|item| held.definition(item))
        .and_then(weapon_skill)
        .is_some_and(|(_, ranged)| ranged);
    let slot = if loaded { arm.hand.other() } else { arm.hand };
    let Some(item) = held.worn(actor, slot.equip()).filter(|_| ranged) else { return Ok(false) };
    let kept = held.definition(item).is_some_and(|item| {
        (weapon_skill(item).is_some() && item.spell.is_some())
            || (missile(item) && item.never_depletes)
    });
    if kept && !loaded {
        return Ok(false);
    }
    commands.trigger(Spend { item, amount: 1 });
    let left = held.charges(item).or(held.count(item));
    let spent = left.is_some_and(|left| left <= 1);
    if spent {
        turns.get_mut(actor)?.run_out(arm.hand);
    }
    Ok(spent)
}

/// An attack that ends took out of one that tires by what it does: twice
/// as much in a fury.
fn finish_attack(
    In((with, tally)): In<(Attack, Tally)>,
    mut commands: Commands,
    mut turns: Query<(&mut AttacksLeft, &Arms)>,
    round: Single<&Round, With<Battle>>,
    mut news: MessageWriter<CombatNews>,
) -> Result {
    let Attack { actor, target, .. } = with;
    let effort =
        if with.fury || with.mode == AttackMode::Berserk { Effort::Fury } else { Effort::Attack };
    commands.trigger(Exerted { actor, effort });
    let (hits, damage) = (tally.hits, tally.damage);
    news.write(CombatNews::Result { attacker: actor, target, hits, damage });
    if !tally.effects.is_empty() {
        news.write(CombatNews::Effects(tally.effects));
    }
    let (mut left, arms) = turns.get_mut(actor)?;
    if let Some(next) =
        attack::next_attack(left.left, arms.tempo().initiative, left.due, round.moment)
    {
        left.due = next.slot;
        commands.entity(actor).insert(NextMoment(next.moment));
    } else {
        super::turn::finish(&mut commands, actor);
    }
    Ok(())
}
