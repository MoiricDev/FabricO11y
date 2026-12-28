#![forbid(unsafe_code)]
//! Pure-Rust `FrameBuffer -> Truecolor PNG` renderer (zero external deps).
//!
//! Rasterizes every cell at `8x16` pixels (`160x45 -> 1280x720` crisp truecolor
//! RGB PNG) with exact box-drawing, Braille dot, block/heatmap, and bitmap ASCII glyphs.

use super::framebuffer::FrameBuffer;
use super::theme::Rgb;

const CELL_W: usize = 8;
const CELL_H: usize = 16;

/// Encodes a [`FrameBuffer`] into a deterministic Truecolor RGB PNG byte buffer.
#[must_use]
pub fn encode_framebuffer_png(fb: &FrameBuffer) -> Vec<u8> {
    let width = fb.cols * CELL_W;
    let height = fb.rows * CELL_H;
    let mut rgb = vec![0u8; width * height * 3];

    for row in 0..fb.rows {
        for col in 0..fb.cols {
            let cell = fb.cells[row * fb.cols + col];
            rasterize_cell(
                &mut rgb,
                width,
                col * CELL_W,
                row * CELL_H,
                cell.ch,
                cell.fg,
                cell.bg,
                cell.bold,
            );
        }
    }

    encode_rgb_png(width as u32, height as u32, &rgb)
}

#[allow(clippy::too_many_arguments)]
fn rasterize_cell(
    rgb: &mut [u8],
    img_w: usize,
    px: usize,
    py: usize,
    ch: char,
    fg: Rgb,
    bg: Rgb,
    bold: bool,
) {
    // Fill background
    for dy in 0..CELL_H {
        let row_off = ((py + dy) * img_w + px) * 3;
        for dx in 0..CELL_W {
            let off = row_off + dx * 3;
            rgb[off] = bg.0;
            rgb[off + 1] = bg.1;
            rgb[off + 2] = bg.2;
        }
    }

    let mut plot = |dx: usize, dy: usize| {
        if dx < CELL_W && dy < CELL_H {
            let off = ((py + dy) * img_w + (px + dx)) * 3;
            rgb[off] = fg.0;
            rgb[off + 1] = fg.1;
            rgb[off + 2] = fg.2;
        }
    };

    match ch {
        ' ' => {}
        '─' => {
            for dx in 0..CELL_W {
                plot(dx, 8);
            }
        }
        '│' => {
            for dy in 0..CELL_H {
                plot(3, dy);
                if bold {
                    plot(4, dy);
                }
            }
        }
        '┌' | '╭' => {
            for dx in 3..CELL_W {
                plot(dx, 8);
            }
            for dy in 8..CELL_H {
                plot(3, dy);
            }
        }
        '├' => {
            for dy in 0..CELL_H {
                plot(3, dy);
            }
            for dx in 3..CELL_W {
                plot(dx, 8);
            }
        }
        '┐' | '╮' => {
            for dx in 0..=3 {
                plot(dx, 8);
            }
            for dy in 8..CELL_H {
                plot(3, dy);
            }
        }
        '└' | '╰' => {
            for dx in 3..CELL_W {
                plot(dx, 8);
            }
            for dy in 0..=8 {
                plot(3, dy);
            }
        }
        '┘' | '╯' => {
            for dx in 0..=3 {
                plot(dx, 8);
            }
            for dy in 0..=8 {
                plot(3, dy);
            }
        }
        '▌' => {
            for dy in 0..CELL_H {
                for dx in 0..4 {
                    plot(dx, dy);
                }
            }
        }
        '▀' => {
            for dy in 0..CELL_H / 2 {
                for dx in 0..CELL_W {
                    plot(dx, dy);
                }
            }
        }
        '▁'..='▇' => {
            let filled = (ch as usize - '▁' as usize + 1) * 2;
            // Half blocks are pixels of a picture, so they meet; bars keep a gap.
            let width = if ch == '▄' { CELL_W } else { CELL_W - 1 };
            for dy in CELL_H - filled..CELL_H {
                for dx in 0..width {
                    plot(dx, dy);
                }
            }
        }
        '█' => {
            for dy in 1..CELL_H - 1 {
                for dx in 0..CELL_W - 1 {
                    plot(dx, dy);
                }
            }
        }
        '▓' => {
            for dy in 1..CELL_H - 1 {
                for dx in 0..CELL_W - 1 {
                    if (dx + dy) % 4 != 0 {
                        plot(dx, dy);
                    }
                }
            }
        }
        '▒' => {
            for dy in 1..CELL_H - 1 {
                for dx in 0..CELL_W - 1 {
                    if (dx + dy) % 2 == 0 {
                        plot(dx, dy);
                    }
                }
            }
        }
        '░' => {
            for dy in 1..CELL_H - 1 {
                for dx in 0..CELL_W - 1 {
                    if dx % 2 == 0 && dy % 2 == 0 {
                        plot(dx, dy);
                    }
                }
            }
        }
        '·' => {
            plot(3, 8);
            plot(4, 8);
        }
        c if ('\u{2800}'..='\u{28FF}').contains(&c) => {
            let bits = (c as u32) - 0x2800;
            let dot_coords: [(u32, usize, usize); 8] = [
                (0x01, 1, 1),
                (0x02, 1, 5),
                (0x04, 1, 9),
                (0x40, 1, 13),
                (0x08, 5, 1),
                (0x10, 5, 5),
                (0x20, 5, 9),
                (0x80, 5, 13),
            ];
            for (mask, bx, by) in dot_coords {
                if bits & mask != 0 {
                    for dy in 0..2 {
                        for dx in 0..2 {
                            plot(bx + dx, by + dy);
                        }
                    }
                }
            }
        }
        c => {
            let glyph = ascii_5x7(c);
            for (gy, &row_bits) in glyph.iter().enumerate() {
                for gx in 0..5 {
                    if (row_bits >> (4 - gx)) & 1 != 0 {
                        let ox = 1 + gx;
                        let oy = 3 + gy * 2;
                        plot(ox, oy);
                        plot(ox, oy + 1);
                        if bold {
                            plot(ox + 1, oy);
                        }
                    }
                }
            }
        }
    }
}

