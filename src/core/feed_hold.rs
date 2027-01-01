//! Файл: core/feed_hold.rs
//! Что делает: решение 196 (Тигран, 06.11.2026) — биржу выключили (venue.enabled = нет), а по ней идут сделки: новых
//! сделок на площадке нет сразу (выключенная площадка выпадает из справочника направлений — rebuild.rs), но подписка
//! рынка держится до закрытия этих сделок. Идущей сделке нужен живой стакан площадки: худшая цена ордера
//! (trade_ops.rs), продажа на площадке получения (sell.rs), застрявшая (stuck.rs), «Перегон» (relay.rs), «Продать
//! сейчас». Раньше выключение сразу снимало подписку, и монета зависала («соединение молчит … — котировки нет»,
//! сделка RWA на bitget 06.11). Последняя такая сделка закрылась — следующая пересборка снимает подписку.
//! Сделка держит поток, пока открыта (Deal::is_open) или остановлена с монетами (Halted, qty > 0 — по ней жмут
//! «Продать сейчас»), и площадка — её покупка, продажа или место монет сейчас.
//! Решение 770: монета едет на третью биржу, чтобы продаться в паре не к основной валюте (DealCash.moved), — биржа и эта пара держатся с самого перевода, а не с прихода монет.
//! Решение 770: валюту держат пара сделки, незаконченный возврат (и без подписи валюты) и выручка, ждущая возврата группы, — и тогда,
//! когда её убрали из списка биржи (currencies, pairs). У сделки со снимком валют (Deal.cash) — ещё полученная выручка и валюты маршрута возврата: только сама валюта и её
//! пара обмена, пар монеты от них не прибавляется.
//! Кто вызывает: core/subscribe.rs (sync — список выключенной площадки), core/quotes.rs и core/subscribe_pairs.rs (currencies, pairs), core/feed_live.rs (on_disabled), core/ledger.rs
//! (on_saved); holds — core/net_hold.rs (решение 489: сеть выключенной площадки DEX).
//! От чего зависит: engine.rs, deal.rs, deal_group.rs, unsettled.rs, sub_state.rs, venue_ticker.rs (тикер площадки, решение 211).
//! Настройки: нет (venue.enabled — через вызывающих).

use crate::core::types::{Asset, Cash, Pair, VenueId};
use crate::storage::journal::Level;

use super::deal::{Deal, Step};
use super::deal_cash::{Back, DealCash, Goes};
use super::engine::{Core, lk};
use super::subscribe_pairs::Want;

/// Держит ли сделка поток площадки. Решение 489: на этом же условии (и на идущем возврате USDT) сеть выключенной
/// площадки DEX держит core/net_hold.rs. Ошибок нет.
pub(super) fn holds(d: &Deal, venue: &VenueId) -> bool {
    let live = d.is_open() || (d.step == Step::Halted && !d.qty.is_zero());
    let on = &d.direction.buy_on == venue || &d.direction.sell_on == venue || &d.at == venue;
    live && (on || (moved(d) == Some(venue) && d.transit_to.as_ref() == Some(venue)))
}

/// Третья биржа, на которой монету продадут не в основной паре. Ошибок нет.
fn moved(d: &Deal) -> Option<&VenueId> {
    d.cash.as_ref()?.moved.as_ref().map(|(v, _)| v)
}

