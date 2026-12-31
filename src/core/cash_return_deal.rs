//! Файл: core/cash_return_deal.rs
//! Что делает: общий шаг «после закрытия — возврат USDT на площадку покупки» (решение 138). Вызывается из ОДНОГО места —
//! ledger::finish при Step::Closed, поэтому ни один путь закрытия (обычная продажа, застрявшая монета и «Перегон» —
//! продано здесь или на третьей площадке, «Продать сейчас», «Продать и перегнать», «Вернуть боту», «Продано вручную»,
//! пересчёт до покупки) не может его пропустить. Возврат нужен — режим usdt_return.mode = per_trade или флаг сделки
//! return_usdt («Продать и перегнать», решение 101) — и выручка не на площадке покупки (deal.at ≠ buy_on).
//! Перегон — отдельная задача класса Trade (путь сделки, решение 61: раньше задача шла фоном — классом Background в
//! очереди узла BSC); итог — в состояние сделки (cash_return_state.rs). Возврата нет и не будет (сбой, нет кошелька,
//! задача оборвалась, исключённый путь — Deal.usdt_return_skip) — страховка «USDT не вернулись».
//! Решение 587: «Продано вручную» — обычный путь: часть площадки = выручка бота минус комиссия + ввод человека
//! (manual_own/human_sale.rs); ввод не подтверждён — часть сразу «не вернулись» (start_parts). Deal.usdt_return_skip — старые записи.
//! Решение 227: продажи на нескольких площадках (живой случай JCT: часть на Bitget, остаток на DEX) — возврат по
//! частям: с каждой площадки выручки ровно её выручка минус комиссия, каждая часть — своим перегоном (Job), состояние —
//! по частям (cash_return_parts.rs; части считает cash_return_split.rs). Одна площадка продаж — как раньше.
//! Решение 770: как едет часть — cash_return_way.rs: сразу или после обмена на месте (cash_swap).
//! Решение 770: у сделки со снимком валют часть — площадка и валюта (cash_return_split.rs by_currency); одной суммой разные валюты не едут.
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

use super::cash_return_parts::Spot;
use super::cash_return_split::Share;
use super::cash_return_state::{self as st, UsdtReturn};
use super::deal::Deal;
use super::engine::Core;

use super::cash_return_job::First;
pub use super::cash_return_job::Job;

/// Нужен ли возврат этой закрытой сделке: per_trade или «Продать и перегнать». Ошибок нет: режим не задан — нет.
pub fn wanted(core: &Core, deal: &Deal) -> bool {
    if deal.return_usdt {
        return true;
    }
    // Решение 770: сделка вошла с выключенным возвратом — выручка остаётся на месте, как бы настройку ни сменили потом.
    if deal.cash.as_ref().is_some_and(|c| c.goes == Some(super::deal_cash::Goes::Off)) {
        return false;
    }
    let mode = core
        .inner
        .deps
        .settings
        .text("usdt_return.mode", At::default());
    // Варианты настройки — per_trade / separate (settings/catalog/trade.rs).
    mode.ok().as_deref() == Some("per_trade")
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
    // Решение 770: снимок валют у сделки есть — части по площадке и валюте. Старая запись «Продано вручную» (usdt_return_skip) — по-прежнему.
    let money = super::cash_return_parts::money(deal).filter(|_| deal.usdt_return_skip.is_none());
    let parts: Vec<Share> = if let Some(all) = money {
        super::cash_return_split::by_currency(core, deal, all).await
    } else if super::cash_return_parts::multi(deal) {
        super::cash_return_split::parts(core, deal).await.into_iter().map(Share::from).collect()
    } else {
        single(core, deal).await.into_iter().map(Share::from).collect()
    };
    if parts.is_empty() {
        return vec![];
    }
    // Решение 394 (t179, докупка): сделка группы — её выручка ждёт общего возврата группы (coin_group.rs hold_parts,
    // без будущих; общий возврат — после сохранения закрытия, ledger::finish → after_close); вышла из группы — свой
    // возврат. Без группы (докупка выключена) — как раньше. Перегоны — в куче (путь «застрявшая монета → продажа →
    // закрытие» чувствителен к стеку, решение 389, tests/core_exec_book_238.rs).
    // Решение 770: обмен на месте общего возврата не ждёт — деньги никуда не едут.
    let (here, parts): (Vec<Share>, Vec<Share>) = parts.into_iter().partition(|x| x.from.at == deal.direction.buy_on);
    let mut parts = if deal.group.is_some() && !parts.is_empty() {
        // Ревью 4, Н7: пометка «была частью группы» — из записи учёта (копия задачи её может не нести).
        super::coin_group_left::sync(core, deal);
        hold(deal, parts)
    } else {
        parts
    };
    parts.extend(here);
    if parts.is_empty() {
        return vec![];
    }
    Box::pin(start_shares(core, deal, parts, &[])).await
}

