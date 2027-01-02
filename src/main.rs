#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
mod bluetooth;

use movendo_firmware::{
    maps::{LocalDirectory, MapBackend, MapImport, OfflineMap, RenderedTile},
    navigation::{Fix, Gps, Key, MockGps, Zoom, viewport},
    riding::{Camera, Motion, View},
};
use std::{cell::RefCell, env, path::PathBuf, rc::Rc, time::Duration};

slint::include_modules!();

struct Ride<M> {
    map: M,
    zoom: Zoom,
    fix: Option<Fix>,
    camera: Camera,
    motion: Motion,
    visible_tiles: Vec<(Key, RenderedTile)>,
}

impl<M: MapBackend> Ride<M> {
    fn refresh(&mut self, ui: &AppWindow) {
        ui.set_zoom(self.zoom.current().into());
        let Some(fix) = self.fix else {
            self.visible_tiles.clear();
            ui.set_map_labels(Default::default());
            ui.set_warning("Waiting for GPS".into());
            ui.set_has_fix(false);
            ui.set_frame(Default::default());
            ui.set_turn(Default::default());
            ui.set_rotated(false);
            ui.set_tiles(Default::default());
            return;
        };
        let view = self.camera.update(fix, &self.motion, &mut self.zoom);
        let z = self.zoom.current();
        ui.set_zoom(z.into());
        ui.set_has_fix(true);
        ui.set_rider_x(view.rider[0]);
        ui.set_rider_y(view.rider[1]);
        let rotated = view.bearing != 0.;
        if ui.get_rotated() != rotated {
            self.visible_tiles.clear();
            ui.set_rotated(rotated);
        }
        if rotated {
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><path transform="rotate({} 16 16)" fill="#162e36" d="M16 1 L20 7 L12 7 Z"/></svg>"##,
                -view.bearing
            );
            ui.set_compass(slint::Image::load_from_svg_data(svg.as_bytes()).unwrap());
        }
        let street = self.camera.street(&self.motion);
        ui.set_turn(street.unwrap_or_default().into());
        ui.set_demo(self.map.demo(fix, z));
        // Slint's software renderer ignores item rotation transforms. Rotate
        // the unchanged SVG in its own coordinate system before rasterization.
        // The supplied artwork points 41.55 degrees west of north.
        let arrow = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="31" viewBox="0 0 32 31"><g transform="rotate({} 16 15.5)">{}</g></svg>"#,
            view.heading + 41.55,
            include_str!("../ui/NavArrow.svg")
        );
        ui.set_nav_arrow(
            slint::Image::load_from_svg_data(arrow.as_bytes()).expect("valid NavArrow"),
        );
        let (width, label) = fix.scale(z);
        ui.set_scale_width(width);
        ui.set_scale_label(label.into());

        let positions = viewport(self.map.project(fix, z), z, &view);
        let expected = positions.len();
        // FileTileSource decodes on every read. Retain only images still on screen.
        self.visible_tiles
            .retain(|(key, _)| positions.iter().any(|p| p.key == *key));
        ui.set_tiles(Default::default());
        let mut tiles = Vec::with_capacity(expected);
        if !self.zoom.levels.is_empty() {
            for pos in &positions {
                if !self.visible_tiles.iter().any(|(k, _)| *k == pos.key)
                    && let Some(tile) = self.map.tile_layer(pos.key, rotated)
                {
                    self.visible_tiles.push((pos.key, tile));
                }
                if let Some((_, tile)) = self.visible_tiles.iter().find(|(k, _)| *k == pos.key) {
                    tiles.push(MapTile {
                        bitmap: tile.bitmap.clone(),
                        left: pos.left,
                        top: pos.top,
                    });
                }
            }
        }
        #[cfg(target_os = "linux")]
        if !tiles
            .iter()
            .any(|t| t.left <= 160 && t.left > -96 && t.top <= 240 && t.top > -16)
        {
            bluetooth::missing(fix);
        }
        let warning = if self.zoom.levels.is_empty() {
            "No offline map found"
        } else if tiles.is_empty() {
            "No map coverage here"
        } else if tiles.len() < expected {
            "Partial map coverage"
        } else {
            ""
        };
        ui.set_map_labels(movendo_firmware::labels::render_view(
            &positions,
            &self.visible_tiles,
            width,
            &view,
            street,
        ));
        ui.set_warning(warning.into());
        if view.bearing != 0. || view.rider != [160., 240.] {
            ui.set_frame(frame(&tiles, &view));
        } else {
            ui.set_frame(Default::default());
            ui.set_tiles(tiles.as_slice().into());
        }
    }
}

