//! Файл: venues/own_id_tests.rs
//! Что проверяет: решение 770, П6.2 (У1) — какой ответ биржи на ордер обмена считается отказом: после него ядро ставит новый ордер. Список отказов каждой биржи
//! записан здесь отдельно от кода. Проверяются все коды, которые вообще встречаются в errors.rs биржи (и в пояснениях), поэтому лишний, убранный или перенесённый
//! в отказы код виден. Сети нет: ответ проходит те же from_code, exact и refused, что в trade.rs.
//! Кто вызывает: cargo test. От чего зависит: venues/<биржа>/errors.rs, own_id.rs. Настройки: нет.

use std::collections::BTreeSet;

use rust_decimal::Decimal;
use serde_json::json;

use crate::core::types::{Asset, Cash, OwnPx, Side, TradeRequest, VenueId};
use crate::gateway::errors::{ErrorCode, GatewayError};

use super::own_id::refused;
use super::{binance, bingx, bitget, bybit, gate, htx, kraken, kucoin, mexc, okx, phemex, poloniex, xt};

/// Ордер обмена: ID дало ядро.
fn swap() -> TradeRequest {
    TradeRequest {
        venue: VenueId("биржа".into()),
        asset: Asset { ticker: "USDC".into(), chain: None, contract: None },
        side: Side::Buy,
        qty: Decimal::TEN,
        worst_price: OwnPx::for_test(Decimal::ONE),
        deal_id: "сделка".into(),
        route: None,
        exit_position: false,
        remeasure: None,
        cash: Cash::Base,
        client_id: Some("свой".into()),
    }
}

/// Ответ биржи с этим кодом, как его отдаёт разбор ответа. None — у биржи коды числом, а это не число.
fn answer(v: &str, code: &str) -> Option<GatewayError> {
    let n = code.parse::<i64>();
    let m = "refused";
    Some(match v {
        "binance" => binance::errors::from_code(n.ok()?, m, binance::errors::Op::Trade, &json!({"code": code.parse::<i64>().ok()?}).to_string()),
        "bingx" => bingx::errors::from_code(n.ok()?, m, bingx::errors::Op::Trade, "{}"),
        "bitget" => bitget::errors::from_code(400, code, m, bitget::errors::Op::Trade, "{}"),
        "bybit" => bybit::errors::from_code(n.ok()?, m, bybit::errors::Op::Trade, "{}"),
        "gate" => gate::errors::from_label(400, code, m, gate::errors::Op::Trade, &json!({"label": code}).to_string()),
        "htx" => htx::errors::from_code(200, code, m, htx::errors::Op::Trade, "{}"),
        "kraken" => kraken::errors::from_errors(&[code.to_string()], kraken::errors::Op::Trade, &json!({"error": [code]}).to_string()),
        "kucoin" => kucoin::errors::from_code(code, m, kucoin::errors::Op::Trade, "{}"),
        "mexc" => mexc::errors::from_code(n.ok()?, m, mexc::errors::Op::Trade, "{}"),
        "okx" => okx::errors::from_code(code, m, okx::errors::Op::Trade, "{}"),
        "phemex" => phemex::errors::from_code(200, code, m, phemex::errors::Op::Trade, "{}"),
        "poloniex" => poloniex::errors::from_code(400, code, m, poloniex::errors::Op::Trade, "{}"),
        "xt" => xt::errors::from_code(code, m, xt::errors::Op::Trade, "{}"),
        _ => panic!("{v}"),
    })
}

