//! Whom magic takes in (`docs/rules/casting.md` section 5 and "How this is
//! built"): an area about a place, against a side, answered by
//! [`Reaching`] as it is asked. Who may be taken is what the bodies are: the
//! party's members and the monsters, living (the party, all of it), never a
//! monster magic never targets; in the original's order, the members by
//! seat, then the monsters as they were placed.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use super::reach::{Aim, in_cone};
use crate::content::spells::Shape;
use crate::game::actors::{Place, Places};
use crate::game::characters::Vitals;
use crate::game::combat::{Battle, Combatants};
use crate::game::party::roster::{PartyMember, PartyRoster};
use crate::game::rng::GameRng;
use crate::game::world::hostility::{self, Sides, Stance, Standing, StandingBody};
use crate::game::world::identify::{GroupMember, GroupMembers, Leader};
use crate::game::world::obstacles::WorldObstacles;
use crate::game::world::population::{Monster, Untargetable};

/// What a monster's proposed aim is at.
#[derive(Component, Clone, Copy, Debug)]
pub struct At(pub Aim);

/// Whom an area is against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Against {
    /// Those whose it is stands hostile toward.
    FoesOf,
    /// Those of the side whose it is stands on, itself among them.
    FellowsOf,
    /// Those who stand against this side.
    Opponents(Stance),
    Everyone,
}

impl Against {
    /// Against the other side: a backfire or a reflection.
    pub fn reversed(self) -> Self {
        match self {
            Self::FoesOf => Self::FellowsOf,
            Self::FellowsOf => Self::FoesOf,
            Self::Opponents(Stance::Hostile) => Self::Opponents(Stance::Friendly),
            Self::Opponents(Stance::Friendly) => Self::Opponents(Stance::Hostile),
            other => other,
        }
    }

    /// Whom a side of the table is against, from a caster's side.
    pub fn of(side: crate::content::spells::Side, mine: Option<Stance>) -> Self {
        use crate::content::spells::Side;
        match side {
            Side::Foes => Self::FoesOf,
            Side::Fellows => Self::FellowsOf,
            Side::Opponents => Self::opposing(mine, false),
            Side::Own => Self::opposing(mine, true),
            Side::Everyone => Self::Everyone,
        }
    }

    /// Against the opponents of a side, its own if `backfired`; everyone if
    /// it comes from no side.
    pub fn opposing(side: Option<Stance>, backfired: bool) -> Self {
        match side {
            Some(side) if backfired => Self::Opponents(side).reversed(),
            Some(side) => Self::Opponents(side),
            None => Self::Everyone,
        }
    }
}

/// An area: whom an aim takes in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Area {
    /// The body aimed at and the rest of its group of its side, living,
    /// reached or not: the party for a member, its monster group for a
    /// monster.
    Group(Entity),
    /// Every living body it is against that whose it is reaches.
    Reached { reach: f32 },
    /// Every living body it is against but whose it is, inside the cone from
    /// `origin` toward `spot` (retail `TargetInRangeAndArcs`): its body
    /// within the reach, both bodies' radii taken off and the rest rounded
    /// down, a clear line to its eye, its feet within the arcs.
    Cone { origin: Vec3, spot: Vec3, reach: f32 },
    /// Every living body it is against whose body reaches within the radius
    /// of `spot`, with a clear line from it unless another sight origin is
    /// supplied (retail `CollectMonstersWithinRadius`).
    Blast { spot: Vec3, sight_from: Option<Vec3>, radius: f32 },
}

/// What a cast is aimed about: a body, or none; the spot it stands on or
/// was aimed at; where a blast there has its clear line from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct About {
    pub body: Option<Entity>,
    pub spot: Vec3,
}

impl About {
    /// About a spot, with no body.
    pub fn spot(spot: Vec3) -> Self {
        Self { body: None, spot }
    }
}

/// How far a cast reaches from its caster, and how wide a blast of it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Extent {
    pub reach: f32,
    pub radius: f32,
}

