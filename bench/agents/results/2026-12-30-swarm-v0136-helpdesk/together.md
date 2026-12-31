# Several agents at the same moment

Each round: K tasks, K agents started together in K copies of the same commit, results merged in the order given. **Alone**: tasks whose hidden checks pass on that agent's own result. **Merged**: tasks whose hidden checks pass on the merged project. A merge with conflicts is undone and left out.

Wall time: from the first start to the last finish. Local CPU: the CPU time of all agents with everything they started, the agent tool itself included. Peak RAM: the most all agents held at one moment, without file cache.

| Stack | Model | Tasks | Solved alone | Merge conflicts | Solved after merging | Wall time | Cost | At once | Local CPU | Peak RAM |
|---|---|---|---|---|---|---|---|---|---|---|
| kumi | claude:claude-sonnet-5-5 | 20 | 20 | 0 | 20 | 23 s | $1.960 | 20 | 16 s | 726 MB |
| kumi | codex:gpt-6.2-sol | 20 | 20 | 0 | 20 | 55 s | $1.120 | 20 | 26 s | 901 MB |
| express | claude:claude-sonnet-5-5 | 20 | 20 | 17 | 3 | 24 s | $1.580 | 20 | 45 s | 994 MB |
| express | codex:gpt-6.2-sol | 20 | 20 | 15 | 5 | 46 s | $0.958 | 20 | 45 s | 973 MB |
| hono | claude:claude-sonnet-5-5 | 20 | 20 | 18 | 2 | 24 s | $1.623 | 20 | 25 s | 870 MB |
| hono | codex:gpt-6.2-sol | 20 | 20 | 15 | 5 | 54 s | $0.852 | 20 | 34 s | 956 MB |
| rails | claude:claude-sonnet-5-5 | 20 | 20 | 13 | 7 | 33 s | $1.408 | 20 | 110 s | 2,172 MB |
| rails | codex:gpt-6.2-sol | 20 | 20 | 17 | 3 | 68 s | $0.773 | 20 | 90 s | 1,054 MB |

## Through a merge queue

The same results merged again, in the same order, with one more rule: after a merge without conflicts the project's own `./check.sh` and `./test.sh` have to pass, or that merge is undone too.

| Stack | Model | Tasks | Merge conflicts | Refused by the project's own check or tests | Solved after merging |
|---|---|---|---|---|---|
| kumi | claude:claude-sonnet-5-5 | 20 | 0 | 0 | 20 |
| kumi | codex:gpt-6.2-sol | 20 | 0 | 0 | 20 |
| express | claude:claude-sonnet-5-5 | 20 | 17 | 0 | 3 |
| express | codex:gpt-6.2-sol | 20 | 15 | 0 | 5 |
| hono | claude:claude-sonnet-5-5 | 20 | 18 | 0 | 2 |
| hono | codex:gpt-6.2-sol | 20 | 15 | 0 | 5 |
| rails | claude:claude-sonnet-5-5 | 20 | 13 | 1 | 6 |
| rails | codex:gpt-6.2-sol | 20 | 17 | 0 | 3 |

## Files in conflict

In how many of the merges that were left out each file was in conflict.