/// То же, что делает с отказом trade.rs биржи.
fn told(v: &str, e: GatewayError, req: &TradeRequest) -> ErrorCode {
    let (e, firm): (GatewayError, fn(&GatewayError) -> bool) = match v {
        "binance" => (e, binance::errors::firm),
        "bingx" => (e, bingx::errors::firm),
        "bitget" => (bitget::errors::exact(e, req), bitget::errors::firm),
        "bybit" => (bybit::errors::exact(e, req), bybit::errors::firm),
        "gate" => (e, gate::errors::firm),
        "htx" => (e, htx::errors::firm),
        "kraken" => (kraken::errors::exact(e, req), kraken::errors::firm),
        "kucoin" => (kucoin::errors::exact(e, req), kucoin::errors::firm),
        "mexc" => (e, mexc::errors::firm),
        "okx" => (okx::errors::exact(e, req), okx::errors::firm),
        "phemex" => (e, phemex::errors::firm),
        "poloniex" => (e, poloniex::errors::firm),
        _ => (xt::errors::exact(e, req), xt::errors::firm),
    };
    let e = refused(e, req, firm);
    assert!(!e.unsent, "{v}: биржа ответила — ордер отправлялся: {e:?}");
    e.code
}

/// Биржа, её errors.rs, отказы (новый ордер ставить можно), дубли своего ID, прочие коды для проверки. «*» в конце — любой код с таким началом.
type Row = (&'static str, &'static str, &'static [&'static str], &'static [&'static str], &'static [&'static str]);

