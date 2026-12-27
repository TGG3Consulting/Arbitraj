//! Файл: core/withdraw_route.rs
//! Что делает: решение 711 — биржа отказала в выводе из-за АДРЕСА получателя (код шлюза InvalidAddress: Bitget 40938 «адрес не
//! в адресной книге» и такие же у других бирж): закрывается один путь монеты «биржа-отправитель → получатель», а не монета и не
//! биржа. Живой случай 25.12.2026 (ARTX, Bitget → BingX): три покупки подряд за 8 с, каждая продана назад в минус.
//! - refused — отказ получен: путь держится закрытым в памяти сразу, а решает фоновая задача, чтобы продажу монет назад ничто не
//!   ждало. Получатель — биржа: её адрес спрашивается заново (решение 411); сменился — отказ был о прежнем адресе, путь остаётся
//!   открыт; тот же или не прочитан — закрывается. Получатель — DEX: закрывается сразу;
//! - close — путь дописывается в тот же список монеты coin.entry_blocked_venues, причина — в coin.entry_blocked_note: сразу в памяти,
//!   в базу — фоном. Запись «bitget>bingx», у DEX — с кошельком «bitget>bsc_dex#<id>». Уже закрыт — ни записи, ни сообщения;
//! - blocked — закрыт ли путь направления: читает withdraw_block::check (отсев, расчёт, предпроверка — до покупки).
//!
//! Условие меняет только человек (адрес вносится в кабинете биржи), поэтому срока нет: путь открывает он — «Открыть» на экране
//! «Монеты» или кнопка в Telegram, как у закрытой биржи (253). Другие получатели, кошельки и направления монеты торгуются.
//! Кто вызывает: transfers.rs (refused — отказ вывода монеты сделки), withdraw_block.rs (blocked, listed). От чего зависит:
//! withdraw_block.rs (put), deposit_proof.rs (address), dex_account.rs, coin_key.rs, trade_ops.rs, notify.
//! Настройки: coin.entry_blocked_venues, coin.entry_blocked_note (пишет ядро, снимает человек).

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::core::types::{Asset, DexAccountId, Direction, VenueId};
use crate::gateway::contract::VenueKind;
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::notify::human as h;
use crate::storage::journal::Level;

use super::engine::Core;

/// Предел данных кнопки Telegram, байт (Bot API, InlineKeyboardButton callback_data «1-64 bytes»).
const BUTTON_MAX: usize = 64;

/// Адрес, который биржа не приняла, и запрос нынешнего (получатель — биржа).
pub struct Recheck {
    pub old: String,
    pub fresh: Pin<Box<dyn Future<Output = Result<String, GatewayError>> + Send>>,
}

/// Пути, по которым решение ещё не принято: (ядро, монета, запись пути).
static HELD: Mutex<Vec<(usize, String, String)>> = Mutex::new(Vec::new());
/// Сколько их: ноль — проверка направления замок не берёт.
static HELD_NOW: AtomicUsize = AtomicUsize::new(0);

fn held() -> MutexGuard<'static, Vec<(usize, String, String)>> {
    HELD.lock().unwrap_or_else(|p| p.into_inner())
}

/// Путь закрыт до решения; снимается в Drop.
struct Hold((usize, String, String));

