//! Ордера Tristero, подпись которых могла быть опубликована: ключ денежного шага → сделка, счёт, монета, сумма, решён ли
//! исход. Из-за этого индекса проверка prior до любого маршрута и отказ в выводе монеты под живой подписью не
//! обращаются к базе, пока ордеров нет (Б3 критики 23.12.2026).
//! Запись шага — core_state kind settlement_action, id «tristero/<хеш>»; прошлые попытки — «…/closed/<digest>»
//! (settlement_intent::archive_attempt), их индекс не читает.
//! Кто вызывает: storage/foreign_orders.rs, venues/bsc_dex/tristero/{ledger, prior, execute, market}.rs.
//! От чего зависит: rusqlite. Настройки: нет.
use alloy_primitives::{Address, U256};
use rusqlite::{Connection, params};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{
        RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

/// Начало ключа денежного шага Tristero.
pub(crate) const PREFIX: &str = "tristero/";

/// Ордер в памяти.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) deal: String,
    pub(crate) account: String,
    pub(crate) chain: u64,
    pub(crate) coin: Address,
    pub(crate) amount: U256,
    /// Срок подписи (deadline, с): позже роутер и Permit2 её не примут.
    pub(crate) until: u64,
    /// Исход ещё не решён.
    pub(crate) open: bool,
}

#[derive(Default)]
pub(crate) struct Index {
    rows: RwLock<HashMap<String, Row>>,
    /// Был ли хоть один ордер (без замка — обычный путь сделки).
    any: AtomicBool,
    /// Запись ордера не читается — новые подписи запрещены.
    damaged: bool,
}

/// Регистрация до записи в базу: без recorded() ключ снимается (запись не удалась — подпись не опубликована).
pub(crate) struct Writing<'a> {
    index: &'a Index,
    key: Option<String>,
}

fn row(body: &str) -> Option<Row> {
    let v: Value = serde_json::from_str(body).ok()?;
    let m = &v["lookup"]["parse"]["tristero"];
    Some(Row {
        deal: v["operation"]["Order"]["deal_id"].as_str()?.to_owned(),
        account: m["account"].as_str()?.to_owned(),
        chain: m["order"]["chain"].as_u64()?,
        coin: m["order"]["q"]["src"].as_str()?.parse().ok()?,
        amount: m["order"]["amount"].as_str()?.parse().ok()?,
        until: m["order"]["q"]["deadline"].as_u64()?,
        open: v["result"].is_null(),
    })
}

impl Index {
    /// Что делает: ордера из учёта (по первичному ключу). Ошибки: SQLite; нечитаемая запись — damaged.
    pub(crate) fn restore(c: &Connection) -> rusqlite::Result<Self> {
        let mut q = c.prepare("SELECT id,body FROM core_state WHERE kind=?1 AND id>=?2 AND id<?3")?;
        let mut found = q.query(params![crate::gateway::settlement_intent::KIND, PREFIX, "tristero0"])?;
        let (mut rows, mut damaged) = (HashMap::new(), false);
        while let Some(r) = found.next()? {
            let id: String = r.get(0)?;
            if id.contains("/closed/") {
                continue;
            }
            match row(&r.get::<_, String>(1)?) {
                Some(x) => {
                    rows.insert(id, x);
                }
                None => damaged = true,
            }
        }
        let any = AtomicBool::new(!rows.is_empty());
        Ok(Self { rows: RwLock::new(rows), any, damaged })
    }

    pub(crate) fn unavailable() -> Self {
        Self { damaged: true, ..Self::default() }
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, HashMap<String, Row>> {
        self.rows.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, HashMap<String, Row>> {
        self.rows.write().unwrap_or_else(|e| e.into_inner())
    }

    /// Что делает: ордеров не было ни одного. Ошибок нет.
    pub(crate) fn is_empty(&self) -> bool {
        !self.any.load(Ordering::Acquire)
    }

    pub(crate) fn contains(&self, key: &str) -> bool {
        !self.is_empty() && self.read().contains_key(key)
    }

    /// Что делает: ключ ордера сделки у счёта. Возвращает: None — ордера нет.
    pub(crate) fn of_deal(&self, deal: &str, account: &str) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        self.read().iter().find(|(_, r)| r.deal == deal && r.account == account).map(|(k, _)| k.clone())
    }

    /// Что делает: сколько монеты счёта под живыми подписями — исход не решён, срок не раньше since (сырые единицы).
    pub(crate) fn held(&self, (chain, account, coin): (u64, &str, Address), since: u64) -> U256 {
        if self.is_empty() {
            return U256::ZERO;
        }
        self.read()
            .values()
            .filter(|r| r.open && r.until >= since && r.chain == chain && r.account == account && r.coin == coin)
            .fold(U256::ZERO, |a, r| a.saturating_add(r.amount))
    }

    /// Что делает: занимает ключ до записи и публикации. Возвращает: None — ключ занят или учёт повреждён.
    pub(crate) fn begin(&self, key: &str, row: Row) -> Option<Writing<'_>> {
        if self.damaged {
            return None;
        }
        let mut rows = self.write();
        if rows.contains_key(key) {
            return None;
        }
        self.any.store(true, Ordering::Release);
        rows.insert(key.to_owned(), row);
        Some(Writing { index: self, key: Some(key.to_owned()) })
    }

    /// Что делает: исход ордера записан — монета свободна, запись остаётся до новой попытки. Ошибок нет.
    pub(crate) fn settled(&self, key: &str) {
        if let Some(r) = self.write().get_mut(key) {
            r.open = false;
        }
    }

    /// Что делает: запись ушла в архив — ключ свободен для новой попытки. Ошибок нет.
    pub(crate) fn forget(&self, key: &str) {
        self.write().remove(key);
    }
}

/// Что делает: внесла ли сделка ядра этот итог в свои продажи (ledger save пишет Deal.sells той же записью, что и
/// остаток) — тогда он уже учтён и второй раз не выдаётся. Принимает: сделку, venue_ref итога. Ошибки: SQLite.
pub(crate) fn credited(c: &Connection, deal: &str, venue_ref: &str) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_state d, json_each(d.body,'$.sells') s
            WHERE d.kind='deal' AND d.id=?1 AND json_extract(s.value,'$.venue_ref')=?2)",
        params![deal, venue_ref],
        |r| r.get(0),
    )
}

impl Writing<'_> {
    pub(crate) fn recorded(mut self) {
        self.key = None;
    }
}

impl Drop for Writing<'_> {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            self.index.forget(&key);
        }
    }
}
