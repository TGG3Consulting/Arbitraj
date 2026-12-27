//! Файл: tests/cancel_settings_634.rs
//! Что делает: решение 634 — запись настройки или секрета, пока транзакция Ethereum или Base ждёт блока, не срывает её отмену
//! (send/ready_again.rs, send/cancel.rs, send/track.rs). Проверяет: отмена ушла и очередь свободна после посторонней настройки,
//! секрета, выключения канала, очистки его адреса; сменился адрес — отмена уходит на новый; адрес недоступен — цена и счёт отмен не растут, и
//! после починки уходит та же первая отмена; сама сделка после смены настроек по-прежнему не отправляется; BSC — каналы те же.
//! Один тест на всё: номер изменения секретов общий на процесс (secrets/vault.rs), соседний тест сорвал бы отправку сделки.
//! Кто вызывает: cargo test. От чего зависит: tests/private_buy_common, arb::venues::bsc_dex::send. Настройки: числа сцены.

mod private_buy_common;

use std::borrow::Cow;
use std::time::Duration;

use alloy_primitives::{Address, Bytes, U256};
use serde_json::json;
use zeroize::Zeroizing;

use arb::core::types::{Side, TxOutcome};
use arb::gateway::errors::{ErrorCode, GatewayResult};
use arb::secrets::crypto::KdfParams;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::exec::txs::{self, Done, Env, Goal};
use arb::venues::bsc_dex::send::{channels, ready};
use arb::venues::bsc_dex::wallet::nonce::Nonces;
use private_buy_common::{BSC, ETH, Fate, NONCE, Net, channel_on, posts_until, raw_of, scene, set, swap_of};

const BASE: Net =
    Net { place: "base_dex", all: &["base_dex"], chain_id: 8453, chain: "base", gas_mode: "op_stack_eip1559", ticker: "ETH" };

/// Что записали между отправкой и отменой.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Write {
    Nothing,
    OtherSetting,
    Secret,
    ChannelOff,
    UrlCleared,
    ChannelMoved,
    /// Адрес не отвечает несколько сроков отмены, затем снова прежний.
    ChannelDown,
}

async fn write(c: &Ctx, url: &str, channel: &str, what: Write) {
    let own = || Scope::Channel(channel.into());
    match what {
        Write::Nothing => {}
        Write::OtherSetting => set(c, "coin.blocked", Scope::Coin("CAKE".into()), json!(true)).await,
        Write::Secret => {
            let kdf = KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };
            let value = Some(Zeroizing::new("посторонний".to_string()));
            c.vault.change(Zeroizing::new("local-fixture".into()), "bingx.api_key", value, kdf).await.unwrap();
        }
        Write::ChannelOff => set(c, "channel.enabled", own(), json!(false)).await,
        Write::UrlCleared => {
            c.settings.set("channel.url", own(), None, "тест").await.unwrap();
        }
        Write::ChannelMoved => set(c, "channel.url", own(), json!(format!("{url}/send/moved"))).await,
        Write::ChannelDown => {
            // Порт 9 (discard) никто не слушает.
            set(c, "channel.url", own(), json!("http://127.0.0.1:9/send")).await;
            tokio::time::sleep(Duration::from_millis(1200)).await;
            set(c, "channel.url", own(), json!(format!("{url}/send/{channel}"))).await;
        }
    }
}

/// Транзакция сцены. Обмен и разрешение Ethereum открытым каналом не уходят (решения 670, 730), поэтому там — вывод: слежение и отмена у них одни.
async fn first(net: Net, env: &Env, nonces: &Nonces) -> GatewayResult<Done> {
    if net.place != ETH.place {
        return swap_of(env, nonces, Side::Sell, 0x34).await;
    }
    let slot = nonces.acquire(&env.ctx).await?;
    let (token, transfer) = (Address::repeat_byte(0x42), vec![0xa9, 0x05, 0x9c, 0xbb].into());
    let send = txs::send(env, &slot, token, transfer, U256::ZERO, Goal::Withdraw, None);
    tokio::time::timeout(Duration::from_secs(20), send).await.expect("итог вывода не пришёл")
}

