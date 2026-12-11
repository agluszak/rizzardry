//! Weapon attacks in a fight (`docs/rules/attack.md`). An attack is an
//! entity related to who makes it ([`AttackBy`]) and, once chosen, to whom
//! it is made at ([`AttackAt`]). A swing is resolved in one sequence; the
//! blow and a cloak's reply still use the common deed rules so that their
//! consequences settle before the next swing.
//!
//! Retail's voices on a miss, a kill or a fumble draw from the same random
//! numbers as the rules; here they draw nothing.

use bevy::prelude::*;

use super::action::Fights;
use super::approach::{CombatMove, MoveGoal};
use super::attack::{self, Surprise};
use super::effort::{Effort, Exerted, Tires};
use super::monster::close::{self, Charges, Move};
use super::turn::{
    AttacksLeft, Berserk, Done, Guards, Interceptions, Lightning, Moved, NextMoment, Ordered,
    Shown, Spotted, Waited,
};
use super::{Announcement, Battle, CombatNews, Combatants, Round};
use crate::content::characters::{Attribute, Skill};
use crate::content::items::{AttackEffects, AttackMode};
use crate::game::actors::arm::{
    Ambushes, Arms, BlowEffects, Critical, DamagePercent, FatiguePierces, Furthest, Grip,
    GuardReach, Hand, Heft, LandsOnParty, Loaded, Modern, Modes, Rating, Reaches, Rolls, Slays,
    SoundClass, SureThrow, Swings, Sword, Tempo, Tires as TiresToSwing, Trains, Word,
};
use crate::game::actors::{
    Abilities, Against, AimBonus, Armour, Attributes, Backstab, BlindFighting, Block, CanFight,
    CanGuard, Fatigue, HitPlaces, KnockOut, Laying, Level, MissileShield, Modifiers, Places,
    Reduction, Skills, Unaware, Unseated, reaches,
};
use crate::game::characters::{Calling, Condition, Conditions, Practise, Vitals, skill_available};
use crate::game::data::Catalogs;
use crate::game::difficulty::Difficulty;
use crate::game::hits::definitions::{Blow, Rows};
use crate::game::hits::effects;
use crate::game::hits::{Deed, Effect, Landed};
use crate::game::inventory::WeaponSlot;
use crate::game::items::{Burden, Items, Missile, Spend, Weapon};
use crate::game::magic::Strength;
use crate::game::npcs::Embodies;
use crate::game::party::formation::Formation;
use crate::game::party::roster::{PartyMember, PartyRoster};
use crate::game::rng::GameRng;
use crate::game::world::hostility::{self, Allegiances, Provocation, Stance};
use crate::game::world::navigation::Walker;
use crate::game::world::obstacles::WorldObstacles;

/// An actor that fights makes its attack ([`strike`]).
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Strike {
    #[event_target]
    pub actor: Entity,
    pub fights: Fights,
}

/// An attack: who makes it.
#[derive(Component, Clone, Copy, Debug)]
#[relationship(relationship_target = Attacking)]
pub struct AttackBy(pub Entity);

/// The attack an actor is making, or choosing; it goes with the actor.
#[derive(Component, Debug, Default)]
#[relationship_target(relationship = AttackBy, linked_spawn)]
pub struct Attacking(Vec<Entity>);

/// At whom an attack is made.
#[derive(Component, Clone, Copy, Debug)]
#[relationship(relationship_target = AttackedBy)]
pub struct AttackAt(pub Entity);

/// The attacks made at an actor.
#[derive(Component, Debug, Default)]
#[relationship_target(relationship = AttackAt)]
pub struct AttackedBy(Vec<Entity>);

/// The arm an attack is made with, and how.
#[derive(Component, Clone, Copy, Debug)]
pub struct AttackWith {
    pub arm: Entity,
    pub mode: AttackMode,
}

/// A Berserk order's fury, which costs twice the stamina.
#[derive(Component, Clone, Copy, Debug)]
pub struct Fury;

/// How an attack catches its target; a blow gone astray or taken by a guard
/// surprises nobody from then on.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct Caught(pub Surprise);

/// The swings an attack makes, and those begun.
#[derive(Component, Clone, Copy, Debug)]
pub struct SwingCount {
    pub most: u32,
    pub made: u32,
    spent: bool,
}

