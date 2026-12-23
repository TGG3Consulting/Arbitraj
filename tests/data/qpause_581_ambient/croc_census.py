# Порт CrocImpact.calcImpact (CrocSwap-Protocol@d65b20f), часть 2: битовые карты, поиск тика, обход sweepSwap.
# read(slot: int) -> int — чтение слова. Кривая и шаг обмена — croc.py; скрипт записи — rec_ambient.py.
from croc import *
I24MAX=2**23-1; I24MIN=-2**23
def lsb(x): return (x & -x).bit_length()-1
def msb(x): return x.bit_length()-1
def trunc(bm,shift,right):
    if shift>=256: return 0
    return ((bm>>shift)<<shift) if right else (((bm<<shift)%M)>>shift)
def bit_after(bm,shift,right):
    b=trunc(bm,shift,right)
    if b==0: return 0,True
    return (lsb(b) if right else msb(b)),False
def is_bit_set(bm,pos):
    i,sp=bit_after(bm,pos,True); return (not sp) and i==pos
def mezz_key(t): return t>>8
def lobby_key(t): return t>>16
def lobby_bit(t): return (lobby_key(t)+128)%256
def mezz_bit(t): return mezz_key(t)%256
def term_bit(t): return t%256
def bit_relate(b,up): return b if up else 255-b
def term_bump(t,up): return bit_relate(term_bit(t),up)+(1 if up else 0)
def weld_mt(m,t): return (m<<8)+t
def uncast(x): return x-128
def weld_lmt(l,m,t): return (l<<16)+(m<<8)+t
LVL,TERM,MEZZ=65538,65543,65542
def slot_of(key,base): return int.from_bytes(k(key+base.to_bytes(32,'big')),'big')
class Pool:
    def __init__(s,h,read): s.h=h; s.read=read
    def term(s,mezz): return s.read(slot_of(k(s.h+be(mezz,2)),TERM))
    def mezz(s,lobby): return s.read(slot_of(k(s.h+be(lobby,1)),MEZZ))
    def level(s,t):
        v=s.read(slot_of(k(s.h+be(t,3)),LVL)); return v&(2**96-1),(v>>96)&(2**96-1)
def pin_bitmap(pl,up,start):
    bm=pl.term(mezz_key(start)); shift=term_bump(start,up); tm=mezz_key(start)
    nt,trunc_sp=bit_after(bm,shift,up)
    spill=trunc_sp if up else (False if is_bit_set(bm,0) else trunc_sp)
    if spill:
        if up: nxt=I24MAX if tm==2**15-1 else weld_mt(tm+1,0)
        else: nxt=weld_mt(tm,0)
    else: nxt=weld_mt(tm,nt)
    return nxt,spill
def seek_term(pl,lb,mb,up):
    bm=pl.term(((uncast(lb))<<8)+mb)
    tb,sp=bit_after(bm,0,up)
    if sp: return 0,True
    return weld_lmt(uncast(lb),mb,tb),False
def seek_mezz(pl,lb,mborder,up):
    bm=pl.mezz(uncast(lb)); sh=bit_relate(mborder,up)
    mb,sp=bit_after(bm,sh,up)
    if sp: return 0,True
    return seek_term(pl,lb,mb,up)
def seek_mezz_spill(pl,border,up):
    pin=border if up else border-1
    lb,mb=lobby_bit(pin),mezz_bit(pin)
    t,sp=seek_term(pl,lb,mb,up)
    if not sp: return t
    t,sp=seek_mezz(pl,lb,mb,up)
    if not sp: return t
    if up:
        i=(lb+1)%256
        while i>0:
            t,sp=seek_mezz(pl,i,0,True)
            if not sp: return t
            i=(i+1)%256
        return I24MAX
    i=(lb-1)%256
    while i<255:
        t,sp=seek_mezz(pl,i,255,False)
        if not sp: return t
        i=(i-1)%256
    return I24MIN
def adj_tick_liq(pl,acc,bump,c,sw):
    if not (I24MIN<bump<I24MAX): return bump
    bid,ask=pl.level(bump)
    lt=lambda l:(l & ~1)<<10
    cross=lt(bid)-lt(ask)
    d=cross if sw['buy'] else -cross
    if d<0: z=c.conc-(-d); req(0<=z<c.conc)
    else: z=c.conc+d; req(z<=U128 and z>=c.conc)
    c.conc=z
    pb,pq,burn=shave(c,sw['inbase'],sw['buy'],sw['qty'])
    acc.add(pb,pq); sw['qty']-=burn
    return bump if sw['buy'] else bump-1
def calc_impact(read,h,fee,take,c,buy,inbase,qty,limit):
    sw={'buy':buy,'inbase':inbase,'qty':qty,'limit':limit}
    if buy==(c.p>=limit): return 0,0,c.p
    pl=Pool(h,read); acc=Acc(); mid=tick_at(c.p); more=True
    left=lambda: (c.p<limit if buy else c.p>limit) and sw['qty']>0
    while more:
        bump,spill=pin_bitmap(pl,buy,mid)
        swap_to_limit(c,acc,sw,fee,take,bump)
        more=left()
        if more:
            if spill:
                lt=seek_mezz_spill(pl,bump,buy); tight=bump==lt; bump=lt
                if not tight:
                    swap_to_limit(c,acc,sw,fee,take,bump); more=left()
            if more: mid=adj_tick_liq(pl,acc,bump,c,sw)
    return acc.b,acc.q,c.p
