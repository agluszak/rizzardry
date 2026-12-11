//! Casting a learned spell, using an item's spell, or a monster's slot
//! (`docs/rules/casting.md`, "How this is built"). A spell that ends in a
//! deed is cast by one observer ([`deed::cast`]). A utility spell finds
//! its target, pays and rolls, and carries out its working immediately.
//!
//! Choosing never spends anything. A refused cast spends nothing; one that is
//! rolled pays even when it fizzles or backfires. Its deed keeps its own copy
//! of the spell and victims, so using the last potion still heals, and a
//! missile in flight still lands after its caster falls.

mod deed;
mod means;
use bevy::prelude::*;

pub use self::means::{goes_again, resolvable, usable_item, usable_items};
pub use super::aim::reaches;
use super::may::Refusal;
use super::reach::{Aim, Marked};
use super::{Outcome, Strength};
use crate::content::spells::{SpellDefinition, SpellId, Working};
use crate::game::hits::Effect;

/// An accepted magic action: what it is cast with (a castable: a learned
/// spell, an item, a monster's slot), the power asked for, and the aim,
/// nothing resolved yet. A learned spell's power is asked for, or
/// [`power::AUTO`], and clamped to what the caster can afford when it runs;
/// an item casts at its own; a monster's slot at the power it chose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MagicChoice {
    pub castable: Entity,
    pub power: u32,
    pub aim: Aim,
}

/// What became of a magic action, for whoever tells the player.
#[derive(Message, Clone, Debug, PartialEq)]
pub enum MagicNews {
    Done(Report),
    /// A blind caster's spell went astray.
    Astray {
        caster: Entity,
    },
    /// What a deed of magic did, once all of it has landed.
    Landed {
        effects: Vec<Effect>,
    },
    Refused {
        caster: Entity,
        refusal: Refusal,
    },
}

/// A cast was refused, by whoever checked it: the caster is told
/// ([`MagicNews::Refused`]), and a member who was ordered to cast defends
/// instead.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Refused {
    #[event_target]
    pub caster: Entity,
    pub refusal: Refusal,
}

/// The caster is told their cast was refused.
pub fn refuse(refused: On<Refused>, mut news: MessageWriter<MagicNews>) {
    news.write(MagicNews::Refused { caster: refused.caster, refusal: refused.refusal });
}

/// What a cast did.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub caster: Entity,
    pub spell: SpellId,
    pub power: u32,
    /// The item it came from, already spent.
    pub item: Option<String>,
    pub outcome: Outcome,
    /// What a utility spell did; what a deed does is told as it lands
    /// ([`MagicNews::Landed`]).
    pub effects: Vec<Effect>,
}

/// A cast's practice, owed once its deed has landed: its caster practises
/// these skills if the cast affected anyone (retail `SpellAffectedTarget`),
/// or whatever came of it once a missile is on its way.
#[derive(Component, Clone, Debug)]
pub struct Practice {
    pub caster: Entity,
    pub skills: Vec<(crate::content::characters::Skill, u32)>,
    pub sure: bool,
}

/// An auto recast (retail's "repeat" power): once it has landed, its caster
/// casts again while its victims are not whole and stamina and points last.
#[derive(Component, Clone, Debug)]
pub struct Recast {
    pub caster: Entity,
    pub choice: MagicChoice,
    /// It goes on while a victim is short of stamina rather than of health.
    pub watches_stamina: bool,
}

/// An accepted cast: the spell, and what the caster chose. [`cast`] carries it
/// out or refuses it.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Cast {
    #[event_target]
    pub caster: Entity,
    pub choice: MagicChoice,
    /// An auto cast that fizzled, going again.
    pub again: bool,
}

/// A caster pays for a cast of a castable at a power: the stamina it tires
/// them by ([`tire`]), and a learned spell's points ([`spend_points`]).
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Pays {
    #[event_target]
    pub caster: Entity,
    pub castable: Entity,
    pub power: u32,
    pub stamina: u32,
}

/// A cast tires its caster.
fn tire(pays: On<Pays>, mut casters: Query<&mut crate::game::characters::Vitals>) -> Result {
    casters.get_mut(pays.caster)?.tire(pays.stamina);
    Ok(())
}

/// A learned spell costs its realm's points, its cost at each power.
fn spend_points(
    pays: On<Pays>,
    learned: Query<&super::castable::CastableSpell, With<super::castable::Learned>>,
    mut casters: Query<&mut crate::game::magic::SpellPoints>,
) {
    let Ok(super::castable::CastableSpell(spell)) = learned.get(pays.castable) else { return };
    let (Some(realm), Ok(mut pool)) = (spell.realm, casters.get_mut(pays.caster)) else { return };
    pool.spend(realm, spell.cost * pays.power);
}

/// A utility cast after payment, passed to its gameplay rule.
pub(crate) struct Worked {
    pub caster: Entity,
    pub report: Report,
    pub strength: Strength,
    pub marked: Marked,
}

