//! A round's end (retail `EndCombatRound`, `AdvanceCombatRound`,
//! `AdvanceTimedEffects`). Once everyone has acted, nothing is in flight
//! and the last pause is over, the round ends, and what
//! follows is one chain, each step its own event with its own observers, in
//! the order of `docs/rules/round.md`: a round of game time passes
//! ([`Elapsed`]); groups with nothing left to fight leave; those who held
//! back get their breath and special attacks cool; the clouds pulse, and
//! what the pulses did lands and its deaths are settled as they do
//! ([`Fell`]); the spells laid age; whether the fight is over;
//! the party looks again at who it fights; and the round is ended.
//! Observers are not ordered, so the order is the order the steps are
//! triggered in, each one's work done before the next is begun.

use avian3d::prelude::Position;
use bevy::prelude::*;

use super::monster;
use super::turn::{MadeSpecial, SpecialCooldown, Waited};
use super::{
    Battle, CombatNews, Combatant, Combatants, PASSIVE_ROUNDS, Pause, ROUND_SECONDS, Round, Spoils,
};
use crate::content::spells::Pulsing;
use crate::game::actors::Laid;
use crate::game::actors::Places;
use crate::game::actors::spells::LaidOn;
use crate::game::actors::time::{Elapsed, Mending, Pace};
use crate::game::characters::Condition;
use crate::game::characters::Vitals;
use crate::game::magic::aim::{Against, Area, Reaching};
use crate::game::party::body::PartyBody;
use crate::game::party::roster::PartyRoster;
use crate::game::rng::GameRng;
use crate::game::time::{AGING_TICK_MS, GameClock};
use crate::game::world::hostility::Stance;
use crate::game::world::identify::{GroupMembers, GroupRecognition};
use bevy::ecs::relationship::RelationshipTarget;
use bevy::ecs::system::InRef;

/// The round's consequences and its verdict are one operation. Keep the
/// departing actors locally until pulses, aging and body settling are done.
pub(super) fn end_the_round(world: &mut World, fight: Entity) -> Result {
    let ticks = world.resource_mut::<GameClock>().advance(AGING_TICK_MS);
    world.trigger(Elapsed { ticks, pace: Pace::Fighting });
    world.flush();
    if world.get::<Battle>(fight).is_none() {
        return Ok(());
    }
    let leaving: Vec<Entity> = world.run_system_cached_with(leave_fight, fight)?;
    let () = world.run_system_cached_with(rest_and_cool, fight)?;
    let () = world.run_system_cached_with(pulse_clouds, fight)?;
    world.run_system_cached_with(crate::game::actors::spells::age, ticks.aging)?;
    world.flush();
    crate::game::actors::settle(world);
    if world.get::<Battle>(fight).is_none() {
        return Ok(());
    }
    let over = world.run_system_cached_with(judge_victory, (fight, leaving.as_slice()))?;
    let () = world.run_system_cached_with(look_again, fight)?;
    if let Some(mut round) = world.get_mut::<Round>(fight) {
        round.moment = None;
        round.party_move = super::PartyMove::None;
    }
    for monster in leaving {
        if let Ok(mut monster) = world.get_entity_mut(monster) {
            monster.remove::<Combatant>();
        }
    }
    if over {
        world.remove_resource::<Battle>();
    }
    Ok(())
}

/// Groups with nothing left to fight leave it (retail
/// `CheckMonsterGroupsLeaveCombat`), each by its members still fighting: a
/// hostile group stays while a member makes out the party or sees a foe of
/// its own, and keeps the fight engaged only by making out the party; a
/// friendly one stays while a member sees a foe; a neutral one while a
/// member stands with the fight. When no hostile group is left engaged,
/// everyone leaves. A foe of its own a member sees is another fighting
/// monster against it that its eyes make out, or the party, if a member
/// stands against it and its eyes make the party out.
fn leave_fight(
    In(fight): In<Entity>,
    fights: Query<Option<&Combatants>, With<Round>>,
    groups: Query<&GroupMembers>,
    sides: super::hostility::Sides,
    grouped: Query<&crate::game::world::identify::GroupMember>,
    making_out: Query<(), With<super::monster::sight::MakesOutParty>>,
    reinforcing: super::monster::sight::Reinforcement,
    bodies: Query<(&Vitals, crate::game::world::hostility::StandingBody)>,
    eyesight: super::monster::sight::Eyesight,
) -> Result<Vec<Entity>> {
    let combatants = fights.get(fight)?.map_or(&[][..], Combatants::entities);
    let body = |actor: Entity| bodies.get(actor).expect("a combatant has a body");
    // A living foe, by how they stand; the dead are nobody's foe.
    let living: bevy::ecs::entity::EntityHashMap<_> = combatants
        .iter()
        .filter_map(|&actor| {
            let (vitals, standing) = body(actor);
            (!vitals.is_dead()).then_some((actor, standing))
        })
        .collect();
    let sees_foe = |m: Entity| {
        let mine = living[&m].standing(&sides);
        combatants.iter().any(|&other| {
            other != m
                && living.get(&other).is_some_and(|theirs| {
                    crate::game::world::hostility::between(mine, theirs.standing(&sides))
                        == Stance::Hostile
                        && eyesight.makes_out(m, other)
                })
        })
    };
    // The groups fighting, as their members joined; a member is of none.
    let fought: bevy::ecs::entity::EntityIndexSet =
        grouped.iter_many(combatants).flatten().map(|member| member.0).collect();
    let mut engaged = false;
    let mut going = bevy::ecs::entity::EntityHashSet::default();
    for group in fought {
        let Ok(group_members) = groups.get(group) else { continue };
        let fellows = || group_members.iter().filter(|m| living.contains_key(m));
        let Some(side) = fellows().next().map(|m| living[&m].own(&sides)) else {
            going.insert(group);
            continue;
        };
        let (stays, engages) = match side {
            Stance::Neutral => (fellows().any(|m| reinforcing.contains(m, &sides)), false),
            Stance::Hostile => {
                let engages = fellows().any(|m| making_out.contains(m));
                (engages || fellows().any(&sees_foe), engages)
            }
            Stance::Friendly => (fellows().any(&sees_foe), false),
        };
        engaged |= engages;
        if !stays {
            going.insert(group);
        }
    }
    Ok(combatants
        .iter()
        .copied()
        .filter(|&combatant| {
            !engaged || grouped.get(combatant).is_ok_and(|group| going.contains(&group.0))
        })
        .collect())
}