/// Части сделки группы докупки — ждать общего возврата или ехать сейчас (coin_group.rs hold_parts). Решение 770: ждущая сумма не в основной валюте площадки подписывается —
/// иначе резерв держал бы не те деньги. Ошибок нет.
fn hold(deal: &mut Deal, parts: Vec<Share>) -> Vec<Share> {
    let plain = parts.iter().map(|x| (x.from.at.clone(), x.amount)).collect();
    if !super::coin_group::hold_parts(deal, plain).is_empty() {
        return parts;
    }
    let other = parts.into_iter().next().and_then(|x| {
        let main = deal.cash.as_ref()?.name(&x.from.at, &crate::core::types::Cash::Base).ok()?.to_string();
        x.cur.filter(|c| *c != main)
    });
    if let (Some(cur), Some(g)) = (other, deal.group.as_mut()) {
        g.cur = Some(cur);
    }
    vec![]
}

/// Что делает: перегоны частей сделки (тело prepare после решения о частях; решение 394 — и общий возврат группы,
/// coin_group.rs flush). Решение 770: у биржи со списком валют часть сразу подписывается валютой выручки (cash_return_drift.rs sign);
/// валюта неясна — «не вернулись». Принимает: ядро, сделку, части (откуда, сумма), ID остальных сделок общего возврата группы.
/// Возвращает: перегоны — запустить после сохранения сделки. Ошибок нет: сбой — страховка.
pub(super) async fn start_parts(
    core: &Core,
    deal: &mut Deal,
    parts: Vec<(VenueId, Decimal)>,
    with: &[String],
) -> Vec<Job> {
    start_shares(core, deal, parts.into_iter().map(Share::from).collect(), with).await
}

