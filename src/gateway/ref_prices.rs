//! Файл: gateway/ref_prices.rs
//! Что делает: общий для бирж кэш опорных цен ценового коридора (решение 392, дополнение 29.11.2026 «коридор без
//! RateLimited»): опорные цены ВСЕХ пар биржи одним запросом (у биржи, чей эндпоинт без symbol отдаёт все пары за вес
//! не больше двух одиночных) — один ответ на все предпроверки в пределах срока годности venue.price_band_max_age_ms.
//! Правила:
//! - срок годности считается от НАЧАЛА запроса (цена не моложе момента отправки) — консервативно;
//! - одновременные предпроверки не шлют свои запросы: первая идёт за ценами, остальные ждут её ответа (один замок на
//!   кэш, держится на время запроса) и берут его же — ответ получен после их вопроса;
//! - сбой запроса в кэш не пишется (следующая предпроверка спросит снова; ограничитель веса биржи решает, уйдёт ли
//!   запрос);
//! - чужой пары в ответе нет — решает адаптер (ошибка BadResponse, ядро считает без коридора, как раньше).
//!
//! Кто вызывает: адаптеры бирж (сейчас venues/mexc/price_band.rs — живой случай 29.11: «коридор цены не прочитан
//! (RateLimited: MEXC /api/v3/ticker/price, 62 из 70)»).
//! От чего зависит: gateway/errors.rs, tokio, rust_decimal.
//! Настройки: нет своих (срок годности передаёт адаптер — venue.price_band_max_age_ms его площадки).

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use rust_decimal::Decimal;
use tokio::sync::Mutex;
use tokio::time::Instant;

use super::errors::GatewayResult;

/// Ответ одного запроса: когда отправлен и цены по символу биржи.
#[derive(Debug, Clone)]
pub struct Batch {
    /// Момент отправки запроса (от него считается возраст).
    pub at: Instant,
    /// Символ биржи → опорная цена (только цены больше нуля — фильтрует адаптер при разборе).
    pub prices: Arc<HashMap<String, Decimal>>,
}

impl Batch {
    /// Возраст ответа (от отправки запроса) в миллисекундах — для строки журнала. Ошибок нет.
    pub fn age_ms(&self) -> u128 {
        self.at.elapsed().as_millis()
    }
}

/// Кэш одной биржи (один на адаптер — static в файле адаптера).
pub struct RefPrices {
    slot: Mutex<Option<Batch>>,
}

impl Default for RefPrices {
    fn default() -> Self {
        Self::new()
    }
}

impl RefPrices {
    /// Пустой кэш (для static). Ошибок нет.
    pub const fn new() -> Self {
        Self {
            slot: Mutex::const_new(None),
        }
    }

    /// Что делает: цены всех пар не старше max_age — из кэша или новым запросом fetch (одним на всех ждущих).
    /// Принимает: срок годности, запрос (отдаёт символ → цена). Возвращает: Batch. Ошибки: ошибка fetch (в кэш не
    /// пишется).
    pub async fn get<F, Fut>(&self, max_age: Duration, fetch: F) -> GatewayResult<Batch>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = GatewayResult<HashMap<String, Decimal>>>,
    {
        let mut slot = self.slot.lock().await;
        if let Some(b) = slot.as_ref()
            && b.at.elapsed() <= max_age
        {
            return Ok(b.clone());
        }
        let at = Instant::now();
        let prices = fetch().await?;
        let b = Batch {
            at,
            prices: Arc::new(prices),
        };
        *slot = Some(b.clone());
        Ok(b)
    }
}
