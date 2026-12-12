//! Who stands where in a level: the monster placements of its `.sts` file.

use crate::bytes::{Bytes, DecodeError, lenient_string, u32_at};
use crate::content::level::TRAP_TYPES;

use super::space::{retail_position, retail_yaw};
use crate::content::items::ItemId;
use crate::content::level::{Encounters, ItemPlacement, MonsterPlacement};

const GROUP_VERSION_AT: usize = 0xc4;
/// Where a monster record's position and yaw start.
const MONSTER_POSITION_AT: usize = 0x17;

fn chunk<'a>(bytes: &mut Bytes<'a>) -> Result<([u8; 4], &'a [u8]), DecodeError> {
    let id = bytes.array::<4>()?;
    bytes.take(2)?; // grouped, at end
    let extent = bytes.u32()? as usize;
    Ok((id, bytes.take(extent)?))
}

#[derive(Default)]
pub(super) struct Population {
    pub monsters: Vec<MonsterPlacement>,
    pub items: Vec<ItemPlacement>,
    pub locks: Vec<LockRecord>,
    pub encounters: Encounters,
}

pub(super) fn read_state(data: &[u8], generators: bool) -> Result<Population, DecodeError> {
    let mut bytes = Bytes::new(data);
    let (id, root) = chunk(&mut bytes)?;
    if &id != b"RIFF" {
        return Err(bytes.invalid("level state is not a RIFF chunk"));
    }
    let mut root = Bytes::new(root);
    root.u32()?; // children
    let (id, level) = chunk(&mut root)?;
    if &id != b"LVLS" {
        return Err(root.invalid("level state has no LVLS chunk"));
    }
    let mut level = Bytes::new(level);
    let children = level.u32()?;
    level.u32()?; // level id
    let mut state = Population::default();
    let mut seen = [false; 4];
    for _ in 0..children {
        let (id, payload) = chunk(&mut level)?;
        let index = match &id {
            b"MONS" => 0,
            b"ITEM" => 1,
            b"LOCK" => 2,
            b"MONG" if generators => 3,
            _ => continue,
        };
        if std::mem::replace(&mut seen[index], true) {
            continue;
        }
        match index {
            0 => state.monsters = read_monsters(payload)?,
            1 => state.items = read_world_items(payload)?,
            2 => state.locks = read_locks(payload)?,
            _ => state.encounters = super::encounters::read_generators(payload)?,
        }
        if seen[..if generators { 4 } else { 3 }].iter().all(|&found| found) {
            break;
        }
    }
    Ok(state)
}

const WORLD_ITEM_SIZE: usize = 0xad;
const WORLD_ITEM_HIDDEN: u32 = 1;

/// The items lying in a level's `.sts` file. An entry may chain more items
/// into a pile (retail builds those at runtime for its item picker); no
/// retail level has one, and the chained items are skipped.
fn read_world_items(payload: &[u8]) -> Result<Vec<ItemPlacement>, DecodeError> {
    let mut bytes = Bytes::new(payload);
    let count = bytes.u32()?;
    (0..count)
        .map(|_| {
            let image = bytes.take(WORLD_ITEM_SIZE)?;
            let mut at = Bytes::at(image, 0x09)?;
            let item = at.u32()?;
            let (stack, uses, identified) = (at.u8()?, at.u8()?, at.u8()? != 0);
            let position = Bytes::at(image, 0x15)?.f32s::<3>()?;
            let mut at = Bytes::at(image, 0x29)?;
            let hidden = at.u32()? & WORLD_ITEM_HIDDEN != 0;
            at.u32()?; // saved marker
            let mut chained = at.u32()? != 0;
            while chained {
                let next = bytes.take(WORLD_ITEM_SIZE)?;
                chained = Bytes::at(next, 0x31)?.u32()? != 0;
            }
            Ok(ItemPlacement {
                item: ItemId(item as u16),
                stack,
                uses,
                identified,
                position: retail_position(position),
                hidden,
            })
        })
        .collect()
}

/// A device's authored lock or trap (a `W8LockState` record of the `LOCK`
/// chunk, retail `SaveTriggerRuntimeStates` as the level editor writes it).
#[derive(Clone, Debug, PartialEq)]
pub struct LockRecord {
    /// The trigger it belongs to, upper case.
    pub trigger: String,
    pub kind: LockKind,
    /// The editor's 0 to 10 grade.
    pub difficulty: i32,
    /// A trap's type (index into retail's trap table), or `None` to roll
    /// one when the party first meets it.
    pub trap: Option<u8>,
    /// The key item, `None` for none.
    pub key: Option<u16>,
}

/// Retail `lock_type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockKind {
    Pickable,
    Trap,
    Key,
}

