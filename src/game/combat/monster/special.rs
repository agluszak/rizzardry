//! A monster's special attack at its moment (`docs/rules/monsters.md`
//! sections 4 and 7): a breath, or a summoning of its group.

use bevy::prelude::*;

use super::aim::{Aiming, Views};
use super::slot::{Breath, Slots};
use crate::content::species::{Reach, SpecialAttack};
use crate::game::actors::arm::Furthest;
use crate::game::characters::{Condition, Conditions, Vitals};
use crate::game::combat::action::{Attempt, Breathes};
use crate::game::combat::turn::SpecialCooldown;
use crate::game::hits::specials::special;
use crate::game::rng::GameRng;
use crate::game::world::hostility::{Allegiances, Stance};
use crate::game::world::population::Special;

/// Its special attack may be made, as far as the monster itself goes (retail
/// `CanMonsterFlee`, `UpdateMonsterAI`): it has one with a chance, it is not
/// cooling down, its stamina is at least a tenth of its most, and a silence
/// does not stop it (only one that honours silence is stopped).
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct SpecialReady;

/// Whether a special attack calls up its group rather than breathes.
pub fn summons(attack: &SpecialAttack) -> bool {
    attack.kind.is_some_and(|kind| special(kind).summons.is_some())
}

/// Being ready for its special attack follows the attack, its cooldown, its
/// stamina and its silence.
#[allow(clippy::type_complexity)]
pub(crate) fn ready(
    monsters: Query<(
        Entity,
        &Special,
        Option<&SpecialCooldown>,
        &Vitals,
        &Conditions,
        Has<SpecialReady>,
    )>,
    mut commands: Commands,
) {
    for (monster, attack, cooldown, vitals, conditions, was) in &monsters {
        let attack = attack.0;
        let silenced = attack
            .kind
            .is_some_and(|kind| conditions.has(Condition::Silenced) && special(kind).silenced);
        let now = attack.kind.is_some()
            && attack.chance != 0
            && cooldown.is_none_or(|cooldown| cooldown.0 == 0)
            && vitals.stamina.current >= vitals.stamina.max / 10
            && !silenced;
        match (now, was) {
            (true, false) => {
                commands.entity(monster).insert(SpecialReady);
            }
            (false, true) => {
                commands.entity(monster).remove::<SpecialReady>();
            }
            _ => {}
        }
    }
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
            &'static Furthest,
            &'static Vitals,
            &'static crate::game::actors::Level,
        ),
        With<SpecialReady>,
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
        let (Special(attack), standing, slots, reach, vitals, level) =
            self.monsters.get(monster).ok()?;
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
