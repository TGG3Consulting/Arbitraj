//! Файл: core/ledger.rs
//! Что делает: учёт сделок (шаг 6 ТЗ): хранение каждой сделки (план и факт по шагам) в SQLite и в памяти,
//! публикация в интерфейс (экран «Сделки»), деньги в открытых сделках (limits.rs), закрытие сделки —
//! итог, план против факта, итог дня (daily.rs: факт или оценка позиции, решения 53, 152), статистика монеты (gas_stats.rs), уведомление deal.closed,
//! пауза направления (signal.route_cooldown_s). Уведомление deal.closed — только если покупка была (решение 105). После перезапуска незакрытые сделки помечаются
//! «прервана перезапуском» и ждут проверки человека: состояние ордеров и переводов в памяти потеряно.
//! Закрытие (Closed) — общий шаг возврата USDT на площадку покупки (решение 138, cash_return_deal.rs).
//! Решение 236: итог закрытой сделки включает затраты возврата USDT (deal_return_cost.rs); пока возврат идёт,
//! deal.closed ждёт (deal_closed.rs) — уходит из cash_return_state::set с фактом после возврата.
//! Кто вызывает: executor.rs, transfers.rs, stuck.rs, manual.rs; engine.rs (load при запуске — ledger_load.rs).
//! Пауза направления — route_pause.rs (решение 293: та же у отклонённой продажи на бирже).
//! Решение 770: вложено, выручка, затраты и итог — в валюте сети по K входа (deal_cash.rs); итог считается при закрытии один раз, экраны, день и
//! отчёты берут готовый result_usd: смена K или настроек его не меняет.
//! От чего зависит: window_deal.rs (решение 245), net_hold.rs (решение 489), deal.rs, deal_closed.rs (текст и отправка deal.closed, решения 216, 236, 237), deal_return_cost.rs, persist.rs, risk.rs, gas_stats.rs, signal.rs, view.rs, cash_return_deal.rs.
//! Решение 266 (ответ Тиграна 13.11): пауза направления не ставится, когда сделка закрыта отказом биржи по ордеру
//! покупки из-за нехватки средств (finish_paused, решает executor.rs buy_refusal_pauses); прочие закрытия — как раньше.
//! Решение 394 (t179, докупка): удачная сделка группы докупки (Closed, продана на площадке плана без перегонов, итог ≥ 0)
//! паузу направления не ставит (route_pause::won), в хронологии — строка об этом; без группы — как раньше. save у сделки
//! группы — след продажи (ride_trail.rs) и общий возврат при уходе с пути (coin_group.rs).
//! Настройки: signal.route_cooldown_s.

use chrono::Utc;
use rust_decimal::Decimal;

use crate::storage::journal::Level;

use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::limits::Exposure;

#[path = "ledger_now.rs"]
mod now;
pub(super) use now::{save_now, write};

/// Вид записи в учёте ядра.
pub(crate) const KIND: &str = "deal";

/// Пересчитывает деньги в открытых сделках по всем сделкам в памяти.
pub(super) fn recompute_exposure(core: &Core) {
    // Решение 534: «в пути» по сетям — только в новой базе (в старой ничего лишнего не считается).
    let by_net = super::net_limits::on(core);
    let deals = lk(&core.inner.deals);
    let mut ex = Exposure::default();
    for d in deals.values().filter(|d| d.is_open()) {
        let reserved = d
            .plan
            .get(super::circle_legacy::FIELD)
            .and_then(|v| v.get("quote_cap"))
            .and_then(|v| serde_json::from_value::<Decimal>(v.clone()).ok())
            .unwrap_or_default();
        let left = (d.invested - d.proceeds).max(reserved).max(Decimal::ZERO);
        *ex.per_coin.entry(d.direction.asset.clone()).or_default() += left;
        if d.step == Step::Transfer {
            ex.in_transit += left;
            if by_net {
                *ex.in_transit_net
                    .entry(d.direction.asset.chain.clone())
                    .or_default() += left;
            }
        }
    }
    *lk(&core.inner.exposure) = ex;
}

