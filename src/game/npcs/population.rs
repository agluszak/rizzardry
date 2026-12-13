use super::*;
use crate::{
    content::npcs::*,
    game::{
        characters::Calling,
        data::Catalogs,
        party::roster::{Party, PartyRoster},
        rng::GameRng,
        time::GameClock,
        world::{
            level::{Destination, Entry},
            population::Newborn,
        },
    },
};
use bevy::ecs::system::SystemParam;
use std::collections::{BTreeSet, HashMap, HashSet};

pub(super) fn initialize(
    content: If<Res<Catalogs>>,
    peopled: Option<Res<Peopled>>,
    mut commands: Commands,
    mut rng: ResMut<GameRng>,
    clock: Res<GameClock>,
    party: Option<Single<&PartyRoster, With<Party>>>,
    characters: Query<&Calling>,
    destination: Single<&Destination>,
) {
    if peopled.is_some() {
        return;
    }
    let average = match &destination.entry {
        Entry::NewGame(drafts) => crate::game::party::average_level(
            characters.iter_many(drafts).matched().map(Calling::level),
        ),
        Entry::Travel => crate::game::party::average_level(
            party
                .expect("a party travels")
                .iter()
                .map(|e| characters.get(e).expect("a member"))
                .map(Calling::level),
        ),
    };
    for (index, _) in content.npcs.0.iter().enumerate().filter(|(_, d)| !d.monster_bound) {
        spawn_record(&mut commands, NpcId(index as u16), &content, average, clock.ms, &mut rng);
    }
    commands.insert_resource(Peopled);
}
/// A person is made: how they regard the party, the species their body is
/// of, the character they are in the party if they can join it, and their
/// stock if they keep one.
pub(super) fn spawn_record(
    commands: &mut Commands,
    id: NpcId,
    content: &Catalogs,
    average: u32,
    now: u64,
    rng: &mut GameRng,
) -> Entity {
    let def = &content.npcs[id];
    let person =
        commands.spawn((ActorId(id), Npc::from_definition(def), Whereabouts::AsPlaced)).id();
    if let Some(template) = &def.character {
        recruit::companion(commands, person, template, content);
    }
    if def.owns_stock {
        trade::open(commands, person, def, &content.items, average, now, rng);
    }
    person
}
/// The speakers a destination needs, by device.
#[derive(Debug)]
pub struct LevelSpeakers {
    pub devices: HashMap<usize, Vec<NpcId>>,
    scripts: Vec<Handle<DialogueScript>>,
}

impl LevelSpeakers {
    fn new(content: &Catalogs, geometry: &crate::content::level::LevelDefinition) -> Self {
        let devices: HashMap<_, Vec<_>> = geometry
            .triggers
            .iter()
            .enumerate()
            .filter_map(|(index, trigger)| {
                let name = trigger.name.strip_prefix('_')?;
                let ids: Vec<_> = content
                    .npcs
                    .0
                    .iter()
                    .enumerate()
                    .filter(|(_, npc)| {
                        (npc.voice_script || npc.merchant)
                            && npc.source_name.eq_ignore_ascii_case(name)
                    })
                    .map(|(index, _)| NpcId(index as u16))
                    .collect();
                (!ids.is_empty()).then_some((index, ids))
            })
            .collect();
        Self { devices, scripts: Vec::new() }
    }
}

#[derive(SystemParam)]
pub struct NpcPopulation<'w, 's> {
    peopled: Option<Res<'w, Peopled>>,
    persons: Query<'w, 's, (Entity, &'static ActorId, &'static Whereabouts)>,
    people: People<'w, 's>,
    assets: ResMut<'w, NpcAssets>,
    scripts: Res<'w, Assets<DialogueScript>>,
    roster: Option<Single<'w, 's, &'static PartyRoster, With<Party>>>,
    characters: Query<'w, 's, &'static Calling>,
    clock: Res<'w, GameClock>,
}
impl NpcPopulation<'_, '_> {
    pub fn average_level(&self) -> u32 {
        crate::game::party::average_level(
            self.roster
                .iter()
                .flat_map(|r| r.iter())
                .map(|e| self.characters.get(e).expect("a member"))
                .map(Calling::level),
        )
    }
    pub fn prepare(
        &mut self,
        content: &Catalogs,
        geometry: &crate::content::level::LevelDefinition,
        server: &AssetServer,
        prepared: &mut Option<LevelSpeakers>,
    ) -> bool {
        if self.peopled.is_none() {
            return false;
        }
        let prepared = prepared.get_or_insert_with(|| {
            let mut speakers = LevelSpeakers::new(content, geometry);
            let scripts: BTreeSet<_> = geometry
                .monsters
                .iter()
                .filter_map(|placement| content.species[placement.species].npc)
                .chain(speakers.devices.values().flatten().copied())
                .collect();
            for id in scripts {
                let definition = &content.npcs[id];
                let load = |name| {
                    server.load(crate::content::paths::retail(&definition.script_path(name)))
                };
                speakers
                    .scripts
                    .push(self.assets.scripts.entry(id).or_insert_with(|| load(None)).clone());
                if let Some(name) = story::alias_of(definition.kind) {
                    speakers.scripts.push(
                        self.assets.renamed.entry(id).or_insert_with(|| load(Some(name))).clone(),
                    );
                }
            }
            speakers
        });
        let mut ready = true;
        for handle in &prepared.scripts {
            assert!(
                !matches!(server.get_load_state(handle), Some(bevy::asset::LoadState::Failed(_))),
                "NPC script failed to load"
            );
            ready &= self.scripts.contains(handle);
        }
        ready
    }

