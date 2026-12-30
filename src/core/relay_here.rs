//! Файл: core/relay_here.rs
//! Что делает: продажа «здесь» в режиме «Перегон» (решение 220, Тигран 08.11.2026; живой случай BRIC: перегон не
//! выгоднее → продано по рынку с убытком −30 %, −11 USDT, без всякого порога). Перед продажей здесь (перегон не
//! выгоднее, перегоны исчерпаны, площадка, где лежит монета, на паузе) убыток deal.loss_pct_if(выручка) сравнивается с
//! stuck.relay_max_loss_pct: не больше — продажа по рынку; больше — алерт человеку с кнопками (как «Порог убытка»),
//! сделка ждёт решения. Настройка не задана — функция не работает: алерт с причиной «не задана настройка» (правило
//! проекта: стартовых значений нет). Нет котировки — алерт с причиной (убыток неизвестен, вслепую не продаём).
//! Котировка — кошельком сделки (trade_ops::deal_value, решение 220 часть А).
//! Ответы Тиграна 08.11.2026 к решению 220: (1) нет котировки — сначала ждём следующей цены монеты (stuck_lag::Ticks:
//! первый же тик — новая котировка, без лишнего ожидания), не дольше stuck.no_quote_wait_ms; не задана или время
//! вышло — алерт, как раньше. (2) Перевод не состоялся (отказ вывода в «Перегоне», «перевод не состоялся» после
//! покупки в executor.rs) — вывод не повторяем: монеты на месте (баланс площадки) — продажа здесь по тем же правилам;
//! монет нет — сделка остановлена, решает человек (transfer_failed).
//! Решение 415 (t200): котировка «продать здесь» — под ходом очереди продажи счёта на время котировки
//! (sell_turn_fresh::value).
//! Решение 417 (ревью t201, М-2; правило Тиграна 19.11): на ВСЕХ путях продажи здесь итог сделки ≥ 0 — продажа здесь
//! с проверкой под ходом очереди (sell_here_ok.rs), без порога stuck.relay_max_loss_pct и без алерта при незаданной
//! настройке; под ходом итог < 0 — порог, как раньше. Исключение (М-3): застрявшая BNB на DEX по причине GasReserve
//! (relay.rs run_as → sell_here_as(…, false)) — прежнее поведение, без этой продажи: иначе быстрый круг «режим →
//! продажа при итоге ≥ 0 → газ не помещается сверх резерва → режим».
//! «417 (ожидание)»: продажа по порогу (Here::Market) — с перепроверкой порога на котировке под ходом очереди
//! (sell_here_ok.rs try_sell_if); не выполнен — алерт с убытком под ходом.
//! Ревью 2 t201 (М-1): под ходом котировки нет — одна повторная котировка с ожиданием цены (quote_or_wait), второй
//! раз нет — алерт.
//! Решение 661: ОСТАТОК после частичной продажи продаётся здесь без порога, только если его выручка не ниже его
//! себестоимости (sell_rest::ok), а порог считается от его себестоимости, не от итога сделки; sell_compared — здесь
//! лучше всех оценённых площадок: под ходом выручка не ниже лучшей из них; keep_back — запас для отреза хвоста.
//! Решение 751: продаётся доступная часть, а стакан биржи пришёл не весь — человеку пишется, сколько строк и монет видно, а не
//! убыток, где остальное стоит 0 (to_human). Решение то же: ждём человека.
//! Кто вызывает: core/relay.rs, core/executor.rs (transfer_failed, sell_here), core/sell_unsent.rs (here),
//! core/sell_split.rs (keep_back).
//! От чего зависит: sell_here_ok.rs, relay_reserve.rs (here_first), trade_ops.rs, sell_turn_fresh.rs, stuck.rs (sold_by_market), stuck_lag.rs (Ticks), manual.rs (raise_alert), manual_halted.rs
//! (on_hand, set_qty), ledger.rs, deal.rs.
//! Настройки: stuck.relay_max_loss_pct, stuck.no_quote_wait_ms.

