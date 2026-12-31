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
//! Решение 770: продажа на DEX за валюту возврата R (Deal.cash.dex_out) — граница в R, по K входа сделки (sold_rate).
//! Решение 751: of_at даёт и цену порога биржи (Remeasure.limit, limit): средняя заявки может пройти порог, а последняя нужная строка
//! самого полного стакана — быть дешевле него; лимит ордера не ставится ниже этой цены (core/deep_book_rule.rs guard).
//! Кто вызывает: core/sell.rs (market_guarded; sell_or_stuck — PROFITABLE_OPEN, sell_after_relay — PROFITABLE),
//! core/stuck.rs, core/relay_here.rs, core/executor.rs (частичная покупка — PROFITABLE_OPEN).
//! От чего зависит: deal.rs, sell_rest.rs, relay_part.rs (of_at), credit_shortfall.rs (shortfall_pct), types (Remeasure).
//! Настройки: нет (пороги — у вызывающих: stuck.max_loss_pct, stuck.relay_max_loss_pct).

use rust_decimal::Decimal;

use crate::core::types::Remeasure;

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
/// (trade_ops::deal_quote — котировка × количество минус затраты вне цены), выход до затрат, порог. Возвращает: None — пере-замера нет; Some(F) — повтор с minOut от реального выхода R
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
/// своей сети, курса USDC↔USDT нет — то же, что of. Решение 661: у ОСТАТКА после частичной продажи порог считается от его
/// себестоимости (sell_rest.rs): выручка чистыми не ниже E × количество × (1 − порог / 100); себестоимость не известна —
/// None, пере-замера нет; покупки нет — как of. Предел «не хуже лучшей площадки» (relay_here::sell_compared) приходит
/// тем же порогом. Принимает: ядро и как of. Ошибок нет.
pub async fn of_at(
    core: &super::engine::Core,
    deal: &Deal,
    value: Decimal,
    gross: Decimal,
    g: Guard,
) -> Option<Remeasure> {
    use super::sell_rest::{Cost, cost, is_rest};
    // Решение 770: продажа на DEX за валюту R — value и gross в валюте сети, а наименьший выход R адаптер сверит в ней самой.
    let rate = sold_rate(deal)?;
    let out = |floor: Decimal| if rate == Decimal::ONE { floor } else { floor / rate };
    super::closed_rule::decided(deal, g); // Решение 670: по какому правилу решена продажа — повтору после невхода.
    // Решение 751: цена порога нужна только лимитному ордеру биржи; у DEX запрос прежний.
    let cex = super::trade_ops::kind(core, &deal.at) == Ok(crate::gateway::contract::VenueKind::Cex);
    // Решение 770: порог посчитан в валюте сети, а лимит биржи — цена её пары.
    let pair = cex.then(|| super::deal_cash::rate_at(deal, &super::deal_cash::sold_at(deal))).flatten();
    let price = |v_min: Decimal| limit(deal, value, gross, v_min).and_then(|p| Some(if pair? == Decimal::ONE { p } else { p / pair? }));
    let whole = || {
        let mut r = of(deal, value, gross, g)?;
        r.floor = out(r.floor);
        r.limit = v_deal(deal, g).and_then(price);
        Some(r)
    };
    let (Guard::MaxLoss(max) | Guard::Open(max), true) = (g, is_rest(deal)) else {
        return whole();
    };
    match cost(core, deal) {
        Cost::NoBuy => whole(),
        Cost::Unknown(_) => None,
        Cost::Per(e) => {
            let base = e * super::relay_part::qty(deal);
            let v_min = base - max * base / Decimal::ONE_HUNDRED;
            Some(Remeasure {
                floor: out((gross + v_min - value).max(Decimal::ZERO)),
                tax_seen_pct: tax_seen_pct(deal),
                any_executor: matches!(g, Guard::Open(_)),
                // «Итог сделки ≥ 0» требует и порога всей сделки (sell_here_ok.rs holds): при пороге 0 — большее из двух, если котировка
                // прошла и его; решено по себестоимости остатка («Порог убытка» = 0) — только она.
                limit: v_deal(deal, g).filter(|_| max.is_zero()).and_then(|v| price(v.max(v_min))).or(price(v_min)),
            })
        }
    }
}