const TABLE: [Row; 13] = [
    (
        "binance",
        include_str!("binance/errors.rs"),
        &["-1022", "-2014", "-2015", "-1002", "-1021", "-1003", "-1015", "-2010", "-1013", "-11.."],
        &[],
        &["-1000", "-1001", "-1006", "-1007", "-1008", "-1016", "-2011", "-2013"],
    ),
    (
        "bingx",
        include_str!("bingx/errors.rs"),
        &["100001", "100412", "100413", "100004", "100419", "100410", "100202", "100440", "100441", "100421", "100490", "101402", "100400"],
        &[],
        &["100404", "100437", "100500", "100503", "100204"],
    ),
    (
        "bitget",
        include_str!("bitget/errors.rs"),
        &[
            "429", "43012", "50020", "45002", "50046", "50047", "43008", "43009", "43039", "43040", "40815", "40816", "43006", "43010", "43037", "31022",
            "45110", "45111", "45114", "43007", "43038", "45112", "45113", "43005", "43028", "45115", "45035", "42016", "31019", "31021", "40102", "50024",
            "50025", "50026", "50027", "50028", "50030", "50065", "45043",
        ],
        &["43118"],
        &["45034", "50060", "40010", "40015", "40725", "45001", "45057", "00001"],
    ),
    (
        "bybit",
        include_str!("bybit/errors.rs"),
        &[
            "10003", "10004", "10007", "-2015", "33004", "10002", "-1", "10005", "10008", "10009", "10024", "10027", "10028", "131004", "131090", "131091",
            "131092", "10010", "10006", "170005", "170222", "110004", "110007", "110012", "170131", "131212", "131228", "131085", "170192", "170193", "170194",
            "170371", "170372", "170033", "170136", "170140", "110094", "110017", "170124", "170381", "170382", "170341", "170134", "170137", "170148", "170132",
            "170133", "110003", "110120", "110121", "170121", "170151", "170157", "10029", "170130", "170210",
        ],
        &["170141", "110072"],
        &["429", "10000", "10016", "170007", "170146", "170035", "170149", "10014", "110079", "700021", "170213", "110001", "170143"],
    ),
    (
        "gate",
        include_str!("gate/errors.rs"),
        &[
            "INVALID_CREDENTIALS", "INVALID_KEY", "INVALID_SIGNATURE", "MISSING_REQUIRED_HEADER", "REQUEST_EXPIRED", "IP_FORBIDDEN", "READ_ONLY", "FORBIDDEN",
            "ACCOUNT_LOCKED", "API_WITHDRAW_DISABLED", "TOO_MANY_REQUESTS", "TOO_FAST", "BALANCE_NOT_ENOUGH", "QUANTITY_NOT_ENOUGH", "INVALID_PRECISION",
            "INVALID_CURRENCY", "INVALID_CURRENCY_PAIR", "AMOUNT_TOO_LITTLE", "AMOUNT_TOO_MUCH",
        ],
        &[],
        &["ORDER_EXISTS", "REPEATED_CREATION", "DUPLICATE_REQUEST", "TOO_BUSY", "SERVER_ERROR", "INTERNAL"],
    ),
    (
        "htx",
        include_str!("htx/errors.rs"),
        &[
            "login-required", "api-signature-not-valid", "1002", "1003", "order-accountbalance-error", "order-limitorder-price-min-error",
            "order-limitorder-price-max-error", "order-value-min-error", "order-orderprice-precision-error", "order-orderamount-precision-error",
            "order-invalid-price", "order-type-invalid", "base-symbol-trade-disabled", "order-disabled",
        ],
        &["invalid-client-order-id"],
        &["base-system-error", "500", "order-disabled-x"],
    ),
    (
        "kraken",
        include_str!("kraken/errors.rs"),
        &[
            "EGeneral:Invalid arguments*", "EGeneral:Temporary lockout*", "EAPI:Invalid nonce*", "EOrder:Order minimum not met*", "EOrder:Cost minimum not met*",
            "EOrder:Tick size check failed*", "EOrder:Invalid price*", "EService:Market in cancel_only mode*", "EService:Market in post_only mode*",
            "EAPI:Invalid key*", "EAPI:Invalid signature*", "EGeneral:Permission denied*", "EOrder:Insufficient funds*", "EAPI:Rate limit exceeded*",
            "EOrder:Rate limit exceeded*", "EOrder:Orders limit exceeded*", "EOrder:Domain rate limit exceeded*", "EService: Throttled*",
        ],
        &[],
        &["EService:Deadline elapsed", "EGeneral:Internal error", "EService:Unavailable", "EService:Busy", "EOrder:Made up"],
    ),
    (
        "kucoin",
        include_str!("kucoin/errors.rs"),
        &[
            "400001", "400002", "400003", "400004", "400005", "400006", "400007", "411100", "400700", "400500", "200009", "429000", "200004", "102421", "115007",
            "102429", "102435", "102434", "102427", "200003", "200001", "400600", "600203", "900001", "400200", "400100",
        ],
        &["102426"],
        &["500000", "230005", "400800", "102425"],
    ),
    (
        "mexc",
        include_str!("mexc/errors.rs"),
        &[
            "10072", "700001", "700002", "602", "700003", "10073", "700007", "401", "30020", "70011", "30035", "60005", "700006", "429", "10101", "30004", "30005",
            "11444", "30087", "30002", "30003", "30029", "30032", "10096", "10097", "10095", "10102", "10007", "30014", "30021", "30000", "30001", "30016", "30018",
            "30019", "30027", "30028", "30041", "33333", "44444", "700004", "700005", "700008",
        ],
        &[],
        &["500", "503", "504", "20002", "730000", "30010", "30025", "-2011"],
    ),
    (
        "okx",
        include_str!("okx/errors.rs"),
        &[
            "50101", "50103", "50104", "50105", "50111", "50113", "50114", "50119", "50102", "50112", "50121", "50100", "50120", "58004", "51155", "58100",
            "58101", "58104", "50011", "50040", "50061", "58102", "58350", "51008*", "51006", "51137", "51138", "51001", "51020", "51121",
        ],
        &["51016"],
        &["50013", "50001", "50004", "50026", "51603"],
    ),
    (
        "phemex",
        include_str!("phemex/errors.rs"),
        &["11001", "11100", "11101", "11105", "11106", "11053", "11055", "11056", "11058", "11114", "11115"],
        &["11085"],
        &["10001", "11033", "19999"],
    ),
    (
        "poloniex",
        include_str!("poloniex/errors.rs"),
        &[
            "21709", "21310", "21311", "21322", "21330", "21350", "21335", "21336", "21337", "21340", "21341", "21351", "21352", "21353", "21354", "21356",
        ],
        &["21312"],
        &["500", "603", "415", "24201", "21301"],
    ),
    (
        "xt",
        include_str!("xt/errors.rs"),
        &[
            "AUTH_001", "AUTH_002", "AUTH_003", "AUTH_004", "AUTH_005", "AUTH_006", "AUTH_007", "AUTH_101", "AUTH_102", "AUTH_103", "AUTH_104", "AUTH_105",
            "AUTH_106", "ORDER_002", "WITHDRAW_011", "FUND_002", "TRANSFER_002", "ORDER_F0501", "ORDER_F0502", "ORDER_F0503", "ORDER_F0504", "ORDER_F0401",
            "ORDER_001", "ORDER_003", "ORDER_008",
        ],
        &[],
        &["GATEWAY_0001", "GATEWAY_0004", "GATEWAY_0099", "COMMON_002", "COMMON_003", "ORDER_004", "ORDER_005"],
    ),
];

