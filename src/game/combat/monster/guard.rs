//! What a monster that fights and makes neither a special attack nor a spell
//! does (`docs/rules/monsters.md` section 4): withdraw when it can strike
//! nobody, guard a fellow, hold back warily, or strike.

use bevy::prelude::*;

use super::aim::Views;
use super::conduct::Conduct;
use crate::content::characters::{Attribute, Trait};
use crate::game::actors::arm::Arms;
use crate::game::actors::{Attributes, Level, Traits};
use crate::game::characters::{Condition, Conditions, Vitals};
use crate::game::combat::action::{Attempt, Fights};
use crate::game::rng::GameRng;
use crate::game::world::hostility::Stance;
use crate::game::world::population::Monster;

/// One with no attack, or one blind (and not fighting blind) with nothing in
/// reach, withdraws. One with someone in reach of the party may guard, or
/// hold back, each with a chance of its Intelligence in percent: a bodyguard
/// able to guard takes one of its wards at random (the others it views on
/// its side, within reach of its first arm, of a higher level than it and
/// under 40 percent of their health); failing that, a wary kind holds back.
/// Otherwise it strikes.
#[derive(bevy::ecs::system::SystemParam)]
pub(in crate::game::combat) struct Guards<'w, 's> {
    monsters: Query<
        'w,
        's,
        (
            (&'static Monster, &'static Attributes, &'static Conditions, &'static Level),
            (&'static Arms, &'static Traits, &'static Vitals),
        ),
    >,
    fellows: Query<'w, 's, (&'static Vitals, &'static Level)>,
    places: crate::game::actors::Places<'w, 's>,
    content: Res<'w, crate::game::data::Catalogs>,
}

impl Guards<'_, '_> {
    pub(super) fn choose(
        &self,
        monster: Entity,
        gap: f32,
        viewed: &Views,
        rng: &mut GameRng,
    ) -> Result<Attempt> {
        let ((body, a, conditions, level), (reach, traits, vitals)) = self.monsters.get(monster)?;
        let blind = conditions.has(Condition::Blind) && !traits.has(Trait::EffectiveWhileBlind);
        let Some(longest) = reach.longest() else { return Ok(Attempt::Retreat(Conduct::Withdraw)) };
        let strikes = |waits| Attempt::Strike(Fights { waits, berserk: false });
        if !matches!(
            gap.partial_cmp(&longest.metres()),
            Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
        ) {
            return Ok(if blind { Attempt::Retreat(Conduct::Withdraw) } else { strikes(false) });
        }
        let temper = &self.content.species[body.species].temper;
        let intelligence = a[Attribute::Intelligence];
        let wards: Vec<Entity> = match reach.guard_reach() {
            Some(guards)
                if temper.bodyguard
                    && !vitals.is_dead()
                    && conditions.below(Condition::Blind)
                    && rng.below(100) < intelligence =>
            {
                let from = self.places.of(monster);
                viewed
                    .iter()
                    .filter(|view| view.body != monster && view.stance == Stance::Friendly)
                    .map(|view| view.body)
                    .filter(|&other| {
                        self.fellows.get(other).is_ok_and(|(vitals, theirs_level)| {
                            let health = vitals.health;
                            from.gap(&self.places.of(other)) <= guards.metres()
                                && theirs_level > level
                                && health.current * 100 / health.max.max(1) < 40
                        })
                    })
                    .collect()
            }
            _ => Vec::new(),
        };
        let action = if wards.is_empty() {
            strikes(temper.wary && rng.below(100) < intelligence)
        } else {
            let ward = wards[rng.below(wards.len() as u32) as usize];
            Attempt::Guard(ward)
        };
        Ok(action)
    }
}