/// The authored locks and traps of a level's `.sts` file. Level state files
/// carry the full records the editor writes; the shorter runtime records a
/// saved game uses (`LCKS`) are not authored content.
fn read_locks(payload: &[u8]) -> Result<Vec<LockRecord>, DecodeError> {
    let mut bytes = Bytes::new(payload);
    let version = bytes.i32()?;
    let count = bytes.i32()?.max(0);
    let full = bytes.i32()? != 0;
    if !full && version > 1 {
        return Err(bytes.invalid("level locks hold runtime records only"));
    }
    let mut locks = Vec::new();
    for _ in 0..count {
        let trigger = lenient_string(bytes.take(0x80)?).to_uppercase();
        let record_version = bytes.i32()?;
        let kind = bytes.i32()?;
        let difficulty = bytes.i32()?;
        bytes.take(1 + 8)?; // completed, pins: reset when a level first loads
        let device = bytes.i32()?;
        let key = bytes.i32()?;
        if record_version > 1 {
            bytes.i32()?; // practice countdown, reset with the pins
        }
        let kind = match kind {
            1 => LockKind::Pickable,
            2 => LockKind::Trap,
            3 => LockKind::Key,
            _ => continue,
        };
        locks.push(LockRecord {
            trigger,
            kind,
            difficulty,
            trap: u8::try_from(device).ok().filter(|&t| usize::from(t) < TRAP_TYPES),
            key: u16::try_from(key).ok().filter(|&k| k != 0),
        });
    }
    Ok(locks)
}

