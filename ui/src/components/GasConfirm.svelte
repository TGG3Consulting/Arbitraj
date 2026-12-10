<!--
  Файл: ui/src/components/GasConfirm.svelte
  Что делает: решение 497 (M1, spec-T Г) — вопрос «Продать?» при цене газа выше потолка на экране «Ручное управление»:
    первые вопросы (потолок и нужная цена, газ в USDT) и повторные (продажа не вошла за срок — нужная цена сейчас).
    [Да, продать] / [Нет] — POST /api/manual/command GasConfirm / GasConfirmNo (та же команда ядра, что у Telegram;
    без срока — Р18.1). Кнопки сделки на экране не трогаются. «Обновить» перечитывает (GET /api/manual/gas).
  Кто вызывает: pages/Manual.svelte.
  От чего зависит: lib/api.js.
  Настройки: нет.
-->
<script>
  import { get, post } from '../lib/api.js';

  let data = $state({ first: [], again: [] });
  let err = $state('');
  let result = $state('');

  /** Перечитывает ждущие вопросы. */
  async function load() {
    try {
      data = await get('/api/manual/gas');
      err = '';
    } catch (e) {
      err = String(e?.message ?? e);
    }
  }
  $effect(() => { load(); });

  /** Ответ на вопрос. */
  async function answer(yes, deal, nonce) {
    const kind = yes ? 'GasConfirm' : 'GasConfirmNo';
    try {
      const r = await post('/api/manual/command', { action: { [kind]: { deal, nonce } } });
      result = r.details;
    } catch (e) {
      result = String(e?.message ?? e);
    }
    load();
  }
</script>

{#if err}<p class="err">{err}</p>{/if}
{#if data.first.length || data.again.length}
  <section class="card">
    <h2>Продать? — газ выше потолка (решение 497)</h2>
    {#each data.first as g (g.deal)}
      <p class="row">
        Сделка {g.deal}: потолок {g.cap_gwei} gwei{g.cap_usdt != null ? ` (≈${g.cap_usdt} USDT)` : ''}, сейчас нужно
        {g.need_gwei} gwei{g.need_usdt != null ? ` (≈${g.need_usdt} USDT)` : ''}.
        <button onclick={() => answer(true, g.deal, null)}>Да, продать</button>
        <button onclick={() => answer(false, g.deal, null)}>Нет</button>
      </p>
    {/each}
    {#each data.again as a (a.deal + a.nonce)}
      <p class="row">
        Сделка {a.deal} (nonce {a.nonce}) не вошла: сейчас нужно {a.need_gwei} gwei. Пока вы решаете, отмены и предел
        ожидания не действуют.
        <button onclick={() => answer(true, a.deal, a.nonce)}>Да, продать</button>
        <button onclick={() => answer(false, a.deal, a.nonce)}>Нет</button>
      </p>
    {/each}
    {#if result}<p class="muted">{result}</p>{/if}
    <button onclick={load}>Обновить</button>
  </section>
{/if}
