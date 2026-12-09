//! A minimal PNG reader for the rows, written apart from the encoder it checks: the chunks and
//! their CRCs, the header, a zlib stream of stored or fixed-Huffman deflate blocks (a dynamic
//! block fails the row) and its Adler-32, and the five row filters. RGB, 8 bits a channel, not
//! interlaced only. Every failure panics, naming what it found.
#![allow(dead_code)]

/// A picture read back: its size and its pixels, three bytes each, row after row.
pub struct Png {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

impl Png {
    pub fn at(&self, x: u32, y: u32) -> [u8; 3] {
        assert!(x < self.width && y < self.height, "pixel {x},{y} outside");
        let i = (y as usize * self.width as usize + x as usize) * 3;
        [self.rgb[i], self.rgb[i + 1], self.rgb[i + 2]]
    }
}

/// The CRC-32 of `bytes`, bit by bit (no table: the encoder has one).
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in bytes {
        c ^= u32::from(b);
        for _ in 0..8 {
            let low = c & 1;
            c >>= 1;
            if low == 1 {
                c ^= 0xEDB8_8320;
            }
        }
    }
    !c
}

/// Each chunk of `png`, after its signature: (type, data), every CRC checked.
pub fn chunks(png: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
    assert_eq!(
        &png[..8],
        &[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'],
        "the PNG signature"
    );
    let mut out = Vec::new();
    let mut i = 8;
    while i < png.len() {
        let len = u32::from_be_bytes(png[i..i + 4].try_into().unwrap()) as usize;
        let kind: [u8; 4] = png[i + 4..i + 8].try_into().unwrap();
        let data = png[i + 8..i + 8 + len].to_vec();
        let crc = u32::from_be_bytes(png[i + 8 + len..i + 12 + len].try_into().unwrap());
        assert_eq!(
            crc,
            crc32(&png[i + 4..i + 8 + len]),
            "chunk {:?}: its CRC",
            String::from_utf8_lossy(&kind)
        );
        out.push((kind, data));
        i += 12 + len;
    }
    assert_eq!(i, png.len(), "the chunks end at the file's end");
    out
}

/// Bits from the least significant, as deflate packs them.
struct BitIn<'a> {
    b: &'a [u8],
    pos: usize,
}

impl BitIn<'_> {
    fn bit(&mut self) -> u32 {
        let byte = *self
            .b
            .get(self.pos / 8)
            .expect("the deflate stream ends early");
        let v = (byte >> (self.pos % 8)) & 1;
        self.pos += 1;
        u32::from(v)
    }

    /// `n` bits, the first the least significant.
    fn bits(&mut self, n: u32) -> u32 {
        (0..n).fold(0, |v, k| v | (self.bit() << k))
    }

    /// `n` bits of a Huffman code, the first the most significant.
    fn code(&mut self, n: u32) -> u32 {
        (0..n).fold(0, |v, _| (v << 1) | self.bit())
    }
}

