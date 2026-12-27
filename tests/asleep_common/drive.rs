//! Файл: tests/asleep_common/drive.rs
//! Что делает: стенд решения 694 в действии — пачка сессии, пересмотр по сигналу, один круг перепроверки, записи журнала.
//! Кто вызывает: tests/asleep_*_694.rs. От чего зависит: tests/asleep_common/mod.rs (Stand), arb::venues::bsc_dex::pools.

use std::time::Duration;

use serde_json::json;

use arb::storage::journal::Entry as Record;
use arb::venues::bsc_dex::pools::admit::Members;
use arb::venues::bsc_dex::pools::asleep_lap;
use arb::venues::bsc_dex::pools::depth_review::Review;
use arb::venues::bsc_dex::pools::group::{Group, Topics};
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::session_lanes::EventLanes;

use super::{Stand, found};

impl Stand {
    /// Пачка сессии: спящие пулы слушаются только по добавлению ликвидности.
    pub async fn batch(&self, list: &[Entry]) -> (Group, Members, Review) {
        let mut g = Group::open(&self.p, "пачка").await.unwrap();
        let m = Members {
            pools: list.iter().map(found).collect(),
            deep: list.iter().map(|e| !e.asleep).collect(),
            missing: Vec::new(),
            abandoned: Vec::new(),
            loaded: true,
        };
        let (full, thin) = (0..list.len()).partition(|&i| m.deep[i]);
        g.set(&m.pools, full, Topics::Full).await.unwrap();
        g.set(&m.pools, thin, Topics::Liquidity).await.unwrap();
        (g, m, Review::new(&self.p))
    }

    /// Один пересмотр пачки по сигналу. false — сигнала нет полсекунды.
    pub async fn review(&self, (g, m, r): (&mut Group, &mut Members, &mut Review)) -> bool {
        let Ok(one) = tokio::time::timeout(Duration::from_millis(500), r.turn(&self.p)).await else { return false };
        assert!(r.run(&self.p, g, m, &mut EventLanes::new()).await.is_ok(), "пересмотр прерван");
        drop(one);
        true
    }

    /// Ровно один круг со сроком в секунду. Возвращает: запись журнала о нём.
    pub async fn lap(&self) -> Record {
        let was = self.laps().await.len();
        self.set(asleep_lap::EVERY, json!(1)).await;
        let t = tokio::spawn(asleep_lap::run(self.p.clone()));
        for _ in 0..1000 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            let mut l = self.laps().await;
            if l.len() > was {
                t.abort();
                let _ = t.await;
                return l.remove(0);
            }
        }
        panic!("круг не кончился за 10 с")
    }

    /// Итоги кругов, последний — первым.
    pub async fn laps(&self) -> Vec<Record> {
        self.journal("Перепроверка спящих пулов рынка: круг").await
    }

    /// Записи журнала с текстом `part`, последняя — первой.
    pub async fn journal(&self, part: &str) -> Vec<Record> {
        self.p.ctx.journal.flushed().await;
        let all = self.p.ctx.journal.list(500, None).await.unwrap();
        all.into_iter().filter(|e| e.message.contains(part)).collect()
    }
}
