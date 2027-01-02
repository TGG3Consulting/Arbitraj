//! Файл: core/cash_swap/proof.rs
//! Что делает: решение 770, П7.3, часть 3 — человек говорит «обмена не было», а бот это проверяет сам: меняет заново, только если прежний ордер точно не исполнился и уже не исполнится.
//! - Биржа: срок, в который она ещё приняла бы прошлый запрос, вышел, и на вопрос о нашем ID она дважды ответила «нет», пока такие ID помнит (правила — resolve.rs no_order). Не умеет или забыла —
//!   второй вопрос человеку, но сперва бот ещё раз ищет ордер сам (search). Сбой, лимит, другой ключ — отказ: спросить позже.
//! - Кошелёк: уходил ли R после записи обмена (gateway/left_wallet.rs). Не уходил, и войти обмен уже не может — его не было. Уход бот относит к другой своей операции, только если её хеш записан в
//!   учёте (traded); тот же кошелёк, nonce и сумма — это он, с другим хешем; любой другой — второй вопрос, со всеми хешами. Адрес кошелька с тех пор другой — спросить позже, не записан — второй вопрос. Сумма, время и получатель ничего не доказывают.
//!
//! Только чтение. Кто вызывает: hand.rs (нажатие), wallet.rs (перед новым обменом после него). От чего зависит: resolve.rs, gateway/{order_proof, left_wallet}.rs, dex_account.rs. Настройки: через resolve.rs и
//! run.rs — risk.outcome_poll_s, venue.order_poll_ms.

use std::collections::HashSet;

use chrono::{DateTime, TimeDelta, Utc};

use crate::core::cash_return_parts::{self as parts, Spot};
use crate::core::cash_return_state::{Change, Swap};
use crate::core::dex_account;
use crate::core::engine::{Core, lk};
use crate::core::outcome_resolve::definitive;
use crate::core::types::VenueId;
use crate::gateway::contract::Venue;
use crate::gateway::errors::ErrorCode;
use crate::gateway::left_wallet::{Left, LeftAsk};
use crate::gateway::order_proof::{OrderFound, OrderProof, OwnOrder};
use crate::notify::human as h;

use super::resolve::{Absent, Hunt, Whose, whose};
use super::run::{Key, client, rest};

/// Что известно о прежнем ордере.
pub(super) enum Proof {
    /// Его не было. `same_id` — новый ставят с прежним ID: повтор биржа отклонит сама.
    Never { same_id: bool },
    /// Он есть: номер или хеш. `other` — вошёл другой транзакцией, её хеша у бота не было.
    There { id: String, other: bool },
    /// Сейчас не узнать или он ещё может исполниться; почему.
    Later(String),
    /// Доказать нечем: решает человек. Что ему сказать и какие уходы с кошелька он при этом видит.
    Ask { why: String, seen: Vec<String> },
}

/// Был ли ордер `c`. `known` — уходы, о которых человек уже сказал «это не обмен». Ошибок нет.
pub(super) async fn look(core: &Core, key: &Key, c: &Change, known: &[String]) -> Proof {
    if super::send::on_wallet(core, &c.at) { wallet(core, key, c, known).await } else { exchange(core, c).await }
}

fn clock(t: DateTime<Utc>) -> String {
    t.format("%H:%M:%S UTC").to_string()
}

/// До какого времени биржа ещё могла бы принять прошлый запрос. Ошибок нет.
fn closes(p: &OrderProof, sent: DateTime<Utc>, window: Option<u64>, born: DateTime<Utc>) -> DateTime<Utc> {
    let ms = |x: u64| TimeDelta::milliseconds(i64::try_from(x).unwrap_or(i64::MAX / 2));
    sent.max(born) + ms(window.unwrap_or_default().max(p.window_ms)) + ms(p.lead_ms)
}

