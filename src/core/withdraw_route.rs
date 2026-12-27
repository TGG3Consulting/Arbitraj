//! Файл: core/withdraw_route.rs
//! Что делает: решение 711 — биржа отказала в выводе из-за АДРЕСА получателя (код шлюза InvalidAddress: Bitget 40938 «адрес не
//! в адресной книге» и такие же у других бирж): закрывается один путь монеты «биржа-отправитель → получатель», а не монета и не
//! биржа. Живой случай 25.12.2026 (ARTX, Bitget → BingX): три покупки подряд за 8 с, каждая продана назад в минус.
//! - close — путь дописывается в тот же список монеты coin.entry_blocked_venues (запись «bitget>bingx»), причина — в
//!   coin.entry_blocked_note: сразу в памяти, в базу — фоном. Уже закрыт — ни записи, ни сообщения;
//! - listed — закрыт ли путь направления: читает withdraw_block::check (отсев, расчёт, предпроверка — до покупки).
//!
//! Условие меняет только человек (адрес вносится в кабинете биржи), поэтому срока нет: путь открывает он — «Открыть» на экране
//! «Монеты» или кнопка в Telegram, как у закрытой биржи (253). Другие получатели и направления монеты торгуются.
//! Кто вызывает: transfers.rs (отказ вывода монеты сделки), withdraw_block.rs (listed). От чего зависит: withdraw_block.rs (put),
//! coin_key.rs, trade_ops.rs, notify. Настройки: coin.entry_blocked_venues, coin.entry_blocked_note (пишет ядро, снимает человек).

use crate::core::types::{Asset, Direction, VenueId};
use crate::gateway::contract::VenueKind;
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::notify::human as h;
use crate::storage::journal::Level;

use super::engine::Core;

/// Предел данных кнопки Telegram, байт (Bot API, InlineKeyboardButton callback_data «1-64 bytes»).
const BUTTON_MAX: usize = 64;

/// Запись пути в списке. В id площадок знака «>» нет. Ошибок нет.
pub fn key(from: &VenueId, to: &VenueId) -> String {
    format!("{}>{}", from.0, to.0)
}

/// Закрыт ли путь направления. Принимает: список монеты, направление. Ошибок нет.
pub(super) fn listed(list: &[String], d: &Direction) -> bool {
    list.iter().any(|x| x.split_once('>') == Some((d.buy_on.0.as_str(), d.sell_on.0.as_str())))
}

/// Что делает: закрывает путь монеты после отказа по адресу (шапка). Принимает: ядро, ID сделки, монету ядра, (откуда, куда), ошибку
/// вывода. Ошибок нет: другой код или вывод из кошелька DEX — ничего; сбой записи — журнал и сообщение «закройте вручную».
pub async fn close(core: &Core, deal: &str, asset: &Asset, (from, to): (&VenueId, &VenueId), e: &GatewayError) {
    if e.code != ErrorCode::InvalidAddress || super::trade_ops::kind(core, from) == Ok(VenueKind::Dex) {
        return;
    }
    let route = key(from, to);
    let way = format!("{} → {}", h::venue(&from.0), h::venue(&to.0));
    let note = format!("Авто (решение 711): вывод {} {way} отклонён из-за адреса получателя — {} (сделка {deal})", asset.ticker, e.message);
    let text = match super::withdraw_block::put(core, asset, &route, &note) {
        Ok(false) => return,
        Ok(true) => format!(
            "{}: путь {way} закрыт — {note}. Внесите адрес в кабинете {} и нажмите «Открыть» на экране «Монеты»; остальные пути монеты работают",
            asset.ticker,
            h::venue(&from.0)
        ),
        Err(err) => format!("{}: {note}; закрыть путь {way} не удалось ({err}) — закройте вручную", asset.ticker),
    };
    let deps = &core.inner.deps;
    deps.log(Level::Warn, "core.withdraw_block", Some(&from.0), &text, None).await;
    // Слишком длинные данные Telegram не примет вместе со всем сообщением — тогда без кнопки: открыть можно на экране.
    let open = crate::notify::acts::e::open_entry(&route, &super::coin_key::scope_id(asset), &asset.ticker);
    let acts = if open.data.len() <= BUTTON_MAX { vec![open] } else { vec![] };
    deps.notify_acts("coin.withdraw_refused", Some(&from.0), &text, acts).await;
}
