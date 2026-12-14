//! Putting a level's monsters and items in their places when it is built.

use std::collections::HashMap;

use super::navigation::{LevelNavigation, WalkerMotionConfig};
use crate::game::world::level::LevelOwned;
use bevy::prelude::*;

use super::identify::{GroupMember, MonsterGroup};
use crate::content::level::LevelDefinition;
use crate::content::monster::MonsterBody;
use crate::content::species::MonsterCatalog;
use crate::game::data::Catalogs;
use crate::game::rng::GameRng;
use crate::game::world::items::place_item;
use crate::game::world::level::InPlay;

/// A monster in the level: what it is and its body. Its health, stamina, conditions and spells are its
/// [`Vitals`](crate::game::characters::Vitals).
#[derive(Component, Clone, Debug)]
pub struct Monster {
    /// An authored placement order, not an actor ID. Spawned actors have none.
    pub placement: Option<i32>,
    pub species: u32,
    pub body: ScaledBody,
}

/// A monster to be made: what its species rolled for it (retail
/// `LoadMonsterInfo`, `CreateMonsterInfo`), where it will stand and which
/// group it will be in. It becomes an actor of its level when its group is
/// born or it is placed, and is then the actor, not this.
#[derive(Clone, Debug)]
pub struct Newborn {
    pub monster: Monster,
    pub conditions: crate::game::characters::Conditions,
    /// Stamina already spent by a companion returning to their world body.
    pub retained_stamina: Option<u32>,
    speed: f32,
    frame: crate::game::actors::Frame,
    pub feet: Vec3,
    pub yaw: f32,
    /// The script it is placed with.
    pub script: Option<String>,
}

impl Newborn {
    /// A placed monster met for the first time (retail `LoadMonsterInfo`).
    pub fn placed(
        placed: &crate::content::level::MonsterPlacement,
        kind: &crate::content::species::Species,
        body: &MonsterBody,
        rng: &mut GameRng,
    ) -> Self {
        let mut rolled =
            Self::rolled(placed.species, (placed.position, placed.yaw), (kind, body), rng);
        rolled.monster.placement = Some(placed.location);
        Self { script: placed.script.clone(), ..rolled }
    }

    /// A monster come into being (retail `CreateMonsterInfo`): health and
    /// stamina rolled from its species, then its size. Retail draws
    /// Random(1000) for the size; its left-handed mirror draw, presentation
    /// only, is not taken from gameplay's stream.
    pub fn rolled(
        species: u32,
        (feet, yaw): (Vec3, f32),
        (kind, body): (&crate::content::species::Species, &MonsterBody),
        rng: &mut GameRng,
    ) -> Self {
        let max_hp = rng.roll(kind.hit_points).max(1);
        let max_stamina = rng.roll(kind.stamina);
        let scaled = ScaledBody::new(body, rng.below(1000));
        let speed = body.movement_rate * scaled.scale;
        Newborn {
            monster: Monster { placement: None, species, body: scaled },
            conditions: default(),
            retained_stamina: None,
            speed,
            frame: crate::game::actors::Frame { health: max_hp, stamina: max_stamina },
            feet,
            yaw,
            script: None,
        }
    }
}

/// What a monster's casting stands on now (retail
/// `ChooseMonsterSpellPowerLevel`, `MonsterCastsSpell`): its species' budget
/// when met, drained away or raised by Might to Magic since, never below
/// nothing. It stands in for a caster's skill in the failure roll.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpellBudget(pub u32);

impl Monster {
    /// Its eyes, over its feet at `feet`.
    pub fn eye(&self, feet: Vec3) -> Vec3 {
        feet + Vec3::Y * self.body.eye_height
    }

    /// The gap between its body at `feet` and another's at `other_feet`,
    /// less both fight radii, never below nothing (retail
    /// `GetMonsterDistanceToMonster`).
    pub fn gap(&self, feet: Vec3, other: &Monster, other_feet: Vec3) -> f32 {
        (feet.distance(other_feet) - self.body.radius - other.body.radius).max(0.0)
    }
}