async fn exchange(core: &Core, c: &Change) -> Proof {
    let Swap::Sent { req, pending, order_id, at, window_ms, account, .. } = &c.step else { return Proof::Later("ордер не отправлен".into()) };
    if let Some(id) = order_id {
        return there(id.clone());
    }
    let ask = |why: String| Proof::Ask { why, seen: vec![] };
    let x = match core.inner.deps.gw.get(&c.at).await {
        Ok(x) => x,
        Err(e) => return Proof::Later(e.message),
    };
    let unknown = match whose(x.as_ref(), account.as_ref(), client(&c.step).unwrap_or_default()) {
        Whose::Same => false,
        Whose::Unknown => true,
        Whose::Locked => return Proof::Later("ключи биржи закрыты паролем".into()),
        Whose::Other => return Proof::Later("ключ биржи сменён после отправки ордера — на другом счёте его не найти; верните прежний".into()),
    };
    let Some(p) = x.order_proof() else { return search(x.as_ref(), c, "биржа не называет, сколько принимает запрос и помнит ID").await };
    let born = core.inner.swaps.born;
    let until = closes(&p, *at, *window_ms, born);
    if Utc::now() < until {
        return Proof::Later(format!("биржа ещё может принять прошлый запрос — повторите после {}", clock(until)));
    }
    let mut hunt = Hunt::new();
    loop {
        let asked = Utc::now();
        match x.find_order(pending, *at).await {
            Ok(OrderFound::There(id)) => return there(id),
            Ok(OrderFound::Absent) if unknown => return ask("биржа такого ордера не знает, но на каком счёте он стоял, неизвестно".into()),
            Ok(OrderFound::Absent) => match hunt.no_order(&p, *at, *window_ms, born, asked) {
                Absent::Proven => return Proof::Never { same_id: p.same_id && req.client_id.is_some() },
                Absent::Early => rest(core, &c.at).await,
                Absent::Late => return ask("биржа уже не помнит такие ID ордеров".into()),
            },
            Err(e) if e.code == ErrorCode::NotApplicable => return search(x.as_ref(), c, &e.message).await,
            Err(e) => return Proof::Later(format!("биржа не ответила об ордере: {}", e.message)),
        }
    }
}

/// Сказать «такого ордера нет» биржа не умеет, но найти его по своему ID может: один вопрос, которым ищет и фоновый поиск (resolve.rs follow), — перед каждым вопросом человеку. Нашёлся, в том числе
/// отклонённым, — итог разберёт он же. «Не найден» ничего не доказывает, поэтому человеку говорят «бот не нашёл», а не «биржа ответила». У бирж, чей общий поиск прячет сбой за «не найден», спрашивают
/// own_order: сбой — спросить позже. Ошибок нет.
async fn search(x: &dyn Venue, c: &Change, why: &str) -> Proof {
    let Swap::Sent { req, pending, at, .. } = &c.step else { return Proof::Later("ордер не отправлен".into()) };
    let id = client(&c.step).unwrap_or_default();
    let ask = |what: &str| Proof::Ask { why: format!("{why}; ордер {id} отправлен в {}, {what}", clock(*at)), seen: vec![] };
    match x.own_order(pending).await {
        Ok(OwnOrder::There(id)) => return there(id),
        Ok(OwnOrder::Absent) => return ask("бот на бирже его не нашёл"),
        Ok(OwnOrder::Unnamed(words)) => return ask(&format!("бот на бирже его не нашёл: {words}")),
        // Такого вопроса у биржи нет — общий поиск: её сбой виден и в нём.
        Err(e) if e.code == ErrorCode::NotApplicable => {}
        Err(e) => return Proof::Later(format!("биржа не ответила об ордере: {}", e.message)),
    }
    match x.resolve_trade((**req).clone(), pending).await {
        Ok(Some(r)) => there(r.venue_ref),
        Ok(None) => ask("бот на бирже его не нашёл"),
        Err(e) if definitive(&e) => there(id.to_string()),
        Err(e) if e.code == ErrorCode::NotApplicable => ask(&format!("бот его не узнал: {}", e.message)),
        Err(e) => Proof::Later(format!("биржа не ответила об ордере: {}", e.message)),
    }
}

fn there(id: String) -> Proof {
    Proof::There { id, other: false }
}

/// Хеши других операций из учёта, чьи уходы — точно не этот обмен: покупки и продажи, переводы монеты, идущие выводы частей, нынешние и прежние обмены других частей. Законченные выводы и обмены хеша
/// в учёте не оставляют. Хеши из затрат (channel_costs) не годятся: там бывает и «отмена» этого самого обмена. Ошибок нет.
fn traded(core: &Core, key: &Key) -> HashSet<String> {
    let deals = lk(&core.inner.deals);
    let mut all = HashSet::new();
    for d in deals.values() {
        all.extend(d.buy.iter().chain(&d.sells).filter_map(|r| r.chain.as_ref()).map(|t| t.hash.to_string()));
        let sent = d.usdt_accepted.iter().filter_map(|a| a.clue.sent.as_deref()).chain(&d.transfers);
        all.extend(sent.flat_map(|t| [Some(t.venue_ref.clone()), t.tx_hash.clone()]).flatten());
        all.extend(d.usdt_accepted.iter().filter_map(|a| a.clue.tx.clone()));
        let other = |spot: &Spot| d.id != key.deal || *spot != key.spot;
        let now = parts::all(d).into_iter().filter_map(|p| p.swap()).filter(|c| other(&c.spot())).map(|c| c.step);
        let was = d.cash.iter().flat_map(|c| &c.priors).filter(|x| other(&x.spot())).map(|x| x.sent.clone());
        all.extend(now.chain(was).filter_map(|s| if let Swap::Sent { pending, .. } = s { pending.venue_ref } else { None }));
    }
    all
}

