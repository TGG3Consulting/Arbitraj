//! Файл: core/deal_cash.rs
//! Что делает: решение 770 — снимок валют сделки на момент входа (Deal.cash): валюта сети D, валюты пар, коэффициенты K и
//! план возврата с обменами. Возврат, повтор, ручная кнопка и восстановление берут валюту, адрес, сеть и K только отсюда:
//! смена настроек идущую сделку не меняет. None — у обеих сторон валюта одна, запись сделки прежняя.
//! - entry — снимок при открытии сделки: K обеих бирж из плана (или из памяти), в той же записи, что и сама сделка, до ордера; K нет — отказ;
//! - keep_rate — K, которого в снимке нет, — из котировки продажи, до ордера;
//! - learn — биржа, которой в плане не было: её основная валюта и K дописываются один раз; уже записанное не меняется;
//! - sent — перегон: снимок, каким он станет на цели, — с ним цель считают (relay_target.rs); went — его же в сделку, той же записью, что и «перевод».
//!
//! Факт исполнения в валюте сети по этому снимку — deal_cash/fact.rs.
//!
//! Кошелёк DEX берёт K биржи направления: при записи снимка её строки повторяются под именем площадки DEX.
//! Кто вызывает: core/deal.rs (поле Deal.cash); executor.rs (open, renew), relay_target.rs (sent), relay.rs, manual_relay.rs (went), fills.rs, proceeds_ledger.rs (learn).
//! `back` — маршрут возврата плана (cash_route.rs); `dex_out` — он же: продажа на DEX за валюту возврата (cash_route_sale.rs).
//! Замок (до П7.5): план, у которого деньги не в валюте сети, сделку не открывает (cash_route.rs unready).
//! От чего зависит: core/types (Asset, VenueId, Cash), cash_unit.rs (перевод), cash_rate.rs (память K), net_cash.rs (валюта сети).
//! Настройки: через cash_rate.rs и net_cash.rs — venue.quote_asset, venue.quote_list, dex.net_currency.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::types::{Asset, Cash, Mains, Unit, VenueId};

use super::cash_rate;
use super::cash_return_state::SwapDone;
use super::cash_route::How;
use super::cash_unit::{self, NoRate, Rates};
use super::costs::Calc;
use super::deal::Deal;
use super::engine::Core;

mod fact;
pub use fact::*;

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
    /// План возврата не прямо в валюте сети; None — смотри `goes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back: Option<Back>,
    /// Как едет выручка. None — только запись прежней сборки: там этого не писали.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goes: Option<Goes>,
    /// Куплено в валюте пары, а K для неё нет: в «вложено» не вошло. Не ноль — сделка итогом не закрывается (proceeds_ledger.rs).
    #[serde(default, skip_serializing_if = "Decimal::is_zero")]
    pub unpriced: Decimal,
    /// Сделку закрывали, а K не было: с какой причиной. Закроет её proceeds_wait.rs, когда K появится.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closing: Option<String>,
    /// Завершённые шаги частей возврата, которые сами ещё не закончены: обмен и перевод до него. Без них затраты первого обмена не видны в итоге, пока
    /// часть едет. Часть вернулась — её шаги уходят в неё (deal_return_cost.rs fold): второй раз не считаются.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<ReturnStep>,
    /// Маршруты частей, которые едут не по плану `back`: деньги оказались не там или не в той валюте, либо вывод по плану закрылся (cash_return_way.rs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ways: Vec<PartWay>,
    /// Перегон на третью биржу за пару не к основной валюте: биржа и тикер валюты. Пишется при каждом перегоне; прочие площадки — None: их пары говорит направление.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved: Option<(VenueId, String)>,
    /// Прежние ордера обмена, которых «не было» по ответу человека (core/cash_swap/hand.rs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub priors: Vec<super::cash_return_state::Prior>,
    /// Последние обмены частей кошельком DEX: блоки.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub swapped: Vec<super::cash_return_state::Swapped>,
}

/// Свой маршрут части возврата.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PartWay {
    /// Место части: площадка-отправитель и номер.
    pub at: VenueId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no: Option<u32>,
    pub back: Back,
}

