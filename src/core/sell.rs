//! Файл: core/sell.rs
//! Что делает: продажа монет сделки там, где они сейчас (шаг 5 ТЗ). Выгодно — итог сделки при продаже
//! сейчас не ниже нуля (решение 47: любая прибыль забирается сразу; порог прибыли решает только вход) —
//! продаём; иначе — режим застрявшей монеты (stuck.rs, решение 37).
//! Продажа по рынку — для режимов «Ожидание», «Порог убытка», «Перегон» и кнопки «Продать сейчас».
//! Продано всё — сделка закрыта (возврат USDT — общий шаг закрытия ledger::finish, решение 138); продано не всё —
//! остаток снова через режим застрявшей монеты (меньше шага или минимума ордера биржи — пыль, dust.rs, решение 66); продажа не прошла — алерт человеку
//! (manual.rs, решение 100), монеты на месте; продажа не ушла в сеть (решение 110; ни один канал не принял, и узел
//! подтвердил, что транзакции нет, — решение 154) — повтор через режим застрявшей монеты, не больше
//! stuck.unsent_retries_max раз (sell_unsent.rs); решение 229 — так же продажа DEX, не попавшая в блок, когда nonce занят
//! нашей отменой в блоке, и отказ до отправки после кнопки человека; исход продажи неизвестен — сделка остановлена до ручной проверки.
//! Решение 148: сделка закрыта продажей — сверка средней цены продажи с планом (sell_slip.rs).
//! Решение 177: продажа кнопкой человека — итог отдельным событием (manual_outcome.rs); остаток после частичной продажи
//! и застрявшая BNB уходят в режим застрявшей монеты уже как автоматика (risk_count::auto).
//! Решение 227: котировка продажи (средняя, исполнимо, возраст) и худшая цена ордера со стаканом (возраст) — строкой в
//! хронологию сделки; худшая цена — только по свежему стакану (worst.rs worst_order). Решение 238: котировка и худшая
//! цена биржи — один стакан (core/exec_book.rs); стакан потока устарел — снимок REST (в строке хронологии).
//! Решение 238 (ревью, п. 3): стакан котировки (trade_ops::deal_quote) передаётся ордеру (trade_seen) — порог убытка
//! и лимит IOC первой попытки считаются по одному снимку.
//! Решение 751: стакан котировки — самый полный (обычного не хватило, deep_book.rs) — так и пишется в хронологию.
//! Решение 235: продажа кнопкой (BUTTON) — до конца в режиме кнопки: повтор после отказа до отправки, остаток после
//! частичной продажи и газ BNB — manual_sell.rs (без порогов убытка и «выгодно»); исчерпание повторов — алерт; итог
//! кнопки — после закрытия, с возвратом USDT (manual_outcome.rs).
//! Решение 247: продажа DEX откатилась на пробе по minOut — адаптер пере-меряет реальный выход и повторяет с minOut от
//! него, если выход не ниже границы (TradeRequest.remeasure): кнопка — всегда (без порога), режим застрявшей
//! монеты — по своему порогу убытка (market_guarded ← stuck.rs, relay_here.rs; граница — core/remeasure.rs). Дополнение
//! 10.11 (Тигран: согласовано): «Продать и перегнать» (manual_relay.rs) — все её продажи кнопкой (guard_of: Guard::Any);
//! продажа на цели сразу после автоматического «Перегона» (relay.rs → sell_after_relay) — с пере-замером по условию
//! «выгодно» (порог убытка 0). Дополнение 10.11 (t78, Тигран: согласовано): по тому же порогу «итог сделки ≥ 0»
//! (remeasure::PROFITABLE) — и первая продажа сделки и «Вернуть боту» (sell_or_stuck), продажа после частичной покупки
//! (executor.rs → market_guarded), «Ожидание» по истечении stuck.wait_ms (stuck.rs). t81 (дополнение к 247 п. Г, Тигран
//! 10.11: согласовано): у этих путей t78 — порог remeasure::PROFITABLE_OPEN (та же граница; продажа может идти и
//! агрегатором DEX, если он включён и его маршрут лучше); sell_after_relay — PROFITABLE (только свой сборщик, как было).
//! Решение 268 (Тигран 14.11, живой случай FAR 13.11 — MEXC 30087): лимитный ордер продажи отклонён биржей «цена вне
//! разрешённого диапазона» (код шлюза PriceOutOfRange) — свежий стакан и то же условие, по которому продажа решена
//! (выгодно / порог убытка режима застрявшей монеты; у кнопки — без проверки): выполнено — рыночный ордер, не больше
//! одного на площадку в сделке; обычная продажа невыгодна — режим застрявшей монеты; иначе алерт, как раньше
//! (sell_range.rs, sell_range_run.rs; sell.market_on_price_range). Настройка не задана — как раньше.
//! Решение 389 (t175, авария f9634504 17.11): все продолжения после итога продажи (режим застрявшей монеты, повтор
//! неушедшей продажи, продажа здесь по порогу, повтор / остаток / газ кнопки) и вход в режим из sell_or_stuck — через
//! цикл sell_loop.rs (sell_next.rs собирает их): тот же порядок шагов, но стек не растёт с числом повторов.
//! Решение 413 (t198, живой WKC 18.11): вход в продажу на бирже — свежий факт баланса и доля сделки (sell_fact.rs
//! before); продажа — под замком счёта (credit_lock.rs); «мало средств» — перечитать факт и продать долю тем же правилом
//! (sell_fact.rs retry через sell_next.rs), повторный отказ — прежний путь.
//! Решение 415 (t200, живой LQR 19.11): после факта — ход очереди продажи счёта (sell_turn.rs): котировка продажи
//! (sell_turn_fresh.rs — не раньше прошлой продажи той же монеты на той же площадке) и ордер — под одним ходом; ход
//! снимается сразу после итога ордера, до продолжений.
//! Решение 464 (t238): возраст котировки в строке хронологии — к отправке ордера; ордер продажи — «Время по шагам
//! (ордер продажи …)» при log.step_timing = да, прочитанном один раз на сделку (Deal.step_timing, executor.rs; запросы к
//! бирже / узлу BSC: approve, отправка, квитанция).
//! Решение 661 (живая DEOD-528, 23.12): под нормальными заявками стакана мусорная — перед ордером по стакану этой же
//! котировки считается часть (sell_split.rs): хорошие уровни продаются лимитным IOC не ниже последнего из них, хвост —
//! в «Перегон». Без дешёвых уровней — всё как раньше. Остаток после частичной продажи «выгодно» — только если он сам не
//! ниже себестоимости (sell_rest.rs). «Продать сейчас» продаёт всё по решению человека, но называет хвост в хронологии;
//! «Продать и перегнать» — часть, остаток и повтор — снова оценка площадок (sell_next::button_relay).
//! Кто вызывает: executor.rs, stuck.rs, manual.rs, manual_halted.rs, manual_sell.rs, manual_relay.rs, relay_here.rs,
//! sell_here_ok.rs (решение 417: sell — продажа здесь при итоге ≥ 0 под ходом).
//! От чего зависит: trade_ops.rs, fills.rs, ledger.rs, stuck.rs, manual.rs, deal.rs, sell_slip.rs, sell_unsent.rs,
//! manual_outcome.rs, risk_count.rs, remeasure.rs, sell_range.rs, sell_range_run.rs, sell_loop.rs, sell_next.rs,
//! sell_turn.rs, sell_turn_fresh.rs, sell_split.rs, sell_rest.rs, relay_part.rs, sale_preview.rs (below_cost).
//! Настройки: через sell_unsent.rs — stuck.unsent_retries_max (решение 110), stuck.reject_retry_pause_ms (решение 154);
//! через sell_range.rs — sell.market_on_price_range (решение 268).

