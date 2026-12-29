//! Файл: core/feed_hold.rs
//! Что делает: решение 196 (Тигран, 06.11.2026) — биржу выключили (venue.enabled = нет), а по ней идут сделки: новых
//! сделок на площадке нет сразу (выключенная площадка выпадает из справочника направлений — rebuild.rs), но подписка
//! рынка держится до закрытия этих сделок. Идущей сделке нужен живой стакан площадки: худшая цена ордера
//! (trade_ops.rs), продажа на площадке получения (sell.rs), застрявшая (stuck.rs), «Перегон» (relay.rs), «Продать
//! сейчас». Раньше выключение сразу снимало подписку, и монета зависала («соединение молчит … — котировки нет»,
//! сделка RWA на bitget 06.11). Последняя такая сделка закрылась — следующая пересборка снимает подписку.
//! Сделка держит поток, пока открыта (Deal::is_open) или остановлена с монетами (Halted, qty > 0 — по ней жмут
//! «Продать сейчас»), и площадка — её покупка, продажа или место монет сейчас.
//! Решение 770: валюта пары сделки и подписанный возврат держат пару и тогда, когда валюту убрали из списка биржи (currencies).
//! Кто вызывает: core/subscribe.rs (sync — список выключенной площадки), core/quotes.rs и core/subscribe_pairs.rs (currencies, holders), core/feed_live.rs (on_disabled), core/ledger.rs
//! (on_saved); holds — core/net_hold.rs (решение 489: сеть выключенной площадки DEX).
//! От чего зависит: engine.rs, deal.rs, sub_state.rs, venue_ticker.rs (тикер площадки, решение 211).
//! Настройки: нет (venue.enabled — через вызывающих).

use crate::core::types::{Asset, Cash, Pair, VenueId};
use crate::storage::journal::Level;

use super::deal::{Deal, Step};
use super::engine::{Core, lk};
use super::subscribe_pairs::Want;

/// Держит ли сделка поток площадки. Решение 489: на этом же условии (и на идущем возврате USDT) сеть выключенной
/// площадки DEX держит core/net_hold.rs. Ошибок нет.
pub(super) fn holds(d: &Deal, venue: &VenueId) -> bool {
    let live = d.is_open() || (d.step == Step::Halted && !d.qty.is_zero());
    let on = &d.direction.buy_on == venue || &d.direction.sell_on == venue || &d.at == venue;
    live && on
}

/// Валюта пары сделки на площадке: сторона направления; третья площадка (монета перегнана) — основная, пока продажа на
/// ней идёт в основной (решение 770, пакет П7.2). Ошибок нет.
fn cash_on(d: &Deal, v: &VenueId) -> Cash {
    let x = &d.direction;
    if &x.sell_on == v {
        x.sell_cash.clone()
    } else if &x.buy_on == v {
        x.buy_cash.clone()
    } else {
        Cash::Base
    }
}