use std::future::Future;
use std::time::Duration;

use rust_decimal::Decimal;
use tokio::time::Instant;

use crate::notify::human as h;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::deal::{Deal, Step};
use super::engine::Core;
use super::remeasure::Guard;
use super::sell_here_ok::{Cond, HereOk, How, Note, try_sell_if};
use super::sell_rest::Own;

/// Имя настройки порога убытка продажи здесь в режиме «Перегон».
pub const SETTING: &str = "stuck.relay_max_loss_pct";

/// Имя настройки: сколько ждать цену монеты, когда котировки продажи здесь нет (мс).
pub const WAIT: &str = "stuck.no_quote_wait_ms";

/// Что делать с продажей здесь.
#[derive(Debug, Clone, PartialEq)]
pub enum Here {
    /// Продать по рынку — текст причины (для хронологии и уведомления stuck.market_sold).
    Market(String),
    /// Алерт человеку с кнопками: убыток (None — неизвестен) и причина.
    Alert { loss: Option<Decimal>, why: String },
}

/// Решение по продаже здесь (без сети — чистая функция). Принимает: сделку (для убытка), почему продаём здесь, порог
/// stuck.relay_max_loss_pct (Err — не задан, текст ошибки чтения), выручку при продаже сейчас (Err — нет котировки).
/// Возвращает: Here. Ошибок нет.
pub fn decide(
    deal: &Deal,
    why: &str,
    max: Result<Decimal, String>,
    value: Result<Decimal, String>,
) -> Here {
    let loss = value.as_ref().ok().map(|v| deal.loss_pct_if(*v));
    decide_by(why, max, loss, value.err())
}

/// Решение 661: decide по уже посчитанному убытку (остаток — от его себестоимости). Принимает: почему продаём здесь,
/// порог, убыток % (None — не известен) и причину, почему не известен. Возвращает: Here. Ошибок нет.
fn decide_by(
    why: &str,
    max: Result<Decimal, String>,
    loss: Option<Decimal>,
    no_loss: Option<String>,
) -> Here {
    match (max, loss) {
        // Решение 247, п. Е: подпись по знаку (минус убытка — прибыль), логика порога та же.
        (Ok(max), Some(loss)) if loss <= max => Here::Market(format!(
            "{why}; {} ({SETTING})",
            h::loss_vs_max(loss, max, true)
        )),
        (Ok(max), Some(loss)) => Here::Alert {
            loss: Some(loss),
            why: format!("{why}; {} ({SETTING})", h::loss_vs_max(loss, max, false)),
        },
        (Err(e), loss) => Here::Alert {
            loss,
            why: format!("{why}; продажа здесь не решена: не задана настройка {SETTING} ({e})"),
        },
        (Ok(_), None) => Here::Alert {
            loss: None,
            why: format!(
                "{why}; убыток продажи здесь неизвестен — нет котировки: {}",
                no_loss.unwrap_or_default()
            ),
        },
    }
}

/// Продать здесь по рынку, если убыток не выше stuck.relay_max_loss_pct, иначе — алерт человеку; решение 417 — при
/// итоге сделки ≥ 0 продажа здесь без порога (sell_here_as). Принимает: ядро, сделку, почему продаём здесь (для
/// хронологии, журнала и Telegram). Ошибок нет: всё — в алерте или продаже.
pub async fn sell_here(core: &Core, deal: Deal, why: &str) {
    Box::pin(sell_here_as(core, deal, why, true)).await
}

