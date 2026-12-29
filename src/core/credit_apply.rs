//! Файл: core/credit_apply.rs
//! Что делает: решение 413 (t198) — применение факта счёта биржи к сделке, чьё зачисление ждёт доли (credit_fact.rs):
//! вход распределения (credit_split.rs) по всем ждущим на этом счёте, подтверждение своей доли (количество сделки =
//! доля), замер удержания биржи (deposit_hold.rs), строка хронологии с цифрами: запись депозита, факт, удержание (шт и
//! %), доля, другие сделки на счёте. Решение 660: decide — без ожиданий, только под замком счёта (credit_decide.rs), по
//! распределению очереди (credit_queue.rs); журнал, база и Telegram — после замка (credit_apply_report.rs).
//! Своя доля 0 (на счёте нет монет ждущих) — алерт человеку («Ручное управление»), сделка не закрывается: запись
//! депозита есть, а монет нет — не «фантом», а необъяснённое (решает человек).
//! Баланс не прочитан (estimate) — оценка «запись × (1 − ожидаемое удержание)»: не больше доли сделки при удержании не
//! меньше ожидаемого (чужие монеты не продаются); остаток сверх оценки, если удержания не было, остаётся на счёте и
//! виден в хронологии.
//! Ревью t198 (С2): замер — только однозначный (measurable); остаток «не присвоено» — credit_fact::rest, решает
//! тихий момент счёта (credit_rest.rs, пятое ревью). Выход из «ждёт доли» на круге сверки — credit_halted.rs.
//! Уведомление, доля 0 и оценка — credit_alert.rs.
//! Кто вызывает: credit_decide.rs (decide), credit_queue.rs, credit_visible_text.rs, manual_price_exec.rs (input),
//! remain_apply.rs (input, with_shares).
//! От чего зависит: credit_split.rs, credit_fact.rs, credit_text.rs, credit_lock.rs (sync), deposit_hold.rs,
//! remain_others.rs, deal_words.rs, credit_alert.rs (notice), settings.
//! Настройки: transfer.credit_amount_tolerance_pct (допуск на округление, по площадке и монете; не задан — 0).

use rust_decimal::Decimal;

use crate::settings::read::At;

use super::credit_apply_report::Report;
use super::credit_fact::Basis;
use super::credit_split::{Input, Pending, Split};
use super::deal::Deal;
use super::engine::Core;
use super::remain_others::Others;

/// Что делает: входы распределения для счёта сделки: ждущие — другие ждущие и сама сделка, если ждёт; подтверждённые —
/// учёт других и свой. Принимает: ядро, сделку, факт, других. Возвращает: Input. Ошибок нет.
pub fn input(core: &Core, deal: &Deal, fact: Decimal, o: &Others) -> Input {
    let mut pending = o.pending.clone();
    // Третье ревью (С-Е): монеты сделок, уходящих с этого счёта (вывод ещё может не быть списан), — не в пуле ждущих.
    let mut confirmed = o.qty + o.leaving_qty;
    match super::credit_fact::here(deal).filter(|_| super::credit_fact::pending(deal)) {
        Some(c) => pending.push(Pending {
            id: deal.id.clone(),
            record: c.record,
            outsider: c.outsider,
            seen: c.outsider_at,
        }),
        None => confirmed += deal.qty,
    }
    let a = deal.held_asset();
    let coin = super::coin_key::scope_id(a);
    let at = At {
        venue: Some(&deal.at.0),
        coin: Some(&coin),
    };
    let tol = core
        .inner
        .deps
        .settings
        .decimal("transfer.credit_amount_tolerance_pct", at)
        .unwrap_or_default();
    Input {
        fact,
        confirmed,
        pending,
        // Сделка в пути сюда, замок не взят или сделка уходит отсюда (повторное ревью, С-1) — замер неоднозначен.
        // Четвёртое ревью (С-7): на счёте продажа с неизвестным исходом — тоже неоднозначно.
        unclear: !o.unclear.is_empty()
            || !o.leaving.is_empty()
            || super::credit_lock::unsure(core, &deal.at, deal.held_asset(), &deal.id),
        hold_pct: super::deposit_hold::expected_pct(core, &deal.at, a),
        tol_pct: tol,
    }
}

/// Что делает: монеты других сделок на счёте с долями ждущих (для сверки остатка подтверждённой сделки): qty других +
/// доли других ждущих. Принимает: других, распределение. Возвращает: Others (pending перенесены в qty). Ошибок нет.
pub fn with_shares(o: &Others, sp: &Split) -> Others {
    let mut out = o.clone();
    for p in &o.pending {
        let q = sp.share_of(&p.id).unwrap_or_default();
        out.qty += q;
        out.deals.push((p.id.clone(), q));
    }
    out.pending.clear();
    out.deals.sort();
    out
}