/// Whether a body at `from` reaches one at `to` within `reach`: body to
/// body, along a clear line between their eyes (retail
/// `CharacterActionReachesTarget`, `SourceActionReachesTarget`).
pub fn reaches(from: &Place, to: &Place, reach: f32, obstacles: &WorldObstacles) -> bool {
    from.gap(to) <= reach && obstacles.clear(from.eye, to.eye)
}

/// A blast reaches a body's edge but needs a clear line to its centre.
pub(crate) fn blast_hits(
    spot: Vec3,
    origin: Vec3,
    radius: f32,
    body: &Place,
    obstacles: &WorldObstacles,
) -> bool {
    body.centre.distance(spot) - body.radius <= radius && obstacles.clear(origin, body.centre)
}

/// Who stands where, as magic sees them: whom an area takes in, the foe an
/// aim picks, a group's leader.
#[derive(SystemParam)]
pub struct Reaching<'w, 's> {
    bodies: Query<
        'w,
        's,
        (Entity, &'static Vitals, StandingBody),
        (Or<(With<Monster>, With<PartyMember>)>, Without<Untargetable>),
    >,
    sides: Sides<'w, 's>,
    stands: Query<'w, 's, (StandingBody, Has<Untargetable>)>,
    roster: Single<'w, 's, &'static PartyRoster>,
    monsters: Query<'w, 's, &'static Monster>,
    members: Query<'w, 's, &'static GroupMember>,
    groups: Query<'w, 's, &'static GroupMembers>,
    leaders: Query<'w, 's, &'static Leader>,
    fight: Option<Single<'w, 's, &'static Combatants, With<Battle>>>,
    places: Places<'w, 's>,
    obstacles: WorldObstacles<'w, 's>,
}

impl Reaching<'_, '_> {
    /// Where a body stands.
    pub fn place(&self, body: Entity) -> Place {
        self.places.of(body)
    }

    /// About a body, at its feet.
    pub fn about(&self, body: Entity) -> About {
        let feet = self.place(body).feet;
        About { body: Some(body), spot: feet }
    }

    /// The friend an aim from `whose` takes: the body aimed at, if it is
    /// `whose` or friendly to them, and they reach it.
    pub(super) fn friend(&self, whose: Entity, from: &Place, at: Aim, reach: f32) -> Option<About> {
        let body = at.body()?;
        let (mine, _) = self.stands.get(whose).ok()?;
        let (theirs, never) = self.stands.get(body).ok()?;
        if never {
            return None;
        }
        let there = if body == whose { *from } else { self.place(body) };
        (body == whose
            || (hostility::between(mine.standing(&self.sides), theirs.standing(&self.sides))
                == Stance::Friendly
                && reaches(from, &there, reach, &self.obstacles)))
        .then_some(About { body: Some(body), spot: there.feet })
    }

    /// Another body in the fight a spell gone astray goes at, at random:
    /// the members by seat, then the living monsters in the fight as placed,
    /// never the caster (`PickBackfireTarget`).
    pub fn another(&self, caster: Entity, rng: &mut GameRng) -> Option<Entity> {
        let fighting = self.fight.as_deref().map_or(&[][..], |fight| fight.entities());
        let mut others: Vec<Entity> = self.roster.iter().filter(|&m| m != caster).collect();
        others.extend(self.living(None, Against::Everyone, |body| {
            body != caster && !self.roster.contains(&body) && fighting.contains(&body)
        }));
        (!others.is_empty()).then(|| others[rng.below(others.len() as u32) as usize])
    }

