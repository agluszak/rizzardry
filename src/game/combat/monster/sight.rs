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
    /// Whether a monster makes out a body (`docs/rules/monsters.md` section
    /// 5): a member if its eyes make out the party (`MakesOutParty`), a
    /// monster if its eyes make it out, itself always.
    pub fn makes_out(&self, monster: Entity, body: Entity) -> bool {
        match self.members.contains(body) {
            true => self.making_out.contains(monster),
            false => body == monster || self.sees(monster, body),
        }
    }

    /// How far the level lets one see: its far clip.
    pub fn far(&self) -> f32 {
        self.level.view_distance().unwrap_or(0.0)
    }

    /// Whether the party has a clear line to a body within the far clip.
    pub fn in_party_view(&self, body: Entity) -> bool {
        let party = self.places.of(self.party.0);
        party.in_view(&self.places.of(body), self.far(), &self.obstacles)
    }

    fn party_hidden(&self) -> Hidden {
        let (party, roster) = *self.party;
        Hidden::party(
            self.member_levels.iter_many(roster.iter()).flatten(),
            self.laid.bonus(party).concealment,
        )
    }

    fn sees_hidden(&self, watcher: Entity, watched: Entity, hidden: Hidden) -> bool {
        let (a, nature, conditions, can_fight, traits) =
            self.eyes.get(watcher).expect("a body has eyes");
        let open = can_fight
            && (!conditions.has(Condition::Blind) || traits.has(Trait::EffectiveWhileBlind));
        self.places.of(watcher).sees(
            (a[Attribute::Senses] as i32, nature.keen_sight, open),
            (&self.places.of(watched), hidden),
            self.far(),
            &self.obstacles,
        )
    }

    /// Whether a body's eyes make out a monster, which hides by its level.
    pub fn sees(&self, watcher: Entity, watched: Entity) -> bool {
        let level = self.levels.get(watched).expect("a body has a level");
        self.sees_hidden(watcher, watched, Hidden::alone(*level))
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
    for (monster, vitals, made_out, in_view) in &monsters {
        let alive = !vitals.is_dead();
        let now = alive && eyesight.sees_hidden(monster, eyesight.party.0, hidden);
        let mut actor = commands.entity(monster);
        crate::game::actors::mark::<MakesOutParty>(&mut actor, made_out, now);
        crate::game::actors::mark::<InPartyView>(
            &mut actor,
            in_view,
            alive && eyesight.in_party_view(monster),
        );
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
        let gap = self.places.gap(monster, *self.party);
        if self.content.species[body.species].temper.camouflaged || gap > ENGAGEMENT_RANGE {
            return false;
        }
        let feet = self.places.of(monster).feet;
        self.fighting.iter().any(|(hostile, vitals, side)| {
            if hostile == monster || vitals.is_dead() || sides.own(&side) != Stance::Hostile {
                return false;
            }
            let theirs = self.places.gap(hostile, *self.party);
            let between = feet.distance(self.places.of(hostile).feet);
            between + gap < theirs * REINFORCEMENT_SLACK && (gap < theirs || between < theirs)
        })
    }
}