/// Что делает: решает долю своей ждущей сделки по распределению (шапка): запись в сделку и учёт памяти. Без ожиданий —
/// вызывается под замком счёта. Зовёт только credit_decide.rs (сторож tests/credit_decide_owner_guard.rs). Принимает:
/// ядро, сделку, факт, других, распределение. Возвращает: отчёт для credit_apply_report::report. Ошибок нет.
pub fn decide(core: &Core, deal: &mut Deal, fact: Decimal, o: &Others, sp: &Split) -> Report {
    let raw = sp.raw_of(&deal.id).unwrap_or_default();
    let capped = sp.share_of(&deal.id).unwrap_or_default();
    // Третье ревью (С-В): однозначный замер (тихий момент: одна ждущая, снимок посторонних, никого в пути, без лишнего)
    // — удержание измерено на этой сделке: доля по факту без ограничения ожидаемым (реальные 0 % — продаёт всё своё).
    let measured = measurable(core, deal, sp, raw);
    let share = if measured { raw } else { capped };
    let record = super::credit_fact::here(deal).map_or(deal.qty, |c| c.record);
    // Пятое ревью t198: доля не окончательна — остаток «не присвоено» (решит тихий момент счёта, credit_rest.rs;
    // ограничение удержанием применено один раз, здесь): лишнее сверх ограничения; через счёт идут другие сделки или
    // продажа с неизвестным исходом — до записи × (1 − ожидаемое удержание) (верхняя граница = количество + остаток).
    let unclear = !o.unclear.is_empty()
        || !o.leaving.is_empty()
        || super::credit_lock::unsure(core, &deal.at, deal.held_asset(), &deal.id)
        // Решение 660: монет не хватило, а раньше зачислена другая ждущая — её часть отдана не нам, своё ещё придёт.
        || (sp.over && super::credit_queue::behind(core, deal, o));
    // Шестое ревью (Б-1): верхняя граница — запись × (1 − ожидаемое удержание), не запись: удержанное биржей в остаток
    // не входит (иначе — фантом).
    let hold = super::deposit_hold::expected_pct(core, &deal.at, deal.held_asset());
    let cap = record * (Decimal::ONE - hold / Decimal::ONE_HUNDRED);
    let rest = if measured {
        Decimal::ZERO
    } else if unclear {
        cap.max(raw) - share
    } else {
        raw - share
    };
    let text = super::credit_text::describe(core, deal, fact, o, sp, (record, share));
    if share <= Decimal::ZERO {
        super::credit_lock::sync(core, deal);
        return Report {
            text,
            zero: true,
            hold: false,
            tg: None,
        };
    }
    super::credit_fact::confirm(deal, share, Basis::Balance);
    super::credit_fact::set_rest(
        deal,
        rest.trunc_with_scale(share.scale().max(record.scale())),
    );
    let text = match super::credit_fact::rest(deal) {
        Some(r) => format!(
            "{text}; не присвоено {} — решится в тихий момент счёта (решение 413): сделка с ним не закрывается",
            super::deal_words::coins(r, &deal.direction.asset.ticker)
        ),
        None => text,
    };
    deal.note(text.clone());
    super::credit_lock::sync(core, deal);
    // Замер — сразу в памяти (расчёт следующих сделок видит его); база, журнал и Telegram — после замка, фоном.
    if measured {
        let sample = super::deposit_hold::Sample {
            records: sp.records,
            credited: sp.records - sp.held,
            pct: sp.held_pct(),
            at: chrono::Utc::now(),
            deals: sp.shares.iter().map(|(id, _)| id.clone()).collect(),
        };
        super::deposit_hold::put(core, &deal.at, deal.held_asset(), sample);
    }
    Report {
        text,
        zero: false,
        hold: measured,
        tg: super::credit_alert::notice(deal, record, share),
    }
}

/// Что делает: ревью t198 (С2) — замер удержания пишется только однозначный: распределение однозначно (одна ждущая,
/// снимок посторонних, никого в пути, без лишнего — credit_split.rs measurable), доля — не пыль (не меньше минимального
/// ордера пары биржи по цене покупки сделки, dust.rs — минимумы пары из API биржи; цены покупки нет — не меряем), и это
/// не ручное действие (risk_count::is_manual: кнопка человека — сделка могла быть тронута руками). Принимает: ядро,
/// сделку, распределение, долю. Возвращает: да — писать замер. Ошибок нет.
fn measurable(core: &Core, deal: &Deal, sp: &Split, share: Decimal) -> bool {
    if !sp.measurable || super::risk_count::is_manual() {
        return false;
    }
    // Решение 770: правила пары и цена — в одной валюте, валюте пары сделки здесь.
    let cash = super::deal_cash::pair_at(deal, &deal.at);
    let Some(price) = super::deal_cash::price_at(deal, &deal.at, &cash) else {
        return false;
    };
    let on = super::venue_ticker::ticker_on(core, deal.held_asset(), &deal.at);
    !super::dust::is_dust(core, &deal.at, &on, &cash, share, price)
}
