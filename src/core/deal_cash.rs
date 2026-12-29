//! Файл: core/deal_cash.rs
//! Что делает: решение 770 — снимок валют сделки на момент входа (Deal.cash): валюта сети D, валюты пар, коэффициенты K и
//! план возврата с обменами. Возврат, повтор, ручная кнопка и восстановление берут валюту, адрес, сеть и K только отсюда:
//! смена настроек идущую сделку не меняет. None — у обеих сторон валюта одна, запись сделки прежняя.
//! - entry — снимок при открытии сделки: K обеих бирж из плана (или из памяти), в той же записи, что и сама сделка, до ордера; K нет — отказ;
//! - learn — биржа, которой в плане не было: её основная валюта и K дописываются один раз; уже записанное не меняется.
//!
//! Факт исполнения (таблица 4.3 проекта): цену пары, комиссию и выручку в D переводят только функции этого файла — по K снимка, один раз.
//! - value, buy_price, sold_value, net_value, fee_value — в D; price_at — цена покупки в валюте пары места: для правил биржи;
//! - uncounted — комиссия, которую не посчитать (монета не названа, K нет): пометка сделки;
//! - name — валюта сырой суммы для подписи. Снимка нет — число возвращается как есть, без единого вычисления.
//!
//! Кошелёк DEX берёт K биржи направления: при записи снимка её строки повторяются под именем площадки DEX.
//! Кто вызывает: core/deal.rs (поле Deal.cash); executor.rs (entry), relay.rs, manual_relay.rs (learn); fills.rs, proceeds_ledger.rs и все места
//! таблицы 4.3 (tests/money_sums_guard_770.rs). `dex_out`, `back` заполняет пакет П4.2.
//! От чего зависит: core/types (Asset, VenueId, Cash), cash_unit.rs (перевод), cash_rate.rs (память K), net_cash.rs (валюта сети).
//! Настройки: через cash_rate.rs и net_cash.rs — venue.quote_asset, venue.quote_list, dex.net_currency.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::types::{Asset, Cash, Mains, Side, TradeResult, Unit, VenueId};

use super::cash_rate;
use super::cash_unit::{self, NoRate, Rates};
use super::costs::Calc;
use super::deal::Deal;
use super::engine::Core;
use crate::settings::venue_quotes::K_MEASURE;

/// Снимок валют сделки.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DealCash {
    /// Валюта сети D — единица учёта.
    pub unit: String,
    /// Валюта пары покупки.
    pub buy: String,
    /// K входа по биржам и валютам.
    pub k: Vec<Rate>,
    /// Основные валюты площадок сделки: подпись Cash::Base читается без настроек. У площадки DEX — D.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub main: Vec<(VenueId, String)>,
    /// За что продаём по плану: валюта пары на бирже, D или R на DEX.
    pub sell: String,
    /// Продажа на DEX не за D: монета с адресом.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dex_out: Option<Asset>,
    /// План возврата; None — возврат не нужен.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back: Option<Back>,
    /// Куплено в валюте пары, а K для неё нет: в «вложено» не вошло. Не ноль — сделка итогом не закрывается (proceeds_ledger.rs).
    #[serde(default, skip_serializing_if = "Decimal::is_zero")]
    pub unpriced: Decimal,
}

/// Коэффициент K валюты на бирже, по которому сделка вошла.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rate {
    pub venue: VenueId,
    pub cur: String,
    pub k: Decimal,
    /// Введён человеком.
    pub manual: bool,
    /// Когда получен.
    pub at: DateTime<Utc>,
}

/// План возврата выручки.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Back {
    /// Валюта возврата R.
    pub cur: String,
    /// R с адресом и сетью.
    pub asset: Asset,
    /// Имя сети у биржи.
    pub net: String,
    /// Обмен до вывода.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<SwapPlan>,
    /// Обмен после прихода.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<SwapPlan>,
}

/// План одного обмена валют.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SwapPlan {
    pub at: VenueId,
    pub give: String,
    pub take: String,
    /// Базовая валюта пары обмена.
    pub base: String,
    /// Покупаем базовую (нет — продаём).
    pub buy: bool,
}

impl DealCash {
    /// Основная валюта площадки. Ошибки: NoRate — площадки в снимке нет.
    fn main(&self, venue: &VenueId) -> Result<&str, NoRate> {
        let main = self.main.iter().find(|(v, _)| v == venue).map(|(_, m)| m.as_str());
        main.ok_or_else(|| NoRate { venue: venue.clone(), cur: "основной валюты".into(), net: None })
    }

