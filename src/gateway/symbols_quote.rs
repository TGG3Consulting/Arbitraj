//! Файл: gateway/symbols_quote.rs
//! Что делает: решение 542 — валюта, с которой загружен справочник пар биржи (symbols.rs адаптера). Справочник хранит
//! пары валют, с которыми загружен; после смены venue.quote_asset он
//! чужой, пока его не перечитают. Здесь — общая для всех бирж метка «загружен для валюты X» и проверка её с текущей
//! настройкой: сравнение строки в памяти, без запросов к сети.
//! Правило (все биржи одинаково): refresh ставит метку после загрузки справочника; ensure_fresh при чужой метке
//! перечитывает сразу (не ждёт venue.symbols_refresh_s); get (правила пары) при чужой метке — ошибка StaleData
//! «справочник перечитывается», правил чужой валюты нет. Метки нет (справочник поставлен load без валюты — тесты и
//! прогоны на записанных данных, replay/) — проверки нет, поведение прежнее.
//! Решение 770: справочник держит пары к набору валют. Набор даёт ядро вместе с подпиской (take): основная валюта и те, чьи пары ещё
//! нужны, — в их числе валюта, которую убрали из списка, пока ею не кончены сделка, возврат или обмен. «Чужой» — только если нужной
//! валюты в справочнике нет; лишняя не мешает. Пара в валюте вне набора — отказ адаптера (sure). Набора ещё не было — грузится одна
//! основная, как раньше, а пара к другой валюте — StaleData: повтор безопасен.
//! Живой случай: 16.12.2026 11:27:24 UTC у Gate сменили USDT → USDC; справочник пар USDT жил до перечитывания по сроку
//! (venue.symbols_refresh_s = 3600), до 11:38:17 — 659 предупреждений core.feed_watch «… INVALID_CURRENCY_PAIR X_USDC».
//! Перед ордером смотрится только валюта его пары (check_pair): справочник дочитывает подписка.
//! Кто вызывает: venues/*/symbols.rs (все биржи), venues/bingx/symbols_qty.rs (take_quoted).
//! От чего зависит: settings/venue_quotes.rs (основная валюта площадки, подпись валюты), gateway/{errors,pair_cash}.rs.
//! Настройки: venue.quote_asset (по площадке) — только чтение.

use std::sync::{Arc, RwLock};

use crate::core::types::{Cash, Pair, VenueId};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::settings::read::At;
use crate::settings::store::Store;
use crate::settings::venue_quotes;

/// Валюты справочника пар. Дешёво клонируется: все клоны видят одно состояние.
#[derive(Clone, Default, Debug)]
pub struct LoadedQuote(Arc<RwLock<Quotes>>);

#[derive(Default, Debug)]
struct Quotes {
    /// Валюты загруженного справочника, основная — первой. Пусто — справочник поставлен без валюты (тесты, replay) или не загружен.
    got: Vec<String>,
    /// Валюты, пары к которым нужны ядру (решение 770). Пусто — только основная. None — ядро их ещё не давало (подписки не было).
    want: Option<Vec<String>>,
}

impl LoadedQuote {
    /// Запомнить валюту, с которой справочник только что загружен (вызывать ПОСЛЕ замены справочника: между заменой
    /// и меткой проверка видит чужую метку и отвечает «перечитывается», а не правилами другой валюты). Ошибок нет.
    pub fn set(&self, quote: &str) {
        self.set_all(vec![quote.to_string()]);
    }

    /// То же для набора валют (решение 770): основная — первой. Ошибок нет.
    pub fn set_all(&self, quotes: Vec<String>) {
        self.0.write().unwrap_or_else(|p| p.into_inner()).got = quotes;
    }

    /// Решение 770: набор валют подписки. Справочник перечитается, если нужной в нём нет (stale). Принимает: площадку, валюты, пары
    /// подписки. Ошибки: NotApplicable — у пары валюта вне набора; тогда набор остаётся прежним.
    pub fn take(&self, venue: &str, loaded: Vec<String>, pairs: &[Pair]) -> GatewayResult<()> {
        let lacks = |p: &&Pair| match p.cash() {
            Cash::Named(t) => !loaded.iter().any(|q| **q == **t),
            other => !other.is_base(),
        };
        if let Some(p) = pairs.iter().find(lacks) {
            return Err(super::pair_cash::refused(venue, p.cash()));
        }
        self.0.write().unwrap_or_else(|p| p.into_inner()).want = Some(loaded);
        Ok(())
    }

    /// Решение 770: какие валюты грузить — основная и нужные ядру, каждая со своей подписью. Принимает: основную валюту
    /// биржи. Возвращает: (подпись, тикер), основная — первой, без повторов. Ошибок нет.
    pub fn needed(&self, main: &str) -> Vec<(Cash, String)> {
        let mut all = vec![main.to_string()];
        for q in self.0.read().unwrap_or_else(|p| p.into_inner()).want.iter().flatten() {
            if !all.contains(q) {
                all.push(q.clone());
            }
        }
        all.into_iter().map(|q| (venue_quotes::label(main, &q), q)).collect()
    }