/// Валюта пары сделки на площадке — та же, в которой она там продаст. Ошибок нет.
fn cash_on(d: &Deal, v: &VenueId) -> Cash {
    super::deal_cash::pair_at(d, v)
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

/// Другие валюты, которыми сделка занимает биржу: валюты её пар и денег (paid) и — у сделки со снимком валют, пока она или её возврат не закончены, — уже полученная выручка и
/// валюты маршрута возврата (route). Без них валюта, убранная из списка посреди сделки, потеряла бы адрес и пару обмена, и деньги домой не доехали бы. Ошибок нет.
fn money(d: &Deal, venue: &VenueId) -> Vec<String> {
    let mut out = paid(d, venue);
    if let Some(c) = d.cash.as_ref().filter(|_| super::unsettled::keep(d)) {
        // Выручка идущей сделки: у кончившейся её несут части возврата.
        if !matches!(d.step, Step::Closed | Step::TakenOver) {
            let here = |at: &VenueId| at == venue || &d.direction.buy_on == venue;
            out.extend(d.cash_parts.iter().filter(|p| !p.raw.is_zero() && here(&p.venue)).map(|p| p.quote.clone()));
        }
        route(d, c, venue, &mut out);
    }
    out
}

/// Валюты маршрута возврата на этой бирже: R — у отправителя и получателя, обе валюты каждого обмена — там, где он идёт. Возврат прямой или выключен — ничего. Ошибок нет.
fn route(d: &Deal, c: &DealCash, venue: &VenueId, out: &mut Vec<String>) {
    let plan = || c.back.as_ref().filter(|_| c.goes == Some(Goes::Route));
    let mut add = |from: &VenueId, b: &Back| {
        out.extend((from == venue || &d.direction.buy_on == venue).then(|| b.cur.clone()));
        let swaps = b.before.iter().chain(&b.after).filter(|x| &x.at == venue);
        out.extend(swaps.flat_map(|x| [x.give.clone(), x.take.clone()]));
    };
    if !matches!(d.step, Step::Closed | Step::TakenOver) {
        plan().into_iter().for_each(|b| add(&d.direction.sell_on, b));
        return;
    }
    for p in super::cash_return_parts::all(d).into_iter().filter(|p| !p.finished()) {
        let spot = p.spot();
        let own = c.ways.iter().find(|x| x.at == spot.at && x.no == spot.no).map(|x| &x.back);
        if let Some(b) = own.or_else(|| plan().filter(|_| spot.at == d.direction.sell_on)) {
            add(&spot.at, b);
        }
    }
}

/// Валюты пар и денег сделки на бирже (решение 770): пара идущей сделки; незаконченная часть возврата, где биржа — отправитель
/// или биржа покупки; выручка, которая ждёт общего возврата группы; суммы, ждущие K. Часть без подписи (валюта неясна) держит все валюты, в которых выручка
/// могла прийти. Одна валюта — пусто. Повторы возможны. По ним же держится пара монеты (pairs): выручка и маршрут монету не держат. Ошибок нет.
fn paid(d: &Deal, venue: &VenueId) -> Vec<String> {
    let named = |c: &Cash| if let Cash::Named(t) = c { Some(t.to_string()) } else { None };
    let mut out: Vec<String> = if holds(d, venue) { named(&cash_on(d, venue)).into_iter().collect() } else { vec![] };
    let mut owed = |from: &VenueId, cur: Option<&str>| {
        if from != venue && &d.direction.buy_on != venue {
            return;
        }
        match cur {
            Some(t) => out.push(t.to_string()),
            None => {
                let sold = d.sells.iter().filter(|r| &r.request.venue == from).filter_map(|r| named(&r.request.cash));
                out.extend(sold.chain(named(&cash_on(d, from))));
            }
        }
    };
    // Обмен валют держит обе: и отдаваемую, и получаемую (converting.rs holding).
    for p in super::cash_return_parts::all(d) {
        p.holding().into_iter().for_each(|m| owed(m.at, m.cur));
    }
    if let Some(g) = &d.group
        && let Some((from, _)) = &g.wait
    {
        owed(from, g.cur.as_deref());
    }
    // Сделка ждёт K: монет в ней нет, но без K этой валюты её итога не будет — валюта и её пара обмена держатся и после удаления списка.
    if let Some(c) = &d.cash {
        out.extend(d.cash_parts.iter().filter(|p| &p.venue == venue && !p.unpriced.is_zero()).map(|p| p.quote.clone()));
        out.extend((&d.direction.buy_on == venue && !c.unpriced.is_zero()).then(|| c.buy.clone()));
    }
    out
}

/// Другие валюты, которые биржа ещё держит, — по незаконченным сделкам (unsettled.rs), а не по всей истории: is_money зовётся на каждое событие
/// баланса (критик П3.2, О2). Тикеры по алфавиту, без повторов. Ошибок нет. Замки: unsettled (копия), затем deals — не вложенно.
pub fn currencies(core: &Core, venue: &VenueId) -> Vec<String> {
    let at = crate::settings::read::At { venue: Some(&venue.0), coin: None };
    let main = crate::settings::venue_quotes::base(&core.inner.deps.settings, at).unwrap_or_default();
    let ids = super::unsettled::ids(core);
    let deals = lk(&core.inner.deals);
    let all: std::collections::BTreeSet<String> = ids.iter().filter_map(|id| deals.get(id)).flat_map(|d| money(d, venue)).collect();
    all.into_iter().filter(|t| *t != main).collect()
}

/// Вернётся ли выручка кончившейся сделки сама: часть идёт или ждёт повтора, либо ждёт возврата группы. Все «не вернулись» — решает человек, и
/// место в каналах пара монеты до этого не занимает (критик П3.2, М8); валюта и пара обмена остаются (money). Ошибок нет.
fn coming(d: &Deal) -> bool {
    super::cash_return_parts::all(d).iter().any(|p| p.in_progress()) || d.group.as_ref().is_some_and(|g| g.wait.is_some())
}

/// Пары сделок на бирже (решение 770): идущих — любая; кончившихся в другой валюте — пока она не вернулась: пара монеты и пара обмена
/// уходят из подписки вместе, одной новой подпиской, а не двумя (критик П3.2, М2). По id сделки. Ошибок нет. Замки — как у currencies.
pub(super) fn pairs(core: &Core, venue: &VenueId) -> Vec<(Asset, Cash)> {
    let mut ids = super::unsettled::ids(core);
    ids.sort();
    let deals = lk(&core.inner.deals);
    let kept = |d: &&Deal| holds(d, venue) || (coming(d) && matches!(cash_on(d, venue), Cash::Named(t) if paid(d, venue).iter().any(|m| **m == *t)));
    ids.iter().filter_map(|id| deals.get(id)).filter(kept).map(|d| (d.direction.asset.clone(), cash_on(d, venue))).collect()
}

/// Сделка отпустила другую валюту, а подписка биржи её ещё держит: пора пересобрать (критик П3.2, М3). У сделки в одной валюте — сразу
/// «нет», без замков. Ошибок нет.
fn released(core: &Core, d: &Deal) -> bool {
    let parts = super::cash_return_parts::all(d);
    let from = d.group.as_ref().and_then(|g| g.wait.as_ref()).map(|w| &w.0);
    let mut venues = vec![&d.direction.buy_on, &d.direction.sell_on, &d.at];
    // Перегон не состоялся — его пару тоже пора отпустить.
    venues.extend(parts.iter().map(|p| p.venue()).chain(from).chain(moved(d)));
    let sold = d.sells.iter().any(|r| !r.request.cash.is_base());
    let signed = parts.iter().any(|p| p.cur().is_some()) || d.group.as_ref().is_some_and(|g| g.cur.is_some());
    let routed = d.cash.as_ref().is_some_and(|c| c.back.is_some() || !c.ways.is_empty());
    if !sold && !signed && !routed && venues.iter().all(|v| cash_on(d, v).is_base()) {
        return false;
    }
    venues.into_iter().filter(|v| money(d, v).is_empty()).any(|v| {
        let had: Vec<String> = lk(&core.inner.subs).loaded(v).to_vec();
        !had.is_empty() && {
            let now = super::quotes::loaded(core, v);
            had.iter().any(|t| !now.contains(t))
        }
    })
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
/// чтобы снять подписку сразу, а не на следующем случайном толчке. Решение 770: то же, когда сделка или её возврат отпустили валюту,
/// которой нет в списке биржи. Ошибок нет.
pub fn on_saved(core: &Core, d: &Deal) {
    let venues = [&d.direction.buy_on, &d.direction.sell_on, &d.at];
    let held = {
        let subs = lk(&core.inner.subs);
        venues.iter().any(|v| subs.is_held(v) && !holds(d, v))
    };
    if held || released(core, d) {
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
