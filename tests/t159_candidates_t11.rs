//! Файл: tests/t159_candidates_t11.rs
//! Что проверяет: Т11 (t159 рев.1) — прямые верха прибыли стороны DEX на ЗАПИСАННЫХ с сервера пулах живых кандидатов
//! (все пулы кандидата на одном блоке N): котировки бота не лучше ни одной прямой (tests/upper_common). Считает сам
//! тест; с расчётом бота (candidate.json — другой блок и суммы владельца) не сверяется и в репозиторий его не кладут.
//! Биржевая сторона записью не снимается (raw.book_frames не включаем): полный расчёт против верха и перебор участков —
//! на стаканах tests/data (core_size_upper_602.rs, core_size_cover_602.rs).
//!
//! Формат — tests/data/t159_cands/<сеть>/<номер>/:
//! - pools.json — `raw`: [{to, data, block, response}], eth_call к Multicall3 aggregate3 (запрос серверу, п. 3в);
//!   берутся пулы V2 (getReserves) и V3 (slot0, liquidity, tickSpacing, fee, tickBitmap, ticks), прочие виды тест
//!   печатает и пропускает;
//! - input.json — вход без сумм: {"coin", "cash", "mids": […], "decimals": {адрес: число}, "sizes": ["…"],
//!   "v2_fee_pips": {пул: пипсы}}.
//!
//! Кто вызывает: cargo test -- --ignored (записи пока нет).
//! От чего зависит: tests/route_common (окружение), tests/upper_common.

mod cands_common;
mod route_common;
mod upper_common;

use arb::core::types::Side;
use cands_common::load;
use upper_common::check_side;

#[tokio::test]
#[ignore = "нет записи: часть 2, п. 27"]
async fn recorded_candidates_quotes_never_beat_lines() {
    let mut n = 0;
    for net in std::fs::read_dir("tests/data/t159_cands").expect("запись сервера") {
        for dir in std::fs::read_dir(net.unwrap().path()).unwrap() {
            let dir = dir.unwrap().path();
            let (p, pair, sizes, pools) = load(&dir).await;
            for side in [Side::Sell, Side::Buy] {
                let (quotes, better, kinds) = check_side(&p, pair, side, &sizes).await;
                println!(
                    "{}: {side:?} пулы {pools:?} {kinds:?}, котировок {quotes}, теснее ρ {better}",
                    dir.display()
                );
                n += quotes;
            }
        }
    }
    assert!(n > 100, "котировок мало: {n}");
}
