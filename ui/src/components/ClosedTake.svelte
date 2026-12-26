<!--
  Файл: ui/src/components/ClosedTake.svelte
  Что делает: решение 670 — «Беру на себя» у продажи Ethereum, которая идёт закрытым путём (повторяется каждый блок или ждёт строителя):
    команда ядру ClosedTake. Идёт ли она на самом деле и что стало с монетой, отвечает ядро — ответ показан рядом.
    Решение 685: у сделки, которая ждёт открытия вывода с биржи, — «Решу сам»: та же команда, ядро ставит запись с кнопками.
  Кто вызывает: pages/Deals.svelte. От чего зависит: lib/api.js, lib/closedTake.js, lib/settings.svelte.js. Настройки: dex.evm_chain_id (чтение).
-->
<script>
  import { post } from '../lib/api.js';
  import { canTake, waitsWithdraw } from '../lib/closedTake.js';
  import { store } from '../lib/settings.svelte.js';

  /** deal — сделка экрана. */
  let { deal } = $props();
  let busy = $state(false);
  let answer = $state(null);

  async function take() {
    const wait = `Не ждать открытия вывода и решить самому: ${deal.qty} ${deal.direction.asset.ticker} (сделка ${deal.id})? Бот поставит запись с кнопками на экране «Ручное управление».`;
    const ask = waitsWithdraw(deal) ? wait : `Забрать ${deal.qty} ${deal.direction.asset.ticker} (сделка ${deal.id})? Попытка, которая уже у строителей, доиграет: вошла — монета продана, не вошла — она ваша.`;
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

{#if waitsWithdraw(deal)}
  <p>
    <span class="err">Ждёт открытия вывода до {new Date(deal.withdraw_closed.until).toLocaleTimeString()}.</span>
    <button disabled={busy} onclick={take}>Решу сам</button>
    {#if answer}<span class={answer.ok ? 'ok' : 'err'}>{answer.details}</span>{/if}
  </p>
{:else if canTake(deal, store.schema, store.values)}
  <p>
    {#if deal.builder_wait}<span class="err">Продажа ждёт строителя блоков Ethereum.</span>{/if}
    <button disabled={busy} onclick={take}>Беру на себя</button>
    {#if answer}<span class={answer.ok ? 'ok' : 'err'}>{answer.details}</span>{/if}
  </p>
{/if}
