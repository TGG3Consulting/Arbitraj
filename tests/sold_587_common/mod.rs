//! Файл: tests/sold_587_common/mod.rs
//! Что делает: общее для тестов решения 587 («Продано вручную»: tests/core_sold_*_587.rs): сделки по числам живых записей —
//! 20261108142947740PIT (mexc → DEX: две продажи бота, остаток 729.325787234) и 20261108104958308JCT (bingx → биржа: часть
//! продана на бирже с комиссией 0.1371 USDT, остаток 54783.8 на DEX); команда «Продано вручную», чтение сделки, ожидание.
//! Ядро — tests/usdt_return_common (настоящая SQLite во временной папке, реестр площадок пуст). Моков нет.
//! Кто вызывает: tests/core_sold_manually_587.rs, core_sold_owner_587.rs, core_sold_money_587.rs.
//! От чего зависит: arb::core.

#![allow(dead_code)]

#[path = "../usdt_return_common/mod.rs"]
pub mod base;

use std::str::FromStr;
use std::time::{Duration, Instant};

use arb::core::Core;
use arb::core::deal::{Deal, Step};
use arb::core::types::{
    CommandSource, DexAccountId, Fee, ManualAction, ManualCommand, Side, TradeRequest, TradeResult,
    TradeStatus, VenueId,
};
use rust_decimal::Decimal;

/// Число из строки. Ошибок нет (тестовые литералы).
pub fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

/// Площадка по id.
pub fn v(s: &str) -> VenueId {
    VenueId(s.into())
}

/// Продажа бота: qty по avg на площадке, комиссия (монета, сумма). Ошибок нет.
pub fn sell(at: &str, qty: &str, avg: &str, fee: (&str, &str)) -> TradeResult {
    TradeResult {
        request: TradeRequest {
            venue: v(at),
            asset: base::doge("x").direction.asset,
            side: Side::Sell,
            qty: d(qty),
            worst_price: arb::core::types::OwnPx::for_test(d(avg)),
            deal_id: "x".into(),
            route: None,
            exit_position: true,
            remeasure: None,
            cash: arb::core::types::Cash::Base,
            client_id: None,
        },
        status: TradeStatus::Filled,
        filled_qty: d(qty),
        avg_price: d(avg),
        fees: vec![Fee { asset: fee.0.into(), amount: d(fee.1), usd: None, protocol: false }],
        venue_ref: "0x".into(),
        chain: None,
        finished_at: chrono::Utc::now(),
        executor: None,
    }
}

/// Живая PIT перед «Продано вручную»: остановлена, бот продал на DEX на 44.8595 USDT (комиссия — газ BNB). Ошибок нет.
pub fn pit(id: &str) -> Deal {
    let mut x = base::doge(id);
    x.direction.asset.ticker = "PIT".into();
    x.direction.buy_on = v("mexc");
    x.direction.sell_on = v("bsc_dex");
    x.at = v("bsc_dex");
    x.dex_account = Some(DexAccountId("w2".into()));
    x.invested = d("44.883118379626699990152816303");
    x.spent = d("0.07218496876970136000");
    x.sells = vec![
        sell("bsc_dex", "290039572024.934400000", "0.000000000154666925577898067", ("BNB", "0.0000265327")),
        sell("bsc_dex", "17503.818893630", "0.0000000001546913427813392113", ("BNB", "0.0000254848")),
    ];
    x.proceeds = sold(&x);
    x.qty = d("729.325787234");
    x.step = Step::Halted;
    x
}

/// Живая JCT с остатком у человека: бот продал 21943.3 по 0.006248 на mexc (в роли Bitget: у неё в ядре теста задана
/// монета расчётов), остаток 54783.8 лежит на DEX; вложено 470. Ошибок нет.
pub fn jct(id: &str) -> Deal {
    let mut x = base::doge(id);
    x.direction.asset.ticker = "JCT".into();
    x.direction.buy_on = v("bingx");
    x.direction.sell_on = v("mexc");
    x.at = v("bsc_dex");
    x.dex_account = Some(DexAccountId("w7".into()));
    x.invested = d("470");
    x.sells = vec![sell("mexc", "21943.3", "0.006248", ("USDT", "0.1371"))];
    x.proceeds = sold(&x);
    x.qty = d("54783.8");
    x.step = Step::Halted;
    x
}

/// Выручка продаж бота по всем площадкам. Ошибок нет.
pub fn sold(x: &Deal) -> Decimal {
    x.sells.iter().map(|r| r.filled_qty * r.avg_price).sum()
}

/// Команда человека из интерфейса. Возвращает итог ядра.
pub async fn press(core: &Core, action: ManualAction) -> Result<String, String> {
    let (source, by) = (CommandSource::Ui, Some("тест".into()));
    core.command(ManualCommand { action, source, by, at: chrono::Utc::now() }).await
}

/// «Продано вручную» с суммой. Возвращает итог ядра.
pub async fn sold_manually(core: &Core, id: &str, usdt: &str) -> Result<String, String> {
    let at = core.deals().into_iter().find(|x| x.id == id).map(|x| x.at);
    let action = ManualAction::SoldManually { deal_id: id.into(), usdt: usdt.into(), at, cur: None };
    press(core, action).await
}

/// Сделка из учёта ядра. Ошибок нет (тест).
pub fn deal(core: &Core, id: &str) -> Deal {
    core.deals().into_iter().find(|x| x.id == id).unwrap()
}

/// Ждёт, пока сделка не удовлетворит ok (не дольше 5 с). Возвращает последнее состояние.
pub async fn wait_deal(core: &Core, id: &str, ok: impl Fn(&Deal) -> bool) -> Deal {
    let t = Instant::now();
    loop {
        let x = deal(core, id);
        if ok(&x) || t.elapsed() > Duration::from_secs(5) {
            return x;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