/// What an attack's swings came to.
#[derive(Component, Clone, Debug, Default)]
pub struct Tally {
    pub hits: u32,
    pub damage: u32,
    pub effects: Vec<Effect>,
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

/// Immediate deeds write their results back to the attack that issued them.
#[derive(Component, Default)]
struct SwingResults {
    blow: Option<attack::Dealt>,
    answer: Option<attack::Dealt>,
}

fn record_hit(
    strike: effects::Strike,
    target: Entity,
    attack: Entity,
    answer: bool,
    commands: &mut Commands,
) {
    commands
        .spawn_empty()
        .observe(move |landed: On<Landed>, mut swings: Query<&mut SwingResults>| -> Result {
            let mut results = swings.get_mut(attack)?;
            let done = Some(attack::dealt(landed.effects.iter().copied()));
            if answer {
                results.answer = done;
            } else {
                results.blow = done;
            }
            Ok(())
        })
        .insert(Deed::at(strike, [target]));
}

/// A monster strikes: at its friends when berserk, else at its foes; with
/// nobody to strike, it closes in. Set on every monster as it is made.
pub fn monster_strikes(
    strike: On<Strike>,
    mut commands: Commands,
    monsters: Query<(Has<Berserk>, Has<AttacksLeft>)>,
) -> Result {
    let Strike { actor, fights } = *strike;
    let (berserk, has_attacks) = monsters.get(actor)?;
    // One that took up no attacks this round takes them up now (retail
    // `PrepareCharacterAttacks` before an attack its ailments forced).
    if !has_attacks {
        commands.trigger(super::turn::TakesUpAttacks { actor });
    }
    let looks_for = if berserk { Stance::Friendly } else { Stance::Hostile };
    let attack = begin(&mut commands, actor, fights, looks_for);
    commands.entity(attack).observe(close_in);
    commands.trigger(Seeks { attack });
    Ok(())
}

/// An attack being chosen, by an actor that fights as its turn says.
#[derive(Component, Clone, Copy, Debug)]
pub struct Choosing(pub Fights);

/// A way to strike: an arm, one of its modes, someone it reaches.
#[derive(Clone, Copy, Debug)]
pub struct Way {
    arm: Entity,
    mode: AttackMode,
    target: Entity,
}

/// An attack being chosen looks for whom it could strike.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Seeks {
    #[event_target]
    pub attack: Entity,
}

/// An attack being chosen found ways to strike, with the hand they are in.
#[derive(EntityEvent, Clone, Debug)]
pub struct Found {
    #[event_target]
    pub attack: Entity,
    slot: WeaponSlot,
    ways: Vec<Way>,
}

/// An attack being chosen found nobody to strike; `evaded` when its eye
/// missed someone it could otherwise have struck. What follows is set by
/// its maker.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Nobody {
    #[event_target]
    pub attack: Entity,
    pub evaded: bool,
    nearest: Option<Entity>,
}

/// An attack is made, at whom and how, and opens.
#[derive(EntityEvent, Clone, Copy, Debug)]
struct Opens {
    #[event_target]
    attack: Entity,
}

/// An attack swings again, if it may.
#[derive(EntityEvent, Clone, Copy, Debug)]
struct SwingsAgain {
    #[event_target]
    attack: Entity,
}

/// An attack is over.
#[derive(EntityEvent, Clone, Copy, Debug)]
struct AttackEnds {
    #[event_target]
    attack: Entity,
}

/// One who trained practises a skill they may use.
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

/// An actor that fights begins choosing whom to strike and how (section
/// 2), looking for those who stand so toward it; attacking holds the fight
/// for the action's pause. Its maker sets what follows finding nobody, and
/// then has it seek ([`Seeks`]).
pub fn begin(commands: &mut Commands, actor: Entity, fights: Fights, looks_for: Stance) -> Entity {
    commands.trigger(Shown { actor });
    commands.spawn((AttackBy(actor), Choosing(fights), LooksFor(looks_for))).id()
}

/// Whom an attack being chosen looks for: those who stand so toward its
/// maker.
#[derive(Component, Clone, Copy, Debug)]
pub struct LooksFor(pub Stance);

/// It looks only among its maker's fellow members: a member turned or
/// berserk strikes only at the party (retail `PickReachableSlotByDisposition`,
/// `CanPartySlotAttackAnyTarget` with no monster scan).
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct AmongFellows;

