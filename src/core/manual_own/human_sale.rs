//! Файл: core/manual_own/human_sale.rs
//! Что делает: решение 587 (Тигран, 23.12.2026) — ввод «Продано вручную» хранится в сделке (Deal.human_sales): что человек
//! продал сам, где и сколько получил. Ввод входит в сумму части возврата своей площадки (cash_return_parts.rs amount_at,
//! sell_venues), поэтому после закрытия бот сам везёт на площадку покупки свою выручку и ввод человека.
//! Когда ввод едет сам (hold = да): проверка по рынку (manual.sold_max_over_pct, sold_check.rs) прошла; либо проверить нечем,
//! но ввод не больше вложенного в остаток (share). Иначе часть этой площадки сразу «не вернулись» — кнопка «Перегнать».
//! В резерв площадки (cash_return_hold.rs) входит только ввод с hold = да.
//! Запись в базу — раньше перевода (ready): пока закрытая сделка с вводом не записана, перегон не начинается.
//! Кто вызывает: manual_halted.rs (sold_manually), cash_return_parts.rs, cash_return_deal.rs, cash_return_hold.rs,
//! coin_group.rs, ledger.rs (ready), human_hold.rs, sold_back.rs.
//! От чего зависит: deal.rs, persist.rs, cash_return_job.rs, cash_return_state.rs, engine.rs.
//! Настройки: нет (manual.sold_max_over_pct — через sold_check.rs).

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::cash_return_job::Job;
use crate::core::cash_return_parts::Spot;
use crate::core::deal::{Deal, Step};
use crate::core::engine::{Core, lk};
use crate::core::types::VenueId;

/// Продажа человека по кнопке «Продано вручную».
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HumanSale {
    /// Площадка, где лежали монеты и где получены деньги.
    pub venue: VenueId,
    /// Сколько монет продал человек (весь остаток сделки).
    pub qty: Decimal,
    /// Сколько получил — в монете площадки (venue.quote_asset).
    pub amount: Decimal,
    /// Вложено в этот остаток (fn share).
    pub share: Decimal,
    /// Ввод подтверждён: едет сам и входит в резерв площадки.
    pub hold: bool,
    /// Вся сумма части уже была видна свободной на счёте в последней попытке (human_hold.rs): повторять можно.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub seen: bool,
    /// Закрытие с этим вводом записано в базу (ready) — только в памяти.
    #[serde(skip)]
    pub saved: bool,
    /// Кто нажал.
    pub by: String,
    pub at: DateTime<Utc>,
}

/// Закрыта ли сделка человеком («Продано вручную»; и с вводом 0). Ошибок нет.
pub fn by_human(d: &Deal) -> bool {
    !d.human_sales.is_empty()
}

/// Обязана ли запись закрытия быть в базе раньше перегона: закрыта вводом человека или продажей, найденной при вводе
/// (late_ask.rs), — иначе сбой базы и перезапуск вернули бы сделку к вводу, и деньги уехали бы второй раз. Ошибок нет.
pub fn guarded(d: &Deal) -> bool {
    by_human(d) || d.late_sold
}

/// Ввод человека на площадке. Принимает: сделку, площадку. Возвращает: сумму (0 — не вводил). Ошибок нет.
pub fn sum_at(d: &Deal, v: &VenueId) -> Decimal {
    let here = d.human_sales.iter().filter(|h| h.venue == *v);
    here.map(|h| h.amount).sum()
}

/// Чья это часть — та, в чьих деньгах ввод человека (решение 770): ввод — в основной валюте площадки `main`, поэтому первая часть площадки в ней, и
/// законченная тоже: деньги ушли с ней. Части в ней нет (основную валюту сменили) или частей ещё нет — первая: чей-то ввод быть обязан, иначе
/// сомнение о нём не остановило бы отправку. Попытка любой другой части ввода не касается. Принимает: сделку, место части, основную валюту. Ошибок нет.
pub fn holder(d: &Deal, spot: &Spot, main: &str) -> bool {
    let here: Vec<_> = crate::core::cash_return_parts::all(d).into_iter().filter(|p| *p.venue() == spot.at).collect();
    let first = |all: &[&crate::core::cash_return_state::UsdtReturn]| all.iter().map(|p| p.spot().no).min();
    let main: Vec<_> = here.iter().copied().filter(|p| p.cur().is_none_or(|c| c == main)).collect();
    first(&main).or_else(|| first(&here)).unwrap_or_default() == spot.no
}

