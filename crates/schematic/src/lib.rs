//! This implements Sponge Schematic Specification ver. 2
//! https://github.com/SpongePowered/Schematic-Specification/blob/master/versions/schematic-2.md

use anyhow::{bail, Context, Result};
use itertools::Itertools;
use mchprs_blocks::block_entities::BlockEntity;
use mchprs_blocks::blocks::Block;
use mchprs_blocks::BlockPos;
use mchprs_world::storage::PalettedBitBuffer;
use mchprs_world::{World, MC_DATA_VERSION};
use regex::Regex;
use rustc_hash::FxHashMap;
use serde::Serialize;
use std::fs::{self, File};
use std::path::Path;
use std::sync::LazyLock;

#[derive(Clone, Debug)]
pub struct WorldEditClipboard {
    pub offset_x: i32,
    pub offset_y: i32,
    pub offset_z: i32,
    pub size_x: u32,
    pub size_y: u32,
    pub size_z: u32,
    pub data: PalettedBitBuffer,
    pub block_entities: FxHashMap<BlockPos, BlockEntity>,
}

pub fn create_clipboard<W: World>(
    world: &mut W,
    origin: BlockPos,
    first_pos: BlockPos,
    second_pos: BlockPos,
) -> WorldEditClipboard {
    let start_pos = first_pos.min(second_pos);
    let end_pos = first_pos.max(second_pos);
    let size_x = (end_pos.x - start_pos.x) as u32 + 1;
    let size_y = (end_pos.y - start_pos.y) as u32 + 1;
    let size_z = (end_pos.z - start_pos.z) as u32 + 1;
    let offset = origin - start_pos;
    let mut cb = WorldEditClipboard {
        offset_x: offset.x,
        offset_y: offset.y,
        offset_z: offset.z,
        size_x,
        size_y,
        size_z,
        data: PalettedBitBuffer::new((size_x * size_y * size_z) as usize, 9),
        block_entities: FxHashMap::default(),
    };
    let mut i = 0;
    for y in start_pos.y..=end_pos.y {
        for z in start_pos.z..=end_pos.z {
            for x in start_pos.x..=end_pos.x {
                let pos = BlockPos::new(x, y, z);
                let id = world.get_block_raw(pos);
                let block = world.get_block(BlockPos::new(x, y, z));
                if block.has_block_entity()
                    && let Some(block_entity) = world.get_block_entity(pos)
                {
                    cb.block_entities
                        .insert(pos - start_pos, block_entity.clone());
                }
                cb.data.set_entry(i, id);
                i += 1;
            }
        }
    }
    cb
}

pub fn paste_clipboard<W: World>(
    world: &mut W,
    cb: &WorldEditClipboard,
    pos: BlockPos,
    ignore_air: bool,
) {
    let offset_x = pos.x - cb.offset_x;
    let offset_y = pos.y - cb.offset_y;
    let offset_z = pos.z - cb.offset_z;
    let mut i = 0;
    // This can be made better, but right now it's not D:
    let x_range = offset_x..offset_x + cb.size_x as i32;
    let y_range = offset_y..offset_y + cb.size_y as i32;
    let z_range = offset_z..offset_z + cb.size_z as i32;

    let entries = cb.data.entries();
    // I have no clue if these clones are going to cost anything noticeable.
    'top_loop: for y in y_range {
        for z in z_range.clone() {
            for x in x_range.clone() {
                if i >= entries {
                    break 'top_loop;
                }
                let entry = cb.data.get_entry(i);
                i += 1;
                if ignore_air && entry == 0 {
                    continue;
                }
                world.set_block_raw(BlockPos::new(x, y, z), entry);
            }
        }
    }

    // Send block changes before we send block entity data, otherwise it'll be ignored
    world.flush_block_changes();

    for (pos, block_entity) in &cb.block_entities {
        let new_pos = BlockPos {
            x: pos.x + offset_x,
            y: pos.y + offset_y,
            z: pos.z + offset_z,
        };
        world.set_block_entity(new_pos, block_entity.clone());
    }
}

macro_rules! nbt_as {
    // I'm not sure if path is the right type here.
    // It works though!
    ($e:expr, $p:path) => {
        match $e {
            $p(val) => val,
            _ => bail!(concat!("Could not parse nbt value as ", stringify!($p))),
        }
    };
}

fn parse_block(str: &str) -> Option<Block> {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:minecraft:)?([a-z_]+)(?:\[([a-z=,0-9]+)\])?").unwrap());
    let captures = RE.captures(str)?;
    let mut block_name = captures.get(1)?.as_str().to_owned();
    if !block_name.contains(':') {
        block_name.insert_str(0, "minecraft:");
    }
    let mut block = Block::from_name(&block_name).unwrap_or(Block::Air);
    if let Some(properties_match) = captures.get(2) {
        let properties = properties_match
            .as_str()
            .split(&[',', '='][..])
            .tuples()
            .collect();
        block.set_properties(properties);
    }
    Some(block)
}

