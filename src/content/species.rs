//! Monster species read from `monsters.dbs`.

use bevy::prelude::*;
use enum_map::EnumMap;
use enumset::EnumSet;

use super::characters::BodyPart;
use super::items::{AttackEffects, AttackMode, Dice};

/// Retail monster categories, named by StringData entries 0x578..=0x598.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, num_enum::TryFromPrimitive, serde::Deserialize,
)]
#[repr(u8)]
pub enum MonsterKind {
    #[default]
    Fighter = 0,
    Wizard = 1,
    Priest = 2,
    Rogue = 3,
    Ranger = 4,
    Alchemist = 5,
    Bard = 6,
    Psionic = 7,
    Valkyrie = 8,
    Bishop = 9,
    Lord = 10,
    Samurai = 11,
    Monk = 12,
    Ninja = 13,
    Giant = 14,
    Tiny = 15,
    Beast = 16,
    Plant = 17,
    Insect = 18,
    Vapor = 19,
    Undead = 20,
    Demon = 21,
    Android = 22,
    SeaMonster = 23,
    Dragon = 24,
    Myth = 25,
    Robot = 26,
    Deity = 27,
    Spirit = 28,
    Flyer = 29,
    Swimmer = 30,
    Gadgeteer = 31,
    Reptile = 32,
}

/// How far an attack reaches (retail range category).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reach {
    #[default]
    Touch,
    Short,
    Long,
    Extreme,
}

impl Reach {
    /// The furthest a target may be, in metres: 2, 4, 25 or 50.
    pub fn metres(self) -> f32 {
        match self {
            Reach::Touch => 2.0,
            Reach::Short => 4.0,
            Reach::Long => 25.0,
            Reach::Extreme => 50.0,
        }
    }
}

/// Monster attack announcements, named by retail strings 0x618..=0x63d.
#[derive(Clone, Copy, Debug, PartialEq, Eq, num_enum::TryFromPrimitive)]
#[repr(u8)]
pub enum AttackWord {
    Silent = 0,
    Verb = 1,
    Throw = 2,
    Shoot = 3,
    Claw = 4,
    Bite = 5,
    TailSweep = 6,
    Sting = 7,
    Touch = 8,
    Grapple = 9,
    Punch = 10,
    Kick = 11,
    Stomp = 12,
    Stare = 14,
    Bash = 15,
    Charge = 16,
    Peck = 17,
    Spit = 18,
}

impl AttackWord {
    pub fn text_id(self) -> usize {
        const FIRST_VERB: usize = 0x619;
        FIRST_VERB + 2 * self as usize
    }
}

/// Monster weapon labels from the original retail string table (0x5b8..0x617).
#[derive(Clone, Copy, Debug, PartialEq, Eq, num_enum::TryFromPrimitive)]
#[repr(u8)]
pub enum MonsterWeapon {
    Unarmed = 0,
    ThornySpikes = 1,
    PoisonSpikes = 2,
    ShockRod = 3,
    StunRod = 4,
    PsiRod = 5,
    Walriblade = 6,
    Musket = 7,
    LongStaff = 8,
    WillowArrow = 9,
    Spear = 10,
    Naginata = 11,
    SpearPlus2 = 12,
    TracerBolt = 13,
    LaserBolt = 14,
    BlasterBolt = 15,
    BiteDagger = 16,
    Baselard = 17,
    VorpalBlade = 18,
    LaserSpear = 19,
    StunLance = 20,
    Disruptor = 21,
    PainStick = 22,
    Webbing = 23,
    Tongue = 24,
    Blunderbuss = 25,
    Rhinablade = 26,
    Dagger = 27,
    QuarterStaff = 28,
    LancePlus2 = 29,
    Stone = 30,
    PoisonDart = 31,
    HunterArrow = 32,
    HeavyBlaster = 33,
    SkullDagger = 34,
    Dongfu = 35,
    DeathStar = 36,
    BowelRaker = 37,
    Lance = 38,
    AwlPike = 39,
    NoDachi = 40,
    Claymore = 41,
    MangClub = 42,
    PhaserBolt = 43,
    Tentacle = 44,
    BarbedArrow = 45,
    MysticArrow = 46,
    CaneofCorpus = 47,
    Boulder = 48,
    PlasmaCannon = 49,
    LaserCannon = 50,
    LaserSpearPlus3 = 51,
    #[num_enum(alternatives = [59])]
    ChromaGlove = 52,
    PhaserPistol = 53,
    PowerGlove = 54,
    WhiteSword = 55,
    SpectralRay = 56,
    BushidoBlade = 57,
    CrookedStaff = 58,
    Enchantment = 60,
    Longsword = 61,
    Flamberge = 62,
    Zweihander = 63,
    BattleAxe = 64,
    WarScepter = 65,
    FaerieStick = 66,
    RapaxSword = 67,
    PoisonArrow = 68,
    FireBarb = 69,
    DeathRod = 70,
    SpectralBlade = 71,
    AlderStaff = 72,
    GiantStones = 73,
    Mace = 74,
    StunMace = 75,
    DisruptorMace = 76,
    RoyalScepter = 77,
    Goo = 78,
    Venom = 79,
    Stinger = 80,
    Tusks = 81,
    Hammer = 82,
    FireStaff = 83,
    RottingFlesh = 84,
    EnergyBolt = 85,
    NeuroBolt = 86,
    PlasmaBolt = 87,
    PhantomSpear = 88,
    StoneClub = 89,
    Cestus = 90,
    Pseudopod = 91,
    Talon = 92,
    Scimitar = 93,
    Shuriken = 94,
    SpiritStaff = 95,
}

