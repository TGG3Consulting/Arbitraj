"""Файл: tools/flash_record/flash_cycle.py
Что делает: решение 579, этап 4 (суд 23.12: круг через пулы) — итоги пробы круга с шагами (flash_sim.py --step):
  - result — фактическая прибыль со знаком. Заёмщик убыточный круг без покрытия не пропускает даже при minProfit = 0:
    contracts/FlashCycle.sol _run «repay» (баланс базы ≥ займ + комиссия), а profit события CycleDone — весь прирост базы
    у кошелька вместе с выданным заранее покрытием. Поэтому покрытие (комиссия + --fund) пишется явно (cover), а
    net_profit = profit события − cover = выход круга − займ − комиссия (газ не входит; бывает отрицательным);
  - refusals — тот же круг на том же блоке, каждый случай отдельным eth_simulateV1 (состояние пулов — чистое, не после
    первой пробы): no_cover — покрытия нет, minProfit = --min-profit; covered — покрытие как у пробы, minProfit =
    cover + --min-profit (кошелёк требует настоящую прибыль). Ответ пишется дословно: reverted, why.
  Состояние пулов не подменяется. Покрытие круга даёт посторонний держатель базы (--cover-from), а не кредитор:
  Balancer V3 помнит свой резерв, и перевод из его Vault до займа даёт откат BalanceNotSettled() (0x20f1d86d) — ошибка
  способа пробы, а не заёмщика (первая съёмка 23.12.2026).
Кто вызывает: tools/flash_record/flash_sim.py.
От чего зависит: функция simulate(cover, min_profit) flash_sim.py (передаётся аргументом).
Ошибки: ValueError — событие CycleDone не из трёх слов.
"""


def result(done_log, fee, fund):
    """Поля итога пробы: покрытие, прибыль события, чистая прибыль со знаком (строки, единицы базы)."""
    data = done_log["data"][2:]
    if len(data) != 3 * 64:
        raise ValueError(f"CycleDone: {len(data) // 64} слов вместо трёх")
    profit = int(data[128:], 16)
    return {"cover": str(fee + fund), "profit": str(profit), "net_profit": str(profit - fee - fund)}


def refusals(simulate, fee, fund, min_profit):
    """Случаи, где круг должен откатиться. simulate(покрытие, minProfit) → (вызов flash, ответ узла)."""
    out = []
    for name, cover, need in (("no_cover", 0, min_profit), ("covered", fee + fund, fee + fund + min_profit)):
        call, res = simulate(cover, need)
        out.append({"name": name, "cover": str(cover), "min_profit": str(need), "reverted": call.get("status") == "0x0",
                    "why": str(call.get("error") or res.get("error"))[:300] if call.get("status") != "0x1" else None})
    return out