// Inverse sample pixel centres. A common origin for every tile prevents
// hairline gaps at seams, including when heading crosses north.
fn frame(tiles: &[MapTile], view: &View) -> slint::Image {
    let mut buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(320, 480);
    let left = tiles.iter().map(|t| t.left).min().unwrap_or(0);
    let top = tiles.iter().map(|t| t.top).min().unwrap_or(0);
    // The viewport diagonal is < 3 tiles, plus a partial tile at the origin.
    let mut grid = std::array::from_fn::<_, 4, _>(|_| std::array::from_fn::<_, 4, _>(|_| None));
    for tile in tiles {
        grid[((tile.top - top) / 256) as usize][((tile.left - left) / 256) as usize] =
            tile.bitmap.to_rgba8();
    }
    let sample = |x: i32, y: i32| {
        let (x, y) = (x as usize, y as usize);
        let image = grid.get(y / 256)?.get(x / 256)?.as_ref()?;
        Some(image.as_slice()[(y % 256) * 256 + x % 256])
    };
    for (i, pixel) in buffer.make_mut_slice().iter_mut().enumerate() {
        let [x, y] = view.world([(i % 320) as f32 + 0.5, (i / 320) as f32 + 0.5]);
        let (x, y) = (x - left as f32, y - top as f32);
        let Some(center) = sample(x.floor() as i32, y.floor() as i32) else {
            continue;
        };
        if view.bearing % 90. == 0. {
            *pixel = center;
            continue;
        }
        // Bilinear sampling across tile boundaries keeps thin roads continuous.
        let (u, v) = ((x - 0.5).floor() as i32, (y - 0.5).floor() as i32);
        let (dx, dy) = (x - 0.5 - u as f32, y - 0.5 - v as f32);
        let a = sample(u, v).unwrap_or(center);
        let b = sample(u + 1, v).unwrap_or(center);
        let c = sample(u, v + 1).unwrap_or(center);
        let d = sample(u + 1, v + 1).unwrap_or(center);
        let mix = |a: u8, b: u8, c: u8, d: u8| {
            let upper = a as f32 + (b as f32 - a as f32) * dx;
            let lower = c as f32 + (d as f32 - c as f32) * dx;
            (upper + (lower - upper) * dy).round() as u8
        };
        *pixel = slint::Rgba8Pixel {
            r: mix(a.r, b.r, c.r, d.r),
            g: mix(a.g, b.g, c.g, d.g),
            b: mix(a.b, b.b, c.b, d.b),
            a: mix(a.a, b.a, c.a, d.a),
        };
    }
    slint::Image::from_rgba8(buffer)
}