/// Сохраняет сделку (память, SQLite, интерфейс). Ошибка базы — в журнал, сделка продолжается.
/// Решение 394 (ревью 3, п. 13): у сделки группы докупки, ушедшей с пути, — пометка «была частью группы»
/// (coin_group_left.rs; сохраняется помеченная копия); без группы — как раньше.
pub async fn save(core: &Core, deal: &Deal) {
    let marked = if deal.group.is_some() {
        super::coin_group_left::mark(core, deal)
    } else {
        None
    };
    let rec: &Deal = marked.as_deref().unwrap_or(deal);
    super::settlement_unit::observe(core, rec);
    // Решение 125: сделка изменилась — задача окон проверяет, не пора ли закрыть окно монеты.
    core.inner.window_kick.notify_one();
    super::window_deal::saved(core, rec); // Решение 245: цена DEX на объём сделки в окне — кто под наблюдением.
    // Решение 413 (третье ревью, Б-1): в учёт памяти — без отметки «факт свежий» (её видит только задача сделки; кнопки
    // и другие входы берут сделку из учёта — читают факт заново).
    // Четвёртое ревью (М-5): и без отметки «баланс не прочитан» — следующий вход из учёта (кнопка, «Вернуть боту»)
    // получает свою попытку режима застрявшей монеты.
    let mut stored = rec.clone();
    stored.fact_fresh = None;
    stored.fact_unread = false;
    // Решение 681: и без отметки «выход уже выбран заново» — кнопка и «Вернуть боту» ждут чистого счёта как обычно.
    stored.reselected = false;
    stored.recounted = false; // Решение 682: и без отметки «перегон уже пересчитан».
    let updated = {
        let mut deals = lk(&core.inner.deals);
        let merged = deals
            .get(&rec.id)
            .is_some_and(|old| super::manual_own::late_sale::merge(&mut stored, old));
        let updated = merged.then(|| stored.clone());
        deals.insert(rec.id.clone(), stored);
        updated
    };
    let rec = updated.as_ref().unwrap_or(rec);
    now::tracked(core, rec);
    if let Err(e) = super::persist::save_deal(&core.inner.deps.db, rec).await {
        core.inner
            .deps
            .log(
                Level::Error,
                "core.ledger",
                None,
                format!("Сделка {} не сохранена: {e}", rec.id),
                None,
            )
            .await;
    }
    now::told(core, rec);
}

/// Закрывает сделку: итог, план против факта, итог дня, статистика монеты, уведомление, пауза направления.
/// Принимает: ядро, сделку, конечный шаг (Closed, Halted, TakenOver), причину.
pub async fn finish(core: &Core, deal: &mut Deal, step: Step, why: &str) {
    finish_paused(core, deal, step, why, true).await
}