    /// A spot at random within `reach` of `origin` (retail
    /// `ScatterSpellPointTarget`): up to five tries for one that stands on
    /// ground, each stopped short by what is solid in the way; one too far
    /// is drawn back to the reach.
    pub fn scatter(&self, rng: &mut GameRng, origin: Vec3, reach: f32) -> Vec3 {
        let mut spot = origin;
        for _ in 0..5 {
            let across = |rng: &mut GameRng| (rng.below(2001) as f32 - 1000.0) / 1000.0 * reach;
            let (x, z) = (across(rng), across(rng));
            let up = rng.below(1001) as f32 / 1000.0 * reach;
            let mut point = origin + Vec3::new(x, up, z);
            if let Ok((way, distance)) = Dir3::new_and_length(point - origin)
                && let Some(hit) = self.obstacles.first_hit(origin, way, distance)
            {
                point = origin + *way * hit.distance;
            }
            spot = point;
            if let Some(ground) = self.obstacles.ground_below(point, up + reach) {
                spot = ground;
                break;
            }
        }
        if spot.distance(origin) > reach {
            spot = origin + (spot - origin).normalize_or_zero() * reach;
        }
        spot
    }

    /// Whom `shape` about `about` takes in, cast by `caster` to `extent`,
    /// against `against`. The party's shape takes in, besides the party, the
    /// monsters of its own side within the blast's radius and the party's
    /// own of the party (none for a spell with no radius).
    pub fn shaped(
        &self,
        shape: Shape,
        about: About,
        caster: Entity,
        extent: Extent,
        against: Against,
    ) -> Vec<Entity> {
        let whose = Some(caster);
        match shape {
            Shape::One => about.body.into_iter().collect(),
            Shape::Group => about.body.map_or_else(Vec::new, |body| {
                self.takes(Area::Group(body), whose, Against::Everyone)
            }),
            Shape::Cone => {
                let origin = self.place(caster).eye;
                let cone = Area::Cone { origin, spot: about.spot, reach: extent.reach };
                self.takes(cone, whose, against)
            }
            Shape::Blast => {
                let blast =
                    Area::Blast { spot: about.spot, sight_from: None, radius: extent.radius };
                self.takes(blast, whose, against)
            }
            Shape::Reached => self.takes(Area::Reached { reach: extent.reach }, whose, against),
            Shape::Party => {
                let mut taken: Vec<Entity> = self.roster.iter().collect();
                if extent.radius > 0.0 {
                    let at = self.place(caster);
                    let radius = extent.radius + crate::game::party::body::RADIUS;
                    let about = Area::Blast { spot: at.centre, sight_from: Some(at.eye), radius };
                    let allies = self.takes(about, whose, against);
                    taken.extend(allies.into_iter().filter(|ally| !self.roster.contains(ally)));
                }
                taken
            }
        }
    }

    /// The leader of a body's monster group, or the body itself.
    pub fn leader(&self, body: Entity) -> Entity {
        self.members
            .get(body)
            .and_then(|member| self.leaders.get(member.0))
            .ok()
            .map(Leader::member)
            .unwrap_or(body)
    }

    /// The party's members, by seat.
    pub fn party(&self) -> impl Iterator<Item = Entity> + '_ {
        self.roster.iter()
    }

    /// Those living, takable and `against` would take in, by `within`.
    fn living(
        &self,
        whose: Option<Entity>,
        against: Against,
        within: impl Fn(Entity) -> bool,
    ) -> Vec<Entity> {
        let mine = whose
            .and_then(|whose| self.stands.get(whose).ok())
            .map(|(mine, never)| (mine.standing(&self.sides), never));
        let takes = |body, theirs: Standing| match (against, mine) {
            (Against::Everyone, _) => true,
            (Against::Opponents(side), _) => side.opposes(theirs.stance),
            (Against::FoesOf, Some((mine, false))) => {
                hostility::between(mine, theirs) == Stance::Hostile
            }
            (Against::FellowsOf, Some((mine, _))) => {
                Some(body) == whose || mine.stance == theirs.stance
            }
            _ => false,
        };
        let mut taken: Vec<_> = self
            .bodies
            .iter()
            .filter(|(body, vitals, theirs)| {
                !vitals.is_dead() && within(*body) && takes(*body, theirs.standing(&self.sides))
            })
            .map(|(body, ..)| body)
            .collect();
        taken.sort_by_cached_key(|&body| self.order_of(body));
        taken
    }

