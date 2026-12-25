"""Размер кадра функций ядра — из дизассемблера. Аргументы: бинарник, куда, [часть имени]."""
import re, subprocess, sys
want = sys.argv[3] if len(sys.argv) > 3 else "arb::core::"
p = subprocess.Popen(["objdump", "-d", "-C", "--no-show-raw-insn", sys.argv[1]], stdout=subprocess.PIPE, text=True, errors="replace")
out, name, big, n, lea = [], None, 0, 0, 0
for line in p.stdout:
    if line[:1] in "0123456789abcdef" and line.rstrip().endswith(">:"):
        if name and big >= 2048:
            out.append((big, name))
        m = line[line.index("<") + 1:].rstrip()[:-2]
        name, big, n, lea = (m if want in m else None), 0, 0, 0
        continue
    if not name or n > 60:
        continue
    n += 1
    if (m := re.search(r"sub +\$0x([0-9a-f]+),%r11", line)):
        big = max(big, int(m[1], 16)); lea = lea or 1
    elif "lea" in line and "%r11" in line and (m := re.search(r"lea +-0x([0-9a-f]+)\(%rsp\),%r11", line)):
        lea = int(m[1], 16); big = lea
    elif "sub" in line and (m := re.search(r"sub +\$0x([0-9a-f]+),%rsp", line)):
        v = int(m[1], 16)
        if not (lea and v == 4096):
            big += v
out.sort(reverse=True)
open(sys.argv[2], "w").write("".join(f"{b:8d}  {n[:260]}\n" for b, n in out[:2500]))
