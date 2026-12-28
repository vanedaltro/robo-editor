//! Pictures as JPEG files, the way a camera sends them: baseline, without thinning the colours.

use std::f32::consts::PI;

const ORDER: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29,
    22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];
/// The example tables of the standard, for brightness and for colour.
const BRIGHT: [u16; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103,
    77, 24, 35, 55, 64, 81, 104, 113, 92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];
const COLOR: [u16; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99, 47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];
/// How many codes have each length, and what they stand for. One pair of tables does for all.
const DC: ([u8; 16], [u8; 12]) = ([0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0], [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
const AC_LENGTHS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 125];
const AC: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42, 0xb1,
    0xc1, 0x15, 0x52, 0xd1, 0xf0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x34, 0x35, 0x36, 0x37,
    0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a,
    0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3,
    0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3,
    0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa,
];

/// The code and its length for each symbol.
fn codes(lengths: &[u8; 16], symbols: &[u8]) -> [(u16, u8); 256] {
    let mut out = [(0, 0); 256];
    let (mut code, mut next) = (0u16, symbols.iter());
    for (i, n) in lengths.iter().enumerate() {
        for s in next.by_ref().take(usize::from(*n)) {
            out[usize::from(*s)] = (code, i as u8 + 1);
            code = code.wrapping_add(1);
        }
        code <<= 1;
    }
    out
}

struct Bits {
    out: Vec<u8>,
    held: u32,
    count: u32,
}

impl Bits {
    fn put(&mut self, code: u16, length: u8) {
        self.held = self.held << length | u32::from(code);
        self.count += u32::from(length);
        while self.count >= 8 {
            self.count -= 8;
            let byte = (self.held >> self.count) as u8;
            self.out.push(byte);
            // A marker would begin with this byte.
            if byte == 0xff {
                self.out.push(0);
            }
        }
    }
    /// A number as its size, coded together with `before`, and its bits.
    fn number(&mut self, v: i32, before: u8, table: &[(u16, u8); 256]) {
        let size = (32 - v.unsigned_abs().leading_zeros()) as u8;
        let (code, length) = table[usize::from(before << 4 | size)];
        self.put(code, length);
        if size > 0 {
            self.put((if v < 0 { v - 1 } else { v } as u32 & ((1 << size) - 1)) as u16, size);
        }
    }
}

/// `quality` is the camera's own number: 0 is best and 63 worst.
pub fn encode(rgba: &[u8], (w, h): (usize, usize), quality: u8) -> Vec<u8> {
    let scale = 0.12 + f32::from(quality.min(63)) / 24.;
    let tables = [BRIGHT, COLOR].map(|t| t.map(|q| (f32::from(q) * scale).round().clamp(1., 255.) as u8));
    let mut out = vec![0xff, 0xd8, 0xff, 0xe0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0];
    for (i, t) in tables.iter().enumerate() {
        out.extend([0xff, 0xdb, 0, 67, i as u8]);
        out.extend(ORDER.map(|o| t[o]));
    }
    let size = |v: usize| [(v >> 8) as u8, v as u8];
    let ([h1, h0], [w1, w0]) = (size(h), size(w));
    out.extend([0xff, 0xc0, 0, 17, 8, h1, h0, w1, w0, 3, 1, 0x11, 0, 2, 0x11, 1, 3, 0x11, 1]);
    out.extend([0xff, 0xc4, 0, 31, 0x00]);
    out.extend(DC.0.iter().chain(&DC.1));
    out.extend([0xff, 0xc4, 0, 181, 0x10]);
    out.extend(AC_LENGTHS.iter().chain(&AC));
    out.extend([0xff, 0xda, 0, 12, 3, 1, 0, 2, 0, 3, 0, 0, 63, 0]);

    let (dc, ac) = (codes(&DC.0, &DC.1), codes(&AC_LENGTHS, &AC));
    let wave: [[f32; 8]; 8] = std::array::from_fn(|u| std::array::from_fn(|x| {
        ((2 * x + 1) as f32 * u as f32 * PI / 16.).cos() * if u == 0 { 0.125f32.sqrt() } else { 0.5 }
    }));
    let mut bits = Bits { out, held: 0, count: 0 };
    let mut last = [0i32; 3];
    for top in (0..h).step_by(8) {
        for left in (0..w).step_by(8) {
            let mut planes = [[0f32; 64]; 3];
            for i in 0..64 {
                let at = ((top + i / 8).min(h - 1) * w + (left + i % 8).min(w - 1)) * 4;
                let [r, g, b] = [0, 1, 2].map(|c| f32::from(rgba[at + c]));
                planes[0][i] = 0.299 * r + 0.587 * g + 0.114 * b - 128.;
                planes[1][i] = -0.1687 * r - 0.3313 * g + 0.5 * b;
                planes[2][i] = 0.5 * r - 0.4187 * g - 0.0813 * b;
            }
            for (c, p) in planes.iter().enumerate() {
                let rows: [f32; 64] = std::array::from_fn(|i| (0..8).map(|x| p[i / 8 * 8 + x] * wave[i % 8][x]).sum());
                let table = &tables[c.min(1)];
                let v: [i32; 64] = ORDER.map(|o| ((0..8).map(|y| rows[y * 8 + o % 8] * wave[o / 8][y]).sum::<f32>() / f32::from(table[o])).round() as i32);
                bits.number(v[0] - last[c], 0, &dc);
                last[c] = v[0];
                let mut zeros = 0u8;
                for n in &v[1..] {
                    if *n == 0 {
                        zeros += 1;
                        continue;
                    }
                    while zeros > 15 {
                        bits.put(ac[0xf0].0, ac[0xf0].1);
                        zeros -= 16;
                    }
                    bits.number((*n).clamp(-1023, 1023), zeros, &ac);
                    zeros = 0;
                }
                if zeros > 0 {
                    bits.put(ac[0].0, ac[0].1);
                }
            }
        }
    }
    // The rest of the last byte is ones.
    bits.put(0x7f, 7);
    bits.out.extend([0xff, 0xd9]);
    bits.out
}
