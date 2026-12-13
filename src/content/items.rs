//! Item definitions: what every kind of item is, shared by every copy.

use bevy::prelude::*;
use enum_map::{Enum, EnumMap};
use enumset::{EnumSet, EnumSetType};
use num_enum::{IntoPrimitive, TryFromPrimitive};

use super::characters::{Attribute, Gender, Profession, Race, Realm, Skill};
use super::species::Reach;

/// An item definition's stable number (retail's item number).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Deserialize)]
#[serde(transparent)]
pub struct ItemId(pub u16);

impl ItemId {
    pub const LONGSWORD: Self = Self(7);
    pub const BATTLE_AXE: Self = Self(18);
    pub const MACE: Self = Self(22);
    pub const QUARTER_STAFF: Self = Self(82);
    pub const POETS_LUTE: Self = Self(324);
    pub const OMNIGUN_MK_1: Self = Self(599);
}

/// `count` d `sides` + `base`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
pub struct Dice {
    pub count: i32,
    pub sides: i32,
    pub base: i32,
}

/// Ammunition is valued by the bundle of this many (retail
/// `GetItemStackValue`, `CalculateItemTradeValue`).
pub const AMMUNITION_BUNDLE: u32 = 25;

/// Where an item can be worn or wielded, and what it is (retail equipment
/// class; labels 1087..1119 in the string table).
/// Declared in retail's order, so its retail number converts both ways.
#[derive(Debug, Default, EnumSetType, IntoPrimitive, TryFromPrimitive, serde::Deserialize)]
#[enumset(repr = "u32")]
#[repr(u8)]
pub enum EquipClass {
    ShortWeapon,
    ExtendedWeapon,
    ThrownWeapon,
    RangedWeapon,
    Ammunition,
    Shield,
    Torso,
    Legs,
    Head,
    Hands,
    Feet,
    Misc,
    Cloak,
    Instrument,
    Gadget,
    MiscMagic,
    Potion,
    Bomb,
    Powder,
    Spellbook,
    Scroll,
    Food,
    Drink,
    Key,
    Writing,
    #[default]
    Other,
    Dagger,
    LongSword,
    Bipennis,
    BattleAxe,
    Flail,
    Mace,
}

impl EquipClass {
    /// Extra editor-only weapon labels are not merchant equipment classes.
    pub fn merchant_class(self) -> bool {
        !matches!(
            self,
            Self::Dagger
                | Self::LongSword
                | Self::Bipennis
                | Self::BattleAxe
                | Self::Flail
                | Self::Mace
        )
    }
}

/// How an item counts: a stack of identical things, or charges, uses or
/// shots left in one thing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum QuantityKind {
    #[default]
    None,
    Stack,
    Charges,
    Uses,
    Shots,
    /// Retail value 5, which has no label.
    Unlabelled,
}

/// How a blow is struck, in retail's order (its attack mode bits).
#[derive(Debug, Enum, EnumSetType)]
#[enumset(repr = "u16")]
pub enum AttackMode {
    Swing,
    Thrust,
    Bash,
    Berserk,
    Throw,
    Punch,
    Kick,
    Lash,
    Shoot,
}

/// What a blow may do besides its damage, in retail's order (its attack
/// effect slots).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Enum, serde::Deserialize)]
pub enum AttackEffect {
    Sleep,
    Paralyze,
    Poison,
    Hex,
    Disease,
    Kill,
    KnockOut,
    Blind,
    Frighten,
    Swallow,
    Possess,
    DrainHealth,
    DrainStamina,
    DrainSpellPoints,
    Nauseate,
    Insane,
}

/// The percent chance of each effect a blow lands with, and its strength
/// (retail `missile_values` and `missile_magnitude`, which a weapon, its
/// ammunition and a monster's attack all carry).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AttackEffects {
    pub chances: EnumMap<AttackEffect, u32>,
    pub strength: u32,
}

