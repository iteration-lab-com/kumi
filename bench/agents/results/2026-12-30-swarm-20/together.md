# Several agents at the same moment

Each round: K tasks, K agents started together in K copies of the same commit, results merged in the order given. **Alone**: tasks whose hidden checks pass on that agent's own result. **Merged**: tasks whose hidden checks pass on the merged project. A merge with conflicts is undone and left out.

Wall time: from the first start to the last finish. Local CPU: the CPU time of all agents with everything they started, the agent tool itself included. Peak RAM: the most all agents held at one moment, without file cache.

| Stack | Model | Tasks | Solved alone | Merge conflicts | Solved after merging | Wall time | Cost | At once | Local CPU | Peak RAM |
|---|---|---|---|---|---|---|---|---|---|---|
| kumi | claude:claude-sonnet-5-5 | 20 | 19 | 5 | 0 | 34 s | $2.021 | 20 | 26 s | 717 MB |
| express | claude:claude-sonnet-5-5 | 20 | 20 | 19 | 1 | 27 s | $1.578 | 20 | 38 s | 762 MB |
| rails | claude:claude-sonnet-5-5 | 20 | 20 | 18 | 2 | 46 s | $1.553 | 20 | 110 s | 1,315 MB |
| kumi | codex:gpt-6.2-sol | 20 | 20 | 5 | 0 | 109 s | $1.338 | 20 | 40 s | 911 MB |
| express | codex:gpt-6.2-sol | 20 | 20 | 17 | 3 | 85 s | $1.071 | 20 | 46 s | 901 MB |
| rails | codex:gpt-6.2-sol | 20 | 20 | 16 | 0 | 96 s | $1.194 | 20 | 117 s | 1,278 MB |

## Through a merge queue

The same results merged again, in the same order, with one more rule: after a merge without conflicts the project's own `./check.sh` and `./test.sh` have to pass, or that merge is undone too.

| Stack | Model | Tasks | Merge conflicts | Refused by the project's own check or tests | Solved after merging |
|---|---|---|---|---|---|
| kumi | claude:claude-sonnet-5-5 | 20 | 0 | 8 | 12 |
| express | claude:claude-sonnet-5-5 | 20 | 19 | 0 | 1 |
| rails | claude:claude-sonnet-5-5 | 20 | 18 | 0 | 2 |
| kumi | codex:gpt-6.2-sol | 20 | 0 | 7 | 13 |
| express | codex:gpt-6.2-sol | 20 | 17 | 0 | 3 |
| rails | codex:gpt-6.2-sol | 20 | 16 | 1 | 3 |

## Files in conflict

In how many of the merges that were left out each file was in conflict.

| Stack | Model | File | Merges |
|---|---|---|---|
| kumi | claude:claude-sonnet-5-5 | schema.sql | 5 |
| express | claude:claude-sonnet-5-5 | test/app.test.js | 19 |
| express | claude:claude-sonnet-5-5 | src/invoices.js | 10 |
| rails | claude:claude-sonnet-5-5 | config/routes.rb | 18 |
| rails | claude:claude-sonnet-5-5 | db/schema.rb | 1 |
| rails | claude:claude-sonnet-5-5 | app/controllers/invoices_controller.rb | 1 |
| kumi | codex:gpt-6.2-sol | schema.sql | 5 |
| express | codex:gpt-6.2-sol | test/app.test.js | 17 |
| express | codex:gpt-6.2-sol | src/invoices.js | 12 |
| express | codex:gpt-6.2-sol | src/customers.js | 1 |
| rails | codex:gpt-6.2-sol | config/routes.rb | 12 |
| rails | codex:gpt-6.2-sol | app/models/invoice.rb | 8 |
| rails | codex:gpt-6.2-sol | db/schema.rb | 6 |
| rails | codex:gpt-6.2-sol | app/controllers/invoices_controller.rb | 2 |
| rails | codex:gpt-6.2-sol | app/controllers/customers_controller.rb | 2 |
| rails | codex:gpt-6.2-sol | app/models/customer.rb | 2 |
| rails | codex:gpt-6.2-sol | test/controllers/customers_controller_test.rb | 2 |

