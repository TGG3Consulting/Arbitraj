//! Файл: core/cash_return_deal.rs
//! Что делает: общий шаг «после закрытия — возврат USDT на площадку покупки» (решение 138). Вызывается из ОДНОГО места —
//! ledger::finish при Step::Closed, поэтому ни один путь закрытия (обычная продажа, застрявшая монета и «Перегон» —
//! продано здесь или на третьей площадке, «Продать сейчас», «Продать и перегнать», «Вернуть боту», «Продано вручную»,
//! пересчёт до покупки) не может его пропустить. Возврат нужен — режим usdt_return.mode = per_trade или флаг сделки
//! return_usdt («Продать и перегнать», решение 101) — и выручка не на площадке покупки (deal.at ≠ buy_on).
//! Перегон — отдельная задача класса Trade (путь сделки, решение 61: раньше задача шла фоном — классом Background в
//! очереди узла BSC); итог — в состояние сделки (cash_return_state.rs). Возврата нет и не будет (сбой, нет кошелька,
//! задача оборвалась, исключённый путь — Deal.usdt_return_skip) — страховка «USDT не вернулись».
//! Решение 224: исключённый путь («Продано вручную», решение 100) запрещает перегон только выручки человека — выручку
//! продаж БОТА в той же сделке (deal.sells на площадке выручки) бот перегоняет сам, как при обычном закрытии.
//! Решение 227: продажи на нескольких площадках (живой случай JCT: часть на Bitget, остаток на DEX) — возврат по
//! частям: с каждой площадки выручки ровно её выручка минус комиссия, каждая часть — своим перегоном (Job), состояние —
//! по частям (cash_return_parts.rs; части считает cash_return_split.rs). Одна площадка продаж — как раньше.
//! Решение 394 (t179): у сделки группы докупки части — через coin_group::hold_parts (общий возврат группы).
//! Кто вызывает: core/ledger.rs (finish); start_parts — ещё coin_group.rs.
//! От чего зависит: cash_return_job.rs (запуск перегона), cash_return_state.rs, cash_return_parts.rs,
//! cash_return_split.rs, dex_account.rs, deal.rs, settings.
//! Решение 249: часть биржа → биржа, запрещённая venue.cex_cex (cex_link.rs), не перегоняется — страховка «USDT не вернулись».
//! Дополнение 10.11 (п. 1): и часть, площадка покупки которой есть в списке venue.cex_cex_deny любой биржи пути монеты
//! сделки (cex_link::return_block); п. 4 — повторы и «Перегнать» перепроверяют то же правило (return_block).
//! Настройки: usdt_return.mode, venue.quote_asset; venue.cex_cex, venue.cex_cex_deny (через cex_link.rs).

use rust_decimal::Decimal;

use crate::core::types::VenueId;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::cash_return_state::{self as st, UsdtReturn};
use super::deal::Deal;
use super::engine::Core;

pub use super::cash_return_job::Job;

/// Нужен ли возврат этой закрытой сделке: per_trade или «Продать и перегнать». Ошибок нет: режим не задан — нет.
pub fn wanted(core: &Core, deal: &Deal) -> bool {
    let mode = core
        .inner
        .deps
        .settings
        .text("usdt_return.mode", At::default());
    // Варианты настройки — per_trade / separate (settings/catalog/trade.rs).
    deal.return_usdt || mode.ok().as_deref() == Some("per_trade")
}

/// Решает возврат закрытой сделки и ставит состояние в сделку (сохранит ledger::finish). Решение 227: продажи на
/// нескольких площадках — часть с каждой площадки выручки (кроме площадки покупки), каждая своим перегоном.
/// Принимает: ядро, сделку. Возвращает: перегоны — запустить после сохранения; пусто — возврат не нужен или уже решён.
/// Ошибок нет: сбой — страховка.
pub async fn prepare(core: &Core, deal: &mut Deal) -> Vec<Job> {
    // Сделка круга Base — деньги круга остаются на своих счетах, возврата нет. Позиция остатка круга
    // (settlement_rest.rs, ключ OF) — НЕ исключение (Тигран 07.12.2026, уточнение решения 493): возврат выручки на
    // биржу покупки ровно как у BSC (по частям — решение 227; USDC с DEX — путём круга, usdt_return_circle.rs).
    if deal.plan.get(super::circle_legacy::FIELD).is_some()
        || deal.usdt_return.is_some()
        || !wanted(core, deal)
    {
        return vec![];
    }
    let parts = if super::cash_return_parts::multi(deal) {
        super::cash_return_split::parts(core, deal).await
    } else {
        single(core, deal).await.into_iter().collect()
    };
    if parts.is_empty() {
        return vec![];
    }
    // Решение 394 (t179, докупка): сделка группы — её выручка ждёт общего возврата группы (coin_group.rs hold_parts,
    // без будущих; общий возврат — после сохранения закрытия, ledger::finish → after_close); вышла из группы — свой
    // возврат. Без группы (докупка выключена) — как раньше. Перегоны — в куче (путь «застрявшая монета → продажа →
    // закрытие» чувствителен к стеку, решение 389, tests/core_exec_book_238.rs).
    let parts = if deal.group.is_some() {
        // Ревью 4, Н7: пометка «была частью группы» — из записи учёта (копия задачи её может не нести).
        super::coin_group_left::sync(core, deal);
        super::coin_group::hold_parts(deal, parts)
    } else {
        parts
    };
    if parts.is_empty() {
        return vec![];
    }
    Box::pin(start_parts(core, deal, parts)).await
}

