//! Файл: core/sell_band_cmd.rs
//! Что делает: решение 521 — кнопки ответа «Коридор цены биржи» (core/sell_band.rs), только по нажатию человека:
//! - «Лучшая цена» (SellBandBest) — только чтение: свежий стакан и коридор, ответ текстом;
//! - «Продать по рынку» (SellBandMarket) — оценка: проход по свежему стакану только по bid не ниже границы рыночной
//!   продажи биржи, % убытка (сделка — Deal::loss_pct_if; «Балансы» — к лучшей цене), неисполнимый остаток; один
//!   живой тикет на ключ (новый заменяет старый), срок — notify.dialog_ttl_s; рыночный не исполнится — тикета нет;
//! - «Да, продать по рынку» (SellBandConfirm) — под одним замком тикет снимается; пересчёт на свежем стакане: убыток
//!   хуже показанного не больше чем на manual.market_loss_slack_pp п.п. — исходная кнопка запускается один раз без
//!   проверки коридора (sell_band::release) и продаёт СУЩЕСТВУЮЩИМ путём кнопки; хуже — снова показ нового % с той же
//!   кнопкой (новый тикет). Без «Да» ордера нет.
//!
//! Решение 770: коридор, стакан, убыток и подпись суммы — пары, за которую сделка продаёт сейчас; убыток — в валюте сети, по курсам котировки продажи. Пара между
//! показом и «Да» сменилась — это новый показ, а не сравнение двух процентов.
//! Кто вызывает: core/commands.rs (command).
//! От чего зависит: sell_band.rs, sell_band_walk.rs, deal_cash.rs, commands.rs (run_command), settings.
//! Настройки: manual.market_loss_slack_pp (без значения по умолчанию — перенос в линию 1218, судья 18.12, Н7: не задана
//! или не читается — «Да» ордер не шлёт, тикет снят, ответ с причиной; путь сделки не затронут — только эта кнопка),
//! notify.dialog_ttl_s (существующая: не задана — тикета нет, «Да» не работает).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use rust_decimal::Decimal;

use crate::core::types::{Cash, CommandSource, ManualAction, ManualCommand};
use crate::settings::read::At;

use super::deal::Deal;
use super::deal_cash;
use super::engine::{Core, lk};
use super::sell_band::{self as band, Block};
use super::sell_band_walk as walk;

/// Начало ответа с % убытка (Telegram и интерфейс показывают кнопку «Да, продать по рынку»).
pub const ASK: &str = "Продать по рынку";
/// Настройка допуска ухудшения убытка при подтверждении (процентные пункты).
pub const SLACK: &str = "manual.market_loss_slack_pp";

/// Показанный убыток: % и когда показан.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Ticket {
    pub key: String,
    pub loss_pct: Decimal,
    pub text: String,
    #[serde(skip)]
    pub born: Option<Instant>,
    /// Решение 770: за что продаём в этом показе.
    #[serde(skip)]
    pub cash: Cash,
}

static TICKETS: LazyLock<Mutex<HashMap<String, Ticket>>> = LazyLock::new(Default::default);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Ждущие подтверждения тикеты (окно интерфейса). Ошибок нет.
pub fn tickets() -> Vec<Ticket> {
    lock(&TICKETS).values().cloned().collect()
}

/// Команды решения 521. Возвращает: None — не отсюда. Ошибок нет (итог — внутри).
pub async fn command(core: &Core, a: &ManualAction, who: &str) -> Option<Result<String, String>> {
    Some(match a {
        ManualAction::SellBandBest { key } => best(core, key).await,
        ManualAction::SellBandMarket { key } => ask(core, key).await,
        ManualAction::SellBandConfirm { key } => confirm(core, key, who).await,
        _ => return None,
    })
}

fn gone(key: &str) -> String {
    format!("Уже разрешилось: остановленной кнопки {key} нет")
}

/// Сделка остановленной кнопки и за что она продаёт (решение 770): со снимком валют — нынешняя запись, по ней уйдёт ордер после «Да»; без снимка или когда в
/// учёте её уже нет — копия на момент остановки. «Балансы» — сделки нет, пара основная. Ошибок нет.
fn sale(core: &Core, b: &Block) -> (Option<Deal>, Cash) {
    let kept = b.deal.as_ref().filter(|d| d.cash.is_some());
    let now = kept.and_then(|d| lk(&core.inner.deals).get(&d.id).filter(|x| x.cash.is_some() && x.at == b.venue).cloned());
    let deal = now.or_else(|| b.deal.clone());
    let cash = deal.as_ref().map_or(Cash::Base, deal_cash::sold_at);
    (deal, cash)
}

/// «Лучшая цена» — только чтение. Ошибки: остановки нет, коридор или стакан не прочитаны.
async fn best(core: &Core, key: &str) -> Result<String, String> {
    let b = band::block(key).ok_or_else(|| gone(key))?;
    let (deal, cash) = sale(core, &b);
    // Решение 770: цены — в валюте пары; снимка валют нет — одни числа, как раньше.
    let cur = deal.as_ref().and_then(|d| deal_cash::name(d, &b.venue, &cash)).map_or(String::new(), |cur| format!(" {cur}"));
    let (sb, bids) = band::read(core, &b.venue, &b.asset, &cash, b.qty).await?.ok_or("коридор продажи сейчас не действует")?;
    let best = walk::best(&bids);
    let p = |x: Option<Decimal>| x.map_or("—".into(), |x| format!("{}{cur}", x.normalize()));
    Ok(format!(
        "Лучшая цена {} {}: лучший покупатель {}; граница лимитной продажи {}, рыночной {} ({})",
        b.venue.0,
        b.ticker,
        p(best),
        p(sb.limit_floor(best)),
        p(sb.market_floor(best)),
        sb.note
    ))
}

