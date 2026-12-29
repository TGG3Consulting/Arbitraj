//! Файл: settings/venue_quotes.rs
//! Что делает: решение 770 — одна точка чтения и правил основных валют биржи.
//! - list — валюты, за которые биржа торгует: venue.quote_list; списка нет — одна venue.quote_asset, как раньше (в базу при
//!   обновлении ничего не пишется, человек ничего не делает);
//! - base — основная валюта: валюта записей без подписи; own — она же, если задана у самой площадки;
//! - tag, name — подпись валюты пары (Cash) по тикеру и обратно; подпись Cash::Named создаётся только в label;
//! - manual, k_of, refresh_s — коэффициент K: галочка «вручную», число человека, период обновления ботом.
//!
//! Первая запись списка замораживает venue.quote_asset биржи (отметка venue.quote_base_fixed): по ней читаются записи без
//! подписи, поэтому она не меняется и после удаления списка. Отметка хранит её тикер: после отката на прежнюю сборку, где
//! настройку сменили или очистили, видно, что вернуть, а до этого новых сделок на бирже нет (drift). Порядок записи (before_list): основная, если её не было, —
//! отметка — список; сбой между ними оставляет одну валюту. У площадки DEX валюта одна (С6): списка и K у неё нет.
//!
//! Прямое чтение venue.quote_asset остаётся у адаптеров DEX и в местах списка сторожа tests/quote_asset_reads_guard_770.rs.
//! Кто вызывает: ядро, отчёты, прогон, Ctx::quote_asset адаптеров бирж; store.rs и value.rs (правила записи); api (импорт).
//! manual, k_of, refresh_s — core/cash_rate_job.rs и api/quote_k.rs; name — core/cash_rate.rs (решение 770, П1.2).
//! От чего зависит: settings/{store, read, value, net_currency}.rs, core/types.
//! Настройки: venue.quote_asset, venue.quote_list, venue.quote_k_manual, venue.quote_k [биржа], venue.quote_k_refresh_s
//! [биржа, вся система], venue.quote_base_fixed [биржа, служебная]; dex.net_currency — только чтение.

use std::collections::HashSet;

use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::{Cash, VenueId};
use crate::gateway::errors::GatewayError;

use super::read::At;
use super::scope::Scope;
use super::store::{SetError, Store};

/// Имя настройки основной валюты.
pub const KEY: &str = "venue.quote_asset";
/// Список основных валют биржи.
pub const LIST: &str = "venue.quote_list";
/// Галочка «Ручной коэффициент USDC/USDT».
pub const K_MANUAL: &str = "venue.quote_k_manual";
/// Коэффициенты вручную: строки «ТИКЕР число».
pub const K: &str = "venue.quote_k";
/// Период обновления K ботом, с.
pub const K_REFRESH: &str = "venue.quote_k_refresh_s";
/// Служебная отметка «список был»: тикер основной валюты биржи, больше она не меняется. В настройках на экране и в экспорте её нет.
pub const FIXED: &str = "venue.quote_base_fixed";
/// Валюта, в которой измеряется K: владелец назвал её сам («коэффициент USDC/USDT», С11). Её K всегда 1.
pub const K_MEASURE: &str = "USDT";
/// Период обновления K, если не задан: 3 часа — число владельца (С11), исключение из правила «стартовых значений нет».
const REFRESH_S: u64 = 10_800;

/// Основная валюта площадки. Принимает: хранилище, площадку. Возвращает: тикер. Ошибки: NotConfigured — не задана; Internal.
pub fn base(s: &Store, at: At) -> Result<String, GatewayError> {
    s.text(KEY, at)
}

/// Основная валюта, заданная у самой площадки, без отката на всю систему. None — у площадки не задана. Ошибок нет.
pub fn own(s: &Store, venue: &VenueId) -> Option<String> {
    let v = s.get_exact(KEY, &Scope::Venue(venue.0.clone()))?;
    v.as_str().map(str::to_string)
}