/// Что делает: перегоны частей сделки (тело prepare после решения о частях; решение 394 — и общий возврат группы,
/// coin_group.rs flush). Принимает: ядро, сделку, части (откуда, сумма). Возвращает: перегоны — запустить после
/// сохранения сделки. Ошибок нет: сбой — страховка.
pub(super) async fn start_parts(
    core: &Core,
    deal: &mut Deal,
    parts: Vec<(VenueId, Decimal)>,
) -> Vec<Job> {
    // Решение 132: перегон выручки — кошельком сделки.
    let acc = match super::dex_account::of(core, deal) {
        Ok(a) => a,
        Err(e) => {
            for (from, amount) in &parts {
                not_returned(core, deal, *amount, from, &format!("перегон не начат: {e}")).await;
            }
            return vec![];
        }
    };
    let to = deal.direction.buy_on.clone();
    let n = parts.len();
    let mut jobs = Vec::with_capacity(n);
    for (i, (from, amount)) in parts.into_iter().enumerate() {
        // Решение 249: перегон USDT биржа → биржа запрещён venue.cex_cex (сменилась после начала сделки) или списком
        // venue.cex_cex_deny биржи пути (дополнение 10.11) — без перегона, страховка «USDT не вернулись», решает человек.
        if let Some(why) = return_block(core, deal, &from, &to) {
            not_returned(core, deal, amount, &from, &why).await;
            continue;
        }
        let of = if n > 1 {
            format!(" (часть {} из {n}, решение 227)", i + 1)
        } else {
            String::new()
        };
        // Аудит Base/Ethereum: монета площадки, откуда возврат (quote_unit.rs).
        let text = format!(
            "Сделка {}: возврат {} {amount}: {} → {} начат{of}",
            deal.id,
            super::quote_unit::of(core, &from),
            from.0,
            to.0
        );
        deal.note(text.clone());
        core.inner
            .deps
            .log(Level::Info, "core.usdt_return", Some(&from.0), text, None)
            .await;
        let state = UsdtReturn::Pending {
            amount,
            from: from.clone(),
            to: to.clone(),
        };
        super::cash_return_parts::put(deal, state);
        jobs.push(Job {
            deal: deal.id.clone(),
            amount,
            from,
            to: to.clone(),
            acc: acc.clone(),
            pieces: vec![],
            tag: String::new(),
            coin: deal.direction.asset.chain.clone(),
        });
    }
    jobs
}

/// Одна часть — все продажи на площадке закрытия (как до решения 227). Принимает: ядро, сделку. Возвращает: (откуда,
/// сумма) или None — возврат не нужен или не будет (страховка уже поставлена). Ошибок нет.
async fn single(core: &Core, deal: &mut Deal) -> Option<(VenueId, Decimal)> {
    let deps = &core.inner.deps;
    if deal.at == deal.direction.buy_on {
        // Решение 108: продано там же, где куплено (монета не уезжала) — выручка уже на площадке покупки.
        if deal.return_usdt {
            no_need(core, deal).await;
        }
        return None;
    }
    // Решение 118 (Я-22): уходит то, что пришло: выручка минус комиссия продажи в котируемой монете площадки.
    let quote = deps.settings.text("venue.quote_asset", at(&deal.at));
    let mut amount = match &quote {
        // Сырая выручка в монете площадки (решение арбитра 29.11.2026, proceeds_ledger.rs; BSC — proceeds).
        Ok(q) => super::proceeds_ledger::cash(deal) - sell_fee(deal, q),
        Err(_) => super::proceeds_ledger::cash(deal),
    };
    if amount <= Decimal::ZERO {
        return None;
    }
    let from = deal.at.clone();
    // Исключённый путь (например «Продано вручную», решение 100): выручку человека бот не перегоняет. Решение 224:
    // выручку продаж бота в этой сделке — перегоняет (не больше общей суммы); продаж бота нет — страховка, как раньше.
    if let Some(why) = deal.usdt_return_skip.clone() {
        let bot = bot_part(deal, quote.as_deref().ok()).min(amount);
        if bot <= Decimal::ZERO {
            not_returned(core, deal, amount, &from, &why).await;
            return None;
        }
        let human = amount - bot;
        if human > Decimal::ZERO {
            let unit = super::quote_unit::of(core, &from);
            deal.note(format!(
                "Сделка {}: выручку человека {human} {unit} бот не перегоняет ({why}); перегоняется выручка продаж бота {bot} {unit} (решение 224)",
                deal.id
            ));
        }
        amount = bot;
    }
    Some((from, amount))
}