/// Whoever held back this round (a body that waited, a member who
/// defended), or lies asleep or knocked out, gets its breath back (retail
/// `AdvanceCombatRound`): two dice of a twentieth of its most, less one,
/// from one to 255 sides, which one who gets their wind back fast scales.
fn rest_and_cool(
    In(fight): In<Entity>,
    fights: Query<Option<&Combatants>>,
    mut bodies: Query<(
        &mut Vitals,
        &crate::game::characters::Conditions,
        Has<Waited>,
        &Mending,
        Option<&mut SpecialCooldown>,
        Has<MadeSpecial>,
    )>,
    mut rng: ResMut<GameRng>,
) -> Result {
    for &body in fights.get(fight)?.map_or(&[][..], Combatants::entities) {
        let (mut vitals, conditions, waited, mending, cooldown, made_special) =
            bodies.get_mut(body)?;
        if let Some(mut cooldown) = cooldown
            && cooldown.0 > 0
            && !made_special
        {
            cooldown.0 -= 1;
        }
        let resting = waited
            || matches!(conditions.worst(), Some(Condition::Asleep | Condition::Unconscious));
        if vitals.is_dead() || !resting {
            continue;
        }
        let maximum = vitals.stamina.max;
        let sides = (maximum / 20).clamp(2, 256) as i32 - 1;
        let rolled = rng.roll(crate::content::items::Dice { count: 2, sides, base: 0 });
        let gained = mending.tireless.map_or(rolled, |scale| (scale * rolled as f32) as u32);
        if vitals.stamina.current < maximum || conditions.exhausted() {
            vitals.rest(gained);
        }
    }
    Ok(())
}

/// Each pulsing spell laid pulses on whoever it hangs over (retail
/// `AdvanceTimedEffects`; a spell's last turn still pulses): one on the
/// party on its living members, one on a monster on it, and Ring of Fire
/// on the monsters close around the party, sampled anew each pulse: a
/// blast at the party's centre, against those who oppose it. A pulse is a
/// deed with no caster.
fn pulse_clouds(
    In(fight): In<Entity>,
    mut commands: Commands,
    fights: Query<Option<&Combatants>>,
    laid_spells: Query<(&LaidOn, &crate::game::actors::Enchantment)>,
    content: Res<crate::game::data::Catalogs>,
    vitals: Query<&Vitals>,
    party: Single<(Entity, &Position, &PartyRoster)>,
    reaching: Reaching,
) -> Result {
    let (party, position, roster) = *party;
    let combatants = fights.get(fight)?.map_or(&[][..], Combatants::entities);
    let alive = |body: Entity| vitals.get(body).is_ok_and(|vitals| !vitals.is_dead());
    // The party's first, then each monster's, in the order clouds pulse.
    let mut order: Vec<_> = laid_spells
        .iter()
        .filter_map(|(&LaidOn(bearer), laid)| {
            let spell = content.spells.get(laid.spell)?;
            Some((bearer, laid, spell, spell.facts.pulse?))
        })
        .collect();
    order.sort_by_key(|(bearer, _, _, pulse)| (*bearer != party, pulse.order));
    for (bearer, laid, spell, pulse) in order {
        let rows = crate::game::hits::definitions::Rows::Pulse(laid.spell);
        if rows.effects(&content, laid.power).is_empty() {
            continue;
        }
        let victims = if pulse.on == Pulsing::AroundParty {
            let centre = PartyBody::centre(PartyBody::eye(position));
            let radius =
                crate::game::party::body::RADIUS + crate::content::species::Reach::Short.metres();
            let area = Area::Blast { spot: centre, sight_from: None, radius };
            reaching.takes(area, None, Against::Opponents(Stance::Friendly))
        } else if bearer == party {
            roster.iter().filter(|&member| alive(member)).collect()
        } else {
            (combatants.contains(&bearer) && alive(bearer)).then_some(bearer).into_iter().collect()
        };
        // Ring of Fire is as strong as three times its power. Other pulses
        // read the enchantment's own power and boost.
        let strength = if pulse.on == Pulsing::AroundParty {
            crate::game::magic::Strength { power: laid.power, boost: 0, against: laid.power * 3 }
        } else {
            crate::game::magic::power::strength(0, laid.power, laid.boost, spell)
        };
        let strike = crate::game::hits::effects::Strike::new(rows, strength, None);
        commands.queue(move |world: &mut World| -> Result {
            let effects = crate::game::hits::resolve(world, strike, victims)?;
            if let Some(mut round) = world.get_mut::<Round>(fight) {
                round.attacked(crate::game::hits::affected(&effects));
            }
            crate::game::magic::landed::report(world, effects);
            Ok(())
        });
    }
    Ok(())
}

