//! Bit-plane to SIMD-blocked layout repacking.
//!
//! Converts bit-plane packed codes into a layout optimised for SIMD scoring:
//! - x86: FAISS-style perm0-interleaved for AVX2 cross-lane compatibility
//! - ARM: Sequential layout for NEON

use crate::BLOCK;

// ─── Core decode helper ───────────────────────────────────────────────────────

/// Decode a single nibble-byte for vector `vec_idx`, group `g` from the
/// bit-plane `packed_codes` layout.
///
/// Used by the streaming repack path to avoid materialising the full
/// `n_vectors × n_byte_groups` intermediate that the original two-step
/// approach required.
#[inline(always)]
fn decode_group_byte(
    packed_codes: &[u8],
    vec_idx: usize,
    g: usize,
    bits: usize,
    bytes_per_plane: usize,
    bytes_per_row: usize,
    codes_per_byte: usize,
) -> u8 {
    let dim_start = g * codes_per_byte;
    let mut byte_val = 0u8;
    for c in 0..codes_per_byte {
        let j = dim_start + c;
        let byte_in_plane = j / 8;
        let bit_in_byte = 7 - (j % 8);
        let mask = 1u8 << bit_in_byte;

        let mut code = 0u8;
        for p in 0..bits {
            let plane_byte =
                packed_codes[vec_idx * bytes_per_row + p * bytes_per_plane + byte_in_plane];
            if plane_byte & mask != 0 {
                code |= 1 << p;
            }
        }

        let shift = if bits == 3 {
            (codes_per_byte - 1 - c) * 4
        } else {
            (codes_per_byte - 1 - c) * bits
        };
        byte_val |= code << shift;
    }
    byte_val
}

// ─── Public API ───────────────────────────────────────────────────────────────

/// Repack bit-plane codes into SIMD-blocked layout.
///
/// This is the **streaming** version: it processes one 32-vector block at a
/// time, keeping the working buffer at just `BLOCK × n_byte_groups` bytes
/// (~12 KB for 768-dim 4-bit) instead of allocating the full
/// `n_vectors × n_byte_groups` intermediate (~19 MB for 50K vectors).
///
/// The resulting `blocked` layout is byte-for-byte identical to the original
/// two-step approach, so search latency is unaffected.
///
/// Returns `(blocked_codes, n_blocks)`.
pub fn repack(
    packed_codes: &[u8],
    n_vectors: usize,
    bits: usize,
    dim: usize,
) -> (Vec<u8>, usize) {
    let bytes_per_plane = dim / 8;
    let codes_per_byte = 8 / bits;
    let n_byte_groups = dim / codes_per_byte;
    let n_blocks = (n_vectors + BLOCK - 1) / BLOCK;
    let blocked_size = n_blocks * n_byte_groups * BLOCK;
    let bytes_per_row = bits * bytes_per_plane;

    let perm0: [usize; 16] = [0, 8, 1, 9, 2, 10, 3, 11, 4, 12, 5, 13, 6, 14, 7, 15];

    let blocked = repack_streaming(
        packed_codes,
        n_vectors,
        n_blocks,
        n_byte_groups,
        blocked_size,
        bytes_per_row,
        bytes_per_plane,
        bits,
        codes_per_byte,
        &perm0,
    );

    (blocked, n_blocks)
}

// ─── x86_64: FAISS perm0-interleaved layout ──────────────────────────────────

