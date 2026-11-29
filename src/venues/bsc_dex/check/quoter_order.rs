//! Файл: venues/bsc_dex/check/quoter_order.rs
//! Что делает: порядок сверки пулов с квотером в одном проходе цикла (check/quoter_cycle.rs) — общее правило для всех
//! сетей и всех видов пулов (задача settle-base-quoter, 29.11.2026):
//! 1) сначала пулы, у которых хоть одна сторона ещё без итога сверки (никогда не сверялась, решение 73), потом пулы,
//!    обе стороны которых уже имеют итог (плановая перепроверка раз в dex.quoter_check_s);
//! 2) внутри каждой группы — по рангу пути (задача settle-base-verify, ranks): сначала пулы курса промежуточной монеты
//!    (WETH–USDC, WBNB–USDT — без них у монет с пулами к промежуточной нет ни пути, ни суммы сверки, quote/rate.rs),
//!    затем самый глубокий пул каждой пары «монета — встречный токен» (монета–WETH, монета–USDC: первый путь монеты),
//!    затем остальные;
//! 3) внутри ранга — глубже первыми: по наибольшей глубине стороны в полосе цены (pools/depth_book.rs, кэш, без
//!    обращения к узлу); глубину не посчитать — в конец.
//!
//! Монеты реестра — только с направлениями и промежуточные (pools/market.rs retain), поэтому отдельного отбора «монета с
//! направлением» нет.
//!
//! Зачем: сверка идёт по одному пулу (каждый — голова H, полное чтение пула на H и квотер, класс очереди узла
//! Background, node/queue.rs), а порядок реестра случайный. Живой бот Base 29.11.2026 (запуск 10:41, /api/coins
//! ~11:10): глубоких сторон 1 118, без итога 876; граф-роутер держит на пару только dex.route_max_pools_per_edge самых
//! глубоких пулов (pools/graph.rs), и все они упирались в «сторона пула ещё не сверена с квотером». Полный проход
//! раньше шёл в порядке реестра: уже сверенные пулы перепроверялись раньше никогда не сверенных, а мелкие — раньше
//! глубоких. Порядок не меняет ни одного вердикта и ни одного правила допуска — только очередь.
//! Кто вызывает: check/quoter_cycle.rs.
//! От чего зависит: pools/listen.rs (Pools), pools/registry.rs (entry — без копии записи), pools/depth_book.rs (prep,
//! depth_prep), check/state.rs (pool_arc), tokens.rs.
//! Настройки: нет своих; через pools/depth_book.rs — dex.depth_band_pct, dex.min_pool_liquidity_usd,
//! dex.depth_hysteresis_pct (не заданы — глубины нет, порядок внутри группы — как в списке).

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use alloy_primitives::Address;
use rust_decimal::Decimal;

use crate::core::types::PoolRef;

use super::super::pools::depth_book::Book;
use super::super::pools::listen::Pools;

/// Ключ порядка пула: (обе стороны уже с итогом, ранг пути, глубина со знаком «больше — раньше»). Меньше — раньше.
type Key = (bool, u8, Reverse<Decimal>);

/// Строка пула для ранжирования: монета, встречный токен, глубина, обе стороны с итогом.
pub struct Row {
    pub coin: Address,
    pub counter: Address,
    pub depth: Decimal,
    pub done: bool,
}

/// Ранги пути (чистая, задача settle-base-verify): 0 — пул курса промежуточной монеты (встречный токен — расчётная
/// монета, а монета пула сама встречный токен других пулов: WETH–USDC, WBNB–USDT); 1 — самый глубокий пул каждой пары
/// «монета — встречный токен» (монета–WETH, монета–USDC; равные — первый в списке); 2 — остальные. Принимает: строки,
/// расчётную монету. Возвращает: ранг каждой строки. Ошибок нет.
pub fn ranks(rows: &[Row], quote: Option<Address>) -> Vec<u8> {
    let counters: HashSet<Address> = rows
        .iter()
        .map(|x| x.counter)
        .filter(|c| Some(*c) != quote)
        .collect();
    let mut top: HashMap<(Address, Address), usize> = HashMap::new();
    for (i, x) in rows.iter().enumerate() {
        let k = (x.coin, x.counter);
        match top.get(&k) {
            Some(&j) if rows[j].depth >= x.depth => {}
            _ => {
                top.insert(k, i);
            }
        }
    }
    rows.iter()
        .enumerate()
        .map(|(i, x)| {
            if Some(x.counter) == quote && counters.contains(&x.coin) {
                0
            } else if top.get(&(x.coin, x.counter)) == Some(&i) {
                1
            } else {
                2
            }
        })
        .collect()
}

/// Упорядочивает пулы для прохода сверки (см. шапку). Сортировка устойчивая: при равных ключах — порядок `refs`.
/// Принимает: пулы, список ссылок. Возвращает: тот же набор в порядке сверки. Ошибок нет.
pub fn order(p: &Pools, refs: Vec<PoolRef>) -> Vec<PoolRef> {
    // Знаки расчётной монеты и подготовка глубины — один раз на проход. Нет — только по наличию итога.
    let quote = p.tokens.usdt(&p.ctx).ok();
    let dec = quote.and_then(|u| p.tokens.decimals_known(u));
    let prep = dec.and_then(|_| Book::prep(&p.ctx, &p.tokens).ok());
    let rows: Vec<Row> = refs
        .iter()
        .map(|r| {
            let facts = p.checks.pool_arc(r);
            let done = facts.quoter.buy.is_some() && facts.quoter.sell.is_some();
            let e = p.reg.entry(r);
            let depth = match (dec, prep.as_ref(), e.as_ref()) {
                (Some(d), Some(pr), Some(e)) => p
                    .reg
                    .depth()
                    .depth_prep(&p.ctx, &p.reg, &p.tokens, e, d, pr)
                    .map_or(Decimal::ZERO, |x| x.band.buy.max(x.band.sell)),
                _ => Decimal::ZERO,
            };
            let (coin, counter) = e.map_or((Address::ZERO, Address::ZERO), |e| (e.coin, e.usdt));
            Row {
                coin,
                counter,
                depth,
                done,
            }
        })
        .collect();
    let rank = ranks(&rows, quote);
    let mut keyed: Vec<(Key, PoolRef)> = refs
        .into_iter()
        .zip(rows.iter().zip(rank))
        .map(|(r, (x, k))| ((x.done, k, Reverse(x.depth)), r))
        .collect();
    keyed.sort_by_key(|x| x.0);
    keyed.into_iter().map(|(_, r)| r).collect()
}
