<!--
  Файл: ui/src/components/ReportButton.svelte
  Что делает: кнопка «скачать отчёт Excel» (решение 590): пока отчёт собирается — занята, ошибка — рядом. Уход со страницы
    отменяет запрос: сервер останавливает сборку книги. Файл сохраняется под именем из ответа.
  Кто вызывает: pages/Uncapped.svelte («Упущено» — решение 215, «Сделки, лимиты и капитал» — решение 590).
  От чего зависит: lib/api.js (download).
  Настройки: нет.
-->
<script>
  import { download } from '../lib/api.js';

  /** path — путь отчёта, query — функция: параметры периода, name — запасное имя файла, title — надпись. */
  let { path, query, name, title } = $props();
  let busy = $state(false);
  let error = $state('');
  let ctl = null;

  /** Скачивает отчёт за период экрана. Ошибка — в error; отмена — молча. */
  async function run() {
    const mine = new AbortController();
    ctl = mine;
    busy = true;
    error = '';
    try {
      await download(`${path}?${query()}`, name, mine.signal);
    } catch (e) {
      if (!mine.signal.aborted) error = `Отчёт не скачан: ${e.message}`;
    } finally {
      busy = false;
    }
  }
  $effect(() => () => ctl?.abort());
</script>

<button type="button" onclick={run} disabled={busy}>{busy ? 'Готовлю отчёт…' : title}</button>
{#if error}<span class="err">{error}</span>{/if}
