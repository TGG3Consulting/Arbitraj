<!--
  Файл: ui/src/components/GasBuy.svelte
  Что делает: решение 497 (spec-T Б) — «Купить газ» на экране «Кошельки DEX»: кошельки, которым не хватает монеты газа
    на отмену застрявшей транзакции (есть / нужно), биржа и сумма USDT, «Рассчитать» (GET /api/gas-buy/plan — данные
    биржи: сколько купится, комиссия вывода, сколько придёт; отказ — причина), «Купить газ» с подтверждением
    (POST /api/manual/command BuyGas — та же команда ядра, что у Telegram) и ход: проверка → покупка → куплено → вывод →
    зачислено / вывод отклонён («Повторить вывод» — RetryGasWithdraw). Кнопка «Обновить» перечитывает список.
  Кто вызывает: pages/Wallets.svelte.
  От чего зависит: lib/api.js.
  Настройки: нет.
-->
<script>
  import { get, post, seg } from '../lib/api.js';

  let rows = $state([]);
  let err = $state('');
  let form = $state({});
  let plans = $state({});
  let busy = $state('');

  /** Перечитывает кошельки с нехваткой газа. */
  async function load() {
    try {
      rows = await get('/api/gas-buy');
      // Поля формы (биржа и сумма USDT) заводятся здесь, а не в разметке: Svelte 5 не даёт менять состояние при отрисовке.
      for (const r of rows) {
        const k = key(r);
        if (!form[k]) form[k] = { cex: r.venues[0] ?? '', usdt: '' };
      }
      err = '';
    } catch (e) {
      err = String(e?.message ?? e);
    }
  }
  $effect(() => { load(); });


  const key = (r) => `${r.dex}/${r.wallet}`;

  /** План покупки по выбранной бирже и сумме. */
  async function calc(r) {
    const f = form[key(r)] ?? {};
    try {
      const q = `?dex=${seg(r.dex)}&wallet=${seg(r.wallet)}&cex=${seg(f.cex ?? '')}&usdt=${seg(f.usdt ?? '')}`;
      plans[key(r)] = { ok: true, p: await get('/api/gas-buy/plan' + q) };
    } catch (e) {
      plans[key(r)] = { ok: false, why: String(e?.message ?? e) };
    }
  }

  /** Команда ядра после подтверждения. */
  async function run(r, action, question) {
    if (!confirm(question)) return;
    busy = key(r);
    try {
      const res = await post('/api/manual/command', { action });
      alert(res.details);
    } catch (e) {
      alert(String(e?.message ?? e));
    }
    busy = '';
    load();
  }
</script>

<section class="card">
  <h2>Купить газ (решение 497)</h2>
  {#if err}<p class="err">{err}</p>{/if}
  {#if !rows.length}<p class="muted">Кошельков без газа на отмену нет.</p>{/if}
  {#each rows as r (key(r))}
    {@const f = form[key(r)] ?? { cex: '', usdt: '' }}
    <article class="card">
      <header><strong>{r.name}</strong> ({r.dex}): на кошельке {r.have} {r.ticker}, нужно {r.need} {r.ticker}</header>
      {#if r.stage}<p class="row">Ход: {r.stage.cex} — {r.stage.text}{r.stage.busy ? ' (идёт)' : ''}</p>{/if}
      {#if !r.venues.length}<p class="muted">Нет бирж для покупки: кошелёк не привязан к бирже на «Маппинге».</p>{/if}
      <p class="row">
        <select bind:value={f.cex}>{#each r.venues as v (v)}<option value={v}>{v}</option>{/each}</select>
        <input placeholder="USDT" bind:value={f.usdt} />
        <button onclick={() => calc(r)}>Рассчитать</button>
      </p>
      {#if plans[key(r)]?.ok}
        {@const p = plans[key(r)].p}
        <p class="row">Купится ≈ {p.qty} {p.ticker}, комиссия вывода {p.withdraw_fee} {p.ticker}, придёт ≈ {p.arrives} {p.ticker}</p>
        <button disabled={busy === key(r)} onclick={() => run(r, { BuyGas: { dex: r.dex, wallet: r.wallet, cex: f.cex, usdt: String(f.usdt) } },
          `Купить ${p.ticker} на ${f.cex} на ${f.usdt} USDT и вывести по BSC на кошелёк ${r.name}?`)}>Купить газ</button>
      {:else if plans[key(r)]}<p class="err">{plans[key(r)].why}</p>{/if}
      {#if r.stage?.text?.includes('неизвестен')}
        <!-- Аудит 4 N1: этап с неизвестным исходом снимает только человек после проверки на бирже. -->
        <button disabled={busy === key(r)} onclick={() => run(r, { GasBuyChecked: { wallet: r.wallet } },
          `Проверили на ${r.stage.cex} ордер и историю выводов для кошелька ${r.name}? Этап «${r.stage.text}» будет снят.`)}>Проверено, снять</button>
      {/if}
      {#if r.stage?.text?.includes('вывод отклонён')}
        <button disabled={busy === key(r)} onclick={() => run(r, { RetryGasWithdraw: { dex: r.dex, wallet: r.wallet, cex: r.stage.cex } },
          `Повторить вывод купленного газа с ${r.stage.cex} на кошелёк ${r.name}?`)}>Повторить вывод</button>
      {/if}
    </article>
  {/each}
  <button onclick={load}>Обновить</button>
</section>
