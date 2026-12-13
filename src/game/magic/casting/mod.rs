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

pub use self::means::{goes_again, resolvable, usable_item};
pub use super::aim::reaches;
pub use super::castable::Source;
use super::may::Refusal;
use super::reach::Aim;
use super::{Outcome, Strength};
use crate::content::spells::{SpellId, Working};
use crate::game::hits::Effect;

/// An accepted magic action: what it is cast with (a castable: a learned
/// spell, an item, a monster's slot), the power asked for, and the aim,
/// nothing resolved yet. A learned spell's power is asked for, or
/// [`power::AUTO`], and clamped to what the caster can afford when it runs;
/// an item casts at its own; a monster's slot at the power it chose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MagicChoice {
    pub castable: Source,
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
    pub effect: Option<Effect>,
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

fn pay(
    In((caster, stamina, points)): In<(
        Entity,
        u32,
        Option<(crate::content::characters::Realm, u32)>,
    )>,
    mut casters: Query<(&mut crate::game::characters::Vitals, Option<&mut super::SpellPoints>)>,
) -> Result {
    let (mut vitals, pool) = casters.get_mut(caster)?;
    vitals.tire(stamina);
    if let (Some((realm, cost)), Some(mut pool)) = (points, pool) {
        pool.spend(realm, cost);
    }
    Ok(())
}

pub(super) fn utility(
    world: &mut World,
    caster: Entity,
    choice: MagicChoice,
    spell: SpellId,
    reach: f32,
    working: Working,
) -> Result {
    use super::{dialogue, pointcasts, portals, utilities};
    use crate::game::world::interaction;

    // Validate the actual target before rolling or paying. Each working
    // passes its own target straight to the rule that uses it.
    macro_rules! paid {
        ($target:expr, |$at:pat_param, $report:ident, $strength:pat_param| $apply:expr) => {{
            let $at = match $target {
                Ok(target) => target,
                Err(refusal) => {
                    world.trigger(Refused { caster, refusal });
                    return Ok(());
                }
            };
            let Some(($report, $strength)) =
                world.run_system_cached_with(work, (caster, choice, spell))?
            else {
                return Ok(());
            };
            let () = $apply?;
        }};
    }
    match working {
        Working::Identify => paid!(
            world.run_system_cached_with(utilities::mark, choice)?,
            |item, report, strength| world
                .run_system_cached_with(utilities::identify, (item, report, strength))
        ),
        Working::SetPortal => {
            paid!(Ok(()), |(), report, _| world.run_system_cached_with(portals::set, report))
        }
        Working::ReturnToPortal => paid!(
            world.get::<portals::Portal>(caster).cloned().ok_or(Refusal::NoTarget),
            |portal, report, _| world.run_system_cached_with(portals::go_back, (portal, report))
        ),
        Working::Charm | Working::Mindread => paid!(
            world.run_system_cached_with(dialogue::mark, choice.aim)?,
            |body, report, strength| world.run_system_cached_with(
                dialogue::cast,
                (body, report, strength, working == Working::Mindread)
            )
        ),
        Working::Lure | Working::Summon => paid!(
            world.run_system_cached_with(
                pointcasts::mark,
                (caster, choice.aim, reach, working == Working::Summon)
            )?,
            |at, report, strength| {
                let input = (at, report, strength);
                if working == Working::Summon {
                    world.run_system_cached_with(pointcasts::summon, input)
                } else {
                    world.run_system_cached_with(pointcasts::lure, input)
                }
            }
        ),
        Working::Knock | Working::DivineTrap => paid!(
            world.run_system_cached_with(interaction::mark, choice.aim)?,
            |attempt, report, strength| world.run_system_cached_with(
                interaction::cast_at,
                (attempt, report, strength, working == Working::DivineTrap)
            )
        ),
    };
    if let Some(item) = choice.castable.item() {
        world.trigger(crate::game::items::Spend { item, amount: 1 });
    }
    Ok(())
}

/// A utility spell that has what it is cast at goes off (sections 3, 4 and
/// 7): its power, the roll, whatever came of it paid for and practised;
/// then its working does what it is for, whatever the roll.
fn work(
    In((caster, choice, spell)): In<(Entity, MagicChoice, SpellId)>,
    means: means::Means,
    content: Res<crate::game::data::Catalogs>,
    underwater: Option<
        Single<&crate::game::world::triggers::LevelState, With<crate::game::world::level::InPlay>>,
    >,
    mut rng: ResMut<crate::game::rng::GameRng>,
    mut commands: Commands,
) -> Option<(Report, Strength)> {
    let spell = content.spells.get(spell)?;
    let item = means.item(choice.castable);
    let powered = match means.power(caster, choice, (spell, item), &mut rng) {
        Ok(powered) => powered,
        Err(bad) => {
            means.bad_performance(caster, bad, &mut commands);
            return None;
        }
    };
    let power = powered.power;
    let came = powered.roll(&mut rng, spell, underwater.is_some_and(|state| state.camera_sway));
    let report = means.pay_and_report(
        (caster, choice.castable, item, spell),
        (power, came),
        &mut rng,
        &mut commands,
    );
    for (skill, usage) in means.practice(caster, item, spell, power) {
        commands.trigger(crate::game::characters::Practise { member: caster, skill, usage });
    }
    Some((report, powered.strength))
}

pub fn plugin(app: &mut App) {
    app.add_observer(deed::cast)
        .add_observer(super::landed::tell)
        .add_observer(super::landed::drain_back)
        .add_observer(super::landed::practise)
        .add_observer(super::landed::follow_spell)
        .add_observer(super::landed::recast)
        .add_observer(refuse);
}
