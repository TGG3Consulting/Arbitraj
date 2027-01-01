//! Файл: core/transfers.rs
//! Что делает: перевод монеты или USDT между площадками по сети BSC (шаг 5 ТЗ): адрес депозита на
//! получателе → вывод с отправителя → хеш транзакции → зачисление. Статусы — через шлюз с частотой
//! venue.status_poll_ms; зачисление — по событию баланса или опросу, кто первый (решение 76: до вывода регистрируется
//! ожидаемое зачисление — credit_expect.rs, credit_watch.rs; шаг зачисления — transfer_credit.rs). Перевод дольше transfer.max_time_s —
//! уведомление и карантин монеты, ждём дальше (монеты в пути). Фактическое время в пути пишется в историю
//! (для T в расчёте, dirctx.rs). Сумма вывода — вниз до точности вывода биржи (решение 104).
//! Решение 151: перевод сделки на кошелёк DEX (send_trade) засчитывается и по приходу монеты в блокчейне, не дожидаясь
//! хеша от биржи-отправителя (credit_chain.rs, transfer_chain.rs; transfer.credit_by_chain получателя). Решение 227:
//! так же перегон застрявшей монеты (relay.rs → send_trade). Возврат USDT (send_as), биржа ↔ биржа и переводы на
//! биржу — как раньше (решение 76).
//! Решение 413 (t198, ревью С1): перевод монеты сделки на биржу — снимок посторонних монет на получателе одновременно
//! с выводом (credit_base.rs; вывод его не ждёт); принимается, только если ответил до ответа на запрос вывода (seal), после
//! зачисления привязывается к хешу вывода.
//! Кто вызывает: executor.rs (перевод сделки — send_trade), relay.rs (перегон — send_trade, решение 227), cash_relay_retry.rs (USDT).
//! От чего зависит: engine.rs, net_ready.rs (решение 489: вывод монеты другой сети — только с записью справочника), cash_accepted.rs (решение 405: вывод перегона USDT принят), wait.rs, rules_apply.rs, risk.rs, registry (сети BSC площадок), credit_expect.rs,
//! precheck_deposit.rs (target_on — монета и сеть адреса получателя, решение 316), credit_watch.rs, transfer_credit.rs, credit_chain.rs, transfer_chain.rs.
//! Решение 411: адрес биржи-получателя — из памяти под ключом API, запрос — по триггеру (deposit_proof.rs); отказ вывода
//! InvalidAddress — пометка «спросить адрес заново».
//! Решение 533: имя сети биржи для монеты без сети (venue.bsc_network) — только старая база; в новой у биржи сети по
//! умолчанию нет (own_name, network — отказ с причиной).
//! Недостача зачисления больше transfer.credit_shortfall_pct — монета в ручной чёрный список (credit_shortfall.rs).
//! Решение 166: вывод отклонён «средства временно заблокированы для вывода» (WithdrawLocked) — повтор того же вывода
//! по transfer.locked_retry_ms / transfer.locked_retries_max площадки-отправителя (transfer_locked.rs), затем — как раньше.
//! Решение 220: «вывод отклонён» (WithdrawRejected) не повторяется при любых правилах шлюза (rules_apply.rs) — ошибка
//! уходит вызывающему (продажа на месте — relay_here.rs, возврат USDT — cash_return_retry.rs).
//! Решение 231: вывод с «исход неизвестен» и «чем найти» — бот ищет его сам (outcome_resolve.rs); найден — перевод идёт
//! дальше обычным путём (статус, хеш, зачисление); не найден за срок — как раньше, ручная проверка.
//! Решение 236, дополнение (техлид 09.11): газ неудачного вывода из кошелька DEX (откат, отмена, занявшая nonce) —
//! вызывающему для затрат сделки (deal_gas.rs).
//! Решение 253: перед выводом — ожидание доступности монеты (withdraw_wait.rs, venue.withdraw_ready_wait_ms отправителя;
//! дополнение t89 — и у возврата USDT, и у перегона: пауза от своей сделки площадки по активу, withdraw_after.rs;
//! не задана — сразу); начало перевода (время в пути) — до ожидания.
//! Решение 681: попытки вывода и признак «возврат готовится, вывод не запрошен» — return_prep.rs; срыв до запроса после
//! попытки с неизвестным исходом — «исход неизвестен»; вывод не запрашивался — отметка для return_again.rs.
//! Решение 711: отказ вывода монеты сделки из-за адреса закрывает этот путь для новых покупок (withdraw_route.rs).
//! Решение 398: venue.status_poll_ms отправителя и получателя проверяется ДО вывода (poll_set): не задана — вывода нет.
//! Настройки: venue.status_poll_ms (по площадке), transfer.max_time_s (по площадке получателя и монете), venue.bsc_network,
//! transfer.locked_retry_ms, transfer.locked_retries_max (через transfer_locked.rs), venue.withdraw_ready_wait_ms (через
//! withdraw_wait.rs), risk.outcome_poll_s,
//! risk.outcome_max_s (через outcome_resolve.rs).

use std::time::Duration;

use chrono::Utc;
use rust_decimal::Decimal;
use tokio::sync::Notify;

use crate::core::types::{
    Asset, ChainId, CostKind, Transfer, TransferStatus, VenueId, WithdrawRequest,
};
use crate::gateway::contract::VenueKind;
use crate::gateway::errors::ErrorCode;
use crate::storage::journal::Level;

use super::deal_gas::Wasted;
use super::engine::{Core, rd};
use super::op_error::OpError;
use super::return_prep::Tries;
use super::rules_apply::{self, Next};
use super::wait::{Pacer, Unit};