#[cfg(target_arch = "x86_64")]
fn repack_streaming(
    packed_codes: &[u8],
    n: usize,
    n_blocks: usize,
    n_byte_groups: usize,
    blocked_size: usize,
    bytes_per_row: usize,
    bytes_per_plane: usize,
    bits: usize,
    codes_per_byte: usize,
    perm0: &[usize; 16],
) -> Vec<u8> {
    let mut blocked = vec![0u8; blocked_size];

    // Per-block working buffer: decode 32 vectors × n_byte_groups at a time.
    // For 768-dim 4-bit this is 32 × 384 = 12 KB — negligible.
    let mut block_codes = vec![vec![0u8; n_byte_groups]; BLOCK];

    for block_idx in 0..n_blocks {
        let base_vec = block_idx * BLOCK;

        // Decode this block's 32 vectors from bit-plane layout
        for lane in 0..BLOCK {
            let vi = base_vec + lane;
            if vi >= n {
                // Pad with zeros for the last partial block
                for g in 0..n_byte_groups {
                    block_codes[lane][g] = 0;
                }
                continue;
            }
            for g in 0..n_byte_groups {
                block_codes[lane][g] = decode_group_byte(
                    packed_codes, vi, g, bits, bytes_per_plane, bytes_per_row, codes_per_byte,
                );
            }
        }

        // Pack into FAISS perm0-interleaved layout
        for g in 0..n_byte_groups {
            let out_offset = (block_idx * n_byte_groups + g) * BLOCK;
            for j in 0..16 {
                let va = perm0[j];
                let vb = perm0[j] + 16;
                let ba = block_codes[va][g];
                let bb = block_codes[vb][g];
                blocked[out_offset + j] = (ba >> 4) | ((bb >> 4) << 4);
                blocked[out_offset + 16 + j] = (ba & 0x0F) | ((bb & 0x0F) << 4);
            }
        }
    }

    blocked
}

// ─── ARM / other: sequential layout ─────────────────────────────────────────

#[cfg(not(target_arch = "x86_64"))]
fn repack_streaming(
    packed_codes: &[u8],
    n: usize,
    n_blocks: usize,
    n_byte_groups: usize,
    blocked_size: usize,
    bytes_per_row: usize,
    bytes_per_plane: usize,
    bits: usize,
    codes_per_byte: usize,
    _perm0: &[usize; 16],
) -> Vec<u8> {
    let mut blocked = vec![0u8; blocked_size];

    // Per-block working buffer: 32 × n_byte_groups bytes.
    let mut block_codes = vec![vec![0u8; n_byte_groups]; BLOCK];

    for block_idx in 0..n_blocks {
        let base_vec = block_idx * BLOCK;

        // Decode this block's vectors from bit-plane layout
        for lane in 0..BLOCK {
            let vi = base_vec + lane;
            if vi >= n {
                for g in 0..n_byte_groups {
                    block_codes[lane][g] = 0;
                }
                continue;
            }
            for g in 0..n_byte_groups {
                block_codes[lane][g] = decode_group_byte(
                    packed_codes, vi, g, bits, bytes_per_plane, bytes_per_row, codes_per_byte,
                );
            }
        }

        // Sequential layout: vectors in order, one byte per group
        for g in 0..n_byte_groups {
            let out_offset = (block_idx * n_byte_groups + g) * BLOCK;
            for lane in 0..BLOCK {
                let vi = base_vec + lane;
                blocked[out_offset + lane] = if vi < n { block_codes[lane][g] } else { 0 };
            }
        }
    }

    blocked
}

// ─── Decode helpers for the x86 scalar fallback ──────────────────────────────

/// Inverse of the `perm0` permutation used by the x86 `repack_streaming`:
/// `INV_PERM0[lane] == j` such that `perm0[j] == lane`, for `lane` in 0..16.
// Used by the x86 scalar fallback and by the round-trip test on every arch.
#[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
pub(crate) const INV_PERM0: [usize; 16] =
    [0, 2, 4, 6, 8, 10, 12, 14, 1, 3, 5, 7, 9, 11, 13, 15];

/// Reconstruct the *sequential* code byte for vector `lane` (0..32) of a
/// block group from the x86 `perm0`-interleaved hi/lo-nibble layout that the
/// x86 [`repack_streaming`] produces. `group_off` is the byte offset of the group
/// within `blocked` (i.e. `block_offset + g * BLOCK`).
///
/// The x86 SIMD kernels read that interleaved layout natively, but the scalar
/// fallback ([`crate::search::score_query_into_heap`]) decodes one sequential
/// byte per vector. Without this de-interleave the scalar path — taken on
/// pre-AVX2 x86 / VMs without AVX2 — read the wrong bytes and returned
/// silently-wrong top-k results (issue #106). The returned byte is identical
/// to what the non-x86 sequential layout stores directly: high nibble = the
/// vector's "hi" code, low nibble = its "lo" code.
#[inline]
#[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
pub(crate) fn deinterleave_x86_code_byte(blocked: &[u8], group_off: usize, lane: usize) -> u8 {
    let j = INV_PERM0[lane & 15];
    let hi_plane = blocked[group_off + j]; // byte holding hi-nibbles of two vectors
    let lo_plane = blocked[group_off + 16 + j]; // byte holding lo-nibbles
    let (hi, lo) = if lane < 16 {
        (hi_plane & 0x0F, lo_plane & 0x0F)
    } else {
        (hi_plane >> 4, lo_plane >> 4)
    };
    (hi << 4) | lo
}

