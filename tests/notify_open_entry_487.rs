//! TASKS T487-04 (решение 487, сети в id): кнопка «Открыть вход монеты» у монеты другой сети — id «0x…@arbitrum» /
//! «0x…@ethereum» с самым длинным id биржи (poloniex) в пределе callback_data 64 байта
//! (https://core.telegram.org/bots/api#inlinekeyboardbutton): в данных кнопки адрес без «0x», при нажатии — снова id
//! монеты (notify/acts_e.rs short_coin / full_coin); старые кнопки («0x…») разбираются как раньше.
//! Адрес — CAKE в BSC (как tests/notify_buttons_408.rs, записанные данные tests/size_common), id — settings::scope::coin_id_in.
use arb::notify::acts::{self, e};
use arb::notify::callback::{CALLBACK_DATA_MAX_BYTES, decode};
use arb::settings::scope::coin_id_in;

const CAKE: &str = "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82";

#[test]
fn net_coin_button_fits_and_round_trips() {
    let addr = CAKE.parse().unwrap();
    for net in ["arbitrum", "ethereum", "base"] {
        let id = coin_id_in("CAKE", Some(&addr), Some(net));
        assert_eq!(id.len(), 42 + 1 + net.len());
        for a in [e::open_entry("poloniex", &id, "CAKE"), e::unblacklist(&id, "CAKE")] {
            assert!(a.data.len() <= CALLBACK_DATA_MAX_BYTES, "{} — {} байт", a.data, a.data.len());
            let (kb, notes) = acts::keyboard(std::slice::from_ref(&a));
            assert!(kb.is_some() && notes.is_empty(), "кнопка в клавиатуре: {}", a.data);
            let (_, object) = decode(&a.data).unwrap();
            let coin = object.rsplit_once('.').map_or(object, |(_, c)| c);
            assert_eq!(e::full_coin(coin), id);
        }
    }
}

#[test]
fn old_and_ticker_data_unchanged() {
    assert_eq!(e::full_coin(CAKE), CAKE);
    assert_eq!(e::full_coin("CAKE"), "CAKE");
    assert_eq!(e::short_coin("CAKE"), "CAKE");
    assert_eq!(e::short_coin(CAKE), &CAKE[2..]);
    assert_eq!(e::open_entry("bingx", CAKE, "CAKE").data, format!("e:oe.bingx.{}", &CAKE[2..]));
}
