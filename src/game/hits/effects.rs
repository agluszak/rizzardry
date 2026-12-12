//! Deed rows land in order, accounting for the result of the previous row.

use super::Impact;
use bevy::ecs::system::{InMut, InRef};
use bevy::prelude::*;
use std::sync::Arc;

use super::applied::{self, Outcome};
use super::defences;
use super::definitions::{self, Blow, EffectKind, EffectSpec, Rows, Whom};
use super::{Damaged, Deed, Effect};
use crate::content::characters::{Attribute, Skill};
use crate::content::items::EquipClass;
use crate::content::spells::{SpellDefinition, SpellId};
use crate::game::actors::spells::{Enchantment, Laying};
use crate::game::actors::{
    Attributes, Drained, Immune, Kind, Level, Nature, Resistances, Swallowed,
};
use crate::game::characters::{Calling, Condition, Conditions, Lasting, Practise, Vitals};
use crate::game::data::Catalogs;
use crate::game::difficulty::Difficulty;
use crate::game::inventory::PartyInventory;
use crate::game::items::{Items, Lose};
use crate::game::magic::{SpellPoints, Strength};
use crate::game::party::roster::{PartyMember, PartyRoster};
use crate::game::rng::GameRng;
use crate::game::world::hostility::{Allegiances, Side};
use crate::game::world::population::SpellBudget;

/// One thing landing: the rows it follows at a strength, a weapon's blow
/// behind them when it is one.
#[derive(Clone, Debug)]
pub struct Strike {
    pub effects: Arc<[EffectSpec]>,
    pub spell: Option<SpellId>,
    pub strength: Strength,
    pub blow: Option<Blow>,
    /// Who does it, and answers for a death it brings
    /// ([`Vitals::hurt`](crate::game::characters::Vitals::hurt)); nobody for
    /// a cloud's pulse, a trap or a device.
    pub by: Option<Entity>,
}

impl Strike {
    /// Resolve the authored effects once. Landing reads the deed, never its table again.
    pub fn new(rows: Rows, strength: Strength, by: Option<Entity>, content: &Catalogs) -> Self {
        let spell = rows.spell();
        let blow = match rows {
            Rows::Blow(blow) => Some(blow),
            _ => None,
        };
        let effects = rows
            .effects(content)
            .iter()
            .cloned()
            .filter_map(|row| applied::for_blow(row, blow))
            .collect();
        Self { effects, spell, strength, blow, by }
    }
}

/// A deed lands its row `row` on a victim, and then the next.
pub(super) fn land_for_deed(world: &mut World, id: Entity, victim: Entity) -> Result {
    let strike = world.get::<Deed>(id).ok_or("a deed in flight")?.strike.clone();
    let mut report = Impact::default();
    let result = land(world, &strike, victim, &mut report);
    if let Some(mut deed) = world.get_mut::<Deed>(id) {
        deed.report.effects.extend(report.effects);
        deed.report.harm += report.harm;
    }
    result
}

/// Apply each row before weighing the next against the victim's live state.
pub(super) fn land(
    world: &mut World,
    strike: &Strike,
    victim: Entity,
    report: &mut Impact,
) -> Result {
    let mut previous = None;
    for spec in strike.effects.iter().filter(|spec| spec.on != Whom::Party) {
        match world.run_system_cached_with(weigh, (spec, strike, (victim, previous)))? {
            Weighed::Skip => {}
            Weighed::Missed => previous = Some(Outcome::Missed),
            Weighed::Resisted => {
                report.effects.push(Effect::Resisted { victim });
                previous = Some(Outcome::Resisted);
            }
            Weighed::Through(spec, magnitude, alive) => {
                previous = Some(world.run_system_cached_with(
                    apply,
                    (strike, (victim, spec, magnitude), &mut *report),
                )?);
                if alive && world.get::<Vitals>(victim).is_some_and(Vitals::is_dead) {
                    world.trigger(crate::game::characters::Fell { body: victim });
                    world.flush();
                }
            }
        }
    }
    Ok(())
}

