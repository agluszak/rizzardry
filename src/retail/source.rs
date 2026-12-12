//! The `retail://` Bevy asset source.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use bevy::asset::io::{
    AssetReader, AssetReaderError, AssetSourceBuilder, PathStream, Reader, VecReader,
};
use bevy::tasks::futures_lite::stream;

use super::files::RetailFiles;

pub const RETAIL_SOURCE: &str = "retail";

struct RetailReader(Arc<RetailFiles>);

fn name(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

impl AssetReader for RetailReader {
    async fn read<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
        let (files, name) = (self.0.clone(), name(path));
        // File reads block; keep them off the asset tasks.
        match blocking::unblock(move || files.read(&name)).await {
            Some(Ok(bytes)) => Ok(VecReader::new(bytes)),
            Some(Err(error)) => Err(AssetReaderError::Io(Arc::new(error))),
            None => Err(AssetReaderError::NotFound(path.to_owned())),
        }
    }

    async fn read_meta<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
        // Retail assets never carry Bevy `.meta` files; loaders use defaults.
        Err::<VecReader, _>(AssetReaderError::NotFound(path.to_owned()))
    }

    async fn read_directory<'a>(
        &'a self,
        path: &'a Path,
    ) -> Result<Box<PathStream>, AssetReaderError> {
        let name = name(path);
        if !self.0.is_directory(&name) {
            return Err(AssetReaderError::NotFound(path.to_owned()));
        }
        let children: Vec<PathBuf> =
            self.0.list_directory(&name).into_iter().map(PathBuf::from).collect();
        Ok(Box::new(stream::iter(children)))
    }

    async fn is_directory<'a>(&'a self, path: &'a Path) -> Result<bool, AssetReaderError> {
        Ok(self.0.is_directory(&name(path)))
    }
}

/// The retail installation, read in place.
pub fn retail_source(files: Arc<RetailFiles>) -> AssetSourceBuilder {
    AssetSourceBuilder::new(move || Box::new(RetailReader(files.clone())))
}
