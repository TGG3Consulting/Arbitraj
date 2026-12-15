<!--
  Файл: ui/src/components/NetWallets.svelte
  Что делает: решение 540 (517 п. 7) — маппинг кошельков сети на её вкладке (экран «Площадки», площадка DEX сети):
    новая база (GET /api/wallets → per_net) — строки этой сети «биржа ↔ площадка», «DEX ↔ DEX», «Пробы и сигналы» тем же
    компонентом WalletMap (выбор кошелька — PUT /api/wallets/map). Кошелёк, уже привязанный к другой сети, бэкенд не
    привяжет (причина — под таблицей). Старая база — ничего не показывает (маппинг общий, экран «Маппинг кошельков»).
  Кто вызывает: pages/Venues.svelte.
  От чего зависит: lib/api.js, lib/flight.js, components/WalletMap.svelte.
  Настройки: нет (маппинг — своя таблица с историей, не настройки).
-->
<script>
  import { get } from '../lib/api.js';
  import { flight } from '../lib/flight.js';
  import WalletMap from './WalletMap.svelte';

  /** venue — id площадки DEX сети. */
  let { venue } = $props();

  let view = $state(null);
  let error = $state('');

  /** Перечитывает маппинг (signal — отмена). Ошибка — в error; отмена — ничего. */
  async function read(signal) {
    try {
      view = await get('/api/wallets', signal);
      error = '';
    } catch (e) {
      if (!e.aborted) error = e.message;
    }
  }
  /** Один запрос в полёте; уход со страницы — отмена. */
  const load = flight(read);

  $effect(() => {
    load();
    return () => load.cancel();
  });
</script>

{#if error}<p class="err">{error}</p>{/if}
{#if view?.per_net}
  <h3>Кошельки DEX сети</h3>
  <WalletMap {view} {venue} onchange={load} />
{/if}
