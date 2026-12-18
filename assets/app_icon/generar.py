# Ícono de CatCut: caracteres ASCII sueltos (trazos propios), cada uno movido, girado y escalado.
import re, sys, os, math
out = sys.argv[1]  # uso: python generar.py <carpeta> [--todas]

G = {
 '/':  "M.12 .98 L.88 .02",
 '\\': "M.12 .02 L.88 .98",
 '3':  "M.2 .24 Q.42 .04 .64 .12 Q.86 .22 .74 .4 Q.64 .5 .46 .5 Q.66 .5 .76 .6 Q.9 .78 .66 .9 Q.42 1 .2 .8",
 '=':  "M.06 .36 H.94 M.06 .68 H.94",
 '-':  "M.06 .52 H.94",
 '^':  "M.12 .78 L.5 .18 L.88 .78",
 '<':  "M.82 .16 L.18 .52 L.82 .88",
 '>':  "M.18 .16 L.82 .52 L.18 .88",
 '~':  "M.04 .53 Q.27 .38 .5 .5 Q.73 .62 .96 .47",
 '(':  "M.72 .0 Q.18 .5 .72 1",
 ')':  "M.28 .0 Q.82 .5 .28 1",
}
DOTS = {':': [(.5, .3), (.5, .74)], '.': [(.5, .8)], ';': [(.5, .3)]}

def place(ch, cx, cy, size, rot=0, color="#fff", sw=9, dot=1.0, aspect=0.62, grp=None):
    """Dibuja `ch` centrado en (cx, cy), alto `size`, girado `rot` grados. `grp` = (ángulo, ox, oy) del grupo."""
    if grp:
        ga, ox, oy = grp
        a = math.radians(ga)
        dx, dy = cx - ox, cy - oy
        cx, cy = ox + dx * math.cos(a) - dy * math.sin(a), oy + dx * math.sin(a) + dy * math.cos(a)
        rot += ga
    w, h = size * aspect, size
    a = math.radians(rot)
    def tp(x, y):
        px, py = (x - .5) * w, (y - .5) * h
        return cx + px * math.cos(a) - py * math.sin(a), cy + px * math.sin(a) + py * math.cos(a)
    parts = []
    if ch in G:
        d, cmd, nums, cur = [], None, [], [0, 0]
        toks = re.findall(r'[MLQHV]|-?\d*\.?\d+', G[ch])
        def flush():
            if cmd is None: return
            if cmd in 'HV':  # se convierten en L porque al girar dejan de ser horizontales/verticales
                for n in nums:
                    if cmd == 'H': cur[0] = n
                    else: cur[1] = n
                    x, y = tp(*cur); d.append(f"L{x:.1f} {y:.1f}")
            else:
                pts = []
                for i in range(0, len(nums), 2):
                    cur[0], cur[1] = nums[i], nums[i + 1]
                    x, y = tp(*cur); pts.append(f"{x:.1f} {y:.1f}")
                d.append(cmd + " ".join(pts))
        for t in toks:
            if t in 'MLQHV':
                flush(); cmd, nums = t, []
            else:
                nums.append(float(t))
        flush()
        parts.append(f'<path d="{" ".join(d)}" fill="none" stroke="{color}" stroke-width="{sw}" stroke-linecap="round" stroke-linejoin="round"/>')
    for (x, y) in DOTS.get(ch, []):
        X, Y = tp(x, y)
        parts.append(f'<circle cx="{X:.1f}" cy="{Y:.1f}" r="{sw * 0.85 * dot:.1f}" fill="{color}"/>')
    return "".join(parts)

def svg(body, bg):
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256"><rect width="256" height="256" rx="56" fill="{bg}"/>{body}</svg>\n'

DARK, YEL, WHITE = "#1E1E24", "#FFC43D", "#FFFFFF"
V = {}
g = (-20, 128, 128)  # toda la cara ladeada 20°, girando sobre el centro

def cara(ojos=WHITE, boca=WHITE):
    """El :3 de costado: la cabeza queda a la izquierda, la boca a la derecha."""
    return (place(':', 108, 128, 118, 0, ojos, 11, dot=1.3, grp=g)
            + place('3', 164, 128, 96, 0, boca, 12, grp=g))

def par(ch, x, dy, size, rot, color, sw, espejo=True):
    """Un carácter arriba y su reflejo abajo (orejas o bigotes simétricos)."""
    return (place(ch, x, 128 - dy, size, rot, color, sw, grp=g)
            + place(ch, x, 128 + dy, size, -rot if espejo else rot, color, sw, grp=g))

# a · El original: orejas < y bigotes =.
V['2a_original'] = svg(par('<', 54, 44, 70, 0, YEL, 11) + cara()
                       + par('=', 168, 74, 50, 90, YEL, 8), DARK)
# b · Orejas ^ acostadas (puntiagudas) y bigotes - en abanico.
V['2b_puntas'] = svg(par('^', 50, 44, 80, -90, YEL, 11, espejo=False) + cara()
                     + par('-', 146, 66, 42, 64, YEL, 8) + par('-', 168, 74, 42, 90, YEL, 8) + par('-', 190, 66, 42, 116, YEL, 8), DARK)
# c · Orejas < abiertas hacia afuera y bigotes ~ ondulados.
V['2c_ondas'] = svg(par('<', 56, 46, 72, 22, YEL, 11) + cara()
                    + par('~', 150, 72, 72, 74, YEL, 7) + par('~', 184, 72, 72, 106, YEL, 7), DARK)
# d · Orejas ( redondas y bigotes / sueltos en abanico.
V['2d_redondas'] = svg(par('(', 54, 46, 64, 0, YEL, 11) + cara()
                       + par('/', 144, 70, 44, -22, YEL, 8) + par('/', 192, 70, 44, 22, YEL, 8), DARK)
# e · Orejas grandes < y bigotes ≡ (tres rayas), todo blanco con boca amarilla.
V['2e_triple'] = svg(par('<', 50, 46, 84, 10, WHITE, 12) + cara(WHITE, YEL)
                     + par('-', 148, 70, 40, 90, WHITE, 7) + par('-', 166, 76, 40, 90, WHITE, 7) + par('-', 184, 70, 40, 90, WHITE, 7), DARK)
# f · Invertido: oscuro sobre amarillo, orejas ^ y bigotes = en abanico.
V['2f_amarillo'] = svg(par('^', 50, 44, 80, -90, DARK, 12, espejo=False) + cara(DARK, DARK)
                       + par('=', 150, 70, 44, 72, DARK, 8) + par('=', 186, 70, 44, 108, DARK, 8), YEL)

# El ícono elegido es la F (ladeado, invertido sobre amarillo). Con --todas se escriben también las variantes.
if "--todas" in sys.argv:
    for k, v in V.items():
        open(os.path.join(out, k + ".svg"), "w", encoding="utf-8", newline="\n").write(v)
open(os.path.join(out, "catcut.svg"), "w", encoding="utf-8", newline="\n").write(V['2f_amarillo'])
print("catcut.svg")
