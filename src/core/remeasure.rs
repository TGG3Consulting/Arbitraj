//! Файл: core/remeasure.rs
//! Что делает: решение 247 (Тигран 10.11: согласовано; живой случай PIG 09.11, сделка 20261109202626272PIG — каждая
//! продажа DEX откатывалась «minOut»: minOut = ожидаемое по модели налога × (1 − допуск), а реальный выход ниже) —
//! граница пере-замера для продажи: наименьший реальный выход продажи R (USDT), при котором адаптер DEX после отката
//! пробы по minOut повторяет продажу с minOut от R (TradeRequest.remeasure). Граница — тот же порог убытка, по
//! которому ядро решило продать: убыток deal.loss_pct_if(R − затраты вне цены) ≤ порога. Новых настроек нет.
//! Налог, наблюдённый в сети (новые факты PIG 09.11: перевод w2 → пул удержал ровно 5.0 %, проба налога дала 4.0003 %,
//! симуляция до покупки — выход 102.16 при реальном ~101.1): tax_seen_pct — недостача зачисления вывода этой сделки
//! (отправлено минус комиссия вывода из ответа биржи, если она в монете; иначе вся недостача) — передаётся адаптеру,
//! граница выхода при пере-замере не выше выхода модели при этом налоге (TradeRequest.remeasure, types/trade.rs).
//! t81 (дополнение к 247 п. Г, Тигран 10.11: согласовано): у путей, где пере-замер добавил t78 (первая продажа сделки,
//! «Вернуть боту», частичная покупка, «Ожидание» по истечении stuck.wait_ms), — порог PROFITABLE_OPEN: та же граница, и
//! признак Remeasure.any_executor — адаптер DEX может исполнить продажу и агрегатором (без пере-замера), если так
//! настроен и его маршрут лучше; у остальных путей с пере-замером признака нет — только свой сборщик (п. Г, как было).
//! Решение арбитра 29.11.2026 (аудит USDT/USDC): площадка в другой монете (base_dex — USDC) — граница в её монете по
//! курсу к единице учёта (floor_in, of_at).
//! Кто вызывает: core/sell.rs (market_guarded; sell_or_stuck — PROFITABLE_OPEN, sell_after_relay — PROFITABLE),
//! core/stuck.rs, core/relay_here.rs, core/executor.rs (частичная покупка — PROFITABLE_OPEN).
//! От чего зависит: deal.rs, ledger_rate.rs (of_at), credit_shortfall.rs (shortfall_pct), types (Remeasure).
//! Настройки: нет (пороги — у вызывающих: stuck.max_loss_pct, stuck.relay_max_loss_pct).

use rust_decimal::Decimal;

use crate::core::types::{Remeasure, Transfer};

use super::deal::Deal;

/// Разрешён ли пере-замер продажи и при каком пороге.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guard {
    /// Пере-замера нет (как до решения 247): продажа по рынку не кнопкой и не автоматикой с порогом (sell::guard_of).
    /// t78: первая продажа сделки, «Вернуть боту», «Ожидание» по истечении stuck.wait_ms, частичная покупка — с порогом
    /// «итог ≥ 0» (t81: PROFITABLE_OPEN).
    Off,
    /// Кнопка человека (решение 235: без порогов убытка) — пере-замер всегда, граница 0.
    Any,
    /// Автоматика: убыток при реальном выходе не больше этого порога, % (stuck.max_loss_pct — «Порог убытка»;
    /// stuck.relay_max_loss_pct — продажа здесь в «Перегоне»; 0 — итог сделки ≥ 0, PROFITABLE: «Ожидание: стало выгодно»,
    /// продажа на цели после автоматического «Перегона»; пути t78 — Guard::Open, t81).
    MaxLoss(Decimal),
    /// t81 (дополнение к 247 п. Г, Тигран 10.11: согласовано): порог как MaxLoss, и продажу можно исполнить любым
    /// исполнителем DEX (Remeasure.any_executor = да): агрегатор, если адаптер так настроен и его маршрут лучше, — без
    /// пере-замера; свой сборщик — с пере-замером по этой границе. Только пути, где пере-замер добавил t78
    /// (PROFITABLE_OPEN): первая продажа сделки, «Вернуть боту», частичная покупка, «Ожидание» по истечении.
    Open(Decimal),
}

/// Порог «выгодно» (решение 47: итог сделки ≥ 0) как порог убытка 0 % — у продажи режима «Ожидание: стало выгодно»
/// (stuck.rs) и у продажи на цели сразу после автоматического «Перегона» (sell::sell_after_relay, дополнение 10.11);
/// пути t78 (первая продажа сделки, «Вернуть боту», частичная покупка, «Ожидание» по истечении) — PROFITABLE_OPEN (t81).
pub const PROFITABLE: Guard = Guard::MaxLoss(Decimal::ZERO);

/// t81 (дополнение к 247 п. Г, Тигран 10.11: согласовано): порог «итог сделки ≥ 0» у путей, где пере-замер добавил t78
/// (первая продажа сделки и «Вернуть боту» — sell::sell_or_stuck, частичная покупка — executor.rs, «Ожидание» по
/// истечении stuck.wait_ms — stuck.rs): граница та же, что у PROFITABLE, и продажа может идти агрегатором (Guard::Open).
pub const PROFITABLE_OPEN: Guard = Guard::Open(Decimal::ZERO);

