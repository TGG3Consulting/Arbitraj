"""Замер решения 671: глубина стека по случаям и разбор кадров самых глубоких. Аргументы: тестовый бинарник, метка."""
import collections, os, re, subprocess, sys

binary, label = os.path.abspath(sys.argv[1]), sys.argv[2]
os.makedirs("out", exist_ok=True)
rows = []
for module in ("core::sale_depth_tests::", "core::live_depth::"):
    names = subprocess.run([binary, "--list", module], capture_output=True, text=True).stdout
    for t in re.findall(r"^(\S+): test$", names, re.M):
        try:
            p = subprocess.run([binary, "--exact", t, "--nocapture", "--test-threads", "1"], capture_output=True, text=True, timeout=240)
        except subprocess.TimeoutExpired:
            rows.append((0, t, "срок вышел", "", "")); continue
        text = p.stdout + p.stderr
        for extra in re.findall(r"^(?:КНОПКА|НАСТРОЙКА)\|.*$", text, re.M):
            print(t, extra)
        m = re.search(r"ГЛУБИНА\|([^|]*)\|(\d+)\|([^|]*)\|(.*)$", text, re.M)
        if m:
            rows.append((int(m[2]), t, m[1], m[3], m[4]))
        else:
            tail = [l for l in text.splitlines() if "panicked" in l or "overflow" in l][:2]
            rows.append((0, t, "нет числа", str(p.returncode), " ".join(tail)[:300]))
with open(f"out/{label}.txt", "w") as f:
    for d, t, name, spots, state in rows:
        line = f"{label}|{d//1024:5d} КиБ|{t.split('::')[1]}|{name}|{spots}|{state}"
        print(line[:420]); f.write(line + "\n")
# Разбор: самые глубокие и названные случаи.
pick = [t for _, t, *_ in sorted(rows, reverse=True)[:5]]
for want in os.environ.get("FRAMES", "").split():
    pick += [t for _, t, *_ in rows if t.endswith("::" + want)]
for t in dict.fromkeys(pick):
    d = next(r[0] for r in rows if r[1] == t)
    if not d:
        continue
    env = dict(os.environ, ARB_DEPTH_STACK=str(d - 20 * 1024))
    subprocess.run(["gdb", "-batch", "-nx", "-ex", "set pagination off", "-ex", "set backtrace limit unlimited", "-ex", "run",
                    "-ex", "source measure/frames.py", "--args", binary, "--exact", t, "--nocapture", "--test-threads", "1"],
                   env=env, capture_output=True, text=True, timeout=1500)
    if os.path.exists("/tmp/frames.out"):
        os.replace("/tmp/frames.out", f"out/{label}-{t.split('::')[-1]}.frames")