/// Название сети BSC площадки для монеты (у биржи — из её справочника; у DEX — своя venue.bsc_network, затем сеть
/// любой биржи монеты).
/// Ошибка: ни у одной биржи монеты нет сети BSC.
pub fn network(core: &Core, asset: &Asset, venue: &VenueId) -> Result<String, String> {
    let coins = rd(&core.inner.coins);
    // Решение 131: по карте монета → место, без прохода справочника. Решение 430: монета с сетью — запись справочника
    // ЕЁ сети (равенство монеты — сеть и адрес); с одной сетью — та же запись, что по адресу.
    let entry = asset
        .contract
        .and_then(|_| super::ticker_index::find(core, &coins, asset));
    // Решение 211 (ревью В1): по адресу И тикеру этой площадки — у адреса на бирже бывает несколько тикеров.
    let on = super::venue_ticker::ticker_on(core, asset, venue);
    let any = rd(&core.inner.networks)
        .get(venue)
        .and_then(|l| {
            l.iter()
                .find(|i| &i.asset == asset && i.asset.contract.is_some() && i.asset.ticker == on)
        })
        .map(|i| i.network.clone());
    let own = entry.and_then(|e| {
        e.presence
            .iter()
            .find(|p| &p.venue == venue)
            .and_then(|p| p.network.clone())
    });
    // Решение 108: у каждой площадки своё название сети BSC (BingX и DEX — BEP20, MEXC — BSC). Своё — раньше
    // чужого: иначе DEX получал от MEXC «BSC» и отказывал («Кошелёк DEX работает только в сети BEP20»).
    // Решение 118 (Я-19): только своё название площадки — название сети другой площадки не годится (BingX «BEP20»,
    // MEXC «BSC»). Нет своего — ошибка: задайте venue.bsc_network площадки.
    own.or(any)
        .or_else(|| own_name(core, venue, asset.chain.as_ref()))
        .ok_or_else(|| match &asset.chain {
            // Решение 533: новая база — у записи без сети имени сети нет (не молчаливое BSC).
            None if !super::chain_rec::legacy(&core.inner.deps.settings) => format!(
                "{}: {} без сети — имя сети перевода не определить ({})",
                venue.0,
                asset.ticker,
                super::chain_rec::no_net()
            ),
            None => format!(
                "{}: нет сети BSC для {} — задайте venue.bsc_network площадки",
                venue.0, asset.ticker
            ),
            Some(c) => format!(
                "{}: нет имени сети {c} для {} — задайте {} площадки (имя сети по живому ответу её справочника сетей)",
                venue.0,
                asset.ticker,
                // Кошелёк DEX имя своей сети, какой бы она ни была, берёт из venue.bsc_network (own_name).
                crate::gateway::own_nets::setting_of((!super::daily_venue::is_dex(core, &venue.0)).then_some(c))
            ),
        })
}

/// Что делает: своё имя сети площадки для сети монеты (решение 430). Сеть по умолчанию (None) — venue.bsc_network
/// площадки, как раньше; другая сеть у площадки DEX — её venue.bsc_network (имя сети, которую она обслуживает); у биржи
/// (решение 431) — имя этой сети у биржи, venue.<сеть>_network (gateway/own_nets.rs); не задано — None. Решение 533:
/// новая база — у биржи сети по умолчанию нет, монета без сети имени не получает (None — отказ с причиной у network).
/// Принимает: ядро, площадку, сеть монеты. Возвращает: имя или None. Ошибок нет.
pub fn own_name(core: &Core, venue: &VenueId, chain: Option<&ChainId>) -> Option<String> {
    let cex = !super::daily_venue::is_dex(core, &venue.0);
    if chain.is_none() && cex && !super::chain_rec::legacy(&core.inner.deps.settings) {
        return None;
    }
    if chain.is_some() && cex {
        let at = crate::settings::read::At {
            venue: Some(&venue.0),
            coin: None,
        };
        return crate::gateway::own_nets::name_of(&core.inner.deps.settings, at, chain).ok();
    }
    own_bsc_name(core, venue)
}

/// Название сети BSC самой площадки — настройка venue.bsc_network (решение 108). None — не задана. Ошибок нет.
pub fn own_bsc_name(core: &Core, venue: &VenueId) -> Option<String> {
    core.inner
        .deps
        .settings
        .text(
            "venue.bsc_network",
            crate::settings::read::At {
                venue: Some(&venue.0),
                coin: None,
            },
        )
        .ok()
}

/// Перевод сделки (executor.rs) и перегон застрявшей монеты (relay.rs, решение 227): кошелёк DEX — сделки (решение
/// 132), на кошелёк DEX зачисляется и по приходу в блокчейне (решение 151). Принимает: ядро, сделку, (откуда, куда),
/// монету, количество, место для газа неудачных переводов из кошелька DEX (решение 236, дополнение — вызывающий вносит
/// в затраты сделки, deal_gas::charge). Возвращает: (вывод, зачисление, строка хронологии сделки — если зачислено по
/// блокчейну). Ошибки: текст причины (вывод отклонён, правило шлюза остановило) — уже в журнале и уведомлениях.
pub async fn send_trade(
    core: &Core,
    deal: &str,
    (from, to): (&VenueId, &VenueId),
    asset: &Asset,
    qty: Decimal,
    gas: &mut Vec<Wasted>,
) -> Result<(Transfer, Transfer, Option<String>), OpError> {
    let acc = super::dex_account::of_deal(core, deal)?;
    let mut tries = Tries::default();
    Box::pin(go(
        core,
        deal,
        (from, to),
        asset,
        qty,
        acc.as_ref(),
        true,
        gas,
        None,
        &mut tries,
    ))
    .await
    .inspect_err(|_| mark(deal, &tries))
}

