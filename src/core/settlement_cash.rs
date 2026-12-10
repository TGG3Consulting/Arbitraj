//! Файл: core/settlement_cash.rs.
//! Что делает: вычисляет фактические дебет и кредит, ставит либо сверяет IOC.
//! Решение владельца 30.11.2026 (T-SETTLE-IOC): цена обратной конверсии хуже нашего лимита до отправки — ошибка с
//! префиксом PRICE_MISS (по нему круг уводит сделку в «Ручное управление», settlement_convert_miss.rs, без повторов);
//! convert_market — конверсия по рынку кнопкой «Конвертировать по рынку» (лимит — самый глубокий уровень стакана на
//! объём, без нашей границы; тот же журнал шага и ID ордера до POST).
//! Кто вызывает: исполнитель поручения (settlement_path.rs), settlement_convert_manual.rs (convert_market).
//! От чего зависит: результат биржи, комиссия и баланс.
//! Живой дефект 30.11.2026 (сделка 20261130124614370TOSHI): BingX отдал cummulativeQuoteQty с шумом float
//! ("268.87543800000003" при 268.58 × 1.0011) — дебет «превысил» предел, исполненная конверсия висела в «ждём дальше».
//! Теперь сумма исполнения приходит в точности пары (gateway/pair_amount.rs: адаптер и settlement_effect.rs in_pair),
//! а настоящее превышение исполненного ордера — ошибка с префиксом OVER: сделка сразу в «Ручное управление».
//! Настройки: выключатели, резервы, dry.enabled.
use super::{settlement, settlement_effect as effect};
use crate::core::{
    engine::Core,
    types::{Side, TradeRequest, VenueId},
};
use crate::gateway::settlement_intent::SpotFill;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

/// Нетто обеих сторон одного подтверждённого ордера и неиспользованная сумма исходного актива.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CashFill {
    pub venue: VenueId,
    pub order_id: String,
    pub side: Side,
    pub debit: Decimal,
    pub credit: Decimal,
    pub unspent: Decimal,
}

/// Для Buy дебет/остаток — валюты учёта, кредит — расчётного актива. Для Sell дебет/остаток — расчётного актива, кредит — валюты учёта.
pub fn cash(
    m: &super::settlement_market::Market,
    fill: &SpotFill,
    budget: Decimal,
) -> Result<CashFill, String> {
    let trade = &fill.trade;
    let req = &trade.request;
    if !m.matches(&req.asset)
        || trade.venue_ref.is_empty()
        || trade.chain.is_some()
        || trade.filled_qty > req.qty
        || trade.filled_qty < Decimal::ZERO
        || fill.gross_quote < Decimal::ZERO
        || budget < Decimal::ZERO
        || trade.filled_qty.is_zero() != fill.gross_quote.is_zero()
    {
        return Err("Некорректный идентификатор или количество фактической конверсии".into());
    }
    let mut usdt = Decimal::ZERO;
    let mut usdc = Decimal::ZERO;
    for f in &trade.fees {
        if f.amount < Decimal::ZERO {
            return Err("Некорректная комиссия исполнения".into());
        }
        match f.asset.as_str() {
            s if s == m.cex_symbol() => {
                usdc = usdc
                    .checked_add(f.amount)
                    .ok_or("Комиссия расчётного актива вне диапазона")?
            }
            s if s == m.quote => {
                usdt = usdt
                    .checked_add(f.amount)
                    .ok_or("Комиссия валюты учёта вне диапазона")?
            }
            _ if f.amount.is_zero() => {}
            _ => {
                return Err(format!(
                    "Требуется оценка фактически списанной комиссии {} {}",
                    f.amount, f.asset
                ));
            }
        }
    }
    let (debit, credit) = match req.side {
        Side::Buy => (
            fill.gross_quote.checked_add(usdt),
            trade.filled_qty.checked_sub(usdc),
        ),
        Side::Sell => (
            trade.filled_qty.checked_add(usdc),
            fill.gross_quote.checked_sub(usdt),
        ),
    };
    let debit = debit.ok_or("Дебет конверсии вне диапазона")?;
    let credit = credit.ok_or("Кредит конверсии вне диапазона")?;
    let unspent = budget
        .checked_sub(debit)
        .ok_or("Остаток конверсии вне диапазона")?;
    if credit < Decimal::ZERO || unspent < Decimal::ZERO {
        // Ордер уже исполнен (факт биржи) — повтор прохода сверит тот же итог и снова упрётся сюда, поэтому не «ждём»,
        // а сразу «Ручное управление» с цифрами (settlement_run.rs follow → over). Шум float биржи сюда не доходит:
        // gross_quote уже в точности пары (settlement_effect.rs in_pair, gateway/pair_amount.rs).
        let (out, inc) = match req.side {
            Side::Buy => (m.quote.as_str(), m.cex_symbol()),
            Side::Sell => (m.cex_symbol(), m.quote.as_str()),
        };
        return Err(format!(
            "{OVER}: ордер {} на {} исполнен — списано {debit} {out} при пределе этапа {budget} {out}, получено {credit} {inc} (комиссии: {})",
            trade.venue_ref,
            req.venue.0,
            fees_text(&trade.fees)
        ));
    }
    Ok(CashFill {
        venue: req.venue.clone(),
        order_id: trade.venue_ref.clone(),
        side: req.side,
        debit,
        credit,
        unspent,
    })
}

