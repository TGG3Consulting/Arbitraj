//! Файл: gateway/ref_one.rs
//! Что делает: решение 521 — кэш опорной величины коридора продажи ОДНОЙ пары с пределом возраста (как
//! gateway/ref_prices.rs у MEXC, но по символу: у HTX, OKX, Gate, Bitget эндпоинт опорной цены — на одну пару).
//! Правила те же, что у ref_prices.rs: возраст — от НАЧАЛА запроса; одновременные нажатия ждут один запрос (замок на
//! кэш биржи на время запроса); сбой в кэш не пишется. Предел возраста не задан (None) — запрос на каждое нажатие.
//! Кто вызывает: venues/{htx,okx,gate,bitget}/sell_band.rs.
//! От чего зависит: gateway/errors.rs, tokio.
//! Настройки: нет своих (предел передаёт адаптер — venue.price_band_max_age_ms его площадки).

use std::collections::HashMap;
use std::future::Future;
use std::time::Duration;

use tokio::sync::Mutex;
use tokio::time::Instant;

use super::errors::GatewayResult;

/// Кэш одной биржи: символ → (момент отправки запроса, значение).
pub struct RefOne<T: Clone + Send> {
    slot: Mutex<Option<HashMap<String, (Instant, T)>>>,
}

impl<T: Clone + Send> Default for RefOne<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Clone + Send> RefOne<T> {
    /// Пустой кэш (для static). Ошибок нет.
    pub const fn new() -> Self {
        Self {
            slot: Mutex::const_new(None),
        }
    }

    /// Что делает: значение пары не старше max_age — из кэша или новым запросом fetch. Принимает: символ, предел
    /// (None — всегда запрос), запрос. Возвращает: (значение, возраст в мс). Ошибки: ошибка fetch (в кэш не пишется).
    pub async fn get<F, Fut>(
        &self,
        symbol: &str,
        max_age: Option<Duration>,
        fetch: F,
    ) -> GatewayResult<(T, u128)>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = GatewayResult<T>>,
    {
        let mut slot = self.slot.lock().await;
        let map = slot.get_or_insert_with(HashMap::new);
        if let (Some(age), Some((at, v))) = (max_age, map.get(symbol))
            && at.elapsed() <= age
        {
            return Ok((v.clone(), at.elapsed().as_millis()));
        }
        let at = Instant::now();
        let v = fetch().await?;
        map.insert(symbol.to_string(), (at, v.clone()));
        Ok((v, at.elapsed().as_millis()))
    }
}