    /// Решение 770: держит ли адаптер пары этой валюты: основная — всегда, другая — если её дало ядро. Принимает: площадку,
    /// валюту пары. Ошибки: NotApplicable (gateway/pair_cash.rs) — в полученном наборе валюты нет; StaleData — набора ещё не было
    /// (перезапуск, подписки ещё нет): ордер не ушёл, повтор безопасен (критик П2.1, О1). Только память.
    pub fn sure(&self, venue: &str, cash: &Cash) -> GatewayResult<()> {
        let Cash::Named(t) = cash else {
            return if cash.is_base() { Ok(()) } else { Err(super::pair_cash::refused(venue, cash)) };
        };
        match &self.0.read().unwrap_or_else(|p| p.into_inner()).want {
            Some(want) if want.iter().any(|q| **q == **t) => Ok(()),
            Some(_) => Err(super::pair_cash::refused(venue, cash)),
            None => Err(stale(venue, format!("набор валют биржи ещё не получен (подписки не было) — пары к {t} пока нет, ордер не отправлен"))),
        }
    }

    /// Решение 770 (критик П2.1, М3): тикер — деньги биржи: основная валюта или одна из нужных ядру, в том числе убранная из списка,
    /// пока ею не кончен возврат. Принимает: основную валюту биржи, тикер. Ошибок нет.
    pub fn money(&self, main: &str, ticker: &str) -> bool {
        main == ticker || self.0.read().unwrap_or_else(|p| p.into_inner()).want.iter().flatten().any(|q| q == ticker)
    }

    /// Справочник загружен для той же основной валюты, что `quote`. Метки нет — false. Ошибок нет.
    pub fn is(&self, quote: &str) -> bool {
        self.0.read().unwrap_or_else(|p| p.into_inner()).got.first().is_some_and(|q| q == quote)
    }

    /// Решение 770: справочник загружен для этой основной валюты (первая) и держит все остальные. Метки нет — false. Ошибок нет.
    pub fn holds(&self, quotes: &[(Cash, String)]) -> bool {
        let q = self.0.read().unwrap_or_else(|p| p.into_inner());
        let main = quotes.first().is_some_and(|(_, m)| q.got.first() == Some(m));
        main && quotes.iter().all(|(_, w)| q.got.contains(w))
    }

    /// Справочник чужой: метка есть, но основная валюта в ней — не текущая venue.quote_asset площадки `venue` (не задана —
    /// тоже чужой) или нет валюты, нужной ядру. Метки нет — false (поведение прежнее). Только чтение памяти. Ошибок нет.
    pub fn stale(&self, settings: &Store, venue: &str) -> bool {
        let lacks = {
            let q = self.0.read().unwrap_or_else(|p| p.into_inner());
            !q.got.is_empty() && q.want.iter().flatten().any(|w| !q.got.contains(w))
        };
        lacks || self.mismatch(settings, venue).is_some()
    }

    /// Ошибка StaleData, если справочник чужой (см. stale): «справочник пар загружен для X, сейчас venue.quote_asset
    /// = Y — перечитывается». Принимает: настройки, площадку (её имя — в ошибке и в области настройки).
    /// Ошибки: StaleData. Только чтение памяти.
    pub fn check(&self, settings: &Store, venue: &str) -> GatewayResult<()> {
        let Some((had, now)) = self.mismatch(settings, venue) else {
            return Ok(());
        };
        Err(stale(venue, format!(
            "справочник пар загружен для {had}, сейчас venue.quote_asset = {now} — справочник перечитывается, \
             правил пар другой валюты нет (решение 542)"
        )))
    }

    /// Решение 770: то же для пары: ещё и валюта пары есть в справочнике. Нужную валюту добавили, а справочник прежний — не
    /// «пары нет», а «перечитывается». Ошибки: StaleData. Только чтение памяти.
    pub fn check_pair(&self, settings: &Store, venue: &str, cash: &Cash) -> GatewayResult<()> {
        self.check(settings, venue)?;
        let Cash::Named(t) = cash else {
            return Ok(());
        };
        let had = {
            let q = self.0.read().unwrap_or_else(|p| p.into_inner());
            if q.got.is_empty() || q.got.iter().any(|x| **x == **t) {
                return Ok(());
            }
            q.got.join(", ")
        };
        Err(stale(venue, format!("справочник пар загружен для {had}, пар к {t} в нём ещё нет — справочник перечитывается")))
    }

    /// Пара (основная валюта справочника, текущая настройка) при расхождении; None — метки нет или совпадает. Ошибок нет.
    fn mismatch(&self, settings: &Store, venue: &str) -> Option<(String, String)> {
        let had = self.0.read().unwrap_or_else(|p| p.into_inner()).got.first()?.clone();
        let at = At {
            venue: Some(venue),
            coin: None,
        };
        match venue_quotes::base(settings, at) {
            Ok(now) if now == had => None,
            Ok(now) => Some((had, now)),
            Err(_) => Some((had, "не задана".to_string())),
        }
    }
}

/// Отказ «справочник перечитывается». Ошибок нет.
fn stale(venue: &str, why: String) -> GatewayError {
    let id = VenueId(venue.to_string());
    GatewayError::new(ErrorCode::StaleData, Some(id), format!("{venue}: {why}"))
}
