//! Small headless scenarios at the level/party ownership boundary: a level
//! becomes active in one step once its prerequisites exist, travel keeps the
//! source authoritative until the destination can commit, or leaves it
//! untouched when destination preparation fails, and a level that is left is
//! set aside whole and wakes as it was.

use crate::content::items::ItemCatalog;
use crate::content::level::{CollisionMesh, LevelDefinition, MonsterPlacement};
use crate::content::monster::MonsterBody;
use crate::content::species::{MonsterCatalog, Species};
use crate::game::characters::{Gender, Profession, Race};
use crate::game::data::Catalogs;
use crate::game::party::body::{PartyBody, PartyMotionConfig};
use crate::game::party::roster::Party;
use crate::game::rng::GameRng;
use crate::game::world::hostility::Stance;
use crate::game::world::level::{
    Destination, Entry, Level, LevelOwned, LevelReady, SetAside, Travel, activate_level, travel,
};
use crate::game::world::population::Monster;
use bevy::prelude::*;

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .add_plugins(crate::game::npcs::NpcPlugin)
        .init_resource::<crate::game::time::GameClock>()
        .init_asset::<LevelDefinition>()
        .init_asset::<MonsterBody>()
        .init_asset::<crate::content::ui::TextTable>()
        .init_resource::<Assets<PartyMotionConfig>>()
        .init_resource::<Assets<crate::game::world::navigation::WalkerMotionConfig>>()
        .add_observer(crate::game::world::encounters::age_encounters)
        .add_plugins(crate::game::actors::time::plugin)
        .add_observer(crate::game::actors::spells::age_the_woken)
        .add_observer(give_bodies)
        .add_observer(crate::game::world::hostility::answer_for)
        .add_observer(crate::game::world::damage::halt)
        .add_observer(crate::game::world::damage::leave_loot)
        .add_observer(crate::game::characters::fall)
        .add_plugins(crate::game::characters::draft::plugin)
        .init_resource::<crate::game::factions::Factions>()
        .add_message::<crate::game::factions::FactionNews>()
        .add_message::<crate::game::hits::Damaged>()
        .init_resource::<GameRng>()
        .add_message::<LevelReady>()
        .add_message::<Travel>()
        .add_message::<crate::game::world::level::TravelAnswer>()
        .add_systems(PreUpdate, travel)
        .add_systems(Update, activate_level.in_set(crate::game::GameplaySet::LevelActivation));
    crate::game::world::level::setting_aside(&mut app);
    app.finish();
    app.cleanup();
    app
}

/// The shared databases, nearly empty (one species), as gameplay needs them
/// loaded.
fn with_data(app: &mut App) {
    let world = app.world_mut();
    let crab = Species { name: "Crab".into(), model: "crab".into(), ..default() };
    world.insert_resource(Catalogs {
        items: starting_catalog(),
        species: MonsterCatalog(vec![crab]),
        ..default()
    });
    // Required body metadata is available without a visual asset or renderer.
    let body = world.resource_mut::<Assets<MonsterBody>>().add(MonsterBody::default());
    for mut bodies in world
        .query_filtered::<&mut crate::game::world::population::MonsterBodies, With<Destination>>()
        .iter_mut(world)
    {
        bodies.0.insert(0, body.clone());
    }
    world.insert_resource(CrabBody(body));
}

/// The crab's body, which a destination would otherwise load from retail.
#[derive(Resource)]
struct CrabBody(Handle<MonsterBody>);

fn give_bodies(
    add: On<Add<Destination>>,
    body: Option<Res<CrabBody>>,
    mut destinations: Query<&mut crate::game::world::population::MonsterBodies>,
) {
    let (Some(body), Ok(mut bodies)) = (body, destinations.get_mut(add.entity)) else {
        return;
    };
    bodies.0.insert(0, body.0.clone());
}

/// Plain items under every id a new character can start with.
fn starting_catalog() -> ItemCatalog {
    use crate::content::items::{ItemDefinition, ItemId};
    ItemCatalog(
        (0..800u16)
            .map(|id| ItemDefinition {
                id: ItemId(id),
                name: format!("item {id}"),
                professions: enumset::EnumSet::all(),
                races: enumset::EnumSet::all(),
                genders: enumset::EnumSet::all(),
                ..default()
            })
            .collect(),
    )
}

fn test_level(app: &mut App, collision: CollisionMesh) -> Level {
    let crab = MonsterPlacement {
        location: 7,
        group: 1,
        species: 0,
        position: Vec3::ZERO,
        yaw: 0.0,
        unborn: false,
        script: None,
    };
    let geometry = app.world_mut().resource_mut::<Assets<LevelDefinition>>().add(LevelDefinition {
        collision,
        monsters: vec![crab],
        ..default()
    });
    Level { path: "levels/test/test.pvl".into(), definition: geometry, messages: None }
}

/// A Human Fighter to found a new game's party.
fn new_member(world: &mut World) -> Entity {
    let recruit = crate::game::party::roster::Recruit {
        name: "A".into(),
        race: Race::Human,
        gender: Gender::Male,
        profession: Profession::Fighter,
        portrait: "hummf".into(),
    };
    let draft = recruit.draft(&mut world.commands());
    world.flush();
    draft
}

/// The test level, to be entered: a new game's first, or by travel once
/// there is a party.
fn spawn_level(app: &mut App, collision: CollisionMesh) -> Entity {
    let level = test_level(app, collision);
    let world = app.world_mut();
    let entry = if world.query::<&Party>().iter(world).next().is_some() {
        Entry::Travel
    } else {
        Entry::NewGame(vec![new_member(world)])
    };
    world.spawn(Destination::new(level, default(), entry)).id()
}

