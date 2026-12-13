//! What a cast is cast with (`docs/rules/casting.md` sections 2 to 4 and 7):
//! a learned spell, an item, or a monster's slot, each a castable. What
//! differs between them is answered here, by [`Means`]: whether it may be
//! cast, its power and how likely it fails, what it tires its caster by and
//! what it trains.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use super::{MagicChoice, Outcome, Report, Source, pay};
use crate::content::characters::{Realm, Skill};
use crate::content::items::UseType;
use crate::content::spells::{PowerChoice, SpellDefinition, Working};
use crate::game::actors::{CanFight, KeepsAlchemy, Laid, Skills, UsableSkills};
use crate::game::characters::{
    Birth, Calling, Condition, Conditions, Profession, Training, Vitals,
};
use crate::game::combat::{Battle, Round};
use crate::game::difficulty::Difficulty;
use crate::game::items::{Burden, Items};
use crate::game::magic::castable::{Learned, LearnedCaster, affordable, silenced};
use crate::game::magic::may::{self, Refusal, UseContext};
use crate::game::magic::occasion::Occasion;
use crate::game::magic::reach::Aim;
use crate::game::magic::roll::{self, Pace};
use crate::game::magic::{SpellPoints, Strength, cost, power};
use crate::game::party::roster::PartyMember;
use crate::game::rng::GameRng;

/// Whether an auto cast's caster can go again: stamina past the spell's
/// level and points for it at power 1.
pub fn goes_again((stamina, pool): (u32, &SpellPoints), spell: &SpellDefinition) -> bool {
    spell.realm.is_some_and(|realm| {
        power::goes_again(stamina, spell.level, pool.available(realm), spell.cost)
    })
}

/// What a cast goes off at: its power, its strength, how likely it fails,
/// whether a failure passes without notice, how likely a blind aim holds.
#[derive(Clone, Copy, Debug)]
pub struct Powered {
    pub power: u32,
    pub strength: Strength,
    failure: u32,
    quiet: bool,
}

impl Powered {
    pub fn roll(self, rng: &mut GameRng, spell: &SpellDefinition, underwater: bool) -> Outcome {
        roll::outcome(
            rng,
            self.failure,
            self.quiet,
            underwater && spell.realm == Some(Realm::Fire),
            spell.can_backfire(),
        )
    }
}

/// An instrument or gadget played too badly to sound: it tires and trains
/// its player all the same.
#[derive(Clone, Copy, Debug)]
pub struct PlayedBadly {
    pub stamina: u32,
    pub trains: Option<Skill>,
}

/// What an actor casts with, and how.
#[derive(SystemParam)]
pub struct Means<'w, 's> {
    known: Query<'w, 's, &'static Learned>,
    slots: Query<'w, 's, &'static crate::game::combat::monster::slot::Slots>,
    learned_casters: Query<'w, 's, LearnedCaster>,
    monster_casters: Query<
        'w,
        's,
        (&'static crate::game::actors::Level, &'static crate::game::world::population::SpellBudget),
    >,
    #[allow(clippy::type_complexity)]
    casters: Query<
        'w,
        's,
        (Has<CanFight>, Has<PartyMember>, &'static Conditions, Has<KeepsAlchemy>, &'static Skills),
    >,
    #[allow(clippy::type_complexity)]
    users: Query<
        'w,
        's,
        (
            (&'static Calling, &'static Birth),
            &'static crate::game::actors::Attributes,
            &'static Skills,
        ),
    >,
    trained: Query<'w, 's, (&'static Calling, &'static Training, &'static UsableSkills)>,
    burdens: Query<'w, 's, &'static Burden>,
    laid: Laid<'w, 's>,
    pools: Query<'w, 's, &'static SpellPoints>,
    victims: Query<'w, 's, (&'static Vitals, &'static Conditions, Has<PartyMember>)>,
    held: Items<'w, 's>,
    occasion: Occasion<'w, 's>,
    round: Option<Single<'w, 's, &'static Round, With<Battle>>>,
    difficulty: Res<'w, Difficulty>,
}

impl Means<'_, '_> {
    pub(super) fn pay_and_report(
        &self,
        (caster, choice, spell): (Entity, MagicChoice, &SpellDefinition),
        (power, outcome): (u32, Outcome),
        rng: &mut GameRng,
        commands: &mut Commands,
    ) -> Report {
        let stamina = self.toll(caster, choice, spell, power, rng);
        let points = match choice.castable {
            Source::Learned(_) => spell.realm.map(|realm| (realm, spell.cost * power)),
            _ => None,
        };
        commands.run_system_cached_with(pay, (caster, stamina, points));
        Report {
            caster,
            spell: spell.id,
            power,
            item: self.name(choice.castable),
            outcome,
            effect: None,
        }
    }

