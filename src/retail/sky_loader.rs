//! Loads an uncompiled `.lvl` world, which retail uses for skies, as
//! [`LevelGeometry`]: one mesh record (the dome), then the level sections
//! without sentinels (the clouds, Sun and Moon as props).

use bevy::asset::{AssetLoader, LoadContext, io::Reader};
use bevy::prelude::*;
use bevy::reflect::TypePath;

use super::LoadError;
use super::level_loader::{LoadedTextures, build_props, record_parts};
use super::mesh_record::read_mesh_record;
use super::prop_loader::PropLighting;
use super::sections::read_uncompiled_sections;
use crate::bytes::Bytes;
use crate::content::level::LevelGeometry;
use crate::content::surface::Playback;

#[derive(Default, TypePath)]
pub struct LvlLoader;

impl AssetLoader for LvlLoader {
    type Asset = LevelGeometry;
    type Settings = ();
    type Error = LoadError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _: &(),
        context: &mut LoadContext<'_>,
    ) -> Result<LevelGeometry, LoadError> {
        let mut data = Vec::new();
        reader.read_to_end(&mut data).await?;
        let mut bytes = Bytes::new(&data);
        let record = read_mesh_record(&mut bytes)?;
        let sections = read_uncompiled_sections(&mut bytes)?;
        let mut textures = LoadedTextures::default();
        // The sky is drawn as authored, unlit by the level.
        let lighting = PropLighting { ambient: Vec3::ONE, offset: Vec3::ZERO };

        // The dome's gradients follow the clock; its vertices are already in sky space.
        let parts = record_parts(
            context,
            "",
            &record,
            &mut textures,
            Some(&lighting),
            Some(Playback::Manual),
        )
        .await;
        let props = sections.props.iter().chain(&sections.bitmaps);
        let props = build_props(context, props, &mut textures, &lighting).await;
        Ok(LevelGeometry { parts, props, ..default() })
    }

    fn extensions(&self) -> &[&str] {
        &["lvl"]
    }
}
