//! Файл: core/coins_view_cut.rs
//! Что делает: решение 507 — вырезка рынка для экрана «Монеты» (GET /api/coins, GET /api/coins/{address}). Под ОДНИМ
//! взятием чтения рынка копирует только то, что читает строка монеты (coins_view.rs row): проверки налогов монеты на
//! её DEX, индекс пар (монета × расчётная монета / промежуточные), сами пулы этих пар и их проверки крючков. Дальше
//! строки (настройки, pool_admission, json!) собираются без замка рынка — поток тика (tick.rs, wr(market) на каждое
//! событие) не ждёт сборку экрана. Одно взятие — снимок одного состояния: поля друг с другом согласованы.
//! Кто вызывает: core/coins_view.rs (Core::coins_json, Core::coin_json_in); tests/core_coins_view_cut_504.rs.
//! От чего зависит: market_state.rs (поля и pair_key), registry.rs (CoinEntry).
//! Настройки: нет (список пар — из входа, прочитан до замка).

use std::collections::HashMap;

use alloy_primitives::Address;

use crate::core::types::VenueId;

use super::market_state::{MarketState, pair_key};
use super::registry::CoinEntry;

/// Вырезка рынка под строки монет. Принимает: рынок (взятый на чтение вызывающим — одно взятие на всю вырезку),
/// монеты экрана, вторые токены пар по площадке DEX (расчётная монета первой, затем промежуточные — как в row).
/// Возвращает: MarketState только с coin_checks, pool_pairs, pools, pool_checks нужных пар; прочие поля пусты.
/// Строка монеты над вырезкой равна строке над полным рынком (tests/core_coins_view_cut_504.rs). Ошибок нет.
pub fn cut<'a>(
    m: &MarketState,
    coins: impl Iterator<Item = &'a CoinEntry>,
    others: &HashMap<VenueId, Vec<Address>>,
) -> MarketState {
    let mut out = MarketState::default();
    for c in coins {
        let Some(t) = c.asset.contract else {
            continue;
        };
        for p in c.presence.iter().filter(|p| p.info.is_none()) {
            let ck = (p.venue.clone(), t);
            if let Some(k) = m.coin_checks.get(&ck) {
                out.coin_checks.insert(ck, k.clone());
            }
            for other in others.get(&p.venue).into_iter().flatten() {
                let pk = pair_key(&p.venue, t, *other);
                if out.pool_pairs.contains_key(&pk) {
                    continue;
                }
                let Some(refs) = m.pool_pairs.get(&pk) else {
                    continue;
                };
                for r in refs {
                    let key = (p.venue.clone(), r.clone());
                    let Some(pl) = m.pools.get(&key) else {
                        continue;
                    };
                    // Проверка — по площадке самого пула (как market.pool_check(&pl.venue, …) в row).
                    let chk = (pl.venue.clone(), r.clone());
                    if let Some(pc) = m.pool_checks.get(&chk) {
                        out.pool_checks.insert(chk, pc.clone());
                    }
                    out.pools.insert(key, pl.clone());
                }
                // Клон множества сохраняет порядок обхода (тот же хешер и таблица) — порядок пулов в строке тот же.
                out.pool_pairs.insert(pk, refs.clone());
            }
        }
    }
    out
}
