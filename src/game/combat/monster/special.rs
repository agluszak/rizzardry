//! A monster's special attack at its moment (`docs/rules/monsters.md`
//! sections 4 and 7): a breath, or a summoning of its group.

use bevy::prelude::*;

use super::aim::{Aiming, Views};
use super::slot::{Breath, Slots};
use crate::content::species::{Reach, SpecialAttack};
use crate::game::actors::arm::Arms;
use crate::game::characters::{Condition, Conditions, Vitals};
use crate::game::combat::action::{Attempt, Breathes};
use crate::game::combat::turn::SpecialCooldown;
use crate::game::hits::specials::special;
use crate::game::rng::GameRng;
use crate::game::world::hostility::{Allegiances, Stance};
use crate::game::world::population::Special;

/// Whether a special attack calls up its group rather than breathes.
pub fn summons(attack: &SpecialAttack) -> bool {
    attack.kind.is_some_and(|kind| special(kind).summons.is_some())
}

/// A special attack must be off cooldown, with a tenth of full stamina.
pub(crate) fn ready(
    attack: &Special,
    cooldown: Option<&SpecialCooldown>,
    vitals: &Vitals,
    conditions: &Conditions,
) -> bool {
    attack
        .0
        .kind
        .is_some_and(|kind| !conditions.has(Condition::Silenced) || !special(kind).silenced)
        && attack.0.chance != 0
        && cooldown.is_none_or(|cooldown| cooldown.0 == 0)
        && vitals.stamina.current >= vitals.stamina.max / 10
}

#[derive(bevy::ecs::system::SystemParam)]
#[allow(clippy::type_complexity)]
pub(super) struct Specials<'w, 's> {
    monsters: Query<
        'w,
        's,
        (
            &'static Special,
            Allegiances,
            Option<&'static Slots>,
            &'static Arms,
            &'static Vitals,
            (
                &'static crate::game::actors::Level,
                Option<&'static SpecialCooldown>,
                &'static Conditions,
            ),
        ),
    >,
    breaths: Query<'w, 's, (), With<Breath>>,
    places: crate::game::actors::Places<'w, 's>,
}

impl Specials<'_, '_> {
    pub(super) fn choose(
        &self,
        monster: Entity,
        gap: f32,
        views: &Views,
        aiming: &Aiming,
        rng: &mut GameRng,
    ) -> Option<Attempt> {
        let (attack, standing, slots, reach, vitals, (level, cooldown, conditions)) =
            self.monsters.get(monster).ok()?;
        if !ready(attack, cooldown, vitals, conditions) {
            return None;
        }
        let attack = &attack.0;
        let toward = if summons(attack) {
            (gap <= Reach::Long.metres() && standing.stance() != Stance::Friendly)
                .then_some(monster)?
        } else {
            let slot = slots?.iter().find(|&slot| self.breaths.contains(slot))?;
            let aims = aiming.aims(slot, monster, views);
            if aims.is_empty() {
                return None;
            }
            aims[rng.below(aims.len() as u32) as usize].body().unwrap_or(monster)
        };
        let chance = if reach.reaches(gap) { u32::from(attack.chance) } else { 100 };
        if rng.below(100) >= chance {
            return None;
        }
        let kind = attack.kind.expect("one that is ready has an attack");
        Some(Attempt::Breathe(Breathes {
            special: Some(kind),
            summons: special(kind).summons,
            strength: crate::game::hits::specials::strength(level.0 as u8, vitals.stamina),
            toward: self.places.of(toward).feet,
            cost: vitals.stamina.max / 10,
            cooldown: attack.cooldown,
        }))
    }
}