enum Weighed {
    Skip,
    Missed,
    Resisted,
    Through(EffectSpec, u32, bool),
}

fn weigh(
    (InRef(spec), InRef(strike), In((victim, previous))): (
        InRef<EffectSpec>,
        InRef<Strike>,
        In<(Entity, Option<Outcome>)>,
    ),
    victims: Query<(
        &Vitals,
        &Level,
        Allegiances,
        (&Resistances, &Immune, &Nature),
        Has<PartyMember>,
    )>,
    kinds: Query<&Kind>,
    content: Res<Catalogs>,
    trained: Query<(), With<Calling>>,
    difficulty: Res<Difficulty>,
    mut rng: ResMut<GameRng>,
    mut commands: Commands,
) -> Result<Weighed> {
    let (vitals, level, standing, (resistances, immune, nature), member) = victims.get(victim)?;
    let kind = kinds.get(victim).ok().map(|kind| kind.0);
    if !applied::is_for(spec, member, kind) {
        return Ok(Weighed::Skip);
    }
    if applied::waits(spec, previous) {
        return Ok(Weighed::Missed);
    }
    let spec = spec.clone().pick(&mut rng);
    let spell = strike.spell.map(|id| &content.spells[id]);
    let rolled = spec.roll.map_or(0, |roll| {
        definitions::roll(roll, strike.strength, strike.blow.as_ref(), spell, &mut rng)
    });
    let alive = !vitals.is_dead();
    let defended = defences::defend(
        &mut rng,
        (&spec, spec.realm(spell)),
        rolled,
        strike.strength,
        *difficulty,
        (!alive, level.0, standing.stance(), resistances),
        (immune.0, nature.death_immune),
    );
    Ok(match defended {
        defences::Defended::Through(magnitude) => Weighed::Through(spec, magnitude, alive),
        defences::Defended::Missed => Weighed::Missed,
        defences::Defended::Resisted { saved } => {
            if saved && trained.contains(victim) {
                commands.trigger(Practise { member: victim, skill: Skill::IronWill, usage: 2 });
            }
            Weighed::Resisted
        }
    })
}