    /// Тикер валюты пары на площадке. Ошибки: NoRate — площадки в снимке нет.
    pub fn name<'a>(&'a self, venue: &VenueId, cash: &'a Cash) -> Result<&'a str, NoRate> {
        match cash {
            Cash::Base => self.main(venue),
            Cash::Named(t) => Ok(t),
            Cash::Token(x) => Ok(&x.0),
        }
    }

    /// Сумма валюты `cur` в D. Ошибки: NoRate.
    pub fn to_unit(&self, venue: &VenueId, cur: &str, sum: Decimal) -> Result<Decimal, NoRate> {
        cash_unit::to_unit(sum, venue, cur, &Rates::of_deal(self))
    }

    /// Дописывает площадку: основную валюту и K из `unit`; что уже записано — не меняется. `from` — чьи K: у площадки DEX — биржи направления.
    /// Ошибок нет.
    fn add(&mut self, venue: &VenueId, from: &VenueId, main: String, unit: &Unit) {
        if !self.main.iter().any(|(v, _)| v == venue) {
            self.main.push((venue.clone(), main));
        }
        for (cur, r) in unit.rates.of(from) {
            if !self.k.iter().any(|x| &x.venue == venue && x.cur == cur) {
                self.k.push(Rate { venue: venue.clone(), cur, k: r.k, manual: r.manual, at: r.at });
            }
        }
    }
}

/// Основная валюта площадки и у кого брать её K: DEX — D и биржа направления (`cex`), биржа — своя. None — не задана.
fn source<'a>(core: &Core, venue: &'a VenueId, d: &str, cex: Option<&'a VenueId>, base: &Mains) -> Option<(String, &'a VenueId)> {
    if super::daily_venue::is_dex(core, &venue.0) {
        return Some((d.to_string(), cex.unwrap_or(venue)));
    }
    base.get(venue).map(|m| (m.name.clone(), venue))
}

/// Биржа направления. Ошибок нет.
fn exchange<'a>(core: &Core, d: &'a crate::core::types::Direction) -> Option<&'a VenueId> {
    [&d.buy_on, &d.sell_on].into_iter().find(|v| !super::daily_venue::is_dex(core, &v.0))
}

/// Что делает: снимок валют новой сделки. Список валют не задан ни у одной её стороны — None: одно сравнение в памяти, запись прежняя.
/// Курсы — те, по которым посчитан план; план в одной валюте их не несёт — из памяти. Запросов нет. Принимает: ядро, направление, план.
/// Ошибки: валюта сети не задана; нет K валюты пары — ордер ставить нельзя: итог такой сделки не посчитать.
pub fn entry(core: &Core, d: &crate::core::types::Direction, plan: &Calc) -> Result<Option<Box<DealCash>>, String> {
    let unit = if let Some(c) = &plan.cash {
        c.unit.clone()
    } else {
        let Some(base) = cash_rate::listed(core) else {
            return Ok(None);
        };
        if ![&d.buy_on, &d.sell_on].into_iter().any(|v| base.get(v).is_some_and(|m| m.listed)) {
            return Ok(None);
        }
        Unit { rates: cash_rate::now(core, &super::net_cash::of_dir(core, d)?), base }
    };
    let mut cash = DealCash {
        unit: unit.d().to_string(),
        buy: String::new(),
        k: vec![],
        main: vec![],
        sell: String::new(),
        dex_out: None,
        back: None,
        unpriced: Decimal::ZERO,
    };
    let cex = exchange(core, d);
    for v in [&d.buy_on, &d.sell_on] {
        if let Some((main, from)) = source(core, v, &cash.unit, cex, &unit.base) {
            cash.add(v, from, main, &unit);
        }
    }
    let side = |v: &VenueId, c: &Cash| {
        let cur = cash.name(v, c).map_err(|e| e.to_string())?;
        cash.to_unit(v, cur, Decimal::ONE).map_err(|e| e.to_string())?;
        Ok::<_, String>(cur.to_string())
    };
    let (buy, sell) = (side(&d.buy_on, &d.buy_cash)?, side(&d.sell_on, &d.sell_cash)?);
    (cash.buy, cash.sell) = (buy, sell);
    Ok(Some(Box::new(cash)))
}