use rust_decimal::Decimal;

use crate::gateway::errors::ErrorCode;

use crate::core::types::{Quote, Side};

use super::deal::{Deal, Step};
use super::engine::Core;
use super::remeasure::Guard;
use super::sell_range::Rule;
use super::sell_split::{Cut, Lot, Way};
use super::stuck_reason::StuckReason;

/// Причина продажи кнопкой «Продать сейчас» / «Продать и перегнать» (manual.rs, manual_halted.rs, manual_relay.rs).
/// Решение 110: продажу, которую нажал человек, бот не уводит в режим застрявшей монеты — сбой сразу алертом; решение
/// 229 — кроме отказа ДО отправки (проба откатилась, нет маршрута …): его бот повторяет сам; решение 235 — повтор,
/// остаток после частичной продажи и газ BNB у кнопки — в режиме кнопки, без порогов убытка (manual_sell.rs).
pub const BUTTON: &str = "кнопка «Продать сейчас»";

/// Выгодно ли продать за value (USDT чистыми): итог сделки не ниже нуля (решение 47).
pub fn profitable(deal: &Deal, value: Decimal) -> bool {
    deal.result_if(value) >= Decimal::ZERO
}

/// Продать сейчас, если выгодно, иначе — режим застрявшей монеты (первая продажа сделки — executor.rs, «Вернуть боту» —
/// manual_return.rs). Пере-замер продажи DEX при откате «мало на выходе» — в пределах того же условия «выгодно»: итог
/// сделки ≥ 0, порог убытка 0 (remeasure::PROFITABLE; решение 247, дополнение 10.11, t78 — Тигран: согласовано); итог
/// ниже — отказ продажи, дальше как раньше. t81 (дополнение к 247 п. Г, Тигран 10.11: согласовано): порог
/// PROFITABLE_OPEN — исполнить может и агрегатор DEX, если включён и его маршрут лучше (без пере-замера). Ошибок нет.
pub async fn sell_or_stuck(core: &Core, deal: Deal) {
    sell_or_stuck_guarded(core, deal, super::remeasure::PROFITABLE_OPEN).await
}

/// Продажа на площадке-цели сразу после автоматического «Перегона» (relay.rs): как sell_or_stuck — с пере-замером по
/// условию «выгодно» (remeasure::PROFITABLE; решение 247, дополнение 10.11 — Тигран: согласовано). t81: порог
/// PROFITABLE, не PROFITABLE_OPEN — путь из решения 247 (t77), только свой сборщик (п. Г). Ошибок нет.
pub async fn sell_after_relay(core: &Core, deal: Deal) {
    sell_or_stuck_guarded(core, deal, super::remeasure::PROFITABLE).await
}