    pub(super) fn context(&self) -> UseContext {
        self.occasion.context()
    }

    /// How the round paces a roll now: a moment late in it fails more often.
    fn pace(&self) -> Pace {
        let moment = self.round.as_deref().map_or(0, |round| round.moment());
        Pace { difficulty: *self.difficulty, moment }
    }

    /// What a caster has to go again with: stamina and points.
    pub fn pools_of(&self, caster: Entity) -> Option<(&Vitals, &SpellPoints)> {
        let (vitals, ..) = self.victims.get(caster).ok()?;
        Some((vitals, self.pools.get(caster).ok()?))
    }

    /// The item it is, if it is one.
    pub fn item(&self, source: Source) -> Option<&crate::content::items::ItemDefinition> {
        self.held.casts(source.item()?)
    }

    /// What may stop it now (section 2, in its order).
    ///
    /// A learned spell: by a member able to fight, not silenced
    /// if silenced, asked at some power, with points for power 1, a spell
    /// the game resolves, at a moment it suits ("repeat until whole" not in a
    /// fight). A monster's slot: one able to fight, not silenced, a spell the
    /// game resolves; the moment does not judge it. An item: by a member able to fight; out of the pool only
    /// outside a fight; an instrument not silenced but for Alchemy kept; the
    /// item still there, carried by the caster or pooled; casting a spell at
    /// some power, or played; one its user may set off; with a charge left;
    /// a spell the game resolves; at a moment it suits.
    pub fn refusal(
        &self,
        caster: Entity,
        choice: MagicChoice,
        spell: &SpellDefinition,
    ) -> Option<Refusal> {
        let (learned, slot) = match choice.castable {
            Source::Learned(spell)
                if self.known.get(caster).is_ok_and(|known| known.0.contains(&spell)) =>
            {
                (true, false)
            }
            Source::Monster(spell)
                if self
                    .slots
                    .get(caster)
                    .is_ok_and(|slots| slots.0.iter().any(|&(id, _)| id == spell)) =>
            {
                (false, true)
            }
            Source::Item(_) => (false, false),
            _ => return Some(Refusal::NoItem),
        };
        let Ok((can_fight, member, conditions, natural, skills)) = self.casters.get(caster) else {
            return Some(Refusal::CannotAct);
        };
        let keeps = natural || (member && skills[Skill::Alchemy] > 0);
        let silenced = silenced(spell, conditions, keeps);
        if slot {
            return if !can_fight {
                Some(Refusal::CannotAct)
            } else if silenced {
                Some(Refusal::Silenced)
            } else if !resolvable(spell) {
                Some(Refusal::Unsupported)
            } else {
                None
            };
        }
        let context = self.context();
        let suits = |repeats| {
            may::suits(
                spell,
                context,
                self.occasion.occupied(),
                self.occasion.camped(),
                self.occasion.spoken_to(),
                self.occasion.unsteady(),
                repeats,
            )
        };
        if learned {
            let repeats = choice.power == power::AUTO && spell.power == PowerChoice::ChosenOrRepeat;
            return if !can_fight || !member {
                Some(Refusal::CannotAct)
            } else if silenced {
                Some(Refusal::Silenced)
            } else if choice.power == 0 {
                Some(Refusal::CannotUse)
            } else if self
                .pools
                .get(caster)
                .ok()
                .is_none_or(|points| affordable(spell, points) == 0)
            {
                Some(Refusal::NoSpellPoints)
            } else if !resolvable(spell) {
                Some(Refusal::Unsupported)
            } else if !suits(repeats) {
                Some(Refusal::WrongTime)
            } else {
                None
            };
        }
        if !can_fight || !member {
            return Some(Refusal::CannotAct);
        }
        let item = choice.castable.item().expect("an item source");
        let held = &self.held;
        let pooled = held.pooled(item);
        let there = (pooled || held.bearer(item) == Some(caster)) && held.id(item).is_some();
        let casts = held.casts(item).filter(|_| there);
        let instrument = casts.is_some_and(|casts| casts.use_type == UseType::Instrument);
        let worn = held.slot(item).is_some_and(|slot| slot.is_active());
        let user = |definition: &crate::content::items::ItemDefinition| {
            self.users.get(caster).is_ok_and(|(user, attributes, skills)| {
                may::activates(definition, worn, user, attributes, skills)
            })
        };
        if pooled && context == UseContext::Combat {
            Some(Refusal::CannotUse)
        } else if conditions.has(Condition::Silenced)
            && (instrument || !there)
            && may::silence_stops(spell, keeps)
        {
            Some(Refusal::Silenced)
        } else if !there {
            Some(Refusal::NoItem)
        } else if let Some(casts) = casts
            && (casts.spell.expect("item casts a spell").power != 0
                || matches!(casts.use_type, UseType::Instrument | UseType::Gadget))
            && user(casts)
        {
            if held.charges(item) == Some(0) {
                Some(Refusal::NoCharges)
            } else if !resolvable(spell) {
                Some(Refusal::Unsupported)
            } else if !suits(false) {
                Some(Refusal::WrongTime)
            } else {
                None
            }
        } else {
            Some(Refusal::CannotUse)
        }
    }

