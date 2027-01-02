<!--
  Файл: ui/src/pages/Manual.svelte
  Решение 497 (M1): вверху — вопрос «Продать?» при газе выше потолка (components/GasConfirm.svelte).
  Что делает: экран «Ручное управление» (решение 37): алерты застрявших монет (сделка, площадка, монета,
    количество, итог при продаже сейчас % — решение 247: плюс прибыль, минус убыток, красный только при убытке, время) с кнопками «Продать сейчас» и «Беру на себя»; монеты «Беру на себя»
    (сделка, площадка, монета, количество, причина, когда взяты) с кнопкой «Вернуть боту» (возврат по реальному
    балансу площадки — считает ядро). Данные — GET /api/manual, команды — POST /api/manual/command
    (источник — интерфейс, пишется в журнал). Пока ядро не подключено — «нет данных» (503) с причиной.
    Решение 100: остановленные сделки (продажа не прошла, исход неизвестен, прервана перезапуском) — «Продать сейчас»
    (бот продаёт по рынку то, что реально на площадке) и «Продано вручную» (человек продал сам и вводит выручку
    USDT — сделка закрывается фактом вместо предварительного убытка). «Продано вручную» есть и у алертов, и у «Беру на себя».
    Решение 587: вопрос «Продано вручную» показывает, сколько продал бот и какой остаток у вас; введённую сумму бот сам
    возвращает на площадку покупки вместе со своей выручкой (тексты и числа — ядро, manual_own/sold_text.rs).
    Решение 101: «Продать и перегнать» (у алерта и остановленной сделки) — продажа по рынку, затем выручка USDT
    переводится на площадку покупки (откуда пришли деньги), независимо от режима возврата USDT.
    Живые сообщения stuck_alert, manual, deal — перечитать.
    Решение 156: кнопки строк рисуются из records (GET /api/manual: у каждой записи — кнопки, команда ядра, вопрос
    подтверждения, ввод суммы, недоступность с причиной; core/manual_feed.rs) — ровно те же уходят в Telegram.
    Решение 163: «USDT не вернулись — ждут перегона» (usdt из GET /api/manual): закрытая сделка, выручка USDT не
    вернулась на площадку покупки (повторы usdt.return_retry_s / usdt.return_retries_max кончились, исход неизвестен
    или повторов нет) — сделка, сумма, где лежат, куда должны, причина; кнопки «Перегнать» (ещё одна попытка
    возврата) и «Перегнано вручную» (человек перевёл сам). Кнопок «Продать» нет — уже продано.
    Решение 164: числа округлены (USDT — 2 знака, количество — 4 значащие цифры, lib/fmt.js), «Причина» — короткий
    человеческий текст из records (reason), полный исходный текст — по наведению (reason_full).
    Решение 121 (C4): внизу — «Сухая сделка DEX» (components/DexDrySwap.svelte): проверка своего свопа без отправки,
    не зависит от данных ядра.
  Решение 405 (ответ Тиграна на ревью Н3): «Ждут окончания сделок монеты» (waits из GET /api/manual) — ручное
    действие, нажатое, пока монету держат идущие сделки: монета, что ждёт, кто нажал, чьих окончаний ждёт, с какого
    времени; новые сделки этой монеты на паузе; кнопка «Отменить ожидание» (команда CancelManualWait). Когда сделки
    кончатся, бот сам выполнит ту же команду; держащая сделка застряла — ожидание кончается с причиной (журнал
    core.manual_wait).
  Решение 405 (ревью 4, Н2): «Резерв USDT возвратов» (reserves из GET /api/manual) — по площадке и кошельку DEX:
    сделка, что ждёт (общий возврат группы, возврат идёт, ждёт повтора, не вернулись — ждут человека), сумма; эти
    USDT покупки, ручной перевод и чужие перегоны не тратят. У «не вернулись» — кнопки записи «Перегнать» /
    «Перегнано вручную» (те же, что в разделе «USDT не вернулись»): резерв снимается только кнопкой человека.
  Решение 577: «Деньги сделки — итог перевода неизвестен» — components/FundSteps.svelte.
  Решение 588: «Частичные покупки — ждут разбора другой сделки» — components/PartialWaits.svelte.
  Кто вызывает: App.svelte.
  От чего зависит: lib/api.js, lib/remote.svelte.js, lib/fmt.js, lib/coinLabels.js, lib/labels.js, components/NoData.svelte, ErrorText.svelte, DexDrySwap.svelte.
  Настройки: нет (режим и пороги — stuck.*, экран «Настройки»).
