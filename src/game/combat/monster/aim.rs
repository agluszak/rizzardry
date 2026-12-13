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
}

impl Perception<'_, '_> {
    pub(crate) fn view(&self, monster: Entity, bodies: impl Iterator<Item = Entity>) -> Views {
        let Some(mine) = self.standings.get(monster).ok() else { return Views(Vec::new()) };
        let mine = mine.standing(&self.sides);
        Views(
            bodies
                .filter_map(|body| {
                    let theirs = self.standings.get(body).ok()?;
                    let stance = if body == monster {
                        Stance::Friendly
                    } else {
                        hostility::between(mine, theirs.standing(&self.sides))
                    };
                    Some(View { body, stance, seen: self.eyesight.makes_out(monster, body) })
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
    fn propose(
        &self,
        aims: &mut Vec<Aim>,
        (spell, breath, caster): (&SpellDefinition, bool, Entity),
        at: Aim,
        bodies: impl Iterator<Item = Entity>,
    ) {
        let works = (!breath).then(|| crate::game::hits::definitions::row(spell)).flatten();
        let (mut total, mut felt) = (0usize, 0usize);
        for body in bodies {
            if spell.aimed_at_enemies()
                && body != caster
                && self.neutrals.get(body).is_ok_and(|(side, vitals)| {
                    self.sides.own(&side) == Stance::Neutral && !vitals.is_dead()
                })
            {
                return;
            }
            total += 1;
            if self.bodies.get(body).is_ok_and(|body_state| {
                works
                    .is_none_or(|works| works.worthwhile(body_state, self.laid.has(body, spell.id)))
            }) {
                felt += 1;
            }
        }
        if felt != 0 && felt >= total.div_ceil(2) {
            aims.push(at);
        }
    }
}

impl Aiming<'_, '_> {
    pub(crate) fn aims(
        &self,
        spell: &SpellDefinition,
        breath: bool,
        monster: Entity,
        viewed: &Views,
    ) -> Vec<Aim> {
        let mut aims = Vec::new();
        let range = spell.reach.metres();
        let mut propose = |aim, body| {
            self.propose(&mut aims, (spell, breath, monster), aim, std::iter::once(body));
        };
        match spell.targeting {
            Targeting::Caster => propose(Aim::Body(monster), monster),
            Targeting::Ally | Targeting::Enemy => {
                let side = if spell.targeting == Targeting::Ally {
                    Stance::Friendly
                } else {
                    Stance::Hostile
                };
                let from = self.places.of(monster);
                for View { body, stance, .. } in viewed.iter().filter(|view| view.seen) {
                    if stance == side && from.gap(&self.places.of(body)) <= range {
                        propose(Aim::Body(body), body);
                    }
                }
            }
            Targeting::Cone | Targeting::Radius => {
                self.areas(&mut aims, (spell, breath, monster), viewed);
            }
            Targeting::EnemyGroup => {
                self.groups(&mut aims, (spell, breath, monster), viewed, range);
            }
            Targeting::AllEnemies => {
                let from = self.places.of(monster);
                let mut reachable = false;
                let foes: Vec<_> = viewed
                    .iter()
                    .filter(|view| view.stance == Stance::Hostile)
                    .map(|view| {
                        reachable |= !reachable
                            && view.seen
                            && from.gap(&self.places.of(view.body)) <= range;
                        view.body
                    })
                    .collect();
                if reachable {
                    self.propose(&mut aims, (spell, breath, monster), Aim::Ahead, foes.into_iter());
                }
            }
            _ => {}
        }
        aims
    }

    fn areas(
        &self,
        aims: &mut Vec<Aim>,
        (spell, breath, monster): (&SpellDefinition, bool, Entity),
        viewed: &Views,
    ) {
        let range = spell.reach.metres();
        let budget = self.budgets.get(monster).map_or(0, |budget| budget.0);
        let radius = blast_radius(spell, super::spell::comfortable(budget, spell));
        let from = self.places.of(monster);
        let targets = viewed.iter().filter_map(|view| {
            if !view.seen || view.stance != Stance::Hostile {
                return None;
            }
            let there = self.places.of(view.body);
            (from.gap(&there) <= range).then_some((view.body, there.feet))
        });
        let mut alive = None;
        for (foe, target) in targets {
            let alive = alive.get_or_insert_with(|| {
                self.living
                    .iter()
                    .filter(|(_, vitals)| !vitals.is_dead())
                    .map(|(body, _)| (body, self.places.of(body)))
                    .collect::<Vec<_>>()
            });
            let taken = alive.iter().filter_map(|(body, there)| {
                let hits = match spell.targeting {
                    Targeting::Radius => blast_hits(target, target, radius, there, &self.obstacles),
                    _ => {
                        from.gap(there) <= range
                            && in_cone(target - from.eye, there.feet - from.eye)
                    }
                };
                hits.then_some(*body)
            });
            self.propose(aims, (spell, breath, monster), Aim::Body(foe), taken);
        }
    }

    fn groups(
        &self,
        aims: &mut Vec<Aim>,
        (spell, breath, monster): (&SpellDefinition, bool, Entity),
        viewed: &Views,
        range: f32,
    ) {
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
                groups.entry(group).or_default().push(foe.body);
            }
        }
        let from = self.places.of(monster);
        for (_, members) in groups {
            if let Some(&first) =
                members.iter().find(|&&body| from.gap(&self.places.of(body)) <= range)
            {
                self.propose(aims, (spell, breath, monster), Aim::Body(first), members.into_iter());
            }
        }
    }
}
