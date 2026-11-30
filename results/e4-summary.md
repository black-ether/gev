# E4 — self-containment (fetched sections re-parsed standalone)

Fetched 28496 sections from treesitter-tier files; 508 `part k/n` split sections excluded (fragments by construction). `rrg get` failures: 0.

Share that parses clean = parses_clean / parse_checked (sections whose re-parse stayed on tier treesitter). Fallback rows are sections whose re-parse fell back to generic/profile and so were not parse-checked.

| lang | class | sections | parse-checked | clean | clean share | fallback |
|---|---|---|---|---|---|---|
| ALL | all | 28496 | 16904 | 16706 | 0.9883 | 11592 |
| ALL | d1 | 23214 | 12740 | 12628 | 0.9912 | 10474 |
| ALL | d2+ | 5282 | 4164 | 4078 | 0.9793 | 1118 |
| ALL | def | 17927 | 16730 | 16614 | 0.9931 | 1197 |
| ALL | other | 10569 | 174 | 92 | 0.5287 | 10395 |
| c | all | 11126 | 7804 | 7710 | 0.988 | 3322 |
| c | d1 | 11113 | 7795 | 7702 | 0.9881 | 3318 |
| c | d2+ | 13 | 9 | 8 | 0.8889 | 4 |
| c | def | 7802 | 7794 | 7700 | 0.9879 | 8 |
| c | other | 3324 | 10 | 10 | 1.0 | 3314 |
| go | all | 1887 | 1379 | 1377 | 0.9985 | 508 |
| go | d1 | 1870 | 1362 | 1362 | 1.0 | 508 |
| go | d2+ | 17 | 17 | 15 | 0.8824 | 0 |
| go | def | 1387 | 1363 | 1363 | 1.0 | 24 |
| go | other | 500 | 16 | 14 | 0.875 | 484 |
| javascript | all | 7384 | 1498 | 1486 | 0.992 | 5886 |
| javascript | d1 | 6290 | 1446 | 1437 | 0.9938 | 4844 |
| javascript | d2+ | 1094 | 52 | 49 | 0.9423 | 1042 |
| javascript | def | 2550 | 1487 | 1476 | 0.9926 | 1063 |
| javascript | other | 4834 | 11 | 10 | 0.9091 | 4823 |
| python | all | 2326 | 1957 | 1957 | 1.0 | 369 |
| python | d1 | 1036 | 697 | 697 | 1.0 | 339 |
| python | d2+ | 1290 | 1260 | 1260 | 1.0 | 30 |
| python | def | 2025 | 1953 | 1953 | 1.0 | 72 |
| python | other | 301 | 4 | 4 | 1.0 | 297 |
| ruby | all | 47 | 20 | 20 | 1.0 | 27 |
| ruby | d1 | 46 | 19 | 19 | 1.0 | 27 |
| ruby | d2+ | 1 | 1 | 1 | 1.0 | 0 |
| ruby | def | 20 | 20 | 20 | 1.0 | 0 |
| ruby | other | 27 | 0 | 0 | None | 27 |
| rust | all | 5005 | 3867 | 3788 | 0.9796 | 1138 |
| rust | d1 | 2181 | 1072 | 1072 | 1.0 | 1109 |
| rust | d2+ | 2824 | 2795 | 2716 | 0.9717 | 29 |
| rust | def | 3742 | 3742 | 3742 | 1.0 | 0 |
| rust | other | 1263 | 125 | 46 | 0.368 | 1138 |
| shell | all | 269 | 102 | 102 | 1.0 | 167 |
| shell | d1 | 269 | 102 | 102 | 1.0 | 167 |
| shell | def | 102 | 102 | 102 | 1.0 | 0 |
| shell | other | 167 | 0 | 0 | None | 167 |
| typescript | all | 452 | 277 | 266 | 0.9603 | 175 |
| typescript | d1 | 409 | 247 | 237 | 0.9595 | 162 |
| typescript | d2+ | 43 | 30 | 29 | 0.9667 | 13 |
| typescript | def | 299 | 269 | 258 | 0.9591 | 30 |
| typescript | other | 153 | 8 | 8 | 1.0 | 145 |

Caveat: depth 2+ sections are nested (methods, inner functions); re-parsing them outside their parent can fail for grammatical reasons (e.g. `&self` outside an `impl`), so depth 1 is the primary self-containment number and the d2+ rows measure fragment re-parse, not section quality.

