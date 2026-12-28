//! What can be done to several places on the timeline at once: move, copy, reverse, hold,
//! delete. The same for drawings, masks and keyframes of motion, so all of them behave
//! alike. Lists are in time order, and no two entries share a frame.

use crate::anim::MAX_FRAMES;

/// Something that starts on a frame.
pub trait Timed: Clone {
    fn id(&self) -> u32;
    fn at(&self) -> u32;
    fn set_at(&mut self, f: u32);
    /// The same content as an entry of its own.
    fn renewed(&self, at: u32) -> Self;
}

fn sort<T: Timed>(v: &mut [T]) {
    v.sort_by_key(|k| k.at());
}

/// How many frames entry `i` stays; the last one stays to the end of the animation.
pub fn hold<T: Timed>(v: &[T], i: usize, end: u32) -> u32 {
    match v.get(i + 1) {
        Some(n) => n.at() - v[i].at(),
        None => (end + 1).saturating_sub(v[i].at()).max(1),
    }
}

/// How far a move by `d` really goes, so nothing leaves the timeline.
pub fn limit(d: i32, places: impl Iterator<Item = u32>) -> i32 {
    let (lo, hi) = places.fold((u32::MAX, 0), |(a, b), f| (a.min(f), b.max(f)));
    if lo == u32::MAX { 0 } else { d.clamp(-(lo as i32), MAX_FRAMES as i32 - hi as i32) }
}

/// Moves the picked entries. One that stands in the way takes a place that became free, so
/// nothing is lost and a single entry trades places.
pub fn shift<T: Timed>(v: &mut [T], sel: &[u32], d: i32) {
    let from: Vec<u32> = v.iter().filter(|k| sel.contains(&k.id())).map(|k| k.at()).collect();
    let to: Vec<u32> = from.iter().map(|f| f.saturating_add_signed(d)).collect();
    let mut free = from.iter().filter(|f| !to.contains(f)).copied();
    for k in v.iter_mut() {
        if sel.contains(&k.id()) {
            k.set_at(k.at().saturating_add_signed(d));
        } else if to.contains(&k.at()) {
            if let Some(f) = free.next() {
                k.set_at(f);
            }
        }
    }
    sort(v);
}

/// How far the first picked entry and everything after it can move by `d`: left up to the
/// entry before. The places are ids and frames.
pub fn limit_rest(places: &[(u32, u32)], sel: &[u32], d: i32) -> i32 {
    let Some(i) = places.iter().position(|k| sel.contains(&k.0)) else { return d };
    let least = i.checked_sub(1).map_or(0, |p| places[p].1 + 1);
    let last = places.last().map_or(0, |k| k.1);
    d.clamp(least as i32 - places[i].1 as i32, MAX_FRAMES as i32 - last as i32)
}

/// Moves the first picked entry and everything after it, `d` from `limit_rest`.
pub fn shift_rest<T: Timed>(v: &mut [T], sel: &[u32], d: i32) {
    let i = v.iter().position(|k| sel.contains(&k.id())).unwrap_or(v.len());
    v[i..].iter_mut().for_each(|k| k.set_at(k.at().saturating_add_signed(d)));
}

/// Puts new entries in; those on the same frames give way. Returns the ids of the new ones.
pub fn put<T: Timed>(v: &mut Vec<T>, new: Vec<T>) -> Vec<u32> {
    let ids = new.iter().map(|k| k.id()).collect();
    v.retain(|k| new.iter().all(|n| n.at() != k.at()));
    v.extend(new);
    sort(v);
    ids
}

/// Copies of the picked entries, `d` frames away.
pub fn copies<T: Timed>(v: &[T], sel: &[u32], d: i32) -> Vec<T> {
    v.iter().filter(|k| sel.contains(&k.id())).map(|k| k.renewed(k.at().saturating_add_signed(d))).collect()
}

/// Turns the order round. Entries side by side take along how long they stay; with others
/// in between, the picked ones only trade places among themselves.
pub fn reverse<T: Timed>(v: &mut [T], sel: &[u32], end: u32) {
    let at: Vec<usize> = (0..v.len()).filter(|&i| sel.contains(&v[i].id())).collect();
    let (Some(&a), Some(&b)) = (at.first(), at.last()) else { return };
    if b - a + 1 == at.len() {
        let mut f = v[a].at();
        let holds: Vec<u32> = (a..=b).map(|i| hold(v, i, end)).collect();
        v[a..=b].reverse();
        for (k, n) in v[a..=b].iter_mut().zip(holds.iter().rev()) {
            k.set_at(f);
            f += n;
        }
    } else {
        let places: Vec<u32> = at.iter().map(|&i| v[i].at()).collect();
        for (&i, &f) in at.iter().zip(places.iter().rev()) {
            v[i].set_at(f);
        }
        sort(v);
    }
}

/// Sets how long each picked entry stays, from how long it stays now; later ones move
/// along. Returns by how many frames the whole grew. Stops where the timeline ends.
pub fn set_hold<T: Timed>(v: &mut [T], sel: &[u32], end: u32, want: impl Fn(u32) -> u32) -> i32 {
    let mut all = 0;
    for i in 0..v.len() {
        if !sel.contains(&v[i].id()) {
            continue;
        }
        let now = hold(v, i, (end as i32 + all) as u32);
        let last = v.last().map_or(0, |k| k.at()).max((end as i32 + all) as u32);
        let d = (want(now).clamp(1, MAX_FRAMES + 1) as i32 - now as i32).min(MAX_FRAMES as i32 - last as i32);
        for k in &mut v[i + 1..] {
            k.set_at(k.at().saturating_add_signed(d));
        }
        all += d;
    }
    all
}

