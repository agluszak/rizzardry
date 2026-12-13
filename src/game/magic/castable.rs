//! What one may cast with (`docs/rules/casting.md`, "The rebuild under
//! way"): learned spells and monster slots identify their catalog definitions.
//! Costs, strength and failure odds are calculated from the caster when needed.
//!
//! A member's learned spell is a castable of theirs ([`Learned`]).

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use enum_map::EnumMap;

use crate::content::characters::{Realm, Skill};
use crate::content::spells::{SpellDefinition, SpellId};
use crate::game::actors::{Skills, UsableSkills};
use crate::game::characters::draft::{Becomes, Picked};
use crate::game::characters::{Calling, Condition, Conditions, Training};
use crate::game::data::Catalogs;
use crate::game::magic::may;
use crate::game::magic::{SpellPoints, power, roll};

/// Spells learned by this actor, in learning order.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq)]
pub struct Learned(pub Vec<SpellId>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Learned(SpellId),
    Item(Entity),
    Monster(SpellId),
}

impl Source {
    pub fn item(self) -> Option<Entity> {
        if let Self::Item(item) = self { Some(item) } else { None }
    }
}

#[derive(SystemParam)]
pub struct SpellSources<'w, 's> {
    items: Query<'w, 's, &'static crate::game::items::Item>,
    content: Option<Res<'w, Catalogs>>,
}

impl SpellSources<'_, '_> {
    pub fn spell(&self, source: Source) -> Option<&SpellDefinition> {
        let content = self.content.as_ref()?;
        let id = match source {
            Source::Learned(id) | Source::Monster(id) => id,
            Source::Item(item) => content.items.get(self.items.get(item).ok()?.0)?.spell?.spell,
        };
        content.spells.get(id)
    }
}

pub(crate) fn keeps_alchemy(kind: crate::content::species::MonsterKind) -> bool {
    use crate::content::species::MonsterKind::*;
    matches!(kind, Ranger | Alchemist | Ninja)
}

pub fn silenced(spell: &SpellDefinition, conditions: &Conditions, keeps_alchemy: bool) -> bool {
    conditions.has(Condition::Silenced) && may::silence_stops(spell, keeps_alchemy)
}

pub fn affordable(spell: &SpellDefinition, points: &SpellPoints) -> u32 {
    spell.realm.map_or(0, |realm| power::affordable(points.available(realm), spell.cost))
}

#[derive(bevy::ecs::query::QueryData)]
pub struct LearnedCaster {
    pub calling: &'static Calling,
    pub training: &'static Training,
    pub skills: &'static Skills,
    pub usable: &'static UsableSkills,
}

impl LearnedCasterItem<'_, '_> {
    pub fn failure(&self, spell: &SpellDefinition, power: u32) -> u32 {
        let book = self.skills[super::best_book((self.calling, self.training), spell)];
        let realm = spell.realm.map_or(0, |realm| self.skills[realm.skill()]);
        roll::learned((book, realm), self.level(spell), spell, power)
    }

    pub fn level(&self, spell: &SpellDefinition) -> i32 {
        super::trained_level(self.calling, spell.books)
    }

    pub fn boost(&self) -> u32 {
        power::boost(self.skills[Skill::PowerCast], self.usable.0.contains(Skill::PowerCast))
    }
}

/// How many spells an actor knows in each realm, and the dearest of them at
/// power 1: what the skills it may use and its spell points follow.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Repertoire(pub EnumMap<Realm, Known>);

/// The spells known in a realm.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Known {
    pub count: u32,
    pub dearest: u32,
}

/// Count learned spells for actors, and include pending picks in draft previews.
pub fn repertoire(
    mut actors: Query<(&mut Repertoire, Option<&Becomes>, Option<&Picked>)>,
    owned: Query<&Learned>,
    changed: Query<Entity, Or<(Changed<Learned>, Changed<Picked>)>>,
    content: Option<Res<Catalogs>>,
) {
    for actor in &changed {
        let Ok((mut written, draft, picked)) = actors.get_mut(actor) else { continue };
        let caster = draft.map_or(actor, |draft| draft.0);
        let learned = owned.get(caster).into_iter().flat_map(|owned| owned.0.iter().copied());
        let pending = picked.into_iter().flat_map(Picked::spells);
        let mut known = Repertoire::default();
        for spell in learned.chain(pending).filter_map(|id| content.as_ref()?.spells.get(id)) {
            if let Some(realm) = spell.realm {
                let realm = &mut known.0[realm];
                realm.count += 1;
                realm.dearest = realm.dearest.max(spell.cost);
            }
        }
        written.set_if_neq(known);
    }
}

#[cfg(test)]
pub fn test_learn(world: &mut World, actor: Entity, spells: &[SpellId]) {
    world.get_mut::<Learned>(actor).unwrap().0.extend_from_slice(spells);
}
