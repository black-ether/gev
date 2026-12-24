# fix — NT1 Step 1 decoder corrections (B1–B4)

Agent: Pi
Started: 2026-12-25 01:58:29 +0800 CST

## Original prompt

Ether completed the independent evaluation of NT1 Step 1. Verdict: NOT-YET, with four localized decoder defects.

Read `NT1-STEP1-EVALUATION.md` and implement the B1–B4 corrections under Flowork.

Add regression fixtures for each demonstrated defect and rerun the affected native wire and client tests.

Carry the integration risks into the appropriate steps of the revised NT1 plan without expanding the current corrective scope. Account for the revised ordering, where native cutover is Step 3 and overflow storage is Step 4.

Preserve tool-free request compatibility and existing production behavior.

Commit and push the corrections and task record to the current branch. Submit for targeted re-evaluation before starting Step 2.

## Requirements checklist

- [ ] Read `NT1-STEP1-EVALUATION.md` and reproduce/understand B1–B4.
- [ ] Implement localized B1–B4 decoder corrections only.
- [ ] Add regression fixtures for each demonstrated defect.
- [ ] Rerun affected native wire and client tests.
- [ ] Carry integration risks into the revised NT1 plan for Steps 3/4.
- [ ] Preserve tool-free request compatibility and existing production behavior.
- [ ] Commit and push corrections and task record; submit for targeted re-evaluation before Step 2.
