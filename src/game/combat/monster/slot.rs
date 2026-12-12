//! A monster's spell slots (`docs/rules/monsters.md` section 5): each an
//! entity made with it, carrying what its spell is to the monster, and
//! marked while it may be cast.

use bevy::ecs::relationship::RelatedSpawner;
use bevy::ecs::spawn::{SpawnRelated, SpawnWith};
use bevy::prelude::*;

use crate::content::species::Species;
use crate::content::spells::{SpellCatalog, SpellId, Targeting};

/// How the ten slots weigh in the choice (retail `g_spell_cast_weights`).
const SLOT_WEIGHTS: [u32; 10] = [5, 5, 5, 10, 10, 10, 10, 15, 15, 15];

/// Whose slot it is.
#[derive(Component, Clone, Copy, Debug)]
#[relationship(relationship_target = Slots)]
pub struct SlotOf(pub Entity);

/// A monster's slots, in their order.
#[derive(Component, Debug, Default)]
#[relationship_target(relationship = SlotOf, linked_spawn)]
pub struct Slots(Vec<Entity>);

/// How much the slot weighs in the choice.
#[derive(Component, Clone, Copy, Debug)]
pub struct Weight(pub u32);

/// The slot is the monster's breath: its special attack's cone.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct Breath;

/// Spawn only usable spells, in authored slot order, with a special cone
/// after them. The finished bundles move into the relationship once.
pub fn of_kind(kind: &Species, spells: &SpellCatalog) -> impl Bundle {
    use crate::game::magic::castable::CastableSpell;
    let mut made: Vec<_> = kind
        .magic
        .spells
        .into_iter()
        .zip(SLOT_WEIGHTS)
        .filter_map(|(spell, weight)| {
            let spell = spells.get(spell?)?;
            let unaimed = matches!(
                spell.targeting,
                Targeting::Party | Targeting::Point | Targeting::Item | Targeting::LockOrTrap
            );
            (spell.monsters_cast
                && !unaimed
                && crate::game::hits::definitions::row(spell).is_some())
            .then_some((CastableSpell(spell.id), Weight(weight)))
        })
        .collect();
    let breath = (kind.special.kind.is_some() && !super::special::summons(&kind.special))
        .then(|| spells.get(SpellId::SPECIAL_ATTACK_CONE))
        .flatten()
        .filter(|spell| {
            !matches!(
                spell.targeting,
                Targeting::Party | Targeting::Point | Targeting::Item | Targeting::LockOrTrap
            )
        })
        .map(|spell| spell.id);
    Slots::spawn(SpawnWith(move |slots: &mut RelatedSpawner<SlotOf>| {
        for slot in made.drain(..) {
            slots.spawn(slot);
        }
        if let Some(spell) = breath {
            slots.spawn((CastableSpell(spell), Breath));
        }
    }))
}