/// Executes the route confirmed in the recovery quote. Endpoint identity is
/// compared to the prepared gateway request before each withdrawal attempt.
pub(super) async fn send_route(
    core: &Core,
    deal: &str,
    route: &super::recovery_route::Route,
    policy: super::recovery_route::Policy,
    qty: Decimal,
    gas: &mut Vec<Wasted>,
) -> Result<(Transfer, Transfer, Option<String>), OpError> {
    let acc = super::dex_account::of_deal(core, deal)?;
    let mut tries = Tries::default();
    Box::pin(go(
        core,
        deal,
        (&route.from, &route.to),
        &route.asset,
        qty,
        acc.as_ref(),
        true,
        gas,
        Some((route, policy)),
        &mut tries,
    ))
    .await
    .inspect_err(|_| mark(deal, &tries))
}

/// Решение 681: перевод сорвался, а вывод доказанно не запрашивался — отметка перегону автомата (return_again.rs). Ошибок нет.
fn mark(deal: &str, tries: &Tries) {
    if tries.not_sent() {
        super::return_again::unsent(deal);
    }
}

/// Перевод со счётом DEX, заданным явно (перегон USDT — кошелёк сделки или строка маппинга биржи, решение 132).
/// Принимает: …, счёт DEX (None — DEX не участвует), место для газа неудачных переводов (как send_trade).
/// Ошибки: как у send_trade.
#[allow(clippy::too_many_arguments)]
pub async fn send_as(
    core: &Core,
    deal: &str,
    from: &VenueId,
    to: &VenueId,
    asset: &Asset,
    qty: Decimal,
    acc: Option<&crate::core::types::DexAccountId>,
    gas: &mut Vec<Wasted>,
) -> Result<(Transfer, Transfer), OpError> {
    let mut tries = Tries::default();
    let (sent, credited, _) = Box::pin(go(
        core,
        deal,
        (from, to),
        asset,
        qty,
        acc,
        false,
        gas,
        None,
        &mut tries,
    ))
    .await?;
    Ok((sent, credited))
}

/// Решение 236, дополнение (техлид 09.11): газ неудачного перевода из кошелька DEX (откат, отмена, занявшая nonce) —
/// из факта транзакции ошибки. Исход неизвестен — не здесь (вызывающий берёт газ, только если исход не найден).
/// Принимает: ошибку, место для газа. Ошибок нет.
fn failed_gas(e: &crate::gateway::errors::GatewayError, gas: &mut Vec<Wasted>) {
    if let Some(tx) = e.tx.as_deref() {
        gas.extend(super::deal_gas::of_failed_tx(
            tx,
            "перевода",
            CostKind::TransferGas,
        ));
    }
}

/// Сумма вывода вниз до точности и шага вывода площадки-отправителя в сети `net` (решение 104) — столько уходит с
/// площадки. Принимает: ядро, отправителя, монету, сеть, сумму. Ошибок нет: записи сети нет — сумма как есть.
fn floored_on(core: &Core, from: &VenueId, asset: &Asset, net: &str, qty: Decimal) -> Decimal {
    // Решение 211 (ревью В1): запись сети — по адресу и тикеру биржи (dirctx_venue::network).
    let info = super::dirctx_venue::network(core, from, asset, net);
    super::costs_withdraw::floor_precision(qty, info.as_ref())
}

/// Решение 236: сколько уйдёт с площадки при выводе `qty` (как go: сеть монеты у отправителя и округление вывода) —
/// для затрат возврата USDT (deal_return_cost.rs). Принимает: ядро, отправителя, монету, сумму.
/// Ошибок нет: сети монеты у площадки нет — сумма как есть (вывод тогда и не состоится).
pub(super) fn floored(core: &Core, from: &VenueId, asset: &Asset, qty: Decimal) -> Decimal {
    match network(core, asset, from) {
        Ok(net) => floored_on(core, from, asset, &net, qty),
        Err(_) => qty,
    }
}

/// Решение 398: какая площадка перевода без venue.status_poll_ms. После вывода ключ читается на каждом круге (Pacer,
/// wait.rs: не задан — опрос стоит до задания): у отправителя — статус вывода (здесь, go) и фоновая сверка хеша
/// (transfer_chain.rs:225); у получателя — зачисление (transfer_credit.rs:55) и подтверждение статусом
/// (credit_mismatch.rs:111). Получателю-DEX с зачислением по блокчейну (решение 151) ключ тоже нужен: хеш вывода может
/// прийти раньше события — тогда зачисление ждёт опросом (go → transfer_credit::wait), а зачисление по блокчейну
/// подтверждается статусом депозита фоном (transfer_chain.rs → credit_mismatch::confirm). Вызывают: предпроверка сделки
/// до покупки (executor.rs) и go до вывода (poll_set — вторая линия: «Перегнать», возврат USDT, ручной перевод).
/// Принимает: ядро, (откуда, куда). Возвращает: None — у обеих задан; Some(причина «не задана venue.status_poll_ms у
/// <площадка>»). Ошибок нет.
pub fn poll_missing(core: &Core, from: &VenueId, to: &VenueId) -> Option<String> {
    [from, to].into_iter().find_map(|v| {
        let at = crate::settings::read::At {
            venue: Some(&v.0),
            coin: None,
        };
        let e = core.inner.deps.settings.integer("venue.status_poll_ms", at).err()?;
        Some(format!(
            "не задана venue.status_poll_ms у {} — статус вывода и зачисление после вывода не опрашивались бы \
             (решение 398; {})",
            v.0, e.message
        ))
    })
}

/// Решение 398, вторая линия (перегон, возврат USDT, ручной перевод — без предпроверки сделки): poll_missing до вывода.
/// Принимает: ядро, сделку, (откуда, куда), монету. Ошибки: текст причины «вывод не отправлен — не задана …» (уже в
/// журнале, core.not_configured).
async fn poll_set(
    core: &Core,
    deal: &str,
    from: &VenueId,
    to: &VenueId,
    asset: &Asset,
) -> Result<(), OpError> {
    let Some(miss) = poll_missing(core, from, to) else {
        return Ok(());
    };
    let why = format!(
        "{deal}: вывод {} {} → {} не отправлен — {miss}",
        asset.ticker, from.0, to.0
    );
    core.inner
        .deps
        .log(
            Level::Warn,
            "core.not_configured",
            Some(&from.0),
            &why,
            None,
        )
        .await;
    Err(OpError::from(why))
}