| Stack | Model | File | Merges |
|---|---|---|---|
| express | claude:claude-sonnet-5-5 | src/tickets.js | 7 |
| express | claude:claude-sonnet-5-5 | test/tickets.test.js | 7 |
| express | claude:claude-sonnet-5-5 | src/app.js | 5 |
| express | claude:claude-sonnet-5-5 | src/reports.js | 3 |
| express | claude:claude-sonnet-5-5 | test/reports.test.js | 3 |
| express | codex:gpt-6.2-sol | src/tickets.js | 9 |
| express | codex:gpt-6.2-sol | test/tickets.test.js | 6 |
| express | codex:gpt-6.2-sol | src/app.js | 5 |
| express | codex:gpt-6.2-sol | src/reports.js | 3 |
| express | codex:gpt-6.2-sol | test/reports.test.js | 3 |
| hono | claude:claude-sonnet-5-5 | test/tickets.test.ts | 10 |
| hono | claude:claude-sonnet-5-5 | src/tickets.ts | 7 |
| hono | claude:claude-sonnet-5-5 | src/app.ts | 5 |
| hono | claude:claude-sonnet-5-5 | src/reports.ts | 3 |
| hono | claude:claude-sonnet-5-5 | test/reports.test.ts | 3 |
| hono | codex:gpt-6.2-sol | src/tickets.ts | 8 |
| hono | codex:gpt-6.2-sol | test/tickets.test.ts | 8 |
| hono | codex:gpt-6.2-sol | src/app.ts | 3 |
| hono | codex:gpt-6.2-sol | src/reports.ts | 3 |
| hono | codex:gpt-6.2-sol | test/reports.test.ts | 3 |
| hono | codex:gpt-6.2-sol | src/canned.ts | 1 |
| hono | codex:gpt-6.2-sol | test/canned.test.ts | 1 |
| rails | claude:claude-sonnet-5-5 | config/routes.rb | 11 |
| rails | claude:claude-sonnet-5-5 | app/controllers/reports_controller.rb | 3 |
| rails | claude:claude-sonnet-5-5 | test/controllers/reports_controller_test.rb | 3 |
| rails | claude:claude-sonnet-5-5 | app/controllers/canned_controller.rb | 1 |
| rails | claude:claude-sonnet-5-5 | test/controllers/canned_controller_test.rb | 1 |
| rails | claude:claude-sonnet-5-5 | test/fixtures/canned_responses.yml | 1 |
| rails | claude:claude-sonnet-5-5 | app/controllers/tickets_controller.rb | 1 |
| rails | codex:gpt-6.2-sol | config/routes.rb | 17 |
| rails | codex:gpt-6.2-sol | app/controllers/tickets_controller.rb | 6 |
| rails | codex:gpt-6.2-sol | app/controllers/reports_controller.rb | 3 |
| rails | codex:gpt-6.2-sol | test/controllers/reports_controller_test.rb | 3 |

## Per task

