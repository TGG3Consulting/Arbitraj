"""Решение 770, П4.2 и П4.3: ожидаемые числа случаев Д1–Д13 (проект, 5.3) — отдельный расчёт, по движению денег, без кода бота.

Запуск: python3 docs/notes/scripts/multicur_770_cases.py. Числа стоят в tests/multicur_cases_770.rs, tests/multicur_route_770.rs и tests/multicur_sale_770.rs.
Монета: 1000 штук (если не сказано иное), комиссия пары 0,1 %, пара обмена 0,05 %, шаг обмена 0,01, вывод монеты 2, вывод валюты 0,30.
K бирж РАЗНЫЕ: биржа продажи B (bingx) — USDC 0,9990, FDUSD 0,9980; биржа покупки A (mexc) — USDC 0,9980, FDUSD 0,9970. Газ — монетой сети: BNB = 500 USDT,
ETH = 2500 USDT, обе цены — с bingx.
Правило плана: ушло — по K биржи продажи, дошло — по K биржи покупки; выгода обменов и разницы K гасит только их потери; комиссия вывода — целиком.
"""
from decimal import Decimal as D, getcontext, ROUND_FLOOR
getcontext().prec = 28
K = {'B': {'USDT': D(1), 'USDC': D('0.9990'), 'FDUSD': D('0.9980')}, 'A': {'USDT': D(1), 'USDC': D('0.9980'), 'FDUSD': D('0.9970')}}
step = lambda x: (x * 100).to_integral_value(ROUND_FLOOR) / 100
unit = lambda x, cur, at, d: x * K[at][cur] / K[at][d]


def sell_base(have, px, fee=D('0.0005')):
    """Продать валюту обмена: (получено, остаток)."""
    q = step(have)
    return q * px * (1 - fee), have - q


def buy_base(have, px, fee=D('0.0005')):
    """Купить валюту обмена на все деньги: (получено, остаток)."""
    q = step(have / (px * (1 + fee)))
    return q, have - q * px * (1 + fee)


def case(name, d, buy, sell, r=None, before=None, after=None, qty=D(1000), gas=D(0), fee=D('0.30'), third=D(0)):
    """buy = (где, цена, валюта); sell — так же; before, after = (вид, цена, валюта после); where 'W' — кошелёк. third — комиссии третьей монетой, в D."""
    (a, pa, va), (b, pb, vb) = buy, sell
    spent = qty * pa if a == 'W' else unit(qty * pa * D('1.001'), va, 'A', d)
    got = qty if a == 'W' else qty - 2
    money = got * pb if b == 'W' else got * pb * D('0.999')
    # Кошелёк DEX берёт K биржи направления: продажа на DEX — биржи покупки A.
    start = unit(money, vb, 'A' if b == 'W' else 'B', d) if vb != d else money
    rests, wfee = D(0), D(0)
    cur = vb
    if before:
        f, px, to = before
        money, rest = f(money, px)
        rests += unit(rest, cur, 'B', d)
        cur = to
    if b != 'W':
        wfee = unit(fee, cur, 'B', d)
        money -= fee
    if after:
        f, px, to = after
        if f == 'pool':
            money, cur = money * px, to
        else:
            money, rest = f(money, px)
            rests += unit(rest, cur, 'A', d)
            cur = to
    end = money if a == 'W' else unit(money, cur, 'A', d)
    turn = start - wfee - end - rests
    fact = end + rests - spent - gas - third
    plan = start - spent - wfee - max(turn, D(0)) - gas - third
    print(f'{name:34} план {plan:12.6f}  возврат без газа {wfee + max(turn, D(0)) + third:10.6f}  из него вывод {wfee:9.6f}  на деле {fact:12.6f}')
    return plan


