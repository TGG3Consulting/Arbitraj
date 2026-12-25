// Файл: ui/src/lib/sequencerUrl.js
// Что делает: решение 670 — предупреждение под адресом канала Base и Arbitrum, если обмен отдаётся не официальному секвенсору сети:
//   посторонний узел видит транзакцию до блока. На отправку не влияет.
// Кто вызывает: components/ChannelCard.svelte. От чего зависит: ничего (чистая функция).
// Адреса — из документов репозитория: Base — docs/BASE_ETHEREUM_SETTINGS.md, Arbitrum — docs/notes/networks/arbitrum.md.

/** Официальный секвенсор по id канала. */
export const SEQUENCERS = { base_public: 'https://mainnet-sequencer.base.org', sequencer: 'https://arb1-sequencer.arbitrum.io/rpc' };

/** Предупреждение или ''. Принимает: id канала, channel.url (пусто — не задан, предупреждать не о чем). */
export function sequencerWarning(id, url) {
  const own = SEQUENCERS[id];
  if (!own || !url || String(url).replace(/\/+$/, '') === own) return '';
  return `адрес — не официальный секвенсор сети: этот узел видит наш обмен до блока и может его передать. Официальный — ${own}`;
}
