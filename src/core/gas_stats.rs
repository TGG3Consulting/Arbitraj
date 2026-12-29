//! Файл: core/gas_stats.rs
//! Что делает: статистика газа по монете (решение 36): попытки обмена на DEX, успехи, отмены, газ
//! впустую и всего (BNB), итог по монете (прибыль/убыток сделок минус газ впустую, USDT). Решение 236, дополнение:
//! газ неудачных обменов сделки биржа ↔ DEX входит в итог сделки (deal_gas.rs) — из итога монеты второй раз не
//! вычитается (record_tx_as); без сделки (продажа из «Балансов») — как раньше, только сюда. Хранится в учёте ядра (persist.rs).
//! Решение 563 (этап 3): цикл DEX ↔ DEX в процессе без включённых бирж — газ впустую курсом натива площадки DEX из
//! итога цикла (record_cycle_tx); с биржами — как раньше.
//! Кто вызывает: executor.rs и stuck.rs (после обмена или ошибки с транзакцией), ledger.rs (итог сделки).
//! От чего зависит: core/types, convert.rs (цена BNB), persist.rs, view.rs.
//! Настройки: нет.

use chrono::Utc;
use rust_decimal::Decimal;

use crate::core::types::{Unit, Asset, ChainTx, CoinGasStats, TxOutcome, VenueId};
use crate::gateway::contract::VenueKind;
use crate::storage::journal::Level;

use super::engine::{Core, lk, rd};
use super::view::CoreEvent;

/// Вид записи в учёте ядра.
const KIND: &str = "gas";

/// Пустая статистика монеты.
fn empty(asset: &Asset) -> CoinGasStats {
    CoinGasStats {
        asset: asset.clone(),
        attempts: 0,
        successes: 0,
        cancels: 0,
        gas_wasted_bnb: Decimal::ZERO,
        gas_total_bnb: Decimal::ZERO,
        result_usdt: Decimal::ZERO,
        updated_at: Utc::now(),
    }
}

/// Загружает статистику из учёта при запуске. Ошибка базы — в журнал.
pub async fn load(core: &Core) {
    match super::persist::load::<CoinGasStats>(&core.inner.deps.db, KIND).await {
        Ok(list) => {
            let mut g = lk(&core.inner.gas);
            for s in list {
                g.insert(s.asset.clone(), s);
            }
        }
        Err(e) => {
            core.inner
                .deps
                .log(
                    Level::Error,
                    "core.gas_stats",
                    None,
                    format!("Статистика газа не загружена: {e}"),
                    None,
                )
                .await
        }
    }
}

/// Сохраняет и публикует статистику монеты.
async fn store(core: &Core, s: CoinGasStats) {
    // Решение 487 (сети в id): у монеты другой сети — «…@сеть» (иначе её статистика затирала бы статистику BSC той же
    // монеты в базе); сеть по умолчанию — id прежний.
    let id = super::coin_key::rid(&s.asset);
    if let Err(e) = super::persist::save(&core.inner.deps.db, KIND, &id, &s).await {
        core.inner
            .deps
            .log(
                Level::Error,
                "core.gas_stats",
                None,
                format!("Статистика газа не сохранена: {e}"),
                None,
            )
            .await;
    }
    core.inner.live.send(CoreEvent::GasStats(s));
}

/// Обмен на DEX отправлен: транзакция в сети (из TradeResult.chain или GatewayError.tx).
/// Принимает: ядро, монету, транзакцию. Газ отката — впустую, переводится в USDT по живому BNB.
pub async fn record_tx(core: &Core, asset: &Asset, tx: &ChainTx) {
    record_tx_as(core, asset, tx, false).await
}

/// Как record_tx; in_deal = true — газ впустую уже идёт в затраты сделки (решение 236, дополнение: core/deal_gas.rs), а
/// итог сделки — в итог монеты (record_result): из итога монеты он второй раз не вычитается (попытки, газ впустую и
/// всего — считаются как раньше). Принимает: ядро, монету, транзакцию, в сделке ли газ. Ошибок нет.
pub async fn record_tx_as(core: &Core, asset: &Asset, tx: &ChainTx, in_deal: bool) {
    // Решение 770: газ — в валюте сети монеты по K биржи, где взята цена. Списка валют нет — без K, как раньше.
    let unit = if in_deal { None } else { super::cash_rate::unit_of(core, asset) };
    record_inner(core, asset, tx, in_deal, None, unit.as_ref()).await
}

