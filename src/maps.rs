use crate::navigation::{Fix, Key};
use slint::Image;
use slint_mapping::{TileKey, TileSource, projection::lonlat_to_tile, sources::FileTileSource};
use std::path::{Path, PathBuf};

pub trait MapBackend {
    fn project(&self, fix: Fix, zoom: u8) -> (f64, f64);
    fn tile(&self, key: Key) -> Option<Image>;
}

pub struct OfflineMap(FileTileSource);

impl OfflineMap {
    pub fn new(root: PathBuf) -> Self {
        Self(FileTileSource::new(root))
    }
}

impl MapBackend for OfflineMap {
    fn project(&self, fix: Fix, zoom: u8) -> (f64, f64) {
        lonlat_to_tile(fix.lon, fix.lat, zoom.into())
    }

    fn tile(&self, key: Key) -> Option<Image> {
        self.0
            .tile(TileKey {
                x: key.x,
                y: key.y,
                z: key.z,
            })
            .filter(|image| image.size().width == 256 && image.size().height == 256)
    }
}

// A future receiver can stage packets on SD and return the completed directory.
pub trait MapImport {
    fn prepare(self) -> std::io::Result<PathBuf>;
}

pub struct LocalDirectory(pub PathBuf);
impl MapImport for LocalDirectory {
    fn prepare(self) -> std::io::Result<PathBuf> {
        self.0.read_dir()?;
        Ok(self.0)
    }
}

fn is_coordinate(name: &std::ffi::OsStr, limit: u32) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    name.parse::<u32>()
        .is_ok_and(|n| n < limit && name == n.to_string())
}

fn entries(path: &Path) -> impl Iterator<Item = std::fs::DirEntry> {
    path.read_dir().into_iter().flatten().flatten()
}

fn has_tile(root: &Path, zoom: u8) -> bool {
    let limit = 1u32 << zoom;
    entries(&root.join(zoom.to_string())).any(|column| {
        is_coordinate(&column.file_name(), limit)
            && entries(&column.path()).any(|entry| {
                let path = entry.path();
                path.extension().is_some_and(|ext| ext == "png")
                    && path.file_stem().is_some_and(|y| is_coordinate(y, limit))
                    && path.is_file()
            })
    })
}

pub fn levels(root: &Path) -> Vec<u8> {
    (0..=22).filter(|z| has_tile(root, *z)).collect()
}