/// Снимок — в открытую сделку, до её первой записи. Ошибки: как у entry, текстом причины закрытия.
pub fn open(core: &Core, deal: &mut Deal, plan: &Calc) -> Result<(), String> {
    deal.cash = entry(core, &deal.direction, plan).map_err(|e| format!("валюты сделки не записаны: {e} — ордер не ставился"))?;
    Ok(())
}

/// План сделки пересчитан до покупки: K входа — его. План в одной валюте K не меняет. Ошибок нет: не собрать — прежний снимок.
pub fn renew(core: &Core, deal: &mut Deal, plan: &Calc) {
    if plan.cash.is_some()
        && let Ok(Some(new)) = entry(core, &deal.direction, plan)
    {
        deal.cash = Some(new);
    }
}

/// Что делает: дописывает в снимок площадку, которой не было в плане (цель перегона), и K валюты, которого тогда не было. Записанное не
/// меняется. У сделки без снимка он появляется, только если у этой площадки задан список валют. Списков нет — ничего. Запросов нет.
/// Принимает: ядро, сделку, площадку. Ошибок нет: K так и нет — сумму не оценить (proceeds_ledger.rs).
pub fn learn(core: &Core, deal: &mut Deal, venue: &VenueId) {
    let had = deal.cash.is_some();
    let base = match cash_rate::listed(core) {
        Some(b) => b,
        None if had => cash_rate::mains(core),
        None => return,
    };
    if !had && !base.get(venue).is_some_and(|m| m.listed) {
        return;
    }
    let net = match &deal.cash {
        Some(c) => c.unit.clone(),
        None => match super::net_cash::of_deal(core, deal, venue) {
            Ok(d) => d,
            Err(_) => return,
        },
    };
    let unit = Unit { rates: cash_rate::now(core, &net), base };
    let d = deal.direction.clone();
    let cex = exchange(core, &d);
    let sides = [&d.buy_on, &d.sell_on];
    let cash = deal.cash.get_or_insert_with(|| {
        let mut new = DealCash {
            unit: net.clone(),
            buy: net.clone(),
            k: vec![],
            main: vec![],
            sell: net.clone(),
            dex_out: None,
            back: None,
            unpriced: Decimal::ZERO,
        };
        for v in sides {
            if let Some((main, from)) = source(core, v, &net, cex, &unit.base) {
                new.add(v, from, main, &unit);
            }
        }
        Box::new(new)
    });
    if let Some((main, from)) = source(core, venue, &net, cex, &unit.base) {
        cash.add(venue, from, main, &unit);
    }
}

/// Единица сделки, которой принадлежит перегон с этим ID (relay_owner.rs). None — сделки нет или валюта у неё одна. Замок сделок — коротко. Ошибок нет.
pub fn unit_of_relay(core: &Core, id: &str) -> Option<Unit> {
    let deal = {
        let deals = super::engine::lk(&core.inner.deals);
        super::relay_owner::owner(deals.keys(), id).and_then(|k| deals.get(&k)).filter(|d| d.cash.is_some()).cloned()
    }?;
    cash_rate::unit_of_deal(core, &deal)
}

/// Сумма в валюте пары площадки → в D. Снимка нет — как есть. Ошибки: NoRate.
pub fn value(deal: &Deal, venue: &VenueId, cash: &Cash, sum: Decimal) -> Result<Decimal, NoRate> {
    match &deal.cash {
        None => Ok(sum),
        Some(c) => c.to_unit(venue, c.name(venue, cash)?, sum),
    }
}

/// Сумма валюты с этим тикером → в D (часть возврата). Снимка нет — как есть. Ошибки: NoRate.
pub fn value_in(deal: &Deal, venue: &VenueId, cur: Option<&str>, sum: Decimal) -> Result<Decimal, NoRate> {
    match (&deal.cash, cur) {
        (Some(c), Some(cur)) => c.to_unit(venue, cur, sum),
        (Some(c), None) => c.to_unit(venue, c.main(venue)?, sum),
        (None, _) => Ok(sum),
    }
}

/// Цена исполнения в D. K нет — цена пары: у такой сделки сумма ждёт K, итогом она не закрывается. Ошибок нет.
pub fn fill_price(deal: &Deal, r: &TradeResult) -> Decimal {
    value(deal, &r.request.venue, &r.request.cash, r.avg_price).unwrap_or(r.avg_price)
}

/// Цена покупки монеты в D. None — факта покупки нет. Ошибок нет.
pub fn buy_price(deal: &Deal) -> Option<Decimal> {
    deal.buy.as_ref().map(|b| fill_price(deal, b))
}