/// The fight is over when no hostile stays in it, or nobody attacked or
/// closed in for two rounds; the living, the unconscious included, share
/// its experience. Poison may have killed the last of the party as the
/// round passed: that is their defeat, not a victory.
fn judge_victory(
    (In(fight), InRef(leaving)): (In<Entity>, InRef<[Entity]>),
    mut fights: Query<(&mut Battle, &Round, &Spoils, &mut Pause, Option<&Combatants>)>,
    mut members: Query<(&mut crate::game::characters::Experience, &Vitals)>,
    sides: super::hostility::Sides,
    monsters: Query<(
        &crate::game::actors::arm::Arms,
        &Vitals,
        crate::game::world::hostility::StandingBody,
        Option<&crate::game::world::navigation::Walker>,
    )>,
    places: Places,
    roster: Single<&PartyRoster>,
    mut news: MessageWriter<CombatNews>,
) -> Result<bool> {
    let (mut battle, round, spoils, mut pause, combatants) = fights.get_mut(fight)?;
    // A fight nobody is in is not judged.
    let Some(combatants) = combatants else { return Ok(false) };
    let living = || roster.iter().filter(|&m| members.get(m).is_ok_and(|(_, v)| !v.is_dead()));
    let mut party_place = None;
    if living().next().is_none() {
        return Ok(false);
    }
    pause.0 = Timer::from_seconds(ROUND_SECONDS, TimerMode::Once);
    let mut active = round.attacked;
    let mut hostiles_left = false;
    for &entity in combatants.entities() {
        let Ok((arms, vitals, standing, walker)) = monsters.get(entity) else { continue };
        if vitals.is_dead() {
            continue;
        }
        active |= !active
            && walker.is_some_and(|walker| walker.speed > 0.0)
            && monster::close::needs_approach(
                true,
                arms.longest().unwrap_or(crate::content::species::Reach::Touch),
                party_place
                    .get_or_insert_with(|| roster.first().map(|&member| places.of(member)))
                    .as_ref()
                    .map_or(f32::INFINITY, |party| places.of(entity).gap(party)),
            );
        hostiles_left |= !hostiles_left
            && !leaving.contains(&entity)
            && standing.stance(&sides) == Stance::Hostile;
        if active && hostiles_left {
            break;
        }
    }
    battle.passive_rounds = if active { 0 } else { battle.passive_rounds + 1 };
    if hostiles_left && battle.passive_rounds < PASSIVE_ROUNDS {
        return Ok(false);
    }
    let living: Vec<_> = living().collect();
    let each = spoils.experience / living.len() as u32;
    if each > 0 {
        for &member in &living {
            members.get_mut(member).unwrap().0.earned += u64::from(each);
        }
    }
    news.write(if spoils.kills > 0 {
        CombatNews::Won { kills: spoils.kills, experience_each: each }
    } else {
        CombatNews::Over
    });
    Ok(true)
}

/// Recognition is part of each round's end, before the next accepted action
/// or the fight's end can change its meaning: the party looks again at who
/// it fights.
fn look_again(
    In(fight): In<Entity>,
    fights: Query<Option<&Combatants>>,
    party: Single<(Entity, &Position, &PartyBody)>,
    laid: Laid,
    mut recognition: GroupRecognition,
    mut rng: ResMut<GameRng>,
) -> Result {
    let (party, position, body) = *party;
    let combatants = fights.get(fight)?.map_or(&[][..], Combatants::entities);
    recognition.detect(
        PartyBody::eye(position),
        body.forward(),
        Some(combatants),
        laid.bonus(party).warns,
        false,
        &mut rng,
    );
    Ok(())
}
