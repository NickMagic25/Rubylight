//! Only opted-in, locally cached favourite covers cross into the Top Shelf App Group.
//! The app keeps all host names, paths, titles and pairing credentials private.

use std::path::{Path, PathBuf};
use std::time::SystemTime;
use std::{fs, io};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Cover {
    token: u64,
    path: PathBuf,
    modified: SystemTime,
}

fn thumbnail(path: &Path) -> Option<Vec<u8>> {
    if fs::metadata(path).ok()?.len() > 32 << 20 {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    if nightjar_core::http::is_placeholder_box_art(&bytes) {
        return None;
    }
    let image = crate::hosts::small_cover(&bytes, 480)?;
    let [w, h] = image.size;
    let rgb: Vec<u8> = image
        .pixels
        .iter()
        .flat_map(|p| [p.r(), p.g(), p.b()])
        .collect();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode(&rgb, w as u32, h as u32, image::ExtendedColorType::Rgb8)
        .ok()?;
    Some(jpeg)
}

// Revoke the old snapshot before preparing replacements. A worker that lost its
// generation (unstar, hide, lock or opt-out) cannot put an old image back.
#[derive(Default)]
struct Snapshot {
    generation: u64,
    wanted: Option<Vec<Cover>>,
}

impl Snapshot {
    fn replace(&mut self, dir: &Path, covers: &[Cover]) -> io::Result<bool> {
        if self.wanted.as_deref() == Some(covers) {
            return Ok(false);
        }
        self.generation += 1;
        self.wanted = None;
        match fs::remove_dir_all(dir) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        self.wanted = Some(covers.to_vec());
        Ok(true)
    }

    fn publish(
        &mut self,
        dir: &Path,
        generation: u64,
        images: &[(String, Vec<u8>)],
    ) -> io::Result<bool> {
        if self.generation != generation || images.is_empty() {
            return Ok(false);
        }
        fs::create_dir_all(dir)?;
        for (name, bytes) in images {
            let temp = dir.join("pending");
            fs::write(&temp, bytes)?;
            fs::rename(temp, dir.join(name))?;
        }
        Ok(true)
    }
}

#[cfg(target_os = "tvos")]
mod tv {
    use super::*;
    use crate::{apple_page_link, console, ios_bridge};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    pub(crate) struct Shelf {
        dir: Option<PathBuf>,
        last: Option<Instant>,
        enabled: bool,
        snapshot: Arc<Mutex<Snapshot>>,
    }

    impl Shelf {
        pub(crate) fn new() -> Self {
            let dir = ios_bridge::shelf_directory();
            let _ = nightjar_desktop_ui::device::SHELF_AVAILABLE.set(dir.is_some());
            Self {
                dir,
                last: None,
                enabled: false,
                snapshot: Default::default(),
            }
        }
    }

    impl crate::App {
        pub(crate) fn shelf_allowed(&self) -> bool {
            self.shelf.dir.is_some()
                && nightjar_policy::games_outside::allowed(
                    self.launcher.settings.games_outside,
                    self.launcher.pin.as_ref().is_some_and(|pin| pin.lock_on()),
                )
        }

        pub(crate) fn shelf_step(&mut self) {
            if self.shelf.dir.is_none() {
                return;
            }
            let enabled = self.shelf_allowed();
            if self.shelf.last.is_none()
                || enabled != self.shelf.enabled
                || (enabled
                    && self.streaming.is_none()
                    && self
                        .shelf
                        .last
                        .is_some_and(|t| t.elapsed() >= Duration::from_secs(2)))
            {
                self.refresh_shelf();
            }
        }

        pub(crate) fn refresh_shelf(&mut self) {
            let Some(dir) = self.shelf.dir.clone() else {
                return;
            };
            self.shelf.last = Some(Instant::now());
            self.shelf.enabled = self.shelf_allowed();
            let mut covers = Vec::new();
            if self.shelf.enabled {
                let hosts = self.hosts.ui_view();
                let sources: Vec<_> = hosts.list.iter().map(console::Source::of).collect();
                for star in apple_page_link::pinned(
                    &sources,
                    &self.launcher.favourites,
                    &self.launcher.hidden_games,
                ) {
                    let Some(host) = hosts.list.iter().find(|h| h.id == star.host) else {
                        continue;
                    };
                    let app = star.app_id as i32;
                    let path = if let Some(name) = host.chosen_art(app) {
                        nightjar_core::console::pictures::ChosenPictures::open(self.store.dir())
                            .path(name)
                    } else {
                        self.store
                            .art_path(&star.favourite.host, app, host.cover_version(app))
                    };
                    if let Ok(modified) = fs::metadata(&path).and_then(|m| m.modified()) {
                        covers.push(Cover {
                            token: apple_page_link::pin_token(&star.favourite),
                            path,
                            modified,
                        });
                    }
                }
            }
            let snapshot = self.shelf.snapshot.clone();
            let generation = {
                let mut state = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                if !matches!(state.replace(&dir, &covers), Ok(true)) {
                    return;
                }
                state.generation
            };
            ios_bridge::shelf_changed();
            if covers.is_empty() {
                return;
            }
            std::thread::spawn(move || {
                let images: Vec<_> = covers
                    .iter()
                    .enumerate()
                    .filter_map(|(i, cover)| {
                        let bytes = thumbnail(&cover.path)?;
                        let revision = cover
                            .modified
                            .duration_since(SystemTime::UNIX_EPOCH)
                            .ok()?
                            .as_nanos();
                        Some((format!("{i}-{:016x}-{revision}.jpg", cover.token), bytes))
                    })
                    .collect();
                let mut state = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                match state.publish(&dir, generation, &images) {
                    Ok(true) => ios_bridge::shelf_changed(),
                    Err(_) => state.wanted = None,
                    Ok(false) => (),
                }
            });
        }
    }
}

#[cfg(target_os = "tvos")]
pub(crate) use tv::Shelf;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revocation_deletes_covers_and_rejects_a_late_worker() {
        let dir = std::env::temp_dir().join(format!("nightjar-shelf-test-{}", std::process::id()));
        let path = dir.with_extension("png");
        image::RgbImage::new(20, 30).save(&path).unwrap();
        let jpeg = thumbnail(&path).unwrap();
        assert_eq!(
            image::guess_format(&jpeg).unwrap(),
            image::ImageFormat::Jpeg
        );
        fs::write(&path, b"broken").unwrap();
        assert!(thumbnail(&path).is_none());
        fs::remove_file(&path).unwrap();
        let mut state = Snapshot::default();
        let covers = [Cover {
            token: 1,
            path,
            modified: SystemTime::now(),
        }];
        assert!(state.replace(&dir, &covers).unwrap());
        let generation = state.generation;
        let images = [("0-0000000000000001-1.jpg".into(), jpeg)];
        assert!(state.publish(&dir, generation, &images).unwrap());
        assert!(dir.join(&images[0].0).exists());
        assert!(!state.replace(&dir, &covers).unwrap());
        assert!(state.replace(&dir, &[]).unwrap());
        assert!(!state.publish(&dir, generation, &images).unwrap());
        assert!(!dir.exists());
    }
}