/// Compact 5x7 uppercase/lowercase/digit/punctuation bitmap table.
fn ascii_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x0E, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '%' => [0x19, 0x1A, 0x02, 0x04, 0x08, 0x0B, 0x13],
        '>' => [0x10, 0x08, 0x04, 0x02, 0x04, 0x08, 0x10],
        '<' => [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '@' => [0x0E, 0x11, 0x17, 0x15, 0x17, 0x10, 0x0E],
        '&' => [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D],
        '#' => [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A],
        '*' => [0x00, 0x04, 0x15, 0x0E, 0x15, 0x04, 0x00],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '?' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
        _ => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    }
}

fn encode_rgb_png(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgb.len() + 2048);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 2; // color type: Truecolor RGB
    write_chunk(&mut out, b"IHDR", &ihdr);

    // Build unfiltered scanlines (filter byte 0 per row)
    let stride = (width as usize) * 3;
    let mut raw = Vec::with_capacity((height as usize) * (stride + 1));
    for y in 0..(height as usize) {
        raw.push(0u8);
        raw.extend_from_slice(&rgb[y * stride..(y + 1) * stride]);
    }

    // Wrap in zlib stored blocks (RFC 1950 + RFC 1951)
    let mut zlib = Vec::with_capacity(raw.len() + 64);
    zlib.push(0x78);
    zlib.push(0x01);
    let mut offset = 0;
    while offset < raw.len() {
        let end = (offset + 65_535).min(raw.len());
        let is_final = end == raw.len();
        let len = (end - offset) as u16;
        zlib.push(u8::from(is_final));
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..end]);
        offset = end;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    write_chunk(&mut out, b"IDAT", &zlib);
    write_chunk(&mut out, b"IEND", &[]);
    out
}

fn write_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc_buf = Vec::with_capacity(4 + data.len());
    crc_buf.extend_from_slice(kind);
    crc_buf.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_buf).to_be_bytes());
}

fn adler32(data: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}
