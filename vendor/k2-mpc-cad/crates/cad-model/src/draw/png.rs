//! An [`Image`] as a PNG file: RGB, 8 bits a channel, not interlaced; each row filtered by
//! the row above (filter `Up`), the rows in one zlib stream of one deflate block with the fixed
//! Huffman codes, its matches only of the byte or the pixel before (distance 1 or 3, up to 258
//! bytes). A drawing is mostly background, and a row of it mostly what the row above holds: so
//! filtered, a row is mostly zeros, and a run of zeros costs 13 bits for 258 bytes. Stored
//! blocks would cost every byte (48 MiB at 4096 pixels square, over a host's cap); our own
//! Huffman tables would gain little more on such rows for much more code. A pure function: the
//! same picture gives the same bytes.

use super::raster::Image;

/// The encoding would pass the byte limit it was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooLarge {
    /// The limit passed.
    pub limit: usize,
}

/// The PNG file's signature.
pub const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

/// The bytes of a file besides the compressed rows: the signature, the header chunk, the frame
/// of the data chunk, the end chunk, and the zlib stream's header and checksum.
const FRAME_BYTES: usize = 8 + (12 + 13) + 12 + 12 + 2 + 4;

/// `img` as a PNG file (module docs), refused as soon as it would pass `max_bytes`.
pub fn encode(img: &Image, max_bytes: usize) -> Result<Vec<u8>, TooLarge> {
    let over = TooLarge { limit: max_bytes };
    // the stream holds its header already: past this, the file is past the limit
    let budget = max_bytes.checked_sub(FRAME_BYTES - 2).ok_or(over)?;
    let stride = img.width() as usize * 3;
    let rgb = img.rgb();
    let mut bits = Bits::default();
    // zlib: deflate, a 32 KiB window, no dictionary, the fastest level (the check bits make the
    // pair a multiple of 31)
    bits.out.extend_from_slice(&[0x78, 0x01]);
    // the one block: final, fixed Huffman codes
    bits.put(1, 1);
    bits.put(1, 2);
    let mut adler = Adler::default();
    let mut row = vec![0u8; stride + 1];
    row[0] = 2;
    for y in 0..img.height() as usize {
        let cur = &rgb[y * stride..(y + 1) * stride];
        if y == 0 {
            row[1..].copy_from_slice(cur);
        } else {
            let prev = &rgb[(y - 1) * stride..y * stride];
            for ((o, c), p) in row[1..].iter_mut().zip(cur).zip(prev) {
                *o = c.wrapping_sub(*p);
            }
        }
        adler.update(&row);
        deflate_row(&mut bits, &row);
        if bits.out.len() > budget {
            return Err(over);
        }
    }
    bits.literal(256);
    let mut z = bits.finish();
    z.extend_from_slice(&adler.value().to_be_bytes());
    if z.len() + FRAME_BYTES - 6 > max_bytes {
        return Err(over);
    }
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&img.width().to_be_bytes());
    ihdr.extend_from_slice(&img.height().to_be_bytes());
    // 8 bits a channel, RGB, deflate, adaptive filters, not interlaced
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut out = Vec::with_capacity(z.len() + FRAME_BYTES);
    out.extend_from_slice(&SIGNATURE);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

/// One chunk: its length, type, data and the CRC of type and data.
fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = !crc_update(crc_update(!0, kind), data);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// The CRC-32 table (polynomial 0xEDB88320, as PNG and zlib use).
const CRC_TABLE: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        t[n] = c;
        n += 1;
    }
    t
};

fn crc_update(mut c: u32, bytes: &[u8]) -> u32 {
    for &b in bytes {
        c = CRC_TABLE[((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8);
    }
    c
}

/// Adler-32 of the stream's bytes, as zlib ends its stream with.
struct Adler {
    a: u32,
    b: u32,
}

impl Default for Adler {
    fn default() -> Self {
        Adler { a: 1, b: 0 }
    }
}

impl Adler {
    const MOD: u32 = 65_521;

    fn update(&mut self, bytes: &[u8]) {
        // 5552 bytes is the most that can't overflow 32 bits before the modulo
        for block in bytes.chunks(5552) {
            for &x in block {
                self.a += u32::from(x);
                self.b += self.a;
            }
            self.a %= Self::MOD;
            self.b %= Self::MOD;
        }
    }

    fn value(&self) -> u32 {
        (self.b << 16) | self.a
    }
}

/// Bits written from the least significant, as deflate packs them.
#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

/// A length code's least length and extra bits (codes 257 to 285).
const LEN_BASE: [u32; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
/// A distance code's least distance and extra bits (codes 0 to 29).
const DIST_BASE: [u32; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

impl Bits {
    fn put(&mut self, v: u32, len: u32) {
        self.acc |= u64::from(v) << self.n;
        self.n += len;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }

    /// A Huffman code: written from its most significant bit.
    fn code(&mut self, code: u32, len: u32) {
        self.put(code.reverse_bits() >> (32 - len), len);
    }

    /// A literal byte or the end of the block (256), or a length code (257 to 285), in the fixed
    /// codes.
    fn literal(&mut self, sym: u32) {
        match sym {
            0..=143 => self.code(0x30 + sym, 8),
            144..=255 => self.code(0x190 + sym - 144, 9),
            256..=279 => self.code(sym - 256, 7),
            _ => self.code(0xC0 + sym - 280, 8),
        }
    }

    /// A copy of `len` bytes (3 to 258) from `dist` bytes back (1 to 32768).
    fn copy(&mut self, len: u32, dist: u32) {
        let i = LEN_BASE.iter().rposition(|&b| b <= len).unwrap_or(0);
        self.literal(257 + i as u32);
        self.put(len - LEN_BASE[i], LEN_EXTRA[i]);
        let j = DIST_BASE.iter().rposition(|&b| b <= dist).unwrap_or(0);
        self.code(j as u32, 5);
        self.put(dist - DIST_BASE[j], DIST_EXTRA[j]);
    }

    fn finish(mut self) -> Vec<u8> {
        if self.n > 0 {
            self.out.push(self.acc as u8);
        }
        self.out
    }
}

/// One filtered row into the block: at each byte the longer run repeating the byte or the pixel
/// before (the byte on a tie), when 3 bytes or more; else the byte itself.
fn deflate_row(bits: &mut Bits, row: &[u8]) {
    let mut i = 0;
    while i < row.len() {
        let mut best = (0usize, 0usize);
        for d in [1usize, 3] {
            if i >= d {
                let mut l = 0;
                while l < 258 && i + l < row.len() && row[i + l] == row[i + l - d] {
                    l += 1;
                }
                if l > best.0 {
                    best = (l, d);
                }
            }
        }
        if best.0 >= 3 {
            bits.copy(best.0 as u32, best.1 as u32);
            i += best.0;
        } else {
            bits.literal(u32::from(row[i]));
            i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_match_their_known_values() {
        // the CRC-32 and Adler-32 check values of "123456789"
        assert_eq!(!crc_update(!0, b"123456789"), 0xCBF4_3926);
        let mut a = Adler::default();
        a.update(b"123456789");
        assert_eq!(a.value(), 0x091E_01DE);
        // the zlib header is a multiple of 31
        assert_eq!((0x78u32 * 256 + 0x01) % 31, 0);
    }
}