fn party_entities(app: &mut App) -> Vec<Entity> {
    let world = app.world_mut();
    let mut query = world.query_filtered::<Entity, With<PartyBody>>();
    query.iter(world).collect()
}

fn is_played(app: &App, level: Entity) -> bool {
    app.world().get::<crate::game::world::level::InPlay>(level).is_some()
}

/// Whether a level was left and has not been returned to, with all it holds.
fn is_set_aside(app: &App, level: Entity) -> bool {
    use bevy::ecs::entity_disabling::Disabled;
    app.world().get::<SetAside>(level).is_some() && app.world().get::<Disabled>(level).is_some()
}

/// The level being played.
fn played(app: &mut App) -> Entity {
    app.world_mut()
        .query_filtered::<Entity, With<crate::game::world::level::InPlay>>()
        .single(app.world())
        .unwrap()
}

fn floor() -> CollisionMesh {
    CollisionMesh {
        vertices: vec![Vec3::ZERO, Vec3::X, Vec3::Z],
        triangles: vec![[0, 1, 2]],
        walkable: vec![true],
    }
}

/// The test level on a floor, with the shared databases, activated.
fn playing() -> (App, Entity) {
    let mut app = app();
    with_data(&mut app);
    let level = spawn_level(&mut app, floor());
    app.update();
    (app, level)
}

#[test]
fn a_voice_device_keeps_its_speaker_when_the_party_revisits() {
    use crate::content::level::{TriggerAction, TriggerDefinition, TriggerUse};
    use crate::content::npcs::{DialogueScript, NpcDefinition, NpcId};
    use crate::game::npcs::{ActorId, NpcAssets, NpcSpeaker};
    use crate::game::world::triggers::DeviceNames;

    let mut app = app();
    with_data(&mut app);
    let level = spawn_level(&mut app, floor());
    let world = app.world_mut();
    let definition = world.get::<Level>(level).unwrap().definition.clone();
    world.resource_mut::<Assets<LevelDefinition>>().get_mut(&definition).unwrap().triggers.push(
        TriggerDefinition {
            name: "_VoIcE".into(),
            usable: true,
            once: false,
            fire_linked: false,
            initial: TriggerUse { action: TriggerAction::Nothing, message: None },
            alternate: None,
            fallback: None,
            alternate_toggles: false,
            recipients: vec![],
            sound: None,
            sound_on_commit: false,
            required_states: vec![],
            state_change: None,
            initial_state: None,
            range: (0.0, 0.0),
            door: None,
            lock: None,
            place: None,
            loot_table: None,
        },
    );
    let id = NpcId(0);
    world.resource_mut::<Catalogs>().npcs.0.push(NpcDefinition {
        source_name: "voice".into(),
        voice_script: true,
        ..default()
    });
    let missing = world.resource::<Assets<DialogueScript>>().reserve_handle();
    world.resource_mut::<NpcAssets>().scripts.insert(id, missing.clone());
    app.update();
    assert!(!is_played(&app, level), "the authored speaker is not ready");
    app.world_mut()
        .resource_mut::<Assets<DialogueScript>>()
        .insert(missing.id(), DialogueScript { quotes: vec![] })
        .unwrap();
    app.update();
    let device = app.world().get::<DeviceNames>(level).unwrap().named("_voice").unwrap();
    let speaker = app.world().get::<NpcSpeaker>(device).unwrap().0;
    assert_eq!(app.world().get::<ActorId>(speaker).unwrap().0, id);
    assert_eq!(revisit(&mut app), level);
    assert_eq!(app.world().get::<NpcSpeaker>(device).unwrap().0, speaker);
}

#[test]
fn a_linked_device_changes_the_variable_before_its_source_settles() {
    use crate::content::level::{
        StateChange, TriggerAction, TriggerDefinition, TriggerUse, VariableName,
    };
    use crate::game::world::triggers::{Activate, By, DeviceNames, LevelState, TriggerEffect};

    let mut app = app();
    app.add_message::<TriggerEffect>().init_resource::<crate::game::difficulty::Difficulty>();
    crate::game::world::triggers::plugin(&mut app);
    with_data(&mut app);
    let level = spawn_level(&mut app, floor());
    let world = app.world_mut();
    let definition = world.get::<Level>(level).unwrap().definition.clone();
    let flag = VariableName::from("linked");
    let device = |name: &str, change, recipients: Vec<usize>| TriggerDefinition {
        name: name.into(),
        usable: true,
        once: false,
        fire_linked: !recipients.is_empty(),
        initial: TriggerUse { action: TriggerAction::Nothing, message: None },
        alternate: None,
        fallback: None,
        alternate_toggles: false,
        recipients,
        sound: None,
        sound_on_commit: false,
        required_states: vec![],
        state_change: Some((flag.clone(), change)),
        initial_state: Some(false),
        range: (0.0, 0.0),
        door: None,
        lock: None,
        place: None,
        loot_table: None,
    };
    world.resource_mut::<Assets<LevelDefinition>>().get_mut(&definition).unwrap().triggers = vec![
        device("source", StateChange::Toggle, vec![1]),
        device("recipient", StateChange::Set, vec![]),
    ];
    app.update();
    let world = app.world_mut();
    let ids = world.get::<DeviceNames>(level).unwrap();
    let (source, recipient) = (ids.named("source").unwrap(), ids.named("recipient").unwrap());
    world.trigger(Activate { device: source, by: By::Level });
    world.flush();
    let state = |device| world.get::<crate::game::world::triggers::TriggerState>(device).unwrap();
    assert!(state(source).fired && state(recipient).fired);
    assert_eq!(world.get::<LevelState>(level).unwrap().value(&flag), 0);
}