/// A monster's effective gameplay body at the size it was rolled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScaledBody {
    pub scale: f32,
    /// Reach is measured from this far out from its centre (its scaled
    /// fight radius), in metres.
    pub radius: f32,
    /// Its eyes above its feet (its scaled target height).
    pub eye_height: f32,
}

impl ScaledBody {
    /// The body of `definition` at retail's size roll (below 1000).
    pub fn new(definition: &MonsterBody, size_roll: u32) -> Self {
        let scale = definition.scale_for(size_roll);
        ScaledBody {
            scale,
            radius: definition.fight_radius * scale,
            eye_height: definition.target_height * scale,
        }
    }
}

/// The body definitions a level's monsters need, by species: held by its
/// entry while it loads, then by the played level (for monsters spawned
/// later) until it is left. Visual model construction is not a gameplay
/// prerequisite and is requested separately by presentation.
#[derive(Component, Debug, Default)]
pub struct MonsterBodies(pub HashMap<u32, Handle<MonsterBody>>);

impl MonsterBodies {
    /// A species' body definition, once loaded.
    pub fn get<'a>(
        &self,
        species: u32,
        assets: &'a Assets<MonsterBody>,
    ) -> Option<&'a MonsterBody> {
        assets.get(self.0.get(&species)?)
    }

    pub fn request(
        &mut self,
        species: u32,
        kind: &crate::content::species::Species,
        assets: &AssetServer,
    ) -> &Handle<MonsterBody> {
        self.0
            .entry(species)
            .or_insert_with(|| assets.load(crate::content::paths::monster(&kind.model)))
    }

    /// The bodies of every species a level may bring into play, loading any
    /// not yet requested, since a group called up in play must have its
    /// body ready: those it places, its random encounters and their
    /// companions, the elementals the party may summon, and whatever any of
    /// these can summon, in turn.
    pub fn for_level(
        geometry: &LevelDefinition,
        species: &MonsterCatalog,
        assets: &AssetServer,
    ) -> Self {
        let mut seen = std::collections::HashSet::new();
        let encountered = geometry
            .encounters
            .generators
            .iter()
            .filter_map(|generator| generator.table)
            .filter(|&table| seen.insert(table))
            .map(|table| &geometry.encounters.tables[table])
            .flat_map(|table| table_species(table, species));
        let placed = geometry.monsters.iter().map(|placed| placed.species);
        let mut bodies = Self::default();
        bodies.request_all(
            placed.chain(encountered).chain(crate::game::magic::workings::ELEMENTALS),
            species,
            assets,
        );
        bodies
    }

    /// Prepare a set of bodies and those their special attacks can summon.
    pub(crate) fn request_all(
        &mut self,
        ids: impl IntoIterator<Item = u32>,
        species: &MonsterCatalog,
        assets: &AssetServer,
    ) {
        let mut considered = std::collections::HashSet::new();
        for mut id in ids {
            while considered.insert(id) {
                let Some(kind) = species.kind(id) else { break };
                self.request(id, kind, assets);
                let Some(called) = kind
                    .special
                    .kind
                    .and_then(|kind| crate::game::hits::specials::special(kind).summons)
                else {
                    break;
                };
                id = called;
            }
        }
    }
}

pub(crate) fn table_species<'a>(
    table: &'a crate::content::level::EncounterTable,
    species: &'a MonsterCatalog,
) -> impl Iterator<Item = u32> + 'a {
    table.entries.iter().flat_map(|entry| {
        std::iter::once(entry.species)
            .chain(species[entry.species].companions.iter().flatten().map(|&(id, _)| id))
    })
}

/// A monster of a species magic never takes as a target or victim (retail
/// `untargetable`).
#[derive(Component, Debug)]
pub struct Untargetable;