    /// Where a body stands among those magic takes.
    fn order_of(&self, body: Entity) -> (u8, i64, Entity) {
        match self.roster.get_index_of(&body) {
            Some(seat) => (0, seat as i64, body),
            None => (
                1,
                self.monsters.get(body).ok().and_then(|m| m.placement).map_or(i64::MAX, i64::from),
                body,
            ),
        }
    }

    /// The foe an aim from `whose` picks among the living foes it reaches:
    /// the one aimed at, or for an automatic aim the one nearest its heading,
    /// the nearer of equals.
    pub(super) fn foe(&self, whose: Entity, from: &Place, at: Aim, reach: f32) -> Option<About> {
        let (mine, false) = self.stands.get(whose).ok()? else { return None };
        let mine = mine.standing(&self.sides);
        let candidate = |(body, vitals, theirs): (
            Entity,
            &Vitals,
            crate::game::world::hostility::StandingBodyItem<'_, '_>,
        )| {
            if body == whose
                || vitals.is_dead()
                || hostility::between(mine, theirs.standing(&self.sides)) != Stance::Hostile
            {
                return None;
            }
            let there = self.place(body);
            let gap = from.gap(&there);
            (gap <= reach && self.obstacles.clear(from.eye, there.eye))
                .then_some((body, there.feet, gap))
        };
        let (body, spot, _) = match at {
            Aim::Ahead => super::reach::ahead_candidate(
                from.eye,
                from.forward(),
                f32::INFINITY,
                self.bodies.iter().filter_map(candidate),
                |body| self.order_of(body),
            )?,
            _ => candidate(self.bodies.get(at.body()?).ok()?)?,
        };
        Some(About { body: Some(body), spot })
    }

    /// Whom `area`, `whose` it is, takes in, against `against`.
    pub fn takes(&self, area: Area, whose: Option<Entity>, against: Against) -> Vec<Entity> {
        match area {
            Area::Group(first) => {
                let side = self.stands.get(first).ok().map(|(s, _)| s.stance(&self.sides));
                let party = self.roster.contains(&first);
                let group = (!party)
                    .then(|| self.members.get(first).and_then(|m| self.groups.get(m.0)).ok())
                    .flatten();
                let mut mates: Vec<_> = self
                    .roster
                    .iter()
                    .filter(|_| party)
                    .chain(group.into_iter().flat_map(GroupMembers::iter))
                    .filter(|&mate| {
                        mate != first
                            && self.bodies.get(mate).is_ok_and(|(_, vitals, s)| {
                                !vitals.is_dead() && Some(s.stance(&self.sides)) == side
                            })
                    })
                    .collect();
                if !party {
                    mates.sort_by_cached_key(|&mate| self.order_of(mate));
                }
                mates.insert(0, first);
                mates
            }
            Area::Reached { reach } => {
                let Some(caster) = whose else { return Vec::new() };
                let from = self.place(caster);
                self.living(whose, against, |body| {
                    body == caster || reaches(&from, &self.place(body), reach, &self.obstacles)
                })
            }
            Area::Cone { origin, spot, reach } => {
                let apex = whose.map_or(0.0, |whose| self.place(whose).radius);
                self.living(whose, against, |body| {
                    let there = self.place(body);
                    Some(body) != whose
                        && (there.centre.distance(origin) - there.radius - apex).floor() <= reach
                        && self.obstacles.clear(origin, there.eye)
                        && in_cone(spot - origin, there.feet - origin)
                })
            }
            Area::Blast { spot, sight_from, radius } if radius > 0.0 => {
                self.living(whose, against, |body| {
                    blast_hits(
                        spot,
                        sight_from.unwrap_or(spot),
                        radius,
                        &self.place(body),
                        &self.obstacles,
                    )
                })
            }
            Area::Blast { .. } => Vec::new(),
        }
    }
}
