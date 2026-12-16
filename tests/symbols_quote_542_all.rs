//! Файл: tests/symbols_quote_542_all.rs
//! Что делает: решение 542 у ВСЕХ 14 бирж — справочник пар помнит валюту, с которой загружен (gateway/symbols_quote.rs):
//! 1) справочник поставлен без валюты (тесты, прогоны replay/) — проверки нет, ответ get как до решения 542;
//! 2) загружен для USDT, настройка venue.quote_asset = USDC — get отвечает StaleData «перечитывается» (правил чужой
//!    валюты нет), ensure_fresh не считает его свежим и перечитывает (refresh без адреса REST — ошибка настройки, сети
//!    нет; до решения 542 здесь было Ok — справочник «свежий» по сроку);
//! 3) валюта совпала — get и ensure_fresh как раньше (только память, без перечитывания).
//!
//! Справочник пустой (пар нет): проверяется метка валюты, правила пар — в tests/symbols_quote_542.rs на записанных
//! ответах бирж. Без сети и секретов.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/quote542_common, arb::venues::*::symbols, arb::gateway::errors.

mod quote542_common;

use std::collections::HashMap;

use chrono::Utc;
use serde_json::json;

use arb::gateway::errors::ErrorCode;
use quote542_common as c;

/// Шаги 1–3 шапки для одной биржи. Принимает: окружение, имя площадки, Ctx, модуль адаптера, пустой справочник
/// в форме load этой биржи.
macro_rules! venue_case {
    ($e:expr, $id:literal, $ctx:expr, $m:ident, $empty:expr) => {{
        let e = $e;
        let ctx = $ctx;
        c::set(e, $id, "venue.symbols_refresh_s", json!(3600)).await;
        c::set(e, $id, "venue.quote_asset", json!("USDC")).await;
        let s = arb::venues::$m::symbols::Symbols::default();
        // 1) Без метки валюты — как до решения 542: пары нет — BadResponse, а не StaleData.
        s.load($empty, Utc::now());
        let err = s.get(&ctx, "CAKE").unwrap_err();
        assert_eq!(err.code, ErrorCode::BadResponse, "{}: {}", $id, err.message);
        s.ensure_fresh(&ctx).await.expect($id);
        // 2) Загружен для USDT, настройка USDC — справочник чужой.
        s.quote.set("USDT");
        let err = s.get(&ctx, "CAKE").unwrap_err();
        assert_eq!(err.code, ErrorCode::StaleData, "{}: {}", $id, err.message);
        assert!(err.message.contains("перечитывается"), "{}: {}", $id, err.message);
        assert!(err.message.contains("USDT") && err.message.contains("USDC"), "{}", err.message);
        assert_eq!(err.venue.as_ref().map(|v| v.0.as_str()), Some($id));
        let err = s.ensure_fresh(&ctx).await.unwrap_err();
        assert_ne!(err.code, ErrorCode::StaleData, "{}: перечитывание начато: {}", $id, err.message);
        // Перечитывание не удалось — метка прежняя, правил чужой валюты по-прежнему нет.
        assert_eq!(s.get(&ctx, "CAKE").unwrap_err().code, ErrorCode::StaleData, $id);
        // 3) Валюта совпала — как раньше.
        c::set(e, $id, "venue.quote_asset", json!("USDT")).await;
        let err = s.get(&ctx, "CAKE").unwrap_err();
        assert_eq!(err.code, ErrorCode::BadResponse, "{}: {}", $id, err.message);
        s.ensure_fresh(&ctx).await.expect($id);
        // Настройку очистили — справочник USDT тоже не текущий.
        e.settings
            .set("venue.quote_asset", arb::settings::scope::Scope::Venue($id.into()), None, "тест")
            .await
            .unwrap();
        assert_eq!(s.get(&ctx, "CAKE").unwrap_err().code, ErrorCode::StaleData, $id);
    }};
}

#[tokio::test]
async fn every_venue_marks_symbols_with_quote() {
    let e = c::env("all").await;
    let e = &e;
    venue_case!(e, "gate", c::gate(e), gate, HashMap::new());
    venue_case!(e, "binance", c::binance(e), binance, HashMap::new());
    venue_case!(e, "bingx", c::bingx(e), bingx, HashMap::new());
    venue_case!(e, "bitget", c::bitget(e), bitget, HashMap::new());
    venue_case!(e, "bybit", c::bybit(e), bybit, HashMap::new());
    venue_case!(e, "coinex", c::coinex(e), coinex, HashMap::new());
    venue_case!(e, "htx", c::htx(e), htx, HashMap::new());
    venue_case!(e, "kraken", c::kraken(e), kraken, HashMap::new());
    venue_case!(e, "kucoin", c::kucoin(e), kucoin, HashMap::new());
    venue_case!(e, "mexc", c::mexc(e), mexc, HashMap::new());
    venue_case!(e, "okx", c::okx(e), okx, HashMap::new());
    let empty = || arb::venues::phemex::symbols::Parsed {
        pairs: HashMap::new(),
        scales: HashMap::new(),
        skipped: vec![],
    };
    venue_case!(e, "phemex", c::phemex(e), phemex, empty());
    venue_case!(e, "poloniex", c::poloniex(e), poloniex, HashMap::new());
    venue_case!(e, "xt", c::xt(e), xt, HashMap::new());
}