/// Решение 411: адрес депозита биржи-получателя для вывода — deposit_proof.rs address (память, по триггеру — запрос).
/// Повторное ревью Б1: ошибка запроса — это ещё не вывод: повтор только по правилу шлюза «повторить» для её кода
/// (deposit_proof_plan::addr_retry — без уведомлений, ошибок подряд и пауз площадки), иначе — ошибка БЕЗ кода шлюза,
/// как до решения 411 («<биржа>: адрес депозита: …»), чтобы её не приняли за отказ вывода с биржи A
/// (withdraw_refused, withdraw_block, withdraw_unsent). Принимает: ядро, получателя, его адаптер, монету тикером
/// получателя, сеть. Возвращает: адрес. Ошибки: текст причины.
async fn to_address(
    core: &Core,
    to: &VenueId,
    gw: &std::sync::Arc<dyn crate::gateway::contract::Venue>,
    on: &Asset,
    net: &str,
) -> Result<String, OpError> {
    let key: super::deposit_proof::Key = (to.clone(), on.ticker.clone(), net.to_string());
    let deps = &core.inner.deps;
    let mut attempt = 0;
    loop {
        attempt += 1;
        let e = match super::deposit_proof::address(core, gw, &key, on).await {
            Ok(a) => return Ok(a),
            Err(e) => e,
        };
        let rules = crate::storage::rules::list(&deps.db)
            .await
            .unwrap_or_default();
        let rule = crate::gateway::rules::pick_rule(&rules, e.code, Some(to)).map(|r| &r.action);
        let text = format!("{}: адрес депозита: {}", to.0, e.message);
        match super::deposit_proof_plan::addr_retry(rule, e.code, attempt) {
            Some(pause_ms) => {
                let m = format!(
                    "{text} ({:?}) — повтор по правилу шлюза через {pause_ms} мс",
                    e.code
                );
                deps.log(Level::Warn, "core.deposit_address", Some(&to.0), m, None)
                    .await;
                tokio::time::sleep(Duration::from_millis(pause_ms)).await;
            }
            None => return Err(OpError::from(text)),
        }
    }
}

/// Решение 681: круг отправки сорвался до запроса вывода. Прежние попытки доказанно не ушли — та же ошибка, что раньше; исход
/// прежней неизвестен — «исход неизвестен» со следом для поиска (stop_lost.rs), как у обычного неизвестного исхода: монеты
/// могли уехать, продавать нельзя. Принимает: ядро, ID, (куда, счёт DEX) у монеты сделки, запрос, монеты, попытки, причину.
/// Возвращает: ошибку ядра. Ошибок нет.
fn broken(
    core: &Core,
    deal: &str,
    dest: Option<(&VenueId, Option<&crate::core::types::DexAccountId>)>,
    req: &WithdrawRequest,
    coins: (&Asset, &Asset),
    tries: &Tries,
    why: OpError,
) -> OpError {
    match tries.unknown(&why.message) {
        Some(e) => super::manual_own::stop_lost::lost(core, deal, dest, req, coins, &e),
        None => why,
    }
}

