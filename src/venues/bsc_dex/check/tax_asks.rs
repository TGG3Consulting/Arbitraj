//! Файл: venues/bsc_dex/check/tax_asks.rs
//! Что делает: решение 583 (М12) — заявки очереди налогов («Перепроверить», откат продажи выхода) у цикла налогов: и между
//! проходами (take), и внутри прохода между пачками (intake). Раньше очередь читалась только между проходами, и при долгом
//! проходе кнопка и перепроверка после отката продажи ждали его конца.
//! - берутся только монеты цикла (`all`), прочие — мимо, как раньше между проходами;
//! - acc — счёт сделки у монеты (tax_wallet.rs): ставится со своей заявкой и снимается сразу после итога проверки ИМ — новый
//!   счёт той же монеты, пришедший позже, итог старого не снимет;
//! - взятая заявка помнится в очереди, пока её проба не кончилась (Queue::finish, finish_by): новый цикл (new) берёт
//!   недоделанные прежнего; заявка на монету текущей пачки ждёт в очереди и берётся после пачки — проба повторяется;
//! - проба по заявке кончилась — монета сразу в очередь пробы пулов через исполнитель (pass_queue), как между проходами;
//! - решение 631: new — начало цикла (Queue::begin): прежний цикл, ещё не отменённый пересподпиской, заявок больше не получает,
//!   а его next замирает до отмены;
//! - обычных монет в проходе не осталось — заявки не берутся: проход кончается, их берёт цикл между проходами.
//!
//! Очередь пуста — ничего не делает. Кто вызывает: check/tax_cycle.rs, check/tax_pass.rs; тесты.
//! От чего зависит: check/recheck.rs (Queue, By), check/probe_order.rs, check/tax_wallet.rs. Настройки: нет.

use std::collections::{HashMap, HashSet};

use alloy_primitives::Address;

use super::super::pools::listen::Pools;
use super::probe_order::Order;
use super::recheck::{By, Queue};
use super::tax_pass::{Pass, Res};
use super::tax_wallet;

/// Заявки цикла налогов (см. шапку).
pub struct Asks<'a> {
    all: &'a [(Address, String)],
    queue: Queue,
    pass_queue: Queue,
    /// Монеты на перепроверке кошельком сделки → его счёт и id сделки (дополнение 10.11 к 247/252), до итога проверки.
    pub acc: HashMap<Address, By>,
    /// Взятые заявки, чья проба ещё не кончилась.
    now: HashSet<Address>,
}

impl<'a> Asks<'a> {
    /// Заявки нового цикла: недоделанные прежнего — снова в очередь. Принимает: монеты цикла, очередь налогов, очередь
    /// пробы пулов через исполнитель. Ошибок нет.
    pub fn new(all: &'a [(Address, String)], queue: Queue, pass_queue: Queue) -> Self {
        Asks { all, queue: queue.begin(), pass_queue, acc: HashMap::new(), now: HashSet::new() }
    }

    /// Между проходами: вся очередь. Возвращает: монеты цикла из неё, порядком `all`. Ошибок нет.
    pub fn take(&mut self) -> Vec<(Address, String)> {
        self.pull(true)
    }

    /// Между проходами: ждёт очередь и забирает её всю (take). Цикл сменён новым — не кончается (решение 631): сигнал отдан
    /// текущему циклу, этот вот-вот отменят. Ошибок нет.
    pub async fn next(&mut self) -> Vec<(Address, String)> {
        if self.queue.current() {
            self.queue.notified().await;
            let list = self.take();
            if self.queue.current() {
                return list;
            }
        }
        std::future::pending().await
    }

    /// Между пачками прохода: заявки — в начало его порядка. Ошибок нет.
    pub fn intake(&mut self, p: &Pools, order: &mut Order, pass: &mut Pass) {
        if order.open() == 0 {
            return;
        }
        let list = self.pull(false);
        order.ask(p, &list);
        pass.asked.extend(list);
    }

    /// Забирает очередь (`whole`) или только заявки. Ошибок нет.
    fn pull(&mut self, whole: bool) -> Vec<(Address, String)> {
        let (coins, mut by, asks) = self.queue.take_taxes(whole);
        if coins.is_empty() {
            return Vec::new();
        }
        let list: Vec<(Address, String)> = self.all.iter().filter(|(a, _)| coins.contains(a)).cloned().collect();
        let known: HashSet<Address> = list.iter().map(|x| x.0).collect();
        for a in asks {
            if known.contains(&a) {
                self.now.insert(a);
                self.acc.extend(by.remove(&a).map(|b| (a, b)));
            } else {
                self.queue.finish(&a);
                self.queue.finish_by(&a);
            }
        }
        list
    }

    /// Монета идёт по заявке (проба ещё не кончилась). Ошибок нет.
    pub fn asked(&self, a: &Address) -> bool {
        self.now.contains(a)
    }

    /// Проба монеты кончилась (итог или ожидание). Ошибок нет.
    pub fn done(&mut self, a: &Address) {
        if self.now.remove(a) {
            self.queue.finish(a);
            self.pass_queue.add(&[*a]);
        }
    }

    /// Итог проверки кошельком сделки: в проход (последний на монету), счёт — снят, если это не ожидание. Ошибок нет.
    pub fn deal(&mut self, a: Address, r: Res, done: &mut Vec<(Address, Res)>) {
        done.retain(|x| x.0 != a);
        done.push((a, r));
        tax_wallet::settle(&mut self.acc, &[(a, r)]);
        if !self.acc.contains_key(&a) {
            self.queue.finish_by(&a);
        }
    }
}
