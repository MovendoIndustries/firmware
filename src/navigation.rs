use std::{fs, path::PathBuf};

pub const WIDTH: i32 = 320;
pub const HEIGHT: i32 = 480;
const TILE: i32 = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Fix {
    pub lat: f64,
    pub lon: f64,
    pub heading: f32,
}

impl Fix {
    pub fn parse(line: &str) -> Option<Self> {
        let mut fields = line.split_whitespace();
        let lat = fields.next()?.parse().ok()?;
        let lon = fields.next()?.parse().ok()?;
        let heading: f32 = fields.next()?.parse().ok()?;
        if fields.next().is_some()
            || !(-85.05112878..=85.05112878).contains(&lat)
            || !(-180.0..=180.0).contains(&lon)
            || !heading.is_finite()
        {
            return None;
        }
        Some(Self {
            lat,
            lon,
            heading: heading.rem_euclid(360.0),
        })
    }

    pub fn scale(self, zoom: u8) -> (i32, String) {
        let mpp =
            40_075_016.686 * self.lat.to_radians().cos() / (TILE as f64 * 2f64.powi(zoom.into()));
        let target = 110.0 * mpp;
        let base = 10f64.powf(target.log10().floor());
        let meters = base
            * if target >= 5.0 * base {
                5.0
            } else if target >= 2.0 * base {
                2.0
            } else {
                1.0
            };
        let label = if meters >= 1000.0 {
            format!("{} km", meters / 1000.0)
        } else {
            format!("{} m", meters)
        };
        ((meters / mpp).round() as i32, label)
    }
}

pub trait Gps {
    fn fix(&self) -> Option<Fix>;
}

pub struct MockGps(pub Option<PathBuf>);
impl Gps for MockGps {
    fn fix(&self) -> Option<Fix> {
        match &self.0 {
            Some(path) => Fix::parse(&fs::read_to_string(path).ok()?),
            None => Some(Fix::default()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub x: u32,
    pub y: u32,
    pub z: u8,
}

pub struct Placement {
    pub key: Key,
    pub left: i32,
    pub top: i32,
}

// Project once and round the viewport origin, so adjacent tiles share an edge.
pub fn visible((x, y): (f64, f64), z: u8) -> Vec<Placement> {
    viewport((x, y), z, &Default::default())
}

pub fn viewport((x, y): (f64, f64), z: u8, view: &crate::riding::View) -> Vec<Placement> {
    let corners = view.corners();
    let min = |axis: usize| {
        corners
            .iter()
            .map(|p| p[axis].floor() as i64)
            .min()
            .unwrap()
    };
    let max = |axis: usize| corners.iter().map(|p| p[axis].ceil() as i64).max().unwrap();
    let n = 1i64 << z;
    let left = (x * TILE as f64).round() as i64 - i64::from(WIDTH / 2);
    let top = (y * TILE as f64).round() as i64 - i64::from(HEIGHT / 2);
    let size = i64::from(TILE);
    let mut tiles = Vec::with_capacity(9);
    for row in (top + min(1)).div_euclid(size)..=(top + max(1) - 1).div_euclid(size) {
        if !(0..n).contains(&row) {
            continue;
        }
        for col in (left + min(0)).div_euclid(size)..=(left + max(0) - 1).div_euclid(size) {
            if !view.intersects((col * size - left) as i32, (row * size - top) as i32) {
                continue;
            }
            tiles.push(Placement {
                key: Key {
                    x: col.rem_euclid(n) as u32,
                    y: row as u32,
                    z,
                },
                left: (col * size - left) as i32,
                top: (row * size - top) as i32,
            });
        }
    }
    tiles
}

pub struct Zoom {
    pub levels: Vec<u8>,
    index: usize,
}

impl Zoom {
    const DEFAULT_LEVEL: u8 = 16;

    pub fn new(levels: Vec<u8>) -> Self {
        let index = levels
            .iter()
            .enumerate()
            .min_by_key(|(_, z)| z.abs_diff(Self::DEFAULT_LEVEL))
            .map_or(0, |(i, _)| i);
        Self { levels, index }
    }
    pub fn nearest(&mut self, level: u8) {
        self.index = self
            .levels
            .iter()
            .enumerate()
            .min_by_key(|(_, z)| z.abs_diff(level))
            .map_or(0, |(i, _)| i);
    }
    pub fn current(&self) -> u8 {
        self.levels
            .get(self.index)
            .copied()
            .unwrap_or(Self::DEFAULT_LEVEL)
    }
    pub fn step(&mut self, delta: isize) -> bool {
        let next = self.index.saturating_add_signed(delta);
        if next == self.index || next >= self.levels.len() {
            return false;
        }
        self.index = next;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gps_input() {
        assert_eq!(Fix::parse("52 5 -10").unwrap().heading, 350.);
        for bad in ["NaN 5 0", "86 0 0", "0 181 0", "0 0 inf", "52 5"] {
            assert!(Fix::parse(bad).is_none());
        }
    }
    #[test]
    fn zoom_limits_and_gaps() {
        let mut zoom = Zoom::new(vec![12, 15, 17]);
        assert_eq!(zoom.current(), 15);
        assert!(zoom.step(1));
        assert_eq!(zoom.current(), 17);
        assert!(!zoom.step(1));
        assert!(zoom.step(-1) && zoom.step(-1));
        assert!(!zoom.step(-1));
        assert!(!Zoom::new(vec![]).step(1));
    }
    #[test]
    fn centered_at_tile_boundary_and_after_movement() {
        for z in 14..=16 {
            let mid = f64::from(1u32 << (z - 1));
            let tiles = visible((mid, mid), z);
            assert_eq!(tiles.len(), 4);
            assert_eq!((tiles[3].left, tiles[3].top), (160, 240));
            let shifted = visible((mid + 0.5, mid + 0.5), z);
            assert_eq!(shifted.len(), 9);
            assert_eq!((shifted[4].left, shifted[4].top), (32, 112));
        }
    }
    #[test]
    fn wraps_longitude_and_clips_at_poles() {
        let tiles = visible((0., 0.), 4);
        assert_eq!(tiles.len(), 2);
        assert_eq!(tiles[0].key, Key { x: 15, y: 0, z: 4 });
    }
    #[test]
    fn scale_tracks_latitude() {
        let fix = Fix::default();
        assert_eq!(fix.scale(15), (105, "500 m".into()));
        assert_eq!(Fix { lat: 60., ..fix }.scale(15), fix.scale(16));
    }
}
