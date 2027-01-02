use flate2::read::ZlibDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

pub const MAX_PACKAGE: u64 = 512 * 1024 * 1024;
const MAX_MANIFEST: usize = 4 * 1024 * 1024;

pub fn safe_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 80
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

pub fn valid_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn file_hash(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut digest = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let count = file.read(&mut buf)?;
        if count == 0 {
            break;
        }
        digest.update(&buf[..count]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid v1 map package")
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TileIndex {
    pub z: u8,
    pub x: u32,
    pub y: u32,
    pub offset: u64,
    pub length: u32,
    pub raw_length: u32,
    pub sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u8,
    pub region_id: String,
    pub version: String,
    pub bounds: [f64; 4],
    pub attribution: String,
    pub license: String,
    pub source_url: String,
    pub tiles: Vec<TileIndex>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Feature {
    pub kind: String,
    pub points: Vec<[f32; 2]>,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub road: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub direction: i8,
    #[serde(default)]
    pub place: String,
}

#[derive(Debug, Deserialize)]
pub struct Tile {
    pub features: Vec<Feature>,
    #[serde(default)]
    pub places: Vec<Feature>,
}

pub struct Package {
    pub manifest: Manifest,
    pub path: PathBuf,
    start: u64,
    index: BTreeMap<(u8, u32, u32), usize>,
}

impl Package {
    /// Read only the bounded index. Full content validation happens before activation.
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut f = File::open(path)?;
        let size = f.metadata()?.len();
        if !(12..=MAX_PACKAGE).contains(&size) {
            return Err(invalid());
        }
        let mut header = [0; 12];
        f.read_exact(&mut header)?;
        if &header[..8] != b"MVMAP001" {
            return Err(invalid());
        }
        let len = u32::from_le_bytes(header[8..].try_into().unwrap()) as usize;
        if len > MAX_MANIFEST || 12 + len as u64 > size {
            return Err(invalid());
        }
        let mut bytes = vec![0; len];
        f.read_exact(&mut bytes)?;
        let m: Manifest = serde_json::from_slice(&bytes)?;
        let [w, s, e, n] = m.bounds;
        if m.schema != 1
            || !safe_id(&m.region_id)
            || !safe_id(&m.version)
            || !(-180.0..=180.0).contains(&w)
            || !(-180.0..=180.0).contains(&e)
            || w >= e
            || !(-85.05112878..=85.05112878).contains(&s)
            || !(-85.05112878..=85.05112878).contains(&n)
            || s >= n
            || m.attribution != "© OpenStreetMap contributors"
            || m.license != "ODbL-1.0"
            || m.source_url.len() > 2048
            || m.tiles.is_empty()
            || m.tiles.len() > 100_000
        {
            return Err(invalid());
        }
        let start = 12 + len as u64;
        let mut end = 0;
        let mut index = BTreeMap::new();
        for (i, t) in m.tiles.iter().enumerate() {
            if t.z > 22
                || t.x >= (1 << t.z)
                || t.y >= (1 << t.z)
                || t.length == 0
                || t.length > 256 * 1024
                || t.raw_length > 1024 * 1024
                || t.offset != end
                || !valid_hash(&t.sha256)
                || index.insert((t.z, t.x, t.y), i).is_some()
            {
                return Err(invalid());
            }
            end = end.checked_add(u64::from(t.length)).ok_or_else(invalid)?;
        }
        if start + end != size {
            return Err(invalid());
        }
        Ok(Self {
            manifest: m,
            path: path.into(),
            start,
            index,
        })
    }

    pub fn tile(&self, z: u8, x: u32, y: u32) -> io::Result<Option<Tile>> {
        let Some(i) = self.index.get(&(z, x, y)) else {
            return Ok(None);
        };
        let entry = &self.manifest.tiles[*i];
        let mut f = File::open(&self.path)?;
        f.seek(SeekFrom::Start(self.start + entry.offset))?;
        let mut compressed = vec![0; entry.length as usize];
        f.read_exact(&mut compressed)?;
        if hash(&compressed) != entry.sha256 {
            return Err(invalid());
        }
        let mut raw = Vec::with_capacity(entry.raw_length as usize);
        ZlibDecoder::new(compressed.as_slice())
            .take(1024 * 1024 + 1)
            .read_to_end(&mut raw)?;
        if raw.len() != entry.raw_length as usize {
            return Err(invalid());
        }
        let tile: Tile = serde_json::from_slice(&raw)?;
        for f in tile.features.iter().chain(&tile.places) {
            if ![
                "place",
                "road",
                "cycleway",
                "route",
                "water",
                "waterline",
                "park",
                "unpaved",
                "repair",
                "junction",
            ]
            .contains(&f.kind.as_str())
                || f.points.is_empty()
                || f.points
                    .iter()
                    .flatten()
                    .any(|x| !x.is_finite() || x.abs() > 100_000_000.)
                || f.label.len() > 32
                || f.name.len() > 256
                || f.road.len() > 32
                || f.place.len() > 32
                || !(-1..=1).contains(&f.direction)
            {
                return Err(invalid());
            }
        }
        Ok(Some(tile))
    }

    pub fn validate(&self) -> io::Result<()> {
        for t in &self.manifest.tiles {
            self.tile(t.z, t.x, t.y)?;
        }
        Ok(())
    }
}

pub fn installed(root: &Path) -> Vec<Package> {
    let mut paths: Vec<_> = root
        .join("installed")
        .read_dir()
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "mvmap"))
        .collect();
    paths.sort();
    paths.iter().filter_map(|p| Package::open(p).ok()).collect()
}
