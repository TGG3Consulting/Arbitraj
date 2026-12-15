//! Файл: core/queue_gas.rs
//! Что делает: решение 497 (E2, spec-Q §3.3; spec-T §3.4) — события газа кошелька DEX по застреванию очереди:
//! gas.buy_needed — в событии WalletQueue stall.gas_short появился (None → Some): на кошельке есть / нужно монеты газа,
//! nonce, операция, на какую попытку, кнопки «Купить газ: <биржа>» (spec-T Б, core/gas_buy.rs); gas.funded — исчез
//! (Some → None): отмена после пополнения подписана, очередь продолжает сама; с биржей, хешем вывода и суммой USDT,
//! если газ куплен ботом (gas_buy::take_credited), иначе «пополнено вручную». Адрес кошелька в текст не пишется. Память прошлого gas_short —
//! по (площадка, кошелёк), на процесс.
//! Кто вызывает: core/queue_notify.rs (каждое событие WalletQueue).
//! От чего зависит: core/types (WalletQueue, GasShort), notify (через deps), core/gas_ticker.rs.
//! Настройки: notify.event.* (gas.buy_needed, gas.funded).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use alloy_primitives::U256;
use rust_decimal::Decimal;

use crate::core::types::send_stall::wei_to_gwei;
use crate::core::types::{AttemptKind, GasShort, WalletQueue, WalletQueueState};

use super::engine::Core;

/// Прошлый gas_short кошелька.
static PREV: LazyLock<Mutex<HashMap<(String, String), GasShort>>> = LazyLock::new(Default::default);

/// wei → монета газа (/10^18). Ошибок нет: не помещается — «?».
fn coin(wei: U256) -> String {
    wei_to_gwei(wei).map_or_else(|| "?".into(), |g| (g / Decimal::from(1_000_000_000u64)).normalize().to_string())
}

/// Решение 497 (spec-T Б, экран «Кошельки DEX»): кошельки с нехваткой газа сейчас — (площадка DEX, кошелёк, есть,
/// нужно, монета газа). Ошибок нет.
pub fn shortages(core: &Core) -> Vec<(String, String, Decimal, Decimal, String)> {
    let m = PREV.lock().unwrap_or_else(|p| p.into_inner());
    let g9 = Decimal::from(1_000_000_000u64);
    m.iter()
        .map(|((v, w), g)| {
            let c = |x| wei_to_gwei(x).map(|y| y / g9).unwrap_or_default();
            let t = super::gas_ticker::for_venue(core, &crate::core::types::VenueId(v.clone())).unwrap_or_default();
            (v.clone(), w.clone(), c(g.have_wei), c(g.need_wei), t)
        })
        .collect()
}

/// Решение 497 (spec-T Б): биржи кнопки «Купить газ» кошелька (для экрана). Ошибок нет.
pub fn buy_venues(core: &Core, wallet: &str) -> Vec<String> {
    buttons(core, "", wallet).into_iter().filter_map(|a| a.data.split('.').nth(1).map(str::to_string)).collect()
}

/// Решение 497 (spec-T Б): сколько монеты газа нужно кошельку по последней нехватке (для предупреждения «придёт
/// меньше нужного»). Принимает: площадку DEX, кошелёк. Возвращает: нужно (монета газа); None — нехватки нет.
pub fn need_of(dex: &str, wallet: &str) -> Option<Decimal> {
    let m = PREV.lock().unwrap_or_else(|p| p.into_inner());
    let g = m.get(&(dex.to_string(), wallet.to_string()))?;
    wei_to_gwei(g.need_wei).map(|x| x / Decimal::from(1_000_000_000u64))
}

