//! Файл: tests/size_quote_memory_642/order.rs
//! Что делает: решение 642 — сторож порядка шагов боевого пути: сцена теста (scene.rs) повторяет его своими шагами, поэтому
//! перестановку в самом пути её тесты не увидят. Порядок: отпечаток → котировка с копией пулов → enter (опора короба) → счёт
//! → settle → finish (разрешения, чаевые).
//! Кто вызывает: tests/size_quote_memory_642.rs.
//! От чего зависит: тексты src/venues/bsc_dex/{venue, quote/mod, quote/market_selection, quote/size_memory/mod}.rs.

/// Каждый шаг встречается в тексте один раз и в этом порядке.
fn ordered(src: &str, steps: &[&str]) {
    let at: Vec<usize> = steps
        .iter()
        .map(|s| {
            assert_eq!(src.matches(s).count(), 1, "«{s}» — ровно один раз");
            src.find(s).unwrap()
        })
        .collect();
    assert!(at.is_sorted(), "порядок шагов: {steps:?}");
}

#[test]
fn stamp_comes_before_the_copy_and_memory_wraps_the_count() {
    let venue = include_str!("../../src/venues/bsc_dex/venue.rs");
    assert!(venue.contains("size_memory::quote(&self.p, asset, side, qty)"));
    ordered(
        include_str!("../../src/venues/bsc_dex/quote/size_memory/mod.rs"),
        &["Stamp::take(&q", "q.quote(asset"],
    );
    // Копия пулов монеты — внутри Quoting::quote, перед выбором маршрута.
    ordered(
        include_str!("../../src/venues/bsc_dex/quote/mod.rs"),
        &[".by_pair(coin, usdt)", "self.market_routes(pick,input"],
    );
    ordered(
        include_str!("../../src/venues/bsc_dex/quote/market_selection.rs"),
        &[
            "v2_fallback::candidates(",
            "size_memory::enter(",
            "cpu::run(",
            "m.settle(",
            ".finish(q,",
        ],
    );
}
