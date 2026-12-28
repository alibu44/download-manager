# Draws the three small animations of the extension set-up guide (ui/guide/adim1..3.gif).
# They are drawings of the browser's extensions page, not screenshots, so they suit Chrome, Brave and Edge alike.
# Usage (from the project root):  python tools/rehber_gif.py
import os
from PIL import Image, ImageDraw, ImageFont

W, H, S = 480, 250, 2          # output size, supersampling factor
OUT = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "ui", "guide")
F = "C:/Windows/Fonts/segoeui.ttf"
FB = "C:/Windows/Fonts/segoeuib.ttf"

BG, PANEL, LINE, TEXT, MUTED = "#f1f3f4", "#ffffff", "#dadce0", "#202124", "#5f6368"
BLUE, GREEN, HL = "#1a73e8", "#3fae49", "#fde293"


def font(size, bold=False):
    return ImageFont.truetype(FB if bold else F, size * S)


def lerp(a, b, t):
    return a + (b - a) * t


def ease(t):
    return t * t * (3 - 2 * t)


class Frame:
    def __init__(self):
        self.im = Image.new("RGB", (W * S, H * S), BG)
        self.d = ImageDraw.Draw(self.im)

    def rect(self, x, y, w, h, fill=None, outline=None, r=0, width=1):
        self.d.rounded_rectangle([x * S, y * S, (x + w) * S, (y + h) * S], radius=r * S, fill=fill, outline=outline, width=width * S)

    def text(self, x, y, s, size=12, fill=TEXT, bold=False, anchor="la"):
        self.d.text((x * S, y * S), s, font=font(size, bold), fill=fill, anchor=anchor)

    def circle(self, x, y, r, fill=None, outline=None, width=1):
        self.d.ellipse([(x - r) * S, (y - r) * S, (x + r) * S, (y + r) * S], fill=fill, outline=outline, width=width * S)

    def cursor(self, x, y, click=0.0):
        if click > 0:
            self.circle(x, y, 6 + 12 * click, outline=BLUE, width=2)
        p = [(0, 0), (0, 16), (4, 12.5), (7, 19), (9.5, 18), (6.5, 11.5), (12, 11.5)]
        pts = [((x + a) * S, (y + b) * S) for a, b in p]
        self.d.polygon(pts, fill="#ffffff", outline="#000000")
        self.d.line(pts + [pts[0]], fill="#000000", width=S)

    def done(self):
        return self.im.resize((W, H), Image.LANCZOS)


def page(f, dev_on, toolbar):
    """The extensions page: header with the developer-mode switch, the row of buttons it reveals, one card."""
    f.rect(0, 0, W, 44, fill=PANEL)
    f.d.line([0, 44 * S, W * S, 44 * S], fill=LINE, width=S)
    f.circle(24, 22, 9, fill=BLUE)
    f.text(42, 22, "Uzantılar", 15, anchor="lm")
    f.text(W - 62, 22, "Geliştirici modu", 12, MUTED, anchor="rm")
    # switch
    x, y = W - 52, 14
    f.rect(x, y + 3, 30, 10, fill=("#8ab4f8" if dev_on else "#bdc1c6"), r=5)
    f.circle(x + (23 if dev_on else 7), y + 8, 8, fill=(BLUE if dev_on else "#ffffff"), outline=(BLUE if dev_on else "#9aa0a6"))
    top = 54
    if toolbar > 0:
        h = int(34 * toolbar)
        f.rect(0, 45, W, h, fill=PANEL)
        f.d.line([0, (45 + h) * S, W * S, (45 + h) * S], fill=LINE, width=S)
        if toolbar > 0.8:
            for i, (lab, w) in enumerate([("Paketlenmemiş öğe yükle", 158), ("Uzantıyı paketle", 112), ("Güncelle", 70)]):
                bx = 14 + sum([158, 112][:i]) + 10 * i
                f.rect(bx, 51, w, 22, outline=LINE, r=11)
                f.text(bx + w / 2, 62, lab, 11, BLUE, anchor="mm")
        top = 54 + h
    return top


