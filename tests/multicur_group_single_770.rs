//! Файл: tests/multicur_group_single_770.rs
//! Что делает: решение 770, П7.1 — у бота без списка валют общий возврат группы докупки прежний байт в байт: выводы, записи сделок в базе и их хронология. Ethereum (USDT),
//! Base (USDC), монета BSC; старая и новая база. Отправитель — биржа и кошелёк DEX; общий вывод, вывод кусками, отказ биржи, отказ на втором куске, перезапуск до
//! общего возврата; тексты сообщения о закрытии. Снимки
//! tests/data/multicur_770/single/group_*.txt сняты этим же тестом на прежней сборке c1886ed19.
//! Проверка механизма, не запись: суммы и ответы бирж составлены.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_way,multicur_ledger,multicur_money,multicur_net,t533}_common, arb::core.

mod multicur_ledger_common;
mod multicur_money_common;
mod multicur_net_common;
mod multicur_way_common;
mod t533_common;

use std::sync::{Arc, Mutex};

use arb::core::coin_key::CoinKey;
use arb::core::deal::{Deal, Step};
use arb::core::deal_group::DealGroup;
use arb::core::types::*;
use arb::core::{Core, cash_return_parts, coin_group, ledger};
use arb::gateway::contract::VenueKind;
use arb::settings::scope::Scope;
use multicur_ledger_common::fill;
use multicur_money_common::{core, d, deal, way};
use multicur_net_common::{BASE, Bot, ETHEREUM, big};
use multicur_way_common::{Say, Tills, of, until};
use serde_json::{Value, json};
use t533_common::{set, v};

fn same(name: &str, got: &[String]) {
    let got: String = got.iter().map(|l| l.clone() + "\n").collect();
    let path = format!("{}/tests/data/multicur_770/single/group_{name}.txt", env!("CARGO_MANIFEST_DIR"));
    if std::env::var("MULTICUR_770_WRITE").is_ok() {
        println!("@@group_{name}\n{got}@@");
        return;
    }
    let was = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    for (i, (a, b)) in got.lines().zip(was.lines()).enumerate() {
        assert_eq!(a, b, "{name}, строка {i}");
    }
    assert_eq!(got.lines().count(), was.lines().count(), "{name}");
}

/// Время в записи — не о деньгах.
fn timeless(x: &mut Value) {
    match x {
        Value::String(s) if s.parse::<chrono::DateTime<chrono::Utc>>().is_ok() => *s = "время".into(),
        Value::String(s) if s.parse::<chrono::NaiveDate>().is_ok() => *s = "день".into(),
        Value::Array(all) => all.iter_mut().for_each(timeless),
        Value::Object(all) => all.values_mut().for_each(timeless),
        _ => {}
    }
}

/// Записи сделок в базе.
async fn rows(core: &Core) -> Vec<String> {
    let rows = core.inner.deps.db.ledger().read(|c| {
        let mut q = c.prepare("SELECT body FROM core_state WHERE kind='deal' ORDER BY id")?;
        q.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()
    });
    let show = |r: String| {
        let mut x: Value = serde_json::from_str(&r).unwrap();
        timeless(&mut x);
        format!("запись: {x}")
    };
    rows.await.unwrap().into_iter().map(show).collect()
}

fn selling(chain: Option<ChainId>, id: &str, at: &str) -> Deal {
    let mut x = deal(id, way(chain, "bingx", at), vec![]);
    (x.step, x.at, x.invested) = (Step::Selling, v(at), d("1"));
    x.group = Some(Box::new(DealGroup::new("a1")));
    x
}

/// Имена площадок DEX для текстов — одни на процесс (notify/venue_names.rs), а сети у тестов разные: идут по одному, каждый — с чистого листа.
static ALONE: Mutex<()> = Mutex::new(());