/// Начало текста отказа «исполненная конверсия вышла за средства этапа» (ордер уже исполнен: комиссия или дебет больше
/// предела этапа, либо комиссия больше полученного). Сделка — сразу в «Ручное управление» (settlement_run.rs follow).
pub const OVER: &str = "Исполненная конверсия вышла за средства этапа";

/// Что делает: отказ «исполненная конверсия вышла за средства этапа» (OVER). Принимает: текст ошибки. Ошибок нет.
pub fn over(e: &str) -> bool {
    e.contains(OVER)
}

/// Комиссии исполнения строкой «сумма валюта, …» (нет — «нет»). Ошибок нет.
fn fees_text(fees: &[crate::core::types::Fee]) -> String {
    if fees.is_empty() {
        return "нет".into();
    }
    fees.iter()
        .map(|f| format!("{} {}", f.amount, f.asset))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Начало текста отказа «цена продажи расчётного актива ниже нашего лимита» (до отправки ордера).
pub(super) const FREE_MISS: &str = "До отправки IOC недостаточно свободного остатка";

pub const PRICE_MISS: &str = "Цена продажи расчётного актива ниже допустимого лимита";

/// Что делает: отказ конверсии — цена хуже нашего лимита до отправки. Принимает: текст ошибки. Ошибок нет.
pub fn price_miss(e: &str) -> bool {
    e.starts_with(PRICE_MISS)
}

/// Первая отправка проверяет текущий стакан, счёт, лимит и политику торгов.
/// После перезапуска сверяется только ранее отправленный запрос, даже если книга или баланс изменились.
/// quantity — желаемое количество расчётного актива; budget — максимум списания в валюте стороны.
pub async fn convert(
    core: &Core,
    deal: &str,
    m: &super::settlement_market::Market,
    side: Side,
    quantity: Decimal,
    budget: Decimal,
    price_bound: Decimal,
) -> Result<CashFill, String> {
    if price_bound <= Decimal::ZERO {
        return Err("Нет условий исполнимого денежного шага конверсии".into());
    }
    convert_in(core, deal, m, side, (quantity, budget), Some(price_bound)).await
}

/// Что делает: продажа расчётного актива по рынку (кнопка «Конвертировать по рынку»): IOC с лимитом самого глубокого
/// уровня стакана на объём (settlement::sell_within), без нашей границы цены. `deal` — свой ключ попытки (журнал шага
/// и ID ордера до POST, повтор нажатия сверяет тот же ордер). Принимает: ядро, ключ, рынок, количество. Возвращает:
/// факт конверсии. Ошибки: как у convert.
pub async fn convert_market(
    core: &Core,
    deal: &str,
    m: &super::settlement_market::Market,
    quantity: Decimal,
) -> Result<CashFill, String> {
    // Денежный шаг проходит через несколько task-local подписанта: передаём только указатель
    // на его машину состояний, включая случай, когда путь остановится ещё до чтения ордера.
    Box::pin(convert_in(
        core,
        deal,
        m,
        Side::Sell,
        (quantity, quantity),
        None,
    ))
    .await
}

/// Общий исполнитель convert / convert_market. price_bound None — без нашей границы (только продажа).
async fn convert_in(
    core: &Core,
    deal: &str,
    m: &super::settlement_market::Market,
    side: Side,
    (quantity, budget): (Decimal, Decimal),
    price_bound: Option<Decimal>,
) -> Result<CashFill, String> {
    let cex = &m.cex;
    let deps = &core.inner.deps;
    let gw = deps.gw.get_as(cex, None).await.map_err(|e| e.message)?;
    if !gw.supports_settlement_order()
        || deal.is_empty()
        || budget <= Decimal::ZERO
        || (price_bound.is_none() && side == Side::Buy)
    {
        return Err("Нет условий исполнимого денежного шага конверсии".into());
    }
    let req = match effect::previous_order(&deps.db, m, deal, cex, side)
        .await
        .map_err(|e| e.message)?
    {
        Some(req) => req,
        None => {
            super::executor::buy_gate(core)?;
            if !super::registry_sync::enabled(core, cex) {
                return Err("Исходная биржа выключена".into());
            }
            let row = m.network(core, side == Side::Buy)?;
            let plan = if side == Side::Sell {
                settlement::sell_within(core, m, quantity.min(budget)).await?
            } else {
                settlement::preview(core, m, side, quantity).await?
            };
            let (ticker, required) = if side == Side::Buy {
                if price_bound.is_some_and(|b| plan.limit_price > b) {
                    return Err("Цена покупки расчётного актива превысила допустимый лимит".into());
                }
                (m.quote.as_str(), plan.limit_quote)
            } else {
                // Решение владельца 30.11.2026: цифры отказа — в хронологию записи «Ручное управление».
                if let Some(b) = price_bound.filter(|b| plan.limit_price < *b) {
                    return Err(format!(
                        "{PRICE_MISS}: лимит {b}, по стакану на {} {} — до {} (цена уровня, до которого дошёл бы объём)",
                        plan.order_amount,
                        m.cex_symbol(),
                        plan.limit_price
                    ));
                }
                (m.cex_symbol(), plan.net_asset)
            };
            if required > budget {
                return Err(format!(
                    "Для конверсии требуется {required} {ticker}, предел этапа {budget} — ордер не ставился"
                ));
            }
            let balance = gw
                .balance(ticker)
                .await
                .map_err(|e| format!("{}: балансы: {}", cex.0, e.message))?;
            let free = balance.as_ref().map(|b| b.free).unwrap_or_default();
            let free = if side == Side::Buy {
                super::usdt_hold::spendable(
                    free,
                    &super::usdt_hold::held_except(core, cex, None, Some(deal)),
                )
            } else {
                free
            };
            require_free(
                &cex.0,
                ticker,
                required,
                budget,
                free,
                balance.map(|b| b.locked),
            )?;
            TradeRequest {
                venue: cex.clone(),
                asset: row.asset,
                side,
                qty: plan.order_amount,
                worst_price: plan.limit_price,
                deal_id: deal.into(),
                route: None,
                exit_position: side == Side::Sell,
                remeasure: None,
            }
        }
    };
    m.ensure(core)?;
    let check = m.guard(core, &m.asset, side == Side::Buy);
    let spot = gw.clone();
    let pair = m.clone();
    let fill = crate::gateway::settlement_intent::checked(
        move |key| {
            check(key)?;
            if !spot.matches_settlement_order(key, pair.cex_symbol(), &pair.quote) {
                return Err(crate::gateway::errors::GatewayError::new(
                    crate::gateway::errors::ErrorCode::BadResponse,
                    Some(pair.cex.clone()),
                    "Подготовленный ордер относится к другой торговой паре",
                ));
            }
            Ok(())
        },
        effect::order(core, m, gw.clone(), req),
    )
    .await
    .map_err(|e| e.message)?;
    cash(m, &fill, budget)
}

pub(super) fn require_free(
    venue: &str,
    ticker: &str,
    required: Decimal,
    budget: Decimal,
    free: Decimal,
    locked: Option<Decimal>,
) -> Result<(), String> {
    if required <= free {
        return Ok(());
    }
    let row = locked
        .map(|v| format!("заблокировано {v}"))
        .unwrap_or_else(|| "актив отсутствует в ответе".into());
    Err(format!(
        "{FREE_MISS}: {venue} требует {required} {ticker}, у этапа {budget}, свободно для сделки {free}, {row}"
    ))
}