/// Leave the test level through the real travel boundary for another that the
/// party has never been to, which commits.
fn leave(app: &mut App) {
    app.world_mut().write_message(Travel { entrance: "MO204".into() });
    app.world_mut().run_schedule(PreUpdate);
    // The level the entrance names is not loadable here: the party goes to
    // another, built from nothing.
    let unloadable: Vec<Entity> =
        app.world_mut().query_filtered::<Entity, With<Destination>>().iter(app.world()).collect();
    for destination in unloadable {
        app.world_mut().despawn(destination);
    }
    let mut away = test_level(app, floor());
    away.path = "levels/away/away.pvl".into();
    app.world_mut().spawn(Destination::new(away, default(), Entry::Travel));
    app.update();
}

/// Come back to the test level, the one played before; returns it.
fn come_back(app: &mut App) -> Entity {
    spawn_level(app, floor());
    app.update();
    played(app)
}

/// Leave the test level and come back to it.
fn revisit(app: &mut App) -> Entity {
    leave(app);
    come_back(app)
}

/// Update until `done`, failing after five seconds of asynchronous loading.
fn update_until(app: &mut App, what: &str, done: impl Fn(&World) -> bool) {
    let started = std::time::Instant::now();
    loop {
        app.update();
        if done(app.world()) {
            return;
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "{what} within 5 s");
        std::thread::yield_now();
    }
}

/// A prop the party walks through is built without collision.
#[test]
fn a_walk_through_prop_without_collision_is_entered() {
    use crate::content::level::{PropModel, PropModelPart};
    let (mut app, _) = playing();
    let party = party_entities(&mut app);
    let prop = PropModel {
        name: "broken".into(),
        collidable: false,
        face_camera: false,
        frames_per_second: 10.0,
        parts: vec![PropModelPart {
            transform: Transform::IDENTITY,
            keys: vec![],
            collision: CollisionMesh::default(),
        }],
        wraps: false,
        slots: vec![],
        trigger: None,
    };
    let enter = |app: &mut App| {
        let mut level = test_level(app, floor());
        level.path = "levels/other/other.pvl".into();
        let mut definition = app
            .world()
            .resource::<Assets<LevelDefinition>>()
            .get(&level.definition)
            .unwrap()
            .clone();
        definition.props = vec![prop];
        app.world_mut()
            .resource_mut::<Assets<LevelDefinition>>()
            .insert(&level.definition, definition)
            .unwrap();
        app.world_mut().spawn(Destination::new(level, default(), Entry::Travel)).id()
    };
    let destination = enter(&mut app);
    app.update();
    assert!(is_played(&app, destination));
    assert_eq!(party_entities(&mut app), party);
}

#[test]
fn a_level_waits_for_the_shared_databases() {
    let mut app = app();
    let root = spawn_level(&mut app, floor());

    app.update();
    assert!(!is_played(&app, root));
    assert!(party_entities(&mut app).is_empty());

    with_data(&mut app);
    app.update();
    assert!(is_played(&app, root));
    assert_eq!(party_entities(&mut app).len(), 1);
}

fn monsters(app: &mut App) -> Vec<Monster> {
    let world = app.world_mut();
    let mut query = world.query::<&Monster>();
    query.iter(world).cloned().collect()
}

#[test]
fn body_metadata_loads_even_when_the_visual_cycles_fail() {
    use crate::content::monster::MonsterModel;
    use crate::retail::monster_loader::{BODY_LOADER, MlsLoader};
    use bevy::asset::LoadState;

    let directory =
        std::env::temp_dir().join(format!("rizzardry-body-loader-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(
        directory.join("crab.mls"),
        "scalefactor 2\nfightradius 0.75\ntargetheight 1.5\nIDLE broken\n",
    )
    .unwrap();
    std::fs::write(directory.join("broken.mon"), [0]).unwrap();
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin { file_path: directory.to_string_lossy().into_owned(), ..default() },
    ))
    .init_asset::<MonsterBody>()
    .init_asset::<MonsterModel>()
    .register_asset_loader(BODY_LOADER)
    .init_asset_loader::<MlsLoader>();
    app.finish();
    app.cleanup();
    let body = app.world().resource::<AssetServer>().load::<MonsterBody>("crab.mls");
    let visual = app.world().resource::<AssetServer>().load::<MonsterModel>("crab.mls");
    update_until(&mut app, "body/visual loads settling independently", |world| {
        let assets = world.resource::<AssetServer>();
        matches!(assets.get_load_state(&body), Some(LoadState::Loaded))
            && matches!(assets.get_load_state(&visual), Some(LoadState::Failed(_)))
    });
    let definition = app.world().resource::<Assets<MonsterBody>>().get(&body).unwrap();
    assert_eq!(
        (definition.scale, definition.fight_radius, definition.target_height),
        (2.0, 0.75, 1.5)
    );
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn a_level_waits_for_body_metadata_and_sizes_monsters_without_render_assets() {
    let mut app = app();
    with_data(&mut app);
    // The crab's gameplay body metadata is still loading.
    let loading = app.world_mut().resource_mut::<Assets<MonsterBody>>().reserve_handle();
    app.world_mut().insert_resource(CrabBody(loading.clone()));
    let root = spawn_level(&mut app, floor());

    app.update();
    assert!(!is_played(&app, root));

    let body = MonsterBody { fight_radius: 0.5, scale: 2.0, movement_rate: 1.5, ..default() };
    app.world_mut().resource_mut::<Assets<MonsterBody>>().insert(&loading, body).unwrap();
    app.update();
    assert!(is_played(&app, root));
    let world = app.world_mut();
    let crab = world.query::<&Monster>().single(world).unwrap();
    assert_eq!((crab.body.scale, crab.body.radius), (2.0, 1.0), "its body at its size");
    use crate::game::world::navigation::{Walker, WalkerMotion, feet};
    use bevy_tnua::TnuaController;
    let (at, walker, _) = world
        .query_filtered::<(&Transform, &Walker, &TnuaController<WalkerMotion>), With<Monster>>()
        .single(world)
        .unwrap();
    assert_eq!(walker.speed, 3.0);
    assert_eq!(feet(at.translation, Some(walker)), Vec3::ZERO);
    assert!(
        world.query::<&crate::game::combat::Battle>().iter(world).next().is_none(),
        "walking bodies exist before combat, without visual assets"
    );
}

