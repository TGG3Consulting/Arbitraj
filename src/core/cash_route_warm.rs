//! Файл: core/cash_route_warm.rs
//! Что делает: решение 770 (Н1) — разрешения кошельков на валюты возврата читаются заранее, до первой сделки: котировка обмена на кошельке узел не ждёт
//! (cash_route_cost.rs), и без записи в общей памяти площадки первый расчёт счёл бы газ approve нужным. Одна маленькая котировка обмена по снимку пулов
//! заставляет площадку спросить разрешения фоном (venues/bsc_dex/wallet/allow_cache.rs quiet); спрошенное она помнит, повтор узел не трогает.
//! Списков валют нет — адресов нет, задача не запускается. Цена и ошибки не нужны: пулов ещё нет — повторит следующая пересборка справочника.
//! Кто вызывает: rebuild.rs — на каждой пересборке, отдельной задачей. От чего зависит: chain.rs (площадки DEX), intermediate.rs, ask.rs, настройки (счета строк маппинга).
//! Настройки: dex.intermediate_enabled, dex.intermediate_tokens [площадка DEX] — чтение.

use std::collections::BTreeSet;

use rust_decimal::Decimal;

use crate::core::types::{Asset, Cash, DexAccountId, Side, VenueId};
use crate::gateway::urgency::{self, Urgency};

use super::engine::{Core, rd};
use super::intermediate::{Intermediate, read};

/// Валюты возврата, которые может менять кошелёк площадки: из промежуточных монет её сети. Ошибок нет.
fn currencies(core: &Core, dex: &VenueId) -> Vec<Asset> {
    let Intermediate::On(list) = read(&core.inner.deps.settings, dex) else { return vec![] };
    let mine = |tag: &Option<_>| super::chain::dex_of(&core.inner.deps.settings, &super::chain::dexes(core), Option::as_ref(tag)).is_ok_and(|v| v == *dex);
    let known = rd(&core.inner.cash_addr).clone();
    let all = known.into_iter().filter(|((tag, _), a)| list.contains(a) && mine(tag));
    all.map(|((chain, ticker), a)| Asset { chain, ticker, contract: Some(a) }).collect()
}

/// Запускает прогрев отдельной задачей. Адресов других валют нет — ничего. Ошибок нет.
pub(super) fn kick(core: &Core) {
    if rd(&core.inner.cash_addr).is_empty() {
        return;
    }
    let core = core.clone();
    tokio::spawn(urgency::scope(Urgency::Background, async move { run(&core).await }));
}

/// Сам прогрев: площадка × её кошельки × валюты. Ошибок нет.
pub async fn run(core: &Core) {
    for dex in super::chain::dexes(core) {
        let all = currencies(core, &dex);
        if all.is_empty() {
            continue;
        }
        let wallets: BTreeSet<String> = core.inner.deps.settings.accounts().rows_at(&dex.0).into_iter().map(|(_, id)| id).collect();
        for id in wallets {
            let Ok(venue) = core.inner.deps.gw.get_as(&dex, Some(&DexAccountId(id))).await else { continue };
            for asset in &all {
                let door = super::ask::Ask::of_coin(venue.as_ref(), asset.clone(), &Cash::Base, None);
                if let Ok(view) = crate::gateway::quote_stage::memory_only(door.view(Side::Sell)).await {
                    let _ = view.price_own(Decimal::ONE).await;
                }
            }
        }
    }
}