/// Граница реального выхода продажи всего количества сделки. Принимает: сделку, оценку «продать сейчас» чистыми
/// (trade_ops::deal_quote — котировка × количество минус затраты вне цены), выход котировки до затрат (количество ×
/// средняя котировки), порог. Возвращает: None — пере-замера нет; Some(F) — повтор с minOut от реального выхода R
/// разрешён, если R ≥ F (F ≥ 0). Затраты вне цены (газ и т. п.) считаются теми же, что в котировке: при выходе R
/// чистыми будет R − (gross − value). Ошибок нет.
///
/// Вывод: loss_pct_if(v) ≤ max ⇔ v ≥ вложено + потрачено − выручка − max × вложено / 100 = v_min (deal.rs); значит
/// R ≥ v_min + (gross − value). Вложено 0 — loss_pct_if всегда 0 (deal.rs): порог 0 и выше — граница 0, ниже — нет.
pub fn floor(deal: &Deal, value: Decimal, gross: Decimal, g: Guard) -> Option<Decimal> {
    floor_in(deal, value, gross, g, Decimal::ONE)
}

/// Что делает: floor у площадки, чья монета не единица учёта (решение арбитра 29.11.2026, аудит USDT/USDC): value и
/// порог — в USDT, gross и выход R — в монете площадки; `rate` — USDT за единицу монеты площадки (ledger_rate.rs).
/// Оценка при выходе R: value + (R − gross) × rate (затраты те же) ≥ v_min ⇔ R ≥ gross + (v_min − value) / rate.
/// rate = 1 (BSC) — прежняя формула. Принимает: как floor и курс (> 0). Возвращает: как floor; курс ≤ 0 — None.
/// Ошибок нет.
pub fn floor_in(
    deal: &Deal,
    value: Decimal,
    gross: Decimal,
    g: Guard,
    rate: Decimal,
) -> Option<Decimal> {
    let max = match g {
        Guard::Off => return None,
        Guard::Any => return Some(Decimal::ZERO),
        Guard::MaxLoss(max) | Guard::Open(max) => max,
    };
    if deal.invested.is_zero() {
        return (max >= Decimal::ZERO).then_some(Decimal::ZERO);
    }
    if rate <= Decimal::ZERO {
        return None;
    }
    let v_min =
        deal.invested + deal.spent - deal.proceeds - max * deal.invested / Decimal::ONE_HUNDRED;
    Some((gross + (v_min - value) / rate).max(Decimal::ZERO))
}

/// Что делает: условия пере-замера продажи на площадке сделки (deal.at). Решение 516: валюта площадки — единица учёта
/// своей сети, курса USDC↔USDT нет — то же, что of. Принимает: ядро (не читается, сигнатура вызывающих) и как of.
/// Ошибок нет.
pub async fn of_at(
    _core: &super::engine::Core,
    deal: &Deal,
    value: Decimal,
    gross: Decimal,
    g: Guard,
) -> Option<Remeasure> {
    of(deal, value, gross, g)
}

/// Условия пере-замера для запроса: граница (floor), налог, наблюдённый в сети (tax_seen_pct), и признак «любой
/// исполнитель» (t81: только у Guard::Open). Принимает: как floor. Возвращает: None — пере-замера нет. Ошибок нет.
pub fn of(deal: &Deal, value: Decimal, gross: Decimal, g: Guard) -> Option<Remeasure> {
    floor(deal, value, gross, g).map(|floor| Remeasure {
        floor,
        tax_seen_pct: tax_seen_pct(deal),
        tax_fee_known: tax_fee_known(deal),
        any_executor: matches!(g, Guard::Open(_)),
    })
}

/// Последний перевод монеты сделки на площадку, где она сейчас (deal.transfers — парами «вывод, зачисление», fills.rs).
/// None — перевода нет. Ошибок нет.
fn last(deal: &Deal) -> Option<&[Transfer; 2]> {
    let coin = &deal.direction.asset.ticker;
    let (pairs, _) = deal.transfers.as_chunks::<2>();
    pairs
        .iter()
        .rev()
        .find(|p| p[1].venue == deal.at && &p[0].asset.ticker == coin && p[0].venue != p[1].venue)
}

/// Комиссия вывода из ответа площадки, если она в монете сделки. None — не сообщена или в другой монете. Ошибок нет.
fn coin_fee(deal: &Deal, sent: &Transfer) -> Option<Decimal> {
    let fee = sent.fee.as_ref()?;
    (fee.asset == deal.direction.asset.ticker).then_some(fee.amount)
}

/// Налог перевода, наблюдённый в сети в этой сделке, %: последний перевод (last): ожидалось = отправлено − комиссия
/// вывода (coin_fee; нет её — не вычитается: вся недостача считается налогом, в безопасную сторону для расчёта
/// продажи), недостача зачисления от ожидаемого (credit_shortfall::shortfall_pct). None — перевода нет или недостачи
/// нет. Ошибок нет.
pub fn tax_seen_pct(deal: &Deal) -> Option<Decimal> {
    let [sent, got] = last(deal)?;
    let fee = coin_fee(deal, sent).unwrap_or_default();
    super::credit_shortfall::shortfall_pct(sent.amount - fee, got.amount)
}

/// Решение 609: известна ли комиссия вывода последнего перевода в монете сделки — только тогда недостача доказывает налог
/// и по ней можно закрыть монету (exec/exit_gap.rs). На расчёт продажи не влияет. Ошибок нет.
pub fn tax_fee_known(deal: &Deal) -> bool {
    last(deal).is_some_and(|[sent, _]| coin_fee(deal, sent).is_some())
}
