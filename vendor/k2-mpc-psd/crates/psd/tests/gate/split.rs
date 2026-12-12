//! A file's byte ranges, section by section, read from the public format spec on its own: no
//! code shared with the vendored reader or writer, so the gate compares what the writer wrote
//! with the file it read, byte for byte, by section and by layer. It reads a file the full
//! reader accepted; a file it can't split is a finding, not a skip.

use std::ops::Range;

/// The tagged blocks whose length is eight bytes in a PSB (the format spec's list, and the
/// ones seen in files): the vendored reader's list, used by both sides alike.
use photocraft_psd::tagged::PSB_LONG_KEYS;

/// One tagged block: its key, and its bytes from the signature to the end of its padding.
#[derive(Debug, Clone)]
pub struct Block {
    pub key: [u8; 4],
    pub whole: Range<usize>,
    pub data: Range<usize>,
}

/// One layer record's fields.
#[derive(Debug, Clone)]
pub struct Rec {
    pub whole: Range<usize>,
    pub rect: Range<usize>,
    /// Channel IDs and stored lengths (each length counts the two-byte compression field).
    pub channels: Vec<(i16, u64)>,
    /// Signature, blend key, opacity, clipping, flags, filler: 12 bytes.
    pub fixed: Range<usize>,
    pub mask: Range<usize>,
    pub ranges: Range<usize>,
    /// The Pascal name with its padding.
    pub name: Range<usize>,
    pub blocks: Vec<Block>,
    pub trailing: Range<usize>,
    pub lyid: Option<u32>,
    /// The section divider type (`lsct`, else `lsdk`), when there is one.
    pub divider: Option<u32>,
}

/// The layers: where they are, the records, each channel's stored bytes, and the padding.
#[derive(Debug, Clone)]
pub struct Layers {
    /// The layer info's length field and body, from the length field to the end of padding.
    pub body: Range<usize>,
    pub count: Range<usize>,
    pub records: Vec<Rec>,
    /// Per record, per channel: the stored bytes (compression field and data); empty for none.
    pub channel_data: Vec<Vec<Range<usize>>>,
    pub padding: Range<usize>,
    /// The global block the layers are in (its index in `global_blocks`), or `None`: the section.
    pub in_block: Option<usize>,
}

/// A whole file.
#[derive(Debug, Clone)]
pub struct Split {
    pub psb: bool,
    pub depth: u16,
    pub header: Range<usize>,
    pub color_mode: Range<usize>,
    /// Each image resource: its ID and its bytes, signature to padding.
    pub resources: Vec<(u16, Range<usize>)>,
    pub lm: Range<usize>,
    pub layers: Option<Layers>,
    pub global_mask: Option<Range<usize>>,
    pub global_blocks: Vec<Block>,
    pub lm_trailing: Range<usize>,
    pub image: Range<usize>,
}

struct Cur<'a> {
    b: &'a [u8],
    at: usize,
    end: usize,
}

impl<'a> Cur<'a> {
    fn new(b: &'a [u8], at: usize, end: usize) -> Self {
        Cur { b, at, end }
    }
    fn take(&mut self, n: u64) -> Result<Range<usize>, String> {
        let n = usize::try_from(n).map_err(|_| "a length past memory".to_string())?;
        let end = self.at.checked_add(n).ok_or("a length past the end")?;
        if end > self.end {
            return Err(format!(
                "{n} bytes at {} run past the end of their section at {}",
                self.at, self.end
            ));
        }
        let r = self.at..end;
        self.at = end;
        Ok(r)
    }
    fn u8(&mut self) -> Result<u8, String> {
        let r = self.take(1)?;
        Ok(self.b[r.start])
    }
    fn u16(&mut self) -> Result<u16, String> {
        let r = self.take(2)?;
        Ok(u16::from_be_bytes([self.b[r.start], self.b[r.start + 1]]))
    }
    fn u32(&mut self) -> Result<u32, String> {
        let r = self.take(4)?;
        Ok(u32::from_be_bytes(self.b[r].try_into().expect("4 bytes")))
    }
    fn u64(&mut self) -> Result<u64, String> {
        let r = self.take(8)?;
        Ok(u64::from_be_bytes(self.b[r].try_into().expect("8 bytes")))
    }
    fn len(&mut self, long: bool) -> Result<u64, String> {
        if long {
            self.u64()
        } else {
            self.u32().map(u64::from)
        }
    }
    fn left(&self) -> usize {
        self.end - self.at
    }
    fn rest(&self) -> &'a [u8] {
        &self.b[self.at..self.end]
    }
}

fn is_sig(b: &[u8]) -> bool {
    b.len() >= 4 && (&b[..4] == b"8BIM" || &b[..4] == b"8B64")
}

