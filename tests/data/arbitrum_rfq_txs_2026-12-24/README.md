# Обмены RFQ на Arbitrum One: Swaap и Renegade (R4, П1)

- Логи и транзакции — публичный узел https://arb1.arbitrum.io/rpc, квитанции — https://arbitrum-one.public.blastapi.io (arb1 старые
  квитанции не отдаёт: «failed to decode receipt»); блок квитанции сверен с блоком транзакции. Код контракта — на блоке meta_*.json.
- Скрипт: tools/arbitrum_record/rfq_txs.py --receipt-rpc …; последние 12 транзакций. Только чтение.
- Renegade: последняя запись Darkpool — блок 479383931, позже логов нет; ни одна из 12 транзакций не идёт на Darkpool прямо.
- Тесты: tests/arbitrum_swaap_receipts.rs, tests/arbitrum_renegade_receipts.rs.

| Файл | SHA-256 |
| --- | --- |
| meta_renegade.json | d9b2150d19ebec15f370948e1f607700b84361562e6c255c604828aba90a3c83 |
| meta_swaap.json | 91d065f3001bce5a821e5575dc58dbc671003c5e5e1fa5134d5871d174212ef8 |
| raw_rpc_renegade.json.gz | 9bc09af7c044d9a72077475f6c7cd4881babbd676bb8226a7fbc7b85bf2527fb |
| raw_rpc_swaap.json.gz | 113e8cdd8f9f8b8195688852d98f323eb172b29d39a9dce24f209ec94c79744a |
| renegade.json | f6a69f8ec086c28a6887b7a6f8ac966cc670166f7454abb35d7bbb7ccdfbf434 |
| swaap.json | f15c9b26fa30509f897adc5c72ff5536b72da69f0178bfc77a85d3395211fd07 |