fn connect(
    ui: &AppWindow,
    map: impl MapBackend + 'static,
    zoom: Zoom,
    gps: impl Gps + 'static,
) -> slint::Timer {
    let ride = Rc::new(RefCell::new(Ride {
        map,
        zoom,
        fix: gps.fix(),
        camera: Default::default(),
        motion: Default::default(),
        visible_tiles: Vec::new(),
    }));
    ride.borrow_mut().motion = Motion::read();
    ride.borrow_mut().refresh(ui);
    let modes = ride.clone();
    let weak = ui.as_weak();
    ui.on_camera(move |key| {
        if let Some(ui) = weak.upgrade() {
            let mut ride = modes.borrow_mut();
            ride.camera.toggle(key.as_str());
            ride.refresh(&ui);
        }
    });
    let button = |delta| {
        let ride = ride.clone();
        let weak = ui.as_weak();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let mut state = ride.borrow_mut();
            state.camera.manual = true;
            if state.zoom.step(delta) {
                state.refresh(&ui);
            }
        }
    };
    ui.on_zoom_in(button(1));
    ui.on_zoom_out(button(-1));
    let timer = slint::Timer::default();
    let weak = ui.as_weak();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_secs(1),
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let fix = gps.fix();
            let mut state = ride.borrow_mut();
            let changed = if let Some(levels) = state.map.reload() {
                let current = state.zoom.current();
                state.zoom = Zoom::new(levels);
                if state.zoom.levels.contains(&current) {
                    while state.zoom.current() != current {
                        let delta = if state.zoom.current() < current {
                            1
                        } else {
                            -1
                        };
                        state.zoom.step(delta);
                    }
                }
                state.visible_tiles.clear();
                true
            } else {
                false
            };
            let motion = Motion::read();
            let fix = state.camera.stabilize(state.fix, fix, &motion);
            if state.fix != fix || changed || motion != state.motion {
                state.motion = motion;
                state.fix = fix;
                state.refresh(&ui);
            }
        },
    );
    timer
}

fn start(
    ui: &AppWindow,
    source: impl MapImport,
    gps: impl Gps + 'static,
    store: PathBuf,
) -> slint::Timer {
    let root = source.prepare().unwrap_or_else(|err| {
        eprintln!("Cannot open map directory: {err}");
        PathBuf::new()
    });
    ui.set_demo(!root.as_os_str().is_empty() && root.join("DEMO.txt").is_file());
    let map = OfflineMap::with_store(root, store);
    let levels = map.levels();
    connect(ui, map, Zoom::new(levels), gps)
}

