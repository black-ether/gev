# E1 — tier 2 / tier 3 vs tier 1 boundary agreement

Tier 1 (tree-sitter) is pseudo-ground-truth, not truth;
see results/e1-handcheck.csv for the 50-section hand-check.
Files compared: 809 of 986 candidates (dropped where a forced tier did not actually run).

Dropped files are NOT random: they are the hard cases — mostly `.h` headers and `.jsx`/`.tsx` (tier 1 falls back via the health check: `no-sections` / error share). Per-language candidate vs kept counts:

| lang | candidates | kept | dropped |
|---|---|---|---|
| c | 288 | 239 | 49 |
| go | 163 | 160 | 3 |
| javascript | 200 | 160 | 40 |
| python | 132 | 117 | 15 |
| ruby | 10 | 7 | 3 |
| rust | 105 | 86 | 19 |
| shell | 28 | 11 | 17 |
| typescript | 60 | 29 | 31 |

So the agreement numbers below describe the files where all three tiers run cleanly; the dropped files are where tier 1 itself falls back, which is itself an E1-relevant finding (see E3 error-region shares).

n/a = the tier emitted no sections of that variant at all (the generic tier never emits definition kinds, so its `defs` rows are vacuous, not a score; its recall on defs is genuinely 0).

| lang | depth | tier | variant | files | P exact | R exact | F1 exact | P ±1 | R ±1 | F1 ±1 |
|---|---|---|---|---|---|---|---|---|---|---|---|
| c | 1 | generic | all | 239 | 0.1126 | 0.4884 | 0.183 | 0.116 | 0.5032 | 0.1886 |
| c | 1 | generic | defs | 239 | n/a | 0.0 | n/a | n/a | 0.0 | n/a |
| c | 1 | profile | all | 239 | 0.723 | 0.9179 | 0.8089 | 0.7252 | 0.9207 | 0.8113 |
| c | 1 | profile | defs | 239 | 0.9873 | 0.8162 | 0.8936 | 0.9891 | 0.8177 | 0.8953 |
| c | 2 | generic | all | 239 | 0.0659 | 0.4692 | 0.1155 | 0.0679 | 0.4839 | 0.1191 |
| c | 2 | generic | defs | 239 | n/a | 0.0 | n/a | n/a | 0.0 | n/a |
| c | 2 | profile | all | 239 | 0.7177 | 0.9121 | 0.8033 | 0.7198 | 0.9148 | 0.8057 |
| c | 2 | profile | defs | 239 | 0.9517 | 0.8158 | 0.8785 | 0.9535 | 0.8173 | 0.8802 |
| go | 1 | generic | all | 160 | 0.2245 | 0.6267 | 0.3306 | 0.2253 | 0.6289 | 0.3317 |
| go | 1 | generic | defs | 160 | n/a | 0.0 | n/a | n/a | 0.0 | n/a |
| go | 1 | profile | all | 160 | 0.8349 | 0.9059 | 0.8689 | 0.8349 | 0.9059 | 0.8689 |
| go | 1 | profile | defs | 160 | 0.9898 | 0.9784 | 0.984 | 0.9898 | 0.9784 | 0.984 |
| go | 2 | generic | all | 160 | 0.1303 | 0.6368 | 0.2163 | 0.1312 | 0.6415 | 0.2179 |
| go | 2 | generic | defs | 160 | n/a | 0.0 | n/a | n/a | 0.0 | n/a |
| go | 2 | profile | all | 160 | 0.8358 | 0.8988 | 0.8661 | 0.8358 | 0.8988 | 0.8661 |
| go | 2 | profile | defs | 160 | 0.9898 | 0.9784 | 0.984 | 0.9898 | 0.9784 | 0.984 |
| javascript | 1 | generic | all | 160 | 0.4198 | 0.5853 | 0.4889 | 0.5165 | 0.7201 | 0.6015 |
| javascript | 1 | generic | defs | 160 | n/a | 0.0 | n/a | n/a | 0.0 | n/a |
| javascript | 1 | profile | all | 160 | 0.9511 | 0.7459 | 0.8361 | 0.9613 | 0.754 | 0.8451 |
| javascript | 1 | profile | defs | 160 | 0.888 | 0.739 | 0.8067 | 0.8938 | 0.7439 | 0.812 |
| javascript | 2 | generic | all | 160 | 0.3128 | 0.6293 | 0.4179 | 0.3892 | 0.7831 | 0.52 |
| javascript | 2 | generic | defs | 160 | n/a | 0.0 | n/a | n/a | 0.0 | n/a |
| javascript | 2 | profile | all | 160 | 0.9403 | 0.7609 | 0.8411 | 0.9512 | 0.7698 | 0.8509 |
| javascript | 2 | profile | defs | 160 | 0.8848 | 0.7858 | 0.8324 | 0.8881 | 0.7887 | 0.8355 |
| python | 1 | generic | all | 117 | 0.0645 | 0.3685 | 0.1098 | 0.0661 | 0.3777 | 0.1125 |
| python | 1 | generic | defs | 117 | n/a | 0.0 | n/a | n/a | 0.0 | n/a |
| python | 1 | profile | all | 117 | 0.8115 | 0.9005 | 0.8537 | 0.8152 | 0.9046 | 0.8576 |
| python | 1 | profile | defs | 117 | 0.9444 | 0.9567 | 0.9505 | 0.9444 | 0.9567 | 0.9505 |
| python | 2 | generic | all | 117 | 0.1223 | 0.5492 | 0.2 | 0.1233 | 0.5539 | 0.2017 |
| python | 2 | generic | defs | 117 | n/a | 0.0 | n/a | n/a | 0.0 | n/a |
| python | 2 | profile | all | 117 | 0.9027 | 0.9527 | 0.927 | 0.9045 | 0.9546 | 0.9289 |
| python | 2 | profile | defs | 117 | 0.9728 | 0.9824 | 0.9776 | 0.9728 | 0.9824 | 0.9776 |
| ruby | 1 | generic | all | 7 | 0.2982 | 0.7391 | 0.425 | 0.307 | 0.7609 | 0.4375 |
| ruby | 1 | generic | defs | 7 | n/a | 0.0 | n/a | n/a | 0.0 | n/a |
| ruby | 1 | profile | all | 7 | 1.0 | 1.0 | 1.0 | 1.0 | 1.0 | 1.0 |
| ruby | 1 | profile | defs | 7 | 1.0 | 1.0 | 1.0 | 1.0 | 1.0 | 1.0 |
| ruby | 2 | generic | all | 7 | 0.1538 | 0.6939 | 0.2519 | 0.1584 | 0.7143 | 0.2593 |
| ruby | 2 | generic | defs | 7 | n/a | 0.0 | n/a | n/a | 0.0 | n/a |
| ruby | 2 | profile | all | 7 | 1.0 | 1.0 | 1.0 | 1.0 | 1.0 | 1.0 |
| ruby | 2 | profile | defs | 7 | 1.0 | 1.0 | 1.0 | 1.0 | 1.0 | 1.0 |
| rust | 1 | generic | all | 86 | 0.171 | 0.6607 | 0.2716 | 0.1775 | 0.6859 | 0.282 |
| rust | 1 | generic | defs | 86 | n/a | 0.0 | n/a | n/a | 0.0 | n/a |
| rust | 1 | profile | all | 86 | 0.6631 | 0.4773 | 0.5551 | 0.7478 | 0.5383 | 0.626 |
| rust | 1 | profile | defs | 86 | 0.5476 | 0.4991 | 0.5222 | 0.6766 | 0.6166 | 0.6452 |
| rust | 2 | generic | all | 86 | 0.1985 | 0.6247 | 0.3012 | 0.2195 | 0.6909 | 0.3332 |
| rust | 2 | generic | defs | 86 | n/a | 0.0 | n/a | n/a | 0.0 | n/a |
| rust | 2 | profile | all | 86 | 0.6613 | 0.458 | 0.5412 | 0.8219 | 0.5692 | 0.6726 |
| rust | 2 | profile | defs | 86 | 0.6195 | 0.4609 | 0.5286 | 0.8123 | 0.6044 | 0.6931 |
| shell | 1 | generic | all | 11 | 0.5797 | 0.8097 | 0.6757 | 0.6 | 0.8381 | 0.6993 |
| shell | 1 | generic | defs | 11 | n/a | 0.0 | n/a | n/a | 0.0 | n/a |
| shell | 1 | profile | all | 11 | 0.9887 | 0.7085 | 0.8255 | 0.9887 | 0.7085 | 0.8255 |
| shell | 1 | profile | defs | 11 | 0.9535 | 0.4316 | 0.5942 | 0.9535 | 0.4316 | 0.5942 |
| shell | 2 | generic | all | 11 | 0.2933 | 0.8097 | 0.4306 | 0.3035 | 0.8381 | 0.4456 |
| shell | 2 | generic | defs | 11 | n/a | 0.0 | n/a | n/a | 0.0 | n/a |
| shell | 2 | profile | all | 11 | 0.9824 | 0.9028 | 0.9409 | 0.9824 | 0.9028 | 0.9409 |
| shell | 2 | profile | defs | 11 | 0.957 | 0.9368 | 0.9468 | 0.957 | 0.9368 | 0.9468 |
| typescript | 1 | generic | all | 29 | 0.2282 | 0.4772 | 0.3087 | 0.2573 | 0.5381 | 0.3481 |
| typescript | 1 | generic | defs | 29 | n/a | 0.0 | n/a | n/a | 0.0 | n/a |
| typescript | 1 | profile | all | 29 | 0.7477 | 0.8426 | 0.7924 | 0.786 | 0.8858 | 0.8329 |
| typescript | 1 | profile | defs | 29 | 0.7535 | 0.8492 | 0.7985 | 0.7606 | 0.8571 | 0.806 |
| typescript | 2 | generic | all | 29 | 0.1375 | 0.4877 | 0.2145 | 0.1589 | 0.5638 | 0.2479 |
| typescript | 2 | generic | defs | 29 | n/a | 0.0 | n/a | n/a | 0.0 | n/a |
| typescript | 2 | profile | all | 29 | 0.7665 | 0.8076 | 0.7865 | 0.8025 | 0.8456 | 0.8235 |
| typescript | 2 | profile | defs | 29 | 0.7748 | 0.7959 | 0.7852 | 0.7815 | 0.8027 | 0.7919 |

