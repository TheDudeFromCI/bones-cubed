//! The schematic file format: data only, with content IDs instead of
//! handles.
//!
//! A file starts with [`MAGIC`] and a little-endian `u16` format version.
//! The rest is zlib-compressed. See `docs/schematics.md` for the layout.

use std::collections::BTreeMap;
use std::io::{Read, Write};

use bevy::math::UVec3;
use bones_cubed_common::{ContentId, ContentKind};
use bones_cubed_world::fixed_actor::FixedActorRotation;
use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
pub use semver::Version;

use crate::marker::SchematicMarker;

/// The bytes every schematic file starts with.
pub const MAGIC: &[u8; 8] = b"B3SCHEM\0";

/// The format version this version of Bones³ writes. It reads this version
/// and older ones.
pub const FORMAT_VERSION: u16 = 4;

/// The file extension of schematics, without the dot.
pub const EXTENSION: &str = "b3schem";

/// The most cells a schematic can have: 256³.
pub const MAX_CELLS: u64 = 1 << 24;

/// The most palette entries a schematic can have.
pub const MAX_PALETTE: usize = 1 << 16;

/// The largest decompressed body read, to stop corrupt files from using all
/// memory.
const MAX_BODY: u64 = 256 << 20;

/// An error reading, writing or resolving a schematic.
#[derive(Debug, thiserror::Error)]
pub enum SchematicError {
    #[error("not a Bones³ schematic")]
    NotASchematic,
    #[error(
        "schematic format version {0} is not supported (this version of Bones³ reads 1 to {FORMAT_VERSION})"
    )]
    UnsupportedVersion(u16),
    #[error("invalid schematic: {0}")]
    Invalid(String),
    #[error("could not read or write the schematic: {0}")]
    Io(#[from] std::io::Error),
    #[error("the schematic needs pack {0}, which is not loaded")]
    MissingPack(String),
    #[error("the schematic needs pack {pack} {required}, but {available} is loaded")]
    IncompatiblePack {
        pack: String,
        required: Version,
        available: Version,
    },
    #[error("the schematic needs {0}, which is not loaded")]
    MissingContent(ContentId),
    #[error("a block or actor in the schematic has no content ID")]
    Unregistered,
}

fn invalid(message: impl Into<String>) -> SchematicError {
    SchematicError::Invalid(message.into())
}

/// A fixed actor to create when the schematic is pasted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActorConstructorData {
    /// The minimum corner of its footprint, from the schematic's minimum
    /// corner.
    pub anchor: UVec3,
    /// Its footprint when the schematic was made.
    pub size: UVec3,
    /// The actor's content ID.
    pub actor: ContentId,
    /// The actor orientation relative to its definition.
    pub rotation: FixedActorRotation,
}

/// A schematic as stored in a file.
///
/// Cells are in `x`, then `z`, then `y` order: the index of `(x, y, z)` is
/// `x + size.x * (z + size.z * y)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchematicFile {
    pub size: UVec3,
    /// The packs the content comes from, with their versions.
    pub packs: BTreeMap<String, Version>,
    /// Block content IDs.
    pub palette: Vec<ContentId>,
    /// One block state per palette entry.
    pub states: Vec<u16>,
    /// One palette index per cell.
    pub cells: Vec<u16>,
    /// One optional marker per cell.
    pub markers: Vec<Option<SchematicMarker>>,
    pub actors: Vec<ActorConstructorData>,
    /// The compositions composite cells point to: each is a list of palette
    /// indices, one per part. Palette entries may exist only for parts.
    pub compositions: Vec<Vec<u16>>,
}

impl SchematicFile {
    /// Checks the sizes, indices, content kinds, footprints and manifest.
    pub fn validate(&self) -> Result<(), SchematicError> {
        let cells = cell_count(self.size)?;
        if self.cells.len() != cells || self.markers.len() != cells {
            return Err(invalid("cell count does not match the size"));
        }
        if self.palette.is_empty() || self.palette.len() > MAX_PALETTE {
            return Err(invalid("the palette must have 1 to 65536 entries"));
        }
        if self.states.len() != self.palette.len() {
            return Err(invalid("state count does not match the palette"));
        }
        if self
            .cells
            .iter()
            .any(|&cell| usize::from(cell) >= self.palette.len())
        {
            return Err(invalid("a cell points past the palette"));
        }
        if self.compositions.len() > MAX_PALETTE
            || self
                .compositions
                .iter()
                .flatten()
                .any(|&part| usize::from(part) >= self.palette.len())
        {
            return Err(invalid("a composition points past the palette"));
        }
        for id in &self.palette {
            if id.kind() != ContentKind::Block {
                return Err(invalid(format!("{id} in the palette is not a block")));
            }
        }
        for actor in &self.actors {
            if actor.actor.kind() != ContentKind::Actor {
                return Err(invalid(format!("{} is not an actor", actor.actor)));
            }
            let end = actor.anchor.as_u64vec3() + actor.size.as_u64vec3();
            if actor.size.min_element() == 0 || end.cmpgt(self.size.as_u64vec3()).any() {
                return Err(invalid(format!(
                    "the footprint of {} is outside the schematic",
                    actor.actor
                )));
            }
        }
        let ids = self
            .palette
            .iter()
            .chain(self.actors.iter().map(|a| &a.actor));
        for id in ids {
            if !self.packs.contains_key(id.pack()) {
                return Err(invalid(format!(
                    "pack {} is not in the manifest",
                    id.pack()
                )));
            }
        }
        Ok(())
    }