#[test]
fn group_knowledge_survives_revisit() {
    use crate::game::world::identify::{GroupMember, MonsterGroup};
    let (mut app, _) = playing();
    let monster =
        app.world_mut().query_filtered::<Entity, With<Monster>>().single(app.world()).unwrap();
    let provoked = crate::game::world::hostility::SetStance { stance: Stance::Hostile, at: 7 };
    let old = app.world().get::<GroupMember>(monster).unwrap().0;
    let mut group = app.world_mut().get_mut::<MonsterGroup>(old).unwrap();
    group.identified = true;
    group.counted = true;
    app.world_mut().entity_mut(old).insert(provoked);
    let back = revisit(&mut app);
    assert!(is_played(&app, back));
    let world = app.world_mut();
    let membership = world.query_filtered::<&GroupMember, With<Monster>>().single(world).unwrap();
    let group = world.get::<MonsterGroup>(membership.0).unwrap();
    assert!(group.identified && group.counted);
    assert_eq!(
        world.get::<crate::game::world::hostility::SetStance>(membership.0),
        Some(&provoked),
        "revisiting does not forgive provoked aggression"
    );
}

#[test]
fn direct_damage_settles_death_once() {
    use crate::content::items::{Dice, ItemDefinition, ItemId};
    use crate::content::species::{Drop, Treasure};
    use crate::game::inventory::PartyInventory;
    use crate::game::items::{Count, Item, Lying};
    let mut app = app();
    with_data(&mut app);
    {
        let mut catalogs = app.world_mut().resource_mut::<Catalogs>();
        catalogs.items.0.push(ItemDefinition { id: ItemId(0), ..default() });
        let kind = &mut catalogs.species.0[0];
        kind.hit_points = Dice { base: 10, ..default() };
        kind.gold = Dice { base: 7, ..default() };
        kind.treasure = vec![Treasure {
            drop: Drop::Item(ItemId(0)),
            chance: 100,
            dice: Dice { base: 2, ..default() },
        }];
    }
    spawn_level(&mut app, floor());
    app.update();
    let world = app.world_mut();
    let target = world.query_filtered::<Entity, With<Monster>>().single(world).unwrap();
    let hit = |world: &mut World| {
        let mut vitals = world.get_mut::<crate::game::characters::Vitals>(target).unwrap();
        let lost = vitals.hurt(10, None);
        // Death settles its consequences.
        world.trigger(crate::game::characters::Fell { body: target });
        world.flush();
        lost
    };
    use crate::game::world::navigation::Walker;
    use avian3d::prelude::Position;
    let physical = Vec3::new(20.0, 3.0, 40.0);
    world.entity_mut(target).insert((Position(physical), Walker { speed: 2.0, float_height: 1.0 }));
    assert_eq!(hit(world), 10);
    assert!(world.get::<crate::game::characters::Vitals>(target).unwrap().is_dead());
    assert!(
        world
            .query_filtered::<&Transform, With<Lying>>()
            .iter(world)
            .all(|at| { at.translation == physical - Vec3::Y + Vec3::Y * 0.25 })
    );
    hit(world);
    assert_eq!(world.query::<&PartyInventory>().single(world).unwrap().gold, 7);
    let units = world
        .query::<(&Item, Option<&Count>)>()
        .iter(world)
        .filter(|(item, _)| item.0 == ItemId(0))
        .map(|(_, count)| count.map_or(1, |count| u32::from(count.of)))
        .sum::<u32>();
    assert_eq!(units, 2, "death preserves every drop and cannot award it twice");
}

/// Retail `RecordMonsterKill`: a death costs the party standing with the
/// dead one's faction only when one of the party killed it, not when a
/// poison or a cloud did.
#[test]
fn a_death_offends_its_faction_only_when_the_party_killed() {
    use crate::game::factions::{Factions, UMPANI};
    let standing = |by_member: bool| {
        let mut app = app();
        with_data(&mut app);
        app.world_mut().resource_mut::<Catalogs>().species.0[0].faction = UMPANI;
        spawn_level(&mut app, floor());
        app.update();
        let world = app.world_mut();
        let target = world.query_filtered::<Entity, With<Monster>>().single(world).unwrap();
        let member = world
            .query_filtered::<Entity, With<crate::game::party::roster::PartyMember>>()
            .iter(world)
            .next();
        let mut vitals = world.get_mut::<crate::game::characters::Vitals>(target).unwrap();
        vitals.hurt(1000, member.filter(|_| by_member));
        world.trigger(crate::game::characters::Fell { body: target });
        world.flush();
        world.resource::<Factions>().score(UMPANI)
    };
    assert_eq!(standing(false), Some(80));
    assert_eq!(standing(true), Some(78));
}