/// One of a species' attacks.
#[derive(Clone, Debug, PartialEq)]
pub struct MonsterAttack {
    pub word: AttackWord,
    /// The attack's weapon name (retail `ubWeaponNameIndex`), 0 for none.
    /// A named attack adds a preposition to its announcement.
    pub weapon: MonsterWeapon,
    pub reach: Reach,
    pub score: u8,
    pub modes: EnumSet<AttackMode>,
    pub damage: Dice,
    /// What its blows may do besides damage.
    pub effects: AttackEffects,
    /// How it sounds striking (a row of the hit-sound table), if at all.
    pub sound_class: Option<u8>,
}

impl MonsterAttack {
    pub fn named(&self) -> bool {
        self.weapon != MonsterWeapon::Unarmed
    }

    /// Modern ranged weapons halve the fatigue penalty to their aim.
    pub fn tires_little(&self) -> bool {
        use MonsterWeapon::*;
        matches!(
            self.weapon,
            Musket
                | TracerBolt
                | LaserBolt
                | BlasterBolt
                | Disruptor
                | Blunderbuss
                | HeavyBlaster
                | PhaserBolt
                | PlasmaCannon
                | LaserCannon
                | ChromaGlove
                | PhaserPistol
                | PowerGlove
                | SpectralRay
                | EnergyBolt
                | NeuroBolt
                | PlasmaBolt
        )
    }
}

/// A species' attributes, which the attack rolls compare with a
/// character's.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MonsterAttributes {
    pub strength: u8,
    pub intelligence: u8,
    pub dexterity: u8,
    pub speed: u8,
    pub senses: u8,
}