/// What a species makes one of its own of: its abilities, level, kind and
/// what that lets it do, its natural guard, resistances and mending, and
/// what it strikes with. Written once, as the monster is made.
pub(crate) fn made_of(kind: &crate::content::species::Species) -> impl Bundle {
    use crate::content::characters::{Attribute, Resist};
    use crate::content::species::{MonsterKind, Reach};
    use crate::game::actors::arm::{Arm, Arms, Rolls, Swings};
    use crate::game::actors::{Abilities, Kind, Level, Nature};
    use crate::game::inventory::WeaponSlot;
    let abilities = Abilities(enum_map::EnumMap::from_fn(|attribute| {
        u32::from(match attribute {
            Attribute::Strength => kind.attributes.strength,
            Attribute::Intelligence => kind.attributes.intelligence,
            Attribute::Dexterity => kind.attributes.dexterity,
            Attribute::Speed => kind.attributes.speed,
            Attribute::Senses => kind.attributes.senses,
            Attribute::Piety | Attribute::Vitality => 1,
        })
    }));
    let nature = Nature {
        fatigue_guards: true,
        reduction: i32::from(kind.damage_reduction),
        resistance: enum_map::EnumMap::from_fn(|realm| {
            Some(Resist::Flat(i32::from(kind.resistances[realm])))
        }),
        initiative: i32::from(kind.initiative),
        mending: (i32::from(kind.health_regeneration), i32::from(kind.stamina_regeneration)),
        death_immune: kind.death_immune,
        carry_factor: 0,
        keen_sight: if kind.level_sight { (u32::from(kind.level) * 5).min(125) } else { 0 },
        stride: Some(
            kind.combat_move_range * crate::game::combat::monster::close::METRES_PER_MOVE_RANGE,
        ),
        breathes: false,
    };
    // What it strikes with: each of its species' attacks an arm, all in its
    // main hand.
    let rogue = kind.kind == MonsterKind::Rogue;
    let arms = Arms::Natural {
        attacks_per_round: u32::from(kind.attacks_per_round),
        swings: Swings { most: u32::from(kind.swings_per_round.max(1)), extra: 0 },
        attacks: kind
            .attacks
            .iter()
            .map(|swung| Arm {
                hand: WeaponSlot::Primary,
                reach: swung.reach,
                modes: swung.modes,
                rolls: Rolls { dice: swung.damage, unarmed: None },
                effects: swung.effects,
                rating: swung.score as i32,
                word: Some((swung.word, swung.named())),
                sound: swung.sound_class,
                modern: swung.tires_little(),
                ambushes: rogue && swung.reach <= Reach::Touch,
                ..default()
            })
            .collect(),
        hit_weights: kind.hits_on_party,
    };
    (
        abilities,
        Level(kind.level as u32),
        Kind(kind.kind),
        crate::game::actors::Immune(crate::game::hits::defences::immune(kind.kind)),
        nature,
        crate::game::actors::armour::of_species(kind),
        arms,
    )
}

/// Make a monster an actor of its level: standing at its feet and facing
/// its heading, in its group, and a walker if it walks.
fn embody(
    entity: &mut EntityCommands,
    root: Entity,
    (feet, yaw, radius, speed): (Vec3, f32, f32, f32),
    (group, kind): (Option<Entity>, &crate::content::species::Species),
    (navigation, configs): (&LevelNavigation, &mut Assets<WalkerMotionConfig>),
) {
    let height = super::navigation::float_height(speed);
    let centre = feet + Vec3::Y * height;
    let rotation = Quat::from_rotation_y(yaw);
    entity.insert((Transform::from_translation(centre).with_rotation(rotation), LevelOwned(root)));
    if let Some(group) = group {
        entity.insert(GroupMember(group));
    }
    entity.insert(made_of(kind));
    if kind.vulnerable_from_behind {
        entity.insert(crate::game::actors::VulnerableFromBehind);
    }
    // A Monk is not hindered by blindness (`Combat.cpp:3008`, `MonsterAI.cpp:857`).
    if kind.kind == crate::content::species::MonsterKind::Monk {
        entity.insert(crate::game::actors::Traits(
            crate::content::characters::Trait::EffectiveWhileBlind.into(),
        ));
    }
    if kind.untargetable {
        entity.insert(Untargetable);
    }
    if speed > 0.0 {
        super::navigation::insert_walker(
            entity,
            (centre, rotation, height),
            (radius, speed),
            navigation,
            configs,
        );
    }
}