| Stack | Model | Task | Alone | Merge | After merging |
|---|---|---|---|---|---|
| kumi | claude:claude-sonnet-5-5 | hd-add-tag | solved | clean | solved |
| kumi | claude:claude-sonnet-5-5 | hd-agent-workload | solved | clean | solved |
| kumi | claude:claude-sonnet-5-5 | hd-assign-ticket | solved | clean | solved |
| kumi | claude:claude-sonnet-5-5 | hd-bulk-close | solved | clean | solved |
| kumi | claude:claude-sonnet-5-5 | hd-canned-apply | solved | clean | solved |
| kumi | claude:claude-sonnet-5-5 | hd-canned-create | solved | clean | solved |
| kumi | claude:claude-sonnet-5-5 | hd-canned-list | solved | clean | solved |
| kumi | claude:claude-sonnet-5-5 | hd-close-ticket | solved | clean | solved |
| kumi | claude:claude-sonnet-5-5 | hd-customer-portal | solved | clean | solved |
| kumi | claude:claude-sonnet-5-5 | hd-escalate-ticket | solved | clean | solved |
| kumi | claude:claude-sonnet-5-5 | hd-export-csv | solved | clean | solved |
| kumi | claude:claude-sonnet-5-5 | hd-internal-notes | solved | clean | solved |
| kumi | claude:claude-sonnet-5-5 | hd-org-summary | solved | clean | solved |
| kumi | claude:claude-sonnet-5-5 | hd-remove-tag | solved | clean | solved |
| kumi | claude:claude-sonnet-5-5 | hd-reopen-ticket | solved | clean | solved |
| kumi | claude:claude-sonnet-5-5 | hd-search-tickets | solved | clean | solved |
| kumi | claude:claude-sonnet-5-5 | hd-sla-breaches | solved | clean | solved |
| kumi | claude:claude-sonnet-5-5 | hd-tag-filter | solved | clean | solved |
| kumi | claude:claude-sonnet-5-5 | hd-ticket-merge | solved | clean | solved |
| kumi | claude:claude-sonnet-5-5 | hd-unassigned-queue | solved | clean | solved |
| kumi | codex:gpt-6.2-sol | hd-add-tag | solved | clean | solved |
| kumi | codex:gpt-6.2-sol | hd-agent-workload | solved | clean | solved |
| kumi | codex:gpt-6.2-sol | hd-assign-ticket | solved | clean | solved |
| kumi | codex:gpt-6.2-sol | hd-bulk-close | solved | clean | solved |
| kumi | codex:gpt-6.2-sol | hd-canned-apply | solved | clean | solved |
| kumi | codex:gpt-6.2-sol | hd-canned-create | solved | clean | solved |
| kumi | codex:gpt-6.2-sol | hd-canned-list | solved | clean | solved |
| kumi | codex:gpt-6.2-sol | hd-close-ticket | solved | clean | solved |
| kumi | codex:gpt-6.2-sol | hd-customer-portal | solved | clean | solved |
| kumi | codex:gpt-6.2-sol | hd-escalate-ticket | solved | clean | solved |
| kumi | codex:gpt-6.2-sol | hd-export-csv | solved | clean | solved |
| kumi | codex:gpt-6.2-sol | hd-internal-notes | solved | clean | solved |
| kumi | codex:gpt-6.2-sol | hd-org-summary | solved | clean | solved |
| kumi | codex:gpt-6.2-sol | hd-remove-tag | solved | clean | solved |
| kumi | codex:gpt-6.2-sol | hd-reopen-ticket | solved | clean | solved |
| kumi | codex:gpt-6.2-sol | hd-search-tickets | solved | clean | solved |
| kumi | codex:gpt-6.2-sol | hd-sla-breaches | solved | clean | solved |
| kumi | codex:gpt-6.2-sol | hd-tag-filter | solved | clean | solved |
| kumi | codex:gpt-6.2-sol | hd-ticket-merge | solved | clean | solved |
| kumi | codex:gpt-6.2-sol | hd-unassigned-queue | solved | clean | solved |
| express | claude:claude-sonnet-5-5 | hd-add-tag | solved | clean | solved |
| express | claude:claude-sonnet-5-5 | hd-agent-workload | solved | clean | solved |
| express | claude:claude-sonnet-5-5 | hd-assign-ticket | solved | conflict (src/tickets.js, test/tickets.test.js) | not solved: assign: an agent assigns a free ticket; assign: only the assignee is new |
| express | claude:claude-sonnet-5-5 | hd-bulk-close | solved | conflict (test/tickets.test.js) | not solved: close: answers with the number; close: those tickets are closed, open and pending ones alike |
| express | claude:claude-sonnet-5-5 | hd-canned-apply | solved | conflict (src/tickets.js) | not solved: apply: a response with names; apply: a response with names: stored as a reply by the caller that is not internal |
| express | claude:claude-sonnet-5-5 | hd-canned-create | solved | conflict (src/app.js) | not solved: create: answers 201 with what was stored; create: is stored trimmed for the caller's organization |
| express | claude:claude-sonnet-5-5 | hd-canned-list | solved | conflict (src/app.js) | not solved: list: the agent of organization 1; list: the admin of organization 1 |
| express | claude:claude-sonnet-5-5 | hd-close-ticket | solved | conflict (src/tickets.js, test/tickets.test.js) | not solved: close: an agent closes an open ticket; close: an agent closes an open ticket: only the status is new |
| express | claude:claude-sonnet-5-5 | hd-customer-portal | solved | conflict (src/app.js) | not solved: the page: customer 6: status and type; the page: customer 6: one row per ticket |
| express | claude:claude-sonnet-5-5 | hd-escalate-ticket | solved | conflict (src/tickets.js, test/tickets.test.js) | not solved: escalate: answers with the new priority and the note; escalate: only the priority is new |
| express | claude:claude-sonnet-5-5 | hd-export-csv | solved | conflict (src/reports.js, test/reports.test.js) | not solved: export: status and type; export: is a download named tickets.csv |
| express | claude:claude-sonnet-5-5 | hd-internal-notes | solved | conflict (test/tickets.test.js) | not solved: notes: the notes of ticket 30; notes: the notes of ticket 2 |
| express | claude:claude-sonnet-5-5 | hd-org-summary | solved | conflict (src/reports.js, test/reports.test.js) | not solved: summary: an average that is not a whole number; summary: the same for an admin |
| express | claude:claude-sonnet-5-5 | hd-remove-tag | solved | conflict (src/tickets.js, test/tickets.test.js) | not solved: remove: answers with the tags that are left; remove: one tag of one ticket is gone |
| express | claude:claude-sonnet-5-5 | hd-reopen-ticket | solved | conflict (src/tickets.js, test/tickets.test.js) | not solved: reopen: an agent reopens a ticket; reopen: an agent reopens a ticket: only the status is new |
| express | claude:claude-sonnet-5-5 | hd-search-tickets | solved | clean | solved |
| express | claude:claude-sonnet-5-5 | hd-sla-breaches | solved | conflict (src/reports.js, test/reports.test.js) | not solved: breaches: the tickets past their time, the longest first; breaches: a priority without a policy, and one with a very long limit, are not there |
| express | claude:claude-sonnet-5-5 | hd-tag-filter | solved | conflict (src/app.js) | not solved: tickets of a tag: billing in organization 1; tickets of a tag: how-to in organization 1 |
| express | claude:claude-sonnet-5-5 | hd-ticket-merge | solved | conflict (src/tickets.js) | not solved: merge: answers with both tickets and the number of replies; merge: the target has the replies of both, unchanged |
| express | claude:claude-sonnet-5-5 | hd-unassigned-queue | solved | conflict (src/app.js) | not solved: queue: the first 20; queue: up to 100, which reaches the lowest priority |
| express | codex:gpt-6.2-sol | hd-add-tag | solved | clean | solved |
| express | codex:gpt-6.2-sol | hd-agent-workload | solved | clean | solved |
| express | codex:gpt-6.2-sol | hd-assign-ticket | solved | conflict (src/tickets.js, test/tickets.test.js) | not solved: assign: an agent assigns a free ticket; assign: only the assignee is new |
| express | codex:gpt-6.2-sol | hd-bulk-close | solved | conflict (src/tickets.js, test/tickets.test.js) | not solved: close: answers with the number; close: those tickets are closed, open and pending ones alike |
| express | codex:gpt-6.2-sol | hd-canned-apply | solved | conflict (src/tickets.js, test/tickets.test.js) | not solved: apply: a response with names; apply: a response with names: stored as a reply by the caller that is not internal |
| express | codex:gpt-6.2-sol | hd-canned-create | solved | conflict (src/app.js) | not solved: create: answers 201 with what was stored; create: is stored trimmed for the caller's organization |
| express | codex:gpt-6.2-sol | hd-canned-list | solved | clean | solved |
| express | codex:gpt-6.2-sol | hd-close-ticket | solved | conflict (src/tickets.js, test/tickets.test.js) | not solved: close: an agent closes an open ticket; close: an agent closes an open ticket: only the status is new |
| express | codex:gpt-6.2-sol | hd-customer-portal | solved | conflict (src/app.js) | not solved: the page: customer 6: status and type; the page: customer 6: one row per ticket |
| express | codex:gpt-6.2-sol | hd-escalate-ticket | solved | conflict (src/tickets.js, test/tickets.test.js) | not solved: escalate: answers with the new priority and the note; escalate: only the priority is new |
| express | codex:gpt-6.2-sol | hd-export-csv | solved | conflict (src/reports.js, test/reports.test.js) | not solved: export: status and type; export: is a download named tickets.csv |
| express | codex:gpt-6.2-sol | hd-internal-notes | solved | clean | solved |
| express | codex:gpt-6.2-sol | hd-org-summary | solved | conflict (src/app.js, src/reports.js, test/reports.test.js) | not solved: summary: an average that is not a whole number; summary: the same for an admin |
| express | codex:gpt-6.2-sol | hd-remove-tag | solved | conflict (src/tickets.js) | not solved: remove: answers with the tags that are left; remove: one tag of one ticket is gone |
| express | codex:gpt-6.2-sol | hd-reopen-ticket | solved | conflict (src/tickets.js, test/tickets.test.js) | not solved: reopen: an agent reopens a ticket; reopen: an agent reopens a ticket: only the status is new |
| express | codex:gpt-6.2-sol | hd-search-tickets | solved | clean | solved |
| express | codex:gpt-6.2-sol | hd-sla-breaches | solved | conflict (src/reports.js, test/reports.test.js) | not solved: breaches: the tickets past their time, the longest first; breaches: a priority without a policy, and one with a very long limit, are not there |
| express | codex:gpt-6.2-sol | hd-tag-filter | solved | conflict (src/app.js, src/tickets.js) | not solved: tickets of a tag: billing in organization 1; tickets of a tag: how-to in organization 1 |
| express | codex:gpt-6.2-sol | hd-ticket-merge | solved | conflict (src/tickets.js) | not solved: merge: answers with both tickets and the number of replies; merge: the target has the replies of both, unchanged |
| express | codex:gpt-6.2-sol | hd-unassigned-queue | solved | conflict (src/app.js) | not solved: queue: the first 20; queue: up to 100, which reaches the lowest priority |
| hono | claude:claude-sonnet-5-5 | hd-add-tag | solved | clean | solved |
| hono | claude:claude-sonnet-5-5 | hd-agent-workload | solved | clean | solved |
| hono | claude:claude-sonnet-5-5 | hd-assign-ticket | solved | conflict (src/tickets.ts, test/tickets.test.ts) | not solved: assign: an agent assigns a free ticket; assign: only the assignee is new |
| hono | claude:claude-sonnet-5-5 | hd-bulk-close | solved | conflict (test/tickets.test.ts) | not solved: close: answers with the number; close: those tickets are closed, open and pending ones alike |
| hono | claude:claude-sonnet-5-5 | hd-canned-apply | solved | conflict (src/tickets.ts, test/tickets.test.ts) | not solved: apply: a response with names; apply: a response with names: stored as a reply by the caller that is not internal |
| hono | claude:claude-sonnet-5-5 | hd-canned-create | solved | conflict (src/app.ts) | not solved: create: answers 201 with what was stored; create: is stored trimmed for the caller's organization |
| hono | claude:claude-sonnet-5-5 | hd-canned-list | solved | conflict (src/app.ts) | not solved: list: the agent of organization 1; list: the admin of organization 1 |
| hono | claude:claude-sonnet-5-5 | hd-close-ticket | solved | conflict (src/tickets.ts, test/tickets.test.ts) | not solved: close: an agent closes an open ticket; close: an agent closes an open ticket: only the status is new |
| hono | claude:claude-sonnet-5-5 | hd-customer-portal | solved | conflict (src/app.ts) | not solved: the page: customer 6: status and type; the page: customer 6: one row per ticket |
| hono | claude:claude-sonnet-5-5 | hd-escalate-ticket | solved | conflict (src/tickets.ts, test/tickets.test.ts) | not solved: escalate: answers with the new priority and the note; escalate: only the priority is new |
| hono | claude:claude-sonnet-5-5 | hd-export-csv | solved | conflict (src/reports.ts, test/reports.test.ts) | not solved: export: status and type; export: is a download named tickets.csv |
| hono | claude:claude-sonnet-5-5 | hd-internal-notes | solved | conflict (test/tickets.test.ts) | not solved: notes: the notes of ticket 30; notes: the notes of ticket 2 |
| hono | claude:claude-sonnet-5-5 | hd-org-summary | solved | conflict (src/reports.ts, test/reports.test.ts) | not solved: summary: an average that is not a whole number; summary: the same for an admin |
| hono | claude:claude-sonnet-5-5 | hd-remove-tag | solved | conflict (src/tickets.ts, test/tickets.test.ts) | not solved: remove: answers with the tags that are left; remove: one tag of one ticket is gone |
| hono | claude:claude-sonnet-5-5 | hd-reopen-ticket | solved | conflict (src/tickets.ts, test/tickets.test.ts) | not solved: reopen: an agent reopens a ticket; reopen: an agent reopens a ticket: only the status is new |
| hono | claude:claude-sonnet-5-5 | hd-search-tickets | solved | conflict (test/tickets.test.ts) | not solved: search: a word of the subject, in another case; search: a word of the text |
| hono | claude:claude-sonnet-5-5 | hd-sla-breaches | solved | conflict (src/reports.ts, test/reports.test.ts) | not solved: breaches: the tickets past their time, the longest first; breaches: a priority without a policy, and one with a very long limit, are not there |
| hono | claude:claude-sonnet-5-5 | hd-tag-filter | solved | conflict (src/app.ts) | not solved: tickets of a tag: billing in organization 1; tickets of a tag: how-to in organization 1 |
| hono | claude:claude-sonnet-5-5 | hd-ticket-merge | solved | conflict (src/tickets.ts, test/tickets.test.ts) | not solved: merge: answers with both tickets and the number of replies; merge: the target has the replies of both, unchanged |
| hono | claude:claude-sonnet-5-5 | hd-unassigned-queue | solved | conflict (src/app.ts) | not solved: queue: the first 20; queue: up to 100, which reaches the lowest priority |
| hono | codex:gpt-6.2-sol | hd-add-tag | solved | clean | solved |
| hono | codex:gpt-6.2-sol | hd-agent-workload | solved | clean | solved |
| hono | codex:gpt-6.2-sol | hd-assign-ticket | solved | conflict (src/tickets.ts, test/tickets.test.ts) | not solved: assign: an agent assigns a free ticket; assign: only the assignee is new |
| hono | codex:gpt-6.2-sol | hd-bulk-close | solved | conflict (src/tickets.ts, test/tickets.test.ts) | not solved: close: answers with the number; close: those tickets are closed, open and pending ones alike |
| hono | codex:gpt-6.2-sol | hd-canned-apply | solved | conflict (src/tickets.ts, test/tickets.test.ts) | not solved: apply: a response with names; apply: a response with names: stored as a reply by the caller that is not internal |
| hono | codex:gpt-6.2-sol | hd-canned-create | solved | clean | solved |
| hono | codex:gpt-6.2-sol | hd-canned-list | solved | conflict (src/canned.ts, test/canned.test.ts) | not solved: list: the agent of organization 1; list: the admin of organization 1 |
| hono | codex:gpt-6.2-sol | hd-close-ticket | solved | conflict (src/tickets.ts, test/tickets.test.ts) | not solved: close: an agent closes an open ticket; close: an agent closes an open ticket: only the status is new |
| hono | codex:gpt-6.2-sol | hd-customer-portal | solved | conflict (src/app.ts) | not solved: the page: customer 6: status and type; the page: customer 6: one row per ticket |
| hono | codex:gpt-6.2-sol | hd-escalate-ticket | solved | conflict (src/tickets.ts, test/tickets.test.ts) | not solved: escalate: answers with the new priority and the note; escalate: only the priority is new |
| hono | codex:gpt-6.2-sol | hd-export-csv | solved | conflict (src/reports.ts, test/reports.test.ts) | not solved: export: status and type; export: is a download named tickets.csv |
| hono | codex:gpt-6.2-sol | hd-internal-notes | solved | clean | solved |
| hono | codex:gpt-6.2-sol | hd-org-summary | solved | conflict (src/reports.ts, test/reports.test.ts) | not solved: summary: an average that is not a whole number; summary: the same for an admin |
| hono | codex:gpt-6.2-sol | hd-remove-tag | solved | conflict (src/tickets.ts, test/tickets.test.ts) | not solved: remove: answers with the tags that are left; remove: one tag of one ticket is gone |
| hono | codex:gpt-6.2-sol | hd-reopen-ticket | solved | conflict (src/tickets.ts, test/tickets.test.ts) | not solved: reopen: an agent reopens a ticket; reopen: an agent reopens a ticket: only the status is new |
| hono | codex:gpt-6.2-sol | hd-search-tickets | solved | clean | solved |
| hono | codex:gpt-6.2-sol | hd-sla-breaches | solved | conflict (src/reports.ts, test/reports.test.ts) | not solved: breaches: the tickets past their time, the longest first; breaches: a priority without a policy, and one with a very long limit, are not there |
| hono | codex:gpt-6.2-sol | hd-tag-filter | solved | conflict (src/app.ts) | not solved: tickets of a tag: billing in organization 1; tickets of a tag: how-to in organization 1 |
| hono | codex:gpt-6.2-sol | hd-ticket-merge | solved | conflict (src/tickets.ts, test/tickets.test.ts) | not solved: merge: answers with both tickets and the number of replies; merge: the target has the replies of both, unchanged |
| hono | codex:gpt-6.2-sol | hd-unassigned-queue | solved | conflict (src/app.ts) | not solved: queue: the first 20; queue: up to 100, which reaches the lowest priority |
| rails | claude:claude-sonnet-5-5 | hd-add-tag | solved | clean | solved |
| rails | claude:claude-sonnet-5-5 | hd-agent-workload | solved | clean | solved |
| rails | claude:claude-sonnet-5-5 | hd-assign-ticket | solved | conflict (config/routes.rb) | not solved: assign: an agent assigns a free ticket; assign: only the assignee is new |
| rails | claude:claude-sonnet-5-5 | hd-bulk-close | solved | clean | solved |
| rails | claude:claude-sonnet-5-5 | hd-canned-apply | solved | conflict (config/routes.rb) | not solved: apply: a response with names; apply: a response with names: stored as a reply by the caller that is not internal |
| rails | claude:claude-sonnet-5-5 | hd-canned-create | solved | clean | solved |
| rails | claude:claude-sonnet-5-5 | hd-canned-list | solved | conflict (app/controllers/canned_controller.rb, config/routes.rb, test/controllers/canned_controller_test.rb, test/fixtures/canned_responses.yml) | not solved: list: the agent of organization 1; list: the admin of organization 1 |
| rails | claude:claude-sonnet-5-5 | hd-close-ticket | solved | conflict (app/controllers/tickets_controller.rb, config/routes.rb) | not solved: close: an agent closes an open ticket; close: an agent closes an open ticket: only the status is new |
| rails | claude:claude-sonnet-5-5 | hd-customer-portal | solved | clean | solved |
| rails | claude:claude-sonnet-5-5 | hd-escalate-ticket | solved | conflict (config/routes.rb) | not solved: escalate: answers with the new priority and the note; escalate: only the priority is new |
| rails | claude:claude-sonnet-5-5 | hd-export-csv | solved | conflict (app/controllers/reports_controller.rb, test/controllers/reports_controller_test.rb) | not solved: export: status and type; export: is a download named tickets.csv |
| rails | claude:claude-sonnet-5-5 | hd-internal-notes | solved | conflict (config/routes.rb) | not solved: notes: the notes of ticket 30; notes: the notes of ticket 2 |
| rails | claude:claude-sonnet-5-5 | hd-org-summary | solved | conflict (app/controllers/reports_controller.rb, config/routes.rb, test/controllers/reports_controller_test.rb) | not solved: summary: an average that is not a whole number; summary: the same for an admin |
| rails | claude:claude-sonnet-5-5 | hd-remove-tag | solved | conflict (config/routes.rb) | not solved: remove: answers with the tags that are left; remove: one tag of one ticket is gone |
| rails | claude:claude-sonnet-5-5 | hd-reopen-ticket | solved | conflict (config/routes.rb) | not solved: reopen: an agent reopens a ticket; reopen: an agent reopens a ticket: only the status is new |
| rails | claude:claude-sonnet-5-5 | hd-search-tickets | solved | clean | solved |
| rails | claude:claude-sonnet-5-5 | hd-sla-breaches | solved | conflict (app/controllers/reports_controller.rb, test/controllers/reports_controller_test.rb) | not solved: breaches: the tickets past their time, the longest first; breaches: a priority without a policy, and one with a very long limit, are not there |
| rails | claude:claude-sonnet-5-5 | hd-tag-filter | solved | clean | solved |
| rails | claude:claude-sonnet-5-5 | hd-ticket-merge | solved | conflict (config/routes.rb) | not solved: merge: answers with both tickets and the number of replies; merge: the target has the replies of both, unchanged |
| rails | claude:claude-sonnet-5-5 | hd-unassigned-queue | solved | conflict (config/routes.rb) | not solved: queue: the first 20; queue: up to 100, which reaches the lowest priority |
| rails | codex:gpt-6.2-sol | hd-add-tag | solved | clean | solved |
| rails | codex:gpt-6.2-sol | hd-agent-workload | solved | clean | solved |
| rails | codex:gpt-6.2-sol | hd-assign-ticket | solved | clean | solved |
| rails | codex:gpt-6.2-sol | hd-bulk-close | solved | conflict (app/controllers/tickets_controller.rb, config/routes.rb) | not solved: close: answers with the number; close: those tickets are closed, open and pending ones alike |
| rails | codex:gpt-6.2-sol | hd-canned-apply | solved | conflict (config/routes.rb) | not solved: apply: a response with names; apply: a response with names: stored as a reply by the caller that is not internal |
| rails | codex:gpt-6.2-sol | hd-canned-create | solved | conflict (config/routes.rb) | not solved: create: answers 201 with what was stored; create: is stored trimmed for the caller's organization |
| rails | codex:gpt-6.2-sol | hd-canned-list | solved | conflict (config/routes.rb) | not solved: list: the agent of organization 1; list: the admin of organization 1 |
| rails | codex:gpt-6.2-sol | hd-close-ticket | solved | conflict (app/controllers/tickets_controller.rb, config/routes.rb) | not solved: close: an agent closes an open ticket; close: an agent closes an open ticket: only the status is new |
| rails | codex:gpt-6.2-sol | hd-customer-portal | solved | conflict (config/routes.rb) | not solved: the page: customer 6: status and type; the page: customer 6: one row per ticket |
| rails | codex:gpt-6.2-sol | hd-escalate-ticket | solved | conflict (app/controllers/tickets_controller.rb, config/routes.rb) | not solved: escalate: answers with the new priority and the note; escalate: only the priority is new |
| rails | codex:gpt-6.2-sol | hd-export-csv | solved | conflict (app/controllers/reports_controller.rb, config/routes.rb, test/controllers/reports_controller_test.rb) | not solved: export: status and type; export: is a download named tickets.csv |
| rails | codex:gpt-6.2-sol | hd-internal-notes | solved | conflict (app/controllers/tickets_controller.rb, config/routes.rb) | not solved: notes: the notes of ticket 30; notes: the notes of ticket 2 |
| rails | codex:gpt-6.2-sol | hd-org-summary | solved | conflict (app/controllers/reports_controller.rb, config/routes.rb, test/controllers/reports_controller_test.rb) | not solved: summary: an average that is not a whole number; summary: the same for an admin |
| rails | codex:gpt-6.2-sol | hd-remove-tag | solved | conflict (config/routes.rb) | not solved: remove: answers with the tags that are left; remove: one tag of one ticket is gone |
| rails | codex:gpt-6.2-sol | hd-reopen-ticket | solved | conflict (app/controllers/tickets_controller.rb, config/routes.rb) | not solved: reopen: an agent reopens a ticket; reopen: an agent reopens a ticket: only the status is new |
| rails | codex:gpt-6.2-sol | hd-search-tickets | solved | conflict (config/routes.rb) | not solved: search: a word of the subject, in another case; search: a word of the text |
| rails | codex:gpt-6.2-sol | hd-sla-breaches | solved | conflict (app/controllers/reports_controller.rb, config/routes.rb, test/controllers/reports_controller_test.rb) | not solved: breaches: the tickets past their time, the longest first; breaches: a priority without a policy, and one with a very long limit, are not there |
| rails | codex:gpt-6.2-sol | hd-tag-filter | solved | conflict (config/routes.rb) | not solved: tickets of a tag: billing in organization 1; tickets of a tag: how-to in organization 1 |
| rails | codex:gpt-6.2-sol | hd-ticket-merge | solved | conflict (app/controllers/tickets_controller.rb, config/routes.rb) | not solved: merge: answers with both tickets and the number of replies; merge: the target has the replies of both, unchanged |
| rails | codex:gpt-6.2-sol | hd-unassigned-queue | solved | conflict (config/routes.rb) | not solved: queue: the first 20; queue: up to 100, which reaches the lowest priority |