/// Takes the picked entries out. With `pull` the later ones close the gap and the number
/// of frames that went is returned, otherwise the entry before stays longer.
pub fn delete<T: Timed>(v: &mut Vec<T>, sel: &[u32], pull: bool, end: u32) -> u32 {
    let (mut gone, mut i, mut end) = (0, 0, end);
    while i < v.len() {
        if !sel.contains(&v[i].id()) {
            i += 1;
            continue;
        }
        let n = hold(v, i, end);
        v.remove(i);
        if pull {
            v[i..].iter_mut().for_each(|k| k.set_at(k.at() - n));
            gone += n;
            end = end.saturating_sub(n);
        }
    }
    gone
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone)]
    struct K(u32, u32);

    impl Timed for K {
        fn id(&self) -> u32 {
            self.0
        }
        fn at(&self) -> u32 {
            self.1
        }
        fn set_at(&mut self, f: u32) {
            self.1 = f;
        }
        fn renewed(&self, at: u32) -> Self {
            K(self.0 + 100, at)
        }
    }

    /// Ids 1, 2, 3... on these frames.
    fn keys(at: &[u32]) -> Vec<K> {
        at.iter().enumerate().map(|(i, &f)| K(i as u32 + 1, f)).collect()
    }

    fn all(v: &[K]) -> Vec<(u32, u32)> {
        v.iter().map(|k| (k.0, k.1)).collect()
    }

    #[test]
    fn moving_loses_nothing() {
        let mut v = keys(&[0, 2, 4, 7]);
        shift(&mut v, &[1], 2);
        assert_eq!(all(&v), [(2, 0), (1, 2), (3, 4), (4, 7)]);
        let mut v = keys(&[0, 1, 2, 3]);
        shift(&mut v, &[1, 2], 2);
        assert_eq!(all(&v), [(3, 0), (4, 1), (1, 2), (2, 3)]);
        // Overlapping itself: 1 goes where 2 was.
        let mut v = keys(&[0, 1, 2, 5]);
        shift(&mut v, &[1, 2], 1);
        assert_eq!(all(&v), [(3, 0), (1, 1), (2, 2), (4, 5)]);
        // Whatever is moved, no two end up on one frame.
        for d in -4..9 {
            for bits in 1u32..64 {
                let mut v = keys(&[4, 5, 6, 8, 9, 12]);
                let sel: Vec<u32> = (1..=6).filter(|i| bits >> (i - 1) & 1 == 1).collect();
                shift(&mut v, &sel, d);
                assert!(v.windows(2).all(|w| w[0].1 < w[1].1) && v.len() == 6, "{bits:b} by {d}");
            }
        }
        assert_eq!((limit(-5, [3, 9].into_iter()), limit(4, [3, 9].into_iter()), limit(9, [MAX_FRAMES - 2].into_iter())), (-3, 4, 2));
    }

    #[test]
    fn the_rest_moves_along() {
        let mut v = keys(&[0, 2, 4, 7]);
        assert_eq!(limit_rest(&all(&v), &[2], 3), 3);
        shift_rest(&mut v, &[2], 3);
        assert_eq!(all(&v), [(1, 0), (2, 5), (3, 7), (4, 10)]);
        assert_eq!(limit_rest(&all(&v), &[2], -9), -4);
        shift_rest(&mut v, &[2], -4);
        assert_eq!(all(&v), [(1, 0), (2, 1), (3, 3), (4, 6)]);
    }

    #[test]
    fn copies_replace_what_is_there() {
        let mut v = keys(&[0, 2, 4]);
        let new = copies(&v, &[1, 2], 2);
        assert_eq!(put(&mut v, new), [101, 102]);
        assert_eq!(all(&v), [(1, 0), (101, 2), (102, 4)]);
    }

    #[test]
    fn reversing_keeps_the_length() {
        let mut v = keys(&[0, 2, 3, 7]);
        reverse(&mut v, &[1, 2, 3], 9);
        assert_eq!(all(&v), [(3, 0), (2, 4), (1, 5), (4, 7)]);
        // The last one stays to the end.
        let mut v = keys(&[0, 2]);
        reverse(&mut v, &[1, 2], 9);
        assert_eq!(all(&v), [(2, 0), (1, 8)]);
        let mut v = keys(&[0, 2, 3, 7]);
        reverse(&mut v, &[1, 4], 9);
        assert_eq!(all(&v), [(4, 0), (2, 2), (3, 3), (1, 7)]);
    }

    #[test]
    fn holds_and_gaps() {
        let mut v = keys(&[0, 1, 2]);
        assert_eq!(set_hold(&mut v, &[1, 2, 3], 2, |_| 2), 3);
        assert_eq!(all(&v), [(1, 0), (2, 2), (3, 4)]);
        assert_eq!(set_hold(&mut v, &[2], 5, |n| n - 1), -1);
        assert_eq!(all(&v), [(1, 0), (2, 2), (3, 3)]);
        assert_eq!(set_hold(&mut v, &[1], MAX_FRAMES, |n| n + 5), 0);
        let mut v = keys(&[0, 2, 3, 7]);
        assert_eq!(delete(&mut v, &[1, 3], true, 9), 6);
        assert_eq!(all(&v), [(2, 0), (4, 1)]);
        let mut v = keys(&[0, 2, 3, 7]);
        assert_eq!(delete(&mut v, &[2, 3], false, 9), 0);
        assert_eq!(all(&v), [(1, 0), (4, 7)]);
    }
}
