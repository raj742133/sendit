"""Assemble docs/img/demo.gif (live transfer) and docs/img/themes.gif (theme cycle) from docs/.frames (made by capture.mjs)."""
import glob, os
from PIL import Image

frames_dir = os.path.join('docs', '.frames')
out = os.path.join('docs', 'img')

def load(paths, width):
    ims = []
    for p in paths:
        im = Image.open(p).convert('RGB')
        im = im.resize((width, round(im.height * width / im.width)), Image.LANCZOS)
        ims.append(im)
    return ims

def save(ims, durations, name, colors=96):
    pal = [im.quantize(colors=colors, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE) for im in ims]
    pal[0].save(os.path.join(out, name), save_all=True, append_images=pal[1:], duration=durations, loop=0, optimize=True, disposal=1)
    print(name, round(os.path.getsize(os.path.join(out, name)) / 1e6, 2), 'MB', len(ims), 'frames')

# live transfer: real captured frames, ~120 ms apart; hold the first and last frame
live = sorted(glob.glob(os.path.join(frames_dir, 'live-*.png')))
ims = load(live, 880)
dur = [130] * len(ims)
dur[0] = 900
dur[-1] = 2200
save(ims, dur, 'demo.gif', 128)

# theme cycle with short crossfades
th = load([os.path.join(frames_dir, f'themes-{i}.png') for i in range(4)], 880)
seq, d = [], []
for i, im in enumerate(th):
    seq.append(im); d.append(1500)
    nxt = th[(i + 1) % 4]
    for a in (0.33, 0.66):
        seq.append(Image.blend(im, nxt, a)); d.append(70)
save(seq, d, 'themes.gif', 128)
