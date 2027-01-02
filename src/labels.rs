//! Lay out text once per viewport so street names can span tile seams.
use crate::{
    maps::{RenderedTile, road_style},
    navigation::{HEIGHT, Key, Placement, WIDTH},
};
use std::collections::{BTreeMap, HashSet};
use tiny_skia::{FillRule, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};
use ttf_parser::{Face, OutlineBuilder};

struct Outline(PathBuilder);
impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, x: f32, y: f32, a: f32, b: f32) {
        self.0.quad_to(x, y, a, b);
    }
    fn curve_to(&mut self, x: f32, y: f32, a: f32, b: f32, c: f32, d: f32) {
        self.0.cubic_to(x, y, a, b, c, d);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

type Point = [f32; 2];
fn distance(a: Point, b: Point) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

struct Layout {
    rider: Point,
    canvas: Pixmap,
    // Occupied circles along each baseline approximate rotated text bounds.
    occupied: Vec<(Point, f32)>,
}
impl Layout {
    fn reserve(&mut self, [x, y]: Point, angle: f32, width: f32, radius: f32) -> bool {
        let steps = (width / 6.).ceil().max(1.) as usize;
        let mut points = Vec::new();
        for i in 0..=steps {
            let d = width * (i as f32 / steps as f32 - 0.5);
            let p = [x + d * angle.cos(), y + d * angle.sin()];
            if p[0] < radius
                || p[0] > WIDTH as f32 - radius
                || p[1] < radius
                || p[1] > HEIGHT as f32 - 14. - radius
                || (p[0] > 222. && p[1] < 54.)
                || self
                    .occupied
                    .iter()
                    .any(|&(q, r)| distance(p, q) < r + radius)
            {
                return false;
            }
            points.push((p, radius));
        }
        self.occupied.extend(points);
        true
    }

    fn ink(&mut self, path: &tiny_skia::Path, transform: Transform, halo: f32) {
        let mut paint = Paint::default();
        paint.set_color_rgba8(255, 255, 255, 245);
        self.canvas.stroke_path(
            path,
            &paint,
            &Stroke {
                width: halo,
                line_join: LineJoin::Round,
                ..Default::default()
            },
            transform,
            None,
        );
        paint.set_color_rgba8(0x16, 0x2e, 0x36, 255);
        self.canvas
            .fill_path(path, &paint, FillRule::Winding, transform, None);
    }

    fn text(&mut self, face: &Face, name: &str, size: f32, lines: &[Vec<Point>], place: bool) {
        let scale = size / face.units_per_em() as f32;
        let glyphs: Vec<_> = name
            .chars()
            .map(|c| face.glyph_index(c).unwrap_or_default())
            .collect();
        let advance = |g| face.glyph_hor_advance(g).unwrap_or_default() as f32 * scale;
        let width = glyphs.iter().map(|&g| advance(g)).sum::<f32>();
        if width > 290. {
            return;
        }
        let mut options = Vec::new();
        for line in lines {
            if place {
                let [x, y] = line[0];
                options.push(([x, y], 0.));
                if distance([x, y], self.rider) < 50. {
                    options.push(([x, y - 54.], 0.));
                    options.push(([x, y + 54.], 0.));
                }
                continue;
            }
            // Only use runs with little deviation from the baseline.
            for (i, &a) in line.iter().enumerate() {
                // Bound the search on densely sampled or degenerate ways.
                for (j, &b) in line.iter().enumerate().skip(i + 1).take(128) {
                    let len = distance(a, b);
                    if len < width + 5. {
                        continue;
                    }
                    let dx = (b[0] - a[0]) / len;
                    let dy = (b[1] - a[1]) / len;
                    if line[i + 1..j]
                        .iter()
                        .any(|p| ((p[0] - a[0]) * dy - (p[1] - a[1]) * dx).abs() > 4.)
                    {
                        break;
                    }
                    let angle = if dx < 0. {
                        (-dy).atan2(-dx)
                    } else {
                        dy.atan2(dx)
                    };
                    for fraction in [0.5, 0.25, 0.75] {
                        let d = width / 2. + (len - width) * fraction;
                        options.push(([a[0] + dx * d, a[1] + dy * d], angle));
                    }
                    break;
                }
            }
        }
        if !place {
            options.sort_by_key(|(p, _)| distance(*p, self.rider) as i32);
        }
        for (center, angle) in options {
            if !self.reserve(center, angle, width, size * 0.75 + 3.) {
                continue;
            }
            let mut x = -width / 2.;
            let (s, c) = angle.sin_cos();
            let mut word = PathBuilder::new();
            for g in glyphs {
                let mut outline = Outline(PathBuilder::new());
                face.outline_glyph(g, &mut outline);
                if let Some(path) = outline.0.finish() {
                    let y = size * 0.34;
                    let transform = Transform::from_row(
                        c * scale,
                        s * scale,
                        s * scale,
                        -c * scale,
                        center[0] + x * c - y * s,
                        center[1] + x * s + y * c,
                    );
                    if let Some(glyph) = path.transform(transform) {
                        word.push_path(&glyph);
                    }
                }
                x += advance(g);
            }
            if let Some(path) = word.finish() {
                self.ink(&path, Transform::identity(), 2.8);
            }
            break;
        }
    }
}

// OSM splits a street at changes of access, direction and surface.
fn join(lines: &mut Vec<Vec<Point>>, mut next: Vec<Point>) {
    while let Some(i) = lines.iter().position(|l| {
        [l[0], *l.last().unwrap()]
            .iter()
            .any(|&p| distance(p, next[0]) < 0.05 || distance(p, *next.last().unwrap()) < 0.05)
    }) {
        let mut prev = lines.swap_remove(i);
        if distance(prev[0], next[0]) < 0.05 || distance(prev[0], *next.last().unwrap()) < 0.05 {
            prev.reverse();
        }
        if distance(*prev.last().unwrap(), next[0]) >= 0.05 {
            next.reverse();
        }
        prev.extend_from_slice(&next[1..]);
        next = prev;
    }
    lines.push(next);
}

pub fn render(
    positions: &[Placement],
    tiles: &[(Key, RenderedTile)],
    scale_width: i32,
) -> slint::Image {
    render_view(positions, tiles, scale_width, &Default::default(), None)
}
pub fn render_view(
    positions: &[Placement],
    tiles: &[(Key, RenderedTile)],
    scale_width: i32,
    view: &crate::riding::View,
    street: Option<&str>,
) -> slint::Image {
    let mut names = BTreeMap::<(bool, u8, &str), Vec<Vec<Point>>>::new();
    let mut arrows = Vec::new();
    let mut markers = Vec::new();
    let mut seen = HashSet::new();
    let mut occupied = vec![(view.rider, 30.)];
    if street.is_some() {
        for x in (10..220).step_by(10) {
            occupied.push(([x as f32, 30.], 24.));
        }
    }
    for x in (10..scale_width + 40).step_by(10) {
        occupied.push(([x as f32, 446.], 26.));
    }
    for pos in positions {
        let Some((_, tile)) = tiles.iter().find(|(k, _)| *k == pos.key) else {
            continue;
        };
        for f in &tile.annotations {
            let project = |[x, y]: Point| view.screen([x + pos.left as f32, y + pos.top as f32]);
            let [x, y] = project(f.points[0]);
            if matches!(f.kind.as_str(), "junction" | "repair") {
                if view.bearing != 0.
                    && !markers
                        .iter()
                        .any(|(point, _)| distance(*point, [x, y]) < 24.)
                {
                    markers.push(([x, y], f));
                }
                occupied.push(([x, y], 11.));
                continue;
            }
            let end = project(*f.points.last().unwrap());
            if !seen.insert((
                &f.name,
                x.round() as i32,
                y.round() as i32,
                end[0].round() as i32,
                end[1].round() as i32,
                f.points.len(),
            )) {
                continue;
            }
            let line: Vec<_> = f.points.iter().copied().map(project).collect();
            if f.direction != 0 {
                for pair in line.windows(2) {
                    let [a, b] = if f.direction > 0 {
                        [pair[0], pair[1]]
                    } else {
                        [pair[1], pair[0]]
                    };
                    if distance(a, b) > 13. {
                        arrows.push((
                            [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.],
                            (b[1] - a[1]).atan2(b[0] - a[0]),
                        ));
                    }
                }
            }
            if f.name.is_empty() {
                continue;
            }
            let rank = match f.place.as_str() {
                "city" | "town" => 0,
                "suburb" | "village" => 1,
                "neighbourhood" => 2,
                _ => 3 + road_style(&f.road, pos.key.z).0,
            };
            let lines = names
                .entry((street != Some(f.name.as_str()), rank, &f.name))
                .or_default();
            if rank < 3 {
                lines.push(line);
            } else {
                join(lines, line);
            }
        }
    }
    if names.is_empty() && arrows.is_empty() && markers.is_empty() {
        return Default::default();
    }
    let mut layout = Layout {
        rider: view.rider,
        canvas: Pixmap::new(WIDTH as u32, HEIGHT as u32).unwrap(),
        occupied,
    };
    for ([x, y], feature) in markers {
        crate::maps::draw_marker(&mut layout.canvas, feature, x.round(), y.round());
    }
    let place_font =
        Face::parse(include_bytes!("../assets/LiberationSans-Regular.ttf"), 0).unwrap();
    let street_font = Face::parse(include_bytes!("../assets/DMSans.ttf"), 0).unwrap();
    let mut drawn = HashSet::new();
    for ((_, rank, name), lines) in names {
        if drawn.contains(name) {
            continue;
        }
        let before = layout.occupied.len();
        let size = match rank {
            0 => 19.,
            1 => 16.,
            2 => 14.,
            3..=5 => 13.,
            _ => 13.,
        };
        let place = rank < 3;
        let font = if place { &place_font } else { &street_font };
        layout.text(font, name, size, &lines, place);
        if layout.occupied.len() > before {
            drawn.insert(name);
        }
    }
    let mut path = PathBuilder::new();
    path.move_to(-4., -3.);
    path.line_to(4., 0.);
    path.line_to(-4., 3.);
    path.line_to(-2., 0.);
    path.close();
    let arrow = path.finish().unwrap();
    let mut placed = Vec::new();
    for (p, angle) in arrows {
        if placed.iter().any(|&q| distance(p, q) < 65.) || !layout.reserve(p, angle, 6., 5.) {
            continue;
        }
        placed.push(p);
        layout.ink(
            &arrow,
            Transform::from_rotate(angle.to_degrees()).post_translate(p[0], p[1]),
            1.8,
        );
    }
    slint::Image::from_rgba8_premultiplied(slint::SharedPixelBuffer::clone_from_slice(
        layout.canvas.data(),
        WIDTH as u32,
        HEIGHT as u32,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn joins_reversed_fragments_across_seams() {
        let mut lines = vec![
            vec![[80., 100.], [100., 100.]],
            vec![[160., 100.], [140., 100.]],
        ];
        join(&mut lines, vec![[140., 100.], [100., 100.]]);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].len(), 4);
        assert_eq!(distance(lines[0][0], lines[0][3]), 80.);
    }

    #[test]
    fn placement_avoids_rider_edges_and_crossing_names() {
        let mut layout = Layout {
            canvas: Pixmap::new(320, 480).unwrap(),
            rider: [160., 240.],
            occupied: vec![([160., 240.], 30.)],
        };
        assert!(!layout.reserve([160., 240.], 0., 100., 12.));
        assert!(!layout.reserve([10., 100.], 0., 80., 12.));
        assert!(layout.reserve([140., 100.], 0., 120., 12.));
        assert!(!layout.reserve([140., 100.], std::f32::consts::FRAC_PI_2, 80., 12.));
    }

    #[test]
    fn arrow_reverses_with_bicycle_direction() {
        let key = Key { x: 0, y: 0, z: 17 };
        let pixels = |direction: i8| {
            let feature=serde_json::from_value(serde_json::json!({"kind":"road","points":[[50,80],[150,80]],"direction":direction})).unwrap();
            let tile = RenderedTile {
                bitmap: Default::default(),
                annotations: vec![feature],
            };
            render(
                &[Placement {
                    key,
                    left: 0,
                    top: 0,
                }],
                &[(key, tile)],
                80,
            )
            .to_rgba8()
            .unwrap()
        };
        let forward = pixels(1);
        let reverse = pixels(-1);
        assert_ne!(forward.as_bytes(), reverse.as_bytes());
        assert_eq!(
            forward.as_slice().iter().filter(|p| p.a > 0).count(),
            reverse.as_slice().iter().filter(|p| p.a > 0).count()
        );
    }
}
