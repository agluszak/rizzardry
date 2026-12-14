//! A strike applies its effects in order, reading the live result of each.
//! Immediate actions return what they did directly. A cast with flight or
//! completion work owns a [`Deed`]: it retains its targets and accumulated
//! effects until it can report [`Landed`].

pub mod applied;
pub mod defences;
pub mod definitions;
pub mod effects;
pub mod specials;

use bevy::ecs::entity_disabling::Disabled;
use bevy::prelude::*;

use crate::content::items::EquipClass;
use crate::content::spells::SpellId;
use crate::game::characters::Condition;
use crate::game::party::roster::PartyMember;
use definitions::Whom;
use effects::Strike;

/// What a deed did to one victim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Purified {
        victim: Entity,
    },
    Enchanted {
        victim: Entity,
        spell: SpellId,
    },
    Healed {
        victim: Entity,
        amount: u32,
    },
    Refreshed {
        victim: Entity,
        amount: u32,
    },
    Replenished {
        victim: Entity,
        amount: u32,
    },
    Damaged {
        victim: Entity,
        amount: u32,
    },
    Inflicted {
        victim: Entity,
        condition: Condition,
    },
    Cured {
        victim: Entity,
        condition: Condition,
    },
    Raised {
        victim: Entity,
    },
    GoldLost {
        amount: u32,
    },
    Destroyed {
        class: EquipClass,
        amount: u32,
    },
    Drained {
        victim: Entity,
        amount: u32,
    },
    /// Stamina a blow drained.
    Tired {
        victim: Entity,
        amount: u32,
    },
    Resisted {
        victim: Entity,
    },
    Reflected {
        victim: Entity,
    },
    Nothing {
        victim: Entity,
    },
}

/// A body lost health to something, whatever it was. Presentation can keep
/// this even if healing follows before it draws.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Damaged {
    pub body: Entity,
    pub amount: u32,
    pub died: bool,
}

/// Direct damage from a blow, hazard or poison: the same shield and actual
/// loss are used for gameplay and the damage notification.
pub(crate) fn hurt(
    body: Entity,
    vitals: &mut crate::game::characters::Vitals,
    amount: u32,
    by: Option<Entity>,
    (laying, damage): (&mut crate::game::actors::Laying, &mut MessageWriter<Damaged>),
) -> u32 {
    let lost = vitals.hurt(laying.absorb(body, amount), by);
    tell_damage(damage, body, lost, vitals.is_dead());
    lost
}

fn tell_damage(damage: &mut MessageWriter<Damaged>, body: Entity, amount: u32, died: bool) {
    if amount > 0 {
        damage.write(Damaged { body, amount, died });
    }
}

/// Something done to others, on its way to them: what lands on each, who
/// it has yet to reach, and what it has done so far.
#[derive(Component, Clone, Debug)]
pub struct Deed {
    pub strike: Strike,
    report: Impact,
    /// The original targets and their timers, cleared as each arrives.
    targets: Vec<(Entity, Option<Timer>)>,
    pub had_missile: bool,
}

#[derive(Clone, Debug, Default)]
struct Impact {
    effects: Vec<Effect>,
    harm: u32,
    party_reached: bool,
}

impl Deed {
    pub fn aimed_at(&self) -> impl Iterator<Item = Entity> + Clone + '_ {
        self.targets.iter().map(|&(victim, _)| victim)
    }

    /// A deed that reaches each victim at once or after its missile's
    /// flight in seconds.
    pub fn flying(
        strike: Strike,
        victims: impl IntoIterator<Item = (Entity, Option<f32>)>,
    ) -> Self {
        let mut had_missile = false;
        let targets = victims
            .into_iter()
            .map(|(victim, seconds)| {
                had_missile |= seconds.is_some();
                (victim, Some(Timer::from_seconds(seconds.unwrap_or(0.0), TimerMode::Once)))
            })
            .collect();
        Self { strike, targets, had_missile, report: Impact::default() }
    }
}