/// Код в списке: сам, по началу («*») или в диапазоне −1199…−1100 («-11..»). Пробелы Kraken не в счёт — их не считает и errors.rs.
fn listed(all: &[&str], code: &str) -> bool {
    let short = |s: &str| s.replace(' ', "");
    all.iter().any(|x| match x.strip_suffix('*') {
        _ if *x == "-11.." => code.parse::<i64>().is_ok_and(|n| (-1199..=-1100).contains(&n)),
        Some(head) => short(code).starts_with(&short(head)),
        None => *x == code,
    })
}

/// Всё, что похоже на код, в тексте errors.rs: слова из букв, цифр, «_», «-» и строки в кавычках; числа — с обоими знаками.
fn seen(source: &str) -> BTreeSet<String> {
    let words = source.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-')).map(str::to_string);
    let quoted = source.lines().flat_map(|l| l.split(['"', '«', '»']).skip(1).step_by(2)).map(str::to_string);
    let mut all: BTreeSet<String> = words.chain(quoted).filter(|w| !w.is_empty()).collect();
    let numbers: Vec<i64> = all.iter().filter_map(|w| w.parse().ok()).collect();
    all.extend(numbers.into_iter().flat_map(|n| [n.to_string(), (-n).to_string()]));
    all
}

#[test]
fn refusals_are_the_listed_codes() {
    let req = swap();
    for (v, source, refusals, twins, unclear) in TABLE {
        let named = refusals.iter().chain(twins).chain(unclear).map(|c| c.trim_end_matches('*').to_string());
        let mut codes: BTreeSet<String> = seen(source).into_iter().chain(named).collect();
        if v == "binance" {
            codes.extend((-1300..=-1000).map(|n: i64| n.to_string()));
        }
        let mut n = 0;
        for code in &codes {
            let Some(e) = answer(v, code) else { continue };
            n += 1;
            let got = told(v, e, &req);
            if listed(twins, code) {
                assert_eq!(got, ErrorCode::DuplicateOrderId, "{v} {code}: ордер с этим ID уже есть");
            } else {
                assert_eq!(got != ErrorCode::OutcomeUnknown, listed(refusals, code), "{v} {code}: {got:?}");
                assert_ne!(got, ErrorCode::DuplicateOrderId, "{v} {code}");
            }
        }
        assert!(n > refusals.len() + unclear.len(), "{v}: проверено {n}");
    }
}

/// Binance: дубль ID узнаётся по тексту, код у него общий с отказом.
#[test]
fn binance_duplicate_is_told_by_its_text() {
    let raw = json!({"code": -2010, "msg": "Duplicate order sent."}).to_string();
    let e = binance::errors::from_code(-2010, "Duplicate order sent.", binance::errors::Op::Trade, &raw);
    assert_eq!(told("binance", e, &swap()), ErrorCode::DuplicateOrderId);
}

