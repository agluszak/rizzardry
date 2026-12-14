//! The active level: one root entity owning everything level-specific.
//!
//! The root carries [`Level`]; its geometry, collider and navigation are
//! built under it as their assets load. A level the party leaves is set
//! aside, not unloaded: it and everything it holds stay as they were, taking
//! no part in anything, until the party comes back and it wakes. The party is
//! not level-owned and survives travel.

use avian3d::prelude::*;
use bevy::ecs::entity_disabling::Disabled;
use bevy::ecs::resource::IsResource;
use bevy::prelude::*;

use bevy::asset::{LoadState, UntypedAssetId};
use bevy::ecs::system::SystemParam;

use super::population::MonsterBodies;
use super::triggers::spawn_devices;
use super::{navigation, population};
use crate::content::items::LootTables;
use crate::content::level::LevelDefinition;
use crate::content::levels::LevelInfo;
use crate::content::monster::MonsterBody;
use crate::content::ui::TextTable;
use crate::game::automap::MapNotes;
use crate::game::combat::Battle;
use crate::game::data::Catalogs;
use crate::game::party::body::{PartyPlacement, PartyStart};
use crate::game::party::roster::Party;
use crate::game::rng::GameRng;
use crate::game::time::GameClock;

/// The level root owns the same assets from preparation through play.
#[derive(Component, Debug, Clone)]
#[require(Transform, MonsterBodies, super::navigation::LevelNavigation)]
pub struct Level {
    /// The retail path of its `.pvl`, which identifies it.
    pub path: String,
    pub definition: Handle<LevelDefinition>,
    pub(crate) info: Option<&'static LevelInfo>,
    /// The messages its triggers show.
    pub messages: Option<Handle<TextTable>>,
}

impl Level {
    /// The level at a retail `.pvl` path, with its gameplay prerequisites.
    pub fn load(path: &str, assets: &AssetServer) -> Self {
        Self::from_path(path.to_owned(), LevelInfo::for_path(path), assets)
    }

    fn from_path(path: String, info: Option<&'static LevelInfo>, assets: &AssetServer) -> Self {
        let definition = assets.load(crate::content::paths::retail(&path));
        Self {
            path,
            info,
            definition,
            messages: info
                .map(|info| assets.load(crate::content::paths::level_messages(info.folder))),
        }
    }
}

/// A test level already in play, without navmeshes or messages.
#[cfg(test)]
impl Level {
    pub fn test(definition: Handle<LevelDefinition>) -> impl Bundle {
        (Level { path: "test".into(), definition, messages: None, info: None }, InPlay)
    }
}

/// The level the party is in: a resource, so only one level is ever played,
/// on its root. Entering a level moves it there from the level left.
#[derive(Resource, Debug, Default)]
pub struct InPlay;

/// Belongs to a level for its lifetime: its local monsters, items, groups,
/// props, devices and navigation. This, not the transform hierarchy, is what
/// persistence, damage and pickup mean by "in the level"; despawning the
/// level despawns them. Spatial parts keep their own `ChildOf`.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
#[relationship(relationship_target = LevelEntities)]
pub struct LevelOwned(pub Entity);

/// What a level owns, maintained by Bevy from [`LevelOwned`].
#[derive(Component, Debug, Default)]
#[relationship_target(relationship = LevelOwned, linked_spawn)]
pub struct LevelEntities(Vec<Entity>);

impl LevelEntities {
    pub fn entities(&self) -> &[Entity] {
        &self.0
    }
}

/// The party is being asked whether to leave for another level's entrance;
/// it waits until the player answers (retail `RequestLevelTransition`).
#[derive(Component, Debug, Clone)]
#[component(immutable)]
pub struct TravelQuestion {
    pub entrance: std::sync::Arc<str>,
}

