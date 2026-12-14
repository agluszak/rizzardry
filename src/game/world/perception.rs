//! Shared, stateless sight checks. Profiles, effects, physical poses and
//! scenery remain authoritative; no second current-visibility table is kept.
use crate::{
    content::characters::{Attribute, Skill, Trait},
    game::{
        actors::Level,
        characters::{Condition, Vitals},
        combat::monster::noticing::{Noticing, notices},
        world::{obstacles::WorldObstacles, population::Monster},
    },
};
use bevy::prelude::*;

#[derive(Clone, Copy)]
pub struct View {
    pub eye: Vec3,
    pub forward: Vec3,
    pub far: f32,
    pub searching: bool,
}
/// How far a monster standing at `feet` is from the party (retail
/// `GetPointDistanceToPlayer`): from its feet to the party's point, less
/// both bodies' radii (its fight radius, the party's 1 m), never below 0.
/// Reach and sight compare against this.
pub fn party_distance(eye: Vec3, monster: &Monster, feet: Vec3) -> f32 {
    (feet.distance(crate::game::party::body::PartyBody::feet_below(eye))
        - monster.body.radius
        - crate::game::party::body::RADIUS)
        .max(0.0)
}

/// Whether the party has a clear line to a monster (retail
/// `GetPlayerToMonsterSightFlags`): within the far clip, nothing solid
/// between the party's eye and the monster's. The party's line of sight,
/// whichever way it faces.
pub fn in_view(
    (eye, far): (Vec3, f32),
    monster: &Monster,
    feet: Vec3,
    obstacles: &WorldObstacles,
) -> bool {
    party_distance(eye, monster, feet) <= far && obstacles.clear(eye, monster.eye(feet))
}

impl View {
    pub fn gap(self, (monster, vitals): (&Monster, &Vitals), feet: Vec3) -> Option<f32> {
        if vitals.is_dead() {
            return None;
        }
        let gap = party_distance(self.eye, monster, feet);
        (gap <= self.far).then_some(gap)
    }

    /// Whether the party makes out a monster ([`notices`]): it hides by its
    /// level and, outside a fight, by its kind's camouflage. Shadow Hound
    /// supplies the full-range override, while blindness, the target's
    /// concealment and solid scenery still apply.
    pub fn sees<'a>(
        self,
        members: impl Iterator<
            Item = (
                &'a crate::game::actors::Traits,
                &'a crate::game::characters::Conditions,
                &'a crate::game::actors::Attributes,
                &'a crate::game::actors::Skills,
            ),
        >,
        shadow_hound: bool,
        (monster, body): (&Monster, &Vitals),
        (level, camouflage): (Level, u8),
        feet: Vec3,
        in_combat: bool,
        obstacles: &WorldObstacles,
    ) -> bool {
        let Some(gap) = self.gap((monster, body), feet) else { return false };
        self.sees_at_gap(
            members,
            shadow_hound,
            monster,
            (level, camouflage),
            feet,
            gap,
            in_combat,
            obstacles,
        )
    }

    pub fn sees_at_gap<'a>(
        self,
        mut members: impl Iterator<
            Item = (
                &'a crate::game::actors::Traits,
                &'a crate::game::characters::Conditions,
                &'a crate::game::actors::Attributes,
                &'a crate::game::actors::Skills,
            ),
        >,
        shadow_hound: bool,
        monster: &Monster,
        (level, camouflage): (Level, u8),
        feet: Vec3,
        gap: f32,
        in_combat: bool,
        obstacles: &WorldObstacles,
    ) -> bool {
        if !obstacles.clear(self.eye, monster.eye(feet)) {
            return false;
        }
        let angle = if shadow_hound {
            0.0
        } else {
            self.forward.with_y(0.0).angle_between((feet - self.eye).with_y(0.0))
        };
        let concealment = if in_combat { 0 } else { u32::from(camouflage) };
        let level = level.0 as i32;
        members.any(|(profile, conditions, attributes, skills)| {
            notices(&Noticing {
                open: !(conditions.has(Condition::Blind)
                    && !profile.has(Trait::EffectiveWhileBlind)),
                line: true,
                senses: attributes[Attribute::Senses] as i32,
                bonus: skills[Skill::Scouting],
                angle,
                gap,
                hider_level: level,
                concealment,
                far: self.far,
                searching: self.searching,
            })
        })
    }
}
