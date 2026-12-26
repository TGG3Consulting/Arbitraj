//! Файл: tests/band_low_688.rs
//! Что проверяет: решение 688 — что биржа сказала о нижнем пределе цены. По ЗАПИСЯМ: HTX (tests/data/sell_band_521), BingX (текст,
//! tests/data/deod_2026-12-23), MEXC (tests/data/mexc_price_range_2026-11-13, числа нет). Коды и тексты остальных бирж и виды чисел —
//! проверка механизма, составлено по документации (ссылки — errors.rs каждой биржи).
//! Кто вызывает: cargo test. От чего зависит: arb::venues::{band_low, <биржа>::errors}.

use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::venues::band_low::{Low, any_price, number_after};
use arb::venues::{binance, bingx, bitget, bybit, coinex, htx, kucoin, mexc, okx, phemex, poloniex, xt};
use rust_decimal::Decimal;
use serde_json::Value;

fn at(s: &str) -> Low {
    Low::At(s.parse::<Decimal>().unwrap())
}

fn file(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(format!("tests/data/{path}")).unwrap()).unwrap()
}

/// Записанные отказы HTX: число — ровно из текста.
#[test]
fn htx_recorded_refusals_name_the_limit() {
    for (name, want) in [("mcrt", "0.0000615"), ("4stock", "0.00116")] {
        let b = file(&format!("sell_band_521/htx_sell_reject_{name}.json"))["body"].clone();
        let (code, msg) = (b["err-code"].as_str().unwrap(), b["err-msg"].as_str().unwrap());
        let e = htx::errors::from_code(200, code, msg, htx::errors::Op::Trade, &b.to_string());
        assert_eq!((e.code, htx::errors::low(&e)), (ErrorCode::PriceOutOfRange, at(want)), "{msg}");
    }
}

fn bing(msg: &str) -> GatewayError {
    bingx::errors::from_code(100440, msg, bingx::errors::Op::Trade, "{}")
}

/// Записанный текст BingX: берётся нижняя граница, а не верхняя, цена заявки или опора.
#[test]
fn bingx_recorded_text_names_the_lower_limit() {
    let all = file("deod_2026-12-23/errors.json");
    let msg = all["price"]["msg"].as_str().unwrap();
    assert_eq!(bingx::errors::low(&bing(msg)), at("0.003025"), "{msg}");
    let v = &all["volume"];
    let volume = bingx::errors::from_code(v["code"].as_i64().unwrap(), v["msg"].as_str().unwrap(), bingx::errors::Op::Trade, "{}");
    assert_eq!(bingx::errors::low(&volume), Low::No);
    // Проверка механизма: верхний предел — не наше; числа нет — «без числа».
    assert_eq!(bingx::errors::low(&bing(&msg.replace("to low", "to high"))), Low::No);
    assert_eq!(bingx::errors::low(&bing("entrustPrice to low")), Low::Unnamed);
    // Текст справочника кодов: сторона не названа.
    let doc = "Order price deviates too much from market price, triggering price protection. Adjust the price.";
    assert_eq!(bingx::errors::low(&bing(doc)), Low::Unnamed);
}

/// Записанный отказ MEXC: предел нарушен, числа нет.
#[test]
fn mexc_recorded_refusal_has_no_number() {
    let v = file("mexc_price_range_2026-11-13/order_30087.json");
    let (code, msg) = (v["code"].as_i64().unwrap(), v["msg"].as_str().unwrap());
    let e = mexc::errors::from_code(code, msg, mexc::errors::Op::Trade, &v.to_string());
    assert_eq!((e.code, any_price(&e)), (ErrorCode::PriceOutOfRange, Low::Unnamed));
}

