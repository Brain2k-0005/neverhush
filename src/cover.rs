//! Load covers, crop them, round them and compute background and accent color from them.
//!
//! Everything happens once per image on the CPU. After that the UI only draws finished images, without blur or masks
//! per frame.

use image::imageops::FilterType;
use image::{RgbImage, imageops};
use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

/// What an image is needed for. Covers are computed at exactly their display size, because the software renderer only
/// downscales roughly and would otherwise draw them grainy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Edge length in logical pixels, matching the sizes in `ui/`.
    Cover(u16),
    /// Round image on profile pages
    Face(u16),
    /// Blurred window background
    Backdrop,
}

impl Kind {
    pub const ROW: Kind = Kind::Cover(44);
    pub const QUICK: Kind = Kind::Cover(52);
    pub const HEAD_SMALL: Kind = Kind::Cover(56);
    pub const BAR: Kind = Kind::Cover(66);
    pub const HEAD: Kind = Kind::Cover(168);
    pub const CARD: Kind = Kind::Cover(196);
    pub const FACE: Kind = Kind::Face(168);
    pub const FACE_SMALL: Kind = Kind::Face(56);

    /// Corner radius as a fraction of the edge, large images get finer corners.
    fn radius(self) -> f32 {
        match self {
            Kind::Face(_) => 0.5,
            Kind::Cover(..=80) => 0.28,
            Kind::Cover(..=250) => 0.15,
            _ => 0.07,
        }
    }
}

pub type Pixels = SharedPixelBuffer<Rgba8Pixel>;

pub struct Loaded {
    pub url: String,
    pub kind: Kind,
    pub pixels: Pixels,
    pub accent: Option<[u8; 3]>,
}

type Jobs = Arc<(Mutex<Vec<(String, Kind, f32)>>, Condvar)>;

/// Loads with few threads. The most recent request comes first, so that the visible rows win while scrolling.
#[derive(Clone)]
pub struct Loader(Jobs);

impl Loader {
    pub fn start(done: impl Fn(Result<Loaded, (String, Kind)>) + Send + Clone + 'static) -> Self {
        let jobs: Jobs = Arc::default();
        let agent: ureq::Agent =
            ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).build().into();
        for _ in 0..3 {
            let (jobs, done, agent) = (jobs.clone(), done.clone(), agent.clone());
            thread::Builder::new()
                .name("cover".into())
                .spawn(move || {
                    loop {
                        let (url, kind, scale) = {
                            let mut list = jobs.0.lock().unwrap();
                            loop {
                                match list.pop() {
                                    Some(job) => break job,
                                    None => list = jobs.1.wait(list).unwrap(),
                                }
                            }
                        };
                        done(match fetch(&agent, &url) {
                            Some(image) => {
                                let (pixels, accent) = render(&image, kind, scale);
                                Ok(Loaded { url, kind, pixels, accent })
                            }
                            None => Err((url, kind)),
                        });
                    }
                })
                .expect("start the cover thread");
        }
        Self(jobs)
    }

    pub fn request(&self, url: &str, kind: Kind, scale: f32) {
        self.0.0.lock().unwrap().push((url.to_string(), kind, scale));
        self.0.1.notify_one();
    }
}

fn fetch(agent: &ureq::Agent, url: &str) -> Option<RgbImage> {
    #[cfg(feature = "demo")]
    if let Some(path) = url.strip_prefix("file:") {
        return Some(square(image::open(path).ok()?.into_rgb8()));
    }
    // Covers only come over HTTPS, other addresses are not even requested.
    if !url.starts_with("https://") {
        return None;
    }
    for attempt in 0..3 {
        if let Ok(mut response) = agent.get(url).call()
            && let Ok(bytes) = response.body_mut().read_to_vec()
        {
            return Some(square(image::load_from_memory(&bytes).ok()?.into_rgb8()));
        }
        thread::sleep(Duration::from_millis(400 << attempt));
    }
    None
}