/// То же для частей с местом и валютой (решение 770): названная валюта — из снимка сделки, её не переспрашивают. Ошибок нет.
async fn start_shares(core: &Core, deal: &mut Deal, parts: Vec<Share>, with: &[String]) -> Vec<Job> {
    let to = deal.direction.buy_on.clone();
    let mut signed = Vec::with_capacity(parts.len());
    for Share { from, amount, cur } in parts {
        let cur = match cur {
            Some(cur) => Ok(Some(cur)),
            None => super::cash_return_drift::sign(core, deal, &from.at, &to, with).await,
        };
        signed.push((from, amount, cur));
    }
    let parts = signed;
    // Решение 132: перегон выручки — кошельком сделки.
    let acc = match super::dex_account::of(core, deal) {
        Ok(a) => a,
        Err(e) => {
            for (from, amount, cur) in parts {
                let why = format!("перегон не начат: {e}");
                not_returned_in(core, deal, (amount, cur.ok().flatten()), &from, st::Why::unsent(&why)).await;
            }
            return vec![];
        }
    };
    let n = parts.len();
    let mut jobs = Vec::with_capacity(n);
    for (i, (from, amount, cur)) in parts.into_iter().enumerate() {
        // Без перегона, «USDT не вернулись», решает человек: решение 249 — биржа → биржа запрещена venue.cex_cex или списком
        // venue.cex_cex_deny (могли поменять после начала сделки); решение 587 — ввод человека не подтверждён.
        let cur = match cur {
            Ok(c) => c,
            Err(why) => {
                not_returned(core, deal, amount, &from, st::Why::unsent(&why)).await;
                continue;
            }
        };
        let unit = cur.clone().unwrap_or_else(|| super::quote_unit::of(core, &from.at));
        // Валюта части без снимка не важна: её сумма уже включает ввод человека (cash_return_parts.rs amount_at), и сомнение о нём ведёт к человеку, а не к отправке.
        // Со снимком ввод — в части основной валюты, другие едут без него.
        let theirs = deal.cash.is_none() || unit == super::manual_own::human_sale::main_of(core, &from.at);
        let doubt = || super::manual_own::human_sale::block(deal, &from.at, amount, &unit).filter(|_| theirs);
        let rule = if from.at == to { None } else { return_block(core, deal, &from.at, &to) };
        if let Some(why) = rule.or_else(doubt) {
            not_returned_in(core, deal, (amount, cur), &from, st::Why::unsent(&why)).await;
            continue;
        }
        // Решение 770: едет ли часть сразу или сначала меняется — по снимку сделки (cash_return_way.rs).
        let way = match &cur {
            Some(cur) => Box::pin(super::cash_return_way::choose(core, deal, &from, (cur, amount))).await,
            None => Ok(super::cash_return_way::Way::straight()),
        };
        // Маршрута сейчас нет: часть ждёт его с деньгами на месте, причину назовёт её задача (cash_return_unasked.rs).
        let lost = way.is_err();
        let way = way.unwrap_or_else(|_| super::cash_return_way::Way::straight());
        let of = if n > 1 {
            format!(" (часть {} из {n}, решение 227)", i + 1)
        } else {
            String::new()
        };
        let text = match &way.take {
            Some(take) => format!("Сделка {}: обмен выручки {amount} {unit} → {take} на {} начат{of}", deal.id, from.at.0),
            None if lost => format!("Сделка {}: возврат {unit} {amount}: {} → {} ждёт маршрута{of}", deal.id, from.at.0, to.0),
            None => format!("Сделка {}: возврат {unit} {amount}: {} → {} начат{of}", deal.id, from.at.0, to.0),
        };
        deal.note(text.clone());
        core.inner
            .deps
            .log(Level::Info, "core.usdt_return", Some(&from.at.0), text, None)
            .await;
        let own = super::cash_return_drift::own(core, deal, (&from.at, &to), cur.as_deref());
        let state = match (&way.take, &cur) {
            (Some(take), Some(give)) => UsdtReturn::change(amount, (give, take), &from, to.clone()),
            (None, Some(cur)) if lost => UsdtReturn::later(amount, cur, &from, to.clone()),
            _ => UsdtReturn::start(amount, &from, to.clone(), cur),
        };
        super::cash_return_parts::put(deal, state);
        if way.new.is_some() {
            super::cash_return_way::keep(deal, &from, way.new);
        }
        jobs.push(Job {
            cur: own,
            first: match way.take {
                Some(_) => First::Swap,
                None if lost => First::Route,
                None => First::Nothing,
            },
            lead: None,
            deal: deal.id.clone(),
            amount,
            from,
            to: to.clone(),
            acc: acc.clone(),
            pieces: vec![],
            tag: String::new(),
            coin: super::cex_net::of_deal(&core.inner.deps.settings, deal).cloned(),
        });
    }
    jobs
}

