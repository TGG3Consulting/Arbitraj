//! Файл: tests/multicur_orders_770.rs
//! Что проверяет: решение 770 (критик П2.1, О1 и О2) — денежные пути второй пары у тринадцати бирж настоящими адаптерами: кадр потока идёт
//! в стакан своей пары, продажа лимитная и рыночная — в символ своей пары, исполненный ордер несёт свои сумму и валюту комиссии, ордер с
//! потерянным ответом находится и после того, как его валюта ушла из набора ядра; порог защиты KuCoin — своей пары; продажа после
//! перезапуска до первой подписки — повтор, а не человек; второй валюты у биржи нет — одна основная, как раньше.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_pairs_common, band_688_common, cex_public_common}, common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod multicur_pairs_common;

use std::time::Duration;

use arb::core::op_error::OpError;
use arb::core::types::{Cash, Pair, Side, TradeStatus};
use arb::gateway::errors::ErrorCode;
use arb::gateway::events::MarketEvent;
use arb::gateway::frozen::QuoteSnapshot;
use arb::settings::value::Scope;
use rust_decimal::Decimal;
use serde_json::json;

use band_688_common as bench;
use multicur_pairs_common::{BASE, MULTI, Shop, coin, feed, listing, live, named, pair, replies, row, shop, swap, swap_row, symbol, three};

const BOTH: [&str; 2] = ["USDT", "USDC"];

/// Пара монеты к этой валюте.
fn of(v: &str, quote: &str) -> Pair {
    pair(coin(v), if quote == "USDT" { BASE } else { named(quote) })
}