fn apply(
    (InRef(strike), In((victim, row, magnitude)), InMut(report)): (
        InRef<Strike>,
        In<(Entity, EffectSpec, u32)>,
        InMut<Impact>,
    ),
    mut bodies: Query<(
        &mut Vitals,
        &mut Conditions,
        &mut Drained,
        &Attributes,
        &Side,
        Has<Calling>,
    )>,
    mut pools: Query<(Option<&mut SpellPoints>, Option<&mut SpellBudget>)>,
    mut laying: Laying,
    held: Items,
    content: Res<Catalogs>,
    mut rng: ResMut<GameRng>,
    mut damaged: MessageWriter<Damaged>,
    mut commands: Commands,
) -> Result<Outcome> {
    use EffectKind as K;
    let kind = &row.kind;
    let nothing_or = |amount, effect| if amount == 0 { Effect::Nothing { victim } } else { effect };
    match *kind {
        K::Harm | K::Sap | K::Slay | K::Tire | K::Heal | K::Refresh | K::Raise => {
            let (mut vitals, mut conditions, mut drained, a, _, trained) =
                bodies.get_mut(victim)?;
            let by = strike.by;
            let (lost, harm) = match *kind {
                K::Harm => {
                    // A leech gives back the magnitude the victim's health could
                    // bear, before a Guardian Angel takes any (retail
                    // `DrainTargetsLife`, `Magic Effects.cpp:1626-1650`).
                    report.harm += magnitude.min(vitals.health.current);
                    (vitals.hurt(laying.absorb(victim, magnitude), by), true)
                }
                K::Sap => {
                    (vitals.drain_health(&mut conditions, &mut drained, magnitude, by), false)
                }
                K::Slay => (vitals.slay(by), false),
                K::Tire => {
                    let amount = vitals.tire(magnitude);
                    report.effects.push(Effect::Tired { victim, amount });
                    return Ok(Outcome::Landed);
                }
                K::Heal => {
                    let amount = vitals.heal(magnitude);
                    report.effects.push(nothing_or(amount, Effect::Healed { victim, amount }));
                    return Ok(Outcome::Landed);
                }
                K::Refresh => {
                    let amount = vitals.rest(magnitude);
                    report.effects.push(nothing_or(amount, Effect::Refreshed { victim, amount }));
                    return Ok(Outcome::Landed);
                }
                // Only one who trained is raised.
                K::Raise if trained && !vitals.is_dead() => {
                    report.effects.push(Effect::Nothing { victim });
                    return Ok(Outcome::Missed);
                }
                K::Raise if trained => {
                    let (health, stamina) = applied::raised(
                        vitals.health.max,
                        vitals.stamina.max,
                        a[Attribute::Piety],
                        a[Attribute::Vitality],
                    );
                    vitals.raise(health, stamina);
                    report.effects.push(Effect::Raised { victim });
                    return Ok(Outcome::Landed);
                }
                _ => return Ok(Outcome::Missed),
            };
            report.effects.push(Effect::Damaged { victim, amount: lost });
            if lost > 0 {
                damaged.write(Damaged { body: victim, amount: lost, died: vitals.is_dead() });
            }
            if harm && lost > 0 && !vitals.is_dead() {
                conditions.wake_on_hit(a[Attribute::Senses], &mut rng);
            }
        }
        K::Afflict { .. } | K::Swallow | K::Cure { .. } | K::Cleanse | K::Renew => {
            let (_, mut conditions, mut drained, _, standing, _) = bodies.get_mut(victim)?;
            let effect = match *kind {
                K::Afflict { condition, poison, indefinite } => {
                    let stance = standing.now(&conditions);
                    let Some(lasting) = applied::afflicts(condition, stance, indefinite, magnitude)
                    else {
                        return Ok(Outcome::Missed);
                    };
                    if condition == Condition::Poisoned {
                        conditions.poison(lasting, poison);
                    } else if condition != Condition::Slowed {
                        conditions.afflict(condition, lasting);
                    } else if let Some(left) = laying.slow(victim, lasting) {
                        conditions.afflict(condition, left);
                    }
                    Effect::Inflicted { victim, condition }
                }
                K::Swallow => {
                    let Some(by) = strike.by else { return Ok(Outcome::Missed) };
                    conditions.afflict(Condition::Missing, Lasting::Indefinite);
                    commands.entity(victim).insert(Swallowed(by));
                    Effect::Inflicted { victim, condition: Condition::Missing }
                }
                K::Cure { conditions: ref cures, outright } => {
                    let strength = strike.strength;
                    if cures.contains(&Condition::Poisoned) {
                        conditions.weaken_poison(defences::cure_rounds(strength), &mut rng);
                    }
                    let cured = defences::cure(&mut rng, &conditions, cures, strength, outright);
                    for &(condition, left) in &cured.shortened {
                        conditions.shorten(condition, left);
                    }
                    for &condition in &cured.lifted {
                        conditions.lift(condition);
                    }
                    match cured.lifted.first() {
                        Some(&condition) => Effect::Cured { victim, condition },
                        None => Effect::Nothing { victim },
                    }
                }
                K::Cleanse => {
                    let condition = conditions
                        .iter()
                        .map(|&(condition, _)| condition)
                        .find(|&condition| condition != Condition::Infatuated);
                    conditions.lift_all();
                    condition.map_or(Effect::Nothing { victim }, |condition| Effect::Cured {
                        victim,
                        condition,
                    })
                }
                K::Renew if drained.lift(&mut conditions) => {
                    Effect::Cured { victim, condition: Condition::Drained }
                }
                K::Renew => Effect::Nothing { victim },
                _ => return Ok(Outcome::Missed),
            };
            report.effects.push(effect);
        }
        K::DrainBudget | K::DrainPool | K::DrainRealm(_) | K::Replenish => {
            if *kind == K::DrainBudget {
                // Only a monster has a budget of spell points.
                let (_, Some(mut budget)) = pools.get_mut(victim)? else {
                    return Ok(Outcome::Missed);
                };
                let amount = budget.0.min(magnitude);
                budget.0 -= amount;
                report.effects.push(Effect::Drained { victim, amount });
                return Ok(Outcome::Landed);
            }
            // Only a member has spell points of their own.
            let (Some(mut pool), _) = pools.get_mut(victim)? else { return Ok(Outcome::Missed) };
            let effect = match *kind {
                K::Replenish => {
                    let amount = pool.restore_evenly(magnitude);
                    nothing_or(amount, Effect::Replenished { victim, amount })
                }
                K::DrainRealm(realm) => {
                    let realms = realm.map_or(enumset::EnumSet::all(), enumset::EnumSet::only);
                    let amount =
                        realms.iter().map(|realm| pool.drain_realm(realm, magnitude)).sum();
                    Effect::Drained { victim, amount }
                }
                _ => Effect::Drained { victim, amount: pool.drain(magnitude, &mut rng) },
            };
            report.effects.push(effect);
        }
        K::SpellPurify | K::Enchant(_) | K::SpellEnchant => {
            let strength = strike.strength;
            let own = || {
                strike
                    .spell
                    .map(|id| &content.spells[id])
                    .expect("only a spell's row is the spell's own")
            };
            let (spell, answers_slowing) = match kind {
                K::SpellPurify => {
                    laying.purify(victim, magnitude + own().level);
                    report.effects.push(Effect::Purified { victim });
                    return Ok(Outcome::Landed);
                }
                K::Enchant(spell) => (*spell, answers_slowing(&content.spells[*spell])),
                K::SpellEnchant => (own().id, answers_slowing(own())),
                _ => return Ok(Outcome::Missed),
            };
            let (vitals, mut conditions, ..) = bodies.get_mut(victim)?;
            let turns = if answers_slowing { conditions.hasted(magnitude) } else { magnitude };
            let dead = vitals.is_dead();
            let laid =
                !dead && lay(&mut laying, victim, spell, turns, strength, &content, &mut rng);
            let spent = answers_slowing && turns == 0 && magnitude > 0;
            report.effects.push(if !dead && (laid || spent) {
                Effect::Enchanted { victim, spell }
            } else {
                Effect::Nothing { victim }
            });
        }
        K::Burn if bodies.get(victim).is_ok_and(|(_, _, _, _, _, trained)| trained) => {
            let burnt = scorch(held.carried(victim), &held, magnitude, &mut rng, &mut commands);
            report.effects.extend(burnt);
        }
        _ => return Ok(Outcome::Missed),
    }
    Ok(Outcome::Landed)
}