/// Every monster the party can see in the level played, with whether it is
/// dead.
fn deaths(app: &mut App) -> Vec<bool> {
    let world = app.world_mut();
    let mut query = world.query_filtered::<&crate::game::characters::Vitals, With<Monster>>();
    query.iter(world).map(crate::game::characters::Vitals::is_dead).collect()
}

#[test]
fn preparation_keeps_the_source_live_and_the_commit_keeps_its_latest_state() {
    use avian3d::prelude::Position;
    let (mut app, source) = playing();
    let members = party_entities(&mut app);
    let [party] = members[..] else { panic!("expected one party member") };
    app.update();
    assert_eq!(party_entities(&mut app), members);
    let at = app.world().get::<Position>(party).unwrap().0;
    // Start through the real camera-path operation, not a hand-made marker.
    use crate::game::party::walk_in::move_party;
    use crate::game::world::triggers::PartyMove;
    use bevy::ecs::system::RunSystemOnce;
    let handle = app.world().get::<Level>(source).unwrap().definition.clone();
    app.world_mut()
        .resource_mut::<Assets<LevelDefinition>>()
        .get_mut(&handle)
        .unwrap()
        .camera_paths
        .push(crate::content::level::CameraPathModel {
            name: "travel flight".into(),
            keys: vec![Transform::default()],
            keys_per_second: 1.0,
        });
    app.world_mut().entity_mut(source).insert(PartyMove::Fly(0));
    app.world_mut().run_system_once(move_party).unwrap();
    let mut next = app.world().get::<Level>(source).unwrap().clone();
    next.path = "levels/next/next.pvl".into();
    let geometry =
        app.world().resource::<Assets<LevelDefinition>>().get(&next.definition).unwrap().clone();
    let loading = app.world_mut().resource_mut::<Assets<LevelDefinition>>().reserve_handle();
    next.definition = loading.clone();
    let mut destination = Destination::new(next.clone(), default(), Entry::Travel);
    destination.1.start.eye = Some(Vec3::new(9.0, 4.0, 2.0));
    let destination = app.world_mut().spawn(destination).id();
    app.update();
    assert!(is_played(&app, source));
    assert_eq!(app.world().get::<Position>(party).unwrap().0, at);
    // Damage while loading must survive the commit. An early snapshot would
    // resurrect this monster at the commit boundary.
    let monster =
        app.world_mut().query_filtered::<Entity, With<Monster>>().single(app.world()).unwrap();
    app.world_mut().get_mut::<crate::game::characters::Vitals>(monster).unwrap().health.current = 0;
    app.world_mut().resource_mut::<Assets<LevelDefinition>>().insert(&loading, geometry).unwrap();
    app.update();
    assert!(is_played(&app, destination));
    assert!(is_set_aside(&app, source));
    assert_eq!(party_entities(&mut app), members);
    assert!(app.world().get::<crate::game::characters::Vitals>(monster).unwrap().is_dead());
    assert_eq!(
        app.world().get::<Position>(party).unwrap().0,
        Vec3::new(9.0, 4.0, 2.0) - Vec3::Y * crate::game::party::body::EYE_ABOVE_CENTRE
    );
}

/// Travel to the level the party is in does not build or wake anything: the
/// party is placed at the entrance and the level plays on as it was.
#[test]
fn travel_within_a_level_places_the_party_and_keeps_the_level() {
    use avian3d::prelude::Position;
    let (mut app, source) = playing();
    let party = party_entities(&mut app)[0];
    let monster =
        app.world_mut().query_filtered::<Entity, With<Monster>>().single(app.world()).unwrap();
    app.world_mut().get_mut::<crate::game::characters::Vitals>(monster).unwrap().health.current = 0;
    let level = test_level(&mut app, floor());
    let mut destination = Destination::new(level, default(), Entry::Travel);
    destination.1.start.eye = Some(Vec3::new(9.0, 4.0, 2.0));
    app.world_mut().spawn(destination);
    app.update();
    assert_eq!(played(&mut app), source);
    assert_eq!(deaths(&mut app), [true]);
    assert_eq!(
        app.world().get::<Position>(party).unwrap().0,
        Vec3::new(9.0, 4.0, 2.0) - Vec3::Y * crate::game::party::body::EYE_ABOVE_CENTRE
    );
    assert!(
        app.world_mut().query::<&Destination>().iter(app.world()).next().is_none(),
        "the entry is spent"
    );
}