/// Завершённый шаг части возврата.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReturnStep {
    /// Место части: площадка-отправитель и номер.
    pub at: VenueId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no: Option<u32>,
    /// Затраты шага в валюте сети.
    pub cost: Decimal,
    /// Обмен; None — перевод.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swap: Option<SwapDone>,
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

/// Как едет выручка сделки по её плану.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Goes {
    /// Прямо, в валюте сети: обмена нет, `back` пуст.
    Straight,
    /// По маршруту `back`: другой валютой, с обменом или без.
    Route,
    /// Возврат не в каждой сделке (usdt_return.mode): выручка остаётся на месте.
    Off,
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

impl Back {
    /// Маршрут плана — в запись сделки. Ошибок нет.
    pub(super) fn of(r: &super::cash_route::Route) -> Back {
        let swap = |x: &super::cash_route::Swap| {
            let (base, buy) = match &x.how {
                How::Pair { base, buy, .. } => (base.clone(), *buy),
                How::Wallet(asset) => (asset.ticker.clone(), false),
            };
            SwapPlan { at: x.at.clone(), give: x.give.clone(), take: x.take.clone(), base, buy }
        };
        Back { cur: r.asset.ticker.clone(), asset: r.asset.clone(), net: r.net.clone(), before: r.before.as_ref().map(swap), after: r.after.as_ref().map(swap) }
    }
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
        // Валюта дописана позже K самой D: отношение берётся нынешнее, а не из двух разных моментов (критик П8.1, М6).
        let now = unit.rates.of(from);
        let had = self.k.iter().find(|x| &x.venue == venue && x.cur == self.unit).map(|x| x.k);
        let own = now.iter().find(|(cur, _)| *cur == self.unit).map(|(_, r)| r.k);
        for (cur, r) in now {
            if !self.k.iter().any(|x| &x.venue == venue && x.cur == cur) {
                let k = had.zip(own).filter(|(a, b)| a != b).map_or(r.k, |(a, b)| r.k * a / b);
                self.k.push(Rate { venue: venue.clone(), cur, k, manual: r.manual, at: r.at });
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
    } else if let Some((v, _)) = [(&d.buy_on, &d.buy_cash), (&d.sell_on, &d.sell_cash)].into_iter().find(|(_, cash)| !cash.is_base()) {
        // Без снимка суммы второй валюты легли бы в учёт как валюта сети (судья, С3).
        return Err(format!("{}: пара не к основной валюте, а курсов у плана нет", v.0));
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
        dex_out: plan.cash.as_ref().and_then(|c| c.route.as_deref()).filter(|r| !r.sold.is_base()).map(|r| r.asset.clone()),
        back: back(plan),
        goes: Some(goes(core, plan.cash.as_ref().is_some_and(|c| c.route.is_some()))),
        unpriced: Decimal::ZERO,
        closing: None,
        steps: vec![],
        ways: vec![],
        moved: None,
        priors: vec![], swapped: vec![],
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
    let sold = super::cash_route_sale::sale_dir(plan).sell_cash;
    let (buy, sell) = (side(&d.buy_on, &d.buy_cash)?, side(&d.sell_on, &sold)?);
    (cash.buy, cash.sell) = (buy, sell);
    Ok(Some(Box::new(cash)))
}

/// Снимок — в открытую сделку, до её первой записи. Ошибки: как у entry, текстом причины закрытия.
pub fn open(core: &Core, deal: &mut Deal, plan: &Calc) -> Result<(), String> {
    // План мог смениться при пересчёте уже под замком монеты: денег не в валюте сети в нём быть не должно (П7.5).
    if let Some(why) = super::cash_route::unready(plan) {
        return Err(format!("{why} — ордер не ставился"));
    }
    deal.cash = entry(core, &deal.direction, plan).map_err(|e| format!("валюты сделки не записаны: {e} — ордер не ставился"))?;
    Ok(())
}

/// Маршрут плана, если выручка едет не прямо в валюте сети. Ошибок нет.
fn back(plan: &Calc) -> Option<Back> {
    plan.cash.as_ref().and_then(|c| c.route.as_deref()).map(Back::of)
}

/// Как едет выручка: `routed` — у плана есть маршрут. Ошибок нет.
fn goes(core: &Core, routed: bool) -> Goes {
    let mode = core.inner.deps.settings.text("usdt_return.mode", crate::settings::read::At::default());
    match routed {
        true => Goes::Route,
        false if mode.is_ok_and(|m| m == "per_trade") => Goes::Straight,
        false => Goes::Off,
    }
}

/// План сделки пересчитан до покупки: K входа и маршрут возврата — его. План в одной валюте K не меняет, а прежний маршрут стирает: выручка поедет прямо.
/// Ошибок нет: не собрать — прежний снимок.
pub fn renew(core: &Core, deal: &mut Deal, plan: &Calc) {
    if plan.cash.is_none() {
        if let Some(cash) = deal.cash.as_mut() {
            (cash.back, cash.goes) = (None, Some(goes(core, false)));
        }
    } else if let Ok(Some(new)) = entry(core, &deal.direction, plan) {
        deal.cash = Some(new);
    }
}

/// Что делает: сделка, какой она станет, перегнав монету на `to` за пару `pair`: в снимке — эта площадка, K, по которому её сейчас посчитают, и пара (moved). Сама сделка не меняется. None — снимка
/// нет и не появится: валюта одна. Запросов нет. Ошибок нет: K нет — откажет котировка.
pub(super) fn sent(core: &Core, deal: &Deal, to: &VenueId, pair: &Cash) -> Option<Box<Deal>> {
    if deal.cash.is_none() && cash_rate::listed(core).is_none() {
        return None;
    }
    let mut then = Box::new(deal.clone());
    learn(core, &mut then, to);
    let third = ![&deal.direction.buy_on, &deal.direction.sell_on].contains(&to);
    let cash = then.cash.as_mut()?;
    cash.moved = match pair {
        Cash::Named(cur) if third => Some((to.clone(), cur.to_string())),
        _ => None,
    };
    Some(then)
}

/// Перегон выбран: снимок, по которому цель посчитали (sent), — в сделку. Записанное раньше не меняется, пара — всегда его: прежний перегон мог быть в другой. Ошибок нет.
pub(super) fn went(deal: &mut Deal, then: Option<&Deal>) {
    let now = then.and_then(|d| d.cash.as_ref());
    if deal.cash.is_none() {
        deal.cash = now.cloned();
        return;
    }
    if let Some(now) = then {
        learned(deal, now);
    }
    if let Some(cash) = deal.cash.as_mut() {
        cash.moved = now.and_then(|c| c.moved.clone());
    }
}

/// Что узнал `learn` на копии сделки — в её запись; записанное не меняется. Ошибок нет.
pub(super) fn learned(deal: &mut Deal, now: &Deal) {
    let (Some(cash), Some(new)) = (deal.cash.as_mut(), now.cash.as_ref()) else { return };
    for x in &new.main {
        if !cash.main.iter().any(|(v, _)| *v == x.0) {
            cash.main.push(x.clone());
        }
    }
    for r in &new.k {
        if !cash.k.iter().any(|x| x.venue == r.venue && x.cur == r.cur) {
            cash.k.push(r.clone());
        }
    }
}

/// Что делает: до ордера продажи пишет в снимок K, по которому решили продавать, — из самой котировки, а не из памяти заново: сменится он за время ордера, а
/// выручка посчитана по тому же. Обычно K уже в снимке, он не меняется; нет его, только если его не было и при переводе сюда. Снимка нет — ничего. Запись — в
/// памяти сделки, в базу ляжет с итогом продажи. Принимает: сделку, котировку её продажи. Ошибок нет.
pub(super) fn keep_rate(deal: &mut Deal, q: &crate::core::types::Quote) {
    let Some(cash) = deal.cash.as_mut() else { return };
    let Some((cur, unit)) = q.raw.as_ref().and_then(|r| Some((&r.cur, r.unit.as_ref()?))) else { return };
    if cash.to_unit(&deal.at, cur, Decimal::ONE).is_ok() {
        return;
    }
    if let Some(main) = unit.base.get(&deal.at) {
        cash.add(&deal.at, &deal.at, main.name.clone(), unit);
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
            // У сделки без снимка маршрута не было: выручка едет прямо или остаётся на месте.
            goes: Some(goes(core, false)),
            unpriced: Decimal::ZERO,
            closing: None,
            steps: vec![],
            ways: vec![],
            moved: None,
            priors: vec![], swapped: vec![],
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
