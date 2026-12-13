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
    let mut person =
        commands.spawn((ActorId(id), Npc::from_definition(def), Whereabouts::AsPlaced));
    if let Some(species) = content.species.0.iter().position(|kind| kind.npc == Some(id)) {
        person.insert(Shape(species as u32));
    }
    let person = person.id();
    if let Some(template) = &def.character {
        recruit::companion(commands, person, template, content, rng);
    }
    if def.owns_stock {
        trade::open(commands, person, def, &content.items, average, now, rng);
    }
    person
}
/// The speakers authored into a destination, resolved once while it loads.
#[derive(Debug)]
pub struct LevelSpeakers {
    pub devices: HashMap<usize, Vec<NpcId>>,
    scripts: Vec<Handle<DialogueScript>>,
}

impl LevelSpeakers {
    fn load(
        content: &Catalogs,
        geometry: &crate::content::level::LevelDefinition,
        server: &AssetServer,
        assets: &mut NpcAssets,
    ) -> Self {
        let mut names = HashMap::<_, Vec<_>>::new();
        for (index, npc) in content.npcs.0.iter().enumerate() {
            if npc.voice_script || npc.merchant {
                names
                    .entry(npc.source_name.to_ascii_lowercase())
                    .or_default()
                    .push(NpcId(index as u16));
            }
        }
        let devices: HashMap<_, _> = geometry
            .triggers
            .iter()
            .enumerate()
            .filter_map(|(index, trigger)| {
                let name = trigger.name.strip_prefix('_')?.to_ascii_lowercase();
                Some((index, names.get(&name)?.clone()))
            })
            .collect();

        let ids: BTreeSet<_> = geometry
            .monsters
            .iter()
            .filter_map(|p| content.species[p.species].npc)
            .chain(devices.values().flatten().copied())
            .collect();
        let mut scripts = Vec::new();
        for id in ids {
            let definition = &content.npcs[id];
            let load =
                |name| server.load(crate::content::paths::retail(&definition.script_path(name)));
            scripts.push(assets.scripts.entry(id).or_insert_with(|| load(None)).clone());
            if let Some(name) = story::alias_of(definition.kind) {
                scripts.push(assets.renamed.entry(id).or_insert_with(|| load(Some(name))).clone());
            }
        }
        Self { devices, scripts }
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
            LevelSpeakers::load(content, geometry, server, &mut self.assets)
        });
        prepared.scripts.iter().all(|handle| {
            assert!(
                !matches!(server.get_load_state(handle), Some(bevy::asset::LoadState::Failed(_))),
                "NPC script failed to load"
            );
            self.scripts.contains(handle)
        })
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
    posted: Query<
        (Entity, &Whereabouts, &Shape, Has<GreetsOnArrival>),
        (With<ActorId>, Without<Embodied>),
    >,
    people: People,
    level: Single<(
        Entity,
        &crate::game::world::level::Level,
        &crate::game::world::navigation::LevelNavigation,
        &mut crate::game::world::population::MonsterBodies,
    )>,
    definitions: Res<Assets<crate::content::level::LevelDefinition>>,
    (bodies, server): (Res<Assets<crate::content::monster::MonsterBody>>, Res<AssetServer>),
    content: If<Res<Catalogs>>,
    mut configs: ResMut<Assets<crate::game::world::navigation::WalkerMotionConfig>>,
    mut rng: ResMut<GameRng>,
    mut commands: Commands,
) {
    let (root, played, navigation, mut handles) = level.into_inner();
    let Some(definition) = definitions.get(&played.definition) else { return };
    for (person, whereabouts, &Shape(species), greets) in &posted {
        let Whereabouts::Posted { map, spot } = whereabouts else { continue };
        if *map != played.path || people.member(person).is_some() {
            continue;
        }
        let Some(feet) = definition.spot(spot) else { continue };
        let kind = &content.species.0[species as usize];
        handles
            .0
            .entry(species)
            .or_insert_with(|| server.load(crate::content::paths::monster(&kind.model)));
        let Some(shape) = handles.get(species, &bodies) else { continue };
        let kept = Newborn::rolled((-1, species), (feet, 0.0), (kind, shape), &mut rng);
        kept.spawn(&mut commands, root, None, Some(person), &content, (navigation, &mut configs));
        if greets {
            commands.entity(person).remove::<GreetsOnArrival>();
            commands.trigger(conversation::Begin { actor: person, quote: None, with_held: false });
        }
    }
}