/// Решение 249 (дополнение 10.11, п. 1 и 4): перегон выручки сделки с `from` на площадку покупки `to` — правило
/// cex_link::return_block (venue.cex_cex обеих бирж, списки venue.cex_cex_deny бирж пути монеты; список биржи покупки
/// возврат на неё саму не запрещает). Одна из сторон DEX — правило 1 без условия. Вызывают: prepare, повторы
/// (cash_return_retry.rs) и попытка (cash_return_attempt.rs). Принимает: ядро, сделку, откуда, куда.
/// Возвращает: причину запрета или None.
pub fn return_block(core: &Core, deal: &Deal, from: &VenueId, to: &VenueId) -> Option<String> {
    super::cex_link::return_block(core, deal, from, to)
        .map(|w| format!("перегон USDT {} → {} запрещён: {w}", from.0, to.0))
}

/// Журнал «перегон не нужен — выручка уже на площадке покупки» (решение 108, «Продать и перегнать»). Ошибок нет.
pub(super) async fn no_need(core: &Core, deal: &Deal) {
    let text = format!(
        "Сделка {}: перегон не нужен — продано на {}, выручка уже на площадке покупки",
        deal.id, deal.at.0
    );
    core.inner
        .deps
        .log(
            Level::Info,
            "core.usdt_return",
            Some(&deal.at.0),
            text,
            None,
        )
        .await;
}

/// Возврата этой части не будет: состояние части в сделку, страховка. Ошибок нет.
pub(super) async fn not_returned(
    core: &Core,
    deal: &mut Deal,
    amount: Decimal,
    from: &VenueId,
    why: &str,
) {
    let u = super::proceeds_ledger::unit_in(core, deal, from);
    deal.note(st::not_returned_text(&deal.id, amount, from, why, &u));
    let state = UsdtReturn::NotReturned {
        amount,
        at: from.clone(),
        result_at_failure: None,
        why: why.to_string(),
    };
    super::cash_return_parts::put(deal, state);
    st::alarm(core, &deal.id, amount, from, why).await;
}

/// Комиссия продаж сделки в котируемой монете (её нет в выручке). Принимает: сделку, тикер котируемой. Ошибок нет.
fn sell_fee(deal: &Deal, quote: &str) -> Decimal {
    deal.sells.iter().map(|r| r.fee_in(quote)).sum()
}

/// Решение 224: выручка продаж БОТА (deal.sells) на площадке, где лежит выручка (deal.at), до комиссии. Ручной
/// ввод «Продано вручную» в sells не попадает. Принимает: сделку. Возвращает: сумму USDT (0 — бот здесь не продавал).
/// Ошибок нет.
pub fn bot_sold(deal: &Deal) -> Decimal {
    super::cash_return_parts::sold_at(deal, &deal.at)
}

/// Решение 224: сколько выручки продаж бота можно вернуть — bot_sold минус комиссия этих продаж в котируемой монете.
/// Принимает: сделку, тикер котируемой (None — не задан: без вычета). Возвращает: сумму (может быть ≤ 0). Ошибок нет.
pub fn bot_part(deal: &Deal, quote: Option<&str>) -> Decimal {
    super::cash_return_parts::amount_at(deal, &deal.at, quote)
}

/// Решение 227: сумма части с площадки `v` — выручка продаж бота там минус их комиссия в котируемой монете площадки
/// (настройка venue.quote_asset). Принимает: ядро, сделку, площадку. Ошибок нет.
pub fn amount_of(core: &Core, deal: &Deal, v: &VenueId) -> Decimal {
    let q = core.inner.deps.settings.text("venue.quote_asset", at(v));
    super::cash_return_parts::amount_at(deal, v, q.ok().as_deref())
}

/// Ревью 08.11: сумма отправки части не больше своей выручки продаж бота на площадке части, если она там есть. Старые
/// сделки (до решения 227) хранят всю выручку одной суммой на площадке закрытия — без потолка «Перегнать» и повтор
/// отправили бы и выручку другой части, и чужие USDT. Продаж бота на площадке нет — сумма как есть. Принимает: ядро,
/// сделку, площадку части, сумму. Возвращает: сумму с потолком. Ошибок нет.
pub fn own_cap(core: &Core, deal: &Deal, v: &VenueId, amount: Decimal) -> Decimal {
    // Решение 394: у сделки с общим возвратом группы — и выручка отложенных сделок группы.
    let shared = deal
        .group
        .as_ref()
        .and_then(|g| g.sum.as_ref())
        .map_or(Decimal::ZERO, |s| s.usdt);
    let own = amount_of(core, deal, v) + shared;
    if own > Decimal::ZERO {
        amount.min(own)
    } else {
        amount
    }
}

/// Котируемая монета площадки из настроек (None — не задана). Принимает: ядро, площадку. Ошибок нет.
pub(super) fn quote_of(core: &Core, v: &VenueId) -> Option<String> {
    core.inner
        .deps
        .settings
        .text("venue.quote_asset", at(v))
        .ok()
}

/// Область настройки «площадка». Принимает: площадку. Возвращает: At. Ошибок нет.
fn at(v: &VenueId) -> At<'_> {
    At {
        venue: Some(&v.0),
        coin: None,
    }
}