const LEN_BASE: [usize; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [usize; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

/// A symbol of the fixed literal/length code: 7 bits, then an 8th, then a 9th as needed.
fn fixed_symbol(r: &mut BitIn<'_>) -> usize {
    let mut c = r.code(7);
    if c <= 0b001_0111 {
        return 256 + c as usize;
    }
    c = (c << 1) | r.bit();
    if (0x30..=0xBF).contains(&c) {
        return (c - 0x30) as usize;
    }
    if (0xC0..=0xC7).contains(&c) {
        return 280 + (c - 0xC0) as usize;
    }
    c = (c << 1) | r.bit();
    assert!((0x190..=0x1FF).contains(&c), "a fixed code {c:#x}");
    144 + (c - 0x190) as usize
}

/// The bytes a zlib stream holds: its header checked, its blocks inflated, its Adler-32 checked.
pub fn inflate_zlib(z: &[u8]) -> Vec<u8> {
    assert_eq!(z[0] & 0x0f, 8, "zlib: deflate");
    assert_eq!(
        (u32::from(z[0]) * 256 + u32::from(z[1])) % 31,
        0,
        "zlib: the header's check"
    );
    assert_eq!(z[1] & 0x20, 0, "zlib: no dictionary");
    let mut r = BitIn { b: &z[2..], pos: 0 };
    let mut out: Vec<u8> = Vec::new();
    loop {
        let last = r.bits(1);
        match r.bits(2) {
            0 => {
                r.pos = r.pos.div_ceil(8) * 8;
                let len = r.bits(16) as usize;
                let nlen = r.bits(16) as usize;
                assert_eq!(len ^ 0xffff, nlen, "a stored block's length");
                for _ in 0..len {
                    out.push(r.bits(8) as u8);
                }
            }
            1 => loop {
                let sym = fixed_symbol(&mut r);
                if sym < 256 {
                    out.push(sym as u8);
                    continue;
                }
                if sym == 256 {
                    break;
                }
                let li = sym - 257;
                assert!(li < 29, "a length symbol {sym}");
                let len = LEN_BASE[li] + r.bits(LEN_EXTRA[li]) as usize;
                let di = r.code(5) as usize;
                assert!(di < 30, "a distance symbol {di}");
                let dist = DIST_BASE[di] + r.bits(DIST_EXTRA[di]) as usize;
                assert!(dist <= out.len(), "a distance {dist} before the start");
                for _ in 0..len {
                    out.push(out[out.len() - dist]);
                }
            },
            t => panic!("a deflate block of type {t}: this reader takes stored and fixed only"),
        }
        if last == 1 {
            break;
        }
    }
    let end = 2 + r.pos.div_ceil(8);
    assert_eq!(z.len(), end + 4, "zlib: the checksum ends the stream");
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &out {
        a = (a + u32::from(x)) % 65_521;
        b = (b + a) % 65_521;
    }
    assert_eq!(
        u32::from_be_bytes(z[end..end + 4].try_into().unwrap()),
        (b << 16) | a,
        "zlib: Adler-32"
    );
    out
}

/// `png` read back to its pixels.
pub fn decode(png: &[u8]) -> Png {
    let cs = chunks(png);
    assert_eq!(&cs[0].0, b"IHDR", "the header first");
    let h = &cs[0].1;
    assert_eq!(h.len(), 13, "the header's length");
    let width = u32::from_be_bytes(h[0..4].try_into().unwrap());
    let height = u32::from_be_bytes(h[4..8].try_into().unwrap());
    assert_eq!(
        &h[8..13],
        &[8, 2, 0, 0, 0],
        "RGB 8, deflate, not interlaced"
    );
    assert_eq!(&cs[cs.len() - 1].0, b"IEND", "the end last");
    let z: Vec<u8> = cs
        .iter()
        .filter(|(k, _)| k == b"IDAT")
        .flat_map(|(_, d)| d.iter().copied())
        .collect();
    let raw = inflate_zlib(&z);
    let stride = width as usize * 3;
    assert_eq!(raw.len(), height as usize * (stride + 1), "the rows' bytes");
    let mut rgb = vec![0u8; height as usize * stride];
    for y in 0..height as usize {
        let f = raw[y * (stride + 1)];
        let line = &raw[y * (stride + 1) + 1..(y + 1) * (stride + 1)];
        for (x, &byte) in line.iter().enumerate() {
            let left = if x >= 3 { rgb[y * stride + x - 3] } else { 0 };
            let up = if y > 0 { rgb[(y - 1) * stride + x] } else { 0 };
            let ul = if x >= 3 && y > 0 {
                rgb[(y - 1) * stride + x - 3]
            } else {
                0
            };
            let pred = match f {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => {
                    let p = i16::from(left) + i16::from(up) - i16::from(ul);
                    let (pa, pb, pc) = (
                        (p - i16::from(left)).abs(),
                        (p - i16::from(up)).abs(),
                        (p - i16::from(ul)).abs(),
                    );
                    if pa <= pb && pa <= pc {
                        left
                    } else if pb <= pc {
                        up
                    } else {
                        ul
                    }
                }
                _ => panic!("row {y}: filter {f}"),
            };
            rgb[y * stride + x] = byte.wrapping_add(pred);
        }
    }
    Png { width, height, rgb }
}
