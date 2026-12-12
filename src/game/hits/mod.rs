//! Deeds and what they do to those they reach. Whoever does something to
//! others (a cast, a breath, a cloud's pulse, a trap) makes a [`Deed`] aimed
//! at its victims; it lands on each as it arrives and, once all of it has
//! landed, says so ([`Landed`]) and is gone. What follows a deed is its
//! maker's business: the maker sets its own observer of [`Landed`] on the
//! deed before it lands (it lands as it is made, unless a missile flies),
//! and whatever it put beside the deed is there for that observer to read.
//! A weapon's blows land the same way, swing by swing, within their attack.

pub mod applied;
pub mod defences;
pub mod definitions;
pub mod effects;
pub mod specials;

use bevy::prelude::*;

use crate::content::items::EquipClass;
use crate::content::spells::SpellId;
use crate::game::characters::Condition;
use crate::game::party::roster::PartyMember;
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

/// Something done to others, on its way to them: what lands on each, who
/// it has yet to reach, and what it has done so far.
#[derive(Component, Clone, Debug)]
pub struct Deed {
    pub strike: Strike,
    report: Impact,
    /// The original targets, with the time still to fly or a completed arrival.
    targets: Vec<(Entity, Option<Timer>)>,
    /// Its party effects have landed, with the first member reached.
    party_reached: bool,
}

#[derive(Clone, Debug, Default)]
struct Impact {
    effects: Vec<Effect>,
    harm: u32,
}

impl Deed {
    pub fn aimed_at(&self) -> impl Iterator<Item = Entity> + Clone + '_ {
        self.targets.iter().map(|&(victim, _)| victim)
    }

    /// A deed that reaches its victims at once.
    pub fn at(strike: Strike, victims: impl IntoIterator<Item = Entity>) -> Self {
        Self::flying(strike, victims.into_iter().map(|victim| (victim, None)))
    }

    /// A deed that reaches each victim at once or after its missile's
    /// flight in seconds.
    pub fn flying(
        strike: Strike,
        victims: impl IntoIterator<Item = (Entity, Option<f32>)>,
    ) -> Self {
        let targets = victims
            .into_iter()
            .map(|(victim, seconds)| {
                (victim, Some(Timer::from_seconds(seconds.unwrap_or(0.0), TimerMode::Once)))
            })
            .collect();
        Self { strike, targets, report: Impact::default(), party_reached: false }
    }
}

/// A strike that lands now rather than becoming a projectile. Its caller
/// takes the effects directly and owns their presentation.
pub(crate) fn strike_now(world: &mut World, strike: Strike, victim: Entity) -> Result<Vec<Effect>> {
    let mut report = Impact::default();
    effects::land(world, &strike, victim, &mut report)?;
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

impl Landed {
    /// Whether it did anything to anyone.
    pub fn affected(&self) -> bool {
        self.effects.iter().any(|effect| !matches!(effect, Effect::Nothing { .. }))
    }
}

/// A deed is made: it lands on those it reaches at once.
fn release(made: On<Add<Deed>>, mut commands: Commands) {
    commands.run_system_cached_with(arrive, made.entity);
}

/// Missiles fly on: each step brings them nearer those they are aimed at.
pub fn fly(mut commands: Commands, mut deeds: Query<(Entity, &mut Deed)>, time: Res<Time>) {
    for (deed, mut flying) in &mut deeds {
        let mut due = false;
        for (_, arrival) in &mut flying.targets {
            if let Some(timer) = arrival {
                due |= timer.tick(time.delta()).is_finished();
            }
        }
        if due {
            commands.run_system_cached_with(arrive, deed);
        }
    }
}

/// A deed lands on those it has reached (retail `FinishSpellEffectTargets`),
/// each in turn; its party effects land once, with the first member
/// reached. Once nobody is left to reach it has landed, and is gone.
fn arrive(
    In(id): In<Entity>,
    mut commands: Commands,
    mut deeds: Query<&mut Deed>,
    members: Query<(), With<PartyMember>>,
    bodies: Query<(), With<crate::game::characters::Vitals>>,
) -> Result {
    let mut deed = deeds.get_mut(id)?;
    let Deed { targets, party_reached, .. } = &mut *deed;
    let mut flying = false;
    for (victim, flight) in targets {
        let Some(timer) = flight else { continue };
        if !timer.duration().is_zero() && !timer.is_finished() {
            flying = true;
            continue;
        }
        *flight = None;
        if !bodies.contains(*victim) {
            continue;
        }
        let (deed, victim) = (id, *victim);
        commands.queue(move |world: &mut World| effects::land_for_deed(world, deed, victim));
        if members.contains(victim) && !*party_reached {
            *party_reached = true;
            commands.run_system_cached_with(effects::lands_on_party, deed);
        }
    }
    if !flying {
        commands.run_system_cached_with(reached, id);
    }
    Ok(())
}

/// A deed has reached everyone it was aimed at: it has landed, and is gone.
fn reached(In(id): In<Entity>, mut deeds: Query<&mut Deed>, mut commands: Commands) -> Result {
    let mut deed = deeds.get_mut(id)?;
    commands.trigger(Landed {
        deed: id,
        effects: std::mem::take(&mut deed.report.effects),
        harm: deed.report.harm,
    });
    commands.entity(id).despawn();
    Ok(())
}

pub struct HitsPlugin;

impl Plugin for HitsPlugin {
    fn build(&self, app: &mut App) {
        app.add_observer(release).add_message::<Damaged>();
    }
}
