//! Файл: core/settlement_convert_manual.rs.
//! Что делает: кнопки записи «конверсия USDC → USDT не прошла» (решение владельца 30.11.2026, T-SETTLE-IOC) — экран
//! «Ручное управление» и Telegram (одна команда ядра, решение 156):
//! - «Сконвертировано вручную» (ConvertedManually) — человек ввёл, сколько USDT получил; ввод проверяется тем же пределом,
//!   что «Продано вручную» (manual.sold_max_over_pct от стоимости остатка по стакану USDC/USDT — решение арбитра,
//!   вопрос 7); сделка закрывается с этой суммой;
//! - «Оставить как USDC» (KeepUsdc) — сделка закрывается, остаток USDC остаётся на балансе биржи, в итог — USDT по
//!   курсу учёта ledger_rate на момент нажатия; курса нет — отказ с причиной, сделка ждёт;
//! - «Конвертировать по рынку» (ConvertMarket) — IOC остатка без нашего лимита (settlement_cash::convert_market), в
//!   сделку — фактически полученные USDT; остался не-пылевой остаток — сделка ждёт дальше с новым остатком.
//!
//! Двойной конверсии нет: попытка по рынку — свой ключ журнала «<сделка>m<номер>» (ID ордера до POST, повтор нажатия
//! сверяет тот же ордер); номер попытки записывается в базу до отправки; новая попытка — только когда итог прежней (и
//! исходного IOC круга) подтверждён. Пока команда идёт, сделка помечена «идёт разбор» (шаг Selling только в памяти) —
//! второе нажатие получает отказ.
//! Решение владельца 30.11.2026: те же кнопки у части возврата выручки путём круга — settlement_convert_part.rs (ключ
//! части вместо id сделки; amount, attempt — общие).
//! Кто вызывает: core/commands.rs (command); settlement_convert_part.rs (amount, attempt, What).
//! От чего зависит: settlement_convert_miss.rs (Miss, marked), settlement_cash.rs (convert_market),
//! settlement_effect.rs (order_record), settlement_convert_check.rs (предел ввода), ledger_rate.rs, dust.rs, ledger.rs,
//! persist.rs, settlement_cycle.rs (save).
//! Настройки: нет своих (manual.sold_max_over_pct — через settlement_convert_check.rs).

use std::str::FromStr;

use rust_decimal::Decimal;

use crate::core::types::{ManualAction as A, Side};

use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::settlement_convert_miss::{MARK, Miss, marked};
use super::settlement_cycle::{FIELD, Mandate};
use super::settlement_market::Market;

/// Что делает: команда кнопки записи. Принимает: ядро, команду, кто. Возвращает: None — не команда этой записи; иначе
/// текст итога или ошибка с причиной.
pub async fn command(core: &Core, a: &A, who: &str) -> Option<Result<String, String>> {
    let (id, what) = match a {
        A::ConvertedManually { deal_id, usdt } => (deal_id, What::Manual(usdt.clone())),
        A::KeepUsdc { deal_id } => (deal_id, What::Keep),
        A::ConvertMarket { deal_id } => (deal_id, What::Market),
        _ => return None,
    };
    // Решение владельца 30.11.2026: отметка сделки круга — остановленная сделка; иначе — часть возврата выручки путём
    // круга (ключ части, settlement_convert_part.rs).
    let circle = lk(&core.inner.deals)
        .get(id.as_str())
        .is_some_and(|d| d.plan.get(MARK).is_some());
    if !circle {
        return Some(Box::pin(super::settlement_convert_part::command(core, id, what, who)).await);
    }
    let (deal, mandate, miss) = match take(core, id) {
        Ok(v) => v,
        Err(e) => return Some(Err(e)),
    };
    let m = &mandate.market;
    let res = async {
        guard_alternative(core, m, &deal.id, &miss, &what).await?;
        match what {
            What::Manual(u) => converted(core, deal, m, &miss, &u, who).await,
            What::Keep => keep(core, deal, m, &miss, who).await,
            What::Market => Box::pin(market(core, deal, &mandate, miss, who)).await,
        }
    }
    .await;
    // Сделка не закрыта (отказ или остаток) — снова «ждёт разбора».
    if let Some(d) = lk(&core.inner.deals).get_mut(id)
        && d.step == Step::Selling
    {
        d.step = Step::Halted;
    }
    Some(res)
}

pub(super) enum What {
    Manual(String),
    Keep,
    Market,
}

/// Сделка с отметкой, остановленная, — пометка «идёт разбор». Ошибки: сделки нет, шаг, нет отметки или поручения.
fn take(core: &Core, id: &str) -> Result<(Deal, Mandate, Miss), String> {
    let mut deals = lk(&core.inner.deals);
    let d = deals.get_mut(id).ok_or(format!("сделки {id} нет"))?;
    if d.step != Step::Halted {
        return Err(format!(
            "сделку {id} ведёт бот, идёт разбор или она закрыта (шаг {:?})",
            d.step
        ));
    }
    let miss = marked(d).ok_or(format!("у сделки {id} нет записи «конверсия не прошла»"))?;
    let p: Mandate = d
        .plan
        .get(FIELD)
        .cloned()
        .ok_or("нет поручения денежного круга".to_string())
        .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))?;
    d.step = Step::Selling;
    Ok((d.clone(), p, miss))
}