fn read_monsters(data: &[u8]) -> Result<Vec<MonsterPlacement>, DecodeError> {
    let mut bytes = Bytes::new(data);
    let groups = bytes.u32()?;
    let monsters = bytes.u32()?;
    for _ in 0..groups {
        let size = bytes.u32()? as usize;
        let image = bytes.take(size)?;
        // Records too short to carry a version are version 0.
        let version = u32_at(image, GROUP_VERSION_AT).unwrap_or(0);
        if version >= 2 {
            bytes.u8()?; // encounter
        }
    }
    (0..monsters)
        .map(|_| {
            let version = bytes.u32()?;
            let size = bytes.u32()? as usize;
            let image = bytes.take(size)?;
            let mut fields = Bytes::new(image);
            let location = fields.i32()?;
            let group = fields.i32()?;
            let species = fields.u32()?;
            fields.take(MONSTER_POSITION_AT - fields.offset())?;
            let position = fields.f32s::<3>()?;
            let yaw = fields.f32()?;
            let mut script = None;
            if bytes.u8()? != 0 {
                let name = bytes.take(64)?;
                let end = name.iter().position(|&byte| byte == 0).unwrap_or(name.len());
                script = Some(String::from_utf8_lossy(&name[..end]).into_owned())
                    .filter(|name| !name.is_empty());
                bytes.take(4 + 4)?; // wait, line
                let conditions = bytes.i32()?.max(0) as usize;
                bytes.take(conditions)?;
            }
            let unborn = version >= 5 && bytes.u8()? != 0;
            if version >= 2 && bytes.u8()? != 0 {
                bytes.take(4 + 4 + 12 + 12)?; // movement
            }
            if version >= 3 {
                bytes.take(4 + 4 + 4 + 1)?; // order flags and mode, patrol distance and variation, index
                let points = bytes.i32()?.max(0) as usize;
                bytes.take(points * 12)?;
                if version >= 4 {
                    bytes.take(12)?; // direction
                }
                if version >= 6 {
                    bytes.u8()?; // face the party
                }
                if version >= 7 {
                    bytes.u8()?; // stay home
                }
            }
            Ok(MonsterPlacement {
                location,
                group,
                species,
                position: retail_position(position),
                yaw: retail_yaw(yaw, [0.0, 1.0, 0.0]),
                unborn,
                script,
            })
        })
        .collect()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn chunk(id: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_vec();
        bytes.extend([0, 0]);
        bytes.extend((payload.len() as u32).to_le_bytes());
        bytes.extend(payload);
        bytes
    }

    /// A level state file holding one chunk.
    pub(in crate::retail) fn level_state(id: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut level = [1u32.to_le_bytes(), 7u32.to_le_bytes()].concat();
        level.extend(chunk(id, payload));
        let mut root = 1u32.to_le_bytes().to_vec();
        root.extend(chunk(b"LVLS", &level));
        chunk(b"RIFF", &root)
    }

    #[test]
    fn authored_locks_name_their_trigger_kind_grade_trap_and_key() {
        let record = |name: &str, kind: i32, difficulty: i32, device: i32, key: i32| {
            let mut bytes = name.as_bytes().to_vec();
            bytes.resize(0x80, 0);
            for word in [2, kind, difficulty] {
                bytes.extend(word.to_le_bytes());
            }
            bytes.extend([1; 9]); // completed and pins, reset on load
            for word in [device, key, 9] {
                bytes.extend(word.to_le_bytes());
            }
            bytes
        };
        let mut payload = [2i32, 4, 1].map(i32::to_le_bytes).concat();
        payload.extend(record("Chest1", 2, 5, -1, -1));
        payload.extend(record("chest2", 2, 3, 6, -1));
        payload.extend(record("Door", 1, 4, -1, 612));
        payload.extend(record("Gate", 3, 0, -1, 77));
        let locks = read_state(&level_state(b"LOCK", &payload), false).unwrap().locks;
        let summary: Vec<_> = locks
            .iter()
            .map(|l| (l.trigger.as_str(), l.kind, l.difficulty, l.trap, l.key))
            .collect();
        assert_eq!(
            summary,
            [
                ("CHEST1", LockKind::Trap, 5, None, None),
                ("CHEST2", LockKind::Trap, 3, Some(6), None),
                ("DOOR", LockKind::Pickable, 4, None, Some(612)),
                ("GATE", LockKind::Key, 0, None, Some(77)),
            ]
        );
        // A saved game's short records are not authored content.
        let runtime = [2i32, 0, 0].map(i32::to_le_bytes).concat();
        assert!(read_state(&level_state(b"LOCK", &runtime), false).is_err());
        assert!(read_state(&level_state(b"NONE", &runtime), false).unwrap().locks.is_empty());
    }

    /// Every level's locks decode and name triggers of their level; the
    /// monastery's are listed.
    #[test]
    #[ignore = "requires a retail installation"]
    fn every_authored_lock_belongs_to_a_trigger_of_its_level() {
        let files = crate::retail::files::retail_files();
        for name in files.names().filter(|n| n.ends_with(".sts")) {
            let locks = read_state(&files.read(name).unwrap().unwrap(), false)
                .unwrap_or_else(|e| panic!("{name}: {e}"))
                .locks;
            let level = name.replace(".sts", ".pvl");
            let Some(Ok(data)) = files.read(&level) else { continue };
            let start = super::super::pvl::compiled_level_end(&data).unwrap();
            let sections =
                super::super::sections::read_sections(&mut Bytes::new(&data[start..])).unwrap();
            for lock in &locks {
                assert!(sections.trigger(&lock.trigger).is_some(), "{name}: {lock:?}");
                if name.contains("monastery") {
                    println!("{name}: {lock:?}");
                }
            }
        }
    }

    #[test]
    #[ignore = "requires a retail installation"]
    fn the_monastery_has_items_lying_about() {
        let files = crate::retail::files::retail_files();
        let items =
            read_state(&files.read("levels/monastery/monastery1.sts").unwrap().unwrap(), false)
                .unwrap()
                .items;
        assert_eq!(items.len(), 58);
        // The first: item 350 lying in the open; the second hidden.
        assert_eq!((items[0].item, items[0].hidden), (ItemId(350), false));
        assert!(items[0].position.distance(retail_position([89732.0, 6192.0, 83747.0])) < 0.002);
        assert!(items[1].hidden);
        // A stack of 21 of item 132.
        assert_eq!((items[2].item, items[2].stack), (ItemId(132), 21));
    }

    #[test]
    #[ignore = "requires a retail installation"]
    fn the_monastery_is_populated_as_authored() {
        let files = crate::retail::files::retail_files();
        let species = crate::retail::species::read_species(
            &files.read("data/databases/monsters.dbs").unwrap().unwrap(),
        )
        .unwrap();
        let models: Vec<&str> = species.iter().map(|s| s.model.as_str()).collect();
        let placements =
            read_state(&files.read("levels/monastery/monastery1.sts").unwrap().unwrap(), false)
                .unwrap()
                .monsters;
        assert_eq!(placements.len(), 28);
        let burz = placements.iter().find(|p| p.species == 218).unwrap();
        assert!(burz.position.distance(retail_position([112152.0, 17354.0, 34302.0])) < 0.002);
        assert_eq!(models[218], "trynnie_npc");
        for placement in &placements {
            let model = &models[placement.species as usize];
            assert!(files.contains(&format!("data/monsters/{model}.mls")), "{model}");
        }
        // Every level's state decodes and places only monsters and items
        // that exist, so a level that fails preparation is a broken install.
        let catalog = crate::retail::items::retail_catalog(&files);
        for name in files.names().filter(|n| n.ends_with(".sts")) {
            let state = read_state(&files.read(name).unwrap().unwrap(), false)
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            for placement in state.monsters {
                let model = models.get(placement.species as usize).unwrap_or_else(|| {
                    panic!("{name}: species {} is not in the catalog", placement.species)
                });
                assert!(files.contains(&format!("data/monsters/{model}.mls")), "{name}: {model}");
            }
            for item in state.items {
                assert!(
                    catalog.get(item.item).is_some(),
                    "{name}: item {} is not in the catalog",
                    item.item.0
                );
            }
        }
    }
}