pub fn load_schematic(path: &Path) -> Result<WorldEditClipboard> {
    let mut file = File::open(path)?;
    let nbt = nbt::Blob::from_gzip_reader(&mut file)?;

    let root = if nbt.content.contains_key("Schematic") {
        nbt_as!(&nbt["Schematic"], nbt::Value::Compound)
    } else {
        &nbt.content
    };

    let version = nbt_as!(root["Version"], nbt::Value::Int);
    match version {
        2 | 3 => load_schematic_sponge(root, version),
        _ => bail!("unknown schematic version: {}", version),
    }
}

fn read_block_container(
    nbt: &nbt::Map<String, nbt::Value>,
    version: i32,
    data_version: i32,
    size_x: u32,
    size_y: u32,
    size_z: u32,
) -> Result<(PalettedBitBuffer, FxHashMap<BlockPos, BlockEntity>)> {
    use nbt::Value;

    let nbt_palette = nbt_as!(&nbt["Palette"], Value::Compound);
    let mut palette: FxHashMap<u32, u32> = FxHashMap::default();
    for (k, v) in nbt_palette {
        let id = *nbt_as!(v, Value::Int) as u32;
        let block = parse_block(k).with_context(|| format!("error parsing block: {}", k))?;
        palette.insert(id, block.get_id());
    }

    let data_name = match version {
        2 => "BlockData",
        3 => "Data",
        _ => unreachable!(),
    };
    let blocks: Vec<u8> = nbt_as!(&nbt[data_name], Value::ByteArray)
        .iter()
        .map(|b| *b as u8)
        .collect();

    let mut data = PalettedBitBuffer::new((size_x * size_y * size_z) as usize, 9);
    let mut i = 0;
    for y_offset in (0..size_y).map(|y| y * size_z * size_x) {
        for z_offset in (0..size_z).map(|z| z * size_x) {
            for x in 0..size_x {
                let mut blockstate_id = 0;
                // Max varint length is 5
                for varint_len in 0..=5 {
                    blockstate_id |= ((blocks[i] & 127) as u32) << (varint_len * 7);
                    if (blocks[i] & 128) != 128 {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                let entry = *palette.get(&blockstate_id).unwrap();
                data.set_entry((y_offset + z_offset + x) as usize, entry);
            }
        }
    }
    let block_entities = nbt_as!(&nbt["BlockEntities"], Value::List);
    let mut parsed_block_entities = FxHashMap::default();
    for block_entity in block_entities {
        let val = nbt_as!(block_entity, Value::Compound);
        let pos_array = nbt_as!(&val["Pos"], Value::IntArray);
        let pos = BlockPos {
            x: pos_array[0],
            y: pos_array[1],
            z: pos_array[2],
        };
        let id = nbt_as!(&val.get("Id").unwrap_or_else(|| &val["id"]), Value::String);
        let data = match version {
            2 => val,
            3 => nbt_as!(&val["Data"], Value::Compound),
            _ => unreachable!(),
        };
        if let Some(parsed) = BlockEntity::from_nbt(id, data, data_version) {
            parsed_block_entities.insert(pos, parsed);
        }
    }

    Ok((data, parsed_block_entities))
}

fn load_schematic_sponge(
    nbt: &nbt::Map<String, nbt::Value>,
    version: i32,
) -> Result<WorldEditClipboard> {
    use nbt::Value;

    let size_x = nbt_as!(nbt["Width"], Value::Short) as u32;
    let size_z = nbt_as!(nbt["Length"], Value::Short) as u32;
    let size_y = nbt_as!(nbt["Height"], Value::Short) as u32;

    let (offset_x, offset_y, offset_z) = match version {
        2 => {
            // Older versions of WorldEdit put the offset in Metadata
            // These offsets are optional but if present all must be present
            // Its important to check the WEOffset first as both can be present but only the WEOffset is correct
            if let Some(metadata) = nbt.get("Metadata")
                && let metadata = nbt_as!(metadata, Value::Compound)
                && let Some(offset_x) = metadata.get("WEOffsetX")
            {
                (
                    -nbt_as!(offset_x, Value::Int),
                    -nbt_as!(metadata["WEOffsetY"], Value::Int),
                    -nbt_as!(metadata["WEOffsetZ"], Value::Int),
                )
            } else if let Some(offset) = nbt.get("Offset") {
                let offset_array = nbt_as!(offset, Value::IntArray);
                (-offset_array[0], -offset_array[1], -offset_array[2])
            } else {
                (0, 0, 0)
            }
        }
        3 => {
            if let Some(offset_array) = nbt.get("Offset") {
                let offset_array = nbt_as!(offset_array, Value::IntArray);
                (-offset_array[0], -offset_array[1], -offset_array[2])
            } else {
                (0, 0, 0)
            }
        }
        _ => unreachable!(),
    };

    let data_version = nbt
        .get("DataVersion")
        .context("schematic has no DataVersion")?;
    let data_version = *nbt_as!(data_version, Value::Int);
    let (data, block_entities) = read_block_container(
        match version {
            2 => nbt,
            3 => nbt_as!(&nbt["Blocks"], Value::Compound),
            _ => unreachable!(),
        },
        version,
        data_version,
        size_x,
        size_y,
        size_z,
    )?;
    Ok(WorldEditClipboard {
        size_x,
        size_y,
        size_z,
        offset_x,
        offset_y,
        offset_z,
        data,
        block_entities,
    })
}

#[derive(Serialize)]
struct Metadata {
    #[serde(rename = "WEOffsetX")]
    offset_x: i32,
    #[serde(rename = "WEOffsetY")]
    offset_y: i32,
    #[serde(rename = "WEOffsetZ")]
    offset_z: i32,
}

/// Used to serialize schematics in NBT. This cannot be used for deserialization because of
/// [a bug](https://github.com/PistonDevelopers/hematite_nbt/issues/45) in `hematite-nbt`.
#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct Schematic {
    width: i16,
    length: i16,
    height: i16,
    palette: nbt::Blob,
    metadata: Metadata,
    #[serde(serialize_with = "nbt::i8_array")]
    block_data: Vec<i8>,
    block_entities: Vec<nbt::Blob>,
    version: i32,
    data_version: i32,
}

pub fn save_schematic(path: &Path, clipboard: &WorldEditClipboard) -> Result<()> {
    fs::create_dir_all(path.parent().unwrap())?;

    let mut file = File::create(path)?;
    let size_x = clipboard.size_x;
    let size_y = clipboard.size_y;
    let size_z = clipboard.size_z;
    let offset_x = -clipboard.offset_x;
    let offset_y = -clipboard.offset_y;
    let offset_z = -clipboard.offset_z;
    let blocks = &clipboard.data;

    let mut data = Vec::new();
    let mut pallette = Vec::new();
    let mut palette_idx_by_state_id = FxHashMap::default();
    for y_offset in (0..size_y).map(|y| y * size_z * size_x) {
        for z_offset in (0..size_z).map(|z| z * size_x) {
            for x in 0..size_x {
                let entry = blocks.get_entry((y_offset + z_offset + x) as usize);
                let block = Block::from_id(entry);

                let mut idx = *palette_idx_by_state_id
                    .entry(block.get_id())
                    .or_insert_with(|| {
                        let name = block.get_name();
                        let props = block.properties();
                        let full_name = if !props.is_empty() {
                            let props_strs: Vec<String> = props
                                .iter()
                                .map(|(name, val)| format!("{}={}", name, val))
                                .collect();
                            format!("{}[{}]", name, props_strs.join(","))
                        } else {
                            name.to_owned()
                        };
                        pallette.push(full_name);
                        pallette.len() - 1
                    });

                loop {
                    let mut temp = (idx & 0b1111_1111) as u8;
                    idx >>= 7;
                    if idx != 0 {
                        temp |= 0b1000_0000;
                    }
                    data.push(temp as i8);
                    if idx == 0 {
                        break;
                    }
                }
            }
        }
    }

    let mut encoded_pallete = nbt::Blob::new();
    for (i, entry) in pallette.iter().enumerate() {
        encoded_pallete.insert(entry, i as i32)?;
    }

    let mut block_entities = Vec::new();
    for (pos, block_entity) in &clipboard.block_entities {
        if let Some(mut blob) = block_entity.to_nbt(false) {
            let id = blob
                .content
                .remove("id")
                .expect("block entity NBT has an id");
            blob.insert("Id", id)?;
            blob.insert("Pos", nbt::Value::IntArray(vec![pos.x, pos.y, pos.z]))?;
            block_entities.push(blob);
        }
    }

    let metadata = Metadata {
        offset_x,
        offset_y,
        offset_z,
    };
    let schematic = Schematic {
        width: size_x as i16,
        length: size_z as i16,
        height: size_y as i16,
        block_data: data,
        block_entities,
        palette: encoded_pallete,
        metadata,
        version: 2,
        data_version: MC_DATA_VERSION,
    };
    nbt::to_gzip_writer(&mut file, &schematic, Some("Schematic"))?;

    Ok(())
}