/// Транзакция не вошла, между отправкой и отменой — запись. Возвращает: канал и байты отмены.
async fn cancelled(net: Net, channel: &str, what: Write) -> (String, String) {
    let at = format!("{} {what:?}", net.place);
    let (w, url, env, nonces) = scene(net, &format!("cancel634-{}-{what:?}", net.place)).await;
    channel_on(&env.ctx, &url, channel, "single", Some(net.chain)).await;
    if net.place == BASE.place {
        let own = || Scope::Venue(net.place.into());
        set(&env.ctx, "dex.op_gas_price_oracle", own(), json!("0x420000000000000000000000000000000000000F")).await;
        set(&env.ctx, "dex.op_quote_tx_bytes", own(), json!(4096)).await;
    }
    *w.fate.lock().unwrap() = Fate::Cancelled;
    let job = tokio::spawn({
        let (env, nonces) = (env.clone(), nonces.clone());
        async move { first(net, &env, &nonces).await }
    });
    assert_eq!(posts_until(&w, 1).await.len(), 1, "{at}: транзакция не ушла");
    write(&env.ctx, &url, channel, what).await;
    let done = job.await.unwrap_or_else(|e| panic!("{at}: {e}; отправок {}", w.posts.lock().unwrap().len()));
    let done = done.unwrap_or_else(|e| panic!("{at}: {}", e.message));
    assert_eq!((done.chain.outcome, done.chain.nonce, done.cancels.len()), (TxOutcome::NotIncluded, NONCE, 1), "{at}");
    assert!(nonces.not_halted(&env.ctx).is_ok(), "{at}: очередь стоит");
    let sent = posts_until(&w, 2).await;
    assert_eq!(sent.len(), 2, "{at}: {sent:?}");
    (sent[1].0.clone(), raw_of(&sent[1].1))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_written_setting_never_stops_the_cancellation() {
    for (net, channel) in [(ETH, "ethereum_public"), (BASE, "base_public")] {
        let first = cancelled(net, channel, Write::Nothing).await;
        assert_eq!(first.0, channel);
        // Байты те же: цена поднята ровно один раз, в том числе после нескольких неушедших попыток.
        for what in [Write::OtherSetting, Write::Secret, Write::ChannelOff, Write::UrlCleared, Write::ChannelDown] {
            assert_eq!(cancelled(net, channel, what).await, first, "{} {what:?}", net.place);
        }
        assert_eq!(cancelled(net, channel, Write::ChannelMoved).await, ("moved".to_string(), first.1), "{}", net.place);
    }

    // Сделка: настройки сменились после подготовки канала — отказ, как раньше; для отмены канал готов.
    let (w, url, env, _) = scene(ETH, "cancel634-deal").await;
    let c = &env.ctx;
    channel_on(c, &url, "ethereum_public", "single", Some("ethereum")).await;
    let old = [ready::prepare(c, channels::find("ethereum_public").unwrap()).unwrap_or_else(|s| panic!("{s:?}"))];
    write(c, &url, "ethereum_public", Write::OtherSetting).await;
    let e = old[0].send(c, &[Bytes::from(vec![2, 1])], 0, Default::default(), &mut None).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::NotConfigured);
    assert!(w.posts.lock().unwrap().is_empty());
    assert_eq!(ready::for_cancel(c, &old).unwrap_or_else(|e| panic!("{}", e.message)).len(), 1);
    // Канал не готов, и адрес у него уже другой: прежним каналом отмена не идёт.
    write(c, &url, "ethereum_public", Write::ChannelOff).await;
    set(c, "channel.url", Scope::Channel("ethereum_public".into()), json!(format!("{url}/send/other"))).await;
    assert_eq!(ready::for_cancel(c, &old).err().expect("канала нет").code, ErrorCode::NotConfigured);

    // BSC: каналы отмены — те же самые, без подготовки заново.
    let (_w, url, env, _) = scene(BSC, "cancel634-bsc").await;
    channel_on(&env.ctx, &url, "blockrazor", "single", None).await;
    let old = [ready::prepare(&env.ctx, channels::find("blockrazor").unwrap()).unwrap_or_else(|s| panic!("{s:?}"))];
    write(&env.ctx, &url, "blockrazor", Write::ChannelOff).await;
    assert!(matches!(ready::for_cancel(&env.ctx, &old), Ok(Cow::Borrowed(_))));
}
