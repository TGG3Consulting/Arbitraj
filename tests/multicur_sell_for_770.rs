//! Файл: tests/multicur_sell_for_770.rs
//! Что проверяет: решение 770, П4.3 (review-p43 Н3, Н4) — сама продажа монеты за валюту возврата R от запроса до факта: одна транзакция, выход и минимум — R, факт —
//! в R; разбор исхода новым процессом, у которого ни списка монет, ни R в промежуточных; чужая живая подпись на монету — второй продажи нет.
//! Путь «монета — D — R» без прямого пула — всеми сборщиками: один роутер, бандл, исполнитель; и предпроверка до покупки.
//! Стенд — multicur_sell_for_common. Кто вызывает: cargo test. От чего зависит: tests/{multicur_sell_for_common, route_common}, src/core/stack_depth.rs.

mod multicur_sell_for_common;
mod route_common;
#[path = "../src/core/stack_depth.rs"]
#[allow(dead_code)]
mod stack_depth;

use alloy::consensus::{Transaction, TxEnvelope};
use alloy::eips::eip2718::Decodable2718;
use alloy_primitives::{Address, U256, hex, keccak256};
use arb::core::types::{Asset, Cash, Pair, PresellOutcome, Side, TradeRequest};
use arb::gateway::contract::Venue;
use arb::gateway::errors::ErrorCode;
use arb::gateway::tip_budget::{self, Gross, ProfitBudget};
use arb::settings::scope::Scope;
use arb::storage::journal::Journal;
use arb::venues::bsc_dex::BscDex;
use arb::venues::bsc_dex::exec::swap_ctx::{self, SwapCtx};
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::parts::Parts;
use multicur_sell_for_common::*;
use route_common::{BTCB, CAKE, USDT};
use rust_decimal::Decimal;
use serde_json::json;
use stack_depth::on_worker;

/// Продажа и её факт — в R: одна транзакция, в ней адрес R и минимум в R, расчётной монеты площадки нет.
#[test]
fn sale_for_r_from_request_to_fact() {
    on_worker(async {
        let (p, node) = shop().await;
        let shop = BscDex::of(p);
        let (req, out) = ask(&shop, &node, r()).await;
        let done = sell(&shop, req.clone()).await.unwrap_or_else(|e| panic!("{e:?}; {:?}", node.calls.lock().unwrap()));
        assert_eq!((done.filled_qty, &done.request.cash), (req.qty, &r()));
        assert_eq!((done.avg_price * done.filled_qty).round_dp(12), out.round_dp(12), "выручка — в BTCB");
        let sent = node.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        let tx = TxEnvelope::decode_2718(&mut sent[0].as_slice()).unwrap();
        let data = hex::encode(tx.input());
        assert!(data.contains(&hex::encode(BTCB)) && data.contains(&hex::encode(CAKE)) && !data.contains(&hex::encode(USDT)));
        // Минимум — проверка баланса R после обмена (Universal Router BALANCE_CHECK_ERC20: владелец, токен, не меньше): баланс до обмена плюс минимум.
        let whom = format!("{}{}", pad(*node.wallet.lock().unwrap()).trim_start_matches("0x"), pad(BTCB).trim_start_matches("0x"));
        let at = data.find(&whom).expect("проверка баланса R") + whom.len();
        let min = U256::from_str_radix(&data[at..at + 64], 16).unwrap() - U256::from(10).pow(U256::from(30));
        let units = |x: Decimal| -> U256 { (x * Decimal::from(10u64.pow(18))).trunc().normalize().to_string().parse().unwrap() };
        assert!(min >= units(req.worst_price.get() * req.qty) && min <= units(out), "минимум {min}");
    });
}