/// Что делает: finish с выбором, ставить ли паузу направления (signal.route_cooldown_s). Решение 266 (ответ Тиграна
/// 13.11: «паузить направление из-за денег не нужно»): сделка закрыта потому, что биржа отклонила ордер покупки из-за
/// нехватки средств, — паузы нет (executor.rs buy_refusal_pauses); всё остальное в закрытии — как у finish.
/// Принимает: как finish и `pause` (true — как finish). Ошибок нет.
pub async fn finish_paused(core: &Core, deal: &mut Deal, step: Step, why: &str, pause: bool) {
    // Решение 528: закрыта своя сделка с покупкой на бирже A — деньги на A вернулись/освободились: пауза «ждёт
    // пополнения» биржи A снимается (route_funds.rs), решение 770: в валюте покупки. Закрытие отказа покупки (покупки нет) паузу не снимает.
    if step == Step::Closed && deal.buy.is_some() {
        super::route_funds::release_cash(&deal.direction.buy_on, &deal.direction.buy_cash);
        super::free_cash::forget_buy(core, &deal.direction);
    }
    // Решение 413 (пятое ревью t198): закрытие с остатком зачисления «не присвоено» — остаток не теряется: сделка
    // остаётся отдельной позицией (остановлена, количество = остаток, алерт) — credit_rest::park.
    if step == Step::Closed && super::credit_fact::rest(deal).is_some() {
        let why = format!("закрытие ({why}) при нерешённом остатке зачисления");
        return Box::pin(super::credit_rest_park::park(core, deal, &why)).await;
    }
    // Старая выручка, ждавшая курса USDC↔USDT (запись до решения 516): курса нет — итог вслепую не подводится, сделка
    // остановлена с причиной (proceeds_ledger.rs).
    // Решение 770: K валюты, которого при продаже не было, мог появиться — сумма переводится один раз, до итога.
    let mut step = step;
    if step == Step::Closed {
        super::proceeds_ledger::reprice(core, deal);
    }
    let unpriced_why;
    let mut why = why;
    if step == Step::Closed
        && super::proceeds_ledger::has_unpriced(deal)
        && let Err(e) = super::proceeds_ledger::price_pending(deal)
    {
        // Решение 770: K придёт — закроет её сам бот (proceeds_wait.rs); причина закрытия — первая.
        let mut tail = "";
        if let Some(c) = deal.cash.as_mut().filter(|_| deal.qty <= Decimal::ZERO) {
            c.closing.get_or_insert_with(|| why.to_string());
            tail = " — закроется сама, когда K появится";
        }
        unpriced_why =
            format!("{why}; итог не подведён: курс выручки к единице учёта неизвестен ({e}){tail}");
        why = &unpriced_why;
        step = Step::Halted;
    }
    if step != Step::Halted
        && let Some(c) = deal.cash.as_mut()
    {
        c.closing = None;
    }
    // Шестое ревью (М-7): закрыта или взята человеком — её «исход продажи неизвестен» счёт больше не путает.
    if matches!(step, Step::Closed | Step::TakenOver) {
        deal.sale_unsure = false;
    }
    // Решение 476 (ревью t238): итог разрешений заранее, если ещё не внесён, — в затраты до итога сделки.
    Box::pin(super::sell_approve::collect(core, deal)).await;
    // Решение 180: место в окне выводов, не дошедшее до вывода, освобождается.
    super::withdraw_limit::release(core, &deal.id);
    deal.step = step;
    let mut result = deal.proceeds - deal.invested - deal.spent;
    if step == Step::Closed {
        deal.result_usd = Some(result);
        // Решение 236: затраты возврата USDT, если части уже «вернулись», — в итоге сразу (обычно возврат после).
        deal.return_cost_usd = None;
        super::deal_return_cost::apply(deal);
        result = deal.result_usd.unwrap_or(result);
    }
    // Решение 394 (t179): удачная сделка ГРУППЫ ДОКУПКИ (exec.top_up = да; продана на площадке плана, итог ≥ 0) паузу
    // направления не ставит — спред держится, следующая докупка не ждёт signal.route_cooldown_s (свежесть данных после
    // нашей продажи — ride_trail.rs); без группы (докупка выключена), срыв и убыток — пауза как раньше.
    let won = pause && deal.group.is_some() && super::route_pause::won(deal);
    if won {
        deal.note(super::route_pause::WON_NOTE.to_string());
    }
    deal.note(format!("{}{why}", super::deal_book::end_prefix(step)));
    // Итог дня (решения 53, 152): закрыта — факт (снимает оценку этой сделки); остановлена или «Беру на себя» —
    // оценка позиции: стоимость монет по рынку площадки, где они лежат, − вложено (цены нет — худший случай).
    // Решение 173: итог идёт и площадкам сделки — лимит площадки ставит паузу только ей.
    // Решение 414 (финальное ревью t199): охрана отметки закрываемой сделки (Inner.draw_closing) — снимается в Drop.
    let closing =
        (step == Step::Closed).then(|| super::drawdown_pending::Closing::new(core, &deal.id));
    let trip = match step {
        // Решение 414 (повторное ревью t199): само закрытие — плановые затраты возврата до сохранения (settle_close).
        Step::Closed => super::daily::settle_close(core, deal, result).await,
        Step::Halted | Step::TakenOver => super::daily::provisional(core, deal).await,
        _ => Default::default(),
    };
    // Решение 138: общий шаг после закрытия — возврат выручки USDT на площадку покупки (для всех путей закрытия).
    // Решение 227: по части на каждую площадку выручки — свой перегон.
    let ret = match step {
        Step::Closed => super::cash_return_deal::prepare(core, deal).await,
        _ => vec![],
    };
    // Решение 105: в Telegram — только сделки, где деньги пошли в дело (покупка была). Попытка, закрытая до ордера
    // (пересчёт невыгоден, свободного не хватило, цена сборки хуже допустимой), — только в журнал и на «Сделки».
    // Решение 505: круг Base, вся монета которого ушла в позицию id+«s», — карточку даёт только позиция.
    let wants = (deal.buy.is_some() || !deal.invested.is_zero())
        && !super::circle_legacy::card_in_child(deal);
    // Решение 236: возврат USDT идёт — deal.closed ждёт его конца (факт с затратами возврата; cash_return_state::set).
    let held = wants && super::deal_closed::hold(deal, step, why);
    save(core, deal).await;
    super::withdraw_recovery::ended(core, &deal.id); // Решение 695: сделка в сверке могла ждать монеты этой.
    // Решение 414: сделка сохранена с частями возврата — её затраты дальше по учёту ядра (отметку снимает Drop охраны,
    // и при панике выше — финальное ревью t199).
    drop(closing);
    for job in Box::pin(super::manual_own::human_sale::ready(core, deal, ret)).await {
        job.start(core);
    }
    // Решение 394 (докупка): сделка группы закрыта и сохранена — её отложенная часть в пул группы; последняя — общий
    // возврат USDT (coin_group.rs). Без группы — вызова нет; будущее — в куче (путь продажи чувствителен к стеку).
    if deal.group.is_some() {
        Box::pin(super::coin_group::after_close(core, deal)).await;
    }
    let deps = &core.inner.deps;
    let d = &deal.direction;
    let mut text = format!(
        "{} {} → {}: {why}. План {} USDT, факт {} USDT (вложено {}, выручка {}, затраты {})",
        d.asset.ticker,
        d.buy_on.0,
        d.sell_on.0,
        deal.plan_profit_usd.round_dp(4),
        deal.result_usd
            .map(|r| r.round_dp(4).to_string())
            .unwrap_or_else(|| "—".into()),
        deal.invested.round_dp(4),
        deal.proceeds.round_dp(4),
        deal.spent.round_dp(4)
    );
    if !deal.uncounted.is_empty() {
        text.push_str(&format!("; итог неточный — комиссия не учтена: {}", deal.uncounted.join("; ")));
    }
    deps.log(
        Level::Info,
        "core.deal_closed",
        Some(&d.buy_on.0),
        &text,
        serde_json::to_value(&*deal).ok(),
    )
    .await;
    if wants && !held {
        super::deal_closed::send(core, deal, why).await;
    }
    if let Some(r) = deal.result_usd {
        super::gas_stats::record_result(core, &d.asset, r).await;
    }
    super::daily_commit::announce(core, &trip).await;
    if pause && !won {
        // Пауза направления — route_pause.rs (та же функция у отклонённой продажи на бирже, решение 293).
        super::route_pause::after_close(core, deal).await;
    }
    // Решение 770: K мог прийти, пока сделка сохранялась, — его событие её ещё не видело. Последним: закрытие идёт своей задачей, и её записи
    // не должны опередить записи остановки (критик П8.1, М1).
    if step == Step::Halted && deal.cash.as_ref().is_some_and(|c| c.closing.is_some()) {
        super::proceeds_wait::wake(core);
    }
    // Замок монеты (решение 118, Я-2) снимает тот, кто его взял (executor.rs, manual_halted.rs): закрытие другой
    // сделки той же монеты (например «Продано вручную» у остановленной) не должно снимать замок идущей.
}

