//! Kitty graphics protocol. Inline image bytes are kept and drawn. A file path or a shared
//! memory name is refused and never opened.

use std::collections::BTreeMap;
use std::io::Read;

use base64::Engine;
use flate2::read::ZlibDecoder;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineImage {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub columns: u32,
    pub rows: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageOutcome {
    Shown(InlineImage),
    /// More chunks are still arriving.
    Pending,
    Refused {
        reason: &'static str,
    },
}

#[derive(Default)]
pub struct KittyImages {
    pending: BTreeMap<u32, Pending>,
    pub images: Vec<InlineImage>,
}

struct Pending {
    params: BTreeMap<String, String>,
    data: Vec<u8>,
}

impl KittyImages {
    /// `params` is the control section (`a=T,f=100,t=d`) and `payload` is the base64 body.
    pub fn command(&mut self, params: &str, payload: &str) -> ImageOutcome {
        let fields = parse_params(params);
        let medium = fields.get("t").map(String::as_str).unwrap_or("d");
        match medium {
            "f" => {
                return ImageOutcome::Refused {
                    reason: "file paths are refused",
                }
            }
            "t" => {
                return ImageOutcome::Refused {
                    reason: "temporary file paths are refused",
                }
            }
            "s" => {
                return ImageOutcome::Refused {
                    reason: "shared memory is refused",
                }
            }
            "d" | "" => {}
            _ => {
                return ImageOutcome::Refused {
                    reason: "unknown transmission medium",
                }
            }
        }
        let id = fields
            .get("i")
            .and_then(|value| value.parse().ok())
            .unwrap_or(1);
        let more = fields.get("m").map(String::as_str) == Some("1");
        let bytes = decode_payload(payload);
        let entry = self.pending.entry(id).or_insert_with(|| Pending {
            params: fields.clone(),
            data: Vec::new(),
        });
        if entry.params.is_empty() {
            entry.params = fields.clone();
        }
        entry.data.extend(bytes);
        if more {
            return ImageOutcome::Pending;
        }
        let pending = self.pending.remove(&id).unwrap();
        let params = if pending.params.is_empty() {
            fields
        } else {
            pending.params
        };
        match decode_image(&params, &pending.data) {
            Ok(image) => {
                self.images.push(image.clone());
                ImageOutcome::Shown(image)
            }
            Err(reason) => ImageOutcome::Refused { reason },
        }
    }
}

fn parse_params(params: &str) -> BTreeMap<String, String> {
    let mut fields = BTreeMap::new();
    for part in params.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((key, value)) = part.split_once('=') {
            fields.insert(key.trim().to_string(), value.trim().to_string());
        }
    }
    fields
}

fn decode_payload(payload: &str) -> Vec<u8> {
    let payload = payload.trim().replace(['\n', '\r'], "");
    if payload.is_empty() {
        return Vec::new();
    }
    base64::engine::general_purpose::STANDARD
        .decode(&payload)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&payload))
        .unwrap_or_default()
}

fn decode_image(
    params: &BTreeMap<String, String>,
    data: &[u8],
) -> Result<InlineImage, &'static str> {
    let compressed = params.get("o").map(String::as_str) == Some("z");
    let raw = if compressed {
        let mut decoder = ZlibDecoder::new(data);
        let mut out = Vec::new();
        decoder
            .read_to_end(&mut out)
            .map_err(|_| "zlib payload did not decode")?;
        out
    } else {
        data.to_vec()
    };
    let format = params.get("f").map(String::as_str).unwrap_or("100");
    let (width, height, rgba) = if format == "100" || raw.starts_with(&[0x89, b'P', b'N', b'G']) {
        decode_png(&raw)?
    } else {
        let width = params
            .get("s")
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        let height = params
            .get("v")
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        if width == 0 || height == 0 {
            return Err("the image has no size");
        }
        let rgba = match format {
            "24" => rgb_to_rgba(&raw, width, height)?,
            "32" => {
                if raw.len() < (width * height * 4) as usize {
                    return Err("the rgba payload is short");
                }
                raw[..(width * height * 4) as usize].to_vec()
            }
            _ => return Err("the image format is not shown"),
        };
        (width, height, rgba)
    };
    let columns = params
        .get("c")
        .and_then(|value| value.parse().ok())
        .unwrap_or(1)
        .max(1);
    let rows = params
        .get("r")
        .and_then(|value| value.parse().ok())
        .unwrap_or(1)
        .max(1);
    let id = params
        .get("i")
        .and_then(|value| value.parse().ok())
        .unwrap_or(1);
    Ok(InlineImage {
        id,
        width,
        height,
        rgba,
        columns,
        rows,
    })
}

fn rgb_to_rgba(raw: &[u8], width: u32, height: u32) -> Result<Vec<u8>, &'static str> {
    let need = (width * height * 3) as usize;
    if raw.len() < need {
        return Err("the rgb payload is short");
    }
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for pixel in raw[..need].chunks(3) {
        rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
    }
    Ok(rgba)
}

fn decode_png(raw: &[u8]) -> Result<(u32, u32, Vec<u8>), &'static str> {
    let decoder = png::Decoder::new(std::io::Cursor::new(raw));
    let mut reader = decoder.read_info().map_err(|_| "the png did not decode")?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let frame = reader
        .next_frame(&mut buf)
        .map_err(|_| "the png has no frame")?;
    let bytes = &buf[..frame.buffer_size()];
    let rgba = match reader.output_color_type().0 {
        png::ColorType::Rgba => bytes.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity(bytes.len() / 3 * 4);
            for pixel in bytes.chunks(3) {
                out.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
            }
            out
        }
        _ => return Err("the png is not rgb"),
    };
    Ok((frame.width, frame.height, rgba))
}