/// Основная валюта площадки, в которой ввод: у биржи со списком валют — закреплённая, иначе нынешняя. Ошибок нет.
pub fn main_of(core: &Core, v: &VenueId) -> String {
    let fixed = crate::settings::venue_quotes::fixed(&core.inner.deps.settings, &v.0);
    fixed.unwrap_or_else(|| crate::core::quote_unit::of(core, v))
}

/// Неподтверждённый ввод на площадке (hold = нет) — в резерв не входит. Принимает: сделку, площадку. Ошибок нет.
pub fn unproven(d: &Deal, v: &VenueId) -> Decimal {
    let here = d.human_sales.iter().filter(|h| h.venue == *v && !h.hold);
    here.map(|h| h.amount).sum()
}

/// Площадки, где человек получил деньги (ввод больше 0). Ошибок нет.
pub fn venues(d: &Deal) -> impl Iterator<Item = &VenueId> {
    let paid = d.human_sales.iter().filter(|h| h.amount > Decimal::ZERO);
    paid.map(|h| &h.venue)
}

/// Вложено в остаток: invested × qty / (qty + Σ продано ботом). Принимает: сделку, остаток человека (с «не присвоено»).
/// Возвращает: сумму; остатка нет — 0. Ошибок нет.
pub fn share(d: &Deal, qty: Decimal) -> Decimal {
    let all = qty + d.sells.iter().map(|r| r.filled_qty).sum::<Decimal>();
    if qty <= Decimal::ZERO || all <= Decimal::ZERO {
        return Decimal::ZERO;
    }
    d.invested * qty / all
}

/// Едет ли ввод сам: проверка по рынку прошла, или проверить нечем, но ввод не больше вложенного в остаток. Принимает:
/// прошла ли проверка, ввод, вложено в остаток. Ошибок нет (ввод выше рынка отклонён раньше — sold_check.rs).
pub fn goes_itself(passed: bool, got: Decimal, share: Decimal) -> bool {
    passed || got <= share
}

/// Почему часть площадки не едет сама при закрытии (hold = нет): три числа и чьи деньги уйдут. Принимает: сделку, площадку
/// части, сумму части, монету площадки. Возвращает: причину или None. Ошибок нет.
pub fn block(d: &Deal, v: &VenueId, part: Decimal, unit: &str) -> Option<String> {
    if unproven(d, v).is_zero() {
        return None;
    }
    let n = super::sold_back::numbers(d, v, part, unit);
    Some(format!("ввод не проверен по рынку и больше вложенного в остаток: {n}"))
}

/// Записать в базу ТЕКУЩУЮ сделку учёта (не копию вызывающего) и дождаться записи — перед каждым переводом выручки, у любой
/// сделки: перевод без записи после падения повторился бы. У носителя общего возврата группы — и вложенные (решение 611).
/// Принимает: ядро, id сделки. Ошибки: база не приняла запись.
pub async fn confirm(core: &Core, id: &str) -> Result<(), String> {
    let mut ids = vec![id.to_string()];
    if let Some(s) = lk(&core.inner.deals).get(id).and_then(|d| d.group.as_ref()?.sum.as_ref()) {
        ids.extend(s.deals.iter().filter(|x| *x != id).cloned());
    }
    for x in &ids {
        crate::core::ledger::write(core, x).await.map_err(|e| no_record(&e))?;
    }
    Ok(())
}

/// Причина «перевод не начат»: база не приняла запись. Принимает: ошибку базы. Ошибок нет.
pub fn no_record(e: &str) -> String {
    format!("база не приняла запись сделки: {e} — перевод не начат")
}

/// Записано ли закрытие с вводом человека в базу (ready). Ошибок нет.
pub fn saved(d: &Deal) -> bool {
    d.human_sales.last().is_some_and(|h| h.saved)
}

/// Перегоны, которые можно начать: закрытая сделка сначала записана в базу с подтверждением; не записалась — перегонов нет,
/// части ждут повтора по usdt.return_retry_* или сразу «не вернулись» (решение 611). Перегонов нет и запись не обязательна
/// (guarded) — без записи. Принимает: ядро, закрытую сделку, её перегоны. Ошибок нет.
pub async fn ready(core: &Core, deal: &mut Deal, jobs: Vec<Job>) -> Vec<Job> {
    if deal.step != Step::Closed || (jobs.is_empty() && !guarded(deal)) {
        return jobs;
    }
    let done = confirm(core, &deal.id).await;
    if let Some(h) = deal.human_sales.last_mut() {
        h.saved = done.is_ok();
    }
    let Err(why) = done else {
        return jobs;
    };
    for j in jobs {
        j.refused(core, &why).await;
    }
    vec![]
}