    /// Its power and how it goes off (section 3).
    ///
    /// A learned spell: the power asked for as far as the points reach now
    /// (an auto cast going again has just paid), or, left to the caster,
    /// worked out for the one aimed at; as strong as its figure, boosted by
    /// Power Cast; failing as its castable says, raised late in the round and
    /// by what the spell adds cast on oneself. An item: its own power, but an
    /// instrument or gadget is played, as high as its chance to fail (without
    /// the round's pace, and as if identified) allows; as strong as its
    /// user's level, or their Bard or Gadgeteer levels; failing by the skill
    /// it is used with. A monster's slot: the power it chose, as strong as
    /// its level, failing by its budget alone.
    pub fn power(
        &self,
        caster: Entity,
        choice: MagicChoice,
        spell: &SpellDefinition,
        rng: &mut GameRng,
    ) -> Result<Powered, PlayedBadly> {
        let pace = self.pace();
        let unavailable = |_| PlayedBadly { stamina: 0, trains: None };
        let learned = matches!(choice.castable, Source::Learned(_));
        let slot = matches!(choice.castable, Source::Monster(_));
        if learned || slot {
            let trained = if learned {
                Some(self.learned_casters.get(caster).map_err(unavailable)?)
            } else {
                None
            };
            let (figure, boost, budget) = if let Some(trained) = &trained {
                (trained.level(spell), trained.boost(), 0)
            } else {
                let (level, budget) = self.monster_casters.get(caster).map_err(unavailable)?;
                (level.0 as i32, 0, budget.0)
            };
            let fails = |power| {
                trained.as_ref().map_or_else(
                    || roll::spell_failure(budget, spell, power),
                    |trained| trained.failure(spell, power),
                )
            };
            let points = self.pools.get(caster).ok().filter(|_| learned);
            let affordable = points
                .map_or(crate::content::spells::MAX_POWER, |points| affordable(spell, points));
            // Only a member's roll is paced by the round (retail
            // `ScaleByCombatPace` takes a party slot).
            let paced = |chance| match self.casters.get(caster) {
                Ok((_, true, ..)) => roll::paced(chance, pace),
                _ => chance,
            };
            let power = match choice.power {
                power::AUTO => {
                    let identify = match (spell.facts.working, choice.aim) {
                        (Some(Working::Identify), Aim::Item(target)) => {
                            self.held.obscurity(target).map(|difficulty| (difficulty, boost))
                        }
                        _ => None,
                    };
                    let victim = choice.aim.body().and_then(|aimed| self.victims.get(aimed).ok());
                    let row = crate::game::hits::definitions::row(spell);
                    let failure = std::array::from_fn(|power| paced(fails(power as u32 + 1)));
                    power::auto(
                        spell,
                        (row.and_then(|row| row.restores), row.map_or(&[], |row| &row.outlasts)),
                        victim,
                        affordable,
                        failure,
                        identify,
                    )
                }
                asked => power::chosen(asked, affordable, spell.power),
            };
            let harder = match learned && choice.aim.body() == Some(caster) {
                true => spell.facts.harder_on_oneself,
                false => 0,
            };
            return Ok(Powered {
                power,
                strength: power::strength(figure, power, boost, spell),
                failure: paced(fails(power.clamp(1, 7))) + harder,
                quiet: false,
            });
        }
        let item = choice.castable.item().expect("an item source");
        let casts = self.held.casts(item).ok_or(PlayedBadly { stamina: 0, trains: None })?;
        let Ok(((calling, _), _, skills)) = self.users.get(caster) else {
            return Err(PlayedBadly { stamina: 0, trains: None });
        };
        let identified = self.held.known(item).is_some_and(|known| known.identified);
        let power = match casts.use_type {
            UseType::Instrument | UseType::Gadget => {
                let unpaced = Pace { difficulty: Difficulty::Normal, moment: 0 };
                let chances = std::array::from_fn(|power| {
                    roll::item(
                        calling,
                        skills,
                        (casts.use_type, true),
                        spell,
                        power as u32 + 1,
                        unpaced,
                    )
                    .0
                });
                power::played(rng, chances)
            }
            _ => casts.spell.expect("item casts a spell").power,
        };
        if power == 0 {
            let stamina = self.toll(caster, choice, spell, 0, rng);
            return Err(PlayedBadly { stamina, trains: casts.use_type.skill() });
        }
        let figure = match casts.use_type {
            UseType::Instrument => calling.levels[Profession::Bard],
            UseType::Gadget => calling.levels[Profession::Gadgeteer],
            _ => calling.level(),
        };
        let (failure, quiet) =
            roll::item(calling, skills, (casts.use_type, identified), spell, power, pace);
        Ok(Powered {
            power,
            strength: power::strength(i32::from(figure), power, 0, spell),
            failure,
            quiet,
        })
    }

