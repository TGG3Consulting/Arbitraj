# Порт CrocImpact.calcImpact (CrocSwap-Protocol@d65b20f) для сверки; reads(slot:int)->int.
from Crypto.Hash import keccak
M=2**256; U128=2**128-1
MIN_TICK=-665454; MAX_TICK=831818; MIN_SQRT=65538; MAX_SQRT=21267430153580247136652501917186561138
Q48=2**48
class Rev(Exception): pass
def req(c):
    if not c: raise Rev()
def k(b):
    h=keccak.new(digest_bits=256); h.update(b); return h.digest()
def u(v,bits=256): return v % (2**bits)
def be(v,n): return (v % (2**(8*n))).to_bytes(n,'big')
CONSTS=[0xfff97272373d413259a46990580e213a,0xfff2e50f5f656932ef12357cf3c7fdcc,0xffe5caca7e10e4e61c3624eaa0941cd0,0xffcb9843d60f6159c9db58835c926644,0xff973b41fa98c081472e6896dfb254c0,0xff2ea16466c96a3843ec78b326b52861,0xfe5dee046a99a2a811c461f1969c3053,0xfcbe86c7900a88aedcffc83b479aa3a4,0xf987a7253ac413176f2b074cf7815e54,0xf3392b0822b70005940c7a398e4b70f3,0xe7159475a2c29b7443b29c7fa6e889d9,0xd097f3bdfd2022b8845ad8f792aa5825,0xa9f746462d870fdf8a65dc1f90e061e5,0x70d869a156d2a1b890bb3df62baf32f7,0x31be135f97d08fd981231505542fcfa6,0x9aa508b5b7a84e1c677de54f3e99bc9,0x5d6af8dedb81196699c329225ee604,0x2216e584f5fa1ea926041bedfe98,0x48a170391f7dc42444e8fa2]
def sqrt_at(t):
    req(MIN_TICK<=t<=MAX_TICK); a=abs(t)
    r=0xfffcb933bd6fad37aa2d162d1a594001 if a&1 else 1<<128
    for i,c in enumerate(CONSTS):
        if a&(2<<i): r=(r*c)>>128
    if t>0: r=(M-1)//r
    return (r>>64)+(0 if r%(1<<64)==0 else 1)
def tick_at(p):
    req(MIN_SQRT<=p<MAX_SQRT)
    # двоичный поиск: наибольший тик с sqrt_at(t) <= p (эквивалент TickMath)
    lo,hi=MIN_TICK,MAX_TICK
    while lo<hi:
        mid=(lo+hi+1)//2
        if sqrt_at(mid)<=p: lo=mid
        else: hi=mid-1
    return lo
def mulQ64(x,y): return (x*y)>>64
def divQ64(x,y):
    req(y!=0); return (x<<64)//y
def recipQ64(x):
    req(x!=0); d=(2**128)//x; req(d<=U128); return d
def to128(v): req(0<=v<=U128); return v
def i128s(v): req(v<2**127); return v
def ichk(v): req(-2**127<=v<2**127); return v
class Curve:
    def __init__(s,p,amb,conc,defl,grow): s.p,s.amb,s.conc,s.defl,s.grow=p,amb,conc,defl,grow
def inflate(seed,g):
    v=(seed*(Q48+g))>>48; return U128 if v>U128 else v
def active(c):
    z=inflate(c.amb,c.defl)+c.conc; req(z<=U128); return z
