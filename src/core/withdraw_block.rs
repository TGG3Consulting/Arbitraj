//! Файл: core/withdraw_block.rs
//! Что делает: решение 253, п. (г) — отказ вывода запоминается по паре «монета + биржа», а не только в сделке
//! (withdraw_refused.rs). Живой случай (Тигран 10.11): CYBER ×11 — после каждого отказа вывода с Binance следующая
//! сделка по монете шла тем же путём. Теперь: вывод сделки или перегона с биржи окончательно отказан (код из
//! withdraw_refused::refusal — WithdrawRejected / InvalidAddress / WithdrawLocked; повторы решения 166 уже сделаны в
//! transfers.rs) — биржа дописывается в coin.entry_blocked_venues монеты, причина — в coin.entry_blocked_note; журнал
//! core.withdraw_block и уведомление coin.withdraw_refused. Новые входы по монете с покупкой на этой бирже не
//! начинаются (check — в core/profit.rs до расчёта, как делистинг); прочие направления монеты — без изменений; идущие
//! сделки не трогаются. Снимает человек на экране «Монеты» (ui/src/components/WithdrawBlocked.svelte) — обе настройки
//! очищаются. Отказ вывода с DEX (откат перевода из кошелька) — не отказ площадки, не записывается (как mark_at).
//! Дополнение (Тигран 10.11): отказ из-за АККАУНТА, а не монеты — код InvalidAddress адаптера (адрес получателя не в
//! белом списке / адресной книге, по официальной таблице ошибок биржи: Binance −4007/−4012/−4033…−4036, Bybit
//! 131083/131093/131066/131098, OKX 58207 и другие коды InvalidAddress адаптера, Gate ADDRESS_NOT_USED) — монету НЕ закрывает: алерт
//! venue.account_problem «проблема в аккаунте <биржа>: <причина> — исправьте». У бирж без такого кода — как раньше.
//! Дополнение t82 (Тигран 10.11): так же — код AccountRestricted адаптера (вход, 2FA, пароль, верификация, блокировка
//! или лимит вывода аккаунта — по официальной таблице ошибок биржи, venues/<биржа>/errors.rs); причина человеческим
//! языком — notify/reason_codes_account.rs.
//! Дополнение t85 (Тигран 11.11): исчерпан лимит вывода аккаунта, который сбрасывается сам (WithdrawLimit) — монету НЕ
//! закрывает и алерта «проблема в аккаунте» не шлёт: площадка уже на паузе с алертом venue.withdraw_limit
//! (core/withdraw_limit_pause.rs из rules_apply.rs). Алерт venue.account_problem уходит и в чат «Аккаунты»
//! (notify.accounts_chat), если он задан (notify/routes.rs).
//! Решение 685: пока биржа держит вывод нашего аккаунта закрытым (withdraw_closed.rs left), check не пускает сделки с покупкой на ней: из
//! неё пришлось бы сразу выводить. Продажа на этой бирже не задета, монета и настройки — тоже; срок вышел — снова можно.
//! Решение 711: отказ из-за адреса закрывает один путь «биржа → получатель» (withdraw_route.rs), монета и другие пути открыты.
//! Решение 355: закрытие входов — сразу в памяти настроек (Store::mark_now, список бирж — из текущего под замком),
//! в базу — фоном; журнал и уведомление — очереди.
//! Кто вызывает: core/executor.rs, core/relay.rs, core/manual_relay.rs (после отказа вывода), core/profit.rs (check), withdraw_route.rs (put).
//! От чего зависит: withdraw_refused.rs (refusal), op_error.rs, trade_ops.rs (вид площадки), settings, deps.rs.
//! Настройки: coin.entry_blocked_venues, coin.entry_blocked_note (по монете — по адресу, решение 211; пишет ядро,
//! снимает человек).

use serde_json::Value;

use crate::core::types::{Asset, Direction, VenueId};
use crate::gateway::contract::VenueKind;
use crate::gateway::errors::ErrorCode;
use crate::settings::read::At;
use crate::storage::journal::Level;

use super::engine::Core;
use super::op_error::OpError;

