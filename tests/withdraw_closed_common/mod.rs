//! Файл: tests/withdraw_closed_common/mod.rs
//! Что делает: проверка механизма, не запись — стенд решения 685: монеты сделки на bingx, продажа здесь в минус, на poloniex дороже, а
//! вывод с bingx закрыт до срока, который задаёт тест (door.rs). Живое ядро и SQLite — tests/exec_range_common на tests/deod_661_common.
//! Имена площадок — стенда: ядро имени биржи не знает, срок оно берёт из контракта шлюза. Суммы и цены условные.
//! Кто вызывает: tests/withdraw_closed_*_685.rs. От чего зависит: arb::core, tests/exec_range_common, tests/deod_661_common.
#![allow(dead_code)]

pub mod door;

use std::sync::Arc;
use std::time::{Duration, Instant};

use arb::core::deal::{Deal, Step};
use arb::core::types::Direction;
use rust_decimal::Decimal;

use crate::deod_661_common::shop::Bids;
use crate::deod_661_common::*;
use crate::exec_range_common::lane::Lane;
use crate::exec_range_common::*;
use door::{Door, Lock};

/// Срок закрытия вывода в тестах, где его пережидают.
pub const SHUT: Duration = Duration::from_secs(4);
/// Срок, до которого тест дойти не должен.
pub const LONG: Duration = Duration::from_secs(600);
/// Цена здесь, по которой сделка loss() в плюсе.
pub const GOOD: &str = "0.0095";
/// Строка хронологии о начале ожидания.
pub const WAITS: &str = "закрыт биржей: ждём до";
/// Строка хронологии о повторном выборе после отказа.
pub const AGAIN: &str = "Один раз выбираем выход заново";

pub struct Case {
    pub r: Range,
    pub lock: Arc<Lock>,
}

/// Стенд: продажи исполняются, вывод с bingx идёт через door.rs, тики монеты — каждые 50 мс. `there` — цена на poloniex.
pub async fn case(name: &str, there: &str, relays: u32) -> Case {
    let r = range(&format!("685-{name}"), there, "poloniex", relays).await;
    r.way.cuts.lock().unwrap().clear();
    let lock = Arc::new(Lock::default());
    let door = Door { lane: Lane { shop: r.s.bingx.clone(), way: r.way.clone() }, lock: lock.clone() };
    r.s.core.inner.deps.gw.register(Arc::new(door)).await;
    let core = r.s.core.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let _ = core.inner.coin_ticks.send(asset());
        }
    });
    Case { r, lock }
}

/// Сделка в минусе при продаже здесь: LEFT монет, вложено 255 и затраты 18.
pub fn loss() -> Deal {
    deal(REST, LEFT, "255")
}

/// Сделка loss(), купленная на bingx ради продажи на poloniex: вывода у неё ещё не было.
pub fn first_leg() -> Deal {
    let mut x = loss();
    x.direction = Direction { asset: asset(), buy_on: v("bingx"), sell_on: v("poloniex"), buy_cash: arb::core::types::Cash::Base, sell_cash: arb::core::types::Cash::Base };
    x.buy.as_mut().unwrap().request.venue = v("bingx");
    x
}

impl Case {
    pub fn here(&self, bids: Bids) {
        *self.r.s.bingx.0.bids.lock().unwrap() = bids;
    }

    pub fn deal(&self) -> Deal {
        self.r.s.saved(REST)
    }

    /// Ждёт, пока сделка начнёт ждать открытия вывода, и исполняет `then`. Запускать до сделки.
    pub fn once_waiting<F>(&self, then: F) -> tokio::task::JoinHandle<()>
    where
        F: FnOnce() + Send + 'static,
    {
        let core = self.r.s.core.clone();
        tokio::spawn(async move {
            let waits = || core.deals().iter().any(|d| d.id == REST && arb::core::withdraw_closed::waiting(d));
            while !waits() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            then();
        })
    }

    /// Чем кончилось: шаг, сколько запросов вывода дошло до биржи, сколько ордеров здесь.
    pub fn end(&self) -> (Step, usize, usize) {
        (self.deal().step, self.lock.asked.lock().unwrap().len(), self.r.s.orders().len())
    }

    /// Момент первого запроса вывода.
    pub fn first_asked(&self) -> Instant {
        self.lock.asked.lock().unwrap()[0]
    }

    /// Количества на выводе, который биржа приняла.
    pub fn moved(&self) -> Vec<Decimal> {
        self.r.way.sent.lock().unwrap().iter().map(|x| x.1).collect()
    }
}
