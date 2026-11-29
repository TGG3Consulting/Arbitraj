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

#[test]
fn deposit_usdc_base_stays_usdc_base_and_unknown_suffix_is_not_guessed() {
    let p = parsed();
    // Живой MOEW: депозит USDC Base на MEXC — в справочнике имя сети «BASE», имя монеты «USDC».
    let mut t = record("USDC", "BASE", "");
    deposit(&p.names, Some(&p.history), &coin("USDC"), &mut t);
    assert_eq!(
        (t.asset.ticker.as_str(), t.network.as_str()),
        ("USDC", "BASE")
    );
    // Имени «USDC-BASE» в справочнике нет — суффикс не разбирается, сверка круга назовёт несовпадение тикера.
    let mut alias = record("USDC-BASE", "BASE", "");
    deposit(&p.names, Some(&p.history), &coin("USDC"), &mut alias);
    assert_eq!(alias.asset.ticker, "USDC-BASE");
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