/// Whom it looks for among the living combatants, or its maker's fellow
/// members. Anyone not under orders misses a party member with chance
/// `Stealth * 75 / 100` percent.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn seek(
    seeks: On<Seeks>,
    mut commands: Commands,
    attacks: Query<(&AttackBy, &LooksFor, Has<AmongFellows>)>,
    actors: Query<(Allegiances, Has<Ordered>)>,
    candidates: Query<(&Vitals, Allegiances, &Skills)>,
    fight: Single<Option<&Combatants>, With<Battle>>,
    roster: Single<&PartyRoster>,
    (weapons, arms): (Query<(Option<&AttacksLeft>, &Arms)>, Query<(&Hand, &Reaches, &Modes)>),
    npcs: Query<(), With<Embodies>>,
    trained: Query<(&Calling, &Abilities)>,
    places: Places,
    formation: Single<&Formation>,
    obstacles: WorldObstacles,
    mut rng: ResMut<GameRng>,
) -> Result {
    let attack = seeks.attack;
    let (&AttackBy(actor), &LooksFor(seeks), fellows) = attacks.get(attack)?;
    let (standing, ordered) = actors.get(actor)?;
    let among: Vec<Entity> = match fellows {
        true => roster.iter().collect(),
        false => fight.map_or(vec![], |fight| fight.entities().to_vec()),
    };
    let mut sought = Vec::new();
    for other in among.into_iter().filter(|&o| o != actor) {
        let (their, theirs, skills) = candidates.get(other)?;
        if their.is_dead() || hostility::between(standing.standing(), theirs.standing()) != seeks {
            continue;
        }
        let stealth = skills[Skill::Stealth];
        let lost = !ordered && roster.contains(&other) && rng.below(100) < stealth * 75 / 100;
        sought.push((other, lost));
    }
    let (left, held) = weapons.get(actor)?;
    let at = places.of(actor);
    let nearest = || {
        sought.iter().map(|&(other, _)| other).min_by(|&a, &b| {
            let to = |other| at.feet.distance_squared(places.of(other).feet);
            to(a).total_cmp(&to(b))
        })
    };
    let Some(left) = left else {
        commands.trigger(Nobody { attack, evaded: false, nearest: nearest() });
        return Ok(());
    };
    let mut evaded = Vec::new();
    let mut found = None;
    for slot in [left.due, left.due.other()] {
        if left.left[slot] == 0 {
            continue;
        }
        let mut ways = Vec::new();
        for &arm in held.entities() {
            let (hand, reach, modes) = arms.get(arm)?;
            if hand.0 != slot {
                continue;
            }
            for &(other, lost) in &sought {
                let there = places.of(other);
                if (ordered && npcs.contains(other))
                    || !reaches(&formation, (actor, &at), (other, &there), reach.0)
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
                ways.extend(modes.0.iter().map(|mode| Way { arm, mode, target: other }));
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
    match found {
        Some((slot, ways)) => commands.trigger(Found { attack, slot, ways }),
        None => commands.trigger(Nobody { attack, evaded: missed, nearest: nearest() }),
    }
    Ok(())
}

/// The way it strikes. A member under orders strikes whoever is in the
/// lowest condition (a sound one before a hurt one), then one in reach of
/// the party (armed, and on its rear side, or on a side nobody holds while
/// its centre is held), then the nearest, ties keeping the fight's order
/// (retail `CompareMonsterTargetCandidates`), in the berserk mode under a
/// Berserk order and otherwise in one of the arm's modes. For anyone else
/// every way to strike has an equal chance, and so has waiting, for one that
/// may hold back (retail `ChooseMonsterTarget`). The hand's attacks go down
/// by one, and the attack is made: it opens, is announced and swings.
#[allow(clippy::type_complexity)]
fn pick(
    found: On<Found>,
    mut commands: Commands,
    attacks: Query<(&AttackBy, &Choosing)>,
    mut actors: Query<(&mut AttacksLeft, Has<Ordered>)>,
    modes: Query<&Modes>,
    candidates: Query<(&Conditions, &Furthest)>,
    places: Places,
    formation: Single<&Formation>,
    mut rng: ResMut<GameRng>,
) -> Result {
    use crate::game::party::formation::Row;
    let Found { attack, slot, ref ways } = *found;
    let (&AttackBy(actor), &Choosing(fights)) = attacks.get(attack)?;
    let (mut left, ordered) = actors.get_mut(actor)?;
    let at = places.of(actor);
    let picked = if ordered {
        let mut ranked = Vec::with_capacity(ways.len());
        for &way in ways {
            let there = places.of(way.target);
            let (ailing, reach) = candidates.get(way.target)?;
            let side = at.quadrant(there.feet);
            let reached = reach.0.is_some()
                && (side == Row::Rear
                    || (!formation.occupied(side) && formation.occupied(Row::Center)));
            ranked.push((way, (ailing.worst(), !reached, at.gap(&there))));
        }
        let (best, _) = ranked
            .into_iter()
            .min_by(|(_, a), (_, b)| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.total_cmp(&b.2)))
            .expect("ways are found only when there is one");
        let mode = if fights.berserk {
            AttackMode::Berserk
        } else {
            attack::choose_mode(&mut rng, modes.get(best.arm)?.0)
        };
        Some(Way { mode, ..best })
    } else {
        let waits = usize::from(fights.waits);
        let pick = rng.below((ways.len() + waits) as u32) as usize;
        (pick >= waits).then(|| ways[pick - waits])
    };
    let Some(Way { arm, mode, target }) = picked else {
        commands.entity(actor).insert(Waited);
        commands.trigger(Done { actor });
        commands.trigger(Exerted { actor, effort: Effort::Wait });
        commands.entity(attack).despawn();
        return Ok(());
    };
    left.due = slot;
    left.left[slot] -= 1;
    let mut made = commands.entity(attack);
    made.insert((
        AttackWith { arm, mode },
        AttackAt(target),
        Tally::default(),
        SwingResults::default(),
    ));
    if fights.berserk {
        made.insert(Fury);
    }
    commands.trigger(Opens { attack });
    Ok(())
}

/// With nobody to strike, one that walks and has not moved closes in: on
/// the party if it is hostile to it, on the nearest it looks for if it
/// stands with the party; charging when hurt; and acts again at twice the
/// moment now, at most 100 (retail `SetUpMonsterTurn`). Anything else
/// stands.
#[allow(clippy::type_complexity)]
pub fn close_in(
    nobody: On<Nobody>,
    mut commands: Commands,
    attacks: Query<&AttackBy>,
    actors: Query<(
        (Has<Moved>, Option<&Walker>, Option<&Move>, Has<Charges>),
        (&Furthest, Allegiances, &Vitals),
    )>,
    living: Query<(), With<Vitals>>,
    places: Places,
    round: Single<&Round, With<Battle>>,
    roster: Single<&PartyRoster>,
    mut news: MessageWriter<CombatNews>,
) -> Result {
    let attack = nobody.attack;
    commands.entity(attack).despawn();
    let &AttackBy(actor) = attacks.get(attack)?;
    let ((moved, walker, moves, charges), (furthest, standing, vitals)) = actors.get(actor)?;
    let (Some(walker), Some(moves)) = (walker, moves.filter(|_| !moved)) else {
        commands.trigger(Done { actor });
        return Ok(());
    };
    let at = places.of(actor);
    let walks = !vitals.is_dead() && walker.speed > 0.0;
    let reach = furthest.0.unwrap_or(crate::content::species::Reach::Touch);
    let goal = match standing.stance() {
        Stance::Friendly => nobody.nearest.filter(|_| walker.speed > 0.0).map(MoveGoal::Attack),
        Stance::Hostile => roster
            .iter()
            .find(|&member| living.contains(member))
            .filter(|&member| close::needs_approach(walks, reach, at.gap(&places.of(member))))
            .map(|_| MoveGoal::Party),
        Stance::Neutral => None,
    };
    let Some(goal) = goal else {
        commands.trigger(Done { actor });
        return Ok(());
    };
    let budget = if charges { moves.charging } else { moves.walking };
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
    opens: On<Opens>,
    mut commands: Commands,
    attacks: Query<(&AttackBy, &AttackAt, &AttackWith, &LooksFor)>,
    arms: Query<(
        &Reaches,
        Has<Ambushes>,
        &Hand,
        &Swings,
        Has<Sword>,
        Option<&Word>,
        Option<&SoundClass>,
    )>,
    attackers: Query<(&Conditions, Has<Ordered>, Option<&Lightning>)>,
    mut targets: Query<(Option<&mut Spotted>, Option<&Ordered>, &Vitals, &Conditions, &Attributes)>,
    places: Places,
    mut formation: Single<&mut Formation>,
    mut round: Single<&mut Round, With<Battle>>,
    mut rng: ResMut<GameRng>,
    mut news: MessageWriter<CombatNews>,
) -> Result {
    let attack = opens.attack;
    let (&AttackBy(actor), &AttackAt(target), with, &LooksFor(stance)) = attacks.get(attack)?;
    let (reach, ambushes, hand, swings, sword, word, sound) = arms.get(with.arm)?;
    let (conditions, ordered, lightning) = attackers.get(actor)?;
    // An attack at friends is a berserk one.
    if ordered && stance == Stance::Hostile && !conditions.has(Condition::Turncoat) {
        commands.trigger(Provocation { monster: target });
    }
    round.attacked(true);
    let attacker_on = places.of(target).quadrant(places.of(actor).feet);
    let facing = formation.facing(target).unwrap_or(crate::game::party::formation::Row::Front);
    let mut surprise = Surprise { unaware: false, natural: ambushes };
    if reach.0 <= crate::content::species::Reach::Short && facing != attacker_on {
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
    let mut most = (rng.below(swings.most) as i32 + 1 + swings.extra).max(1) as u32;
    if let Some(&Lightning(level)) = lightning.filter(|_| hand.0 == WeaponSlot::Primary) {
        if sword && !conditions.has(Condition::Slowed) {
            most += if rng.below(11) + u32::from(level) < 20 { 3 } else { 4 };
        }
        commands.entity(actor).remove::<Lightning>();
    }
    let count = SwingCount { most, made: 0, spent: false };
    commands.entity(attack).insert((Caught(surprise), count));
    let how = match word {
        Some(&Word(word, named)) => Announcement::Monster { word, mode: with.mode, named },
        None => Announcement::Mode(with.mode),
    };
    news.write(CombatNews::Attack { attacker: actor, target, how, swings: most, surprise });
    if word.is_none() {
        news.write(CombatNews::Swung { sound_class: sound.map(|sound| sound.0) });
    }
    commands.trigger(SwingsAgain { attack });
    Ok(())
}

/// An attack swings again while it has swings left, has not run out of what
/// it shoots, its attacker can fight and its target lives: the swing aims,
/// fares, may be taken by a guard, lands, hits, is settled and is gone, and
/// the attack swings again. Otherwise the attack ends, and is gone.
fn swing_again(
    again: On<SwingsAgain>,
    mut commands: Commands,
    mut attacks: Query<(&AttackBy, &AttackAt, &mut SwingCount)>,
    able: Query<(), With<CanFight>>,
    vitals: Query<&Vitals>,
) -> Result {
    let attack = again.attack;
    let (&AttackBy(actor), &AttackAt(target), mut count) = attacks.get_mut(attack)?;
    let alive = !vitals.get(target)?.is_dead();
    if count.made < count.most && !count.spent && able.contains(actor) && alive {
        count.made += 1;
        commands.queue(move |world: &mut World| {
            if let Err(error) = swing(world, attack) {
                error!("attack swing: {error}");
            }
            world.trigger(SwingsAgain { attack });
        });
    } else {
        commands.trigger(AttackEnds { attack });
        commands.entity(attack).despawn();
    }
    Ok(())
}

/// Keep the swing's transient facts local. Cached systems borrow the game
/// data each step needs and apply its consequences before the next step.
fn swing(world: &mut World, attack: Entity) -> Result {
    let (aim, fate) = world.run_system_cached_with(fate, attack)?;
    if let Some(victim) = world.run_system_cached_with(step_in, (attack, fate))? {
        let through = world.run_system_cached_with(land, (attack, victim, fate, aim))?;
        let () = world.run_system_cached_with(answer, (attack, victim, fate))?;
        if let Some(place) = through {
            let () = world.run_system_cached_with(blow, (attack, victim, fate, place))?;
        }
        let () = world.run_system_cached_with(tell, (attack, victim, fate))?;
    }
    let () = world.run_system_cached_with(pay_for_swing, attack)?;
    Ok(())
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
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn fate(
    In(attack): In<Entity>,
    mut attacks: Query<(&AttackBy, &AttackAt, &AttackWith, &mut Caught)>,
    arms: Query<(&Reaches, Has<SureThrow>, &Rating, Has<Modern>)>,
    attackers: Query<(
        &AimBonus,
        &Fatigue,
        &Attributes,
        Allegiances,
        Option<&BlindFighting>,
        &Conditions,
    )>,
    targets: Query<(
        &Armour,
        &Unaware,
        Has<Unseated>,
        &Attributes,
        Has<PartyMember>,
        Has<CombatMove>,
    )>,
    round: Single<&Round, With<Battle>>,
    difficulty: Res<Difficulty>,
    vitals: Query<&Vitals>,
    places: Places,
    fight: Single<Option<&Combatants>, With<Battle>>,
    formation: Single<&Formation>,
    mut rng: ResMut<GameRng>,
    mut news: MessageWriter<CombatNews>,
) -> Result<(i32, Fate)> {
    let (&AttackBy(actor), &AttackAt(target), with, mut caught) = attacks.get_mut(attack)?;
    let (reach, sure_throw, rating, modern) = arms.get(with.arm)?;
    let surprise = caught.0;
    let (bonus, fatigue, agility, standing, own, conditions) = attackers.get(actor)?;
    let blind = conditions.has(Condition::Blind);
    let (armour, unaware, unseated, their_agility, member, walking) = targets.get(target)?;
    let tired = if modern { fatigue.0 / 2 } else { fatigue.0 };
    let surprised = 10 * i32::from(surprise.unaware) + 10 * i32::from(surprise.natural);
    let base = rating.0 + bonus.0 + attack::mode_to_hit(with.mode) + surprised - tired;
    let in_place = moving(member, walking, &round) && !unseated;
    let past = if surprise.any() { unaware.0 } else { 0 }
        + if in_place && !attack::keeps_distance(with.mode) { 4 } else { 0 };
    let agility = attack::agility_difference(agility.agility(), their_agility.agility());
    let aim = base - 5 * (armour.total - past) + agility;
    let capped = |figure| {
        let blinded = attack::blind_cap(figure, blind, own.map(|fights| fights.0));
        difficulty.scale(blinded, standing.stance())
    };
    let aim = capped(aim);
    let fumble_odds = capped(base);
    let combatants = fight.map_or(&[][..], Combatants::entities);
    let (from, at) = (places.of(actor), places.of(target));
    let fate = if attack::is_missile(reach.0) {
        let point = attack::scatter(&mut rng, from.eye, at.centre, aim, blind);
        if attack::strikes(at.centre, point, at.radius, at.half_height) {
            Fate::Reached { roll: rng.below(100) + 1, lands: true, sure: sure_throw }
        } else {
            Fate::Missed
        }
    } else {
        let mut astray = Vec::new();
        for &other in combatants.iter().filter(|&&other| other != target) {
            if !vitals.get(other)?.is_dead()
                && (other == actor
                    || reaches(&formation, (actor, &from), (other, &places.of(other)), reach.0))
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
                caught.0 = Surprise::default();
                news.write(CombatNews::Fumble { attacker: actor, victim });
                Fate::Astray { victim, roll: rng.below(100) + 1 }
            }
        }
    };
    Ok((aim, fate))
}

/// A guard of the one a swing reached may step in to take the blow (section
/// 4): each able guard with the ward within reach of its first arm and
/// interceptions left this round steps in with its pressing against the
/// attacker's, `guard - attacker + 50` held to 5 to 95, the attacker's raised
/// by 10 for an unaware blow and 10 for a natural one; one of those at random
/// takes the blow, tired `below(3) + 2` by it. Whom the swing strikes is then
/// known.
#[allow(clippy::type_complexity)]
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn step_in(
    In((attack, fate)): In<(Entity, Fate)>,
    mut commands: Commands,
    mut attacks: Query<(&AttackBy, &AttackAt, &mut Caught)>,
    presses: Query<(&Attributes, &AimBonus, &Fatigue, Option<&Arms>)>,
    arms: Query<(&Rating, Has<Modern>)>,
    wards: Query<&Guards>,
    mut guards: Query<(Has<CanGuard>, &GuardReach, &mut Interceptions)>,
    places: Places,
    mut rng: ResMut<GameRng>,
    mut news: MessageWriter<CombatNews>,
) -> Result<Option<Entity>> {
    let (&AttackBy(actor), &AttackAt(target), mut caught) = attacks.get_mut(attack)?;
    let ward = match fate {
        Fate::Missed => return Ok(None),
        Fate::Reached { .. } => target,
        Fate::Astray { victim, .. } => victim,
    };
    let pressure = |body| -> Result<i32> {
        let (attributes, aim, fatigue, own) = presses.get(body)?;
        let first = own.and_then(|arms| arms.entities().first());
        let (rating, modern) = first
            .and_then(|&arm| arms.get(arm).ok())
            .map_or((0, false), |(rating, modern)| (rating.0, modern));
        let tired = if modern { fatigue.0 / 2 } else { fatigue.0 };
        Ok(attributes[Attribute::Speed] as i32 + rating + aim.0 - tired)
    };
    let pressed =
        pressure(actor)? + 10 * i32::from(caught.0.unaware) + 10 * i32::from(caught.0.natural);
    let at = places.of(ward);
    let mut stepping = Vec::new();
    for &guard in wards.get(ward).map_or(&[][..], |ward| ward.entities()) {
        let (able, reach, made) = guards.get(guard)?;
        let chance = (pressure(guard)? - pressed + 50).clamp(5, 95) as u32;
        if able
            && reach.0.is_some_and(|reach| places.of(guard).gap(&at) <= reach.metres())
            && made.taken < made.allowed
            && rng.below(100) < chance
        {
            stepping.push(guard);
        }
    }
    let mut victim = ward;
    if !stepping.is_empty() {
        let guard = stepping[rng.below(stepping.len() as u32) as usize];
        guards.get_mut(guard)?.2.take();
        commands.trigger(Tires { actor: guard, stamina: rng.below(3) + 2 });
        caught.0 = Surprise::default();
        news.write(CombatNews::Intercepts { guard, ward });
        victim = guard;
    }
    Ok(Some(victim))
}

/// A near miss can be blocked; a hit rolls its location and penetration.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn land(
    In((attack, victim, fate, aim)): In<(Entity, Entity, Fate, i32)>,
    attacks: Query<(&AttackBy, &AttackWith, &Caught)>,
    arms: Query<(&Rating, Has<FatiguePierces>, Option<&Loaded>, Option<&LandsOnParty>)>,
    attackers: Query<(&AimBonus, &Fatigue, &Attributes, Allegiances)>,
    victims: Query<(
        (&HitPlaces, &Armour, &Against, &MissileShield),
        (&Unaware, Has<Unseated>, &Attributes, Has<PartyMember>, Has<CombatMove>),
    )>,
    round: Single<&Round, With<Battle>>,
    difficulty: Res<Difficulty>,
    blocks: Query<&Block>,
    sounds: Query<Option<&SoundClass>>,
    mut news: MessageWriter<CombatNews>,
    mut rng: ResMut<GameRng>,
) -> Result<Option<usize>> {
    let (&AttackBy(actor), with, caught) = attacks.get(attack)?;
    let (roll, sure) = match fate {
        Fate::Reached { roll, lands: true, sure } => (roll, sure),
        Fate::Astray { roll, .. } => (roll, false),
        Fate::Reached { roll, .. } => {
            let block = blocks.get(victim)?;
            let within = if caught.0.any() { block.unaware } else { block.aware };
            if roll as i32 - aim <= within {
                let sound_class = sounds.get(with.arm)?.map(|sound| sound.0);
                news.write(CombatNews::Blocked { victim, sound_class });
            }
            return Ok(None);
        }
        Fate::Missed => return Ok(None),
    };
    let (rating, pierces_tired, loaded, lands_on_party) = arms.get(with.arm)?;
    let (bonus, fatigue, agility, standing) = attackers.get(actor)?;
    let ((places, armour, against, shield), (unaware, unseated, their_agility, member, walking)) =
        victims.get(victim)?;
    let place = attack::lands_at(rng.below(100), places, lands_on_party.map(|lands| &lands.0));
    let by = attack::piercing_mode(&mut rng, with.mode, loaded.map(|loaded| loaded.0));
    let in_place = moving(member, walking, &round) && !unseated;
    let past = if caught.0.any() { unaware.0 } else { 0 }
        + if in_place && !attack::keeps_distance(by) { 4 } else { 0 };
    let at_place = armour.at(&places.places[place.0]) + against.0[by] - 2 * past;
    let tired = if pierces_tired { fatigue.0 } else { 0 };
    let penetration = difficulty.scale(
        rating.0 + bonus.0 + attack::mode_penetration(by) - tired - 5 * at_place
            + attack::agility_difference(agility.agility(), their_agility.agility()),
        standing.stance(),
    );
    let aside = attack::turned_aside(with.mode, shield.0, rng.below(100));
    Ok((!aside && (sure || penetration >= roll as i32)).then_some(place.0))
}

/// A spell laid on one a close swing lands on may answer it (Razor Cloak,
/// section 7): the spell's dice rolled `count * power` times at the power the
/// cloak had, less the attacker's own reduction, a deed at the attacker if
/// it comes to anything.
#[allow(clippy::type_complexity)]
fn answer(
    In((attack, victim, fate)): In<(Entity, Entity, Fate)>,
    mut commands: Commands,
    mut recorded: Query<&mut SwingResults>,
    attacks: Query<(&AttackBy, &AttackWith)>,
    arms: Query<&Reaches>,
    reductions: Query<&Reduction>,
    mut laying: Laying,
    content: Res<Catalogs>,
    mut rng: ResMut<GameRng>,
) -> Result {
    if matches!(fate, Fate::Reached { lands: false, .. } | Fate::Missed) {
        return Ok(());
    }
    let (&AttackBy(actor), with) = attacks.get(attack)?;
    if attack::is_missile(arms.get(with.arm)?.0) {
        return Ok(());
    }
    let Some((cloak, dice)) = laying.answer_blow(victim) else { return Ok(()) };
    let reduction = reductions.get(actor)?.0;
    let answer = attack::riposte(&mut rng, Some(dice), cloak.power, reduction);
    if answer == 0 {
        recorded.get_mut(attack)?.answer = Some(attack::Dealt::default());
        return Ok(());
    }
    let blow = Blow { damage: answer, effects: AttackEffects::default(), by_monster: false };
    let strike =
        effects::Strike::new(Rows::Blow(blow), Strength::default(), Some(victim), &content);
    record_hit(strike, actor, attack, true, &mut commands);
    Ok(())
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
    In((attack, victim, fate, place)): In<(Entity, Entity, Fate, usize)>,
    mut commands: Commands,
    attacks: Query<(&AttackBy, &AttackWith, &Caught)>,
    arms: Query<(
        &Rolls,
        &DamagePercent,
        &BlowEffects,
        &Slays,
        Option<&Critical>,
        Has<Word>,
        Option<&SoundClass>,
    )>,
    attackers: Query<(&Backstab, Option<&KnockOut>, &Level)>,
    victims: Query<(&Reduction, &Vitals, Option<&Ordered>, Has<PartyMember>, Has<CombatMove>)>,
    kinds: Query<&crate::game::actors::Kind>,
    round: Single<&Round, With<Battle>>,
    content: Res<Catalogs>,
    mut rng: ResMut<GameRng>,
    trained: Query<(&Calling, &Abilities)>,
    mut news: MessageWriter<CombatNews>,
) -> Result {
    use crate::content::items::AttackEffect;
    let astray = matches!(fate, Fate::Astray { .. });
    let (&AttackBy(actor), with, caught) = attacks.get(attack)?;
    let (rolls, percent, effects, slays, critical, by_monster, sound) = arms.get(with.arm)?;
    news.write(CombatNews::Struck { victim, place, sound_class: sound.map(|sound| sound.0) });
    practise(victim, Skill::IronSkin, &trained, &mut commands);
    let (backstab, knock_out, level) = attackers.get(actor)?;
    let (reduction, vitals, orders, member, walking) = victims.get(victim)?;

    let close = !attack::keeps_distance(with.mode);
    let surprise = caught.0;
    let on_the_move = moving(member, walking, &round);
    let mut count = if (surprise.unaware || on_the_move) && close { 2 } else { 1 };
    if surprise.natural && close {
        count += attack::backstab_extra(rng.below(100) as i32, backstab.0);
    }
    if with.mode == AttackMode::Berserk {
        count += 1;
    }
    if count > 1 && orders.is_some_and(Ordered::defends) && !surprise.unaware {
        count -= 1;
    }
    if let Ok(&crate::game::actors::Kind(kind)) = kinds.get(victim) {
        count += slays.0.iter().filter(|&&slain| slain == kind).count() as u32;
    }
    let rolled = attack::roll_dice(&mut rng, rolls.of(with.mode), count);
    let mut damage = attack::reduce(attack::damage_of(percent.0, rolled) as i32, reduction.0);
    let mut carried = effects.0;
    if astray {
        if damage > 0 {
            damage = damage.min((vitals.health.max / 5).max(1));
        }
    } else {
        if let Some(&Critical(skill)) = critical {
            let kill = &mut carried.chances[AttackEffect::Kill];
            *kill = (*kill + skill / 25 + u32::from(rng.below(25) < skill % 25)).min(100);
        }
        if let Some(&KnockOut(level)) = knock_out {
            let knock_out = &mut carried.chances[AttackEffect::KnockOut];
            *knock_out =
                (*knock_out + crate::game::characters::scale_by_level(level, 5.0) as u32).min(100);
        }
    }
    if damage == 0 {
        return Ok(());
    }
    let blow = Blow { damage, effects: carried, by_monster };
    let strength = attack::effect_strength(level.0);
    let strike = effects::Strike::new(Rows::Blow(blow), strength, Some(actor), &content);
    // Watched before it lands, which it does as it is made.
    record_hit(strike, victim, attack, false, &mut commands);
    Ok(())
}

/// A settled swing is told (section 7). One gone astray is told on its own
/// as a single hit, whatever its blow did; one that landed on whom it was
/// meant for, or a guard, is a hit of its attack, and what its blow did
/// counts toward the attack's tally. Then Razor Cloak's answer, if one was
/// made, is told on its own.
#[allow(clippy::type_complexity)]
fn tell(
    In((attack, victim, fate)): In<(Entity, Entity, Fate)>,
    mut commands: Commands,
    mut attacks: Query<(&AttackBy, &AttackWith, &mut Tally, &mut SwingResults)>,
    arms: Query<Option<&Trains>>,
    trained: Query<(&Calling, &Abilities)>,
    mut news: MessageWriter<CombatNews>,
) -> Result {
    let (&AttackBy(attacker), with, mut tally, mut results) = attacks.get_mut(attack)?;
    let SwingResults { blow: blew, answer: answered } = std::mem::take(&mut *results);
    let mut alone = |by, at, done: Option<attack::Dealt>| {
        let damage = done.as_ref().map_or(0, |done| done.damage);
        news.write(CombatNews::Result { attacker: by, target: at, hits: 1, damage });
        if let Some(done) = done.filter(|done| !done.rest.is_empty()) {
            news.write(CombatNews::Effects(done.rest));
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
        for &skill in arms.get(with.arm)?.map_or(&[][..], |trains| trains.0) {
            practise(attacker, skill, &trained, &mut commands);
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn pay_for_swing(
    In(attack): In<Entity>,
    mut commands: Commands,
    mut attacks: Query<(&AttackBy, &AttackWith, &mut SwingCount, Has<Fury>)>,
    arms: Query<(&Hand, Option<&Grip>, Has<Loaded>, Option<&Heft>, Has<TiresToSwing>)>,
    mut turns: Query<&mut AttacksLeft>,
    strikers: Query<(Option<&Weapon>, Option<&Missile>)>,
    held: Items,
    attackers: Query<(&Conditions, &Modifiers, Option<&Burden>)>,
    mut rng: ResMut<GameRng>,
) -> Result {
    let (&AttackBy(actor), with, mut count, fury) = attacks.get_mut(attack)?;
    let (hand, grip, loaded, heft, tires) = arms.get(with.arm)?;
    if let Ok((conditions, own, burden)) = attackers.get(actor) {
        if let Some(burden) = burden.filter(|_| tires) {
            let (below, add) = attack::stamina_draw(with.mode, heft.map(|heft| heft.0));
            let cost = (rng.below(below) + add)
                * if fury { 2 } else { 1 }
                * if conditions.has(Condition::Diseased) { 2 } else { 1 };
            let slowed = conditions.has(Condition::Slowed);
            let stamina = burden.load.scale_fatigue(cost, slowed, own.laid.stride > 0.0);
            commands.trigger(Tires { actor, stamina });
        }
    }
    // A monster's natural attack has no grip, and shoots nothing.
    let ranged = grip
        .and_then(|grip| grip.weapon())
        .and_then(|item| strikers.get(item).ok())
        .is_some_and(|(weapon, _)| weapon.is_some_and(|weapon| weapon.ranged));
    let slot = if loaded { hand.0.other() } else { hand.0 };
    let Some(item) = held.worn(actor, slot.equip()).filter(|_| ranged) else { return Ok(()) };
    let kept = strikers.get(item).is_ok_and(|(weapon, missile)| {
        weapon.is_some_and(|weapon| weapon.casts) || missile.is_some_and(|missile| missile.kept)
    });
    if kept && !loaded {
        return Ok(());
    }
    commands.trigger(Spend { item, amount: 1 });
    let left = held.charges(item).or(held.count(item));
    if attack::runs_out(left, count.made as usize) {
        turns.get_mut(actor)?.run_out(hand.0);
        count.spent = true;
    }
    Ok(())
}

/// An attack that ends took out of one that tires by what it does: twice
/// as much in a fury.
fn finish_attack(
    ends: On<AttackEnds>,
    mut commands: Commands,
    mut attacks: Query<(&AttackBy, &AttackAt, &AttackWith, Has<Fury>, &mut Tally)>,
    mut turns: Query<(&mut AttacksLeft, &Tempo)>,
    round: Single<&Round, With<Battle>>,
    mut news: MessageWriter<CombatNews>,
) -> Result {
    let (&AttackBy(actor), &AttackAt(target), with, fury, mut tally) =
        attacks.get_mut(ends.attack)?;
    let effort =
        if fury || with.mode == AttackMode::Berserk { Effort::Fury } else { Effort::Attack };
    commands.trigger(Exerted { actor, effort });
    let (hits, damage) = (tally.hits, tally.damage);
    news.write(CombatNews::Result { attacker: actor, target, hits, damage });
    if !tally.effects.is_empty() {
        news.write(CombatNews::Effects(std::mem::take(&mut tally.effects)));
    }
    let (mut left, tempo) = turns.get_mut(actor)?;
    if let Some(next) = attack::next_attack(left.left, tempo.initiative, left.due, round.moment) {
        left.due = next.slot;
        commands.entity(actor).insert(NextMoment(next.moment));
    } else {
        commands.trigger(Done { actor });
    }
    Ok(())
}

pub(super) fn plugin(app: &mut App) {
    app.add_observer(seek)
        .add_observer(pick)
        .add_observer(open)
        .add_observer(swing_again)
        .add_observer(finish_attack);
}
