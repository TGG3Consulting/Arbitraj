//! Файл: core/manual_own/sold.rs
//! Что делает: «Продано вручную» (решения 100, 236, 587) — человек продал остаток сделки сам и вводит только свою выручку;
//! сделка закрывается фактом, дальше бот сам везёт на площадку покупки свою выручку и ввод человека. Вынесено из
//! manual_halted.rs; по критике реализации добавлено: сначала — вопрос площадке об исходе продажи бота (late_ask.rs), отказ
//! вводу, который не помещается в счёт (fits), строка об оставшихся монетах (left.rs).
//! Кто вызывает: core/commands.rs (SoldManually) через manual_halted.rs.
//! От чего зависит: claim.rs, late_ask.rs, sold_check.rs, sold_text.rs, human_sale.rs, left.rs, ledger.rs (finish),
//! proceeds_ledger.rs, proceeds_wait.rs, credit_fact.rs, coin_ride.rs, manual_wait.rs, manual.rs (persist).
//! Настройки: manual.sold_max_over_pct — через sold_check.rs; risk.outcome_poll_s — через late_ask.rs.

use std::str::FromStr;

use rust_decimal::Decimal;

use crate::core::deal::{Deal, Step};
use crate::core::engine::Core;
use crate::core::manual_wait::defer;
use crate::core::types::VenueId;
use crate::core::{coin_ride, credit_fact, ledger, manual, proceeds_ledger};

use super::late_ask::{Next, first};
use super::sold_text::Ask;
use super::{claim, human_hold, human_sale, left, sold_check, stop_book};

/// Помещается ли ввод в счёт сделки: выручка с вводом и проценты от неё считаются без переполнения. Принимает: сделку,
/// ввод. Ошибки: сумма слишком велика.
pub fn fits(d: &Deal, got: Decimal) -> Result<(), String> {
    let sum = d.proceeds.checked_add(got).and_then(|x| x.checked_mul(Decimal::ONE_HUNDRED));
    sum.map(|_| ()).ok_or_else(|| format!("сумма {got} слишком велика — проверьте ввод"))
}

