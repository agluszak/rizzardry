//! What one may cast with (`docs/rules/casting.md`, "The rebuild under
//! way"): learned spells and monster slots keep their spell definitions.
//! Costs, strength and failure odds are calculated from the caster when needed.
//!
//! A member's learned spell is a castable of theirs ([`Learned`]).

use bevy::prelude::*;
use enum_map::EnumMap;

use crate::content::characters::{Realm, Skill};
use crate::content::spells::SpellDefinition;
use crate::game::actors::{CasterLevels, Skills, UsableSkills};
use crate::game::characters::draft::{Becomes, Picked};
use crate::game::characters::{Calling, Condition, Conditions, Training};
use crate::game::magic::may;
use crate::game::magic::{SpellPoints, power, roll};

/// Whose castable it is.
#[derive(Component, Clone, Copy, Debug)]
#[relationship(relationship_target = Castables)]
pub struct CastableOf(pub Entity);

/// What an actor may cast with; it goes with them.
#[derive(Component, Debug, Default)]
#[relationship_target(relationship = CastableOf, linked_spawn)]
pub struct Castables(Vec<Entity>);

/// The spell a castable casts, as content defines it.
#[derive(Component, Clone, Debug)]
pub struct CastableSpell(pub SpellDefinition);

/// A spell its caster has learned: cast from their realm's points.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct Learned;

/// A spell learned, as a castable of whoever learns it.
pub fn learned(spell: &SpellDefinition) -> impl Bundle {
    (Learned, CastableSpell(spell.clone()))
}

/// An item that casts is a castable of whoever uses it: its spell, read as
/// its use is made.
fn item_casts(
    made: On<Insert<crate::game::items::Casts>>,
    items: Query<&crate::game::items::Casts>,
    content: If<Res<crate::game::data::Catalogs>>,
    mut commands: Commands,
) -> Result {
    let casts = items.get(made.entity)?;
    let spell = content.spells.get(casts.spell).ok_or("an item casts a spell of the catalog")?;
    commands.entity(made.entity).insert(CastableSpell(spell.clone()));
    Ok(())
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
    pub levels: &'static CasterLevels,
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
        self.levels.caster_level(spell)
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
    owned: Query<&Castables>,
    changed: Query<Entity, Or<(Changed<Castables>, Changed<Picked>)>>,
    mut emptied: RemovedComponents<Castables>,
    spells: Query<&CastableSpell, With<Learned>>,
    content: Option<Res<crate::game::data::Catalogs>>,
) {
    for actor in changed.iter().chain(emptied.read()) {
        let Ok((mut written, draft, picked)) = actors.get_mut(actor) else { continue };
        let caster = draft.map_or(actor, |draft| draft.0);
        let castables = owned.get(caster).into_iter().flat_map(|owned| owned.iter());
        let learned = spells.iter_many(castables).flatten().map(|spell| &spell.0);
        let pending = picked
            .into_iter()
            .flat_map(Picked::spells)
            .filter_map(|id| content.as_ref()?.spells.get(id));
        let mut known = Repertoire::default();
        for spell in learned.chain(pending) {
            if let Some(realm) = spell.realm {
                let realm = &mut known.0[realm];
                realm.count += 1;
                realm.dearest = realm.dearest.max(spell.cost);
            }
        }
        written.set_if_neq(known);
    }
}

pub fn plugin(app: &mut App) {
    crate::game::world::aside::follows::<CastableOf>(app);
    app.add_observer(item_casts);
}

/// The actor learns these spells, as castables of theirs.
#[cfg(test)]
pub fn test_learn(world: &mut World, actor: Entity, spells: &[crate::content::spells::SpellId]) {
    for &id in spells {
        let spell = world.resource::<crate::game::data::Catalogs>().spells[id].clone();
        world.spawn((CastableOf(actor), learned(&spell)));
    }
}

/// The actor's castable of a learned spell.
#[cfg(test)]
pub fn test_castable(world: &World, actor: Entity, id: crate::content::spells::SpellId) -> Entity {
    let owned = world.get::<Castables>(actor).expect("the actor learned spells");
    owned
        .iter()
        .find(|&castable| world.get::<CastableSpell>(castable).is_some_and(|s| s.0.id == id))
        .expect("the actor learned the spell")
}
