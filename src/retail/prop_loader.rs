//! Turning decoded props into Bevy meshes in their rest pose.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

use super::keyframes::PathKey;
use super::mesh_record::{FACE_TWO_SIDED, MeshRecord};
use super::prop::Prop;
use super::sections::Light;
use super::space::{retail_position, retail_rotation};
use crate::content::UNITS_PER_METRE;
use crate::content::level::{CollisionMesh, LevelLighting, PointLightSource, VertexLighting};

/// Only pose-independent colour belongs in prop meshes. Point lights are
/// sampled at the live world pose by presentation, including after switches.
pub struct PropLighting {
    pub ambient: Vec3,
    pub offset: Vec3,
}

/// The level lights that reach props and actors. `Sun` lights are
/// ambient-only: retail's prop bake skips them (Whizzardry `update.cpp`) and
/// the day ramp stands in for them.
pub fn level_lighting(lights: &[Light], offset: [f32; 3]) -> LevelLighting {
    let is_sun = |light: &Light| light.name.get(..3).is_some_and(|n| n.eq_ignore_ascii_case("sun"));
    let mut lighting = LevelLighting { offset: Vec3::from(offset), ..LevelLighting::default() };
    for light in lights {
        if is_sun(light) {
            if lighting.sun.is_none() && light.name.eq_ignore_ascii_case("sun") {
                lighting.sun = Some(retail_position(light.location));
            }
        } else {
            lighting.lights.push(PointLightSource {
                name: light.name.to_uppercase(),
                runtime: light.runtime,
                enabled: light.enabled,
                position: retail_position(light.location),
                colour: Vec3::from(light.colour) * light.intensity,
                range: light.range / UNITS_PER_METRE,
            });
        }
    }
    lighting
}

/// A path key as a Bevy transform.
pub fn key_transform(key: &PathKey) -> Transform {
    Transform {
        translation: retail_position(key.position),
        rotation: retail_rotation(key.angle, key.axis),
        scale: key.scale.map_or(Vec3::ONE, Vec3::from),
    }
}

/// Each part's first mesh and effective path, without filling a second list.
pub fn parts(prop: &Prop) -> impl Iterator<Item = (&MeshRecord, &[PathKey], Transform)> {
    prop.parts.iter().map(|part| {
        let path = part.path.as_deref().or(prop.path.as_deref()).unwrap_or_default();
        let rest = path.first().map_or_else(
            || Transform::from_translation(retail_position(prop.location)),
            key_transform,
        );
        (&part.mesh.frames[part.mesh.first_frame], path, rest)
    })
}

// A material's mesh and the inputs needed to relight it.
#[derive(Default)]
pub(super) struct LitMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub light: VertexLighting,
    pub indices: Vec<u32>,
}

impl LitMesh {
    pub fn finish(self, ambient: Option<Vec3>) -> (Mesh, VertexLighting) {
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs);
        if let Some(ambient) = ambient {
            mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.light.colours(ambient));
        }
        mesh.insert_indices(Indices::U32(self.indices));
        (mesh, self.light)
    }
}

/// One mesh per material, in part-local space. Dynamic lights are never baked.
pub fn record_meshes(
    record: &MeshRecord,
    lighting: Option<&PropLighting>,
    emission: impl Fn(usize) -> f32,
) -> Vec<(usize, Mesh, VertexLighting)> {
    let positions: Vec<Vec3> =
        record.vertices.first().iter().map(|&v| retail_position(v)).collect();
    // Smooth normals from the faces, in Bevy winding.
    let mut normals = vec![Vec3::ZERO; positions.len()];
    for face in &record.faces {
        let [a, b, c] = face.vertices.map(|v| v as usize);
        let normal = (positions[c] - positions[a]).cross(positions[b] - positions[a]);
        for v in [a, b, c] {
            normals[v] += normal;
        }
    }
    for normal in &mut normals {
        *normal = normal.normalize_or(Vec3::Y);
    }
    let mut meshes = std::collections::BTreeMap::<usize, (LitMesh, Option<Vec3>)>::new();
    for face in &record.faces {
        let material = face.material as usize;
        let (mesh, fixed) = meshes.entry(material).or_insert_with(|| {
            let mut mesh = LitMesh::default();
            mesh.light.reflectance = Vec3::ONE;
            (mesh, lighting.map(|light| light.offset + emission(material)))
        });
        let mut corners = |order: [usize; 3]| {
            for corner in order {
                let v = face.vertices[corner] as usize;
                mesh.indices.push(mesh.positions.len() as u32);
                mesh.positions.push(positions[v].to_array());
                mesh.normals.push(normals[v].to_array());
                mesh.uvs.push(face.uvs[corner]);
                if let Some(fixed) = *fixed {
                    mesh.light.fixed.push(fixed);
                    mesh.light.sun.push(1.0);
                }
            }
        };
        // Reversed winding keeps retail front faces in front.
        corners([0, 2, 1]);
        if face.flags & FACE_TWO_SIDED != 0 {
            corners([0, 1, 2]);
        }
    }
    meshes
        .into_iter()
        .map(|(material, (mesh, _))| {
            let (mesh, light) = mesh.finish(lighting.map(|l| l.ambient));
            (material, mesh, light)
        })
        .collect()
}

/// A record's faces as part-local collision triangles.
pub fn record_collision(record: &MeshRecord) -> CollisionMesh {
    CollisionMesh {
        vertices: record.vertices.first().iter().map(|&v| retail_position(v)).collect(),
        triangles: record
            .faces
            .iter()
            .map(|f| [f.vertices[0], f.vertices[2], f.vertices[1]])
            .collect(),
        walkable: vec![false; record.faces.len()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prop_vertices_keep_only_pose_independent_light() {
        use crate::retail::mesh_record::{MeshFace, MeshVertices};
        let record = MeshRecord {
            placement: None,
            vertices: MeshVertices::Static(vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]),
            faces: vec![MeshFace {
                vertices: [0, 1, 2],
                uvs: [[0.0; 2]; 3],
                material: 0,
                flags: 0,
            }],
            materials: vec![],
        };
        let lighting = PropLighting { ambient: Vec3::splat(0.1), offset: Vec3::splat(0.2) };
        let meshes = record_meshes(&record, Some(&lighting), |_| 0.3);
        assert_eq!(meshes[0].2.fixed, vec![Vec3::splat(0.5); 3]);
        // There is no rest-pose point-light term to survive translation,
        // rotation, a billboard update or switching the original lamp off.
        assert_eq!(meshes[0].2.colours(Vec3::ZERO), vec![[0.5, 0.5, 0.5, 1.0]; 3]);
    }
}
