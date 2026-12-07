//! Файл: core/usdt_return_circle.rs
//! Что делает: возврат выручки сделки с площадки DEX, чья монета не единица учёта (base_dex — USDC), на биржу покупки —
//! путём возврата денежного круга (решение арбитра 29.11.2026, аудит USDT/USDC): вывод USDC с кошелька на биржу круга →
//! торговый счёт → IOC USDC→USDT (settlement_path::run, Leg::Return — тот же исполнитель, ID и сверка, что у круга).
//! Прямого перегона USDC как USDT нет (usdt_return.rs route_asset → settlement::direct_return), поэтому раньше такая
//! часть всегда кончалась «не вернулись». Путь круга недоступен (рынок не собран, нет кошелька, нет спроса) — честная
//! причина, дальше как у обычного перегона: повтор или «не вернулись».
//! Итог (Relayed): ушло — USDT, которыми эта выручка записана в итог сделки (proceeds_ledger::ledger_of), зачислено —
//! USDT после конверсии, газ кошелька — в USDT; затраты возврата = ушло − зачислено + газ (deal_return_cost.rs).
//! Затраты этого возврата для оценки — usdt_return_circle_cost.rs.
//! Решение владельца 30.11.2026: конверсия USDC → USDT не прошла по нашей цене (отказ до ордера по лимиту или IOC с
//! остатком выше пыли) — ошибка с отметкой части (settlement_convert_part.rs), без повторов: «Ручное управление» и
//! Telegram с тремя кнопками; USDT частичного IOC засчитываются в возврат, в запись — только остаток.
//! Поручение пути хранится под ключом «<сделка>u»: повтор и «Перегнать» продолжают сохранённый путь (вывод
//! не уходит второй раз).
//! Кто вызывает: usdt_return_job.rs (Job::start), usdt_return_attempt.rs (attempt), relay.rs, usdt_return_quote.rs.
//! От чего зависит: settlement_market.rs (Market), settlement_path.rs (run, get), settlement_quotes.rs (sell_point),
//! ledger_rate.rs, proceeds_ledger.rs, deal_return_cost.rs (Relayed, fee_usd), fills.rs (usdt), gas_ticker.rs.
//! Настройки: нет своих (venue.quote_asset, dex.settlement_contract — через Market).

use rust_decimal::Decimal;

use super::deal::Deal;
use super::deal_return_cost::Relayed;
use super::engine::Core;
use super::op_error::OpError;
use super::settlement_market::Market;
use super::settlement_path::{Leg, Plan};
use super::types::{Cost, DexAccountId, Direction, VenueId};
use crate::settings::evm_profiles::LEDGER_QUOTE;

/// Что делает: возврат с `from` на `to` идёт путём круга: монета `from` не единица учёта, `from` — DEX и рынок круга
/// DEX `from` × биржа `to` собирается. Принимает: ядро, откуда, куда. Ошибок нет.
pub fn applies(core: &Core, from: &VenueId, to: &VenueId) -> bool {
    super::settlement_market::ticker(core, from).is_ok_and(|q| q != LEDGER_QUOTE)
        && super::daily_venue::is_dex(core, &from.0)
        && Market::new(core, from, to).is_ok()
}

/// Известный исход части проверяется до выбора нового маршрута, даже когда после перезапуска рынок ещё не загружен.
pub(super) async fn prior(
    core: &Core,
    deal: &str,
    (from, to): (&VenueId, &VenueId),
) -> Result<Option<Relayed>, OpError> {
    // После восстановления устаревшего общего снимка сначала сверить независимый итог этой части.
    if let Some(row) =
        super::settlement_part_checkpoint::get(&core.inner.deps.db, deal, from).await?
    {
        if row.pm.to != *to {
            return Err(OpError::from(
                "Площадка назначения изменилась после ручной конверсии".to_owned(),
            ));
        }
        if let Some(live) = super::engine::lk(&core.inner.deals).get_mut(deal) {
            row.apply(live);
        }
        if row.state.finished() {
            return Ok(Some(Relayed {
                sent: row.pm.sent,
                credited: row.pm.credited,
                fee_usd: row.pm.fee_usd,
                fee_note: None,
            }));
        }
        return Err(OpError::from(format!(
            "{}: сохранён результат попытки {}, требуется ручное решение",
            super::settlement_convert_part::PREFIX,
            row.pm.miss.market_n
        )));
    }
    Ok(None)
}