/// One of a species' places where a hit can land.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SpeciesPlace {
    /// How often a hit lands here, in a hundred.
    pub chance: u8,
    /// What guards it beyond its armour overall.
    pub cover: i32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Species {
    /// What it is ("Ironskin Crocodile"), once the party knows.
    pub name: String,
    pub name_plural: String,
    /// What it looks like until then ("Crocodile").
    pub generic_name: String,
    pub generic_plural: String,
    /// `data/monsters/<model>.mls`.
    pub model: String,
    /// Rangers see the party further according to their level.
    pub level_sight: bool,
    /// The creature category used for targeting, slaying and immunities.
    pub kind: MonsterKind,
    /// An NPC's record: its loot is its NPC's, not the treasure table.
    pub npc: Option<super::npcs::NpcId>,
    /// Percent taken off every hit.
    pub damage_reduction: u8,
    /// Easier to hit from behind, and it blocks blows that barely land
    /// (retail monster flag 0x02).
    pub vulnerable_from_behind: bool,
    /// Nothing kills it outright.
    pub death_immune: bool,
    /// Excluded from spell/attack target sweeps.
    pub untargetable: bool,
    /// Monster Editor concealment rating used outside combat.
    pub camouflage: u8,
    pub attributes: MonsterAttributes,
    pub hit_points: Dice,
    pub stamina: Dice,
    /// Health and stamina gained a game minute, or lost when negative.
    pub health_regeneration: i8,
    pub stamina_regeneration: i8,
    /// Killing it is something to speak of (retail `significant_kill`).
    pub notable: bool,
    /// What its death costs its killers with its faction, where that is not
    /// by how often they have offended.
    pub offence: Option<i32>,
    pub initiative: u8,
    pub attacks_per_round: u8,
    pub swings_per_round: u8,
    pub attacks: Vec<MonsterAttack>,
    /// Where its hits land on a character (%).
    pub hits_on_party: EnumMap<BodyPart, u8>,
    /// Its armour overall; higher is better guarded.
    pub armour: i32,
    /// Its own seven places, whose names depend on its build (Wing, Tail,
    /// Head, Body, Leg, Hand, Foot for most).
    pub places: [SpeciesPlace; 7],
    /// The place a hit lands on that the chances do not place.
    pub trunk: usize,
    /// What it has against each way of attacking; higher is better guarded.
    pub against: EnumMap<AttackMode, i32>,
    pub experience: u32,
    /// The level the rules use.
    pub level: u8,
    /// The level the party is shown, which decides how much of its health
    /// they can tell.
    pub display_level: u8,
    pub gold: Dice,
    /// What it may leave behind, in retail's slot order.
    pub treasure: Vec<Treasure>,
    /// Its own resistance per realm (%).
    pub resistances: EnumMap<super::characters::Realm, u8>,
    /// Authored disposition (retail `hostility_radius`): hostile on sight,
    /// neutral, or neutral until the party comes within this many metres.
    pub disposition: Disposition,
    /// What it is made of, for the sound of a blow on it (a column of the
    /// hit-sound table, 0 to 11).
    pub material: u8,
    /// Retail faction (0 is unaligned); only unaligned species use the
    /// hostility radius.
    pub faction: i32,
    /// How far it moves in one combat action: this many times 20 metres
    /// (retail `combat_move_range`, `MonsterManager.cpp:620-633`).
    pub combat_move_range: f32,
    /// Which words name it (retail `name_group`): 0 he, 1 she, 2 it, 3
    /// they.
    pub pronouns: u8,
    /// How it carries itself in a fight.
    pub temper: Temper,
    pub magic: MonsterMagic,
    pub special: SpecialAttack,
    /// How many come when a group of it is called up (retail
    /// `group_size_dice`): a summoning, a random encounter.
    pub group_size: Dice,
    /// A group of it starts unborn, until something births it (retail
    /// record `unborn`).
    pub unborn: bool,
    /// Groups that may come along when it comes as a random encounter, each
    /// at its chance (%) (retail `companions`).
    pub companions: [Option<(u32, u8)>; 2],
}

/// A species' special attack: a breath, a gaze or a summoning (retail
/// record 0xe3, 0xe1 and 0x15c). Retail names its chance `flee_chance`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpecialAttack {
    /// Which one, if it has one.
    pub kind: Option<SpecialAttackKind>,
    /// The chance (%) it makes it at its turn while it can strike someone.
    pub chance: u8,
    /// The rounds it waits before the next.
    pub cooldown: u8,
}

/// One of retail's special attacks (record 0xe3), named by what retail's
/// tables define it to do: its effects and the realm they are resisted by,
/// or the species it summons. Retail's own names for them are strings in
/// its data (`g_monster_special_attack_name_ids`, for rows 1 to 11 only)
/// and are not recovered here; two rows with the same definition keep
/// their order. The discriminant is the record's byte.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, num_enum::TryFromPrimitive, serde::Deserialize,
)]
#[repr(u8)]
pub enum SpecialAttackKind {
    BlindingWater = 1,
    BlindingWaterSecond = 2,
    HarmAndDrainDivine = 3,
    TiringWater = 4,
    FearAndInsanityMental = 5,
    FearAndTurncoatDivine = 6,
    FearMental = 7,
    WoundAndTireFire = 8,
    WoundFire = 9,
    /// Its wound is not resisted.
    InsanityAndWoundMental = 10,
    InsanityAndTurncoatDivine = 11,
    InsanityMental = 12,
    IrritationEarth = 13,
    IrritationAir = 14,
    NauseaEarth = 15,
    NauseaAir = 16,
    ParalysisMental = 17,
    ParalysisEarth = 18,
    PoisonAndIrritationWater = 19,
    PoisonAndWoundWater = 20,
    SleepAir = 21,
    SlowAndParalysisWater = 22,
    SlowEarth = 23,
    SummonsSpecies153 = 24,
    SummonsSpecies149 = 25,
    SummonsSpecies150 = 26,
    SummonsSpecies151 = 27,
    SummonsSpecies152 = 28,
    SummonsSpecies148 = 29,
    WoundWater = 30,
    SummonsSpecies12 = 31,
}

