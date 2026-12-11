//! Whom a monster could cast at (`docs/rules/monsters.md` section 5): what it
//! makes of each body it considers, the aims each slot it weighs has, what
//! each aim would take in, and whether an aim is worth casting.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use super::sight::MakesOutParty;
use super::slot::{Area, AtEnemies, CastAt, Range, Works};
use crate::game::characters::{Conditions, Vitals};
use crate::game::magic::castable::CastableSpell;
use crate::game::magic::reach::{Aim, blast_radius, in_cone};
use crate::game::party::roster::PartyMember;
use crate::game::world::hostility::{self, Side, Stance, Standing};
use crate::game::world::identify::GroupMember;
use crate::game::world::population::{Monster, SpellBudget};

/// A monster considering whom it could act on: whose. The deliberation at
/// its moment, or a look at the party from outside a fight.
#[derive(Component, Clone, Copy, Debug)]
#[relationship(relationship_target = Considering)]
pub struct Considers(pub Entity);

/// What a monster is considering; it goes with the monster.
#[derive(Component, Debug, Default)]
#[relationship_target(relationship = Considers, linked_spawn)]
pub struct Considering(Vec<Entity>);

/// The living bodies this decision considers, in candidate order.
#[derive(Component)]
pub struct Views(Vec<View>);

#[derive(Clone, Copy)]
pub struct View {
    pub body: Entity,
    pub stance: Stance,
    pub seen: bool,
}

impl Views {
    pub fn iter(&self) -> impl Iterator<Item = View> + '_ {
        self.0.iter().copied()
    }
}

#[derive(SystemParam)]
pub(crate) struct Perception<'w, 's> {
    eyesight: super::sight::Eyesight<'w, 's>,
    standings: Query<'w, 's, &'static Standing>,
}

impl Perception<'_, '_> {
    pub(crate) fn view(&self, monster: Entity, bodies: impl Iterator<Item = Entity>) -> Views {
        let Some(mine) = self.standings.get(monster).ok() else { return Views(Vec::new()) };
        Views(
            bodies
                .filter_map(|body| {
                    let theirs = self.standings.get(body).ok()?;
                    let stance = if body == monster {
                        Stance::Friendly
                    } else {
                        hostility::between(*mine, *theirs)
                    };
                    Some(View { body, stance, seen: self.eyesight.makes_out(monster, body) })
                })
                .collect(),
        )
    }
}

/// Viable aims in the order they were proposed.
#[derive(Component, Default)]
pub struct Proposals(pub Vec<(Entity, Vec<Aim>)>);

/// A consideration weighs a slot: its aims are made.
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct Weigh {
    #[event_target]
    pub slot: Entity,
    pub considering: Entity,
}

/// Score each affected body while evaluating a candidate. Only a viable
/// proposal outlives that calculation; the list of affected bodies does not.
#[derive(SystemParam)]
#[allow(clippy::type_complexity)]
pub(super) struct Aiming<'w, 's> {
    slots: Query<'w, 's, (&'static CastableSpell, Option<&'static Works>, Has<AtEnemies>)>,
    bodies: Query<'w, 's, (&'static Vitals, &'static Conditions)>,
    neutrals: Query<'w, 's, (&'static Side, &'static Vitals), With<Monster>>,
    laid: crate::game::actors::Laid<'w, 's>,
}

impl Aiming<'_, '_> {
    fn propose(
        &self,
        commands: &mut Commands,
        (considering, slot, caster): (Entity, Entity, Entity),
        at: Aim,
        bodies: impl Iterator<Item = Entity>,
    ) {
        let Ok((CastableSpell(spell), works, at_enemies)) = self.slots.get(slot) else { return };
        let (mut total, mut felt) = (0usize, 0usize);
        for body in bodies {
            if at_enemies
                && body != caster
                && self
                    .neutrals
                    .get(body)
                    .is_ok_and(|(side, vitals)| side.own() == Stance::Neutral && !vitals.is_dead())
            {
                return;
            }
            total += 1;
            if self.bodies.get(body).is_ok_and(|body_state| {
                works.is_none_or(|works| {
                    works.0.worthwhile(body_state, self.laid.has(body, spell.id))
                })
            }) {
                felt += 1;
            }
        }
        if felt != 0 && felt >= total.div_ceil(2) {
            commands.queue(move |world: &mut World| {
                let Ok(mut entity) = world.get_entity_mut(considering) else { return };
                let Some(mut proposals) = entity.get_mut::<Proposals>() else {
                    entity.insert(Proposals(vec![(slot, vec![at])]));
                    return;
                };
                let proposals = &mut proposals.0;
                match proposals.last_mut() {
                    Some((previous, aims)) if *previous == slot => aims.push(at),
                    _ => proposals.push((slot, vec![at])),
                }
            });
        }
    }
}

/// A slot at one body has an aim at each body of the side it is cast at
/// that the monster sees and has within its reach, taking in that body; one
/// at the caster has one aim, at itself.
pub(super) fn at_bodies(
    weigh: On<Weigh>,
    mut commands: Commands,
    aiming: Aiming,
    slots: Query<(&CastAt, &Range)>,
    considering: Query<(&Considers, &Views)>,
    places: crate::game::actors::Places,
) -> Result {
    let Weigh { slot, considering: parent } = *weigh;
    let (&cast_at, &Range(range)) = slots.get(slot)?;
    let (&Considers(monster), viewed) = considering.get(parent)?;
    let side = match cast_at {
        CastAt::Itself => {
            aiming.propose(
                &mut commands,
                (parent, slot, monster),
                Aim::Body(monster),
                std::iter::once(monster),
            );
            return Ok(());
        }
        CastAt::Friends => Stance::Friendly,
        CastAt::Foes => Stance::Hostile,
    };
    for View { body, stance, .. } in viewed.iter().filter(|view| view.seen) {
        if stance == side && places.gap(monster, body) <= range {
            aiming.propose(
                &mut commands,
                (parent, slot, monster),
                Aim::Body(body),
                std::iter::once(body),
            );
        }
    }
    Ok(())
}