/// Список биржи, как он записан. None — не задан. Ошибок нет.
fn stored(s: &Store, venue: &str) -> Option<Vec<String>> {
    tickers(&s.get_exact(LIST, &Scope::Venue(venue.into()))?).ok()
}

/// Задан ли у биржи список валют. Ошибок нет.
pub fn is_set(s: &Store, venue: &str) -> bool {
    stored(s, venue).is_some()
}

/// Основная валюта биржи, у которой был список: в ней старые записи, больше она не меняется. None — списка не было. Ошибок нет.
pub fn fixed(s: &Store, venue: &str) -> Option<String> {
    s.get_exact(FIXED, &Scope::Venue(venue.into()))?.as_str().map(str::to_string)
}

/// Валюты, за которые биржа торгует. Основная — первой, если она в списке: порядок списка ни на что не влияет. Принимает:
/// хранилище, площадку. Возвращает: тикеры, не пусто. Ошибки: как у base — списка нет и основная не задана.
pub fn list(s: &Store, at: At) -> Result<Vec<String>, GatewayError> {
    let Some(mut all) = at.venue.and_then(|v| stored(s, v)) else {
        return Ok(vec![base(s, at)?]);
    };
    let main = base(s, at)?;
    all.sort_by_key(|q| *q != main);
    Ok(all)
}

/// Подпись валюты пары: основная — Base, другая валюта списка — Named. Принимает: хранилище, площадку, тикер.
/// Ошибки: текст — валюта не задана или её нет в списке биржи.
pub fn tag(s: &Store, at: At, ticker: &str) -> Result<Cash, String> {
    let all = list(s, at).map_err(|e| e.message)?;
    if !all.iter().any(|q| q == ticker) {
        return Err(format!("{}: {ticker} — не основная валюта биржи ({})", at.venue.unwrap_or("площадка"), all.join(", ")));
    }
    let main = base(s, at).map_err(|e| e.message)?;
    Ok(label(&main, ticker))
}

/// Подпись валюты без сверки со списком: для набора валют, который ядро дало адаптеру (gateway/symbols_quote.rs) — валюта
/// незавершённой сделки могла уйти из списка. Принимает: основную валюту биржи, тикер. Ошибок нет.
pub fn label(main: &str, ticker: &str) -> Cash {
    if main == ticker { Cash::Base } else { Cash::Named(ticker.into()) }
}

/// Тикер валюты по её подписи — обратное к tag. Список не читается: у старой записи валюта могла из него уйти. Принимает:
/// хранилище, площадку, подпись. Ошибки: как у base.
pub fn name(s: &Store, at: At, cash: &Cash) -> Result<String, GatewayError> {
    match cash {
        Cash::Base => base(s, at),
        Cash::Named(t) => Ok(t.to_string()),
        Cash::Token(x) => Ok(x.0.to_string()),
    }
}

/// Включена ли у биржи галочка «Ручной коэффициент USDC/USDT». Не задана — нет: K обновляет бот (С11). Ошибок нет.
pub fn manual(s: &Store, venue: &str) -> bool {
    s.get_exact(K_MANUAL, &Scope::Venue(venue.into())) == Some(Value::Bool(true))
}

/// K валюты, который вписал человек: цена 1 валюты в USDT на этой бирже. Галочку не смотрит. None — не вписан. Ошибок нет.
pub fn k_of(s: &Store, venue: &str, ticker: &str) -> Option<Decimal> {
    let all = lines(&s.get_exact(K, &Scope::Venue(venue.into()))?).ok()?;
    all.into_iter().find(|(t, _)| t == ticker).map(|(_, k)| k)
}

/// Период обновления K ботом, с: биржа → вся система → 3 часа. Ошибок нет.
pub fn refresh_s(s: &Store, at: At) -> u64 {
    s.integer(K_REFRESH, at).unwrap_or(REFRESH_S)
}

/// Тикер валюты: заглавные латинские буквы и цифры. Ошибки: текст.
fn ticker(t: &str) -> Result<String, String> {
    let ok = !t.is_empty() && t.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
    ok.then(|| t.to_string()).ok_or_else(|| format!("«{t}» — не тикер валюты: нужны заглавные буквы и цифры, например USDC"))
}

