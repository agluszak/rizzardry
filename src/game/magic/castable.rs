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

pub(crate) type CastingItem<'a> = (
    &'a crate::content::items::ItemDefinition,
    crate::game::items::Known,
    Option<u16>,
    Option<u16>,
);

#[derive(SystemParam)]
pub struct SpellSources<'w, 's> {
    items: crate::game::items::Items<'w, 's>,
    content: Option<Res<'w, Catalogs>>,
}

impl SpellSources<'_, '_> {
    pub fn spell(&self, source: Source) -> Option<&SpellDefinition> {
        self.resolve(source).map(|(spell, _)| spell)
    }

    pub(crate) fn resolve(
        &self,
        source: Source,
    ) -> Option<(&SpellDefinition, Option<CastingItem<'_>>)> {
        let content = self.content.as_ref()?;
        let (id, item) = match source {
            Source::Learned(id) | Source::Monster(id) => (id, None),
            Source::Item(item) => {
                let item = self.items.details(item)?;
                (item.0.spell?.spell, Some(item))
            }
        };
        Some((content.spells.get(id)?, item))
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
        self.failure_for(spell, self.level(spell))(power)
    }

    pub(crate) fn failure_for<'a>(
        &self,
        spell: &'a SpellDefinition,
        level: i32,
    ) -> impl Fn(u32) -> u32 + use<'a> {
        let book = self.skills[super::best_book((self.calling, self.training), spell)];
        let realm = spell.realm.map_or(0, |realm| self.skills[realm.skill()]);
        move |power| roll::learned((book, realm), level, spell, power)
    }

    pub fn level(&self, spell: &SpellDefinition) -> i32 {
        super::trained_level(self.calling, spell.books)
    }

    pub fn boost(&self) -> u32 {
        power::boost(self.skills[Skill::PowerCast], self.usable.0.contains(Skill::PowerCast))
    }
}

/// A local summary, computed from the actual learned spells and any draft's picks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Known {
    pub count: u32,
    pub dearest: u32,
}

#[derive(bevy::ecs::query::QueryData)]
pub(crate) struct SpellbookInputs {
    draft: Option<Ref<'static, Becomes>>,
    picks: Option<Ref<'static, Picked>>,
}

#[derive(SystemParam)]
pub(crate) struct Spellbooks<'w, 's> {
    learned: Query<'w, 's, Ref<'static, Learned>>,
    content: Option<Res<'w, Catalogs>>,
}

impl Spellbooks<'_, '_> {
    /// A level-up preview reads its member's spells, not the empty list on the draft.
    pub(crate) fn summarize(
        &self,
        actor: Entity,
        input: SpellbookInputsItem<'_, '_>,
        other_changes: bool,
    ) -> Option<EnumMap<Realm, Known>> {
        let learned = self.learned.get(input.draft.as_ref().map_or(actor, |draft| draft.0)).ok();
        if !other_changes
            && !learned.as_ref().is_some_and(|known| known.is_changed())
            && !input.draft.as_ref().is_some_and(|draft| draft.is_changed())
            && !input.picks.as_ref().is_some_and(|picks| picks.is_changed())
            && !self.content.as_ref().is_some_and(|content| content.is_changed())
        {
            return None;
        }
        let known = learned.as_deref().into_iter().flat_map(|owned| owned.0.iter().copied());
        let picks = input.picks.as_deref().into_iter().flat_map(Picked::spells);
        let mut realms = EnumMap::<Realm, Known>::default();
        for spell in known.chain(picks).filter_map(|id| self.content.as_ref()?.spells.get(id)) {
            if let Some(realm) = spell.realm {
                realms[realm].count += 1;
                realms[realm].dearest = realms[realm].dearest.max(spell.cost);
            }
        }
        Some(realms)
    }
}

#[cfg(test)]
pub fn test_learn(world: &mut World, actor: Entity, spells: &[SpellId]) {
    world.get_mut::<Learned>(actor).unwrap().0.extend_from_slice(spells);
}
