// SPDX-License-Identifier: MPL-2.0

//! Scheduling decisions shared by decoders that preserve ordered products.
//! The fidelity target extracts these functions for the Lean checks.

/// Count a partial tile of sixteen inputs once, even when adding 15
/// to the number of jobs would overflow.
pub fn tiles(jobs: usize) -> usize {
    if jobs == 0 { 0 } else { (jobs - 1) / 16 + 1 }
}

/// Both jobs must address the same matrix in the current expert table.
pub fn pair(first: usize, second: usize) -> bool {
    first == second
}

/// Largest full group in a run of jobs for one expert. A run with a
/// short tail splits into smaller groups without padding the input.
pub fn group_size(remaining: usize) -> usize {
    if remaining >= 8 {
        8
    } else if remaining >= 4 {
        4
    } else if remaining >= 2 {
        2
    } else {
        remaining
    }
}

/// Eight rows and four blocks of 32 columns occupy 544 bytes. Every
/// such tile inherits the first tile's 32-byte alignment.
pub fn tiled(rows: usize, columns: usize, offset: usize) -> bool {
    let row_tail = rows % 8;
    let column_tail = columns % 128;
    let misalignment = offset % 32;
    rows > 0 && columns > 0 && row_tail == 0 && column_tail == 0 && misalignment == 0
}

/// A Q8 tile contains eight scales and eight 32-byte payloads. The
/// ordered product takes two adjacent tiles for its even and odd banks.
pub fn q8_tiled(rows: usize, columns: usize, offset: usize) -> bool {
    let row_tail = rows % 8;
    let column_tail = columns % 64;
    let misalignment = offset % 16;
    rows > 0 && columns > 0 && row_tail == 0 && column_tail == 0 && misalignment == 0
}

/// Each batch block owns a packed stripe. Admission checks whole stripes.
pub fn q8_stripes(rows: usize) -> usize {
    rows / 8
}

/// Exclusive end of a matrix result in a shared output buffer, in f32
/// elements. Check the remaining space before either product or sum.
pub fn output_end(start: usize, rows: usize, jobs: usize, capacity: usize) -> Option<usize> {
    if rows == 0 || jobs == 0 || start > capacity || rows > (capacity - start) / jobs {
        return None;
    }
    Some(start + rows * jobs)
}

/// Interleave the two half-blocks in four-byte units. Each lane loads
/// one adjacent pair of words for its eight signed products.
pub fn q8_payload(i: usize) -> usize {
    (i / 4 % 4) * 8 + (i / 16) * 4 + i % 4
}

/// Byte within one tile, with the 32 codes in paired order after the
/// row's two scale bytes. The eight scales lead the tile.
pub fn q8_byte(row: usize, byte: usize) -> usize {
    if byte < 2 {
        row * 2 + byte
    } else {
        16 + row * 32 + (byte - 2)
    }
}

/// Within a group borrowing one immutable batch, the input can stay in
/// place if its row stride and its encoding both stay the same.
pub fn same_input(
    previous_f32: bool,
    next_f32: bool,
    previous_columns: usize,
    next_columns: usize,
) -> bool {
    previous_f32 == next_f32 && previous_columns == next_columns
}

/// The caller compares the saved token IDs with this seat's retained prefix.
pub fn rewind(saved: usize, retained: usize, same_tokens: bool) -> bool {
    saved != 0 && saved <= retained && same_tokens
}

/// Keep all existing reservations intact, including on a budget miss.
pub fn fits(required: usize, reserved: usize, available: usize) -> bool {
    reserved <= available && required <= available - reserved
}

/// Largest prefix containing only complete groups of four independent values.
pub fn lanes(len: usize) -> usize {
    len / 4 * 4
}

