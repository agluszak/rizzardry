//! Monster species (`.mls`, text) and animation cycles (`.mon`, binary).

use super::keyframes::read_path;
use super::mesh_record::{MeshRecord, MeshVertices};
use super::prop::read_animation;
use crate::bytes::{Bytes, DecodeError};
use crate::content::monster::MonsterBody;

/// One animation cycle: a mesh whose vertices move frame by frame.
#[derive(Clone, Debug, PartialEq)]
pub struct MonsterCycle {
    pub frames_per_second: f32,
    /// Topology, UVs and materials; vertex positions are in `frames`.
    pub mesh: MeshRecord,
    /// Vertex positions per frame, in retail units.
    pub frames: Vec<Vec<[f32; 3]>>,
}

const PARTICLE_RECORD: [usize; 4] = [0x216, 0x218, 0x21d, 0x225];

pub fn read_cycle(data: &[u8]) -> Result<MonsterCycle, DecodeError> {
    let mut bytes = Bytes::new(data);
    if bytes.u8()? != 1 {
        return Err(bytes.invalid("unsupported monster cycle version"));
    }
    if bytes.u8()? != 0 {
        read_path(&mut bytes)?;
    }
    if bytes.u8()? != 0 {
        for _ in 0..bytes.i32()?.max(0) {
            let version = bytes.u8()? as usize;
            if !(1..=PARTICLE_RECORD.len()).contains(&version) {
                return Err(bytes.invalid("unknown particle version"));
            }
            let size = PARTICLE_RECORD[version - 1];
            bytes.take(size)?;
        }
    }
    let animation = read_animation(&mut bytes, true)?;
    // The nearest level of detail is the highest non-empty channel.
    let part = animation
        .parts
        .into_iter()
        .next()
        .ok_or_else(|| bytes.invalid("monster cycle has no mesh"))?;
    let mut records = part.mesh.frames.into_iter();
    let mut mesh = records.next().expect("an animated mesh has at least one frame");
    let first = std::mem::replace(&mut mesh.vertices, MeshVertices::Static(Vec::new()));
    let frames = match first {
        MeshVertices::Frames(frames) => frames,
        // A few cycles store one record per frame.
        MeshVertices::Static(first) => std::iter::once(first)
            .chain(records.map(|record| match record.vertices {
                MeshVertices::Static(frame) => frame,
                MeshVertices::Frames(frames) => frames.into_iter().next().unwrap_or_default(),
            }))
            .collect(),
    };
    if frames.iter().any(|frame| frame.len() != frames[0].len()) {
        return Err(bytes.invalid("monster cycle frames differ in vertex count"));
    }
    Ok(MonsterCycle { frames_per_second: animation.frames_per_second, mesh, frames })
}

/// The 27 retail cycle names (`g_cycle_names`), plus legacy aliases.
const CYCLES: [&str; 27] = [
    "BIRTH",
    "IDLE",
    "SPICE",
    "TRANSITION",
    "WALK",
    "DRAW",
    "ATTACK_CLOSE",
    "ATTACK_RANGED",
    "ATTACK_SPARE",
    "ATTACK_SWING",
    "ATTACK_THRUST",
    "ATTACK_BASH",
    "ATTACK_MELEE",
    "ATTACK_THROW",
    "ATTACK_PUNCH",
    "ATTACK_KICK",
    "ATTACK_LASH",
    "ATTACK_SHOOT",
    "ATTACK_SPECIAL",
    "DODGE",
    "GET_HIT",
    "DIE",
    "TURN",
    "TALK_SPICE",
    "TALK",
    "SPELL",
    "SPECIAL",
];

/// The cycle a `.mls` keyword names, by retail's prefix match (`IDLE2`
/// still names `IDLE`); `FLY` and `EXPLODE` are legacy names.
fn cycle_name(keyword: &str) -> Option<&'static str> {
    match keyword {
        k if k.starts_with("FLY") => return Some("BIRTH"),
        k if k.starts_with("EXPLODE") => return Some("IDLE"),
        _ => {}
    }
    // Longest match first, so ATTACK_SPECIAL is not read as ATTACK_SPARE.
    CYCLES.iter().filter(|name| keyword.starts_with(*name)).max_by_key(|name| name.len()).copied()
}

