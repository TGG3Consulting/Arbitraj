//! Файл: core/manual.rs
//! Что делает: ручное управление (решение 37): алерт «убыток выше порога» с кнопками «Продать сейчас»
//! и «Беру на себя»; «Беру на себя» — монеты списываются из учёта бота, бот работает дальше; «Вернуть
//! боту» — монеты возвращаются в учёт по реальному балансу площадки и продаются по общим правилам
//! (выгодно — сразу, иначе режим застрявшей монеты). Алерты и монеты человека хранятся в учёте ядра.
//! Решение 177: продажа кнопкой — ручная команда (risk_count.rs, не «ошибка площадки подряд»); тот же отказ по той же
//! записи — обновление алерта, а не новый (manual_repeat.rs); итог продажи — отдельным событием (manual_outcome.rs).
//! Решение 235: «Продать сейчас» — по рынку без порогов убытка и «выгодно» до конца (sell::BUTTON, manual_sell.rs);
//! «Продать и перегнать» — проход оценки всех площадок, перегон на лучшую и продажа там (manual_relay.rs).
//! Кто вызывает: stuck.rs (raise_alert), commands.rs (команды), engine.rs (load при запуске).
//! От чего зависит: manual_own (load.rs, hold.rs — «Беру на себя»), deal.rs, ledger.rs, sell.rs, persist.rs, view.rs, deps.rs (шлюз — балансы), manual_repeat.rs,
//! risk_count.rs.
//! Настройки: нет.

use chrono::Utc;
use rust_decimal::Decimal;

use crate::core::types::{BalanceRecovery, ManualHolding, SaleLeast, StuckAlert};
use crate::notify::human::{self as hu, Msg};
use crate::storage::journal::Level;

use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::view::CoreEvent;

/// Публикует алерты и монеты человека в интерфейс.
pub fn publish(core: &Core) {
    let alerts = lk(&core.inner.alerts)
        .values()
        .filter(|(a, _)| a.visible())
        .map(|(a, _)| a.clone())
        .collect();
    let holdings = lk(&core.inner.holdings)
        .values()
        .map(|(h, _)| h.clone())
        .collect();
    core.inner.live.send(CoreEvent::Manual { alerts, holdings });
}

static ALERT_STORE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(super) async fn save_alerts(core: &Core) -> Result<(), crate::storage::db::DbError> {
    let _write = ALERT_STORE.lock().await;
    let alerts = lk(&core.inner.alerts).values().cloned().collect::<Vec<_>>();
    super::persist::save(&core.inner.deps.db, "manual_alerts", "all", &alerts).await
}

/// Сохраняет алерты и монеты человека (вместе со сделкой) в учёт ядра.
pub async fn persist(core: &Core) {
    let db = &core.inner.deps.db;
    let holdings: Vec<(ManualHolding, Deal)> = lk(&core.inner.holdings).values().cloned().collect();
    let r1 = save_alerts(core).await;
    let r2 = super::persist::save(db, "manual_holdings", "all", &holdings).await;
    if let Err(e) = r1.and(r2) {
        core.inner
            .deps
            .log(
                Level::Error,
                "core.manual",
                None,
                format!("Ручное управление не сохранено: {e}"),
                None,
            )
            .await;
    }
    publish(core);
}

/// Загружает алерты и монеты человека при запуске. Ошибка базы — в журнал.
pub async fn load(core: &Core) {
    let db = &core.inner.deps.db;
    let alerts = super::persist::load::<Vec<(StuckAlert, Deal)>>(db, "manual_alerts").await;
    let holdings = super::persist::load::<Vec<(ManualHolding, Deal)>>(db, "manual_holdings").await;
    match (alerts, holdings) {
        (Ok(a), Ok(h)) => {
            // Решение 587: записи сверяются со сделками учёта (закрытые не показываются) — manual_own/load.rs.
            let (a, h) = (a.into_iter().flatten().collect(), h.into_iter().flatten().collect());
            let interrupted = super::manual_own::load::apply(core, a, h).await;
            for id in interrupted {
                super::withdraw_recovery::announce(core, &id).await;
            }
        }
        (Err(e), _) | (_, Err(e)) => {
            core.inner
                .deps
                .log(
                    Level::Error,
                    "core.manual",
                    None,
                    format!("Ручное управление не загружено: {e}"),
                    None,
                )
                .await
        }
    }
    publish(core);
}

