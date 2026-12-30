//! Файл: core/credit_event.rs
//! Что делает: сверка события изменения баланса (MarketEvent::Balance) с ожидаемыми зачислениями (решение 76):
//! - своё (own) — ничего;
//! - поступление (Deposit) — по получателю, монете и сумме (credit_match.rs, допуск transfer.credit_amount_tolerance_pct);
//!   событие с хешем подходит только к ожиданию без хеша отправителя или с тем же хешем (тот же хеш — в первую очередь);
//!   ровно одно ожидание — событие прикреплено и будит перевод (закрывает ли — credit_watch.rs); несколько — решает
//!   опрос;
//! - вывод (Withdraw) с площадки, откуда сейчас идёт перевод этой монеты, — свой;
//! - иначе — «внешнее изменение баланса» без привязки к сделке (ручной ввод и вывод): журнал core.balance_external;
//!   уведомление balance.external — если изменение не меньше transfer.external_notify_min_usd (пыль — только журнал);
//! - решение 151: у перевода сделки на DEX подошедшее поступление может сразу засчитаться зачислением по блокчейну
//!   (credit_chain.rs; transfer.credit_by_chain);
//! - решение 394 (докупка, exec.top_up = да): поступление без хеша при двух и более ожиданиях этой монеты у получателя
//!   ничего не закрывает — будит опрос по хешу.
//!
//! - решение 525: выбор по диапазону прихода (credit_range.rs); блокатор — неизвестный диапазон; поступление с хешем
//!   без доказанного хозяина (несколько кандидатов или ни одного при ожиданиях без хеша) ждёт хеш отправителя в
//!   credit_park.rs до transfer.max_time_s (не задана — как раньше); повтор поступления — пропускается.
//! - решение 736: монета так и не определена — все ожидания этого тикера сразу проверяют статус по хешу (credit_bare.rs look).
//! - решение 715: событие без сети и хеша у монеты нескольких сетей — монета единственного точного ожидания (credit_bare.rs).
//!
//! Кто вызывает: tick.rs (Touched::Balance), transfers.rs (событие с чужим хешем — external).
//! От чего зависит: credit_watch.rs (ожидания), credit_match.rs, convert.rs (цена), settings, deps.rs (журнал).
//! Настройки: transfer.credit_amount_tolerance_pct, transfer.credit_by_event, transfer.credit_by_chain (по площадке
//! события и монете), transfer.external_notify_min_usd (вся система), venue.quote_asset, exec.top_up (coin_ride.rs).

use rust_decimal::Decimal;

use crate::core::types::{BalanceChange, BalanceKind, VenueId};
use crate::gateway::contract::VenueKind;
use crate::settings::read::At;
use crate::settings::venue_quotes;
use crate::storage::journal::Level;

use super::credit_chain::Verdict;
use super::credit_match::Pick;
use super::credit_range::Range;
use super::credit_watch::{State, lock, norm, same_asset};
use super::engine::{Core, rd};