fn storage_dir() -> PathBuf {
    env::var_os("MOVENDO_STORAGE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| "maps/device".into())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let ui = AppWindow::new()?;
    let root = env::var_os("MOVENDO_MAP_DIR").map(PathBuf::from);
    let source = LocalDirectory(root.unwrap_or_else(|| PathBuf::from("maps/demo")));
    let gps = MockGps(env::var_os("MOVENDO_GPS_FILE").map(PathBuf::from));
    let _timer = start(&ui, source, gps, storage_dir());
    #[cfg(target_os = "linux")]
    bluetooth::start(ui.as_weak(), storage_dir());
    ui.run()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::{
        Model,
        platform::{Platform, WindowAdapter, software_renderer::MinimalSoftwareWindow},
    };

    struct Headless(Rc<MinimalSoftwareWindow>);
    impl Platform for Headless {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(self.0.clone())
        }
    }

    fn capture(window: &MinimalSoftwareWindow, path: impl AsRef<std::path::Path>) {
        window.request_redraw();
        let mut pixels = vec![slint::Rgb8Pixel::default(); 320 * 480];
        assert!(window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, 320);
        }));
        let bytes: Vec<u8> = pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
        std::fs::write(path, bytes).unwrap();
    }
    #[test]
    fn utrecht_zoom_levels() {
        let window = MinimalSoftwareWindow::new(Default::default());
        slint::platform::set_platform(Box::new(Headless(window.clone()))).unwrap();
        let ui = AppWindow::new().unwrap();
        ui.show().unwrap();
        window.set_size(slint::PhysicalSize::new(320, 480));
        let sd = tempfile::tempdir().unwrap();
        let installed = sd.path().join("installed");
        std::fs::create_dir(&installed).unwrap();
        std::fs::copy(
            "maps/utrecht-osm/nl-utrecht-centre-2027-01-01.mvmap",
            installed.join("utrecht.mvmap"),
        )
        .unwrap();
        let map = OfflineMap::with_store(sd.path().into(), sd.path().into());
        assert_eq!(map.levels(), vec![12, 13, 14, 15, 16, 17]);
        let mut ride = Ride {
            map,
            zoom: Zoom::new(vec![12]),
            fix: Fix::parse("52.09 5.12 90"),
            camera: Default::default(),
            motion: Default::default(),
            visible_tiles: Vec::new(),
        };
        for z in 12..=17 {
            ride.zoom = Zoom::new(vec![z]);
            ride.refresh(&ui);
            assert!(
                ui.get_warning().is_empty(),
                "zoom {z}: {}",
                ui.get_warning()
            );
            if let Some(dir) = env::var_os("MOVENDO_VECTOR_PREVIEW") {
                capture(&window, PathBuf::from(dir).join(format!("{z}.rgb")));
            }
            let overlay = ui.get_map_labels().to_rgba8().unwrap();
            assert!(
                overlay.as_slice().iter().any(|p| p.a > 200),
                "no labels at zoom {z}"
            );
        }

        ride.zoom = Zoom::new(ride.map.levels());
        for key in ["h", "l", "a", "i"] {
            ride.camera.toggle(key);
        }
        for (name, heading, speed, level) in [
            ("heading", 90., 20., 16),
            ("fast", 47., 35., 15),
            ("turn", 90., 21., 17),
        ] {
            ride.motion = if name == "turn" {
                serde_json::from_str(include_str!("../maps/utrecht-osm/approach.json")).unwrap()
            } else {
                Motion {
                    speed_kmh: Some(speed),
                    ..Default::default()
                }
            };
            ride.fix.as_mut().unwrap().heading = heading;
            ride.refresh(&ui);
            assert_eq!(ui.get_zoom(), level);
            assert_eq!(ui.get_rider_y(), 328.);
            assert_eq!(ui.get_turn().is_empty(), name != "turn");
            let pixels = ui.get_frame().to_rgba8().unwrap();
            assert!(
                pixels.as_slice().iter().all(|p| p.a == 255),
                "unfilled pixels at {heading}"
            );
            assert!(
                pixels
                    .as_slice()
                    .iter()
                    .any(|p| (p.r, p.g, p.b, p.a) == (255, 235, 215, 255))
            );
            if let Some(dir) = env::var_os("MOVENDO_VECTOR_PREVIEW") {
                capture(&window, PathBuf::from(dir).join(format!("{name}.rgb")));
            }
        }
        ride.fix = None;
        ride.refresh(&ui);
        assert!(ui.get_turn().is_empty() && !ui.get_has_fix());
    }

    #[test]
    fn offline_ride() {
        let window = MinimalSoftwareWindow::new(Default::default());
        slint::platform::set_platform(Box::new(Headless(window.clone()))).unwrap();
        let ui = AppWindow::new().unwrap();
        let sd = tempfile::tempdir().unwrap();
        let _poll = start(
            &ui,
            LocalDirectory("maps/demo".into()),
            MockGps(None),
            sd.path().into(),
        );
        assert!(ui.get_demo());
        ui.show().unwrap();
        window.set_size(slint::PhysicalSize::new(320, 480));
        assert_eq!(ui.get_zoom(), 16);
        assert_eq!(ui.get_tiles().row_count(), 4);
        assert!(ui.get_warning().is_empty());

        assert!(!ui.get_companion_connected());
        ui.set_companion_connected(true);
        if let Some(path) = env::var_os("MOVENDO_PREVIEW") {
            capture(&window, path);
        }

        let press = |key: &str| {
            use slint::platform::WindowEvent;
            window.dispatch_event(WindowEvent::KeyPressed { text: key.into() });
            window.dispatch_event(WindowEvent::KeyReleased { text: key.into() });
        };
        press("+");
        assert_eq!(ui.get_zoom(), 16);
        press("-");
        assert_eq!(ui.get_zoom(), 15);
        for _ in 0..3 {
            ui.invoke_zoom_in();
        }
        assert_eq!(ui.get_zoom(), 16);
        assert_eq!(ui.get_tiles().row_count(), 4);
        for _ in 0..3 {
            ui.invoke_zoom_out();
        }
        assert_eq!(ui.get_zoom(), 14);
        assert_eq!(ui.get_tiles().row_count(), 4);

        let mut ride = Ride {
            map: OfflineMap::with_store("maps/demo".into(), "maps/demo".into()),
            zoom: Zoom::new(vec![15]),
            fix: None,
            camera: Default::default(),
            motion: Default::default(),
            visible_tiles: Vec::new(),
        };
        ride.refresh(&ui);
        assert!(!ui.get_has_fix());
        ride.fix = Fix::parse("0 0 0");
        ride.refresh(&ui);
        assert_eq!(ride.visible_tiles.len(), 4);
        // Check the rendered arrow tip, not just a heading property: software
        // rendering previously accepted rotation bindings without rotating.
        for (heading, dx, dy) in [(0, 0., -1.), (90, 1., 0.), (180, 0., 1.), (270, -1., 0.)] {
            ride.fix = Fix::parse(&format!("0 0 {heading}"));
            ride.refresh(&ui);
            let image = ui.get_nav_arrow().to_rgba8().unwrap();
            assert_eq!((image.width(), image.height()), (32, 31));
            let (mut front, mut back) = (0_f32, 0_f32);
            for (i, pixel) in image.as_slice().iter().enumerate() {
                let (x, y) = ((i % 32) as f32 + 0.5 - 16., (i / 32) as f32 + 0.5 - 15.5);
                if [pixel.r, pixel.g, pixel.b, pixel.a] == [31, 46, 68, 255]
                    && (x * dy - y * dx).abs() <= 1.5
                {
                    front = front.max(x * dx + y * dy);
                    back = back.max(-x * dx - y * dy);
                }
            }
            assert!(
                front > back,
                "tip must point along heading {heading}: {front} vs {back}"
            );
        }
        ride.fix = Fix::parse("0 0.005 90");
        ride.refresh(&ui);
        assert_eq!(ui.get_warning(), "Partial map coverage");
        assert_eq!(ride.visible_tiles.len(), 4);
        ride.fix = Fix::parse("52 5 90");
        ride.refresh(&ui);
        assert!(ride.visible_tiles.is_empty());
        assert_eq!(ui.get_warning(), "No map coverage here");
        ride.zoom = Zoom::new(vec![]);
        ride.refresh(&ui);
        assert_eq!(ui.get_warning(), "No offline map found");
        assert!(ui.get_companion_connected());
    }

    #[test]
    fn external_map_skips_empty_levels_and_preserves_demo_marker() {
        let window = MinimalSoftwareWindow::new(Default::default());
        slint::platform::set_platform(Box::new(Headless(window))).unwrap();
        let ui = AppWindow::new().unwrap();
        let card = tempfile::tempdir().unwrap();
        let root = card.path();
        for tile in ["14/8192/8192.png", "16/32768/32768.png"] {
            let dest = root.join(tile);
            std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
            std::fs::copy(PathBuf::from("maps/demo").join(tile), dest).unwrap();
        }
        std::fs::create_dir(root.join("15")).unwrap();
        let source = || LocalDirectory(root.to_owned());
        let poll = start(&ui, source(), MockGps(None), root.into());
        assert!(!ui.get_demo());
        assert_eq!(ui.get_zoom(), 16);
        ui.invoke_zoom_out();
        assert_eq!(ui.get_zoom(), 14);
        ui.invoke_zoom_in();
        assert_eq!(ui.get_zoom(), 16);
        drop(poll);

        std::fs::copy("maps/demo/DEMO.txt", root.join("DEMO.txt")).unwrap();
        let _poll = start(&ui, source(), MockGps(None), root.into());
        assert!(ui.get_demo());
    }

    #[test]
    fn vector_maps_activate_live_and_render_both_regions_after_restart() {
        use movendo_firmware::{package, receiver::Receiver};
        use serde_json::json;
        let window = MinimalSoftwareWindow::new(Default::default());
        slint::platform::set_platform(Box::new(Headless(window.clone()))).unwrap();
        let ui = AppWindow::new().unwrap();
        ui.show().unwrap();
        window.set_size(slint::PhysicalSize::new(320, 480));
        let sd = tempfile::tempdir().unwrap();
        let mut map = OfflineMap::with_store(sd.path().into(), sd.path().into());
        assert!(map.levels().is_empty());
        let mut receiver = Receiver::open(sd.path()).unwrap();
        for region in ["west", "east"] {
            let path = PathBuf::from(format!(
                "maps/utrecht-test/nl-utrecht-{region}-fixture-1.mvmap"
            ));
            let bytes = std::fs::read(&path).unwrap();
            let command = json!({"op":"begin","region_id":format!("nl-utrecht-{region}"),"version":"fixture-1","size":bytes.len(),"sha256":package::hash(&bytes)});
            receiver.control("phone", true, format!("{command}\n").as_bytes());
            for (i, part) in bytes.chunks(128).enumerate() {
                let mut frame = ((i * 128) as u32).to_le_bytes().to_vec();
                frame.extend(part);
                receiver.data("phone", true, &frame);
            }
            receiver.control("phone", true, b"{\"op\":\"commit\"}\n");
            assert_eq!(receiver.status()["state"], "installed");
            assert_eq!(map.reload(), Some(vec![14, 15, 16]));
        }
        drop(receiver);
        drop(map);
        let map = OfflineMap::with_store(sd.path().into(), sd.path().into());
        let mut ride = Ride {
            zoom: Zoom::new(map.levels()),
            map,
            fix: None,
            camera: Default::default(),
            motion: Default::default(),
            visible_tiles: Vec::new(),
        };
        for (region, lon) in [("west", 5.120), ("boundary", 5.125), ("east", 5.135)] {
            ride.fix = Some(Fix {
                lat: 52.090,
                lon,
                heading: 90.,
            });
            ride.refresh(&ui);
            assert!(
                ui.get_warning().is_empty(),
                "{region}: {}",
                ui.get_warning()
            );
            assert!(!ui.get_companion_connected());
            assert!(ride.visible_tiles.len() <= 9);
            let colored = ride.visible_tiles.iter().any(|(_, image)| {
                image
                    .bitmap
                    .to_rgba8()
                    .unwrap()
                    .as_bytes()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[..3] == [33, 137, 91])
            });
            assert!(colored, "signed cycling route must render in {region}");
            if let Some(dir) = env::var_os("MOVENDO_VECTOR_PREVIEW") {
                capture(&window, PathBuf::from(dir).join(format!("{region}.rgb")));
            }
        }
        ui.set_pairing_code("042731".into());
        ui.set_pairing_peer("12:34:56:78:9A:BC".into());
        if let Some(dir) = env::var_os("MOVENDO_VECTOR_PREVIEW") {
            capture(&window, PathBuf::from(dir).join("pairing.rgb"));
        }
        let answer = Rc::new(RefCell::new(None));
        let received = answer.clone();
        ui.on_confirm_pairing(move |yes| {
            *received.borrow_mut() = Some(yes);
        });
        for (key, expected) in [("n", false), ("y", true)] {
            use slint::platform::WindowEvent;
            window.dispatch_event(WindowEvent::KeyPressed { text: key.into() });
            window.dispatch_event(WindowEvent::KeyReleased { text: key.into() });
            assert_eq!(*answer.borrow(), Some(expected));
        }
        for (x, expected) in [(90., false), (225., true)] {
            use slint::platform::{PointerEventButton, WindowEvent};
            answer.borrow_mut().take();
            let position = slint::LogicalPosition::new(x, 323.);
            let button = PointerEventButton::Left;
            window.dispatch_event(WindowEvent::PointerPressed { position, button });
            window.dispatch_event(WindowEvent::PointerReleased { position, button });
            assert_eq!(*answer.borrow(), Some(expected));
        }
    }
}
