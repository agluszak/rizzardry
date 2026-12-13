//! Compiled level geometry at the start of a `.pvl` file.
//!
//! Layout (after Whizzardry's `ReadMultipleLevelMeshes` and
//! `CompiledMesh::Read`): mesh and root counts, the material table, `-1`,
//! one compiled mesh per octree mesh, `-1`. The sections after it are
//! [`super::sections`].

use crate::bytes::{Bytes, DecodeError, c_string};

const MATERIAL_RECORD: usize = 0x11a;
const TERMINATOR: i32 = -1;

/// Material record bit: render both faces.
pub const MATERIAL_TWO_SIDED: u32 = 1;

#[derive(Clone, Debug, PartialEq)]
pub struct MaterialRecord {
    pub version: u8,
    /// The four texture slots. The first non-empty slot is used; its index
    /// decides the blend mode when the texture carries alpha.
    pub textures: [String; 4],
    pub ambient: [f32; 3],
    pub diffuse: [f32; 3],
    pub emissive: [f32; 3],
    pub opacity: f32,
    pub emission: f32,
    pub animation_mode: u8,
    pub animation_frame: i32,
    pub animation_rate: f32,
    pub surface_flags: u32,
}

impl MaterialRecord {
    /// The selected texture slot and file name.
    pub fn texture(&self) -> Option<(usize, &str)> {
        self.textures
            .iter()
            .enumerate()
            .find(|(_, name)| !name.is_empty())
            .map(|(i, n)| (i, n.as_str()))
    }