/// Перевод. Принимает: как send_as, плюс можно ли зачислить по блокчейну (решение 151 — только перевод сделки).
/// Возвращает: (вывод, зачисление, строка хронологии — если зачислено по блокчейну). Ошибки: как у send_trade.
/// Решение 236, дополнение: в `gas` — газ каждой неудачной попытки вывода с фактом транзакции (и повторённой правилом
/// шлюза), газ найденного ботом отказа (отмена в блоке); исход неизвестен и не найден — газ, что есть в факте.
/// Решение 681: в `tries` — что стало с попытками вывода (return_prep.rs), для вызывающего.
#[allow(clippy::too_many_arguments)]
async fn go(
    core: &Core,
    deal: &str,
    (from, to): (&VenueId, &VenueId),
    asset: &Asset,
    qty: Decimal,
    acc: Option<&crate::core::types::DexAccountId>,
    chain: bool,
    gas: &mut Vec<Wasted>,
    confirmed: Option<(&super::recovery_route::Route, super::recovery_route::Policy)>,
    tries: &mut Tries,
) -> Result<(Transfer, Transfer, Option<String>), OpError> {
    let deps = &core.inner.deps;
    // Решение 413 (t198, ревью С1): посторонние монеты на бирже-получателе (credit_base.rs) — чтение параллельно
    // выводу, вывод его не ждёт; сорванный перевод снимает ячейку (Snap::drop). Только перевод монеты сделки на биржу.
    let previous = chain
        .then(|| super::credit_base::returning(core, deal, from, to, asset))
        .flatten();
    // Решение 681: возврат готовится — соседние возвраты его не ждут, пока вывод не запрошен.
    if previous.is_some() {
        tries.prepare(deal, to);
    }
    let mut base = if chain && previous.is_none() {
        super::credit_base::start(core, deal, to, asset)
    } else {
        None
    };
    let gw_from = deps.gw.get_as(from, acc).await.map_err(|e| e.message)?;
    // Решение 496: кошелёк перевода — для паузы кошелька (не площадки) при неясном исходе (у перегона USDT id
    // операции — не id сделки, поэтому кошелёк передаётся явно).
    let who = rules_apply::Who {
        acc,
        exit: false,
        polled: true,
    };
    let gw_to = deps.gw.get_as(to, acc).await.map_err(|e| e.message)?;
    let on_from = super::venue_ticker::on_venue(core, asset, from);
    let net_from = network(core, asset, from)?;
    // Решение 489: монета другой сети — без записи справочника сетей отправителя (точность, шаг) вывода нет.
    super::net_ready::withdraw(core, from, &on_from, &net_from)?;
    // Решение 316: монета и сеть адреса получателя — тот же target_on, что у предпроверки и прогрева адресов
    // (precheck_deposit.rs): ключ кэша адаптера один по построению.
    let super::precheck_deposit::Target {
        on: on_to,
        net: net_to,
    } = super::precheck_deposit::target_on(core, asset, to)?;
    // Решение 211: каждой площадке — её тикер монеты (адрес тот же).
    // Решение 411 (переделка «по триггеру»): адрес биржи-получателя — из памяти адаптера под текущим ключом API; запрос
    // к бирже — только по триггеру (нет в памяти, пометка «спросить заново»; deposit_proof.rs address). Ошибка запроса
    // — повтор только по правилу «повторить», на выходе — без кода (to_address). DEX-получатель — как раньше.
    let address = if gw_to.kind() == VenueKind::Cex {
        to_address(core, to, &gw_to, &on_to, &net_to).await?
    } else {
        gw_to
            .deposit_address(&on_to, &net_to)
            .await
            .map_err(|e| format!("{}: адрес депозита: {}", to.0, e.message))?
    };
    // Решение 398: интервал опроса статуса вывода (у отправителя) и зачисления (у получателя) — venue.status_poll_ms —
    // читается после вывода (Pacer, wait.rs: не задан — опрос стоит до задания). Проверяется до денег: не задан —
    // вывода нет, причина в журнале.
    poll_set(core, deal, from, to, asset).await?;
    // Ожидаемое зачисление — до вывода, чтобы событие не пришло раньше (решение 76; события у получателя выключены или
    // приход не посчитан — только опрос).
    // Решение 104: сумма вывода — вниз до точности вывода биржи (withdrawPrecision из справочника сетей; так же считает
    // расчёт, costs_withdraw::floor_precision). Без этого хвост вида 14.425559999999999999 (комиссия покупки в монете
    // пришла числом с плавающей точкой) — отказ BingX 100400 «decimal precision … Precision: 8».
    // Match the credit ticket to the same wire amount that will be submitted.
    let (qty, wire, prepared_network) = if gw_from.use_net_withdrawal_budget() {
        let networks = gw_from
            .coin_networks_of(&on_from.ticker)
            .await
            .map_err(|e| e.message)?;
        let info = networks
            .into_iter()
            .find(|i| {
                i.venue == *from
                    && i.asset.ticker == on_from.ticker
                    && i.network == net_from
                    && i.use_net_withdrawal_budget
            })
            .ok_or_else(|| {
                format!(
                    "{}: нет условий вывода {} в сети {net_from}",
                    from.0, on_from.ticker
                )
            })?;
        let amounts = super::withdraw_amount::amounts(qty, &info).map_err(|e| e.to_string())?;
        (amounts.debit, Some(amounts.wire), Some(info))
    } else {
        (floored_on(core, from, &on_from, &net_from, qty), None, None)
    };
    if qty <= Decimal::ZERO {
        return Err(OpError::from(format!(
            "{}: сумма вывода {} после округления до точности вывода — ноль",
            from.0, asset.ticker
        )));
    }
    let units = super::credit_expect::units(core, from, to, asset);
    use super::credit_expect::WithdrawalAmount;
    // Решение 495: что переводится — монета сделки (send_trade: сделка, перегон застрявшей монеты; chain = да) или
    // перегон денег (send_as — возврат USDT; chain = нет). От этого — налог
    // перевода котируемой монеты получателю-бирже (решение 277 — только у перегона денег) и сверка недостачи.
    let carry = if chain {
        super::transfer_tax::Carry::Deal
    } else {
        super::transfer_tax::Carry::Cash
    };
    let credit_amount = match wire {
        // Решение 525: сумма запроса (debit) — верх диапазона прихода (credit_range.rs).
        Some(amount) => WithdrawalAmount::Wire {
            wire: amount,
            debit: qty,
        },
        None => WithdrawalAmount::Budget {
            network: &net_from,
            qty,
        },
    };
    let ticket = super::credit_expect::ticket_with_units(
        core,
        deal,
        (from, to),
        (asset, carry),
        credit_amount,
        units.as_ref(),
    )
    .await;
    let units = units.ok();
    if let Some(t) = &ticket {
        t.set_account(acc.cloned());
    }
    // Решение 525 (Б1): ожидания нет — пассивный блокатор (неизвестный диапазон) до конца перевода; путь не меняется.
    let _block = ticket
        .is_none()
        .then(|| super::credit_park::block(core, to, asset, acc.cloned()));
    let req = WithdrawRequest {
        venue: from.clone(),
        asset: on_from.clone(),
        network: net_from.clone(),
        address,
        amount: qty,
        deal_id: deal.to_string(),
    };
    // Решение 253: начало перевода — до ожидания доступности монеты: ожидание входит во время в пути (transit.rs).
    let mut started = Utc::now();
    // Решение 496 (К14): начало цепочки ожидания остановленной очереди кошелька этим переводом и отметка «один раз
    // очередь уже оказалась не остановленной» — локальные переменные цикла отправки.
    let mut queue_wait: (Option<std::time::Instant>, bool) = (None, false);
    super::withdraw_wait::before(core, deal, from, &gw_from, &on_from, qty).await;
    // Решение 151: только получатель — DEX и известен кошелёк сделки (credit_chain.rs).
    if chain {
        super::credit_chain::arm(core, ticket.as_ref(), to, acc.is_some(), started);
    }
    let fee_before = super::withdraw_fee_audit::expected(core, from, asset, &net_from, qty);
    let mut attempt = 0;
    // Решение 166: повторы после «средства временно заблокированы для вывода» (transfer_locked.rs).
    let mut locked = 0;
    let protected = from.0 == "gate" && to.0 == "poloniex" && chain;
    let mut receipt_state = None;
    let created = loop {
        attempt += 1;
        // Решение 681: прежние попытки доказанно не ушли — признак «возврат готовится» снова стоит (return_prep.rs).
        tries.next();
        if let Some(id) = &previous {
            let taken = Box::pin(super::withdraw_limit::take_fresh(
                core,
                deal,
                from,
                &on_from.ticker,
                || async {
                    if super::credit_base::returning(core, deal, from, to, asset).as_ref()
                        != Some(id)
                    {
                        return Err(format!(
                            "{deal}: владелец или путь возврата изменился до отправки"
                        ));
                    }
                    Box::pin(super::credit_base::before_return(core, deal, to, asset, id)).await
                },
            ))
            .await;
            match taken {
                Ok(snap) => base = Some(snap),
                Err(why) => return Err(broken(core, deal, chain.then_some((to, acc)), &req, (asset, &on_to), tries, why.into())),
            }
        } else {
            super::withdraw_limit::take(core, deal, from, &on_from.ticker).await;
        }
        if let Some((route, policy)) = confirmed {
            let same = || -> Result<(), OpError> {
                let current = super::engine::lk(&core.inner.deals)
                    .get(deal)
                    .cloned()
                    .ok_or_else(|| OpError::from("Сделка перегона не найдена".to_string()))?;
                if current.step != super::deal::Step::Transfer
                    || current.transit_to.as_ref() != Some(to)
                    || !policy.allows(core, &current, route)
                    || current.relay_route.as_deref() != Some(route)
                    || !super::recovery_route::assets(core, &current).contains(asset)
                    || &super::recovery_route::Route::resolve(core, &current, to, asset)? != route
                    || route.source_network != req.network
                    || route.target_network != net_to
                    || route.source_ticker != req.asset.ticker
                    || route.target_ticker != on_to.ticker
                    || route.wallet.as_ref() != acc
                {
                    return Err(OpError::from(
                        "Подтверждённый маршрут изменился до вывода".to_string(),
                    ));
                }
                Ok(())
            };
            if let Err(e) = same() {
                return Err(broken(core, deal, chain.then_some((to, acc)), &req, (asset, &on_to), tries, e));
            }
        }
        if protected {
            receipt_state = Some(Box::new(cex_receipt::State::capture(&gw_from, &gw_to)));
        }
        // Решение 681: признак «возврат готовится» снят и запрос отмечен до withdraw — между ними нет await.
        tries.ask();
        let result = {
            // Решение 577 (бывш. 518): чьи деньги — ключ книги денег сделки и резерв других для адаптера
            // (fund_book_core.rs). Перенос в линию 1218: ветки вывода круга (settlement) нет — обёрнут единственный путь.
            let scope = super::fund_book_core::withdraw_scope(core, deal, from, acc, &req.asset.ticker);
            crate::gateway::fund_book_scope::scope(scope, async {
                match &prepared_network {
                    Some(info) => gw_from.withdraw_with_network(req.clone(), info).await,
                    None => gw_from.withdraw(req.clone()).await,
                }
            })
            .await
        };
        if let Err(e) = &result {
            tries.failed(e);
        }
        match result {
            Ok(t) => break t,
            Err(e) if super::transfer_locked::again(core, deal, from, &e, &mut locked).await => {}
            // Решение 496: очередь кошелька DEX остановлена (перевод не подписывался) — автоматический перевод ждёт её
            // освобождения до send.queue_max_wait_s; ручные «Перевести» / «Перегнать» не ждут. Время ожидания не
            // входит в норму времени перевода.
            Err(e)
                if e.code == ErrorCode::QueueHalted
                    && e.tx.is_none()
                    && !super::risk_count::is_manual()
                    && super::queue_wait::transfer(
                        core,
                        from,
                        acc,
                        &mut queue_wait,
                        &mut started,
                    )
                    .await => {}
            Err(e) => {
                match rules_apply::on_error_as(core, "Вывод", from, who, Some(deal), &e, attempt)
                    .await
                {
                    Next::Retry { pause_ms } => {
                        failed_gas(&e, gas);
                        tokio::time::sleep(Duration::from_millis(pause_ms)).await
                    }
                    Next::Stop => {
                        // Решение 231: исход неизвестен — бот ищет вывод по своему ID (или по хешу у DEX); создан — дальше
                        // обычный опрос статуса и зачисление (ожидание поступления уже стоит).
                        // Найден и отклонён (или перевод DEX откатился) — вывода нет: дальше как при обычном отказе.
                        let mut e = match e.code {
                            ErrorCode::OutcomeUnknown => {
                                match super::outcome_resolve::withdraw(
                                    core, deal, from, &gw_from, &req, &e,
                                )
                                .await
                                {
                                    Some(Ok(t)) => break t,
                                    Some(Err(rejected)) => rejected,
                                    None => e,
                                }
                            }
                            _ => e,
                        };
                        // Решение 411 (триггер в): биржа отклонила адрес — следующий раз адрес получателя запрашивается.
                        if e.code == ErrorCode::InvalidAddress {
                            e.message.push_str(&format!(
                                ". Получатель: {}, сеть вывода: {}",
                                to.0, req.network
                            ));
                            let why = format!(
                                "вывод с {} отклонён: адрес не принят ({})",
                                from.0, e.message
                            );
                            super::deposit_proof::doubt(core, to, asset, &why).await;
                            // Решение 711: монета сделки по этому пути больше не покупается, пока адрес не внесён.
                            if chain {
                                let dex = gw_to.kind() == VenueKind::Dex;
                                // Адрес биржи спросит фоновая задача: продажа монет назад его не ждёт.
                                let recheck = (!dex).then(|| {
                                    let (c, gw, on) = (core.clone(), gw_to.clone(), on_to.clone());
                                    let key = (to.clone(), on_to.ticker.clone(), net_to.clone());
                                    let fresh = async move { super::deposit_proof::address(&c, &gw, &key, &on).await };
                                    super::withdraw_route::Recheck { old: req.address.clone(), fresh: Box::pin(fresh) }
                                });
                                let way = (from, to, acc.filter(|_| dex));
                                super::withdraw_route::refused(core, deal, asset, way, recheck, &e);
                            }
                        }
                        // Решение 236, дополнение: вывода нет (или исход не найден) — газ факта транзакции потрачен.
                        failed_gas(&e, gas);
                        // Вывода не будет — получатель снимает ожидание поступления (DEX: wallet/inflows.rs). Исход
                        // неизвестен — перевод мог уйти: ожидание остаётся (до ручной проверки или срока).
                        if e.code != ErrorCode::OutcomeUnknown {
                            let _ = gw_to.deposit_abandoned(&on_to).await;
                        }
                        return Err(super::manual_own::stop_lost::lost(core, deal, chain.then_some((to, acc)), &req, (asset, &on_to), &e));
                    }
                }
            }
        }
    };
    // Решение 413 (третье ревью, С-Ж): вывод принят — снимок посторонних, не ответивший до этого, недействителен.
    super::credit_base::seal(base.as_ref());
    // Решение 405 (ревью 4, Б2): площадка приняла вывод перегона USDT — деньги списаны, резерв части «идёт» снимается
    // сразу (cash_accepted.rs; перевод монеты сделки — send_trade, chain — не сюда).
    if !chain {
        // Ревью CI t191 (переполнение стека, как t157 в size_search.rs): запись учёта — будущее в куче.
        let clue = super::cash_transfer::clue::of(&created, (asset, &on_to));
        Box::pin(super::cash_accepted::mark(core, deal, from, qty, clue)).await;
    }
    // Решение 176: ход ручного перевода для экрана; решения 613, 624: чем найти вывод после перезапуска (clue.rs).
    super::cash_transfer::clue::sent(core, deal, &created, (asset, &on_to));
    let _wait = chain.then(|| super::manual_own::stop_wait::begin(core, deal, (from, to, acc), &created, (asset, &on_to), started));
    let quiet = Notify::new();
    // 1. Ждём хеш транзакции вывода.
    let mut pacer = Pacer::new("venue.status_poll_ms", Unit::Ms, Some(from.0.clone()));
    let mut last = String::new();
    let mut claim = crate::gateway::contract::DepositClaim {
        sender: from.clone(),
        withdrawal_id: created.venue_ref.clone(),
        deal: deal.to_owned(),
        expected: None,
    };
    let indexed = gw_to.needs_deposit_claim(&on_to);

    let mut claimed = None;
    // Решение 575: гонка «ответ отправителя ↔ доказанный приход» (transfer_race.rs); пробуждение — ожидание сделки.
    let kick = ticket.as_ref().map(|t| t.wake.as_ref()).unwrap_or(&quiet);
    let p = super::transfer_race::Proof::new(
        core,
        (deal, from, to, asset),
        (&net_from, &net_to, qty, started, units),
        (indexed, &gw_to, &on_to, &claim),
    );
    let mut timing: String;
    let sent = loop {
        // Решение 151: приход в блокчейне уже засчитан зачислением — к продаже, хеш биржи сверяется фоном.
        let raced = super::transfer_race::race(&gw_from, &created, kick, &p, ticket.as_ref());
        let r = match Box::pin(raced).await {
            super::transfer_race::Race::Polled(r, t) => {
                timing = t;
                r
            }
            super::transfer_race::Race::Chain(hit, handed) => {
                let c = p.chain(created.clone(), gw_from.clone());
                let (sent, credited, note) =
                    super::transfer_chain::finish(core, c, hit, ticket, handed).await;
                return Ok((sent, credited, Some(note)));
            }
        };
        // Событие зачисления только будит опрос: хеш вывода — только от отправителя (решение 76).
        match r {
            // Решение 405 (ревью 6, Н1; факт кода адаптеров): отмена / отказ после принятия приходят не только ошибкой
            // WithdrawRejected — Phemex «Cancelled» (phemex/transfers.rs), kyberswap (transfer.rs rejected) и DEX
            // «транзакция откатилась» (bsc_dex/wallet/transfer_status.rs: receipt status ≠ 1 → Rejected, с хешем)
            // приходят статусом. Раньше:
            // без хеша — опрос без конца, с хешем — «отправлен». Теперь — как отказ: денег не ушло.
            Ok(t)
                if matches!(
                    t.status,
                    TransferStatus::Rejected | TransferStatus::Cancelled
                ) =>
            {
                let e = crate::gateway::errors::GatewayError::new(
                    ErrorCode::WithdrawRejected,
                    Some(from.clone()),
                    // Требование Тиграна 18.11: что произошло, что хотели, где деньги, что дальше.
                    format!(
                        "вывод {} {} с {} на {} (перевод {deal}) {} площадкой уже после того, как она его приняла \
                         (ответ о выводе {}): деньги не ушли и остались на {}; перевод не состоялся — дальше как при \
                         отказе вывода",
                        crate::notify::human::qty(qty),
                        asset.ticker,
                        crate::notify::human::venue(&from.0),
                        crate::notify::human::venue(&to.0),
                        if t.status == TransferStatus::Cancelled {
                            "отменён"
                        } else {
                            "отклонён"
                        },
                        created.venue_ref,
                        crate::notify::human::venue(&from.0)
                    ),
                );
                Box::pin(super::cash_accepted::unmark(core, deal)).await;
                Box::pin(rules_apply::on_error_as(
                    core,
                    "Вывод",
                    from,
                    who,
                    Some(deal),
                    &e,
                    1,
                ))
                .await;
                let _ = gw_to.deposit_abandoned(&on_to).await;
                return Err(super::cash_transfer::clue::lost(core, deal, &req, (asset, &on_to), &e));
            }
            Ok(t) => {
                if let Some(state) = &mut receipt_state {
                    let leg = cex_receipt::Source {
                        core,
                        request: &req,
                        created: &created,
                        sender: &gw_from,
                        recipient: &gw_to,
                        asset: &on_to,
                        network: &net_to,
                        ticket: ticket.as_ref(),
                    };
                    match Box::pin(state.inspect(&leg, &t)).await {
                        Some(cex_receipt::Evidence::Ordinary) => break t,
                        Some(cex_receipt::Evidence::Receipt(receipt)) => {
                            claimed = Some(receipt);
                            let mut sent = t;
                            sent.status = TransferStatus::Sent;
                            break sent;
                        }
                        None => {}
                    }
                } else if t.tx_hash.is_some() && t.status != TransferStatus::Pending {
                    break t;
                }
            }
            Err(e) if e.code == ErrorCode::WithdrawRejected => {
                // Решение 405 (ревью 4, Б2): отклонён после принятия — деньги снова на площадке, резерв части целиком.
                Box::pin(super::cash_accepted::unmark(core, deal)).await;
                failed_gas(&e, gas);
                rules_apply::on_error_as(core, "Вывод", from, who, Some(deal), &e, 1).await;
                let _ = gw_to.deposit_abandoned(&on_to).await;
                return Err(super::cash_transfer::clue::lost(core, deal, &req, (asset, &on_to), &e));
            }
            // Решение 562 (Р17): отказ паузы после 429 — по виду без чисел, прочее — по точному тексту.
            Err(e) => {
                if super::reject_shape::changed(&mut last, &e.message, e.code == ErrorCode::RateLimited) {
                    deps.log(
                        Level::Warn,
                        "core.transfer",
                        Some(&from.0),
                        format!("Статус вывода {}: {}", created.venue_ref, e.message),
                        None,
                    )
                    .await;
                }
            }
        }
        super::transfer_watch::slow(core, deal, to, asset, started).await;
        Box::pin(super::manual_own::stop_wait::check(core, deal)).await?;
        pacer.pause(deps, kick).await;
    };
    super::withdraw_fee_audit::finished(core, &req, &created.venue_ref, &sent, fee_before);
    let tx = sent.tx_hash.as_deref().map(crate::gateway::tx_hash::clean).unwrap_or_default();
    super::cash_transfer::stage(
        core,
        deal,
        super::cash_transfer::Stage::OnChain { tx: tx.clone() },
    );
    // Хеш отправителя известен: события с другим хешем — не этого перевода. Решение 525: они ждут хеш других выводов
    // (credit_park.rs) до transfer.max_time_s; срок не задан — «внешнее изменение» отдельной задачей (без await).
    if let Some(t) = &ticket {
        for b in t.set_tx(&tx) {
            let c = core.clone();
            tokio::spawn(async move { super::credit_event::external(&c, &b).await });
        }
    }
    let text = format!(
        "{} {qty} {}: {} → {}, хеш {tx}{timing}",
        deal, asset.ticker, from.0, to.0
    );
    deps.log(
        Level::Info,
        "core.transfer_sent",
        Some(&from.0),
        &text,
        None,
    )
    .await;
    let tg = crate::notify::human::Msg::new(crate::notify::human::INFO, "Перевод отправлен")
        .line(format!(
            "{} {} {}",
            crate::notify::human::qty(qty),
            asset.ticker,
            crate::notify::human::route(&from.0, &to.0)
        ))
        .kv("Транзакция", crate::notify::human::addr(&tx))
        .id(deal)
        .render();
    deps.notify("deal.transfer_sent", Some(&from.0), &tg).await;
    // 2. Ждём зачисления на получателе: событие или опрос (transfer_credit.rs).
    let leg = super::transfer_credit::Leg {
        deal,
        from,
        to,
        asset,
        network: net_to,
        tx,
        started,
    };
    if indexed && let Some(wire) = gw_from.withdrawal_wire(&created, &sent) {
        claim.expected = super::credit_expect::wire_without_tax(
            wire,
            super::transfer_tax::pct(core, to, asset, carry).ok(),
            units,
        );
    }
    let credited = if let Some(receipt) = claimed {
        super::transfer_credit::done(
            core,
            &leg,
            &receipt,
            Utc::now(),
            "подтверждённая запись Poloniex по хешу Gate",
        )
        .await;
        super::transfer_credit::to_trading(core, &leg, &gw_to, &receipt).await;
        *receipt
    } else {
        Box::pin(super::transfer_credit::wait_with_units(
            core,
            &leg,
            gw_to.clone(),
            ticket,
            units,
            Some(&claim),
        ))
        .await?
    };
    // Решение 413: снимок посторонних (если чтение кончилось) — к хешу вывода, для записи зачисления сделки.
    super::credit_base::bind(base, deal, to, sent.tx_hash.as_deref());
    // Решение 118 (Я-3): дошло меньше ожидаемого больше допуска — монета в ручной чёрный список.
    let (f, a) = (&net_from, credited.amount);
    // Решение 247, п. Ж: комиссия вывода — из ответа площадки (статус вывода, иначе ответ на создание).
    let fee = sent.fee.as_ref().or(created.fee.as_ref());
    let proof = super::credit_shortfall::CreditProof {
        accepted_id: &created.venue_ref,
        sender: &sent,
        receiver: &credited,
        wallet: &gw_to,
    };
    super::credit_shortfall::check(
        core,
        deal,
        from,
        to,
        asset,
        f,
        if prepared_network.is_some() {
            sent.amount
        } else {
            qty
        },
        a,
        fee,
        Some(proof),
        units,
        carry,
    )
    .await;
    Ok((sent, credited, None))
}

#[path = "cex_receipt.rs"]
mod cex_receipt;
