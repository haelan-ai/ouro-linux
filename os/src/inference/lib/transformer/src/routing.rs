// SPDX-License-Identifier: MPL-2.0

//! Schedule independent matrix products without moving their destinations.

/// Layout of the job table, from the widest groups to the singletons.
pub const WIDTHS: [usize; 4] = [8, 4, 2, 1];

/// Return the number of full groups of each width in [`WIDTHS`] order.
/// Only the sorted prefix can be combined further. The suffix retains
/// the smaller groups with their original output slots.
pub fn group_jobs(jobs: &mut [(u32, u32)]) -> [usize; 4] {
    let paired = 2 * pair_jobs(jobs);
    let fours = promote(&mut jobs[..paired], 4);
    let eights = promote(&mut jobs[..fours], 8);
    [
        eights / 8,
        (fours - eights) / 4,
        (paired - fours) / 2,
        jobs.len() - paired,
    ]
}

/// Bring pairs that address the same expert to the front. Each job carries
/// its original output slot. The suffix holds one job per odd-sized run.
pub fn pair_jobs(jobs: &mut [(u32, u32)]) -> usize {
    jobs.sort_unstable();
    promote(jobs, 2) / 2
}

/// The input is sorted by expert in groups of half the requested width.
/// The source and destination of each move start on group boundaries.
/// Swapping in forward order preserves whole displaced groups even
/// when the ranges overlap, without extra storage or a second sort.
fn promote(jobs: &mut [(u32, u32)], width: usize) -> usize {
    let (mut next, mut written) = (0, 0);
    while next < jobs.len() {
        let mut end = next + width / 2;
        while end < jobs.len() && crate::reuse::pair(jobs[next].0 as usize, jobs[end].0 as usize) {
            end += width / 2;
        }
        while next < end {
            let size = crate::reuse::group_size(end - next);
            if size < width {
                break;
            }
            if written != next {
                for i in 0..size {
                    jobs.swap(written + i, next + i);
                }
            }
            written += size;
            next += size;
        }
        next = end;
    }
    written
}

#[test]
fn fidelity_groups_cover_every_slot_with_the_largest_matching_widths() {
    fn check(sizes: &[usize]) {
        let mut jobs = Vec::new();
        for i in 0..sizes.iter().copied().max().unwrap_or_default() {
            for (expert, &n) in sizes.iter().enumerate().rev() {
                if i < n {
                    jobs.push((expert as u32, jobs.len() as u32));
                }
            }
        }
        let original = jobs.clone();
        let counts = group_jobs(&mut jobs);
        let mut rest = jobs.as_slice();
        for (width, count) in WIDTHS.into_iter().zip(counts) {
            let (current, tail) = rest.split_at(width * count);
            let mut seen = vec![0; sizes.len()];
            for group in current.chunks_exact(width) {
                assert!(group.iter().all(|j| j.0 == group[0].0));
                seen[group[0].0 as usize] += 1;
            }
            for (&n, actual) in sizes.iter().zip(seen) {
                assert_eq!(actual, if width == 8 { n / 8 } else { (n / width) % 2 });
            }
            rest = tail;
        }
        assert!(rest.is_empty());
        jobs.sort_unstable_by_key(|j| j.1);
        assert_eq!(jobs, original);
    }

    // Exercise all short tails, repeated full groups, and several
    // smaller groups displaced by a later run of eight.
    for a in 0..=17 {
        for b in 0..=65 {
            check(&[a, b]);
        }
    }
    check(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]);
}

#[test]
fn fidelity_pairs_preserve_all_expert_slots_and_leave_only_singletons() {
    // Exhaust all short schedules, including runs split by earlier singletons.
    for len in 0..=7 {
        for mut encoding in 0..3u32.pow(len) {
            let mut original = Vec::new();
            for slot in 0..len {
                original.push((encoding % 3, slot));
                encoding /= 3;
            }
            let mut jobs = original.clone();
            let pairs = pair_jobs(&mut jobs);
            let (paired, singles) = jobs.split_at(2 * pairs);
            assert!(paired.chunks_exact(2).all(|p| p[0].0 == p[1].0));
            for (i, &(expert, _)) in singles.iter().enumerate() {
                assert!(singles[..i].iter().all(|j| j.0 != expert));
            }
            jobs.sort_unstable_by_key(|j| j.1);
            assert_eq!(jobs, original);
        }
    }
}