/// Сколько единиц учёта стоит единица валюты, за которую DEX продаёт монету сделки: 1 — за валюту сети или продаёт биржа. None — курса в снимке сделки нет:
/// границу не перевести, пере-замера нет. Ошибок нет.
fn sold_rate(deal: &Deal) -> Option<Decimal> {
    let cash = deal.cash.as_ref();
    let Some((cash, r)) = cash.and_then(|c| Some((c, c.dex_out.as_ref()?))).filter(|_| deal.at == deal.direction.sell_on) else {
        return Some(Decimal::ONE);
    };
    cash.to_unit(&deal.at, &r.ticker, Decimal::ONE).ok().filter(|k| *k > Decimal::ZERO)
}

/// Решение 751: выручка чистыми, при которой убыток сделки равен порогу. None — порога нет или вложено 0. Ошибок нет.
fn v_deal(deal: &Deal, g: Guard) -> Option<Decimal> {
    let (Guard::MaxLoss(max) | Guard::Open(max)) = g else { return None };
    let lost = max * deal.invested / Decimal::ONE_HUNDRED;
    (deal.invested > Decimal::ZERO).then(|| deal.invested + deal.spent - deal.proceeds - lost)
}

/// Решение 751: цена, при которой продажа этого ордера даёт чистыми ровно `v_min`: средняя минус запас выручки на монету. Комиссия
/// берётся как в котировке — при цене ниже она меньше (в безопасную сторону). Количество — ордера (под пределом части), не всей
/// сделки. Принимает: как of_at и наименьшую выручку. Возвращает: None — котировка порог не прошла или количество 0. Ошибок нет.
fn limit(deal: &Deal, value: Decimal, gross: Decimal, v_min: Decimal) -> Option<Decimal> {
    let sold = super::relay_part::qty(deal);
    let avg = gross.checked_div(deal.qty)?;
    let spare = (value - v_min).checked_div(sold)?;
    (spare >= Decimal::ZERO).then(|| (avg - spare).max(Decimal::ZERO))
}

/// Условия пере-замера для запроса: граница (floor), налог, наблюдённый в сети (tax_seen_pct), и признак «любой
/// исполнитель» (t81: только у Guard::Open). Принимает: как floor. Возвращает: None — пере-замера нет. Ошибок нет.
pub fn of(deal: &Deal, value: Decimal, gross: Decimal, g: Guard) -> Option<Remeasure> {
    floor(deal, value, gross, g).map(|floor| Remeasure {
        floor,
        tax_seen_pct: tax_seen_pct(deal),
        any_executor: matches!(g, Guard::Open(_)),
        limit: None,
    })
}

/// Налог перевода, наблюдённый в сети в этой сделке, %: последний перевод монеты сделки на площадку, где она сейчас
/// (deal.transfers — парами «вывод, зачисление», fills.rs): ожидалось = отправлено − комиссия вывода из ответа
/// площадки (Transfer.fee, только если она в этой монете; иначе не вычитается — вся недостача считается налогом, в
/// безопасную сторону), недостача зачисления от ожидаемого (credit_shortfall::shortfall_pct). None — перевода нет или
/// недостачи нет. Ошибок нет.
pub fn tax_seen_pct(deal: &Deal) -> Option<Decimal> {
    let coin = &deal.direction.asset.ticker;
    let (pairs, _) = deal.transfers.as_chunks::<2>();
    let pair = pairs.iter().rev().find(|p| {
        p[1].venue == deal.at && &p[0].asset.ticker == coin && p[0].venue != p[1].venue
    })?;
    let (sent, got) = (&pair[0], &pair[1]);
    let fee = sent
        .fee
        .as_ref()
        .filter(|f| &f.asset == coin)
        .map_or(Decimal::ZERO, |f| f.amount);
    super::credit_shortfall::shortfall_pct(sent.amount - fee, got.amount)
}
