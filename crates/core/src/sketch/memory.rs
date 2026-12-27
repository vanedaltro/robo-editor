//! The memory of the simulated chip, which knows what may be used.

use super::code::{FUNCTIONS, LOWEST};
use super::types::Cell;
use std::collections::BTreeMap;

/// Why a sketch cannot go on.
pub type Crash = String;

/// What a byte may be used for. Others belong to nothing.
const FREE: u8 = 1;
const READ: u8 = 2;
/// In front of a block on the heap, and in one that was deleted.
const HEAD: u8 = 3;
const GONE: u8 = 4;

pub struct Memory {
    bytes: Vec<u8>,
    open: Vec<u8>,
    /// Blocks to use again, by their size, and the parts that were never used or put
    /// together again.
    freed: BTreeMap<u32, Vec<u32>>,
    holes: Vec<(u32, u32)>,
    /// Blocks that were gone through to find room, which takes time.
    pub sorted: usize,
}

/// Sizes grow in steps, so that freed blocks fit others.
fn round(n: u32) -> u32 {
    let n = n.max(16).next_multiple_of(8);
    let step = (n.next_power_of_two() / 8).max(8);
    n.next_multiple_of(step)
}

impl Memory {
    pub fn new(image: &[u8], open: &[u8], stack: u32, heap: u32) -> Self {
        let from = image.len().next_multiple_of(16) as u32;
        let size = from + stack + 16 + heap;
        let (mut bytes, mut marks) = (image.to_vec(), open.to_vec());
        bytes.resize(size as usize, 0);
        marks.resize(from as usize, 0);
        marks.resize((from + stack) as usize, FREE);
        marks.resize(size as usize, 0);
        Self { bytes, open: marks, freed: BTreeMap::new(), holes: vec![(from + stack + 16, size)], sorted: 0 }
    }

    #[inline(always)]
    fn may(&self, at: u32, n: u32, most: u8) -> bool {
        // Between two things are at least as many forbidden bytes as a number has, so the
        // ends of it are enough.
        let (a, b) = (at as usize, at as usize + n as usize - 1);
        b < self.open.len() && self.open[a].wrapping_sub(1) < most && self.open[b].wrapping_sub(1) < most
    }
    /// Unchecked for what it is, for addresses that the compiler made.
    #[inline(always)]
    pub fn get(&self, c: Cell, at: u32) -> u64 {
        let i = at as usize;
        let b = &self.bytes;
        match c {
            Cell::U8 => u64::from(b[i]),
            Cell::S8 => i64::from(b[i] as i8) as u64,
            Cell::U16 => u64::from(u16::from_le_bytes([b[i], b[i + 1]])),
            Cell::S16 => i64::from(i16::from_le_bytes([b[i], b[i + 1]])) as u64,
            Cell::U32 => u64::from(self.word(i)),
            Cell::S32 => i64::from(self.word(i) as i32) as u64,
            Cell::W64 => u64::from(self.word(i)) | u64::from(self.word(i + 4)) << 32,
        }
    }
    #[inline(always)]
    fn word(&self, i: usize) -> u32 {
        let mut b = [0; 4];
        b.copy_from_slice(&self.bytes[i..i + 4]);
        u32::from_le_bytes(b)
    }
    #[inline(always)]
    pub fn put(&mut self, c: Cell, at: u32, v: u64) {
        let i = at as usize;
        let b = v.to_le_bytes();
        match c {
            Cell::U8 | Cell::S8 => self.bytes[i] = b[0],
            Cell::U16 | Cell::S16 => self.bytes[i..i + 2].copy_from_slice(&b[..2]),
            Cell::U32 | Cell::S32 => self.bytes[i..i + 4].copy_from_slice(&b[..4]),
            Cell::W64 => self.bytes[i..i + 8].copy_from_slice(&b),
        }
    }
    #[inline(always)]
    pub fn load(&self, c: Cell, at: u32) -> Result<u64, Crash> {
        if self.may(at, c.size(), READ) { Ok(self.get(c, at)) } else { Err(self.why(at, c.size(), false)) }
    }
    #[inline(always)]
    pub fn store(&mut self, c: Cell, at: u32, v: u64) -> Result<(), Crash> {
        if !self.may(at, c.size(), FREE) {
            return Err(self.why(at, c.size(), true));
        }
        self.put(c, at, v);
        Ok(())
    }
    pub fn load32(&self, at: u32) -> Result<u32, Crash> {
        self.load(Cell::U32, at).map(|v| v as u32)
    }

    #[cold]
    fn why(&self, at: u32, n: u32, write: bool) -> Crash {
        let what = if write { "wrote" } else { "read" };
        if at == 0 {
            return "it used a null pointer".into();
        }
        if at < LOWEST {
            return format!("it {what} through a null pointer");
        }
        if at >= FUNCTIONS {
            return "it used a bad pointer".into();
        }
        let bad = (at..at.saturating_add(n)).map(|i| self.open.get(i as usize).copied().unwrap_or(0)).find(|m| *m != FREE).unwrap_or(0);
        match bad {
            READ if write => "it wrote to something constant, such as a text in quotes".into(),
            GONE => format!("it {what} memory that was deleted before"),
            _ => format!("it {what} outside of an array, or through a bad pointer"),
        }
    }

