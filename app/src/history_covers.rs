//! History entries use embedded cover art and queued tracks use JPEG files. A worker loads
//! each image when its entry first becomes visible to keep scrolling responsive.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

use eframe::egui;

use crate::{app_log, audio_tags};

/// Edge length of textures in pixels; more is not visible in the history.
const SIDE: u32 = 128;

type Loaded = (PathBuf, Option<egui::ColorImage>);

/// Cover of the history entries as textures; is read in its own thread.
#[derive(Default)]
pub struct HistoryCovers {
    worker: Option<(Sender<PathBuf>, Receiver<Loaded>)>,
    /// `None` for requested files and those without a cover.
    covers: HashMap<PathBuf, Option<egui::TextureHandle>>,
}

impl HistoryCovers {
    /// Cover of the file, if already read; otherwise it will be requested.
    pub fn get(&mut self, ctx: &egui::Context, path: &Path) -> Option<&egui::TextureHandle> {
        if !self.covers.contains_key(path) {
            self.covers.insert(path.to_owned(), None);
            if self.worker.is_none() {
                self.worker = start_worker(ctx);
            }
            if let Some((requests, _)) = &self.worker {
                if requests.send(path.to_owned()).is_err() {
                    app_log::info(
                        app_log::Area::History,
                        "Cover im Verlauf: Lesethread unerwartet beendet",
                    );
                    self.worker = None;
                }
            }
        }
        self.covers.get(path)?.as_ref()
    }

    /// The file has changed; the next time it is displayed, it is read again.
    pub fn refresh(&mut self, path: &Path) {
        self.covers.remove(path);
    }

    /// Take ready-to-read pictures.
    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some((_, results)) = &self.worker else {
            return;
        };
        for (path, image) in results.try_iter() {
            let texture = image.map(|image| {
                ctx.load_texture("history-cover", image, egui::TextureOptions::LINEAR)
            });
            self.covers.insert(path, texture);
        }
    }
}

fn start_worker(ctx: &egui::Context) -> Option<(Sender<PathBuf>, Receiver<Loaded>)> {
    let (requests, paths) = channel::<PathBuf>();
    let (sender, results) = channel();
    let repaint = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("history-covers".into())
        .spawn(move || {
            for path in paths {
                let image = read(&path);
                if sender.send((path, image)).is_err() {
                    return;
                }
                repaint.request_repaint();
            }
        });
    match spawned {
        Ok(_) => Some((requests, results)),
        Err(error) => {
            app_log::info(
                app_log::Area::History,
                format!("Cover im Verlauf nicht gelesen: {error}"),
            );
            None
        }
    }
}

/// Reduced cover from a JPEG or tags (JPEG or PNG); `None` without file, without image or
/// for an unreadable image.
fn read(path: &Path) -> Option<egui::ColorImage> {
    let image = if path.extension().is_some_and(|extension| extension == "jpg") {
        crate::decode_cover(&std::fs::read(path).ok()?).ok()?
    } else {
        crate::decode_tag_cover(&audio_tags::read(path).ok()?.cover?).ok()?
    };
    shrink(image, SIDE)
}

/// Reduces an image to a maximum of `side` pixels per side. When drawing strongly reduced
/// textures flicker otherwise.
pub fn shrink(image: egui::ColorImage, side: u32) -> Option<egui::ColorImage> {
    let [width, height] = image.resolution();
    let (wide, high) = (u32::try_from(width).ok()?, u32::try_from(height).ok()?);
    if wide <= side && high <= side {
        return Some(image);
    }
    let full = image::RgbaImage::from_raw(wide, high, image.as_raw().to_vec())?;
    let scale = f64::from(side) / f64::from(wide.max(high));
    let scaled =
        |length: u32| crate::numeric::saturating_u32((f64::from(length) * scale).round()).max(1);
    let small = image::imageops::thumbnail(&full, scaled(wide), scaled(high));
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [small.width() as usize, small.height() as usize],
        small.as_raw(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav_with_cover(path: &Path, cover: Option<Vec<u8>>) {
        let data = [0u8; 400];
        let mut bytes = crate::process_capture::wav::header(400).to_vec();
        bytes.extend(data);
        std::fs::write(path, bytes).unwrap();
        audio_tags::append_to_wav(
            path,
            &audio_tags::Tags {
                title: Some("Titel".into()),
                cover,
                ..Default::default()
            },
        )
        .unwrap();
    }

    #[test]
    fn covers_come_from_the_files_and_missing_ones_stay_empty() {
        let dir = tempfile::tempdir().unwrap();
        let mut jpeg = Vec::new();
        image::RgbImage::from_pixel(256, 192, image::Rgb([10, 200, 30]))
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        let with = dir.path().join("mit.wav");
        let without = dir.path().join("ohne.wav");
        let broken = dir.path().join("defekt.wav");
        let image = dir.path().join("B0A.jpg");
        assert!(read(&image).is_none());
        std::fs::write(&image, &jpeg).unwrap();
        assert_eq!(read(&image).unwrap().resolution(), [128, 96]);
        wav_with_cover(&with, Some(jpeg));
        wav_with_cover(&without, None);
        std::fs::write(&broken, b"keine WAV").unwrap();
        let gone = dir.path().join("fehlt.flac");

        // Reduced, with obtained aspect ratio.
        assert_eq!(read(&with).unwrap().resolution(), [128, 96]);
        for path in [&without, &broken, &gone] {
            assert!(read(path).is_none(), "{}", path.display());
        }

        let ctx = egui::Context::default();
        let mut covers = HistoryCovers::default();
        for path in [&gone, &broken, &without, &with] {
            assert!(covers.get(&ctx, path).is_none(), "erst angefordert");
        }
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while covers.get(&ctx, &with).is_none() && std::time::Instant::now() < until {
            covers.poll(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(covers.get(&ctx, &with).is_some());
        // The thread works in turn, so the others are ready.
        for path in [&gone, &broken, &without] {
            assert!(covers.get(&ctx, path).is_none());
        }
        covers.refresh(&with);
        assert!(covers.get(&ctx, &with).is_none(), "neu angefordert");
    }
}