/// Как sell_here; `profit_first` = false — без продажи при итоге ≥ 0 (М-3 решения 417: причина GasReserve, прежнее
/// поведение). Принимает: ядро, сделку, причину, признак. Ошибок нет.
pub async fn sell_here_as(core: &Core, deal: Deal, why: &str, profit_first: bool) {
    let s = &core.inner.deps.settings;
    let max = s.decimal(SETTING, At::default()).map_err(|e| e.message);
    // Порог не задан — алерт и так: цену не ждём (ожидание ничего не решит).
    let wait = max
        .as_ref()
        .ok()
        .and_then(|_| s.integer(WAIT, At::default()).ok());
    // Решение 247: порог продажи здесь — и граница пере-замера продажи DEX (core/remeasure.rs).
    let cap = max.as_ref().ok().copied();
    let mut deal = deal;
    // Ревью 2 t201 (М-1): под ходом котировки нет — одна повторная котировка с ожиданием цены (quote_or_wait,
    // stuck.no_quote_wait_ms), а не сразу алерт; второй раз нет — алерт, как раньше.
    let mut again = true;
    loop {
        let d = &deal;
        // Решение 415: котировка-решение — под ходом очереди продажи счёта только на время котировки.
        let mut value = Box::pin(quote_or_wait(core, d, wait, move || async move {
            Box::pin(super::sell_turn_fresh::value(core, d))
                .await
                .map(|(v, _)| v)
        }))
        .await;
        // Решение 417 (М-2): итог сделки ≥ 0 — продажа здесь, проверка под ходом (С-1); под ходом итог < 0 — порог.
        // Решение 661: остаток — только если и сам он не ниже своей себестоимости.
        let n = super::relay_part::qty(&deal);
        let rest_ok = |v: &Decimal| super::sell_rest::ok(core, &deal, n, *v);
        if profit_first
            && super::relay_reserve::here_first(&deal, value.as_ref().ok().copied())
            && value.as_ref().is_ok_and(rest_ok)
        {
            let ok =
                format!("{why}; итог сделки при продаже здесь ≥ 0 — продаём здесь (решение 417)");
            match Box::pin(super::sell_here_ok::try_sell(core, deal, &ok)).await {
                HereOk::Sold | HereOk::Gone => return,
                HereOk::NotNow(d, Some((v, _))) => {
                    deal = *d;
                    value = Ok(v);
                }
                HereOk::NotNow(d, None) => {
                    deal = *d;
                    if std::mem::take(&mut again) {
                        continue;
                    }
                    value = Err("котировки продажи здесь под ходом очереди нет".to_string());
                }
            }
        }
        let net = value.as_ref().ok().copied();
        // Решение 661: порог остатка — на его себестоимости; себестоимость не известна — человеку.
        let n = super::relay_part::qty(&deal);
        let verdict = match net.and_then(|v| super::sell_rest::loss(core, &deal, n, v)) {
            None => decide(&deal, why, max.clone(), value),
            Some(Own::Pct(l)) => decide_by(&format!("{why}; остаток"), max.clone(), Some(l), None),
            Some(Own::Unknown) => Here::Alert {
                loss: None,
                why: format!(
                    "{why}; убыток остатка не посчитать — цена покупки монеты не известна"
                ),
            },
        };
        match (verdict, cap) {
            // «417 (ожидание)»: порог перепроверяется на котировке под ходом очереди (sell_here_ok.rs); выше порога
            // или котировки нет — алерт с убытком по котировке под ходом (stuck::over_max).
            (Here::Market(text), Some(m)) => {
                let how = How {
                    cond: Cond::MaxLoss(m),
                    guard: Guard::MaxLoss(m),
                    rule: super::sell_range::Rule::MaxLoss(m),
                    note: Note::StuckMarket,
                    kind: "core.relay_here",
                };
                let (d, v) = match Box::pin(try_sell_if(core, deal, &text, how)).await {
                    HereOk::NotNow(d, None) if again => {
                        again = false;
                        deal = *d;
                        continue;
                    }
                    HereOk::NotNow(d, v) => (*d, v.map(|x| x.0)),
                    HereOk::Sold | HereOk::Gone => return,
                };
                let w = super::sell_rest::over(core, &d, v, m)
                    .unwrap_or_else(|| super::stuck::over_max(&d, v, m).1);
                let text = format!("{why}; {w} ({SETTING})");
                let base = v.map_or(text.as_str(), |_| why);
                return Box::pin(to_human(core, d, v, base, &text)).await;
            }
            // Market без порога decide не возвращает (Market — только при заданном пороге); ветка — для полноты.
            (Here::Market(text), None) => {
                return Box::pin(super::stuck::sold_by_market(core, deal, &text, Guard::Off)).await;
            }
            (Here::Alert { loss, why: text }, _) => {
                let base = loss.filter(|_| max.is_ok()).map_or(text.as_str(), |_| why);
                return Box::pin(to_human(core, deal, net, base, &text)).await;
            }
        }
    }
}