    /// Find a device's person among those already present or just placed.
    pub(crate) fn speaker(
        &self,
        ids: &[NpcId],
        placed: &[(NpcId, Entity)],
    ) -> Option<super::NpcSpeaker> {
        self.persons
            .iter()
            .find_map(|(person, id, _)| ids.contains(&id.0).then_some(person))
            .or_else(|| placed.iter().find_map(|(id, entity)| ids.contains(id).then_some(*entity)))
            .map(super::NpcSpeaker)
    }

    pub fn place(
        &mut self,
        commands: &mut Commands,
        id: NpcId,
        average: u32,
        content: &Catalogs,
        placed: &mut HashSet<Entity>,
        rng: &mut GameRng,
    ) -> Option<Entity> {
        // One with a name of their own is the one person of that id; one
        // of a level's placed monsters is made with it.
        let person = if content.npcs[id].monster_bound {
            spawn_record(commands, id, content, average, self.clock.ms, rng)
        } else {
            let (person, _, whereabouts) =
                self.persons.iter().find(|(_, actor, _)| actor.0 == id)?;
            // One the story has stood elsewhere, taken or killed, one who
            // stands in another level, and one in the party do not stand
            // where a level placed them.
            if *whereabouts != Whereabouts::AsPlaced
                || self.people.body(person).is_some()
                || self.people.member(person).is_some()
            {
                return None;
            }
            person
        };
        placed.insert(person).then_some(person)
    }
}

/// One the story has greet the party, who was not there to do it: they do
/// as they take their place.
#[derive(Component, Clone, Copy, Debug)]
pub struct GreetsOnArrival;

/// Someone the story has stood in the level the party is in takes their
/// place there (retail `RestoreNpcMonster`): a body of the species that is
/// theirs, at the spot named, once that body is loaded.
pub(super) fn station(
    posted: Query<(Entity, &ActorId, &Whereabouts, Has<GreetsOnArrival>), Without<Embodied>>,
    people: People,
    level: Single<
        (
            Entity,
            &crate::game::world::navigation::LevelNavigation,
            &mut crate::game::world::population::MonsterBodies,
        ),
        With<crate::game::world::level::InPlay>,
    >,
    played: crate::game::world::level::PlayedLevel,
    (bodies, server): (Res<Assets<crate::content::monster::MonsterBody>>, Res<AssetServer>),
    content: If<Res<Catalogs>>,
    mut configs: ResMut<Assets<crate::game::world::navigation::WalkerMotionConfig>>,
    mut rng: ResMut<GameRng>,
    mut commands: Commands,
) {
    let (root, navigation, mut handles) = level.into_inner();
    let (Some(path), Some(definition)) = (played.path(), played.definition()) else { return };
    for (person, &ActorId(id), whereabouts, greets) in &posted {
        let Whereabouts::Posted { map, spot } = whereabouts else { continue };
        if map != path || people.member(person).is_some() {
            continue;
        }
        let Some(feet) = definition.spot(spot) else { continue };
        let Some((species, kind)) = content.species.for_npc(id) else { continue };
        handles.request(species, kind, &server);
        let Some(shape) = handles.get(species, &bodies) else { continue };
        let kept = Newborn::rolled(species, (feet, 0.0), (kind, shape), &mut rng);
        kept.spawn(&mut commands, root, None, Some(person), &content, (navigation, &mut configs));
        if greets {
            commands.entity(person).remove::<GreetsOnArrival>();
            commands.trigger(conversation::Begin { actor: person, quote: None, with_held: false });
        }
    }
}