/// Исход выясняет новый процесс: список монет пуст, R из промежуточных убрана. Итог — тот же.
#[test]
fn outcome_is_found_without_settings() {
    on_worker(async {
        let (p, node) = shop().await;
        let (ctx, wallet) = (p.ctx.clone(), *node.wallet.lock().unwrap());
        let shop = BscDex::of(p);
        let (req, _) = ask(&shop, &node, r()).await;
        let done = sell(&shop, req.clone()).await.unwrap_or_else(|e| panic!("{e:?}"));
        let chain = done.chain.clone().unwrap();
        // «Чем найти», как его пишет отправка: контекст обмена и факт транзакции.
        let mut parse = SwapCtx::swap(wallet, (CAKE, BTCB), (18, 18), &[], None, None);
        parse.chain = Some(chain.clone());
        let pend = arb::gateway::pending::PendingRef { parse: serde_json::to_value(parse).ok(), ..swap_ctx::seed(&chain, None) };
        drop(shop);
        put(&ctx, "dex.intermediate_enabled", Scope::Venue(VENUE.into()), json!(false)).await;
        let fresh = Parts::new(ctx);
        assert!(fresh.tokens.usdt(&fresh.ctx).is_err(), "расчётная монета новому процессу ещё не известна");
        // Голову новый процесс берёт своим опросом узла: в стенде опроса нет.
        let millis = chrono::Utc::now().timestamp_millis() as u64;
        fresh.heads.remember_time(HEAD + 2, BlockTime { secs: millis / 1000, millis });
        fresh.heads.observe(HEAD + 2);
        let found = BscDex::of(fresh).resolve_trade(req.clone(), &pend).await.unwrap_or_else(|e| panic!("{e:?}")).expect("квитанция есть");
        assert_eq!((found.avg_price, found.filled_qty, &found.request.cash), (done.avg_price, done.filled_qty, &r()));
    });
}

/// «Чем найти» пишет сама отправка: в нём адрес R и запрос за R. По этой записи исход находит новый процесс.
#[test]
fn sending_records_the_currency_of_the_sale() {
    on_worker(async {
        let (p, node) = shop().await;
        node.mined.store(false, std::sync::atomic::Ordering::SeqCst);
        let ctx = p.ctx.clone();
        let shop = BscDex::of(p);
        let (req, _) = ask(&shop, &node, r()).await;
        let saved = async {
            let row = loop {
                if let Some(row) = shop.pending_for(&req.deal_id).await.unwrap() {
                    break row;
                }
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            };
            wait(&node, |n| !n.sent.lock().unwrap().is_empty(), "обмен в канале").await;
            node.mined.store(true, std::sync::atomic::Ordering::SeqCst);
            row
        };
        let (done, (asked, mut pend)) = tokio::join!(sell(&shop, req.clone()), saved);
        let done = done.unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!((&asked.cash, asked.qty), (&r(), req.qty));
        let mut parse = SwapCtx::of(&pend).expect("контекст разбора");
        assert_eq!(parse.tokens, Some((CAKE, BTCB)));
        // Факта транзакции в строке до отправки нет: с ним исход засчитывает бот, без него — человек; у продажи за расчётную монету — так же.
        parse.chain = done.chain.clone();
        pend.parse = serde_json::to_value(parse).ok();
        drop(shop);
        let fresh = Parts::new(ctx);
        let millis = chrono::Utc::now().timestamp_millis() as u64;
        fresh.heads.remember_time(HEAD + 2, BlockTime { secs: millis / 1000, millis });
        fresh.heads.observe(HEAD + 2);
        let found = BscDex::of(fresh).resolve_trade(asked, &pend).await.unwrap_or_else(|e| panic!("{e:?}")).expect("квитанция есть");
        assert_eq!((found.avg_price, &found.request.cash), (done.avg_price, &r()));
    });
}

