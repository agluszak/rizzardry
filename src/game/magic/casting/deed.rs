//! A spell that ends in a deed is cast in one moment, in the order of
//! `docs/rules/casting.md` sections 2 to 7: whether it may be cast, whom it
//! is aimed at, its power and the area that spreads it over, the provocation,
//! the roll, a blind caster's aim gone astray or a backfire turned on the
//! caster's side, the payment, and its release as a deed of magic that lands
//! ([`crate::game::hits`]). How its kind of target is aimed is a row of
//! `assets/tables/targeting.ron`; what it is cast with answers through
//! [`Means`]; whom an area takes in, through [`Reaching`].

use bevy::prelude::*;

use super::means::Means;
use super::{Cast, FollowUp, MagicNews, Refused};
use crate::content::characters::Realm;
use crate::content::items::UseType;
use crate::content::spells::{Anchor, ComesFrom, SpellId, Strays, Targeting};
use crate::game::characters::{Condition, Conditions, Vitals};
use crate::game::data::Catalogs;
use crate::game::hits::Deed;
use crate::game::hits::definitions::Rows;
use crate::game::hits::effects::Strike;
use crate::game::items::Spend;
use crate::game::magic::CastingLevel;
use crate::game::magic::aim::{About, Against, Area, Extent, Reaching};
use crate::game::magic::castable::SpellSources;
use crate::game::magic::landed::{Bursts, Leech, LetGo, TurnsBack};
use crate::game::magic::may::{Refusal, UseContext};
use crate::game::magic::reach::{Aim, blast_radius, flight};
use crate::game::magic::{Outcome, power};
use crate::game::party::roster::PartyMember;
use crate::game::rng::GameRng;
use crate::game::world::hostility::{Provocation, Sides, StandingBody};
use crate::game::world::level::InPlay;
use crate::game::world::triggers::LevelState;