/// Алерт: сделка ждёт решения человека — «убыток выше порога» (stuck.rs) или «продажа не прошла» (sell.rs,
/// решение 100). Уведомление stuck.loss_alert — текст; кнопки — запись manual.record (решение 156).
/// Решение 177: тот же отказ (error) по записи, с которой человек запустил продажу, — та же запись обновляется
/// (причина, попытка), уведомления и события алерта нет (manual_repeat.rs).
/// Принимает: сделку, убыток % (None — котировки нет), причину, текст отказа продажи (None — алерт по убытку).
/// Ошибок нет.
pub async fn raise_alert(
    core: &Core,
    deal: Deal,
    loss_pct: Option<Decimal>,
    reason: String,
    error: Option<String>,
) {
    Box::pin(raise_alert_with(
        core,
        deal,
        loss_pct,
        reason,
        error,
        Vec::new(),
    ))
    .await
}

/// Как raise_alert; решение 408 — holders: сделки-держатели монет на счёте (remain_fact.rs all_foreign) — кнопки
/// «Открыть сделку <ID>» у записи в Telegram. Ошибок нет.
pub fn raise_alert_with(
    core: &Core,
    mut deal: Deal,
    loss_pct: Option<Decimal>,
    reason: String,
    error: Option<String>,
    holders: Vec<String>,
) -> impl std::future::Future<Output = ()> + '_ {
    // Решение 413 (третье ревью, Б-1): карточка может ждать часами.
    deal.fact_fresh = None;
    deal.reselected = false; // Решение 681: в алерт — без отметки повторного выбора, сделку возьмёт кнопка.
    deal.recounted = false; // Решение 682: и без отметки пересчёта.
    Box::pin(raise(
        core,
        deal,
        (loss_pct, None),
        reason,
        error,
        holders,
        None,
    ))
}

/// Алерт по котировке: уже учтённую в решении чистую выручку сохраняем как итог в USDT и процент.
pub fn raise_quoted(
    core: &Core,
    deal: Deal,
    net: Option<Decimal>,
    reason: String,
    error: Option<String>,
) -> impl std::future::Future<Output = ()> + '_ {
    raise_part(core, deal, net, reason, error, false)
}

/// Что делает: raise_quoted; решение 751 — `unseen`: выручка только видимой части, а стакан биржи пришёл не весь. Процента убытка у
/// записи тогда нет («не известен»), сумма остаётся — это худший случай для порогов дежурного (notify/duty/incident.rs).
/// Принимает: как raise_quoted и признак. Ошибок нет.
pub fn raise_part(
    core: &Core,
    mut deal: Deal,
    net: Option<Decimal>,
    reason: String,
    error: Option<String>,
    unseen: bool,
) -> impl std::future::Future<Output = ()> + '_ {
    let pct = net.filter(|_| !unseen).map(|v| deal.loss_pct_if(v));
    let usd = net.map(|v| -deal.result_if(v));
    // Решение 661: остаток после частичной продажи — сколько он стоил и сколько дают здесь, отдельной строкой причины.
    let reason = match super::sell_rest::line(core, &deal, net) {
        Some(l) => format!("{reason}. {l}"),
        None => reason,
    };
    deal.fact_fresh = None;
    deal.reselected = false; // Решение 681: в алерт — без отметки повторного выбора, сделку возьмёт кнопка.
    deal.recounted = false; // Решение 682: и без отметки пересчёта.
    Box::pin(raise(
        core,
        deal,
        (pct, usd),
        reason,
        error,
        Vec::new(),
        None,
    ))
}

