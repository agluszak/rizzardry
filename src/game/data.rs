//! The retail databases the rules read, loaded once.

use bevy::prelude::*;

use crate::content::items::{ItemCatalog, LootTables};
use crate::content::npcs::{FactCatalog, NpcCatalog};
use crate::content::species::MonsterCatalog;
use crate::content::spells::SpellCatalog;

/// The databases loaded from a retail installation before a game starts.
#[derive(Resource, Debug, Default)]
pub struct Catalogs {
    pub items: ItemCatalog,
    pub loot: LootTables,
    pub species: MonsterCatalog,
    pub spells: SpellCatalog,
    pub npcs: NpcCatalog,
    pub facts: FactCatalog,
    pub strings: crate::content::ui::TextTable,
}