    pub fn two_sided(&self) -> bool {
        self.surface_flags & MATERIAL_TWO_SIDED != 0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompiledMesh {
    pub version: u8,
    /// Retail draws a weighted mesh through the sorted (translucent) path.
    pub weighted: bool,
    /// Index of the preceding mesh this one continues, if any.
    pub link: Option<usize>,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    /// Precomputed static light per vertex.
    pub vertex_light: Vec<[f32; 3]>,
    /// Per-vertex sun exposure; absent before version 1.
    pub sunlight: Option<Vec<f32>>,
    pub uvs: Vec<[f32; 2]>,
    pub polygons: Vec<Polygon>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Polygon {
    pub vertices: [u32; 3],
    pub uvs: [u32; 3],
    pub material: u32,
    pub plane: [f32; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompiledLevel {
    /// Index 0 is the engine's default material, not the record on disk.
    pub materials: Vec<MaterialRecord>,
    pub meshes: Vec<CompiledMesh>,
    pub root_count: usize,
    /// Bytes consumed, where the lights section starts.
    pub end: usize,
}

pub(crate) fn text(bytes: &mut Bytes, len: usize) -> Result<String, DecodeError> {
    let offset = bytes.offset();
    c_string(bytes.take(len)?).ok_or(DecodeError::Invalid("unterminated texture name", offset))
}

pub(super) fn material(bytes: &mut Bytes, with_modes: bool) -> Result<MaterialRecord, DecodeError> {
    let version = bytes.u8()?;
    let _legacy_name = text(bytes, 0x28)?;
    let textures = [text(bytes, 0x28)?, text(bytes, 0x28)?, text(bytes, 0x28)?, text(bytes, 0x28)?];
    let ambient = bytes.f32s()?;
    let diffuse = bytes.f32s()?;
    let emissive = bytes.f32s()?;
    bytes.take(12 + 4)?; // specular, shininess
    let opacity = bytes.f32()?;
    let emission = bytes.f32()?;
    bytes.take(8)?;
    let animation_mode = bytes.u8()?;
    let animation_frame = bytes.i32()?;
    let animation_rate = bytes.f32()?;
    let surface_flags = bytes.u32()?;
    if with_modes {
        bytes.take(16)?; // texture modes
    }
    Ok(MaterialRecord {
        version,
        textures,
        ambient,
        diffuse,
        emissive,
        opacity,
        emission,
        animation_mode,
        animation_frame,
        animation_rate,
        surface_flags,
    })
}

/// The first material version determines the stride of the whole table.
fn material_table(bytes: &mut Bytes) -> Result<(usize, bool), DecodeError> {
    let count = bytes.i16()?;
    if count < 1 {
        return Err(bytes.invalid("no materials"));
    }
    let count = count as usize;
    let with_modes = bytes.peek()? >= 4;
    let stride = MATERIAL_RECORD + if with_modes { 16 } else { 0 };
    if count * stride > bytes.remaining() {
        return Err(bytes.invalid("material count exceeds file"));
    }
    Ok((count, with_modes))
}

/// The material table shared by all meshes.
pub fn read_materials(bytes: &mut Bytes) -> Result<Vec<MaterialRecord>, DecodeError> {
    let (count, with_modes) = material_table(bytes)?;
    (0..count).map(|_| material(bytes, with_modes)).collect()
}

fn index(value: i32, len: usize, what: &'static str, bytes: &Bytes) -> Result<u32, DecodeError> {
    if value < 0 || value as usize >= len {
        return Err(bytes.invalid(what));
    }
    Ok(value as u32)
}

struct MeshLayout {
    version: u8,
    weighted: bool,
    link: i32,
    material: i32,
    vertices: usize,
    uvs: usize,
    polygons: usize,
}

impl MeshLayout {
    fn read(bytes: &mut Bytes) -> Result<Self, DecodeError> {
        let packed = bytes.u32()?;
        let [vertices, uvs, polygons, link, _next_link, material] = bytes.i32s()?;
        let [Ok(vertices), Ok(uvs), Ok(polygons)] = [vertices, uvs, polygons].map(usize::try_from)
        else {
            return Err(bytes.invalid("negative mesh counts"));
        };
        Ok(Self {
            version: (packed >> 8) as u8,
            weighted: packed & 0xff != 0,
            link,
            material,
            vertices,
            uvs,
            polygons,
        })
    }

    fn skip(&self, bytes: &mut Bytes) -> Result<(), DecodeError> {
        let vertex_materials = if self.material < 0 { 4 } else { 0 };
        let sunlight = if self.version != 0 { 4 } else { 0 };
        for (count, stride) in [
            (self.vertices, 12 + vertex_materials + 12 + 12 + sunlight),
            (self.uvs, 8),
            (self.polygons, 12 + 12 + 4 + 16),
        ] {
            bytes.take(count * stride)?;
        }
        terminator(bytes, "mesh record has the wrong length")
    }
}

fn compiled_mesh(
    bytes: &mut Bytes,
    mesh_index: usize,
    material_count: usize,
) -> Result<CompiledMesh, DecodeError> {
    let MeshLayout {
        version,
        weighted,
        link,
        material,
        vertices,
        uvs: uv_count,
        polygons: polygon_count,
    } = MeshLayout::read(bytes)?;
    if material < -1 || material >= material_count as i32 {
        return Err(bytes.invalid("mesh material out of range"));
    }
    if link >= mesh_index as i32 || link < -1 {
        return Err(bytes.invalid("linked mesh does not precede it"));
    }

    let positions = bytes.records(vertices, 12, |b| b.f32s())?;
    let uvs = bytes.records(uv_count, 8, |b| b.f32s())?;
    if material < 0 {
        // Per-vertex materials only select render state, which the per-polygon
        // texture table below also determines.
        for value in bytes.records(vertices, 4, |b| b.i32())? {
            index(value, material_count, "vertex material out of range", bytes)?;
        }
    }
    let polygon_uvs = bytes.records(polygon_count, 12, |b| b.i32s::<3>())?;
    let polygon_vertices = bytes.records(polygon_count, 12, |b| b.i32s::<3>())?;
    let polygon_materials = bytes.records(polygon_count, 4, |b| b.i32())?;
    let normals = bytes.records(vertices, 12, |b| b.f32s())?;
    let vertex_light = bytes.records(vertices, 12, |b| b.f32s())?;
    let planes = bytes.records(polygon_count, 16, |b| b.f32s())?;
    let sunlight = if version != 0 { Some(bytes.records(vertices, 4, |b| b.f32())?) } else { None };
    terminator(bytes, "mesh record has the wrong length")?;

    let mut polygons = Vec::with_capacity(polygon_count);
    for i in 0..polygon_count {
        let mut corner_vertices = [0; 3];
        let mut corner_uvs = [0; 3];
        for c in 0..3 {
            corner_vertices[c] =
                index(polygon_vertices[i][c], vertices, "vertex out of range", bytes)?;
            corner_uvs[c] = index(polygon_uvs[i][c], uv_count, "uv out of range", bytes)?;
        }
        polygons.push(Polygon {
            vertices: corner_vertices,
            uvs: corner_uvs,
            material: index(
                polygon_materials[i],
                material_count,
                "polygon material out of range",
                bytes,
            )?,
            plane: planes[i],
        });
    }
    Ok(CompiledMesh {
        version,
        weighted,
        link: (link >= 0).then_some(link as usize),
        positions,
        normals,
        vertex_light,
        sunlight,
        uvs,
        polygons,
    })
}

fn terminator(bytes: &mut Bytes, what: &'static str) -> Result<(), DecodeError> {
    if bytes.i32()? == TERMINATOR { Ok(()) } else { Err(bytes.invalid(what)) }
}

fn mesh_counts(bytes: &mut Bytes) -> Result<(usize, usize), DecodeError> {
    let meshes = bytes.u32()? as usize;
    let roots = bytes.u32()? as usize;
    if roots > meshes || meshes > bytes.remaining() {
        return Err(bytes.invalid("invalid mesh or root count"));
    }
    Ok((meshes, roots))
}

pub fn read_compiled_level(data: &[u8]) -> Result<CompiledLevel, DecodeError> {
    let mut bytes = Bytes::new(data);
    let (mesh_count, root_count) = mesh_counts(&mut bytes)?;
    let materials = read_materials(&mut bytes)?;
    terminator(&mut bytes, "material table has the wrong length")?;
    let meshes = (0..mesh_count)
        .map(|index| compiled_mesh(&mut bytes, index, materials.len()))
        .collect::<Result<_, _>>()?;
    terminator(&mut bytes, "mesh table has the wrong length")?;
    Ok(CompiledLevel { materials, meshes, root_count, end: bytes.offset() })
}

/// Where the compiled geometry ends and the sections begin, without
/// allocating render-only data.
pub fn compiled_level_end(data: &[u8]) -> Result<usize, DecodeError> {
    let mut bytes = Bytes::new(data);
    let (mesh_count, _) = mesh_counts(&mut bytes)?;
    let (count, with_modes) = material_table(&mut bytes)?;
    bytes.take(count * (MATERIAL_RECORD + if with_modes { 16 } else { 0 }))?;
    terminator(&mut bytes, "material table has the wrong length")?;
    for _ in 0..mesh_count {
        MeshLayout::read(&mut bytes)?.skip(&mut bytes)?;
    }
    terminator(&mut bytes, "mesh table has the wrong length")?;
    Ok(bytes.offset())
}
