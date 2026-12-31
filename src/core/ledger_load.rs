//! Файл: core/ledger_load.rs
//! Что делает: загрузка сделок при запуске (вынесено из ledger.rs): незакрытые — «прервана перезапуском», шаг Halted,
//! уведомление risk.stop и оценка позиции в итог дня (решения 53, 152); ждущие решения человека остаются ждать; у закрытой
//! сделки возврат USDT «идёт» — задача потеряна вместе с памятью: дошёл ли вывод, выясняет бот, иначе «не вернулись» со
//! страховкой (решения 138, 624 — cash_return_state/restart.rs).
//! Решение 236: у закрытой сделки затраты возврата USDT вносятся в итог (deal_return_cost::apply; старые записи — в
//! памяти, без записи в базу); отложенное deal.closed, если возврат больше не идёт, — отправляется.
//! Решение 394: закрытая сделка группы докупки, чья выручка ждала общего возврата группы (Deal.group.wait), — «не
//! вернулись» со страховкой (ожидание жило в памяти). Ревью 3, Н2: если её ID есть в GroupSum.deals сохранённого
//! носителя общего возврата (процесс упал после сохранения носителя, до сохранения остальных — coin_group_flush.rs),
//! её выручка — в общем возврате носителя: «общий возврат в сделке …», без «не вернулись» (носитель числит всю сумму).
//! Решение 587: наоборот — сделка записана «в общем возврате», а носитель нет (coin_group_left.rs unsent): «не вернулись» на свою сумму.
//! Решение 497 (S1, Р17.1): сделка, чья продажа шла при остановке, — Halted «выясняется после перезапуска», исход
//! выясняет core/restart_resolve.rs (не вышло — interrupt, как раньше). Решение 627: покупка Ethereum с закрытым путём — restart_buy.rs.
//! Решения 569, 571: открытая сделка цикла (`cycle` в плане) и обмена выручки (`convert`) — тоже в выяснение (restart_cycle.rs,
//! restart_convert.rs через restart_resolve.rs), резерв дневного лимита — до исхода (day_reserve.rs restore); копилки — load.
//! Кто вызывает: engine.rs (через ledger::load), core/restart_resolve.rs (interrupt).
//! От чего зависит: ledger.rs (save, KIND), persist.rs, daily.rs, daily_value.rs, cash_return_state.rs, deal.rs,
//! deal_return_cost.rs, deal_closed.rs, group_notice.rs.
//! Настройки: нет.

use crate::storage::journal::Level;

use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::ledger::{KIND, recompute_exposure, save};

/// Начало строки хронологии «прервана перезапуском» — момент остановки сделки (решение 257: отчёт «Итоги сделок» берёт
/// по ней время конца сделки, report/rows_time.rs).
pub const INTERRUPTED: &str = "Сделка прервана перезапуском";

