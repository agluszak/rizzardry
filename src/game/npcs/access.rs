//! Read access to an NPC's current interaction endpoint.
use super::*;
use crate::game::{
    characters::Vitals,
    data::Catalogs,
    party::roster::PartyMember,
    time::GameClock,
    world::{
        ActorPose,
        hostility::{self, Stance},
        level::{InPlay, Level, LevelOwned},
        population::Monster,
    },
};
use bevy::ecs::relationship::RelationshipTarget;
use bevy::ecs::system::SystemParam;

/// The people there are, and where each can be met.
#[derive(SystemParam)]
pub struct NpcActors<'w, 's> {
    persons: Query<'w, 's, (Entity, &'static ActorId, Option<&'static SpokenFor>)>,
    speakers: Query<'w, 's, &'static LevelOwned, With<NpcSpeaker>>,
    people: People<'w, 's>,
    bodies: Query<
        'w,
        's,
        (
            (&'static Vitals, &'static crate::game::characters::Conditions),
            ActorPose,
            &'static LevelOwned,
            &'static crate::game::actors::Level,
        ),
        With<Monster>,
    >,
    allegiances: Query<'w, 's, hostility::Allegiances>,
    groups: Query<'w, 's, &'static hostility::SetStance>,
    members: Query<'w, 's, &'static Vitals, With<PartyMember>>,
    levels: Query<'w, 's, (Entity, &'static Level), With<InPlay>>,
    pub content: If<Res<'w, Catalogs>>,
    clock: Res<'w, GameClock>,
}
impl NpcActors<'_, '_> {
    pub fn level(&self) -> Option<(Entity, &Level)> {
        self.levels.single().ok()
    }
    pub fn now(&self) -> u64 {
        self.clock.ms
    }
    pub fn actor_named(&self, name: &str) -> Option<Entity> {
        self.persons
            .iter()
            .find(|(_, id, _)| self.content.npcs[id.0].source_name.eq_ignore_ascii_case(name))
            .map(|r| r.0)
    }
    pub fn shown(&self, name: &str) -> Option<Entity> {
        self.persons
            .iter()
            .find(|(_, id, _)| self.content.npcs[id.0].display_name.eq_ignore_ascii_case(name))
            .map(|r| r.0)
    }
    pub fn definition(&self, person: Entity) -> Option<&crate::content::npcs::NpcDefinition> {
        self.persons.get(person).ok().map(|r| &self.content.npcs[r.1.0])
    }
    /// The body a person stands in, alive, in the level played.
    pub fn active_body(&self, person: Entity) -> Option<Entity> {
        self.people.body(person).filter(|&body| {
            self.bodies
                .get(body)
                .is_ok_and(|((v, _), _, l, _)| !v.is_dead() && self.levels.contains(l.0))
        })
    }
    pub fn position(&self, body: Entity) -> Option<Vec3> {
        self.bodies.get(body).ok().map(|r| r.1.translation())
    }
    /// The member a person is, while they have a seat in the party.
    pub fn member(&self, person: Entity) -> Option<Entity> {
        self.people.member(person)
    }
    /// Whether someone has a seat in the party.
    pub fn in_party(&self, person: Entity) -> bool {
        self.member(person).is_some()
    }
    pub fn available(&self, person: Entity, factions: &crate::game::factions::Factions) -> bool {
        let (_, _, spoken_for) = self.persons.get(person).expect("a person");
        if let Some(member) = self.member(person) {
            return !self.members.get(member).expect("a member").is_dead();
        }
        // A device in the level played speaks for them.
        let speaks = |device| self.speakers.get(device).is_ok_and(|on| self.levels.contains(on.0));
        if spoken_for.is_some_and(|devices| devices.iter().any(speaks)) {
            return true;
        }
        let Some(body) = self.active_body(person) else { return false };
        hostility::own(
            &self.allegiances.get(body).expect("a body"),
            &self.groups,
            Some(factions),
            Some(&self.content),
        ) != Stance::Hostile
    }
    pub fn turned(&self, person: Entity) -> bool {
        self.active_body(person).is_some_and(|body| {
            let ((_, conditions), ..) = self.bodies.get(body).expect("an active body");
            conditions.has(crate::game::characters::Condition::Turncoat)
        })
    }
    pub fn species_level(&self, person: Entity) -> u32 {
        self.active_body(person)
            .map_or(1, |body| self.bodies.get(body).expect("an active body").3.0.max(1))
    }
}
#[derive(SystemParam)]
pub struct Scripts<'w, 's> {
    names: Query<'w, 's, (&'static ActorId, Option<&'static Alias>)>,
    assets: Res<'w, NpcAssets>,
    scripts: Res<'w, Assets<DialogueScript>>,
}
impl Scripts<'_, '_> {
    pub fn get(&self, actor: Entity) -> Option<&DialogueScript> {
        let (id, alias) = self.names.get(actor).ok()?;
        let handles = if alias.is_some() { &self.assets.renamed } else { &self.assets.scripts };
        self.scripts.get(handles.get(&id.0)?)
    }
}