/// Что делает: смена gas_short (см. шапку). Принимает: ядро, событие, имя кошелька. Ошибок нет.
pub async fn on_event(core: &Core, q: &WalletQueue, name: &str) {
    let key = (q.venue.0.clone(), q.account.as_ref().map(|a| a.0.clone()).unwrap_or_default());
    let now = q.stall.as_ref().and_then(|s| s.gas_short.clone());
    let free = matches!(q.state, WalletQueueState::Free);
    let prev = {
        let mut m = PREV.lock().unwrap_or_else(|p| p.into_inner());
        match &now {
            Some(g) => m.insert(key, g.clone()),
            // Событие со stall без нехватки или свобода — нехватка снята; прочие события память не трогают.
            None if q.stall.is_some() || free => m.remove(&key),
            None => return,
        }
    };
    let ticker = super::gas_ticker::for_venue(core, &q.venue).unwrap_or_default();
    let wallet = q.account.as_ref().map(|a| a.0.clone());
    let (code, text, acts) = match (&prev, &now, &q.stall) {
        // Доделка шага 9: нехватка появилась или изменились цифры (пришло меньше нужного) — снова gas.buy_needed с
        // новыми цифрами и кнопками; та же нехватка — без дубля.
        (p, Some(g), Some(s)) if p.as_ref() != Some(g) => {
            let what = if g.for_attempt == AttemptKind::Replace { "замещение" } else { "отмену" };
            (
                "gas.buy_needed",
                format!(
                    "🔴 Нет газа на кошельке {name}\n🔴 На кошельке {} {ticker}, нужно {} {ticker} (на {what} nonce {}: {}).\n\
                     Купить {ticker} на бирже и вывести по BSC на этот кошелёк (или пополнить вручную — очередь подпишет \
                     отмену сама):",
                    coin(g.have_wei),
                    coin(g.need_wei),
                    g.nonce,
                    s.op
                ),
                wallet.as_deref().map(|w| buttons(core, &q.venue.0, w)).unwrap_or_default(),
            )
        }
        (Some(_), None, _) if !free => (
            "gas.funded",
            match wallet
                .as_deref()
                .and_then(|w| super::gas_buy::take_credited(core, w))
            {
                Some((cex, hash, usdt)) => format!(
                    "🟢 Газ пришёл\n🟢 кошелёк {name}: {ticker} с {cex} на {usdt} USDT (вывод {hash}); отмена подписана, \
                     очередь продолжает сама"
                ),
                None => format!("🟢 Газ пришёл\n🟢 кошелёк {name}: пополнено вручную; отмена подписана, очередь продолжает сама"),
            },
            Vec::new(),
        ),
        _ => return,
    };
    // ROUTES (notify/routes.rs): в «Неудачные»; в «Общий» — только если чат «Неудачные» не задан.
    let tag = crate::notify::routes::Tag::Plain;
    core.inner.deps.notify_tagged_acts(code, Some(&q.venue.0), &text, tag, acts).await;
}

/// Решение 497 (spec-T Б): кнопки «Купить газ: <биржа>» — биржи строк маппинга кошелька (решение 132); кошелёк
/// «DEX ↔ DEX» — все подключённые биржи. Принимает: ядро, площадку DEX, кошелёк. Ошибок нет.
fn buttons(core: &Core, dex: &str, wallet: &str) -> Vec<crate::notify::acts::Act> {
    // Аудит 4 N1: покупка или вывод с неизвестным исходом — покупать нельзя, только «Проверено, снять».
    if super::gas_buy::current(wallet).is_some_and(|b| super::gas_buy::unknown(&b.stage)) {
        return vec![crate::notify::acts::e::gas_checked(wallet)];
    }
    let cex: Vec<String> = super::engine::rd(&core.inner.kinds)
        .iter()
        .filter(|(_, k)| *k == crate::gateway::contract::VenueKind::Cex)
        .map(|(v, _)| v.0.clone())
        .collect();
    // Решение 540: строки кошелька в сети этой площадки DEX (старая база — все строки, как раньше).
    let rows = core.inner.deps.settings.accounts().rows_of_at(wallet, dex);
    let all = rows.iter().any(|r| r == crate::settings::accounts::ROW_DEX_DEX);
    cex.into_iter()
        .filter(|c| all || rows.contains(c))
        .map(|c| crate::notify::acts::e::buy_gas(&c, wallet, dex))
        .collect()
}