/// Список бирж, с которых входы по монете закрыты.
pub const VENUES: &str = "coin.entry_blocked_venues";
/// Причина закрытия (последний отказ).
pub const NOTE: &str = "coin.entry_blocked_note";
/// Кто меняет настройку (журнал изменений настроек).
const AUTHOR: &str = "ядро: вывод отклонён (решение 253)";

/// Что делает: проверка до расчёта — входы по монете с биржи покупки направления не закрыты. Принимает: ядро,
/// направление. Ошибки: текст причины отказа («входы с binance закрыты: …»).
pub fn check(core: &Core, d: &Direction) -> Result<(), String> {
    // Решение 685: текст без времени — отказ повторяется на каждом расчёте, журнал не должен расти.
    if super::withdraw_closed::left(core, &d.buy_on).is_some() {
        return Err(format!("вывод с {} временно закрыт биржей по частоте запросов — покупок на ней пока нет (решение 685)", d.buy_on.0));
    }
    let coin = super::coin_key::scope_id(&d.asset);
    if super::withdraw_route::checking(core, d, &coin) {
        return Err(format!("{}: вывод {} → {} отклонён из-за адреса — путь закрыт, адрес сверяется (решение 711)", d.asset.ticker, d.buy_on.0, d.sell_on.0));
    }
    let s = &core.inner.deps.settings;
    // Решение 670: одно чтение вместо двух и больше, когда у монеты списка нет, — почти всегда.
    if !crate::settings::closed_channels::marked(s, VENUES, &coin) {
        return Ok(());
    }
    let at = At {
        venue: None,
        coin: Some(&coin),
    };
    let list = s.list(VENUES, at).unwrap_or_default();
    let note = || s.text(NOTE, at).unwrap_or_default();
    // Решение 711: закрыт один путь — адрес этого получателя биржа не приняла.
    if super::withdraw_route::listed(core, &list, d) {
        return Err(format!(
            "{}: путь {} → {} закрыт — биржа не выводит на этот адрес ({VENUES}; снять — экран «Монеты»): {}",
            d.asset.ticker, d.buy_on.0, d.sell_on.0, note()
        ));
    }
    if !list.contains(&d.buy_on.0) {
        return Ok(());
    }
    let note = note();
    Err(format!(
        "{}: входы с {} закрыты после отказа вывода ({VENUES}; снять — экран «Монеты»): {note}",
        d.asset.ticker, d.buy_on.0
    ))
}

/// Что делает: окончательный отказ вывода с биржи — закрыть входы монеты с неё (см. шапку). Принимает: ядро, id сделки,
/// монету (ядра), биржу вывода, ошибку. Ошибок нет: сбой записи — журнал и уведомление «внесите вручную».
pub async fn close(core: &Core, deal: &str, asset: &Asset, from: &VenueId, e: &OpError) {
    if !super::withdraw_refused::refusal(e.code) {
        return;
    }
    if super::trade_ops::kind(core, from).ok() == Some(VenueKind::Dex) {
        return;
    }
    // Дополнение t85: лимит вывода — монета ни при чём; пауза и алерт — withdraw_limit_pause.rs.
    if e.code == Some(ErrorCode::WithdrawLimit) {
        return;
    }
    // Дополнение (Тигран 10.11): отказ из-за аккаунта (адрес получателя: белый список, адресная книга — у адаптера код
    // InvalidAddress; состояние аккаунта — AccountRestricted, дополнение t82; оба — по официальной таблице ошибок
    // биржи) монету не закрывает — алерт «проблема в аккаунте».
    if matches!(
        e.code,
        Some(ErrorCode::InvalidAddress | ErrorCode::AccountRestricted)
    ) {
        return account(core, deal, asset, from, e).await;
    }
    let note = format!(
        "Авто (решение 253): вывод {} с {} отклонён после повторов — {e} (сделка {deal})",
        asset.ticker, from.0
    );
    // Решение 355 (ревью t158 Б1): входы закрываются сразу — в памяти настроек, до следующего шага сделки (новый вход
    // и новый вывод с этой биржи уже видят отметку, withdraw_block::check); в базу — своей задачей хранилища. Список
    // бирж считается из текущего под замком памяти настроек (Store::mark_now) — два отказа одновременно не теряют
    // друг друга.
    let deps = &core.inner.deps;
    let (ticker, from) = (&asset.ticker, &from.0);
    let set = put(core, asset, from, &note);
    let text = match set {
        Ok(_) => format!("{ticker}: новые входы с {from} закрыты — {note}. Снять — экран «Монеты»"),
        Err(err) => {
            format!(
                "{ticker}: {note}; закрыть входы с {from} не удалось ({err}) — закройте вручную"
            )
        }
    };
    deps.log(Level::Warn, "core.withdraw_block", Some(from), &text, None)
        .await;
    // Решение 408 (исключение из решения 157): «Открыть вход монеты» на тревоге (e:oe → «Да/Нет» → OpenCoinEntry).
    let coin = super::coin_key::scope_id(asset);
    let acts = vec![crate::notify::acts::e::open_entry(from, &coin, ticker)];
    deps.notify_acts("coin.withdraw_refused", Some(from), &text, acts)
        .await;
}

