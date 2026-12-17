<!--
  Файл: ui/src/components/DexDexWallets.svelte
  Что делает: решение 573 — список кошельков строки «DEX ↔ DEX» сети (X кошельков; для сделки цикла бот берёт первый
    свободный по порядку): добавить, убрать, выше/ниже (GET/PUT /api/wallets/map/{row}/list). Первый кошелёк списка —
    привязка строки (её видят прежние экраны). Пустой список — циклы только сигналами: нет кошелька.
  Кто вызывает: components/WalletMap.svelte (строка вида dex_dex).
  От чего зависит: lib/api.js, components/ErrorText.svelte.
  Настройки: нет (список — своя таблица и история, settings/accounts/edit_list.rs).
-->
<script>
  import { get, put, seg } from '../lib/api.js';
  import ErrorText from './ErrorText.svelte';

  /** row — ключ строки; wallets — все кошельки экрана ({id, name}); onchange — перечитать экран. */
  let { row, wallets, onchange } = $props();

  let list = $state([]);
  let pick = $state('');
  let error = $state('');

  const names = $derived(Object.fromEntries(wallets.map((w) => [w.id, w.name])));
  const free = $derived(wallets.filter((w) => !list.includes(w.id)));

  /** Читает список строки. */
  async function load() {
    try {
      list = (await get(`/api/wallets/map/${seg(row)}/list`)).wallets;
    } catch (e) {
      error = e.message;
    }
  }

  /** Записывает новый порядок. */
  async function save(next) {
    error = '';
    try {
      await put(`/api/wallets/map/${seg(row)}/list`, { wallets: next });
      list = next;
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
      <button disabled={i === 0} onclick={() => move(i, -1)} title="Выше">↑</button>
      <button disabled={i === list.length - 1} onclick={() => move(i, 1)} title="Ниже">↓</button>
      <button onclick={() => save(list.filter((x) => x !== id))}>Убрать</button>
    </li>
  {/each}
</ol>
{#if list.length === 0}<p class="muted">циклы только сигналами: нет кошелька</p>{/if}
<select bind:value={pick}>
  <option value="">— добавить кошелёк —</option>
  {#each free as w (w.id)}<option value={w.id}>{w.name}</option>{/each}
</select>
<button disabled={!pick} onclick={() => { save([...list, pick]); pick = ''; }}>Добавить</button>
<ErrorText text={error} />