def card(f, top, ours=False, alpha=1.0):
    f.rect(14, top, 220, 74, fill=PANEL, outline=LINE, r=8)
    if ours:
        f.circle(38, top + 24, 12, fill=GREEN)
        f.d.polygon([((38 - 4) * S, (top + 22) * S), ((38 + 4) * S, (top + 22) * S), (38 * S, (top + 30) * S)], fill="#ffffff")
        f.rect(36, top + 16, 4, 8, fill="#ffffff")
        f.text(58, top + 12, "Download Manager", 12, bold=True)
        f.text(58, top + 30, "İndirmeleri uygulamaya aktarır", 10, MUTED)
        f.rect(190, top + 52, 26, 10, fill="#8ab4f8", r=5)
        f.circle(210, top + 57, 7, fill=BLUE)
    else:
        f.circle(38, top + 24, 12, fill="#bdc1c6")
        f.rect(58, top + 14, 110, 8, fill="#dadce0", r=4)
        f.rect(58, top + 30, 150, 6, fill="#e8eaed", r=3)
        f.rect(190, top + 52, 26, 10, fill="#bdc1c6", r=5)
        f.circle(196, top + 57, 7, fill="#ffffff", outline="#9aa0a6")


def caption(f, s):
    f.rect(0, H - 30, W, 30, fill="#202124")
    f.text(W / 2, H - 15, s, 12, "#ffffff", bold=True, anchor="mm")


