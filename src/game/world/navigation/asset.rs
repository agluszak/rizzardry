//! A level's navmeshes, baked from one collision mesh on demand and cached on disk.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bevy::asset::LoadContext;
use bevy::prelude::*;
use bevy_landmass::{HeightNavigationMesh3d, HeightPolygon, NavMesh3d, NavigationMesh3d};

use super::bake::{BakeInput, NavmeshBakeSettings, SIZE_CLASSES};
use crate::bytes::{Bytes, Truncated};
use crate::content::level::CollisionMesh;

const NAVMESH_EXTENSION: &str = "navmesh";

#[derive(Debug, thiserror::Error)]
pub enum NavmeshAssetError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Truncated(#[from] Truncated),
    #[error("navmesh bake failed: {0}")]
    Bake(String),
    #[error("not a navmesh file of format version {VERSION}")]
    Format,
    #[error("invalid navmesh: {0}")]
    Invalid(String),
}

// The cached file: a magic number, a format version, then the mesh as
// little-endian counts and values.
const MAGIC: &[u8; 4] = b"RZNM";
const VERSION: u32 = 1;
const COLLISION_KEY_FORMAT: u8 = 2;

fn encode(mesh: &NavigationMesh3d) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    let u32 = |out: &mut Vec<u8>, v: usize| out.extend((v as u32).to_le_bytes());
    let vec3s = |out: &mut Vec<u8>, vs: &[Vec3]| {
        u32(out, vs.len());
        for v in vs {
            for c in v.to_array() {
                out.extend(c.to_le_bytes());
            }
        }
    };
    out.extend(VERSION.to_le_bytes());
    vec3s(&mut out, &mesh.vertices);
    u32(&mut out, mesh.polygons.len());
    for (polygon, &kind) in mesh.polygons.iter().zip(&mesh.polygon_type_indices) {
        u32(&mut out, kind);
        u32(&mut out, polygon.len());
        for &v in polygon {
            u32(&mut out, v);
        }
    }
    match &mesh.height_mesh {
        None => out.push(0),
        Some(height) => {
            out.push(1);
            vec3s(&mut out, &height.vertices);
            u32(&mut out, height.polygons.len());
            for p in &height.polygons {
                for v in
                    [p.base_vertex_index, p.vertex_count, p.base_triangle_index, p.triangle_count]
                {
                    out.extend(v.to_le_bytes());
                }
            }
            u32(&mut out, height.triangles.len());
            for t in &height.triangles {
                out.extend(t);
            }
        }
    }
    out
}

fn decode(data: &[u8]) -> Result<NavigationMesh3d, NavmeshAssetError> {
    let mut bytes = Bytes::new(data);
    if &bytes.array::<4>()? != MAGIC || bytes.u32()? != VERSION {
        return Err(NavmeshAssetError::Format);
    }
    let vec3s = |bytes: &mut Bytes| -> Result<Vec<Vec3>, Truncated> {
        let count = bytes.u32()? as usize;
        bytes.records(count, 12, |b| Ok(Vec3::from_array(b.f32s()?)))
    };
    let vertices = vec3s(&mut bytes)?;
    let count = bytes.u32()? as usize;
    let mut polygons = Vec::with_capacity(count.min(bytes.remaining() / 8));
    let mut polygon_type_indices = Vec::with_capacity(polygons.capacity());
    for _ in 0..count {
        polygon_type_indices.push(bytes.u32()? as usize);
        let corners = bytes.u32()? as usize;
        polygons.push(bytes.records(corners, 4, |b| Ok(b.u32()? as usize))?);
    }
    let height_mesh = match bytes.u8()? {
        0 => None,
        _ => {
            let vertices = vec3s(&mut bytes)?;
            let count = bytes.u32()? as usize;
            let polygons = bytes.records(count, 16, |b| {
                Ok(HeightPolygon {
                    base_vertex_index: b.u32()?,
                    vertex_count: b.u32()?,
                    base_triangle_index: b.u32()?,
                    triangle_count: b.u32()?,
                })
            })?;
            let count = bytes.u32()? as usize;
            let triangles = bytes.records(count, 3, |b| b.array::<3>())?;
            Some(HeightNavigationMesh3d { polygons, triangles, vertices })
        }
    };
    Ok(NavigationMesh3d { vertices, polygons, polygon_type_indices, height_mesh })
}

/// Where baked navmeshes are cached, under the asset base path.
pub const CACHE: &str = "imported_assets/navmesh";

/// Bakes all walker size classes from a level's collision.
pub struct NavmeshCache {
    pub cache: PathBuf,
}

pub fn cache_stem(level: &Path, class: usize) -> PathBuf {
    let stem = level.file_stem().unwrap_or_default().to_string_lossy();
    level.with_file_name(format!("{stem}_class{class}"))
}

/// Hash the collision once, rather than serializing it for each size class.
pub fn collision_key(mesh: &CollisionMesh) -> u64 {
    collision_key_with(mesh, &[])
}

