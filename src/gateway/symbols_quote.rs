//! Файл: gateway/symbols_quote.rs
//! Что делает: решение 542 — валюта, с которой загружен справочник пар биржи (symbols.rs адаптера). Справочник хранит
//! пары одной котируемой монеты (venue.quote_asset) по тикеру, без валюты в ключе; после смены venue.quote_asset он
//! чужой, пока его не перечитают. Здесь — общая для всех бирж метка «загружен для валюты X» и проверка её с текущей
//! настройкой: сравнение строки в памяти, без запросов к сети.
//! Правило (все биржи одинаково): refresh ставит метку после загрузки справочника; ensure_fresh при чужой метке
//! перечитывает сразу (не ждёт venue.symbols_refresh_s); get (правила пары) при чужой метке — ошибка StaleData
//! «справочник перечитывается», правил чужой валюты нет. Метки нет (справочник поставлен load без валюты — тесты и
//! прогоны на записанных данных, replay/) — проверки нет, поведение прежнее.
//! Живой случай: 16.12.2026 11:27:24 UTC у Gate сменили USDT → USDC; справочник пар USDT жил до перечитывания по сроку
//! (venue.symbols_refresh_s = 3600), до 11:38:17 — 659 предупреждений core.feed_watch «… INVALID_CURRENCY_PAIR X_USDC».
//! Кто вызывает: venues/*/symbols.rs (все биржи), venues/bingx/symbols_qty.rs (take_quoted).
//! От чего зависит: settings (чтение venue.quote_asset площадки), gateway/errors.rs.
//! Настройки: venue.quote_asset (по площадке) — только чтение.

use std::sync::{Arc, RwLock};

use crate::core::types::VenueId;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::settings::read::At;
use crate::settings::store::Store;

/// Валюта загруженного справочника пар. None — справочник поставлен без валюты (тесты, replay) или ещё не загружен.
/// Дешёво клонируется: все клоны видят одну метку.
#[derive(Clone, Default, Debug)]
pub struct LoadedQuote(Arc<RwLock<Option<String>>>);

impl LoadedQuote {
    /// Запомнить валюту, с которой справочник только что загружен (вызывать ПОСЛЕ замены справочника: между заменой
    /// и меткой проверка видит чужую метку и отвечает «перечитывается», а не правилами другой валюты). Ошибок нет.
    pub fn set(&self, quote: &str) {
        *self.0.write().unwrap_or_else(|p| p.into_inner()) = Some(quote.to_string());
    }

    /// Валюта загруженного справочника. None — метки нет. Ошибок нет.
    pub fn get(&self) -> Option<String> {
        self.0.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Справочник загружен для той же валюты, что `quote`. Метки нет — false. Ошибок нет.
    pub fn is(&self, quote: &str) -> bool {
        self.0
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .as_deref()
            .is_some_and(|q| q == quote)
    }

    /// Справочник чужой: метка есть и не равна текущей venue.quote_asset площадки `venue` (не задана — тоже чужой).
    /// Метки нет — false (поведение прежнее). Только чтение памяти. Ошибок нет.
    pub fn stale(&self, settings: &Store, venue: &str) -> bool {
        self.mismatch(settings, venue).is_some()
    }

    /// Ошибка StaleData, если справочник чужой (см. stale): «справочник пар загружен для X, сейчас venue.quote_asset
    /// = Y — перечитывается». Принимает: настройки, площадку (её имя — в ошибке и в области настройки).
    /// Ошибки: StaleData. Только чтение памяти.
    pub fn check(&self, settings: &Store, venue: &str) -> GatewayResult<()> {
        let Some((had, now)) = self.mismatch(settings, venue) else {
            return Ok(());
        };
        let m = format!(
            "{venue}: справочник пар загружен для {had}, сейчас venue.quote_asset = {now} — справочник перечитывается, \
             правил пар другой валюты нет (решение 542)"
        );
        let mut e = GatewayError::new(ErrorCode::StaleData, None, m);
        e.venue = Some(VenueId(venue.to_string()));
        Err(e)
    }

    /// Пара (валюта справочника, текущая настройка) при расхождении; None — метки нет или совпадает. Ошибок нет.
    fn mismatch(&self, settings: &Store, venue: &str) -> Option<(String, String)> {
        let had = self.get()?;
        let at = At {
            venue: Some(venue),
            coin: None,
        };
        match crate::settings::venue_quotes::base(settings, at) {
            Ok(now) if now == had => None,
            Ok(now) => Some((had, now)),
            Err(_) => Some((had, "не задана".to_string())),
        }
    }
}