/// Выгодно — продажа с пере-замером по порогу `g`, иначе — режим застрявшей монеты.
/// Принимает: ядро, сделку, порог пере-замера. Ошибок нет.
async fn sell_or_stuck_guarded(core: &Core, mut deal: Deal, g: Guard) {
    super::sell_for::who(&mut deal, false);
    // Решение 413: на бирже — свежий факт и доля сделки перед продажей (sell_fact.rs); None — закрыта или человеку.
    // В куче: путь продажи чувствителен к стеку (решение 389), цикл вызовов через алерт — без рекурсии типов.
    let Some(deal) = Box::pin(super::sell_fact::before(core, deal, "выгодно")).await else {
        return;
    };
    // Решение 415: ход очереди продажи счёта — после факта (sell_fact::before), котировка не раньше прошлой продажи
    // ключа; ход держится до итога ордера (sell), без ордера — снимается сразу (sell_turn.rs).
    let mut turn = Box::pin(super::sell_turn::take(&deal.at, deal.held_asset())).await;
    let value = Box::pin(super::sell_turn_fresh::guarded(core, &deal, &mut turn)).await;
    match value {
        Ok(quote) => {
            // Решение 661: часть — по стакану этой же котировки; условие — на части с оценкой хвоста (И7: дальше условия
            // оценка не идёт). Без дешёвых уровней — та же выручка и то же условие, что раньше.
            let cut = super::sell_split::cut(core, &deal, &quote, Way::Auto).await;
            let (v, q, b) = quote;
            let (v, n, q, cash, lot) = cut.plan(&deal, v, q);
            // Решение 220: в режим застрявшей монеты — с настоящей причиной.
            // Решение 389: вход в режим застрявшей монеты — продолжением цикла sell_loop.rs (стек не растёт).
            if !profitable(&deal, v) || !super::sell_rest::ok(core, &deal, n, v) {
                drop(turn);
                let job = super::sell_next::stuck(core, deal, StuckReason::Unprofitable, false);
                return super::sell_loop::hop(job).await;
            }
            let f = Box::pin(super::remeasure::of_at(
                core,
                &deal,
                v,
                deal.qty * q.avg_price,
                g,
            ))
            .await
            .filter(|_| lot.is_none());
            let quote = (q, b, turn, Some(cash));
            sell_boxed(core, deal, quote, "выгодно", f, Rule::Entry, lot).await
        }
        Err(e) => {
            drop(turn);
            let why = StuckReason::NoQuote(e.message);
            super::sell_loop::hop(super::sell_next::stuck(core, deal, why, false)).await
        }
    }
}

/// Продажа по рынку (по текущей котировке; худшая цена — trade_ops). Решение 247: кнопка человека (BUTTON) — с
/// пере-замером без порога (remeasure::Guard::Any), прочие причины — без пере-замера (автоматика продаёт через
/// market_guarded со своим порогом; t78 — по коду других вызовов market, кроме кнопки, нет).
/// Ошибок нет: не вышло — сделка остановлена, монеты остаются на площадке (видно на экране «Сделки»).
pub async fn market(core: &Core, deal: Deal, why: &str) {
    market_guarded(core, deal, why, guard_of(why)).await
}

/// Порог пере-замера продажи по рынку по её причине (решение 247): кнопка человека (BUTTON — «Продать сейчас», и
/// продажи «Продать и перегнать»: здесь, на цели после перегона, после несостоявшегося перегона) — Guard::Any (без
/// порога, решение 235); прочие — Guard::Off. Открыта для тестов. Ошибок нет.
pub fn guard_of(why: &str) -> Guard {
    if why == BUTTON {
        Guard::Any
    } else {
        Guard::Off
    }
}

/// Как market, с пере-замером продажи DEX при откате по minOut (решение 247): граница реального выхода — по порогу
/// `g` и свежей котировке (remeasure::floor). Принимает: ядро, сделку, причину, порог. Ошибок нет (как market).
pub async fn market_guarded(core: &Core, deal: Deal, why: &str, g: Guard) {
    // Решение 201: продажа ждёт конец паузы площадки после 429 (exec.rate_limit_wait_max_ms), а не отказывает сразу.
    super::patience_scope::with(core, async {
        // Решение 413: на бирже — свежий факт и доля сделки перед продажей (sell_fact.rs).
        let Some(mut deal) = Box::pin(super::sell_fact::before(core, deal, why)).await else {
            return;
        };
        super::sell_for::who(&mut deal, why == BUTTON);
        // Решение 415: ход очереди продажи счёта — после факта; котировка и ордер — под одним ходом (sell_turn.rs).
        let mut turn = Box::pin(super::sell_turn::take(&deal.at, deal.held_asset())).await;
        match Box::pin(super::sell_turn_fresh::quote(core, &deal, &mut turn)).await {
            Ok(quote) => {
                // Решение 661: «Продать и перегнать» под пределом части — часть заново по этому стакану.
                let split = why == BUTTON && super::relay_part::split(&deal);
                let cut = if split {
                    super::sell_split::cut(core, &deal, &quote, Way::Button).await
                } else {
                    Cut::Kept
                };
                if matches!(cut, Cut::Nothing) {
                    drop(turn);
                    let gone = "хорошие уровни стакана ушли — ордера нет".to_string();
                    let job = super::sell_next::button_relay(core, deal, Some(gone));
                    return super::sell_loop::hop(job).await;
                }
                let (v, q, b) = quote;
                let (_, _, q, v, mut lot) = cut.plan(&deal, v, q);
                // Часть уже решена: и без нового отреза лимит — не дешевле уровней этого стакана (повтор шлюза).
                if let (true, None, Some(b)) = (split, &lot, &b) {
                    lot = floor_lot(&deal, &q, v, b);
                }
                // «Продать сейчас»: сколько уходит дешевле цены покупки — в хронологию до ордера.
                if let (true, false, Some(b)) = (why == BUTTON, split, &b)
                    && let Some(t) = super::sale_preview::tail_text(core, &deal, super::relay_part::qty(&deal), b).await
                {
                    deal.note(format!("Продажа по решению человека: {t} (решение 661)"));
                }
                let f = Box::pin(super::remeasure::of_at(
                    core,
                    &deal,
                    v,
                    deal.qty * q.avg_price,
                    g,
                ))
                .await
                .filter(|_| lot.is_none());
                // Решение 268: условие, по которому продажа решена (кнопка / порог режима / без порога).
                let rule = super::sell_range::rule_of(why, g);
                // Unconditional sale uses the executable quote even when returning its
                // proceeds is unpriced. Only a fully costed sale can fund a tip.
                let tip_proceeds =
                    (!super::manual_price::needs_individual_return(core, &deal)).then_some(v);
                super::sell_for::valued(&mut deal, v);
                sell_boxed(core, deal, (q, b, turn, tip_proceeds), why, f, rule, lot).await
            }
            Err(e) => {
                drop(turn);
                let text = format!("продажа по рынку ({why}) невозможна: {e}");
                super::ledger::finish(core, &mut deal, Step::Halted, &text).await;
                super::manual_outcome::failed(core, &deal, why, &text).await;
            }
        }
    })
    .await
}

