<!--
  Файл: ui/src/components/PresellCuts.svelte
  Что делает: 29.11.2026 (живой CREO, «каждый непокрытый случай виден сразу») — на экране «Монеты» счётчик и список
    монет, у которых монеты в симуляции продажи до покупки не нарисованы подменой баланса (решение 407), и объём
    сделки урезан до чужих балансов (решение 380): монета, направление, хотели / проверено, прибыль до и после, вид
    причины, текст адаптера, что делать, сколько раз и когда последний. Данные — GET /api/coins/presell-cuts
    (core/presell_seen.rs, в памяти процесса: после перезапуска — с нуля). Перечитывается при открытии экрана и по
    кнопке «Обновить». Событие Telegram coin.presell_cut — экран «Уведомления».
  Кто вызывает: pages/Coins.svelte.
  От чего зависит: lib/api.js, components/ErrorText.svelte.
  Настройки: нет (событие — notify.event.enabled на «Уведомлениях»).
-->
<script>
  import { get } from '../lib/api.js';
  import ErrorText from './ErrorText.svelte';

  /** [Cut] — как отдаёт бэкенд (core/presell_seen.rs). */
  let list = $state([]);
  let error = $state('');

  /** Перечитывает список. Ошибка — в error. */
  async function load() {
    try {
      list = await get('/api/coins/presell-cuts');
      error = '';
    } catch (e) {
      error = e.message;
    }
  }

  /** Число без лишних нулей (строка или число бэкенда). */
  const num = (v) => (v === null || v === undefined ? '—' : String(Number(v)));

  load();
</script>

<section class="card">
  <h2>Объём урезан до чужих балансов: {list.length}</h2>
  <p class="muted">
    Монеты, у которых в симуляции продажи до покупки баланс кошелька не подменён (решение 407), и объём ограничен
    тем, что есть у других пулов (решение 380). Последний случай по монете и площадке продажи.
  </p>
  {#each list as c (`${c.sell_on}|${c.address ?? c.ticker}`)}
    <p>
      <strong>{c.ticker}</strong>
      {#if c.address}<code>{c.address}</code>{/if}
      ({c.buy_on} → {c.sell_on}): хотели {num(c.want)}, проверено {num(c.checked)}; прибыль {num(c.profit_was)} →
      {c.profit_now === null ? 'сделки нет' : num(c.profit_now)}; раз: {c.count}, последний {new Date(c.at).toLocaleString()}
      <br />Причина: {c.kind_text}{c.why ? ` (${c.why})` : ''}
      <br /><span class="muted">Что делать: {c.todo}</span>
    </p>
  {:else}
    <p class="muted">Случаев нет.</p>
  {/each}
  <button type="button" class="quiet" onclick={load}>Обновить</button>
  <ErrorText text={error} />
</section>
