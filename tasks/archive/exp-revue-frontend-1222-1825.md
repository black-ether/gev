# exp: revue front-end evaluation + prototype

- Agent: Hana
- Started: 2026-12-22 18:21 +0800
- Completed: 2026-12-22 18:35 +0800

## Prompts (verbatim)

> check if this thing is legit as potentially a front end gui for gev
>
> https://docs.rs/crate/revue/3.19.0

> do a prototype on a scratch branch if necessary

## Scope

- Judge revue 3.19.0 legitimacy/maturity and fit as a gev front end.
- Scratch branch `scratch/revue-frontend-prototype` off `main` @
  `af8d8c7`; standalone prototype crate only, no production crate
  touched, nothing pushed/merged without Jo's word.

## Checklist

- [x] Crate/repo due diligence (adoption, authorship, release pace,
      feature honesty, CI platforms, license, MSRV)
- [x] Prototype builds (release) with minimal features
- [x] Prototype runs in a PTY: demo streaming + input + quit
- [x] Binary size / dependency count / build time recorded
- [x] Verdict + recommendation reported to Jo

## Report

- Outcome: done (evaluation + prototype; adoption decision is Jo's).
- What changed: new standalone `revue-prototype/` crate (binary
  `gev-revue`) on `scratch/revue-frontend-prototype` off `main`
  @ `af8d8c7`. No production crate touched, nothing pushed.
- How: revue `=3.19.0`, `default-features = false`,
  `features = ["markdown"]`. Enter spawns `gev "<question>"`
  (`GEV_BIN` override), stdout chunks stream into a markdown
  transcript on `Event::Tick`, stderr renders as quoted lines,
  status line reports chunks/bytes/elapsed. `--demo` fakes a
  streaming answer.
- Verification: release build OK (clean ~2m56s on this VM,
  incremental 6s; binary 2.1 MB stripped vs `gev` CLI 14 MB built
  same platform; 88-crate tree). PTY-verified: demo streaming,
  fake-gev subprocess (3 chunks/53B/0.81s), real gev binary error
  path (exit 1, stderr shown), typing/Enter/`q` quit exit 0.
  Full evaluation: `~/workspace/2026-12-22-muse-revue-frontend-check/REPORT.md`
  (outside repo).
- Left over: Windows feel (Jo, demo mode), real model answer,
  mouse/copy, long-transcript scroll, CJK input unverified.
  Verdict: legit code, unproven one-person project (7 stars,
  0 reverse deps); optional isolated front end only, do not
  replace ratatui editor/gevh or gate the prerelease on it.
