//! Image delivery: every image is served as WebP, in sizes that match how large it is shown.
//! Follows <https://developer.chrome.com/docs/performance/insights/image-delivery>
use crate::config::{Media, Slot};
use crate::util::{encode, esc, extension, par_map};
use fast_image_resize as fir;
use image::codecs::{gif::GifDecoder, jpeg::JpegEncoder, png::PngDecoder, webp::WebPDecoder};
use image::{
    AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbaImage,
    metadata::Orientation,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const VERSION: u32 = 1; // raise when encoding changes, so cached results are redone
const WEBP_LIMIT: u32 = 16383;

pub enum Kind {
    Raster,
    Gif,
    Svg,
}
pub struct Info {
    pub w: u32,
    pub h: u32,
    pub kind: Kind,
    pub hash: u64,
    pub bytes: u64,
}

#[derive(Clone, Hash, PartialEq, Debug)]
pub enum Make {
    Webp { width: u32, height: Option<u32> },
    Full,
    Animation,
    Jpeg { width: u32 },
}
#[derive(Clone)]
pub struct Variant {
    pub src: String,
    pub make: Make,
}

/// Size and identity of an image, or None when it should be served as it is.
pub fn inspect(path: &Path) -> Option<Info> {
    let ext = extension(&path.to_string_lossy());
    if !["png", "jpg", "jpeg", "webp", "gif", "svg"].contains(&ext.as_str()) {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    let bytes = data.len() as u64;
    if ext == "svg" {
        let (w, h) = svg_size(&String::from_utf8_lossy(&data))?;
        return Some(Info {
            w,
            h,
            kind: Kind::Svg,
            hash: 0,
            bytes,
        });
    }
    let reader = ImageReader::new(Cursor::new(&data))
        .with_guessed_format()
        .ok()?;
    let format = reader.format()?;
    // Other moving formats would lose their movement.
    if format == ImageFormat::WebP && WebPDecoder::new(Cursor::new(&data)).ok()?.has_animation() {
        return None;
    }
    if format == ImageFormat::Png
        && PngDecoder::new(Cursor::new(&data))
            .ok()?
            .is_apng()
            .unwrap_or(false)
    {
        return None;
    }
    let mut decoder = reader.into_decoder().ok()?;
    let (mut w, mut h) = decoder.dimensions();
    use Orientation::{NoTransforms, Rotate90, Rotate90FlipH, Rotate270, Rotate270FlipH};
    if matches!(
        decoder.orientation().unwrap_or(NoTransforms),
        Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH
    ) {
        std::mem::swap(&mut w, &mut h);
    }
    if w == 0 || h == 0 || w.max(h) > WEBP_LIMIT {
        return None;
    }
    let mut hasher = DefaultHasher::new();
    data.hash(&mut hasher);
    Some(Info {
        w,
        h,
        kind: if format == ImageFormat::Gif {
            Kind::Gif
        } else {
            Kind::Raster
        },
        hash: hasher.finish(),
        bytes,
    })
}

fn svg_size(text: &str) -> Option<(u32, u32)> {
    let start = text.find("<svg")?;
    let tag = &text[start..start + text[start..].find('>')?];
    let attr = |name: &str| {
        let at = tag
            .find(&format!(" {name}="))
            .or_else(|| tag.find(&format!("\n{name}=")))?
            + name.len()
            + 2;
        let quote = tag[at..].chars().next()?;
        tag[at + 1..].split(quote).next()
    };
    let px = |v: &str| {
        v.trim_end_matches("px")
            .parse::<f64>()
            .ok()
            .filter(|n| *n >= 1.0)
            .map(|n| n.round() as u32)
    };
    if let (Some(w), Some(h)) = (attr("width").and_then(px), attr("height").and_then(px)) {
        return Some((w, h));
    }
    let b: Vec<f64> = attr("viewBox")?
        .split([' ', ','])
        .filter_map(|n| n.parse().ok())
        .collect();
    (b.len() == 4 && b[2] > 0.0 && b[3] > 0.0)
        .then(|| ((b[2].round() as u32).max(1), (b[3].round() as u32).max(1)))
}

/// The images one page uses.
#[derive(Default)]
pub struct PageImages {
    shown: HashMap<String, usize>,
    pub variants: BTreeMap<String, Variant>,
}

impl PageImages {
    fn add(&mut self, src: &str, name: &str, make: Make) -> String {
        let out = format!("{src}.{name}");
        let url = format!("/{}", encode(&out));
        self.variants.insert(
            out,
            Variant {
                src: src.into(),
                make,
            },
        );
        url
    }

    /// An <img> for the place called `slot_name`, or None when the file has to be linked as it is.
    pub fn tag(
        &mut self,
        infos: &HashMap<String, Info>,
        media: &Media,
        src: &str,
        slot_name: &str,
        alt: &str,
        zoom: bool,
    ) -> Option<String> {
        let slot: &Slot = media.slots.get(slot_name)?;
        let count = self.shown.entry(slot_name.into()).or_default();
        *count += 1;
        let i = infos.get(src)?;
        let attrs = format!(
            "alt=\"{}\"{}",
            esc(alt),
            if *count > slot.eager {
                " loading=\"lazy\""
            } else {
                ""
            }
        );
        match i.kind {
            Kind::Svg => {
                return Some(format!(
                    "<img src=\"/{}\" width=\"{}\" height=\"{}\" {attrs}>",
                    encode(src),
                    i.w,
                    i.h
                ));
            }
            Kind::Gif if slot.animate => {
                return Some(format!(
                    "<img class=\"gif\" src=\"{}\" width=\"{}\" height=\"{}\" {attrs}>",
                    self.add(src, "webp", Make::Animation),
                    i.w,
                    i.h
                ));
            }
            _ => {}
        }
        // The width left after cropping to the slot's shape.
        let full = slot.ratio.map_or(i.w, |r| {
            f64::from(i.w).min(f64::from(i.h) * r).floor().max(1.0) as u32
        });
        let max = full.min(*slot.widths.last()?);
        let prefix = if slot_name == "text" {
            String::new()
        } else {
            format!("{slot_name}-")
        };
        let height = |w: u32| {
            slot.ratio
                .map(|r| ((f64::from(w) / r).round() as u32).max(1))
        };
        let set: Vec<(u32, String)> = slot
            .widths
            .iter()
            .copied()
            .filter(|w| *w < max)
            .chain([max])
            .map(|w| {
                (
                    w,
                    self.add(
                        src,
                        &format!("{prefix}{w}w.webp"),
                        Make::Webp {
                            width: w,
                            height: height(w),
                        },
                    ),
                )
            })
            .collect();
        let column = i.w.min(media.column);
        let sizes = slot.sizes.clone().unwrap_or_else(|| {
            format!(
                "(min-width: {}px) {column}px, calc(100vw - 2rem)",
                column + 32
            )
        });
        let srcset: Vec<String> = set.iter().map(|(w, u)| format!("{u} {w}w")).collect();
        let (w, h) = height(max).map_or((i.w, i.h), |h| (max, h));
        let img = format!(
            "<img src=\"{}\" srcset=\"{}\" sizes=\"{}\" width=\"{w}\" height=\"{h}\" {attrs}>",
            set.last()?.1,
            srcset.join(", "),
            esc(&sizes)
        );
        Some(if zoom && i.w > max {
            format!(
                "<a href=\"{}\">{img}</a>",
                self.add(src, "full.webp", Make::Full)
            )
        } else {
            img
        })
    }

    /// The picture for link previews. JPEG, because not every site that reads them takes WebP.
    pub fn preview(
        &mut self,
        infos: &HashMap<String, Info>,
        media: &Media,
        src: &str,
    ) -> Option<String> {
        let i = infos.get(src).filter(|i| !matches!(i.kind, Kind::Svg))?;
        self.add(
            src,
            "preview.jpg",
            Make::Jpeg {
                width: i.w.min(media.preview_width),
            },
        );
        Some(format!("{src}.preview.jpg"))
    }
}

/// Upright pixels in sRGB. Everything else in the file, such as the GPS position, is dropped.
fn decode_image(data: &[u8]) -> Result<RgbaImage, String> {
    let fail = |e: image::ImageError| e.to_string();
    let mut decoder = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .into_decoder()
        .map_err(fail)?;
    let turn = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let profile = decoder.icc_profile().ok().flatten();
    let mut img = DynamicImage::from_decoder(decoder).map_err(fail)?;
    img.apply_orientation(turn);
    let mut img = img.into_rgba8();
    if let Some(p) = profile
        .and_then(|p| moxcms::ColorProfile::new_from_slice(&p).ok())
        .filter(|p| p.color_space == moxcms::DataColorSpace::Rgb)
    {
        let layout = moxcms::Layout::Rgba;
        if let Ok(t) = p.create_transform_8bit(
            layout,
            &moxcms::ColorProfile::new_srgb(),
            layout,
            moxcms::TransformOptions::default(),
        ) {
            let mut converted = vec![0; img.as_raw().len()];
            if t.transform(img.as_raw(), &mut converted).is_ok() {
                img = RgbaImage::from_raw(img.width(), img.height(), converted).unwrap();
            }
        }
    }
    Ok(img)
}

fn resize(img: &RgbaImage, w: u32, h: u32) -> Result<RgbaImage, String> {
    if (w, h) == img.dimensions() {
        return Ok(img.clone());
    }
    let from = fir::images::ImageRef::new(
        img.width(),
        img.height(),
        img.as_raw(),
        fir::PixelType::U8x4,
    )
    .map_err(|e| e.to_string())?;
    let mut to = fir::images::Image::new(w, h, fir::PixelType::U8x4);
    fir::Resizer::new()
        .resize(
            &from,
            &mut to,
            &fir::ResizeOptions::new().fit_into_destination(None),
        )
        .map_err(|e| e.to_string())?;
    RgbaImage::from_raw(w, h, to.into_vec()).ok_or("resize failed".into())
}

fn webp_config(quality: f32, lossless: bool) -> webp::WebPConfig {
    let mut c = webp::WebPConfig::new().expect("libwebp");
    c.quality = quality;
    c.lossless = i32::from(lossless);
    c.method = if lossless { 4 } else { 6 };
    c
}

fn webp(img: &RgbaImage, quality: f32, lossless: bool) -> Result<Vec<u8>, String> {
    let done = webp::Encoder::from_rgba(img.as_raw(), img.width(), img.height())
        .encode_advanced(&webp_config(quality, lossless));
    done.map(|m| m.to_vec()).map_err(|e| format!("{e:?}"))
}

fn animation(data: &[u8]) -> Result<Vec<u8>, String> {
    let frames = GifDecoder::new(Cursor::new(data))
        .map_err(|e| e.to_string())?
        .into_frames()
        .collect_frames()
        .map_err(|e| e.to_string())?;
    let first = frames.first().ok_or("no frames")?.buffer().dimensions();
    let config = webp_config(75.0, true);
    let mut encoder = webp::AnimEncoder::new(first.0, first.1, &config);
    let mut time = 0.0;
    for f in &frames {
        encoder.add_frame(webp::AnimFrame::from_rgba(
            f.buffer().as_raw(),
            first.0,
            first.1,
            time as i32,
        ));
        let (n, d) = f.delay().numer_denom_ms();
        let ms = f64::from(n) / f64::from(d.max(1));
        time += if ms <= 10.0 { 100.0 } else { ms }; // as browsers do
    }
    encoder
        .try_encode()
        .map(|m| m.to_vec())
        .map_err(|e| format!("{e:?}"))
}

fn encode_one(
    img: &RgbaImage,
    make: &Make,
    media: &Media,
    exact: bool,
    background: [u8; 3],
) -> Result<Vec<u8>, String> {
    let (iw, ih) = img.dimensions();
    let natural = |w: u32| ((f64::from(w) * f64::from(ih) / f64::from(iw)).round() as u32).max(1);
    match make {
        Make::Webp { .. } | Make::Full => {
            let (w, h) = match make {
                Make::Webp { width, height } => (*width, height.unwrap_or_else(|| natural(*width))),
                _ => (iw, ih),
            };
            let img = resize(img, w, h)?;
            let lossy = webp(&img, media.quality, false)?;
            if !exact {
                return Ok(lossy);
            }
            // Screenshots and diagrams stay pixel-exact unless that costs a lot, as it does for photos saved as PNG.
            let lossless = webp(&img, 75.0, true)?;
            Ok(
                if lossless.len() as f64 <= lossy.len() as f64 * media.lossless_limit {
                    lossless
                } else {
                    lossy
                },
            )
        }
        Make::Jpeg { width } => {
            let img = resize(img, *width, natural(*width))?;
            let mut rgb = image::RgbImage::new(img.width(), img.height());
            for (from, to) in img.pixels().zip(rgb.pixels_mut()) {
                let a = u32::from(from[3]);
                for c in 0..3 {
                    to[c] = ((u32::from(from[c]) * a + u32::from(background[c]) * (255 - a) + 127)
                        / 255) as u8;
                }
            }
            let mut out = Vec::new();
            JpegEncoder::new_with_quality(&mut out, media.quality as u8)
                .encode_image(&rgb)
                .map_err(|e| e.to_string())?;
            Ok(out)
        }
        Make::Animation => unreachable!(),
    }
}

/// Encodes everything asked for, reusing earlier results. Returns output path -> cached file.
pub fn run(
    content: &Path,
    cache: &Path,
    variants: &BTreeMap<String, Variant>,
    infos: &HashMap<String, Info>,
    media: &Media,
    background: [u8; 3],
) -> Result<HashMap<String, PathBuf>, Vec<String>> {
    let mut done = HashMap::new();
    let mut planned = HashSet::new(); // the same picture in two folders is converted once
    let mut todo: BTreeMap<&str, Vec<(&Make, PathBuf)>> = BTreeMap::new();
    for (out, v) in variants {
        let Some(info) = infos.get(&v.src) else {
            continue;
        };
        let mut h = DefaultHasher::new();
        (
            VERSION,
            media.quality.to_bits(),
            media.lossless_limit.to_bits(),
            background,
            info.hash,
            info.bytes,
            extension(&v.src),
            &v.make,
        )
            .hash(&mut h);
        let file = cache.join(format!("{:016x}{:016x}", info.hash, h.finish()));
        if planned.insert(file.clone()) && !file.exists() {
            todo.entry(&v.src)
                .or_default()
                .push((&v.make, file.clone()));
        }
        done.insert(out.clone(), file);
    }
    if todo.is_empty() {
        return Ok(done);
    }
    let _ = std::fs::create_dir_all(cache);
    let jobs: Vec<_> = todo.into_iter().collect();
    // One decode per picture, however many sizes are made from it.
    let errors: Vec<String> = par_map(&jobs, |_, (src, makes)| -> Result<(), String> {
        let data = std::fs::read(content.join(src)).map_err(|e| e.to_string())?;
        let exact = ["png", "gif"].contains(&extension(src).as_str());
        let mut img = None;
        for (make, file) in makes {
            let bytes = if **make == Make::Animation {
                animation(&data)?
            } else {
                if img.is_none() {
                    img = Some(decode_image(&data)?);
                }
                encode_one(img.as_ref().unwrap(), make, media, exact, background)?
            };
            let tmp = file.with_extension(std::process::id().to_string());
            std::fs::write(&tmp, bytes)
                .and_then(|()| std::fs::rename(&tmp, file))
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    })
    .into_iter()
    .zip(&jobs)
    .filter_map(|(r, (src, _))| {
        r.err()
            .map(|e| format!("content/{src}: cannot convert image ({e})"))
    })
    .collect();
    if errors.is_empty() {
        Ok(done)
    } else {
        Err(errors)
    }
}