## Micro-average over all languages

| depth | tier | variant | P exact | R exact | F1 exact | P ±1 | R ±1 | F1 ±1 |
|---|---|---|---|---|---|---|---|
| 1 | generic | all | 0.1611 | 0.5407 | 0.2482 | 0.1753 | 0.5886 | 0.2702 |
| 1 | generic | defs | n/a (no defs sections emitted) |
| 1 | profile | all | 0.7811 | 0.8247 | 0.8023 | 0.7908 | 0.8349 | 0.8122 |
| 1 | profile | defs | 0.9290 | 0.8041 | 0.8621 | 0.9423 | 0.8157 | 0.8744 |
| 2 | generic | all | 0.1185 | 0.5573 | 0.1955 | 0.1310 | 0.6158 | 0.2160 |
| 2 | generic | defs | n/a (no defs sections emitted) |
| 2 | profile | all | 0.7820 | 0.7965 | 0.7892 | 0.8047 | 0.8196 | 0.8121 |
| 2 | profile | defs | 0.8844 | 0.7671 | 0.8216 | 0.9209 | 0.7987 | 0.8554 |

## Hand-check: tier-1 error rate (50 sections, 5–6 per language)

49/50 correct (98%). The single error:

- **#33 rust** (`ripgrep/crates/searcher/src/testutil.rs`, struct
  `RegexMatcher`): the section starts at L24 (the `struct` line) but
  the doc comment L16–22 and `#[derive(Clone, Debug)]` L23 were left
  behind as a separate `code` gap section. A bare doc comment DOES
  attach (see #32, #34, #36), so the intervening attribute line
  breaks attachment. Same pattern recurs in the same file:
  `#[derive(Debug)]` L680 sits apart from `struct TesterConfig`
  L681, and `#[cfg(test)]` L726 apart from `mod tests` L727.
  The content is not lost — it appears as a gap leaf — but the
  boundary is wrong by 8 lines. NOT fixed in P5 (evaluation phase;
  snapshots would shift); recorded as a P6 candidate fix.