-->
<script>
  import { uniqBy } from '../lib/uniq.js';

  /**
   * Решение 247, п. Е: итог при продаже сейчас со знаком из убытка ядра (loss_pct: плюс — убыток). Живой случай PIG:
   * ядро −2.03 (убыток) — это прибыль, показываем «+2.03». Нет котировки — «—».
   */
  function saleNow(loss) {
    if (loss == null) return '—';
    const v = -Number(loss);
    return (v > 0 ? '+' : v < 0 ? '−' : '') + Math.abs(v).toFixed(2);
  }

  /** Решение 227: части возврата «не вернулись» по сделкам — { key, d, r }; ключ как у ядра (cash_return_parts::key). */
  function usdtParts(deals) {
    const out = [];
    for (const d of uniqBy(deals ?? [], (x) => x.id)) {
      if (d.usdt_return?.state === 'not_returned') out.push({ key: d.id, d, r: d.usdt_return });
      for (const r of d.usdt_return_parts ?? []) {
        if (r.state === 'not_returned') out.push({ key: d.id + '@' + r.at, d, r });
      }
    }
    return out;
  }
  import { post } from '../lib/api.js';
  import { remote } from '../lib/remote.svelte.js';
  import { moved, withSum } from '../lib/soldAsk.js';
  import { assetLabel } from '../lib/coinLabels.js';
  import { showTime } from '../lib/labels.js';
  import { fmtUsd, fmtQty } from '../lib/fmt.js';
  import NoData from '../components/NoData.svelte';
  import ErrorText from '../components/ErrorText.svelte';
  import DexDrySwap from '../components/DexDrySwap.svelte';
  import GasConfirm from '../components/GasConfirm.svelte';
  import SellBand from '../components/SellBand.svelte';
  import FundSteps from '../components/FundSteps.svelte';
  import PartialWaits from '../components/PartialWaits.svelte';

  const manual = remote('/api/manual', ['stuck_alert', 'manual', 'deal']);
  let busy = $state(false);
  let result = $state(null);

  /**
   * Отправляет команду ядру. Принимает: ManualAction ({"SellNow":{"alert_id":…}} и т.п.), вопрос подтверждения и (решение
   * 611) второе подтверждение { question, action } — тогда уходит его команда.
   * Результат или причина отказа — над таблицами; после ответа данные перечитываются. */
  async function command(action, question, second) {
    if (busy) return;
    busy = true;
    try {
      if (['SellNow', 'SellNowReturn', 'SellHalted', 'SellHaltedReturn', 'PartialSell'].includes(Object.keys(action)[0])) {
        let preview;
        try {
          preview = await post('/api/manual/sale-preview', { action });
        } catch (e) {
          preview = { ok: false, details: e.message };
        }
        // Решение 770: предел, который назвала оценка, едет в самой команде.
        action = preview.action ?? action;
        question += '\n\n' + (preview.ok ? preview.details : 'Оценка недоступна: ' + preview.details);
        // Оценка могла назвать вторую кнопку, за валюту возврата: она — в записи.
        manual.reload();
      }
      if (!confirm(question) || (second && !confirm(second.question))) return;
      result = await post('/api/manual/command', { action: second?.action ?? action });
      manual.reload();
    } catch (e) {
      result = { ok: false, details: e.message };
    } finally {
      busy = false;
    }
  }

  /** Кнопки записи экрана по ключу («a.<id>», «h.<id>», «d.<id>», «u.<id>») — из records (решения 156, 163). */
  function buttonsOf(key) {
    return (manual.data?.records ?? []).find((r) => r.key === key)?.buttons ?? [];
  }

  /**
   * Нажатие кнопки записи: с вводом — спрашивает выручку (пусто или «Отмена» — ничего) и подставляет её в команду и вопрос;
   * площадка сменилась, пока человек вводил (решение 621), — вопрос заново; затем confirm и команда ядру.
   */
  async function press(b) {
    let { action, confirm: question } = b;
    if (b.input) {
      const usdt = prompt(b.input)?.trim();
      if (!usdt) return;
      const now = await moved(b);
      if (now) return press(now);
      ({ action, question } = withSum(b, usdt));
    }
    await command(action, question, b.second);
  }

  /** Запись экрана по ключу — причина коротко (reason) и полностью (reason_full), решение 164. */
  function recordOf(key) {
    return (manual.data?.records ?? []).find((r) => r.key === key) ?? {};
  }
</script>