/// Оценка рыночной продажи на свежем стакане: (% убытка, текст, за что продаём). Ошибки: не прочитано, ничего не исполнится, курса пары у сделки нет.
async fn estimate(core: &Core, b: &Block) -> Result<(Decimal, String, Cash), String> {
    let (deal, cash) = sale(core, b);
    let (sb, bids) = band::read(core, &b.venue, &b.asset, &cash, b.qty).await?.ok_or("коридор продажи сейчас не действует — нажмите исходную кнопку снова")?;
    let best = walk::best(&bids);
    let floor = sb.market_floor(best);
    let w = walk::walk(&bids, b.qty, floor);
    let own = deal.as_ref().and_then(|d| deal_cash::name(d, &b.venue, &cash));
    let unit = own.unwrap_or_else(|| super::quote_unit::of(core, &b.venue));
    let Some(avg) = w.avg() else {
        return Err(format!(
            "Рыночная продажа {} {} не исполнится: нет покупателей не ниже границы {} ({})",
            b.qty, b.ticker, floor.map_or("—".into(), |f| f.normalize().to_string()), sb.note
        ));
    };
    let loss = match &deal {
        Some(d) => d.loss_pct_if(w.value * deal_cash::sold_rate(core, d).map_err(|no| unwritten(b, &no.cur))?),
        None => walk::below_best_pct(best, Some(avg)).unwrap_or_default(),
    }
    .round_dp(2);
    let what = if b.deal.is_some() { "убыток сделки" } else { "ниже лучшей цены на" };
    let rest = b.qty - w.filled;
    let tail = if rest > Decimal::ZERO {
        format!("; не исполнится {rest} {} (нет покупателей не ниже границы)", b.ticker)
    } else {
        String::new()
    };
    Ok((loss, format!(
        "{ASK}: {} {} {} — около {} {unit} до комиссии (средняя {}), {what} {loss} %{tail}. Продать?",
        b.venue.0, w.filled, b.ticker, w.value.round_dp(6), avg.round_dp(10).normalize()
    ), cash))
}

/// Курса пары у сделки нет: процента не посчитать — теми же словами, что котировка продажи (trade_ops.rs sell_quote_unit). Ошибок нет.
fn unwritten(b: &Block, cur: &str) -> String {
    let venue = crate::notify::human::venue(&b.venue.0);
    format!("курсы сделки не записаны ({cur} на {venue}) — продайте вручную или заберите сделку")
}

/// Ответ «Да» без допуска manual.market_loss_slack_pp (Н7): ордер не отправлен. Возвращает: текст причины.
pub fn no_slack() -> String {
    format!("Ордер не отправлен: не задана настройка {SLACK} (вкладка «Настройки», группа «Застрявшие монеты»)")
}

/// Срок тикета (notify.dialog_ttl_s). Ошибки: не задан.
fn ttl(core: &Core) -> Result<Duration, String> {
    core.inner.deps.settings.integer("notify.dialog_ttl_s", At::default()).map(Duration::from_secs).map_err(|e| e.message)
}

/// «Продать по рынку» — показ % и тикет. Ошибки: остановки нет, оценки нет, срок не задан.
async fn ask(core: &Core, key: &str) -> Result<String, String> {
    let b = band::block(key).ok_or_else(|| gone(key))?;
    ttl(core)?;
    let (loss, text, cash) = estimate(core, &b).await?;
    let t = Ticket { key: key.to_string(), loss_pct: loss, text: text.clone(), born: Some(Instant::now()), cash };
    lock(&TICKETS).insert(key.to_string(), t);
    Ok(text)
}

/// «Да, продать по рынку». Ошибки: тикета нет или истёк, оценки нет.
async fn confirm(core: &Core, key: &str, who: &str) -> Result<String, String> {
    let ttl = ttl(core)?;
    // В3: один тикет на ключ, снимается под замком — второе «Да» его не найдёт.
    let t = lock(&TICKETS).remove(key).ok_or_else(|| gone(key))?;
    if t.born.is_none_or(|b| b.elapsed() > ttl) {
        return Err("Показ убытка устарел — нажмите «Продать по рынку» снова".into());
    }
    // Н7 (перенос в линию 1218): у допуска нет значения по умолчанию — не задан или не читается, ордера нет.
    let slack = core.inner.deps.settings.decimal(SLACK, At::default()).map_err(|_| no_slack())?;
    let b = band::block(key).ok_or_else(|| gone(key))?;
    let (loss, text, cash) = estimate(core, &b).await?;
    let other = cash != t.cash;
    if other || loss - t.loss_pct > slack {
        let t2 = Ticket { key: key.to_string(), loss_pct: loss, text: text.clone(), born: Some(Instant::now()), cash };
        lock(&TICKETS).insert(key.to_string(), t2);
        if other {
            return Err(format!("Валюта продажи сменилась — показ заново. {text}"));
        }
        return Err(format!("Убыток ухудшился: было {} %, стало {loss} % (допуск {SLACK} = {slack} п.п.). {text}", t.loss_pct));
    }
    let b = band::release(key).ok_or_else(|| gone(key))?;
    band::log(core, &b.venue, &format!("{key}: «Продать по рынку» подтверждено ({who}), убыток {loss} % — исходная кнопка без проверки коридора")).await;
    let cmd = ManualCommand {
        action: b.origin,
        source: CommandSource::Ui,
        by: Some(format!("{who} (продать по рынку, убыток {loss} %)")),
        at: chrono::Utc::now(),
    };
    Box::pin(core.run_command(&cmd)).await
}

#[cfg(test)]
#[path = "sell_band_cmd_tests.rs"]
mod tests;
