//! A monster's special attack at its moment (`docs/rules/monsters.md`
//! sections 4 and 7): a breath, or a summoning of its group.

use bevy::prelude::*;

use super::aim::{Aiming, Views};
use crate::content::species::{Reach, SpecialAttack};
use crate::content::spells::SpellId;
use crate::game::actors::arm::Arms;
use crate::game::characters::{Condition, Conditions, Vitals};
use crate::game::combat::action::{Attempt, Breathes};
use crate::game::combat::turn::SpecialCooldown;
use crate::game::hits::specials::special;
use crate::game::rng::GameRng;
use crate::game::world::hostility::{Sides, Stance, StandingBody};
use crate::game::world::population::Monster;

/// Whether a special attack calls up its group rather than breathes.
pub fn summons(attack: &SpecialAttack) -> bool {
    attack.kind.is_some_and(|kind| special(kind).summons.is_some())
}

/// A special attack must be off cooldown, with a tenth of full stamina.
pub(crate) fn ready(
    attack: &SpecialAttack,
    cooldown: Option<&SpecialCooldown>,
    vitals: &Vitals,
    conditions: &Conditions,
) -> bool {
    attack.kind.is_some_and(|kind| !conditions.has(Condition::Silenced) || !special(kind).silenced)
        && attack.chance != 0
        && cooldown.is_none_or(|cooldown| cooldown.0 == 0)
        && vitals.stamina.current >= vitals.stamina.max / 10
}

#[derive(bevy::ecs::system::SystemParam)]
pub(in crate::game::combat) struct Specials<'w, 's> {
    sides: Sides<'w, 's>,
    monsters: Query<
        'w,
        's,
        (
            &'static Monster,
            StandingBody,
            &'static Arms,
            &'static Vitals,
            (
                &'static crate::game::actors::Level,
                Option<&'static SpecialCooldown>,
                &'static Conditions,
            ),
        ),
    >,
    content: Res<'w, crate::game::data::Catalogs>,
    places: crate::game::actors::Places<'w, 's>,
}

impl Specials<'_, '_> {
    pub(in crate::game::combat) fn breath_aims(
        &self,
        monster: Entity,
        views: &Views,
        aiming: &Aiming,
    ) -> Vec<crate::game::magic::reach::Aim> {
        let Some(spell) = self
            .content
            .spells
            .get(SpellId::SPECIAL_ATTACK_CONE)
            .filter(|spell| super::slot::aimed(spell))
        else {
            return Vec::new();
        };
        aiming.aims(spell, true, monster, views)
    }

    pub(in crate::game::combat) fn can_breathe(
        &self,
        monster: Entity,
        views: &Views,
        aiming: &Aiming,
    ) -> bool {
        self.monsters.get(monster).is_ok_and(
            |(monster_body, _, _, vitals, (_, cooldown, conditions))| {
                let attack = &self.content.species[monster_body.species].special;
                ready(attack, cooldown, vitals, conditions)
                    && !summons(attack)
                    && !self.breath_aims(monster, views, aiming).is_empty()
            },
        )
    }

    pub(super) fn choose(
        &self,
        monster: Entity,
        gap: f32,
        views: &Views,
        aiming: &Aiming,
        rng: &mut GameRng,
    ) -> Option<Attempt> {
        let (body, standing, reach, vitals, (level, cooldown, conditions)) =
            self.monsters.get(monster).ok()?;
        let attack = &self.content.species[body.species].special;
        if !ready(attack, cooldown, vitals, conditions) {
            return None;
        }
        let toward = if summons(attack) {
            (gap <= Reach::Long.metres() && standing.stance(&self.sides) != Stance::Friendly)
                .then_some(monster)?
        } else {
            let aims = self.breath_aims(monster, views, aiming);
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