/// Загружает сделки при запуске. Незакрытые — «прервана перезапуском», шаг Halted, уведомление.
pub async fn load(core: &Core) {
    let deps = &core.inner.deps;
    // Аудит code-audit-2 М2: этапы «Купить газ» из wallet_state.sqlite.
    super::gas_buy::restore(core).await;
    // Решение 611: переводы USDT вне сделок, чей итог не записан, — «проверьте».
    super::cash_transfer::record::load(core).await;
    // Решение 571: копилки выручки циклов — до сделок (выяснение обмена читает converting).
    super::proceeds_pot::load(core).await;
    let deals = match super::persist::load::<Deal>(&deps.db, KIND).await {
        Ok(d) => d,
        Err(e) => {
            deps.log(Level::Error, "core.ledger", None, format!("Сделки не загружены: {e}"), None).await;
            super::ticker_kept::freeze(core);
            super::fund_book_restart::note_resumed(core);
            return;
        }
    };
    // Ревью 3, Н2: сделки, чья выручка вошла в общий возврат сохранённого носителя: ID → носитель.
    let shared: std::collections::HashMap<String, String> = deals
        .iter()
        .filter_map(|x| x.group.as_ref().map(|g| (x, g)))
        .filter(|(_, g)| g.wait.is_none())
        .filter_map(|(x, g)| g.sum.as_ref().map(|s| (x, s)))
        .flat_map(|(x, s)| s.deals.iter().map(move |id| (id.clone(), x.id.clone())))
        .collect();
    let known: std::collections::HashSet<String> = deals.iter().map(|d| d.id.clone()).collect();
    // Решение 587: группы, чей общий возврат начинался, а носитель о нём в базе не знает, — перевод мог уйти.
    let started: std::collections::HashSet<(String, Option<String>)> = deals
        .iter()
        .filter_map(|d| d.group.as_ref().filter(|g| g.shared_in.is_some() && !shared.contains_key(&d.id)))
        .map(|g| (g.id.clone(), g.cur.clone()))
        .collect();
    let mut resolving: Vec<String> = Vec::new();
    let mut back = super::cash_return_state::restart::Batch::default();
    // Решение 619: ID выводов из базы заняты — до первого нового вывода.
    deals.iter().for_each(super::cash_transfer::clue::owned);
    lk(&core.inner.usdt_moves.open).values().for_each(|x| x.clue.own(&x.id));
    for mut d in deals {
        if d.channel_costs
            .as_ref()
            .is_some_and(|v| !v.recovered.is_empty())
        {
            super::channel_cost_recovery::watch(&d.id);
        }
        super::cycle_plan::restore_chain(&mut d);
        super::closed_late::loaded(&d); // Решение 670.
        // Шаг 4, часть 2 (решение 516): открытая старая сделка денежного круга не ведётся и не прерывается — строка журнала.
        if d.is_open() && super::circle_legacy::is_cycle(&d) {
            let t = super::circle_legacy::open_note(&d);
            deps.log(Level::Warn, "core.ledger", Some(&d.at.0), t, None)
                .await;
        }
        // Ждущие решения человека остаются ждать (алерты загружает manual.rs).
        if d.is_open()
            && d.step != Step::WaitingHuman
            && d.plan.get(super::circle_legacy::FIELD).is_none()
        {
            // Решение 497 (S1, Р17.1): продажа сделки на площадке DEX шла при остановке — сначала бот сам выясняет её исход
            // (core/restart_resolve.rs); «прервана перезапуском» — только если выяснить не удалось.
            // Решения 569, 571 (Б5): сделка цикла DEX ↔ DEX (оба режима) и сделка обмена выручки — тоже в выяснение
            // (restart_cycle.rs, restart_convert.rs); резерв худшего убытка дня — до исхода (Я4, day_reserve.rs).
            if d.plan.get("cycle").is_some() || d.plan.get("convert").is_some() {
                d.step = Step::Halted;
                d.note(super::restart_resolve::RESOLVING);
                save(core, &d).await;
                super::day_reserve::restore(core, &d);
                resolving.push(d.id.clone());
                continue;
            }
            if super::restart_buy::take(&d) || (d.step == Step::Selling && super::chain::dexes(core).contains(&d.at)) {
                d.step = Step::Halted;
                d.note(super::restart_resolve::RESOLVING);
                save(core, &d).await;
                resolving.push(d.id.clone());
                continue;
            }
            interrupt(core, &mut d).await;
        } else if super::cash_return_state::restart::part(core, &mut d, &mut back) {
            // Решения 138, 624: возврат USDT прерван перезапуском — бот выясняет, дошёл ли вывод; нечем — «не вернулись».
            super::deal_return_cost::apply(&mut d);
            back.closed(&d);
            // Решение 394 (ревью 3, Н4): «Итог группы» носителя, уже известившего о закрытии.
            let total = super::group_notice::take(&mut d);
            save(core, &d).await;
            if let Some(t) = total {
                super::group_notice::send(core, &d, &t).await;
            }
        } else if d.group.as_ref().is_some_and(|g| g.wait.is_some())
            && let Some(bearer) = shared.get(&d.id)
        {
            // Ревью 3, Н2: выручка уже в общем возврате носителя (он сохранён и числит всю сумму).
            if let Some(g) = d.group.as_mut() {
                g.wait = None;
                g.shared_in = Some(bearer.clone());
            }
            let cur = d.group.as_ref().and_then(|g| g.cur.clone()).unwrap_or_else(|| "USDT".into());
            d.note(format!("Возврат {cur}: 0 — общий возврат группы в сделке {bearer} (восстановлено при запуске, решение 394)"));
            back.closed(&d); // Решение 672: её сообщение не ждёт возврата, а уйти не успело.
            save(core, &d).await;
        } else if let Some((from, amount, text, maybe)) = super::coin_group_left::unsent(core, &d, &shared, &known, &started) {
            if let Some(g) = d.group.as_mut() {
                (g.wait, g.shared_in) = (None, None);
            }
            let why = super::cash_return_state::Why { text: &text, maybe };
            // Решение 770: и эта часть подписана валютой выручки; неясна — «Перегнать» откажет с причиной (cash_return_drift.rs).
            let cur = super::cash_return_drift::sign(core, &d, &from, &d.direction.buy_on, &[]).await.ok().flatten();
            super::cash_return_deal::not_returned_in(core, &mut d, (amount, cur), &from, why).await;
            super::deal_return_cost::apply(&mut d);
            let notice = super::deal_closed::take_ready(&mut d);
            save(core, &d).await;
            if let Some(why) = notice {
                super::deal_closed::send(core, &d, &why).await;
            }
        } else {
            // Решение 236: затраты возврата USDT — в итоге сделки; у записи до решения итог исправляется в памяти
            // (запись в базе — как была, до следующего сохранения сделки).
            super::deal_return_cost::apply(&mut d);
            back.closed(&d);
            lk(&core.inner.deals).insert(d.id.clone(), d.clone());
            // Решение 405 (М2): набор сделок, которые ещё что-то держат (unsettled.rs).
            super::unsettled::track(core, &d);
            // Решение 464 (t238, ревью): исход продажи неизвестен — монета на площадке заблокирована (sale_marks.rs).
            super::sale_marks::track(core, &d);
        }
    }
    super::manual_own::stop_book::load(core).await;
    recompute_exposure(core);
    super::chain_open_load::restore(core).await; // решение 618: реестр выводов, засчитанных по блокчейну
    super::fund_book_restart::note_resumed(core); // решения 577, 633: до первого поиска приходов
    back.start(core);
    super::cash_swap::resume(core); // решение 770: обмен валют продолжается с записанного шага
    if !resolving.is_empty() {
        super::restart_resolve::spawn(core, resolving);
    }
}

