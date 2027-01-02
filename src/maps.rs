use crate::navigation::{Fix, Key};
use crate::package::{self, Feature, Package};
use slint::Image;
use slint_mapping::{TileKey, TileSource, projection::lonlat_to_tile, sources::FileTileSource};
use std::path::{Path, PathBuf};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, StrokeDash, Transform};

pub struct RenderedTile {
    pub bitmap: Image,
    pub annotations: Vec<Feature>,
}

pub trait MapBackend {
    fn project(&self, fix: Fix, zoom: u8) -> (f64, f64);
    fn tile(&self, key: Key) -> Option<RenderedTile> {
        self.tile_layer(key, false)
    }
    fn tile_layer(&self, key: Key, defer_markers: bool) -> Option<RenderedTile>;
    fn demo(&self, fix: Fix, zoom: u8) -> bool;
    fn reload(&mut self) -> Option<Vec<u8>> {
        None
    }
}

pub struct OfflineMap {
    png: FileTileSource,
    root: PathBuf,
    store: PathBuf,
    packages: Vec<Package>,
    stamp: Vec<(PathBuf, u64, Option<std::time::SystemTime>)>,
}

impl OfflineMap {
    pub fn with_store(root: PathBuf, store: PathBuf) -> Self {
        let mut map = Self {
            png: FileTileSource::new(root.clone()),
            root,
            store,
            packages: Vec::new(),
            stamp: Vec::new(),
        };
        map.reload();
        map
    }

    pub fn levels(&self) -> Vec<u8> {
        let mut levels = levels(&self.root);
        levels.extend(
            self.packages
                .iter()
                .flat_map(|p| p.manifest.tiles.iter().map(|t| t.z)),
        );
        levels.sort_unstable();
        levels.dedup();
        levels
    }
}

impl MapBackend for OfflineMap {
    fn project(&self, fix: Fix, zoom: u8) -> (f64, f64) {
        lonlat_to_tile(fix.lon, fix.lat, zoom.into())
    }

    fn demo(&self, fix: Fix, zoom: u8) -> bool {
        let (x, y) = self.project(fix, zoom);
        self.root.join("DEMO.txt").is_file()
            && !self.packages.iter().any(|p| {
                p.manifest
                    .tiles
                    .iter()
                    .any(|t| t.z == zoom && t.x == x.floor() as u32 && t.y == y.floor() as u32)
            })
    }

    fn tile_layer(&self, key: Key, defer_markers: bool) -> Option<RenderedTile> {
        let mut features = Vec::new();
        let mut found = false;
        for p in &self.packages {
            match p.tile(key.z, key.x, key.y) {
                Ok(Some(tile)) => {
                    found = true;
                    features.extend(tile.features);
                    features.extend(tile.places);
                }
                Ok(None) => (),
                Err(e) => eprintln!("Map tile rejected: {e}"),
            }
        }
        if found {
            let bitmap = render(&mut features, key.z, defer_markers);
            features.retain(|f| {
                matches!(f.kind.as_str(), "junction" | "repair" | "place")
                    || (matches!(f.kind.as_str(), "road" | "cycleway")
                        && (!f.name.is_empty() || f.direction != 0))
            });
            return Some(RenderedTile {
                bitmap,
                annotations: features,
            });
        }
        self.png
            .tile(TileKey {
                x: key.x,
                y: key.y,
                z: key.z,
            })
            .filter(|image| image.size().width == 256 && image.size().height == 256)
            .map(|bitmap| RenderedTile {
                bitmap,
                annotations: Vec::new(),
            })
    }

    fn reload(&mut self) -> Option<Vec<u8>> {
        let mut stamp: Vec<_> = entries(&self.store.join("installed"))
            .filter_map(|e| {
                let path = e.path();
                if path.extension()? != "mvmap" {
                    return None;
                }
                let m = e.metadata().ok()?;
                Some((path, m.len(), m.modified().ok()))
            })
            .collect();
        stamp.sort_by(|a, b| a.0.cmp(&b.0));
        if stamp == self.stamp {
            return None;
        }
        self.packages = package::installed(&self.store);
        self.stamp = stamp;
        Some(self.levels())
    }
}

