//! A monster's spell slots (`docs/rules/monsters.md` section 5): each an
//! entity made with it, carrying what its spell is to the monster, and
//! marked while it may be cast.

use bevy::ecs::relationship::RelatedSpawner;
use bevy::ecs::spawn::{SpawnRelated, SpawnWith};
use bevy::prelude::*;

use crate::content::species::Species;
use crate::content::spells::{SpellCatalog, SpellDefinition, SpellId, Targeting};
use crate::game::hits::definitions::SpellRow;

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

/// Its spell is aimed against enemies (retail `MonsterCanAimSpell`): it can
/// open a fight, and is not cast where it would take in a neutral.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct AtEnemies;

/// What its spell does, by which a body would feel it or not. A breath has
/// none: every body would feel it (retail lists the cone with the damage
/// spells in `MonsterSpellTargetOK`).
#[derive(Component, Clone, Copy, Debug)]
pub struct Works(pub &'static SpellRow);

/// A kind's slots: each spell of its ten slots, by the slot's weight, and its
/// breath if its special attack is one. What each spell is to the monster is
/// read here, as the slot is made.
pub fn of_kind(kind: &Species, spells: &SpellCatalog) -> impl Bundle {
    let breathes = kind.special.kind.is_some() && !super::special::summons(&kind.special);
    let breath = breathes.then(|| spells.get(SpellId::SPECIAL_ATTACK_CONE)).flatten();
    let made: Vec<(SpellDefinition, u32, bool)> = (kind.magic.spells.into_iter().zip(SLOT_WEIGHTS))
        .filter_map(|(spell, weight)| Some((spells.get(spell?)?.clone(), weight, false)))
        .chain(breath.map(|spell| (spell.clone(), 0, true)))
        .collect();
    Slots::spawn(SpawnWith(move |slots: &mut RelatedSpawner<SlotOf>| {
        for (spell, weight, breath) in &made {
            fill(slots, spell, *weight, *breath);
        }
    }))
}

/// A slot of `spell`: its reach, what it does, and how its aims are made,
/// the observer of its kind of aim watching it, at one body (cast at itself,
/// friends or foes), a group, a cone or a blast, or ahead. A spell a monster
/// cannot cast at all (retail `IsSpellUsableByMonster`: monsters may not
/// cast it, the game does not resolve it, or it is aimed at the party, a
/// point, an item or a lock) leaves no slot.
fn fill(slots: &mut RelatedSpawner<SlotOf>, spell: &SpellDefinition, weight: u32, breath: bool) {
    let works = crate::game::hits::definitions::row(spell).filter(|_| spell.monsters_cast);
    let unaimed = matches!(
        spell.targeting,
        Targeting::Party | Targeting::Point | Targeting::Item | Targeting::LockOrTrap
    );
    if unaimed || (!breath && works.is_none()) {
        return;
    }
    let mut slot = slots.spawn((
        crate::game::magic::castable::CastableSpell(spell.clone()),
        Weight(weight),
    ));
    match (breath, works) {
        (true, _) => slot.insert(Breath),
        (false, Some(row)) => slot.insert(Works(row)),
        (false, None) => &mut slot,
    };
    if spell.aimed_at_enemies() {
        slot.insert(AtEnemies);
    }
}
