# E3 — coverage statistics (whole corpus, auto tier)

2986 files, 713299 lines (623144 non-blank), 152111 sections.
Pooled synthetic gap share: 3623/623144 = 0.0058 of non-blank lines live in synthetic gap sections. Pooled error-region share: 1530/713299 = 0.0021.
Pooled median section length: 3 lines; max: 2243 lines.

| lang | files | lines | sections | sec/file | median len | max len | gap share | filler share | splits | merges | err share | tiers |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| c | 288 | 258160 | 12296 | 42.69 | 9.0 | 1736 | 0.0152 | 0.1082 | 468 | 7 | 0.0037 | generic:48;treesitter:240 |
| css | 11 | 1077 | 351 | 31.91 | 3 | 74 | 0.0 | 1.0 | 0 | 0 | 0.0 | generic:11 |
| go | 165 | 27284 | 1916 | 11.61 | 7.0 | 311 | 0.0005 | 0.0536 | 13 | 0 | 0.0161 | generic:4;profile:1;treesitter:160 |
| html | 21 | 375 | 229 | 10.9 | 2 | 18 | 0.0 | 1.0 | 0 | 0 | 0.0 | generic:21 |
| ini | 5 | 3346 | 271 | 54.2 | 7 | 141 | 0.0 | 1.0 | 0 | 0 | 0.0 | generic:5 |
| javascript | 215 | 53830 | 8626 | 40.12 | 4.0 | 2016 | 0.0002 | 0.4906 | 9 | 3 | 0.0006 | generic:34;profile:11;treesitter:170 |
| json | 519 | 34433 | 14077 | 27.12 | 4 | 920 | 0.0 | 1.0 | 0 | 0 | 0.0 | generic:519 |
| lua | 1 | 12 | 7 | 7.0 | 3 | 12 | 0.0 | 1.0 | 0 | 0 | 0.0 | generic:1 |
| make | 9 | 1376 | 310 | 34.44 | 2.5 | 206 | 0.0145 | 0.6581 | 0 | 0 | 0.0 | profile:9 |
| markdown | 177 | 35706 | 16917 | 95.58 | 2 | 1723 | 0.0 | 1.0 | 0 | 28 | 0.0 | generic:177 |
| python | 134 | 26044 | 2419 | 18.05 | 5 | 1579 | 0.0022 | 0.047 | 8 | 1 | 0.0 | generic:16;treesitter:118 |
| ruby | 10 | 840 | 83 | 8.3 | 5 | 179 | 0.0498 | 0.3473 | 2 | 0 | 0.0 | generic:3;treesitter:7 |
| rust | 105 | 58530 | 6201 | 59.06 | 5 | 2243 | 0.0 | 0.1713 | 6 | 0 | 0.0 | generic:8;profile:11;treesitter:86 |
| shell | 43 | 5192 | 808 | 18.79 | 4.0 | 363 | 0.0 | 0.628 | 3 | 2 | 0.0046 | generic:24;profile:6;treesitter:13 |
| sql | 2 | 28 | 12 | 6.0 | 2.0 | 8 | 0.0 | 1.0 | 0 | 0 | 0.0 | generic:2 |
| text | 72 | 1789 | 530 | 7.36 | 2.0 | 661 | 0.0 | 1.0 | 0 | 3 | 0.0 | generic:72 |
| toml | 22 | 1050 | 333 | 15.14 | 4 | 54 | 0.0 | 1.0 | 0 | 0 | 0.0 | generic:22 |
| typescript | 60 | 8993 | 1065 | 17.75 | 4 | 382 | 0.0 | 0.3841 | 11 | 0 | 0.0079 | generic:9;profile:18;treesitter:33 |
| unknown | 783 | 169738 | 71298 | 91.06 | 2.0 | 1611 | 0.0 | 1.0 | 50 | 86 | 0.0 | generic:783 |
| xml | 5 | 100 | 61 | 12.2 | 2 | 22 | 0.0 | 1.0 | 0 | 0 | 0.0 | generic:5 |
| yaml | 339 | 25396 | 14301 | 42.19 | 2 | 137 | 0.0 | 1.0 | 0 | 42 | 0.0 | generic:339 |

Notes: gap share is the share of non-blank lines covered by synthetic gap sections (the narrow Stats number — holes the tiers left unfilled). Filler share is the broader number: non-blank lines in depth-1 sections that are not named definitions or the imports group (globals, `#define`s, stray statements, prose). Most inter-definition code lands in non-synthetic `code` leaves, so the gap share is small even where the filler share is large (C headers: gap 0.015, filler ~0.5). `unknown` is mostly test-data / golden files with no extension; `yaml` is mostly lockfiles. Error-region share is 0 for tiers without a parser.

