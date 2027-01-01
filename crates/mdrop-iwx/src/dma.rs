//! Memory the card reads and writes by physical address.

use std::ptr;

/// Physically contiguous memory.
pub struct Run {
    pub at: *mut u8,
    pub physical: u64,
    pub bytes: usize,
}

/// Hands out pieces of the memory it was given. Pieces are never given back:
/// the card may use them until it is stopped.
pub struct Pool {
    runs: Vec<Run>,
}

impl Pool {
    /// # Safety
    /// The runs must be zeroable, unused elsewhere, and stay mapped until the
    /// card has been stopped.
    pub unsafe fn new(mut runs: Vec<Run>) -> Self {
        for run in &mut runs {
            ptr::write_bytes(run.at, 0, run.bytes);
        }
        Self { runs }
    }

    /// Takes from the shortest run that fits, to keep long ones for later.
    pub fn take(&mut self, bytes: usize, align: usize) -> Option<Dma> {
        let gap = |run: &Run| (run.physical.next_multiple_of(align as u64) - run.physical) as usize;
        let run = self
            .runs
            .iter_mut()
            .filter(|run| gap(run) + bytes <= run.bytes)
            .min_by_key(|run| run.bytes)?;
        let skip = gap(run);
        let piece = Dma { at: run.at.wrapping_add(skip), physical: run.physical + skip as u64, bytes };
        let used = skip + bytes;
        run.at = run.at.wrapping_add(used);
        run.physical += used as u64;
        run.bytes -= used;
        Some(piece)
    }
}

/// One piece of card memory. The card can change it at any time, so every
/// access is volatile, and nothing borrows from it.
pub struct Dma {
    at: *mut u8,
    physical: u64,
    bytes: usize,
}

impl Dma {
    pub fn physical(&self) -> u64 {
        self.physical
    }

    pub fn write(&self, offset: usize, data: &[u8]) {
        assert!(offset.checked_add(data.len()).is_some_and(|end| end <= self.bytes));
        unsafe {
            let mut at = self.at.add(offset);
            let mut rest = data;
            while !at.addr().is_multiple_of(8) && !rest.is_empty() {
                at.write_volatile(rest[0]);
                (at, rest) = (at.add(1), &rest[1..]);
            }
            let (words, tail) = rest.as_chunks::<8>();
            for word in words {
                at.cast::<u64>().write_volatile(u64::from_ne_bytes(*word));
                at = at.add(8);
            }
            for byte in tail {
                at.write_volatile(*byte);
                at = at.add(1);
            }
        }
    }

    pub fn read(&self, offset: usize, out: &mut [u8]) {
        assert!(offset.checked_add(out.len()).is_some_and(|end| end <= self.bytes));
        unsafe {
            let at = self.at.add(offset);
            if at.addr().is_multiple_of(8) {
                let (words, tail) = out.as_chunks_mut::<8>();
                let done = words.len() * 8;
                for (i, word) in words.iter_mut().enumerate() {
                    *word = at.cast::<u64>().add(i).read_volatile().to_ne_bytes();
                }
                for (i, byte) in tail.iter_mut().enumerate() {
                    *byte = at.add(done + i).read_volatile();
                }
            } else {
                for (i, byte) in out.iter_mut().enumerate() {
                    *byte = at.add(i).read_volatile();
                }
            }
        }
    }

    pub fn read_u16(&self, offset: usize) -> u16 {
        assert!(offset + 2 <= self.bytes && offset.is_multiple_of(2));
        u16::from_le(unsafe { self.at.add(offset).cast::<u16>().read_volatile() })
    }
}

/// Sorts page numbers and groups neighbours as (first page, count).
pub fn contiguous(pages: &mut [usize]) -> Vec<(usize, usize)> {
    pages.sort_unstable();
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for &page in pages.iter() {
        match runs.last_mut() {
            Some((first, count)) if *first + *count == page => *count += 1,
            _ => runs.push((page, 1)),
        }
    }
    runs
}

/// Picks enough of the given runs of pages for the radio, longest first, or
/// `None` if they are too broken up.
pub fn choose(mut runs: Vec<(usize, usize)>) -> Option<Vec<(usize, usize)>> {
    const NEEDED: usize = (8 << 20) / 4096;
    // Two descriptor rings, and the firmware's images.
    const RING: usize = (64 << 10) / 4096;
    const IMAGE: usize = (32 << 10) / 4096;
    runs.sort_by_key(|(_, length)| std::cmp::Reverse(*length));
    let mut pages = 0;
    runs.retain(|(_, length)| {
        let keep = pages < NEEDED;
        pages += if keep { *length } else { 0 };
        keep
    });
    let pieces = |size: usize| runs.iter().map(|(_, length)| length / size).sum::<usize>();
    (pages >= NEEDED && pieces(RING) >= 2 && pieces(IMAGE) >= 2 * (RING / IMAGE) + 52).then_some(runs)
}
