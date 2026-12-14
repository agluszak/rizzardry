//! Whom a monster could cast at (`docs/rules/monsters.md` section 5): what it
//! makes of each body it considers, the aims each slot it weighs has, what
//! each aim would take in, and whether an aim is worth casting.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use super::sight::MakesOutParty;
use crate::content::spells::{SpellDefinition, Targeting};
use crate::game::characters::{Conditions, Vitals};
use crate::game::magic::aim::blast_hits;
use crate::game::magic::reach::{Aim, blast_radius, in_cone};
use crate::game::party::roster::PartyMember;
use crate::game::world::hostility::{self, Allegiances, Sides, Stance, StandingBody};
use crate::game::world::identify::GroupMember;
use crate::game::world::population::{Monster, SpellBudget};

/// The living bodies this decision considers, in candidate order.
pub struct Views(Vec<View>);

#[derive(Clone, Copy)]
pub struct View {
    pub body: Entity,
    pub stance: Stance,
    pub seen: bool,
    pub gap: f32,
    feet: Vec3,
}

impl Views {
    pub fn iter(&self) -> impl Iterator<Item = View> + '_ {
        self.0.iter().copied()
    }
}

#[derive(SystemParam)]
pub(crate) struct Perception<'w, 's> {
    eyesight: super::sight::Eyesight<'w, 's>,
    standings: Query<'w, 's, StandingBody>,
    sides: Sides<'w, 's>,
    places: crate::game::actors::Places<'w, 's>,
}

impl Perception<'_, '_> {
    pub(crate) fn view(&self, monster: Entity, bodies: impl Iterator<Item = Entity>) -> Views {
        let Some(mine) = self.standings.get(monster).ok() else { return Views(Vec::new()) };
        let mine = mine.standing(&self.sides);
        let from = self.places.of(monster);
        let far = self.eyesight.far();
        let sees_party = self.eyesight.sees_party(monster);
        Views(
            bodies
                .filter_map(|body| {
                    let theirs = self.standings.get(body).ok()?;
                    let stance = if body == monster {
                        Stance::Friendly
                    } else {
                        hostility::between(mine, theirs.standing(&self.sides))
                    };
                    let to = self.places.of(body);
                    let seen =
                        self.eyesight.makes_out_at(monster, &from, body, &to, far, sees_party);
                    Some(View { body, stance, seen, gap: from.gap(&to), feet: to.feet })
                })
                .collect(),
        )
    }
}