{#snippet buttons(key)}
  {#each buttonsOf(key) as b, bi (`${b.code}|${bi}`)}
    <button class={b.quiet ? 'quiet' : ''} disabled={busy || !!b.disabled} title={b.disabled ?? ''} onclick={() => press(b)}>{b.title}</button>
  {/each}
{/snippet}

<h1>Ручное управление</h1>
<!-- Решение 497 (M1): вопрос «Продать?» при газе выше потолка (components/GasConfirm.svelte). -->
<GasConfirm />
<!-- Решение 521: кнопки, остановленные коридором цены биржи (components/SellBand.svelte). -->
<SellBand tick={result} />
<NoData text={manual.noData} />
<ErrorText text={manual.error} />
{#if result}<p class={result.ok ? 'ok' : 'err'} role="status">{result.details}</p>{/if}

{#if manual.loading}
  <p class="muted">Загружаю…</p>
{:else if manual.data}
  <h2>Ждут окончания сделок монеты</h2>
  <p class="muted">Кнопка нажата, пока монету держат идущие сделки: новые сделки этой монеты на паузе, действие выполнится само, когда они закончатся. Сделка застряла — ожидание кончится с причиной (журнал core.manual_wait).</p>
  <table>
    <thead><tr><th>Монета</th><th>Действие</th><th>Ждёт окончания</th><th>Кто нажал</th><th>С</th><th></th></tr></thead>
    <tbody>
      {#each uniqBy(manual.data.waits ?? [], (w) => w.id) as w (w.id)}
        <tr>
          <td>{w.coin}</td><td>{w.what}</td><td>{w.waits_for.join(', ')}</td><td>{w.who}</td><td>{showTime(w.since)}</td>
          <td class="row"><button disabled={busy} onclick={() => command({ CancelManualWait: { id: w.id } }, `Отменить ожидание «${w.what}» по ${w.coin}? Действие не выполнится, пауза новых сделок монеты снимется.`)}>Отменить ожидание</button></td>
        </tr>
      {:else}
        <tr><td colspan="6" class="muted">Ожиданий нет.</td></tr>
      {/each}
    </tbody>
  </table>

  <h2>Застрявшие монеты — ждут решения</h2>
  <table>
    <thead><tr><th>Монета</th><th>Площадка</th><th class="num">Количество</th><th class="num" title="Итог сделки при продаже сейчас, % от вложенного: плюс — прибыль, минус — убыток (решение 247)">Итог, %</th><th>Причина</th><th>Сделка</th><th>Когда</th><th></th></tr></thead>
    <tbody>
      {#each uniqBy(manual.data.alerts, (a) => a.id) as a (a.id)}
        <tr>
          <td>{assetLabel(a.asset)}</td><td>{a.venue}</td><td class="num" title={a.qty}>{fmtQty(a.qty)}</td><td class="num" class:err={a.loss_pct != null && Number(a.loss_pct) > 0} class:ok={a.loss_pct != null && Number(a.loss_pct) <= 0} title={a.loss_pct != null ? 'итог при продаже сейчас (по котировке)' : a.loss_usdt != null ? 'биржа показывает не весь стакан — итог не посчитать' : 'нет котировки'}>{saleNow(a.loss_pct)}</td>
          <td title={recordOf('a.' + a.id).reason_full ?? a.reason ?? ''}>{recordOf('a.' + a.id).reason ?? a.reason ?? ''}</td><td><code>{a.deal_id}</code></td><td>{showTime(a.at)}</td>
          <td class="row">{@render buttons('a.' + a.id)}</td>
        </tr>
      {:else}
        <tr><td colspan="8" class="muted">Алертов нет.</td></tr>
      {/each}
    </tbody>
  </table>

  <h2>Монеты «Беру на себя»</h2>
  <table>
    <thead><tr><th>Монета</th><th>Площадка</th><th class="num">Количество</th><th>Причина</th><th>Сделка</th><th>Взяты</th><th></th></tr></thead>
    <tbody>
      {#each uniqBy(manual.data.holdings, (h) => h.id) as h (h.id)}
        <tr>
          <td>{assetLabel(h.asset)}</td><td>{h.venue}</td><td class="num" title={h.qty}>{fmtQty(h.qty)}</td><td title={recordOf('h.' + h.id).reason_full ?? h.reason}>{recordOf('h.' + h.id).reason ?? h.reason}</td>
          <td><code>{h.deal_id}</code></td><td>{showTime(h.taken_at)}</td>
          <td class="row">{@render buttons('h.' + h.id)}</td>
        </tr>
      {:else}
        <tr><td colspan="7" class="muted">Монет на ручном управлении нет.</td></tr>
      {/each}
    </tbody>
  </table>

  <PartialWaits records={manual.data.records ?? []} {buttons} />

  <h2>Остановленные сделки — ждут разбора</h2>
  <p class="muted">Пока сделка не разобрана, в итоге дня стоит оценка позиции: стоимость монет по рынку площадки, где они лежат, минус вложено (решение 152); цены нет — худший случай (вся сумма). Оценка может держать систему в «Стоп» по дневному лимиту; после разбора заменяется фактом.</p>
  <table>
    <thead><tr><th>Монета</th><th>Площадка</th><th class="num">Количество</th><th class="num">Вложено</th><th class="num">Оценка в итоге дня</th><th>Причина</th><th>Сделка</th><th></th></tr></thead>
    <tbody>
      {#each uniqBy(manual.data.halted, (d) => d.id) as d (d.id)}
        <tr>
          <td>{assetLabel(d.direction.asset)}</td><td>{d.at}</td><td class="num" title={d.qty}>{fmtQty(d.qty)}</td><td class="num" title={d.invested}>{fmtUsd(d.invested)}</td>
          <td class="num err" title={d.provisional_usd ?? ''}>{fmtUsd(d.provisional_usd)}</td><td title={recordOf('d.' + d.id).reason_full ?? ''}>{recordOf('d.' + d.id).reason ?? ''}</td><td><code>{d.id}</code></td>
          <td class="row">{@render buttons('d.' + d.id)}</td>
        </tr>
      {:else}
        <tr><td colspan="8" class="muted">Остановленных сделок нет.</td></tr>
      {/each}
    </tbody>
  </table>

  <h2>Резерв USDT возвратов</h2>
  <p class="muted">Эти USDT лежат на площадке и ждут возврата: покупки, ручной перевод и перегоны других сделок их не тратят. «Не вернулись» держатся в резерве, пока вы не нажмёте «Перегнать» или «Перегнано вручную».</p>
  <table>
    <thead><tr><th>Площадка</th><th>Кошелёк</th><th>Сделка</th><th>Что ждёт</th><th class="num">Сумма, USDT</th><th></th></tr></thead>
    <tbody>
      {#each uniqBy(manual.data.reserves ?? [], (r) => r.venue + '|' + r.deal + '|' + r.what) as r (r.venue + '|' + r.deal + '|' + r.what)}
        <tr>
          <td>{r.venue}</td><td>{r.wallet ?? '—'}</td><td><code>{r.deal}</code></td><td>{r.what}</td><td class="num" title={r.amount}>{fmtUsd(r.amount)}</td>
          <td class="row">{#if r.key}{@render buttons('u.' + r.key)}{/if}</td>
        </tr>
      {:else}
        <tr><td colspan="6" class="muted">Резерва нет.</td></tr>
      {/each}
    </tbody>
  </table>

  <h2>Выручка не вернулась — ждёт перегона</h2>
  <p class="muted">Сделка закрыта, а выручка USDT не вернулась на площадку покупки и бот сам больше не вернёт (повторы кончились, исход неизвестен или повторов нет). «Перегнать» — ещё одна попытка: свободные USDT площадки, не больше суммы. «Не ушёл — перегнать» — прошлый перевод мог уйти: сначала проверьте обе площадки, бот спросит дважды. «Перегнано вручную» — вы перевели сами, запись закроется.</p>
  <table>
    <thead><tr><th>Сделка</th><th class="num">Сумма, USDT</th><th>Где лежат</th><th>Куда должны</th><th>Причина</th><th></th></tr></thead>
    <tbody>
      <!-- Решение 227: строка на каждую часть «не вернулись»; ключ — id (первая часть) или «id@площадка». -->
      {#each usdtParts(manual.data.usdt) as p (p.key)}
        <tr>
          <td><code>{p.d.id}</code></td><td class="num">{p.r.amount}</td><td>{p.r.at}</td>
          <td>{p.d.direction.buy_on}</td><td class="err">{p.r.why}</td>
          <td class="row">{@render buttons('u.' + p.key)}</td>
        </tr>
      {:else}
        <tr><td colspan="6" class="muted">Невернувшихся USDT нет.</td></tr>
      {/each}
    </tbody>
  </table>

  <FundSteps records={manual.data.records ?? []} {buttons} />
{/if}

<DexDrySwap />