// Local PNG directories remain supported beside activated vector packages.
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

// Pixel widths on the Energia display, from regional to street level.
pub(crate) fn road_style(class: &str, z: u8) -> (u8, f32) {
    let (rank, widths) = match class {
        "motorway" | "trunk" | "primary" => (0, [1.5, 2., 2.5, 3.5, 5., 7.]),
        "secondary" => (1, [1., 1.5, 2., 3., 4., 6.]),
        "tertiary" => (2, [0., 1., 1.5, 2., 3., 5.]),
        "" => (3, [0.8, 0.9, 1., 1.5, 2.6, 4.]),
        "residential" | "living_street" | "pedestrian" => (3, [0., 0., 0., 1.5, 2.6, 4.]),
        "service" => (4, [0., 0., 0., 0., 1.2, 2.]),
        "footway" | "path" | "steps" | "track" => (5, [0., 0., 0., 0., 0.85, 1.3]),
        _ => (3, [0., 0., 0.9, 1.5, 2.6, 4.]),
    };
    (rank, widths[z.clamp(12, 17) as usize - 12])
}

fn render(features: &mut [Feature], z: u8, defer_markers: bool) -> Image {
    let mut pixmap = Pixmap::new(256, 256).unwrap();
    // Movendo Navigation day palette; raster demos keep their original colors.
    pixmap.fill(Color::from_rgba8(0xff, 0xeb, 0xd7, 255));
    let rank = |kind: &str| match kind {
        "park" => 0,
        "water" => 1,
        "waterline" => 2,
        "road" => 3,
        "cycleway" => 4,
        "route" => 5,
        "unpaved" => 6,
        _ => 7,
    };
    features.sort_by_key(|f| rank(&f.kind));
    let mut markers: Vec<(f32, f32)> = Vec::new();
    // Draw casings underneath the full street network to keep junctions open.
    for layer in 0..3 {
        for f in features.iter() {
            let rank = rank(&f.kind);
            if f.kind == "place"
                || !match layer {
                    0 => rank < 3,
                    1 => rank == 3,
                    _ => rank >= 3,
                }
            {
                continue;
            }
            let (priority, road_width) = road_style(&f.road, z);
            let zoom = z.clamp(12, 17) as usize - 12;
            if rank == 3 && (road_width == 0. || (layer == 1 && priority > 4)) {
                continue;
            }
            let mut paint = Paint {
                anti_alias: true,
                ..Default::default()
            };
            let (rgb, width) = match f.kind.as_str() {
                "park" => ([0x93, 0xf3, 0xef], 0.),
                "water" => ([0x93, 0xbb, 0xf3], 0.),
                "waterline" => ([0x93, 0xbb, 0xf3], [0.65, 0.9, 1.25, 2., 3., 5.][zoom]),
                "road" if priority == 5 => ([145, 127, 110], road_width),
                "road" => ([255, 255, 255], road_width),
                "cycleway" => ([217, 87, 75], [1., 1., 1.1, 1.6, 2., 3.][zoom]),
                "route" => ([33, 137, 91], [1., 1.2, 1.4, 2., 2.2, 2.5][zoom]),
                "unpaved" => ([157, 111, 64], 2.),
                _ => ([24, 106, 72], 1.),
            };
            paint.set_color_rgba8(rgb[0], rgb[1], rgb[2], 255);
            let [x, y] = f.points[0];
            if f.kind == "junction" || f.kind == "repair" {
                if markers
                    .iter()
                    .any(|(mx, my)| (x - mx).powi(2) + (y - my).powi(2) < 24. * 24.)
                {
                    continue;
                }
                markers.push((x, y));
                if !defer_markers {
                    draw_marker(&mut pixmap, f, x, y);
                }
                continue;
            }
            let mut path = PathBuilder::new();
            path.move_to(x, y);
            for [x, y] in &f.points[1..] {
                path.line_to(*x, *y);
            }

            if width == 0. {
                path.close();
            }
            let Some(path) = path.finish() else {
                continue;
            };
            if width == 0. {
                pixmap.fill_path(
                    &path,
                    &paint,
                    FillRule::EvenOdd,
                    Transform::identity(),
                    None,
                );
            } else {
                if layer == 1 {
                    paint.set_color_rgba8(0x16, 0x2e, 0x36, 95);
                }
                let stroke = Stroke {
                    line_join: tiny_skia::LineJoin::Round,
                    line_cap: tiny_skia::LineCap::Round,
                    width: if layer == 1 { width + 1.35 } else { width },
                    dash: if f.kind == "unpaved" || (priority == 5 && f.kind == "road") {
                        StrokeDash::new(vec![3., 4.], 0.)
                    } else {
                        None
                    },
                    ..Default::default()
                };
                // Keep cycling and surface markings legible on saturated land,
                // greenspace and water without changing their semantic colors.
                if matches!(f.kind.as_str(), "cycleway" | "route" | "unpaved") {
                    let mut casing = paint.clone();
                    casing.set_color_rgba8(255, 255, 255, 255);
                    pixmap.stroke_path(
                        &path,
                        &casing,
                        &Stroke {
                            width: width + if z < 15 { 0.8 } else { 1.6 },
                            ..stroke.clone()
                        },
                        Transform::identity(),
                        None,
                    );
                }
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
    }
    Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(
        pixmap.data(),
        256,
        256,
    ))
}

fn draw_digits(pixmap: &mut Pixmap, label: &str, x: f32, y: f32, paint: &Paint) {
    // Compact, legible numbered cycling junctions without a font allocation per tile.
    const DIGITS: [&str; 10] = [
        "111101101101111",
        "010110010010111",
        "111001111100111",
        "111001111001111",
        "101101111001001",
        "111100111001111",
        "111100111101111",
        "111001001001001",
        "111101111101111",
        "111101111001111",
    ];
    let label: Vec<_> = label
        .chars()
        .filter_map(|c| c.to_digit(10))
        .take(3)
        .collect();
    let start = x - (label.len() as f32 * 8. - 2.) / 2.;
    for (i, d) in label.iter().enumerate() {
        for (pixel, b) in DIGITS[*d as usize].bytes().enumerate() {
            if b == b'1'
                && let Some(r) = tiny_skia::Rect::from_xywh(
                    start + i as f32 * 8. + (pixel % 3) as f32 * 2.,
                    y - 5. + (pixel / 3) as f32 * 2.,
                    2.,
                    2.,
                )
            {
                pixmap.fill_rect(r, paint, Transform::identity(), None);
            }
        }
    }
}

pub(crate) fn draw_marker(pixmap: &mut Pixmap, f: &Feature, x: f32, y: f32) {
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    paint.set_color_rgba8(24, 106, 72, 255);
    let radius = if f.kind == "junction" { 10. } else { 7. };
    let Some(circle) = PathBuilder::from_circle(x, y, radius) else {
        return;
    };
    pixmap.fill_path(
        &circle,
        &paint,
        FillRule::Winding,
        Transform::identity(),
        None,
    );
    paint.set_color_rgba8(255, 255, 255, 255);
    if f.kind == "junction" {
        draw_digits(pixmap, &f.label, x, y, &paint);
    } else {
        for (dx, dy, w, h) in [(-4., -1., 8., 2.), (-1., -4., 2., 8.)] {
            if let Some(r) = tiny_skia::Rect::from_xywh(x + dx, y + dy, w, h) {
                pixmap.fill_rect(r, &paint, Transform::identity(), None);
            }
        }
    }
}
