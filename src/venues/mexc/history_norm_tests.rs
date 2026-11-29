//! Проверки history_norm.rs на записанном справочнике config/getall (tests/data/mexc_2026-11-21) и записях истории в
//! форме официальной документации и живой записи OWL (venues/mexc/history_coin_tests.rs).
//! Что это даёт BSC: ядро сверяет записи биржи с заявкой — core/credit_units.rs ticker_on_network (сеть записи == сеть
//! заявки и тикер записи == тикер монеты на бирже; зачисление по хешу, matched_tx) и core/withdraw_fee_audit.rs
//! charged (только Gate). Сырая запись MEXC («BNB Smart Chain(BEP20)», «USDT-BSC») этого не проходила, приведённая —
//! проходит; записи, которые уже совпадали, не меняются.
use super::*;
use crate::core::types::{TransferStatus, VenueId};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::Value;

fn parsed() -> super::super::networks_parse::Parsed {
    let data: Value = serde_json::from_str(include_str!(
        "../../../tests/data/mexc_2026-11-21/config_getall.json"
    ))
    .unwrap();
    super::super::networks_parse::parse_networks(
        &data,
        "BSC",
        &VenueId("mexc".into()),
        true,
        &Default::default(),
    )
    .unwrap()
}

/// Запись в форме разбора адаптера (transfers.rs transfer: coin → ticker, network → network).
fn record(coin: &str, network: &str, venue_ref: &str) -> Transfer {
    Transfer {
        venue: VenueId("mexc".into()),
        asset: Asset {
            chain: None,
            ticker: coin.into(),
            contract: None,
        },
        network: network.into(),
        amount: Decimal::ONE,
        status: TransferStatus::Credited,
        venue_ref: venue_ref.into(),
        tx_hash: Some("0xab".into()),
        fee: None,
        updated_at: Utc::now(),
    }
}

fn coin(t: &str) -> Asset {
    Asset {
        chain: None,
        ticker: t.into(),
        contract: None,
    }
}

#[test]
fn deposit_owl_bsc_network_name_and_coin_alias_become_request_form() {
    let p = parsed();
    let mut t = record("USDT-BSC", "BNB Smart Chain(BEP20)", "");
    deposit(&p.names, Some(&p.history), &coin("USDT"), &mut t);
    assert_eq!(
        (t.asset.ticker.as_str(), t.network.as_str()),
        ("USDT", "BSC")
    );
}

/// Живой MOEW 29.11.2026 (tests/data/mexc_2026-11-29): запись депозита USDC Base с coin «USDC-BASE». Раньше сверка
/// круга (core/settlement_transfer.rs verified) отклоняла её: тикер депозита «USDC-BASE» ≠ «USDC». Теперь — проходит.
#[test]
fn live_moew_usdc_base_deposit_passes_the_circle_check() {
    let p = parsed();
    let rows: Vec<Value> = serde_json::from_str(include_str!(
        "../../../tests/data/mexc_2026-11-29/deposit_hisrec_usdc_base.json"
    ))
    .unwrap();
    let rec = &rows[0];
    let tx = "0x2f679edfc4cb41263707700e337867b55bcc8acbefae84227cad9db131551161";
    let mexc = VenueId("mexc".into());
    let raw = super::super::transfers::transfer_of(mexc.clone(), rec, tx, TransferStatus::Credited)
        .unwrap();
    let usdc = Asset {
        chain: Some(crate::core::types::ChainId("base".into())),
        ticker: "USDC".into(),
        contract: "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913".parse().ok(),
    };
    let amount: Decimal = "107.373892".parse().unwrap();
    // Вывод кошелька Base в форме адаптера DEX (bsc_dex/wallet/transfer_status.rs): сеть venue.bsc_network, хеш.
    let sent = Transfer {
        venue: VenueId("base_dex".into()),
        asset: usdc.clone(),
        network: "base".into(),
        amount,
        status: TransferStatus::Sent,
        venue_ref: tx.into(),
        tx_hash: Some(tx.into()),
        fee: None,
        updated_at: Utc::now(),
    };
    let check = |credit: Transfer| {
        crate::core::settlement_transfer::verified(
            (&usdc, &usdc),
            sent.clone(),
            credit,
            (&sent.venue, &mexc),
            ("base", "BASE"),
            (amount, amount),
        )
    };
    let before = check(raw.clone()).err().unwrap_or_default();
    assert!(
        before.contains("тикер депозита «USDC-BASE» ≠ «USDC»"),
        "{before}"
    );
    let mut credit = raw;
    deposit(&p.names, Some(&p.history), &coin("USDC"), &mut credit);
    assert_eq!(
        (credit.asset.ticker.as_str(), credit.network.as_str()),
        ("USDC", "BASE")
    );
    assert!(check(credit).is_ok());
}

#[test]
fn network_suffixed_coin_is_the_request_ticker_and_nothing_else_is_guessed() {
    let p = parsed();
    // OWL без справочника истории: «USDT-BSC», сеть — отображаемое имя → код BSC → суффикс совпал.
    let mut owl = record("USDT-BSC", "BNB Smart Chain(BEP20)", "");
    deposit(&p.names, None, &coin("USDT"), &mut owl);
    assert_eq!(
        (owl.asset.ticker.as_str(), owl.network.as_str()),
        ("USDT", "BSC")
    );
    let mut lower = record("usdc-base", "BASE", "");
    deposit(&p.names, None, &coin("USDC"), &mut lower);
    assert_eq!(lower.asset.ticker, "USDC");
    for other in ["USDC-ETH", "USDCBASE", "USDC-BASE-2", "XUSDC-BASE"] {
        let mut t = record(other, "BASE", "");
        deposit(&p.names, None, &coin("USDC"), &mut t);
        assert_eq!(t.asset.ticker, other, "угадано: {other}");
    }
}

#[test]
fn withdrawal_without_network_takes_the_request_network_only_for_its_id() {
    let p = parsed();
    let created = record("USDT", "BSC", "w1");
    let mut sent = record("USDT-BSC", "", "w1");
    withdrawal(&p.names, Some(&p.history), &created, &mut sent);
    assert_eq!(
        (sent.asset.ticker.as_str(), sent.network.as_str()),
        ("USDT", "BSC")
    );
    let mut named = record("USDT", "BNB Smart Chain(BEP20)", "w1");
    withdrawal(&p.names, Some(&p.history), &created, &mut named);
    assert_eq!(named.network, "BSC");
    // Запись другого ID — без изменений.
    let mut other = record("USDT-BSC", "", "w2");
    withdrawal(&p.names, Some(&p.history), &created, &mut other);
    assert_eq!(
        (other.asset.ticker.as_str(), other.network.as_str()),
        ("USDT-BSC", "")
    );
    // Уже совпадающая запись не меняется.
    let mut same = record("USDT", "BSC", "w1");
    withdrawal(&p.names, Some(&p.history), &created, &mut same);
    assert_eq!(
        (same.asset.ticker.as_str(), same.network.as_str()),
        ("USDT", "BSC")
    );
}

#[test]
fn display_name_shared_by_two_codes_is_not_mapped() {
    let mut names = Names::new();
    names.insert(("X".into(), "A".into()), "Same".into());
    names.insert(("X".into(), "B".into()), "Same".into());
    assert_eq!(code_of(&names, "X", "Same"), None);
    names.remove(&("X".into(), "B".into()));
    assert_eq!(code_of(&names, "X", "Same"), Some("A".into()));
}