fn square(img: RgbImage) -> RgbImage {
    let (w, h) = img.dimensions();
    if w == h {
        return img;
    }
    let side = w.min(h);
    imageops::crop_imm(&img, (w - side) / 2, (h - side) / 2, side, side).to_image()
}

fn render(img: &RgbImage, kind: Kind, scale: f32) -> (Pixels, Option<[u8; 3]>) {
    let edge = match kind {
        Kind::Cover(edge) | Kind::Face(edge) => edge,
        Kind::Backdrop => return (backdrop(img), Some(accent(img))),
    };
    let size = (edge as f32 * scale).round().max(1.0) as u32;
    let scaled =
        if size == img.width() { img.clone() } else { imageops::resize(img, size, size, FilterType::Lanczos3) };
    (rounded(&scaled, kind.radius() * size as f32), None)
}

/// So large may a playlist's own picture be. Spotify allows 256 KB, Base64 makes four bytes out of three.
pub const UPLOAD: usize = 180_000;

/// Turns a picture file into a square JPEG for a playlist, plus a preview with this edge length in pixels.
pub fn picture(file: &std::path::Path, preview: u32) -> Option<(Vec<u8>, Pixels)> {
    use image::{DynamicImage, ImageDecoder, ImageReader};
    let mut decoder = ImageReader::open(file).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
    // Phones store photos lying on their side and only note how to turn them.
    let turn = decoder.orientation().ok()?;
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(turn);
    // Transparent parts would turn black otherwise.
    let mut flat = image::RgbaImage::from_pixel(image.width(), image.height(), image::Rgba([255; 4]));
    imageops::overlay(&mut flat, &image.into_rgba8(), 0, 0);
    let square = square(DynamicImage::ImageRgba8(flat).into_rgb8());
    // Very grainy pictures only fit when they are also smaller.
    let jpeg = [(640, 90), (640, 75), (640, 55), (400, 60), (300, 45)].into_iter().find_map(|(most, quality)| {
        let edge = square.width().min(most);
        let small = imageops::resize(&square, edge, edge, FilterType::Lanczos3);
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality).encode_image(&small).ok()?;
        (out.len() <= UPLOAD).then_some(out)
    })?;
    let shown = imageops::resize(&square, preview, preview, FilterType::Lanczos3);
    Some((jpeg, rounded(&shown, 0.15 * preview as f32)))
}