/// Решение 770: выручка сделки в разных валютах — одной суммой её не вернуть: бот не переводит ничего, человеку — что где лежит. Ошибок нет.
pub(super) async fn unsummed(core: &Core, deal: &mut Deal, why: &str) {
    let text = format!("Возврат выручки не начат: {why} — переведите сами");
    deal.note(text.clone());
    core.inner.deps.log(Level::Error, "core.usdt_return", Some(&deal.at.0), format!("{}: {text}", deal.id), None).await;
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
    let quote = crate::settings::venue_quotes::base(&deps.settings, at(&deal.at));
    // Сырая выручка в монете площадки (решение арбитра 29.11.2026, proceeds_ledger.rs; BSC — proceeds).
    let all = match super::proceeds_ledger::cash(deal) {
        Ok(x) => x,
        Err(why) => {
            unsummed(core, deal, &why).await;
            return None;
        }
    };
    let mut amount = match &quote {
        Ok(q) => all - sell_fee(deal, q),
        Err(_) => all,
    };
    if amount <= Decimal::ZERO {
        return None;
    }
    let from = deal.at.clone();
    // Старая запись «Продано вручную» (до решения 587): выручку человека бот не перегоняет, выручку продаж бота — да.
    if let Some(why) = deal.usdt_return_skip.clone() {
        let bot = bot_part(deal, quote.as_deref().ok()).min(amount);
        if bot <= Decimal::ZERO {
            not_returned(core, deal, amount, &from, st::Why::unsent(&why)).await;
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
    from: impl Into<Spot>,
    why: st::Why<'_>,
) {
    not_returned_in(core, deal, (amount, None), from, why).await;
}

/// Как not_returned, с подписью валюты выручки (решение 770; None — в записи не названа). Ошибок нет.
pub(super) async fn not_returned_in(
    core: &Core,
    deal: &mut Deal,
    (amount, cur): (Decimal, Option<String>),
    from: impl Into<Spot>,
    why: st::Why<'_>,
) {
    let from = from.into();
    let at = &from.at;
    let u = cur.clone().unwrap_or_else(|| super::proceeds_ledger::unit_in(core, deal, &from));
    let (text, maybe) = st::settle(deal, &from, why);
    let why = st::Why { text: &text, maybe };
    deal.note(st::not_returned_text(&deal.id, amount, at, why, &u));
    super::cash_return_parts::put(deal, why.state(amount, &from));
    // Сделка в учёт ещё не записана: валюту извещению называет вызывающий.
    let unit = if cur.is_some() { u } else { st::unit(core, &deal.id, &from) };
    super::cash_return_parts::sign(deal, &from, cur);
    st::alarm_in(core, &deal.id, amount, at, why, &unit).await;
}

/// Комиссия продаж сделки в котируемой монете (её нет в выручке). Принимает: сделку, тикер котируемой. Ошибок нет.
fn sell_fee(deal: &Deal, quote: &str) -> Decimal {
    deal.sells.iter().map(|r| r.fee_in(quote)).sum()
}

/// Решение 224: выручка продаж БОТА (deal.sells) на площадке, где лежит выручка (deal.at), до комиссии; без ввода
/// человека. Принимает: сделку. Возвращает: сумму USDT (0 — бот здесь не продавал). Ошибок нет.
pub fn bot_sold(deal: &Deal) -> Decimal {
    super::cash_return_parts::sold_at(deal, &deal.at)
}

/// Сумма части на площадке выручки (cash_return_parts::amount_at): bot_sold минус комиссия плюс ввод человека (587).
/// Принимает: сделку, тикер котируемой (None — не задан: без вычета). Возвращает: сумму (может быть ≤ 0). Ошибок нет.
pub fn bot_part(deal: &Deal, quote: Option<&str>) -> Decimal {
    super::cash_return_parts::amount_at(deal, &deal.at, quote)
}

/// Решение 227: сумма части с площадки `v` — выручка бота там минус комиссия в котируемой монете площадки
/// (venue.quote_asset) плюс ввод человека (решение 587). Принимает: ядро, сделку, площадку. Ошибок нет.
/// Решение 770: у сделки со снимком валют — в её единственной валюте там; валют несколько — в основной.
pub fn amount_of(core: &Core, deal: &Deal, v: &VenueId) -> Decimal {
    if let Some(all) = super::cash_return_parts::money(deal) {
        let here: Vec<_> = all.into_iter().filter(|m| m.at == *v).collect();
        if let [one] = here.as_slice() {
            return one.amount;
        }
    }
    let q = crate::settings::venue_quotes::base(&core.inner.deps.settings, at(v));
    super::cash_return_parts::amount_at(deal, v, q.ok().as_deref())
}

/// Ревью 08.11: сумма отправки части не больше своей выручки (бота и человека) на площадке части, если она там есть. Старые
/// сделки (до решения 227) хранят всю выручку одной суммой на площадке закрытия — без потолка «Перегнать» и повтор
/// отправили бы и выручку другой части, и чужие USDT. Продаж бота на площадке нет — сумма как есть. Принимает: ядро,
/// сделку, место части, сумму. Возвращает: сумму с потолком. Решение 770: у сделки со снимком валют потолка нет — сумма части точная, а после обмена её
/// валюта — не та, в которой продано: потолком стала бы чужая часть. Ошибок нет.
pub fn own_cap(core: &Core, deal: &Deal, spot: impl Into<Spot>, amount: Decimal) -> Decimal {
    if deal.cash.is_some() {
        return amount;
    }
    let spot = spot.into();
    // Решение 394: у сделки с общим возвратом группы — и выручка отложенных сделок группы.
    let shared = deal
        .group
        .as_ref()
        .and_then(|g| g.sum.as_ref())
        .map_or(Decimal::ZERO, |s| s.usdt);
    let own = amount_of(core, deal, &spot.at) + shared;
    if own > Decimal::ZERO {
        amount.min(own)
    } else {
        amount
    }
}

/// Котируемая монета площадки из настроек (None — не задана). Принимает: ядро, площадку. Ошибок нет.
pub(super) fn quote_of(core: &Core, v: &VenueId) -> Option<String> {
    crate::settings::venue_quotes::base(&core.inner.deps.settings, at(v))
        .ok()
}

/// Область настройки «площадка». Принимает: площадку. Возвращает: At. Ошибок нет.
fn at(v: &VenueId) -> At<'_> {
    At {
        venue: Some(&v.0),
        coin: None,
    }
}