/// Where a group about `origin` facing `yaw` may stand (retail
/// `FindScatterPositions`): in ranks going back from it, `spacing` apart,
/// three abreast (five for more than ten), each spot after the first
/// jittered by up to a fifth of a step. A spot counts where `ground`
/// settles it (none when the ground falls too far) and, when `clear`
/// allows it there and `reaches` finds a way to it from the first. Returns
/// at most `count` spots, fewer when the ground will not hold them.
pub fn scatter(
    (origin, yaw, spacing): (Vec3, f32, f32),
    count: usize,
    rng: &mut GameRng,
    ground: impl Fn(Vec3) -> Option<Vec3>,
    clear: impl Fn(Vec3) -> bool,
    reaches: impl Fn(Vec3, Vec3) -> bool,
) -> Vec<Vec3> {
    const COLUMNS: [f32; 5] = [0.0, 1.0, -1.0, 2.0, -2.0];
    let columns = if count > 10 { 5 } else { 3 };
    let rotation = Quat::from_rotation_y(yaw);
    let (back, side) = (rotation * Vec3::Z * spacing, rotation * Vec3::X * spacing);
    let mut source = origin;
    let mut spots: Vec<Vec3> = Vec::new();
    for rank in 0..10 {
        for &column in &COLUMNS[..columns] {
            if spots.len() >= count {
                return spots;
            }
            let (jitter_rank, jitter_column) = if spots.is_empty() {
                (0.0, 0.0)
            } else {
                let jitter = |rng: &mut GameRng| rng.below(1000) as f32 * 0.0004 - 0.2;
                let rank = jitter(rng);
                (rank, jitter(rng))
            };
            let candidate =
                source + back * (rank as f32 + jitter_rank) + side * (column + jitter_column);
            let Some(spot) = ground(candidate).filter(|&spot| clear(spot)) else { continue };
            if spots.is_empty() {
                source = spot;
                spots.push(spot);
            } else if reaches(spot, source) {
                spots.push(spot);
            }
        }
    }
    spots
}

/// A group come into the level (retail `CreateGroup`): its members as
/// rolled and placed, with the stance something set on it.
pub fn spawn_group(
    commands: &mut Commands,
    root: Entity,
    members: impl IntoIterator<Item = Newborn>,
    set: Option<super::hostility::SetStance>,
    content: &Catalogs,
    navigation: (&LevelNavigation, &mut Assets<WalkerMotionConfig>),
    mut member_added: impl FnMut(&mut EntityCommands),
) -> Entity {
    let mut group = commands.spawn((MonsterGroup::default(), LevelOwned(root)));
    if let Some(set) = set {
        group.insert(set);
    }
    let group = group.id();
    let (navigation, configs) = navigation;
    for member in members {
        member_added(&mut member.spawn(
            commands,
            root,
            Some(group),
            None,
            content,
            (navigation, configs),
        ));
    }
    group
}

impl Newborn {
    /// Move the rolled state into the actor that will play it.
    pub(crate) fn spawn<'a>(
        self,
        commands: &'a mut Commands,
        root: Entity,
        group: Option<Entity>,
        person: Option<Entity>,
        content: &Catalogs,
        navigation: (&LevelNavigation, &mut Assets<WalkerMotionConfig>),
    ) -> EntityCommands<'a> {
        let Self { monster, conditions, retained_stamina, speed, frame, feet, yaw, script } = self;
        let mut vitals = crate::game::characters::Vitals::full(frame.health, frame.stamina);
        if let Some(current) = retained_stamina {
            vitals.stamina.current = current.min(frame.stamina);
        }
        let (body, id) = (monster.body, monster.species);
        let kind = &content.species[id];
        let budget = SpellBudget(kind.magic.budget.max(0) as u32);
        let name = Name::new(kind.name.clone());
        let mut entity = commands.spawn((name, monster, vitals, frame, conditions, budget));
        if let Some(person) = person {
            entity.insert(crate::game::npcs::Embodies(person));
        }
        if let Some(script) = script {
            entity.insert((super::bidden::Script(script), super::bidden::Home(feet)));
        }
        embody(&mut entity, root, (feet, yaw, body.radius, speed), (group, kind), navigation);
        entity
    }
}

