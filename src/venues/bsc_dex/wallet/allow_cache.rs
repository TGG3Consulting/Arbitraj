//! Файл: venues/bsc_dex/wallet/allow_cache.rs
//! Что делает: разрешения кошелька (ERC-20 → Permit2 и Permit2 → Universal Router) в памяти для котировки (решение 61):
//! котировка живого экрана идёт на каждом тике, и два eth_call разрешений на каждую (quote/approve_gas.rs) забивали
//! очередь узла. Разрешения кошелька меняются только его собственными транзакциями (approve, обмен списывает
//! разрешение) — поэтому значения держатся до любой транзакции кошелька: при отправке и при её итоге память
//! очищается (exec/txs.rs — одиночная; exec/bundle_send.rs — бандл свопов, решение 271, дополнение), следующее чтение — с узла. Сделка и проба читают разрешения с узла всегда (plan.rs).
//! Решение 122 (часть X): так же в памяти — ERC-20 allowance кошелька исполнителю ArbExecutor (erc20), чтобы котировка
//! маршрута через исполнитель не спрашивала узел на каждом тике; сделка читает разрешение с узла всегда. Решение 271
//! (ревью): так же — ERC-20 allowance кошелька роутеру форка (первый хоп графа — форк, quote/approve_gas.rs).
//! Решение 770: quiet — копия, которая узел не ждёт (обмен валюты возврата, gateway/quote_stage.rs memory_only): разрешения в памяти нет — ответ «разрешения нет»
//! (газ approve нужен), а чтение идёт фоном в общую память. Спрошенное однажды запоминается (wanted) и после транзакции кошелька (clear) читается заново само —
//! к следующему расчёту оно уже в памяти. Чтение, начатое до clear, в память не ложится. Прочие снимки и живая котировка — как раньше.
//! Кто вызывает: quote/approve_gas.rs, quote/approve_bundle.rs (read, erc20), exec/txs.rs, exec/bundle_send.rs (clear), frozen.rs (snapshot, решение 217; quiet, решение 770).
//! От чего зависит: wallet/approve.rs (Read, read), wallet/approve_executor.rs (allowance).
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use alloy_primitives::{Address, U256};

use crate::gateway::errors::GatewayResult;
use crate::gateway::urgency::{self, Urgency};

use super::super::ctx::Ctx;
use super::super::node::kept_read;
use super::approve::{self, Read};

/// Ключ: (токен, Permit2, Universal Router).
type Key = (Address, Address, Address);

/// Что тихая копия спрашивала: пара разрешений Permit2 или ERC-20 (токен, тратящий).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Want {
    Permit(Key),
    Erc20(Address, Address),
}

/// Спрошенное тихими копиями: кто читает (окружение и кошелёк) и сколько раз память очищалась.
#[derive(Default)]
struct Wanted {
    all: Mutex<HashMap<Want, (Ctx, Address)>>,
    round: AtomicU64,
}

/// Общая память, из которой взята тихая копия, и живое окружение: снимок держит настройки на свой момент.
#[derive(Clone)]
struct Live {
    memory: Box<Allowances>,
    ctx: Ctx,
}

/// Разрешения по (токен, Permit2, Universal Router). Дешёво клонируется; одна на адаптер (parts.rs).
#[derive(Clone, Default)]
pub struct Allowances {
    wanted: Arc<Wanted>,
    /// Только у тихой копии.
    live: Option<Live>,
    map: Arc<Mutex<HashMap<Key, Read>>>,
    /// ERC-20 allowance по (токен, тратящий) — исполнитель ArbExecutor (решение 122, часть X) или роутер форка (решение 271).
    erc20: Arc<Mutex<HashMap<(Address, Address), U256>>>,
}

impl Allowances {
    /// Разрешения из памяти или с узла (и в память). Принимает: токен, кошелёк, Permit2, Universal Router.
    /// Ошибки: узел.
    pub async fn read(
        &self,
        ctx: &Ctx,
        token: Address,
        wallet: Address,
        permit2: Address,
        ur: Address,
    ) -> GatewayResult<Read> {
        if let Some(r) = self.known_permit((token, permit2, ur)) {
            return Ok(r);
        }
        if let Some(live) = &self.live {
            let key = (token, permit2, ur);
            let none = Read { erc20: U256::ZERO, permit2: U256::ZERO, expiration: 0 };
            return Ok(live.memory.known_permit(key).unwrap_or_else(|| {
                live.memory.later(&live.ctx, Want::Permit(key), wallet);
                none
            }));
        }
        // Решение 630: чтение в кэш брошенный расчёт не прерывает (node/kept_read.rs).
        let key = (Arc::as_ptr(&self.map) as usize, format!("{token:#x}:{wallet:#x}:{permit2:#x}:{ur:#x}"));
        let read = self.clone().ask_permit(ctx.clone(), wallet, (token, permit2, ur));
        kept_read::once(ctx, "permit2", key, read).await
    }

    /// Разрешения Permit2 из памяти. Ошибок нет.
    fn known_permit(&self, key: Key) -> Option<Read> {
        self.map.lock().unwrap_or_else(|p| p.into_inner()).get(&key).copied()
    }

    /// Разрешения Permit2 с узла — в память (уже там — без узла). Ошибки: узел.
    async fn ask_permit(self, ctx: Ctx, wallet: Address, key: Key) -> GatewayResult<Read> {
        if let Some(r) = self.known_permit(key) {
            return Ok(r);
        }
        let r = approve::read(&ctx, key.0, wallet, key.1, key.2).await?;
        self.map.lock().unwrap_or_else(|p| p.into_inner()).insert(key, r);
        Ok(r)
    }