/// «Продано вручную»: ввод (0 — ничего) закрывает остановленную, ждущую решения или «Беру на себя» сделку. Закрывает тот,
/// кто держит монету и снял запись (claim.rs); монета занята — ожидание 405, шаг и запись не тронуты.
/// Принимает: id сделки, выручку (строка, ≥ 0), площадку вопроса, кто. Возвращает: текст. Ошибки: сумма, сделки нет, запись у другой кнопки,
/// количество изменилось; решение 236 — ввод больше стоимости остатка по рынку больше чем на manual.sold_max_over_pct %;
/// бот нашёл свою продажу части монет — остаток другой, ввести снова.
/// Решение 770: сделка ждёт K — принимается только 0.
/// cur — валюта выручки, которую назвал вопрос (human_sale.rs named); в учёт она идёт один раз, через K сделки.
/// Решение 621: at — площадка, которую назвал вопрос; сменилась или не названа — отказ, деньги не записаны.
pub async fn sold_manually(core: &Core, deal_id: &str, (usdt, cur): (&str, Option<&str>), at: Option<&VenueId>, who: &str) -> Result<String, String> {
    let got = Decimal::from_str(usdt.trim().replace(',', ".").as_str())
        .map_err(|_| format!("выручка «{usdt}» — не число"))?;
    if got < Decimal::ZERO {
        return Err("выручка не может быть отрицательной".into());
    }
    // Решение 413 (шестое ревью, С-2): остаток «не присвоено» — к человеку целиком (в вопросе — количество с ним).
    let look = || {
        claim::look(core, deal_id).map(|mut d| {
            d.qty = claim::coins(&d);
            d
        })
    };
    let snap = look()?;
    fits(&snap, got)?;
    // Решение 770 (критик П8.1, О1): монет нет, выручка бота записана и ждёт K — ввод прибавился бы к ней второй раз.
    if got > Decimal::ZERO
        && let Some(sums) = crate::core::proceeds_wait::sums(&snap)
    {
        return Err(format!("выручка {sums} уже записана, ждём K — сделка закроется сама. Ввод {got} не записан: здесь принимается только 0"));
    }
    claim::same_place(&snap, at)?;
    let asked = match Box::pin(first(core, &snap)).await {
        Next::Input(t) => t,
        Next::Done(r) => return r,
    };
    let mut snap = look()?;
    // Решение 621: монеты в пути — цена и монета расчётов той площадки, о которой был вопрос (sold_text.rs).
    if let Some(to) = stop_book::place_of(&snap) {
        snap.at = to;
    }
    let cur = human_sale::named(core, &snap, &snap.at, cur)?;
    let checked = sold_check::check(core, &snap, (got, cur.as_deref())).await?;
    // Решение 118 (Я-2): одна сделка на монету; решение 405 — занята: ждём окончания её сделок, команда повторится сама.
    let key = crate::core::coin_key::CoinKey::of(snap.held_asset());
    let ticker = snap.direction.asset.ticker.clone();
    if !coin_ride::take(core, &key) {
        let old = format!("по монете {ticker} идёт другая сделка — продайте после её окончания");
        return defer(core, &key, &ticker, old);
    }
    let mut deal = match claim::take(core, deal_id, snap.qty, claim::Asked::Question(at)) {
        Ok(d) => d,
        Err(e) => {
            coin_ride::free_active(core, &key);
            return Err(e);
        }
    };
    // Решение 621: перевода не дождались — монеты были на получателе (часть выручки — его, «Перегнать» жмёт человек).
    let late = stop_book::place_of(&deal);
    if let Some(to) = &late {
        deal.at = to.clone();
    }
    let ask = Ask::of_cur(core, &deal, cur.clone());
    credit_fact::set_rest(&mut deal, Decimal::ZERO);
    let share = human_sale::share(&deal, snap.qty);
    let at = deal.at.clone();
    // Вложено — в валюте сети; K валюты ввода нет — сравнить не с чем: без проверки по рынку сам он не поедет.
    let worth = crate::core::deal_cash::value_in(&deal, &at, cur.as_deref(), got).unwrap_or(Decimal::MAX);
    let hold = late.is_none() && human_sale::goes_itself(checked.passed, worth, share);
    // Ввод — в валюте вопроса; в proceeds и в human_sales — одной записью сделки.
    let cash = human_sale::pair(&deal, &at, cur.as_deref());
    Box::pin(proceeds_ledger::add(core, &mut deal, &at, &cash, got)).await;
    deal.human_sales.push(human_sale::HumanSale {
        venue: at,
        qty: snap.qty,
        amount: got,
        cur,
        share,
        hold,
        seen: false,
        saved: false,
        by: who.to_string(),
        at: chrono::Utc::now(),
    });
    if let Some(t) = &asked {
        deal.note(t.clone());
    }
    deal.note(ask.note(who, got, deal.proceeds, hold, share));
    if let Some(c) = &checked.text {
        deal.note(format!("Продано вручную: {c}"));
    }
    deal.qty = Decimal::ZERO;
    ledger::finish(core, &mut deal, Step::Closed, "продано вручную человеком").await;
    // Решение 165: снять метку монеты — иначе следующая сделка по ней ждала бы до перезапуска.
    coin_ride::free_active(core, &key);
    // Алерт из базы — только после подтверждённой записи закрытия (human_sale::ready): иначе после перезапуска ввести сумму
    // было бы негде.
    if human_sale::saved(&deal) {
        manual::persist(core).await;
    } else {
        manual::publish(core);
    }
    let mut tail: String = asked.into_iter().chain(checked.text).map(|t| format!("; {t}")).collect();
    // Критика реализации, В3: монеты остались — сказать; закрытие и перевод уже идут.
    if snap.qty > Decimal::ZERO
        && let Some(t) = left::line(core, &deal).await
    {
        human_hold::note(core, deal_id, &t).await;
        tail.push_str(&format!("; {t}"));
    }
    // Шестое ревью (С-2): ответ — по фактическому шагу сделки.
    if deal.step != Step::Closed {
        return Ok(format!(
            "Сделка {deal_id}: выручка {got} записана, сделка не закрыта (шаг {:?}) — см. хронологию{tail}",
            deal.step
        ));
    }
    Ok(format!("{}{tail}", ask.answer(core, &deal, got)))
}