impl SpecialAttackKind {
    /// The kind a record names; none for 0 or a byte past retail's tables.
    pub fn from_record(byte: u8) -> Option<Self> {
        Self::try_from(byte).ok()
    }

    /// Its row in retail's tables, which also numbers its name.
    pub fn row(self) -> u8 {
        self as u8
    }
}

/// The spells a species casts in a fight (retail record 0xe0, 0x14d,
/// 0x26f).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MonsterMagic {
    /// The chance (%) it casts at its turn while it can strike someone;
    /// none never casts.
    pub chance: u8,
    /// Its ten spell slots; later slots weigh more.
    pub spells: [Option<super::spells::SpellId>; 10],
    /// What its casting stands on, in place of a caster's skill (retail
    /// `sp_budget`).
    pub budget: i32,
}

/// How a species carries itself in a fight (retail `UpdateMonsterAI`,
/// `MonsterAdvanceChance`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Temper {
    /// The chance (%) it runs for its life at its turn (retail record byte
    /// 0xe2); without one, a craven species always runs.
    pub flee_chance: u8,
    /// Its Combat Morale is the Monster Editor's first (retail record byte
    /// 0x1c0 is 0).
    pub craven: bool,
    /// It keeps its place hidden rather than withdraw while neutral
    /// (retail record byte 0x249).
    pub camouflaged: bool,
    /// It stands off and casts rather than close in (retail record byte
    /// 0x1b9).
    pub prefers_range: bool,
    /// Its Combat Morale is the editor's third (2) and its Combat
    /// Behaviour not the fourth (3): a clever one may hold back from
    /// attacking (retail `BuildMonsterActionQueue`).
    pub wary: bool,
    /// It may guard a stronger fellow in trouble (retail monster flag 0x04).
    pub bodyguard: bool,
}

/// How a species meets the party before anything provokes it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Disposition {
    #[default]
    Hostile,
    Neutral,
    /// Neutral until the party is within this many metres.
    HostileWithin(f32),
}

impl Species {
    /// What the party calls one of these, or a group of `count` (retail
    /// `GetMonsterName`, `GetMonsterGroupName`): its own name once its
    /// group is identified, its look before.
    pub fn shown_name(&self, identified: bool, count: usize) -> &str {
        match (identified, count == 1) {
            (true, true) => &self.name,
            (true, false) => &self.name_plural,
            (false, true) => &self.generic_name,
            (false, false) => &self.generic_plural,
        }
    }
}

/// One of a species' treasure slots (retail `W8MonsterTreasureEntry`): it
/// drops with `chance` percent, `dice` times.
#[derive(Clone, Debug, PartialEq)]
pub struct Treasure {
    pub drop: Drop,
    pub chance: u8,
    pub dice: Dice,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drop {
    Item(super::items::ItemId),
    /// Items from this loot table.
    Table(u16),
    /// A slot of another type (176 retail slots are 205): rolled for, but
    /// drops nothing.
    Nothing,
}

/// Every species, by retail record number.
#[derive(Debug, Default)]
pub struct MonsterCatalog(pub Vec<Species>);

impl MonsterCatalog {
    /// The species of record number `species`.
    pub fn kind(&self, species: u32) -> Option<&Species> {
        self.0.get(species as usize)
    }

    /// The first authored species for a named person.
    pub fn for_npc(&self, id: crate::content::npcs::NpcId) -> Option<(u32, &Species)> {
        self.0
            .iter()
            .enumerate()
            .find_map(|(i, kind)| (kind.npc == Some(id)).then_some((i as u32, kind)))
    }
}

/// The species of a monster that exists: every one is spawned from one.
impl std::ops::Index<u32> for MonsterCatalog {
    type Output = Species;
    fn index(&self, species: u32) -> &Species {
        &self.0[species as usize]
    }
}