/// Событие изменения баланса от адаптера. Ошибок нет: итог — в журнал.
pub async fn on_change(core: &Core, mut b: BalanceChange) {
    super::withdraw_recovery::wake(core, &b);
    // Решение 528: поступление котируемой монеты биржи — снять паузу «ждёт пополнения» (route_funds.rs); решение 770: любой валюты списка —
    // паузу этой валюты.
    if b.delta > Decimal::ZERO {
        let at = At {
            venue: Some(&b.venue.0),
            coin: None,
        };
        let s = &core.inner.deps.settings;
        if let (Ok(main), Ok(all)) = (venue_quotes::base(s, at), venue_quotes::list(s, at)) {
            super::route_funds::on_balance(&b.venue, &b.asset.ticker, b.delta, &all, &main);
            super::free_cash::forget(core, &b.venue, &b.asset.ticker);
        }
        core.inner.swaps.money(&b.venue, &b.asset.ticker);
    }
    if b.venue.0 == "bingx" && b.delta.is_zero() {
        return;
    }
    // Сеть и контракт, добавленные справочником ниже, не были сообщены биржей.
    let bare_ticker = (b.kind == BalanceKind::Deposit
        && b.tx_hash.is_none()
        && b.asset.contract.is_none()
        && b.asset.chain.is_none()
        && b.account.is_none())
    .then(|| b.asset.ticker.clone());
    // Решение 211: монета события — тикер площадки; в монету ядра (адрес, показное имя) — до сверки с ожиданиями.
    // Настройки монеты — по адресу (не нашёлся адрес — тикер, как раньше).
    // У CEX событие может содержать только локальный тикер и хеш. Даже
    // если тикер есть в нескольких сетях, совпадение с известным выводом
    // позволяет восстановить сеть без ожидания следующего REST-опроса.
    let from_hash =
        if b.kind == BalanceKind::Deposit && b.account.is_none() && b.asset.contract.is_none() {
            b.tx_hash.as_deref().and_then(|hash| {
                let hash = norm(hash);
                if hash.is_empty() {
                    return None;
                }
                let st = lock(core);
                let mut assets = st
                    .list
                    .values()
                    .filter(|e| {
                        e.to == b.venue
                            && e.tx.as_ref() == Some(&hash)
                            && e.recipient_ticker.eq_ignore_ascii_case(&b.asset.ticker)
                            && b.asset
                                .chain
                                .as_ref()
                                .is_none_or(|c| e.asset.chain.as_ref() == Some(c))
                    })
                    .map(|e| &e.asset);
                let first = assets.next()?;
                assets.all(|a| a == first).then(|| first.clone())
            })
        } else {
            None
        };
    b.asset = from_hash.unwrap_or_else(|| super::venue_ticker::asset_back(core, &b.venue, b.asset));
    // Решение 715: тикер в нескольких сетях — монета единственного ожидания, если сумма совпала точно (credit_bare.rs).
    if b.asset.contract.is_none()
        && let Some(t) = &bare_ticker
        && let Some(a) = super::credit_bare::sole(&lock(core), &b, t)
    {
        b.asset = a;
    }
    // Решение 736: монета не определена (два возврата сразу, сумма другая) — ждущие этот тикер переводы сразу смотрят статус по хешу.
    if b.asset.contract.is_none()
        && let Some(t) = &bare_ticker
    {
        super::credit_bare::look(&lock(core), &b, t);
    }
    // Решение 522: будит ожидание видимости депозита этой монеты (credit_visible_wake.rs; нет ждущих — ничего).
    super::credit_visible_wake::wake(core, &b);
    let coin = super::coin_key::scope_id(&b.asset);
    let at = At {
        venue: Some(&b.venue.0),
        coin: Some(&coin),
    };
    let s = &core.inner.deps.settings;
    let tol = s.decimal("transfer.credit_amount_tolerance_pct", at);
    let close = s.flag("transfer.credit_by_event", at).unwrap_or(false);
    // Решение 151: зачисление перевода сделки на DEX по приходу в блокчейне (credit_chain.rs).
    let chain = s.flag("transfer.credit_by_chain", at).unwrap_or(false);
    // Решение 394 (ревью t179, Б2; записка 269, п. 8): при докупке две сделки одной монеты могут ждать зачисления на
    // одном получателе — событие без хеша тогда ожидание не закрывает (решает опрос по хешу). Выключено — как раньше.
    let strict = super::coin_ride::top_up_on(core);
    // Решение 525: срок ожидания хеша отправителя для поступлений без доказанного хозяина (credit_park.rs).
    let ttl = super::credit_park::ttl(core, &b.venue, &b.asset).ok();
    let note = {
        let mut st = lock(core);
        // Решение 575 (факт 6, SHOPINX 11.12): «площадка присылает поступления» — только своё событие Deposit (не own,
        // приход), а не любое (ORDER/ASSET_TRANSFER BingX давали ложную тревогу credit_mismatch).
        if !b.own && b.kind == BalanceKind::Deposit && b.delta > Decimal::ZERO {
            st.seen.insert(b.venue.clone());
        }
        if b.own {
            return;
        }
        match b.kind {
            BalanceKind::Deposit if b.delta > Decimal::ZERO => match &tol {
                Ok(tol) => bare_ticker
                    .as_deref()
                    .and_then(|ticker| ambiguous_currency(&st, &b, ticker))
                    .or_else(|| deposit(&mut st, &b, *tol, (close, chain), strict, ttl)),
                Err(e) => Some(format!("не сверено с переводами: {}", e.message)),
            },
            BalanceKind::Withdraw if b.delta < Decimal::ZERO => {
                let ours = st.list.values().any(|e| {
                    e.from == b.venue && same_asset(&e.asset, &b.asset) && e.same_wallet(&b)
                });
                if ours {
                    return;
                }
                None
            }
            _ => None,
        }
    };
    // Решение 525 (ревью п. 5): этап «ждём хеш отправителя, кандидатов K» — в хронологию ждущих сделок (интерфейс).
    stage_waiting(core, &b);
    match note {
        None => external(core, &b).await,
        Some(t) => {
            let text = format!("{}: {t}", super::credit_text::what(&b));
            core.inner
                .deps
                .log(
                    Level::Info,
                    "core.credit_event",
                    Some(&b.venue.0),
                    text,
                    None,
                )
                .await
        }
    }
}