/// Разбор списка валют. Ошибки: текст — не список, пуст, не тикер, повтор.
fn tickers(v: &Value) -> Result<Vec<String>, String> {
    let arr = v.as_array().ok_or("Ожидается список валют")?;
    let all: Vec<String> = arr.iter().map(|x| ticker(x.as_str().unwrap_or_default().trim())).collect::<Result<_, _>>()?;
    if all.is_empty() {
        return Err("Список валют пуст: укажите хотя бы одну".into());
    }
    let mut seen = HashSet::new();
    let twice = all.iter().find(|t| !seen.insert(t.as_str())).cloned();
    twice.map_or(Ok(all), |t| Err(format!("Валюта {t} указана дважды")))
}

/// Разбор строк «ТИКЕР число». Ошибки: текст — не список, нет числа, число не больше нуля, USDT, повтор.
fn lines(v: &Value) -> Result<Vec<(String, Decimal)>, String> {
    let arr = v.as_array().ok_or("Ожидается список строк «ТИКЕР число»")?;
    let mut all: Vec<(String, Decimal)> = vec![];
    for x in arr {
        let line = x.as_str().unwrap_or_default().trim();
        let Some((t, k)) = line.split_once(char::is_whitespace) else {
            return Err(format!("«{line}»: нужно «ТИКЕР число», например USDC 0.9998"));
        };
        let (t, k) = (ticker(t)?, k.trim());
        let k = k.parse::<Decimal>().map_err(|_| format!("«{line}»: «{k}» — не число"))?;
        if k <= Decimal::ZERO {
            return Err(format!("«{line}»: коэффициент должен быть больше нуля"));
        }
        if t == K_MEASURE {
            return Err(format!("Коэффициент {K_MEASURE} всегда 1: остальные валюты измеряются в ней"));
        }
        if all.iter().any(|(had, _)| *had == t) {
            return Err(format!("Валюта {t} указана дважды"));
        }
        all.push((t, k.normalize()));
    }
    Ok(all)
}

/// Проверка и форма хранения значения LIST и K (settings/value.rs). None — другая настройка. Ошибки: текст.
pub(super) fn validate(name: &str, v: &Value) -> Option<Result<Value, String>> {
    match name {
        LIST => Some(tickers(v).map(Value::from)),
        K => Some(lines(v).map(|all| all.into_iter().map(|(t, k)| Value::String(format!("{t} {k}"))).collect())),
        _ => None,
    }
}

/// Валюты, у которых на бирже бывает K: её список и валюты сетей бота. Ошибок нет.
fn with_k(s: &Store, venue: &str) -> Vec<String> {
    let mut all = list(s, At { venue: Some(venue), coin: None }).unwrap_or_default();
    all.extend(s.all().into_iter().filter(|x| x.0 == super::net_currency::KEY).filter_map(|x| x.2.as_str().map(|t| t.trim().to_string())));
    all
}

/// Что делает: строки K файла импорта, годные для этой биржи, и тикеры лишних: валюту убрали из списка, а её K остался (М1).
/// Принимает: хранилище, биржу, значение файла. None — строки не разобрать: откажет Store::set. Ошибок нет.
pub fn split_k(s: &Store, venue: &str, v: &Value) -> Option<(Value, Vec<String>)> {
    let known = with_k(s, venue);
    let (good, extra): (Vec<_>, Vec<_>) = lines(v).ok()?.into_iter().partition(|(t, _)| known.contains(t));
    let good = good.into_iter().map(|(t, k)| Value::String(format!("{t} {k}"))).collect();
    Some((good, extra.into_iter().map(|(t, _)| t).collect()))
}