/// Решение 661: продажа под пределом части без нового отреза — то же количество, но лимит не дешевле последнего нужного
/// уровня этого стакана. Принимает: сделку, котировку, выручку, стакан. Возвращает: None — глубины нет. Ошибок нет.
fn floor_lot(deal: &Deal, q: &Quote, net: Decimal, b: &super::exec_book::Book) -> Option<Box<Lot>> {
    let qty = super::relay_part::qty(deal);
    let price = b.snap.own()?.deepest(Side::Sell, qty)?;
    Some(Box::new(Lot {
        qty,
        price,
        q: q.clone(),
        net,
        rest: Decimal::ZERO,
        dust: None,
    }))
}

/// Строка хронологии (решение 227): котировка продажи (средняя, исполнимо из запрошенного, возраст котировки) и худшая
/// цена ордера со стаканом, по которому посчитана (возраст стакана ядра; у DEX — от средней с допуском).
/// Принимает: котировку, количество ордера, худшую цену (None — до расчёта не дошло). Ошибок нет.
/// Решение 464 (t238, живой NUM 20.11: «котировке 2525 мс» у первой продажи Gate): возраст котировки — на момент
/// отправки ордера (`age`, мс), а не на момент записи строки после итога ордера (раньше в него входили approve, ожидание
/// блока и откат — время ордера, не котировки; само время ордера — строкой «Время по шагам (ордер продажи …)»).
/// Решение 751: `deep` — котировка по самому полному стакану (сколько строк): стакан потока не устарел, его не хватило.
fn quote_note(q: &Quote, qty: Decimal, w: Option<&super::trade_ops::Worst>, age: i64, deep: Option<String>) -> String {
    let worst = match w {
        Some(w) => match w.book_age_ms {
            Some(b) if w.rest && deep.is_some() => {
                format!("худшая цена ордера {} по снимку стакана REST возрастом {b} мс", w.price)
            }
            // Решение 238: стакан потока устарел — котировка и худшая цена по одному снимку REST.
            Some(b) if w.rest => format!(
                "худшая цена ордера {} по снимку стакана REST возрастом {b} мс (стакан потока устарел)",
                w.price
            ),
            Some(b) => format!("худшая цена ордера {} по стакану возрастом {b} мс", w.price),
            None => format!(
                "худшая цена ордера {} (средняя котировки с допуском DEX)",
                w.price
            ),
        },
        None => "худшая цена ордера не посчитана".to_string(),
    };
    // Решение 770: обе цены — в валюте пары, с её именем, если она не валюта сети.
    let cur = q.raw.as_ref().map_or(String::new(), |r| format!(" {}", r.cur));
    format!(
        "Котировка продажи на {}{}: средняя {}{cur}, исполнимо {} из {qty} (котировке {age} мс к отправке ордера); {worst}",
        q.venue.0,
        deep.map_or(String::new(), |d| format!(" {d}")),
        q.own_price(),
        q.fillable_qty
    )
}

/// sell — в куче; собирается здесь, а не в кадре того, кто ждёт (trade_ops.rs sell_quote_boxed).
fn sell_boxed<'a>(
    core: &'a Core,
    deal: Deal,
    quote: (Quote, Option<super::exec_book::Book>, super::sell_turn::Turn, Option<Decimal>),
    why: &'a str,
    floor: Option<crate::core::types::Remeasure>,
    rule: Rule,
    lot: Option<Box<Lot>>,
) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
    Box::pin(sell(core, deal, quote, why, floor, rule, lot))
}