/// Стакан потока пары, когда он и ставка пришли.
async fn snapshot(s: &Shop, on: &Pair) -> QuoteSnapshot {
    let mut why = String::new();
    for _ in 0..600 {
        match s.x.quote_snapshot(on, Side::Sell).await {
            Ok(q) => return q,
            Err(e) => why = e.message,
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{} {on}: стакана потока нет: {why}", s.v);
}

fn num(x: Decimal) -> String {
    x.normalize().to_string()
}

/// Кадры записаны вперемешку в одном соединении: и ядру, и в память адаптера каждый стакан приходит под своей парой.
#[tokio::test]
async fn frame_goes_to_its_pair() {
    for v in MULTI {
        let s = live("frames", v).await;
        let (mut rx, _, _) = s.subscribe(three(v), &BOTH).await;
        // Что пришло ядру: у каждой пары — уровни только из её кадров.
        let text = |quote: &str| {
            let mine = symbol(v, coin(v), quote);
            feed::frames(v).into_iter().filter(|f| f.symbol == mine).map(|f| f.text).collect::<Vec<_>>()
        };
        let own = |levels: &[arb::core::types::PriceLevel], quote: &str| {
            // У Kraken и Phemex уровни стакана приходят в разных кадрах пары; у Phemex числа — в масштабе.
            let wire = |x: Decimal| bench::wire(v, &num(x));
            levels.iter().all(|l| text(quote).iter().any(|t| t.contains(&wire(l.price)) && t.contains(&wire(l.qty))))
        };
        let mut seen: Vec<Cash> = vec![];
        while seen.len() < 2 {
            let e = tokio::time::timeout(Duration::from_secs(20), rx.recv()).await.unwrap_or_else(|_| panic!("{v}: пришли только {seen:?}"));
            let MarketEvent::Book(b) = e.expect("канал жив") else { continue };
            // Кадр пары обмена (записан у BingX и Poloniex) приходит под своей парой.
            if b.asset.ticker != coin(v) {
                let on = multicur_pairs_common::swap(v);
                assert_eq!((b.asset.ticker.as_str(), &b.cash), (on.ticker.as_str(), on.cash()), "{v}");
                continue;
            }
            let quote = if b.cash == BASE { "USDT" } else { "USDC" };
            assert_eq!((b.asset.ticker.as_str(), &b.cash), (coin(v), of(v, quote).cash()), "{v}");
            let other = if quote == "USDT" { "USDC" } else { "USDT" };
            assert!(own(&b.bids, quote) && own(&b.asks, quote) && !own(&b.bids, other), "{v} {quote}: {:?}", b.bids);
            if !seen.contains(&b.cash) {
                seen.push(b.cash);
            }
        }
        for quote in BOTH {
            let q = snapshot(&s, &of(v, quote)).await;
            let b = q.book().unwrap();
            assert_eq!(&b.cash, of(v, quote).cash(), "{v}");
            assert!(own(&b.bids, quote), "{v} {quote}: {:?}", b.bids);
        }
    }
}

/// Продажа лимитная и рыночная: символ, сумма, средняя цена и валюта комиссии — своей пары.
#[tokio::test]
async fn sell_and_market_sell_use_own_pair() {
    for v in MULTI {
        let s = shop("sell", v).await;
        let _rx = s.subscribe(three(v), &BOTH).await;
        replies::accept(&s.e, v);
        for quote in BOTH {
            let (on, f) = (of(v, quote), replies::fact(quote));
            for market in [false, true] {
                let req = s.ask(&on, Side::Sell);
                let r = if market { s.x.trade_market_sell(req).await } else { s.x.trade(req).await };
                let r = r.unwrap_or_else(|e| panic!("{v} {on} рыночная {market}: {}", e.message));
                let sent = s.orders();
                let last = sent.last().unwrap();
                assert!(s.has(last, coin(v), quote), "{v} {on}: {last}");
                assert_eq!(last.to_lowercase().contains("market"), market, "{v}: {last}");
                let sum: Decimal = f.sum.parse().unwrap();
                assert_eq!((r.status, r.filled_qty, r.avg_price * r.filled_qty), (TradeStatus::Filled, Decimal::ONE_HUNDRED, sum), "{v} {on}");
                assert_eq!((&r.request.cash, r.venue_ref.as_str()), (on.cash(), f.id), "{v} {on}");
                assert_eq!(r.fees.iter().map(|x| (x.asset.as_str(), num(x.amount))).collect::<Vec<_>>(), [(quote, f.fee.to_string())], "{v} {on}");
            }
        }
        assert_eq!(s.orders().len(), 4, "{v}");
    }
}

/// Ответ на ордер X/USDC потерян, затем USDC ушла из набора ядра и справочник перечитан без неё: ордер найден по своему ID.
#[tokio::test]
async fn lost_reply_is_found_after_currency_left() {
    for v in MULTI {
        let s = shop("lost", v).await;
        let _rx = s.subscribe(three(v), &BOTH).await;
        replies::lose(&s.e, v);
        let (on, f) = (of(v, "USDC"), replies::fact("USDC"));
        let e = s.x.trade(s.ask(&on, Side::Sell)).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::OutcomeUnknown, "{v}: {}", e.message);
        let p = *e.pending.unwrap_or_else(|| panic!("{v}: нет «чем найти»"));
        assert_eq!(p.symbol.as_deref(), Some(symbol(v, coin(v), "USDC").as_str()), "{v}");
        s.set("venue.symbols_refresh_s", json!(1)).await;
        listing(&s.e, v, vec![row(v, coin(v), "USDT"), swap_row(v), row(v, coin(v), "USDC")]);
        let read = s.listings();
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let _rx = s.subscribe(vec![of(v, "USDT")], &["USDT"]).await;
        assert!(s.listings() > read, "{v}: справочник перечитан");
        assert_eq!(s.x.quote_snapshot(&on, Side::Sell).await.err().unwrap().code, ErrorCode::NotApplicable, "{v}: USDC ушла");
        replies::known(&s.e, v, "USDC", p.client_id.as_deref().unwrap());
        let r = s.x.resolve_trade(s.ask(&on, Side::Sell), &p).await.unwrap_or_else(|e| panic!("{v}: {}", e.message)).expect(v);
        assert_eq!((r.status, r.venue_ref.as_str(), &r.request.cash), (TradeStatus::Filled, f.id, on.cash()), "{v}");
        assert_eq!(r.fees.iter().map(|x| (x.asset.as_str(), num(x.amount))).collect::<Vec<_>>(), [("USDC", f.fee.to_string())], "{v}");
        assert_eq!(s.orders().len(), 1, "{v}: второго ордера нет");
    }
}

/// О1: после перезапуска набора валют у адаптера ещё нет. Продажа во второй валюте — «данных ещё нет», повтор безопасен; ордер не ушёл.
/// После подписки она уходит. Валюты нет в полученном наборе — отказ «не применимо».
#[tokio::test]
async fn named_order_before_first_subscribe_is_retryable() {
    for v in MULTI {
        let s = shop("restart", v).await;
        replies::accept(&s.e, v);
        let on = of(v, "USDC");
        for market in [false, true] {
            let req = s.ask(&on, Side::Sell);
            let e = if market { s.x.trade_market_sell(req).await } else { s.x.trade(req).await }.unwrap_err();
            assert_eq!(e.code, ErrorCode::StaleData, "{v}: {}", e.message);
            assert!(e.message.contains("набор валют биржи ещё не получен") && OpError::from(&e).retry_safe(), "{v}: {}", e.message);
        }
        assert!(s.orders().is_empty(), "{v}");
        let _rx = s.subscribe(three(v), &BOTH).await;
        let r = s.x.trade(s.ask(&on, Side::Sell)).await.unwrap_or_else(|e| panic!("{v}: {}", e.message));
        assert_eq!(r.fees[0].asset, "USDC", "{v}");
        let _rx = s.subscribe(vec![of(v, "USDT")], &["USDT"]).await;
        assert_eq!(s.x.trade(s.ask(&on, Side::Sell)).await.unwrap_err().code, ErrorCode::NotApplicable, "{v}");
    }
}

/// У биржи нет ни одной пары к USDC: USDT торгует как раньше, X/USDC — «пары нет», справочник из-за неё снова не читается.
#[tokio::test]
async fn venue_without_second_currency_keeps_base() {
    for v in MULTI {
        let s = shop("none", v).await;
        // У Poloniex пара обмена — сама к USDC: здесь её нет.
        let own: Vec<_> = Some(swap(v)).into_iter().filter(|p| p.cash().is_base()).collect();
        listing(&s.e, v, own.iter().map(|_| swap_row(v)).chain([row(v, coin(v), "USDT")]).collect());
        let (_rx, tickers, pairs) = s.subscribe(three(v), &BOTH).await;
        let want: Vec<_> = own.iter().map(|p| p.ticker.clone()).chain([coin(v).to_string()]).collect();
        assert_eq!((pairs.len(), tickers), (want.len(), want), "{v}");
        let read = s.listings();
        for _ in 0..2 {
            let e = s.buy(&of(v, "USDC")).await.unwrap_err();
            assert_eq!(e.code, ErrorCode::BadResponse, "{v}: {}", e.message);
            assert!(e.message.contains(&format!("{}/USDC", coin(v))), "{v}: {}", e.message);
        }
        assert!(s.orders().is_empty(), "{v}");
        let _ = s.buy(&of(v, "USDT")).await;
        assert!(s.has(&s.orders()[0], coin(v), "USDT"), "{v}");
        assert_eq!(s.listings(), read, "{v}: справочник лишний раз не читается");
    }
}

/// Порог защиты KuCoin: лучший покупатель и priceLimitRate — своей пары. В записи у LINK-USDT доля 0,02, у LINK-USDC — 0,05.
#[tokio::test]
async fn kucoin_threshold_is_of_own_pair() {
    let v = "kucoin";
    let s = live("threshold", v).await;
    s.e.settings.set(bench::MAX, Scope::Global, Some(json!(0)), "тест").await.unwrap();
    let _rx = s.subscribe(three(v), &BOTH).await;
    replies::accept(&s.e, v);
    let mut sent = vec![];
    for (quote, rate) in [("USDT", "0.02"), ("USDC", "0.05")] {
        let on = of(v, quote);
        // Кадров у пары несколько: ждём, пока в памяти не окажется последний.
        let last = feed::frames(v).into_iter().rfind(|f| f.symbol == symbol(v, coin(v), quote)).unwrap().text;
        let best = loop {
            let bid = snapshot(&s, &on).await.book().unwrap().bids[0].clone();
            if last.contains(&num(bid.qty)) && last.contains(&num(bid.price)) {
                break bid.price;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        // Порог — вверх до шага цены 0,0001.
        let floor = best * (Decimal::ONE - rate.parse::<Decimal>().unwrap());
        let price = floor.round_dp_with_strategy(4, rust_decimal::RoundingStrategy::AwayFromZero);
        s.x.trade(s.ask(&on, Side::Sell)).await.unwrap_or_else(|e| panic!("{on}: {}", e.message));
        let all = s.orders();
        let order = all.last().unwrap();
        assert!(s.has(order, coin(v), quote) && bench::has(order, &num(price)), "{on} {price}: {order}");
        sent.push(price);
    }
    assert_ne!(sent[0], sent[1]);
}

/// Binance: своя сделка открывает окно «ещё не доступна для вывода» у монеты и у валюты своей пары, а не у основной. FDUSD в этом файле
/// больше никто не продаёт: отметки — общие на процесс.
#[tokio::test]
async fn binance_own_sale_marks_its_currency() {
    use arb::venues::binance::withdraw_ready::since_trade;
    let v = "binance";
    let s = shop("mark", v).await;
    listing(&s.e, v, vec![row(v, coin(v), "USDT"), row(v, coin(v), "FDUSD")]);
    let on = of(v, "FDUSD");
    let _rx = s.subscribe(vec![of(v, "USDT"), on.clone()], &["USDT", "FDUSD"]).await;
    replies::accept_in(&s.e, v, &["FDUSD"]);
    assert!(since_trade("FDUSD").is_none());
    s.x.trade(s.ask(&on, Side::Sell)).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert!(since_trade("FDUSD").is_some() && since_trade(coin(v)).is_some());
}

/// П7.2, часть 6 (core/sell_pair.rs): кадр другой пары перед ордером берут только из памяти — ответ готов с первого опроса, задач и запросов к бирже нет; так и когда кадр есть, и когда пары нет в
/// справочнике, и когда справочник не загружен. Работа кончилась сама — брошенного места в очереди запросов после неё нет. Bitget при обычной котировке ордера незагруженный справочник, как и раньше, читает.
#[tokio::test]
async fn memory_frame_asks_nothing() {
    use arb::gateway::{patience::exec_scope, quote_stage::memory_only, step_meter};
    use futures_util::FutureExt;
    for v in MULTI {
        let hush = async |s: &Shop| {
            // Подписка ещё дочитывает ставки и снимки: ждём тишины.
            let mut n = s.e.srv.hits("");
            loop {
                tokio::time::sleep(Duration::from_millis(300)).await;
                let now = s.e.srv.hits("");
                if now == n {
                    return n;
                }
                n = now;
            }
        };
        let look = async |s: &Shop, on: &Pair| {
            let before = hush(s).await;
            let rec = step_meter::Rec::new();
            let tasks = tokio::runtime::Handle::current().metrics().num_alive_tasks();
            let work = step_meter::scope(rec.clone(), exec_scope(memory_only(s.x.quote_snapshot(on, Side::Sell))));
            let got = tokio::task::unconstrained(Box::pin(work)).now_or_never().unwrap_or_else(|| panic!("{v} {on}: кадра ждут"));
            // Цена монеты, которой биржа берёт комиссию, — тем же путём, что и котировка пары.
            let work = step_meter::scope(rec.clone(), exec_scope(memory_only(s.x.quote(on, Side::Buy, Decimal::ONE))));
            let price = tokio::task::unconstrained(Box::pin(work)).now_or_never().unwrap_or_else(|| panic!("{v} {on}: цены ждут"));
            assert_eq!(price.is_ok(), got.is_ok(), "{v} {on}");
            assert_eq!(tokio::runtime::Handle::current().metrics().num_alive_tasks(), tasks, "{v} {on}: задача");
            assert!(rec.take().is_empty(), "{v} {on}: {:?}", rec.take());
            assert_eq!(hush(s).await, before, "{v} {on}: запрос");
            got
        };
        let s = shop("memory-cold", v).await;
        assert!(look(&s, &of(v, "USDT")).await.is_err(), "{v}: справочника нет");
        assert_eq!(s.listings(), 0, "{v}");
        if v == "bitget" {
            assert!(exec_scope(s.x.quote_snapshot(&of(v, "USDT"), Side::Sell)).await.is_err());
            assert_eq!(s.listings(), 1);
            // Справочник есть, кадра потока нет: цена для ордера — по снимку REST, как и раньше; «только память» его не просит.
            let books = || s.e.srv.hits(multicur_pairs_common::book_path(v));
            assert!(look(&s, &of(v, "USDT")).await.is_err());
            assert_eq!(books(), 0);
            let price = exec_scope(s.x.quote(&of(v, "USDT"), Side::Sell, Decimal::ONE)).await;
            assert_eq!((price.is_ok(), books()), (true, 1), "{price:?}");
        }
        let s = live("memory", v).await;
        let (_rx, _, rules) = s.subscribe(three(v), &BOTH).await;
        snapshot(&s, &of(v, "USDC")).await;
        // Имя пары у стакана и у справочника — одно: по нему сверяют кадр с прежней продажей и берут правила.
        for quote in BOTH {
            let on = of(v, quote);
            snapshot(&s, &on).await;
            let got = look(&s, &on).await.unwrap_or_else(|e| panic!("{v}: {}", e.message));
            let book = got.book().unwrap();
            assert_eq!((&book.venue.0[..], &book.asset.ticker, &book.cash), (v, &on.asset().ticker, on.cash()), "{v} {quote}");
            assert!(rules.iter().any(|p| p.ticker == on.asset().ticker && p.cash == *on.cash()), "{v} {quote}: правил нет");
        }
        assert!(look(&s, &pair("NOPAIR", named("USDC"))).await.is_err(), "{v}");
    }
}
