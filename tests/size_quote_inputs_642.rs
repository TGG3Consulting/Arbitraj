//! Файл: tests/size_quote_inputs_642.rs
//! Что делает: решение 642 — входы отпечатка памяти котировок (quote/size_memory/stamp.rs), которые живут вне настроек и
//! состояния пула, на записях Ethereum:
//! - код крючка и проба исполнителя: четыре пула Uniswap V4 с крючком (executor_v7_hooks_ethereum_live_2026-12-24), их
//!   отпечатки кода (hook_idents_2026-12-24) — прочитан, событие обновления, перечитан; проба пройдена, срок вышел;
//! - ворота нативного V4 через Universal Router: код роутера Ethereum (v4native_codes_2026-12-23) прочитан и совпал;
//! - голова пулов Ambient и Fluid DEX Lite (qpause_581_order): ушла вперёд, сменила хеш на том же номере, потеряна.
//!
//! Каждый раз поколение настроек и номер головы прежние — отпечаток меняет именно этот вход.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/{route_common, v4native_hooks, v4native_node, v4native_rec, qpause_581_order}.
//! Моков нет: пулы, коды и заголовки — записи узла; локальный узел отвечает только ими.

#[allow(dead_code)]
#[path = "qpause_581_order/node.rs"]
mod node;
mod route_common;
#[allow(dead_code)]
#[path = "qpause_581_order/stand.rs"]
mod stand;
mod v4native_hooks;
mod v4native_node;
mod v4native_rec;

#[path = "size_quote_inputs_642/gates.rs"]
mod gates;
#[path = "size_quote_inputs_642/head.rs"]
mod head;

use alloy_primitives::Address;

use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::quote::size_memory::stamp::Stamp;

/// Отпечатки по шагам: каждый следующий обязан отличаться, настройки — нет.
struct Steps<'a> {
    p: &'a Parts,
    coin: Address,
    last: Stamp,
    settings: u64,
}

impl<'a> Steps<'a> {
    fn new(p: &'a Parts, coin: Address) -> Self {
        let last = Stamp::take(&p.quoting(), coin).expect("отпечаток собирается");
        let s = Steps {
            p,
            coin,
            last,
            settings: p.ctx.settings.generation(),
        };
        s.still("без смены входов");
        s
    }

    fn now(&self) -> Stamp {
        Stamp::take(&self.p.quoting(), self.coin).expect("отпечаток собирается")
    }

    fn still(&self, what: &str) {
        assert!(self.now() == self.last, "{what}: отпечаток прежний");
    }

    fn moved(&mut self, what: &str) {
        let now = self.now();
        assert!(now != self.last, "{what}: отпечаток должен смениться");
        assert_eq!(
            self.p.ctx.settings.generation(),
            self.settings,
            "{what}: настройки прежние"
        );
        self.last = now;
    }
}