/// Прямого пула к R нет: продажа идёт через расчётную монету площадки, пул «D — R» записан стороной R. Каждый сборщик доводит её до факта в R; предпроверка до
/// покупки строит ту же сделку. До первого замера налога D путь закрыт с причиной — уже в котировке.
async fn sold_through_net(way: Way) {
    let (p, node) = shop_with(way).await;
    let checks = p.clone();
    let shop = BscDex::of(p);
    let pair = Pair::for_test(&cake(), r());
    if !way.turned() {
        let e = shop.quote(&pair, Side::Sell, Decimal::from(QTY)).await.expect_err("налог D не измерен");
        assert!(e.message.contains("USDT: налоги промежуточной монеты не проверены"), "{way:?}: {}", e.message);
        net_tax_measured(&checks).await;
    }
    let (req, out) = ask(&shop, &node, r()).await;
    let hops: Vec<usize> = req.route.as_ref().unwrap().legs.iter().map(|l| l.hops.len()).collect();
    assert_eq!(hops, [if way.turned() { 1 } else { 2 }], "{way:?}");
    // CAKE — 2 USDT, BTCB — 20 (или 10 CAKE): 1000 CAKE — 100 BTCB без комиссий и сдвига цены.
    assert!(out > Decimal::from(99) && out < Decimal::from(100), "{way:?}: {out}");
    // Платит монета сделки, а не валюта, которой записан пул.
    let asked = node.allowed.lock().unwrap().clone();
    assert!(!asked.is_empty() && asked.iter().all(|t| *t == CAKE.to_string().to_lowercase()), "{way:?}: {asked:?}");
    // Предпроверка до покупки собирает ту же продажу и видит тот же выход.
    match shop.dex_presell(&req).await {
        Ok(PresellOutcome::Done(x)) => assert_eq!(x.out.round_dp(12), out.round_dp(12), "{way:?}"),
        x => panic!("{way:?}: {x:?}"),
    }
    let done = sell(&shop, req.clone()).await.unwrap_or_else(|e| panic!("{way:?}: {e:?}; {:?}", node.calls.lock().unwrap()));
    assert_eq!((done.filled_qty, &done.request.cash), (req.qty, &r()), "{way:?}");
    assert_eq!((done.avg_price * done.filled_qty).round_dp(12), out.round_dp(12), "{way:?}: выручка — в BTCB");
    let sent = node.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "{way:?}");
    let tx = TxEnvelope::decode_2718(&mut sent[0].as_slice()).unwrap();
    assert_eq!(tx.to() == Some(EXECUTOR), way == Way::Executor);
    let data = hex::encode(tx.input());
    let first = |a: Address| data.find(&hex::encode(a)).expect("монета пути — в подписанной сделке");
    assert!(first(CAKE) < first(BTCB), "{way:?}: продаётся монета, а не R");
}

/// Пул «монета — R» записан стороной R: продаётся всё равно монета, а не R.
#[test]
fn sale_by_pool_recorded_on_the_r_side() {
    on_worker(sold_through_net(Way::Turned));
}

/// То же без графа: прямая и умная котировки видят этот пул сами.
#[test]
fn direct_and_smart_quotes_see_the_pool_of_r_side() {
    on_worker(async {
        for way in [Way::TurnedDirect, Way::TurnedSmart] {
            Box::pin(sold_through_net(way)).await;
        }
    });
}

#[test]
fn sale_through_net_currency_by_one_router() {
    on_worker(sold_through_net(Way::Router));
}

#[test]
fn sale_through_net_currency_by_bundle() {
    on_worker(sold_through_net(Way::Bundle));
}

#[test]
fn sale_through_net_currency_by_executor() {
    on_worker(sold_through_net(Way::Executor));
}

/// Предпроверка продажи подписывает суммы валютой продажи: за R — ею, за расчётную монету — ею. Симуляция узла прошла, а прихода не показала.
#[test]
fn presell_names_sale_currency() {
    on_worker(async {
        let (p, node) = shop().await;
        node.silent.store(true, std::sync::atomic::Ordering::SeqCst);
        let shop = BscDex::of(p);
        for (cash, own, alien) in [(r(), "BTCB", "USDT"), (Cash::Base, "USDT", "BTCB")] {
            let (req, _) = ask(&shop, &node, cash).await;
            let e = shop.dex_presell(&req).await.expect_err("выхода симуляции нет");
            assert!(e.message.contains(own) && !e.message.contains(alien), "{own}: {e:?}");
        }
    });
}

