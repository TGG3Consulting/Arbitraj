//! Файл: core/ride_pair.rs
//! Что делает: решение 680 — порядок двух котировок одной точки докупки (ride_quote.rs sell_after): total — на «монеты
//! идущих сделок + наш объём», ahead — на «монеты идущих сделок»:
//! - together — одновременно, на той же задаче: только в подборе объёма кандидата, на площадке, чья котировка вне финала
//!   считается из памяти (Venue::quote_local), и пока у фона есть свободные места счёта;
//! - one_by_one — подряд, как до решения 680: финал, задача сделки (предпроверка и её подбор), фон, биржи, активный
//!   источник книги / RFQ, фон без свободных мест.
//!
//! Итог и ошибка одинаковы в обоих порядках. tokio::spawn здесь нельзя: дочерняя задача потеряла бы короб подбора, класс
//! срочности, ярус, счётчик запросов и срок расчёта. Простое ожидание обеих до первой ошибки тоже нельзя: ранний Stop от
//! ahead опередил бы TooLarge от total и остановил бы весь подбор вместо меньшего объёма.
//! Кто вызывает: core/ride_quote.rs (sell_after); тесты tests/ride_pair_{680,order_680,cancel_680,places_680}.rs.
//! От чего зависит: gateway/{calc_share, cpu_budget, patience, quote_stage, urgency}.rs, gateway/contract.rs
//! (quote_local), dex_account.rs, venue_ticker.rs.
//! Настройки: своих нет; читает cpu.threads_max, cpu.reserve_deal, cpu.reserve_calc (через cpu_budget::limits).

use std::future::Future;

use crate::core::types::{Direction, Side};
use crate::gateway::cpu_budget::{self, Tier};
use crate::gateway::{calc_share, patience, quote_stage, urgency};
use crate::settings::store::Store;

use super::engine::Core;

/// Что делает: идёт ли точка подбора объёма кандидата (не финал, не задача сделки, не фон) при заданном общем пределе
/// потоков счёта и свободном месте фона. Мест фона нет — пара шла бы за счёт котировок сигналов всех монет, поэтому
/// подряд. Проверка мягкая: между ней и взятием места его могут занять, пределы ярусов это не нарушает.
/// Принимает: настройки. Возвращает: да / нет. Ошибок нет.
pub fn searching(s: &Store) -> bool {
    let deal = quote_stage::is_final() || patience::is_exec();
    calc_share::current().is_some()
        && cpu_budget::tier_of(urgency::is_set(), deal) == Tier::Calc
        && cpu_budget::limits(s)
            .is_some_and(|l| cpu_budget::snapshot().used < l.cap(Tier::Background))
}

/// Что делает: можно ли вести пару одновременно — подбор (searching) и местная котировка площадки продажи. Только
/// память, запросов нет. Принимает: ядро, направление. Возвращает: да / нет; площадка не найдена — нет (ту же ошибку
/// вернёт сама котировка). Ошибок нет.
pub async fn allowed(core: &Core, d: &Direction) -> bool {
    let deps = &core.inner.deps;
    if !searching(&deps.settings) {
        return false;
    }
    let Ok(v) = super::dex_account::venue_dir(deps, d, &d.sell_on).await else {
        return false;
    };
    let on = super::venue_ticker::on_venue(core, &d.asset, &d.sell_on);
    super::ask::Ask::of(v.as_ref(), on, d, true).local_view(Side::Sell)
}

/// Что делает: котировки подряд — ahead начинается только после удачного total. Принимает: обе работы.
/// Возвращает: (total, ahead). Ошибки: первая по порядку.
pub async fn one_by_one<T, E, A, B>(total: A, ahead: B) -> Result<(T, T), E>
where
    A: Future<Output = Result<T, E>>,
    B: Future<Output = Result<T, E>>,
{
    let t = total.await?;
    let a = ahead.await?;
    Ok((t, a))
}

/// Что делает: котировки одновременно на той же задаче. Принимает: обе работы (из кучи — Unpin). Возвращает:
/// (total, ahead). Ошибки — те же, что у one_by_one: ошибка total возвращается сразу, ahead бросается; ошибка ahead
/// ждёт итога total. total опрашивается первым: готов с первого опроса — ahead не начат, если total отказал.
pub async fn together<T, E, A, B>(mut total: A, mut ahead: B) -> Result<(T, T), E>
where
    A: Future<Output = Result<T, E>> + Unpin,
    B: Future<Output = Result<T, E>> + Unpin,
{
    let mut early = None;
    let t = loop {
        tokio::select! {
            biased;
            r = &mut total => break r?,
            r = &mut ahead, if early.is_none() => early = Some(r),
        }
    };
    let a = match early {
        Some(r) => r?,
        None => ahead.await?,
    };
    Ok((t, a))
}