    fn all(&self, at: u32, n: u32, write: bool) -> Result<std::ops::Range<usize>, Crash> {
        let range = at as usize..at as usize + n as usize;
        let most = if write { FREE } else { READ };
        match self.open.get(range.clone()) {
            _ if n == 0 => Ok(0..0),
            // Without an early end, this looks at many bytes at once.
            Some(marks) if marks.iter().fold(true, |ok, m| ok & (m.wrapping_sub(1) < most)) => Ok(range),
            Some(marks) => match marks.iter().position(|m| m.wrapping_sub(1) >= most) {
                None => Ok(range),
                Some(i) => Err(self.why(at + i as u32, 1, write)),
            },
            None => Err(self.why(at, 1, write)),
        }
    }
    /// Without a check, for addresses that the compiler made.
    pub fn bytes(&mut self, at: u32, n: u32) -> &mut [u8] {
        &mut self.bytes[at as usize..at as usize + n as usize]
    }
    pub fn read(&self, at: u32, n: u32) -> Result<&[u8], Crash> {
        Ok(&self.bytes[self.all(at, n, false)?])
    }
    pub fn write(&mut self, at: u32, from: &[u8]) -> Result<(), Crash> {
        let r = self.all(at, from.len() as u32, true)?;
        self.bytes[r].copy_from_slice(from);
        Ok(())
    }
    pub fn fill(&mut self, at: u32, n: u32, v: u8) -> Result<(), Crash> {
        let r = self.all(at, n, true)?;
        self.bytes[r].fill(v);
        Ok(())
    }
    pub fn copy(&mut self, to: u32, from: u32, n: u32) -> Result<(), Crash> {
        let (from, to) = (self.all(from, n, false)?, self.all(to, n, true)?);
        self.bytes.copy_within(from, to.start);
        Ok(())
    }
    pub fn part(&mut self, at: u32, n: u32) -> Result<&mut [u8], Crash> {
        let r = self.all(at, n, true)?;
        Ok(&mut self.bytes[r])
    }
    /// A text up to the zero at its end.
    pub fn text(&self, at: u32) -> Result<&[u8], Crash> {
        let rest = self.bytes.get(at as usize..).unwrap_or(&[]);
        let n = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
        match self.all(at, n as u32 + 1, false) {
            Ok(r) => Ok(&self.bytes[r.start..r.end - 1]),
            Err(e) if at < LOWEST => Err(e),
            Err(_) => Err("it read a text that has no zero at its end, or through a bad pointer".into()),
        }
    }

    /// Bytes next to a local array.
    pub fn fence(&mut self, at: u32, n: u32, on: bool) {
        self.open[at as usize..(at + n) as usize].fill(if on { 0 } else { FREE });
    }

    // ---- The heap ----
    // In front of each block are eight bytes with its size and how many things are in it.

    pub fn allocate(&mut self, n: u32, count: u32) -> Option<u32> {
        if n as usize > self.bytes.len() {
            return None;
        }
        let whole = round(n + 16);
        let start = self.take(whole).or_else(|| {
            self.tidy();
            self.take(whole)
        })?;
        let at = start + 8;
        let (a, b) = (at as usize, (at + n) as usize);
        self.put(Cell::U32, start, u64::from(n));
        self.put(Cell::U32, start + 4, u64::from(count));
        self.open[start as usize..(start + whole) as usize].fill(0);
        self.open[start as usize] = HEAD;
        self.open[a..b].fill(FREE);
        self.bytes[a..b].fill(0);
        Some(at)
    }
    fn take(&mut self, whole: u32) -> Option<u32> {
        if let Some(p) = self.freed.get_mut(&whole).and_then(Vec::pop) {
            return Some(p);
        }
        let h = self.holes.iter_mut().find(|h| h.1 - h.0 >= whole)?;
        h.0 += whole;
        Some(h.0 - whole)
    }
    fn tidy(&mut self) {
        let mut all: Vec<(u32, u32)> = std::mem::take(&mut self.holes);
        for (size, list) in std::mem::take(&mut self.freed) {
            all.extend(list.into_iter().map(|p| (p, p + size)));
        }
        self.sorted += all.len();
        all.sort_unstable();
        for h in all {
            match self.holes.last_mut() {
                Some(last) if last.1 == h.0 => last.1 = h.1,
                _ => self.holes.push(h),
            }
        }
    }
    /// The size of a block and what was noted with it.
    pub fn block(&self, at: u32) -> Result<(u32, u32), Crash> {
        let head = at.wrapping_sub(8) as usize;
        match self.open.get(head) {
            Some(&HEAD) if at >= 8 => Ok((self.word(head), self.word(head + 4))),
            Some(&GONE) if at >= 8 => Err("it deleted the same memory twice".into()),
            _ => Err("it deleted something that did not come from new or malloc()".into()),
        }
    }
    pub fn free(&mut self, at: u32) -> Result<(), Crash> {
        if at == 0 {
            return Ok(());
        }
        let (n, _) = self.block(at)?;
        let (start, whole) = (at - 8, round(n + 16));
        self.open[start as usize..(start + whole) as usize].fill(GONE);
        self.freed.entry(whole).or_default().push(start);
        Ok(())
    }
}