/// Новая сделка с уникальным ID (решение 118, Я-17): ID = время до мс + тикер (только буквы и цифры — так его примут
/// ID ордера и вывода); занят в учёте — к нему добавляется счётчик. Выдача и запись в память — под одним замком учёта,
/// поэтому два параллельных расчёта не получат один ID. Принимает: направление, план, прибыль плана, счёт DEX
/// (решение 132; None — без DEX).
/// Возвращает: сделку (уже в памяти учёта; в базу и интерфейс — ledger::save). Ошибок нет.
pub fn open(
    core: &Core,
    d: &crate::core::types::Direction,
    plan: serde_json::Value,
    plan_profit: Decimal,
    account: Option<crate::core::types::DexAccountId>,
) -> Deal {
    let t: String = d
        .asset
        .ticker
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    let base = format!("{}{t}", Utc::now().format("%Y%m%d%H%M%S%3f"));
    // Решение 770: сеть денег сделки на старой базе (cex_net::keep) — до замка учёта.
    let net = super::cex_net::keep(&core.inner.deps.settings, d);
    let mut deals = lk(&core.inner.deals);
    let mut id = base.clone();
    let mut n = 1u32;
    while deals.contains_key(&id) {
        id = format!("{base}{n}");
        n += 1;
    }
    let mut deal = Deal::new(id.clone(), d.clone(), plan, plan_profit);
    // Решение 132: счёт DEX сделки — сразу в учёте (до первого шага сделки).
    deal.dex_account = account;
    deal.cash_net = net;
    deals.insert(id, deal.clone());
    drop(deals);
    super::unsettled::track(core, &deal);
    deal
}

/// Убирает из памяти учёта сделку, которой не было (решение 124: цикл DEX ↔ DEX отказал ДО отправки — ни денег, ни
/// транзакции; в базу и на «Сделки» она не попадала). Принимает: id. Ошибок нет.
pub fn discard(core: &Core, id: &str) {
    lk(&core.inner.deals).remove(id);
}

/// Загрузка сделок при запуске — ledger_load.rs.
pub use super::ledger_load::load;

impl Core {
    /// Все сделки (экран «Сделки»): идущие и история, план против факта.
    pub fn deals(&self) -> Vec<Deal> {
        let mut v: Vec<Deal> = lk(&self.inner.deals).values().cloned().collect();
        v.sort_by_key(|d| std::cmp::Reverse(d.started_at));
        v
    }
}
