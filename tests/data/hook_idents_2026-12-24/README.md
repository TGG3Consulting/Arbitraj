# Код крючков пулов записей executor_v7_hooks_* · 2026-12-24 (решение 617)

- ethereum: https://rpc.sentio.xyz/mainnet, блок 26699142, хеш `0xe63367e1ba3c44fa8fd7eace34a0d4e348bc871d8ba750b7921ed95a222bf1ff`, крючков 4, прокси 1
- base: https://rpc.sentio.xyz/base, блок 74556576, хеш `0x86e437e0c0c056a70488555d765b417a076804d373a1ee8974544fa7801f3f34`, крючков 11, прокси 0
- arbitrum: https://rpc.sentio.xyz/arbitrum-one, блок 536234208, хеш `0xfa8b461898e5a8de5a1016e64ca835e4389fd2b0a206ffbe7eece6c23ce5ecf2`, крючков 2, прокси 0
- bsc: https://rpc.sentio.xyz/bsc, блок 141189187, хеш `0xab45382c753646ec18c61b61a1145e5171c6e08a8036ed5f115b87032dfb872c`, крючков 12, прокси 2

Поля idents.json — как у бота (src/venues/bsc_dex/check/hook_code.rs Ident). Источник: `scripts/record_hook_idents.py`. Все запросы и ответы — raw_rpc.json.gz. Транзакций нет. Читает tests/v4native_617_hooks.rs.