/// Продажа всего количества по котировке q. Принимает: сделку, (котировку, стакан котировки — решение 238, ревью п. 3:
/// худшая цена первой попытки — по нему; None — DEX; ход очереди продажи счёта, под которым взята котировка — решение
/// 415: снимается сразу после итога ордера), причину (для хронологии), границу пере-замера продажи DEX (решение 247,
/// remeasure::of; None — без пере-замера). Решение 417 (ревью t201, С-1): и продажа здесь при итоге ≥ 0 под ходом
/// (sell_here_ok.rs). Решение 661: `lot` — часть (sell_split.rs): её количество и нижняя цена заявки, котировка q — уже
/// её; None — всё количество, как раньше. Часть живёт до учёта этого одного ордера.
#[allow(clippy::too_many_arguments)]
pub async fn sell(
    core: &Core,
    mut deal: Deal,
    (q, book, turn, proceeds): (
        Quote,
        Option<super::exec_book::Book>,
        super::sell_turn::Turn,
        Option<Decimal>,
    ),
    why: &str,
    floor: Option<crate::core::types::Remeasure>,
    rule: Rule,
    lot: Option<Box<Lot>>,
) {
    // Решение 770: курс, по которому решили, — в сделку до ордера; ордер — в паре котировки (trade_ops.rs deal_quote).
    super::sell_for::take(&mut deal, &q, floor.as_ref(), proceeds, rule == Rule::Button);
    super::deal_cash::keep_rate(&mut deal, &q);
    let floor = super::deal_cash::floor_in_pair(core, &deal, &q, floor).map_err(super::op_error::OpError::not_configured);
    let (v, a) = (deal.at.clone(), deal.held_asset().clone());
    let cash = super::deal_cash::sold_at(&deal);
    // Решение 528: количество ордера — под пределом доступной части (relay_part.rs; нет предела — deal.qty).
    let qty = super::relay_part::qty(&deal);
    let qty = lot.as_ref().map_or(qty, |l| l.qty.min(qty));
    // Решение 661: кнопка под пределом части — читается до учёта исполнения (после него предел гаснет).
    let part = why == BUTTON && super::relay_part::capped(&deal);
    let mut seen = None;
    let mut gas = Vec::new();
    // Решение 464: возраст котировки к отправке ордера; замер ордера по шагам (log.step_timing, как у покупки —
    // запросы к бирже и к узлу BSC: approve, отправка, квитанция) — в хронологию сделки.
    let age = (chrono::Utc::now() - q.at).num_milliseconds();
    let on = deal.step_timing;
    let deep = super::deep_book_text::source(book.as_ref());
    // Решение 413: продажа — под общим доступом к счёту (credit_lock.rs): чтение факта для долей другой сделки не идёт,
    // пока ордер в полёте; проданное сразу в учёте памяти.
    let budget = proceeds.and_then(|value| {
        super::tip_budget::admitted(
            core,
            &v,
            &deal.direction,
            deal.invested,
            deal.result_if(value),
            q.at,
            qty.checked_mul(q.avg_price).map(|v| (Side::Sell, v)),
        )
    });
    let trade = async {
        // Решение 770: границу не перевести в валюту пары — ордера нет.
        let floor = floor?;
        super::trade_ops::trade_seen(
            core,
            &deal.id,
            &v,
            &a,
            Side::Sell,
            qty,
            &cash,
            q.route.clone(),
            q.own_price().get(),
            // Решение 262: худший уровень плана — только у покупки; продажа — по текущему стакану, у части (решение 661) —
            // не дешевле её нижней цены.
            lot.as_ref().map(|l| l.price),
            None,
            book,
            &mut seen,
            Some(&mut gas),
            floor,
            false,
        )
        .await
    };
    // Решение 496: ордер продажи — под номером ступени цены газа (число подтверждённых отмен продажи выхода этой
    // сделки; 0 — обычная цена): адаптер DEX берёт по нему цену транзакции и разрешения перед обменом.
    let rung = deal.exit_misses;
    let trade = crate::gateway::exit_scope::rung_scope(rung, crate::gateway::tip_budget::scope(budget, trade));
    // Ревью CI t198 (переполнение стека): продажа под замком — в куче.
    let (mut res, order) = super::step_timing::measure_if(
        on,
        Box::pin(super::credit_lock::selling(core, &deal, trade)),
    )
    .await;
    // Решение 415: итог ордера есть, учёт сделки в памяти уже обновлён (credit_lock::selling) — ход очереди снимается
    // до любых продолжений (ветка 268, режим застрявшей монеты, повтор, алерт — без очереди; ветка 268 берёт свой ход).
    turn.done(core, &deal, q.route.as_ref(), &res);
    // Решение 236, дополнение: approve, чаевые, газ неудачных попыток — в затраты сделки.
    super::deal_gas::charge(core, &mut deal, &v, &mut gas).await;
    // Решение 227: котировка продажи и стакан худшей цены — в хронологию сделки (разбор живых случаев вроде JCT).
    deal.note(quote_note(&q, qty, seen.as_ref(), age, deep));
    super::sell_for::note(&deal, &q).into_iter().for_each(|t| deal.note(t));
    if let Some(l) = lot.as_ref().filter(|_| qty < deal.qty) {
        deal.note(format!(
            "Продажа части: {qty} из {} не дешевле {} — остальное ниже цены покупки с запасом или сверх пределов пары, \
             его оценим отдельно (решение 661)",
            deal.qty, l.price
        ));
    }
    super::step_timing::note(
        &mut deal,
        order.map(|o| o.reqs_text(&format!("ордер продажи {}", v.0))),
    );
    // Решение 268 (Тигран 14.11): биржа отклонила лимитный ордер продажи «цена вне разрешённого диапазона» — свежий
    // стакан и то же условие, по которому продажа решена (rule): выполнено — рыночный ордер (не больше одного на
    // площадку в сделке); его итог (факт или ошибка) разбирается ниже тем же кодом, что у лимитного. Обычная продажа
    // невыгодна — режим застрявшей монеты (раз на площадку); условие режима не выполнено, продажа без порога — как
    // раньше, алерт. Настройка выключена, DEX — ветки нет (sell_range.rs).
    // Решение 770: ордер был в другой паре монеты — ветки нет: рыночный ордер у площадки один, и он — своей пары.
    let other = super::sell_for::ended(&mut deal, &res);
    let branch = other.is_none() && matches!(&res, Err(e) if super::sell_range::wanted(core, &deal, e, rule));
    // Итог ветки кладётся в то же место, что итог лимитного ордера; Gone — сделка ушла в режим застрявшей монеты.
    let mut dust = lot.as_ref().and_then(|l| l.dust);
    if branch {
        use super::sell_range_run::{After, run_lot};
        match run_lot(core, &mut deal, &mut res, why, rule, &q, &seen, Some(qty)).await {
            After::Gone => return,
            After::Relay => {
                let no = "биржа отклонила цену, а продать дороже нечего".to_string();
                let job = super::sell_next::button_relay(core, deal, Some(no));
                return super::sell_loop::hop(job).await;
            }
            After::Here(l) => dust = l.and_then(|l| l.dust),
        }
    }
    match res {
        Ok(r) => filled_as(core, deal, r, why, dust, part).await,
        // BNB на DEX (решение 62): отказ резерва на газ (InsufficientBalance) — монета на месте, просто газ продажи
        // сейчас не помещается сверх резерва: «застрявшая монета» (stuck.rs), а не остановка сделки.
        Err(e)
            if e.code == Some(ErrorCode::InsufficientBalance)
                // Аудит Base/Ethereum: газовая монета — нативная монета сети монеты (тикер И адрес обёртки,
                // native::is_native), а не любой токен с тикером газа.
                && super::native::is_native(core, &a) =>
        {
            // Решение 235: у кнопки — алерт с точной причиной, не режим застрявшей монеты (там пороги убытка).
            if why == BUTTON {
                return super::sell_loop::hop(super::sell_next::button_gas(core, deal, &e)).await;
            }
            deal.note(format!("продажа не прошла: {e} — застрявшая монета"));
            super::ledger::save(core, &deal).await;
            let why_not =
                format!("{e} — газ продажи не помещается сверх резерва, режим застрявшей монеты");
            super::manual_outcome::failed(core, &deal, why, &why_not).await;
            let gas = StuckReason::GasReserve(e.message.clone());
            super::sell_loop::hop(super::sell_next::stuck(core, deal, gas, true)).await
        }
        // Решение 413 (живой WKC 18.11, MEXC 30005 Oversold): биржа ответила «мало средств» — ордер не поставлен; не
        // человеку сразу, а свежий факт, доля сделки и снова продажа тем же правилом (sell_fact.rs); повторный отказ на
        // свежем факте — прежний путь ниже.
        Err(e) if super::sell_fact::wanted(core, &deal, &e) => {
            // Решение 661: «Продать и перегнать» под пределом части — факт перечитает новая оценка площадок.
            if part {
                let tried = deal.qty;
                super::credit_fact::mark_reread(&mut deal, tried);
                let job = super::sell_next::button_relay(core, deal, Some(e.to_string()));
                return super::sell_loop::hop(job).await;
            }
            let job = super::sell_next::short_retry(core, deal, &e, why, rule);
            super::sell_loop::hop(job).await
        }
        // Исход продажи неизвестен (транзакция могла исполниться) — ни продавать, ни перегонять: ручная проверка.
        Err(e) if e.outcome_unknown() => {
            // Решение 413 (С-7): счёт «неясно», пока исход не выяснен (в учёте — переживает перезапуск).
            deal.sale_unsure = true;
            let text = format!("исход продажи неизвестен: {e} — проверьте вручную");
            super::ledger::finish(core, &mut deal, Step::Halted, &text).await;
            super::manual_outcome::failed(core, &deal, why, &text).await;
        }
        // Решение 496: очередь кошелька DEX остановлена (транзакция не подписывалась) — продажа ждёт её освобождения
        // до send.queue_max_wait_s и не тратит повторы stuck.unsent_retries_max (queue_wait.rs).
        Err(e) if e.code == Some(ErrorCode::QueueHalted) && !e.sent => {
            super::sell_loop::hop(super::sell_next::queue_wait(core, deal, &e, why)).await
        }
        // Решение 661: часть кнопкой «Продать и перегнать» не исполнилась или не ушла — снова оценка площадок, не «всё по
        // рынку»; повторы считает stuck.unsent_retries_max (manual_sell::relay_again).
        Err(e)
            if part
                && (e.retry_safe() || (e.code == Some(ErrorCode::OrderNotFilled) && !e.sent)) =>
        {
            let job = super::sell_next::button_relay(core, deal, Some(e.to_string()));
            super::sell_loop::hop(job).await
        }
        // Решение 100: продажа не прошла (откат, не попала в блок, цена хуже допустимой, отказ площадки) — монеты на
        // месте; бот сам не повторяет (стартовое правило), а ставит алерт человеку: «Продать сейчас» (по реальному
        // балансу), «Беру на себя», «Продано вручную» — в интерфейсе и кнопками Telegram.
        // Решения 110 и 154: продажа не ушла в сеть (отказ до отправки; или ни один канал не принял, и узел подтвердил,
        // что транзакции нет ни в блоке, ни в пуле) — денег и газа не стоила, стартовое правило («ордер отправлен и не
        // исполнился») не про неё: повтор через режим застрявшей монеты, не больше stuck.unsent_retries_max раз
        // (sell_unsent.rs). Строку хронологии об отказе пишет алерт (manual::raise_alert) — без дубля (решение 154).
        // Решение 229: так же — не попала в блок, а nonce занят нашей отменой в блоке (исход известен), и отказ до
        // отправки после кнопки человека; исчерпание такой цепочки — продажа здесь по порогу (relay_here.rs). Повтор
        // после кнопки — уже автоматика (risk_count::auto), итог кнопки — «не продано, бот повторит сам».
        Err(mut e) => {
          super::sell_for::explained(&deal, &q, &mut e);
          // Решение 496: продажа выхода на DEX не вошла в блок и отменена (подтверждённая отмена) — промах: следующая
          // попытка пойдёт по ступени цены газа. Считается до решения «повтор / алерт / кнопка» — и когда сделка уходит
          // человеку; сохраняется ближайшей записью сделки (повтор, алерт).
          if e.cancel_confirmed() {
              deal.exit_misses = deal.exit_misses.saturating_add(1);
          }
          // Решение 497 Q4: отказ предпроверки до отправки — худшая цена этой попытки запоминается; повтор с той же
          // ценой не уходит (sell_unsent::retry ждёт котировки с другой худшей ценой).
          deal.refused_worst = (e.code == Some(ErrorCode::QuoteMismatch) && !e.sent)
              .then(|| seen.as_ref().map(|w| w.price.get()))
              .flatten();
          // Решение 770: биржа отклонила другую пару монеты — продаём снова, уже без неё; пар меньше с каждым отказом, круг конечен.
          if let Some(job) = super::sell_pair::refused(core, &mut deal, other, &q, &mut e, seen.as_ref().map(|w| w.price.get()), (why, part)) {
              return super::sell_loop::hop(job).await;
          }
          match super::sell_unsent::decide(core, &deal, &e, why) {
            // Решение 235: повтор кнопки — снова продажа по рынку кнопкой (manual_sell.rs), не режим застрявшей
            // монеты с его порогами; признак задачи остаётся ручным, итог кнопки — один, в конце.
            super::sell_unsent::Retry::Go { pause_ms } if why == BUTTON => {
                let job = super::sell_next::button_retry(core, deal, &e, pause_ms);
                super::sell_loop::hop(job).await
            }
            super::sell_unsent::Retry::Go { pause_ms } => {
                super::manual_outcome::failed(
                    core,
                    &deal,
                    why,
                    &format!("{e} — бот повторит продажу сам"),
                )
                .await;
                let job = super::sell_next::unsent_retry(core, deal, &e, why, pause_ms);
                super::sell_loop::hop(job).await
            }
            super::sell_unsent::Retry::Here { max } => {
                let text = format!("{e} — повторы исчерпаны, бот продаёт здесь по порогу");
                super::manual_outcome::failed(core, &deal, why, &text).await;
                super::sell_loop::hop(super::sell_next::unsent_here(core, deal, &e, max)).await
            }
            r => {
                // Решение 177: итог кнопки — после алерта (запись уже обновлена или поставлена).
                let d = deal.clone();
                super::sell_unsent::alert(core, deal, &e, &r).await;
                super::manual_outcome::failed(core, &d, why, &e.message).await;
            }
          }
        }
    }
}