/// The members waiting for their group to enter play. Their group already
/// exists; nothing has to look it up or recreate it when they are born.
#[derive(Component, Debug)]
pub struct Unborn(pub Vec<Newborn>);

/// A group called up in play rolls up to nine bodies.
pub fn roll_group(
    (id, count): (u32, u32),
    (kind, body): (&crate::content::species::Species, &MonsterBody),
    rng: &mut GameRng,
) -> Vec<Newborn> {
    (0..count.min(9)).map(|_| Newborn::rolled(id, (Vec3::ZERO, 0.0), (kind, body), rng)).collect()
}

/// A monster the story brings into the level the party is in (retail
/// `SpawnMonsters`): one of a species at a named spot, standing toward the
/// party as told. It is there once its body has loaded.
#[derive(Component, Clone, Debug)]
pub struct Coming {
    pub species: u32,
    pub spot: String,
    pub stance: super::hostility::Stance,
    /// How many of them.
    pub count: u32,
    /// The named spot it faces as it arrives.
    pub faces: Option<String>,
    /// The script it follows from then on.
    pub script: Option<String>,
    /// How far from the spot it comes.
    pub shift: Vec3,
}

/// Those the story is bringing in arrive, each a group of its own.
pub fn come(
    mut commands: Commands,
    coming: Query<(Entity, &Coming, &LevelOwned)>,
    level: Single<(Entity, &LevelNavigation, &mut MonsterBodies), With<InPlay>>,
    played: super::level::PlayedLevel,
    (bodies, server): (Res<Assets<MonsterBody>>, Res<AssetServer>),
    (content, clock): (If<Res<Catalogs>>, Res<crate::game::time::GameClock>),
    mut configs: ResMut<Assets<WalkerMotionConfig>>,
    mut rng: ResMut<GameRng>,
) {
    if coming.is_empty() {
        return;
    }
    let (root, navigation, mut handles) = level.into_inner();
    let Some(definition) = played.definition() else { return };
    for (request, arrival, &LevelOwned(owner)) in &coming {
        if owner != root {
            continue;
        }
        let (Some(kind), Some(feet)) =
            (content.species.kind(arrival.species), definition.spot(&arrival.spot))
        else {
            commands.entity(request).despawn();
            continue;
        };
        let Some(shape) = bodies.get(handles.request(arrival.species, kind, &server)) else {
            continue;
        };
        let facing = arrival.faces.as_deref().and_then(|spot| definition.spot(spot));
        let yaw = facing.map_or(0.0, |at| crate::game::party::body::yaw_toward(at - feet));
        let from = feet + arrival.shift;
        let members = (0..arrival.count.min(9)).map(|_| Newborn {
            script: arrival.script.clone(),
            ..Newborn::rolled(arrival.species, (from, yaw), (kind, shape), &mut rng)
        });
        let set = super::hostility::SetStance { stance: arrival.stance, at: clock.ms };
        spawn_group(
            &mut commands,
            root,
            members,
            Some(set),
            &content,
            (navigation, &mut configs),
            |_| {},
        );
        commands.entity(request).despawn();
    }
}

/// Bring every unborn group of this species into play. The group is
/// the same entity before and after birth, including mixed authored groups.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Birth(pub u32);

