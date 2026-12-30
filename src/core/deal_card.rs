//! Файл: core/deal_card.rs
//! Что делает: решение 251 (Тигран 10.11: «везде во всех алертах писать путь, например BingX → DEX → BingX … всегда
//! конкретно указывать, где именно сейчас застряла монета») — карточка сделки для шаблона алерта
//! (notify/alert_card.rs::DealCard) только из учёта сделки:
//! - монета: тикер и короткий адрес контракта BSC (если площадка его сообщила);
//! - путь: площадка покупки → площадки, где монета была по факту переводов (Deal.transfers: вывод и зачисление, в т.ч.
//!   перегоны) → где монета сейчас (Deal.at); пока сделка открыта и монета не дошла до площадки продажи плана — она
//!   «(план)»; возврат выручки начат — «→ <куда> (USDT)»; DEX — с кошельком сделки (Deal.dex_account);
//! - где сейчас: по шагу сделки — монета на площадке / в пути / у человека / монет нет и где USDT.
//!
//! Решение 432: «это DEX» — по именам площадок DEX от ядра (notify/human.rs is_dex), без зашитого id.
//! Логику не меняет — только то, что видит человек.
//! Кто вызывает: core/deal_text.rs, stuck.rs, manual.rs, manual_feed.rs (алерты), core/engine.rs (поиск карточки для
//! notify — install).
//! От чего зависит: deal.rs, cash_return_state.rs, notify/human.rs (имена площадок, количество, адрес),
//! notify/alert_card.rs (DealCard).
//! Настройки: нет.

use crate::notify::alert_card::DealCard;
use crate::notify::human as h;

use super::cash_return_state::{Label, UsdtReturn};
use super::deal::{Deal, Step};

/// Карточка сделки. Принимает: сделку. Возвращает: DealCard. Ошибок нет.
pub fn card(d: &Deal) -> DealCard {
    DealCard {
        coin: coin(d),
        path: path(d),
        now: now(d),
    }
}

/// «PIG (0x1234…abcd)» или тикер, если адреса нет; аудит Base/Ethereum: у монеты не сети по умолчанию — и сеть
/// («PIG (0x1234…abcd, base)»). Ошибок нет.
pub fn coin(d: &Deal) -> String {
    let a = &d.direction.asset;
    match (&a.contract, &a.chain) {
        (Some(c), Some(net)) => format!("{} ({}, {})", a.ticker, h::addr(&c.to_string()), net.0),
        (Some(c), None) => format!("{} ({})", a.ticker, h::addr(&c.to_string())),
        (None, Some(net)) => format!("{} ({})", a.ticker, net.0),
        (None, None) => a.ticker.clone(),
    }
}

/// Имя площадки для пути: DEX — с кошельком сделки. Принимает: сделку, id площадки. Ошибок нет.
fn place(d: &Deal, id: &str) -> String {
    // Решение 432: площадка DEX любой сети (notify/human.rs is_dex), а не одна зашитая «bsc_dex».
    match (&d.dex_account, h::is_dex(id)) {
        (Some(w), true) => format!("{} (кошелёк {w})", h::venue(id)),
        _ => h::venue(id),
    }
}

/// Путь сделки по факту учёта. Принимает: сделку. Возвращает: «BingX → DEX (кошелёк w2) → BingX (USDT)». Ошибок нет.
pub fn path(d: &Deal) -> String {
    let mut ids: Vec<&str> = vec![d.direction.buy_on.0.as_str()];
    let seq = d
        .transfers
        .iter()
        .map(|t| t.venue.0.as_str())
        .chain(std::iter::once(d.at.0.as_str()));
    for id in seq {
        if ids.last() != Some(&id) {
            ids.push(id);
        }
    }
    let mut out: Vec<String> = ids.iter().map(|id| place(d, id)).collect();
    let sell = &d.direction.sell_on.0;
    if d.is_open() && !ids.contains(&sell.as_str()) {
        out.push(format!("{} (план)", place(d, sell)));
    }
    if let Some(to) = d.usdt_return.as_ref().and_then(usdt_to) {
        out.push(format!("{} (USDT)", place(d, to)));
    }
    out.join(" → ")
}

/// Куда идёт возврат выручки USDT. Ошибок нет.
fn usdt_to(r: &UsdtReturn) -> Option<&str> {
    match r.label() {
        Label::Going { to, .. } | Label::Back { to, .. } | Label::Waits { to, .. } | Label::Swaps { to, .. } | Label::ByHand { to, .. } => Some(&to.0),
        Label::Lost { .. } => None,
    }
}

/// Где сейчас монета или деньги сделки. Принимает: сделку. Ошибок нет.
pub fn now(d: &Deal) -> String {
    let coins = format!(
        "{} {} на {}",
        h::qty(d.qty),
        d.direction.asset.ticker,
        place(d, &d.at.0)
    );
    match d.step {
        Step::Buying => format!("покупка на {}", place(d, &d.direction.buy_on.0)),
        Step::Transfer => format!("в пути: перевод {coins}"),
        Step::Selling | Step::Stuck | Step::WaitingHuman => format!("монета: {coins}"),
        Step::Halted if d.qty > rust_decimal::Decimal::ZERO => {
            format!("монета: {coins} (сделка остановлена)")
        }
        Step::TakenOver => format!("монеты у вас: {coins}"),
        Step::Halted | Step::Closed => format!("монет нет; {}", usdt_now(d)),
    }
}

/// Где выручка закрытой сделки (по состоянию возврата). Аудит Base/Ethereum: выручка — в монете площадки
/// (venue.quote_asset; у base_dex — USDC), поэтому «выручка», а не «USDT». Ошибок нет.
fn usdt_now(d: &Deal) -> String {
    let Some(part) = &d.usdt_return else {
        return format!("выручка — на {}", place(d, &d.at.0));
    };
    match part.label() {
        Label::Going { from, to, .. } => {
            // Решение 624: после перезапуска бот выясняет, дошёл ли вывод.
            let checking = d.usdt_accepted.iter().any(|a| a.checking && a.spot() == part.spot());
            let mark = if checking { " (проверяем после перезапуска)" } else { "" };
            format!("выручка в пути: {} → {}{mark}", place(d, &from.0), place(d, &to.0))
        }
        Label::Waits { from, to, .. } => format!(
            "выручка на {} — возврат на {} ждёт повтора",
            place(d, &from.0),
            place(d, &to.0)
        ),
        Label::Swaps { give, take, at, step, .. } => {
            format!("выручка на {} — обмен {give} → {take}: {}", place(d, &at.0), step.words())
        }
        Label::Back { to, .. } | Label::ByHand { to, .. } => {
            format!("выручка вернулась на {}", place(d, &to.0))
        }
        Label::Lost { at, .. } => {
            format!("выручка не вернулась — лежит на {}", place(d, &at.0))
        }
    }
}
