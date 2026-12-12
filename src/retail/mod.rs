//! Decoding of the user's retail installation.
//!
//! Gameplay never sees archive offsets or packed records: this module turns
//! them into typed records and native Bevy assets.

pub mod automap;
mod bitmap_font;
pub mod credits;
pub mod encounters;
pub mod files;
pub mod hit_sounds;
pub mod item_model_loader;
pub mod items;
pub mod keyframes;
pub mod level_loader;
pub mod links;
pub mod mesh_record;
pub mod mipmaps;
pub mod monster;
pub mod monster_loader;
pub mod navmesh;
pub mod npcs;
pub mod oct;
pub mod path;
pub mod pcx_loader;
pub mod playlist;
pub mod population;
pub mod prop;
pub mod prop_loader;
pub mod pvl;
pub mod record;
pub mod scripts;
pub mod sections;
pub mod sky_loader;
pub mod slf;
pub mod source;
pub mod space;
pub mod species;
pub mod spells;
pub mod stci;
pub mod sti_loader;
pub mod strings;
pub mod texture_loader;
pub mod trigger;

use std::sync::Arc;

use bevy::asset::AssetApp;
use bevy::prelude::*;

use crate::bytes::{DecodeError, Truncated};
use crate::content::level::{LevelDefinition, LevelGeometry};

/// Why a retail asset failed to load.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Read(#[from] bevy::asset::ReadAssetBytesError),
    #[error(transparent)]
    Decode(#[from] DecodeError),
    #[error(transparent)]
    Texture(#[from] bevy::image::TextureError),
    /// Well-formed data the game cannot use.
    #[error("{0}")]
    Invalid(String),
}

impl From<Truncated> for LoadError {
    fn from(error: Truncated) -> Self {
        LoadError::Decode(error.into())
    }
}

/// The installation-wide databases have one owner and are read once.
pub(crate) fn catalogs(
    files: &files::RetailFiles,
) -> Result<crate::game::data::Catalogs, LoadError> {
    use crate::content::paths;
    let read = |asset: &'static str| {
        let path = asset.trim_start_matches("retail://");
        files.read(path).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, path))?
    };
    let strings = strings::read_string_table(&read(paths::STRINGS)?)?;
    Ok(crate::game::data::Catalogs {
        items: items::read_item_catalog(&read(paths::ITEMS)?, &strings)?,
        loot: items::read_loot_tables(&read(paths::LOOT_TABLES)?)?,
        species: crate::content::species::MonsterCatalog(species::read_species(&read(
            paths::SPECIES,
        )?)?),
        spells: spells::read_spell_catalog(&read(paths::SPELLS)?)?,
        npcs: npcs::read_npcs(&read(paths::NPCS)?)?,
        facts: npcs::read_facts(&read(paths::FACTS)?)?,
        strings: crate::content::ui::TextTable(strings.into_iter().map(Some).collect()),
    })
}

/// Decode a retail file without requesting any other assets.
#[derive(TypePath)]
pub(crate) struct Decode<A: Asset>(
    pub &'static [&'static str],
    pub fn(&[u8]) -> Result<A, LoadError>,
);

impl<A: Asset> bevy::asset::AssetLoader for Decode<A> {
    type Asset = A;
    type Settings = ();
    type Error = LoadError;

    async fn load(
        &self,
        reader: &mut dyn bevy::asset::io::Reader,
        _: &(),
        _: &mut bevy::asset::LoadContext<'_>,
    ) -> Result<A, LoadError> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        (self.1)(&bytes)
    }

    fn extensions(&self) -> &[&str] {
        self.0
    }
}

/// Registers the `retail://` asset source and retail format loaders.
///
/// Must be added before `DefaultPlugins`: Bevy requires asset sources to be
/// registered before `AssetPlugin` builds the server.
pub struct RetailPlugin {
    pub files: Arc<files::RetailFiles>,
}

impl Plugin for RetailPlugin {
    fn build(&self, app: &mut App) {
        app.register_asset_source(source::RETAIL_SOURCE, source::retail_source(self.files.clone()));
    }

    fn finish(&self, app: &mut App) {
        use crate::game::world::navigation::asset::{CACHE, NavmeshCache};
        app.init_asset::<LevelDefinition>()
            .register_asset_loader(level_loader::PvlDefinitionLoader {
                encounter_tables: self
                    .files
                    .read(crate::content::paths::ENCOUNTER_TABLES.trim_start_matches("retail://"))
                    .ok_or_else(|| "missing encountertables.dbs".to_owned())
                    .and_then(|bytes| {
                        encounters::read_tables(&bytes.map_err(|e| e.to_string())?)
                            .map(Into::into)
                            .map_err(|e| e.to_string())
                    }),
                navigation: Some(NavmeshCache {
                    cache: bevy::asset::io::file::FileAssetReader::get_base_path().join(CACHE),
                }),
            })
            .init_asset::<crate::content::monster::MonsterBody>()
            .register_asset_loader(monster_loader::BODY_LOADER)
            .init_asset::<crate::content::npcs::DialogueScript>()
            .register_asset_loader(Decode(&["nsf"], npcs::read_dialogue))
            .init_asset::<crate::content::scripts::MonsterScript>()
            .register_asset_loader(Decode(&["msf"], |b| {
                Ok(crate::content::scripts::MonsterScript::parse(&String::from_utf8_lossy(b)))
            }))
            .init_asset::<crate::content::spells::SpellText>()
            .register_asset_loader(Decode(&["dbs"], spells::spell_text))
            .init_asset::<crate::content::ui::TextTable>()
            .register_asset_loader(Decode(&["msg"], |bytes| {
                Ok(crate::content::ui::TextTable(
                    strings::read_messages(bytes).ok_or_else(strings::malformed_messages)?,
                ))
            }));
    }
}

/// Render and audio content loaders, installed only by rendered app composition.
pub struct RetailPresentationPlugin;

impl Plugin for RetailPresentationPlugin {
    fn build(&self, app: &mut App) {
        app.init_asset::<LevelGeometry>()
            .init_asset_loader::<level_loader::PvlLoader>()
            .init_asset_loader::<sky_loader::LvlLoader>()
            .init_asset::<crate::content::monster::MonsterModel>()
            .init_asset_loader::<monster_loader::MlsLoader>()
            .init_asset::<crate::content::ui::Credits>()
            .register_asset_loader(Decode(&["txt"], credits::decode))
            .init_asset::<bevy::text::Font>()
            .init_asset::<crate::content::ui::SpriteSheet>()
            .init_asset_loader::<sti_loader::StiLoader>()
            .register_asset_loader(Decode(&["pcx"], |bytes| Ok(pcx_loader::decode(bytes)?)))
            .init_asset::<crate::content::items::ItemModel>()
            .init_asset_loader::<item_model_loader::ItmLoader>()
            .init_asset::<crate::content::music::Playlist>()
            .register_asset_loader(Decode(&["mpl"], |b| {
                Ok(playlist::read_playlist(&String::from_utf8_lossy(b)))
            }))
            .init_asset::<crate::content::hit_sounds::HitSounds>()
            .register_asset_loader(Decode(&["txt"], |b| {
                Ok(hit_sounds::read_hit_sounds(&String::from_utf8_lossy(b)))
            }))
            .init_asset::<texture_loader::RetailTexture>()
            .init_asset_loader::<texture_loader::RetailTextureLoader>();
    }
}

mod particles;