fn collision_key_with(
    mesh: &CollisionMesh,
    parts: &[&crate::content::level::PropModelPart],
) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    COLLISION_KEY_FORMAT.hash(&mut hasher);
    let vertex_count =
        mesh.vertices.len() + parts.iter().map(|part| part.collision.vertices.len()).sum::<usize>();
    vertex_count.hash(&mut hasher);
    for v in &mesh.vertices {
        v.to_array().map(f32::to_bits).hash(&mut hasher);
    }
    for part in parts {
        for &v in &part.collision.vertices {
            part.transform.transform_point(v).to_array().map(f32::to_bits).hash(&mut hasher);
        }
    }
    let prop_triangles = parts.iter().map(|part| part.collision.triangles.len()).sum::<usize>();
    (mesh.triangles.len() + prop_triangles).hash(&mut hasher);
    for triangle in &mesh.triangles {
        triangle.hash(&mut hasher);
    }
    let mut base = mesh.vertices.len() as u32;
    for part in parts {
        for triangle in &part.collision.triangles {
            triangle.map(|index| base + index).hash(&mut hasher);
        }
        base += part.collision.vertices.len() as u32;
    }
    (mesh.walkable.len() + prop_triangles).hash(&mut hasher);
    for &walkable in &mesh.walkable {
        walkable.hash(&mut hasher);
    }
    for _ in 0..prop_triangles {
        false.hash(&mut hasher);
    }
    hasher.finish()
}

impl NavmeshCache {
    pub fn navmesh(
        &self,
        level: &Path,
        class: usize,
        collision: &CollisionMesh,
        key: u64,
    ) -> Result<bevy_landmass::ValidNavigationMesh3d, NavmeshAssetError> {
        let baked = std::cell::OnceCell::new();
        self.cached_navmesh(level, class, key, || {
            baked.get_or_init(|| BakeInput::new(collision)).as_ref().map_err(Clone::clone)
        })
    }

    fn cached_navmesh<'a>(
        &self,
        level: &Path,
        class: usize,
        key: u64,
        input: impl FnOnce() -> Result<&'a BakeInput, String>,
    ) -> Result<bevy_landmass::ValidNavigationMesh3d, NavmeshAssetError> {
        let settings = NavmeshBakeSettings { agent_radius: SIZE_CLASSES[class], ..default() };
        let mut hasher = std::hash::DefaultHasher::new();
        (key, format!("{settings:?}"), VERSION).hash(&mut hasher);
        let cached = self
            .cache
            .join(cache_stem(level, class))
            .with_extension(format!("{:016x}.{NAVMESH_EXTENSION}", hasher.finish()));
        if let Some(mesh) = std::fs::read(&cached)
            .ok()
            .and_then(|bytes| decode(&bytes).ok())
            .and_then(|mesh| mesh.validate().ok())
        {
            return Ok(mesh);
        }
        let (mesh, report) =
            input().and_then(|input| input.bake(&settings)).map_err(NavmeshAssetError::Bake)?;
        if report.inverted_polygons > 0 {
            warn!("navmesh dropped folded polygons: {report:?}");
        } else if report != Default::default() {
            info!("navmesh repaired: {report:?}");
        }
        let encoded = encode(&mesh);
        let mesh = mesh.validate().map_err(|e| NavmeshAssetError::Invalid(format!("{e:?}")))?;
        match publish(&cached, &encoded) {
            Ok(()) => remove_superseded(&cached),
            Err(error) => warn!("could not cache {}: {error}", cached.display()),
        }
        Ok(mesh)
    }
}

/// Write `bytes` to `path` whole: to a temporary file, then renamed over it.
fn publish(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(path.parent().expect("a cached file lies in a directory"))?;
    let mut temp = path.as_os_str().to_owned();
    temp.push(format!(".{}.tmp", std::process::id()));
    std::fs::write(&temp, bytes)?;
    std::fs::rename(&temp, path)
}

/// Remove the same input's files under other keys (`<input>.<key>.navmesh`).
/// Another game still using an old key only re-bakes.
fn remove_superseded(current: &Path) {
    let (Some(dir), Some(name)) = (current.parent(), current.file_name().and_then(|n| n.to_str()))
    else {
        return;
    };
    let Some((input, _)) = name.split_once('.') else { return };
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let suffix = format!(".{NAVMESH_EXTENSION}");
    for entry in entries.flatten() {
        let other = entry.file_name();
        let Some(other) = other.to_str() else { continue };
        if other != name
            && other.strip_prefix(input).is_some_and(|rest| rest.starts_with('.'))
            && other.ends_with(&suffix)
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

impl NavmeshCache {
    pub fn from_level(
        &self,
        context: &mut LoadContext<'_>,
        collision: &CollisionMesh,
        props: &[crate::content::level::PropModel],
    ) -> Result<Vec<Handle<NavMesh3d>>, NavmeshAssetError> {
        let path = context.path().path().to_owned();
        let props: Vec<_> =
            props.iter().filter(|prop| prop.collidable).flat_map(|prop| &prop.parts).collect();
        let key = collision_key_with(collision, &props);
        let baked = std::cell::OnceCell::new();
        (0..SIZE_CLASSES.len())
            .map(|class| {
                let mesh = self.cached_navmesh(&path, class, key, || {
                    baked
                        .get_or_init(|| BakeInput::with_props(collision, props.iter().copied()))
                        .as_ref()
                        .map_err(Clone::clone)
                })?;
                Ok(context.add_labeled_asset(
                    format!("walker_{class}"),
                    NavMesh3d { nav_mesh: Arc::new(mesh) },
                ))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::level::PropModelPart;

    #[test]
    fn prebake_and_game_hash_the_same_placed_collision() {
        let triangle = CollisionMesh {
            vertices: vec![Vec3::ZERO, Vec3::X, Vec3::Z],
            triangles: vec![[0, 1, 2]],
            walkable: vec![true],
        };
        let part = PropModelPart {
            transform: Transform::from_xyz(5.0, 3.0, 11.0)
                .with_rotation(Quat::from_rotation_y(0.3)),
            keys: vec![],
            collision: triangle.clone(),
        };
        let mut combined = triangle.clone();
        combined.append(&part.collision, &part.transform, false);
        assert_eq!(collision_key(&combined), collision_key_with(&triangle, &[&part]));
    }
}
