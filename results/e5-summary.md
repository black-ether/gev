# E5 — token efficiency (outline tokens / file tokens, chars/4)

Overall: depth 1 = 0.1669, depth 2 = 0.2836, depth 3 = 0.3517 (2794 files, 6,613,786 file tokens).
Skipped files (binary / oversized, no outline): {'flask': 15, 'redis': 33, 'ripgrep': 24, 'task': 24}.

| lang | files | file tokens | ratio d1 | ratio d2 | ratio d3 |
|---|---|---|---|---|---|
| c | 288 | 2580840.2 | 0.121 | 0.1253 | 0.1253 |
| css | 10 | 3431.4 | 0.4827 | 0.9061 | 1.0248 |
| go | 165 | 187404.9 | 0.2325 | 0.2354 | 0.2354 |
| html | 21 | 2703.2 | 0.7747 | 1.1501 | 1.2948 |
| ini | 5 | 39646.1 | 0.1707 | 0.1707 | 0.1707 |
| javascript | 215 | 350651.3 | 0.3468 | 0.3937 | 0.4061 |
| json | 513 | 255816.0 | 0.083 | 0.1157 | 0.2632 |
| make | 9 | 12296.3 | 0.392 | 0.3933 | 0.3945 |
| markdown | 166 | 312986.6 | 0.063 | 0.2535 | 0.6279 |
| python | 134 | 226934.9 | 0.107 | 0.1988 | 0.2068 |
| ruby | 10 | 6083.7 | 0.2206 | 0.2467 | 0.262 |
| rust | 105 | 497400.9 | 0.1164 | 0.2424 | 0.2478 |
| shell | 42 | 44950.6 | 0.2203 | 0.2723 | 0.2991 |
| sql | 2 | 223.0 | 0.7444 | 1.0717 | 1.0717 |
| text | 71 | 22018.1 | 0.2056 | 0.5121 | 0.5413 |
| toml | 20 | 6427.6 | 0.3474 | 0.6869 | 0.7501 |
| typescript | 43 | 60147.5 | 0.2108 | 0.2352 | 0.2359 |
| unknown | 680 | 1846675.8 | 0.2072 | 0.4732 | 0.6111 |
| xml | 5 | 3216.2 | 0.124 | 0.228 | 0.3276 |
| yaml | 290 | 153931.8 | 0.4827 | 1.0336 | 1.22 |

Ratios are pooled (total outline tokens / total file tokens), not means of per-file ratios. Outline tokens include the per-file header line. Depth 3 can exceed depth 2 by little because most files have no sections below depth 2.

File set: 2,794 files — the directory-walk set. The 192 files E3/E2 see but E5 does not are hidden files/dirs (`.github/`, `.devcontainer/`, `.gitignore` files themselves), which rrg's directory walk skips by design; E3/E2 passed explicit file paths, which bypass that skip.

Ratios above 1.0 (yaml d3 1.22, html d3 1.29, css d3 1.02, sql d2 1.07): for data files the generic tier emits one outline line per key/line, and each outline line is padded to 46 columns before the range — so a deep outline of a short-line data file is LONGER than the file. The outline only saves tokens on code; on data files it costs tokens.