/// Burns round, anti-aliased corners straight into the alpha (premultiplying is not needed).
fn rounded(img: &RgbImage, radius: f32) -> Pixels {
    let (w, h) = img.dimensions();
    let mut out = Pixels::new(w, h);
    let corner = |v: u32, len: u32| {
        let v = v as f32 + 0.5;
        (radius - v).max(v - (len as f32 - radius)).max(0.0)
    };
    for (i, (px, src)) in out.make_mut_slice().iter_mut().zip(img.pixels()).enumerate() {
        let (dx, dy) = (corner(i as u32 % w, w), corner(i as u32 / w, h));
        let alpha = (radius - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
        *px = Rgba8Pixel::new(src[0], src[1], src[2], (alpha * 255.0) as u8);
    }
    out
}

const BACKDROP: (u32, u32) = (480, 300);

/// Dark gradient background in the cover's colors.
fn backdrop(img: &RgbImage) -> Pixels {
    let (w, h) = BACKDROP;
    let small = imageops::resize(img, 48, 48, FilterType::Triangle);
    // Slightly larger than the window, so the edges don't darken.
    let crop = imageops::crop_imm(&small, 3, 11, 42, 26).to_image();
    let big = imageops::blur(&imageops::resize(&crop, w, h, FilterType::CatmullRom), 34.0);
    let light = |c: &image::Rgb<u8>| 0.3 * c[0] as f32 + 0.59 * c[1] as f32 + 0.11 * c[2] as f32;
    let mean = big.pixels().map(light).sum::<f32>() / (w * h) as f32;
    // Brighten dark covers and dampen light ones, so some color always shines through the glass.
    let gain = (105.0 / mean.max(1.0)).clamp(0.6, 3.2);
    let mut out = Pixels::new(w, h);
    let mut noise = 0x9E37_79B9u32;
    for (i, (px, src)) in out.make_mut_slice().iter_mut().zip(big.pixels()).enumerate() {
        let y = (i as u32 / w) as f32 / h as f32;
        let shade = 0.32 + 0.22 * y;
        let c = [src[0], src[1], src[2]].map(|v| v as f32 * gain);
        let gray = 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
        // Fine noise prevents visible color banding in the gradient.
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        let dither = (noise & 0xff) as f32 / 255.0 - 0.5;
        let mix = |v: f32, dark: f32| {
            let vivid = (gray + (v - gray) * 1.35).clamp(0.0, 255.0) * 0.85 + 12.0 * 0.15;
            (vivid * (1.0 - shade) + dark * shade + dither).round().clamp(0.0, 255.0) as u8
        };
        *px = Rgba8Pixel::new(mix(c[0], 9.0), mix(c[1], 8.0), mix(c[2], 14.0), 255);
    }
    out
}

/// Two dark shades of one color for the background.
pub fn shades([r, g, b]: [u8; 3]) -> ([u8; 3], [u8; 3]) {
    let (h, s, _) = hsv(r, g, b);
    // Pastel shades need more saturation in the dark, gray stays gray.
    let s = if s < 0.12 { s } else { (s * 1.7).clamp(0.45, 0.8) };
    (rgb(h, s, 0.50), rgb(h, s, 0.10))
}

/// Background from two custom colors, from top left to bottom right.
pub fn gradient(from: [u8; 3], to: [u8; 3]) -> Pixels {
    let (w, h) = BACKDROP;
    let mut out = Pixels::new(w, h);
    let mut noise = 0x9E37_79B9u32;
    for (i, px) in out.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i as u32 % w) as f32 / w as f32, (i as u32 / w) as f32 / h as f32);
        let t = (x * 0.62 + y * 0.38).clamp(0.0, 1.0);
        let t = t * t * (3.0 - 2.0 * t);
        let c = [0, 1, 2].map(|n| from[n] as f32 * (1.0 - t) + to[n] as f32 * t);
        // White text must stay readable even on very light colors.
        let light = 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
        let dim = (108.0 / light.max(1.0)).min(1.0) * (1.0 - 0.25 * y);
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        let dither = (noise & 0xff) as f32 / 255.0 - 0.5;
        let [r, g, b] = c.map(|v| (v * dim + dither).round().clamp(0.0, 255.0) as u8);
        *px = Rgba8Pixel::new(r, g, b, 255);
    }
    out
}

/// The cover's strongest hue, turned into a light, easily readable variant.
fn accent(img: &RgbImage) -> [u8; 3] {
    let small = imageops::resize(img, 40, 40, FilterType::Triangle);
    let mut buckets = [(0.0f32, 0.0f32, 0.0f32); 24];
    for p in small.pixels() {
        let (h, s, v) = hsv(p[0], p[1], p[2]);
        let weight = s * s * v;
        let b = &mut buckets[((h / 15.0) as usize).min(23)];
        *b = (b.0 + weight, b.1 + h * weight, b.2 + s * weight);
    }
    let best = buckets.iter().max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
    // Gray covers don't get a made-up hue.
    if best.0 < 8.0 {
        return [226, 224, 236];
    }
    let (hue, sat) = (best.1 / best.0, best.2 / best.0);
    rgb(hue, (0.25 + sat * 0.3).min(0.5), 1.0)
}

fn hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let [r, g, b] = [r, g, b].map(|c| c as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, if max == 0.0 { 0.0 } else { d / max }, max)
}