pub(super) async fn raise_balance_recovery(core: &Core, mut deal: Deal, reason: String) {
    deal.fact_fresh = None;
    deal.reselected = false; // Решение 681: в алерт — без отметки повторного выбора, сделку возьмёт кнопка.
    deal.recounted = false; // Решение 682: и без отметки пересчёта.
    Box::pin(raise(
        core,
        deal,
        (None, None),
        reason,
        None,
        Vec::new(),
        Some(BalanceRecovery::default()),
    ))
    .await
}

async fn raise(
    core: &Core,
    mut deal: Deal,
    (loss_pct, loss_usdt): (Option<Decimal>, Option<Decimal>),
    reason: String,
    error: Option<String>,
    holders: Vec<String>,
    balance_recovery: Option<BalanceRecovery>,
) {
    let prev = super::manual_repeat::prior(&mut deal, error.as_deref());
    let id = match (&prev, super::ids::uuid_v4()) {
        (Some(p), _) => p.id.clone(),
        (None, Ok(id)) => id,
        (None, Err(e)) => {
            let why = format!("алерт не создан ({e}) — монеты на месте, нужна ручная проверка");
            return super::ledger::finish(core, &mut deal, Step::Halted, &why).await;
        }
    };
    let alert = StuckAlert {
        id,
        deal_id: deal.id.clone(),
        venue: deal.at.clone(),
        asset: deal.held_asset().clone(),
        qty: deal.qty,
        loss_pct,
        loss_usdt,
        reason: Some(reason.clone()),
        at: prev.as_ref().map_or_else(Utc::now, |p| p.at),
        error,
        attempts: prev.as_ref().map_or(1, super::manual_repeat::next_attempt),
        holders,
        balance_recovery,
    };
    // Решение 247, п. Е: подпись по знаку (прибыль / убыток), пометка «по модели», если продажа по ней откатилась.
    let (loss_k, loss) = hu::sale_now_record(loss_pct, loss_usdt, alert.error.as_deref());
    let head = hu::alert_head(loss_pct, alert.error.is_some());
    let hint = hu::min_out_hint(alert.error.as_deref());
    deal.step = Step::WaitingHuman;
    if alert.balance_recovery.is_some() {
        deal.note(reason);
        super::ledger::save(core, &deal).await;
        lk(&core.inner.alerts).insert(alert.id.clone(), (alert, deal));
        return persist(core).await;
    }
    if prev.is_some() {
        deal.note(super::manual_repeat::note(
            &reason,
            alert.attempts,
            &alert.id,
        ));
    } else {
        deal.note(format!(
            "{reason} — ждём решения человека (алерт {})",
            alert.id
        ));
    }
    super::ledger::save(core, &deal).await;
    core.inner.duty.alert(core, &alert, &deal);
    if prev.is_some() {
        // Решение 177: запись та же — экран и сообщение Telegram обновятся по ней (notify/mirror*.rs), без дубля.
        lk(&core.inner.alerts).insert(alert.id.clone(), (alert, deal));
        return persist(core).await;
    }
    // Решение 164: коротко и по-человечески; кнопки — в сообщении manual.record.
    let mut text = Msg::new(hu::STOP, head)
        .card(super::deal_card::card(&deal))
        .kv(loss_k, &loss);
    // Решение 514: «Вложено», «В итоге дня», «Прибыль/убыток сейчас» — как в записи «Ручного управления».
    let pnl = loss_pct
        .filter(|_| !deal.invested.is_zero())
        .map(|l| -l * deal.invested / Decimal::ONE_HUNDRED);
    text = super::manual_rows::problem_figures(text, deal.invested, deal.provisional_usd, pnl)
        .reason(&reason);
    if let Some(h) = hint {
        text = text.kv("Что делает бот", h);
    }
    let text = text
        .todo("«Продать сейчас», «Продать и перегнать» или «Беру на себя» — в сообщении ниже или на экране «Ручное управление»")
        .id(&deal.id)
        .render();
    lk(&core.inner.alerts).insert(alert.id.clone(), (alert.clone(), deal));
    persist(core).await;
    core.inner.live.send(CoreEvent::StuckAlert(alert.clone()));
    // Решение 156: кнопки записи уходят событием manual.record (notify/mirror.rs) — те же, что на экране;
    // здесь — только извещение.
    core.inner
        .deps
        .notify("stuck.loss_alert", Some(&alert.venue.0), &text)
        .await;
}