/// Что делает: вернуть `amount` (монета `from`) сделки `deal` на биржу `to` путём круга. Принимает: ядро, сделку,
/// откуда, куда, кошелёк (None — кошелёк сделки), сумму. Возвращает: Relayed (ушло — в USDT учёта). Ошибки: рынок
/// круга не собран, нет кошелька, путь не дошёл до конверсии (причина пути), нет курса для оценки ушедшего.
pub async fn relay(
    core: &Core,
    deal: &Deal,
    (from, to): (&VenueId, &VenueId),
    acc: Option<&DexAccountId>,
    amount: Decimal,
) -> Result<Relayed, OpError> {
    let m = Market::new(core, from, to)?;
    m.accounting()?;
    let wallet = acc
        .cloned()
        .or_else(|| deal.dex_account.clone())
        .ok_or_else(|| {
            OpError::from("нет кошелька DEX сделки для возврата путём денежного круга".to_string())
        })?;
    // Направление пути: «купить» на бирже возврата, «продать» на DEX; монета — расчётный токен сети (сеть рынка).
    let direction = Direction {
        asset: m.asset.clone(),
        buy_on: to.clone(),
        sell_on: from.clone(),
    };
    let mut plan = Plan {
        // Ключ поручения — «<сделка>u», как ID обычного возврата (короткий: из него адаптеры биржи строят свои ID).
        deal: format!("{}u", deal.id),
        direction,
        cex: m.cex.clone(),
        wallet,
        leg: Leg::Return {
            available_amount: amount,
            minimum_price: Decimal::ZERO,
        },
    };
    // Сохранённый путь (повтор после сбоя) — продолжаем его же поручение; нового — цена по стакану сейчас.
    let mut gas = Vec::new();
    let path = match super::settlement_path::get(&core.inner.deps.db, &plan).await? {
        Some(saved) => {
            if !saved.permits(&saved.plan, &m)
                || saved.plan.wallet != plan.wallet
                || saved.plan.direction != plan.direction
                || saved.plan.cex != plan.cex
            {
                return Err(OpError::from(
                    "Изменились реквизиты исходного пути возврата".to_string(),
                ));
            }
            plan = saved.plan.clone();
            if saved.steps_confirmed() {
                Ok(saved)
            } else {
                let binding = saved.accounts.as_ref().ok_or_else(|| OpError::from("В архивном пути возврата отсутствует исходная привязка счетов; требуется ручная сверка".to_owned()))?;
                let accounts =
                    super::settlement_accounts::Accounts::read(core, &m, &plan.wallet).await?;
                accounts
                    .run_part(
                        core,
                        binding,
                        Box::pin(super::settlement_path::run(core, &plan, &mut gas)),
                    )
                    .await
            }
        }
        None => {
            let q = super::settlement_quotes::sell_point(core, &m, amount)
                .await
                .map_err(|e| e.to_string())?;
            plan.leg = Leg::Return {
                available_amount: amount,
                minimum_price: q.limit_price,
            };
            let accounts =
                super::settlement_accounts::Accounts::read(core, &m, &plan.wallet).await?;
            let binding = accounts.binding();
            let path = super::settlement_path::Path {
                market: Some(m.clone()),
                plan: plan.clone(),
                accounts: Some(binding.clone()),
                conversion: None,
                movement: None,
                to_trading: None,
            };
            super::settlement_recovery::save(&core.inner.deps.db, &path, None).await?;
            accounts
                .run_part(
                    core,
                    &binding,
                    Box::pin(super::settlement_path::run(core, &plan, &mut gas)),
                )
                .await
        }
    };
    let wasted = gas_usd(core, from, &m, &gas).await;
    // Решение владельца 30.11.2026: конверсия не прошла по нашей цене (до ордера или IOC с остатком выше пыли) — как у
    // сделки круга (settlement_convert_miss.rs returned), дальше — «Ручное управление» без повторов
    // (settlement_convert_part.rs).
    let limit = match plan.leg {
        Leg::Return { minimum_price, .. } => minimum_price,
        Leg::Fund { .. } => Decimal::ZERO,
    };
    let back =
        super::settlement_convert_miss::returned(core, &m, &plan, path, limit, false).await?;
    let credited_quote = back.credited;
    let moving = back
        .movement
        .as_ref()
        .ok_or_else(|| OpError::from("нет перевода пути возврата".to_string()))?;
    let sent_raw = moving.sent.amount;
    let sent = match super::proceeds_ledger::ledger_of(deal, from, sent_raw) {
        Some(v) => v,
        None => super::ledger_rate::to_ledger(core, from, sent_raw).await?,
    };
    let fee =
        super::deal_return_cost::fee_usd(core, from, &m.asset.ticker, moving.sent.fee.as_ref())
            .await;
    let (fee_usd, fee_note) = match (fee, wasted) {
        (Ok(f), Ok(w)) => (Some(f.unwrap_or_default() + w), None),
        (Err(e), _) | (_, Err(e)) => (
            None,
            Some(format!("газ возврата не пересчитан в {LEDGER_QUOTE}: {e}")),
        ),
    };
    if let Some(miss) = back.miss {
        let pm = super::settlement_convert_part::PartMiss {
            miss,
            market: m.clone(),
            path: plan.deal.clone(),
            amount,
            to: to.clone(),
            sent,
            credited: credited_quote,
            fee_usd,
        };
        let credited_usdc = moving.credit.amount;
        return Err(
            super::settlement_convert_part::mark(core, &deal.id, from, pm, credited_usdc).await,
        );
    }
    Ok(Relayed {
        sent,
        credited: credited_quote,
        fee_usd,
        fee_note,
    })
}