impl Hold {
    fn new(core: &Core, asset: &Asset, route: &str) -> Self {
        let one = (Arc::as_ptr(&core.inner) as usize, super::coin_key::scope_id(asset), route.to_string());
        held().push(one.clone());
        HELD_NOW.fetch_add(1, Ordering::AcqRel);
        Self(one)
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut all = held();
        if let Some(i) = all.iter().position(|x| *x == self.0) {
            all.swap_remove(i);
            HELD_NOW.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

/// Запись пути в списке; `acc` — кошелёк, если он участвует. В id площадок знаков «>» и «#» нет. Ошибок нет.
pub fn key(from: &VenueId, to: &VenueId, acc: Option<&DexAccountId>) -> String {
    match acc {
        Some(a) => format!("{}>{}#{a}", from.0, to.0),
        None => format!("{}>{}", from.0, to.0),
    }
}

/// Закрыт ли путь направления записью списка. Кошелёк в записи есть, а у направления другой — открыт; кошелёк одного из них не
/// известен — закрыт. Ошибок нет.
pub(super) fn listed(core: &Core, list: &[String], d: &Direction) -> bool {
    list.iter().any(|x| {
        let Some((from, rest)) = x.split_once('>') else { return false };
        let (to, acc) = rest.split_once('#').map_or((rest, None), |(to, a)| (to, Some(a)));
        from == d.buy_on.0
            && to == d.sell_on.0
            && acc.is_none_or(|a| super::dex_account::of_direction_now(core, d).is_none_or(|now| now.0 == a))
    })
}

/// Решение по пути ещё принимается. Без таких путей — одно атомарное чтение. Ошибок нет.
pub(super) fn checking(core: &Core, d: &Direction, coin: &str) -> bool {
    if HELD_NOW.load(Ordering::Acquire) == 0 {
        return false;
    }
    let me = Arc::as_ptr(&core.inner) as usize;
    let mine: Vec<String> = held().iter().filter(|x| x.0 == me && x.1 == coin).map(|x| x.2.clone()).collect();
    listed(core, &mine, d)
}

/// О чём отказ: код адреса, вывод с биржи. Ошибок нет.
fn about_address(core: &Core, from: &VenueId, e: &GatewayError) -> bool {
    e.code == ErrorCode::InvalidAddress && super::trade_ops::kind(core, from) != Ok(VenueKind::Dex)
}

/// Что делает: отказ вывода монеты сделки (шапка). Не ждёт: путь закрыт к возврату, решение — своей задачей. Принимает: ядро, ID
/// сделки, монету ядра, (откуда, куда, кошелёк получателя-DEX), адрес для сверки (None — получатель не биржа), ошибку. Ошибок нет.
pub fn refused(
    core: &Core,
    deal: &str,
    asset: &Asset,
    (from, to, acc): (&VenueId, &VenueId, Option<&DexAccountId>),
    recheck: Option<Recheck>,
    e: &GatewayError,
) {
    if !about_address(core, from, e) {
        return;
    }
    let hold = Hold::new(core, asset, &key(from, to, acc));
    let (core, deal, asset, e) = (core.clone(), deal.to_string(), asset.clone(), e.clone());
    let (from, to, acc) = (from.clone(), to.clone(), acc.cloned());
    tokio::spawn(async move {
        if let Some(r) = recheck
            && r.fresh.await.is_ok_and(|now| now != r.old)
        {
            let text = format!(
                "{}: путь {} → {} не закрыт — адрес получателя с тех пор сменился, отказ был о прежнем (сделка {deal}, решение 711)",
                asset.ticker, from.0, to.0
            );
            core.inner.deps.log(Level::Info, "core.withdraw_block", Some(&from.0), &text, None).await;
        } else {
            close(&core, &deal, &asset, (&from, &to, acc.as_ref()), &e).await;
        }
        drop(hold);
    });
}

/// Что делает: закрывает путь монеты (шапка). Принимает: как refused. Ошибок нет: другой код или вывод из кошелька DEX — ничего; сбой
/// записи — журнал и сообщение «закройте вручную».
pub async fn close(
    core: &Core,
    deal: &str,
    asset: &Asset,
    (from, to, acc): (&VenueId, &VenueId, Option<&DexAccountId>),
    e: &GatewayError,
) {
    if !about_address(core, from, e) {
        return;
    }
    let route = key(from, to, acc);
    let wallet = acc.map_or(String::new(), |a| format!(" (кошелёк {a})"));
    let way = format!("{} → {}{wallet}", h::venue(&from.0), h::venue(&to.0));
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
    // Слишком длинные данные Telegram не примет вместе со всем сообщением, а точка в id кошелька сломала бы разбор кнопки
    // (press_event_coin.rs) — тогда без кнопки: открыть можно на экране.
    let open = crate::notify::acts::e::open_entry(&route, &super::coin_key::scope_id(asset), &asset.ticker);
    let acts = if open.data.len() <= BUTTON_MAX && !route.contains('.') { vec![open] } else { vec![] };
    deps.notify_acts("coin.withdraw_refused", Some(&from.0), &text, acts).await;
}