/// Решение 751: алерт продажи здесь. Глубины на всё не хватило, а остального стакана биржа не показала — вместо убытка в причине
/// то, что видно (deep_book_text.rs unseen); иначе — прежний текст. Принимает: ядро, сделку, выручку (части), начало причины без
/// убытка (порога или котировки нет — весь прежний текст), прежний текст. Ошибок нет.
async fn to_human(core: &Core, deal: Deal, net: Option<Decimal>, base: &str, text: &str) {
    let seen = super::deep_book_text::unseen(core, &deal, net);
    let unseen = seen.is_some();
    let text = match seen {
        Some(t) if base != text => format!(
            "{base}; {t}; выручки одной видимой части до порога {SETTING} не хватает; убыток целей перегона, если назван, — на той \
             же видимой части, остальное посчитано нулём"
        ),
        Some(t) => format!("{base}; {t}"),
        None => text.to_string(),
    };
    Box::pin(super::manual::raise_part(core, deal, net, text, None, unseen)).await
}

/// Решение 661: остаток сравнили со ВСЕМИ площадками, и здесь не хуже — продажа здесь, если под ходом очереди выручка
/// не ниже оценки лучшей из них (`than`); ниже, котировки нет или это не остаток — sell_here_as (порог, затем человек).
/// Граница пере-замера DEX и правило ветки 268 — тот же предел, выраженный убытком остатка при выручке `than`.
/// Принимает: ядро, сделку, почему продаём здесь, оценку лучшей площадки. Ошибок нет.
pub async fn sell_compared(core: &Core, deal: Deal, why: &str, than: Decimal) {
    let n = super::relay_part::qty(&deal);
    let Some(Own::Pct(m)) = super::sell_rest::loss(core, &deal, n, than) else {
        return Box::pin(sell_here_as(core, deal, why, true)).await;
    };
    let how = How {
        cond: Cond::Compared(than),
        guard: Guard::MaxLoss(m),
        rule: super::sell_range::Rule::MaxLoss(m),
        note: Note::StuckMarket,
        kind: "core.relay_here",
    };
    match Box::pin(try_sell_if(core, deal, why, how)).await {
        HereOk::NotNow(d, _) => Box::pin(sell_here_as(core, *d, why, true)).await,
        HereOk::Sold | HereOk::Gone => {}
    }
}

/// Решение 661: запас h (0…1) на дорогу монеты отсюда на площадку покупки — keep перегона (relay_reserve.rs); σ не
/// измерена — 1 − stuck.relay_max_loss_pct / 100. Принимает: ядро, сделку. Возвращает: None — σ нет, а порог не задан
/// или 0, либо монета уже на площадке покупки: отреза хвоста нет. Ошибок нет.
pub(super) fn keep_back(core: &Core, deal: &Deal) -> Option<Decimal> {
    let (from, to) = (&deal.at, &deal.direction.buy_on);
    if from == to {
        return None;
    }
    let now = chrono::Utc::now();
    let h = match super::relay_reserve::params_at(core, from, to, deal.held_asset(), now) {
        Ok(p) => p.keep,
        Err(_) => {
            let max = core.inner.deps.settings.decimal(SETTING, At::default());
            let max = max.ok().filter(|m| *m > Decimal::ZERO)?;
            Decimal::ONE - max / Decimal::ONE_HUNDRED
        }
    };
    Some(h.clamp(Decimal::ZERO, Decimal::ONE))
}