/// «Продать сейчас» по алерту: количество — по реальному балансу площадки (решение 100: после неудачной продажи
/// монет может быть меньше или уже нет), продажа по рынку без порогов убытка (решение 235). ret — «Продать и
/// перегнать» (решения 101, 235: лучшая площадка после затрат перевода — manual_relay.rs); net — предел, который назвал вопрос (решение 770). Возвращает: текст для ответа. Ошибки: алерта нет, монет нет (алерт остаётся).
pub async fn sell_now(core: &Core, alert_id: &str, ret: bool, net: Option<&SaleLeast>) -> Result<String, String> {
    // Решение 521: «Продать сейчас» (продажа здесь) — сначала коридор цены биржи по нажатию (sell_band.rs): ордер не
    // пройдёт — не отправляется, алерт остаётся, ответ с кнопками «Продать по рынку» / «Лучшая цена».
    let snap = lk(&core.inner.alerts)
        .get(alert_id)
        .filter(|(a, _)| a.balance_recovery.is_none())
        .map(|(_, d)| d.clone());
    if !ret && let Some(d) = snap {
        super::sell_for::fits(&d, net)?;
        let origin = crate::core::types::ManualAction::SellNow {
            alert_id: alert_id.to_string(),
            net: net.cloned().map(Box::new),
        };
        super::sell_band::check(core, &d.id, (&d.at, d.held_asset(), d.qty), &origin, Some(&d))
            .await?;
    }
    let (mut alert, mut deal) = {
        let mut alerts = lk(&core.inner.alerts);
        if alerts
            .get(alert_id)
            .is_some_and(|(a, _)| a.balance_recovery.is_some())
        {
            return Err("Сначала подтвердите баланс кнопкой проверки".into());
        }
        // Решение 770: сделка уже другая, чем в вопросе, — продажи нет, алерт остаётся.
        alerts.get(alert_id).map_or(Ok(()), |(_, d)| super::sell_for::fits(d, net))?;
        alerts
            .remove(alert_id)
            .ok_or(format!("алерта {alert_id} нет"))?
    };
    // Решение 413 (t198, после шестого ревью): у сделки остаток «не присвоено» — любая кнопка продажи сначала решает его
    // по факту счёта в тихий момент (credit_rest::locked): не тихо — «счёт занят», не прочитан — причина (алерт
    // остаётся); остатка на счёте нет — фантом закрывается.
    match Box::pin(super::credit_rest::for_button(core, &mut deal)).await {
        Ok(None) => {}
        Ok(Some(t)) => {
            persist(core).await;
            return Ok(t);
        }
        Err(e) => {
            // Седьмое ревью (мелкое 5): причина алерта не затирается — дополняется.
            alert.reason = Some(match alert.reason.take() {
                Some(r) => format!("{r}; «Продать сейчас»: {e}"),
                None => e.clone(),
            });
            lk(&core.inner.alerts).insert(alert_id.to_string(), (alert, deal));
            persist(core).await;
            return Err(e);
        }
    }
    match super::manual_halted::on_hand_sell(core, &deal, &deal.at, deal.held_asset(), deal.qty)
        .await
    {
        Ok((qty, note)) => super::manual_halted::set_qty(&mut deal, qty, note),
        Err(e) => {
            // Алерт остаётся — человек решит иначе («Продано вручную», «Беру на себя»).
            alert.reason = Some(e.clone());
            lk(&core.inner.alerts).insert(alert_id.to_string(), (alert, deal));
            persist(core).await;
            return Err(e);
        }
    }
    // Решение 247, п. А (Тигран 10.11: согласовано): нажатие — новая цепочка повторов кнопки: счётчик автоматики
    // (Deal.unsent_retries) не наследуется, иначе после исчерпания автоматики кнопка давала одну попытку и Exhausted.
    deal.unsent_retries = 0;
    // Решение 770: и отказы с порогом прежней продажи — нажатие начинает с цены за валюту плана или с той, что показали (sell_for.rs agree).
    super::sell_for::agree(core, &mut deal, net);
    // Решение 496: и промахи продажи выхода — первое нажатие идёт по обычной цене газа.
    deal.exit_misses = 0;
    // Решение 268: и отметки «рыночный ордер отправлен» / «по коридору уходили в режим» — нажатие даёт кнопке свой
    // один рыночный повтор.
    deal.clear_range();
    deal.step = Step::Selling;
    // Решение 177: тот же отказ — эта запись обновится, а не появится новая (raise_alert, manual_repeat.rs).
    deal.alert_was = Some(alert);
    // Решения 101 и 235: «Продать и перегнать» — лучшая площадка после всех затрат (или здесь), продажа там, затем
    // выручка на площадку покупки.
    if ret {
        deal.return_usdt = true;
        deal.note("«Продать и перегнать»: оценка всех площадок, продажа там, где больше после затрат, затем выручка USDT — на площадку покупки");
    }
    super::ledger::save(core, &deal).await;
    persist(core).await;
    let id = deal.id.clone();
    // Решение 177: ручная команда — её сбой не «ошибка площадки подряд» (risk_count.rs); итог продажи — отдельным
    // событием (manual_outcome.rs: правка сообщения записи в Telegram).
    // Решение 235: кнопка — без порогов убытка на всём пути (manual_sell.rs); «Продать и перегнать» — manual_relay.rs.
    // Решение 497 (M1): подтверждение газа выше потолка (если дано) — в задачу продажи (exit_scope::carry).
    // Решение 671: продажа — работой цикла в куче (sell_entry.rs).
    let job = super::sell_loop::hop(super::sell_entry::press(core, deal, ret));
    tokio::spawn(crate::gateway::exit_scope::carry(super::risk_count::manual(job)));
    Ok(if ret {
        format!("Сделка {id}: оценка площадок и продажа по рынку запущены — итог придёт отдельно")
    } else {
        format!("Сделка {id}: продажа по рынку запущена — итог придёт отдельно")
    })
}

