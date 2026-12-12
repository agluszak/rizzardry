//! Loads an item's world model (`data/items3d/<name>.itm`) as an
//! [`ItemModel`]: a version byte (2), then one mesh record (retail
//! `LoadItemFromFile`), textured from `data/items3d/bitmaps`.

use bevy::asset::{AssetLoader, LoadContext, io::Reader};
use bevy::prelude::*;
use bevy::reflect::TypePath;

use super::LoadError;
use super::level_loader::{LoadedTextures, record_parts};
use super::mesh_record::read_mesh_record;
use crate::bytes::Bytes;
use crate::content::items::{ItemModel, ItemModelPart};

#[derive(Default, TypePath)]
pub struct ItmLoader;

impl AssetLoader for ItmLoader {
    type Asset = ItemModel;
    type Settings = ();
    type Error = LoadError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _: &(),
        context: &mut LoadContext<'_>,
    ) -> Result<ItemModel, LoadError> {
        let mut data = Vec::new();
        reader.read_to_end(&mut data).await?;
        let mut bytes = Bytes::new(data.get(1..).unwrap_or_default());
        if data.first() != Some(&2) {
            return Err(bytes.invalid("item model is not version 2").into());
        }
        let record = read_mesh_record(&mut bytes)?;
        let mut textures = LoadedTextures::default();
        let parts = record_parts(context, "", &record, &mut textures, None, None)
            .await
            .into_iter()
            .map(|part| ItemModelPart { mesh: part.mesh, surface: part.surface })
            .collect();
        Ok(ItemModel { parts })
    }

    fn extensions(&self) -> &[&str] {
        &["itm"]
    }
}