/// Что делает: запись в список закрытых входов монеты (биржа или путь «откуда>куда», withdraw_route.rs) и причина — сразу в памяти
/// настроек. Возвращает: true — записи не было. Ошибки: текст хранилища.
pub(super) fn put(core: &Core, asset: &Asset, entry: &str, note: &str) -> Result<bool, crate::settings::store::SetError> {
    let s = &core.inner.deps.settings;
    let scope = super::blacklist::coin_scope(asset);
    let venue = Value::String(entry.to_string());
    let mut fresh = false;
    s.mark_now(NOTE, scope.clone(), |_| Some(Value::String(note.to_string())), AUTHOR)?;
    s.mark_now(
        VENUES,
        scope,
        |cur| {
            let mut list: Vec<Value> = cur.and_then(Value::as_array).cloned().unwrap_or_default();
            if !list.contains(&venue) {
                list.push(venue);
                fresh = true;
            }
            Some(Value::Array(list))
        },
        AUTHOR,
    )?;
    Ok(fresh)
}

/// Что делает: отказ вывода из-за аккаунта (InvalidAddress — адрес; AccountRestricted — состояние аккаунта) — журнал
/// core.withdraw_block и алерт venue.account_problem шаблоном решения 251 (notify/human_msg.rs): «Проблема в аккаунте
/// <биржа>: <причина> — исправьте». Монета не закрывается. Принимает: ядро, id сделки, монету, биржу, ошибку. Ошибок нет.
async fn account(core: &Core, deal: &str, asset: &Asset, from: &VenueId, e: &OpError) {
    let deps = &core.inner.deps;
    let venue = crate::notify::human::venue(&from.0);
    let todo = if e.code == Some(ErrorCode::AccountRestricted) {
        format!(
            "исправьте в аккаунте {venue} то, что названо в причине (вход, 2FA, пароль, верификация, лимит)"
        )
    } else {
        format!(
            "исправьте в аккаунте {venue}: проверьте разрешение вывода на адрес получателя для этой монеты и сети"
        )
    };
    let text = crate::notify::human_msg::Msg::event("venue.account_problem")
        .line(format!(
            "Проблема в аккаунте {venue}: вывод {} отклонён",
            asset.ticker
        ))
        .reason(&e.to_string())
        .bot("монету не закрывает (дело не в монете); при отказе из-за адреса закрывает только этот путь; сделка — как при отказе вывода")
        .todo(todo)
        .id(deal)
        .render();
    let log = format!(
        "{deal}: проблема в аккаунте {}: {e} — монета {} не закрыта",
        from.0, asset.ticker
    );
    deps.log(
        Level::Warn,
        "core.withdraw_block",
        Some(&from.0),
        &log,
        None,
    )
    .await;
    // Дополнение t85: и в чат роли «Аккаунты», если он задан (notify/routes.rs).
    deps.notify_tagged(
        "venue.account_problem",
        Some(&from.0),
        &text,
        crate::notify::routes::Tag::Plain,
    )
    .await;
}