fn fields(text: &str) -> impl Iterator<Item = (&str, Option<&str>, Option<&str>)> {
    text.lines().filter_map(|line| {
        let mut words = line.split('#').next()?.split_whitespace();
        Some((words.next()?, words.next(), words.next()))
    })
}

/// Cycle name, file stem and optional frame-rate override. First file wins.
pub fn read_cycles(text: &str) -> Vec<(&'static str, String, Option<f32>)> {
    let mut cycles: Vec<(_, _, _)> = Vec::new();
    for (keyword, file, fps) in fields(text) {
        if let (Some(cycle), Some(file)) = (cycle_name(keyword), file)
            && !cycles.iter().any(|&(name, ..)| name == cycle)
        {
            let fps = fps.and_then(|fps| fps.parse().ok()).filter(|&fps| fps > 0.0);
            cycles.push((cycle, file.to_lowercase(), fps));
        }
    }
    cycles
}

pub fn read_body(text: &str) -> MonsterBody {
    let mut body = MonsterBody::default();
    let (mut range_start, mut range_end) = (None, None);
    for (keyword, value, _) in fields(text) {
        let number = value.and_then(|value| value.parse::<f32>().ok());
        match keyword.to_lowercase().as_str() {
            "scalefactor" => body.scale = number.unwrap_or(1.0),
            "scalerangestart" => range_start = number,
            "scalerangeend" => range_end = number,
            // Retail keeps the default for a radius of 0.
            "walkradius" => body.walk_radius = number.filter(|&r| r != 0.0).unwrap_or(1.0),
            "fightradius" => body.fight_radius = number.filter(|&r| r != 0.0).unwrap_or(1.0),
            // At least 250 world units, half a metre.
            "targetheight" => {
                if let Some(height) = number.filter(|&h| h != 0.0) {
                    body.target_height = height.max(0.5);
                }
            }
            "movementrate" => {
                let rate = number.unwrap_or(3.0);
                body.movement_rate = if rate < 0.1 { 2.0 } else { rate };
            }
            _ => {}
        }
    }
    // A range sets the scale to its middle (retail `LoadMonsterDefinition`).
    if let (Some(low), Some(high)) = (range_start, range_end) {
        body.scale_range = Some((low, high));
        body.scale = (high - low) * 0.5 + low;
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn species_files_name_cycles_by_prefix() {
        let text = "# comment\nIDLE trooper_idle\nIDLE2 other\nATTACK_SPECIAL x 12\nscalefactor 1.25\nwalkradius 0.675\n";
        assert_eq!(
            read_cycles(text),
            [("IDLE", "trooper_idle".into(), None), ("ATTACK_SPECIAL", "x".into(), Some(12.0))]
        );
        let body = read_body(text);
        assert_eq!((body.scale, body.walk_radius, body.fight_radius), (1.25, 0.675, 1.0));
        let crab = read_body("scalerangestart .3\nscalerangeend .6\nfightradius 2.5\n");
        assert_eq!(crab.scale_range, Some((0.3, 0.6)));
        assert!((crab.scale - 0.45).abs() < 1e-6, "the middle of the range");
        assert_eq!(crab.scale_for(1000), 0.6);
    }

    #[test]
    #[ignore = "requires a retail installation"]
    fn every_retail_cycle_decodes() {
        let files = crate::retail::files::retail_files();
        let mut decoded = 0;
        for name in files.names().filter(|n| n.ends_with(".mon")) {
            let data = files.read(name).unwrap().unwrap();
            if data.is_empty() {
                continue; // nessie_attack_speed.mon, unused
            }
            let cycle = read_cycle(&data).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(cycle.frames.len() <= bevy::mesh::morph::MAX_MORPH_WEIGHTS, "{name}");
            decoded += 1;
        }
        assert!(decoded >= 1088, "{decoded}");
        let text = files.read("data/monsters/savant_trooper.mls").unwrap().unwrap();
        let cycles = read_cycles(&String::from_utf8_lossy(&text));
        let idle = &cycles.iter().find(|(c, _, _)| *c == "IDLE").unwrap().1;
        let cycle = read_cycle(&files.read(&format!("data/monsters/{idle}.mon")).unwrap().unwrap())
            .unwrap();
        assert_eq!((cycle.frames.len(), cycle.frames[0].len()), (30, 199));
    }
}