/// Что делает: решение 497 (S1, Р17.1 вариант А) — закрытие исполненной продажи по факту: учёт (fills, sells), факт
/// продажи (уведомление deal.sell_filled), пыль, остаток (кнопкой — снова кнопкой; иначе — режим застрявшей монеты),
/// остаток зачисления (тихий момент, credit_rest.rs) или закрытие сделки с возвратом USDT (ledger::finish), итог
/// кнопки и факт против плана. Та же логика, что была в sell() после исполненного ордера (вынесена без изменений):
/// живой путь и выяснение после перезапуска (core/restart_resolve.rs) зовут её. Принимает: ядро, сделку, итог продажи,
/// причину продажи. Ошибок нет: всё — в учёт, журнал и уведомления.
pub(super) async fn filled(core: &Core, deal: Deal, r: crate::core::types::TradeResult, why: &str) {
    Box::pin(filled_as(core, deal, r, why, None, false)).await
}

/// Что делает: решение 661 — filled с частью: `dust` — хвост признан пылью до ордера (его количество, цена первого
/// невошедшего уровня): остаток не больше хвоста оценивается по этой цене, а не по средней проданного; `part` — кнопка
/// под пределом части: остаток — снова в оценку площадок. Принимает: как filled. Ошибок нет.
async fn filled_as(
    core: &Core,
    mut deal: Deal,
    r: crate::core::types::TradeResult,
    why: &str,
    dust: Option<(Decimal, Decimal)>,
    part: bool,
) {
    let (v, a) = (deal.at.clone(), deal.held_asset().clone());
    deal.sale_unsure = false;
    // Решение 496: продажа исполнена — цепочка ожидания очереди кошелька кончилась.
    deal.queue_wait_since = None;
    deal.queue_last_try = false;
    deal.queue_not_halted = false;
    // Решение 496: любая исполненная продажа (и частичная) обнуляет промахи продажи выхода.
    deal.exit_misses = 0;
    super::sell_for::sold(&mut deal, &r.request.cash);
    super::fills::trade(core, &mut deal, &r).await;
    deal.sells.push(r.clone());
    // Решение 177: продано — запись, с которой продавали, больше не нужна.
    deal.alert_was = None;
    let text = crate::notify::human::Msg::new(crate::notify::human::OK, "Продано")
        .line(format!(
            "{} {} на {} по {}",
            crate::notify::human::qty(r.filled_qty),
            a.ticker,
            crate::notify::human::venue(&v.0),
            crate::notify::human::qty(r.avg_price)
        ))
        // Аудит Base/Ethereum: выручка ордера — в монете площадки продажи (quote_unit.rs).
        .kv(
            "Выручка",
            super::quote_unit::fill(core, &deal, &r),
        )
        .id(&deal.id)
        .render();
    core.inner
        .deps
        .notify("deal.sell_filled", Some(&v.0), &text)
        .await;
    // Решение 66: остаток меньше шага или минимума ордера — пыль, а не застрявшая монета.
    let left = deal.qty;
    let tail = dust.filter(|(tail, _)| left <= *tail);
    let price = tail.map_or(r.avg_price, |x| x.1);
    if super::dust::settle(core, &mut deal, &r.request.cash, price).await {
        // Решение 770: этой паре остаток мал, а другая берёт его сейчас — туда и продаём, сразу.
        return super::sell_loop::hop(super::dust_pair::job(core, deal, r, price, why, super::cash_route::LOCKED)).await;
    }
    if let Some((_, p)) = tail
        && deal.qty.is_zero()
        && !left.is_zero()
        && let super::sell_rest::Cost::Per(e) = super::sell_rest::cost(core, &deal)
    {
        // Решение 770: цена стакана — в валюте пары, цена покупки — в валюте сети; снимка валют нет — валюта площадки.
        let show = |sum: Decimal, cur: Option<String>| cur.map_or_else(|| super::quote_unit::amount(core, &v, sum), |c| crate::notify::human::amount(sum, &c));
        deal.note(format!(
            "Пыль {left}: по стакану {}, по цене покупки {} (решение 661)",
            show(left * p, super::deal_cash::name(&deal, &v, &r.request.cash)),
            show(left * e, deal.cash.as_ref().map(|c| c.unit.clone()))
        ));
    }
    if deal.qty > Decimal::ZERO && r.chain.is_some() {
        Box::pin(super::ledger::save(core, &deal)).await;
        Box::pin(super::dust::settle_dex(core, &mut deal)).await;
    }
    // Решение 235: остаток продажи кнопкой — снова по рынку кнопкой (manual_sell.rs), итог кнопки — в конце.
    // Решение 661: продавали часть «Продать и перегнать» — остаток снова в оценку площадок.
    if deal.qty > Decimal::ZERO && part {
        return super::sell_loop::hop(super::sell_next::button_relay(core, deal, None)).await;
    }
    if deal.qty > Decimal::ZERO && why == BUTTON {
        return super::sell_loop::hop(super::sell_next::button_remainder(core, deal)).await;
    }
    if deal.qty > Decimal::ZERO {
        super::manual_outcome::sold(core, &deal, why, &r, deal.qty).await;
        deal.note(format!("Продано не всё, остаток {}", deal.qty));
        super::ledger::save(core, &deal).await;
        // Решение 177: остаток продаёт автоматика (режим застрявшей монеты), не ручная команда.
        let left = StuckReason::Partial(deal.qty);
        let job = super::sell_next::stuck(core, deal, left, true);
        return super::sell_loop::hop(job).await;
    }
    Box::pin(over(core, deal, r, why)).await
}

