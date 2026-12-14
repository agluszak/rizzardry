//! What a monster makes out (`docs/rules/monsters.md` sections 2 and 4):
//! who sees whom ([`Eyesight`]), and what each monster makes out, kept on
//! it as markers.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use crate::content::characters::{Attribute, Trait};
use crate::game::actors::{Attributes, CanFight, Hidden, Laid, Level, Nature, Places, Traits};
use crate::game::characters::{Condition, Conditions, Vitals};
use crate::game::party::roster::{Party, PartyRoster};
use crate::game::world::hostility::{Allegiances, Sides, Stance};
use crate::game::world::level::PlayedLevel;
use crate::game::world::obstacles::WorldObstacles;
use crate::game::world::population::Monster;

/// How far from the party a group still takes part (retail's 50 m).
pub const ENGAGEMENT_RANGE: f32 = 50.0;

/// How much longer the way round by a member may be than the straight line
/// from the party to a hostile.
const REINFORCEMENT_SLACK: f32 = 1.15;

/// Who sees whom in the played level: a watcher's eyes, where both stand,
/// how hard the watched is to make out, the far clip and what stands
/// between.
#[derive(SystemParam)]
pub struct Eyesight<'w, 's> {
    eyes: Query<
        'w,
        's,
        (&'static Attributes, &'static Nature, &'static Conditions, Has<CanFight>, &'static Traits),
    >,
    member_levels: Query<'w, 's, &'static Level, With<CanFight>>,
    laid: Laid<'w, 's>,
    levels: Query<'w, 's, &'static Level>,
    party: Single<'w, 's, (Entity, &'static PartyRoster), With<Party>>,
    places: Places<'w, 's>,
    obstacles: WorldObstacles<'w, 's>,
    level: PlayedLevel<'w, 's>,
    members: Query<'w, 's, (), With<crate::game::party::roster::PartyMember>>,
    making_out: Query<'w, 's, (), With<MakesOutParty>>,
}

impl Eyesight<'_, '_> {
    pub fn sees(&self, watcher: Entity, watched: Entity) -> bool {
        self.sees_at(
            watcher,
            &self.places.of(watcher),
            watched,
            &self.places.of(watched),
            self.far(),
        )
    }

    fn sees_at(
        &self,
        watcher: Entity,
        from: &crate::game::actors::Place,
        watched: Entity,
        to: &crate::game::actors::Place,
        far: f32,
    ) -> bool {
        let level = *self.levels.get(watched).expect("a body has a level");
        self.sees_hidden(watcher, from, to, Hidden::alone(level), far)
    }

    pub fn makes_out(&self, watcher: Entity, watched: Entity) -> bool {
        if self.members.contains(watched) {
            self.sees_party(watcher)
        } else {
            watched == watcher || self.sees(watcher, watched)
        }
    }

    /// Whether a monster makes out a body (`docs/rules/monsters.md` section
    /// 5): a member if its eyes make out the party (`MakesOutParty`), a
    /// monster if its eyes make it out, itself always.
    pub fn makes_out_at(
        &self,
        monster: Entity,
        from: &crate::game::actors::Place,
        body: Entity,
        to: &crate::game::actors::Place,
        far: f32,
        sees_party: bool,
    ) -> bool {
        if self.members.contains(body) {
            return sees_party;
        }
        body == monster || self.sees_at(monster, from, body, to, far)
    }

    pub fn sees_party(&self, monster: Entity) -> bool {
        self.making_out.contains(monster)
    }

    /// How far the level lets one see: its far clip.
    pub fn far(&self) -> f32 {
        self.level.view_distance().unwrap_or(0.0)
    }

    fn party_hidden(&self) -> Hidden {
        let (party, roster) = *self.party;
        Hidden::party(
            self.member_levels.iter_many(roster.iter()).flatten(),
            self.laid.bonus(party).concealment,
        )
    }

    fn sees_hidden(
        &self,
        watcher: Entity,
        from: &crate::game::actors::Place,
        to: &crate::game::actors::Place,
        hidden: Hidden,
        far: f32,
    ) -> bool {
        let (a, nature, conditions, can_fight, traits) =
            self.eyes.get(watcher).expect("a body has eyes");
        let open = can_fight
            && (!conditions.has(Condition::Blind) || traits.has(Trait::EffectiveWhileBlind));
        from.sees(
            (a[Attribute::Senses] as i32, nature.keen_sight, open),
            (to, hidden),
            far,
            &self.obstacles,
        )
    }
}

/// Its eyes make out the party (section 2).
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct MakesOutParty;

/// The party has a clear line to it within the far clip.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct InPartyView;

/// What each living monster makes out of the party, and whether the party
/// has it in view, follow where they stand.
pub fn look(
    monsters: Query<(Entity, &Vitals, Has<MakesOutParty>, Has<InPartyView>), With<Monster>>,
    eyesight: Eyesight,
    mut commands: Commands,
) {
    let hidden = eyesight.party_hidden();
    let party = eyesight.places.of(eyesight.party.0);
    let far = eyesight.far();
    for (monster, vitals, made_out, in_view) in &monsters {
        let (now, visible) = if vitals.is_dead() {
            (false, false)
        } else {
            let there = eyesight.places.of(monster);
            (
                eyesight.sees_hidden(monster, &there, &party, hidden, far),
                party.in_view(&there, far, &eyesight.obstacles),
            )
        };
        let mut actor = commands.entity(monster);
        crate::game::actors::mark::<MakesOutParty>(&mut actor, made_out, now);
        crate::game::actors::mark::<InPartyView>(&mut actor, in_view, visible);
    }
}

/// A visible, non-camouflaged monster can reinforce if it is near the party
/// and lies on a short detour toward a hostile combatant the party can see
/// (retail `MonsterGroupHasReinforcement`). Only engagement and round end need this.
#[derive(SystemParam)]
pub(in crate::game::combat) struct Reinforcement<'w, 's> {
    monsters: Query<'w, 's, &'static Monster, With<InPartyView>>,
    fighting: Query<
        'w,
        's,
        (Entity, &'static Vitals, Allegiances),
        (With<InPartyView>, With<crate::game::combat::Combatant>),
    >,
    party: Single<'w, 's, Entity, With<Party>>,
    places: Places<'w, 's>,
    content: Res<'w, crate::game::data::Catalogs>,
}

impl Reinforcement<'_, '_> {
    pub fn contains(&self, monster: Entity, sides: &Sides) -> bool {
        let Ok(body) = self.monsters.get(monster) else { return false };
        let place = self.places.of(monster);
        let party = self.places.of(*self.party);
        let gap = place.gap(&party);
        if self.content.species[body.species].temper.camouflaged || gap > ENGAGEMENT_RANGE {
            return false;
        }
        self.fighting.iter().any(|(hostile, vitals, side)| {
            if hostile == monster || vitals.is_dead() || sides.own(&side) != Stance::Hostile {
                return false;
            }
            let hostile = self.places.of(hostile);
            let theirs = hostile.gap(&party);
            let between = place.feet.distance(hostile.feet);
            between + gap < theirs * REINFORCEMENT_SLACK && (gap < theirs || between < theirs)
        })
    }
}
