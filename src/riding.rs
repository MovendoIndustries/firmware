//! Optional ride camera. World coordinates are relative to the original
//! north-up viewport, so default tile placement stays pixel-identical.
use crate::navigation::{Fix, HEIGHT, WIDTH, Zoom};
use serde::Deserialize;

#[derive(Default, Debug, Clone, Deserialize, PartialEq)]
pub struct Motion {
    pub speed_kmh: Option<f32>,
    pub turn_m: Option<f32>,
    pub street: Option<String>,
}

impl Motion {
    pub fn read() -> Self {
        std::env::var_os("MOVENDO_MOTION_FILE")
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }
}

#[derive(Default)]
pub struct Camera {
    pub heading_up: bool,
    pub ahead: bool,
    pub auto: bool,
    pub turns: bool,
    pub manual: bool,
    bearing: Option<f32>,
    fast: bool,
    close: bool,
    restore: Option<u8>,
}

#[derive(Clone, Copy, Debug)]
pub struct View {
    pub rider: [f32; 2],
    pub bearing: f32,
    pub heading: f32,
    sin: f32,
    cos: f32,
}

impl Default for View {
    fn default() -> Self {
        Self::new(0., 0., false)
    }
}

impl View {
    fn new(bearing: f32, heading: f32, ahead: bool) -> Self {
        let (sin, cos) = bearing.to_radians().sin_cos();
        let (dx, dy) = (heading - bearing).to_radians().sin_cos();
        let rider = if ahead {
            [160. - 64. * dx, 240. + 88. * dy]
        } else {
            [160., 240.]
        };
        Self {
            rider,
            bearing,
            heading: heading - bearing,
            sin,
            cos,
        }
    }
    pub fn screen(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let (x, y) = (x - 160., y - 240.);
        [
            self.rider[0] + x * self.cos + y * self.sin,
            self.rider[1] - x * self.sin + y * self.cos,
        ]
    }
    pub fn world(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let (x, y) = (x - self.rider[0], y - self.rider[1]);
        [
            160. + x * self.cos - y * self.sin,
            240. + x * self.sin + y * self.cos,
        ]
    }
    pub fn corners(&self) -> [[f32; 2]; 4] {
        [
            [0., 0.],
            [WIDTH as f32, 0.],
            [0., HEIGHT as f32],
            [WIDTH as f32, HEIGHT as f32],
        ]
        .map(|p| self.world(p))
    }
    pub fn intersects(&self, x: i32, y: i32) -> bool {
        // World-axis overlap was checked when enumerating the tile range.
        let [a, b] = self.screen([x as f32 + 128., y as f32 + 128.]);
        let radius = 128. * (self.cos.abs() + self.sin.abs());
        a + radius > 0.
            && a - radius < WIDTH as f32
            && b + radius > 0.
            && b - radius < HEIGHT as f32
    }
}

impl Camera {
    // Suppress a stationary GPS wander of at most five metres. Compare
    // against the retained position so gradual movement can still escape.
    pub fn stabilize(&self, last: Option<Fix>, next: Option<Fix>, m: &Motion) -> Option<Fix> {
        if (self.heading_up || self.ahead || self.auto || self.turns)
            && m.speed_kmh.is_some_and(|s| (0.0..3.).contains(&s))
            && let (Some(a), Some(b)) = (last, next)
            && (a.lat - b.lat).hypot((a.lon - b.lon) * a.lat.to_radians().cos()) * 111_200. < 5.
        {
            return Some(a);
        }
        next
    }

    pub fn toggle(&mut self, mode: &str) {
        match mode {
            "h" => self.heading_up = !self.heading_up,
            "l" => self.ahead = !self.ahead,
            "a" => {
                self.auto = !self.auto;
                self.manual = false
            }
            "i" => {
                self.turns = !self.turns;
                self.manual = false
            }
            "r" => self.manual = false,
            _ => (),
        }
    }

