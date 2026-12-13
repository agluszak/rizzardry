//! Loads a retail monster species (`data/monsters/<name>.mls`) and its
//! cycles as a [`MonsterModel`]. Body metadata has its own typed loader,
//! which finishes without reading cycles or constructing render assets.

use std::collections::HashMap;

use bevy::asset::{AssetLoader, LoadContext, io::Reader};
use bevy::camera::primitives::Aabb;
use bevy::mesh::morph::{MAX_MORPH_WEIGHTS, MorphAttributes};
use bevy::prelude::*;
use bevy::reflect::TypePath;

use super::LoadError;
use super::level_loader::{LoadedTextures, load_material, sibling};
use super::mesh_record::FACE_TWO_SIDED;
use super::monster::{MonsterCycle, read_body, read_cycle, read_cycles};
use super::prop_loader::LitMesh;
use super::space::retail_position;
use crate::content::monster::{MonsterBody, MonsterCycleModel, MonsterModel, MonsterPart};

#[derive(Default, TypePath)]
pub struct MlsLoader;

/// A cycle's render meshes: one per material, unwelded by (vertex, UV),
/// with retail winding reversed for the Z mirror. Faces textured `blank*`
/// are hidden, as retail does.
fn cycle_meshes(cycle: &MonsterCycle, frame0: &[Vec3]) -> Vec<(usize, Mesh, Vec<u32>)> {
    #[derive(Default)]
    struct Part {
        mesh: LitMesh,
        corners: HashMap<(u32, [u32; 2]), u32>,
        source: Vec<u32>,
    }
    let hidden: Vec<_> = cycle
        .mesh
        .materials
        .iter()
        .map(|m| m.texture().is_some_and(|(_, name)| name.to_lowercase().starts_with("blank")))
        .collect();
    let mut parts = std::collections::BTreeMap::<usize, Part>::new();
    for face in &cycle.mesh.faces {
        let material = face.material as usize;
        if hidden[material] {
            continue;
        }
        let Part { mesh, corners, source } = parts.entry(material).or_default();
        let mut emit = |order: [usize; 3]| {
            for corner in order {
                let (vertex, uv) = (face.vertices[corner], face.uvs[corner]);
                mesh.indices.push(*corners.entry((vertex, uv.map(f32::to_bits))).or_insert_with(
                    || {
                        let index = mesh.positions.len() as u32;
                        mesh.positions.push(frame0[vertex as usize].to_array());
                        mesh.uvs.push(uv);
                        source.push(vertex);
                        index
                    },
                ));
            }
        };
        emit([0, 2, 1]);
        if face.flags & FACE_TWO_SIDED != 0 {
            emit([0, 1, 2]);
        }
    }
    parts
        .into_iter()
        .map(|(material, mut part)| {
            part.mesh.normals = vec![[0.0, 1.0, 0.0]; part.mesh.positions.len()];
            let (mut mesh, _) = part.mesh.finish(None);
            mesh.compute_smooth_normals();
            (material, mesh, part.source)
        })
        .collect()
}

/// Expand the source mapping once, in target-major render-vertex order.
fn morph_targets(mesh: &mut Mesh, frames: &[Vec<Vec3>], source: &[u32]) -> Aabb {
    let mut low = Vec3::splat(f32::INFINITY);
    let mut high = Vec3::splat(f32::NEG_INFINITY);
    let mut targets = Vec::with_capacity(frames.len() * source.len());
    for frame in frames {
        for &vertex in source {
            let v = vertex as usize;
            let position = frame[v];
            low = low.min(position);
            high = high.max(position);
            targets.push(MorphAttributes::new(position - frames[0][v], Vec3::ZERO, Vec3::ZERO));
        }
    }
    mesh.set_morph_targets(targets);
    Aabb::from_min_max(low, high)
}

