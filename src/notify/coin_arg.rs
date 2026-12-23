//! Файл: notify/coin_arg.rs
//! Что делает: T487-04 (решение 585) — короткий вид id монеты в данных кнопки Telegram (callback_data, предел 64 байта,
//! notify/callback.rs CALLBACK_DATA_MAX_BYTES). Id монеты другой сети — «0x<40 hex>@<сеть>» (51 знак у arbitrum и
//! ethereum): у «Открыть вход монеты» (e:oe.<биржа>.<монета>) с биржей длиннее 7 знаков (poloniex, asterdex) данные
//! выходили 65 байт — кнопка терялась («только в интерфейсе», acts::keyboard). В данных кнопки адрес пишется без «0x»
//! (минус 2 байта), при нажатии «0x» возвращается; прежние данные с «0x» читаются как есть.
//! Кто вызывает: notify/acts_e.rs (open_entry, unblacklist; реэкспорт short_coin, full_coin), notify/press_event_coin.rs.
//! От чего зависит: нет.
//! Настройки: нет.

/// Что делает: id монеты для данных кнопки — адрес без «0x» (сеть после «@» — как есть). Принимает: id монеты
/// (адрес или адрес@сеть; иное — как есть). Возвращает: короткий вид. Ошибок нет.
pub fn short(coin: &str) -> &str {
    match coin.strip_prefix("0x") {
        Some(rest) if is_address(rest) => rest,
        _ => coin,
    }
}

/// Что делает: id монеты из данных кнопки — обратно к виду настроек (адрес с «0x»). Принимает: данные кнопки.
/// Возвращает: id монеты. Ошибок нет: данные не короткого вида возвращаются как есть.
pub fn full(arg: &str) -> String {
    if is_address(arg) {
        format!("0x{arg}")
    } else {
        arg.to_string()
    }
}

/// 40 hex-знаков адреса, затем конец или «@сеть». Ошибок нет.
fn is_address(s: &str) -> bool {
    let addr = s.split_once('@').map_or(s, |(a, _)| a);
    addr.len() == 40 && addr.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::acts;

    /// MAGIC в сети Arbitrum (адрес — docs.shellprotocol.io, решение 486) у биржи с id из 8 знаков: кнопка помещается в
    /// 64 байта и при нажатии даёт тот же id монеты; прежние данные с «0x» и id без адреса читаются как есть.
    #[test]
    fn long_venue_and_network_coin_fit_telegram_limit() {
        let coin = "0x539bde0d7dbd336b79148aa742883198bbf60342@arbitrum";
        let a = acts::e::open_entry("poloniex", coin, "MAGIC");
        assert!(
            a.data.len() <= crate::notify::callback::CALLBACK_DATA_MAX_BYTES,
            "{}",
            a.data
        );
        let (keyboard, notes) = acts::keyboard(std::slice::from_ref(&a));
        assert!(keyboard.is_some() && notes.is_empty(), "{notes:?}");
        let arg = a.data.strip_prefix("e:oe.poloniex.").unwrap();
        assert_eq!(full(arg), coin);
        assert_eq!(full(coin), coin);
        assert_eq!(
            short("0x539bde0d7dbd336b79148aa742883198bbf60342"),
            "539bde0d7dbd336b79148aa742883198bbf60342"
        );
        assert_eq!(short("MAGIC"), "MAGIC");
        assert_eq!(full("MAGIC"), "MAGIC");
    }
}