/// В учёте — ордер другого исполнителя, который может быть жив: монета под его подписью. Продажа за R отказана до отправки, как и продажа за расчётную монету.
#[test]
fn live_foreign_signature_stops_the_sale() {
    on_worker(async {
        let (mut p, node) = shop().await;
        let dir = std::env::temp_dir().join(format!("arb-sell-for-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("t.sqlite");
        let open = || arb::storage::db::Db::open(&file).unwrap();
        let add = "INSERT INTO core_state(kind,id,body,updated_at) VALUES('settlement_action','tristero/тест','{','2026-12-30')";
        open().ledger().write(move |c| c.execute(add, [])).await.unwrap();
        // Индекс чужих ордеров читается при открытии базы.
        p.ctx.journal = Journal::new(open(), tokio::sync::broadcast::channel(8).0);
        let ctx = p.ctx.clone();
        let shop = BscDex::of(p);
        let (req, _) = ask(&shop, &node, r()).await;
        // Tristero работает в сети 42161 (venues/bsc_dex/tristero/accepted.json): в прочих его записи никого не держат. Проверка стоит до газа и узла.
        put(&ctx, "dex.evm_chain_id", Scope::Venue(VENUE.into()), json!(42161)).await;
        for cash in [r(), Cash::Base] {
            let e = sell(&shop, TradeRequest { cash, ..req.clone() }).await.expect_err("вторая продажа");
            assert_eq!(e.code, ErrorCode::InsufficientBalance, "{e:?}");
            assert!(e.message.contains("не читается"), "{}", e.message);
        }
        assert!(node.sent.lock().unwrap().is_empty());
    });
}

async fn wait(node: &Node, ok: fn(&Node) -> bool, what: &str) {
    for _ in 0..1000 {
        if ok(node) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("не дождались: {what}; {:?}", node.calls.lock().unwrap());
}

/// Чаевые, ушедшие в канал при продаже за R через исполнитель: прибыль 10 и цена газа 600 — в валюте сети, выход плана — `k` за единицу R, `rate` — курс,
/// который ядро положило в бюджет, `net` — тикер валюты сети. None — обмен ушёл без чаевых.
async fn tip_sent(net: &str, k: Decimal, rate: Decimal) -> Option<U256> {
    let (p, node) = shop_with(Way::Tipped).await;
    node.mined.store(false, std::sync::atomic::Ordering::SeqCst);
    net_tax_measured(&p).await;
    for name in ["venue.quote_asset", "dex.net_currency"] {
        put(&p.ctx, name, Scope::Venue(VENUE.into()), json!(net)).await;
    }
    put(&p.ctx, "venue.enabled", Scope::Venue(VENUE.into()), json!(true)).await;
    p.tokens.set(&[Asset { chain: None, ticker: net.into(), contract: Some(USDT) }, cake()]);
    let accounts = p.ctx.clone();
    let shop = BscDex::of(p);
    let (out, _events) = tokio::sync::mpsc::channel(1024);
    shop.attach_place(out, true).await.unwrap();
    // Получателя чаевых сверяет фоновая задача площадки.
    wait(&node, |n| n.coded.lock().unwrap().contains(&TIP_TO), "сверка получателя").await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    // Чаевые от прибыли платит только исполнитель v6 и новее (exec/atomic_tip.rs capability).
    assert_eq!(accounts.settings.accounts().wallets()[0].executor_version.as_deref(), Some("v6"), "сверенная версия исполнителя стенда");
    let (req, sold) = ask(&shop, &node, r()).await;
    let budget = ProfitBudget {
        profit_usdt: Decimal::TEN, min_usdt: Decimal::ONE, planned_gross: Some(Gross::Sell { proceeds: sold * k, rate: Decimal::ONE }), native_usdt: Some(Decimal::from(600)),
        rate_capacity_usdt: None, expires: std::time::Instant::now() + std::time::Duration::from_secs(60),
    };
    // executeWithTip(bytes swapCall, address recipient, uint256 tipWei) исполнителя v6.
    let paid = || node.sent.lock().unwrap().iter().find_map(|raw| {
        let tx = TxEnvelope::decode_2718(&mut raw.as_slice()).unwrap();
        let data = tx.input();
        (data.len() >= 100 && data[..4] == keccak256("executeWithTip(bytes,address,uint256)")[..4]).then(|| {
            assert_eq!(Address::from_slice(&data[48..68]), TIP_TO);
            U256::from_be_slice(&data[68..100])
        })
    });
    let seen = async {
        wait(&node, |n| !n.sent.lock().unwrap().is_empty(), "обмен в канале").await;
        for _ in 0..100 {
            if let Some(tip) = paid() {
                return Some(tip);
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        None
    };
    tokio::select! {
        tip = seen => tip,
        done = tip_budget::scope(Some(budget.sold_at(rate)), sell(&shop, req)) => panic!("итог раньше канала: {done:?}"),
    }
}

/// Чаевые от прибыли при продаже за R — как у продажи за валюту сети: 2 % от 10 по цене газа 600, при любом курсе R — и больше, и меньше единицы (Т2 критика:
/// исполнитель считает только недобор, лишнее умножение видно лишь при курсе ниже 1). Ступень матрицы берётся по прибыли в валюте сети; сеть с валютой USDC — так же. Курс в бюджет не положен — выход в R принят за убыток, чаевых нет.
#[test]
fn tips_do_not_depend_on_the_rate() {
    on_worker(async {
        let want = U256::from(333_333_333_333_333u64);
        for (net, k) in [("USDT", Decimal::ONE), ("USDT", Decimal::from(20)), ("USDT", Decimal::new(5, 1)), ("USDC", Decimal::new(5, 1))] {
            let tip = Box::pin(tip_sent(net, k, k)).await.unwrap_or_else(|| panic!("{net}, K {k}: чаевых нет"));
            assert!(tip.abs_diff(want) <= U256::from(2), "{net}, K {k}: {tip}");
        }
        assert_eq!(Box::pin(tip_sent("USDT", Decimal::from(20), Decimal::ONE)).await, None);
    });
}

/// Глубина стека одной продажи от запроса до факта за валюту `cash`. Узел и канал — в своей среде: на потоке замера только продажа.
fn depth(cash: Cash) -> usize {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_stack_size(32 << 20).enable_all().build().unwrap();
    let (shop, req, node) = rt.block_on(rt.spawn(async move {
        let (p, node) = shop().await;
        let shop = BscDex::of(p);
        let (req, _) = ask(&shop, &node, cash).await;
        (shop, req, node)
    })).unwrap();
    let (depth, _) = stack_depth::measure(move || async move {
        sell(&shop, req).await.unwrap_or_else(|e| panic!("{e:?}"));
    });
    assert_eq!(node.sent.lock().unwrap().len(), 1);
    depth
}

/// Продажа за R не глубже обычной в той же сборке. Замер 30.12 (прогон 52763192666), весь путь адаптера от запроса до факта: сборка бота — за D 1043 КиБ,
/// за R 972; отладочная — 5478 и 5289. Поток бота — 4 МиБ (src/runtime.rs WORKER_STACK), ядро над адаптером — до 548 (docs/DECISIONS.md, решение 671).
#[test]
fn sale_for_r_is_not_deeper_than_for_d() {
    let (d, r) = (depth(Cash::Base), depth(r()));
    println!("стек продажи: за D {} КиБ, за R {} КиБ", d >> 10, r >> 10);
    assert!(r <= d + d / 20, "за R {r}, за D {d}");
}

/// Итог прежнего ордера сделки отдают новому запросу, а новый — может быть уже за R: валюту выручки называет сам прежний ордер (`paid_as`). Fermi и Tokenlon её не называют, поэтому спрашивать их
/// продаже за R нельзя: выручка в валюте сети записалась бы как R.
#[test]
fn prior_orders_of_a_sale_for_r_name_their_money() {
    let code = |file: &str| {
        let text = std::fs::read_to_string(format!("{}/src/venues/bsc_dex/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap_or_else(|e| panic!("{file}: {e}"));
        text.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
    };
    let body = |file: &str, from: &str| {
        let text = code(file);
        let rest = &text[text.find(from).unwrap_or_else(|| panic!("{file}: нет {from}"))..];
        rest[..rest.find("\n}\n").expect("конец функции")].to_string()
    };
    let asked = |text: &str| {
        let calls = text.split("prior(").count() - 1;
        let mut names: Vec<String> = text.split("::").filter(|x| ["pancakex", "tristero", "ryze", "hanji", "ext_source", "fermi", "tokenlon", "hashflow"].iter().any(|n| x.trim_end().ends_with(n)))
            .map(|x| x.rsplit(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap().to_string()).collect();
        names.dedup();
        (calls, names)
    };
    assert_eq!(asked(&body("venue_sell_for.rs", "async fn settled(")), (2, vec!["ext_source".to_string(), "hanji".into()]));
    let (calls, names) = asked(body("ext_source/trade.rs", "async fn prior(").split_once('{').unwrap().1);
    assert_eq!((calls, names), (3, vec!["pancakex".to_string(), "tristero".into(), "ryze".into()]));
    for file in ["pancakex/recovery.rs", "tristero/prior.rs", "tristero/recovery.rs", "ryze/recovery.rs", "hanji/recovery.rs"] {
        assert!(code(file).contains(".paid_as("), "{file}: чем заплатил прежний ордер, не названо");
    }
}