    /// Writes the file.
    pub fn encode(&self) -> Result<Vec<u8>, SchematicError> {
        self.validate()?;
        let mut body = Vec::new();
        for axis in self.size.to_array() {
            put_u32(&mut body, axis);
        }
        put_len(&mut body, self.packs.len());
        for (name, version) in &self.packs {
            put_str(&mut body, name);
            put_str(&mut body, &version.to_string());
        }
        put_len(&mut body, self.palette.len());
        for (id, state) in self.palette.iter().zip(&self.states) {
            put_str(&mut body, &id.to_string());
            body.extend(state.to_le_bytes());
        }
        if self.palette.len() <= 256 {
            body.extend(self.cells.iter().map(|&cell| cell as u8));
        } else {
            for &cell in &self.cells {
                body.extend(cell.to_le_bytes());
            }
        }
        body.extend(
            self.markers
                .iter()
                .map(|marker| marker.map_or(0, SchematicMarker::code)),
        );
        put_len(&mut body, self.actors.len());
        for actor in &self.actors {
            for axis in actor
                .anchor
                .to_array()
                .into_iter()
                .chain(actor.size.to_array())
            {
                put_u32(&mut body, axis);
            }
            put_str(&mut body, &actor.actor.to_string());
            body.push(actor.rotation.turns());
        }
        put_len(&mut body, self.compositions.len());
        for parts in &self.compositions {
            put_len(&mut body, parts.len());
            for part in parts {
                body.extend(part.to_le_bytes());
            }
        }

        let mut file = Vec::with_capacity(body.len() / 4 + 16);
        file.extend(MAGIC);
        file.extend(FORMAT_VERSION.to_le_bytes());
        let mut encoder = ZlibEncoder::new(file, Compression::default());
        encoder.write_all(&body)?;
        Ok(encoder.finish()?)
    }

    /// Reads a file.
    pub fn decode(bytes: &[u8]) -> Result<Self, SchematicError> {
        let rest = bytes
            .strip_prefix(MAGIC.as_slice())
            .ok_or(SchematicError::NotASchematic)?;
        let (version, compressed) = rest
            .split_at_checked(2)
            .ok_or(SchematicError::NotASchematic)?;
        let version = u16::from_le_bytes([version[0], version[1]]);
        if version == 0 || version > FORMAT_VERSION {
            return Err(SchematicError::UnsupportedVersion(version));
        }
        let mut body = Vec::new();
        ZlibDecoder::new(compressed)
            .take(MAX_BODY + 1)
            .read_to_end(&mut body)
            .map_err(|error| invalid(format!("corrupt data: {error}")))?;
        if body.len() as u64 > MAX_BODY {
            return Err(invalid("the schematic is too large"));
        }

        let mut reader = Body { bytes: &body };
        let size = UVec3::new(reader.u32()?, reader.u32()?, reader.u32()?);
        let cells = cell_count(size)?;
        let mut packs = BTreeMap::new();
        for _ in 0 .. reader.u32()? {
            let name = reader.str()?;
            let version = reader.str()?;
            let version = Version::parse(&version)
                .map_err(|error| invalid(format!("pack {name} has version {version}: {error}")))?;
            packs.insert(name, version);
        }
        let palette_len = reader.u32()? as usize;
        if palette_len == 0 || palette_len > MAX_PALETTE {
            return Err(invalid("the palette must have 1 to 65536 entries"));
        }
        let mut palette = Vec::with_capacity(palette_len);
        let mut states = Vec::with_capacity(palette_len);
        for _ in 0 .. palette_len {
            palette.push(reader.content_id()?);
            let state = if version >= 2 {
                let bytes = reader.take(2)?;
                u16::from_le_bytes([bytes[0], bytes[1]])
            } else {
                0
            };
            states.push(state);
        }
        let cells: Vec<u16> = if palette_len <= 256 {
            reader
                .take(cells)?
                .iter()
                .map(|&cell| u16::from(cell))
                .collect()
        } else {
            reader
                .take(cells * 2)?
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&pair| u16::from_le_bytes(pair))
                .collect()
        };
        let markers = reader
            .take(cells.len())?
            .iter()
            .map(|&code| match code {
                0 => Ok(None),
                code => SchematicMarker::from_code(code)
                    .map(Some)
                    .ok_or_else(|| invalid(format!("unknown marker code {code}"))),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut actors = Vec::new();
        for _ in 0 .. reader.u32()? {
            let anchor = UVec3::new(reader.u32()?, reader.u32()?, reader.u32()?);
            let size = UVec3::new(reader.u32()?, reader.u32()?, reader.u32()?);
            actors.push(ActorConstructorData {
                anchor,
                size,
                actor: reader.content_id()?,
                rotation: if version >= 3 {
                    let turns = reader.take(1)?[0];
                    if turns > 3 {
                        return Err(invalid(format!("unknown fixed actor rotation {turns}")));
                    }
                    FixedActorRotation::new(i32::from(turns))
                } else {
                    FixedActorRotation::None
                },
            });
        }
        let mut compositions = Vec::new();
        if version >= 4 {
            let count = reader.u32()? as usize;
            if count > MAX_PALETTE {
                return Err(invalid("too many compositions"));
            }
            for _ in 0 .. count {
                let parts = reader.u32()? as usize;
                let bytes = reader.take(
                    parts
                        .checked_mul(2)
                        .ok_or_else(|| invalid("too many parts"))?,
                )?;
                compositions.push(
                    bytes
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|&pair| u16::from_le_bytes(pair))
                        .collect(),
                );
            }
        }
        if !reader.bytes.is_empty() {
            return Err(invalid("unexpected data after the compositions"));
        }
        let file = Self {
            size,
            packs,
            palette,
            states,
            cells,
            markers,
            actors,
            compositions,
        };
        file.validate()?;
        Ok(file)
    }
}