/// Баланс одной биржевой валюты общий для её сетей. Если билеты соответствуют разным
/// контрактам или сетям, запись без хеша не определяет перевод даже при совпадении сумм.
fn ambiguous_currency(st: &State, b: &BalanceChange, ticker: &str) -> Option<String> {
    let same = || {
        st.list
            .values()
            .filter(|e| e.to == b.venue && e.recipient_ticker.eq_ignore_ascii_case(ticker))
    };
    let first = same().next()?;
    if same()
        .all(|e| e.asset.contract == first.asset.contract && e.asset.chain == first.asset.chain)
    {
        return None;
    }
    for e in same() {
        e.wake.notify_one();
    }
    Some(format!(
        "{ticker}: ожидаются переводы разных сетей или контрактов, в событии указан только тикер — проверяем статус по хешу"
    ))
}

/// Поступление: ищет ожидание (credit_match.rs). Ровно одно — прикрепляет событие и будит перевод; у перевода сделки
/// на DEX — ещё и проверка зачисления по блокчейну (решение 151, credit_chain.rs). Решение 394 (`strict`, докупка
/// включена): событие без хеша при двух и более ожиданиях этой монеты у получателя ни к одному не прикрепляется — только
/// будит их опрос по хешу (сделка продаёт ровно своё зачисление, п. 8 записки 269). Принимает: состояние, событие,
/// допуск, (закрывает ли событие, включено ли зачисление по блокчейну), strict. Возвращает: запись в журнал; None — не
/// наше. Ошибок нет.
fn deposit(
    st: &mut State,
    b: &BalanceChange,
    tol: Decimal,
    (close, chain): (bool, bool),
    strict: bool,
    ttl: Option<std::time::Duration>,
) -> Option<String> {
    let hash = b.tx_hash.as_deref().map(norm);
    // Решение 525 (Б3): повтор того же поступления (WS и квитанции; ключ — credit_park::same_event) — без external.
    if hash.is_some() && super::credit_park::seen(st, b) {
        return Some("повтор уже учтённого поступления — пропущено (решение 525)".into());
    }
    if strict && hash.is_none() {
        let same: Vec<u64> = st
            .list
            .iter()
            .filter(|(_, e)| e.to == b.venue && same_asset(&e.asset, &b.asset))
            .filter(|(_, e)| e.same_wallet(b))
            .map(|(id, _)| *id)
            .collect();
        if same.len() > 1 {
            for id in &same {
                if let Some(e) = st.list.get(id) {
                    e.wake.notify_one();
                }
            }
            return Some(format!(
                "без хеша, ожиданий этой монеты у получателя {} — по событию не закрываем, решает опрос по хешу (решение 394)",
                same.len()
            ));
        }
    }
    let mut open: Vec<(u64, Range, bool)> = st
        .list
        .iter()
        .filter(|(_, e)| e.to == b.venue && same_asset(&e.asset, &b.asset))
        // Решение 132: поступление на другой кошелёк DEX — не этого перевода.
        .filter(|(_, e)| e.same_wallet(b))
        // Уже есть своё событие — ожидание занято.
        .filter(|(_, e)| !e.hits.iter().any(|(h, _)| e.ours(h)) && e.chain_hit.is_none())
        .filter(|(_, e)| match (&hash, &e.tx) {
            (Some(h), Some(tx)) => h == tx,
            _ => true,
        })
        .map(|(id, e)| (*id, range_of(e, tol), hash.is_some() && e.tx == hash))
        .collect();
    // Тот же хеш, что у вывода, — в первую очередь.
    let same = open.iter().any(|(_, _, same)| *same);
    if same {
        open.retain(|(_, _, same)| *same);
    }
    // Решение 525: выбор по диапазонам (credit_range.rs); блокатор (вывод без ожидания) — неизвестный диапазон.
    let mut ranges: Vec<Range> = open.iter().map(|(_, r, _)| *r).collect();
    let blocked = if same {
        0
    } else {
        super::credit_park::blockers(st, b)
    };
    ranges.extend(std::iter::repeat_n(Range::Unknown, blocked));
    // Решение 525: поступление с хешем без доказанного хозяина ждёт хеш отправителя (credit_park.rs) до срока.
    let wait = |st: &mut State, what: String| match (ttl, hash.is_some()) {
        (Some(t), true) => {
            super::credit_park::park(st, b, close, t);
            Some(format!("{what}: ждём хеш отправителя (решение 525)"))
        }
        _ => None,
    };
    match super::credit_range::pick_range(&ranges, b.delta) {
        Pick::None => {
            let unhashed = st.list.values().any(|e| {
                e.to == b.venue
                    && same_asset(&e.asset, &b.asset)
                    && e.same_wallet(b)
                    && e.tx.is_none()
            });
            if unhashed || blocked > 0 {
                wait(
                    st,
                    "не подходит ни к одному ожиданию, но хеш вывода у части ещё не известен"
                        .into(),
                )
            } else {
                None
            }
        }
        Pick::Many(n) => {
            let what = format!("по блокчейну не засчитано: кандидатов {n}");
            wait(st, what).or(Some(format!(
                "подходит к {n} ожидаемым зачислениям — по событию не закрываем, решает опрос статуса"
            )))
        }
        Pick::One(i) => {
            let verdict = super::credit_chain::accept(st, open[i].0, b, tol, chain);
            let e = st.list.get_mut(&open[i].0)?;
            e.hits.push((b.clone(), close));
            e.wake.notify_one();
            let how = match verdict {
                Verdict::Taken => {
                    "зачисление по блокчейну, не дожидаясь хеша от отправителя (решение 151)"
                        .to_string()
                }
                Verdict::No(why) => {
                    format!("по блокчейну не засчитано — {why}; ждём хеш от отправителя")
                }
                Verdict::Off => how_76(close, hash.is_some(), e.tx.is_some()).to_string(),
            };
            Some(format!("{}: ожидалось {} — {how}", e.deal, e.amount))
        }
    }
}