#[test]
fn retail_level_definitions_load_without_render_asset_resources() {
    use crate::content::level::LevelGeometry;
    use crate::retail::level_loader::{PvlDefinitionLoader, PvlLoader};
    // An empty compiled level with one material. Even this material would need
    // StandardMaterial registration if gameplay still ran the visual loader.
    let mut pvl = vec![0; 8]; // mesh/root counts
    pvl.extend(1i16.to_le_bytes());
    pvl.extend([0; 0x11a]);
    pvl.extend([-1i32, -1].into_iter().flat_map(i32::to_le_bytes));
    pvl.extend(0i16.to_le_bytes()); // lights
    pvl.extend((-1i32).to_le_bytes());
    for _ in 0..8 {
        // paths, items, missiles, props, billboards, cameras, environment, triggers
        pvl.extend([0i32, -1].into_iter().flat_map(i32::to_le_bytes));
    }
    pvl.extend([0i32, 0, -1].into_iter().flat_map(i32::to_le_bytes)); // sway, map cuts
    pvl.extend([0i32, 0, 0, 0, -1].into_iter().flat_map(i32::to_le_bytes)); // offset, particles
    pvl.extend([0i32, -1, 0, 0, -1].into_iter().flat_map(i32::to_le_bytes)); // names, map
    let mut oct = vec![0; 0xf5];
    oct[..2].copy_from_slice(&0x22u16.to_le_bytes());
    oct[0x86..0x8a].copy_from_slice(&1u32.to_le_bytes()); // collision stream present
    oct.extend([-1i32, 0, -1, -1, -1, 1].into_iter().flat_map(i32::to_le_bytes));
    oct.extend([0; 100]); // empty collision tables and bounds
    oct.extend((-1i32).to_le_bytes());
    /// Removed however the test ends.
    struct TempDir(std::path::PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let directory = TempDir(
        std::env::temp_dir().join(format!("rizzardry-level-loader-{}", std::process::id())),
    );
    let directory = &directory.0;
    std::fs::create_dir_all(directory).unwrap();
    std::fs::write(directory.join("empty.pvl"), pvl).unwrap();
    std::fs::write(directory.join("empty.oct"), oct).unwrap();
    let files = std::sync::Arc::new(crate::retail::files::RetailFiles::open(directory).unwrap());
    let mut app = App::new();
    app.register_asset_source("retail", crate::retail::source::retail_source(files))
        .add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<LevelDefinition>()
        .init_asset::<LevelGeometry>()
        .register_asset_loader(PvlDefinitionLoader {
            encounter_tables: Ok(default()),
            navigation: None,
        })
        .init_asset_loader::<PvlLoader>();
    app.finish();
    app.cleanup();
    let definition =
        app.world().resource::<AssetServer>().load::<LevelDefinition>("retail://empty.pvl");
    update_until(&mut app, "the definition loading", |world| {
        match world.resource::<AssetServer>().get_load_state(&definition) {
            Some(bevy::asset::LoadState::Failed(error)) => panic!("definition failed: {error}"),
            state => matches!(state, Some(bevy::asset::LoadState::Loaded)),
        }
    });
    assert!(app.world().resource::<Assets<LevelDefinition>>().contains(&definition));
}

/// An unborn group waits outside the world, rolled with the rest, through
/// a revisit; its birth brings it in once, and it stays born on the next
/// revisit (retail `GiveBirthToMonster`).
#[test]
fn an_unborn_group_waits_until_born_and_is_born_once() {
    use crate::game::world::identify::{GroupMember, MonsterGroup};
    use crate::game::world::population::{Birth, Unborn, give_birth};
    let mut app = app();
    app.add_message::<Birth>().add_systems(Update, give_birth.after(activate_level));
    with_data(&mut app);
    let level = test_level(&mut app, floor());
    {
        let mut definitions = app.world_mut().resource_mut::<Assets<LevelDefinition>>();
        let mut definition = definitions.get_mut(&level.definition).unwrap();
        definition.monsters.push(MonsterPlacement {
            location: 8,
            group: 2,
            species: 0,
            position: Vec3::X,
            yaw: 0.0,
            unborn: true,
            script: None,
        });
    }
    let new_game = Entry::NewGame(vec![new_member(app.world_mut())]);
    let root = app.world_mut().spawn(Destination::new(level, default(), new_game)).id();
    app.update();
    assert!(is_played(&app, root));
    assert_eq!(monsters(&mut app).len(), 1, "the unborn one is not in the world");
    let world = app.world_mut();
    let unborn = world.query_filtered::<Entity, With<Unborn>>().single(world).unwrap();
    let root = revisit(&mut app);
    assert_eq!(monsters(&mut app).len(), 1);
    assert!(app.world().get::<Unborn>(unborn).is_some(), "it waits across a revisit");
    for _ in 0..2 {
        app.world_mut().write_message(Birth(0));
        app.update();
        let born: Vec<_> =
            monsters(&mut app).into_iter().filter(|m| m.placement == Some(8)).collect();
        assert_eq!(born.len(), 1, "born once");
    }
    let world = app.world_mut();
    let (_, membership) = world
        .query::<(&Monster, &GroupMember)>()
        .iter(world)
        .find(|(m, _)| m.placement == Some(8))
        .unwrap();
    assert_eq!(membership.0, unborn);
    assert_eq!(world.get::<MonsterGroup>(unborn).unwrap().authored, Some(2));
    assert_eq!(revisit(&mut app), root);
    assert_eq!(monsters(&mut app).len(), 2, "born for good");
}

#[test]
fn two_generators_on_arrival_share_one_encounter_slot() {
    use crate::content::items::Dice;
    use crate::content::level::{EncounterEntry, EncounterLimits, EncounterTable, Generator};
    use crate::game::world::encounters::{Encounter, plugin};

    let mut app = app();
    app.init_resource::<crate::game::difficulty::Difficulty>()
        .init_resource::<avian3d::collider_tree::ColliderTrees>();
    plugin(&mut app);
    with_data(&mut app);
    {
        let mut content = app.world_mut().resource_mut::<Catalogs>();
        content.species.0[0].group_size = Dice { count: 0, sides: 1, base: 1 };
        content.species.0[0].display_level = 1;
    }
    let level = test_level(&mut app, floor());
    let world = app.world_mut();
    {
        let mut definitions = world.resource_mut::<Assets<LevelDefinition>>();
        let mut definition = definitions.get_mut(&level.definition).unwrap();
        definition.encounters.limits =
            EncounterLimits { most: 1, fewest: 1, largest_budget: 1, ..default() };
        definition.encounters.generators = [100.0, 200.0]
            .map(|x| Generator {
                enabled: true,
                interval: 60,
                position: Vec3::X * x,
                table: Some(0),
                ..default()
            })
            .into();
        definition.encounters.tables = [EncounterTable {
            entries: [3, 7, 20, 70]
                .map(|rarity| EncounterEntry { rarity, challenge: 1, ..default() })
                .into(),
            ..default()
        }]
        .into();
    }
    let game = Entry::NewGame(vec![new_member(world)]);
    let root = world.spawn(Destination::new(level, default(), game)).id();
    app.update();
    assert!(is_played(&app, root));
    let world = app.world_mut();
    world.run_schedule(FixedPostUpdate);
    assert_eq!(world.query::<&Encounter>().iter(world).count(), 1);
    assert_eq!(monsters(&mut app).len(), 2, "one placed monster and one generated");
}

/// What is in a level is itself when the party returns, not a copy rebuilt from
/// what someone remembered to keep: a monster with what ails it and the spells
/// laid on it, an item with what is known of it, a container with what is left
/// in it.
#[test]
fn what_is_in_a_level_is_itself_when_the_party_returns() {
    use crate::content::items::ItemId;
    use crate::game::actors::spells::{LaidOn, Turns};
    use crate::game::characters::{Condition, Lasting};
    use crate::game::items::{Item, Known, Lying, Stowed, Stows};
    use crate::game::world::containers::Container;
    let (mut app, level) = playing();
    let monster =
        app.world_mut().query_filtered::<Entity, With<Monster>>().single(app.world()).unwrap();
    app.world_mut()
        .get_mut::<crate::game::characters::Conditions>(monster)
        .unwrap()
        .afflict(Condition::Blind, Lasting::Indefinite);
    let spell = app.world_mut().spawn((Turns(3), LaidOn(monster))).id();
    let known = Known { identified: true, spell: false, curse: true };
    let item = app
        .world_mut()
        .spawn((
            Item(ItemId(1)),
            known,
            Lying,
            LevelOwned(level),
            Transform::from_xyz(1.0, 0.0, 2.0),
        ))
        .id();
    let chest = app.world_mut().spawn((Container(None), LevelOwned(level))).id();
    let coin = app.world_mut().spawn((Item(ItemId(2)), Stowed(chest))).id();

    leave(&mut app);
    assert_eq!(come_back(&mut app), level);
    let world = app.world();
    assert!(
        world.get::<crate::game::characters::Conditions>(monster).unwrap().has(Condition::Blind)
    );
    assert_eq!(world.get::<LaidOn>(spell), Some(&LaidOn(monster)));
    assert_eq!(world.get::<Turns>(spell), Some(&Turns(3)));
    assert_eq!(world.get::<Known>(item), Some(&known));
    assert_eq!(world.get::<Stows>(chest).unwrap().iter().collect::<Vec<_>>(), [coin]);
}

/// A level that was away owes those in it the time that passed: ten game
/// minutes are five aging ticks, off what ails a monster and off the spells
/// laid on it.
#[test]
fn a_level_that_was_away_ages_what_ails_and_what_is_laid() {
    use crate::game::actors::spells::{LaidOn, Turns};
    use crate::game::characters::{Condition, Lasting};
    let (mut app, level) = playing();
    let monster =
        app.world_mut().query_filtered::<Entity, With<Monster>>().single(app.world()).unwrap();
    let mut ailing =
        app.world_mut().get_mut::<crate::game::characters::Conditions>(monster).unwrap();
    ailing.afflict(Condition::Afraid, Lasting::Rounds(3));
    ailing.afflict(Condition::Blind, Lasting::Rounds(9));
    let brief = app.world_mut().spawn((Turns(3), LaidOn(monster))).id();
    let lasting = app.world_mut().spawn((Turns(9), LaidOn(monster))).id();
    leave(&mut app);
    app.world_mut().resource_mut::<crate::game::time::GameClock>().ms += 10 * 60_000;
    assert_eq!(come_back(&mut app), level);
    let world = app.world();
    let conditions = &world.get::<crate::game::characters::Conditions>(monster).unwrap();
    assert!(!conditions.has(Condition::Afraid) && conditions.has(Condition::Blind));
    assert!(world.get_entity(brief).is_err(), "it wore off while the party was away");
    assert_eq!(world.get::<Turns>(lasting), Some(&Turns(4)));
}

/// What a level that is set aside takes part in, with the real physics and
/// navigation libraries: nothing, and everything again once it wakes.
mod set_aside_in_the_libraries {
    use avian3d::prelude::*;
    use bevy::prelude::*;
    use bevy::time::TimeUpdateStrategy;
    use bevy_landmass::prelude::*;
    use bevy_landmass::{NavMesh3d, NavMeshHandle};

    fn world() -> App {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::transform::TransformPlugin,
            PhysicsPlugins::default(),
            Landmass3dPlugin::default(),
        ))
        .init_resource::<crate::game::time::GameClock>()
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_secs_f64(1.0 / 64.0),
        ));
        crate::game::world::level::setting_aside(&mut app);
        app.finish();
        app.cleanup();
        app
    }

    fn steps(app: &mut App, count: usize) {
        for _ in 0..count {
            app.update();
        }
    }

    fn square() -> NavMesh3d {
        let mesh = bevy_landmass::NavigationMesh3d {
            vertices: vec![
                Vec3::new(-20.0, 0.0, -20.0),
                Vec3::new(20.0, 0.0, -20.0),
                Vec3::new(20.0, 0.0, 20.0),
                Vec3::new(-20.0, 0.0, 20.0),
            ],
            polygons: vec![vec![0, 1, 2, 3]],
            polygon_type_indices: vec![0],
            height_mesh: None,
        };
        NavMesh3d { nav_mesh: std::sync::Arc::new(mesh.validate().unwrap()) }
    }

    fn ray(app: &mut App, from: Vec3, toward: Dir3) -> bool {
        use bevy::ecs::system::RunSystemOnce;
        app.world_mut()
            .run_system_once(move |spatial: SpatialQuery| {
                spatial.cast_ray(from, toward, 10.0, true, &SpatialQueryFilter::default()).is_some()
            })
            .unwrap()
    }

    fn velocity(app: &mut App, who: Entity) -> Vec3 {
        app.world().get::<AgentDesiredVelocity3d>(who).unwrap().velocity()
    }

    #[test]
    fn a_level_set_aside_is_out_of_physics_and_navigation_until_it_wakes() {
        use crate::game::world::level::{LevelOwned, SetAside};
        let mut app = world();
        let mesh = app.world_mut().resource_mut::<Assets<NavMesh3d>>().add(square());
        // The level: ground, a wall under it, and what it owns.
        let level = app
            .world_mut()
            .spawn((
                RigidBody::Static,
                Collider::cuboid(40.0, 1.0, 40.0),
                Position(Vec3::new(0.0, -0.5, 0.0)),
            ))
            .id();
        app.world_mut().spawn((
            Collider::cuboid(1.0, 4.0, 4.0),
            Transform::from_xyz(5.0, 2.0, 0.0),
            ChildOf(level),
        ));
        let archipelago = app
            .world_mut()
            .spawn((
                Archipelago3d::new(ArchipelagoOptions::from_agent_radius(0.5)),
                LevelOwned(level),
            ))
            .id();
        app.world_mut().spawn((
            Island,
            ArchipelagoRef3d::new(archipelago),
            NavMeshHandle(mesh),
            Transform::default(),
            LevelOwned(level),
        ));
        let monster = app
            .world_mut()
            .spawn((
                RigidBody::Dynamic,
                Collider::sphere(0.5),
                Position(Vec3::new(0.0, 0.6, 0.0)),
                Transform::from_xyz(0.0, 0.6, 0.0),
                Agent3dBundle {
                    agent: default(),
                    settings: AgentSettings { radius: 0.5, desired_speed: 1.0, max_speed: 2.0 },
                    archipelago_ref: ArchipelagoRef3d::new(archipelago),
                },
                AgentTarget3d::Point(Vec3::new(15.0, 0.0, 0.0)),
                LevelOwned(level),
            ))
            .id();
        // The party, which belongs to no level.
        let party = app
            .world_mut()
            .spawn((
                RigidBody::Dynamic,
                Collider::sphere(0.5),
                Position(Vec3::new(10.0, 0.6, 5.0)),
                Transform::from_xyz(10.0, 0.6, 5.0),
            ))
            .id();
        steps(&mut app, 40);
        let standing = app.world().get::<Position>(monster).unwrap().0;
        assert!(standing.y > 0.4 && standing.y < 0.7, "the monster rests on the floor: {standing}");
        assert!(velocity(&mut app, monster).x > 0.0, "it heads for its target");
        assert!(ray(&mut app, Vec3::new(0.0, 2.0, 0.0), Dir3::X), "the wall is there");
        assert!(ray(&mut app, Vec3::new(8.0, 2.0, 5.0), Dir3::NEG_Y), "so is the floor");

        app.world_mut().entity_mut(level).insert(SetAside { at_ms: 0 });
        // Told to go the other way, it is not planned for.
        *app.world_mut().get_mut::<AgentTarget3d>(monster).unwrap() =
            AgentTarget3d::Point(Vec3::new(-15.0, 0.0, 0.0));
        steps(&mut app, 1);
        assert!(!ray(&mut app, Vec3::new(0.0, 2.0, 0.0), Dir3::X), "the wall is gone from queries");
        assert!(!ray(&mut app, Vec3::new(8.0, 2.0, 5.0), Dir3::NEG_Y), "the floor too");
        let before = *app.world().entity(monster).get::<Position>().unwrap();
        steps(&mut app, 64);
        assert_eq!(
            *app.world().entity(monster).get::<Position>().unwrap(),
            before,
            "a disabled body neither falls nor moves"
        );
        assert!(velocity(&mut app, monster).x > 0.0, "a disabled agent is not planned for");
        let fallen = app.world().get::<Position>(party).unwrap().0;
        assert!(fallen.y < -2.0, "the party falls through where the level was: {fallen}");

        app.world_mut().entity_mut(level).remove::<SetAside>();
        app.world_mut().get_mut::<Position>(party).unwrap().0 = Vec3::new(10.0, 0.6, 5.0);
        app.world_mut().get_mut::<LinearVelocity>(party).unwrap().0 = Vec3::ZERO;
        steps(&mut app, 40);
        assert!(ray(&mut app, Vec3::new(0.0, 2.0, 0.0), Dir3::X), "the wall is back");
        assert!(ray(&mut app, Vec3::new(8.0, 2.0, 5.0), Dir3::NEG_Y), "so is the floor");
        let rested = app.world().get::<Position>(party).unwrap().0;
        assert!(rested.y > 0.4, "the party stands on it again: {rested}");
        assert!(velocity(&mut app, monster).x < 0.0, "the monster heads for its new target");
    }
}