/// Котировка продажи здесь с ожиданием цены (ответ Тиграна 08.11, п. 3). Есть сразу — сразу; нет — ждём тика монеты
/// (stuck_lag::Ticks) и котируем снова на каждом тике, не дольше `wait_ms`. Принимает: ядро, сделку (монета тика),
/// stuck.no_quote_wait_ms (None — не задана: без ожидания), котировку (выручка USDT или текст причины).
/// Возвращает: выручку; Err — котировки нет (текст с причиной и тем, сколько ждали). Ошибок сверх этого нет.
pub async fn quote_or_wait<F, Fut>(
    core: &Core,
    deal: &Deal,
    wait_ms: Option<u64>,
    mut quote: F,
) -> Result<Decimal, String>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Decimal, String>>,
{
    // Ревью 333, Н4: подписка на тики — до первой котировки и на всё ожидание (тик во время котировки не теряется).
    let mut ticks = super::stuck_lag::Ticks::new(core);
    let mut last = match quote().await {
        Ok(v) => return Ok(v),
        Err(e) => e,
    };
    let Some(ms) = wait_ms else {
        return Err(format!("{last} ({WAIT} не задана — цену не ждали)"));
    };
    let until = Instant::now() + Duration::from_millis(ms);
    while ticks.next(core, deal, Some(until)).await {
        match quote().await {
            Ok(v) => return Ok(v),
            Err(e) => last = e,
        }
    }
    Err(format!("{last} (ждали цену монеты {ms} мс, {WAIT})"))
}

/// Что делать после несостоявшегося перевода.
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    /// Монеты на месте: продать здесь это количество (заметка о балансе — в хронологию).
    SellHere(Decimal, Option<String>),
    /// Монет на месте нет (или баланс не получен) — остановка с текстом причины.
    Halt(String),
}

/// Решение после несостоявшегося перевода (чистая функция). Принимает: почему (текст отказа перевода), баланс
/// площадки, где сделка (manual_halted::on_hand: количество и заметка; Err — монет нет или баланс не получен).
/// Возвращает: Place. Ошибок нет.
pub fn place(why: &str, on_hand: Result<(Decimal, Option<String>), String>) -> Place {
    match on_hand {
        Ok((q, note)) if q > Decimal::ZERO => Place::SellHere(q, note),
        Ok(_) => Place::Halt(format!("{why}; монет на месте нет — нужна ручная проверка")),
        Err(e) => Place::Halt(format!(
            "{why}; монет на месте нет ({e}) — нужна ручная проверка"
        )),
    }
}

/// Перевод не состоялся (решение 220, ответ Тиграна 08.11, п. 1–2): вывод не повторяем. Монеты на площадке, где
/// сделка, — продажа здесь по порогу (sell_here); нет — сделка остановлена (Step::Halted), решает человек.
/// Принимает: ядро, сделку (исход перевода известен — не OutcomeUnknown), текст отказа. Ошибок нет.
pub async fn transfer_failed(core: &Core, mut deal: Deal, why: &str) {
    let (at, a) = (deal.at.clone(), deal.held_asset().clone());
    let hand = super::manual_halted::on_hand(core, &deal, &at, &a, deal.qty).await;
    match place(why, hand) {
        Place::SellHere(q, note) => {
            super::manual_halted::set_qty(&mut deal, q, note);
            let text = format!(
                "{}: {why} — {q} {} на {}: вывод не повторяем, продажа здесь по порогу {SETTING}",
                deal.id, a.ticker, at.0
            );
            core.inner
                .deps
                .log(Level::Warn, "core.relay_here", Some(&at.0), &text, None)
                .await;
            sell_here(core, deal, why).await
        }
        Place::Halt(text) => super::ledger::finish(core, &mut deal, Step::Halted, &text).await,
    }
}
