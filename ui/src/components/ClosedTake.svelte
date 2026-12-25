<!--
  Файл: ui/src/components/ClosedTake.svelte
  Что делает: решение 670 — «Беру на себя» у продажи Ethereum, которая идёт закрытым путём (повторяется каждый блок или ждёт строителя):
    команда ядру ClosedTake. Идёт ли она на самом деле и что стало с монетой, отвечает ядро — ответ показан рядом.
  Кто вызывает: pages/Deals.svelte. От чего зависит: lib/api.js, lib/closedTake.js, lib/settings.svelte.js. Настройки: dex.evm_chain_id (чтение).
-->
<script>
  import { post } from '../lib/api.js';
  import { canTake } from '../lib/closedTake.js';
  import { store } from '../lib/settings.svelte.js';

  /** deal — сделка экрана. */
  let { deal } = $props();
  let busy = $state(false);
  let answer = $state(null);

  async function take() {
    const ask = `Забрать ${deal.qty} ${deal.direction.asset.ticker} (сделка ${deal.id})? Попытка, которая уже у строителей, доиграет: вошла — монета продана, не вошла — она ваша.`;
    if (busy || !confirm(ask)) return;
    busy = true;
    try {
      answer = await post('/api/manual/command', { action: { ClosedTake: { deal_id: deal.id } } });
    } catch (e) {
      answer = { ok: false, details: e.message };
    } finally {
      busy = false;
    }
  }
</script>

{#if canTake(deal, store.schema, store.values)}
  <p>
    {#if deal.builder_wait}<span class="err">Продажа ждёт строителя блоков Ethereum.</span>{/if}
    <button disabled={busy} onclick={take}>Беру на себя</button>
    {#if answer}<span class={answer.ok ? 'ok' : 'err'}>{answer.details}</span>{/if}
  </p>
{/if}
