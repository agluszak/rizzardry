//! A monster choosing a spell (`docs/rules/monsters.md` section 5): which of
//! its ten slots it may cast, at whom each may be aimed, whether it casts,
//! which spell, and how hard.
//!
//! A monster spends nothing to cast: its spell budget stands in for a caster's
//! skill in the failure roll, and the power it picks is the most that budget
//! comfortably covers.

use bevy::prelude::*;

use super::aim::{Aiming, Views};
use crate::content::spells::{MAX_POWER, SpellDefinition};
use crate::game::actors::arm::Arms;
use crate::game::characters::Conditions;
use crate::game::combat::action::Attempt;
use crate::game::magic::castable::{Source, silenced};
use crate::game::magic::casting::MagicChoice;
use crate::game::magic::roll::spell_failure;
use crate::game::rng::{GameRng, weighted};
use crate::game::world::population::{Monster, SpellBudget};

#[derive(bevy::ecs::system::SystemParam)]
pub(in crate::game::combat) struct Spells<'w, 's> {
    casters:
        Query<'w, 's, (&'static Monster, &'static Arms, &'static SpellBudget, &'static Conditions)>,
    content: Res<'w, crate::game::data::Catalogs>,
}

impl Spells<'_, '_> {
    pub(in crate::game::combat) fn offers<'a>(
        &'a self,
        monster: Entity,
        views: &'a Views,
        aiming: &'a Aiming,
    ) -> impl Iterator<Item = (u32, &'a SpellDefinition, Vec<crate::game::magic::reach::Aim>)> + 'a
    {
        self.casters.get(monster).ok().into_iter().flat_map(move |(body, _, _, conditions)| {
            self.slots(monster, &self.content.species[body.species], conditions, views, aiming)
        })
    }

    fn slots<'a>(
        &'a self,
        monster: Entity,
        kind: &'a crate::content::species::Species,
        conditions: &'a Conditions,
        views: &'a Views,
        aiming: &'a Aiming,
    ) -> impl Iterator<Item = (u32, &'a SpellDefinition, Vec<crate::game::magic::reach::Aim>)> + 'a
    {
        let alchemy = crate::game::magic::castable::keeps_alchemy(kind.kind);
        super::slot::ready((kind, &self.content.spells))
            .filter(move |(_, spell)| {
                kind.magic.chance != 0 && !silenced(spell, conditions, alchemy)
            })
            .filter_map(move |(weight, spell)| {
                let aims = aiming.aims(spell, false, monster, views);
                (!aims.is_empty()).then_some((weight, spell, aims))
            })
    }

    pub(super) fn choose(
        &self,
        monster: Entity,
        gap: f32,
        views: &Views,
        aiming: &Aiming,
        rng: &mut GameRng,
    ) -> Option<Attempt> {
        let (body, reach, &SpellBudget(budget), conditions) = self.casters.get(monster).ok()?;
        let kind = &self.content.species[body.species];
        let mut total = 0;
        let usable: Vec<_> = self
            .slots(monster, kind, conditions, views, aiming)
            .inspect(|(weight, ..)| total += weight)
            .collect();
        let chance = if reach.reaches(gap) { u32::from(kind.magic.chance) } else { 100 };
        if usable.is_empty() || rng.below(100) >= chance {
            return None;
        }
        let which = weighted(rng.below(total), usable.iter().map(|(weight, ..)| *weight))
            .unwrap_or(usable.len() - 1);
        let (_, spell, aims) = &usable[which];
        let aim = aims[rng.below(aims.len() as u32) as usize];
        let power = power(rng, budget, spell);
        let choice = MagicChoice { castable: Source::Monster(spell.id), power, aim };
        Some(Attempt::Cast(choice))
    }
}

/// The power a budget comfortably covers: up from 1 while the spell's
/// failure chance at that power with the budget as skill is under 9 percent
/// and the power is under 8; then one less if above 1.
pub fn comfortable(budget: u32, spell: &SpellDefinition) -> u32 {
    let mut power = 1;
    while power <= MAX_POWER && spell_failure(budget, spell, power) < 9 {
        power += 1;
    }
    if power > 1 { power - 1 } else { power }
}

/// How hard it casts (retail `ChooseMonsterSpellPowerLevel`): the power its
/// budget comfortably covers; then below(4): on 0 one less if above 2, on 1
/// one more if under 7.
pub fn power(rng: &mut GameRng, budget: u32, spell: &SpellDefinition) -> u32 {
    let power = comfortable(budget, spell);
    match rng.below(4) {
        0 if power > 2 => power - 1,
        1 if power < MAX_POWER => power + 1,
        _ => power,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::species::Reach;
    use crate::content::spells::{SpellId, Targeting};

    fn spell(id: u8, targeting: Targeting) -> SpellDefinition {
        SpellDefinition {
            id: SpellId(id),
            targeting,
            level: 1,
            cost: 2,
            monsters_cast: true,
            reach: Reach::Long,
            ..Default::default()
        }
    }

    // Power: failure of the test spell (cost 2, level 1: band 2, threshold 50) at
    // power p is need = 50 * p / 7 = 7, 14, 21, 28, 35, 42, 50 for 1 to 7, and
    // (need - budget) * 70 / need when the budget is short of it.

    fn powers(budget: u32) -> Vec<u32> {
        let blast = spell(1, Targeting::Enemy);
        let mut rng = GameRng::seeded(4);
        let mut got: Vec<u32> = (0..200).map(|_| power(&mut rng, budget, &blast)).collect();
        got.sort_unstable();
        got.dedup();
        got
    }

    #[test]
    fn a_middling_budget_casts_one_below_the_last_power_it_covers_give_or_take_one() {
        // Budget 30: powers 1-4 need 7, 14, 21, 28, all met; power 5 needs 35:
        // (35 - 30) * 70 / 35 = 10, not under 9. So 5, then 4; roll 0 -> 3,
        // roll 1 -> 5, else 4.
        assert_eq!(powers(30), [3, 4, 5]);
        // Budget 31: (35 - 31) * 70 / 35 = 8 is under 9: power 6 is tried; it
        // needs 42: (42 - 31) * 70 / 42 = 18: stops at 6, then 5; 4, 5 or 6.
        assert_eq!(powers(31), [4, 5, 6]);
    }
}