/// Replace the one pending question. The new identity rejects answers from
/// the dismissed dialog, including two asks before presentation has run.
pub fn ask_travel(
    world: &mut World,
    level: Entity,
    entrance: std::sync::Arc<str>,
) -> Option<Entity> {
    world.get::<InPlay>(level)?;
    let pending = world.get::<LevelEntities>(level).and_then(|owned| {
        owned
            .entities()
            .iter()
            .copied()
            .find(|&entity| world.get::<TravelQuestion>(entity).is_some())
    });
    if let Some(question) = pending {
        world.despawn(question);
    }
    Some(world.spawn((TravelQuestion { entrance }, LevelOwned(level))).id())
}

/// An answer addresses the particular question that was displayed. It cannot
/// answer a replacement question or a question from a departed level.
#[derive(Message, Debug, Clone, Copy)]
pub struct TravelAnswer {
    pub question: Entity,
    pub accept: bool,
}

/// Leave the level for one of another level's entrances, e.g. `MO201`.
#[derive(Message, Debug, Clone)]
pub struct Travel {
    pub entrance: std::sync::Arc<str>,
}

/// Accept travel: from here until the destination commits or fails, the
/// level being left is suspended, not snapshotted. Its questions close and
/// the party's movement intent clears; activation owns the departure.
pub fn travel(
    mut commands: Commands,
    mut requests: MessageReader<Travel>,
    entering: Query<(), With<Destination>>,
    mut answers: MessageReader<TravelAnswer>,
    questions: Query<(Entity, &TravelQuestion, &LevelOwned)>,
    active: Option<Single<Entity, With<InPlay>>>,
    assets: Res<AssetServer>,
    battle: Option<Res<Battle>>,
    camp: Option<Res<crate::game::camp::Camp>>,
    mut movement: Query<&mut crate::game::party::body::PartyMovement>,
) {
    let mut entrance = requests.read().last().map(|request| &request.entrance);
    let mut answered = None;
    for answer in answers.read() {
        // Only one question is allowed at a time; the first valid answer spends it.
        if answered.is_none()
            && let Ok((entity, question, owner)) = questions.get(answer.question)
            && active.as_deref() == Some(&owner.0)
        {
            answered = Some(entity);
            if answer.accept && battle.is_none() {
                entrance = Some(&question.entrance);
            }
            commands.entity(entity).despawn();
        }
    }
    let Some(entrance) = entrance else { return };
    if battle.is_some() || camp.is_some() || !entering.is_empty() {
        warn!("travel to {entrance} refused: the party is occupied");
        return;
    }
    let Some(info) = LevelInfo::for_entrance(entrance) else {
        warn!("no level has entrance {entrance}");
        return;
    };
    for (question, ..) in &questions {
        if Some(question) != answered {
            commands.entity(question).despawn();
        }
    }
    for mut movement in &mut movement {
        movement.set_if_neq(default());
    }
    let path = info.path();
    let start = PartyStart { entrance: Some(entrance.clone()), ..default() };
    let name = Name::new(path.clone());
    commands.spawn((
        name,
        Destination::new(Level::from_path(path, Some(info), &assets), start, Entry::Travel),
    ));
}

/// On a level root: the party has left it. It and everything it has
/// ([`super::aside`]) are [`Disabled`] until the party returns, so no query
/// sees them, and nothing in them runs, ages or is drawn.
#[derive(Component, Debug, Clone, Copy)]
pub struct SetAside {
    /// The game time, in milliseconds, at which the party left.
    pub at_ms: u64,
}

/// A level set aside has woken: the party is back. Whatever time owes a level
/// that was away, from how long that was, is for the rules that care to react
/// to.
#[derive(EntityEvent, Debug, Clone, Copy)]
pub struct Woke {
    #[event_target]
    pub level: Entity,
    pub away_ms: u64,
}

impl Woke {
    /// Complete aging intervals missed while this level was away.
    pub fn aging_ticks(&self) -> u32 {
        (self.away_ms / crate::game::time::AGING_TICK_MS) as u32
    }
}

/// Setting levels aside: the root is disabled and woken, and what a level
/// owns and its props' parts go with it.
pub fn setting_aside(app: &mut App) {
    super::aside::follows::<LevelOwned>(app);
    super::aside::follows::<ChildOf>(app);
    app.add_observer(set_aside).add_observer(wake);
}