impl AssetLoader for MlsLoader {
    type Asset = MonsterModel;
    type Settings = ();
    type Error = LoadError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _: &(),
        context: &mut LoadContext<'_>,
    ) -> Result<MonsterModel, LoadError> {
        let mut text = Vec::new();
        reader.read_to_end(&mut text).await?;
        let authored = read_cycles(&String::from_utf8_lossy(&text));
        let mut textures = LoadedTextures::default();
        let mut cycles = bevy::platform::collections::HashMap::new();
        for (name, file, fps) in authored {
            let path = sibling(context, ".", &format!("{file}.mon")).ok_or_else(|| {
                LoadError::Invalid(format!("cannot name a file beside {}", context.path()))
            })?;
            let cycle = match context.read_asset_bytes(path).await {
                Ok(bytes) => read_cycle(&bytes)?,
                Err(error) => {
                    warn!("{}: cycle {name} missing: {error}", context.path());
                    continue;
                }
            };
            if cycle.frames.len() > MAX_MORPH_WEIGHTS {
                return Err(LoadError::Invalid(format!(
                    "monster cycle has {} frames, exceeding native morph target capacity",
                    cycle.frames.len()
                )));
            }
            let frames: Vec<Vec<Vec3>> = cycle
                .frames
                .iter()
                .map(|frame| frame.iter().map(|&v| retail_position(v)).collect())
                .collect();
            let mut materials = Vec::new();
            for (index, record) in cycle.mesh.materials.iter().enumerate() {
                let label = format!("{name}/material/{index}");
                materials.push(
                    load_material(context, label, "bitmaps", &mut textures, index, record).await,
                );
            }
            let mut parts = Vec::new();
            for (material, mut mesh, source) in cycle_meshes(&cycle, &frames[0]) {
                let bounds = morph_targets(&mut mesh, &frames, &source);
                let mesh = context.add_labeled_asset(format!("{name}/mesh/{material}"), mesh);
                parts.push(MonsterPart { mesh, surface: materials[material].clone(), bounds });
            }
            let frames_per_second = fps.unwrap_or(cycle.frames_per_second);
            cycles.insert(
                name.to_owned(),
                MonsterCycleModel { frames_per_second, parts, frame_count: frames.len() },
            );
        }
        if !cycles.contains_key("IDLE") {
            warn!("{}: no IDLE cycle", context.path());
        }
        Ok(MonsterModel { cycles })
    }

    fn extensions(&self) -> &[&str] {
        &["mls"]
    }
}

/// The gameplay view of a species file. Bevy selects the `.mls` loader by
/// requested asset type, so the same authored file has independent readiness
/// for required body metadata and optional visual construction.
pub(crate) const BODY_LOADER: super::Decode<MonsterBody> =
    super::Decode(&["mls"], |bytes| Ok(read_body(&String::from_utf8_lossy(bytes))));

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a retail installation"]
    fn retail_morphs_reconstruct_cycle_poses_with_conservative_bounds() {
        let files = crate::retail::files::retail_files();
        for species in ["savant_trooper", "dark_savant", "baruta_fish"] {
            let bytes = files.read(&format!("data/monsters/{species}.mls")).unwrap().unwrap();
            for (name, file, fps) in read_cycles(&String::from_utf8_lossy(&bytes)) {
                let bytes = files.read(&format!("data/monsters/{file}.mon")).unwrap().unwrap();
                let cycle = read_cycle(&bytes).unwrap();
                let frames: Vec<Vec<Vec3>> = cycle
                    .frames
                    .iter()
                    .map(|f| f.iter().map(|&v| retail_position(v)).collect())
                    .collect();
                assert!(frames.len() <= MAX_MORPH_WEIGHTS);
                let model = MonsterCycleModel {
                    frame_count: frames.len(),
                    frames_per_second: fps.unwrap_or(cycle.frames_per_second),
                    parts: vec![],
                };
                if species == "baruta_fish" && name == "WALK" {
                    assert_eq!((cycle.frames_per_second, model.frames_per_second), (30., 60.));
                }
                let mut weights = vec![0.; frames.len()];
                for (_, mut mesh, source) in cycle_meshes(&cycle, &frames[0]) {
                    let bounds = morph_targets(&mut mesh, &frames, &source);
                    let targets = mesh.get_morph_targets().unwrap();
                    for index in 0..frames.len() {
                        let frame = index as f32 + 0.375;
                        model.write_weights(frame, &mut weights);
                        for (render, &vertex) in source.iter().enumerate() {
                            let v = vertex as usize;
                            let expected = frames[index][v]
                                .lerp(frames[(index + 1).min(frames.len() - 1)][v], 0.375);
                            let actual = weights.iter().enumerate().fold(
                                frames[0][v],
                                |position, (target, &w)| {
                                    position + targets[target * source.len() + render].position * w
                                },
                            );
                            assert!(actual.abs_diff_eq(expected, 1e-5), "{species} {name} {frame}");
                            assert!(
                                (actual - Vec3::from(bounds.center))
                                    .abs()
                                    .cmple(Vec3::from(bounds.half_extents) + Vec3::splat(1e-5))
                                    .all()
                            );
                        }
                    }
                }
            }
        }
    }
}