/// Решение 563 (этап 3): транзакция цикла DEX ↔ DEX — как record_tx; если в процессе нет ни одной включённой биржи
/// (экземпляр только DEX ↔ DEX: стаканов нет), газ впустую оценивается курсом натива площадки DEX из итога цикла
/// (`bnb_usdt` адаптера по пулам). При любой включённой бирже — прежний курс по стакану (convert::bnb_price).
/// Принимает: ядро, монету, транзакцию, курс натива цикла. Ошибок нет.
pub async fn record_cycle_tx(core: &Core, asset: &Asset, tx: &ChainTx, bnb_usdt: Decimal) {
    let cex: Vec<VenueId> = rd(&core.inner.kinds)
        .iter()
        .filter(|(_, k)| *k == VenueKind::Cex)
        .map(|(v, _)| v.clone())
        .collect();
    let no_cex = !cex.iter().any(|v| super::registry_sync::enabled(core, v));
    let rate = (no_cex && bnb_usdt > Decimal::ZERO).then_some(bnb_usdt);
    // Решение 770 (К19): круг считается без K и при заданном списке валют — как раньше.
    record_inner(core, asset, tx, false, rate, None).await
}

/// Тело record_tx_as; `dex_rate` — курс натива площадки DEX (только без бирж). Ошибок нет.
async fn record_inner(core: &Core, asset: &Asset, tx: &ChainTx, in_deal: bool, dex_rate: Option<Decimal>, unit: Option<&Unit>) {
    // Газ отмены (не попавшая транзакция отменена тем же nonce) потрачен впустую, как газ отката.
    let cancel = tx.cancel_gas_bnb.unwrap_or_default();
    let gas = tx.gas_bnb.unwrap_or_default() + cancel;
    let wasted = tx.outcome == TxOutcome::Reverted || !cancel.is_zero();
    let wasted_usd = if let Some(r) = dex_rate.filter(|_| wasted && !in_deal) {
        Some(r * gas)
    } else if wasted && !in_deal && !gas.is_zero() {
        let cex: Vec<VenueId> = rd(&core.inner.kinds)
            .iter()
            .filter(|(_, k)| *k == VenueKind::Cex)
            .map(|(v, _)| v.clone())
            .collect();
        // Решение 416: тикер газа — dex.gas_ticker (не задана — цены нет, как без стакана). Решение 430: сети монеты.
        match super::gas_ticker::of_asset(core, asset) {
            Ok(g) => super::convert::bnb_price(&core.inner.deps, &cex, &g, gas, unit)
                .await
                .map(|p| p * gas)
                .ok(),
            Err(_) => None,
        }
    } else {
        None
    };
    let s = {
        let mut g = lk(&core.inner.gas);
        let s = g.entry(asset.clone()).or_insert_with(|| empty(asset));
        s.attempts += 1;
        match tx.outcome {
            TxOutcome::Included => s.successes += 1,
            TxOutcome::Pending => {}
            _ => s.cancels += 1,
        }
        s.gas_total_bnb += gas;
        if wasted {
            s.gas_wasted_bnb += gas;
            s.result_usdt -= wasted_usd.unwrap_or_default();
        }
        s.updated_at = Utc::now();
        s.clone()
    };
    if wasted && !in_deal && wasted_usd.is_none() {
        core.inner
            .deps
            .log(
                Level::Warn,
                "core.gas_stats",
                None,
                // Аудит 28.11.2026: тикер газа площадки сети монеты (dex.gas_ticker), а не всегда BNB.
                match super::gas_ticker::of_asset(core, asset) {
                    Ok(g) => format!(
                        "{}: газ впустую {gas} {g} не переведён в USDT — нет живой цены {g}",
                        asset.ticker
                    ),
                    Err(e) => format!(
                        "{}: газ впустую {gas} не переведён в USDT — тикер газа неизвестен: {e}",
                        asset.ticker
                    ),
                },
                None,
            )
            .await;
    }
    store(core, s).await;
}

/// Итог закрытой сделки по монете (прибыль или убыток, USDT). Ошибок нет.
pub async fn record_result(core: &Core, asset: &Asset, usd: Decimal) {
    let s = {
        let mut g = lk(&core.inner.gas);
        let s = g.entry(asset.clone()).or_insert_with(|| empty(asset));
        s.result_usdt += usd;
        s.updated_at = Utc::now();
        s.clone()
    };
    store(core, s).await;
}

impl Core {
    /// Статистика газа по всем монетам (экран «Статистика газа», GET /api/gas-stats).
    pub fn gas_stats(&self) -> Vec<CoinGasStats> {
        lk(&self.inner.gas).values().cloned().collect()
    }
}