/// Что делает: правила записи валют биржи, которым мало самого значения (settings/store.rs set_checked): отметку FIXED ставит
/// только список; у DEX списка и K нет; K — у валюты списка или валюты сети. Принимает: хранилище, имя, область, новое
/// значение (None — очистка). Ошибки: текст отказа.
pub(super) fn allowed(s: &Store, name: &str, scope: &Scope, new: Option<&Value>) -> Result<(), String> {
    if name == FIXED {
        return Err(format!("{FIXED} — служебная отметка: её ставит сам бот при записи списка валют"));
    }
    let (Scope::Venue(id), Some(v)) = (scope, new) else {
        return Ok(());
    };
    if [LIST, K, K_MANUAL, K_REFRESH].contains(&name) && s.venue_kinds().has_dex(id) {
        return Err(format!("{id} — DEX: валюта у неё одна ({KEY}), список и коэффициенты задаются у бирж"));
    }
    if name != K {
        return Ok(());
    }
    let known = with_k(s, id);
    match lines(v)?.into_iter().find(|(t, _)| !known.contains(t)) {
        Some((t, _)) => Err(format!("{t}: такой валюты нет ни в списке биржи {id}, ни среди валют сетей — сначала добавьте её в список")),
        None => Ok(()),
    }
}

/// Отказ менять основную валюту биржи, у которой был список; вернуть её из отметки — можно. None — запись разрешена. Принимает:
/// хранилище, имя, область, новое значение (None — очистка). Ошибок нет.
pub(super) fn frozen(s: &Store, name: &str, scope: &Scope, new: Option<&Value>) -> Option<String> {
    let Scope::Venue(id) = scope else { return None };
    let main = fixed(s, id).filter(|_| name == KEY)?;
    (new.and_then(Value::as_str) != Some(&main)).then(|| {
        format!("{KEY} у {id}: валюты биржи меняются в списке «Основные валюты биржи» ({LIST}); эта настройка хранит смысл старых записей ({main})")
    })
}

/// Расхождение после отката: прежняя сборка отметки не знает, и {KEY} там сменили или очистили. Старые записи биржи без подписи
/// читались бы в другой валюте — новых сделок на ней нет, пока основную не вернут. None — всё сходится. Только память. Ошибок нет.
pub fn drift(s: &Store, venue: &str) -> Option<String> {
    let main = fixed(s, venue)?;
    let now = own(s, &VenueId(venue.into()));
    (now.as_ref() != Some(&main)).then(|| {
        let now = now.unwrap_or_else(|| "не задана".into());
        format!("{venue}: основная валюта ({KEY}) — {now}, а старые записи биржи — в {main}. Верните {main}: до этого новых сделок на бирже нет")
    })
}

/// Что делает: записи перед списком валют биржи — основная валюта, если её нет (из отметки, иначе первая из списка), и отметка
/// FIXED с её тикером. Основную, которую в этот миг задал человек, не затирает (М3). Принимает: хранилище, биржу, новый список,
/// кто меняет. Ошибки: как у Store::set; список неверный — текст.
pub(super) async fn before_list(s: &Store, venue: &str, new: &Value, by: &str) -> Result<(), SetError> {
    let all = tickers(new).map_err(SetError::Invalid)?;
    let (scope, id) = (Scope::Venue(venue.into()), VenueId(venue.into()));
    if own(s, &id).is_none() {
        let main = fixed(s, venue).or_else(|| all.first().cloned()).map(Value::String);
        if let Err(e) = s.write(KEY, scope.clone(), main, by, Some(None)).await
            && own(s, &id).is_none()
        {
            return Err(e);
        }
    }
    while fixed(s, venue).is_none() {
        let main = own(s, &id).map(Value::String);
        if main.is_none() {
            return Err(SetError::Invalid(format!("{KEY} у {venue} только что очистили — сохраните список ещё раз")));
        }
        s.write(FIXED, scope.clone(), main.clone(), by, None).await?;
        // Основную сменили между чтением и отметкой — отметка снимается и ставится заново; после отметки сменить её нельзя.
        if own(s, &id).map(Value::String) != main {
            s.write(FIXED, scope.clone(), None, by, None).await?;
        }
    }
    Ok(())
}