/// Альтернативное закрытие допустимо до первой записи намерения или после учёта результата.
pub(super) async fn guard_alternative(
    core: &Core,
    m: &Market,
    base: &str,
    miss: &Miss,
    what: &What,
) -> Result<(), String> {
    if matches!(what, What::Market) {
        return Ok(());
    }
    if miss.applied_n > 0 && miss.usdc.is_zero() {
        return Err("Итог конверсии уже записан. Нажмите «Конвертировать по рынку» для завершения без нового ордера".into());
    }
    let db = &core.inner.deps.db;
    let original = super::settlement_effect::actionable_order(db, m, base, &m.cex, Side::Sell)
        .await
        .map_err(|e| e.message)?;
    if original.is_some_and(|r| r.result.is_none()) {
        return Err("Исход исходного IOC ещё не подтверждён".into());
    }
    if miss.market_n > miss.applied_n {
        let key = format!("{base}m{}", miss.market_n);
        if super::settlement_effect::actionable_order(db, m, &key, &m.cex, Side::Sell)
            .await
            .map_err(|e| e.message)?
            .is_some()
        {
            return Err(format!(
                "Для ордера {key} ещё не учтён итог. Нажмите «Конвертировать по рынку» для сверки той же попытки"
            ));
        }
    }
    Ok(())
}

/// Число из ввода. Ошибки: не число, отрицательное.
pub(super) fn amount(text: &str) -> Result<Decimal, String> {
    let got = Decimal::from_str(text.trim().replace(',', ".").as_str())
        .map_err(|_| format!("сумма «{text}» — не число"))?;
    if got < Decimal::ZERO {
        return Err("сумма не может быть отрицательной".into());
    }
    Ok(got)
}

/// «Сконвертировано вручную». Ошибки: ввод, превышение предела manual.sold_max_over_pct.
async fn converted(
    core: &Core,
    mut deal: Deal,
    m: &Market,
    miss: &Miss,
    text: &str,
    who: &str,
) -> Result<String, String> {
    let got = amount(text)?;
    let checked = super::settlement_convert_check::check(core, m, miss.usdc, got).await?;
    deal.proceeds += got;
    deal.note(format!(
        "Сконвертировано вручную ({who}): {} {} → {got} {} (ввод){}",
        miss.usdc,
        m.cex_symbol(),
        m.quote,
        checked.map(|c| format!("; {c}")).unwrap_or_default()
    ));
    close(core, &mut deal, "сконвертировано вручную человеком").await
}

/// «Оставить как USDC». Ошибки: курса учёта нет.
async fn keep(
    core: &Core,
    mut deal: Deal,
    m: &Market,
    miss: &Miss,
    who: &str,
) -> Result<String, String> {
    let r = super::ledger_rate::rate(core, &m.dex, miss.usdc).await?;
    let v = miss.usdc * r;
    deal.proceeds += v;
    deal.note(format!(
        "Оставлено как USDC ({who}): {} {} остаются на балансе {}; в итог — {} {} по курсу учёта {}",
        miss.usdc,
        m.cex_symbol(),
        m.cex.0,
        v.round_dp(6),
        m.quote,
        r.normalize()
    ));
    close(core, &mut deal, "оставлено как USDC человеком").await
}

/// «Конвертировать по рынку». Ошибки: прежняя конверсия не подтверждена, конверсия не состоялась.
async fn market(
    core: &Core,
    mut deal: Deal,
    mandate: &Mandate,
    mut miss: Miss,
    who: &str,
) -> Result<String, String> {
    let db = &core.inner.deps.db;
    let m = &mandate.market;
    if miss.applied_n > 0 && miss.usdc.is_zero() {
        return close(core, &mut deal, "сконвертировано по рынку").await;
    }
    if attempt(core, m, &deal.id, &mut miss).await? {
        deal.plan[MARK] = serde_json::to_value(&miss).map_err(|e| e.to_string())?;
        // В базу — с прежним шагом «остановлена» (память держит «идёт разбор»): номер попытки до POST.
        let mut snap = deal.clone();
        snap.step = Step::Halted;
        super::persist::save_deal(db, &snap)
            .await
            .map_err(|e| e.to_string())?;
        if let Some(live) = lk(&core.inner.deals).get_mut(&deal.id) {
            live.plan[MARK] = deal.plan[MARK].clone();
        }
    }
    let key = format!("{}m{}", deal.id, miss.market_n);
    let fill = super::settlement_accounts::Accounts::resume_exit(
        core,
        mandate,
        Box::pin(super::settlement_cash::convert_market(
            core, &key, m, miss.usdc,
        )),
    )
    .await;
    let fill = match fill {
        Ok(f) => f,
        Err(e) => {
            deal.note(format!(
                "Конвертировать по рынку ({who}), попытка {key}: не состоялась — {e}"
            ));
            checkpoint(core, &deal).await?;
            return Err(e);
        }
    };
    Box::pin(apply_fill(core, deal, m, miss, &fill, who)).await
}