/// «Беру на себя»: монеты списываются из учёта бота. Возвращает: текст. Ошибка: алерта нет.
pub async fn take_over(core: &Core, alert_id: &str, who: &str) -> Result<String, String> {
    let (alert, mut deal) = {
        let mut alerts = lk(&core.inner.alerts);
        if alerts
            .get(alert_id)
            .is_some_and(|(a, _)| a.balance_recovery.is_some())
        {
            return Err("Сначала подтвердите баланс кнопкой проверки".into());
        }
        alerts
            .remove(alert_id)
            .ok_or(format!("алерта {alert_id} нет"))?
    };
    // Решение 413 (седьмое ревью мелкое 6, восьмое С-3): остаток «не присвоено» — человеку только решённое по факту
    // (тихий момент, credit_rest::for_button); не решить сейчас — отказ с причиной, алерт остаётся (как «Продать сейчас»):
    // свои монеты не теряются.
    if let Some(rest) = super::credit_fact::rest(&deal) {
        let t = deal.direction.asset.ticker.clone();
        match Box::pin(super::credit_rest::for_button(core, &mut deal)).await {
            Ok(None) => {}
            Ok(Some(text)) => {
                persist(core).await;
                return Ok(text);
            }
            Err(e) => {
                let e = format!(
                    "«Беру на себя»: остаток {} не решён — {e}; попробуйте позже",
                    super::deal_words::coins(rest, &t)
                );
                let mut alert = alert;
                alert.reason = Some(match alert.reason.take() {
                    Some(r) => format!("{r}; {e}"),
                    None => e.clone(),
                });
                lk(&core.inner.alerts).insert(alert_id.to_string(), (alert, deal));
                persist(core).await;
                return Err(e);
            }
        }
    }
    let reason = alert.reason.clone().unwrap_or_else(|| {
        let loss = alert.loss_pct.map(|l| format!("убыток {}", hu::pct(l)));
        loss.unwrap_or_default()
    });
    Ok(Box::pin(super::manual_own::hold::take(core, deal, reason, who)).await)
}
