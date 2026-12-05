use crate::{Error, config::Config};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    io::{BufReader, Read, Write},
    sync::Arc,
    time::Instant,
};

const MAX_HEIGHT: usize = 160;
const GIF_EDGE: usize = 320;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Color,
    Monochrome,
    #[default]
    Standard,
}
impl std::fmt::Display for Mode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Color => "Цветной",
            Self::Monochrome => "Монохромный",
            Self::Standard => "Стандартный",
        })
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StyledChar {
    pub symbol: char,
    #[serde(alias = "color", default)]
    pub background_color: Option<[u8; 3]>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnimationFrame {
    rgba: String,
    delay_ms: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Animation {
    width: usize,
    height: usize,
    #[serde(default)]
    compressed: bool,
    frames: Vec<AnimationFrame>,
}

impl Animation {
    pub fn validate(&self) -> Result<(), Error> {
        let edge = if self.compressed { GIF_EDGE } else { 32 };
        if !(1..=edge).contains(&self.width)
            || !(1..=edge).contains(&self.height)
            || self.frames.is_empty()
            || self.frames.len() > 300
        {
            return Err("Invalid GIF dimensions or frame count".into());
        }
        let bytes = self.width * self.height * 4;
        for frame in &self.frames {
            if !(33..=60_000).contains(&frame.delay_ms)
                || frame.rgba.len() > (bytes + 1024).div_ceil(3) * 4
                || (!self.compressed && STANDARD.decode(&frame.rgba)?.len() != bytes)
            {
                return Err("Invalid GIF frame cache".into());
            }
        }
        Ok(())
    }

    fn image(&self, index: usize) -> Result<image::RgbaImage, Error> {
        let data = STANDARD.decode(&self.frames[index].rgba)?;
        let pixels = if self.compressed {
            let size = self.width * self.height * 4;
            let mut pixels = Vec::with_capacity(size);
            flate2::read::ZlibDecoder::new(data.as_slice())
                .take(size as u64 + 1)
                .read_to_end(&mut pixels)?;
            if pixels.len() != size {
                return Err("Invalid GIF frame size".into());
            }
            pixels
        } else {
            data
        };
        image::RgbaImage::from_raw(self.width as u32, self.height as u32, pixels)
            .ok_or_else(|| "Invalid GIF frame size".into())
    }
}

pub struct Loaded {
    width: usize,
    pixels: Vec<u8>,
    animation: Option<Arc<Animation>>,
}

pub struct Player {
    animation: Arc<Animation>,
    current: Option<(usize, image::RgbaImage)>,
    started: Instant,
    total_ms: u64,
}
impl Player {
    pub fn new(animation: Arc<Animation>) -> Result<Self, Error> {
        animation.validate()?;
        let total_ms = animation
            .frames
            .iter()
            .map(|frame| u64::from(frame.delay_ms))
            .sum();
        Ok(Self {
            animation,
            current: None,
            started: Instant::now(),
            total_ms,
        })
    }

    fn index_at(&self, elapsed_ms: u64) -> usize {
        let mut at = elapsed_ms % self.total_ms;
        for (index, frame) in self.animation.frames.iter().enumerate() {
            if at < u64::from(frame.delay_ms) {
                return index;
            }
            at -= u64::from(frame.delay_ms);
        }
        0
    }

    pub fn frame(
        &mut self,
        redraw: bool,
        now: Instant,
    ) -> Result<Option<&image::RgbaImage>, Error> {
        let index = self.index_at(now.saturating_duration_since(self.started).as_millis() as u64);
        if self
            .current
            .as_ref()
            .is_none_or(|(previous, _)| *previous != index)
        {
            self.current = Some((index, self.animation.image(index)?));
        } else if !redraw {
            return Ok(None);
        }
        Ok(self.current.as_ref().map(|(_, image)| image))
    }
}

pub fn preview(image: &image::RgbaImage, mode: Mode) -> (usize, Vec<StyledChar>) {
    let image = image::DynamicImage::ImageRgba8(image.clone())
        .resize(32, 32, image::imageops::FilterType::Nearest)
        .to_rgba8();
    (image.width() as usize, convert(image.as_raw(), mode))
}

pub fn valid_width(art: &[StyledChar], width: usize) -> bool {
    (1..=128).contains(&width)
        && !art.is_empty()
        && art.len().is_multiple_of(width)
        && art.len() <= width * MAX_HEIGHT
        && art.iter().all(|p| match p.symbol {
            ' ' => p.background_color.is_none(),
            '█' => p.background_color.is_some(),
            _ => false,
        })
}
fn convert(pixels: &[u8], mode: Mode) -> Vec<StyledChar> {
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| {
            let rgb = if mode == Mode::Monochrome {
                let brightness = (u16::from(p[0]) + u16::from(p[1]) + u16::from(p[2])) / 3;
                [brightness as u8; 3]
            } else {
                [p[0], p[1], p[2]]
            };
            StyledChar {
                symbol: if p[3] < 128 { ' ' } else { '█' },
                background_color: (p[3] >= 128).then_some(rgb),
            }
        })
        .collect()
}
pub fn load(cfg: &mut Config, path: &std::path::Path) -> Result<(), Error> {
    apply(cfg, read(path)?);
    Ok(())
}

pub fn read(path: &std::path::Path) -> Result<Loaded, Error> {
    if std::fs::metadata(path)?.len() > 20 * 1024 * 1024 {
        return Err("Image exceeds 20 MiB".into());
    }
    let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
    if !matches!(
        reader.format(),
        Some(image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::Gif)
    ) {
        return Err("Choose PNG, JPG or GIF".into());
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    if reader.format() == Some(image::ImageFormat::Gif) {
        use image::{AnimationDecoder, ImageDecoder};
        let mut decoder =
            image::codecs::gif::GifDecoder::new(BufReader::new(std::fs::File::open(path)?))?;
        // Full-frame GIF compositing is bounded separately from the tiny cached logo.
        limits.max_image_width = Some(1024);
        limits.max_image_height = Some(1024);
        decoder.set_limits(limits)?;
        let mut animation = Animation {
            width: 0,
            height: 0,
            compressed: true,
            frames: Vec::new(),
        };
        let mut first = None;
        for frame in decoder.into_frames() {
            if animation.frames.len() == 300 {
                return Err("GIF exceeds 300 frames".into());
            }
            let frame = frame?;
            let (numerator, denominator) = frame.delay().numer_denom_ms();
            let delay_ms = numerator
                .checked_div(denominator)
                .unwrap_or(100)
                .clamp(33, 60_000);
            let image = frame.into_buffer();
            let image = if image.width().max(image.height()) > GIF_EDGE as u32 {
                image::DynamicImage::ImageRgba8(image)
                    .resize(
                        GIF_EDGE as u32,
                        GIF_EDGE as u32,
                        image::imageops::FilterType::Nearest,
                    )
                    .to_rgba8()
            } else {
                image
            };
            animation.width = image.width() as usize;
            animation.height = image.height() as usize;
            let mut encoder =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            encoder.write_all(image.as_raw())?;
            animation.frames.push(AnimationFrame {
                rgba: STANDARD.encode(encoder.finish()?),
                delay_ms,
            });
            if first.is_none() {
                first = Some(
                    image::DynamicImage::ImageRgba8(image)
                        .resize(32, 32, image::imageops::FilterType::Nearest)
                        .to_rgba8(),
                );
            }
        }
        animation.validate()?;
        let first = first.ok_or("GIF has no frames")?;
        return Ok(Loaded {
            width: first.width() as usize,
            pixels: first.into_raw(),
            animation: Some(Arc::new(animation)),
        });
    }
    reader.limits(limits);
    let image = reader
        .decode()?
        .resize(32, 32, image::imageops::FilterType::Nearest)
        .to_rgba8();
    let width = image.width() as usize;
    let pixels = image.into_raw();
    Ok(Loaded {
        width,
        pixels,
        animation: None,
    })
}

pub fn apply(cfg: &mut Config, loaded: Loaded) {
    let mode = if cfg.logo_mode == Mode::Standard {
        Mode::Color
    } else {
        cfg.logo_mode
    };
    cfg.custom_logo_art = Some(convert(&loaded.pixels, mode));
    cfg.custom_logo_rgba = Some(STANDARD.encode(loaded.pixels));
    cfg.custom_logo_animation = loaded.animation;
    cfg.logo_art_width = loaded.width;
    cfg.logo_mode = mode;
}
pub fn normalize_cache(cfg: &mut Config) -> Result<(), Error> {
    let pixels = if let Some(raw) = &cfg.custom_logo_rgba {
        if raw.len() > 128 * 160 * 8 {
            return Err("Oversized logo cache".into());
        }
        STANDARD.decode(raw)?
    } else if let Some(art) = &cfg.custom_logo_art {
        if !valid_width(art, cfg.logo_art_width) {
            return Err("Invalid logo cache".into());
        }
        art.iter()
            .flat_map(|p| {
                p.background_color
                    .map_or([0; 4], |[r, g, b]| [r, g, b, 255])
            })
            .collect()
    } else {
        cfg.logo_art_width = 32;
        return Ok(());
    };
    let w = cfg.logo_art_width;
    if !(1..=128).contains(&w)
        || pixels.is_empty()
        || !pixels.len().is_multiple_of(w * 4)
        || pixels.len() > w * MAX_HEIGHT * 4
    {
        return Err("Invalid logo cache".into());
    }
    let h = pixels.len() / w / 4;
    let image =
        image::RgbaImage::from_raw(w as u32, h as u32, pixels).ok_or("Invalid logo cache")?;
    let image = if w == 40 && h == 20 {
        // The old cache stored terminal cells, with two source rows collapsed into one.
        image::DynamicImage::ImageRgba8(image)
            .resize_exact(32, 32, image::imageops::FilterType::Nearest)
            .to_rgba8()
    } else if w > 32 || h > 32 {
        image::DynamicImage::ImageRgba8(image)
            .resize(32, 32, image::imageops::FilterType::Nearest)
            .to_rgba8()
    } else {
        image
    };
    cfg.logo_art_width = image.width() as usize;
    let pixels = image.into_raw();
    cfg.custom_logo_rgba = Some(STANDARD.encode(&pixels));
    cfg.custom_logo_art = Some(convert(&pixels, cfg.logo_mode));
    Ok(())
}
pub fn set_mode(cfg: &mut Config, mode: Mode) -> Result<(), Error> {
    normalize_cache(cfg)?;
    if mode != Mode::Standard
        && let Some(data) = &cfg.custom_logo_rgba
    {
        let pixels = STANDARD.decode(data)?;
        cfg.custom_logo_art = Some(convert(&pixels, mode));
    }
    cfg.logo_mode = mode;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gif_frames_keep_timing_transparency_and_loop_without_the_source() -> Result<(), Error> {
        use image::{
            Delay, Frame, Rgba, RgbaImage,
            codecs::gif::{GifEncoder, Repeat},
        };
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("logo.gif");
        {
            let mut encoder = GifEncoder::new(std::fs::File::create(&path)?);
            encoder.set_repeat(Repeat::Infinite)?;
            encoder.encode_frames(
                [(Rgba([255, 0, 0, 255]), 100), (Rgba([0, 0, 255, 255]), 200)]
                    .into_iter()
                    .map(|(color, delay)| {
                        let mut image = RgbaImage::from_pixel(320, 320, color);
                        image.put_pixel(319, 319, Rgba([0, 0, 0, 0]));
                        image.put_pixel(1, 1, Rgba([0, 255, 0, 255]));
                        Frame::from_parts(image, 0, 0, Delay::from_numer_denom_ms(delay, 1))
                    }),
            )?;
        }
        let mut cfg = Config::default();
        load(&mut cfg, &path)?;
        std::fs::remove_file(path)?;
        let mut cfg: Config = serde_json::from_slice(&serde_json::to_vec(&cfg)?)?;
        cfg.validate()?;
        let animation = cfg.custom_logo_animation.clone().unwrap();
        assert_eq!((animation.width, animation.height), (320, 320));
        assert_eq!(
            animation
                .frames
                .iter()
                .map(|f| f.delay_ms)
                .collect::<Vec<_>>(),
            vec![100, 200]
        );
        let mut player = Player::new(animation)?;
        for (elapsed, index) in [(0, 0), (99, 0), (100, 1), (299, 1), (300, 0), (400, 1)] {
            assert_eq!(player.index_at(elapsed), index);
        }
        let start = player.started;
        let first = player.frame(false, start)?.unwrap();
        assert_eq!(first.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(first.get_pixel(1, 1).0, [0, 255, 0, 255]);
        assert_eq!(first.get_pixel(319, 319).0[3], 0);
        assert!(
            player
                .frame(false, start + std::time::Duration::from_millis(50))?
                .is_none()
        );
        let second = start + std::time::Duration::from_millis(150);
        assert_eq!(
            player.frame(false, second)?.unwrap().get_pixel(0, 0).0,
            [0, 0, 255, 255]
        );
        assert_eq!(
            preview(player.frame(true, second)?.unwrap(), Mode::Monochrome).1[0].background_color,
            Some([85; 3])
        );
        set_mode(&mut cfg, Mode::Monochrome)?;
        assert_eq!(cfg.custom_logo_animation.as_ref().unwrap().frames.len(), 2);
        let png = dir.path().join("static.png");
        RgbaImage::from_pixel(32, 32, Rgba([1, 2, 3, 255])).save(&png)?;
        load(&mut cfg, &png)?;
        assert!(cfg.custom_logo_animation.is_none());
        Ok(())
    }

    #[test]
    fn invalid_animation_is_rejected_without_replacing_the_logo() -> Result<(), Error> {
        let mut animation = Animation {
            width: 32,
            height: 32,
            compressed: false,
            frames: vec![AnimationFrame {
                rgba: STANDARD.encode([1, 2, 3, 255].repeat(1024)),
                delay_ms: 100,
            }],
        };
        animation.validate()?;
        assert_eq!(animation.image(0)?.get_pixel(0, 0).0, [1, 2, 3, 255]);
        animation.frames[0].rgba = "bad".into();
        assert!(animation.validate().is_err());
        animation.frames.clear();
        assert!(animation.validate().is_err());
        animation.width = usize::MAX;
        assert!(animation.validate().is_err());
        let mut cfg = Config {
            custom_logo_animation: Some(Arc::new(animation)),
            ..Config::default()
        };
        assert!(cfg.validate().is_err());
        cfg.custom_logo_animation = None;
        let dir = tempfile::tempdir()?;
        let bad = dir.path().join("broken.gif");
        std::fs::write(&bad, b"GIF89a")?;
        assert!(load(&mut cfg, &bad).is_err());
        assert!(cfg.custom_logo_animation.is_none());
        Ok(())
    }
    #[test]
    fn old_animation_cache_becomes_static_without_gif_fields() -> Result<(), Error> {
        let mut cfg: Config = serde_json::from_value(serde_json::json!({
            "logo_art_width":64,"logo_mode":"Color",
            "logo_animation":[{"unused":"old frame"}],"logo_source":"old gif",
            "logo_width":64,"logo_height":64,
            "custom_logo_rgba":STANDARD.encode([200,0,0,255].repeat(64*64))
        }))?;
        normalize_cache(&mut cfg)?;
        assert_eq!(cfg.logo_art_width, 32);
        assert_eq!(cfg.custom_logo_art.as_ref().unwrap().len(), 1024);
        assert_eq!(
            cfg.custom_logo_art.as_ref().unwrap()[0].background_color,
            Some([200, 0, 0])
        );
        let json = serde_json::to_value(&cfg)?;
        for field in ["logo_animation", "logo_source", "logo_width", "logo_height"] {
            assert!(json.get(field).is_none());
        }
        Ok(())
    }
    #[test]
    fn static_logo_survives_without_file() -> Result<(), Error> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("logo.png");
        image::RgbaImage::from_pixel(32, 32, image::Rgba([255, 0, 0, 255])).save(&path)?;
        let mut cfg = Config::default();
        load(&mut cfg, &path)?;
        std::fs::remove_file(path)?;
        assert_eq!(cfg.custom_logo_art.as_ref().unwrap().len(), 1024);
        let mut restored: Config = serde_json::from_slice(&serde_json::to_vec(&cfg)?)?;
        set_mode(&mut restored, Mode::Monochrome)?;
        assert_eq!(
            restored.custom_logo_art.as_ref().unwrap()[0].background_color,
            Some([85; 3])
        );
        Ok(())
    }
    #[test]
    fn image_keeps_aspect_ratio_and_cached_rows() -> Result<(), Error> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("wide.png");
        let mut image = image::RgbaImage::new(32, 16);
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            *pixel = image::Rgba([x as u8, y as u8, 200, 255]);
        }
        image.save(&path)?;
        let mut cfg = Config::default();
        load(&mut cfg, &path)?;
        assert_eq!(cfg.logo_art_width, 32);
        assert_eq!(cfg.custom_logo_art.as_ref().unwrap().len(), 512);
        let original = cfg.custom_logo_art.clone();
        for _ in 0..3 {
            set_mode(&mut cfg, Mode::Monochrome)?;
            set_mode(&mut cfg, Mode::Color)?;
            normalize_cache(&mut cfg)?;
            assert_eq!(cfg.custom_logo_art, original);
        }
        Ok(())
    }
    #[test]
    fn legacy_cell_cache_keeps_square_proportions() -> Result<(), Error> {
        let mut cfg = Config {
            logo_art_width: 40,
            custom_logo_rgba: Some(STANDARD.encode([200, 0, 0, 255].repeat(40 * 20))),
            ..Config::default()
        };
        normalize_cache(&mut cfg)?;
        assert_eq!(cfg.logo_art_width, 32);
        assert_eq!(cfg.custom_logo_art.as_ref().unwrap().len(), 1024);
        Ok(())
    }
    #[test]
    fn malformed_cache_is_rejected() {
        for (width, pixels) in [(0, 4), (32, 3), (32, 32 * 161 * 4)] {
            let mut cfg = Config {
                logo_art_width: width,
                custom_logo_rgba: Some(STANDARD.encode(vec![255; pixels])),
                ..Config::default()
            };
            assert!(normalize_cache(&mut cfg).is_err());
        }
    }
}
// Pipe snapshots encode only RGBA; character objects remain in the persistent config.
pub mod wire {
    use super::*;
    use serde::{Deserializer, Serializer};
    pub fn serialize<S: Serializer>(
        art: &Option<Vec<StyledChar>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let bytes = art.as_ref().map(|pixels| {
            let mut raw = Vec::with_capacity(pixels.len() * 4);
            for p in pixels {
                match p.background_color {
                    Some([r, g, b]) => raw.extend([r, g, b, 255]),
                    None => raw.extend([0, 0, 0, 0]),
                }
            }
            STANDARD.encode(raw)
        });
        bytes.serialize(serializer)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Vec<StyledChar>>, D::Error> {
        let data = Option::<String>::deserialize(deserializer)?;
        data.map(|data| {
            if data.len() > 128 * 160 * 4 * 2 {
                return Err(serde::de::Error::custom("Oversized logo frame"));
            }
            let raw = STANDARD.decode(data).map_err(serde::de::Error::custom)?;
            if !raw.len().is_multiple_of(4) {
                return Err(serde::de::Error::custom("Invalid logo frame"));
            }
            Ok(convert(&raw, Mode::Color))
        })
        .transpose()
    }
}