if __name__ == '__main__':
    BNB, ETH = D(500), D(2500) / K['B']['USDC']     # ETH — в USDC по K bingx
    g = lambda swap, move: swap * BNB + move * BNB
    bsc = g(D('0.0001'), D('0.00004'))              # обмен 0,0001 и перевод 0,00004 BNB = 0,05 + 0,02
    more = D('0.0001') * BNB                        # ещё один обмен на кошельке
    base = D('0.000008') * ETH                      # обмен и перевод по 0,000004 ETH
    U, C, F = 'USDT', 'USDC', 'FDUSD'
    W = 'W'
    case('Д1', U, ('A', D(1), U), (W, D('1.0100'), U), gas=bsc)
    case('Д2', U, ('A', D(1), C), (W, D('1.0110'), C), gas=bsc)
    case('Д13а', U, ('A', D(1), U), (W, D('1.0110'), C), after=(sell_base, D('0.9981'), U), gas=bsc)
    case('Д13а, продажа за USDT', U, ('A', D(1), U), (W, D('1.0100'), U), gas=bsc)
    # Покупка за FDUSD, ввод FDUSD закрыт: DEX продаёт за USDT или за USDC, на A — обмен в FDUSD.
    case('Продажа за USDT, обмен в FDUSD', U, ('A', D(1), F), (W, D('1.0130'), U), after=(buy_base, D('0.9975'), F), gas=bsc)
    case('Продажа за USDC, обмен в FDUSD', U, ('A', D(1), F), (W, D('1.0170'), C), after=(sell_base, D('0.9995'), F), gas=bsc)
    case('Продажа за USDC подешевела', U, ('A', D(1), F), (W, D('1.0140'), C), after=(sell_base, D('0.9995'), F), gas=bsc)
    case('Д3', C, ('A', D(1), U), (W, D('1.0110'), C), after=(sell_base, D('0.9981'), U), gas=base)
    case('Д3, обмен выгоднее K', C, ('A', D(1), U), (W, D('1.0110'), C), after=(sell_base, D('0.9991'), U), gas=base)
    case('Д4', U, (W, D(1), U), ('B', D('1.0080'), U), gas=bsc)
    case('Д5', U, (W, D(1), U), ('B', D('1.0095'), C), after=('pool', D('0.9988'), U), gas=bsc + more)
    # Цена пула падает на 0,000001 за каждый USDC обмена. Окончательный расчёт спрашивает её рядом с покупкой — на выручку по лучшей цене без комиссии
    # продажи: 1000 × 1,0095 − 0,30 вывода = 1009,2 USDC.
    case('Д5, цена от объёма', U, (W, D(1), U), ('B', D('1.0095'), C), after=('pool', D('0.9988') - D('0.000001') * D('1009.2'), U), gas=bsc + more)
    print('Верхний объём обмена, USDC', D(5000) * D('1.02') / K['B']['USDC'])
    case('Д6', C, (W, D(1), C), ('B', D('1.0100'), U), before=(buy_base, D('0.9992'), C), gas=base)
    # Д7: комиссия обмена на B — 0,05 % суммы в FDUSD, взятые BNB по 500.
    q7 = step(D(1000) * D('1.0110') * D('0.999') / D('0.9993'))
    free = lambda have, px: buy_base(have, px, D(0))
    case('Д7, комиссия обмена в BNB', U, (W, D(1), U), ('B', D('1.0110'), F), before=(free, D('0.9993'), C), after=('pool', D('0.9988'), U), gas=bsc + more,
         third=q7 * D('0.9993') * D('0.0005') / 500 * BNB)
    case('Д8, R = USDT', U, ('A', D(1), C), ('B', D('1.0110'), U), after=(buy_base, D('0.9981'), C))
    case('Д8, R = USDC', U, ('A', D(1), C), ('B', D('1.0110'), U), before=(buy_base, D('0.9993'), C))
    case('Д8, R = USDT, цена 0,9991', U, ('A', D(1), C), ('B', D('1.0110'), U), after=(buy_base, D('0.9991'), C))
    sold = D(998) * D('1.0110') * D('0.999') - D('0.30')
    q8 = step(sold / D('0.9981'))
    case('Д8, R = USDT, комиссия скидкой MX', U, ('A', D(1), C), ('B', D('1.0110'), U), after=(free, D('0.9981'), C), third=q8 * D('0.9981') * D('0.0005'))
    case('Д8, сеть Base, D = USDC', C, ('A', D(1), C), ('B', D('1.0110'), U), after=(buy_base, D('0.9981'), C))
    case('Д9, списка нет', C, ('A', D(1), C), (W, D('1.0100'), C), gas=base)
    case('Д10', U, ('A', D(1), U), ('B', D('1.0040'), C), after=(sell_base, D('0.9981'), U))
    case('Прямо в USDC, обе пары к USDC', U, ('A', D(1), C), ('B', D('1.0040'), C))
    case('Д12, часть 600', U, (W, D(1), U), ('B', D('1.0080'), U), qty=D(600), gas=bsc)
    case('Д12, часть 400', U, (W, D(1), U), ('B', D('1.0095'), C), after=('pool', D('0.9988'), U), qty=D(400), gas=bsc + more)
    case('Д13б', U, (W, D(1), U), ('B', D('1.0100'), U), before=(buy_base, D('0.9992'), C), after=('pool', D('0.9988'), U), gas=bsc + more)
    case('С7: Base, USDT и USDT', C, ('A', D(1), U), ('B', D('1.0110'), U), before=(buy_base, D('0.9992'), C), after=(sell_base, D('0.9979'), U))
    # Газ обмена на кошельке 0,006 BNB = 3 USDT: пул лучше биржи, а вместе с газом — хуже.
    dear = g(D('0.006'), D('0.00004'))
    case('О4, обмен на бирже', U, (W, D(1), U), ('B', D('1.0150'), C), before=(sell_base, D('0.9985'), U), gas=dear)
    case('О4, обмен на кошельке', U, (W, D(1), U), ('B', D('1.0150'), C), after=('pool', D('0.9989'), U), gas=dear + D('0.006') * BNB)
    # Обе пары к USDT, вывод USDT закрыт: три оборота — обмен на B, разница K (потеря 1 USDT), обмен на A.
    both = lambda name, first, last: case(name, U, ('A', D(1), U), ('B', D('1.0110'), U), before=(buy_base, D(first), C), after=(sell_base, D(last), U))
    both('О1, выгода больше двух потерь', '0.9950', '0.9983')
    both('О1, выгода меньше первой потери', '0.9980', '0.9975')
    both('О1, выгода между потерями', '0.9970', '0.9970')
    both('О1, две выгоды и потеря', '0.9983', '0.9990')
    both('О1, выгода последняя', '0.9988', '0.9993')
    # Возврат выключен: выручка остаётся на кошельке, перевода обратно нет.
    print('Возврат выключен', D(998) * D('1.0110') - unit(D(1001), U, 'A', C) - D('0.000004') * ETH)