/// «Прервана перезапуском — проверьте вручную»: шаг Halted, оценка позиции в итог дня, журнал и risk.stop (как до
/// решения 497 S1; restart_resolve.rs зовёт её, если исход выяснить не удалось). Принимает: ядро, сделку. Ошибок нет.
pub(super) async fn interrupt(core: &Core, d: &mut Deal) {
    let deps = &core.inner.deps;
    let d = &mut *d;
    // Решение 685: ожидание открытия вывода само не продолжается — цен и справочника после старта ещё нет.
    let waited = if super::withdraw_closed::cut_short(d) { super::deal_text::WAITED } else { "" };
    let text = format!(
        "{INTERRUPTED} (шаг: {}, {}){waited} — проверьте вручную",
        super::deal_text::step_name(d.step),
        super::deal_text::coins_at(d)
    );
    let tg = super::deal_text::interrupted(d);
    d.step = Step::Halted;
    d.note(text.clone());
    // Решения 53, 152: остановленная сделка — оценка позиции в итог дня (цены ещё нет — худший случай).
    // При запуске рыночных данных ещё нет (стаканы и пулы не загружены), а котировка DEX пошла бы на узел и
    // задержала запуск — оценка сразу «цены нет».
    let est = super::daily_value::estimate(d, Err("перезапуск: рыночных данных ещё нет".into()));
    let trip = super::daily::record_stop(core, d, est).await;
    super::daily_commit::announce(core, &trip).await;
    deps.log(Level::Warn, "core.ledger", Some(&d.at.0), &text, None)
        .await;
    deps.notify("risk.stop", Some(&d.at.0), &tg).await;
    save(core, d).await;
}