/// Kraken: в ответе несколько ошибок. Хоть одна не названа отказом — ордер мог встать, какой бы код ни дала первая строка или строка о лимите.
#[test]
fn kraken_believes_a_refusal_only_when_every_line_is_one() {
    let ask = |list: &[&str], limit: bool| {
        let all: Vec<String> = list.iter().map(|x| x.to_string()).collect();
        let mut e = kraken::errors::from_errors(&all, kraken::errors::Op::Trade, &json!({"error": list}).to_string());
        // Так делает reply.rs: лимит — по любой строке, с припиской о паузе.
        if limit {
            e.code = ErrorCode::RateLimited;
            e.message += " — trade на паузе 1000 мс";
        }
        told("kraken", e, &swap())
    };
    for unclear in ["EService:Deadline elapsed", "EGeneral:Internal error", "EService:Unavailable", "EMade:Up"] {
        for clear in ["EOrder:Insufficient funds", "EAPI:Invalid key", "EGeneral:Permission denied", "EOrder:Invalid price"] {
            assert_eq!(ask(&[clear, unclear], false), ErrorCode::OutcomeUnknown, "{clear}; {unclear}");
            assert_eq!(ask(&[unclear, clear], false), ErrorCode::OutcomeUnknown, "{unclear}; {clear}");
        }
        assert_eq!(ask(&[unclear, "EAPI:Rate limit exceeded"], true), ErrorCode::OutcomeUnknown, "{unclear} и лимит");
        assert_eq!(ask(&["EAPI:Rate limit exceeded", unclear], true), ErrorCode::OutcomeUnknown, "лимит и {unclear}");
    }
    assert_eq!(ask(&["EOrder:Insufficient funds", "EOrder:Invalid price"], false), ErrorCode::InsufficientBalance);
    assert_eq!(ask(&["EAPI:Rate limit exceeded"], true), ErrorCode::RateLimited);
}