/// The party leaves a level: it is set aside, and all it has with it
/// ([`super::aside`]).
fn set_aside(add: On<Add<SetAside>>, mut commands: Commands) {
    commands.entity(add.entity).insert(Disabled);
}

/// The party returns to a level set aside: it and all it has are back, and
/// it is told how long it was away.
fn wake(
    remove: On<Remove<SetAside>>,
    aside: Query<&SetAside, Allow<Disabled>>,
    clock: Res<GameClock>,
    mut commands: Commands,
) -> Result {
    let away_ms = clock.ms - aside.get(remove.entity)?.at_ms;
    commands.entity(remove.entity).remove::<Disabled>();
    commands.trigger(Woke { level: remove.entity, away_ms });
    Ok(())
}

/// An accepted level entry being prepared (retail's please-wait load). While
/// one exists, gameplay and physics are suspended; the level being left, if
/// any, stays intact. It loads until its gameplay prerequisites exist
/// (geometry and collision, the shared databases, its monsters' bodies, its
/// navmeshes); then [`activate_level`] commits the entry in one step and
/// makes it the [`Level`]. If any of them fails, the entry is discarded and
/// play resumes where it was. Its sky and other visuals load on their own
/// once it is played.
#[derive(Component, Debug)]
pub struct Destination {
    pub start: PartyStart,
    pub entry: Entry,
    speakers: Option<crate::game::npcs::LevelSpeakers>,
}

impl Destination {
    pub fn new(level: Level, start: PartyStart, entry: Entry) -> (Level, Self) {
        (level, Destination { start, entry, speakers: None })
    }
}

/// Why a level is entered. Retail also restores saved games, whose entry
/// effects differ; Rizzardry cannot save yet.
#[derive(Debug)]
pub enum Entry {
    /// A new campaign: the accepted party, which joins only when the level
    /// commits, so a failed first load leaves no campaign behind.
    /// The drafts of the characters made, who join the party.
    NewGame(Vec<Entity>),
    /// The party travels on from the level it is in.
    Travel,
}

/// The level being played, and its geometry.
#[derive(SystemParam)]
pub struct PlayedLevel<'w, 's> {
    played: Option<Single<'w, 's, (Entity, &'static Level), With<InPlay>>>,
    levels: Query<'w, 's, &'static Level>,
    definitions: Res<'w, Assets<LevelDefinition>>,
}

impl PlayedLevel<'_, '_> {
    pub fn entity(&self) -> Option<Entity> {
        self.played.as_deref().map(|&(entity, _)| entity)
    }

    pub fn definition(&self) -> Option<&LevelDefinition> {
        self.definitions.get(&self.played.as_deref()?.1.definition)
    }

    /// A level's definition, by the level.
    pub fn of(&self, level: Entity) -> Option<&LevelDefinition> {
        self.definitions.get(&self.levels.get(level).ok()?.definition)
    }

    pub fn path(&self) -> Option<&str> {
        self.played.as_deref().map(|(_, level)| level.path.as_str())
    }

    pub fn spot(&self, name: &str) -> Option<Vec3> {
        self.definition()?.spot(name)
    }