fn run(name: &'static str, bot: Bot, new_base: bool, own: bool) {
    let _one = ALONE.lock().unwrap_or_else(|p| p.into_inner());
    arb::notify::venue_names::set_dex([]);
    big(async move {
        let chain = own.then(|| bot.chain());
        let mut out = vec![];
        let dex = if own { format!("{}_dex", bot.net) } else { "bsc_dex".to_string() };
        let wallet: &'static str = Box::leak(dex.into_boxed_str());
        let ways = ["один вывод", "кусками", "отказ", "отказ второго куска", "перезапуск"].map(|how| (how, "mexc")).into_iter();
        for (how, at) in ways.chain([("один вывод", wallet), ("отказ", wallet), ("перезапуск", wallet)]) {
            let (mut core, _) = core(&bot, &format!("770-gs-{name}-{at}-{}", how.len()), new_base).await;
            set(&core, "usdt_return.mode", Scope::Global, json!("per_trade")).await;
            let tills = Tills::default();
            for id in ["bingx", "mexc"] {
                core.inner.deps.gw.register(Arc::new(tills.till(id, VenueKind::Cex))).await;
            }
            core.inner.deps.gw.register(Arc::new(tills.till(wallet, VenueKind::Dex))).await;
            for (key, x) in [("venue.bsc_network", json!("BEP20")), ("venue.status_poll_ms", json!(100))] {
                set(&core, key, Scope::Venue(wallet.into()), x).await;
            }
            tills.put(at, bot.quote, "200");
            tills.st().fee = d("1");
            if how == "кусками" || how == "отказ второго куска" {
                for i in core.inner.networks.write().unwrap().get_mut(&v("mexc")).map(Arc::make_mut).unwrap().iter_mut().filter(|i| i.asset.ticker == bot.quote) {
                    i.withdraw_max = Some(d("60"));
                }
            }
            match how {
                "отказ" => tills.say(&[Say::Poor]),
                "отказ второго куска" => tills.say(&[Say::Take, Say::Poor]),
                _ => {}
            }
            coin_group::join(&core, "a1");
            for (id, sum) in [("a1", "60"), ("b1", "40.5"), ("c1", "10")] {
                let mut x = selling(chain.clone(), id, at);
                arb::core::proceeds_ledger::add(&core, &mut x, &v(at), &Cash::Base, d(sum)).await;
                x.sells.push(fill(at, &x.direction.asset, Cash::Base, Side::Sell, "1", sum, &[(bot.quote, "0.1")]));
                ledger::save(&core, &x).await;
                ledger::finish(&core, &mut x, Step::Closed, "продано").await;
            }
            if how == "перезапуск" {
                core.inner.deals.lock().unwrap().clear();
                core = Core::start(core.inner.deps.clone()).await;
            } else {
                coin_group::dropped(&core, &CoinKey::of(&selling(chain.clone(), "a1", at).direction.asset), "a1");
                until("кончился", &core, || cash_return_parts::all(&of(&core, "a1")).iter().any(|p| !p.in_progress())).await;
            }
            // Записи и отложенные сообщения догоняют память.
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            out.push(format!("== {how}, {at}"));
            out.extend(tills.ids().into_iter().zip(tills.sent()).map(|(id, x)| format!("вывод {id}: {x:?}")));
            out.extend(rows(&core).await);
            let texts = ["a1", "b1", "c1"].map(|id| arb::core::deal_text::closed(&of(&core, id), "продано", None));
            out.extend(texts.iter().map(|t| format!("сообщение: {}", t.replace('\n', " / "))));
        }
        same(name, &out);
    });
}

#[test]
fn bsc() {
    run("bsc", ETHEREUM, false, false);
}

#[test]
fn ethereum() {
    run("ethereum", ETHEREUM, true, true);
}

#[test]
fn ethereum_on_old_db() {
    run("ethereum_old", ETHEREUM, false, true);
}

#[test]
fn base() {
    run("base", BASE, true, true);
}