/// HTTP 403: без кода биржи в теле — защита сайта, ведём как лимит; с кодом — отказ ключу. У обычного ордера коды прежние.
#[test]
fn bare_403_is_not_about_the_key() {
    let usual = TradeRequest { client_id: None, ..swap() };
    for (v, e) in [
        ("binance", binance::errors::from_http(403, "<html>", None, "пауза")),
        ("mexc", mexc::errors::from_http(403, "<html>", None)),
        ("okx", okx::errors::from_http(403, "{}")),
        ("kucoin", kucoin::errors::from_http(403, "")),
        ("bingx", bingx::errors::from_http(403, "<html>")),
    ] {
        assert_eq!(told(v, e.clone(), &usual), ErrorCode::InsufficientPermissions, "{v}");
        assert_eq!(told(v, e, &swap()), ErrorCode::RateLimited, "{v}");
    }
    let named = [
        ("phemex", phemex::errors::from_code(403, "10500", "HTTP 403: no access", phemex::errors::Op::Trade, "{}")),
        ("bitget", bitget::errors::from_code(403, "40014", "Incorrect permissions", bitget::errors::Op::Trade, "{}")),
        ("binance", binance::errors::from_code(-2015, "Invalid API-key, IP, or permissions for action.", binance::errors::Op::Trade, r#"{"code":-2015}"#)),
    ];
    for (v, e) in named {
        assert_eq!(told(v, e, &swap()), ErrorCode::InsufficientPermissions, "{v}");
    }
}

/// Bybit: «мало денег» и «цена вне предела» — свои коды и у тех ответов, которых from_code не выделяет: от них зависит, какого события ждёт обмен.
#[test]
fn bybit_money_and_price_have_their_codes() {
    let code = |c: &str, req: &TradeRequest| told("bybit", answer("bybit", c).unwrap(), req);
    let usual = TradeRequest { client_id: None, ..swap() };
    for c in ["170131", "170033", "110004", "110007", "110012"] {
        assert_eq!(code(c, &swap()), ErrorCode::InsufficientBalance, "{c}");
    }
    for c in ["170132", "170133", "170192", "170371", "110003", "110120", "110121"] {
        assert_eq!(code(c, &swap()), ErrorCode::PriceOutOfRange, "{c}");
    }
    for c in ["170033", "170132", "170133", "110003", "110120", "110121", "170136"] {
        assert_eq!(code(c, &usual), ErrorCode::OrderRejected, "{c}: обычный ордер — как раньше");
    }
    assert_eq!(code("170136", &swap()), ErrorCode::OrderRejected);
}

/// KuCoin: 400100 — и неверный параметр, и нехватка денег. Деньги обмен ждёт, параметр — нет; у обычного ордера ответ прежний.
#[test]
fn kucoin_parameter_code_may_mean_no_money() {
    let usual = TradeRequest { client_id: None, ..swap() };
    let e = |code: &str, text: &str| kucoin::errors::from_code(code, text, kucoin::errors::Op::Trade, "{}");
    for text in ["Insufficient balance", "insufficient balance.", "Balance insufficient!"] {
        assert_eq!(told("kucoin", e("400100", text), &swap()), ErrorCode::InsufficientBalance, "{text}");
        assert_eq!(told("kucoin", e("400100", text), &usual), ErrorCode::OrderRejected, "{text}");
    }
    assert_eq!(told("kucoin", e("400100", "Invalid parameter"), &swap()), ErrorCode::OrderRejected);
    assert_eq!(told("kucoin", e("102435", "Insufficient balance"), &swap()), ErrorCode::OrderRejected, "код не тот");
}

/// Живые ответы BingX 23.12.2026 на создание ордера: объём выше предела — 100400, цена ниже коридора — 100440. На вопрос об ордере 100400 — не отказ ордера.
#[test]
fn bingx_live_refusals() {
    let all: serde_json::Value = serde_json::from_str(include_str!("../../tests/data/deod_2026-12-23/errors.json")).unwrap();
    let e = |name: &str, op| bingx::errors::from_code(all[name]["code"].as_i64().unwrap(), all[name]["msg"].as_str().unwrap(), op, &all[name].to_string());
    let trade = bingx::errors::Op::Trade;
    assert_eq!(told("bingx", e("volume", trade), &swap()), ErrorCode::OrderRejected);
    assert_eq!(told("bingx", e("price", trade), &swap()), ErrorCode::PriceOutOfRange);
    assert_eq!(e("volume", bingx::errors::Op::Other).code, ErrorCode::BadResponse);
}

/// Обычный ордер: единый код тех же ответов прежний.
#[test]
fn usual_order_keeps_its_codes() {
    let usual = TradeRequest { client_id: None, ..swap() };
    for (v, code, was) in [
        ("xt", "GATEWAY_0001", ErrorCode::RateLimited),
        ("okx", "50013", ErrorCode::RateLimited),
        ("bybit", "429", ErrorCode::RateLimited),
        ("bitget", "43012", ErrorCode::OrderRejected),
        ("bybit", "170141", ErrorCode::OrderRejected),
        ("phemex", "98765", ErrorCode::OrderRejected),
    ] {
        assert_eq!(told(v, answer(v, code).unwrap(), &usual), was, "{v} {code}");
    }
    let two = ["EOrder:Insufficient funds".to_string(), "EService:Deadline elapsed".to_string()];
    let e = kraken::errors::from_errors(&two, kraken::errors::Op::Trade, &json!({"error": two}).to_string());
    assert_eq!(told("kraken", e, &usual), ErrorCode::InsufficientBalance);
}

/// Биржа без потока аккаунта говорит об этом сама (silent_balance): иначе обмен, которому не хватило денег, ждал бы события, а его не будет. Проверка — по коду адаптеров:
/// кто отдаёт ядру MarketEvent::Balance, тот не молчит, остальные — молчат.
#[test]
fn silent_adapters_say_so() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/venues");
    let mut seen = 0;
    for v in std::fs::read_dir(dir).unwrap().map(|x| x.unwrap().path()).filter(|x| x.join("mod.rs").is_file()) {
        let main = std::fs::read_to_string(v.join("mod.rs")).unwrap();
        if !main.contains("VenueKind::Cex") {
            continue;
        }
        let files = std::fs::read_dir(&v).unwrap().map(|x| x.unwrap().path()).filter(|x| x.is_file());
        let tells = files.map(|x| std::fs::read_to_string(x).unwrap()).any(|s| s.lines().any(|l| l.contains("MarketEvent::Balance(") && !l.trim_start().starts_with("//")));
        assert_ne!(tells, main.contains("fn silent_balance(&self) -> bool {\n        true\n"), "{}", v.display());
        seen += 1;
    }
    assert_eq!(seen, 14, "все биржи");
}
