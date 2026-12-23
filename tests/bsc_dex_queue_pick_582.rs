//! Файл: tests/bsc_dex_queue_pick_582.rs
//! Что делает: решение 582, тест T1 — эквивалентность выбора очереди узла. Копия прежнего обхода (queue.rs и
//! queue_demand.rs на 2eb9826af: iter().find, min_by_key по всем ждущим ниже Trade, any) против нового
//! (node/queue_pick.rs: range по BTreeSet, старейший среди первых классов ниже Trade) на 10⁴ детерминированных рядах:
//! ждущие разных классов, grace, доли фона и сверки, права долей, last_starve, окно спроса с числами спроса и выдачи.
//! Совпадать должны выбор следующего ждущего и права долей после учёта выдачи. Данных площадок нет — только очередь
//! (проверено только тестами: следов очереди до 582 нет).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::node::{queue, queue_pick, queue_demand}, arb::gateway::urgency.
//! Числа рядов — генератор с постоянным зерном, не настройки системы.

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use arb::gateway::urgency::Urgency as C;
use arb::venues::bsc_dex::node::queue::Shares;
use arb::venues::bsc_dex::node::queue_demand::{CLASSES, Window, idx};
use arb::venues::bsc_dex::node::queue_pick::{Key, Line};
use tokio::time::Instant;

/// Линейный конгруэнтный генератор (постоянное зерно — ряды одни и те же на каждом прогоне).
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) % n.max(1)
    }
}

/// Прежний first_of / first (перебор).
fn old_first(w: &BTreeSet<Key>, c: C) -> Option<Key> {
    w.iter().find(|(k, _)| *k == c).copied()
}

/// Прежний предохранитель (queue.rs:156-181 на 2eb9826af).
fn old_guarded(l: &Line, now: Instant) -> Option<Key> {
    if let Some(g) = l.shares.grace
        && l.last_starve.is_none_or(|t| now.saturating_duration_since(t) >= g)
    {
        let starved = l
            .waiting
            .iter()
            .filter(|(c, _)| *c != C::Trade)
            .min_by_key(|(_, n)| *n)
            .filter(|(_, n)| l.arrived.get(n).is_some_and(|t| now.saturating_duration_since(*t) >= g));
        if let Some(k) = starved {
            return Some(*k);
        }
    }
    None
}

/// Прежний выбор по спросу (queue_demand.rs:99-122 на 2eb9826af).
fn old_pick(win: &Window, w: &BTreeSet<Key>, sh: &Shares) -> Option<Key> {
    if let Some(k) = old_first(w, C::Trade) {
        return Some(k);
    }
    let total: f64 = win.given.iter().sum();
    for (c, pct) in [(C::Background, sh.background), (C::Verify, sh.verify)] {
        if pct > 0.0
            && win.given[idx(c)] < pct / 100.0 * total
            && let Some(k) = old_first(w, c)
        {
            return Some(k);
        }
    }
    if let Some(k) = old_first(w, C::Check) {
        return Some(k);
    }
    [C::Quote, C::Background, C::Verify]
        .into_iter()
        .filter_map(|c| old_first(w, c).map(|k| (k, win.given[idx(c)] / win.demand[idx(c)].max(f64::MIN_POSITIVE))))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(k, _)| k)
}

/// Прежний выбор целиком (queue.rs chosen + by_credit на 2eb9826af).
fn old_chosen(l: &Line, now: Instant) -> Option<Key> {
    if let Some(k) = old_guarded(l, now) {
        return Some(k);
    }
    if l.win.span.is_some() {
        return old_pick(&l.win, &l.waiting, &l.shares);
    }
    if l.shares.grace.is_some()
        && let Some(k) = old_first(&l.waiting, C::Trade)
    {
        return Some(k);
    }
    if l.credit >= 1.0
        && let Some(k) = old_first(&l.waiting, C::Background)
    {
        return Some(k);
    }
    if l.credit_v >= 1.0
        && let Some(k) = old_first(&l.waiting, C::Verify)
    {
        return Some(k);
    }
    l.waiting.first().copied()
}

/// Прежний учёт долей (queue.rs account на 2eb9826af). Возвращает: (право фона, право сверки).
fn old_account(l: &Line, given: C) -> (f64, f64) {
    let gain = |s: f64| if s >= 100.0 { 1.0 } else { s / (100.0 - s) };
    let (mut cr, mut cv) = (l.credit, l.credit_v);
    if l.shares.grace.is_some() && given == C::Trade {
        return (cr, cv);
    }
    let waits = |c: C| l.waiting.iter().any(|(k, _)| *k == c);
    if given == C::Background {
        cr = (cr - 1.0).max(0.0);
    } else if l.shares.background > 0.0 && waits(C::Background) {
        cr += gain(l.shares.background);
    }
    if given == C::Verify {
        cv = (cv - 1.0).max(0.0);
    } else if l.shares.verify > 0.0 && waits(C::Verify) {
        cv += gain(l.shares.verify);
    }
    (cr, cv)
}

/// Один детерминированный ряд: ждущие, доли, предохранитель, окно. Принимает: генератор, сейчас.
fn row(r: &mut Lcg, now: Instant) -> Line {
    let base = now - Duration::from_millis(5_000);
    let mut waiting = BTreeSet::new();
    let mut arrived = HashMap::new();
    let mut seq = r.next(1_000);
    for _ in 0..r.next(40) {
        seq += 1 + r.next(3);
        let c = CLASSES[r.next(5) as usize];
        waiting.insert((c, seq));
        // Приход растёт с номером (как в очереди): номер × 4 мс от базы, не позже сейчас.
        arrived.insert(seq, (base + Duration::from_millis(seq * 4)).min(now));
    }
    let grace = [None, Some(Duration::from_millis(200)), Some(Duration::from_millis(1_000))][r.next(3) as usize];
    let shares = Shares {
        background: [0.0, 25.0, 50.0, 100.0][r.next(4) as usize],
        verify: [0.0, 10.0, 30.0][r.next(3) as usize],
        grace,
    };
    let last_starve = [None, Some(now - Duration::from_millis(r.next(1_500)))][r.next(2) as usize];
    let mut win = Window::default();
    win.set_span([None, Some(Duration::from_millis(2_000))][r.next(2) as usize], now);
    win.demand = std::array::from_fn(|_| r.next(500) as f64);
    win.given = std::array::from_fn(|_| r.next(500) as f64);
    Line {
        waiting,
        arrived,
        last_starve,
        shares,
        win,
        credit: [0.0, 0.5, 1.0, 2.5][r.next(4) as usize],
        credit_v: [0.0, 0.9, 1.0][r.next(3) as usize],
    }
}

/// T1: выбор и учёт долей — побайтно прежние на 10⁴ рядах.
#[tokio::test]
async fn choice_equals_previous_walk_on_10k_rows() {
    let now = Instant::now() + Duration::from_secs(10);
    let mut r = Lcg(582);
    let mut nonempty = 0;
    for i in 0..10_000 {
        let mut l = row(&mut r, now);
        assert_eq!(l.chosen(now), old_chosen(&l, now), "ряд {i}: выбор разошёлся");
        nonempty += usize::from(!l.waiting.is_empty());
        let given = CLASSES[r.next(5) as usize];
        let want = old_account(&l, given);
        l.account(given);
        assert_eq!((l.credit, l.credit_v), want, "ряд {i}: права долей разошлись");
    }
    assert!(nonempty > 9_000, "рядов с ждущими слишком мало: {nonempty}");
}