/// An update consumes at least one step and fits the reserved sequence buffers.
pub fn causal_batch(tokens: usize, capacity: usize) -> bool {
    tokens > 0 && tokens <= capacity
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fidelity_output_ranges_fit_exactly_without_overlap_or_overflow() {
        let max = usize::MAX;
        for start in [0, 1, 12, max / 2, max - 1, max] {
            for rows in [0, 1, 2, 8, max / 2, max] {
                for jobs in [0, 1, 3, 16, 64, max] {
                    let end = rows
                        .checked_mul(jobs)
                        .filter(|&len| len > 0)
                        .and_then(|len| start.checked_add(len));
                    for capacity in [0, 1, 128, max - 1, max] {
                        assert_eq!(
                            output_end(start, rows, jobs, capacity),
                            end.filter(|&n| n <= capacity)
                        );
                    }
                }
            }
        }
        let mut start = 0;
        for rows in [8, 24, 72] {
            let end = output_end(start, rows, 16, 1664).unwrap();
            assert_eq!(end - start, rows * 16);
            start = end;
        }
        assert_eq!(start, 1664);
        assert_eq!(output_end(start, 1, 1, 1664), None);

        for rows in [1, 8, 4096, max / 2] {
            let mid = output_end(0, rows, 1, 2 * rows).unwrap();
            assert_eq!(mid, rows);
            assert_eq!(output_end(mid, rows, 1, 2 * rows), Some(2 * rows));
            assert_eq!(output_end(mid, rows, 1, 2 * rows - 1), None);
        }
        assert_eq!(output_end(max / 2 + 1, max / 2 + 1, 1, max), None);
    }

    #[test]
    fn fidelity_packed_batches_write_each_real_result_once() {
        for rows in [8, 16, 24, 72] {
            for jobs in 8..=64 {
                let mut written = vec![false; jobs * rows];
                for stripe in 0..q8_stripes(rows) {
                    for tile in 0..tiles(jobs) {
                        for thread in 0..128 {
                            let lane = thread % 32;
                            if lane >= 16 || lane % 4 != 0 {
                                continue;
                            }
                            for r in 0..2 {
                                let row = 8 * stripe + 2 * (thread / 32) + r;
                                for i in 0..4 {
                                    let job = 16 * tile + lane / 4 + 4 * i;
                                    if job < jobs {
                                        let cell = &mut written[job * rows + row];
                                        assert!(!*cell);
                                        *cell = true;
                                    }
                                }
                            }
                        }
                    }
                }
                assert!(written.into_iter().all(|cell| cell));
            }
        }
    }

    #[test]
    fn fidelity_vector_prefix_and_causal_capacity_include_exact_fits() {
        for n in (0..=65).chain(usize::MAX - 3..=usize::MAX) {
            assert_eq!(lanes(n), n - n % 4);
            assert_eq!(causal_batch(n, 64), (1..=64).contains(&n));
            assert_eq!(causal_batch(n, n), n != 0);
            assert!(!causal_batch(n, n.saturating_sub(1)));
        }
    }

    #[test]
    fn fidelity_expert_groups_take_the_largest_full_width() {
        for n in (0..=256).chain([usize::MAX]) {
            let expected = [0, 1, 2, 4, 8].into_iter().rev().find(|&w| w <= n);
            assert_eq!(Some(group_size(n)), expected);
        }
    }

    #[test]
    fn fidelity_q8_tiles_preserve_every_byte_and_lane() {
        for offset in 0..48 {
            assert_eq!(q8_tiled(8, 64, offset), offset % 16 == 0);
        }
        for (rows, columns) in [(0, 64), (8, 0), (7, 128), (9, 128), (8, 96), (8, 160)] {
            assert!(!q8_tiled(rows, columns, 0));
        }
        let mut touched = [false; 272];
        for row in 0..8 {
            for byte in 0..34 {
                let paired = if byte < 2 {
                    byte
                } else {
                    let i = q8_payload(byte - 2);
                    assert_eq!(i / 8, crate::product::lanes::group(byte - 2));
                    assert_eq!(i % 8, (byte - 2) % 4 + (byte - 2) / 16 * 4);
                    i + 2
                };
                let index = q8_byte(row, paired);
                assert!(!touched[index]);
                touched[index] = true;
            }
        }
        assert!(touched.into_iter().all(|v| v));
    }

    #[test]
    fn fidelity_expert_tiles_require_whole_rows_and_aligned_payloads() {
        for offset in 0..64 {
            assert_eq!(tiled(8, 128, offset), offset == 0 || offset == 32);
        }
        assert!(tiled(24, 256, 32));
        assert!(tiled(usize::MAX - 7, usize::MAX - 127, usize::MAX - 31));
        for (rows, columns) in [(0, 128), (8, 0), (7, 128), (9, 128), (8, 96), (8, 160)] {
            assert!(!tiled(rows, columns, 0));
        }
    }

    #[test]
    fn fidelity_tiles_cover_each_job_once_including_the_partial_tile() {
        for jobs in 0..=65 {
            let mut writes = vec![0; jobs];
            for tile in 0..tiles(jobs) {
                for lane in (0..32).step_by(4) {
                    for job in [16 * tile + lane / 4, 16 * tile + lane / 4 + 8] {
                        if job < jobs {
                            writes[job] += 1;
                        }
                    }
                }
            }
            assert_eq!(writes, vec![1; jobs]);
            assert_eq!(tiles(jobs), jobs.div_ceil(16));
        }
        assert_eq!(tiles(usize::MAX), usize::MAX.div_ceil(16));
    }

    #[test]
    fn fidelity_reuse_requires_compatible_weights_inputs_and_history() {
        assert!(pair(5, 5));
        assert!(!pair(5, 6));
        for floats in [false, true] {
            assert!(same_input(floats, floats, 32, 32));
            assert!(!same_input(floats, !floats, 32, 32));
            assert!(!same_input(floats, floats, 32, 64));
        }
        assert!(rewind(64, 64, true));
        assert!(rewind(64, 65, true));
        assert!(!rewind(64, 63, true));
        assert!(!rewind(64, 65, false));
        assert!(!rewind(0, 65, true));
        assert!(fits(1, usize::MAX - 1, usize::MAX));
        assert!(!fits(1, usize::MAX, usize::MAX));
        assert!(!fits(0, usize::MAX, 0));
    }
}