/// Tagged blocks to the end of `c`: each block's padding runs to the next signature within
/// three bytes, or to the end. Bytes that start no block are the trailing bytes.
fn blocks(c: &mut Cur<'_>, psb: bool, align: usize) -> Result<(Vec<Block>, Range<usize>), String> {
    let mut out = Vec::new();
    loop {
        let rest = c.rest();
        if rest.len() < 12 || !is_sig(rest) {
            let t = c.take(rest.len() as u64)?;
            return Ok((out, t));
        }
        let start = c.at;
        c.take(4)?;
        let key_at = c.take(4)?;
        let key: [u8; 4] = c.b[key_at].try_into().expect("4 bytes");
        let long = psb && PSB_LONG_KEYS.contains(&&key);
        let len = c.len(long)?;
        let data = c.take(len)?;
        let rest = c.rest();
        let mut pad = (0..=3).find(|&k| k == rest.len() || (k < rest.len() && is_sig(&rest[k..])));
        if pad.is_none() {
            // No block follows: the format's padding, when it is zeros, then trailing bytes.
            let want = (align - data.len() % align) % align;
            pad = Some(
                if rest.len() >= want && rest[..want].iter().all(|&b| b == 0) {
                    want
                } else {
                    0
                },
            );
        }
        c.take(pad.unwrap_or(0) as u64)?;
        out.push(Block {
            key,
            whole: start..c.at,
            data,
        });
    }
}

fn record(c: &mut Cur<'_>, psb: bool) -> Result<Rec, String> {
    let start = c.at;
    let rect = c.take(16)?;
    let n = c.u16()?;
    let mut channels = Vec::with_capacity(usize::from(n));
    for _ in 0..n {
        let id = c.u16()? as i16;
        channels.push((id, c.len(psb)?));
    }
    let fixed = c.take(12)?;
    if &c.b[fixed.start..fixed.start + 4] != b"8BIM" {
        return Err(format!("a layer record at {start} has no blend signature"));
    }
    let extra_len = c.u32()?;
    let extra = c.take(u64::from(extra_len))?;
    let mut x = Cur::new(c.b, extra.start, extra.end);
    let ml = x.u32()?;
    let mask = x.take(u64::from(ml))?;
    let rl = x.u32()?;
    let ranges = x.take(u64::from(rl))?;
    let name_start = x.at;
    let nl = x.u8()?;
    let padded = (1 + usize::from(nl)).next_multiple_of(4);
    x.take((padded - 1) as u64)?;
    let name = name_start..x.at;
    let (blocks, trailing) = blocks(&mut x, psb, 2)?;
    let bytes = c.b;
    let be32 = |r: &Range<usize>| -> Option<u32> {
        bytes
            .get(r.start..r.start + 4)
            .map(|b| u32::from_be_bytes(b.try_into().expect("4 bytes")))
    };
    let lyid = blocks
        .iter()
        .find(|b| &b.key == b"lyid" && b.data.len() == 4)
        .and_then(|b| be32(&b.data));
    let divider = [b"lsct", b"lsdk"].iter().find_map(|k| {
        blocks
            .iter()
            .find(|b| &&b.key == k && b.data.len() >= 4)
            .and_then(|b| be32(&b.data))
    });
    Ok(Rec {
        whole: start..c.at,
        rect,
        channels,
        fixed,
        mask,
        ranges,
        name,
        blocks,
        trailing,
        lyid,
        divider,
    })
}

/// The layer info body at `c` (after its length field), to the end of `c`.
fn layer_body(c: &mut Cur<'_>, psb: bool, len_at: usize) -> Result<Layers, String> {
    let count = c.take(2)?;
    let n = i16::from_be_bytes([c.b[count.start], c.b[count.start + 1]]).unsigned_abs();
    let mut records = Vec::with_capacity(usize::from(n));
    for _ in 0..n {
        records.push(record(c, psb)?);
    }
    let mut channel_data = Vec::with_capacity(records.len());
    for r in &records {
        let mut per = Vec::with_capacity(r.channels.len());
        for &(_, len) in &r.channels {
            per.push(if len == 0 { c.at..c.at } else { c.take(len)? });
        }
        channel_data.push(per);
    }
    let padding = c.take(c.left() as u64)?;
    Ok(Layers {
        body: len_at..padding.end,
        count,
        records,
        channel_data,
        padding,
        in_block: None,
    })
}