/// Пара сделки на этой площадке: на площадке покупки — валюта покупки, на площадке продажи — валюта продажи, на прочих — основная. Ошибок нет.
pub fn pair_at(deal: &Deal, venue: &VenueId) -> Cash {
    let d = &deal.direction;
    if venue == &d.sell_on {
        d.sell_cash.clone()
    } else if venue == &d.buy_on {
        d.buy_cash.clone()
    } else {
        Cash::Base
    }
}

/// Цена покупки в валюте пары `cash` площадки — для правил биржи: минимум ордера у пары в её валюте. None — факта покупки нет. K нет — цена
/// покупки как есть. Ошибок нет.
pub fn price_at(deal: &Deal, venue: &VenueId, cash: &Cash) -> Option<Decimal> {
    let b = deal.buy.as_ref()?;
    let Some(c) = &deal.cash else {
        return Some(b.avg_price);
    };
    let cur = |v: &VenueId, x: &Cash| c.name(v, x).map(str::to_string);
    let same = cur(&b.request.venue, &b.request.cash) == cur(venue, cash);
    let one = value(deal, venue, cash, Decimal::ONE).ok().filter(|x| !same && !x.is_zero());
    Some(one.map_or(b.avg_price, |x| fill_price(deal, b) / x))
}

/// Выручка исполнения в D, до комиссии. Ошибки: NoRate.
pub fn sold_value(deal: &Deal, r: &TradeResult) -> Result<Decimal, NoRate> {
    value(deal, &r.request.venue, &r.request.cash, r.filled_qty * r.avg_price)
}

/// Комиссия, взятая деньгами, в D: валюта с этим тикером и есть D или у неё есть K входа. None — это не деньги сделки: её цена — живая
/// (fills.rs). Тикер — как назвала биржа. Ошибок нет.
pub fn fee_value(deal: &Deal, venue: &VenueId, ticker: &str, amount: Decimal) -> Option<Decimal> {
    deal.cash.as_ref()?.to_unit(venue, ticker, amount).ok()
}

/// Сумма в USDT, названная документацией площадки (баллы HTX), в D. Снимка нет — как есть. K нет — не учтена, с пометкой. Ошибок нет.
pub fn usdt_value(deal: &mut Deal, venue: &VenueId, amount: Decimal) -> Decimal {
    match value_in(deal, venue, Some(K_MEASURE), amount) {
        Ok(x) => x,
        Err(no) => {
            uncounted(deal, format!("{} {K_MEASURE}: {no}", amount.normalize()));
            Decimal::ZERO
        }
    }
}

/// Комиссия, которой нет в итоге: пометка сделки и строка хронологии. Итог с ней — неточный (deal_text.rs, ledger.rs). Ошибок нет.
pub fn uncounted(deal: &mut Deal, what: String) {
    deal.note(format!("Комиссия не учтена: {what} — итог сделки без неё, неточный"));
    deal.uncounted.push(what);
}

/// Выручка продажи за вычетом комиссий, взятых деньгами, в D. Снимка нет — комиссия только в валюте `quote`, как раньше. Ошибки: NoRate.
pub fn net_value(deal: &Deal, r: &TradeResult, quote: &str) -> Result<Decimal, NoRate> {
    let sum = sold_value(deal, r)?;
    if deal.cash.is_none() {
        return Ok(sum - r.fee_in(quote));
    }
    let fees = r.fees.iter().filter(|f| f.usd.is_none());
    Ok(sum - fees.filter_map(|f| fee_value(deal, &r.request.venue, &f.asset, f.amount)).sum::<Decimal>())
}

/// Валюта сырой суммы исполнения для подписи. None — снимка нет или площадки в нём нет: подпись прежняя (quote_unit.rs). Ошибок нет.
pub fn name(deal: &Deal, venue: &VenueId, cash: &Cash) -> Option<String> {
    deal.cash.as_ref()?.name(venue, cash).ok().map(str::to_string)
}

/// Что делает: купленное — во «вложено» в D. K нет — сумма ждёт его в снимке (proceeds_ledger.rs price_pending). Принимает: сделку,
/// исполнение покупки. Ошибок нет.
pub fn bought(deal: &mut Deal, r: &TradeResult) {
    debug_assert_eq!(r.request.side, Side::Buy);
    match sold_value(deal, r) {
        Ok(x) => deal.invested += x,
        Err(_) => {
            if let Some(c) = deal.cash.as_mut() {
                c.unpriced += r.filled_qty * r.avg_price;
            }
        }
    }
}