fn rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    [5.0, 3.0, 1.0].map(|n| {
        let k = (n + h / 60.0) % 6.0;
        ((v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)) * 255.0).round() as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    #[test]
    fn accent_keeps_the_hue_and_stays_bright() {
        let [r, g, b] = accent(&RgbImage::from_pixel(64, 64, Rgb([180, 40, 20])));
        assert_eq!(r, 255);
        assert!(g > 120 && b > 120 && g > b, "{r} {g} {b}");
    }

    #[test]
    fn gray_covers_get_a_neutral_accent() {
        assert_eq!(accent(&RgbImage::from_pixel(64, 64, Rgb([90, 90, 90]))), [226, 224, 236]);
    }

    #[test]
    fn corners_are_transparent_and_the_middle_is_not() {
        let (px, _) = render(&RgbImage::from_pixel(300, 300, Rgb([10, 20, 30])), Kind::ROW, 1.0);
        let s = px.as_slice();
        assert_eq!((px.width(), s[0].a, s[22 * 44 + 22].a), (44, 0, 255));
    }

    #[test]
    fn covers_match_the_display_scale() {
        let edge = |scale| render(&RgbImage::new(300, 300), Kind::ROW, scale).0.width();
        assert_eq!((edge(1.0), edge(1.25), edge(1.5)), (44, 55, 66));
    }

    #[test]
    fn shades_keep_the_colour_and_get_dark() {
        let (from, to) = shades([203, 178, 249]);
        assert!(from[2] > from[0] && from[0] > from[1], "{from:?}");
        assert!(to.iter().all(|c| *c < 40));
        let (grey, _) = shades([128, 128, 128]);
        assert!(grey[0] == grey[1] && grey[1] == grey[2]);
    }

    #[test]
    fn own_colours_stay_readable() {
        let px = gradient([255, 255, 255], [255, 240, 0]);
        assert!(px.as_slice().iter().all(|p| p.g < 130));
        let first = gradient([200, 30, 30], [20, 30, 200]).as_slice()[0];
        assert!(first.r > 150 && first.b < 60, "{first:?}");
    }

    #[test]
    fn backdrop_is_dark_enough_for_white_text() {
        let (px, accent) = render(&RgbImage::from_pixel(300, 300, Rgb([255, 255, 255])), Kind::Backdrop, 1.0);
        assert!(accent.is_some());
        assert!(px.as_slice().iter().all(|p| p.r < 130 && p.a == 255));
    }

    #[test]
    fn dark_covers_still_give_a_coloured_backdrop() {
        let (px, _) = render(&RgbImage::from_pixel(300, 300, Rgb([60, 5, 8])), Kind::Backdrop, 1.0);
        let p = px.as_slice()[0];
        assert!(p.r > 80 && p.r > p.g + 40, "{p:?}");
    }

    #[test]
    fn own_pictures_become_small_square_jpegs() {
        let file = std::env::temp_dir().join(format!("neverhush-picture-{}.png", std::process::id()));
        // Noise compresses worst.
        let mut seed = 1u32;
        let noisy = RgbImage::from_fn(1200, 900, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            image::Rgb([(seed >> 8) as u8, (seed >> 16) as u8, (seed >> 24) as u8])
        });
        noisy.save(&file).unwrap();
        let made = picture(&file, 88);
        std::fs::write(&file, "not a picture").unwrap();
        let broken = picture(&file, 88);
        let _ = std::fs::remove_file(&file);
        let (jpeg, preview) = made.expect("even noise has to fit");
        assert!(jpeg.len() <= UPLOAD);
        let back = image::load_from_memory(&jpeg).unwrap();
        assert!(back.width() == back.height() && back.width() >= 300);
        assert_eq!(preview.width(), 88);
        assert!(broken.is_none());
    }

    #[test]
    fn wide_images_are_cropped() {
        assert_eq!(square(RgbImage::new(400, 200)).dimensions(), (200, 200));
    }

    #[test]
    fn colours_survive_the_round_trip() {
        let (h, s, v) = hsv(200, 100, 50);
        let back = rgb(h, s, v);
        assert!(back.iter().zip([200u8, 100, 50]).all(|(a, b)| a.abs_diff(b) <= 1), "{back:?}");
    }
}