/// Решение 525 (ревью п. 5): поступление ждёт хеш (credit_park.rs) — строка «приход Q (хеш), кандидатов K — ждём хеш
/// отправителя» в хронологию каждой сделки, чьё ожидание без хеша на этом кошельке этой монеты (отдельной задачей).
/// Ошибок нет.
fn stage_waiting(core: &Core, b: &BalanceChange) {
    let deals: Vec<String> = {
        let st = lock(core);
        if !st
            .parked
            .iter()
            .any(|p| super::credit_park::same_event(&p.b, b))
        {
            return;
        }
        st.list
            .values()
            .filter(|e| e.to == b.venue && same_asset(&e.asset, &b.asset) && e.same_wallet(b))
            .filter(|e| e.tx.is_none() && e.chain_hit.is_none())
            .map(|e| e.deal.clone())
            .collect()
    };
    let text = format!(
        "Приход {} {} (хеш {}): кандидатов {} — ждём хеш вывода от отправителя (решение 525)",
        b.delta,
        b.asset.ticker,
        b.tx_hash.as_deref().unwrap_or_default(),
        deals.len()
    );
    for d in deals {
        let (c, t) = (core.clone(), text.clone());
        tokio::spawn(async move { super::credit_cross_report::deal_note(&c, &d, &t).await });
    }
}

/// Диапазон ожидания для выбора (решение 525): у перевода, засчитываемого по блокчейну, — доказуемый диапазон, иначе
/// точка ± допуск. Ошибок нет.
fn range_of(e: &super::credit_watch::Expect, tol: Decimal) -> Range {
    match (e.range, e.chain_since) {
        (Some(r), Some(_)) => r,
        _ => super::credit_range::point(e.amount, tol),
    }
}