impl AttackEffects {
    /// Combine weapon and ammunition effects; chances stop at certainty.
    pub fn with(mut self, other: &AttackEffects) -> Self {
        for (effect, chance) in &mut self.chances {
            *chance = (*chance + other.chances[effect]).min(100);
        }
        self.strength += other.strength;
        self
    }
}

/// What an item is made from (retail `MergeItems`): two ingredients, in
/// either order, and the skill and level that making it takes, if any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Recipe {
    pub ingredients: [ItemId; 2],
    pub skill: Option<(Skill, u8)>,
}

/// What kind of thing an item is: retail's generic name index
/// (`unidentified_name_index`), which picks its unidentified name, picture
/// and model, and which a few rules single out. Retail has 147 kinds; only
/// those rules name are named here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Deserialize)]
#[serde(transparent)]
pub struct ItemKind(pub u16);

/// What may be held beside a ranged weapon as its ammunition: a kind, of a
/// class when the kind alone does not tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct Ammunition {
    pub kind: ItemKind,
    #[serde(default)]
    pub class: Option<EquipClass>,
}

/// What a kind of ranged weapon takes and how it strikes: its row of
/// `assets/tables/weapons.ron`.
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WeaponKind {
    pub launcher: bool,
    pub fires_weapons: bool,
    pub takes: Vec<Ammunition>,
    pub loaded_by: Option<ItemKind>,
    pub unaided: bool,
    pub single_swing: bool,
    pub sling: bool,
}

/// The omnigun's tiers.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Omnigun {
    /// The item of its first tier; each later tier is the next item.
    pub first: ItemId,
    /// The Gadgeteer level at which each later tier is reached.
    pub levels: Vec<u8>,
    takes: Vec<OmnigunTakes>,
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct OmnigunTakes {
    through: ItemId,
    takes: Vec<Ammunition>,
}

