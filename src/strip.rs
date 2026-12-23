// Лента миниатюр вдоль низа окна: кэш уменьшенных копий соседних картинок папки (с потолком по памяти),
// какие клетки видны и что из них ещё не готово. Декодирование — в отдельной нити (app.rs).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::path::PathBuf;

/// сторона миниатюры, точек
pub const TH: i32 = 64;
/// клетка ленты: миниатюра и поля
pub const CELL: i32 = TH + 8;
/// потолок памяти кэша миниатюр, байт
pub const BUDGET: usize = 16 << 20;
/// сколько клеток за краем видимого готовим заранее
pub const AHEAD: usize = 4;

struct Slot<T> {
    val: T,
    bytes: usize,
    stamp: Cell<u64>,
}

/// кэш с вытеснением давно не нужного; потолок — в байтах
pub struct Cache<K: Eq + Hash + Clone, T> {
    map: HashMap<K, Slot<T>>,
    pending: HashSet<K>,
    bytes: usize,
    budget: usize,
    clock: Cell<u64>,
}

impl<K: Eq + Hash + Clone, T> Cache<K, T> {
    pub fn new(budget: usize) -> Self {
        Cache { map: HashMap::new(), pending: HashSet::new(), bytes: 0, budget, clock: Cell::new(0) }
    }
    fn tick(&self) -> u64 {
        self.clock.set(self.clock.get() + 1);
        self.clock.get()
    }
    /// взять (и отметить как нужное сейчас)
    pub fn get(&self, k: &K) -> Option<&T> {
        self.map.get(k).map(|s| {
            s.stamp.set(self.tick());
            &s.val
        })
    }
    #[cfg(test)]
    pub fn has(&self, k: &K) -> bool {
        self.map.contains_key(k)
    }
    pub fn is_pending(&self, k: &K) -> bool {
        self.pending.contains(k)
    }
    /// заявка отправлена: true, если её ещё не было и картинки нет
    pub fn request(&mut self, k: &K) -> bool {
        if self.map.contains_key(k) || self.pending.contains(k) {
            return false;
        }
        self.pending.insert(k.clone());
        true
    }
    /// готово (или не вышло: val = None — запоминаем, чтобы не просить снова, но места не занимаем)
    pub fn done(&mut self, k: K, val: Option<(T, usize)>) {
        self.pending.remove(&k);
        let Some((val, bytes)) = val else { return };
        if bytes > self.budget {
            return;
        }
        if let Some(old) = self.map.remove(&k) {
            self.bytes -= old.bytes;
        }
        let stamp = Cell::new(self.tick());
        self.map.insert(k.clone(), Slot { val, bytes, stamp });
        self.bytes += bytes;
        while self.bytes > self.budget {
            // вытесняем самое давнее, кроме только что положенного
            let Some(old) = self.map.iter().filter(|(x, _)| **x != k).min_by_key(|(_, s)| s.stamp.get()).map(|(x, _)| x.clone()) else { break };
            if let Some(s) = self.map.remove(&old) {
                self.bytes -= s.bytes;
            }
        }
    }
    /// заявки, которые уже не нужны (листали дальше), снимаем
    pub fn forget_pending(&mut self, keep: &[K]) {
        self.pending.retain(|k| keep.contains(k));
    }
    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }
}

/// какие номера показывает лента шириной `w` вокруг текущего `idx` из `n`: подряд, без зацикливания
pub fn visible(idx: usize, n: usize, w: i32) -> std::ops::Range<usize> {
    if n == 0 {
        return 0..0;
    }
    let fit = (((w - 24) / CELL).max(1) as usize).min(n);
    let start = idx.saturating_sub(fit / 2).min(n - fit);
    start..start + fit
}

/// что готовить: видимые и ещё немного по краям; видимые первыми, ближние к текущей — раньше
pub fn to_prepare(idx: usize, n: usize, w: i32) -> Vec<usize> {
    let vis = visible(idx, n, w);
    let lo = vis.start.saturating_sub(AHEAD);
    let hi = (vis.end + AHEAD).min(n);
    let mut v: Vec<usize> = (lo..hi).collect();
    v.sort_by_key(|&i| (!vis.contains(&i), i.abs_diff(idx)));
    v
}

pub fn paths_of(list: &[PathBuf], ids: &[usize]) -> Vec<PathBuf> {
    ids.iter().filter_map(|&i| list.get(i).cloned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cache_never_goes_over_its_budget_and_drops_the_least_recently_used() {
        let mut c: Cache<u32, u32> = Cache::new(100);
        for k in 0..3 {
            assert!(c.request(&k));
            c.done(k, Some((k, 40)));
        }
        // 3 × 40 > 100: нулевая вытеснена
        assert!(!c.has(&0) && c.has(&1) && c.has(&2));
        assert!(c.bytes() <= 100);
        // 1 понадобилась — теперь самая давняя 2
        assert_eq!(c.get(&1), Some(&1));
        c.done(3, Some((3, 40)));
        assert!(c.has(&1) && !c.has(&2) && c.has(&3), "the touched one survives");
        assert_eq!(c.len(), 2);
        assert_eq!(c.bytes(), 80);
    }

    #[test]
    fn a_picture_bigger_than_the_whole_budget_is_not_kept_and_replacing_does_not_double_count() {
        let mut c: Cache<&str, u8> = Cache::new(50);
        c.done("big", Some((1, 51)));
        assert!(!c.has(&"big") && c.bytes() == 0);
        c.done("a", Some((1, 30)));
        c.done("a", Some((2, 20)));
        assert_eq!((c.bytes(), c.len(), c.get(&"a").copied()), (20, 1, Some(2)));
    }

    #[test]
    fn requests_are_made_once_and_failures_do_not_block_a_retry_forever() {
        let mut c: Cache<u8, u8> = Cache::new(10);
        assert!(c.request(&1));
        assert!(!c.request(&1), "already asked");
        assert!(c.is_pending(&1));
        c.done(1, None);
        assert!(!c.is_pending(&1) && !c.has(&1));
        assert!(c.request(&1), "after a failure it may be asked again");
        c.done(1, Some((9, 5)));
        assert!(!c.request(&1), "ready: no need");
        assert!(c.request(&2));
        c.forget_pending(&[]);
        assert!(!c.is_pending(&2));
    }

    #[test]
    fn the_strip_shows_a_window_around_the_current_picture_without_wrapping() {
        // ширина на 10 клеток: (w - 24) / 72
        let w = 24 + 10 * CELL;
        assert_eq!(visible(0, 100, w), 0..10);
        assert_eq!(visible(50, 100, w), 45..55);
        assert_eq!(visible(99, 100, w), 90..100);
        assert_eq!(visible(1, 3, w), 0..3, "fewer pictures than room");
        assert_eq!(visible(0, 0, w), 0..0);
        assert_eq!(visible(5, 20, 10), 5..6, "a tiny window still shows the current one");
    }

    #[test]
    fn preparing_starts_with_the_visible_ones_nearest_the_current_and_stays_in_range() {
        let w = 24 + 4 * CELL;
        let p = to_prepare(10, 30, w);
        assert_eq!(p[0], 10);
        let vis = visible(10, 30, w);
        assert!(p[..vis.len()].iter().all(|i| vis.contains(i)), "visible come first: {p:?}");
        assert_eq!(p.len(), vis.len() + 2 * AHEAD);
        assert!(p.iter().all(|&i| i < 30));
        let edge = to_prepare(0, 5, w);
        assert!(edge.iter().all(|&i| i < 5) && edge.len() == 5);
    }
}