    pub fn view_distance(&self) -> Option<f32> {
        self.definition().map(LevelDefinition::view_distance)
    }
}

/// Run condition: a level is being played, not suspended by an entry in
/// preparation.
pub fn level_active(played: Option<Res<InPlay>>, entering: Query<(), With<Destination>>) -> bool {
    played.is_some() && entering.is_empty()
}

/// Physics stands still while an entry is prepared, like the rest of
/// gameplay (whose systems [`level_active`] gates).
pub fn suspend_physics_for_entry(_: On<Add<Destination>>, mut time: ResMut<Time<Physics>>) {
    time.pause();
}

/// Physics resumes once no entry is being prepared.
pub fn resume_physics_after_entry(
    _: On<Remove<Destination>>,
    entering: Query<(), With<Destination>>,
    mut time: ResMut<Time<Physics>>,
) {
    // The entry going away still counts while it is removed.
    if entering.iter().nth(1).is_none() {
        time.unpause();
    }
}

/// A level has become active, with the party in it.
#[derive(Message, Debug, Clone, Copy)]
pub struct LevelReady;

/// Build the level's playable world under its root: its collider, its props
/// (moving parts and their colliders), its trigger state and map notes. What
/// it looks like is presentation's to attach.
fn build_world(
    commands: &mut Commands,
    root: Entity,
    geometry: &LevelDefinition,
    tables: &LootTables,
    info: Option<&'static LevelInfo>,
    speaker: impl Fn(usize) -> Option<crate::game::npcs::NpcSpeaker>,
) {
    spawn_devices(commands, root, geometry, tables, info, speaker);
    let collider = super::props::trimesh(&geometry.collision, TrimeshFlags::FIX_INTERNAL_EDGES)
        .expect("a level's collision builds");
    commands.entity(root).insert((
        RigidBody::Static,
        collider,
        super::obstacles::scenery(),
        MapNotes::default(),
    ));
    info!(
        "level built: {} props, {} collision triangles",
        geometry.props.len(),
        geometry.collision.triangles.len()
    );
}

/// The databases every level's gameplay needs.
#[derive(SystemParam)]
pub struct SharedData<'w> {
    catalogs: Option<Res<'w, Catalogs>>,
    bodies: Res<'w, Assets<MonsterBody>>,
    motion_configs: ResMut<'w, Assets<navigation::WalkerMotionConfig>>,
}

/// Commit an entry once its gameplay prerequisites exist, in one step: set
/// aside the level being left, make the destination the [`Level`] (waking it
/// if the party has been there, otherwise building its world, navigation and
/// population from its definition), create a new campaign's party, place the
/// party and announce it. Gameplay is suspended until then, so nothing can
/// begin in the meantime. An entry whose geometry, databases or collision
/// fail is discarded and the party plays on where it was.
pub fn activate_level(
    mut commands: Commands,
    mut destinations: Query<(Entity, &Level, &mut Destination, &mut MonsterBodies)>,
    played: Option<Single<Entity, With<InPlay>>>,
    built: Query<(Entity, &Level, Has<SetAside>), (Allow<Disabled>, Without<Destination>)>,
    parties: Query<Entity, With<Party>>,
    geometry: Res<Assets<LevelDefinition>>,
    assets: Res<AssetServer>,
    mut shared: SharedData,
    mut npcs: crate::game::npcs::NpcPopulation,
    mut rng: ResMut<GameRng>,
    mut placement: PartyPlacement,
    clock: Res<GameClock>,
    mut ready: MessageWriter<LevelReady>,
) {
    for (root, level, mut destination, mut bodies) in &mut destinations {
        // Polling reads the destination; the commit consumes it.
        let destination = destination.bypass_change_detection();
        // A level the party has been to is not loaded or built again: it is
        // the played level already, or it is set aside and wakes.
        let known = built.iter().find(|(_, built, _)| built.path == level.path);
        let (geometry, catalogs) = if let Some((_, built, _)) = known {
            (
                geometry.get(&built.definition).expect("a built level keeps its definition"),
                shared.catalogs.as_deref().expect("a built level keeps its catalogs"),
            )
        } else {
            let Some(prepared) = prepare(
                level,
                &mut bodies,
                &geometry,
                (&shared.catalogs, &shared.bodies),
                &mut npcs,
                &assets,
                &mut destination.speakers,
            ) else {
                continue;
            };
            prepared
        };
        let party = match std::mem::replace(&mut destination.entry, Entry::Travel) {
            Entry::Travel => parties.single().expect("a party travels"),
            Entry::NewGame(drafts) => found_party(&mut commands, drafts),
        };
        // A resource stays on its entity until the entity stops being the
        // resource's: removing `IsResource` takes `InPlay` with it and frees
        // it for the level entered.
        if let Some(left) = played.as_deref().filter(|&&left| known.is_none_or(|(l, ..)| l != left))
        {
            commands.entity(*left).remove::<IsResource>().insert(SetAside { at_ms: clock.ms });
        }
        if let Some((known, _, asleep)) = known {
            if asleep {
                commands.entity(known).remove::<SetAside>().insert(InPlay);
            }
            placement.place(&mut commands, party, geometry, &destination.start);
            info!("{} is active again", level.path);
            commands.entity(root).despawn();
            ready.write(LevelReady);
            break;
        }
        let navigation = navigation::install(&mut commands, root, geometry);
        let placed = population::populate(
            &mut commands,
            root,
            geometry,
            catalogs,
            &mut npcs,
            (&bodies, &shared.bodies),
            (&navigation, &mut shared.motion_configs),
            &mut rng,
        );
        let speakers = destination.speakers.take().expect("prepared");
        build_world(&mut commands, root, geometry, &catalogs.loot, level.info, |index| {
            npcs.speaker(speakers.devices.get(&index)?, &placed)
        });
        placement.place(&mut commands, party, geometry, &destination.start);
        navigation::add_party_characters(&mut commands, root, party, &navigation);
        info!("{} is active", level.path);
        commands.entity(root).remove::<Destination>().insert((navigation, InPlay));
        ready.write(LevelReady);
        break;
    }
}