/// A slot at a cone or a blast has an aim at each foe the monster sees and
/// has within its reach, taking in every living body in its cone (within its
/// reach of the monster and in its arc toward the foe) or its blast (within
/// its radius of the foe's feet with a clear line, at the power the
/// monster's budget comfortably covers).
#[allow(clippy::type_complexity)]
pub(super) fn at_areas(
    weigh: On<Weigh>,
    mut commands: Commands,
    aiming: Aiming,
    slots: Query<(&CastableSpell, &Area, &Range)>,
    considering: Query<(&Considers, &Views)>,
    living: Query<(Entity, &Vitals), Or<(With<Monster>, With<PartyMember>)>>,
    budgets: Query<&SpellBudget>,
    places: crate::game::actors::Places,
    obstacles: crate::game::world::obstacles::WorldObstacles,
) -> Result {
    let Weigh { slot, considering: parent } = *weigh;
    let (CastableSpell(spell), area, &Range(range)) = slots.get(slot)?;
    let (&Considers(monster), viewed) = considering.get(parent)?;
    let budget = budgets.get(monster).map_or(0, |budget| budget.0);
    let radius = blast_radius(spell, super::spell::comfortable(budget, spell));
    let eye = places.of(monster).eye;
    let alive = || living.iter().filter(|(_, vitals)| !vitals.is_dead()).map(|(body, _)| body);
    for View { body: foe, stance, .. } in viewed.iter().filter(|view| view.seen) {
        if stance != Stance::Hostile || places.gap(monster, foe) > range {
            continue;
        }
        let target = places.of(foe).feet;
        let taken = alive().filter(|&body| {
            let there = places.of(body);
            match area {
                Area::Blast => {
                    there.centre.distance(target) - there.radius <= radius
                        && obstacles.clear(target, there.centre)
                }
                Area::Cone => {
                    places.gap(monster, body) <= range && in_cone(target - eye, there.feet - eye)
                }
            }
        });
        aiming.propose(&mut commands, (parent, slot, monster), Aim::Body(foe), taken);
    }
    Ok(())
}

/// A slot at a group has an aim at each group other than the monster's own,
/// the party or a monster group, taking in its members that stand against
/// the monster, aimed at the first of them within its reach (the party only
/// if the monster makes it out; retail `IsTargetSourceInRangeOfGroup` asks
/// no sight of a monster group).
#[allow(clippy::type_complexity)]
pub(super) fn at_groups(
    weigh: On<Weigh>,
    mut commands: Commands,
    aiming: Aiming,
    slots: Query<&Range>,
    considering: Query<(&Considers, &Views)>,
    making_out: Query<(), With<MakesOutParty>>,
    groups: Query<AnyOf<(&GroupMember, &PartyMember)>>,
    places: crate::game::actors::Places,
) -> Result {
    let Weigh { slot, considering: parent } = *weigh;
    let &Range(range) = slots.get(slot)?;
    let (&Considers(monster), viewed) = considering.get(parent)?;
    let sees_party = making_out.contains(monster);
    let group_of = |body: Entity| match groups.get(body) {
        Ok((Some(group), _)) => Some((group.0, false)),
        Ok((None, Some(party))) => Some((party.0, true)),
        _ => None,
    };
    let own = group_of(monster).map(|(group, _)| group);
    let foes: Vec<(Entity, (Entity, bool))> = viewed
        .iter()
        .filter(|view| view.stance == Stance::Hostile)
        .filter_map(|view| Some((view.body, group_of(view.body)?)))
        .filter(|&(_, (group, _))| Some(group) != own)
        .collect();
    let mut groups_seen: Vec<Entity> = Vec::new();
    for &(_, (group, party)) in &foes {
        if groups_seen.contains(&group) {
            continue;
        }
        groups_seen.push(group);
        let members = || foes.iter().filter(move |foe| foe.1.0 == group).map(|foe| foe.0);
        let reached = (sees_party || !party)
            .then(|| members().find(|&body| places.gap(monster, body) <= range))
            .flatten();
        if let Some(first) = reached {
            aiming.propose(&mut commands, (parent, slot, monster), Aim::Body(first), members());
        }
    }
    Ok(())
}

/// A slot cast ahead has one aim if any foe the monster sees is within its
/// reach, taking in every foe it views.
pub(super) fn ahead(
    weigh: On<Weigh>,
    mut commands: Commands,
    aiming: Aiming,
    slots: Query<&Range>,
    considering: Query<(&Considers, &Views)>,
    places: crate::game::actors::Places,
) -> Result {
    let Weigh { slot, considering: parent } = *weigh;
    let &Range(range) = slots.get(slot)?;
    let (&Considers(monster), viewed) = considering.get(parent)?;
    let foes = || viewed.iter().filter(|view| view.stance == Stance::Hostile);
    let reached = foes().any(|view| view.seen && places.gap(monster, view.body) <= range);
    if reached {
        let taken = foes().map(|view| view.body);
        aiming.propose(&mut commands, (parent, slot, monster), Aim::Ahead, taken);
    }
    Ok(())
}