/// A spell is cast, and what comes of it happens: it is refused and nothing
/// is spent; or it is aimed, its power settled, the one it is against
/// provoked, rolled, paid for, and, unless it fizzled, let go as a deed.
pub fn cast(
    cast: On<Cast>,
    spells: SpellSources,
    means: Means,
    reaching: Reaching,
    sides: Sides,
    (standings, levels): (Query<StandingBody>, Query<CastingLevel>),
    casters: Query<(
        &Conditions,
        Has<PartyMember>,
        Option<&crate::game::characters::Calling>,
        &crate::game::actors::Traits,
    )>,
    underwater: Option<Single<&LevelState, With<InPlay>>>,
    content: Res<Catalogs>,
    mut rng: ResMut<GameRng>,
    mut news: MessageWriter<MagicNews>,
    mut commands: Commands,
) {
    let Cast { caster, choice, again } = *cast;
    let Some((spell, item_def)) = spells.resolve(choice.castable) else {
        commands.trigger(Refused { caster, refusal: Refusal::NoItem });
        return;
    };
    // An auto cast that fizzled goes again only while stamina and points last.
    let lasts = |(vitals, pool): (&Vitals, &crate::game::magic::SpellPoints)| {
        super::goes_again((vitals.stamina.current, pool), spell)
    };
    if again && !means.pools_of(caster).is_some_and(lasts) {
        return;
    }
    let refuse = |commands: &mut Commands, refusal| commands.trigger(Refused { caster, refusal });

    // Section 2: whether it may be cast.
    let row = crate::game::hits::definitions::row(spell);
    let context = means.context();
    let maximum = match means.allowed(caster, choice, (spell, row.is_some()), context, item_def) {
        Ok(maximum) => maximum,
        Err(refusal) => return refuse(&mut commands, refusal),
    };
    if let Some(working) = spell.facts.working {
        let id = spell.id;
        let reach = spell.reach.metres();
        commands.queue(move |world: &mut World| {
            super::utility(world, caster, choice, (id, working, reach), maximum)
        });
        return;
    }
    // In a fight a potion or food is taken by its user: it is at them.
    let item_def = item_def.map(|(definition, ..)| definition);
    let by_user = item_def.is_some_and(|casts| {
        matches!(casts.use_type, UseType::Potion | UseType::Food) && context == UseContext::Combat
    });
    let kind = if by_user { Targeting::Caster } else { spell.targeting };
    let aiming = kind.aiming();
    let side = standings.get(caster).map(|standing| standing.stance(&sides)).ok();
    let reach = spell.reach.metres();
    let here = reaching.place(caster);
    let at_caster = About { body: Some(caster), spot: here.feet };
    let against = Against::of(aiming.against, side);
    let mut reached = None;
    // Section 5: what it is aimed about; none is no target.
    let about = match aiming.anchor {
        Anchor::Caster => Some(at_caster),
        Anchor::Friend => reaching.friend(caster, &here, choice.aim, reach),
        Anchor::Foe => reaching.foe(caster, &here, choice.aim, reach),
        Anchor::AnyFoe => {
            let targets = reaching.takes(Area::Reached { reach }, Some(caster), Against::FoesOf);
            if targets.is_empty() {
                None
            } else {
                if aiming.shape == crate::content::spells::Shape::Reached
                    && against == Against::FoesOf
                {
                    reached = Some(targets);
                }
                Some(at_caster)
            }
        }
        Anchor::Unaimed => return refuse(&mut commands, Refusal::Unsupported),
    };
    let Some(mut about) = about else { return refuse(&mut commands, Refusal::NoTarget) };

    // Section 3: its power.
    let powered = match means.power(caster, choice, (spell, item_def), (maximum, row), &mut rng) {
        Ok(powered) => powered,
        Err(bad) => return means.bad_performance(caster, bad, &mut commands),
    };
    let power = powered.strength.power;
    let extent = Extent { reach, radius: blast_radius(spell, power) };

    // Section 5: whom its shape takes in about it, its power known.
    let mut victims =
        reached.unwrap_or_else(|| reaching.shaped(aiming.shape, about, caster, extent, against));

    // Section 7: a member's spell against enemies provokes whom it reaches,
    // whatever the roll (retail `MakeTargetGroupHostile`); one going again
    // provokes nobody anew.
    let (blind, member, sees) =
        casters.get(caster).map_or((false, false, 0), |(c, member, calling, traits)| {
            (
                c.has(Condition::Blind),
                member,
                calling
                    .filter(|_| traits.has(crate::content::characters::Trait::EffectiveWhileBlind))
                    .map_or(0, |calling| calling.scale(50.0) as u32),
            )
        });
    if member && spell.aimed_at_enemies() && !again {
        for &monster in &victims {
            commands.trigger(Provocation { monster });
        }
    }

    // Section 4: the roll; Fire under water is quenched.
    let came = powered.roll(&mut rng, spell, underwater.is_some_and(|state| state.camera_sway));

    // Section 5: a blind caster's spell that came off may go astray (retail
    // `CheckSpellBackfire`), unless it is aimed at the caster, of the Mental
    // realm, Rocket Blast or an automatic recast: one time in five, but one
    // who sees blind escapes it first. It takes in its shape about another
    // body, or a spot scattered within its reach.
    let guarded = again
        || choice.aim.body() == Some(caster)
        || spell.realm == Some(Realm::Mental)
        || spell.id == SpellId::ROCKET_BLAST;
    let strays =
        came == Outcome::Cast && !guarded && blind && rng.below(100) >= sees && rng.below(100) < 20;
    let astray = match aiming.strays {
        _ if !strays => None,
        Strays::Nowhere => None,
        Strays::Body => reaching.another(caster, &mut rng).map(|body| reaching.about(body)),
        Strays::Spot => Some(About::spot(reaching.scatter(&mut rng, here.feet, reach))),
    };
    if let Some(astray) = astray {
        news.write(MagicNews::Astray { caster });
        about = astray;
        victims = reaching.shaped(aiming.shape, about, caster, extent, against);
    }

    // Section 6: a backfire falls on the caster's side, in its shape about
    // the caster (retail `PrepareSpellTarget`, `RedirectBackfiredSpellTarget`).
    let backfired = came == Outcome::Backfired;
    if backfired {
        let falls_on = Against::of(aiming.falls_on, side);
        victims = reaching.shaped(aiming.falls, at_caster, caster, extent, falls_on);
    }
    let spot = about.spot;

    // Section 7: it is paid for, whatever the roll.
    let learned = matches!(choice.castable, super::Source::Learned(_));
    news.write(MagicNews::Done(means.pay_and_report(
        (caster, choice.castable, item_def, spell),
        (power, came),
        &mut rng,
        &mut commands,
    )));
    let item = choice.castable.item();
    let spend = |commands: &mut Commands| {
        if let Some(item) = item {
            commands.trigger(Spend { item, amount: 1 });
        }
    };
    if came == Outcome::Fizzled {
        spend(&mut commands);
        // An auto cast that fizzled goes again at once.
        if learned && choice.power == power::AUTO {
            commands.trigger(Cast { caster, choice, again: true });
        }
        return;
    }

    // Section 5: it is let go. A backfire comes from whom its kind says, as
    // strong as they are; a cone or a blast lands where it went off.
    let owner = match (backfired, aiming.from, choice.aim) {
        (true, ComesFrom::Aimed, Aim::Body(body)) => body,
        (true, ComesFrom::Leader, Aim::Body(body)) => reaching.leader(body),
        _ => caster,
    };
    let at_spot = matches!(aiming.from, ComesFrom::Spot | ComesFrom::SpotToSpot);
    let from = if backfired && at_spot {
        spot
    } else if owner == caster {
        here.eye
    } else {
        reaching.place(owner).eye
    };
    let aim = if at_spot { Aim::Point(spot) } else { choice.aim };
    let to = (aiming.from == ComesFrom::SpotToSpot).then_some(spot);
    let strength = match backfired {
        true => {
            let figure = levels.get(owner).map_or(0, |owned| owned.for_spell(spell));
            power::strength(figure, power, powered.strength.boost, spell)
        }
        false => powered.strength,
    };
    let Some(row) = row else {
        spend(&mut commands);
        return;
    };
    // Turned on its caster's side it gives nothing back when it follows rows
    // of its own.
    let (rows, leeches) = match backfired {
        true if row.backfires_apart(spell) => (Rows::Backfire(spell.id), None),
        true => (Rows::Backfire(spell.id), row.leeches),
        false => (Rows::Spell(spell.id), row.leeches),
    };
    let flies = spell.missile.is_some() && !backfired;
    let arrivals = victims.into_iter().map(|victim| {
        (victim, flies.then(|| flight(here.eye, to.unwrap_or_else(|| reaching.place(victim).feet))))
    });
    let strike = Strike::new(rows, strength, Some(caster));
    let practice = means.practice(caster, item_def, spell, power);
    let figure = |spell: &_| levels.get(owner).map_or(0, |owned| owned.for_spell(spell));
    let bursts = Bursts::of(
        spell,
        strength,
        Some(owner),
        figure,
        || {
            let owner_side = if owner == caster {
                side
            } else {
                standings.get(owner).ok().map(|standing| standing.stance(&sides))
            };
            Against::opposing(owner_side, backfired)
        },
        &content,
    );
    let turns = (spell.aimed_at_enemies() && !backfired).then_some(TurnsBack { from, aim });
    let mut deed = commands.spawn((
        LetGo,
        FollowUp { skills: practice, repeat: choice.repeats(spell).then_some(choice) },
    ));
    if let Some(bursts) = bursts {
        deed.insert(bursts);
    }
    if let Some(turns) = turns {
        deed.insert(turns);
    }
    if let Some(gives) = leeches {
        deed.insert(Leech { caster: owner, gives });
    }
    // It lands as it is made: what follows it is beside it first. The item is
    // spent after it is let go, so that the last use is told by name.
    deed.insert(Deed::flying(strike, arrivals));
    spend(&mut commands);
}