/// Монет у сделки больше нет: остаток зачисления или закрытие, итог кнопки, факт против плана. Принимает: ядро, сделку, последнюю продажу, её причину. Ошибок нет.
pub(super) async fn over(core: &Core, mut deal: Deal, r: crate::core::types::TradeResult, why: &str) {
    // Решение 413 (пятое ревью t198): у сделки остаток зачисления «не присвоено» — не закрываем: тихий момент
    // счёта и добор (credit_rest.rs), продолжением цикла.
    if super::credit_fact::rest(&deal).is_some() {
        // Шестое ревью (С-1): продажа — в учёт до ожидания (перезапуск во время ожидания её не теряет).
        Box::pin(super::ledger::save(core, &deal)).await;
        Box::pin(super::manual_outcome::sold(
            core,
            &deal,
            why,
            &r,
            Decimal::ZERO,
        ))
        .await;
        return super::sell_loop::hop(super::sell_next::rest_close(core, deal, why)).await;
    }
    // Возврат USDT на площадку покупки — общий шаг закрытия (ledger::finish, решение 138).
    super::ledger::finish(core, &mut deal, Step::Closed, &format!("продано ({why})")).await;
    // Решение 235: итог кнопки — после закрытия: в нём и возврат USDT (начат / не нужен / не вернётся).
    super::manual_outcome::sold(core, &deal, why, &r, Decimal::ZERO).await;
    // Решение 148: факт продажи против плана — серия хуже плана уводит монету в чёрный список.
    super::sell_slip::after_close(core, &deal).await;
}
