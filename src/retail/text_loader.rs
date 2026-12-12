//! Loads a level's message table from its `.msg` file.

use bevy::asset::{AssetLoader, LoadContext, io::Reader};
use bevy::reflect::TypePath;

use super::LoadError;
use super::strings::read_messages;
use crate::content::ui::TextTable;

#[derive(Default, TypePath)]
pub struct TextLoader;

impl AssetLoader for TextLoader {
    type Asset = TextTable;
    type Settings = ();
    type Error = LoadError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _: &(),
        _: &mut LoadContext<'_>,
    ) -> Result<TextTable, LoadError> {
        let mut data = Vec::new();
        reader.read_to_end(&mut data).await?;
        Ok(TextTable(read_messages(&data).ok_or_else(malformed_messages)?))
    }

    fn extensions(&self) -> &[&str] {
        &["msg"]
    }
}

/// A message file that does not decode.
pub(super) fn malformed_messages() -> LoadError {
    LoadError::Invalid("malformed message file".into())
}