def reserve_at(liq,price,inbase): return to128(mulQ64(liq,price) if inbase else divQ64(liq,price))
def delta_base(liq,x,y): return reserve_at(liq,abs(x-y),True)
def calc_quote_delta(liq,big,small):
    d=big-small; req(d>=0); t1=divQ64(liq,small); t2=t1*d; req(t2<M); return to128(t2//big)
def delta_quote(liq,price,limit):
    return calc_quote_delta(liq,limit,price) if limit>price else calc_quote_delta(liq,price,limit)
def limit_flows_raw(c,inbase,limit):
    liq=active(c); return delta_base(liq,c.p,limit) if inbase else delta_quote(liq,c.p,limit)
def limit_flows(c,qty,inbase,limit): return min(limit_flows_raw(c,inbase,limit),qty)
def invert_flow(liq,price,denom,isbuy,inbase):
    if liq==0: return 0
    inv=reserve_at(liq,price,not inbase); init=reserve_at(liq,price,inbase)
    end=(init+denom)%M if isbuy==inbase else (init-denom)%M
    if end==0: return U128
    ei=(liq*liq)//end
    return to128(abs(ei-inv))
def limit_counter(c,qty,inbase,limit):
    isbuy=limit>c.p; d=limit_flows(c,qty,inbase,limit)
    return invert_flow(active(c),c.p,d,isbuy,inbase)
def tok_prec(liq,price,inbase):
    if inbase: return (liq>>64)+1
    step=divQ64(liq,price-1); start=divQ64(liq,price); return to128(((step-start)%(2**192))+1)
def approx_sqrt_comp(x):
    req(x<Q48); return u((x>>1)-((x*x>>48)>>3),64)
def comp_stack(x,y):
    z=(((Q48+x)*(Q48+y))>>48)-Q48; return 2**64-1 if z>=2**64-1 else z
def comp_shrink(v,d): return u((v<<48)//(Q48+d),64)
def comp_divide(inf,seed):
    req(inf<2**208 and inf>=seed); req(seed!=0); z=((inf<<48)//seed)-Q48
    return Q48 if z>=Q48 else z
def comp_price(p,g,up):
    if up: return to128((((p*(Q48+g))%M)>>48)+1)
    return u((p<<48)//(Q48+g),128)
def assimilate(c,fees,swap_in_base):
    liq=active(c)
    if liq==0: return
    fib=not swap_in_base
    buf=2*tok_prec(liq,c.p,fib); req(buf<=U128)
    f2l=0 if fees<=buf else fees-buf
    res=reserve_at(liq,c.p,fib)
    if res==0 or f2l>res: infl=0
    else:
        nr=res+f2l; req(nr<=U128)
        infl=approx_sqrt_comp(comp_divide(nr,res)); req(infl<Q48)
    if infl>0:
        c.p=comp_price(c.p,infl,fib)
        c.defl=comp_stack(c.defl,infl)
        rew=comp_shrink(infl,c.defl)
        nas=to128((c.conc*rew)>>48)
        add=0 if nas==0 else u(rew*nas//(nas+1),64)
        c.grow+=add; req(c.grow<2**64)
        c.amb+=nas; req(c.amb<=U128)
def base_flow_price(p,liq,flow,isbuy):
    if liq==0: return U128
    d=divQ64(flow,liq)
    if d>U128: return U128
    if isbuy: z=p+d; req(z<=U128); return z
    if d>=p: return 0
    return p-(d+1)
def quote_flow_price(p,liq,flow,isbuy):
    inv=recipQ64(p); n=base_flow_price(inv,liq,flow,not isbuy)
    if n==0: return MAX_SQRT
    z=recipQ64(n)+1; req(z<=U128); return z
def flow_price(p,liq,flow,inbase,isbuy):
    cp=base_flow_price(p,liq,flow,isbuy) if inbase else quote_flow_price(p,liq,flow,isbuy)
    if cp>=MAX_SQRT: return MAX_SQRT-1
    if cp<MIN_SQRT: return MIN_SQRT
    return cp
def sign_magn(fm,cm,inbase,isbuy):
    if inbase==isbuy: return i128s(fm),-i128s(cm)
    return -i128s(fm),i128s(cm)
def set_pos(c,inbase,isbuy,qty,price,pf,pc):
    sp=pf if inbase==isbuy else -pf
    spent=0 if sp<0 else sp
    left=0 if spent>=qty else qty-spent
    c.p=price
    return (pf,pc,left) if inbase else (pc,pf,left)
def roll_flow(c,flow,inbase,isbuy,qty):
    liq=active(c); np_=flow_price(c.p,liq,flow,inbase,isbuy)
    cf=delta_base(liq,c.p,np_) if not inbase else delta_quote(liq,c.p,np_)
    f,cn=sign_magn(flow,cf,inbase,isbuy); cn=ichk(cn+4)
    return set_pos(c,inbase,isbuy,qty,np_,f,cn)
def roll_price(c,price,inbase,isbuy,qty):
    liq=active(c); bf=delta_base(liq,c.p,price); qf=delta_quote(liq,c.p,price)
    fl,cf=(bf,qf) if inbase else (qf,bf)
    f,cn=sign_magn(fl,cf,inbase,isbuy); f=ichk(f+4); cn=ichk(cn+4)
    return set_pos(c,inbase,isbuy,qty,price,f,cn)
def shave(c,inbase,isbuy,left):
    bd=tok_prec(active(c),c.p,inbase); req(left>bd)
    if isbuy:
        if c.p<MAX_SQRT-1: c.p+=1
        return i128s(bd),0,(bd if inbase else 0)
    if c.p>MIN_SQRT: c.p-=1
    return 0,i128s(bd),(0 if inbase else bd)
def determine_limit(bump,limit,isbuy):
    if bump<=MIN_TICK or bump>=MAX_TICK: b=limit
    elif isbuy: bp=sqrt_at(bump)-1; b=min(bp,limit)
    else: bp=sqrt_at(bump); b=max(bp,limit)
    if b<MIN_SQRT: return MIN_SQRT
    if b>=MAX_SQRT: return MAX_SQRT-1
    return b
class Acc:
    def __init__(s): s.b=0; s.q=0
    def add(s,b,q): s.b=ichk(s.b+b); s.q=ichk(s.q+q)
def swap_to_limit(c,acc,sw,fee,take,bump):
    limit=determine_limit(bump,sw['limit'],sw['buy']); start=c.p
    flow=limit_counter(c,sw['qty'],sw['inbase'],limit)
    tot=(flow*fee)//1_000_000; proto=u(tot*take//256,128); liqf=u(tot,128)-proto
    assimilate(c,liqf,sw['inbase'])
    totf=u(liqf+proto,128)
    pb,pq=(0,i128s(totf)) if sw['inbase'] else (i128s(totf),0)
    acc.add(pb,pq)
    req(limit>=c.p if sw['buy'] else limit<=c.p)
    real=limit_flows(c,sw['qty'],sw['inbase'],limit)
    if real<sw['qty']:
        pb,pq,left=roll_price(c,limit,sw['inbase'],sw['buy'],sw['qty'])
        req(c.p==limit and left>0)
    else:
        s0=c.p
        pb,pq,left=roll_flow(c,real,sw['inbase'],sw['buy'],sw['qty'])
        req((c.p<limit if sw['buy'] else c.p>limit) and left==0)
        req(c.p>=s0 if sw['buy'] else c.p<=s0)
    sw['qty']=left; acc.add(pb,pq)
    req(c.p>=start if sw['buy'] else c.p<=start)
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