def save(name, frames):
    os.makedirs(OUT, exist_ok=True)
    ims = [im.quantize(colors=48, method=Image.MEDIANCUT, dither=Image.NONE) for im, _ in frames]
    ims[0].save(os.path.join(OUT, name), save_all=True, append_images=ims[1:], duration=[d for _, d in frames], loop=0, optimize=True, disposal=1)
    print(name, len(frames), "frames", os.path.getsize(os.path.join(OUT, name)) // 1024, "KB")


def step0():
    """Browser menu > Extensions > Manage extensions."""
    fr = []
    cap = "1. Menü  ›  Uzantılar  ›  Uzantıları yönet"
    mx, my = W - 22, 22                      # the menu button
    items = ["Yeni sekme", "Yeni pencere", "Geçmiş", "İndirilenler", "Uzantılar", "Ayarlar"]

    def shot(cx, cy, menu=False, hot=-1, sub=False, subhot=False, click=0.0, d=60):
        f = Frame()
        f.rect(0, 0, W, 44, fill=PANEL); f.d.line([0, 44 * S, W * S, 44 * S], fill=LINE, width=S)
        f.rect(46, 10, W - 100, 24, fill="#f1f3f4", r=12)
        f.text(62, 22, "Bir arama yapın veya adres yazın", 11, MUTED, anchor="lm")
        for i in range(2):
            f.circle(16 + i * 16, 22, 5, outline=MUTED)
        if menu:
            f.circle(mx, my, 13, fill="#e8eaed")
        for i in (-6, 0, 6):
            f.circle(mx, my + i, 2, fill=MUTED)
        f.rect(90, 80, 300, 20, fill="#e8eaed", r=10)
        f.rect(150, 112, 180, 8, fill="#e8eaed", r=4)
        if menu:
            x, y, w = W - 176, 46, 168
            f.rect(x, y, w, len(items) * 24 + 10, fill=PANEL, outline="#9aa0a6", r=6)
            for i, s in enumerate(items):
                if i == hot:
                    f.rect(x + 4, y + 5 + i * 24, w - 8, 24, fill="#e8f0fe", r=4)
                f.text(x + 14, y + 17 + i * 24, s, 11, anchor="lm", bold=(s == "Uzantılar"))
                if s == "Uzantılar":
                    f.text(x + w - 14, y + 17 + i * 24, "›", 13, MUTED, anchor="rm")
            if sub:
                sx, sy, sw = x - 166, y + 5 + 4 * 24 - 4, 164
                f.rect(sx, sy, sw, 58, fill=PANEL, outline="#9aa0a6", r=6)
                if subhot:
                    f.rect(sx + 4, sy + 5, sw - 8, 24, fill="#e8f0fe", outline=BLUE, r=4)
                f.text(sx + 14, sy + 17, "Uzantıları yönet", 11, anchor="lm", bold=True)
                f.text(sx + 14, sy + 41, "Web Mağazası'nı ziyaret et", 10, MUTED, anchor="lm")
        caption(f, cap); f.cursor(cx, cy, click); fr.append((f.done(), d))

    ex, ey = W - 110, 46 + 17 + 4 * 24       # "Uzantılar"
    ux, uy = W - 176 - 166 + 70, ey - 4      # "Uzantıları yönet"
    shot(240, 170, d=700)
    for i in range(1, 9):
        t = ease(i / 8); shot(lerp(240, mx, t), lerp(170, my, t))
    for c in (0.3, 0.7, 1.0):
        shot(mx, my, menu=True, click=c, d=70)
    shot(mx, my, menu=True, d=350)
    for i in range(1, 8):
        t = ease(i / 7); shot(lerp(mx, ex, t), lerp(my, ey, t), menu=True, hot=(4 if i > 5 else -1))
    shot(ex, ey, menu=True, hot=4, sub=True, d=500)
    for i in range(1, 7):
        t = ease(i / 6); shot(lerp(ex, ux, t), lerp(ey, uy, t), menu=True, hot=4, sub=True, subhot=i > 4)
    for c in (0.3, 0.7, 1.0):
        shot(ux, uy, menu=True, hot=4, sub=True, subhot=True, click=c, d=70)
    shot(ux, uy, menu=True, hot=4, sub=True, subhot=True, d=1800)
    save("adim1.gif", fr)


def step1():
    """Turn developer mode on."""
    fr = []
    sx, sy, tx, ty = 250, 190, W - 34, 24
    cap = "2. Sağ üstteki “Geliştirici modu”nu açın"

    def shot(cx, cy, on, bar, click=0.0, d=60):
        f = Frame(); top = page(f, on, bar); card(f, top); caption(f, cap); f.cursor(cx, cy, click); fr.append((f.done(), d))

    shot(sx, sy, False, 0, d=700)
    for i in range(1, 11):
        t = ease(i / 10); shot(lerp(sx, tx, t), lerp(sy, ty, t), False, 0)
    shot(tx, ty, False, 0, d=250)
    for c in (0.3, 0.7, 1.0):
        shot(tx, ty, True, 0, click=c, d=70)
    for i in range(1, 6):
        shot(tx, ty, True, i / 5, d=60)
    shot(tx, ty, True, 1, d=1800)
    save("adim2.gif", fr)


def step2():
    """Press "Load unpacked"."""
    fr = []
    sx, sy, tx, ty = W - 34, 24, 96, 64
    cap = "3. “Paketlenmemiş öğe yükle”ye tıklayın"

    def shot(cx, cy, hot=False, click=0.0, d=60):
        f = Frame(); top = page(f, True, 1)
        if hot:
            f.rect(14, 51, 158, 22, fill="#e8f0fe", outline=BLUE, r=11)
            f.text(14 + 79, 62, "Paketlenmemiş öğe yükle", 11, BLUE, anchor="mm")
        card(f, top); caption(f, cap); f.cursor(cx, cy, click); fr.append((f.done(), d))

    shot(sx, sy, d=700)
    for i in range(1, 11):
        t = ease(i / 10); shot(lerp(sx, tx, t), lerp(sy, ty, t), hot=i > 8)
    shot(tx, ty, hot=True, d=300)
    for c in (0.3, 0.7, 1.0):
        shot(tx, ty, hot=True, click=c, d=70)
    shot(tx, ty, hot=True, d=1600)
    save("adim3.gif", fr)


def step3():
    """Paste the folder path into the folder window and choose it; the extension appears."""
    fr = []
    path = r"…\Download Manager\extension"
    cap = "4. Adres çubuğuna yapıştırın (Ctrl+V), Enter, “Klasör Seç”"

    def dialog(f, typed, key=False, hot=False):
        top = page(f, True, 1); card(f, top)
        f.rect(0, 0, W, H - 30, fill=None)
        ov = Image.new("RGBA", f.im.size, (0, 0, 0, 70)); f.im.paste(ov, (0, 0), ov); f.d = ImageDraw.Draw(f.im)
        x, y, w, h = 60, 22, 360, 180
        f.rect(x, y, w, h, fill=PANEL, outline="#9aa0a6", r=6)
        f.text(x + 12, y + 14, "Uzantı dizinini seçin", 11, anchor="lm")
        f.rect(x + 12, y + 28, w - 24, 22, fill="#ffffff", outline=(BLUE if typed is not None else LINE), r=3, width=(2 if typed is not None else 1))
        f.text(x + 20, y + 39, typed if typed else "Bu bilgisayar  ›  Belgeler", 11, TEXT if typed else MUTED, anchor="lm")
        for i in range(3):
            f.rect(x + 16, y + 62 + i * 22, 14, 11, fill="#f6c453", r=2)
            f.rect(x + 38, y + 64 + i * 22, 90 + 30 * (i % 2), 7, fill="#e8eaed", r=3)
        f.rect(x + w - 178, y + h - 32, 84, 22, fill=(BLUE if hot else "#ffffff"), outline=BLUE, r=3)
        f.text(x + w - 136, y + h - 21, "Klasör Seç", 11, "#ffffff" if hot else BLUE, anchor="mm")
        f.rect(x + w - 86, y + h - 32, 72, 22, outline=LINE, r=3)
        f.text(x + w - 50, y + h - 21, "İptal", 11, anchor="mm")
        if key:
            f.rect(x + 150, y + 60, 34, 22, fill="#202124", r=4); f.text(x + 167, y + 71, "Ctrl", 11, "#ffffff", bold=True, anchor="mm")
            f.text(x + 192, y + 71, "+", 12, anchor="mm")
            f.rect(x + 200, y + 60, 24, 22, fill="#202124", r=4); f.text(x + 212, y + 71, "V", 11, "#ffffff", bold=True, anchor="mm")

    def shot(cx, cy, typed=None, key=False, hot=False, click=0.0, d=60):
        f = Frame(); dialog(f, typed, key, hot); caption(f, cap); f.cursor(cx, cy, click); fr.append((f.done(), d))

    ax, ay, bx, by = 200, 61, 326, 181          # address bar, "Klasör Seç"
    shot(250, 150, d=600)
    for i in range(1, 9):
        t = ease(i / 8); shot(lerp(250, ax, t), lerp(150, ay, t))
    for c in (0.3, 0.7, 1.0):
        shot(ax, ay, typed="", click=c, d=70)
    shot(ax, ay, typed="", key=True, d=800)
    shot(ax, ay, typed=path, key=True, d=900)
    shot(ax, ay, typed=path, d=300)
    for i in range(1, 9):
        t = ease(i / 8); shot(lerp(ax, bx, t), lerp(ay, by, t), typed=path, hot=i > 6)
    for c in (0.3, 0.7, 1.0):
        shot(bx, by, typed=path, hot=True, click=c, d=70)
    # the extension is there
    f = Frame(); top = page(f, True, 1); card(f, top, ours=True)
    f.d.line([(250 * S, (top + 30) * S), (255 * S, (top + 36) * S), (265 * S, (top + 23) * S)], fill=GREEN, width=3 * S)
    f.text(272, top + 30, "Eklenti yüklendi", 14, GREEN, bold=True, anchor="lm")
    caption(f, "Bitti: eklenti listede görünür")
    fr.append((f.done(), 2600))
    save("adim4.gif", fr)


if __name__ == "__main__":
    step0(); step1(); step2(); step3()