/// Сделки, которые держат поток площадки: (id, монета, валюта её пары там). Ошибок нет.
pub fn holders(core: &Core, venue: &VenueId) -> Vec<(String, Asset, Cash)> {
    let mut v: Vec<(String, Asset, Cash)> = lk(&core.inner.deals)
        .values()
        .filter(|d| holds(d, venue))
        .map(|d| (d.id.clone(), d.direction.asset.clone(), cash_on(d, venue)))
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

/// Другие валюты, которые биржа ещё держит: пары идущих сделок и подписанные возвраты, где она отправитель или биржа покупки, — пока не
/// вернулись. Решение 770: у биржи без списка валют их нет. Тикеры по алфавиту, без повторов. Ошибок нет.
pub fn currencies(core: &Core, venue: &VenueId) -> Vec<String> {
    let at = crate::settings::read::At { venue: Some(&venue.0), coin: None };
    let main = crate::settings::venue_quotes::base(&core.inner.deps.settings, at).unwrap_or_default();
    let mut out = std::collections::BTreeSet::new();
    for d in lk(&core.inner.deals).values() {
        if holds(d, venue)
            && let Cash::Named(t) = cash_on(d, venue)
        {
            out.insert(t.to_string());
        }
        let parts = super::cash_return_parts::all(d).into_iter().filter(|p| !p.finished());
        for p in parts.filter(|p| p.venue() == venue || &d.direction.buy_on == venue) {
            out.extend(p.cur().map(str::to_string));
        }
    }
    out.into_iter().filter(|t| *t != main).collect()
}

/// Подписка выключенной площадки: пусто — сделок нет (подписка снимается); есть сделки — текущая подписка и
/// монеты сделок (после перезапуска текущей нет — только монеты сделок). Решение 770: и возврат в другой валюте держит поток — пары между
/// деньгами биржи. Второе значение — держится ли поток. Ошибок нет.
pub fn want_disabled(core: &Core, venue: &VenueId) -> (Want, bool) {
    let deals = holders(core, venue);
    let had: Vec<Pair> = lk(&core.inner.subs).have(venue).map(|h| h.to_vec()).unwrap_or_default();
    if !super::quotes::loaded(core, venue).is_empty() {
        let held = !deals.is_empty() || !currencies(core, venue).is_empty();
        let want = if held { super::subscribe_pairs::held(core, venue, &had) } else { Want::default() };
        return (want, held);
    }
    if deals.is_empty() {
        return (Want::default(), false);
    }
    // Решение 211 (ревью В3): монета сделки — монета ядра; площадке — с её тикером (on_venue), как в subscribe::wanted.
    // Монеты сделок — первыми (второе ревью 211, п.8): при том же адресе остаётся монета сделки с текущим тикером
    // площадки, а не запись из прежней подписки (`have`), где тикер мог смениться.
    let mut out: Vec<Asset> = deals
        .into_iter()
        .map(|(_, a, _)| super::venue_ticker::on_venue(core, &a, venue))
        .collect();
    out.extend(had.iter().filter(|p| p.cash().is_base()).map(|p| p.asset().clone()));
    // Одна монета — один раз (Asset == по адресу; без адреса — по тикеру), первая встреченная остаётся: сортировка по
    // тикеру не ставит дубли рядом.
    let mut seen = std::collections::HashSet::new();
    out.retain(|a| seen.insert(a.clone()));
    out.sort_by(|a, b| a.ticker.cmp(&b.ticker));
    ((super::subscribe_pairs::base(out), vec![]), true)
}

/// Отмечает, держится ли поток выключенной площадки; на переходе — запись в журнал. Ошибок нет.
pub async fn mark(core: &Core, venue: &VenueId, held: bool) {
    if !lk(&core.inner.subs).hold(venue, held) {
        return;
    }
    let msg = if held {
        let ids: Vec<String> = holders(core, venue).into_iter().map(|(id, ..)| id).collect();
        if ids.is_empty() {
            let cur = currencies(core, venue).join(", ");
            format!("Биржа выключена: новых сделок нет; поток рынка держится до конца возвратов в валюте {cur} (решение 770)")
        } else {
            format!("Биржа выключена: новых сделок нет; поток рынка держится до закрытия сделок: {}", ids.join(", "))
        }
    } else {
        "Биржа выключена: сделки по ней закрыты — поток рынка снят".to_string()
    };
    core.inner
        .deps
        .log(Level::Info, "core.feed", Some(&venue.0), msg, None)
        .await;
}

/// Сделка сохранена (ledger.rs): больше не держит поток, а её площадка выключена и держит поток — толчок пересборки,
/// чтобы снять подписку сразу, а не на следующем случайном толчке. Ошибок нет.
pub fn on_saved(core: &Core, d: &Deal) {
    let venues = [&d.direction.buy_on, &d.direction.sell_on, &d.at];
    let held = {
        let subs = lk(&core.inner.subs);
        venues.iter().any(|v| subs.is_held(v) && !holds(d, v))
    };
    // Решение 770: сделка в другой валюте кончилась — её пара больше не держится, если валюту убрали из списка.
    let named = venues.iter().any(|v| !cash_on(d, v).is_base() && !holds(d, v));
    if held || named {
        core.request_rebuild();
    }
}

/// Выключение площадки (venue.enabled да → нет): сделок нет — запись «поток снят»; есть — пересборка оставит поток,
/// запись о нём делает mark из subscribe.rs. Ошибок нет.
pub async fn on_disabled(core: &Core, venue: &VenueId) {
    if holders(core, venue).is_empty() {
        core.inner
            .deps
            .log(
                Level::Info,
                "core.feed",
                Some(&venue.0),
                "Биржа выключена: идущих сделок нет — поток рынка снимается",
                None,
            )
            .await;
    }
}
