//! A monster's authored spell choices and their weights.
use crate::content::species::Species;
use crate::content::spells::{SpellCatalog, SpellDefinition, Targeting};

/// How the ten slots weigh in the choice (retail `g_spell_cast_weights`).
const WEIGHTS: [u32; 10] = [5, 5, 5, 10, 10, 10, 10, 15, 15, 15];

pub fn aimed(spell: &SpellDefinition) -> bool {
    !matches!(
        spell.targeting,
        Targeting::Party | Targeting::Point | Targeting::Item | Targeting::LockOrTrap
    )
}

pub(crate) fn playable(spell: &SpellDefinition) -> bool {
    spell.monsters_cast && aimed(spell) && crate::game::hits::definitions::row(spell).is_some()
}

pub fn ready<'a>(
    (kind, spells): (&Species, &'a SpellCatalog),
) -> impl Iterator<Item = (u32, &'a SpellDefinition)> {
    kind.magic.spells.into_iter().zip(WEIGHTS).filter_map(|(id, weight)| {
        let spell = spells.get(id?)?;
        playable(spell).then_some((weight, spell))
    })
}