/// Score each affected body while evaluating a candidate. Only a viable
/// proposal outlives that calculation; the list of affected bodies does not.
#[derive(SystemParam)]
pub(crate) struct Aiming<'w, 's> {
    sides: Sides<'w, 's>,
    bodies: Query<'w, 's, (&'static Vitals, &'static Conditions)>,
    neutrals: Query<'w, 's, (Allegiances, &'static Vitals), With<Monster>>,
    laid: crate::game::actors::Laid<'w, 's>,
    places: crate::game::actors::Places<'w, 's>,
    obstacles: crate::game::world::obstacles::WorldObstacles<'w, 's>,
    budgets: Query<'w, 's, &'static SpellBudget>,
    living: Query<'w, 's, (Entity, &'static Vitals), Or<(With<Monster>, With<PartyMember>)>>,
    making_out: Query<'w, 's, (), With<MakesOutParty>>,
    groups: Query<'w, 's, AnyOf<(&'static GroupMember, &'static PartyMember)>>,
}

impl Aiming<'_, '_> {
    fn worthwhile(
        &self,
        (spell, breath, caster): (&SpellDefinition, bool, Entity),
        bodies: impl Iterator<Item = Entity>,
    ) -> bool {
        let works = (!breath).then(|| crate::game::hits::definitions::row(spell)).flatten();
        let (mut total, mut felt) = (0usize, 0usize);
        for body in bodies {
            if spell.aimed_at_enemies()
                && body != caster
                && self.neutrals.get(body).is_ok_and(|(side, vitals)| {
                    self.sides.own(&side) == Stance::Neutral && !vitals.is_dead()
                })
            {
                return false;
            }
            total += 1;
            if self.bodies.get(body).is_ok_and(|body_state| {
                works.is_none_or(|works| {
                    works.worthwhile(body_state, || self.laid.has(body, spell.id))
                })
            }) {
                felt += 1;
            }
        }
        felt != 0 && felt >= total.div_ceil(2)
    }
}

impl Aiming<'_, '_> {
    /// Visit viable aims in candidate order, stopping when the caller accepts one.
    pub(crate) fn aims(
        &self,
        (spell, breath, monster): (&SpellDefinition, bool, Entity),
        viewed: &Views,
        mut accept: impl FnMut(Aim) -> bool,
    ) -> bool {
        let cast = (spell, breath, monster);
        let range = spell.reach.metres();
        let mut propose = |aim, body| self.worthwhile(cast, std::iter::once(body)) && accept(aim);
        match spell.targeting {
            Targeting::Caster => propose(Aim::Body(monster), monster),
            Targeting::Ally | Targeting::Enemy => {
                let side = if spell.targeting == Targeting::Ally {
                    Stance::Friendly
                } else {
                    Stance::Hostile
                };
                viewed
                    .iter()
                    .filter(|v| v.seen && v.stance == side && v.gap <= range)
                    .any(|v| propose(Aim::Body(v.body), v.body))
            }
            Targeting::Cone | Targeting::Radius => self.areas(cast, viewed, accept),
            Targeting::EnemyGroup => self.groups(cast, viewed, range, accept),
            Targeting::AllEnemies => {
                let foes = || viewed.iter().filter(|v| v.stance == Stance::Hostile);
                foes().any(|v| v.seen && v.gap <= range)
                    && self.worthwhile(cast, foes().map(|v| v.body))
                    && accept(Aim::Ahead)
            }
            _ => false,
        }
    }

    fn areas(
        &self,
        (spell, breath, monster): (&SpellDefinition, bool, Entity),
        viewed: &Views,
        mut accept: impl FnMut(Aim) -> bool,
    ) -> bool {
        let range = spell.reach.metres();
        let radius = (spell.targeting == Targeting::Radius).then(|| {
            let budget = self.budgets.get(monster).map_or(0, |budget| budget.0);
            blast_radius(spell, super::spell::comfortable(budget, spell))
        });
        let from = self.places.of(monster);
        let targets =
            viewed.iter().filter(|v| v.seen && v.stance == Stance::Hostile && v.gap <= range);
        let mut alive = None;
        for View { body: foe, feet: target, .. } in targets {
            let alive = alive.get_or_insert_with(|| {
                self.living
                    .iter()
                    .filter(|(_, vitals)| !vitals.is_dead())
                    .map(|(body, _)| (body, self.places.of(body)))
                    .collect::<Vec<_>>()
            });
            let taken = alive.iter().filter_map(|(body, there)| {
                let hits = match radius {
                    Some(radius) => blast_hits(target, target, radius, there, &self.obstacles),
                    None => {
                        from.gap(there) <= range
                            && in_cone(target - from.eye, there.feet - from.eye)
                    }
                };
                hits.then_some(*body)
            });
            if self.worthwhile((spell, breath, monster), taken) && accept(Aim::Body(foe)) {
                return true;
            }
        }
        false
    }

    fn groups(
        &self,
        (spell, breath, monster): (&SpellDefinition, bool, Entity),
        viewed: &Views,
        range: f32,
        mut accept: impl FnMut(Aim) -> bool,
    ) -> bool {
        let sees_party = self.making_out.contains(monster);
        let group_of = |body: Entity| match self.groups.get(body) {
            Ok((Some(group), _)) => Some((group.0, false)),
            Ok((None, Some(party))) => Some((party.0, true)),
            _ => None,
        };
        let own = group_of(monster).map(|(group, _)| group);
        let mut groups = bevy::ecs::entity::EntityIndexMap::<Vec<_>>::new();
        for foe in viewed.iter().filter(|v| v.stance == Stance::Hostile) {
            let Some((group, party)) = group_of(foe.body) else { continue };
            if Some(group) != own && (!party || sees_party) {
                groups.entry(group).or_default().push(foe);
            }
        }
        groups.into_iter().any(|(_, members)| {
            members.iter().find(|v| v.gap <= range).map(|v| v.body).is_some_and(|first| {
                self.worthwhile((spell, breath, monster), members.into_iter().map(|v| v.body))
                    && accept(Aim::Body(first))
            })
        })
    }
}