/// Публикует полученную по прежнему client ID выручку только после фиксации номера применения и нового остатка.
pub(super) async fn apply_fill(
    core: &Core,
    mut deal: Deal,
    m: &Market,
    mut miss: Miss,
    fill: &super::settlement_cash::CashFill,
    who: &str,
) -> Result<String, String> {
    let db = &core.inner.deps.db;
    deal.proceeds += fill.credit;
    let rest = (miss.usdc - fill.debit).max(Decimal::ZERO);
    deal.note(format!(
        "Конвертировано по рынку ({who}), ордер {}: {} {} → {} {}; остаток {rest} {}",
        fill.order_id,
        fill.debit,
        m.cex_symbol(),
        fill.credit,
        m.quote,
        m.cex_symbol()
    ));
    miss.applied_n = miss.market_n;
    miss.usdc = rest;
    let px = if fill.debit.is_zero() {
        miss.limit
    } else {
        fill.credit / fill.debit
    };
    if rest.is_zero() || super::dust::is_dust(core, &m.cex, m.cex_symbol(), rest, px) {
        miss.usdc = Decimal::ZERO;
        deal.plan[MARK] = serde_json::to_value(&miss).map_err(|e| e.to_string())?;
        super::persist::save_deal(db, &snap_halted(&deal))
            .await
            .map_err(|e| e.to_string())?;
        return close(core, &mut deal, "сконвертировано по рынку").await;
    }
    miss.value = super::ledger_rate::to_ledger(core, &m.dex, rest).await.ok();
    deal.plan[MARK] = serde_json::to_value(&miss).map_err(|e| e.to_string())?;
    checkpoint(core, &deal).await?;
    Ok(format!(
        "Сделка {}: по рынку получено {} {}, остаток {rest} {} ждёт решения",
        deal.id,
        fill.credit,
        m.quote,
        m.cex_symbol()
    ))
}

/// Что делает: номер попытки «Конвертировать по рынку» (ключ журнала «<base>m<номер>»). Исходный IOC (ключ base)
/// отправлен без записанного итога — новая попытка не ставится. Начатая и не учтённая попытка — тот же номер (сверка
/// того же ордера); иначе — следующий. Принимает: ядро, рынок, ключ исходного пути, отметку (номер меняется в ней).
/// Возвращает: true — взят новый номер (вызывающий записывает его в базу до отправки). Ошибки: исход не подтверждён.
pub(super) async fn attempt(
    core: &Core,
    m: &Market,
    base: &str,
    miss: &mut Miss,
) -> Result<bool, String> {
    let db = &core.inner.deps.db;
    let pending = |e: String| format!("исход прежней конверсии не подтверждён — {e}");
    let first = super::settlement_effect::actionable_order(db, m, base, &m.cex, Side::Sell).await;
    if first
        .map_err(|e| pending(e.message))?
        .is_some_and(|e| e.result.is_none())
    {
        return Err(pending("исходный IOC круга без записанного итога".into()));
    }
    if miss.market_n > miss.applied_n {
        return Ok(false);
    }
    miss.market_n = miss.applied_n + 1;
    Ok(true)
}

/// На диске действие можно возобновить. В памяти замок команды сохраняется до выхода из command.
async fn checkpoint(core: &Core, deal: &Deal) -> Result<(), String> {
    super::persist::save_deal(&core.inner.deps.db, &snap_halted(deal))
        .await
        .map_err(|e| e.to_string())?;
    if let Some(live) = lk(&core.inner.deals).get_mut(&deal.id) {
        live.plan[MARK] = deal.plan[MARK].clone();
        live.proceeds = deal.proceeds;
        live.timeline.clone_from(&deal.timeline);
    }
    Ok(())
}

/// Копия сделки с шагом «остановлена» (для записи после неудачи или частичного итога). Ошибок нет.
fn snap_halted(deal: &Deal) -> Deal {
    let mut d = deal.clone();
    d.step = Step::Halted;
    d
}

/// Закрытие сделки итогом. Возвращает: текст ответа. Ошибок нет (текст по фактическому шагу).
async fn close(core: &Core, deal: &mut Deal, why: &str) -> Result<String, String> {
    super::ledger::finish(core, deal, Step::Closed, why).await;
    if deal.step != Step::Closed {
        return Ok(format!(
            "Сделка {}: записано, сделка не закрыта (шаг {:?}) — см. хронологию",
            deal.id, deal.step
        ));
    }
    Ok(format!(
        "Сделка {} закрыта ({why}): выручка {} − вложено {} − затраты {} = итог {} USDT",
        deal.id,
        deal.proceeds.round_dp(4),
        deal.invested.round_dp(4),
        deal.spent.round_dp(4),
        deal.result_usd.unwrap_or_default().round_dp(4)
    ))
}