/// A strike that lands now rather than becoming a projectile. Its caller
/// takes the effects directly and owns their presentation.
pub(crate) fn strike_now(world: &mut World, strike: Strike, victim: Entity) -> Result<Vec<Effect>> {
    let mut report = Impact::default();
    let specs = strike.effects(world.resource::<crate::game::data::Catalogs>());
    effects::land(
        world,
        &strike,
        specs.filter(|spec| spec.on != Whom::Party),
        victim,
        &mut report,
    )?;
    Ok(report.effects)
}

/// All of a deed has landed: what it did, and the health its plain harm
/// would have taken. The deed is still there to be read, and gone after.
#[derive(EntityEvent, Clone, Debug)]
pub struct Landed {
    #[event_target]
    pub deed: Entity,
    pub effects: Vec<Effect>,
    pub harm: u32,
}

pub(crate) fn affected(effects: &[Effect]) -> bool {
    effects.iter().any(|effect| !matches!(effect, Effect::Nothing { .. }))
}

/// A deed is made: it lands on those it reaches at once.
fn release(made: On<Add<Deed>>, mut commands: Commands) {
    let id = made.entity;
    commands.queue(move |world: &mut World| arrive(world, id, std::time::Duration::ZERO));
}

/// Missiles fly on: each step brings them nearer those they are aimed at.
pub fn fly(mut commands: Commands, deeds: Query<Entity, With<Deed>>, time: Res<Time>) {
    let delta = time.delta();
    for deed in &deeds {
        commands.queue(move |world: &mut World| arrive(world, deed, delta));
    }
}

/// Land each due shot in target order, without setting its report aside
/// just to tick a timer. The deed stays readable through completion.
fn arrive(world: &mut World, id: Entity, delta: std::time::Duration) -> Result {
    let Some(mut deed) = world.get_mut::<Deed>(id) else { return Ok(()) };
    let mut due = Vec::new();
    let mut flying = false;
    for (victim, flight) in &mut deed.targets {
        let Some(timer) = flight else { continue };
        if timer.tick(delta).is_finished() {
            *flight = None;
            due.push(*victim);
        } else {
            flying = true;
        }
    }
    if due.is_empty() && flying {
        return Ok(());
    }
    let strike = deed.strike;
    let mut report = std::mem::take(&mut deed.report);
    let result = land_on(world, &strike, due, &mut report);
    if flying {
        if let Some(mut deed) = world.get_mut::<Deed>(id) {
            deed.report = report;
        }
    } else if world.get::<Deed>(id).is_some() {
        world.trigger(Landed { deed: id, effects: report.effects, harm: report.harm });
        world.despawn(id);
    }
    result
}

/// An immediate action has no entity, timer, or flight-completion observer.
pub(crate) fn resolve(
    world: &mut World,
    strike: Strike,
    victims: Vec<Entity>,
) -> Result<Vec<Effect>> {
    let mut report = Impact::default();
    land_on(world, &strike, victims, &mut report)?;
    Ok(report.effects)
}

fn land_on(
    world: &mut World,
    strike: &Strike,
    victims: Vec<Entity>,
    report: &mut Impact,
) -> Result {
    if victims.is_empty() {
        return Ok(());
    }
    let (specs, party): (Vec<_>, Vec<_>) = strike
        .effects(world.resource::<crate::game::data::Catalogs>())
        .partition(|spec| spec.on != Whom::Party);
    for victim in victims {
        if world.get::<Disabled>(victim).is_some()
            || world.get::<crate::game::characters::Vitals>(victim).is_none()
        {
            continue;
        }
        effects::land(world, strike, specs.iter().map(std::borrow::Cow::as_ref), victim, report)?;
        if !report.party_reached && world.get::<PartyMember>(victim).is_some() {
            report.party_reached = true;
            if !party.is_empty() {
                let () = world.run_system_cached_with(
                    effects::lands_on_party,
                    (strike, &party[..], &mut *report),
                )?;
            }
        }
    }
    Ok(())
}

pub struct HitsPlugin;

impl Plugin for HitsPlugin {
    fn build(&self, app: &mut App) {
        app.add_observer(release).add_message::<Damaged>();
    }
}
