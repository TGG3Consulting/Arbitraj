//! Файл: tests/cex_net_533.rs
//! Что делает: решение 533 (шаг 8 плана сетей; решение 516 п. 6) — биржа ↔ биржа и перевод денег между биржами по сети
//! своего бота, на записанных справочниках сетей BingX и MEXC 2026-11-21 (помощники — t533_common):
//! (1) старая база (живая база BSC), монета без сети — направление и перевод по BSC, как раньше: сеть None, USDT BEP20, имя сети BingX
//!     «BEP20», MEXC «BSC»;
//! (2) новая база, процесс «только Base» (base_dex: dex.net_currency = USDC; venue.bsc_network не задана) — сеть Base:
//!     USDC с адресом BASE, имя сети перевода у биржи — её имя сети Base из справочника («BASE»); перевод без сделки —
//!     та же сеть (валюта бирж — валюта одной сети).
//! Отказы при неопределённой сети — tests/cex_net_533_refuse.rs.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core (cex_net, cash_chain, cash_return, transfers, net_cash), t533_common. Моков нет.

mod t533_common;

use arb::core::cex_net::Own;
use arb::core::{cash_chain, cash_return, net_cash, transfers};
use t533_common::{USDC_BASE, USDT_BSC, base, core, dir, feed, v};

#[tokio::test]
async fn old_base_cex_cex_goes_by_bsc_as_before() {
    let nets = [("venue.bsc_network", ["BEP20", "BSC"])];
    let core = core(
        "cexnet-533-old",
        false,
        "USDT",
        &nets,
        &[("bsc_dex", "bsc", "USDT")],
    )
    .await;
    assert_eq!(feed(&core, "USDT", None), USDT_BSC);
    let d = dir(None);
    assert_eq!(cash_chain::of_dir(&core, &d).unwrap(), None);
    for own in [Own::Coin(None), Own::Free] {
        let cash = cash_return::route_asset(&core, &d.sell_on, &d.buy_on, own).unwrap();
        assert_eq!(
            (cash.chain.clone(), cash.ticker.as_str(), cash.contract),
            (None, "USDT", Some(USDT_BSC))
        );
        assert_eq!(
            transfers::network(&core, &cash, &v("bingx")).unwrap(),
            "BEP20"
        );
        assert_eq!(transfers::network(&core, &cash, &v("mexc")).unwrap(), "BSC");
    }
    assert_eq!(net_cash::of_venue(&core, &v("bingx")).unwrap(), "USDT");
    // Правило без ядра — то же (пересчёт «без потолка», прогон). Монета с сетью на старой базе — multicur_net_770.rs (С7).
    assert_eq!(cash_chain::by_coin(None), None);
}

#[tokio::test]
async fn new_base_base_usdc_goes_by_base_name_of_each_exchange() {
    let nets = [("venue.base_network", ["BASE", "BASE"])];
    let core = core(
        "cexnet-533-base",
        true,
        "USDC",
        &nets,
        &[("base_dex", "base", "USDC")],
    )
    .await;
    assert_eq!(feed(&core, "USDC", Some(&base())), USDC_BASE);
    let d = dir(Some(base()));
    assert_eq!(cash_chain::of_dir(&core, &d).unwrap(), Some(base()));
    for own in [Own::Coin(Some(&base())), Own::Free] {
        let cash = cash_return::route_asset(&core, &d.sell_on, &d.buy_on, own).unwrap();
        assert_eq!(
            (cash.chain.clone(), cash.ticker.as_str(), cash.contract),
            (Some(base()), "USDC", Some(USDC_BASE))
        );
        assert_eq!(
            transfers::network(&core, &cash, &v("bingx")).unwrap(),
            "BASE"
        );
        assert_eq!(
            transfers::network(&core, &cash, &v("mexc")).unwrap(),
            "BASE"
        );
        // Комиссия возврата у B — по имени сети монеты у B (та же сеть Base).
        assert_eq!(
            cash_chain::return_net(&core, &d, &cash, "BASE").unwrap(),
            "BASE"
        );
    }
    assert_eq!(net_cash::of_venue(&core, &v("bingx")).unwrap(), "USDC");
    assert_eq!(cash_chain::by_coin(Some(&base())), Some(base()));
}