/// Whether everything a destination needs has loaded. Its files come with
/// the game: one that fails to load is a broken installation.
fn prepare<'a>(
    level: &Level,
    bodies: &mut MonsterBodies,
    geometry: &'a Assets<LevelDefinition>,
    (catalogs, bodies_assets): (&'a Option<Res<Catalogs>>, &Assets<MonsterBody>),
    npcs: &mut crate::game::npcs::NpcPopulation,
    assets: &AssetServer,
    speakers: &mut Option<crate::game::npcs::LevelSpeakers>,
) -> Option<(&'a LevelDefinition, &'a Catalogs)> {
    let failed = |handle: UntypedAssetId| {
        matches!(assets.get_load_state(handle), Some(LoadState::Failed(_)))
    };
    assert!(
        !failed(level.definition.id().untyped()),
        "{}: a file it needs failed to load",
        level.path
    );
    let geometry = geometry.get(&level.definition)?;
    let catalogs = catalogs.as_deref()?;
    let species = &catalogs.species;
    if !npcs.prepare(catalogs, geometry, assets, speakers) {
        return None;
    }
    if bodies.0.is_empty() {
        *bodies = MonsterBodies::for_level(geometry, species, assets);
    }
    assert!(
        !bodies.0.values().any(|body| failed(body.id().untyped())),
        "{}: a monster's body definition failed to load",
        level.path
    );
    (bodies.0.values().all(|body| bodies_assets.contains(body))
        && geometry.navmeshes.iter().all(|h| assets.is_loaded_with_dependencies(h)))
    .then_some((geometry, catalogs))
}

/// A new campaign's party, its members joining complete and in order.
fn found_party(commands: &mut Commands, drafts: Vec<Entity>) -> Entity {
    let party = commands.spawn((Name::new("Party"), Party)).id();
    for draft in drafts {
        commands.trigger(crate::game::characters::draft::Join { draft, party });
    }
    party
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_played_level_can_replace_its_travel_question() {
        let mut world = World::new();
        let played = world.spawn(Level::test(Handle::default())).id();
        let other = world.spawn_empty().id();
        let first = ask_travel(&mut world, played, "first".into()).unwrap();
        assert_eq!(ask_travel(&mut world, other, "stale".into()), None);
        assert!(world.get::<TravelQuestion>(first).is_some());
        let next = ask_travel(&mut world, played, "next".into()).unwrap();
        assert!(world.get_entity(first).is_err());
        assert_eq!(world.get::<TravelQuestion>(next).unwrap().entrance.as_ref(), "next");
        assert_eq!(world.get::<LevelOwned>(next).unwrap().0, played);
    }
}
