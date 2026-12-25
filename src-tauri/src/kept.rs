//! How much of what Vixen catches it keeps: the newest mails or webhooks, up to a number the
//! user picks in Settings and up to a number of bytes in all.

/// How many of the newest to keep, given each one's `sizes` in bytes, newest first: at most
/// `limit`, and no more than `max_bytes` together. The newest stays whatever its size.
pub fn newest(sizes: impl Iterator<Item = usize>, limit: usize, max_bytes: usize) -> usize {
    let mut total: usize = 0;
    sizes
        .take(limit.max(1))
        .take_while(|size| {
            let first = total == 0;
            // One without a body counts too, or a second one would pass for the newest.
            total = total.saturating_add((*size).max(1));
            first || total <= max_bytes
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_are_kept_up_to_the_number_and_the_bytes_and_always_one() {
        let sizes = [10, 0, 30, 5];
        let keeps = |limit, max_bytes| newest(sizes.into_iter(), limit, max_bytes);
        assert_eq!((keeps(10, 1000), keeps(3, 1000), keeps(10, 41), keeps(10, 40)), (4, 3, 3, 2));
        assert_eq!((keeps(0, 1000), keeps(10, 1)), (1, 1), "never none");
        assert_eq!(newest(std::iter::empty(), 10, 10), 0);
    }
}
