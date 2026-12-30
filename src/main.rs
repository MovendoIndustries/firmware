#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
mod bluetooth;
mod maps;
mod navigation;

use maps::{LocalDirectory, MapBackend, MapImport, OfflineMap};
use navigation::{Fix, Gps, Key, MockGps, Zoom, visible};
use std::{cell::RefCell, env, path::PathBuf, rc::Rc, time::Duration};

slint::include_modules!();

struct Ride<M> {
    map: M,
    zoom: Zoom,
    fix: Option<Fix>,
    visible_tiles: Vec<(Key, slint::Image)>,
}

impl<M: MapBackend> Ride<M> {
    fn refresh(&mut self, ui: &AppWindow) {
        let z = self.zoom.current();
        ui.set_zoom(z.into());
        let Some(fix) = self.fix else {
            self.visible_tiles.clear();
            ui.set_warning("Waiting for GPS".into());
            ui.set_has_fix(false);
            ui.set_tiles(Default::default());
            return;
        };
        ui.set_has_fix(true);
        ui.set_heading(fix.heading);
        let (width, label) = fix.scale(z);
        ui.set_scale_width(width);
        ui.set_scale_label(label.into());

        let positions = visible(self.map.project(fix, z), z);
        let expected = positions.len();
        // FileTileSource decodes on every read. Retain only images still on screen.
        self.visible_tiles
            .retain(|(key, _)| positions.iter().any(|p| p.key == *key));
        ui.set_tiles(Default::default());
        let mut tiles = Vec::with_capacity(expected);
        if !self.zoom.levels.is_empty() {
            for pos in positions {
                let cached = self.visible_tiles.iter().find(|(k, _)| *k == pos.key);
                let bitmap = match cached {
                    Some((_, image)) => Some(image.clone()),
                    None => self.map.tile(pos.key).inspect(|image| {
                        self.visible_tiles.push((pos.key, image.clone()));
                    }),
                };
                if let Some(bitmap) = bitmap {
                    tiles.push(MapTile {
                        bitmap,
                        left: pos.left,
                        top: pos.top,
                    });
                }
            }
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
        ui.set_warning(warning.into());
        ui.set_tiles(tiles.as_slice().into());
    }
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
        visible_tiles: Vec::new(),
    }));
    ride.borrow_mut().refresh(ui);
    let button = |delta| {
        let ride = ride.clone();
        let weak = ui.as_weak();
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let mut state = ride.borrow_mut();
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
            if state.fix != fix {
                state.fix = fix;
                state.refresh(&ui);
            }
        },
    );
    timer
}

fn start(ui: &AppWindow, source: impl MapImport, gps: impl Gps + 'static) -> slint::Timer {
    let root = source.prepare().unwrap_or_else(|err| {
        eprintln!("Cannot open map directory: {err}");
        PathBuf::new()
    });
    ui.set_demo(!root.as_os_str().is_empty() && root.join("DEMO.txt").is_file());
    let levels = if root.as_os_str().is_empty() {
        vec![]
    } else {
        maps::levels(&root)
    };
    connect(ui, OfflineMap::new(root), Zoom::new(levels), gps)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let ui = AppWindow::new()?;
    let root = env::var_os("MOVENDO_MAP_DIR").map(PathBuf::from);
    let source = LocalDirectory(root.unwrap_or_else(|| PathBuf::from("maps/demo")));
    let gps = MockGps(env::var_os("MOVENDO_GPS_FILE").map(PathBuf::from));
    let _timer = start(&ui, source, gps);
    #[cfg(target_os = "linux")]
    bluetooth::start(ui.as_weak());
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

    #[test]
    fn offline_ride() {
        let window = MinimalSoftwareWindow::new(Default::default());
        slint::platform::set_platform(Box::new(Headless(window.clone()))).unwrap();
        let ui = AppWindow::new().unwrap();
        let _poll = start(&ui, LocalDirectory("maps/demo".into()), MockGps(None));
        assert!(ui.get_demo());
        ui.show().unwrap();
        window.set_size(slint::PhysicalSize::new(320, 480));
        assert_eq!(ui.get_zoom(), 15);
        assert_eq!(ui.get_tiles().row_count(), 4);
        assert!(ui.get_warning().is_empty());

        assert!(!ui.get_companion_connected());
        ui.set_companion_connected(true);
        if let Some(path) = env::var_os("MOVENDO_PREVIEW") {
            let mut pixels = vec![slint::Rgb8Pixel::default(); 320 * 480];
            assert!(window.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, 320);
            }));
            let bytes: Vec<u8> = pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
            std::fs::write(path, bytes).unwrap();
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
            map: OfflineMap::new("maps/demo".into()),
            zoom: Zoom::new(vec![15]),
            fix: None,
            visible_tiles: Vec::new(),
        };
        ride.refresh(&ui);
        assert!(!ui.get_has_fix());
        ride.fix = Fix::parse("0 0 0");
        ride.refresh(&ui);
        assert_eq!(ride.visible_tiles.len(), 4);
        ride.fix = Fix::parse("0 0.005 90");
        ride.refresh(&ui);
        assert_eq!(ui.get_warning(), "Partial map coverage");
        assert_eq!(ride.visible_tiles.len(), 4);
        ride.fix = Fix::parse("52 5 90");
        ride.refresh(&ui);
        assert_eq!(ui.get_heading(), 90.);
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
        let poll = start(&ui, source(), MockGps(None));
        assert!(!ui.get_demo());
        assert_eq!(ui.get_zoom(), 14);
        ui.invoke_zoom_in();
        assert_eq!(ui.get_zoom(), 16);
        drop(poll);

        std::fs::copy("maps/demo/DEMO.txt", root.join("DEMO.txt")).unwrap();
        let _poll = start(&ui, source(), MockGps(None));
        assert!(ui.get_demo());
    }
}