#[cfg(test)]
mod tests {
    use super::{deinterleave_x86_code_byte, BLOCK};

    /// Pack one 32-vector block exactly as the x86 `repack_streaming` does,
    /// then verify `deinterleave_x86_code_byte` recovers each vector's
    /// sequential code byte. This validates the issue-#106 scalar-fallback
    /// fix on every architecture (including ARM, where the x86 search path
    /// can't run) by exercising the layout math directly.
    #[test]
    fn deinterleave_x86_recovers_sequential_code_bytes() {
        let n_byte_groups = 5usize;
        // Deterministic pseudo-random code bytes for 32 vectors.
        let mut codes_flat = vec![vec![0u8; n_byte_groups]; BLOCK];
        let mut s = 0x1234_5678u32;
        for v in 0..BLOCK {
            for g in 0..n_byte_groups {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                codes_flat[v][g] = (s >> 24) as u8;
            }
        }

        let perm0: [usize; 16] = [0, 8, 1, 9, 2, 10, 3, 11, 4, 12, 5, 13, 6, 14, 7, 15];
        let mut blocked = vec![0u8; n_byte_groups * BLOCK];
        for g in 0..n_byte_groups {
            let out_offset = g * BLOCK;
            for j in 0..16 {
                let ba = codes_flat[perm0[j]][g];
                let bb = codes_flat[perm0[j] + 16][g];
                blocked[out_offset + j] = (ba >> 4) | ((bb >> 4) << 4);
                blocked[out_offset + 16 + j] = (ba & 0x0F) | ((bb & 0x0F) << 4);
            }
        }

        for g in 0..n_byte_groups {
            for lane in 0..BLOCK {
                assert_eq!(
                    deinterleave_x86_code_byte(&blocked, g * BLOCK, lane),
                    codes_flat[lane][g],
                    "mismatch at lane {lane}, group {g}",
                );
            }
        }
    }

    /// Verify that repack + deinterleave round-trips correctly for a
    /// multi-block realistic scenario using the streaming repack path.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn streaming_repack_roundtrips_on_x86() {
        use super::{decode_group_byte, repack};

        let dim = 64usize;
        let bits = 4usize;
        let n = 70usize; // spans 3 blocks (ceil(70/32)=3)
        let bytes_per_plane = dim / 8;
        let codes_per_byte = 8 / bits;
        let n_byte_groups = dim / codes_per_byte;
        let bytes_per_row = bits * bytes_per_plane;

        // Synthetic packed_codes: deterministic pseudo-random content
        let packed_len = n * bytes_per_row;
        let mut packed = vec![0u8; packed_len];
        let mut s = 0xDEADBEEFu32;
        for b in &mut packed {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *b = (s >> 24) as u8;
        }

        let (blocked, _) = repack(&packed, n, bits, dim);

        // Verify: for every vector and every group, deinterleave recovers
        // the original sequential code byte.
        let n_blocks = (n + BLOCK - 1) / BLOCK;
        for block_idx in 0..n_blocks {
            for g in 0..n_byte_groups {
                let group_off = (block_idx * n_byte_groups + g) * BLOCK;
                for lane in 0..BLOCK {
                    let vi = block_idx * BLOCK + lane;
                    if vi >= n { continue; }
                    let expected = decode_group_byte(
                        &packed, vi, g, bits, bytes_per_plane, bytes_per_row, codes_per_byte,
                    );
                    let got = deinterleave_x86_code_byte(&blocked, group_off, lane);
                    assert_eq!(got, expected, "vi={vi}, g={g}");
                }
            }
        }
    }
}
