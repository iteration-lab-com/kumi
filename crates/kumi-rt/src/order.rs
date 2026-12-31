//! The order of the server's own lists.

/// Put pairs of a measure (a time, a count) and an index in order, the smallest first.
///
/// It is one function that every such list goes through, because the library's sort is some
/// 5 KB of the program again for each type and each comparison it is used with. None of these
/// lists is sorted often enough for its own copy to be worth that.
#[inline(never)]
pub(crate) fn pairs(list: &mut [(u64, usize)]) {
    list.sort_unstable();
}
