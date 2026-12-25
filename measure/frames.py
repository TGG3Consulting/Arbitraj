# Кадры стека в точке переполнения: размер каждого кадра и сумма по функциям. Запускается gdb.
import gdb
out = open(gdb.parameter("logging file") if False else "/tmp/frames.out", "w")
f, rows = gdb.newest_frame(), []
while f is not None:
    try:
        rows.append((int(f.read_register("rsp")), f.name() or "?"))
        f = f.older()
    except gdb.error as e:
        rows.append((0, "конец: %s" % e))
        break
# Встроенные функции делят один rsp: кадр — на самой внешней.
real = []
for i in range(len(rows) - 1):
    size = rows[i + 1][0] - rows[i][0]
    if size > 0:
        real.append((size, rows[i][1]))
total = sum(s for s, _ in real)
out.write("всего %d КиБ, кадров %d\n" % (total // 1024, len(real)))
for s, n in reversed(real):
    if s >= 768:
        out.write("%8d  %s\n" % (s, n[:230]))
out.close()