/// Итог сверки по решению 76 для журнала. Принимает: закрывает ли событие, есть ли хеш у события, известен ли хеш
/// отправителя. Ошибок нет.
fn how_76(close: bool, hash: bool, tx: bool) -> &'static str {
    match (close, hash, tx) {
        (false, ..) => "закрытие по событию выключено (transfer.credit_by_event) — ждём опрос",
        (true, true, false) => "хеш вывода от отправителя ещё не известен — ждём его",
        (true, ..) => "зачисление по событию",
    }
}

/// Внешнее изменение баланса: журнал; уведомление — если не пыль (transfer.external_notify_min_usd; не задана —
/// уведомляется всё; цена неизвестна — уведомляется). Ошибок нет.
pub async fn external(core: &Core, b: &BalanceChange) {
    let deps = &core.inner.deps;
    let text = format!("Внешнее изменение баланса: {}", super::credit_text::what(b));
    let min = deps.settings.decimal(
        "transfer.external_notify_min_usd",
        At {
            venue: None,
            coin: None,
        },
    );
    let dust = match min {
        Ok(min) => usd(
            core,
            &b.venue,
            &super::venue_ticker::ticker_on(core, &b.asset, &b.venue),
            b.asset.contract,
            b.delta.abs(),
        )
        .await
        .is_some_and(|v| v < min),
        Err(_) => false,
    };
    let level = if dust { Level::Info } else { Level::Warn };
    deps.log(
        level,
        "core.balance_external",
        Some(&b.venue.0),
        &text,
        None,
    )
    .await;
    if !dust {
        let tg =
            crate::notify::human::Msg::new(crate::notify::human::WARN, "Баланс изменился не ботом")
                .line(format!(
                    "{} {}{} на {}",
                    b.asset.ticker,
                    if b.delta.is_sign_negative() { "" } else { "+" },
                    crate::notify::human::qty(b.delta),
                    crate::notify::human::venue(&b.venue.0)
                ))
                .line(
                    b.tx_hash
                        .as_deref()
                        .map(|h| format!("Транзакция: {}", crate::notify::human::addr(h)))
                        .unwrap_or_default(),
                )
                .todo("если это не вы — проверьте площадку")
                .render();
        deps.notify("balance.external", Some(&b.venue.0), &tg).await;
    }
}

/// Стоимость в USDT: котируемая монета площадки — как есть; другая валюта её списка — деньги, по K биржи (решение 770); K нет или это не деньги — по живому стакану биржи (convert_at::price_at).
/// Принимает: ядро, площадку, тикер ЭТОЙ площадки, адрес монеты (если известен — у DEX ищется по нему, второе ревью
/// 211, п.7), количество. None — не известна.
pub async fn usd(
    core: &Core,
    venue: &VenueId,
    ticker: &str,
    addr: Option<alloy_primitives::Address>,
    qty: Decimal,
) -> Option<Decimal> {
    let at = At {
        venue: Some(&venue.0),
        coin: None,
    };
    let s = &core.inner.deps.settings;
    let main = venue_quotes::base(s, at).ok();
    if main.as_deref() == Some(ticker) {
        return Some(qty);
    }
    if let Some(main) = main
        && venue_quotes::list(s, at).is_ok_and(|all| all.iter().any(|q| q == ticker))
    {
        let rates = super::cash_rate::now(core, &main);
        // K ещё нет — живая цена, как до списка.
        if let Ok(x) = super::cash_unit::to_unit(qty, venue, ticker, &rates) {
            return Some(x);
        }
    }
    let cex: Vec<VenueId> = rd(&core.inner.kinds)
        .iter()
        .filter(|(_, k)| *k == VenueKind::Cex)
        .map(|(v, _)| v.clone())
        .collect();
    // Решение 211 (ревью В7): тикер — площадки события; другие биржи — по их тикеру того же адреса (convert_at.rs).
    let p = super::convert_at::price_at(core, &cex, venue, ticker, addr, qty, None)
        .await
        .ok()?;
    Some(p * qty)
}
