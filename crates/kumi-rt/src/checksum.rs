//! SHA-256 for response bodies and build artifacts, by the processor's own instructions where it
//! has them (`ring`, which the TLS client brings along). The standalone build script still uses
//! the dependency-free implementation in `sha.rs`, and so does a server that would carry
//! `ring` for its entity tags alone: see [`of_body`].
use ring::digest::{Context, SHA256, digest};
#[cfg(kumi_split_cold)]
use std::sync::OnceLock;

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    digest(&SHA256, bytes).as_ref().try_into().expect("SHA-256 digest")
}

/// Incremental checksums can share a prefix without buffering their inputs.
#[derive(Clone)]
pub struct Sha256(Context);

impl Default for Sha256 {
    fn default() -> Self {
        Self(Context::new(&SHA256))
    }
}

impl Sha256 {
    pub fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }

    pub fn finish(self) -> [u8; 32] {
        self.0.finish().as_ref().try_into().expect("SHA-256 digest")
    }
}

/// The fast implementation, in a release whose `main` said that it carries it (`accelerate`).
#[cfg(kumi_split_cold)]
static FAST: OnceLock<fn(&[u8]) -> [u8; 32]> = OnceLock::new();

/// Called by the `main` of a release that has `ring` in it anyway (live pages, TLS). Naming
/// [`sha256`] here, and nowhere on the way of a request, is what lets the linker leave `ring`
/// out of every other app.
pub fn accelerate() {
    #[cfg(kumi_split_cold)]
    let _ = FAST.set(sha256);
}

/// The checksum of an answer's bytes, for its entity tag.
pub(crate) fn of_body(bytes: &[u8]) -> [u8; 32] {
    #[cfg(kumi_split_cold)]
    return FAST.get().map_or_else(|| crate::sha::sha256(bytes), |fast| fast(bytes));
    #[cfg(not(kumi_split_cold))]
    sha256(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_shot_and_forked_checksums_match_the_build_script() {
        let data = vec![0xa7; 128 * 1024];
        let mut prefix = Sha256::default();
        for n in 0..=130 {
            let expected = crate::sha::sha256(&data[..n]);
            assert_eq!(sha256(&data[..n]), expected);
            assert_eq!(prefix.clone().finish(), expected);
            prefix.update(&data[n..=n]);
        }
        let expected = crate::sha::sha256(&data);
        prefix.update(&data[131..]);
        assert_eq!(prefix.finish(), expected);
        assert_eq!(sha256(&data), expected);
    }
}