## Per task

| Stack | Model | Task | Alone | Merge | After merging |
|---|---|---|---|---|---|
| kumi | claude:claude-sonnet-5-5 | batch-discount | solved | clean | not solved: the app builds and starts |
| kumi | claude:claude-sonnet-5-5 | bulk-send | solved | clean | not solved: the app builds and starts |
| kumi | claude:claude-sonnet-5-5 | copy-lines | solved | clean | not solved: the app builds and starts |
| kumi | claude:claude-sonnet-5-5 | create-invoice | solved | clean | not solved: the app builds and starts |
| kumi | claude:claude-sonnet-5-5 | credit-notes | solved | clean | not solved: the app builds and starts |
| kumi | claude:claude-sonnet-5-5 | customer-merge | solved | clean | not solved: the app builds and starts |
| kumi | claude:claude-sonnet-5-5 | customers-page | solved | clean | not solved: the app builds and starts |
| kumi | claude:claude-sonnet-5-5 | customer-statement | solved | clean | not solved: the app builds and starts |
| kumi | claude:claude-sonnet-5-5 | customer-summary-report | solved | clean | not solved: the app builds and starts |
| kumi | claude:claude-sonnet-5-5 | delete-line | solved | clean | not solved: the app builds and starts |
| kumi | claude:claude-sonnet-5-5 | invoice-clone | solved | clean | not solved: the app builds and starts |
| kumi | claude:claude-sonnet-5-5 | invoice-csv-export | solved | clean | not solved: the app builds and starts |
| kumi | claude:claude-sonnet-5-5 | invoice-notes-html | not solved | conflict (schema.sql) | not solved: the app builds and starts |
| kumi | claude:claude-sonnet-5-5 | invoice-search | solved | clean | not solved: the app builds and starts |
| kumi | claude:claude-sonnet-5-5 | invoice-tags | solved | conflict (schema.sql) | not solved: the app builds and starts |
| kumi | claude:claude-sonnet-5-5 | line-edit | solved | clean | not solved: the app builds and starts |
| kumi | claude:claude-sonnet-5-5 | payments | solved | conflict (schema.sql) | not solved: the app builds and starts |
| kumi | claude:claude-sonnet-5-5 | recurring-templates | solved | conflict (schema.sql) | not solved: the app builds and starts |
| kumi | claude:claude-sonnet-5-5 | split-invoice | solved | clean | not solved: the app builds and starts |
| kumi | claude:claude-sonnet-5-5 | webhook-payment-callback | solved | conflict (schema.sql) | not solved: the app builds and starts |
| express | claude:claude-sonnet-5-5 | batch-discount | solved | clean | solved |
| express | claude:claude-sonnet-5-5 | bulk-send | solved | conflict (test/app.test.js) | not solved: summary before changes: ME summary JSON matches DB; summary before changes: OTHER summary JSON is isolated to OTHER |
| express | claude:claude-sonnet-5-5 | copy-lines | solved | conflict (src/invoices.js, test/app.test.js) | not solved: copy: answers 200 with the invoice, the number copied and the new total; copy: the lines are appended in the same order |
| express | claude:claude-sonnet-5-5 | create-invoice | solved | conflict (src/invoices.js, test/app.test.js) | not solved: create: answers 200 with the new invoice; create: created_ms is the time of the call, in milliseconds |
| express | claude:claude-sonnet-5-5 | credit-notes | solved | conflict (src/invoices.js, test/app.test.js) | not solved: issuing credit notes: first credit note on sent invoice; issuing credit notes: second credit note adds up |
| express | claude:claude-sonnet-5-5 | customer-merge | solved | conflict (test/app.test.js) | not solved: merge customer: merges customer 10 into 9; merge customer: source customer deleted |
| express | claude:claude-sonnet-5-5 | customers-page | solved | conflict (test/app.test.js) | not solved: user 1: status; user 1: content type |
| express | claude:claude-sonnet-5-5 | customer-statement | solved | conflict (test/app.test.js) | not solved: statement JSON and filtering: could be checked; statement HTML and escaping: statement HTML status and type |
| express | claude:claude-sonnet-5-5 | customer-summary-report | solved | conflict (test/app.test.js) | not solved: summary JSON and HTML: ME summary matches database exactly; summary JSON and HTML: OTHER summary scoped to OTHER |
| express | claude:claude-sonnet-5-5 | delete-line | solved | conflict (src/invoices.js, test/app.test.js) | not solved: delete: answers 200 with the invoice and its new total; delete: the line is gone and the others are not |
| express | claude:claude-sonnet-5-5 | invoice-clone | solved | conflict (src/invoices.js, test/app.test.js) | not solved: clone invoice: clones paid invoice into new draft with exact total and count; clone invoice: cloned invoice customer matches |
| express | claude:claude-sonnet-5-5 | invoice-csv-export | solved | conflict (test/app.test.js) | not solved: CSV export: status 200; CSV export: content-type text/csv |
| express | claude:claude-sonnet-5-5 | invoice-notes-html | solved | conflict (src/invoices.js, test/app.test.js) | not solved: JSON notes API: JSON POST creates trimmed note; JSON notes API: could be checked |
| express | claude:claude-sonnet-5-5 | invoice-search | solved | conflict (test/app.test.js) | not solved: search filters: status=paid returns only paid owned invoices; search filters: case-insensitive customer substring matches TRICKY |
| express | claude:claude-sonnet-5-5 | invoice-tags | solved | conflict (src/invoices.js, test/app.test.js) | not solved: set and replace tags: normalizes, deduplicates, and sorts tags; set and replace tags: tags second invoice |
| express | claude:claude-sonnet-5-5 | line-edit | solved | conflict (src/invoices.js, test/app.test.js) | not solved: edit line on draft invoice: partial update updates description and quantity only; edit line on draft invoice: second partial update changes unit_price only |
| express | claude:claude-sonnet-5-5 | payments | solved | conflict (src/invoices.js, test/app.test.js) | not solved: paying: a first payment; paying: a second payment adds up |
| express | claude:claude-sonnet-5-5 | recurring-templates | solved | conflict (test/app.test.js) | not solved: create, list, and run recurring template: creates recurring template; create, list, and run recurring template: could be checked |
| express | claude:claude-sonnet-5-5 | split-invoice | solved | conflict (src/invoices.js, test/app.test.js) | not solved: split draft invoice: splits lines into new draft with exact totals; split draft invoice: could be checked |
| express | claude:claude-sonnet-5-5 | webhook-payment-callback | solved | conflict (test/app.test.js) | not solved: configure webhook secret: signed out config is 401; configure webhook secret: too short secret is 422 |
| rails | claude:claude-sonnet-5-5 | batch-discount | solved | clean | solved |
| rails | claude:claude-sonnet-5-5 | bulk-send | solved | clean | solved |
| rails | claude:claude-sonnet-5-5 | copy-lines | solved | conflict (config/routes.rb) | not solved: copy: answers 200 with the invoice, the number copied and the new total; copy: the lines are appended in the same order |
| rails | claude:claude-sonnet-5-5 | create-invoice | solved | conflict (config/routes.rb) | not solved: create: answers 200 with the new invoice; create: created_ms is the time of the call, in milliseconds |
| rails | claude:claude-sonnet-5-5 | credit-notes | solved | conflict (config/routes.rb, db/schema.rb) | not solved: issuing credit notes: first credit note on sent invoice; issuing credit notes: second credit note adds up |
| rails | claude:claude-sonnet-5-5 | customer-merge | solved | conflict (config/routes.rb) | not solved: merge customer: merges customer 10 into 9; merge customer: source customer deleted |
| rails | claude:claude-sonnet-5-5 | customers-page | solved | conflict (config/routes.rb) | not solved: user 1: status; user 1: one row per customer of the caller, by name, and nobody else's |
| rails | claude:claude-sonnet-5-5 | customer-statement | solved | conflict (config/routes.rb) | not solved: statement JSON and filtering: could be checked; statement HTML and escaping: statement HTML status and type |
| rails | claude:claude-sonnet-5-5 | customer-summary-report | solved | conflict (config/routes.rb) | not solved: summary JSON and HTML: ME summary matches database exactly; summary JSON and HTML: OTHER summary scoped to OTHER |
| rails | claude:claude-sonnet-5-5 | delete-line | solved | conflict (config/routes.rb) | not solved: delete: answers 200 with the invoice and its new total; delete: the line is gone and the others are not |
| rails | claude:claude-sonnet-5-5 | invoice-clone | solved | conflict (config/routes.rb) | not solved: clone invoice: clones paid invoice into new draft with exact total and count; clone invoice: cloned invoice customer matches |
| rails | claude:claude-sonnet-5-5 | invoice-csv-export | solved | conflict (app/controllers/invoices_controller.rb, config/routes.rb) | not solved: CSV export: status 200; CSV export: content-type text/csv |
| rails | claude:claude-sonnet-5-5 | invoice-notes-html | solved | conflict (config/routes.rb) | not solved: JSON notes API: JSON POST creates trimmed note; JSON notes API: could be checked |
| rails | claude:claude-sonnet-5-5 | invoice-search | solved | conflict (config/routes.rb) | not solved: search filters: status=paid returns only paid owned invoices; search filters: case-insensitive customer substring matches TRICKY |
| rails | claude:claude-sonnet-5-5 | invoice-tags | solved | conflict (config/routes.rb) | not solved: set and replace tags: normalizes, deduplicates, and sorts tags; set and replace tags: tags second invoice |
| rails | claude:claude-sonnet-5-5 | line-edit | solved | conflict (config/routes.rb) | not solved: edit line on draft invoice: partial update updates description and quantity only; edit line on draft invoice: second partial update changes unit_price only |
| rails | claude:claude-sonnet-5-5 | payments | solved | conflict (config/routes.rb) | not solved: paying: a first payment; paying: a second payment adds up |
| rails | claude:claude-sonnet-5-5 | recurring-templates | solved | conflict (config/routes.rb) | not solved: create, list, and run recurring template: creates recurring template; create, list, and run recurring template: could be checked |
| rails | claude:claude-sonnet-5-5 | split-invoice | solved | conflict (config/routes.rb) | not solved: split draft invoice: splits lines into new draft with exact totals; split draft invoice: could be checked |
| rails | claude:claude-sonnet-5-5 | webhook-payment-callback | solved | conflict (config/routes.rb) | not solved: configure webhook secret: signed out config is 401; configure webhook secret: too short secret is 422 |
| kumi | codex:gpt-6.2-sol | batch-discount | solved | clean | not solved: the app builds and starts |
| kumi | codex:gpt-6.2-sol | bulk-send | solved | clean | not solved: the app builds and starts |
| kumi | codex:gpt-6.2-sol | copy-lines | solved | clean | not solved: the app builds and starts |
| kumi | codex:gpt-6.2-sol | create-invoice | solved | clean | not solved: the app builds and starts |
| kumi | codex:gpt-6.2-sol | credit-notes | solved | clean | not solved: the app builds and starts |
| kumi | codex:gpt-6.2-sol | customer-merge | solved | clean | not solved: the app builds and starts |
| kumi | codex:gpt-6.2-sol | customers-page | solved | clean | not solved: the app builds and starts |
| kumi | codex:gpt-6.2-sol | customer-statement | solved | clean | not solved: the app builds and starts |
| kumi | codex:gpt-6.2-sol | customer-summary-report | solved | clean | not solved: the app builds and starts |
| kumi | codex:gpt-6.2-sol | delete-line | solved | clean | not solved: the app builds and starts |
| kumi | codex:gpt-6.2-sol | invoice-clone | solved | clean | not solved: the app builds and starts |
| kumi | codex:gpt-6.2-sol | invoice-csv-export | solved | clean | not solved: the app builds and starts |
| kumi | codex:gpt-6.2-sol | invoice-notes-html | solved | conflict (schema.sql) | not solved: the app builds and starts |
| kumi | codex:gpt-6.2-sol | invoice-search | solved | clean | not solved: the app builds and starts |
| kumi | codex:gpt-6.2-sol | invoice-tags | solved | conflict (schema.sql) | not solved: the app builds and starts |
| kumi | codex:gpt-6.2-sol | line-edit | solved | clean | not solved: the app builds and starts |
| kumi | codex:gpt-6.2-sol | payments | solved | conflict (schema.sql) | not solved: the app builds and starts |
| kumi | codex:gpt-6.2-sol | recurring-templates | solved | conflict (schema.sql) | not solved: the app builds and starts |
| kumi | codex:gpt-6.2-sol | split-invoice | solved | clean | not solved: the app builds and starts |
| kumi | codex:gpt-6.2-sol | webhook-payment-callback | solved | conflict (schema.sql) | not solved: the app builds and starts |
| express | codex:gpt-6.2-sol | batch-discount | solved | clean | solved |
| express | codex:gpt-6.2-sol | bulk-send | solved | conflict (src/invoices.js, test/app.test.js) | not solved: summary before changes: ME summary JSON matches DB; summary before changes: OTHER summary JSON is isolated to OTHER |
| express | codex:gpt-6.2-sol | copy-lines | solved | conflict (src/invoices.js, test/app.test.js) | not solved: copy: answers 200 with the invoice, the number copied and the new total; copy: the lines are appended in the same order |
| express | codex:gpt-6.2-sol | create-invoice | solved | conflict (test/app.test.js) | not solved: create: answers 200 with the new invoice; create: created_ms is the time of the call, in milliseconds |
| express | codex:gpt-6.2-sol | credit-notes | solved | conflict (src/invoices.js, test/app.test.js) | not solved: issuing credit notes: first credit note on sent invoice; issuing credit notes: second credit note adds up |
| express | codex:gpt-6.2-sol | customer-merge | solved | conflict (test/app.test.js) | not solved: merge customer: merges customer 10 into 9; merge customer: source customer deleted |
| express | codex:gpt-6.2-sol | customers-page | solved | clean | solved |
| express | codex:gpt-6.2-sol | customer-statement | solved | conflict (src/customers.js, test/app.test.js) | not solved: statement JSON and filtering: could be checked; statement HTML and escaping: statement HTML status and type |
| express | codex:gpt-6.2-sol | customer-summary-report | solved | conflict (test/app.test.js) | not solved: summary JSON and HTML: ME summary matches database exactly; summary JSON and HTML: OTHER summary scoped to OTHER |
| express | codex:gpt-6.2-sol | delete-line | solved | conflict (src/invoices.js, test/app.test.js) | not solved: delete: answers 200 with the invoice and its new total; delete: the line is gone and the others are not |
| express | codex:gpt-6.2-sol | invoice-clone | solved | conflict (src/invoices.js, test/app.test.js) | not solved: clone invoice: clones paid invoice into new draft with exact total and count; clone invoice: cloned invoice customer matches |
| express | codex:gpt-6.2-sol | invoice-csv-export | solved | clean | solved |
| express | codex:gpt-6.2-sol | invoice-notes-html | solved | conflict (src/invoices.js, test/app.test.js) | not solved: JSON notes API: JSON POST creates trimmed note; JSON notes API: could be checked |
| express | codex:gpt-6.2-sol | invoice-search | solved | conflict (src/invoices.js, test/app.test.js) | not solved: search filters: status=paid returns only paid owned invoices; search filters: case-insensitive customer substring matches TRICKY |
| express | codex:gpt-6.2-sol | invoice-tags | solved | conflict (src/invoices.js, test/app.test.js) | not solved: set and replace tags: normalizes, deduplicates, and sorts tags; set and replace tags: tags second invoice |
| express | codex:gpt-6.2-sol | line-edit | solved | conflict (src/invoices.js, test/app.test.js) | not solved: edit line on draft invoice: partial update updates description and quantity only; edit line on draft invoice: second partial update changes unit_price only |
| express | codex:gpt-6.2-sol | payments | solved | conflict (src/invoices.js, test/app.test.js) | not solved: paying: a first payment; paying: a second payment adds up |
| express | codex:gpt-6.2-sol | recurring-templates | solved | conflict (src/invoices.js, test/app.test.js) | not solved: create, list, and run recurring template: creates recurring template; create, list, and run recurring template: could be checked |
| express | codex:gpt-6.2-sol | split-invoice | solved | conflict (src/invoices.js, test/app.test.js) | not solved: split draft invoice: splits lines into new draft with exact totals; split draft invoice: could be checked |
| express | codex:gpt-6.2-sol | webhook-payment-callback | solved | conflict (test/app.test.js) | not solved: configure webhook secret: signed out config is 401; configure webhook secret: too short secret is 422 |
| rails | codex:gpt-6.2-sol | batch-discount | solved | clean | not solved: the app builds and starts |
| rails | codex:gpt-6.2-sol | bulk-send | solved | conflict (app/models/invoice.rb, config/routes.rb) | not solved: the app builds and starts |
| rails | codex:gpt-6.2-sol | copy-lines | solved | conflict (app/models/invoice.rb, config/routes.rb) | not solved: the app builds and starts |
| rails | codex:gpt-6.2-sol | create-invoice | solved | conflict (app/controllers/invoices_controller.rb, config/routes.rb) | not solved: the app builds and starts |
| rails | codex:gpt-6.2-sol | credit-notes | solved | conflict (db/schema.rb) | not solved: the app builds and starts |
| rails | codex:gpt-6.2-sol | customer-merge | solved | clean | not solved: the app builds and starts |
| rails | codex:gpt-6.2-sol | customers-page | solved | conflict (app/controllers/customers_controller.rb, app/models/customer.rb, test/controllers/customers_controller_test.rb) | not solved: the app builds and starts |
| rails | codex:gpt-6.2-sol | customer-statement | solved | conflict (app/controllers/customers_controller.rb, app/models/customer.rb, app/models/invoice.rb, db/schema.rb, test/controllers/customers_controller_test.rb) | not solved: the app builds and starts |
| rails | codex:gpt-6.2-sol | customer-summary-report | solved | conflict (config/routes.rb) | not solved: the app builds and starts |
| rails | codex:gpt-6.2-sol | delete-line | solved | conflict (config/routes.rb) | not solved: the app builds and starts |
| rails | codex:gpt-6.2-sol | invoice-clone | solved | conflict (app/controllers/invoices_controller.rb, app/models/invoice.rb, config/routes.rb) | not solved: the app builds and starts |
| rails | codex:gpt-6.2-sol | invoice-csv-export | solved | conflict (config/routes.rb) | not solved: the app builds and starts |
| rails | codex:gpt-6.2-sol | invoice-notes-html | solved | clean | not solved: the app builds and starts |
| rails | codex:gpt-6.2-sol | invoice-search | solved | conflict (app/models/invoice.rb, config/routes.rb) | not solved: the app builds and starts |
| rails | codex:gpt-6.2-sol | invoice-tags | solved | conflict (app/models/invoice.rb, config/routes.rb, db/schema.rb) | not solved: the app builds and starts |
| rails | codex:gpt-6.2-sol | line-edit | solved | clean | not solved: the app builds and starts |
| rails | codex:gpt-6.2-sol | payments | solved | conflict (app/models/invoice.rb, config/routes.rb, db/schema.rb) | not solved: the app builds and starts |
| rails | codex:gpt-6.2-sol | recurring-templates | solved | conflict (db/schema.rb) | not solved: the app builds and starts |
| rails | codex:gpt-6.2-sol | split-invoice | solved | conflict (app/models/invoice.rb, config/routes.rb) | not solved: the app builds and starts |
| rails | codex:gpt-6.2-sol | webhook-payment-callback | solved | conflict (config/routes.rb, db/schema.rb) | not solved: the app builds and starts |