/// Блок последнего обмена этой части кошельком площадки `at`, который уже в учёте. Ошибок нет.
fn swapped(core: &Core, key: &Key, at: &VenueId) -> Option<u64> {
    let deals = lk(&core.inner.deals);
    let all = &deals.get(&key.deal)?.cash.as_ref()?.swapped;
    all.iter().find(|x| x.from == key.spot.at && x.no == key.spot.no && x.at == *at).map(|x| x.block)
}

/// Обмен кошельком DEX. `known` — как у look. Ошибок нет.
pub(super) async fn wallet(core: &Core, key: &Key, c: &Change, known: &[String]) -> Proof {
    let Swap::Sent { req, pending, at, account, .. } = &c.step else { return Proof::Later("обмен не отправлен".into()) };
    let x = match dex_account::venue_deal(core, &key.deal, &c.at).await {
        Ok(x) => x,
        Err(why) => return Proof::Later(why),
    };
    // Адрес — тот, с которого отправляли: с другого адреса не уходило ничего, и это ничего не доказывает.
    let unknown = match whose(x.as_ref(), account.as_ref(), client(&c.step).unwrap_or_default()) {
        Whose::Same => false,
        Whose::Unknown => true,
        Whose::Locked => return Proof::Later("ключ кошелька закрыт паролем".into()),
        Whose::Other => return Proof::Later("ключ кошелька сменён после отправки обмена — уходы смотрели бы не с того адреса; верните прежний".into()),
    };
    // Хеш мог остаться в строке попыток кошелька.
    let row = if pending.venue_ref.is_some() {
        (**pending).clone()
    } else {
        match x.pending_for(&req.deal_id).await {
            Ok(row) => row.map(|(_, p)| p).unwrap_or_default(),
            Err(e) => return Proof::Later(e.message),
        }
    };
    let own = row.venue_ref.clone();
    let ask = LeftAsk { since: *at, after: swapped(core, key, &c.at), give: req.qty, tx: own.clone().zip(row.nonce) };
    let left = match x.left_wallet(&req.asset, &ask).await {
        Ok(left) => left,
        Err(e) if e.code == ErrorCode::NotApplicable => return Proof::Ask { why: e.message, seen: vec![] },
        Err(e) => return Proof::Later(e.message),
    };
    if let Some(own) = own.filter(|own| left.gone.iter().any(|x| x.tx == *own)) {
        return there(own);
    }
    // Тот же кошелёк, тот же nonce и ровно та же сумма — это он и есть. Сумма другая — могла быть и другая наша операция на освободившемся месте: решает человек.
    // Хеш другой операции из учёта — не он: на освободившемся месте прошла она.
    let traded = traded(core, key);
    if let Some(x) = left.gone.iter().find(|x| x.same_nonce && x.whole && !traded.contains(&x.tx)) {
        return Proof::There { id: x.tx.clone(), other: true };
    }
    if let Some(why) = left.open {
        return Proof::Later(format!("обмен ещё может войти: {why}"));
    }
    let rest: Vec<&Left> = left.gone.iter().filter(|x| !traded.contains(&x.tx) && !known.contains(&x.tx)).collect();
    if rest.is_empty() && unknown {
        return Proof::Ask { why: "с какого адреса отправляли обмен, не записано: с нынешнего токен не уходил".into(), seen: vec![] };
    }
    if rest.is_empty() {
        return Proof::Never { same_id: false };
    }
    let one = |x: &&Left| format!("{}{}, транзакция {}", h::amount(x.sum, &c.give), x.at.map_or(String::new(), |t| format!(" в {}", clock(t))), x.tx);
    let all: Vec<String> = rest.iter().map(one).collect();
    // Подсказка человеку; сам бот по ней ничего не решает.
    let hint = if let [x] = rest[..] && x.same_nonce { "; похоже на наш обмен, хеш другой" } else { "" };
    let seen = rest.iter().map(|x| x.tx.clone()).collect();
    Proof::Ask { why: format!("после отправки обмена с кошелька уходило: {}{hint}", all.join("; ")), seen }
}
