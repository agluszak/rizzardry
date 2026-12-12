//! A monster's authored spell choices and their weights.
use crate::content::species::Species;
use crate::content::spells::{SpellCatalog, SpellDefinition, SpellId, Targeting};
use bevy::prelude::*;

/// How the ten slots weigh in the choice (retail `g_spell_cast_weights`).
const WEIGHTS: [u32; 10] = [5, 5, 5, 10, 10, 10, 10, 15, 15, 15];

#[derive(Component, Default)]
pub struct Slots(pub Vec<(SpellId, u32)>);

pub fn aimed(spell: &SpellDefinition) -> bool {
    !matches!(
        spell.targeting,
        Targeting::Party | Targeting::Point | Targeting::Item | Targeting::LockOrTrap
    )
}

pub fn of_kind(kind: &Species, spells: &SpellCatalog) -> Slots {
    Slots(
        kind.magic
            .spells
            .into_iter()
            .zip(WEIGHTS)
            .filter_map(|(id, weight)| {
                let spell = spells.get(id?)?;
                (spell.monsters_cast
                    && aimed(spell)
                    && crate::game::hits::definitions::row(spell).is_some())
                .then_some((spell.id, weight))
            })
            .collect(),
    )
}
