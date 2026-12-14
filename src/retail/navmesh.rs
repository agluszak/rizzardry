//! Navmesh collision decoded from retail `.oct` and `.pvl` files.

use super::files::RetailFiles;
use super::oct::read_collision;
use super::prop::PROP_COLLIDABLE;
use super::prop_loader::{parts, record_collision};
use super::pvl::compiled_level_end;
use super::sections::read_sections;
use crate::bytes::{Bytes, DecodeError};
use crate::content::level::CollisionMesh;

/// The level's solid collision surfaces, plus its collidable props and
/// bitmaps in their rest pose, as the level gives them colliders.
pub fn level_collision(files: &RetailFiles, level: &str) -> Result<CollisionMesh, String> {
    let read = |name: &str| {
        files
            .read(name)
            .ok_or_else(|| format!("{name}: missing"))?
            .map_err(|error| error.to_string())
    };
    let octree = std::path::Path::new(level).with_extension("oct");
    let octree = read(&octree.to_string_lossy())?;
    let level = read(level)?;
    decode_collision(&octree, &level).map_err(|error| error.to_string())
}

fn decode_collision(octree: &[u8], level: &[u8]) -> Result<CollisionMesh, DecodeError> {
    let mut collision = read_collision(octree)?.solid_mesh();
    let sections = read_sections(&mut Bytes::new(&level[compiled_level_end(level)?..]))?;
    for prop in
        sections.props.iter().chain(&sections.bitmaps).filter(|p| p.flags & PROP_COLLIDABLE != 0)
    {
        for (record, _, transform) in parts(prop) {
            collision.append(&record_collision(record), &transform, false);
        }
    }
    Ok(collision)
}