    pub fn street<'a>(&self, motion: &'a Motion) -> Option<&'a str> {
        if self.close {
            motion
                .street
                .as_deref()
                .filter(|s| !s.is_empty() && s.len() <= 256)
        } else {
            None
        }
    }

    pub fn update(&mut self, fix: Fix, m: &Motion, z: &mut Zoom) -> View {
        let speed = m.speed_kmh.filter(|v| (0.0..=180.).contains(v));
        let stopped = speed.is_some_and(|s| s < 3.);
        let bearing = self.bearing.get_or_insert(fix.heading);
        let change = (fix.heading - *bearing + 180.).rem_euclid(360.) - 180.;
        if !stopped && change.abs() >= 3. {
            *bearing = fix.heading;
        }
        self.fast = speed.is_some_and(|s| s >= if self.fast { 25. } else { 30. });
        self.close = self.turns
            && m.turn_m
                .is_some_and(|d| (0.0..=if self.close { 110. } else { 80. }).contains(&d));
        if self.manual {
            self.restore = None;
        } else if self.auto || self.close {
            self.restore.get_or_insert(z.current());
            z.nearest(if self.close {
                17
            } else if self.fast {
                15
            } else {
                16
            });
        } else if let Some(old) = self.restore.take() {
            z.nearest(old)
        }
        View::new(
            if self.heading_up { *bearing } else { 0. },
            if self.heading_up || self.ahead {
                *bearing
            } else {
                fix.heading
            },
            self.ahead && !stopped,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hysteresis_override_and_turn_exit() {
        let mut c = Camera {
            auto: true,
            turns: true,
            ..Default::default()
        };
        let mut z = Zoom::new(vec![15, 16, 17]);
        for (speed, turn, level) in [
            (29., None, 16),
            (31., None, 15),
            (26., None, 15),
            (24., None, 16),
            (31., Some(70.), 17),
            (32., Some(90.), 17),
            (31., None, 15),
        ] {
            c.update(
                Fix::default(),
                &Motion {
                    speed_kmh: Some(speed),
                    turn_m: turn,
                    ..Default::default()
                },
                &mut z,
            );
            assert_eq!(z.current(), level);
        }
        c.manual = true;
        c.update(Fix::default(), &Motion::default(), &mut z);
        assert_eq!(z.current(), 15);
        c.toggle("r");
        c.update(Fix::default(), &Motion::default(), &mut z);
        assert_eq!(z.current(), 16);
    }
    #[test]
    fn stationary_position_filter() {
        let c = Camera {
            heading_up: true,
            ..Default::default()
        };
        let stopped = Motion {
            speed_kmh: Some(0.),
            ..Default::default()
        };
        let origin = Fix::parse("52.09 5.12 90");
        let jitter = Fix::parse("52.09001 5.12 180");
        assert_eq!(c.stabilize(origin, jitter, &stopped), origin);
        assert_eq!(c.stabilize(origin, None, &stopped), None);
        assert_eq!(c.stabilize(origin, jitter, &Motion::default()), jitter);
    }
    #[test]
    fn wrap_jitter_and_stationary() {
        let mut c = Camera {
            heading_up: true,
            ahead: true,
            ..Default::default()
        };
        let mut z = Zoom::new(vec![16]);
        for (heading, speed, expected) in [
            (359., 15., 359.),
            (1., 15., 359.),
            (90., 0., 359.),
            (5., 15., 5.),
        ] {
            let view = c.update(
                Fix {
                    heading,
                    ..Default::default()
                },
                &Motion {
                    speed_kmh: Some(speed),
                    ..Default::default()
                },
                &mut z,
            );
            assert_eq!(view.bearing, expected);
            assert_eq!(view.rider[1], if speed == 0. { 240. } else { 328. });
        }
    }
}

#[test]
fn no_seams_at_rotated_tile_boundaries() {
    for degrees in (0..360).step_by(7) {
        let view = View::new(degrees as f32, degrees as f32, true);
        let tiles = crate::navigation::viewport((32768., 32768.), 16, &view);
        for x in (0..320).step_by(9).chain([319]) {
            for y in (0..480).step_by(9).chain([479]) {
                let [a, b] = view.world([x as f32 + 0.5, y as f32 + 0.5]);
                assert!(
                    tiles
                        .iter()
                        .any(|t| (0.0..256.).contains(&(a - t.left as f32))
                            && (0.0..256.).contains(&(b - t.top as f32)))
                );
            }
        }
    }
}
