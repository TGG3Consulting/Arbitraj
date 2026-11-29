//! Файл: core/coin_account_fill.rs
//! Что делает: аудит rest_02, п. 0 (решение 416, шапка coin_account.rs) — пополняет карту «(биржа, сеть, адрес) → тикер
//! биржи» по собранному справочнику: остаток монеты на бирже один на тикер биржи, поэтому сделки одного тикера биржи в
//! разных сетях (BSC, Base, Ethereum …) — одна монета счёта (credit_lock, sell_turn, remain_others, credit_rest_park,
//! balance_sell_check, coin_counter_net). Берётся каждое присутствие монеты с адресом на площадке-бирже, кроме
//! присутствий без подтверждённого адреса сети (NoBscNetwork, NoContract), с конфликтом тикеров (TickerConflict —
//! выбрать тикер нельзя) и токена обёртки вместо нативной (NativeVsToken — другой актив). Сеть монеты — своя, у монеты
//! без сети — сеть по умолчанию процесса (coin_account::default_chain); не определена — монета пропускается (ключ
//! остаётся CoinKey::of, как раньше).
//! Запись в памяти — сразу (до публикации справочника, поэтому первая сделка нового справочника уже видит ключ);
//! в учёт ядра новые записи пишутся отдельной задачей (первый справочник бирж с тысячами монет не задерживает
//! пересборку); сбой записи — журнал core.coin_account (coin_account::save).
//! Кто вызывает: core/rebuild.rs (перед ticker_index::rebuild); тесты.
//! От чего зависит: coin_account.rs, registry.rs (CoinEntry, Exclusion), engine.rs (виды площадок), core/types.
//! Настройки: нет (сеть по умолчанию — dex.chain / dex.default_chain через coin_account::load).

use std::collections::HashSet;

use crate::core::types::{ChainId, VenueId};
use crate::gateway::contract::VenueKind;

use super::coin_account::{self, Entry};
use super::engine::{Core, rd};
use super::registry::{CoinEntry, Exclusion};

/// Что делает: записи карты по справочнику (чистая функция). Принимает: справочник, площадки-биржи, сеть монет без
/// сети. Возвращает: записи (биржа, сеть, адрес, тикер биржи) по порядку справочника. Ошибок нет.
pub fn entries(
    coins: &[CoinEntry],
    cex: &HashSet<VenueId>,
    default: Option<&ChainId>,
) -> Vec<Entry> {
    let mut out = Vec::new();
    for c in coins {
        let (Some(chain), Some(address)) = (c.asset.chain.as_ref().or(default), c.asset.contract)
        else {
            continue;
        };
        for p in c.presence.iter().filter(|p| cex.contains(&p.venue)) {
            let unsure = p.excluded.iter().any(|e| {
                matches!(
                    e,
                    Exclusion::NoBscNetwork
                        | Exclusion::NoContract
                        | Exclusion::TickerConflict(_)
                        | Exclusion::NativeVsToken(_)
                )
            });
            if unsure {
                continue;
            }
            out.push(Entry {
                venue: p.venue.clone(),
                chain: chain.clone(),
                address,
                ticker: p.ticker.clone(),
            });
        }
    }
    out
}

/// Что делает: пополняет карту по справочнику (шапка): в памяти — сразу, новые записи — в учёт ядра задачей.
/// Принимает: ядро, справочник. Ошибок нет.
pub fn fill(core: &Core, coins: &[CoinEntry]) {
    let cex: HashSet<VenueId> = rd(&core.inner.kinds)
        .iter()
        .filter(|(_, k)| *k == VenueKind::Cex)
        .map(|(v, _)| v.clone())
        .collect();
    let default = coin_account::default_chain();
    let fresh: Vec<Entry> = entries(coins, &cex, default.as_ref())
        .into_iter()
        .filter(|e| coin_account::remember(&e.venue, &e.chain, e.address, &e.ticker))
        .collect();
    if fresh.is_empty() {
        return;
    }
    let core = core.clone();
    tokio::spawn(async move {
        for e in &fresh {
            coin_account::save(&core, e).await;
        }
    });
}