/// A deed's rows for the party itself land once (retail visits the party's
/// shared slots, pool and purse apart from its members): what the living
/// members have of spell points, the spells laid on the party, the pool
/// that heat takes from, and the purse.
#[allow(clippy::type_complexity)]
pub(super) fn lands_on_party(
    In(id): In<Entity>,
    mut deeds: Query<&mut Deed>,
    party: Single<(Entity, &mut PartyInventory, &PartyRoster)>,
    mut members: Query<(&Vitals, &mut SpellPoints)>,
    mut laying: Laying,
    held: Items,
    content: Res<Catalogs>,
    mut rng: ResMut<GameRng>,
    mut commands: Commands,
) -> Result {
    use EffectKind as K;
    let mut deed = deeds.get_mut(id)?;
    let (party, mut inventory, roster) = party.into_inner();
    let victim = party;
    let strike = deed.strike.clone();
    let own = || {
        strike.spell.map(|id| &content.spells[id]).expect("only a spell's row is the spell's own")
    };
    let mut previous = None;
    for spec in strike.effects.iter().filter(|row| row.on == Whom::Party) {
        if applied::waits(spec, previous) {
            previous = Some(Outcome::Missed);
            continue;
        }
        let magnitude = spec.roll.map_or(0, |roll| {
            definitions::roll(
                roll,
                strike.strength,
                strike.blow.as_ref(),
                strike.spell.map(|id| &content.spells[id]),
                &mut rng,
            )
        });
        if spec.chance.is_some_and(|chance| rng.below(100) >= chance) {
            previous = Some(Outcome::Missed);
            continue;
        }
        match &spec.kind {
            K::DrainPool => {
                for member in roster.iter() {
                    let Ok((vitals, mut pool)) = members.get_mut(member) else { continue };
                    if vitals.is_dead() {
                        continue;
                    }
                    let amount = pool.drain(magnitude, &mut rng);
                    deed.report.effects.push(Effect::Drained { victim: member, amount });
                }
            }
            K::SpellPurify => {
                laying.purify(party, magnitude + own().level);
                deed.report.effects.push(Effect::Purified { victim });
            }
            K::SpellEnchant => {
                let spell = own().id;
                let laid =
                    lay(&mut laying, party, spell, magnitude, strike.strength, &content, &mut rng);
                deed.report.effects.push(if laid {
                    Effect::Enchanted { victim, spell }
                } else {
                    Effect::Nothing { victim }
                });
            }
            K::Burn => {
                let pool = held.pool(party).iter().copied();
                let burnt = scorch(pool, &held, magnitude, &mut rng, &mut commands);
                deed.report.effects.extend(burnt);
            }
            K::LoseGold => {
                // A percent of the purse, at most all of it.
                let amount = inventory.gold * magnitude.min(100) / 100;
                inventory.gold -= amount;
                deed.report.effects.push(Effect::GoldLost { amount });
            }
            K::Dispel => laying.dispel(party),
            _ => unreachable!("not an effect on the party itself"),
        }
        previous = Some(Outcome::Landed);
    }
    Ok(())
}