/// Коды остальных бирж: нижний предел, верхний предел, покупка, чужой код.
#[test]
fn documented_codes() {
    let by = |code, msg: &str| bybit::errors::low(&bybit::errors::from_code(code, msg, bybit::errors::Op::Trade, "{}"));
    assert_eq!(by(170194, "Sell order price cannot be lower than 0.1234."), at("0.1234"));
    // Тексты таблицы Error Codes: 170371 — нижний предел (число на месте «{}»), 170372 — верхний.
    assert_eq!(by(170371, "Order price cannot be lower than 0.1234, the price limitation"), at("0.1234"));
    assert_eq!(by(170371, "Order price cannot be lower than {}, the price limitation"), Low::Unnamed);
    assert_eq!(by(170372, "Order price cannot be higher than 0, the price limitation"), Low::No);
    assert_eq!(by(170193, "Buy order price cannot be higher than 5."), Low::No);
    assert_eq!(by(170192, "Order price cannot be higher than 5 ."), Low::No);
    assert_eq!(by(170121, "Invalid symbol."), Low::No);
    let local = GatewayError::new(ErrorCode::PriceOutOfRange, None, "CAKEUSDT: цена продажи 1 ниже предела Bybit sellLmt 1.8");
    assert_eq!(bybit::errors::low(&local), Low::Unnamed, "местный отказ — предел спросим у биржи");

    let state = |code, why: &str| GatewayError::new(code, None, "Bybit: ордер 9 отклонён").with_raw(format!(r#"{{"rejectReason":"{why}"}}"#));
    assert_eq!(bybit::errors::low(&state(ErrorCode::OrderRejected, "EC_ReachRiskPriceLimit")), Low::Unnamed);
    assert_eq!(bybit::errors::low(&state(ErrorCode::OrderNotFilled, "EC_ReachRiskPriceLimit")), Low::Unnamed);
    for code in [ErrorCode::OrderRejected, ErrorCode::OrderNotFilled] {
        assert_eq!(bybit::errors::low(&state(code, "EC_NoImmediateQtyToFill")), Low::No);
    }
    assert_eq!(bybit::errors::low(&state(ErrorCode::OutcomeUnknown, "EC_ReachRiskPriceLimit")), Low::No);

    let ku = |code: &str| kucoin::errors::from_code(code, "User price is below the protection price", kucoin::errors::Op::Trade, "{}");
    assert_eq!((ku("102429").code, kucoin::errors::low(&ku("102429"))), (ErrorCode::OrderRejected, Low::Unnamed));
    assert_eq!([kucoin::errors::low(&ku("102429 (HTTP 503)")), kucoin::errors::low(&ku("200004"))], [Low::No; 2]);

    let ok = |code: &str, msg: &str| okx::errors::low(&okx::errors::from_code(code, msg, okx::errors::Op::Trade, "{}"));
    assert_eq!(ok("51138", "The lowest price limit for sell orders is 60.15."), at("60.15"));
    assert_eq!(ok("51006", "Order price is not within the price limit (max buy price: 2, min sell price: 1)"), Low::Unnamed);
    assert_eq!(ok("51137", "The highest price limit for buy orders is 60.76."), Low::No);
    assert_eq!(ok("51000", "Parameter px error"), Low::No);

    let bg = |code: &str, msg: &str| bitget::errors::low(&bitget::errors::from_code(400, code, msg, bitget::errors::Op::Trade, "{}"));
    assert_eq!(bg("43008", "The current order price cannot be less than 2.25USDT"), at("2.25"));
    assert_eq!(bg("43040", "Minimum price limit exceeded 2.25"), at("2.25"));
    assert_eq!(bg("43040", "Minimum price limit exceeded"), Low::Unnamed);
    for upper in ["43009", "43039", "40815"] {
        assert_eq!(bg(upper, "The current order price exceeds the limit 2.25USDT"), Low::No, "{upper}");
    }
    assert_eq!(bg("40816", "The order price is lower than the lowest selling price"), Low::No, "ниже лучшего продавца");

    let ph = |status, code: &str| phemex::errors::from_code(status, code, "x", phemex::errors::Op::Trade, "{}");
    assert_eq!((ph(200, "11055").code, phemex::errors::low(&ph(200, "11055"))), (ErrorCode::OrderRejected, Low::Unnamed));
    assert_eq!(phemex::errors::low(&ph(200, "11053")), Low::No);
    assert_eq!(phemex::errors::low(&ph(500, "11055")), Low::No, "сбой биржи — исход неизвестен");
    // Отказ в поле bizError ответа постановки.
    let biz = phemex::trade::accepted(&serde_json::json!({"bizError": 11055, "ordStatus": "Rejected"})).unwrap_err();
    assert_eq!((biz.code, phemex::errors::low(&biz)), (ErrorCode::OrderRejected, Low::Unnamed));

    let po = |code: &str| poloniex::errors::low(&poloniex::errors::from_code(400, code, "x", poloniex::errors::Op::Trade, "{}"));
    assert_eq!([po("21311"), po("21310"), po("21356")], [Low::Unnamed, Low::No, Low::No]);
    let local = GatewayError::new(ErrorCode::PriceOutOfRange, None, "CAKE_USDT: цена продажи 1 ниже lowestAsk 1.8");
    assert_eq!(poloniex::errors::low(&local), Low::Unnamed);

    let max = "Buy price cannot be higher than 5 USDT";
    let hx = htx::errors::from_code(200, "order-limitorder-price-max-error", max, htx::errors::Op::Trade, "{}");
    assert_eq!((hx.code, htx::errors::low(&hx)), (ErrorCode::PriceOutOfRange, Low::No));
}

/// Биржи без числа и без стороны: любой «цена вне диапазона»; при HTTP 5XX код другой — не наше (дополнение 268).
#[test]
fn codes_without_a_number() {
    let msg = "Filter failure: PERCENT_PRICE";
    let bn = binance::errors::from_code(-1013, msg, binance::errors::Op::Trade, "{}");
    assert_eq!(any_price(&bn), Low::Unnamed);
    assert_eq!(any_price(&bn.no_price_range()), Low::No, "5XX");
    let lot = binance::errors::from_code(-1013, "Filter failure: LOT_SIZE", binance::errors::Op::Trade, "{}");
    assert_eq!(any_price(&lot), Low::No);
    for code in ["3606", "3615", "3616", "3617", "3618", "3632", "3633"] {
        assert_eq!(any_price(&coinex::errors::from_code(code, "x", coinex::errors::Op::Trade, "{}")), Low::Unnamed, "{code}");
    }
    assert_eq!(any_price(&coinex::errors::from_code("3627", "x", coinex::errors::Op::Trade, "{}")), Low::No);
    let x = |code: &str| xt::errors::low(&xt::errors::from_code(code, "", xt::errors::Op::Trade, "{}"));
    assert_eq!([x("ORDER_F0504"), x("ORDER_F0401")], [Low::Unnamed; 2], "низ продажи; сторона не названа");
    for code in ["ORDER_F0501", "ORDER_F0502", "ORDER_F0503", "ORDER_F0601", "ORDER_001"] {
        assert_eq!(x(code), Low::No, "{code}");
    }
}

/// Проверка механизма: виды чисел в тексте.
#[test]
fn numbers_in_the_text() {
    let n = |tail: &str| number_after(&format!("not lower than{tail}"), "lower than").map(|v| v.normalize().to_string());
    let some = |s: &str| Some(s.to_string());
    assert_eq!(n(" 0.00116 USDT"), some("0.00116"));
    assert_eq!(n(" 0.00116."), some("0.00116"), "точка в конце фразы");
    assert_eq!(n(" 5"), some("5"));
    assert_eq!(n(" 1.26e-05 USDT"), some("0.0000126"));
    assert_eq!(n(" 6.15E-5."), some("0.0000615"));
    assert_eq!(n(" 2E+1"), some("20"));
    assert_eq!(n(" 0.0082USDT"), some("0.0082"), "монета вплотную");
    assert_eq!(n(" 0.0082EUR"), some("0.0082"), "E — не степень");
    assert_eq!(n(" 0.5e"), some("0.5"));
    assert_eq!(n("0.003025,minDivergeRatio:0.2"), some("0.003025"), "запятая между полями");
    for bad in [" 1,234.5", " 98%", " 98 %", " -5", " 0", " 0.00", "", " the price limitation", " 1.2.3", " 1e400"] {
        assert_eq!(n(bad), None, "{bad:?}");
    }
    assert_eq!(number_after("no key 5", "lower than"), None);
}