pub fn give_birth(
    mut commands: Commands,
    mut births: MessageReader<Birth>,
    level: Single<(Entity, &LevelNavigation), With<InPlay>>,
    mut waiting: Query<(Entity, &LevelOwned, &MonsterGroup, &mut Unborn)>,
    mut configs: ResMut<Assets<WalkerMotionConfig>>,
    content: If<Res<Catalogs>>,
) {
    let (root, navigation) = *level;
    for &Birth(species) in births.read() {
        let mut ready: Vec<_> = waiting
            .iter()
            .filter(|(_, owner, _, unborn)| {
                owner.0 == root && unborn.0.iter().any(|member| member.monster.species == species)
            })
            .map(|(group, _, kind, _)| (kind.authored.is_none(), kind.authored, group))
            .collect();
        ready.sort_unstable();
        for (_, _, group) in ready {
            let (_, _, _, mut waiting) = waiting.get_mut(group).expect("an unborn group");
            for member in std::mem::take(&mut waiting.0) {
                member.spawn(
                    &mut commands,
                    root,
                    Some(group),
                    None,
                    &content,
                    (navigation, &mut configs),
                );
            }
            commands.entity(group).remove::<Unborn>();
        }
    }
}

/// Spawn the level's monsters and items under its root, as part of its first
/// activation: every placed monster, idling at its feet and facing its
/// heading (retail places them all at once on arrival), with health and
/// stamina rolled from its species in placement order, and the items as
/// authored.
pub fn populate(
    commands: &mut Commands,
    root: Entity,
    geometry: &LevelDefinition,
    catalogs: &Catalogs,
    npcs: &mut crate::game::npcs::NpcPopulation,
    (handles, bodies): (&MonsterBodies, &Assets<MonsterBody>),
    (navigation, configs): (&LevelNavigation, &mut Assets<WalkerMotionConfig>),
    rng: &mut GameRng,
) -> Vec<(crate::content::npcs::NpcId, Entity)> {
    let species = &catalogs.species;
    // Every placed monster is rolled in placement order, the unborn too.
    let mut groups = HashMap::new();
    let mut unborn = bevy::ecs::entity::EntityHashMap::<Vec<Newborn>>::default();
    let mut group_for = |commands: &mut Commands, authored| {
        *groups.entry(authored).or_insert_with(|| {
            commands
                .spawn((MonsterGroup { authored: Some(authored), ..default() }, LevelOwned(root)))
                .id()
        })
    };
    let mut people = Vec::new();
    for placed in &geometry.monsters {
        let kind = &species[placed.species];
        if let Some(id) = kind.npc {
            if !placed.unborn {
                people.push((placed, kind, id));
            }
            continue;
        }
        let actor =
            Newborn::placed(placed, kind, handles.get(placed.species, bodies).unwrap(), rng);
        let group = group_for(commands, placed.group);
        if placed.unborn {
            unborn.entry(group).or_default().push(actor);
        } else {
            actor.spawn(commands, root, Some(group), None, catalogs, (navigation, configs));
        }
    }
    for (group, members) in unborn {
        commands.entity(group).insert(Unborn(members));
    }
    // The encounters' timers jitter after the placed monsters' rolls.
    super::encounters::spawn_generators(commands, root, &geometry.encounters, rng);
    let average = npcs.average_level();
    let mut placed_actors = std::collections::HashSet::new();
    let mut speakers = Vec::new();
    for (placed, kind, id) in people {
        let Some(person) = npcs.place(commands, id, average, catalogs, &mut placed_actors, rng)
        else {
            continue;
        };
        let actor =
            Newborn::placed(placed, kind, handles.get(placed.species, bodies).unwrap(), rng);
        let group = group_for(commands, placed.group);
        actor.spawn(commands, root, Some(group), Some(person), catalogs, (navigation, configs));
        if catalogs.npcs[id].monster_bound {
            speakers.push((id, person));
        }
    }
    for placement in &geometry.items {
        place_item(commands, root, placement, &catalogs.items[placement.item]);
    }
    speakers
}
