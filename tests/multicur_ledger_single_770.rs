//! Файл: tests/multicur_ledger_single_770.rs
//! Что делает: решение 770, П8.1 — у бота без списка валют учёт прежний байт в байт: запись сделки, журнал, итог дня, статистика монеты. BSC и
//! Ethereum (USDT), Base (USDC), старая и новая база; биржа → DEX, DEX → биржа, биржа → биржа с перегоном, остановка, круг DEX ↔ DEX, старая
//! запись с выручкой, ждущей курса, и записанная сделка DOS (tests/data/restart_filled_2026-12-04). Снимки
//! tests/data/multicur_770/single/ledger_*.txt сняты этим же тестом на прежней сборке 1261f7dfb.
//! Кто вызывает: cargo test. От чего зависит: tests/multicur_ledger_common, arb::core.

mod multicur_ledger_common;
mod multicur_net_common;
mod t533_common;

use arb::core::Core;
use arb::core::deal::{Deal, Step};
use arb::core::types::*;
use arb::core::{gas_stats, ledger};
use multicur_ledger_common::{buy, core, coin, d, day, fill, go, journal, moved, sell, shown, swap};
use multicur_net_common::{BASE, Bot, ETHEREUM, big};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use t533_common::v;

const B: Cash = Cash::Base;

