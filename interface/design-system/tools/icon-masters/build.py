#!/usr/bin/env python3
"""Build the NF icon masters from their construction sources.

  python3 interface/design-system/tools/icon-masters/build.py            # write exports/icons/{12,16,18,20}
  python3 interface/design-system/tools/icon-masters/build.py --check    # fail if the exports differ
  python3 interface/design-system/tools/icon-masters/build.py --out DIR  # write somewhere else (proofs)

Every icon is a function in arrows.py, layout_text.py, objects.py or tools.py, drawn with the primitives
of kit.py on the 16 px grid. The 12, 18 and 20 px masters come from the same function. grid20.txt lists the
icons that have both 18 and 20 px masters (the Tools palette and its neighbours).
"""
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import audit  # noqa: E402
import kit  # noqa: E402
import arrows, layout_text, objects, tools  # noqa: E402,F401,E401

EXPORTS = os.path.normpath(os.path.join(HERE, '..', '..', 'exports', 'icons'))


def main(argv):
    check = '--check' in argv
    out = argv[argv.index('--out') + 1] if '--out' in argv else EXPORTS
    grid20 = set(open(os.path.join(HERE, 'grid20.txt')).read().split())
    for name in sorted(grid20):
        if name not in kit.REGISTRY or not {18, 20}.issubset(kit.REGISTRY[name][1]):
            print('missing 18/20 px drawing for ' + name)
            return 1
    expected, stale = set(), []
    for name, (_, sizes) in sorted(kit.REGISTRY.items()):
        for size in sizes:
            if size in (18, 20) and name not in grid20:
                continue
            expected.add('%d/%s' % (size, name))
            path = os.path.join(out, str(size), name + '.svg')
            svg = kit.render(name, size)
            if check:
                # Sample the drawn contours including round caps, not the off-curve handles.
                width = kit.G(size).w
                margin = min(min(x, y, size - x, size - y) - (width / 2 if stroked else 0)
                             for stroked, _, segs in audit.subpaths(svg) for seg in segs for x, y in audit.sample(seg))
                if margin < (1 if size == 18 else 0) - 1e-6:
                    stale.append('%d/%s (ink margin %.3f px)' % (size, name, margin))
                if not os.path.exists(path) or open(path).read() != svg:
                    stale.append('%d/%s' % (size, name))
                continue
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, 'w') as f:
                f.write(svg)
    if check:
        present = {'%s/%s' % (s, f[:-4]) for s in ('12', '16', '18', '20')
                   if os.path.isdir(os.path.join(out, s))
                   for f in os.listdir(os.path.join(out, s)) if f.endswith('.svg')}
        stale += sorted('%s (no source)' % p for p in present - expected)
        if stale:
            print('icon master checks failed:\n  ' + '\n  '.join(stale))
            return 1
        print('icon masters match their sources: %d files' % len(expected))
        return 0
    print('%d files, %d icons' % (len(expected), len(kit.REGISTRY)))
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