fn begin(
    cast: On<Cast>,
    spells: Query<&super::castable::CastableSpell>,
    means: means::Means,
    mut commands: Commands,
) {
    let Cast { caster, choice, .. } = *cast;
    let Ok(super::castable::CastableSpell(spell)) = spells.get(choice.castable) else { return };
    let Some(working) = spell.facts.working else { return };
    if let Some(refusal) = means.refusal(caster, choice, spell) {
        commands.trigger(Refused { caster, refusal });
        return;
    }
    let spell = spell.clone();
    commands.queue(move |world: &mut World| utility(world, caster, choice, spell, working));
}

fn utility(
    world: &mut World,
    caster: Entity,
    choice: MagicChoice,
    spell: SpellDefinition,
    working: Working,
) -> Result {
    use super::{dialogue, pointcasts, portals, utilities};
    use crate::game::world::interaction;
    let marked = match working {
        Working::Identify => world.run_system_cached_with(utilities::mark, choice)?,
        Working::SetPortal => Ok(Marked::Nothing),
        Working::ReturnToPortal => {
            world.get::<portals::Portal>(caster).map(|_| Marked::Nothing).ok_or(Refusal::NoTarget)
        }
        Working::Charm | Working::Mindread => {
            world.run_system_cached_with(dialogue::mark, choice.aim)?
        }
        Working::Lure | Working::Summon => world.run_system_cached_with(
            pointcasts::mark,
            (caster, choice.aim, spell.reach.metres(), working == Working::Summon),
        )?,
        Working::Knock | Working::DivineTrap => {
            world.run_system_cached_with(interaction::mark, choice.aim)?
        }
    };
    let marked = match marked {
        Ok(marked) => marked,
        Err(refusal) => {
            world.trigger(Refused { caster, refusal });
            return Ok(());
        }
    };
    let Some((worked, item)) =
        world.run_system_cached_with(work, (caster, choice, spell, marked))?
    else {
        return Ok(());
    };
    match working {
        Working::Identify => world.run_system_cached_with(utilities::identify, worked)?,
        Working::SetPortal => world.run_system_cached_with(portals::set, worked)?,
        Working::ReturnToPortal => world.run_system_cached_with(portals::go_back, worked)?,
        Working::Charm | Working::Mindread => {
            world.run_system_cached_with(dialogue::cast, (worked, working == Working::Mindread))?
        }
        Working::Lure => world.run_system_cached_with(pointcasts::lure, worked)?,
        Working::Summon => world.run_system_cached_with(pointcasts::summon, worked)?,
        Working::Knock | Working::DivineTrap => world.run_system_cached_with(
            interaction::cast_at,
            (worked, working == Working::DivineTrap),
        )?,
    };
    if let Some(item) = item {
        world.trigger(crate::game::items::Spend { item, amount: 1 });
    }
    Ok(())
}

/// A utility spell that has what it is cast at goes off (sections 3, 4 and
/// 7): its power, the roll, whatever came of it paid for and practised;
/// then its working does what it is for, whatever the roll.
fn work(
    In((caster, choice, spell, marked)): In<(Entity, MagicChoice, SpellDefinition, Marked)>,
    means: means::Means,
    held: crate::game::items::Items,
    content: Res<crate::game::data::Catalogs>,
    underwater: Option<
        Single<&crate::game::world::triggers::LevelState, With<crate::game::world::level::InPlay>>,
    >,
    mut rng: ResMut<crate::game::rng::GameRng>,
    mut commands: Commands,
) -> Option<(Worked, Option<Entity>)> {
    let powered = match means.power(caster, choice, &spell, &mut rng) {
        Ok(powered) => powered,
        Err(means::PlayedBadly { stamina, trains }) => {
            commands.trigger(Pays { caster, castable: choice.castable, power: 0, stamina });
            if let Some(skill) = trains {
                commands.trigger(crate::game::characters::Practise {
                    member: caster,
                    skill,
                    usage: 1,
                });
            }
            commands.trigger(Refused { caster, refusal: Refusal::PlayedBadly });
            return None;
        }
    };
    let power = powered.power;
    // Fire under water is quenched.
    let quenched = spell.realm == Some(crate::content::characters::Realm::Fire)
        && underwater.is_some_and(|state| state.camera_sway);
    let came = super::roll::outcome(
        &mut rng,
        powered.failure,
        powered.quiet,
        quenched,
        spell.can_backfire(),
    );
    let stamina = means.toll(caster, choice, &spell, power, &mut rng);
    commands.trigger(Pays { caster, castable: choice.castable, power, stamina });
    for (skill, usage) in means.practice(caster, choice, &spell, power) {
        commands.trigger(crate::game::characters::Practise { member: caster, skill, usage });
    }
    let item = means.item(choice.castable).map(|_| choice.castable);
    let name = item.and_then(|item| held.id(item)).map(|id| content.items[id].name.clone());
    let report =
        Report { caster, spell: spell.id, power, item: name, outcome: came, effects: vec![] };
    Some((Worked { caster, report, strength: powered.strength, marked }, item))
}

pub fn plugin(app: &mut App) {
    app.add_observer(begin)
        .add_observer(deed::cast)
        .add_observer(super::landed::practise)
        .add_observer(super::landed::follow_spell)
        .add_observer(super::landed::recast)
        .add_observer(tire)
        .add_observer(spend_points)
        .add_observer(refuse);
}