/// Splits a whole file.
pub fn split(b: &[u8]) -> Result<Split, String> {
    let mut c = Cur::new(b, 0, b.len());
    let header = c.take(26)?;
    if &b[..4] != b"8BPS" {
        return Err("no file signature".into());
    }
    let psb = b[4..6] == [0, 2];
    let depth = u16::from_be_bytes([b[22], b[23]]);
    let cm_at = c.at;
    let cml = c.u32()?;
    c.take(u64::from(cml))?;
    let color_mode = cm_at..c.at;
    let rl = c.u32()?;
    let res = c.take(u64::from(rl))?;
    let mut r = Cur::new(b, res.start, res.end);
    let mut resources = Vec::new();
    while r.left() > 0 {
        let start = r.at;
        r.take(4)?;
        let id = r.u16()?;
        let nl = r.u8()?;
        let padded = (1 + usize::from(nl)).next_multiple_of(2);
        r.take((padded - 1) as u64)?;
        let dl = r.u32()?;
        r.take(u64::from(dl))?;
        r.take(u64::from(dl % 2))?;
        resources.push((id, start..r.at));
    }
    let lm_at = c.at;
    let lml = c.len(psb)?;
    let lm_body = c.take(lml)?;
    let lm = lm_at..lm_body.end;
    let mut s = Cur::new(b, lm_body.start, lm_body.end);
    let mut layers = None;
    let mut global_mask = None;
    let mut global_blocks = Vec::new();
    let mut lm_trailing = s.at..s.at;
    if s.left() > 0 {
        let li_at = s.at;
        let lil = s.len(psb)?;
        let li = s.take(lil)?;
        if lil > 0 {
            let mut l = Cur::new(b, li.start, li.end);
            layers = Some(layer_body(&mut l, psb, li_at)?);
        }
        if s.left() >= 4 {
            let gm_at = s.at;
            let gml = s.u32()?;
            s.take(u64::from(gml))?;
            global_mask = Some(gm_at..s.at);
            let (bl, t) = blocks(&mut s, psb, 4)?;
            global_blocks = bl;
            lm_trailing = t;
        } else {
            lm_trailing = s.take(s.left() as u64)?;
        }
    }
    // The layers' block: Lr16 in a 16-bit file, Lr32 in a 32-bit one; else the first of Layr,
    // Lr16 and Lr32, when the section holds no layers.
    let section_has_layers = layers.as_ref().is_some_and(|l| !l.records.is_empty());
    let pick = global_blocks.iter().position(|bl| match depth {
        16 => &bl.key == b"Lr16",
        32 => &bl.key == b"Lr32",
        _ => !section_has_layers && matches!(&bl.key, b"Layr" | b"Lr16" | b"Lr32"),
    });
    if let Some(i) = pick {
        let bl = &global_blocks[i];
        let mut l = Cur::new(b, bl.data.start, bl.data.end);
        let mut found = layer_body(&mut l, psb, bl.whole.start)?;
        found.in_block = Some(i);
        layers = Some(found);
    }
    let image = c.take(c.left() as u64)?;
    Ok(Split {
        psb,
        depth,
        header,
        color_mode,
        resources,
        lm,
        layers,
        global_mask,
        global_blocks,
        lm_trailing,
        image,
    })
}

fn within(r: &Range<usize>, at: usize) -> bool {
    r.start <= at && at < r.end
}

/// Which part of the file byte `at` is in, as precisely as the split says.
pub fn locate(s: &Split, at: usize) -> String {
    if within(&s.header, at) {
        return "header".into();
    }
    if within(&s.color_mode, at) {
        return "colour mode data".into();
    }
    for (id, r) in &s.resources {
        if within(r, at) {
            return format!("image resource {id}");
        }
    }
    if let Some(l) = &s.layers {
        for (i, r) in l.records.iter().enumerate() {
            if within(&r.whole, at) {
                return format!("layer record {} ({})", who(r, i), field(r, at));
            }
            for (c, d) in l.channel_data[i].iter().enumerate() {
                if within(d, at) {
                    return format!("channel data of {}, channel {}", who(r, i), r.channels[c].0);
                }
            }
        }
        if within(&l.count, at) {
            return "layer count".into();
        }
        if within(&l.padding, at) {
            return "layer info padding".into();
        }
        if l.in_block.is_none() && within(&l.body, at) {
            return "layer info length".into();
        }
    }
    if let Some(g) = &s.global_mask {
        if within(g, at) {
            return "global layer mask".into();
        }
    }
    for bl in &s.global_blocks {
        if within(&bl.whole, at) {
            return format!("global block {}", key_text(&bl.key));
        }
    }
    if within(&s.lm_trailing, at) {
        return "layer and mask trailing bytes".into();
    }
    if within(&s.lm, at) {
        return "layer and mask section length".into();
    }
    if within(&s.image, at) {
        return "merged image data".into();
    }
    if at < s.resources.first().map_or(at + 1, |r| r.1.start) {
        return "image resources length".into();
    }
    "between sections".into()
}

fn field(r: &Rec, at: usize) -> String {
    let named = [
        (&r.rect, "bounds"),
        (&r.fixed, "blend, opacity, clipping, flags"),
        (&r.mask, "mask"),
        (&r.ranges, "blending ranges"),
        (&r.name, "legacy name"),
        (&r.trailing, "trailing bytes"),
    ];
    for (range, what) in named {
        if within(range, at) {
            return what.into();
        }
    }
    for bl in &r.blocks {
        if within(&bl.whole, at) {
            return format!("block {}", key_text(&bl.key));
        }
    }
    "channel table or lengths".into()
}

/// A record's name in reports: its layer ID, else its place.
pub fn who(r: &Rec, i: usize) -> String {
    match r.lyid {
        Some(id) => format!("@lyid:{id}"),
        None => format!("record #{i}"),
    }
}

/// A four-byte key as text, or hex.
pub fn key_text(k: &[u8; 4]) -> String {
    if k.iter().all(|b| (0x20..0x7f).contains(b)) {
        format!("'{}'", String::from_utf8_lossy(k))
    } else {
        format!("0x{:02x}{:02x}{:02x}{:02x}", k[0], k[1], k[2], k[3])
    }
}