/// Lay a spell on a bearer for `turns` at a cast's strength; the absorption of
/// a spell that absorbs damage is rolled as it is laid. Whether it took.
fn lay(
    laying: &mut Laying,
    bearer: Entity,
    spell: SpellId,
    turns: u32,
    strength: Strength,
    content: &Catalogs,
    rng: &mut GameRng,
) -> bool {
    let definition = &content.spells[spell];
    let absorbing = definitions::row(definition).is_some_and(|row| row.absorbs);
    let absorbs = applied::absorbs(rng, absorbing, definition.dice, strength.power, strength.boost);
    let laid = Enchantment { spell, power: strength.power, boost: strength.boost };
    laying.lay(bearer, laid, turns, absorbs)
}

/// Heat takes each potion, scroll or book among `items` at `chance` percent,
/// each of a stack on its own; what it took is lost, and told of by class.
fn scorch(
    items: impl IntoIterator<Item = Entity>,
    held: &Items,
    chance: u32,
    rng: &mut GameRng,
    commands: &mut Commands,
) -> Vec<Effect> {
    let classes = [EquipClass::Potion, EquipClass::Scroll, EquipClass::Spellbook];
    let mut burnt = [0; 3];
    for item in items {
        let Some(class) = held.flammable(item) else { continue };
        let lost = applied::burnt(rng, held.units(item), chance);
        if lost > 0 {
            burnt[classes.iter().position(|&burns| burns == class).unwrap()] += u32::from(lost);
            commands.trigger(Lose { item, amount: lost });
        }
    }
    classes
        .into_iter()
        .zip(burnt)
        .filter(|&(_, amount)| amount != 0)
        .map(|(class, amount)| Effect::Destroyed { class, amount })
        .collect()
}

/// Haste first spends itself on a slowing.
fn answers_slowing(spell: &SpellDefinition) -> bool {
    definitions::row(spell).is_some_and(|row| row.answers_slowing)
}