    pub(super) fn bad_performance(
        &self,
        caster: Entity,
        choice: MagicChoice,
        bad: PlayedBadly,
        commands: &mut Commands,
    ) {
        commands.run_system_cached_with(super::pay, (caster, choice.castable, 0, bad.stamina));
        if let Some(skill) = bad.trains {
            commands.trigger(crate::game::characters::Practise { member: caster, skill, usage: 1 });
        }
        commands.trigger(super::Refused { caster, refusal: Refusal::PlayedBadly });
    }

    pub(super) fn name(&self, castable: Source) -> Option<String> {
        Some(self.item(castable)?.name.clone())
    }

    /// What a cast tires its caster by (section 7): a member's toll scaled by
    /// what they carry, a quarter less slowed, otherwise a quarter more
    /// hasted; a monster's unscaled.
    pub fn toll(
        &self,
        caster: Entity,
        choice: MagicChoice,
        spell: &SpellDefinition,
        power: u32,
        rng: &mut GameRng,
    ) -> u32 {
        let used = self.item(choice.castable).map(|casts| casts.use_type);
        let diseased =
            self.casters.get(caster).is_ok_and(|(_, _, c, ..)| c.has(Condition::Diseased));
        let toll = cost::stamina(rng, used, spell, power, diseased);
        match (self.burdens.get(caster), self.casters.get(caster)) {
            (Ok(burden), Ok((_, _, conditions, ..))) => {
                let slowed = conditions.has(Condition::Slowed);
                burden.load.scale_fatigue(toll, slowed, self.laid.for_actor(caster).stride > 0.0)
            }
            _ => toll,
        }
    }

    /// What a member's cast trains (section 7): a learned spell its book,
    /// realm and Power Cast; an item the skill it is used with. A monster
    /// trains nothing.
    pub fn practice(
        &self,
        caster: Entity,
        choice: MagicChoice,
        spell: &SpellDefinition,
        power: u32,
    ) -> Vec<(Skill, u32)> {
        let used = self.item(choice.castable).map(|casts| casts.use_type);
        self.trained.get(caster).map_or_else(
            |_| Vec::new(),
            |(calling, training, usable)| {
                let trained = (calling, training, usable.0.contains(Skill::PowerCast));
                cost::practice(trained, used, spell, power)
            },
        )
    }
}

/// Whether the game resolves a spell it is asked about: it has a row, or is a
/// utility spell (what menus offer).
pub fn resolvable(spell: &SpellDefinition) -> bool {
    crate::game::hits::definitions::row(spell).is_some() || spell.facts.working.is_some()
}

/// Whether the caster can activate this item, with a charge left and an
/// effect the game resolves. The cast itself checks what the party is doing.
pub fn usable_item(
    (user, attributes, skills): ((&Calling, &Birth), &crate::game::actors::Attributes, &Skills),
    item: Entity,
    held: &Items,
    spell: &SpellDefinition,
) -> bool {
    let worn = held.slot(item).is_some_and(|slot| slot.is_active());
    held.casts(item)
        .is_some_and(|definition| may::activates(definition, worn, user, attributes, skills))
        && held.charges(item) != Some(0)
        && resolvable(spell)
}