    /// ERC-20 allowance кошелька тратящему (исполнителю или роутеру форка) из памяти или с узла (и в память). Принимает: токен, кошелёк,
    /// тратящий. Ошибки: узел.
    pub async fn erc20(
        &self,
        ctx: &Ctx,
        token: Address,
        wallet: Address,
        spender: Address,
    ) -> GatewayResult<U256> {
        if let Some(v) = self.known(token, spender) {
            return Ok(v);
        }
        if let Some(live) = &self.live {
            return Ok(live.memory.known(token, spender).unwrap_or_else(|| {
                live.memory.later(&live.ctx, Want::Erc20(token, spender), wallet);
                U256::ZERO
            }));
        }
        // Решение 630: чтение в кэш брошенный расчёт не прерывает (node/kept_read.rs).
        let key = (Arc::as_ptr(&self.erc20) as usize, format!("{token:#x}:{wallet:#x}:{spender:#x}"));
        let read = self.clone().ask(ctx.clone(), token, wallet, spender);
        kept_read::once(ctx, "allowance", key, read).await
    }

    /// Разрешение (токен, тратящий) из памяти. Ошибок нет.
    fn known(&self, token: Address, spender: Address) -> Option<U256> {
        let all = self.erc20.lock().unwrap_or_else(|p| p.into_inner());
        all.get(&(token, spender)).copied()
    }

    /// Разрешение с узла — в память (уже там — без узла). Ошибки: узел.
    async fn ask(self, ctx: Ctx, token: Address, wallet: Address, spender: Address) -> GatewayResult<U256> {
        if let Some(v) = self.known(token, spender) {
            return Ok(v);
        }
        let v = super::approve_executor::allowance(&ctx, token, wallet, spender).await?;
        let mut all = self.erc20.lock().unwrap_or_else(|p| p.into_inner());
        all.insert((token, spender), v);
        Ok(v)
    }

    /// Решение 217: копия разрешений из памяти на этот момент (замороженная котировка, venues/bsc_dex/frozen.rs) —
    /// своя память, не очищается транзакциями кошелька (наша же покупка не убирает газ разрешений из расчёта по
    /// сделке). Чего в памяти не было — котировка прочтёт с узла (живое). Ошибок нет.
    pub fn snapshot(&self) -> Allowances {
        Allowances {
            wanted: Default::default(),
            live: None,
            map: Arc::new(Mutex::new(
                self.map.lock().unwrap_or_else(|p| p.into_inner()).clone(),
            )),
            erc20: Arc::new(Mutex::new(
                self.erc20.lock().unwrap_or_else(|p| p.into_inner()).clone(),
            )),
        }
    }

    /// Решение 770: такая же копия, но узел она не ждёт (см. шапку). Принимает: живое окружение — им читает фон. Ошибок нет.
    pub fn quiet(&self, ctx: &Ctx) -> Allowances {
        let live = Live { memory: Box::new(self.clone()), ctx: ctx.clone() };
        Allowances { live: Some(live), ..self.snapshot() }
    }

    /// Тихая ли это копия. Ошибок нет.
    pub fn is_quiet(&self) -> bool {
        self.live.is_some()
    }

    /// Фоновое чтение в общую память; спрошенное запоминается. Уже спрашивали — чтение идёт или прошло: второго нет. Ошибок нет.
    fn later(&self, ctx: &Ctx, want: Want, wallet: Address) {
        let had = self.wanted.all.lock().unwrap_or_else(|p| p.into_inner()).insert(want, (ctx.clone(), wallet));
        if had.is_none() {
            self.fetch(ctx.clone(), want, wallet);
        }
    }

    /// Чтение отдельной задачей. Сбой узла — запись о спрошенном снимается: следующий расчёт спросит снова. Ошибок нет.
    fn fetch(&self, ctx: Ctx, want: Want, wallet: Address) {
        let (me, round) = (self.clone(), self.wanted.round.load(Ordering::SeqCst));
        let work = async move {
            // Пока читали, кошелёк отправил транзакцию — ответ мог устареть: его место займёт чтение после clear.
            let fresh = |me: &Allowances| me.wanted.round.load(Ordering::SeqCst) == round;
            let ok = match want {
                Want::Permit(key) => approve::read(&ctx, key.0, wallet, key.1, key.2).await.map(|r| {
                    let mut all = me.map.lock().unwrap_or_else(|p| p.into_inner());
                    if fresh(&me) {
                        all.insert(key, r);
                    }
                }),
                Want::Erc20(token, spender) => super::approve_executor::allowance(&ctx, token, wallet, spender).await.map(|v| {
                    let mut all = me.erc20.lock().unwrap_or_else(|p| p.into_inner());
                    if fresh(&me) {
                        all.insert((token, spender), v);
                    }
                }),
            };
            if ok.is_err() && fresh(&me) {
                me.wanted.all.lock().unwrap_or_else(|p| p.into_inner()).remove(&want);
            }
        };
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(urgency::scope(Urgency::Quote, work));
        }
    }

    /// Транзакция кошелька ушла или завершилась — разрешения могли измениться. Спрошенное тихими копиями читается заново фоном. Ошибок нет.
    pub fn clear(&self) {
        self.wanted.round.fetch_add(1, Ordering::SeqCst);
        self.map.lock().unwrap_or_else(|p| p.into_inner()).clear();
        self.erc20.lock().unwrap_or_else(|p| p.into_inner()).clear();
        let again: Vec<_> = self.wanted.all.lock().unwrap_or_else(|p| p.into_inner()).iter().map(|(w, x)| (*w, x.clone())).collect();
        for (want, (ctx, wallet)) in again {
            self.fetch(ctx, want, wallet);
        }
    }
}