/// The number of cells of a schematic of this size.
pub(crate) fn cell_count(size: UVec3) -> Result<usize, SchematicError> {
    let cells = size.as_u64vec3().element_product();
    if size.min_element() == 0 || cells > MAX_CELLS {
        return Err(invalid(format!(
            "size {size} must be at least 1 and at most {MAX_CELLS} cells"
        )));
    }
    Ok(cells as usize)
}

fn put_u32(body: &mut Vec<u8>, value: u32) {
    body.extend(value.to_le_bytes());
}

fn put_len(body: &mut Vec<u8>, len: usize) {
    put_u32(body, u32::try_from(len).expect("length fits in u32"));
}

fn put_str(body: &mut Vec<u8>, value: &str) {
    put_len(body, value.len());
    body.extend(value.as_bytes());
}

/// Reads the decompressed body.
struct Body<'a> {
    bytes: &'a [u8],
}

impl<'a> Body<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], SchematicError> {
        let (taken, rest) = self
            .bytes
            .split_at_checked(len)
            .ok_or_else(|| invalid("the file ends early"))?;
        self.bytes = rest;
        Ok(taken)
    }

    fn u32(&mut self) -> Result<u32, SchematicError> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn str(&mut self) -> Result<String, SchematicError> {
        let len = self.u32()? as usize;
        String::from_utf8(self.take(len)?.to_vec()).map_err(|_| invalid("text is not UTF-8"))
    }

    fn content_id(&mut self) -> Result<ContentId, SchematicError> {
        let text = self.str()?;
        text.parse()
            .map_err(|error| invalid(format!("content ID {text}: {error}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(text: &str) -> ContentId {
        text.parse().unwrap()
    }

    fn sample(palette: usize) -> SchematicFile {
        let size = UVec3::new(3, 2, 4);
        let cells = 24;
        SchematicFile {
            size,
            packs: [
                ("bones3".to_owned(), Version::new(0, 1, 0)),
                ("terrain".to_owned(), Version::new(1, 2, 3)),
            ]
            .into(),
            palette: (0 .. palette)
                .map(|index| match index {
                    0 => id("<block:bones3:air>"),
                    index => id(&format!("<block:terrain:block_{index}>")),
                })
                .collect(),
            states: (0 .. palette).map(|index| (index % 24) as u16).collect(),
            cells: (0 .. cells)
                .map(|cell| (cell * 7 % palette) as u16)
                .collect(),
            markers: (0 .. cells)
                .map(|cell| SchematicMarker::from_code((cell % 5) as u8))
                .collect(),
            actors: vec![ActorConstructorData {
                anchor: UVec3::new(1, 0, 2),
                size: UVec3::new(1, 2, 1),
                actor: id("<actor:terrain:door>"),
                rotation: FixedActorRotation::Right,
            }],
            compositions: vec![vec![0, (palette - 1) as u16]],
        }
    }

    #[test]
    fn files_round_trip_with_small_and_large_palettes() {
        for palette in [1, 3, 256, 300] {
            let file = sample(palette);
            let bytes = file.encode().unwrap();
            assert!(bytes.starts_with(MAGIC));
            assert_eq!(bytes[8 .. 10], FORMAT_VERSION.to_le_bytes());
            assert_eq!(SchematicFile::decode(&bytes).unwrap(), file, "{palette}");
        }
    }

    #[test]
    fn version_one_palettes_load_with_default_states() {
        let mut body = Vec::new();
        for dimension in [1, 1, 1] {
            put_u32(&mut body, dimension);
        }
        put_u32(&mut body, 1);
        put_str(&mut body, "bones3");
        put_str(&mut body, "0.1.0");
        put_u32(&mut body, 1);
        put_str(&mut body, "<block:bones3:air>");
        body.extend([0, 0]); // cell index and marker
        put_u32(&mut body, 0); // actor count
        let mut header = MAGIC.to_vec();
        header.extend(1u16.to_le_bytes());
        let mut encoder = ZlibEncoder::new(header, Compression::default());
        encoder.write_all(&body).unwrap();
        let file = SchematicFile::decode(&encoder.finish().unwrap()).unwrap();
        assert_eq!(file.palette, [id("<block:bones3:air>")]);
        assert_eq!(file.states, [0]);
    }

    #[test]
    fn version_two_actors_load_with_default_rotation() {
        let mut file = sample(3);
        file.compositions.clear();
        let bytes = file.encode().unwrap();
        let mut body = Vec::new();
        ZlibDecoder::new(&bytes[10 ..])
            .read_to_end(&mut body)
            .unwrap();
        // Version 2 ends after the actor ID: drop the rotation and the
        // composition count.
        body.truncate(body.len() - 1 - 4);

        let mut header = MAGIC.to_vec();
        header.extend(2_u16.to_le_bytes());
        let mut encoder = ZlibEncoder::new(header, Compression::default());
        encoder.write_all(&body).unwrap();
        file.actors[0].rotation = FixedActorRotation::None;
        assert_eq!(
            SchematicFile::decode(&encoder.finish().unwrap()).unwrap(),
            file
        );
    }

    #[test]
    fn other_files_and_newer_versions_are_refused() {
        let bytes = sample(3).encode().unwrap();
        assert!(matches!(
            SchematicFile::decode(b"PNG\r\n"),
            Err(SchematicError::NotASchematic)
        ));
        let mut newer = bytes.clone();
        newer[8 .. 10].copy_from_slice(&(FORMAT_VERSION + 1).to_le_bytes());
        assert!(matches!(
            SchematicFile::decode(&newer),
            Err(SchematicError::UnsupportedVersion(v)) if v == FORMAT_VERSION + 1
        ));
        let truncated = &bytes[.. bytes.len() / 2];
        assert!(matches!(
            SchematicFile::decode(truncated),
            Err(SchematicError::Invalid(_))
        ));
    }

    #[test]
    fn invalid_contents_are_refused() {
        let mut file = sample(3);
        file.cells[0] = 3;
        assert!(file.encode().is_err());

        let mut file = sample(3);
        file.actors[0].anchor = UVec3::new(1, 1, 2);
        assert!(
            file.encode().is_err(),
            "the door would stick out of the top"
        );

        let mut file = sample(3);
        file.packs.remove("terrain");
        assert!(file.encode().is_err());

        let mut file = sample(3);
        file.palette[1] = id("<actor:terrain:door>");
        assert!(file.encode().is_err());

        assert!(cell_count(UVec3::new(257, 256, 256)).is_err());
        assert!(cell_count(UVec3::new(4, 0, 4)).is_err());
        assert_eq!(cell_count(UVec3::splat(256)).unwrap(), 1 << 24);
    }

    #[test]
    fn unknown_marker_codes_are_refused() {
        let file = sample(3);
        let bytes = file.encode().unwrap();
        // Re-encode the body with a marker code this version does not know.
        let mut body = Vec::new();
        ZlibDecoder::new(&bytes[10 ..])
            .read_to_end(&mut body)
            .unwrap();
        // The compositions: a count, then one with a count and two parts.
        let compositions = 4 + 4 + 2 * 2;
        let actor_len = 6 * 4 + 4 + file.actors[0].actor.to_string().len() + 1;
        let markers_start = body.len() - compositions - actor_len - 4 - file.cells.len();
        body[markers_start] = 9;
        let mut corrupt = bytes[.. 10].to_vec();
        let mut encoder = ZlibEncoder::new(&mut corrupt, Compression::default());
        encoder.write_all(&body).unwrap();
        encoder.finish().unwrap();
        let error = SchematicFile::decode(&corrupt).unwrap_err();
        assert!(
            error.to_string().contains("unknown marker code 9"),
            "{error}"
        );
    }
}
