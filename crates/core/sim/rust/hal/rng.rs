use std::hash::{BuildHasher, RandomState};

#[derive(Clone, Copy, Default, Debug)]
#[non_exhaustive]
pub struct Rng;

impl Rng {
    pub fn new() -> Self {
        Self
    }
    pub fn random(&self) -> u32 {
        // Every RandomState has its own keys, seeded by the computer.
        RandomState::new().hash_one(0u8) as u32
    }
    pub fn read(&self, buffer: &mut [u8]) {
        for part in buffer.chunks_mut(4) {
            part.copy_from_slice(&self.random().to_le_bytes()[..part.len()]);
        }
    }
}
