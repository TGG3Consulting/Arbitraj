//! Файл: tests/bsc_dex_settlement_cancelled_imo.rs
//! Что делает: решение 497 (случай Base IMO 05.12, /home/claude/wt/conveyor/VERIFY-gpt-imo.md) на ЗАПИСАННЫХ ответах
//! узла Base (tests/data/bsc_queue_incident_2026-12-04/base_txs_nonce70_51.json): nonce 70 кошелька w2 — исходная
//! 0xfbc4366a… и отмены 1–2 узлу неизвестны, отмена 3 0xc4c770c1… в блоке 0x3f6ca00, nonce latest 71. Запись денежного
//! шага не несёт отмен (cancels = None) — теперь их берёт строка попыток кошелька, и решение по nonce (single_rebuild::
//! judge) для такой картины — «отменено» (Cancelled отменой 3), а не вечное ожидание квитанции исходной.
//! Квитанция в выгрузке сокращена (status, blockNumber, gasUsed, effectiveGasPrice): поле logs в записи отсутствует —
//! у отмены (перевод 0 себе без calldata, from = to = w2 в записи) событий нет, поэтому logs = [] (вывод из записанных
//! полей tx; сам список логов не записан — сказано в отчёте).
//! Кто вызывает: cargo test. От чего зависит: arb::venues::bsc_dex::{exec::single_rebuild, send::receipt}.

use alloy_primitives::B256;
use arb::venues::bsc_dex::exec::single_rebuild::{Seen, Verdict, judge};
use arb::venues::bsc_dex::send::receipt::Receipt;

#[test]
fn recorded_base_nonce70_settles_as_cancelled_without_step_cancels() {
    let v: serde_json::Value = serde_json::from_str(include_str!(
        "data/bsc_queue_incident_2026-12-04/base_txs_nonce70_51.json"
    ))
    .unwrap();
    let c3 = &v["nonce70_отмена3"];
    assert_eq!(c3["tx"]["from"], c3["tx"]["to"]);
    assert_eq!(c3["tx"]["nonce"], "0x46");
    let mut r = c3["квитанция"].clone();
    r["logs"] = serde_json::json!([]);
    let r: Receipt = serde_json::from_value(r).unwrap();
    let h: B256 = c3["hash"].as_str().unwrap().parse().unwrap();
    for key in ["nonce70_исходная", "nonce70_отмена1", "nonce70_отмена2"] {
        assert_eq!(v[key]["узел_знает"], false, "{key}");
    }
    let block = r.block_number.to::<u64>();
    let seen = Seen {
        ours: None,
        cancel: Some((h, r)),
        in_block: false,
        nonce: 70,
        nonce_deep: 71,
        head: block,
        confirm: 0,
    };
    assert!(matches!(judge(seen, 3), Verdict::Cancelled(x, _) if x == h));
}