impl Omnigun {
    /// The tier a Gadgeteer of this level has reached, and its item; none
    /// below the first level that raises it.
    pub fn tier(&self, level: u8) -> Option<(ItemId, usize)> {
        let tier = self.levels.iter().take_while(|&&reached| reached <= level).count();
        (tier > 0).then(|| (ItemId(self.first.0 + tier as u16), tier))
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Weapons {
    kinds: std::collections::HashMap<ItemKind, WeaponKind>,
    pub omnigun: Omnigun,
}

/// The table of ranged weapon kinds, which ships with the game.
pub static WEAPONS: std::sync::LazyLock<Weapons> = std::sync::LazyLock::new(|| {
    ron::from_str(include_str!("../../assets/tables/weapons.ron"))
        .expect("assets/tables/weapons.ron is a weapons table")
});

impl Weapons {
    /// What is said of a kind of weapon.
    pub fn kind(&self, kind: ItemKind) -> Option<&WeaponKind> {
        self.kinds.get(&kind)
    }

    /// What an item takes beside it as ammunition: its kind's, or its tier's
    /// if it is an omnigun.
    pub fn takes(&self, item: ItemId, kind: ItemKind) -> &[Ammunition] {
        let tier = self.omnigun.takes.iter().find(|tier| item <= tier.through);
        match tier.filter(|_| item >= self.omnigun.first) {
            Some(tier) => &tier.takes,
            None => self.kind(kind).map_or(&[], |row| &row.takes),
        }
    }
}

impl ItemKind {
    pub const DAGGER: Self = Self(0x00);
    pub const LONGBOW: Self = Self(0x0b);
    pub const CROSSBOW: Self = Self(0x0c);
    pub const SLING: Self = Self(0x0d);
    pub const SHURIKEN: Self = Self(0x15);
    pub const ARROW: Self = Self(0x16);
    pub const SLING_STONE: Self = Self(0x17);
    pub const GREATBOW: Self = Self(0x25);
    pub const QUARREL: Self = Self(0x53);
    pub const POWER_GLOVE: Self = Self(0x68);
    pub const PHASER: Self = Self(0x6e);
    pub const DARTS: Self = Self(0x70);
    pub const POWDER_SHOT: Self = Self(0x71);
    pub const MUSKET: Self = Self(0x72);
    /// The thrown-weapon category used by Shuriken, Death Star and Boomerang Shuriken.
    /// The separate SHURIKEN category has no items in the original database.
    pub const THROWING_SHURIKEN: Self = Self(0x7e);
    /// The Gadgeteer's omnigun, whose twelve tiers are items 599 to 610.
    pub const OMNIGUN: Self = Self(0x83);
    /// Retail generic label "PowerPak".
    pub const POWER_PACK: Self = Self(0x84);
    pub const ROCKET: Self = Self(0x8f);
    pub const ROCKET_LAUNCHER: Self = Self(0x90);
    /// Retail generic label "Flame Thrower".
    pub const FLAME_THROWER: Self = Self(0x91);
    /// Retail generic label "Fuel".
    pub const FUEL: Self = Self(0x92);
}

#[derive(Clone, Debug, Default)]
pub struct ItemDefinition {
    pub id: ItemId,
    pub name: String,
    /// What it is called before it is identified ("Dagger (Unidentified)").
    pub unidentified_name: String,
    /// What kind of thing it is: which unidentified name it shows, and what
    /// it may be held or loaded with.
    pub kind: ItemKind,
    /// Generic kind without the unidentified annotation (for assay/type labels).
    pub kind_name: String,
    /// The item's picture, a retail path such as `data/items/dagger.sti`.
    pub image: String,
    /// Its model lying in the world, such as `data/items3d/dagger.itm`.
    pub model: String,
    pub class: EquipClass,
    /// Identified as soon as the party has it.
    pub auto_identify: bool,
    /// A quest item the party may not throw away.
    pub crucial: bool,
    pub merchant_cannot_sell: bool,
    pub identify_difficulty: u8,
    pub two_handed: bool,
    /// May be wielded in the off hand.
    pub off_hand: bool,
    pub container: bool,
    pub weapon_skill: Option<Skill>,
    /// How far a weapon attacks; two weapons in one set share it.
    pub reach: Reach,
    pub damage: Dice,
    /// The ways it strikes; one is chosen per attack.
    pub attack_modes: EnumSet<AttackMode>,
    /// What its blows may do besides damage.
    pub effects: AttackEffects,
    /// The monster kind it slays for an extra damage die.
    pub slays: Option<super::species::MonsterKind>,
    /// Swings it adds to each attack.
    pub extra_swings: i32,
    /// What it is made of, for the sound of a blow on it (a column of the
    /// hit-sound table, 0 to 11).
    pub material: u8,
    /// How it sounds swung and striking (a row of the hit-sound table), if
    /// at all.
    pub sound_class: Option<u8>,
    /// Thrown, it is not used up.
    pub never_depletes: bool,
    pub damage_bonus: i32,
    pub hit_bonus: i32,
    pub armor_class_bonus: i32,
    /// The spell it casts when used, at its own power.
    pub spell: Option<super::spells::ItemSpell>,
    /// How it is used, which decides the skill its spell is cast with.
    pub use_type: UseType,
    pub must_equip_to_use: bool,
    /// Authored health, stamina and spell-point regeneration rates.
    pub regeneration: [i8; 3],
    /// Resistance modifiers while equipped, by magical realm.
    pub resistance_bonus: EnumMap<Realm, i8>,
    pub quantity: QuantityKind,
    /// Rolled when the item is created.
    pub initial_quantity: Dice,
    /// The largest stack retail merges into.
    pub stack_limit: u8,
    /// Who may use it.
    pub professions: EnumSet<Profession>,
    pub races: EnumSet<Race>,
    pub genders: EnumSet<Gender>,
    /// What its user needs at least; 0 for nothing.
    pub attribute_minimums: EnumMap<Attribute, u8>,
    pub skill_minimums: EnumMap<Skill, u8>,
    pub value: u32,
    /// Tenths of a pound.
    pub weight: u16,
    /// Retail's "binds on equip" byte; the assay screen shows it means cursed.
    pub cursed: bool,
    /// What it is made from, for an item that is made.
    pub recipe: Option<Recipe>,
}

impl ItemDefinition {
    /// Initial quantity when handed over fully supplied, without a roll.
    pub fn full_quantity(&self) -> u16 {
        if self.quantity == QuantityKind::None { 1 } else { self.initial_quantity.maximum() as u16 }
    }

    /// Its name as the party knows it: the true one once identified.
    pub fn known_name(&self, identified: bool) -> &str {
        if identified { &self.name } else { &self.unidentified_name }
    }

    pub fn requires_worn(&self) -> bool {
        use EquipClass::*;
        self.must_equip_to_use
            || matches!(
                self.class,
                ShortWeapon
                    | ExtendedWeapon
                    | RangedWeapon
                    | ThrownWeapon
                    | Ammunition
                    | Misc
                    | Head
                    | Torso
                    | Legs
                    | Hands
                    | Feet
                    | Cloak
                    | Shield
            )
    }

    /// Retail preserves an exhausted item only when it still has these properties.
    pub fn keeps_empty(&self) -> bool {
        !self.attack_modes.is_empty()
            || self.armor_class_bonus != 0
            || self.cursed
            || self.resistance_bonus.values().any(|&value| value != 0)
            || self.regeneration.iter().any(|&value| value != 0)
    }
}

/// Every item definition, by id.
/// How an item is used (retail record 0x42, `ubUseType`), and the skill
/// casting its spell takes (retail `g_item_spell_presentation`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UseType {
    #[default]
    None,
    /// Wands, rods and charged worn items.
    Charged,
    Scroll,
    Spellbook,
    Food,
    Potion,
    Instrument,
    /// Bombs and powders.
    Thrown,
    Gadget,
    Flamethrower,
}

impl UseType {
    /// The skill its spell is cast with; none for potions and food, whose
    /// spells never fail.
    pub fn skill(self) -> Option<Skill> {
        match self {
            UseType::Charged | UseType::Scroll => Some(Skill::Artifacts),
            UseType::Instrument => Some(Skill::Music),
            UseType::Thrown => Some(Skill::ThrowingAndSling),
            UseType::Gadget => Some(Skill::Engineering),
            UseType::Flamethrower => Some(Skill::ModernWeapon),
            UseType::None | UseType::Spellbook | UseType::Food | UseType::Potion => None,
        }
    }
}

#[derive(Debug, Default)]
pub struct ItemCatalog(pub Vec<ItemDefinition>);

impl ItemCatalog {
    pub fn get(&self, id: ItemId) -> Option<&ItemDefinition> {
        self.0.get(usize::from(id.0))
    }
}

/// The definition of an item that exists: every stack is made from one.
impl std::ops::Index<ItemId> for ItemCatalog {
    type Output = ItemDefinition;
    fn index(&self, id: ItemId) -> &ItemDefinition {
        &self.0[usize::from(id.0)]
    }
}

/// A loot table: weighted items and how many to draw.
#[derive(Clone, Debug)]
pub struct LootTable {
    pub name: String,
    /// Items and weights; weight 0 always drops.
    pub entries: Vec<(ItemId, u8)>,
    /// Draw only items fit for the party's level.
    pub level_scaled: bool,
    pub item_count: Dice,
    pub gold: Dice,
}

#[derive(Debug, Default)]
pub struct LootTables(pub Vec<LootTable>);

/// What an item looks like lying in the world (retail `.itm`).
#[derive(Asset, TypePath, Debug)]
pub struct ItemModel {
    pub parts: Vec<ItemModelPart>,
}

/// One material's faces of an item model.
#[derive(Debug)]
pub struct ItemModelPart {
    pub mesh: Handle<Mesh>,
    pub surface: super::surface::Surface,
}
