"""Решение 751: проверка наоборот — по одной убирает части правки и требует, чтобы названный тест покраснел. Только ветка test/deep-751-mut."""
import subprocess, sys
RULE, MEM, ROWS, DEEP = "src/core/deep_book_rule.rs", "src/core/deep_book_mem.rs", "src/core/deep_book_rows.rs", "src/core/deep_book.rs"
SEEN = "first.received_at <= seen\n"
LIB = "--lib"
M = [
 ("без порога — человек", RULE, "if limit.is_none() && !super::risk_count::is_manual() {", "if limit.is_none() && super::risk_count::is_manual() && false {", "deep_order_751", "no_threshold_means_a_human"),
 ("цена порога в лимите", "src/core/trade_ops.rs", "let plan_worst = plan_worst.or(floor);", "let _ = floor;", "deep_order_751", "order_price_is_not_below_the_threshold"),
 ("забыть после ордера", DEEP, "        s.forget();", "        let _ = s;", "deep_order_751", "full_book_is_forgotten_after_our_order"),
 ("подтверждение кнопки", "src/core/sale_preview.rs", "super::deep_book::enough(core, &deal.at, deal.held_asset(), deal.qty, first, true).await", "first", "deep_order_751", "button_sells_by_the_full_book"),
 ("номер поколения", MEM, "if epoch != self.epoch {", "if epoch > self.epoch {", "deep_stream_751", "a_reply_older_than_our_order_is_dropped"),
 ("сверка с потоком", ROWS, SEEN, "first.received_at >= seen || " + SEEN, "deep_stream_751", "a_fallen_top_makes_the_snapshot_useless"),
 ("сигнал не спрашивает", DEEP, "|| patience::is_calc() ", "", "deep_stream_751", "no_request_where_it_is_not_for_a_sale"),
 ("off не спрашивает", DEEP, "patience::is_calc() || is_off() {", "patience::is_calc() {", "deep_stream_751", "no_request_where_it_is_not_for_a_sale"),
 ("соседи", "src/core/return_depth.rs", "super::deep_book::book(core, to, a, self.off + n)", "super::exec_book::book(core, to, a, Side::Sell)", "deep_stream_751", "neighbours_share_the_full_book"),
 ("часть у цели", "src/core/relay_part_target.rs", "super::deep_book_rule::for_deal(deal, super::deep_book::fill(core, to, a, arrive, fill)).await", "fill", "deep_stream_751", "target_part_is_counted_by_the_full_book"),
 ("окно сбоя", MEM, "now.duration_since(*t) < w.fail && (", "now < *t && (", "deep_window_751", "refusal_window_and_the_button"),
 ("кнопка обходит окно", DEEP, "first, super::risk_count::is_manual()).await)", "first, false).await)", "deep_window_751", "refusal_window_and_the_button"),
 ("редкая ступень", DEEP, "let rare = !mode.is_ok_and(|m| m == \"relay\");", "let rare = mode.is_ok_and(|m| m == \"wait\");", "deep_window_751", "the_dear_step_is_rare_outside_the_relay"),
 ("память ступени", MEM, "**r as usize >= self.need", "**r as usize >= self.need.min(1)", "deep_window_751", "steps_are_remembered"),
 ("два лишних запроса", MEM, "const EXTRA: u8 = 2;", "const EXTRA: u8 = 1;", "deep_sale_751", "two_small_steps_down_do_not_stop_the_sale"),
 ("вложено 0", RULE, "let plain = deal.invested.is_zero()", "let plain = deal.qty.is_zero()", "deep_sale_751", "nothing_invested_sells_the_seen_part_as_before"),
 ("проверка под ходом", ROWS, SEEN, "first.received_at >= seen || " + SEEN, "deep_sale_751", "a_fall_before_the_turn_stops_the_sale"),
 ("итог первой попытки", "src/core/trade_ops.rs", "w.map_err(|e| refused.take().unwrap_or(e))?", "w.map_err(|e| { let _ = refused.take(); e })?", "deep_sale_751", "gateway_retry_returns_the_first_refusal"),
 ("рыночный 268", RULE, "if market || book.is_none_or", "if (market && false) || book.is_none_or", "deep_sale_751", "market_order_after_a_price_refusal_is_as_before"),
 ("часть здесь", "src/core/relay_part.rs", "super::deep_book_rule::for_deal(deal, super::deep_book::fill(core, v, a, deal.qty, fill)).await", "fill", "deep_sale_751", "a_whole_book_keeps_the_loss_number"),
 ("честный текст", "src/core/relay_here.rs", "let seen = super::deep_book_text::unseen(core, &deal, net);", "let seen = None::<String>;", "deep_sale_751", "human_reads_what_is_seen_not_a_false_loss"),
 ("лимит остатка", "src/core/remeasure.rs", "price(v.max(v_min))", "price(v.min(v_min))", "deep_limit_751", "the_rest_keeps_the_result_of_the_whole_deal"),
 ("MEXC: 2000 строк — не весь", "src/venues/mexc/mod.rs", "rows, book_print::DEEP_SEEN))", "rows, rows))", LIB, "nine_venues_through_the_contract"),
 ("время снимка — отправка", "src/gateway/deep_book.rs", "    inner.taken_at = sent;", "    let _ = sent;", LIB, "nine_venues_through_the_contract"),
 ("Bitget: память", "src/venues/bitget/mod.rs", "let book = rest_book::snapshot_rows(&self.ctx, &symbol, asset, rows.into()).await?;", "let book = rest_book::snapshot_rows(&self.ctx, &symbol, asset, rows.into()).await?; self.books.put_rest(book.clone());", LIB, "bitget_memory_is_not_touched"),
]
bad, part, parts = 0, int(sys.argv[1]), int(sys.argv[2])
for name, f, a, b, t, want in [m for m in M if m[0] == "вложено 0"]:
    s = open(f, encoding="utf-8").read()
    if s.count(a) != 1:
        print(f"МУТАЦИЯ {name}: место не одно ({s.count(a)})", flush=True); bad += 1; continue
    open(f, "w", encoding="utf-8").write(s.replace(a, b))
    r = subprocess.run(["cargo", "test", "--locked", *([LIB] if t == LIB else ["--test", t]), want], capture_output=True, text=True)
    open(f, "w", encoding="utf-8").write(s)
    out = r.stdout + r.stderr
    red = f"{want} ... FAILED" in out
    why = "" if red else out[-1500:]
    print(f"МУТАЦИЯ {name}: {want} — {'КРАСНЫЙ, как и должен' if red else 'НЕ ПОКРАСНЕЛ'} {why}", flush=True)
    bad += not red
sys.exit(bad)