/// Что делает: relay по id сделки из учёта ядра. Принимает: ядро, id сделки, откуда, куда, кошелёк, сумму.
/// Возвращает и ошибки: как relay; сделки нет в учёте — ошибка.
pub async fn relay_for(
    core: &Core,
    deal: &str,
    way: (&VenueId, &VenueId),
    acc: Option<&DexAccountId>,
    amount: Decimal,
) -> Result<Relayed, OpError> {
    if let Some(result) = prior(core, deal, way).await? {
        return Ok(result);
    }
    let d = super::engine::lk(&core.inner.deals)
        .get(deal)
        .cloned()
        .ok_or_else(|| OpError::from(format!("сделки {deal} нет в учёте")))?;
    relay(core, &d, way, acc, amount).await
}

/// Газ неудачных попыток вывода пути (откаты) — в USDT. Ошибки: нет тикера газа или живой цены.
async fn gas_usd(
    core: &Core,
    from: &VenueId,
    m: &Market,
    gas: &[super::deal_gas::Wasted],
) -> Result<Decimal, String> {
    let mut total = Decimal::ZERO;
    if gas.is_empty() {
        return Ok(total);
    }
    let g = super::gas_ticker::at(&core.inner.deps.settings, from)?;
    for w in gas.iter().filter(|w| !w.bnb.is_zero()) {
        let c = Cost::new(w.kind, w.bnb, g.clone(), false);
        total += super::fills::usdt(core, from, &m.asset.ticker, Decimal::ONE, &c).await?;
    }
    Ok(total)
}