fn same(name: &str, got: &[String]) {
    let got: String = got.iter().map(|l| l.clone() + "\n").collect();
    let path = format!("{}/tests/data/multicur_770/single/ledger_{name}.txt", env!("CARGO_MANIFEST_DIR"));
    if std::env::var("MULTICUR_770_WRITE").is_ok() {
        println!("@@ledger_{name}\n{got}@@");
        return;
    }
    // Единственное намеренное отличие (критик П8.1, М3): монета без живой цены помечает итог неточным — в записи сделки и в журнале.
    let marks = [r#","uncounted":["0.1 NOPRICE: нет живой цены"]"#, "; итог неточный — комиссия не учтена: 0.1 NOPRICE: нет живой цены"];
    assert_eq!(got.contains(marks[0]), got.contains("NOPRICE"), "{name}: пометка есть там, где была такая комиссия");
    let got = marks.iter().fold(got, |s, m| s.replace(m, ""));
    let was = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    for (i, (a, b)) in got.lines().zip(was.lines()).enumerate() {
        assert_eq!(a, b, "{name}, строка {i}");
    }
    assert_eq!(got.lines().count(), was.lines().count(), "{name}");
}

struct Desk {
    core: Core,
    out: Vec<String>,
    chain: Option<ChainId>,
    dex: String,
    /// Валюта бирж и газ сети.
    cash: &'static str,
    gas: &'static str,
}

impl Desk {
    fn open(&self, id: &str, from: &str, to: &str) -> Deal {
        let direction = Direction { asset: coin(self.chain.clone()), buy_on: v(from), sell_on: v(to), buy_cash: B, sell_cash: B };
        let mut x = Deal::new(id.into(), direction, json!({"sell_avg": "1.02"}), d("5"));
        x.dex_account = Some(DexAccountId("w".into()));
        x
    }

    fn say(&mut self, what: &str, x: &Deal) {
        self.out.push(format!("{what}: {}", shown(x)));
    }

    async fn end(&mut self, what: &str, x: &mut Deal, step: Step) {
        ledger::finish(&self.core, x, step, "составлено").await;
        self.say(what, x);
        self.out.push(format!("день: {}", day(&self.core).await));
    }

    async fn all(mut self, name: &str) {
        let (c, a, dex) = (self.core.clone(), coin(self.chain.clone()), self.dex.clone());
        let (cash, gas) = (self.cash, self.gas);
        // Биржа → DEX: комиссия в деньгах, скидочной монетой и в монете сделки; комиссия вывода монетой.
        let mut x = self.open("s1", "bingx", &dex);
        buy(&c, &mut x, fill("bingx", &a, B, Side::Buy, "1000", "1.0013", &[(cash, "0.7"), ("GT", "0.02"), ("XCOIN", "0.5")])).await;
        self.say("куплено", &x);
        go(&c, &mut x, moved("bingx", &dex, &a, "999.5", "997.5", Some(("XCOIN", "2")))).await;
        sell(&c, &mut x, swap(fill(&dex, &a, B, Side::Sell, "997.5", "1.0117", &[(gas, "0.0001")]), "0.00002", "0.00001")).await;
        self.end("биржа → DEX", &mut x, Step::Closed).await;
        // DEX → биржа: газ покупки и перевода, комиссия продажи деньгами.
        let mut x = self.open("s2", &dex, "mexc");
        buy(&c, &mut x, swap(fill(&dex, &a, B, Side::Buy, "500", "0.9971", &[(gas, "0.00012")]), "0", "0")).await;
        go(&c, &mut x, moved(&dex, "mexc", &a, "500", "500", Some((gas, "0.00003")))).await;
        sell(&c, &mut x, fill("mexc", &a, B, Side::Sell, "500", "1.0031", &[(cash, "0.501")])).await;
        self.end("DEX → биржа", &mut x, Step::Closed).await;
        // Биржа → биржа, часть продана по дороге, остаток перегнан обратно; неизвестная монета комиссии.
        let mut x = self.open("s3", "bingx", "mexc");
        buy(&c, &mut x, fill("bingx", &a, B, Side::Buy, "300", "2.5", &[(cash, "0.75")])).await;
        go(&c, &mut x, moved("bingx", "mexc", &a, "300", "299", None)).await;
        sell(&c, &mut x, fill("mexc", &a, B, Side::Sell, "100", "2.6", &[("NOPRICE", "0.1")])).await;
        go(&c, &mut x, moved("mexc", "bingx", &a, "199", "198", None)).await;
        x.relays = 1;
        sell(&c, &mut x, fill("bingx", &a, B, Side::Sell, "198", "2.4", &[(cash, "0.4752")])).await;
        self.end("биржа → биржа", &mut x, Step::Closed).await;
        // Остановлена с монетами; потом человек взял себе.
        let mut x = self.open("s4", "bingx", &dex);
        buy(&c, &mut x, fill("bingx", &a, B, Side::Buy, "10", "7", &[(cash, "0.07")])).await;
        self.end("остановлена", &mut x, Step::Halted).await;
        self.end("взята", &mut x, Step::TakenOver).await;
        // Старая запись: выручка в монете площадки с курсом и сумма, ждущая курса.
        for wait in ["0", "12.5"] {
            let mut x = self.open(&format!("s5-{wait}"), "bingx", &dex);
            let mut raw = serde_json::to_value(&x).unwrap();
            raw["cash_parts"] = json!([{"venue": dex, "quote": "USDC", "raw": "112.5", "ledger": "100.1", "unpriced": wait}]);
            x = serde_json::from_value(raw).unwrap();
            (x.invested, x.proceeds, x.at) = (d("99"), d("100.1"), v(&dex));
            self.end("старая запись", &mut x, Step::Closed).await;
        }
        // Круг DEX ↔ DEX: деньги — курсами цикла, их пишет cycle_fact.rs; общий здесь — конец сделки и газ.
        let mut x = self.open("s6", &dex, &dex);
        (x.invested, x.proceeds) = (d("250"), d("251.25"));
        x.buy = Some(swap(fill(&dex, &a, B, Side::Sell, "1", "1.005", &[(gas, "0.0002")]), "0", "0"));
        let tx = x.buy.as_ref().unwrap().chain.clone().unwrap();
        gas_stats::record_cycle_tx(&c, &a, &tx, d("600")).await;
        let failed: ChainTx = serde_json::from_value({
            let mut t = serde_json::to_value(&tx).unwrap();
            t["outcome"] = json!("Reverted");
            t
        })
        .unwrap();
        gas_stats::record_cycle_tx(&c, &a, &failed, d("600")).await;
        gas_stats::record_tx(&c, &a, &failed).await;
        self.end("круг", &mut x, Step::Closed).await;
        self.out.push(format!("статистика: {}", multicur_ledger_common::calm(&serde_json::to_string(&c.gas_stats()).unwrap())));
        self.out.extend(journal(&c).await);
        same(name, &self.out);
    }
}

fn run(name: &'static str, bot: Bot, new_base: bool, own: bool) {
    big(async move {
        let core = core(&bot, &format!("770-ledger-{name}"), new_base).await;
        let (chain, dex, gas) = if own { (Some(bot.chain()), format!("{}_dex", bot.net), "ETH") } else { (None, "bsc_dex".into(), "BNB") };
        Desk { core, out: vec![], chain, dex, cash: bot.quote, gas }.all(name).await;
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
fn base() {
    run("base", BASE, true, true);
}

#[test]
fn base_on_old_db() {
    run("base_old", BASE, false, true);
}

/// Записанная сделка DOS: те же покупка, перевод и продажа ещё раз проходят учёт.
#[test]
fn recorded_deal() {
    big(async {
        let core = core(&ETHEREUM, "770-ledger-dos", false).await;
        let raw = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/restart_filled_2026-12-04/deal_DOS.json")).unwrap();
        let mut value: Value = serde_json::from_str(&raw).unwrap();
        value["plan_profit_usd"] = "0".into();
        let was: Deal = serde_json::from_value(value).unwrap();
        let mut x = Deal::new(was.id.clone(), was.direction.clone(), Value::Null, Decimal::ZERO);
        x.dex_account = was.dex_account.clone();
        let mut out = vec![];
        buy(&core, &mut x, was.buy.clone().unwrap()).await;
        out.push(shown(&x));
        let t = &was.transfers;
        go(&core, &mut x, (t[0].clone(), t[1].clone())).await;
        for r in &was.sells {
            sell(&core, &mut x, r.clone()).await;
        }
        out.push(shown(&x));
        ledger::finish(&core, &mut x, Step::Closed, "составлено").await;
        out.push(shown(&x));
        out.push(day(&core).await);
        out.extend(journal(&core).await);
        same("dos", &out);
    });
}
