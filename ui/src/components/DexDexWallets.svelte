<!--
  Файл: ui/src/components/DexDexWallets.svelte
  Что делает: решение 573 — список кошельков строки «DEX ↔ DEX» сети (X кошельков; для сделки цикла бот берёт первый
    свободный по порядку): добавить, убрать, выше/ниже (GET/PUT /api/wallets/map/{row}/list). Первый кошелёк списка —
    привязка строки (её видят прежние экраны). Пустой список — циклы только сигналами: нет кошелька.
    Этап 7: у каждого кошелька — состояние (свободен / в сделке / в обмене / очередь занята / остановлена / просрочена /
    пауза — с причиной; core/cycle_wallets_view.rs) и заёмщик FlashCycle (допущен — режим займа; нет — только режим
    кошелька). При одном кошельке сделка видна как «очередь занята». Перечитывается по «↻».
    Решение 667: тот же кошелёк стоит и у биржи — предупреждение, что у кругов и сделок с биржами общие очередь и остаток.
  Кто вызывает: components/WalletMap.svelte (строка вида dex_dex).
  От чего зависит: lib/api.js, components/ErrorText.svelte.
  Настройки: нет (список — своя таблица и история, settings/accounts/edit_list.rs).
-->
<script>
  import { get, put, seg } from '../lib/api.js';
  import ErrorText from './ErrorText.svelte';

  /** row — ключ строки; wallets — все кошельки экрана ({id, name}); sharedWith — биржи, у которых стоит кошелёк id;
   *  onchange — перечитать экран. */
  let { row, wallets, sharedWith = () => [], onchange } = $props();

  let list = $state([]);
  let states = $state({});
  let pick = $state('');
  let error = $state('');

  const names = $derived(Object.fromEntries(wallets.map((w) => [w.id, w.name])));
  const free = $derived(wallets.filter((w) => !list.includes(w.id)));

  /** Читает список строки. */
  async function load() {
    try {
      const r = await get(`/api/wallets/map/${seg(row)}/list`);
      list = r.wallets;
      states = Object.fromEntries((r.states ?? []).map((x) => [x.wallet, x]));
    } catch (e) {
      error = e.message;
    }
  }

  /** Записывает новый порядок. */
  async function save(next) {
    error = '';
    try {
      await put(`/api/wallets/map/${seg(row)}/list`, { wallets: next });
      await load();
      onchange?.();
    } catch (e) {
      error = e.message;
    }
  }

  /** Сдвиг кошелька i на d (−1 выше, +1 ниже). */
  function move(i, d) {
    const next = [...list];
    [next[i], next[i + d]] = [next[i + d], next[i]];
    save(next);
  }

  $effect(() => {
    void row;
    load();
  });
</script>

<ol>
  {#each list as id, i (id)}
    <li>
      {names[id] ?? id}
      {#if states[id]}
        <span class:err={states[id].state !== 'свободен'}>— {states[id].state}{states[id].why ? `: ${states[id].why}` : ''}</span>
        <span class="muted">заёмщик {states[id].borrower ? 'допущен' : 'нет'}</span>
      {/if}
      <button disabled={i === 0} onclick={() => move(i, -1)} title="Выше">↑</button>
      <button disabled={i === list.length - 1} onclick={() => move(i, 1)} title="Ниже">↓</button>
      <button onclick={() => save(list.filter((x) => x !== id))}>Убрать</button>
      {#if sharedWith(id).length}
        <p class="err" role="alert">
          Этот же кошелёк стоит у {sharedWith(id).join(', ')}: очередь транзакций, остаток и паузы у кругов и сделок с биржами общие.
          Чтобы они не ждали друг друга, поставьте кругам отдельный кошелёк.
        </p>
      {/if}
    </li>
  {/each}
</ol>
{#if list.length === 0}<p class="muted">циклы только сигналами: нет кошелька</p>{/if}
<button onclick={load} title="Перечитать состояния">↻</button>
<select bind:value={pick}>
  <option value="">— добавить кошелёк —</option>
  {#each free as w (w.id)}<option value={w.id}>{w.name}</option>{/each}
</select>
<button disabled={!pick} onclick={() => { save([...list, pick]); pick = ''; }}>Добавить</button>
<ErrorText text={error} />
