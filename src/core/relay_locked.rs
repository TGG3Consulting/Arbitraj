//! Файл: core/relay_locked.rs
//! Что делает: решение 528 (решение судьи, живая BANK 20261215035441874BANK: перегон KuCoin → Gate отказан 115008
//! «69426.00633504 BANK are currently locked from withdrawal» при 65506.80 BANK сделки) — площадка, где лежит монета,
//! держит от вывода не меньше количества сделки (контракт withdraw_hold по монете сделки: у KuCoin — lockedAmount квоты
//! вывода) — перегона с неё нет (как после отказа вывода, решение 227), продажа здесь. Действует ТОЛЬКО при заданной
//! venue.withdraw_ready_wait_ms площадки, где лежит монета; не задана — без запроса, как раньше. Сбой запроса — как
//! раньше (перегон по прежним правилам; отказ вывода закроет решение 166/220).
//! Кто вызывает: core/relay.rs (до оценки перегона), core/manual_relay.rs (цели кнопки).
//! От чего зависит: шлюз (withdraw_hold), dex_account.rs, venue_ticker.rs, settings.
//! Настройки: venue.withdraw_ready_wait_ms [площадка] (существующая).

use rust_decimal::Decimal;

use crate::settings::read::At;

use super::deal::Deal;
use super::engine::Core;

/// Удержание вывода монеты сделки там, где она лежит, не меньше её количества. Принимает: ядро, сделку. Возвращает:
/// причину (для хронологии); None — настройка не задана, удержания меньше, сбой запроса. Ошибок нет.
pub fn locked<'a>(
    core: &'a Core,
    deal: &'a Deal,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send + 'a>> {
    // Будущее в куче, собирается вне кадра вызывающего (стек CI core_manual_sell_235).
    Box::pin(locked_in(core, deal))
}

/// Тело locked. Принимает и возвращает: как locked. Ошибок нет.
async fn locked_in(core: &Core, deal: &Deal) -> Option<String> {
    let at = At {
        venue: Some(&deal.at.0),
        coin: None,
    };
    core.inner
        .deps
        .settings
        .integer("venue.withdraw_ready_wait_ms", at)
        .ok()?;
    let acc = super::dex_account::of(core, deal).ok()?;
    let gw = core
        .inner
        .deps
        .gw
        .get_as(&deal.at, acc.as_ref())
        .await
        .ok()?;
    let on = super::venue_ticker::ticker_on(core, deal.held_asset(), &deal.at);
    let hold = gw.withdraw_hold(&on).await.ok()?;
    held(&hold, &on, deal.qty)
}

/// Удержано по монете не меньше количества (чистая функция). Принимает: удержания площадки, тикер, количество.
/// Возвращает: причину; None — меньше. Ошибок нет.
pub fn held(hold: &crate::core::types::WithdrawHold, ticker: &str, qty: Decimal) -> Option<String> {
    let items: Vec<_> = hold.items.iter().filter(|i| i.asset == ticker).collect();
    let sum: Decimal = items.iter().map(|i| i.amount).sum();
    (sum >= qty && sum > Decimal::ZERO).then(|| {
        let why: Vec<&str> = items.iter().map(|i| i.reason.as_str()).collect();
        format!(
            "площадка держит от вывода {sum} {ticker} ≥ {qty} сделки ({}) — перегон с неё не делаем (решение 528)",
            why.join("; ")
        )
    })
}
